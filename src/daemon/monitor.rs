use super::diffs::refresh_diffs;
use super::dispatch::schedule_discovery;
use super::lifecycle::hibernate_task;
use super::review::{hibernate_passed_workers, release_reviewer, schedule_reviews};
use super::tasks::apply_step;
use super::{App, ROOT, Shared};
use crate::config::Hibernate;
use crate::git;
use crate::model::{AgentEvent, TaskStatus, now_ms};
use crate::monitor;
use crate::profiles;
use crate::review;
use crate::specs;
use anyhow::Result;
use std::path::PathBuf;
use std::time::{Duration, Instant};

async fn tick_stage<T>(app: &App, name: &str, work: impl std::future::Future<Output = T>) -> T {
    let started = Instant::now();
    let result = work.await;
    let elapsed = started.elapsed();
    if elapsed > Duration::from_secs(1) {
        let line = format!("slow tick stage={name} duration_ms={}", elapsed.as_millis());
        let path = app.dot.join("daemon.log");
        let written =
            tokio::task::spawn_blocking(move || super::log_file::append(&path, &line)).await;
        if let Ok(Err(error)) = written {
            eprintln!("couldn't log slow tick stage {name}: {error}");
        }
    }
    result
}

/// Applies agent events and schedules task work every 500 ms.
pub(super) async fn ticker(app: Shared) {
    let mut tick: u64 = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        tick += 1;
        let app = app.clone();
        let executor = tokio::runtime::Handle::current();
        crate::pty::Host::blocking(move || {
            crate::pty::Host::observing(|| executor.block_on(tick_once(&app, tick)))
        })
        .await;
    }
}

async fn tick_once(app: &Shared, tick: u64) {
    // Refresh both scopes before this tick makes review and hibernation decisions.
    app.reload_config();
    super::archive::schedule(app);
    if let Err(e) = tick_stage(&app, "apply_events", apply_events(&app)).await {
        eprintln!("treadle: events: {e:#}");
    }
    observe_progress(&app);
    super::agent_errors::schedule(&app);
    // One check-slot read per tick; views show it until the next tick.
    let slots = crate::check_slots::Pool::project(&app.dot);
    let _ = tick_stage(
        &app,
        "check_slots",
        tokio::task::spawn_blocking(move || slots.refresh()),
    )
    .await;
    // Observe needs even when no client is polling the board. Building it
    // also stores this tenant's busy count, which peers' boards read.
    if tick.is_multiple_of(4) {
        let needs_app = app.clone();
        let view = crate::pty::Host::share_observations(move || {
            needs_app.live_state_view(&needs_app.active_records())
        });
        if let Ok(state) = tokio::task::spawn_blocking(view).await {
            super::lead_route::schedule(&app, &state);
        }
    }
    super::collisions::schedule(&app);
    let plan_app = app.clone();
    tokio::spawn(async move { super::plans::deliver_inputs(&plan_app).await });
    super::review::fix::schedule(&app);
    hibernate_passed_workers(&app);
    super::cua::close_idle_apps(&app, now_ms());
    super::merges::prepare::schedule(&app);
    schedule_reviews(&app);
    super::dispatch::schedule_queued(&app);
    super::stages::schedule(&app);
    super::spec_inputs::schedule(&app);
    super::merges::queue::schedule(&app);
    super::merges::queue::schedule_resolvers(&app);
    if tick.is_multiple_of(4) {
        let reviewers: Vec<_> = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter_map(|t| t.review.clone())
            .collect();
        for verdict in reviewers {
            release_reviewer(app.clone(), verdict, false);
        }
    }
    terminal_pass(&app, tick);
    if tick.is_multiple_of(10) {
        account_time(&app, 5_000);
    }
}

/// One tick's per-terminal work, which only applies to agents: shell
/// terminals are skipped before any task or run lookup. Returns the
/// terminals it started an update-exit restart check for.
fn terminal_pass(app: &Shared, tick: u64) -> Vec<String> {
    let mut restarts = Vec::new();
    let ids: Vec<_> = app.terms.lock().unwrap().keys().cloned().collect();
    for id in ids {
        if super::archive::shell_id(&id) {
            continue;
        }
        if app.term(&id).is_some_and(|term| term.exit_code().is_some()) {
            restarts.push(id.clone());
            let app = app.clone();
            let id = id.clone();
            tokio::spawn(async move {
                if let Err(error) = super::dispatch::restart_update_exit(&app, &id, now_ms()).await
                {
                    eprintln!("treadle: restart {id}: {}", error.1);
                }
            });
        }
        if tick.is_multiple_of(4) {
            schedule_discovery(app, &id);
        }
        super::worktree_trust::schedule(app, &id);
        if should_hibernate(app, &id) {
            let app = app.clone();
            tokio::spawn(async move {
                if let Err(e) = hibernate_task(&app, &id, true).await {
                    eprintln!("treadle: auto-hibernate {id}: {}", e.1);
                }
            });
        }
    }
    restarts
}

pub(super) async fn refresher(app: Shared) {
    let mut task_specs = super::tasks::TaskSpecSync::default();
    task_specs.refresh(&app).await;
    let start = tokio::time::Instant::now();
    let mut stats =
        tokio::time::interval_at(start + Duration::from_secs(2), Duration::from_secs(2));
    let mut metadata =
        tokio::time::interval_at(start + Duration::from_secs(10), Duration::from_secs(10));
    stats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    metadata.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let metadata_due = tokio::select! {
            _ = stats.tick() => false,
            _ = metadata.tick() => true,
        };
        if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if metadata_due {
            let repo = app.repo.clone();
            if let Ok(specs) = tick_stage(
                &app,
                "specs",
                tokio::task::spawn_blocking(move || specs::scan(&repo)),
            )
            .await
            {
                *app.specs.lock().unwrap() = specs;
            }
            task_specs.refresh(&app).await;
            tick_stage(&app, "review_pins", super::review::pin::refresh(&app)).await;
            if let Ok(branch) = tick_stage(
                &app,
                "root_branch",
                git::run_git(&app.repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
            )
            .await
            {
                app.root.lock().unwrap().branch = Some(branch);
            }
            // The machine cache imports only when a watched config changed;
            // a timeout keeps the current list.
            if let Some(native) = tick_stage(&app, "profiles", app.native_import.changed()).await {
                *app.models.lock().unwrap() = profiles::model_suggestions(&native.profiles);
                *app.native_profiles.lock().unwrap() = native.profiles.clone();
                *app.native_config_paths.lock().unwrap() = native.config_paths.clone();
            }
        } else {
            tick_stage(&app, "shell_ports", app.refresh_shell_ports()).await;
            if app.has_git() {
                app.has_commits.store(
                    tick_stage(&app, "has_commits", git::head_sha(&app.repo))
                        .await
                        .is_ok(),
                    std::sync::atomic::Ordering::Relaxed,
                );
                let branch_missing = app.root.lock().unwrap().branch.is_none();
                if branch_missing
                    && let Ok(branch) = tick_stage(
                        &app,
                        "root_branch",
                        git::run_git(&app.repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]),
                    )
                    .await
                {
                    app.root.lock().unwrap().branch = Some(branch);
                }
            }
            tick_stage(&app, "diffs", refresh_diffs(&app)).await;
        }
    }
}

async fn event_tail(path: &std::path::Path, offset: u64) -> std::io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let length = tokio::fs::metadata(path).await?.len();
    if length <= offset {
        return Ok(Vec::new());
    }
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut bytes = Vec::new();
    file.take(length - offset).read_to_end(&mut bytes).await?;
    #[cfg(test)]
    EVENT_BYTES.with(|count| count.set(count.get() + bytes.len()));
    Ok(bytes)
}

#[cfg(test)]
thread_local! {
    static EVENT_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[tokio::test]
async fn events_read_only_the_appended_tail() {
    let dir = super::test_support::TestDir::new();
    let path = dir.0.join("events.jsonl");
    let offset = 5 * 1024 * 1024;
    let mut bytes = vec![b' '; offset];
    bytes.extend_from_slice(&[b'\n'; 200]);
    std::fs::write(&path, bytes).unwrap();
    EVENT_BYTES.with(|count| count.set(0));
    assert_eq!(
        event_tail(&path, offset as u64).await.unwrap(),
        vec![b'\n'; 200]
    );
    assert_eq!(EVENT_BYTES.with(|count| count.get()), 200);
    assert!(
        event_tail(&path, (offset + 200) as u64)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(EVENT_BYTES.with(|count| count.get()), 200);
}

#[cfg(test)]
#[tokio::test]
async fn settled_event_files_are_never_read() {
    let app = super::test_support::app();
    let mut task = super::test_support::task();
    task.settled = true;
    task.worktree = Some(app.repo.clone());
    std::fs::write(task.events_file().unwrap(), vec![b'\n'; 5 * 1024 * 1024]).unwrap();
    app.store.lock().unwrap().tasks.push(task);
    EVENT_BYTES.with(|count| count.set(0));
    apply_events(&app).await.unwrap();
    assert_eq!(EVENT_BYTES.with(|count| count.get()), 0);
}

pub(super) async fn apply_events(app: &Shared) -> Result<()> {
    super::memory::sync(app)?;
    let root_source = {
        let root = app.root.lock().unwrap();
        root.dispatched_at.map(|_| {
            (
                ROOT.to_string(),
                app.dot.join("events.jsonl"),
                root.events_offset,
            )
        })
    };
    let sources: Vec<(String, PathBuf, u64)> = app
        .active_records()
        .into_iter()
        .filter_map(|task| {
            let path = task.events_file()?;
            Some((task.id, path, task.events_offset))
        })
        .chain(root_source)
        .collect();
    let mut applied_events = false;
    for (id, path, offset) in sources {
        let Ok(fresh) = event_tail(&path, offset).await else {
            continue;
        };
        // Only consume complete lines; a writer may be mid-append.
        let Some(end) = fresh.iter().rposition(|&b| b == b'\n') else {
            continue;
        };
        let chunk = &fresh[..=end];
        let events: Vec<AgentEvent> = chunk
            .split(|&b| b == b'\n')
            .filter(|l| !l.is_empty())
            .filter_map(|l| match serde_json::from_slice(l) {
                Ok(e) => Some(e),
                Err(err) => {
                    eprintln!(
                        "treadle: {id}: bad event {:?}: {err}",
                        String::from_utf8_lossy(l)
                    );
                    None
                }
            })
            .collect();
        if !events.is_empty() {
            applied_events = true;
            note_progress(app, &id);
        }
        for event in &events {
            if let AgentEvent::Memory { write } = event {
                if let Err(error) = super::memory::submit(app, write, &id).await {
                    eprintln!("treadle: {id}: memory: {error}");
                    if id != ROOT {
                        let _ = app.with_task(&id, |task| {
                            task.warnings
                                .push(format!("Memory write rejected: {error}"));
                            Ok(())
                        });
                    }
                }
            }
        }
        if id == ROOT {
            // The orchestrator has no steps; only its turn state matters.
            for event in events {
                match event {
                    AgentEvent::AgentState { state, .. } => {
                        app.agent_states
                            .lock()
                            .unwrap()
                            .insert(ROOT.into(), monitor::HookState::from_hook(state, now_ms()));
                    }
                    AgentEvent::Compaction { active } => {
                        set_compacting(app, ROOT, active);
                    }
                    _ => {}
                }
            }
            app.root.lock().unwrap().events_offset = offset + chunk.len() as u64;
            continue;
        }
        let mut verdicts = Vec::new();
        let refresh_plan = events
            .iter()
            .any(|event| matches!(event, AgentEvent::StepAdd { .. } | AgentEvent::PlanReady));
        let mut close_apps = false;
        let mut module_verdicts = Vec::new();
        for event in &events {
            let result = if let AgentEvent::Review {
                verdict, summary, ..
            } = event
            {
                super::review::validate_module_verdict(app, &id, *verdict, summary).await
            } else {
                Ok(())
            };
            if let Err(error) = &result {
                eprintln!("treadle: {id}: review verdict rejected: {error:#}");
            }
            module_verdicts.push(result.is_ok());
        }
        {
            let mut store = app.store.lock().unwrap();
            for (event, module_valid) in events.iter().zip(module_verdicts) {
                if !module_valid {
                    continue;
                }
                if let AgentEvent::Review {
                    verdict,
                    summary,
                    criteria,
                } = event
                {
                    if review::apply_verdict(
                        &mut store.tasks,
                        &id,
                        *verdict,
                        summary,
                        criteria,
                        now_ms(),
                    ) {
                        close_apps = true;
                        for task in &mut store.tasks {
                            if let Some(review) =
                                task.review.as_mut().filter(|review| review.reviewer == id)
                            {
                                let directory = app
                                    .dot
                                    .join("reviews")
                                    .join(&task.id)
                                    .join(format!("round-{}", review.requested_at));
                                match crate::evidence::list(&app.dot, &id) {
                                    Ok(captures) => {
                                        let captures: Vec<_> = captures
                                            .into_iter()
                                            .filter(|capture| capture.at >= review.requested_at)
                                            .collect();
                                        if !captures.is_empty() || review.visual.is_some() {
                                            review
                                                .visual
                                                .get_or_insert_with(|| review::VisualCheck {
                                                    directory: directory.clone(),
                                                    terminal_allowed: true,
                                                    captures: Vec::new(),
                                                    screenshots: Vec::new(),
                                                    skipped: false,
                                                })
                                                .captures = captures;
                                        }
                                    }
                                    Err(error) => {
                                        review.state = review::ReviewState::Changes;
                                        review.summary.get_or_insert_default().push_str(&format!(
                                            "\n\nCould not retain capture evidence: {error}"
                                        ));
                                    }
                                }
                                review::finish_visual(review, &directory);
                            }
                        }
                        verdicts.extend(
                            store
                                .tasks
                                .iter()
                                .filter_map(|t| t.review.as_ref())
                                .filter(|r| r.reviewer == id)
                                .cloned(),
                        );
                    }
                }
            }
            app.persist(&store);
        }
        let _ = app.with_task(&id, |t| {
            for event in events {
                match event {
                    AgentEvent::Label { text } => {
                        if crate::task_name::validate_label(&text).is_ok() {
                            t.label = Some(text.trim().into());
                        }
                    }
                    AgentEvent::PlanReady => {
                        if let Err(error) = super::plans::ready_task(t) {
                            eprintln!("treadle: {}: {}", t.id, error.1);
                        }
                    }
                    AgentEvent::Memory { .. }
                    | AgentEvent::Review { .. }
                    | AgentEvent::Warning { .. } => {}
                    AgentEvent::Compaction { active } => {
                        set_compacting(app, &t.id, active);
                    }
                    AgentEvent::Step {
                        id: step,
                        status,
                        summary,
                        verification,
                        note,
                    } => {
                        if t.plan.required && t.plan.state != crate::model::PlanState::Approved {
                            eprintln!("treadle: {}: approve the plan before starting steps", t.id);
                        } else {
                            match t.step_mut(&step) {
                                Some(s) => {
                                    close_apps |= status == Some(crate::model::StepStatus::Done);
                                    let kind = s.kind;
                                    let completed = status == Some(crate::model::StepStatus::Done);
                                    if apply_step(s, status, summary, verification, note)
                                        && kind == crate::model::StepKind::Work
                                    {
                                        t.review = None;
                                    }
                                    if completed {
                                        t.last_step_kind = Some(kind);
                                    }
                                }
                                None => eprintln!("treadle: {}: unknown step {step}", t.id),
                            }
                        }
                    }
                    AgentEvent::StepAdd { kind, title, after } => {
                        let step = t.add_step_with_origin(
                            title,
                            after.as_deref(),
                            crate::model::StepOrigin::Worker(t.id.clone()),
                        );
                        t.step_mut(&step.id).unwrap().kind = kind;
                    }
                    AgentEvent::AgentState { state, .. } => {
                        app.agent_states
                            .lock()
                            .unwrap()
                            .insert(t.id.clone(), monitor::HookState::from_hook(state, now_ms()));
                    }
                }
            }
            t.events_offset = offset + chunk.len() as u64;
            Ok(())
        });
        if refresh_plan {
            super::plans::refresh_brief(app, &id).map_err(|error| anyhow::anyhow!(error.1))?;
        }
        if close_apps {
            let app = app.clone();
            let id = id.clone();
            tokio::spawn(async move {
                if let Err(error) = super::cua::close_apps(&app, &id).await {
                    eprintln!("treadle: close apps for {id}: {}", error.1);
                }
            });
        }
        for verdict in verdicts {
            release_reviewer(app.clone(), verdict, true);
        }
    }
    if applied_events {
        app.flush_store()
            .await
            .map_err(|error| anyhow::anyhow!(error.1))?;
    }
    Ok(())
}

fn set_compacting(app: &App, id: &str, active: bool) {
    let mut compacting = app.compacting.lock().unwrap();
    if active {
        compacting.insert(id.into());
    } else {
        compacting.remove(id);
    }
}

/// Sample live and hibernated agents; closed sessions have no live terminal.
pub(super) fn account_time(app: &App, elapsed_ms: u64) {
    let tasks = app.store.lock().unwrap().tasks.clone();
    let mut updates = Vec::new();
    for task in tasks {
        if task.settled {
            continue;
        }
        let term = app.term(&task.id).filter(|term| term.exit_code().is_none());
        let status = if task.run.hibernated {
            TaskStatus::Hibernated
        } else if term.is_some() {
            app.live_status(&task.id, task.agent, term.as_ref())
        } else {
            continue;
        };
        let rss = app.process(term.as_ref()).map_or(0.0, |p| p.rss_mb);
        updates.push((task.id, status, rss));
    }
    if !updates.is_empty() {
        let mut store = app.store.lock().unwrap();
        let mut changed = false;
        for (id, status, rss) in updates {
            if let Some(task) = store
                .tasks
                .iter_mut()
                .find(|task| task.id == id && !task.settled)
            {
                let before = (task.run.time, task.run.peak_rss_mb);
                task.run.time.add(status, elapsed_ms);
                task.run.peak_rss_mb = task.run.peak_rss_mb.max(rss);
                changed |= before != (task.run.time, task.run.peak_rss_mb);
            }
        }
        // Rewriting state.json for an unchanged sample costs a full write.
        if changed {
            app.persist(&store);
        }
    }
}

pub(super) fn note_progress(app: &App, id: &str) {
    let now = now_ms();
    app.activity
        .lock()
        .unwrap()
        .entry(id.into())
        .or_default()
        .progress(now);
    let _ = app.with_run(id, |run| {
        run.last_progress_at = Some(now);
    });
}

pub(super) fn observe_session_progress(app: &App, id: &str, now: u64) {
    let Some(session) = app.run(id).ok().and_then(|run| run.session) else {
        return;
    };
    let progress = app
        .codex_questions
        .lock()
        .unwrap()
        .poll(session.agent, &session.id, now);
    let changed = app
        .activity
        .lock()
        .unwrap()
        .entry(id.into())
        .or_default()
        .log_progress(progress);
    if changed {
        let _ = app.with_run(id, |run| {
            run.last_progress_at = run.last_progress_at.max(progress);
        });
    }
}

fn observe_progress(app: &App) {
    let terms: Vec<_> = app
        .terms
        .lock()
        .unwrap()
        .iter()
        .map(|(id, term)| (id.clone(), term.clone()))
        .collect();
    for (id, term) in terms {
        if term.exit_code().is_some() || super::archive::shell_id(&id) {
            continue;
        }
        let now = now_ms();
        observe_session_progress(app, &id, now);
        let changed = app
            .activity
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default()
            .observe(&term.observed_screen().lines.join("\n"), now);
        if changed {
            let _ = app.with_run(&id, |run| {
                run.last_progress_at = Some(now);
            });
        }
    }
}

pub(super) fn should_hibernate(app: &App, id: &str) -> bool {
    let config = app.config.lock().unwrap().clone();
    observe_session_progress(app, id, now_ms());
    let Ok(run) = app.run(id) else {
        return false;
    };
    if run.paused && config.hibernate == Hibernate::Close {
        return true;
    }
    if config.hibernate == Hibernate::Off {
        return false;
    }
    if id == ROOT && !config.hibernate_root {
        return false;
    }
    if run.hibernated || run.session.is_none() || !run.running {
        return false;
    }
    let (progress, agent) = if id == ROOT {
        (app.overall(), app.root.lock().unwrap().agent)
    } else {
        let Ok(task) = app.task(id) else {
            return false;
        };
        if task.settled {
            return false;
        }
        (task.progress(), task.agent)
    };
    let term = app.term(id);
    let status = app.live_status(id, agent, term.as_ref());
    // live_status can discover log growth after the run was loaded above.
    let last_progress = app.run(id).ok().and_then(|run| run.last_progress_at);
    monitor::auto_hibernate(
        progress,
        status,
        app.compacting.lock().unwrap().contains(id),
        last_progress,
        now_ms(),
        config.hibernate_after_min,
    )
}

#[cfg(test)]
mod tests {
    use crate::model::{Agent, AgentState, TaskStatus};
    use crate::monitor;
    use crate::pty::{Spawn, Terminal};
    use std::path::Path;
    use std::time::Duration;

    use super::super::test_support::app;

    async fn hosted_agent(screen: &str, agent: Agent) -> (super::Shared, std::sync::Arc<Terminal>) {
        use super::super::test_support::task;
        use crate::pty_host::wire::{Id, Owner, TerminalKind};
        let app = app();
        let mut task = task();
        task.agent = Some(agent);
        task.dispatched_at = Some(crate::model::now_ms());
        task.run.running = true;
        app.store.lock().unwrap().tasks.push(task);
        let host = crate::pty::Host::fixture(&app.dot.join("hosts")).unwrap();
        let term = host
            .create(
                TerminalKind::Agent,
                Owner {
                    tenant: Id::new("tenant").unwrap(),
                    workspace: Id::new("t1").unwrap(),
                },
                Spawn {
                    program: "/bin/sh",
                    args: &[
                        "-c".into(),
                        "/bin/stty -echo; printf '%s' \"$1\"; while IFS= read -r text; do printf '\\033[H\\033[2J%s' \"$text\"; done".into(),
                        "fixture".into(),
                        screen.into(),
                    ],
                    cwd: Path::new("/tmp"),
                    env: &[],
                    cols: 91,
                    rows: 27,
                },
                std::sync::Arc::default(),
                |_| {},
            )
            .unwrap();
        crate::test_wait::timeout(async {
            while term.lines(27).join("\n") != screen.trim_end() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        (app, term)
    }

    #[tokio::test]
    async fn quiet_ticks_share_one_screen_request() {
        quiet_ticks_for("t1").await;
        quiet_ticks_for("root").await;
    }

    async fn quiet_ticks_for(id: &str) {
        let (app, term) = hosted_agent("ready", Agent::Claude).await;
        if id == "root" {
            let task = app.store.lock().unwrap().tasks.pop().unwrap();
            let mut root = app.root.lock().unwrap();
            root.agent = task.agent;
            root.dispatched_at = task.dispatched_at;
            root.run = task.run;
            let mut terms = app.terms.lock().unwrap();
            terms.remove("t1");
            terms.insert(id.into(), term.clone());
        }
        let mut counts = Vec::new();
        for tick in 1..=10 {
            term.screen_callers();
            let before = term.screen_reads();
            let executor = tokio::runtime::Handle::current();
            let tick_app = app.clone();
            crate::pty::Host::blocking(move || {
                crate::pty::Host::observing(|| executor.block_on(super::tick_once(&tick_app, tick)))
            })
            .await;
            let _ = crate::pty::Host::observing(|| super::super::restore::busy(&app, id));
            counts.push(term.screen_reads() - before);
            eprintln!("tick {tick}: {:?}", term.screen_callers());
        }
        term.kill_and_wait().await;
        assert_eq!(counts, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[tokio::test]
    async fn observation_reuse_keeps_idle_and_stuck_timers_running() {
        for (agent, screen) in [
            (Agent::Claude, "❯ "),
            (Agent::Codex, "• Working (19s • esc to interrupt)"),
        ] {
            let (app, term) = hosted_agent(screen, agent).await;
            let at = crate::model::now_ms();
            app.config.lock().unwrap().recovery.stale_working_after_s = 1;
            app.config.lock().unwrap().stuck_after_min = 1;
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                monitor::HookState::from_hook(AgentState::Working, at),
            );
            app.activity
                .lock()
                .unwrap()
                .entry("t1".into())
                .or_default()
                .progress(at);
            assert_eq!(
                crate::pty::Host::observing(|| app.live_status_at(
                    "t1",
                    Some(agent),
                    Some(&term),
                    at
                )),
                TaskStatus::Working
            );
            let before = term.screen_reads();
            assert_eq!(
                crate::pty::Host::observing(|| app.live_status_at(
                    "t1",
                    Some(agent),
                    Some(&term),
                    at + 60_000
                )),
                if agent == Agent::Claude {
                    TaskStatus::Idle
                } else {
                    TaskStatus::Stuck
                },
            );
            assert_eq!(
                term.screen_reads(),
                before,
                "timer check fetched unchanged output"
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn binding_a_new_session_clears_cached_titles_without_output() {
        let (_app, term) = hosted_agent("ready", Agent::Claude).await;
        let mut run = crate::model::RunRecord {
            session: Some(crate::model::Session {
                agent: Agent::Claude,
                id: "first".into(),
            }),
            ..Default::default()
        };
        term.bind_known_session(&run).unwrap();
        term.typed_input(b"\x1b]0;Old title\x07ready\r").unwrap();
        crate::test_wait::timeout(async {
            while term.chat_title().as_deref() != Some("Old title") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            crate::pty::Host::observing(|| term.chat_title_for(&run)).as_deref(),
            Some("Old title")
        );
        let sequence = term.hosted_info().unwrap().sequence;
        run.session.as_mut().unwrap().id = "second".into();
        term.bind_known_session(&run).unwrap();
        assert_eq!(term.hosted_info().unwrap().sequence, sequence);
        assert_eq!(
            crate::pty::Host::observing(|| term.chat_title_for(&run)),
            None
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn screen_changed_after_tick_is_current_for_direct_reads() {
        const AFTER: &str = "Do you trust this folder?";
        let (app, term) = hosted_agent("ready", Agent::Claude).await;
        let executor = tokio::runtime::Handle::current();
        let worker = term.clone();
        let read_app = app.clone();
        crate::pty::Host::blocking(move || {
            crate::pty::Host::observing(|| {
                let app = &read_app;
                let tick_screen = worker.observed_screen();
                worker.typed_input(format!("{AFTER}\r").as_bytes()).unwrap();
                executor
                    .block_on(crate::test_wait::timeout(async {
                        while worker.read_screen(27, 0).lines.join("\n") != AFTER {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }))
                    .unwrap();
                assert_eq!(
                    worker.observed_screen().lines,
                    tick_screen.lines,
                    "one view within the tick"
                );
                let screen =
                    serde_json::to_value(crate::terminals::screen_for(&app, "t1", 27, 0).unwrap())
                        .unwrap();
                assert_eq!(screen["lines"], serde_json::json!([AFTER]));
                assert_eq!(
                    screen["status"], "waiting",
                    "command status must use the current dialog"
                );
                assert_eq!(
                    worker.observed_screen().lines,
                    tick_screen.lines,
                    "the tick's scope is restored"
                );
                let peek = executor
                    .block_on(super::super::input::get_screen(
                        axum::extract::State(app.clone()),
                        axum::extract::Path("t1".into()),
                        axum::extract::Query(super::super::input::ScreenQuery { lines: Some(27) }),
                    ))
                    .unwrap()
                    .0;
                assert_eq!(peek["lines"], serde_json::json!([AFTER]));
                assert_eq!(worker.snapshot().read_screen(27, 0).lines, [AFTER]);
            })
        })
        .await;
        let before = term.screen_reads();
        assert_eq!(
            crate::pty::Host::observing(|| term.observed_screen()).lines,
            [AFTER]
        );
        assert_eq!(
            term.screen_reads() - before,
            1,
            "new output invalidates the saved view"
        );
        let before = term.screen_reads();
        assert_eq!(
            crate::pty::Host::observing(|| term.observed_screen()).lines,
            [AFTER]
        );
        assert_eq!(term.screen_reads(), before);
        let before = term.screen_reads();
        assert_eq!(
            app.live_status("t1", Some(Agent::Claude), Some(&term)),
            TaskStatus::Waiting
        );
        assert!(
            term.screen_reads() > before,
            "shared command helpers must fetch even unchanged output"
        );
        term.resize(60, 10).unwrap();
        assert_eq!(
            crate::pty::Host::observing(|| term.observed_screen())
                .size
                .cols,
            60
        );
        term.kill_and_wait().await;
    }

    async fn exited_terminal() -> std::sync::Arc<Terminal> {
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "exit 0".into()],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 80,
                rows: 24,
            },
            |_| {},
        )
        .unwrap();
        while term.exit_code().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        term
    }

    /// Runs the ticker's per-terminal work and lets the tasks it spawned run.
    async fn tick_terminals(app: &super::Shared, tick: u64) -> Vec<String> {
        super::observe_progress(app);
        let restarts = super::terminal_pass(app, tick);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        restarts
    }

    #[tokio::test]
    async fn slow_stages_log_the_name_and_duration_and_fast_stages_do_not() {
        let dir = super::super::test_support::TestDir::new();
        let mut app = app();
        std::sync::Arc::get_mut(&mut app).unwrap().dot = dir.0.clone();
        assert_eq!(super::tick_stage(&app, "fast", async { 7 }).await, 7);
        assert!(!dir.0.join("daemon.log").exists());
        assert_eq!(
            super::tick_stage(&app, "apply_events", async {
                tokio::time::sleep(Duration::from_millis(1100)).await;
                11
            })
            .await,
            11
        );
        let log = std::fs::read_to_string(dir.0.join("daemon.log")).unwrap();
        assert_eq!(log.lines().count(), 1);
        let (stamp, rest) = log.split_once(' ').unwrap();
        assert_eq!(stamp.len(), 29, "a local ISO timestamp: {stamp}");
        assert!(stamp.starts_with("20") && stamp.contains('T'));
        assert!(rest.starts_with("slow tick stage=apply_events duration_ms="));
        let duration: u128 = log.trim().rsplit_once('=').unwrap().1.parse().unwrap();
        assert!(duration > 1000);
        assert!(!log.contains("fast"));
    }

    #[tokio::test]
    async fn a_ticker_pass_skips_shell_terminals_without_opening_the_archive() {
        use super::super::test_support::{task, test_terminal};
        let app = app();
        super::super::archive::archive_settled(&app, "t9").await;
        let mut agent = task();
        agent.agent = Some(Agent::Claude);
        agent.run.hibernated = true;
        app.store.lock().unwrap().tasks.push(agent);
        let exited = exited_terminal().await;
        let live = test_terminal().await;
        for (id, term) in [
            ("t1", &exited),
            ("t1.1", &live),
            ("t1.2", &exited),
            ("root.1", &exited),
        ] {
            app.terms.lock().unwrap().insert(id.into(), term.clone());
        }
        let before = super::super::archive::opens();
        let restarts = tick_terminals(&app, 4).await;
        assert_eq!(restarts, ["t1"], "only the agent terminal is restarted");
        assert_eq!(super::super::archive::opens() - before, 0);
        live.kill_and_wait().await;
    }

    /// Exited agent terminals of archived tasks stay in `terms`; ticking them
    /// reads the archive through the shared reader, never reopening it.
    #[tokio::test]
    async fn ticking_an_archived_tasks_exited_terminal_reuses_the_archive_reader() {
        use super::super::test_support::task;
        let app = app();
        let mut archived = task();
        archived.id = "t9".into();
        archived.agent = Some(Agent::Claude);
        archived.settled = true;
        archived.settled_at = Some(crate::model::now_ms());
        archived.run.session = Some(crate::model::Session {
            agent: Agent::Claude,
            id: "session-t9".into(),
        });
        app.store.lock().unwrap().tasks.push(archived);
        super::super::archive::archive_tasks(&app, &["t9".into()])
            .await
            .unwrap();
        app.terms
            .lock()
            .unwrap()
            .insert("t9".into(), exited_terminal().await);
        assert_eq!(tick_terminals(&app, 4).await, ["t9"]);
        let before = super::super::archive::opens();
        for tick in 5..13 {
            tick_terminals(&app, tick).await;
        }
        assert_eq!(super::super::archive::opens() - before, 0);
        assert!(app.task("t9").unwrap().settled, "still archived");
        assert!(app.store.lock().unwrap().tasks.is_empty());
    }

    #[tokio::test]
    async fn agent_time_splits_live_statuses_from_paused_and_closed_hibernation() {
        use super::super::test_support::{TestDir, task, test_terminal};
        use crate::model::StatusTime;
        use std::sync::Arc;
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let mut task = task();
        task.agent = Some(Agent::Claude);
        task.run.running = true;
        app.store.lock().unwrap().tasks.push(task);
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        for state in [AgentState::Working, AgentState::Waiting, AgentState::Idle] {
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                monitor::HookState::new(state, crate::model::now_ms()),
            );
            super::account_time(&app, 1_000);
        }
        app.config.lock().unwrap().stuck_after_min = 1;
        app.activity
            .lock()
            .unwrap()
            .entry("t1".into())
            .or_default()
            .progress(crate::model::now_ms() - 120_000);
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            monitor::HookState::new(AgentState::Working, crate::model::now_ms()),
        );
        super::account_time(&app, 1_000);
        term.pause().unwrap();
        app.with_run("t1", |run| {
            run.paused = true;
            run.hibernated = true;
        })
        .unwrap();
        super::account_time(&app, 5_000);
        term.kill_and_wait().await;
        app.terms.lock().unwrap().remove("t1");
        app.with_run("t1", |run| {
            run.paused = false;
            run.running = false;
        })
        .unwrap();
        super::account_time(&app, 7_000);
        let time = app.run("t1").unwrap().time;
        assert_eq!(
            time,
            StatusTime {
                working_ms: 1_000,
                waiting_ms: 1_000,
                idle_ms: 1_000,
                stuck_ms: 1_000,
                hibernated_ms: 12_000,
            }
        );
        app.store.lock().unwrap().tasks[0].settled = true;
        super::account_time(&app, 9_000);
        assert_eq!(app.run("t1").unwrap().time, time);
        let mut total = StatusTime::default();
        total.merge(&time);
        assert_eq!(total, time);
        app.flush_store().await.unwrap();
        let saved: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(saved.tasks[0].run.time, time);
    }

    #[tokio::test]
    async fn quiet_idle_composers_clear_working_hooks_before_stuck_detection() {
        let grace = 10_000;
        for agent in [Agent::Claude, Agent::Codex, Agent::Smith] {
            for (screen, working, waiting) in [
                ("❯ ", false, false),
                ("❯ draft from the user", true, false),
                ("• Working (19s • esc to interrupt)", true, false),
                ("Do you trust this folder?", false, true),
                ("Still loading", true, false),
            ] {
                let app = app();
                app.config.lock().unwrap().stuck_after_min = 1;
                app.config.lock().unwrap().recovery.stale_working_after_s = grace / 1_000;
                let term = Terminal::spawn_hosted(
                    Spawn {
                        program: "/bin/sh",
                        args: &[
                            "-c".into(),
                            "printf '%s\\n' \"$1\"; exec sleep 30".into(),
                            "fixture".into(),
                            screen.into(),
                        ],
                        cwd: Path::new("/"),
                        env: &[("PATH".into(), "/usr/bin:/bin".into())],
                        cols: 91,
                        rows: 27,
                    },
                    |_| {},
                )
                .unwrap();
                crate::test_wait::timeout(async {
                    while !term
                        .tail(16)
                        .iter()
                        .any(|line| line.contains(screen.trim_end()))
                    {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("fixture painted its status line");
                let at = term.last_output_at().unwrap();
                app.agent_states.lock().unwrap().insert(
                    "t1".into(),
                    monitor::HookState::from_hook(AgentState::Working, at),
                );
                app.activity
                    .lock()
                    .unwrap()
                    .entry("t1".into())
                    .or_default()
                    .progress(at);
                if !working && !waiting {
                    app.config.lock().unwrap().recovery.rereview_on_idle = false;
                    assert_eq!(
                        app.live_status_at("t1", Some(agent), Some(&term), at + grace),
                        TaskStatus::Working
                    );
                    app.config.lock().unwrap().recovery.rereview_on_idle = true;
                    app.compacting.lock().unwrap().insert("t1".into());
                    assert_eq!(
                        app.live_status_at("t1", Some(agent), Some(&term), at + grace),
                        TaskStatus::Working
                    );
                    app.compacting.lock().unwrap().remove("t1");
                }
                let _ = app.live_status_at("t1", Some(agent), Some(&term), at);
                assert_eq!(
                    app.live_status_at("t1", Some(agent), Some(&term), at + grace - 1),
                    if waiting {
                        TaskStatus::Waiting
                    } else {
                        TaskStatus::Working
                    }
                );
                if !working && !waiting {
                    crate::test_wait::timeout(async {
                        while crate::model::now_ms() <= at {
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .unwrap();
                    term.fixture_output("\x1b[H\x1b[2J❯ ".as_bytes());
                    assert!(term.last_output_at().unwrap() > at);
                }
                assert_eq!(
                    app.live_status_at("t1", Some(agent), Some(&term), at + grace),
                    if waiting {
                        TaskStatus::Waiting
                    } else if working {
                        TaskStatus::Working
                    } else {
                        TaskStatus::Idle
                    }
                );
                assert_eq!(
                    app.live_status_at("t1", Some(agent), Some(&term), at + 60_001),
                    if waiting {
                        TaskStatus::Waiting
                    } else if working {
                        TaskStatus::Stuck
                    } else {
                        TaskStatus::Idle
                    }
                );
                assert_eq!(
                    app.agent_states.lock().unwrap()["t1"].state,
                    if working || waiting {
                        AgentState::Working
                    } else {
                        AgentState::Idle
                    }
                );
                if !working && !waiting {
                    app.config.lock().unwrap().recovery.rereview_on_idle = false;
                    term.fixture_output(b"\x1b[H\x1b[2JREADY");
                    let guard_at = crate::model::now_ms().max(term.last_output_at().unwrap());
                    app.agent_states.lock().unwrap().insert(
                        "t1".into(),
                        monitor::HookState::new(AgentState::Working, guard_at),
                    );
                    assert_eq!(
                        app.live_status_at("t1", Some(agent), Some(&term), guard_at + 2_999),
                        TaskStatus::Working
                    );
                    assert_eq!(
                        app.live_status_at("t1", Some(agent), Some(&term), guard_at + 3_000),
                        TaskStatus::Idle
                    );
                }
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn timer_only_codex_screens_need_log_growth_to_avoid_stuck() {
        use super::super::test_support::task;
        use crate::model::{Session, now_ms};
        use std::io::Write;

        async fn paint(term: &Terminal, screen: &str) {
            term.write(format!("{screen}\n").as_bytes()).unwrap();
            crate::test_wait::timeout(async {
                while term.lines(27).join("\n") != screen {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }

        let fixture = include_str!("../../tests/data/session_progress/codex.jsonl");
        let events: Vec<_> = fixture.lines().collect();
        for mode in ["growing", "silent", "missing"] {
            let app = app();
            let home = app.repo.join("home");
            let logs = home.join(".codex/sessions/2026/11/01");
            std::fs::create_dir_all(&logs).unwrap();
            let path = logs.join("rollout-fixture-session.jsonl");
            let mut file = if mode == "missing" {
                None
            } else {
                std::fs::write(&path, format!("{}\n", events[0])).unwrap();
                Some(
                    std::fs::OpenOptions::new()
                        .append(true)
                        .open(&path)
                        .unwrap(),
                )
            };
            *app.codex_questions.lock().unwrap() = crate::codex_questions::Cache::with_home(home);
            app.config.lock().unwrap().stuck_after_min = 10;
            let start = now_ms() - 28 * 60_000;
            let mut task = task();
            task.agent = Some(Agent::Codex);
            task.dispatched_at = Some(start);
            task.add_step("Reason through the change".into(), None);
            task.run.session = Some(Session {
                agent: Agent::Codex,
                id: "session".into(),
            });
            task.run.last_progress_at = Some(start);
            app.store.lock().unwrap().tasks.push(task.clone());
            let term = Terminal::spawn_hosted(
                Spawn {
                    program: "/bin/sh",
                    args: &[
                        "-c".into(),
                        "stty -echo; printf ready; while IFS= read -r line; do printf '\\033[2J\\033[H%s' \"$line\"; done".into(),
                    ],
                    cwd: Path::new("/"),
                    env: &[("PATH".into(), "/usr/bin:/bin".into())],
                    cols: 91,
                    rows: 27,
                },
                |_| {},
            ).unwrap();
            crate::test_wait::timeout(async {
                while term.lines(27).join("\n") != "ready" {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            app.terms
                .lock()
                .unwrap()
                .insert(task.id.clone(), term.clone());
            let mut last = start;
            for tick in 0..=48 {
                let at = start + tick * 20_000;
                let seconds = tick * 20;
                let screen = format!(
                    "Working ({}m {:02}s • esc to interrupt)",
                    seconds / 60,
                    seconds % 60
                );
                paint(&term, &screen).await;
                let changed = app
                    .activity
                    .lock()
                    .unwrap()
                    .entry(task.id.clone())
                    .or_default()
                    .observe(&term.lines(27).join("\n"), at);
                assert_eq!(changed, tick == 0, "only timer digits changed: {mode}");
                if tick > 0 && mode == "growing" {
                    writeln!(file.as_mut().unwrap(), "{}", events[1]).unwrap();
                    last = at;
                }
                assert_eq!(
                    app.live_status_at(&task.id, task.agent, Some(&term), at),
                    if at - last >= 600_000 {
                        TaskStatus::Stuck
                    } else {
                        TaskStatus::Working
                    },
                    "{mode} at {seconds}s"
                );
                assert_eq!(app.run(&task.id).unwrap().last_progress_at, Some(last));
            }
            assert_eq!(
                app.live_status_at(&task.id, task.agent, Some(&term), last + 599_999),
                TaskStatus::Working
            );
            assert_eq!(
                app.live_status_at(&task.id, task.agent, Some(&term), last + 600_000),
                TaskStatus::Stuck
            );
            let view = app.view(&task);
            assert_eq!(view.workspace_status.key, "stuck");
            assert_eq!(view.workspace_status.detail, "No recent output");
            assert_eq!(
                app.view(&app.task(&task.id).unwrap()).last_progress_at,
                Some(last)
            );
            assert_eq!(
                view.workspace_status.needs,
                Some(crate::workspace_status::Need::Stuck)
            );
            app.agent_states.lock().unwrap().insert(
                task.id.clone(),
                monitor::HookState::new(AgentState::Waiting, start),
            );
            assert_eq!(
                app.live_status_at(&task.id, task.agent, Some(&term), last + 600_001),
                TaskStatus::Waiting
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn session_growth_resets_hibernation_even_without_a_status_view() {
        use super::super::test_support::{task, test_terminal};
        use crate::config::Hibernate;
        use crate::model::{Session, StepStatus, now_ms};
        use std::io::Write;
        for agent in [Agent::Codex, Agent::Claude] {
            let app = app();
            let home = app.repo.join("home");
            let relative = if agent == Agent::Codex {
                ".codex/sessions/2026/11/01/rollout-fixture-session.jsonl"
            } else {
                ".claude/projects/-fixture/session.jsonl"
            };
            let path = home.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "{}\n").unwrap();
            *app.codex_questions.lock().unwrap() = crate::codex_questions::Cache::with_home(home);
            {
                let mut config = app.config.lock().unwrap();
                config.hibernate = Hibernate::Pause;
                config.hibernate_after_min = 1;
            }
            let old = now_ms() - 120_000;
            let mut task = task();
            task.agent = Some(agent);
            task.add_step("Finished".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.run.running = true;
            task.run.session = Some(Session {
                agent,
                id: "session".into(),
            });
            task.run.last_progress_at = Some(old);
            app.store.lock().unwrap().tasks.push(task.clone());
            let term = test_terminal().await;
            app.terms
                .lock()
                .unwrap()
                .insert(task.id.clone(), term.clone());
            app.agent_states.lock().unwrap().insert(
                task.id.clone(),
                monitor::HookState::new(AgentState::Idle, old),
            );
            super::observe_session_progress(&app, &task.id, old);
            assert!(super::should_hibernate(&app, &task.id), "{agent:?}");
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let before = now_ms();
            writeln!(file, "{{\"type\":\"reasoning\"}}").unwrap();
            assert!(
                !super::should_hibernate(&app, &task.id),
                "fresh log output delays hibernation: {agent:?}"
            );
            let progress = app.run(&task.id).unwrap().last_progress_at.unwrap();
            assert!(progress >= before);
            assert_eq!(
                app.activity.lock().unwrap()[&task.id].last_progress_at,
                Some(progress)
            );
            term.kill_and_wait().await;
        }
    }
}

#[cfg(test)]
mod tick_stall_tests {
    use super::super::test_support::{self, TestDir, git_workspace};
    use super::super::{Shared, cua, merges};
    use super::apply_events;
    use crate::cua::Action;
    use crate::merge::{CheckRequest, Checks};
    use crate::model::{AgentEvent, StepStatus, now_ms};
    use axum::Json;
    use axum::extract::{Path as UrlPath, State};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    fn add_task(app: &Shared, id: &str, worktree: PathBuf) {
        std::fs::create_dir_all(worktree.join(".treadle")).unwrap();
        let mut task = test_support::task();
        task.id = id.into();
        task.worktree = Some(worktree);
        task.add_step("Work".into(), None);
        app.store.lock().unwrap().tasks.push(task);
    }

    fn two_tasks(dir: &TestDir) -> Shared {
        let mut app = test_support::app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.repo = dir.0.clone();
        inner.dot = dir.0.join(".treadle");
        inner.state_file = inner.dot.join("state.json");
        std::fs::create_dir_all(&inner.dot).unwrap();
        for id in ["t1", "t2"] {
            add_task(&app, id, dir.0.join(id));
        }
        app
    }

    fn finish_step(app: &Shared, id: &str) {
        let path = app.task(id).unwrap().events_file().unwrap();
        crate::client::append_event(
            path.parent().unwrap(),
            path.file_name().unwrap().to_str().unwrap(),
            &AgentEvent::Step {
                id: "1".into(),
                status: Some(StepStatus::Done),
                summary: None,
                verification: None,
                note: None,
            },
        )
        .unwrap();
    }

    /// Applies events in the background and returns once `id`'s step shows
    /// done. The tick itself may still be waiting on the blocked task.
    async fn apply_until_done(
        app: &Shared,
        id: &str,
    ) -> tokio::task::JoinHandle<anyhow::Result<()>> {
        let applying = tokio::spawn({
            let app = app.clone();
            async move { apply_events(&app).await }
        });
        crate::test_wait::timeout(async {
            while app.task(id).unwrap().steps[0].status != StepStatus::Done {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{id}'s step done was not recorded while t1 was blocked"));
        applying
    }

    #[tokio::test]
    async fn a_long_cua_action_does_not_delay_another_tasks_step_done() {
        let dir = TestDir::new();
        let app = two_tasks(&dir);
        let launcher = app.clone();
        let cwd = dir.0.clone();
        let pid = tokio::task::spawn_blocking(move || {
            launcher.cua.execute(
                "t1",
                &cwd,
                Action::Launch {
                    path: "/bin/sleep".into(),
                    build: None,
                    env: vec![],
                    args: vec!["120".into()],
                },
            )
        })
        .await
        .unwrap()
        .unwrap()["pid"]
            .as_i64()
            .unwrap() as i32;
        // cua::execute holds the guard inside spawn_blocking for the whole
        // action; this one runs until the test releases it.
        let guard = app.lifecycle("t1").lock_owned().await;
        let (release, released) = std::sync::mpsc::channel::<()>();
        let action = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let _ = released.recv();
        });
        finish_step(&app, "t1");
        finish_step(&app, "t2");
        let applying = apply_until_done(&app, "t2").await;
        assert!(
            !action.is_finished(),
            "t1's cua action still holds its lock"
        );
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        drop(release);
        action.await.unwrap();
        crate::test_wait::timeout(applying)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        crate::test_wait::timeout(async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("step done reaps the app after the cua action releases its lock");
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[tokio::test]
    async fn a_long_check_does_not_delay_another_tasks_step_done() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        // The check runs until the test releases it.
        let release = dir.0.join("release-check");
        config.merge.check = Some(Checks::Command(format!(
            "while [ ! -e '{}' ]; do sleep 0.02; done",
            release.display()
        )));
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            Ok(())
        })
        .unwrap();
        add_task(&app, "t2", app.dot.join("t2"));
        let check = tokio::spawn(merges::check_task_response(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(CheckRequest::default()),
        ));
        // The log appears once check_task holds t1's lifecycle lock and runs the command.
        let log = app.dot.join("merges").join("t1-1.log");
        crate::test_wait::timeout(async {
            while !log.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("check started");
        // The worker closed its step and ran `treadle check` before the tick read the event.
        finish_step(&app, "t1");
        finish_step(&app, "t2");
        let applying = apply_until_done(&app, "t2").await;
        assert!(!check.is_finished(), "t1's check is still running");
        std::fs::write(&release, "").unwrap();
        let Json(response) = crate::test_wait::timeout(check)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(response.report.unwrap().passed());
        crate::test_wait::timeout(applying)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn idle_app_cleanup_does_not_wait_for_a_busy_owner() {
        let dir = TestDir::new();
        let app = two_tasks(&dir);
        let launcher = app.clone();
        let cwd = dir.0.clone();
        tokio::task::spawn_blocking(move || {
            launcher.cua.execute(
                "t1",
                &cwd,
                Action::Launch {
                    path: "/bin/sleep".into(),
                    build: None,
                    env: vec![],
                    args: vec!["120".into()],
                },
            )
        })
        .await
        .unwrap()
        .unwrap();
        // t1 has no terminal, so it counts as idle and its launch expires after ten minutes.
        let start = now_ms();
        cua::close_idle_apps(&app, start);
        // A merge preparation or landing check holds the owner's lock like this.
        let guard = app.lifecycle("t1").lock_owned().await;
        let (release, released) = std::sync::mpsc::channel::<()>();
        let busy = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let _ = released.recv();
        });
        let cleaner = app.clone();
        crate::test_wait::timeout(tokio::task::spawn_blocking(move || {
            cua::close_idle_apps(&cleaner, start + 600_001)
        }))
        .await
        .expect("idle app cleanup waited for t1's lifecycle lock")
        .unwrap();
        assert!(!busy.is_finished(), "t1 is still busy");
        drop(release);
        busy.await.unwrap();
        cua::close_apps(&app, "t1").await.unwrap();
    }
}

#[cfg(test)]
mod compaction_tests {
    use super::super::{Shared, test_support};
    use super::apply_events;
    use crate::model::{StepStatus, TaskStatus};
    use serde_json::{Value, json};

    /// A dispatched task whose only step is done; it reports from its worktree.
    fn finished_task() -> Shared {
        let app = test_support::app();
        let worktree = app.repo.join("t1");
        std::fs::create_dir_all(worktree.join(".treadle")).unwrap();
        let mut task = test_support::task();
        task.worktree = Some(worktree);
        task.dispatched_at = Some(1);
        task.add_step("Work".into(), None);
        task.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks.push(task);
        app
    }

    /// Runs one Claude hook call in t1's worktree and applies what it wrote.
    async fn hook(app: &Shared, input: Value) {
        let path = app.task("t1").unwrap().events_file().unwrap();
        crate::client::report_claude_hook(
            path.parent().unwrap(),
            path.file_name().unwrap().to_str().unwrap(),
            &input,
        )
        .unwrap();
        apply_events(app).await.unwrap();
    }

    fn compacting(app: &Shared) -> bool {
        app.compacting.lock().unwrap().contains("t1")
    }

    fn review_eligible(app: &Shared) -> bool {
        crate::review::eligible(
            &app.task("t1").unwrap(),
            TaskStatus::Idle,
            compacting(app),
            false,
        )
    }

    #[tokio::test]
    async fn a_turn_end_closes_a_compaction_that_never_reported_its_end() {
        let app = finished_task();
        let idle = json!({
            "hook_event_name": "Notification",
            "notification_type": "idle_prompt",
            "message": "Claude is waiting for your input",
        });
        for end in [json!({"hook_event_name": "Stop"}), idle] {
            hook(&app, json!({"hook_event_name": "PreCompact"})).await;
            assert!(compacting(&app));
            assert!(!review_eligible(&app));
            // A permission prompt is not a turn end.
            hook(
                &app,
                json!({
                    "hook_event_name": "Notification",
                    "notification_type": "permission_prompt",
                    "message": "Claude needs your permission to use Bash",
                }),
            )
            .await;
            assert!(compacting(&app));
            hook(&app, end.clone()).await;
            assert!(!compacting(&app), "{end}");
            assert!(review_eligible(&app), "{end}");
        }
    }

    #[tokio::test]
    async fn a_compact_session_start_still_closes_a_compaction() {
        let app = finished_task();
        hook(&app, json!({"hook_event_name": "PreCompact"})).await;
        assert!(compacting(&app));
        assert!(!review_eligible(&app));
        hook(
            &app,
            json!({"hook_event_name": "SessionStart", "source": "compact"}),
        )
        .await;
        assert!(!compacting(&app));
        assert!(review_eligible(&app));
    }
}
