use super::{Shared, merges::delivery, tell, terminals};
use crate::agent_message::MessageAdapter;
use crate::model::{Agent, AgentState, DeliveryPurpose, PendingDelivery, now_ms};
use crate::pty::Terminal;
use crate::terminal_screen::Screen;
use std::sync::Arc;
use std::time::Duration;

const CONFIRM_SECONDS: u64 = 15;

fn holds_kickoff(adapter: &MessageAdapter, screen: &Screen, text: &str) -> bool {
    adapter.composer(screen).is_some_and(|composer| {
        let draft = crate::agent_message::canonical(&composer.text);
        let kickoff = crate::agent_message::canonical(text);
        !composer.empty
            && (draft == kickoff || (draft.chars().count() >= 64 && kickoff.ends_with(&draft)))
    })
}

fn started(app: &Shared, id: &str, term: &Terminal, agent: Agent) -> bool {
    if !term.has_live_screen() {
        return false;
    }
    let screen = term.read_screen(usize::MAX, 0);
    if app.blocking_prompt(id, term).is_some() {
        return false;
    }
    let reported = app
        .agent_states
        .lock()
        .unwrap()
        .get(id)
        .is_some_and(|hook| hook.state == AgentState::Working);
    reported
        || app.busy_indicator(Some(agent), &screen.lines)
        || app
            .program_status_record(id, term)
            .is_some_and(|record| record.state == crate::pty::program_status::State::Working)
        || MessageAdapter::new(agent)
            .and_then(|adapter| adapter.composer(&screen))
            .is_some_and(|composer| composer.empty)
}

fn current(app: &Shared, id: &str, term: &Arc<Terminal>, started_at: u64) -> bool {
    !app.shutting_down.load(std::sync::atomic::Ordering::Relaxed)
        && app
            .run(id)
            .is_ok_and(|run| run.started_at == Some(started_at) && !run.stopped && !run.hibernated)
        && app.term(id).is_some_and(|live| Arc::ptr_eq(&live, term))
        && term.exit_code().is_none()
        && term.transport_error().is_none()
        && !term.paused()
}

pub(super) async fn confirm(
    app: &Shared,
    id: &str,
    term: &Arc<Terminal>,
    agent: Agent,
    text: &str,
    started_at: u64,
) {
    if crate::pty::Host::in_blocking_pool() {
        return confirm_blocking(&app, &id, &term, agent, &text, started_at).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let term = term.clone();
    let text = text.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(confirm_blocking(&app, &id, &term, agent, &text, started_at))
    })
    .await
}

async fn confirm_blocking(
    app: &Shared,
    id: &str,
    term: &Arc<Terminal>,
    agent: Agent,
    text: &str,
    started_at: u64,
) {
    if let Err(reason) = attempt(app, id, term, agent, text, started_at, CONFIRM_SECONDS).await
        && app
            .run(id)
            .is_ok_and(|run| run.started_at == Some(started_at) && !run.stopped && !run.hibernated)
        && let Err(error) = delivery::failed(
            app,
            id,
            id,
            &tell::Request {
                sender: None,
                text: text.into(),
                now: false,
                timeout: CONFIRM_SECONDS,
            },
            DeliveryPurpose::Kickoff { started_at },
            &tell::Report::failed(reason),
        )
    {
        eprintln!("treadle: saving kickoff delivery for {id}: {error:#}");
    }
}

// A startup draft is already typed. Only submit that draft, never paste it again.
pub(super) async fn retry(
    app: &Shared,
    id: &str,
    pending: &PendingDelivery,
    started_at: u64,
) -> Result<(), String> {
    if crate::pty::Host::in_blocking_pool() {
        return retry_blocking(&app, &id, &pending, started_at).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let pending = pending.clone();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(retry_blocking(&app, &id, &pending, started_at))
    })
    .await
}

async fn retry_blocking(
    app: &Shared,
    id: &str,
    pending: &PendingDelivery,
    started_at: u64,
) -> Result<(), String> {
    if app.run(id).is_ok_and(|run| run.reattached) {
        return Err("kickoff is not replayed after host reattachment".into());
    }
    let term = app.term(id).ok_or("kickoff terminal is missing")?;
    let agent = app.run_agent(id).ok_or("kickoff agent is missing")?;
    attempt(
        app,
        id,
        &term,
        agent,
        &pending.text,
        started_at,
        pending.timeout,
    )
    .await
}

pub(super) fn confirmed(app: &Shared, id: &str) -> bool {
    app.term(id)
        .zip(app.run_agent(id))
        .is_some_and(|(term, agent)| {
            term.exit_code().is_none() && !term.paused() && started(app, id, &term, agent)
        })
}

async fn attempt(
    app: &Shared,
    id: &str,
    term: &Arc<Terminal>,
    agent: Agent,
    text: &str,
    started_at: u64,
    timeout: u64,
) -> Result<(), String> {
    let adapter = MessageAdapter::new(agent).ok_or("agent has no kickoff composer")?;
    let mut deadline = now_ms().saturating_add(timeout.saturating_mul(1000));
    let mut submitted = false;
    loop {
        if !current(app, id, term, started_at) {
            return Err("kickoff run ended or was replaced".into());
        }
        if started(app, id, term, agent) {
            return Ok(());
        }
        if app.blocking_prompt(id, term).is_some() {
            deadline = now_ms().saturating_add(timeout.saturating_mul(1000));
        } else {
            let quiet = term
                .last_output_at()
                .is_some_and(|at| now_ms().saturating_sub(at) >= 1500);
            if !submitted
                && quiet
                && let Ok(_guard) = app.lifecycle(id).try_lock_owned()
                && current(app, id, term, started_at)
            {
                let screen = term.read_screen(usize::MAX, 0);
                if started(app, id, term, agent) {
                    return Ok(());
                }
                if holds_kickoff(&adapter, &screen, text) {
                    let _update_guard = super::agent_updates::launch_guard(app, Some(agent))
                        .map_err(|error| error.1)?;
                    let guarded_app = app.clone();
                    let guarded_term = term.clone();
                    let guarded_id = id.to_owned();
                    let guarded_text = text.to_owned();
                    let guarded_adapter = MessageAdapter::new(agent).unwrap();
                    terminals::write_agent_input(
                        term,
                        app.adapter(Some(agent)).as_ref(),
                        id,
                        crate::interaction::Input {
                            guard: Some(Arc::new(move || {
                                let screen = guarded_term.read_screen(usize::MAX, 0);
                                if current(&guarded_app, &guarded_id, &guarded_term, started_at)
                                    && !started(&guarded_app, &guarded_id, &guarded_term, agent)
                                    && guarded_app
                                        .blocking_prompt(&guarded_id, &guarded_term)
                                        .is_none()
                                    && holds_kickoff(&guarded_adapter, &screen, &guarded_text)
                                {
                                    Ok(())
                                } else {
                                    Err("kickoff composer changed before submission".into())
                                }
                            })),
                            keys: adapter.submit_key().to_vec(),
                            typed: true,
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                    submitted = true;
                }
            }
            if now_ms() >= deadline {
                return Err(
                    "kickoff turn was not confirmed; the starting prompt may still be unsent"
                        .into(),
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, app, task};
    use crate::pty::Spawn;
    use crate::terminal_screen::Screen;

    fn frame(json: &str) -> Vec<u8> {
        let screen: Screen = serde_json::from_str(json).unwrap();
        format!(
            "\x1b[2J\x1b[H\x1b[?2004h{}\x1b[{};{}H",
            screen.lines.join("\r\n"),
            screen.cursor.row + 1,
            screen.cursor.col + 1
        )
        .into_bytes()
    }

    fn captures(agent: Agent) -> (String, Vec<u8>, Vec<u8>) {
        if agent == Agent::Claude {
            (
                crate::agents::review_kickoff("TASK-t537.md"),
                include_bytes!("../../tests/data/claude_21317_kickoff/unsent.ansi").to_vec(),
                include_bytes!("../../tests/data/claude_21317_kickoff/submitted.ansi").to_vec(),
            )
        } else {
            (
                "Startup delivery probe: reply RECEIVED. Do not run commands or change files."
                    .into(),
                frame(include_str!(
                    "../../tests/data/codex_0166_held/cancelled.json"
                )),
                frame(include_str!("../../tests/data/codex_0166_held/after.json")),
            )
        }
    }

    async fn fixture(
        dir: &TestDir,
        agent: Agent,
        before: &[u8],
        after: &[u8],
    ) -> (Shared, Arc<Terminal>) {
        std::fs::write(dir.0.join("before"), before).unwrap();
        std::fs::write(dir.0.join("after"), after).unwrap();
        std::fs::write(dir.0.join("keys"), "").unwrap();
        let app = app();
        app.store
            .lock()
            .unwrap()
            .tasks
            .push(crate::model::TaskRecord {
                agent: Some(agent),
                run: crate::model::RunRecord {
                    started_at: Some(1),
                    running: true,
                    ..Default::default()
                },
                ..task()
            });
        let term = Terminal::spawn_hosted(Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "stty -echo; cat before; while IFS= read -r line; do printf '%s\\n' \"$line\" >>keys; if [ ! -e hold ]; then cat after; fi; done".into()],
            cwd: &dir.0, env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 120, rows: 48,
        }, |_| {}).unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        (app, term)
    }

    fn pending(app: &Shared, text: &str, timeout: u64) {
        delivery::failed(
            app,
            "t1",
            "t1",
            &tell::Request {
                sender: None,
                text: text.into(),
                now: false,
                timeout,
            },
            DeliveryPurpose::Kickoff { started_at: 1 },
            &tell::Report::failed("unsent kickoff"),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn claude_and_codex_unsent_kickoffs_submit_on_retry_without_retyping() {
        for agent in [Agent::Claude, Agent::Codex] {
            let dir = TestDir::new();
            let (text, before, after) = captures(agent);
            std::fs::write(dir.0.join("hold"), "").unwrap();
            let (app, term) = fixture(&dir, agent, &before, &after).await;
            // test-wait: timeout path. The hold file keeps the turn
            // unconfirmed, so the attempt ends at its 2 s deadline. The poll
            // that first sees the composer quiet types Enter before it checks
            // that deadline, so a late poll still submits once.
            assert!(
                attempt(&app, "t1", &term, agent, &text, 1, 2)
                    .await
                    .is_err()
            );
            // The attempt can return before the shell has recorded the Enter.
            crate::test_wait::timeout(async {
                while std::fs::read(dir.0.join("keys")).unwrap().is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(std::fs::read(dir.0.join("keys")).unwrap(), b"\n");
            pending(&app, &text, crate::test_wait::LIMIT.as_secs());
            let first = app.run("t1").unwrap().delivery_retries[0].clone();
            delivery::retry(&app, "t1", first.failed_at).await.unwrap();
            assert_eq!(app.run("t1").unwrap().delivery_retries[0].retries, 0);
            std::fs::remove_file(dir.0.join("hold")).unwrap();
            delivery::retry(&app, "t1", first.failed_at + 60_000)
                .await
                .unwrap();
            assert!(app.run("t1").unwrap().delivery_retries.is_empty());
            term.kill_and_wait().await;
            assert_eq!(std::fs::read(dir.0.join("keys")).unwrap(), b"\n\n");
        }
    }

    #[tokio::test]
    async fn submitted_kickoffs_get_no_extra_enter_and_real_work_reports_count() {
        for agent in [Agent::Claude, Agent::Codex] {
            let dir = TestDir::new();
            let (text, draft, submitted) = captures(agent);
            let (app, term) = fixture(&dir, agent, &submitted, &submitted).await;
            confirm(&app, "t1", &term, agent, &text, 1).await;
            assert!(app.run("t1").unwrap().delivery_retries.is_empty());
            term.kill_and_wait().await;
            assert!(std::fs::read(dir.0.join("keys")).unwrap().is_empty());

            let (app, term) = fixture(&dir, agent, &draft, &submitted).await;
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(AgentState::Working, now_ms()),
            );
            confirm(&app, "t1", &term, agent, &text, 1).await;
            term.kill_and_wait().await;
            assert!(std::fs::read(dir.0.join("keys")).unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn exhausted_kickoff_uses_message_not_delivered_and_clears_after_manual_submission() {
        let dir = TestDir::new();
        let (text, before, after) = captures(Agent::Claude);
        let (app, term) = fixture(&dir, Agent::Claude, &before, &after).await;
        app.config.lock().unwrap().recovery.delivery_retries = 0;
        pending(&app, &text, 2);
        let status = app.view(&app.task("t1").unwrap()).workspace_status;
        assert_eq!(status.key, "waiting");
        assert_eq!(status.name, "Needs you");
        assert_eq!(status.detail, "Message not delivered");
        assert!(app.run("t1").unwrap().delivery_retries[0].exhausted);
        term.fixture_output(&after);
        delivery::retry(&app, "t1", now_ms()).await.unwrap();
        assert!(app.run("t1").unwrap().delivery_retries.is_empty());
        term.kill_and_wait().await;
        assert!(std::fs::read(dir.0.join("keys")).unwrap().is_empty());
    }

    #[tokio::test]
    async fn retry_budget_is_bounded_and_changed_runs_drop_the_pending_kickoff() {
        let dir = TestDir::new();
        let (text, before, after) = captures(Agent::Codex);
        std::fs::write(dir.0.join("hold"), "").unwrap();
        let (app, term) = fixture(&dir, Agent::Codex, &before, &after).await;
        app.config.lock().unwrap().recovery.delivery_retries = 1;
        pending(&app, &text, 2);
        let first = app.run("t1").unwrap().delivery_retries[0].clone();
        delivery::retry(&app, "t1", first.failed_at + 60_000)
            .await
            .unwrap();
        let run = app.run("t1").unwrap();
        assert_eq!(run.delivery_retries[0].retries, 1);
        assert!(run.delivery_retries[0].exhausted);
        delivery::retry(&app, "t1", first.failed_at + 120_000)
            .await
            .unwrap();
        app.with_run("t1", |run| run.started_at = Some(2)).unwrap();
        delivery::retry(&app, "t1", first.failed_at + 180_000)
            .await
            .unwrap();
        assert!(app.run("t1").unwrap().delivery_retries.is_empty());
        term.kill_and_wait().await;
        assert_eq!(std::fs::read(dir.0.join("keys")).unwrap(), b"\n");
    }

    #[tokio::test]
    async fn unrelated_drafts_and_blocking_dialogs_get_no_submit_key() {
        let dir = TestDir::new();
        let (text, _, after) = captures(Agent::Claude);
        let draft = b"\x1b[2J\x1b[H\x1b[?2004h\r\n\xe2\x9d\xaf My own draft\x1b[2;3H";
        let (app, term) = fixture(&dir, Agent::Claude, draft, &after).await;
        assert!(
            attempt(&app, "t1", &term, Agent::Claude, &text, 1, 2)
                .await
                .is_err()
        );
        pending(&app, &text, 2);
        term.fixture_output(b"\x1b[2J\x1b[HTrust this folder?");
        let first = app.run("t1").unwrap().delivery_retries[0].clone();
        delivery::retry(&app, "t1", first.failed_at + 60_000)
            .await
            .unwrap();
        assert_eq!(app.run("t1").unwrap().delivery_retries[0].retries, 0);
        term.kill_and_wait().await;
        assert!(std::fs::read(dir.0.join("keys")).unwrap().is_empty());
    }

    #[tokio::test]
    async fn reviewer_kickoff_failure_is_visible_on_its_target_workspace() {
        let dir = TestDir::new();
        let (text, before, after) = captures(Agent::Claude);
        let (app, term) = fixture(&dir, Agent::Claude, &before, &after).await;
        app.config.lock().unwrap().recovery.delivery_retries = 0;
        app.with_task("t1", |reviewer| {
            reviewer.review_of = Some("t2".into());
            Ok(())
        })
        .unwrap();
        let mut target = task();
        target.id = "t2".into();
        target.add_step("Build".into(), None);
        target.steps[0].status = crate::model::StepStatus::Done;
        target.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"t1", "state":"running", "at_steps":1, "requested_at":1})).unwrap());
        app.store.lock().unwrap().tasks.push(target);
        pending(&app, &text, 2);
        let status = app.view(&app.task("t2").unwrap()).workspace_status;
        assert_eq!(status.key, "waiting");
        assert_eq!(status.detail, "Message not delivered");
        assert_eq!(status.source_task.as_deref(), Some("t1"));
        term.kill_and_wait().await;
    }
}
