use super::dispatch::spawn_run;
use super::monitor::should_hibernate;
use super::restore::save_snapshot;
use super::views::task_view;
use super::{ApiError, ApiResult, App, ROOT, Shared, conflict, not_found};
use crate::config::Hibernate;
use crate::model::{Agent, AgentState, TaskStatus, TaskView, now_ms};
use crate::monitor;
use crate::pty::Terminal;
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use std::sync::Arc;

pub(super) async fn kill(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<TaskView> {
    kill_inner(app, id, false).await
}

pub(super) async fn kill_inactive(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<TaskView> {
    kill_inner(app, id, true).await
}

async fn kill_inner(app: Shared, id: String, only_inactive: bool) -> ApiResult<TaskView> {
    if !only_inactive {
        super::agent_errors::cancel(&app, &id);
        app.cancel_setup(&id);
    }
    let owner_guard = match owner_lifecycle(&app, &id)? {
        Some(owner) => Some(owner.lock_owned().await),
        None => None,
    };
    let guard = app.lifecycle(&id).lock_owned().await;
    if crate::pty::Host::in_blocking_pool() {
        return kill_inner_blocking(app, id, only_inactive, owner_guard, guard).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(kill_inner_blocking(
            app,
            id,
            only_inactive,
            owner_guard,
            guard,
        ))
    })
    .await
}

async fn kill_inner_blocking(
    app: Shared,
    id: String,
    only_inactive: bool,
    owner_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    guard: tokio::sync::OwnedMutexGuard<()>,
) -> ApiResult<TaskView> {
    super::restore::reconcile_agent(&app, &id).await?;
    if only_inactive {
        let view = task_view(&app, &id)?;
        let inactive = app.run(&id)?.hibernated
            || app
                .term(&id)
                .map_or(view.exit_code.is_some(), |term| term.exit_code().is_some());
        if view.compacting || !inactive {
            return Err(conflict("agent is active; skipped"));
        }
    }
    let (agent, dispatched_at) = if id == ROOT {
        let root = app.root.lock().unwrap();
        (root.agent, root.dispatched_at)
    } else {
        let task = app.task(&id)?;
        (task.agent, task.dispatched_at)
    };
    let had_cua = app.cua.has_children(&id);
    app.cua.stop(&id);
    let term = app.term(&id);
    let consumed_idle = term.is_none()
        && app
            .run(&id)?
            .hosted
            .as_ref()
            .is_some_and(|host| host.closed_when_idle);
    if let Some(term) = &term {
        term.ensure_control()?;
    }
    let queued = id != ROOT && app.task(&id)?.run.queued_dispatch.is_some();
    if term.is_none() && !app.run(&id)?.hibernated && dispatched_at.is_none() && !had_cua && !queued
    {
        return Err(not_found("terminal"));
    }
    if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(&id) {
        queue.clear();
    }
    let exit_code = term.as_ref().and_then(|term| term.exit_code());
    app.terms.lock().unwrap().remove(&id);
    app.snapshots.lock().unwrap().remove(&id);
    app.agent_states.lock().unwrap().remove(&id);
    app.compacting.lock().unwrap().remove(&id);
    if id == ROOT {
        app.with_run(ROOT, |run| {
            run.running = false;
            run.hibernated = false;
            run.paused = false;
            run.stopped = true;
            if consumed_idle {
                run.hosted = None;
            }
        })?;
    } else {
        app.with_task(&id, |task| {
            if consumed_idle {
                task.run.hosted = None;
            }
            task.run.queued_dispatch = None;
            task.starting_reason = None;
            if queued && let Some(stage) = &mut task.stage {
                stage.queued = false;
            }
            task.run.running = false;
            task.run.hibernated = false;
            task.run.paused = false;
            task.run.stopped = true;
            task.exit_code = exit_code.or(task.exit_code).or(Some(0));
            if task.review_of.is_some() {
                app.review_exits
                    .lock()
                    .unwrap()
                    .insert(id.clone(), now_ms());
            }
            Ok(())
        })?;
    }
    let view = task_view(&app, &id)?;
    drop(owner_guard);
    if let Some(term) = term {
        let cleanup_app = app.clone();
        let cleanup_id = id.clone();
        let cleanup = tokio::spawn(async move {
            let _guard = guard;
            let result = async {
                if agent != Some(Agent::Shell) {
                    term.stop_owned().await?;
                }
                term.kill_owned().await?;
                release_agent_host(&cleanup_app, &cleanup_id, &term).await
            }
            .await;
            if let Err(error) = result {
                eprintln!("treadle: stop {cleanup_id}: {}", error.1);
            }
        });
        let mut cleanups = app.stop_cleanups.lock().unwrap();
        cleanups.retain(|cleanup| !cleanup.is_finished());
        cleanups.push(cleanup);
    }
    app.flush_store().await?;
    Ok(Json(view))
}

pub(super) async fn stop_task_processes(
    app: &Shared,
    id: &str,
) -> std::result::Result<(), ApiError> {
    super::restore::reconcile_agent(app, id).await?;
    super::agent_errors::cancel(app, id);
    app.cua.stop(id);
    if id != ROOT {
        let _ = app.with_task(id, |task| {
            task.run.queued_dispatch = None;
            task.starting_reason = None;
            Ok(())
        });
    }
    let _ = app.with_run(id, |run| {
        run.paused = false;
        run.hibernated = false;
        run.running = false;
        run.stopped = true;
    });
    let term = app.term(id);
    let shells: Vec<(String, Arc<Terminal>)> = app
        .shells
        .lock()
        .unwrap()
        .live
        .iter()
        .filter(|(_, session)| session.shell.task == id)
        .map(|(sid, session)| (sid.clone(), session.term.clone()))
        .collect();
    let (agent, shell_exits) = tokio::join!(
        async {
            if let Some(term) = &term {
                term.stop_owned().await?;
                // stop has a bounded wait; settling must observe the actual exit.
                term.kill_owned().await?;
            }
            Ok::<_, anyhow::Error>(())
        },
        futures_util::future::join_all(shells.iter().map(|(_, term)| term.kill_owned())),
    );
    agent?;
    for result in shell_exits {
        result?;
    }
    if let Some(term) = &term {
        release_agent_host(app, id, term).await?;
    }
    super::shells::forget_task_history(app, id)?;
    let mut live = app.shells.lock().unwrap();
    for (sid, _) in shells {
        live.live.remove(&sid);
    }
    Ok(())
}

pub(super) async fn release_agent_host(
    app: &App,
    id: &str,
    term: &Terminal,
) -> std::result::Result<(), ApiError> {
    let Some(info) = term.hosted_info() else {
        return Ok(());
    };
    if app
        .run(id)?
        .hosted
        .as_ref()
        .is_none_or(|host| host.nonce != info.nonce.as_str())
    {
        return Ok(());
    }
    if info.exit.is_none() {
        return Err(conflict("host process exit is not confirmed"));
    }
    app.with_run(id, |run| {
        if run
            .hosted
            .as_ref()
            .is_some_and(|host| host.nonce == info.nonce.as_str())
        {
            run.hosted = None;
        }
    })?;
    app.flush_store().await?;
    term.blocking(|term| term.acknowledge_exit()).await?;
    Ok(())
}

pub(super) async fn hibernate(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<TaskView> {
    hibernate_task(&app, &id, false).await?;
    Ok(Json(task_view(&app, &id)?))
}

pub(super) async fn hibernate_task(
    app: &Shared,
    id: &str,
    automatic: bool,
) -> std::result::Result<(), ApiError> {
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let lifecycle = app.lifecycle(id);
    let _guard = lifecycle.lock().await;
    hibernate_locked(app, id, automatic).await?;
    if !automatic {
        app.flush_store().await?;
    }
    Ok(())
}

async fn hibernate_locked(
    app: &Shared,
    id: &str,
    automatic: bool,
) -> std::result::Result<(), ApiError> {
    let mode = app.config.lock().unwrap().hibernate;
    hibernate_as_locked(app, id, automatic, mode).await
}

pub(super) async fn hibernate_as_locked(
    app: &Shared,
    id: &str,
    automatic: bool,
    mode: Hibernate,
) -> std::result::Result<(), ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return hibernate_as_locked_blocking(&app, &id, automatic, mode).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(hibernate_as_locked_blocking(&app, &id, automatic, mode))
    })
    .await
}

async fn hibernate_as_locked_blocking(
    app: &Shared,
    id: &str,
    automatic: bool,
    mode: Hibernate,
) -> std::result::Result<(), ApiError> {
    super::restore::reconcile_agent(app, id).await?;
    let run = app.run(id)?;
    if run.hibernated && !(run.paused && mode != Hibernate::Pause) {
        return Ok(());
    }
    if app.compacting.lock().unwrap().contains(id) {
        return Err(conflict("agent is compacting; wait before hibernating"));
    }
    if run.session.is_none() {
        return Err(conflict(
            "session id is not known; this agent cannot be resumed yet",
        ));
    }
    if automatic && !should_hibernate(app, id) {
        return Ok(());
    }
    super::agent_errors::cancel(app, id);
    let term = app
        .term(id)
        .filter(|t| t.exit_code().is_none())
        .ok_or_else(|| conflict("agent is not running"))?;
    if mode == Hibernate::Pause && !run.paused {
        let agent = if id == ROOT {
            app.root.lock().unwrap().agent
        } else {
            app.task(id)?.agent
        };
        if app.blocking_prompt(id, &term).is_some() {
            return Err(conflict("agent needs your input"));
        }
        if app.live_status(id, agent, Some(&term)) == TaskStatus::Idle
            && term.quiet_for(now_ms(), 1500)
            && !app.busy_indicator(agent, &term.tail(16))
        {
            term.pause()?;
            super::cua::close_apps_locked(app, id).await?;
            app.with_run(id, |run| {
                run.paused = true;
                run.hibernated = true;
                run.resume_on_launch = false;
            })?;
            return Ok(());
        }
        if automatic {
            return Ok(());
        }
        // Manual Hibernate of a busy agent keeps the existing close behavior.
    }
    term.resume()?;
    save_snapshot(app, id, &term.snapshot()).await?;
    super::cua::close_apps_locked(app, id).await?;
    if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(id) {
        queue.clear();
    }
    app.with_run(id, |run| {
        run.hibernated = true;
        run.resume_on_launch = false;
        run.paused = false;
    })?;
    term.stop_owned().await?;
    term.kill_owned().await?;
    app.with_run(id, |run| {
        run.running = false;
    })?;
    release_agent_host(app, id, &term).await?;
    Ok(())
}

pub(super) async fn wake(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<TaskView> {
    let owner = owner_lifecycle(&app, &id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let lifecycle = app.lifecycle(&id);
    let _guard = lifecycle.lock().await;
    wake_locked(&app, &id).await?;
    app.flush_store().await?;
    Ok(Json(task_view(&app, &id)?))
}

/// Caller holds this task's lifecycle lock, including for input-triggered wake.
pub(super) async fn wake_locked(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return wake_locked_blocking(app, id).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(wake_locked_blocking(&app, &id))).await
}

async fn wake_locked_blocking(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    super::restore::reconcile_agent(app, id).await?;
    super::stages::wait::input_allowed(app, id)?;
    let _update_guard = super::agent_updates::launch_guard(app, app.run_agent(id))?;
    if id != ROOT && app.task(id)?.setup.is_some() {
        return Err(conflict(
            "worktree setup is unfinished; retry dispatch or start anyway",
        ));
    }
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(conflict("daemon is shutting down"));
    }
    let mut run = app.run(id)?;
    if !run.hibernated {
        return Err(conflict("agent is not hibernated"));
    }
    if id != ROOT && app.task(&id)?.settled {
        return Err(conflict("unsettle the task before waking it"));
    }
    if run.paused
        && run.session.as_ref().is_some_and(|session| {
            super::agent_updates::updated_since_start(app, session.agent, run.started_at)
        })
    {
        hibernate_as_locked(app, id, false, Hibernate::Close).await?;
        run = app.run(id)?;
    }
    if run.paused {
        let term = app
            .term(id)
            .ok_or_else(|| conflict("paused terminal is unavailable"))?;
        term.resume()?;
        app.with_run(id, |run| {
            run.paused = false;
            run.hibernated = false;
            run.wakes += 1;
        })?;
        app.agent_states.lock().unwrap().insert(
            id.into(),
            monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        return Ok(());
    }
    if app.term(&id).is_some_and(|t| t.exit_code().is_none()) {
        return Err(conflict("agent is still running"));
    }
    let session = run
        .session
        .ok_or_else(|| conflict("session id is unknown"))?;
    spawn_run(
        &app,
        &id,
        session.agent,
        run.launch_args,
        Some(session),
        true,
    )
    .await?;
    app.with_run(id, |run| run.wakes += 1)?;
    Ok(())
}

pub(super) fn owner_lifecycle(
    app: &App,
    id: &str,
) -> std::result::Result<Option<Arc<tokio::sync::Mutex<()>>>, ApiError> {
    if id == ROOT {
        return Ok(None);
    }
    Ok(app
        .task(id)?
        .workspace
        .filter(|owner| owner != id)
        .map(|owner| app.lifecycle(&owner)))
}

#[cfg(test)]
mod tests {
    use super::super::monitor::should_hibernate;
    use super::super::restore::{load_snapshot, restore_one};
    use super::super::shells::ShellSession;
    use super::super::views::task_view;
    use super::super::{ApiError, ROOT, RootRecord, finish_stops};
    use super::{hibernate_task, kill, kill_inactive, wake};
    use crate::config::Hibernate;
    use crate::model::{Agent, Session, StepStatus, Store, TaskStatus};
    use crate::pty::{Spawn, Terminal};
    use crate::snapshot::Snapshot;
    use axum::Json;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::test_support::{TestDir, app, restore_fixture, task, test_terminal};

    #[tokio::test]
    async fn uncertain_host_stop_keeps_the_workspace_unsettled_and_other_terminals_alive() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let worktree = app.task("t1").unwrap().worktree.unwrap();
        let host = app.pty_host().unwrap();
        let binding = super::super::dispatch::host_binding(&host).unwrap();
        app.with_run("t1", |run| {
            run.hosted = Some(binding);
            run.running = true;
        })
        .unwrap();
        let other = test_terminal().await;
        app.terms.lock().unwrap().insert(ROOT.into(), other.clone());
        let result = super::super::tasks::settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(super::super::tasks::Settle {
                settled: true,
                force: true,
            }),
        )
        .await;
        assert!(result.is_err());
        assert!(!app.task("t1").unwrap().settled);
        assert!(worktree.is_dir());
        assert!(other.exit_code().is_none());
        assert!(app.run("t1").unwrap().hosted.is_some());
        other.kill_owned().await.unwrap();
    }

    #[tokio::test]
    async fn bulk_close_rechecks_live_and_compacting_agents_before_stopping() {
        let app = app();
        let mut record = task();
        record.dispatched_at = Some(1);
        record.run.running = true;
        app.store.lock().unwrap().tasks.push(record);
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        for state in [
            crate::model::AgentState::Working,
            crate::model::AgentState::Waiting,
            crate::model::AgentState::Idle,
        ] {
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(state, crate::model::now_ms()),
            );
            assert!(
                matches!(kill_inactive(State(app.clone()), UrlPath("t1".into())).await,
                Err(ApiError(StatusCode::CONFLICT, message)) if message == "agent is active; skipped")
            );
            assert!(app.term("t1").is_some());
            assert!(term.exit_code().is_none());
        }
        term.kill_and_wait().await;
        app.compacting.lock().unwrap().insert("t1".into());
        assert!(matches!(
            kill_inactive(State(app.clone()), UrlPath("t1".into())).await,
            Err(ApiError(StatusCode::CONFLICT, _))
        ));
        app.compacting.lock().unwrap().clear();
        let closed = kill_inactive(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(!closed.has_terminal);
        finish_stops(&app).await;
        app.with_task("t1", |task| {
            task.run.hibernated = true;
            task.run.stopped = false;
            Ok(())
        })
        .unwrap();
        let closed = kill_inactive(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(!closed.has_terminal && !closed.paused);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pause_can_be_converted_to_close_and_kill_acknowledges_it_immediately() {
        for stop in [true, false] {
            let dir = TestDir::new();
            let app = restore_fixture(
                &dir,
                "#!/bin/sh\ntrap '' INT\nprintf ready\nwhile :; do sleep 1; done\n",
            );
            restore_one(&app, "t1").await.unwrap();
            let term = app.term("t1").unwrap();
            if stop {
                let Json(view) =
                    crate::test_wait::timeout(kill(State(app.clone()), UrlPath("t1".into())))
                        .await
                        .unwrap()
                        .unwrap();
                assert!(!view.paused && !view.has_terminal);
                let waking = tokio::spawn({
                    let app = app.clone();
                    async move { wake(State(app), UrlPath("t1".into())).await }
                });
                tokio::time::sleep(Duration::from_millis(50)).await;
                assert!(!waking.is_finished());
                finish_stops(&app).await;
                assert_eq!(waking.await.unwrap().err().unwrap().0, StatusCode::CONFLICT);
            } else {
                app.config.lock().unwrap().hibernate = Hibernate::Close;
                assert!(should_hibernate(&app, "t1"));
                hibernate_task(&app, "t1", true).await.unwrap();
                let view = task_view(&app, "t1").unwrap();
                assert!(!view.paused && view.saved_screen);
                assert_eq!(view.status, TaskStatus::Hibernated);
            }
            assert!(term.exit_code().is_some());
        }
    }

    #[tokio::test]
    async fn kill_acknowledges_stop_before_cleanup_and_wake_waits_for_exit() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let mut owner = task();
        owner.agent = Some(Agent::Claude);
        owner.worktree = Some(dir.0.clone());
        owner.dispatched_at = Some(1);
        owner.run.running = true;
        owner.run.session = Some(Session {
            agent: Agent::Claude,
            id: "saved".into(),
        });
        app.store.lock().unwrap().tasks.push(owner);
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "trap '' INT; printf ready; while :; do sleep 1; done".into(),
                ],
                cwd: &dir.0,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while term.tail(3).iter().all(|line| !line.contains("ready")) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let view = crate::test_wait::timeout(kill(State(app.clone()), UrlPath("t1".into())))
            .await
            .expect("stop acknowledges without waiting for interrupts")
            .unwrap()
            .0;
        assert!(!view.has_terminal);
        assert_eq!(view.activity_status, TaskStatus::Exited);
        assert!(app.task("t1").unwrap().run.stopped);
        assert!(term.exit_code().is_none());
        let wake_app = app.clone();
        let waiting =
            tokio::spawn(async move { wake(State(wake_app), UrlPath("t1".into())).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiting.is_finished());
        let result = tokio::time::timeout(Duration::from_secs(6), waiting)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, Err(ApiError(StatusCode::CONFLICT, _))));
        assert!(term.exit_code().is_some());
        finish_stops(&app).await;
        let stopped = app.task("t1").unwrap();
        assert!(stopped.run.stopped && !stopped.run.running && !stopped.run.hibernated);
        assert_eq!(stopped.exit_code, Some(0));
        assert_eq!(stopped.run.session.unwrap().id, "saved");
    }

    #[tokio::test]
    async fn stopping_an_owner_preserves_its_workspace_and_session() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        std::fs::write(dir.0.join("keep.txt"), "workspace survives").unwrap();
        let mut owner = task();
        owner.agent = Some(Agent::Claude);
        owner.manual = true;
        owner.worktree = Some(dir.0.clone());
        owner.branch = Some("treadle/t1".into());
        owner.dispatched_at = Some(1);
        owner.run.running = true;
        owner.run.session = Some(Session {
            agent: Agent::Claude,
            id: "saved-owner".into(),
        });
        app.store.lock().unwrap().tasks.push(owner);
        let term = test_terminal().await;
        let shell = test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        {
            let mut shells = app.shells.lock().unwrap();
            let (view, number) = shells.allocate("t1", dir.0.clone());
            shells.live.insert(
                view.id.clone(),
                ShellSession {
                    shell: view,
                    number,
                    term: shell.clone(),
                },
            );
        }
        let closed = kill(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(!closed.has_terminal);
        finish_stops(&app).await;
        assert!(term.exit_code().is_some());
        assert!(shell.exit_code().is_none());
        assert!(!closed.has_terminal && !closed.settled);
        assert_eq!(closed.status, TaskStatus::Exited);
        assert_eq!(closed.worktree.as_ref(), Some(&dir.0));
        assert_eq!(closed.branch.as_deref(), Some("treadle/t1"));
        assert_eq!(closed.session.unwrap().id, "saved-owner");
        assert_eq!(
            std::fs::read_to_string(dir.0.join("keep.txt")).unwrap(),
            "workspace survives"
        );
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(saved.tasks.len(), 1);
        assert!(saved.tasks[0].worktree.is_some());
        assert!(!saved.tasks[0].run.running && !saved.tasks[0].run.hibernated);
        assert!(saved.tasks[0].run.stopped);
        shell.kill_and_wait().await;
    }

    #[tokio::test]
    async fn stopping_a_hibernated_root_preserves_its_session_and_cancels_hibernation() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().dot = dir.0.clone();
        {
            let mut root = app.root.lock().unwrap();
            root.agent = Some(Agent::Claude);
            root.dispatched_at = Some(1);
            root.run.hibernated = true;
            root.run.session = Some(Session {
                agent: Agent::Claude,
                id: "saved-root".into(),
            });
        }
        app.snapshots
            .lock()
            .unwrap()
            .insert(ROOT.into(), Snapshot::new(91, 27, b"root"));
        let closed = kill(State(app.clone()), UrlPath(ROOT.into()))
            .await
            .unwrap()
            .0;
        assert_eq!(closed.status, TaskStatus::Exited);
        assert!(!closed.has_terminal);
        assert_eq!(closed.session.unwrap().id, "saved-root");
        let saved: RootRecord =
            serde_json::from_slice(&std::fs::read(dir.0.join("root.json")).unwrap()).unwrap();
        assert!(!saved.run.hibernated && !saved.run.running);
        assert!(saved.run.stopped);
        assert!(app.snapshots.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn hibernate_saves_a_resumable_snapshot_and_survives_a_cold_view() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let cwd = dir.0.join("worktree");
        std::fs::create_dir(&cwd).unwrap();
        let mut task = task();
        task.agent = Some(Agent::Claude);
        task.worktree = Some(cwd.clone());
        task.dispatched_at = Some(1);
        let session = Session {
            agent: Agent::Claude,
            id: "saved-conversation".into(),
        };
        task.run.session = Some(session.clone());
        task.run.running = true;
        task.add_step("Complete".into(), None);
        task.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks.push(task);
        let term = test_terminal().await;
        let shell = test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        {
            let mut shells = app.shells.lock().unwrap();
            let (view, number) = shells.allocate("t1", cwd.clone());
            shells.live.insert(
                view.id.clone(),
                ShellSession {
                    shell: view,
                    number,
                    term: shell.clone(),
                },
            );
        }
        hibernate_task(&app, "t1", false)
            .await
            .unwrap_or_else(|e| panic!("{}", e.1));
        assert!(term.exit_code().is_some());
        assert!(shell.exit_code().is_none());
        assert_eq!(
            task_view(&app, "t1")
                .unwrap_or_else(|e| panic!("{}", e.1))
                .status,
            TaskStatus::Hibernated
        );
        let bytes = std::fs::read(cwd.join(".treadle/snapshot.bin")).unwrap();
        let snapshot = Snapshot::decode(&bytes).unwrap();
        assert!(
            snapshot
                .lines(100)
                .iter()
                .any(|line| line.contains("ready"))
        );
        app.terms.lock().unwrap().clear();
        app.snapshots.lock().unwrap().clear();
        load_snapshot(&app, "t1", &cwd, false);
        let view = task_view(&app, "t1").unwrap_or_else(|e| panic!("{}", e.1));
        assert!(view.has_terminal);
        assert_eq!(view.status, TaskStatus::Hibernated);
        assert_eq!(view.session, Some(session));
        assert!(view.last_lines.iter().any(|l| l.contains("ready")));
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(saved.tasks[0].run.hibernated);
        assert!(!saved.tasks[0].run.running);
        let closed = kill(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(!closed.has_terminal);
        assert_eq!(closed.activity_status, TaskStatus::Exited);
        assert_eq!(closed.status, TaskStatus::Done);
        assert!(closed.session.is_some());
        assert!(!app.task("t1").unwrap().run.hibernated);
        shell.kill_and_wait().await;
    }

    #[tokio::test]
    async fn wake_rejects_drafts_and_unresumable_or_settled_tasks() {
        let app = app();
        app.store.lock().unwrap().tasks.push(task());
        let result = wake(State(app.clone()), UrlPath("t1".into())).await;
        assert!(matches!(result, Err(ApiError(StatusCode::CONFLICT, _))));
        {
            let mut store = app.store.lock().unwrap();
            store.tasks[0].run.hibernated = true;
        }
        let result = wake(State(app.clone()), UrlPath("t1".into())).await;
        assert!(matches!(result, Err(ApiError(StatusCode::CONFLICT, _))));
        app.store.lock().unwrap().tasks[0].settled = true;
        let result = wake(State(app.clone()), UrlPath("t1".into())).await;
        assert!(matches!(result, Err(ApiError(StatusCode::CONFLICT, _))));
    }
}
