use super::{App, ROOT, Shared};
use crate::adapters::{AgentError, ErrorKind};
use crate::agent_message::MessageAdapter;
use crate::config::AutoRecovery;
use crate::model::{Agent, AgentState, now_ms};
use crate::pty::{Terminal, program_status};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

mod reset;

#[derive(Default)]
pub(super) struct Cache {
    generations: Mutex<HashMap<String, u64>>,
    states: Mutex<HashMap<String, Recovery>>,
    attachment_failures: Mutex<HashMap<String, String>>,
}

pub(super) fn attachment_failure(app: &App, id: &str) -> Option<String> {
    app.agent_errors
        .attachment_failures
        .lock()
        .unwrap()
        .get(id)
        .cloned()
}

pub(super) fn record_attachment_failure(app: &App, id: &str, reason: String) {
    cancel(app, id);
    app.agent_errors
        .attachment_failures
        .lock()
        .unwrap()
        .insert(id.into(), reason);
}

pub(super) fn clear_attachment_failure(app: &App, id: &str) {
    app.agent_errors
        .attachment_failures
        .lock()
        .unwrap()
        .remove(id);
}

#[derive(Clone)]
struct Recovery {
    terminal: Weak<Terminal>,
    generation: u64,
    input: u64,
    error: AgentError,
    tries: u64,
    unknown_tries: u64,
    due: Option<u64>,
    inflight: bool,
    cancelled: bool,
    failure: Option<String>,
}

impl Recovery {
    fn allowed(&self, config: &AutoRecovery) -> bool {
        self.error.kind != ErrorKind::NotRetryable
            && self.failure.is_none()
            && config
                .agent_error_retries
                .is_none_or(|limit| self.tries < limit)
            && (self.error.kind != ErrorKind::Unknown || self.unknown_tries == 0)
    }

    fn plan(&mut self, config: &AutoRecovery, now: u64) {
        if self.cancelled || !self.allowed(config) {
            self.due = None;
        } else if self.due.is_none() {
            let waits = &config.agent_error_wait_s;
            let tries = if self.error.kind == ErrorKind::Unknown {
                0
            } else {
                self.tries
            };
            let index = usize::try_from(tries)
                .unwrap_or(usize::MAX)
                .min(waits.len() - 1);
            self.due = Some(
                if self.error.kind == ErrorKind::UsageLimit
                    && let Some(reset) = reset::at(&self.error.line, now)
                {
                    reset.max(now).saturating_add(60_000)
                } else {
                    now.saturating_add(waits[index].saturating_mul(1000))
                },
            );
        }
    }
}

impl Cache {
    fn generation(&self, id: &str) -> u64 {
        self.generations
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or(0)
    }
}

pub(super) fn cancel(app: &App, id: &str) {
    let mut generations = app.agent_errors.generations.lock().unwrap();
    let generation = generations.entry(id.into()).or_default();
    *generation = generation.wrapping_add(1);
}

fn eligible(app: &App, id: &str) -> bool {
    if attachment_failure(app, id).is_some() {
        return false;
    }
    if app
        .term(id)
        .is_some_and(|term| term.transport_error().is_some() || term.closed_when_idle())
    {
        return false;
    }
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed)
        || app.starting.lock().unwrap().contains(id)
        || !matches!(app.run_agent(id), Some(Agent::Claude | Agent::Codex))
    {
        return false;
    }
    let Ok(run) = app.run(id) else {
        return false;
    };
    if run.stopped || run.hibernated || run.paused {
        return false;
    }
    id == ROOT
        || app.task(id).is_ok_and(|task| {
            let progress = task.progress();
            !task.settled && (progress.total == 0 || progress.done < progress.total)
        })
}

fn working(app: &App, id: &str, term: &Terminal, now: u64) -> bool {
    if term.exit_code().is_some() {
        return false;
    }
    let lines = term.observed_screen().lines;
    if app.busy_indicator(app.run_agent(id), &lines) {
        return true;
    }
    let hook = app.agent_states.lock().unwrap().get(id).copied();
    if hook.is_some_and(|hook| {
        hook.state == AgentState::Working && now.saturating_sub(hook.at) < super::WORKING_WINDOW_MS
    }) {
        return true;
    }
    app.run(id)
        .ok()
        .and_then(|run| {
            term.program_status_for(&run)
                .into_iter()
                .max_by_key(|record| record.received_at)
        })
        .is_some_and(|record| {
            record.state == program_status::State::Working
                && now.saturating_sub(record.received_at) < super::WORKING_WINDOW_MS
        })
}

fn error(app: &App, id: &str, term: &Terminal) -> Option<AgentError> {
    let adapter = app.adapter(app.run_agent(id))?;
    let run = app.run(id).ok()?;
    let screen = term.observed_screen();
    let reported = term
        .program_status_for(&run)
        .into_iter()
        .max_by_key(|record| record.received_at);
    let signal = reported
        .and_then(|record| {
            if record.state == program_status::State::Error {
                let error = adapter.errors.classify(
                    record
                        .msg
                        .unwrap_or_else(|| "Agent reported an error".into()),
                );
                // An arbitrary program can report an error while its caller is still running.
                (error.kind != ErrorKind::Unknown
                    || app
                        .run_agent(id)
                        .and_then(MessageAdapter::new)
                        .is_some_and(|adapter| adapter.composer(&screen).is_some()))
                .then_some(error)
            } else if record.state == program_status::State::Blocked
                && record.kind == Some(program_status::Kind::Auth)
            {
                Some(AgentError {
                    kind: ErrorKind::NotRetryable,
                    line: record.msg.unwrap_or_else(|| "Agent login required".into()),
                })
            } else {
                None
            }
        })
        .or_else(|| adapter.errors.detect(&screen.lines));
    if let Some(code) = term.exit_code() {
        if code == 0 || term.stop_requested() {
            return None;
        }
        let progress = if id == ROOT {
            app.overall()
        } else {
            app.task(id).ok()?.progress()
        };
        if progress.total == 0 || progress.done == progress.total {
            return None;
        }
        return Some(
            signal
                .filter(|error| error.kind == ErrorKind::NotRetryable)
                .unwrap_or_else(|| AgentError {
                    kind: ErrorKind::Crash,
                    line: format!("Agent process exited with code {code}"),
                }),
        );
    }
    signal
}

fn has_draft(app: &App, id: &str, term: &Terminal) -> bool {
    app.run_agent(id)
        .and_then(MessageAdapter::new)
        .and_then(|adapter| adapter.composer(&term.observed_screen()))
        .is_some_and(|composer| !composer.empty)
}

fn observe(app: &App, id: &str, now: u64) {
    if app
        .agent_errors
        .states
        .lock()
        .unwrap()
        .get(id)
        .is_some_and(|state| state.inflight)
    {
        return;
    }
    let Some(term) = app.term(id).filter(|_| eligible(app, id)) else {
        app.agent_errors.states.lock().unwrap().remove(id);
        return;
    };
    let generation = app.agent_errors.generation(id);
    let input = term.input_generation();
    let busy = working(app, id, &term, now);
    let draft = has_draft(app, id, &term);
    let error = error(app, id, &term);
    let config = app.config.lock().unwrap().recovery.clone();
    let mut states = app.agent_errors.states.lock().unwrap();
    if states
        .get(id)
        .is_some_and(|state| !state.terminal.ptr_eq(&Arc::downgrade(&term)))
    {
        states.remove(id);
    }
    if let Some(state) = states.get_mut(id)
        && (generation != state.generation || input != state.input || draft)
    {
        state.cancelled = true;
        state.due = None;
        state.generation = generation;
        state.input = input;
    }
    if busy {
        if states.get(id).is_some_and(|state| state.cancelled) {
            states.remove(id);
        } else if let Some(state) = states.get_mut(id) {
            state.due = None;
        }
        return;
    }
    let Some(error) = error else {
        states.remove(id);
        return;
    };
    if draft && !states.contains_key(id) {
        return;
    }
    let state = states.entry(id.into()).or_insert_with(|| Recovery {
        terminal: Arc::downgrade(&term),
        generation,
        input,
        error: error.clone(),
        tries: 0,
        unknown_tries: 0,
        due: None,
        inflight: false,
        cancelled: false,
        failure: None,
    });
    state.error = error;
    state.plan(&config, now);
}

pub(super) fn schedule(app: &Shared) {
    let now = now_ms();
    let ids: Vec<_> = app.terms.lock().unwrap().keys().cloned().collect();
    for id in ids {
        observe(app, &id, now);
        let due = {
            let mut states = app.agent_errors.states.lock().unwrap();
            states.get_mut(&id).is_some_and(|state| {
                if !state.inflight && state.due.is_some_and(|due| now >= due) {
                    state.inflight = true;
                    true
                } else {
                    false
                }
            })
        };
        if due {
            let app = app.clone();
            tokio::spawn(async move {
                retry(&app, &id, now).await;
            });
        }
    }
}

fn current(app: &App, id: &str) -> Option<Recovery> {
    let now = now_ms();
    observe(app, id, now);
    let state = app.agent_errors.states.lock().unwrap().get(id)?.clone();
    let term = app.term(id)?;
    if !eligible(app, id)
        || state.cancelled
        || state.generation != app.agent_errors.generation(id)
        || state.input != term.input_generation()
        || working(app, id, &term, now)
        || has_draft(app, id, &term)
    {
        return None;
    }
    let config = app.config.lock().unwrap().recovery.clone();
    (state.due.is_some() || state.inflight || !state.allowed(&config)).then_some(state)
}

pub(super) fn row(app: &App, id: &str) -> Option<crate::workspace_status::WorkspaceStatus> {
    if let Some(reason) = attachment_failure(app, id) {
        let mut row = crate::workspace_status::WorkspaceStatus::new("agent_error");
        row.detail = reason.clone();
        row.needs = Some(crate::workspace_status::Need::Blocked { reason });
        row.source_task = Some(id.into());
        return Some(row);
    }
    let state = current(app, id)?;
    let config = app.config.lock().unwrap().recovery.clone();
    let exhausted = !state.allowed(&config) && !state.inflight;
    let mut row = crate::workspace_status::WorkspaceStatus::new(if exhausted {
        "agent_error"
    } else {
        "retrying"
    });
    let label = if exhausted {
        "Agent error"
    } else {
        match state.error.kind {
            ErrorKind::Busy => "Model busy",
            ErrorKind::UsageLimit => "Usage limit",
            _ => "Retrying after error",
        }
    };
    row.name = label.into();
    row.detail = label.into();
    // A usage limit can last hours: the person may switch the agent or take
    // over rather than wait for the reset.
    if !exhausted && state.error.kind == ErrorKind::UsageLimit {
        let reason = state.due.map_or_else(
            || "Usage limit: Treadle continues it when the limit resets".into(),
            |due| {
                format!(
                    "Usage limit: Treadle continues it at {}",
                    reset::format_local(due)
                )
            },
        );
        row.needs = Some(crate::workspace_status::Need::Blocked { reason });
    }
    row.source_task = Some(id.into());
    Some(row)
}

pub(super) fn report_note(app: &App, id: &str) -> Option<String> {
    if let Some(reason) = attachment_failure(app, id) {
        return Some(reason);
    }
    let state = current(app, id)?;
    let limit = app.config.lock().unwrap().recovery.agent_error_retries;
    let next = state.due.map_or_else(
        || {
            if state.inflight {
                "in progress".into()
            } else {
                "none".into()
            }
        },
        reset::format_local,
    );
    let count = limit.map_or_else(
        || format!("{} (no limit)", state.tries),
        |limit| format!("{} of {limit}", state.tries),
    );
    let mut note = format!(
        "Agent error: {}\nNext try: {next}\nTries: {count}",
        state.error.line
    );
    if let Some(failure) = state.failure {
        note.push_str(&format!("\nRecovery stopped: {failure}"));
    }
    Some(note)
}

async fn retry(app: &Shared, id: &str, now: u64) {
    if crate::pty::Host::in_blocking_pool() {
        return retry_blocking(&app, &id, now).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(retry_blocking(&app, &id, now))).await
}

async fn retry_blocking(app: &Shared, id: &str, now: u64) {
    let result = try_retry(app, id, now).await;
    if let Some(state) = app.agent_errors.states.lock().unwrap().get_mut(id) {
        state.inflight = false;
        if let Err(reason) = result {
            state.failure = Some(reason);
            state.due = None;
        }
    }
}

async fn try_retry(app: &Shared, id: &str, now: u64) -> Result<(), String> {
    let owner = super::lifecycle::owner_lifecycle(app, id).map_err(|error| error.1)?;
    let _owner = match owner.as_ref().map(|lock| lock.try_lock()) {
        Some(Ok(guard)) => Some(guard),
        Some(Err(_)) => return Ok(()),
        None => None,
    };
    let Ok(_guard) = app.lifecycle(id).try_lock_owned() else {
        return Ok(());
    };
    let Some(term) = app.term(id).filter(|_| eligible(app, id)) else {
        return Ok(());
    };
    let config = app.config.lock().unwrap().recovery.clone();
    let generation = app.agent_errors.generation(id);
    if working(app, id, &term, now) || has_draft(app, id, &term) || error(app, id, &term).is_none()
    {
        return Ok(());
    }
    let error = {
        let mut states = app.agent_errors.states.lock().unwrap();
        let Some(state) = states.get_mut(id) else {
            return Ok(());
        };
        if state.cancelled
            || generation != state.generation
            || term.input_generation() != state.input
            || !state.terminal.ptr_eq(&Arc::downgrade(&term))
            || !state.allowed(&config)
            || state.due.is_none_or(|due| due > now)
        {
            return Ok(());
        }
        state.tries = state.tries.saturating_add(1);
        if state.error.kind == ErrorKind::Unknown {
            state.unknown_tries += 1;
        }
        state.due = None;
        state.error.clone()
    };
    if error.kind == ErrorKind::Crash {
        super::restore::resume_crashed_locked(app, id)
            .await
            .map_err(|error| error.1)?;
    }
    // Input may have arrived while the saved conversation was being launched.
    if generation != app.agent_errors.generation(id) {
        return Ok(());
    }
    let reason: String = error
        .line
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let request = super::tell::Request {
        sender: None,
        text: format!("The last turn ended with an error ({reason}). Continue where you left off."),
        now: false,
        timeout: 15,
    };
    let report = super::tell::deliver_locked(
        app,
        id,
        &request,
        tokio::time::Instant::now() + std::time::Duration::from_secs(request.timeout),
        true,
    )
    .await
    .map_err(|error| error.to_string())?;
    super::tell::remember(app, id, &request, &report);
    // The automatic tell records one generation of its own. Any other tell cancels it.
    let next_generation = app.agent_errors.generation(id);
    let term = app
        .term(id)
        .ok_or_else(|| "Agent terminal is unavailable".to_string())?;
    let mut states = app.agent_errors.states.lock().unwrap();
    if let Some(state) = states.get_mut(id) {
        state.terminal = Arc::downgrade(&term);
        state.input = term.input_generation();
        state.generation = next_generation;
        state.cancelled = next_generation != generation.wrapping_add(1);
        if !matches!(
            report.state,
            super::tell::DeliveryState::Delivered
                | super::tell::DeliveryState::Steered
                | super::tell::DeliveryState::Queued
        ) {
            state.failure = Some(
                report
                    .reason
                    .unwrap_or_else(|| "Follow-up delivery was not verified".into()),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{app, task, test_terminal};
    use super::*;
    use crate::model::{Session, StepStatus};

    async fn fixture() -> (Shared, Arc<Terminal>, u64) {
        let app = app();
        let mut task = task();
        task.agent = Some(Agent::Claude);
        task.dispatched_at = Some(1);
        task.run.running = true;
        task.add_step("Unfinished work".into(), None);
        app.store.lock().unwrap().tasks.push(task);
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        paint(&term, "API Error: 529 Overloaded");
        let now = term.last_output_at().unwrap() + super::super::WORKING_WINDOW_MS;
        (app, term, now)
    }

    fn paint(term: &Terminal, text: &str) {
        term.fixture_output(format!("\x1b[2J\x1b[H{text}\r\n\r\n❯ ").as_bytes());
    }

    fn saved(app: &App) -> Recovery {
        app.agent_errors.states.lock().unwrap()["t1"].clone()
    }

    #[tokio::test]
    async fn waits_are_stable_and_repeat_the_last_backoff() {
        let (app, term, now) = fixture().await;
        observe(&app, "t1", now);
        assert_eq!(saved(&app).due, Some(now + 60_000));
        observe(&app, "t1", now + 10_000);
        assert_eq!(saved(&app).due, Some(now + 60_000));
        for (tries, wait) in [(1, 120), (2, 300), (3, 600), (4, 900), (11, 900)] {
            {
                let mut states = app.agent_errors.states.lock().unwrap();
                let state = states.get_mut("t1").unwrap();
                state.tries = tries;
                state.due = None;
            }
            observe(&app, "t1", now);
            assert_eq!(saved(&app).due, Some(now + wait * 1000));
        }
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn usage_reset_wait_is_not_recomputed_on_each_tick() {
        let (app, term, _) = fixture().await;
        paint(&term, "Usage limit resets 2026-11-03 17:00 UTC");
        let now = 1_793_721_600_000; // 2026-11-03 16:00 UTC
        observe(&app, "t1", now);
        let due = saved(&app).due.unwrap();
        assert_eq!(due, now + 3_600_000 + 60_000);
        observe(&app, "t1", due);
        assert_eq!(saved(&app).due, Some(due));
        paint(&term, "Usage limit. Try again later.");
        app.agent_errors.states.lock().unwrap().clear();
        observe(&app, "t1", now);
        assert_eq!(saved(&app).due, Some(now + 60_000));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn working_drops_the_pending_try_but_preserves_the_budget_for_another_error() {
        let (app, term, now) = fixture().await;
        observe(&app, "t1", now);
        app.agent_errors
            .states
            .lock()
            .unwrap()
            .get_mut("t1")
            .unwrap()
            .tries = 3;
        paint(&term, "Working (esc to interrupt)");
        observe(&app, "t1", now + 1);
        assert_eq!(saved(&app).due, None);
        paint(&term, "API Error: 529 Overloaded");
        observe(&app, "t1", now + 2);
        assert_eq!(saved(&app).tries, 3);
        assert_eq!(saved(&app).due, Some(now + 2 + 600_000));
        paint(&term, "Finished the work.");
        observe(&app, "t1", now + 3);
        assert!(!app.agent_errors.states.lock().unwrap().contains_key("t1"));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn input_tells_stop_hibernate_settle_and_drafts_cancel_pending_retries() {
        for action in [
            "input",
            "tell",
            "stop",
            "hibernate",
            "settle",
            "draft",
            "kill",
        ] {
            let (app, term, now) = fixture().await;
            observe(&app, "t1", now);
            match action {
                "input" => term.viewer_input(b"x").unwrap(),
                "tell" => cancel(&app, "t1"),
                "stop" => {
                    app.with_run("t1", |run| run.stopped = true).unwrap();
                }
                "hibernate" => {
                    app.with_run("t1", |run| run.hibernated = true).unwrap();
                }
                "settle" => {
                    app.with_task("t1", |task| {
                        task.settled = true;
                        Ok(())
                    })
                    .unwrap();
                }
                "draft" => paint(&term, "API Error: 529 Overloaded\r\n\r\n❯ user draft"),
                "kill" => term.kill_and_wait().await,
                _ => unreachable!(),
            }
            observe(&app, "t1", now + 1);
            observe(&app, "t1", now + 2);
            assert!(
                app.agent_errors
                    .states
                    .lock()
                    .unwrap()
                    .get("t1")
                    .is_none_or(|state| state.due.is_none()),
                "{action}"
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn retry_limits_and_unknown_errors_do_not_loop_forever() {
        let (app, term, now) = fixture().await;
        observe(&app, "t1", now);
        let mut state = saved(&app);
        let mut config = app.config.lock().unwrap().recovery.clone();
        state.tries = 12;
        state.due = None;
        state.plan(&config, now);
        assert_eq!(state.due, None);
        config.agent_error_retries = None;
        state.plan(&config, now);
        assert_eq!(state.due, Some(now + 900_000));
        config.agent_error_retries = Some(0);
        state.plan(&config, now);
        assert_eq!(state.due, None);
        config.agent_error_retries = None;
        state.error.kind = ErrorKind::Unknown;
        state.unknown_tries = 0;
        state.plan(&config, now);
        assert_eq!(state.due, Some(now + 60_000));
        state.unknown_tries = 1;
        state.plan(&config, now);
        assert_eq!(state.due, None);
        state.error.kind = ErrorKind::NotRetryable;
        state.plan(&config, now);
        assert_eq!(state.due, None);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn program_error_and_auth_signals_supplement_the_screen() {
        let (app, term, now) = fixture().await;
        paint(&term, "");
        term.fixture_output(b"\x1b]7501;state=error:msg=Q29ubmVjdGlvbiByZXNldA==\x07");
        observe(&app, "t1", now);
        assert_eq!(saved(&app).error.kind, ErrorKind::Network);
        term.fixture_output(b"\x1b]7501;state=blocked:kind=auth\x07");
        observe(&app, "t1", now);
        assert_eq!(saved(&app).error.kind, ErrorKind::NotRetryable);
        assert_eq!(saved(&app).due, None);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn crashes_require_unfinished_steps_and_an_unrequested_nonzero_exit() {
        let app = app();
        let mut task = task();
        task.agent = Some(Agent::Codex);
        task.add_step("Work".into(), None);
        app.store.lock().unwrap().tasks.push(task);
        let term = Terminal::spawn_hosted(
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "exit 17".into()],
                cwd: std::path::Path::new("/"),
                env: &[],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap();
        crate::test_wait::timeout(async {
            while term.exit_code().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        observe(&app, "t1", now_ms());
        assert_eq!(saved(&app).error.kind, ErrorKind::Crash);
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        observe(&app, "t1", now_ms());
        assert!(app.agent_errors.states.lock().unwrap().is_empty());
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::InProgress;
            Ok(())
        })
        .unwrap();
        observe(&app, "t1", now_ms());
        assert!(
            super::super::restore::resume_crashed_locked(&app, "t1")
                .await
                .unwrap_err()
                .1
                .contains("No saved conversation")
        );
    }

    #[tokio::test]
    async fn follow_up_uses_normal_tell_and_does_not_overwrite_a_draft() {
        for mode in ["idle", "draft"] {
            let (dir, app, term) = super::super::tell::message_fixture(Agent::Claude, mode).await;
            if mode == "idle" {
                paint(&term, "API Error: 529 Overloaded");
            }
            let now = now_ms() + 4000;
            observe(&app, ROOT, now);
            if mode == "idle" {
                retry(&app, ROOT, now + 60_000).await;
                let events = std::fs::read_to_string(dir.0.join("events")).unwrap();
                assert!(
                    events.contains("The last turn ended with an error"),
                    "{events}"
                );
                let state = app.agent_errors.states.lock().unwrap()[ROOT].clone();
                assert_eq!(state.tries, 1);
                assert!(state.failure.is_none(), "{:?}", state.failure);
                assert!(!state.cancelled);
            } else {
                assert!(app.agent_errors.states.lock().unwrap().is_empty());
                assert!(!dir.0.join("events").exists());
            }
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn crash_retry_resumes_the_same_conversation_before_following_up() {
        use std::os::unix::fs::PermissionsExt;
        let app = app();
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        let launcher = app.dot.join("fixture-codex");
        let args_log = app.dot.join("resume-args");
        let events = app.dot.join("resume-events");
        std::fs::write(&launcher, format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec /usr/bin/python3 '{}' codex idle '{}'\n",
            args_log.display(), std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py").display(), events.display(),
        )).unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.config
            .lock()
            .unwrap()
            .agents
            .insert("codex".into(), serde_json::json!({"command": launcher}));
        let mut task = task();
        task.agent = Some(Agent::Codex);
        task.manual = true;
        task.worktree = Some(app.repo.clone());
        task.run.session = Some(Session {
            agent: Agent::Codex,
            id: "saved-conversation".into(),
        });
        task.add_step("Unfinished work".into(), None);
        app.store.lock().unwrap().tasks.push(task);
        let crashed = Terminal::spawn_hosted(
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "exit 17".into()],
                cwd: &app.repo,
                env: &[],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap();
        crate::test_wait::timeout(async {
            while crashed.exit_code().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        app.terms
            .lock()
            .unwrap()
            .insert("t1".into(), crashed.clone());
        let now = now_ms();
        observe(&app, "t1", now);
        retry(&app, "t1", now + 60_000).await;
        let resumed = app.term("t1").unwrap();
        assert!(!Arc::ptr_eq(&crashed, &resumed));
        let state = saved(&app);
        assert_eq!(state.tries, 1);
        assert!(state.failure.is_none(), "{:?}", state.failure);
        assert_eq!(
            app.run("t1").unwrap().session.unwrap().id,
            "saved-conversation"
        );
        assert!(
            std::fs::read_to_string(args_log)
                .unwrap()
                .contains("resume\nsaved-conversation")
        );
        assert!(
            std::fs::read_to_string(events)
                .unwrap()
                .contains("The last turn ended with an error")
        );
        resumed.kill_and_wait().await;
    }

    #[tokio::test]
    async fn report_has_details_while_waiting_and_exhausted_rows_stay_short() {
        let (app, term, _) = fixture().await;
        for (line, label) in [
            ("API Error: 529 Overloaded", "Model busy"),
            ("Usage limit. Try again later.", "Usage limit"),
            ("Connection error: offline", "Retrying after error"),
            ("API Error: Unexpected response", "Retrying after error"),
        ] {
            app.agent_errors.states.lock().unwrap().clear();
            paint(&term, line);
            let task = app.task("t1").unwrap();
            let view = app.view(&task);
            assert_eq!(view.status, crate::model::TaskStatus::Waiting);
            let row = view.workspace_status;
            assert_eq!(row.primary_description(), label);
            assert!(row.primary_description().split_whitespace().count() <= 3);
            assert_eq!(row.merge.key, "none");
            // Only a usage limit, which can last hours, asks for the person.
            let limit = label == "Usage limit";
            assert_eq!(row.needs_you(), limit, "{label}");
            assert_eq!(row.agents[0].status.needs_you(), limit, "{label}");
            if limit {
                let Some(crate::workspace_status::Need::Blocked { reason }) = &row.needs else {
                    panic!("{row:?}");
                };
                assert!(
                    reason.starts_with("Usage limit: Treadle continues it at "),
                    "{reason}"
                );
                assert!(view.need_id.is_some());
            } else {
                assert_eq!(row.needs, None);
            }
            assert!(row.agents[0].status.agent_row_mark());
            let axum::Json(report) = super::super::workspaces::get_report(
                axum::extract::State(app.clone()),
                axum::extract::Path("t1".into()),
            )
            .await
            .unwrap();
            let note = report.agents[0].notes.last().unwrap();
            assert!(note.contains(line), "{note}");
            assert!(note.contains("Next try: 20"), "{note}");
            assert!(note.contains("Tries: 0 of 12"), "{note}");
            {
                let mut states = app.agent_errors.states.lock().unwrap();
                let state = states.get_mut("t1").unwrap();
                state.tries = 12;
                state.due = None;
            }
            let row = app.view(&task).workspace_status;
            assert_eq!(row.primary_description(), "Agent error");
            assert!(row.needs_you());
            assert!(row.needs.is_some());
            assert!(row.agents[0].status.agent_row_mark());
            assert!(
                report_note(&app, "t1")
                    .unwrap()
                    .contains("Next try: none\nTries: 12 of 12")
            );
        }
        app.agent_errors.states.lock().unwrap().clear();
        paint(&term, "Login expired");
        let row = app.view(&app.task("t1").unwrap()).workspace_status;
        assert_eq!(row.primary_description(), "Agent error");
        assert!(row.needs_you());
        assert_eq!(saved(&app).tries, 0);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn scheduler_respects_locks_and_only_delivers_one_follow_up() {
        let (dir, app, term) = super::super::tell::message_fixture(Agent::Claude, "idle").await;
        paint(&term, "API Error: 529 Overloaded");
        observe(&app, ROOT, now_ms());
        app.agent_errors
            .states
            .lock()
            .unwrap()
            .get_mut(ROOT)
            .unwrap()
            .due = Some(0);
        let lock = app.lifecycle(ROOT).lock_owned().await;
        schedule(&app);
        schedule(&app);
        crate::test_wait::timeout(async {
            loop {
                if !app.agent_errors.states.lock().unwrap()[ROOT].inflight {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(app.agent_errors.states.lock().unwrap()[ROOT].tries, 0);
        drop(lock);
        schedule(&app);
        schedule(&app);
        crate::test_wait::timeout(async {
            loop {
                let done = app
                    .agent_errors
                    .states
                    .lock()
                    .unwrap()
                    .get(ROOT)
                    .is_some_and(|s| s.tries == 1 && !s.inflight);
                if done {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let events = std::fs::read_to_string(dir.0.join("events")).unwrap();
        assert_eq!(
            events
                .lines()
                .filter(|line| line.contains("\"event\": \"text\""))
                .count(),
            1,
            "{events}"
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn draft_or_new_input_between_scheduling_and_delivery_prevents_a_retry() {
        let (dir, app, term) = super::super::tell::message_fixture(Agent::Claude, "idle").await;
        paint(&term, "API Error: 529 Overloaded");
        let now = now_ms();
        observe(&app, ROOT, now);
        term.viewer_input(b"x").unwrap();
        retry(&app, ROOT, now + 60_000).await;
        assert_eq!(app.agent_errors.states.lock().unwrap()[ROOT].tries, 0);
        assert!(
            !std::fs::read_to_string(dir.0.join("events"))
                .unwrap_or_default()
                .contains("The last turn ended")
        );
        term.kill_and_wait().await;
    }

    #[test]
    fn cancellation_is_scoped_to_the_agent() {
        let app = super::super::test_support::app();
        cancel(&app, "t1");
        assert_eq!(app.agent_errors.generation("t1"), 1);
        assert_eq!(app.agent_errors.generation("t2"), 0);
    }

    #[tokio::test]
    async fn input_and_explicit_stop_have_distinct_signals() {
        let term = super::super::test_support::test_terminal().await;
        assert_eq!(term.input_generation(), 0);
        term.viewer_input(b"x").unwrap();
        term.typed_input(b"y").unwrap();
        assert_eq!(term.input_generation(), 2);
        assert!(!term.stop_requested());
        term.kill_and_wait().await;
        assert!(term.stop_requested());
    }
}
