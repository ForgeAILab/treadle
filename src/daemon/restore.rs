use super::dispatch::{run_cwd, spawn_run_with};
use super::input::input_blocked;
use super::lifecycle::owner_lifecycle;
use super::tell::{self, DeliveryState};
use super::{ApiError, App, ROOT, Shared, conflict, not_found};
use crate::config::Hibernate;
use crate::model::{Agent, AgentState, RunRecord, Session, now_ms, snapshot_name};
use crate::monitor::HookState;
use crate::pty::Terminal;
use crate::snapshot::Snapshot;
use futures_util::StreamExt;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

pub(super) async fn reconcile_hosts(app: &Shared) -> std::result::Result<(), ApiError> {
    let mut ids: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .map(|task| task.id.clone())
        .collect();
    ids.push(ROOT.into());
    for id in ids {
        let _guard = app.lifecycle(&id).lock_owned().await;
        if let Err(error) = reconcile_agent(app, &id).await {
            super::agent_errors::record_attachment_failure(
                app,
                &id,
                format!("Host attachment failed: {}", error.1),
            );
        }
    }
    Ok(())
}

/// Authentication and durable ownership precede every path that can launch or type.
pub(super) async fn reconcile_agent(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    let result = reconcile_agent_inner(app, id).await;
    if result.is_ok() {
        super::agent_errors::clear_attachment_failure(app, id);
    }
    result
}

async fn reconcile_agent_inner(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return reconcile_agent_inner_blocking(app, id).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(reconcile_agent_inner_blocking(&app, &id)))
        .await
}

async fn reconcile_agent_inner_blocking(
    app: &Shared,
    id: &str,
) -> std::result::Result<(), ApiError> {
    let run = app.run(id)?;
    let Some(binding) = run.hosted else {
        return Ok(());
    };
    if let Some((manifest, info)) = super::dispatch::consumed_idle_receipt(
        app,
        &binding,
        id,
        super::dispatch::agent_terminal_kind(app.run_agent(id).unwrap_or(Agent::Claude)),
    )? {
        check_conversation(&run.session, &info)?;
        if !run.stopped {
            let cwd = run_cwd(app, id)?;
            let shared = id != ROOT && app.task(id)?.workspace.is_some();
            let data = tokio::fs::read(cwd.join(".treadle").join(snapshot_name(id, shared)))
                .await
                .map_err(anyhow::Error::from)?;
            let snapshot = Snapshot::decode(&data).map_err(anyhow::Error::from)?;
            app.snapshots.lock().unwrap().insert(id.into(), snapshot);
            sync_idle_snapshot(app, id)?;
        }
        app.with_run(id, |run| {
            if run.stopped {
                run.hosted = None;
            }
            run.running = false;
            run.paused = false;
            run.resume_on_launch = false;
            run.delivery_retries.clear();
            run.hibernated = !run.stopped && (run.session.is_some() || run.hibernated);
        })?;
        if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(id) {
            queue.clear();
        }
        app.flush_store().await?;
        // Receipt persistence precedes AckExit, so a lost acknowledgement may
        // leave the same tombstone on a live host. Re-ack only that confirmed exit.
        if !crate::pty_host::discovery::confirmed_dead(&manifest) {
            let host = crate::pty::Host::shared(manifest.clone())?;
            if let Some(pending) = host
                .list()?
                .into_iter()
                .find(|pending| pending.target == info.target)
            {
                if pending.nonce != info.nonce
                    || pending.sequence < info.sequence
                    || serde_json::to_value(&pending.exit).ok()
                        != serde_json::to_value(&info.exit).ok()
                {
                    return Err(conflict(
                        "consumed idle-close receipt changed; do not restart",
                    ));
                }
                host.acknowledge(&pending)?;
            }
        }
        app.terms.lock().unwrap().remove(id);
        return Ok(());
    }
    if app.term(id).is_some_and(|term| {
        term.transport_error().is_none()
            && !term.closed_when_idle()
            && term
                .hosted_info()
                .is_some_and(|info| info.nonce.as_str() == binding.nonce)
    }) {
        return Ok(());
    }
    let (host, info) = super::dispatch::known_host(
        app,
        &binding,
        id,
        super::dispatch::agent_terminal_kind(app.run_agent(id).unwrap_or(Agent::Claude)),
    )?;
    if host.offline() && info.exit.is_none() {
        let mut child = host.manifest.clone();
        child.pid = info.pid;
        child.process_start = info.process_start.clone();
        if !crate::pty_host::discovery::confirmed_dead(&child) {
            return Err(conflict(
                "host lost control of a possibly live child; do not restart",
            ));
        }
        app.with_run(id, |run| {
            run.hosted = None;
            run.running = false;
            run.paused = false;
        })?;
        app.flush_store().await?;
        return Ok(());
    }
    check_conversation(&run.session, &info)?;
    let live = info.exit.is_none();
    if run.stopped && !live {
        app.with_run(id, |run| run.hosted = None)?;
        app.flush_store().await?;
        host.acknowledge(&info)?;
        return Ok(());
    }
    let target = (
        info.target.terminal.as_str().into(),
        info.target.run.as_str().into(),
    );
    app.with_run(id, |run| {
        let binding = run.hosted.as_mut().unwrap();
        binding.target = Some(target);
    })?;
    app.flush_store().await?;
    let term = host.reattach(
        info,
        app.terminal_settings.clone(),
        super::dispatch::agent_exit(app, id, binding.nonce),
    )?;
    let observed = term.hosted_info().unwrap();
    let live = observed.exit.is_none();
    let idle_closed = observed
        .exit
        .as_ref()
        .is_some_and(|exit| exit.reason == crate::pty_host::wire::CloseReason::ClosedWhenIdle);
    if idle_closed {
        save_snapshot(app, id, &term.snapshot()).await?;
    }
    app.with_run(id, |run| {
        run.hosted.as_mut().unwrap().closed_when_idle = idle_closed;
        run.reattached = true;
        if live || idle_closed {
            run.resume_on_launch = false;
            run.delivery_retries.clear();
        }
        run.running = live;
        run.paused = term.paused();
        run.hibernated = if run.stopped {
            false
        } else if run.running {
            run.paused
        } else {
            idle_closed && run.session.is_some() || run.hibernated
        };
    })?;
    if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(id) {
        queue.clear();
    }
    if live || idle_closed {
        {
            let mut store = app.store.lock().unwrap();
            for task in &mut store.tasks {
                task.run
                    .delivery_retries
                    .retain(|pending| pending.target != id);
            }
        }
        app.root
            .lock()
            .unwrap()
            .run
            .delivery_retries
            .retain(|pending| pending.target != id);
    }
    super::agent_errors::cancel(app, id);
    if live {
        app.review_exits.lock().unwrap().remove(id);
    }
    app.terms.lock().unwrap().insert(id.into(), term.clone());
    app.flush_store().await?;
    if idle_closed {
        sync_idle_snapshot(app, id)?;
        term.acknowledge_exit()?;
        let mut terms = app.terms.lock().unwrap();
        if terms
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, &term))
        {
            terms.remove(id);
        }
    }
    Ok(())
}

fn sync_idle_snapshot(app: &App, id: &str) -> std::result::Result<(), ApiError> {
    let dot = run_cwd(app, id)?.join(".treadle");
    let shared = id != ROOT && app.task(id)?.workspace.is_some();
    std::fs::File::open(dot.join(snapshot_name(id, shared)))
        .and_then(|file| file.sync_all())
        .map_err(anyhow::Error::from)?;
    std::fs::File::open(dot)
        .and_then(|directory| directory.sync_all())
        .map_err(anyhow::Error::from)?;
    Ok(())
}

fn check_conversation(
    session: &Option<Session>,
    info: &crate::pty_host::runtime::Info,
) -> std::result::Result<(), ApiError> {
    if let (Some(known), Some(observed)) = (session, &info.conversation) {
        if observed.agent != format!("{:?}", known.agent) || observed.session != known.id {
            return Err(conflict(
                "host conversation differs from the known session; do not restart",
            ));
        }
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct ResumeFailure {
    terminal: Option<Weak<Terminal>>,
    hook: HookState,
    reason: String,
}

pub(super) fn resume_failure(app: &App, id: &str) -> Option<String> {
    let saved = app
        .recent_tells
        .lock()
        .unwrap()
        .get(id)?
        .iter()
        .rev()
        .find_map(|tell| tell.resume_failure.clone())?;
    let term = app.term(id);
    let hook = app.agent_states.lock().unwrap().get(id).copied();
    let busy = term.as_ref().is_some_and(|term| {
        app.blocking_prompt(id, term).is_none()
            && app.busy_indicator(app.run_agent(id), &term.observed_screen().lines)
    });
    let same_terminal = match (&saved.terminal, &term) {
        (Some(saved), Some(term)) => saved.ptr_eq(&Arc::downgrade(term)),
        (None, None) => true,
        _ => false,
    };
    let same_hook = hook == Some(saved.hook);
    let exited = term.as_ref().is_some_and(|term| term.exit_code().is_some());
    if !same_terminal || !same_hook || busy || exited {
        if let Some(tells) = app.recent_tells.lock().unwrap().get_mut(id) {
            for tell in tells {
                tell.resume_failure = None;
            }
        }
        if same_terminal && same_hook && busy {
            app.agent_states
                .lock()
                .unwrap()
                .insert(id.into(), HookState::new(AgentState::Working, now_ms()));
        }
        return None;
    }
    Some(saved.reason)
}

pub(super) fn load_snapshot(app: &App, id: &str, cwd: &Path, shared: bool) {
    let dot = cwd.join(".treadle");
    let bytes = std::fs::read(dot.join(snapshot_name(id, shared)));
    if let Ok(bytes) = bytes {
        match Snapshot::decode(&bytes) {
            Ok(snapshot) => {
                app.snapshots
                    .lock()
                    .unwrap()
                    .insert(id.into(), snapshot.sanitized());
            }
            Err(e) => eprintln!("treadle: {id}: {e}"),
        }
    }
}

pub(super) async fn save_snapshot(
    app: &App,
    id: &str,
    snapshot: &Snapshot,
) -> std::result::Result<(), ApiError> {
    let snapshot = snapshot.sanitized();
    let dot = run_cwd(app, id)?.join(".treadle");
    tokio::fs::create_dir_all(&dot)
        .await
        .map_err(anyhow::Error::from)?;
    let shared = id != ROOT && app.task(id)?.workspace.is_some();
    let name = snapshot_name(id, shared);
    let temp = dot.join(format!("{name}.tmp"));
    tokio::fs::write(&temp, snapshot.encode())
        .await
        .map_err(anyhow::Error::from)?;
    tokio::fs::rename(temp, dot.join(name))
        .await
        .map_err(anyhow::Error::from)?;
    app.snapshots
        .lock()
        .unwrap()
        .insert(id.into(), snapshot.clone());
    Ok(())
}

pub(super) async fn preserve_running(app: &Shared) {
    app.shutting_down
        .store(true, std::sync::atomic::Ordering::Relaxed);
    checkpoint(app, true).await;
    let mut ids: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .map(|task| task.id.clone())
        .collect();
    ids.push(ROOT.into());
    ids.extend(app.terms.lock().unwrap().keys().cloned());
    ids.sort();
    ids.dedup();
    let shells: Vec<_> = app
        .shells
        .lock()
        .unwrap()
        .live
        .values()
        .map(|s| s.term.clone())
        .collect();
    let agents = futures_util::future::join_all(ids.iter().map(|id| async move {
        let guard = app.lifecycle(id).lock_owned().await;
        let app = app.clone();
        let id = id.clone();
        let executor = tokio::runtime::Handle::current();
        crate::pty::Host::blocking(move || {
            executor.block_on(async move {
                let _guard = guard;
                let id = &id;
                let app = &app;
                if let Some(term) = app.term(id).filter(|term| term.exit_code().is_none()) {
                    let _ = term.resume();
                    if let Err(e) = save_snapshot(app, id, &term.snapshot()).await {
                        eprintln!("treadle: {id}: snapshot: {}", e.1);
                    }
                    let _ = app.with_run(id, |run| {
                        run.hibernated = run.session.is_some();
                        run.paused = false;
                    });
                    term.stop().await;
                    term.kill_and_wait().await;
                    let _ = app.with_run(id, |run| run.running = false);
                }
            })
        })
        .await;
    }));
    tokio::join!(
        agents,
        futures_util::future::join_all(shells.iter().map(|t| t.kill_and_wait()))
    );
}

fn restore_candidates(app: &App) -> Vec<String> {
    let eligible = |run: &RunRecord| {
        run.hibernated
            && run.resume_on_launch
            && !run.stopped
            && run
                .session
                .as_ref()
                .is_some_and(|session| session.agent != Agent::Shell)
    };
    let store = app.store.lock().unwrap();
    let mut queue: Vec<_> = store
        .tasks
        .iter()
        .filter(|task| {
            eligible(&task.run)
                && !task.settled
                && task.worktree.is_some()
                && !task.review_of.as_ref().is_some_and(|target| {
                    store
                        .tasks
                        .iter()
                        .find(|t| &t.id == target)
                        .and_then(|t| t.review.as_ref())
                        .is_some_and(|verdict| {
                            verdict.reviewer == task.id && verdict.finished_at.is_some()
                        })
                })
        })
        .map(|task| {
            (
                task.id.clone(),
                task.run
                    .last_progress_at
                    .or(task.dispatched_at)
                    .unwrap_or(task.created_at),
            )
        })
        .collect();
    let root = app.root.lock().unwrap();
    if eligible(&root.run) {
        queue.push((
            ROOT.into(),
            root.run
                .last_progress_at
                .or(root.dispatched_at)
                .unwrap_or(0),
        ));
    }
    queue.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    queue.into_iter().map(|(id, _)| id).collect()
}

async fn restore_queue<F, Fut>(ids: Vec<String>, restore: F)
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    futures_util::stream::iter(ids)
        .for_each_concurrent(2, restore)
        .await;
}

pub(super) async fn restore_on_start(app: Shared) {
    if let Err(error) = reconcile_hosts(&app).await {
        eprintln!("treadle: host reconciliation: {}", error.1);
        return;
    }
    let ids = restore_candidates(&app)
        .into_iter()
        .filter(|id| super::agent_errors::attachment_failure(&app, id).is_none())
        .collect();
    restore_queue(ids, |id| {
        let app = app.clone();
        async move {
            if let Err(error) = restore_one(&app, &id).await {
                eprintln!("treadle: restore {id}: {}", error.1);
            }
        }
    })
    .await;
}

pub(super) async fn restore_one(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let _guard = app.lifecycle(id).lock_owned().await;
    let result = restore_locked(app, id).await;
    if result.is_err() {
        super::review::reviewer_failed(app, id);
    }
    result
}

/// Caller holds the owner and task lifecycle locks; resume the saved conversation.
pub(super) async fn resume_crashed_locked(
    app: &Shared,
    id: &str,
) -> std::result::Result<(), ApiError> {
    let run = app.run(id)?;
    if run.stopped || run.hibernated || run.paused || input_blocked(app, id)? {
        return Err(conflict("agent was stopped or saved"));
    }
    let term = app.term(id).ok_or_else(|| not_found("terminal"))?;
    if term.stop_requested() || !term.exit_code().is_some_and(|code| code != 0) {
        return Err(conflict("agent did not crash"));
    }
    let session = run
        .session
        .ok_or_else(|| conflict("No saved conversation is available to resume"))?;
    spawn_run_with(
        app,
        id,
        session.agent,
        run.launch_args,
        Some(session),
        true,
        false,
    )
    .await?;
    app.with_run(id, |run| run.wakes += 1)?;
    Ok(())
}

async fn restore_locked(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    reconcile_agent(app, id).await?;
    let run = app.run(id)?;
    if run
        .hosted
        .as_ref()
        .is_some_and(|host| host.closed_when_idle)
        || app.term(id).is_some_and(|term| term.exit_code().is_none())
    {
        return Ok(());
    }
    if run.resume_on_launch {
        let request = tell::Request {
            sender: None,
            text: "Treadle restarted; continue your current step.".into(),
            now: false,
            timeout: 20,
        };
        let result = tell::deliver_locked(
            app,
            id,
            &request,
            tokio::time::Instant::now() + Duration::from_secs(request.timeout),
            true,
        )
        .await;
        app.with_run(id, |run| run.resume_on_launch = false)?;
        let report = match result {
            Ok(report) => report,
            Err(error) if app.term(id).is_none_or(|term| term.exit_code().is_some()) => {
                return Err(conflict(format!("Resume message not sent: {error}")));
            }
            Err(error) => tell::Report::failed(error.to_string()),
        };

        tell::remember(app, id, &request, &report);
        if report.state == DeliveryState::Failed {
            super::merges::delivery::failed(
                app,
                id,
                id,
                &request,
                crate::model::DeliveryPurpose::Message,
                &report,
            )
            .map_err(anyhow::Error::from)?;
            return Ok(());
        }
        if matches!(
            report.state,
            DeliveryState::Delivered
                | DeliveryState::Steered
                | DeliveryState::Queued
                | DeliveryState::Held
        ) {
            return Ok(());
        }
        let reason = format!(
            "Resume message not sent: {}",
            report
                .reason
                .as_deref()
                .unwrap_or("delivery was not verified")
        );
        let hook = HookState::new(AgentState::Waiting, now_ms());
        app.agent_states.lock().unwrap().insert(id.into(), hook);
        if let Some(tell) = app
            .recent_tells
            .lock()
            .unwrap()
            .get_mut(id)
            .and_then(|tells| tells.last_mut())
        {
            tell.resume_failure = Some(ResumeFailure {
                terminal: app.term(id).as_ref().map(Arc::downgrade),
                hook,
                reason: reason.clone(),
            });
        }
        return Err(conflict(reason));
    }
    if !run.hibernated
        || run.paused
        || run.stopped
        || input_blocked(app, id)?
        || app.config.lock().unwrap().hibernate != Hibernate::Pause
    {
        return Ok(());
    }
    let session = run
        .session
        .ok_or_else(|| conflict("session id is unknown"))?;
    let agent = session.agent;
    spawn_run_with(app, id, agent, run.launch_args, Some(session), true, true).await?;
    let term = app.term(id).ok_or_else(|| not_found("terminal"))?;
    let deadline = now_ms() + 20_000;
    loop {
        if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed)
            || term.exit_code().is_some()
            || now_ms() >= deadline
        {
            break;
        }
        let lines = term.tail(16);
        if term.has_live_screen() && app.blocking_prompt(id, &term).is_some() {
            return Ok(());
        }
        if term.has_live_screen()
            && term.quiet_for(now_ms(), 1500)
            && !app.busy_indicator(Some(agent), &lines)
        {
            if let Err(error) = term.pause() {
                eprintln!("treadle: restore {id}: pause: {error}");
                break;
            }
            app.with_run(id, |run| {
                run.paused = true;
                run.hibernated = true;
            })?;
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    term.stop().await;
    term.kill_and_wait().await;
    app.terms.lock().unwrap().remove(id);
    app.with_run(id, |run| {
        run.running = false;
        run.paused = false;
        run.hibernated = true;
    })?;
    Err(conflict(
        "resume exited, timed out, or shutdown began; kept the saved screen",
    ))
}

// ---------- terminal websocket ----------

#[cfg(test)]
mod tests {
    use super::super::input::{ScreenQuery, get_screen, socket_input};
    use super::super::lifecycle::{hibernate_task, kill};
    use super::super::views::task_view;
    use super::super::{ROOT, finish_stops};
    use super::{
        load_snapshot, preserve_running, restore_candidates, restore_one, restore_queue,
        save_snapshot,
    };

    #[tokio::test]
    async fn hosted_live_restore_keeps_pid_session_run_grid_and_never_types_a_restart_nudge() {
        let dir = TestDir::new();
        let app = restore_fixture(
            &dir,
            "#!/bin/sh\nprintf READY\nwhile IFS= read -r line; do printf 'INPUT:%s' \"$line\"; done\n",
        );
        super::spawn_run_with(
            &app,
            "t1",
            Agent::Claude,
            vec![],
            app.run("t1").unwrap().session,
            true,
            true,
        )
        .await
        .unwrap();
        let term = app.term("t1").unwrap();
        let pid = term.pid();
        let run = app.run("t1").unwrap();
        let before = term.hosted_info().unwrap();
        term.pause().unwrap();
        app.terms.lock().unwrap().clear();
        app.with_run("t1", |run| {
            run.after_restart();
            run.resume_on_launch = true;
        })
        .unwrap();
        super::restore_on_start(app.clone()).await;
        let attached = app.term("t1").unwrap();
        assert_eq!(attached.pid(), pid);
        assert!(attached.paused());
        let after = attached.hosted_info().unwrap();
        assert_eq!(after.target, before.target);
        assert_eq!(after.generation, before.generation);
        assert_eq!(after.grid, before.grid);
        let restored = app.run("t1").unwrap();
        assert_eq!(restored.started_at, run.started_at);
        assert_eq!(restored.session, run.session);
        assert!(!restored.resume_on_launch);
        assert_eq!(restored.wakes, 0);
        attached.kill_and_wait().await;
    }

    #[tokio::test]
    async fn uncertain_host_creation_blocks_cold_restore_and_new_dispatch() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexec sleep 30\n");
        let host = app.pty_host().unwrap();
        let binding = super::super::dispatch::host_binding(&host).unwrap();
        app.with_run("t1", |run| {
            run.hosted = Some(binding);
            run.resume_on_launch = true;
        })
        .unwrap();
        assert!(super::restore_one(&app, "t1").await.is_err());
        assert!(
            super::spawn_run_with(
                &app,
                "t1",
                Agent::Claude,
                vec![],
                app.run("t1").unwrap().session,
                true,
                true
            )
            .await
            .is_err()
        );
        assert!(host.list().unwrap().is_empty());
        assert!(app.term("t1").is_none());
    }

    #[tokio::test]
    async fn mismatched_host_owner_or_conversation_never_launches_and_old_callbacks_cannot_end_a_new_run()
     {
        use crate::pty::{Host, Spawn};
        use crate::pty_host::{
            runtime,
            wire::{Conversation, Id, TerminalKind},
        };
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexec sleep 30\n");
        let host: std::sync::Arc<Host> = app.pty_host().unwrap();
        for wrong_owner in [true, false] {
            let mut binding = super::super::dispatch::host_binding(&host).unwrap();
            let info = host
                .create_info(
                    Id::new(binding.nonce.clone()).unwrap(),
                    TerminalKind::Agent,
                    app.host_owner(if wrong_owner {
                        "another-workspace"
                    } else {
                        "t1"
                    })
                    .unwrap(),
                    Spawn {
                        program: "/bin/sh",
                        args: &["-c".into(), "exec sleep 30".into()],
                        cwd: &dir.0,
                        env: &[],
                        cols: 91,
                        rows: 27,
                    },
                    &app.terminal_settings.read().unwrap(),
                )
                .unwrap();
            binding.target = Some((
                info.target.terminal.as_str().into(),
                info.target.run.as_str().into(),
            ));
            host.request(crate::pty_host::wire::Command::BindSession {
                target: info.target.clone(),
                conversation: Conversation {
                    agent: "Claude".into(),
                    session: "foreign-conversation".into(),
                },
            })
            .unwrap();
            let nonce = binding.nonce.clone();
            app.with_run("t1", |run| run.hosted = Some(binding))
                .unwrap();
            assert!(super::reconcile_agent(&app, "t1").await.is_err());
            assert!(app.term("t1").is_none());
            assert_eq!(
                host.list()
                    .unwrap()
                    .iter()
                    .filter(|i| i.exit.is_none())
                    .count(),
                1
            );
            let old_callback = super::super::dispatch::agent_exit(&app, "t1", nonce);
            app.with_run("t1", |run| {
                run.hosted.as_mut().unwrap().nonce = runtime::new_id().unwrap().as_str().into();
                run.running = true;
            })
            .unwrap();
            old_callback(7);
            assert!(app.run("t1").unwrap().running);
            assert!(app.task("t1").unwrap().exit_code.is_none());
            host.reattach(info, app.terminal_settings.clone(), |_| {})
                .unwrap()
                .kill_owned()
                .await
                .unwrap();
        }
    }
    use crate::config::Hibernate;
    use crate::interaction;
    use crate::model::{Agent, Session, TaskStatus};
    use crate::review;
    use crate::snapshot::Snapshot;
    use axum::Json;
    use axum::extract::{Path as UrlPath, Query, State};
    use std::path::PathBuf;
    use std::time::Duration;

    use super::super::test_support::{TestDir, app, restore_fixture, task, test_terminal};

    #[tokio::test]
    async fn rejected_agent_launch_is_durable_and_can_be_dispatched_or_woken_again() {
        use crate::pty::Spawn;
        use crate::pty_host::wire::{Command, TerminalKind};
        for id in ["t1", ROOT] {
            for resume in [false, true] {
                let dir = TestDir::new();
                let app = restore_fixture(&dir, "#!/bin/sh\nprintf READY\nexec sleep 30\n");
                app.git.store(false, std::sync::atomic::Ordering::Relaxed);
                if id == ROOT {
                    let mut root = app.root.lock().unwrap();
                    root.agent = Some(Agent::Claude);
                    root.dispatched_at = Some(1);
                    root.run = app.run("t1").unwrap();
                    app.store.lock().unwrap().tasks.clear();
                }
                let host = app.pty_host().unwrap();
                let guard = host
                    .create(
                        TerminalKind::Shell,
                        app.host_owner("guard").unwrap(),
                        Spawn {
                            program: "/bin/sh",
                            args: &["-c".into(), "exec sleep 30".into()],
                            cwd: &dir.0,
                            env: &[],
                            cols: 91,
                            rows: 27,
                        },
                        app.terminal_settings.clone(),
                        |_| {},
                    )
                    .unwrap();
                host.request(Command::RetireWhenEmpty).unwrap();
                let session = app.run(id).unwrap().session;
                let error = super::spawn_run_with(
                    &app,
                    id,
                    Agent::Claude,
                    vec![],
                    session.clone(),
                    resume,
                    true,
                )
                .await
                .unwrap_err();
                assert!(error.1.contains("host"), "{}", error.1);
                let failed = app.run(id).unwrap();
                assert!(failed.hosted.is_none());
                assert!(!failed.running && !failed.paused);
                assert_eq!(failed.hibernated, resume);
                if resume {
                    assert_eq!(failed.session, session);
                }
                let saved = if id == ROOT {
                    serde_json::from_slice::<super::super::RootRecord>(
                        &std::fs::read(app.dot.join("root.json")).unwrap(),
                    )
                    .unwrap()
                    .run
                } else {
                    serde_json::from_slice::<crate::model::Store>(
                        &std::fs::read(&app.state_file).unwrap(),
                    )
                    .unwrap()
                    .tasks
                    .remove(0)
                    .run
                };
                assert!(saved.hosted.is_none());
                assert!(!saved.running);
                assert_eq!(saved.hibernated, resume);
                assert_eq!(host.list().unwrap().len(), 1);
                super::reconcile_hosts(&app).await.unwrap();
                *app.shells.lock().unwrap() = Default::default();
                if resume {
                    super::super::lifecycle::wake_locked(&app, id)
                        .await
                        .unwrap();
                    assert_eq!(app.run(id).unwrap().session, session);
                } else {
                    super::spawn_run_with(&app, id, Agent::Claude, vec![], None, false, true)
                        .await
                        .unwrap();
                }
                assert!(app.run(id).unwrap().running);
                assert_eq!(app.pty_host().unwrap().list().unwrap().len(), 1);
                kill(State(app.clone()), UrlPath(id.into())).await.unwrap();
                finish_stops(&app).await;
                assert!(guard.pid().is_some());
                guard.kill_owned().await.unwrap();
                guard.acknowledge_exit().unwrap();
            }
        }
    }

    #[tokio::test]
    async fn project_open_isolates_uncertain_agents_and_reconciles_other_live_runs() {
        use crate::pty::Spawn;
        use crate::pty_host::wire::{Id, TerminalKind};
        for uncertain in ["t2", ROOT] {
            let mut dir = TestDir::new();
            dir.0 = dir.0.canonicalize().unwrap();
            let app = restore_fixture(&dir, "#!/bin/sh\nprintf READY\nexec sleep 30\n");
            app.git.store(false, std::sync::atomic::Ordering::Relaxed);
            super::spawn_run_with(
                &app,
                "t1",
                Agent::Claude,
                vec![],
                app.run("t1").unwrap().session,
                true,
                true,
            )
            .await
            .unwrap();
            let original = app.term("t1").unwrap();
            let host = app.pty_host().unwrap();
            let binding = super::super::dispatch::host_binding(&host).unwrap();
            let nonce = binding.nonce.clone();
            let mut pending = app.task("t1").unwrap();
            pending.id = uncertain.into();
            pending.run.session.as_mut().unwrap().id = "pending-session".into();
            pending.run.hosted = Some(binding);
            pending.run.resume_on_launch = true;
            if uncertain == ROOT {
                let mut root = app.root.lock().unwrap();
                root.agent = Some(Agent::Claude);
                root.dispatched_at = Some(1);
                root.run = pending.run;
                app.persist_root(&root);
            } else {
                app.store.lock().unwrap().tasks.push(pending);
            }
            app.persist(&app.store.lock().unwrap());
            app.flush_store().await.unwrap();
            let (opened, _router) = super::super::open_project_with_config(
                &dir.0,
                Default::default(),
                app.global_config_file.clone(),
            )
            .await
            .unwrap();
            assert_eq!(opened.term("t1").unwrap().pid(), original.pid());
            assert!(opened.term(uncertain).is_none());
            let view = task_view(&opened, uncertain).unwrap();
            assert_eq!(view.workspace_status.key, "agent_error");
            assert!(view.workspace_status.needs_you());
            assert!(
                view.workspace_status
                    .detail
                    .contains("creation outcome uncertain")
            );
            assert!(
                super::super::agent_errors::report_note(&opened, uncertain)
                    .unwrap()
                    .contains("Host attachment failed")
            );
            super::restore_on_start(opened.clone()).await;
            assert_eq!(host.list().unwrap().len(), 1);
            assert_eq!(original.input_generation(), 0);
            assert_eq!(opened.run(uncertain).unwrap().hosted.unwrap().nonce, nonce);
            host.create_info(
                Id::new(nonce).unwrap(),
                TerminalKind::Agent,
                opened.host_owner(uncertain).unwrap(),
                Spawn {
                    program: "/bin/sh",
                    args: &["-c".into(), "printf RECOVERED; exec sleep 30".into()],
                    cwd: &dir.0,
                    env: &[],
                    cols: 91,
                    rows: 27,
                },
                &opened.terminal_settings.read().unwrap(),
            )
            .unwrap();
            super::reconcile_agent(&opened, uncertain).await.unwrap();
            assert!(super::super::agent_errors::attachment_failure(&opened, uncertain).is_none());
            assert!(super::super::agent_errors::row(&opened, uncertain).is_none());
            for id in ["t1", uncertain] {
                kill(State(opened.clone()), UrlPath(id.into()))
                    .await
                    .unwrap();
            }
            finish_stops(&opened).await;
        }
    }

    #[tokio::test]
    async fn shell_profiles_spill_history_and_reattach_without_becoming_agent_memory_only_terminals()
     {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexec sleep 30\n");
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        app.terminal_settings.write().unwrap().scrollback_lines = 2;
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Shell);
            task.run = crate::model::RunRecord::default();
            Ok(())
        })
        .unwrap();
        super::spawn_run_with(&app, "t1", Agent::Shell, vec!["-c".into(),
            "stty -echo; read go; i=0; while [ $i -lt 300 ]; do printf 'row-%04d-xxxxxxxxxxxx\\r\\n' $i; i=$((i+1)); done; printf LATEST; exec sleep 30".into()],
            None, false, true).await.unwrap();
        let original = app.term("t1").unwrap();
        original.typed_input(b"go\r").unwrap();
        crate::test_wait::timeout(async {
            while !original.lines(10).join("\n").contains("LATEST")
                || original.hosted_info().unwrap().disk_history_bytes == 0
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let info = original.hosted_info().unwrap();
        assert_eq!(info.kind, crate::pty_host::wire::TerminalKind::Shell);
        assert!(info.disk_history_bytes > 0);
        app.terms.lock().unwrap().clear();
        app.with_run("t1", |run| run.after_restart()).unwrap();
        super::reconcile_agent(&app, "t1").await.unwrap();
        let attached = app.term("t1").unwrap();
        assert_eq!(attached.pid(), original.pid());
        assert_eq!(attached.input_generation(), 1);
        let archive = app
            .pty_host()
            .unwrap()
            .manifest
            .directory
            .join(format!("{}.history.zst", info.target.terminal.as_str()));
        assert!(archive.is_file());
        kill(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        finish_stops(&app).await;
        assert!(!archive.exists());
    }

    #[tokio::test]
    async fn live_host_reconciliation_is_observation_only_for_every_agent_role_and_activity() {
        use crate::pty::{Host, Spawn};
        use crate::pty_host::wire::{Id, TerminalKind};
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexec sleep 30\n");
        app.store.lock().unwrap().tasks.clear();
        let host: std::sync::Arc<Host> = app.pty_host().unwrap();
        let mut live = Vec::new();
        for (index, activity) in ["busy", "idle", "paused", "compacting", "blocked", "manual"]
            .into_iter()
            .enumerate()
        {
            for role in ["root", "owner", "guest", "reviewer"] {
                let id = if role == "root" {
                    ROOT.into()
                } else {
                    format!("{role}{index}")
                };
                let mut record = task();
                record.id = id.clone();
                record.worktree = Some(dir.0.clone());
                record.agent = Some(Agent::Claude);
                record.dispatched_at = Some(1);
                record.manual = activity == "manual";
                record.workspace = matches!(role, "guest" | "reviewer").then(|| ROOT.into());
                record.review_of = (role == "reviewer").then(|| format!("owner{index}"));
                record.run.session = Some(Session {
                    agent: Agent::Claude,
                    id: format!("conversation-{id}"),
                });
                record.run.running = true;
                record.run.resume_on_launch = true;
                record.run.started_at = Some(1);
                if id == ROOT {
                    let mut root = app.root.lock().unwrap();
                    root.run = record.run;
                    root.agent = Some(Agent::Claude);
                } else {
                    app.store.lock().unwrap().tasks.push(record);
                }
                let mut binding = super::super::dispatch::host_binding(&host).unwrap();
                let info = host
                    .create_info(
                        Id::new(binding.nonce.clone()).unwrap(),
                        TerminalKind::Agent,
                        app.host_owner(&id).unwrap(),
                        Spawn {
                            program: "/bin/sh",
                            args: &["-c".into(), format!("printf '{activity}'; exec sleep 30")],
                            cwd: &dir.0,
                            env: &[],
                            cols: 91,
                            rows: 27,
                        },
                        &app.terminal_settings.read().unwrap(),
                    )
                    .unwrap();
                binding.target = Some((
                    info.target.terminal.as_str().into(),
                    info.target.run.as_str().into(),
                ));
                app.with_run(&id, |run| run.hosted = Some(binding)).unwrap();
                let term = host
                    .reattach(info, app.terminal_settings.clone(), |_| {})
                    .unwrap();
                term.bind_known_session(&app.run(&id).unwrap()).unwrap();
                if activity == "paused" {
                    term.pause().unwrap();
                }
                if activity == "compacting" {
                    app.compacting.lock().unwrap().insert(id.clone());
                }
                app.with_run(&id, |run| run.after_restart()).unwrap();
                // Root is reused for each activity, so reconcile that incarnation before replacing it.
                if id == ROOT {
                    super::reconcile_agent(&app, &id).await.unwrap();
                    assert_eq!(app.term(&id).unwrap().pid(), term.pid());
                    assert_eq!(app.term(&id).unwrap().input_generation(), 0);
                    assert_eq!(app.term(&id).unwrap().paused(), activity == "paused");
                    app.term(&id).unwrap().kill_owned().await.unwrap();
                    app.terms.lock().unwrap().remove(&id);
                } else {
                    live.push((id, term));
                }
            }
        }
        super::reconcile_hosts(&app).await.unwrap();
        for (id, old) in live {
            let term = app.term(&id).unwrap();
            assert_eq!(term.pid(), old.pid());
            assert_eq!(
                term.hosted_info().unwrap().target,
                old.hosted_info().unwrap().target
            );
            assert_eq!(term.input_generation(), 0);
            assert_eq!(term.paused(), id.ends_with('2'));
            assert!(!app.run(&id).unwrap().resume_on_launch);
            assert!(app.run(&id).unwrap().reattached);
            term.kill_owned().await.unwrap();
        }
        drop(host);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn orphan_idle_receipt_requires_explicit_same_conversation_wake_even_when_paused() {
        use crate::pty::{Host, Spawn};
        use crate::pty_host::{discovery, runtime, server::Server, wire::*};
        for (paused, natural_exit) in [(false, false), (true, false), (false, true)] {
            let dir = TestDir::new();
            let app = restore_fixture(&dir, "#!/bin/sh\nprintf WOKEN\nexec sleep 30\n");
            let identity = HostIdentity {
                machine: runtime::new_id().unwrap(),
                host: runtime::new_id().unwrap(),
            };
            let runtime = runtime::Runtime::for_test(
                identity,
                &dir.0.join("host"),
                if natural_exit {
                    Duration::from_secs(30)
                } else {
                    Duration::from_millis(50)
                },
            )
            .unwrap();
            runtime::private_write(&runtime.directory, "credential", |file| {
                use std::io::Write;
                file.write_all(discovery::credential()?.expose().as_bytes())?;
                Ok(())
            })
            .unwrap();
            let server = Server::bind(runtime.clone()).unwrap();
            let serving = tokio::spawn({
                let server = server.clone();
                async move { server.serve().await }
            });
            let host = Host::shared(discovery::read_manifest(&runtime.directory).unwrap()).unwrap();
            let mut binding = super::super::dispatch::host_binding(&host).unwrap();
            let info = host
                .create_info(
                    Id::new(binding.nonce.clone()).unwrap(),
                    TerminalKind::Agent,
                    app.host_owner("t1").unwrap(),
                    Spawn {
                        program: "/bin/sh",
                        args: &[
                            "-c".into(),
                            if natural_exit {
                                "printf SAVED; sleep 0.1; exit 7"
                            } else {
                                "printf SAVED; exec sleep 30"
                            }
                            .into(),
                        ],
                        cwd: &dir.0,
                        env: &[],
                        cols: 91,
                        rows: 27,
                    },
                    &app.terminal_settings.read().unwrap(),
                )
                .unwrap();
            let target = info.target.clone();
            let pid = info.pid;
            binding.target = Some((target.terminal.as_str().into(), target.run.as_str().into()));
            app.with_run("t1", |run| {
                run.hosted = Some(binding);
                run.running = true;
                run.resume_on_launch = !natural_exit;
            })
            .unwrap();
            let term = host
                .reattach(info, app.terminal_settings.clone(), |_| {})
                .unwrap();
            term.bind_known_session(&app.run("t1").unwrap()).unwrap();
            crate::test_wait::timeout(async {
                while !term.lines(10).join("\n").contains("SAVED") {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            if paused {
                term.pause().unwrap();
            }
            drop(term);
            drop(host);
            crate::test_wait::timeout(async {
                while runtime.list()[0].exit.is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            app.with_run("t1", |run| run.after_restart()).unwrap();
            super::restore_on_start(app.clone()).await;
            let run = app.run("t1").unwrap();
            assert!(run.hibernated && !run.paused && !run.resume_on_launch);
            if natural_exit {
                assert_eq!(app.term("t1").unwrap().input_generation(), 0);
                assert!(!run.hosted.unwrap().closed_when_idle);
                assert_eq!(app.term("t1").unwrap().exit_code(), Some(7));
                super::restore_one(&app, "t1").await.unwrap();
                assert!(app.term("t1").unwrap().paused());
            } else {
                assert!(run.hosted.unwrap().closed_when_idle);
                assert!(app.term("t1").is_none());
                assert!(runtime.list().is_empty());
                let manifest = discovery::read_manifest(&runtime.directory).unwrap();
                let receipt = crate::pty_host::generation::receipt(&manifest, &target).unwrap();
                assert_eq!(receipt.generation, 0);
                let name = format!("reconciled-{}.json", target.terminal.as_str());
                let mut foreign = receipt.clone();
                foreign.owner.workspace = Id::new("foreign").unwrap();
                runtime::private_write(&runtime.directory, &name, |file| {
                    serde_json::to_writer(file, &foreign)?;
                    Ok(())
                })
                .unwrap();
                assert!(super::reconcile_agent(&app, "t1").await.is_err());
                assert!(app.term("t1").is_none());
                runtime::private_write(&runtime.directory, &name, |file| {
                    serde_json::to_writer(file, &receipt)?;
                    Ok(())
                })
                .unwrap();
                super::reconcile_agent(&app, "t1").await.unwrap();
                assert!(
                    app.snapshots.lock().unwrap()["t1"]
                        .lines(10)
                        .join("\n")
                        .contains("SAVED")
                );
                super::super::lifecycle::wake_locked(&app, "t1")
                    .await
                    .unwrap();
            }
            assert_ne!(app.term("t1").unwrap().pid(), Some(pid));
            assert_eq!(app.run("t1").unwrap().session.unwrap().id, "saved-session");
            assert_ne!(
                app.term("t1").unwrap().hosted_info().unwrap().target,
                target
            );
            app.term("t1").unwrap().kill_owned().await.unwrap();
            runtime.shutdown().await.unwrap();
            serving.abort();
        }
    }

    #[test]
    fn one_snapshot_file_restores_the_native_model_and_retained_history() {
        let dir = TestDir::new();
        let app = app();
        let dot = dir.0.join(".treadle");
        std::fs::create_dir_all(&dot).unwrap();
        let mut snapshot = Snapshot::new(30, 3, b"retained\r\nretained\r\nlatest\x1b[?2004h");
        snapshot.history = vec!["retained paint".into()];
        std::fs::write(dot.join("snapshot.bin"), snapshot.encode()).unwrap();
        load_snapshot(&app, ROOT, &dir.0, false);
        let snapshots = app.snapshots.lock().unwrap();
        assert_eq!(snapshots[ROOT].history, snapshot.history);
        assert!(!snapshots[ROOT].read_screen(100, 0).bracketed_paste);
        assert!(
            snapshots[ROOT]
                .read_screen(100, 100)
                .lines
                .iter()
                .any(|line| line == "retained paint")
        );
    }

    #[test]
    fn resume_candidates_include_all_busy_sessions_and_exclude_finished_reviewers() {
        let app = app();
        let mut tasks: Vec<_> = (1..=12)
            .map(|n| {
                let mut task = task();
                task.id = format!("t{n}");
                task.worktree = Some(PathBuf::from("/tmp/fixture"));
                task.run.hibernated = true;
                task.run.resume_on_launch = true;
                task.run.last_progress_at = Some(n);
                task.run.session = Some(Session {
                    agent: Agent::Claude,
                    id: n.to_string(),
                });
                task
            })
            .collect();
        tasks[11].settled = true;
        tasks[10].run.stopped = true;
        tasks[9].review_of = Some("t1".into());
        tasks[0].review = Some(review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t10".into(),
            state: review::ReviewState::Passed,
            summary: None,
            at_steps: 0,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        tasks[8].workspace = Some(ROOT.into());
        app.store.lock().unwrap().tasks = tasks;
        {
            let mut root = app.root.lock().unwrap();
            root.run.hibernated = true;
            root.run.resume_on_launch = true;
            root.run.last_progress_at = Some(20);
            root.run.session = Some(Session {
                agent: Agent::Codex,
                id: "root".into(),
            });
        }
        assert_eq!(
            restore_candidates(&app),
            ["root", "t9", "t8", "t7", "t6", "t5", "t4", "t3", "t2", "t1"]
        );
        app.config.lock().unwrap().restore_limit = 2;
        assert_eq!(restore_candidates(&app).len(), 10);
        for mode in [Hibernate::Close, Hibernate::Off] {
            app.config.lock().unwrap().hibernate = mode;
            assert_eq!(restore_candidates(&app).len(), 10);
        }
    }

    #[tokio::test]
    async fn restore_queue_has_at_most_two_live_fake_agents() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let completed = AtomicUsize::new(0);
        restore_queue((0..8).map(|n| n.to_string()).collect(), |_| async {
            let count = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(count, Ordering::SeqCst);
            let term = test_terminal().await;
            tokio::time::sleep(Duration::from_millis(40)).await;
            term.kill_and_wait().await;
            active.fetch_sub(1, Ordering::SeqCst);
            completed.fetch_add(1, Ordering::SeqCst);
        })
        .await;
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(completed.load(Ordering::SeqCst), 8);
    }

    #[cfg(unix)]
    fn resume_fixture(dir: &TestDir, agent: Agent, mode: &str) -> super::Shared {
        let script = format!(
            "#!/bin/sh\nexec /usr/bin/python3 '{}' {} {} '{}'\n",
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/data/message_agent.py")
                .display(),
            crate::agents::agent_name(agent),
            mode,
            dir.0.join("events").display(),
        );
        let app = restore_fixture(dir, &script);
        if agent != Agent::Claude {
            std::fs::rename(
                dir.0.join("claude"),
                dir.0.join(crate::agents::agent_name(agent)),
            )
            .unwrap();
        }
        app.with_task("t1", |task| {
            task.agent = Some(agent);
            task.run.session.as_mut().unwrap().agent = agent;
            Ok(())
        })
        .unwrap();
        app.with_run("t1", |run| run.resume_on_launch = true)
            .unwrap();
        app
    }

    #[cfg(unix)]
    fn resume_events(dir: &TestDir, kind: &str) -> Vec<serde_json::Value> {
        std::fs::read_to_string(dir.0.join("events"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|event| event["event"] == kind)
            .map(|event| event["value"].clone())
            .collect()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_resume_wakes_and_delivers_once_to_ready_composers() {
        for agent in [Agent::Codex, Agent::Claude] {
            let dir = TestDir::new();
            let app = resume_fixture(&dir, agent, "idle");
            super::restore_on_start(app.clone()).await;
            assert_eq!(
                resume_events(&dir, "text"),
                ["Treadle restarted; continue your current step."]
            );
            assert_eq!(resume_events(&dir, "key"), ["\r"]);
            let run = app.run("t1").unwrap();
            assert!(!run.hibernated && !run.resume_on_launch);
            assert_eq!(run.wakes, 1);
            preserve_running(&app).await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_resume_resubmits_an_interrupted_codex_draft_without_retyping() {
        let dir = TestDir::new();
        let app = resume_fixture(&dir, Agent::Codex, "restart_retry");
        restore_one(&app, "t1").await.unwrap();
        assert_eq!(
            resume_events(&dir, "text"),
            ["Treadle restarted; continue your current step."]
        );
        assert_eq!(resume_events(&dir, "key"), ["\r", "\r"]);
        assert!(!app.run("t1").unwrap().resume_on_launch);
        restore_one(&app, "t1").await.unwrap();
        assert_eq!(resume_events(&dir, "text").len(), 1);
        assert_eq!(resume_events(&dir, "key").len(), 2);
        preserve_running(&app).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_resume_never_types_into_blocking_dialogs() {
        for (mode, texts) in [("dialog", 0), ("dialog_after_paste", 1)] {
            let dir = TestDir::new();
            let app = resume_fixture(&dir, Agent::Codex, mode);
            let result = restore_one(&app, "t1").await;
            if mode == "dialog" {
                result.unwrap();
                assert_eq!(app.run("t1").unwrap().delivery_retries.len(), 1);
                assert_eq!(
                    task_view(&app, "t1")
                        .unwrap()
                        .workspace_status
                        .primary_description(),
                    "Retrying message"
                );
                assert!(super::resume_failure(&app, "t1").is_none());
                preserve_running(&app).await;
                continue;
            }
            assert!(result.unwrap_err().1.contains("Resume message not sent"));
            assert_eq!(resume_events(&dir, "text").len(), texts);
            assert!(resume_events(&dir, "key").is_empty());
            assert!(!app.run("t1").unwrap().resume_on_launch);
            assert!(
                super::resume_failure(&app, "t1")
                    .unwrap()
                    .starts_with("Resume message not sent")
            );
            assert_eq!(task_view(&app, "t1").unwrap().status, TaskStatus::Waiting);
            preserve_running(&app).await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_resume_failure_is_also_visible_for_the_root_agent() {
        let dir = TestDir::new();
        let app = resume_fixture(&dir, Agent::Codex, "dialog");
        {
            let mut root = app.root.lock().unwrap();
            root.agent = Some(Agent::Codex);
            root.dispatched_at = Some(1);
            root.run = app.run("t1").unwrap();
        }
        app.store.lock().unwrap().tasks.clear();
        restore_one(&app, ROOT).await.unwrap();
        assert!(resume_events(&dir, "text").is_empty());
        assert_eq!(app.run(ROOT).unwrap().delivery_retries.len(), 1);
        assert!(super::resume_failure(&app, ROOT).is_none());
        let view = task_view(&app, ROOT).unwrap();
        assert_eq!(
            view.workspace_status.primary_description(),
            "Retrying message"
        );
        restore_one(&app, ROOT).await.unwrap();
        assert_eq!(app.run(ROOT).unwrap().delivery_retries.len(), 1);
        preserve_running(&app).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_resume_held_receipt_waits_for_submission_without_retries() {
        let dir = TestDir::new();
        let app = resume_fixture(&dir, Agent::Codex, "restart_recover");
        restore_one(&app, "t1").await.unwrap();
        assert!(!app.run("t1").unwrap().resume_on_launch);
        assert!(app.run("t1").unwrap().delivery_retries.is_empty());
        assert_eq!(
            resume_events(&dir, "text"),
            ["Treadle restarted; continue your current step."]
        );
        assert_eq!(resume_events(&dir, "key"), ["\r", "\r"]);
        assert!(super::resume_failure(&app, "t1").is_none());
        restore_one(&app, "t1").await.unwrap();
        assert_eq!(resume_events(&dir, "text").len(), 1);
        let mut filter = interaction::ViewerInput::default();
        socket_input(&app, "t1", &mut filter, b"\r", false).await;
        crate::test_wait::timeout(async {
            while resume_events(&dir, "key").len() < 3 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(resume_events(&dir, "text").len(), 1);
        preserve_running(&app).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restore_is_bare_pauses_after_render_and_human_input_continues_once() {
        let dir = TestDir::new();
        let app = restore_fixture(
            &dir,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > .treadle/args\nprintf 'Restored composer'\nwhile IFS= read -r text; do printf 'received:%s\\n' \"$text\"; done\n",
        );
        restore_one(&app, "t1").await.unwrap();
        let view = task_view(&app, "t1").unwrap();
        assert!(view.paused && view.has_terminal);
        assert_eq!(view.status, TaskStatus::Hibernated);
        assert_eq!(view.activity_status, TaskStatus::Hibernated);
        assert!(
            view.last_lines
                .iter()
                .any(|line| line.contains("Restored composer"))
        );
        let Json(screen) = get_screen(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(ScreenQuery { lines: None }),
        )
        .await
        .unwrap();
        assert!(screen.to_string().contains("Restored composer"));
        let args = std::fs::read_to_string(app.dot.join("args")).unwrap();
        assert!(args.contains("--resume\nsaved-session"));
        assert!(args.contains("--settings"));
        assert!(!args.contains("append-system-prompt") && !args.contains("TASK.md"));
        let term = app.term("t1").unwrap();
        let mut filter = interaction::ViewerInput::default();
        socket_input(&app, "t1", &mut filter, b"\x1b[I\x1b[?1;2c\x1b[6n", false).await;
        assert!(term.paused());
        assert_eq!(app.run("t1").unwrap().wakes, 0);
        term.resize(100, 30).unwrap();
        assert!(term.paused());
        crate::test_wait::timeout(socket_input(&app, "t1", &mut filter, b"a\r", false))
            .await
            .expect("first human input wakes the restored agent");
        assert!(!term.paused());
        assert_eq!(app.run("t1").unwrap().wakes, 1);
        socket_input(&app, "t1", &mut filter, b"b\r", false).await;
        assert_eq!(
            app.run("t1").unwrap().wakes,
            1,
            "later input must not wake again"
        );
        assert!(
            !app.wake_inputs
                .lock()
                .unwrap()
                .get("t1")
                .is_some_and(|queue| queue.active())
        );
        let _ = kill(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        finish_stops(&app).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_restore_keeps_snapshot_and_trust_dialog_stays_waiting() {
        for trust in [false, true] {
            let dir = TestDir::new();
            let script = if trust {
                "#!/bin/sh\nprintf 'Do you trust this folder?'\nexec sleep 30\n"
            } else {
                "#!/bin/sh\nprintf 'resume unavailable'\nexit 7\n"
            };
            let app = restore_fixture(&dir, script);
            let saved = Snapshot::new(91, 27, b"Saved answer");
            save_snapshot(&app, "t1", &saved).await.unwrap();
            let result = restore_one(&app, "t1").await;
            if trust {
                assert!(result.is_ok());
                assert_eq!(task_view(&app, "t1").unwrap().status, TaskStatus::Waiting);
                assert!(!app.term("t1").unwrap().paused());
                assert!(hibernate_task(&app, "t1", false).await.is_err());
                let _ = kill(State(app.clone()), UrlPath("t1".into()))
                    .await
                    .unwrap();
                finish_stops(&app).await;
            } else {
                assert!(result.is_err());
                assert_eq!(
                    task_view(&app, "t1").unwrap().status,
                    TaskStatus::Hibernated
                );
                assert!(!task_view(&app, "t1").unwrap().paused);
                assert_eq!(
                    app.snapshots.lock().unwrap()["t1"].lines(100),
                    saved.lines(100)
                );
                assert!(app.term("t1").is_none());
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_saves_paused_agents_and_guests_never_borrow_owner_screens() {
        let dir = TestDir::new();
        let app = restore_fixture(
            &dir,
            "#!/bin/sh\nprintf 'Own saved answer'\nexec sleep 30\n",
        );
        app.with_task("t1", |task| {
            task.workspace = Some(ROOT.into());
            Ok(())
        })
        .unwrap();
        let owner = Snapshot::new(91, 27, b"Someone else");
        std::fs::write(app.dot.join("snapshot.bin"), owner.encode()).unwrap();
        load_snapshot(&app, "t1", &dir.0, true);
        assert!(!app.snapshots.lock().unwrap().contains_key("t1"));
        restore_one(&app, "t1").await.unwrap();
        assert!(app.term("t1").unwrap().paused());
        let other = dir.0.join("other");
        std::fs::create_dir(&other).unwrap();
        let mut running = task();
        running.id = "t2".into();
        running.worktree = Some(other.clone());
        running.run.running = true;
        app.store.lock().unwrap().tasks.push(running);
        let running_term = test_terminal().await;
        app.terms.lock().unwrap().insert("t2".into(), running_term);
        crate::test_wait::timeout(preserve_running(&app))
            .await
            .unwrap();
        let saved =
            Snapshot::decode(&std::fs::read(app.dot.join("snapshot-t1.bin")).unwrap()).unwrap();
        assert!(String::from_utf8_lossy(&saved.frame()).contains("Own saved answer"));
        assert_eq!(
            std::fs::read(app.dot.join("snapshot.bin")).unwrap(),
            owner.encode()
        );
        assert!(other.join(".treadle/snapshot.bin").is_file());
        let mut run = app.run("t1").unwrap();
        assert!(run.hibernated && !run.paused && !run.running);
        run.after_restart();
        assert!(run.hibernated && !run.paused);
    }
}

pub(super) fn busy(app: &App, id: &str) -> bool {
    !resting(app, id) && super::views::task_view(app, id).is_ok_and(|view| working(&view))
}

/// `busy` for a view the caller already built.
pub(super) fn busy_view(app: &App, view: &crate::model::TaskView) -> bool {
    !resting(app, &view.id) && working(view)
}

fn resting(app: &App, id: &str) -> bool {
    app.run(id).is_ok_and(|run| run.paused || run.hibernated)
}

fn working(view: &crate::model::TaskView) -> bool {
    view.compacting
        || matches!(
            view.status,
            crate::model::TaskStatus::Working
                | crate::model::TaskStatus::Waiting
                | crate::model::TaskStatus::Starting
                | crate::model::TaskStatus::Stuck
        )
        || matches!(
            view.activity_status,
            crate::model::TaskStatus::Working
                | crate::model::TaskStatus::Waiting
                | crate::model::TaskStatus::Starting
                | crate::model::TaskStatus::Stuck
        )
}

async fn checkpoint(app: &Shared, hibernate: bool) {
    if crate::pty::Host::in_blocking_pool() {
        return checkpoint_blocking(&app, hibernate).await;
    }
    let app = app.clone();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(checkpoint_blocking(&app, hibernate)))
        .await
}

async fn checkpoint_blocking(app: &Shared, hibernate: bool) {
    let _guard = app.snapshot_persistence.lock().await;
    super::shells::checkpoint(app).await;
    let terms: Vec<_> = app
        .terms
        .lock()
        .unwrap()
        .iter()
        .map(|(id, term)| (id.clone(), term.clone()))
        .collect();
    for (id, term) in terms {
        if term.exit_code().is_some() {
            continue;
        }
        let resume = busy(app, &id);
        if let Err(error) = save_snapshot(app, &id, &term.snapshot()).await {
            eprintln!("treadle: checkpoint {id}: {}", error.1);
        }
        let _ = app.with_run(&id, |run| {
            run.resume_on_launch = resume;
            if hibernate {
                run.hibernated = run.session.is_some();
                run.paused = false;
            }
        });
    }
    if let Err(error) = app.flush_store().await {
        eprintln!("treadle: checkpoint state: {}", error.1);
    }
}

pub(super) async fn checkpoint_terminals(app: Shared) {
    let mut last = std::time::Instant::now();
    let mut previous = std::collections::HashMap::new();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let ids: Vec<_> = app.terms.lock().unwrap().keys().cloned().collect();
        let mut became_idle = false;
        let observations = {
            let app = app.clone();
            let ids = ids.clone();
            crate::pty::Host::blocking(move || {
                crate::pty::Host::observing(|| {
                    ids.into_iter()
                        .map(|id| {
                            let current = busy(&app, &id);
                            (id, current)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .await
        };
        for (id, current) in observations {
            if previous.insert(id, current) == Some(true) && !current {
                became_idle = true;
            }
        }
        previous.retain(|id, _| ids.contains(id));
        if became_idle || last.elapsed() >= Duration::from_secs(30) {
            let app = app.clone();
            let executor = tokio::runtime::Handle::current();
            crate::pty::Host::blocking(move || {
                crate::pty::Host::observing(|| executor.block_on(checkpoint(&app, false)))
            })
            .await;
            last = std::time::Instant::now();
        }
    }
}
