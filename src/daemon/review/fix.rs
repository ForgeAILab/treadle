use super::super::lifecycle::{owner_lifecycle, wake_locked};
use super::super::{Shared, tell};
use crate::model::{Agent, TaskRecord, TaskStatus};
use crate::review::{ReviewState, fix_message};
use std::time::Duration;

/// A plain shell can't read findings; they go to the task's lead.
fn shell_lead(task: &TaskRecord) -> Option<&str> {
    (task.agent == Some(Agent::Shell))
        .then_some(task.lead.as_deref())
        .flatten()
}

/// The detail for requested changes on a task whose terminal is a plain shell.
pub(in crate::daemon) fn shell_detail(
    task: &TaskRecord,
    config: &crate::config::ReviewConfig,
) -> Option<String> {
    if task.agent != Some(Agent::Shell) {
        return None;
    }
    let review = task.review.as_ref()?;
    let sent = task.review_fix.sent_for.as_deref() == Some(review.delivery_id().as_str());
    let sends = review.reviewer == "you"
        || config.auto_fix && task.review_fix.rounds < config.auto_fix_rounds;
    Some(match &task.lead {
        Some(lead) if sent => {
            format!("The last review asked for fixes; the findings went to {lead}.")
        }
        Some(lead) if sends => {
            format!("The last review asked for fixes; the findings are waiting for {lead}.")
        }
        _ => format!("Review findings need a person: {} has no agent", task.id),
    })
}

fn pending(task: &TaskRecord) -> bool {
    !task.settled
        && task.review_of.is_none()
        && task
            .agent
            .is_some_and(|agent| agent != Agent::Shell || shell_lead(task).is_some())
        && task.review.as_ref().is_some_and(|review| {
            review.state == ReviewState::Changes
                && review.at_steps == task.work_steps()
                && !task.run.delivery_retries.iter().any(|pending| {
                    matches!(
                        &pending.purpose, crate::model::DeliveryPurpose::Review { review: id, .. }
                            if id == &review.delivery_id()
                    )
                })
                && task.review_fix.sent_for.as_deref() != Some(&review.delivery_id())
        })
}

pub(in crate::daemon) fn schedule(app: &Shared) {
    let tasks = app.store.lock().unwrap().tasks.clone();
    for task in tasks.into_iter().filter(pending) {
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(error) = deliver(&app, &task.id).await {
                eprintln!("treadle: review findings for {}: {error}", task.id);
            }
        });
    }
}

async fn deliver(app: &Shared, id: &str) -> anyhow::Result<()> {
    let owner = owner_lifecycle(app, id).map_err(|error| anyhow::anyhow!(error.1))?;
    let _owner_guard = match owner.as_ref().map(|owner| owner.try_lock()) {
        Some(Ok(guard)) => Some(guard),
        Some(Err(_)) => return Ok(()),
        None => None,
    };
    let Ok(_guard) = app.lifecycle(id).try_lock_owned() else {
        return Ok(());
    };
    let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
    if !pending(&task) {
        return Ok(());
    }
    let config = app.config.lock().unwrap().review.clone();
    let human = task
        .review
        .as_ref()
        .is_some_and(|review| review.reviewer == "you");
    let limit = config.auto_fix_rounds;
    if !human && (!config.auto_fix || limit == 0) {
        return Ok(());
    }
    if !human && task.review_fix.rounds >= limit {
        if !task.review_fix.exhausted {
            app.with_task(id, |task| {
                task.review_fix.exhausted = true;
                Ok(())
            })
            .map_err(|error| anyhow::anyhow!(error.1))?;
            app.flush_store()
                .await
                .map_err(|error| anyhow::anyhow!(error.1))?;
            eprintln!(
                "treadle: {id}: Review asked for changes {} times",
                task.review_fix.rounds.saturating_add(1)
            );
        }
        return Ok(());
    }
    let lead = shell_lead(&task);
    let mut _lead_guards = Vec::new();
    if let Some(lead) = lead {
        // Lock the lead as a tell would, skipping locks this task already holds.
        let held = [
            task.workspace.as_deref().filter(|owner| *owner != id),
            Some(id),
        ];
        let lead_owner = app
            .task(lead)
            .ok()
            .and_then(|task| task.workspace)
            .filter(|owner| owner != lead);
        for key in [lead_owner.as_deref(), Some(lead)].into_iter().flatten() {
            if held.contains(&Some(key)) {
                continue;
            }
            let Ok(guard) = app.lifecycle(key).try_lock_owned() else {
                return Ok(());
            };
            _lead_guards.push(guard);
        }
        if !super::super::lead_route::free(app, lead) {
            return Ok(());
        }
    } else {
        if task.run.hibernated {
            wake_locked(app, id)
                .await
                .map_err(|error| anyhow::anyhow!(error.1))?;
            return Ok(());
        }
        let Some(term) = app.term(id).filter(|term| term.exit_code().is_none()) else {
            return Ok(());
        };
        if app.compacting.lock().unwrap().contains(id)
            || app.live_status(id, task.agent, Some(&term)) != TaskStatus::Idle
            || app.blocking_prompt(id, &term).is_some()
            || app.busy_indicator(task.agent, &term.tail(16))
        {
            return Ok(());
        }
    }
    let target = lead.unwrap_or(id);
    let review = task.review.as_ref().unwrap();
    let round = task.review_fix.rounds.saturating_add(1);
    let mut text = if human {
        format!(
            "{}\n\nReview file: .treadle/reviews/{id}/round-{}/REVIEW.md",
            fix_message(review, round, limit),
            review.requested_at
        )
    } else {
        fix_message(review, round, limit)
    };
    if lead.is_some() {
        text = format!(
            "Review findings for {id} ({}) came to you as its lead: {id}'s terminal is a plain shell, so no agent can read them. \"Your task\" below means {id}; pass --task {id} to treadle step commands.\n\n{text}",
            task.title
        );
    }
    crate::review::append_instructions(&mut text, &app.config.lock().unwrap());
    let request = tell::Request {
        sender: None,
        text,
        now: false,
        timeout: 5,
    };
    let report = tell::deliver_locked(
        app,
        target,
        &request,
        tokio::time::Instant::now() + Duration::from_secs(request.timeout),
        lead.is_none(),
    )
    .await
    .unwrap_or_else(|error| tell::Report::failed(error.to_string()));
    tell::remember(app, target, &request, &report);
    if report.state == tell::DeliveryState::Failed {
        super::super::merges::delivery::failed(
            app,
            id,
            target,
            &request,
            crate::model::DeliveryPurpose::Review {
                review: review.delivery_id(),
                round,
                limit,
            },
            &report,
        )?;
        return Ok(());
    }
    app.with_task(id, |task| {
        task.review_fix.rounds = round;
        task.review_fix.limit = limit;
        task.review_fix.sent_for = Some(review.delivery_id());
        task.review_fix.exhausted = false;
        Ok(())
    })
    .map_err(|error| anyhow::anyhow!(error.1))?;
    app.flush_store()
        .await
        .map_err(|error| anyhow::anyhow!(error.1))?;
    eprintln!(
        "treadle: {id}: review findings sent to {} (round {round} of {limit}); {:?}",
        lead.unwrap_or("worker"),
        report.state
    );
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, app, task};
    use crate::model::{AgentState, Session, StepStatus, now_ms};
    use crate::pty::{Spawn, Terminal};
    use crate::review::Review;
    use std::sync::Arc;

    #[test]
    fn fix_policy_defaults_and_bounds_are_validated() {
        let config: crate::config::Config = serde_json::from_str("{}").unwrap();
        assert!(config.review.auto_fix);
        assert_eq!(config.review.auto_fix_rounds, 2);
        for rounds in 0..=5 {
            let config: crate::config::Config =
                serde_json::from_value(serde_json::json!({"review":{"auto_fix_rounds":rounds}}))
                    .unwrap();
            assert_eq!(config.review.auto_fix_rounds, rounds);
        }
        for rounds in [
            serde_json::json!(-1),
            serde_json::json!(6),
            serde_json::json!(2.5),
            serde_json::json!("2"),
        ] {
            assert!(
                serde_json::from_value::<crate::config::Config>(
                    serde_json::json!({"review":{"auto_fix_rounds":rounds}})
                )
                .is_err()
            );
        }
        assert_eq!(
            serde_json::from_str::<crate::review::Verdict>("\"changes\"").unwrap(),
            crate::review::Verdict::Changes
        );
    }

    async fn fixture(mode: &str) -> (TestDir, Shared, Arc<Terminal>) {
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.repo = dir.0.clone();
        inner.dot = dir.0.join(".treadle");
        std::fs::create_dir_all(&inner.dot).unwrap();
        inner.state_file = inner.dot.join("state.json");
        inner.exe = dir.0.join("treadle");
        let mut worker = task();
        worker.agent = Some(Agent::Codex);
        worker.review_enabled = Some(true);
        worker.worktree = Some(dir.0.clone());
        worker.dispatched_at = Some(1);
        worker.run.running = true;
        worker.run.session = Some(Session {
            agent: Agent::Codex,
            id: "saved-worker".into(),
        });
        worker.add_step("Build".into(), None);
        worker.steps[0].status = StepStatus::Done;
        worker.review = Some(Review {
            reviewer: "r1".into(),
            state: ReviewState::Changes,
            summary: Some("Fix the task's missing assertion.".into()),
            at_steps: 1,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
            criteria: Vec::new(),
            visual: None,
        });
        app.store.lock().unwrap().tasks.push(worker);
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/usr/bin/python3",
                args: &[
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data/message_agent.py")
                        .display()
                        .to_string(),
                    "codex".into(),
                    mode.into(),
                    dir.0.join("received").display().to_string(),
                ],
                cwd: &dir.0,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 160,
                rows: 40,
            },
            |_| {},
        )
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.read_screen(0, 0).bracketed_paste {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        (dir, app, term)
    }

    fn received(dir: &TestDir) -> String {
        std::fs::read_to_string(dir.0.join("received")).unwrap_or_default()
    }

    #[tokio::test]
    async fn failed_findings_retry_without_consuming_a_round_until_sent() {
        let (_dir, app, term) = fixture("draft").await;
        deliver(&app, "t1").await.unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.review_fix.rounds, 0);
        assert_eq!(task.review_fix.sent_for, None);
        assert!(!pending(&task));
        assert_eq!(task.run.delivery_retries.len(), 1);
        deliver(&app, "t1").await.unwrap();
        assert_eq!(app.task("t1").unwrap().run.delivery_retries.len(), 1);
        term.kill_and_wait().await;
        let (received_dir, _transport, ready) = tell::message_fixture(Agent::Codex, "idle").await;
        app.terms.lock().unwrap().insert("t1".into(), ready.clone());
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        crate::daemon::merges::delivery::retry(&app, "t1", now_ms())
            .await
            .unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.review_fix.rounds, 1);
        assert!(task.run.delivery_retries.is_empty());
        assert!(!pending(&task));
        assert!(
            std::fs::read_to_string(received_dir.0.join("events"))
                .unwrap()
                .contains("missing assertion")
        );
        ready.kill_and_wait().await;
    }

    #[tokio::test]
    async fn overturned_passes_never_send_findings_or_consume_a_fix_round() {
        for terminal_allowed in [true, false] {
            let (dir, app, term) = fixture("idle").await;
            app.with_task("t1", |worker| {
                worker.review_fix.rounds = 1;
                worker.review_fix.sent_for = Some("previous-findings".into());
                let review = worker.review.as_mut().unwrap();
                review.state = ReviewState::Passed;
                review.summary = Some("All acceptance criteria pass".into());
                review.visual = Some(crate::review::VisualCheck {
                    terminal_allowed,
                    directory: dir.0.join("round"),
                    captures: vec![],
                    screenshots: vec![],
                    skipped: false,
                });
                crate::review::finish_visual(review, &dir.0.join("round"));
                assert!(review.evidence_rejected());
                Ok(())
            })
            .unwrap();
            deliver(&app, "t1").await.unwrap();
            let worker = app.task("t1").unwrap();
            assert!(!pending(&worker));
            assert_eq!(worker.review_fix.rounds, 1);
            assert_eq!(
                worker.review_fix.sent_for.as_deref(),
                Some("previous-findings")
            );
            assert!(!worker.review_fix.exhausted);
            assert_eq!(received(&dir), "");
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn shell_task_findings_go_to_its_lead_or_need_a_person() {
        let (lead_dir, app, lead) = tell::message_fixture(Agent::Claude, "idle").await;
        app.root.lock().unwrap().dispatched_at = Some(1);
        let mut worker = task();
        worker.agent = Some(Agent::Shell);
        worker.review_enabled = Some(true);
        worker.dispatched_at = Some(1);
        worker.run.running = true;
        worker.add_step("Build".into(), None);
        worker.steps[0].status = StepStatus::Done;
        worker.review = Some(Review {
            reviewer: "r1".into(),
            state: ReviewState::Changes,
            summary: Some("Fix the task's missing assertion.".into()),
            at_steps: 1,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
            criteria: Vec::new(),
            visual: None,
        });
        app.store.lock().unwrap().tasks.push(worker);
        let shell = crate::daemon::test_support::test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), shell.clone());

        assert!(!pending(&app.task("t1").unwrap()));
        let status = app.view(&app.task("t1").unwrap()).workspace_status;
        assert_eq!(status.key, "changes");
        assert!(status.needs_you());
        assert_eq!(
            status.detail,
            "Review findings need a person: t1 has no agent"
        );

        app.with_task("t1", |task| {
            task.lead = Some("root".into());
            Ok(())
        })
        .unwrap();
        assert!(pending(&app.task("t1").unwrap()));
        assert_eq!(
            app.view(&app.task("t1").unwrap()).workspace_status.detail,
            "The last review asked for fixes; the findings are waiting for root."
        );
        deliver(&app, "t1").await.unwrap();
        let worker = app.task("t1").unwrap();
        assert_eq!(worker.review_fix.rounds, 1);
        assert!(!pending(&worker));
        let events = std::fs::read_to_string(lead_dir.0.join("events")).unwrap();
        assert_eq!(events.matches("\"event\": \"text\"").count(), 1, "{events}");
        assert!(events.contains("Review findings for t1 (Workspace) came to you as its lead"));
        assert!(events.contains("missing assertion"));
        assert_eq!(
            app.view(&worker).workspace_status.detail,
            "The last review asked for fixes; the findings went to root."
        );
        deliver(&app, "t1").await.unwrap();
        let events = std::fs::read_to_string(lead_dir.0.join("events")).unwrap();
        assert_eq!(events.matches("\"event\": \"text\"").count(), 1);
        shell.kill_and_wait().await;
        lead.kill_and_wait().await;
    }

    #[tokio::test]
    async fn human_findings_use_tell_once_even_when_automatic_fixes_are_off() {
        let (dir, app, term) = fixture("idle").await;
        {
            let mut config = app.config.lock().unwrap();
            config.review.auto_fix = false;
            config.review.auto_fix_rounds = 0;
        }
        app.with_task("t1", |task| {
            task.review.as_mut().unwrap().reviewer = "you".into();
            Ok(())
        })
        .unwrap();
        deliver(&app, "t1").await.unwrap();
        deliver(&app, "t1").await.unwrap();
        let text = received(&dir);
        assert_eq!(text.matches("\"event\": \"text\"").count(), 1);
        assert!(text.contains("You requested changes"));
        assert!(text.contains(".treadle/reviews/t1/round-1/REVIEW.md"));
        assert_eq!(app.view(&app.task("t1").unwrap()).phase, "changes");
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn findings_are_sent_once_to_the_reviewed_guest_only() {
        let (dir, app, term) = fixture("idle").await;
        app.with_task("t1", |worker| {
            worker.workspace = Some("host".into());
            worker.manual = true;
            worker.review.as_mut().unwrap().criteria = vec![
                crate::review::Criterion {
                    id: "AC1".into(),
                    pass: true,
                    note: None,
                },
                crate::review::Criterion {
                    id: "AC2".into(),
                    pass: false,
                    note: Some("old token accepted at 45 s".into()),
                },
            ];
            Ok(())
        })
        .unwrap();
        let mut host = task();
        host.id = "host".into();
        host.worktree = Some(dir.0.clone());
        app.store.lock().unwrap().tasks.push(host);
        let (first, simultaneous) = tokio::join!(deliver(&app, "t1"), deliver(&app, "t1"));
        first.unwrap();
        simultaneous.unwrap();
        deliver(&app, "t1").await.unwrap();
        let text = received(&dir);
        assert_eq!(text.matches("\"event\": \"text\"").count(), 1);
        assert!(text.contains("Review r1 asked for changes (round 1 of 2)"));
        assert!(text.contains("missing assertion"));
        assert!(text.contains("Failed: AC2: old token accepted at 45 s"));
        assert!(text.find("Failed: AC2").unwrap() < text.find("missing assertion").unwrap());
        assert!(!text.contains("Failed: AC1"));
        assert_eq!(app.task("host").unwrap().review_fix.rounds, 0);
        assert_eq!(app.view(&app.task("t1").unwrap()).phase, "fixing");
        let restored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        *app.store.lock().unwrap() = restored;
        deliver(&app, "t1").await.unwrap();
        assert_eq!(received(&dir).matches("\"event\": \"text\"").count(), 1);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn closed_worker_resumes_its_saved_session_then_receives_findings() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, app, term) = fixture("idle").await;
        term.kill_and_wait().await;
        let fake = dir.0.join("claude");
        std::fs::write(&fake, format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\nexec /usr/bin/python3 '{}' claude idle '{}'\n",
            dir.0.join("resume-args").display(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py").display(),
            dir.0.join("received").display(),
        )).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Claude);
            task.run.hibernated = true;
            task.run.running = false;
            task.run.session = Some(Session {
                agent: Agent::Claude,
                id: "saved-closed-worker".into(),
            });
            Ok(())
        })
        .unwrap();
        deliver(&app, "t1").await.unwrap();
        let resumed = app.term("t1").unwrap();
        crate::test_wait::timeout(async {
            while !resumed.read_screen(0, 0).bracketed_paste {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        deliver(&app, "t1").await.unwrap();
        assert!(
            std::fs::read_to_string(dir.0.join("resume-args"))
                .unwrap()
                .contains("saved-closed-worker")
        );
        assert!(received(&dir).contains("Review r1 asked for changes"));
        assert_eq!(
            app.run("t1").unwrap().session.unwrap().id,
            "saved-closed-worker"
        );
        resumed.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_pass_after_fix_uses_the_existing_hibernate_policy() {
        let (_dir, app, term) = fixture("idle").await;
        deliver(&app, "t1").await.unwrap();
        app.config.lock().unwrap().hibernate = crate::config::Hibernate::Pause;
        app.with_task("t1", |task| {
            task.add_step("Address review round 1".into(), None);
            task.steps[1].status = StepStatus::Done;
            let review = task.review.as_mut().unwrap();
            review.reviewer = "r2".into();
            review.at_steps = 2;
            review.state = ReviewState::Passed;
            Ok(())
        })
        .unwrap();
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        assert_eq!(app.view(&app.task("t1").unwrap()).phase, "done");
        crate::test_wait::timeout(async {
            while !app.run("t1").unwrap().hibernated {
                super::super::hibernate_passed_workers(&app);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(app.run("t1").unwrap().session.unwrap().id, "saved-worker");
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn rounds_stop_at_the_cap_and_zero_or_off_never_wakes() {
        let (dir, app, term) = fixture("idle").await;
        for round in 1..=3 {
            app.with_task("t1", |task| {
                task.review.as_mut().unwrap().reviewer = format!("r{round}");
                Ok(())
            })
            .unwrap();
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(AgentState::Idle, now_ms()),
            );
            deliver(&app, "t1").await.unwrap();
        }
        let worker = app.task("t1").unwrap();
        assert_eq!(worker.review_fix.rounds, 2);
        assert_eq!(received(&dir).matches("\"event\": \"text\"").count(), 2);
        assert_eq!(app.view(&worker).phase, "changes");
        assert_eq!(
            app.view(&worker).review_blocked.as_deref(),
            Some("Review asked for changes 3 times")
        );
        term.kill_and_wait().await;
        for (enabled, limit) in [(true, 0), (false, 2)] {
            let (dir, app, term) = fixture("idle").await;
            app.config.lock().unwrap().review.auto_fix = enabled;
            app.config.lock().unwrap().review.auto_fix_rounds = limit;
            term.pause().unwrap();
            app.with_run("t1", |run| {
                run.hibernated = true;
                run.paused = true;
            })
            .unwrap();
            deliver(&app, "t1").await.unwrap();
            assert!(app.run("t1").unwrap().hibernated);
            assert!(received(&dir).is_empty());
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn user_work_steps_and_reopening_reset_but_worker_repair_steps_keep_the_count() {
        use crate::daemon::{
            monitor::apply_events,
            tasks::{add_step, update_step},
        };
        use axum::{
            Json,
            extract::{Path, State},
        };
        let (dir, app, term) = fixture("idle").await;
        deliver(&app, "t1").await.unwrap();
        std::fs::create_dir_all(dir.0.join(".treadle")).unwrap();
        std::fs::write(
            dir.0.join(".treadle/events.jsonl"),
            "{\"type\":\"step_add\",\"title\":\"Address review round 1\"}\n",
        )
        .unwrap();
        apply_events(&app).await.unwrap();
        assert_eq!(app.task("t1").unwrap().review_fix.rounds, 1);
        assert_eq!(app.task("t1").unwrap().work_steps(), 2);
        let Json(added) = add_step(
            State(app.clone()),
            Path("t1".into()),
            Json(serde_json::from_value(serde_json::json!({"title":"User work"})).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(added.title, "User work");
        assert_eq!(app.task("t1").unwrap().review_fix.rounds, 0);
        app.with_task("t1", |task| {
            task.review_fix.rounds = 2;
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let Json(reopened) = update_step(
            State(app.clone()),
            Path(("t1".into(), "1".into())),
            Json(serde_json::from_value(serde_json::json!({"status":"pending"})).unwrap()),
        )
        .await
        .unwrap();
        assert_eq!(reopened.status, StepStatus::Pending);
        assert_eq!(app.task("t1").unwrap().review_fix.rounds, 0);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn busy_compacting_and_dialog_workers_wait() {
        for mode in ["busy", "dialog", "idle"] {
            let (dir, app, term) = fixture(mode).await;
            if mode == "idle" {
                app.compacting.lock().unwrap().insert("t1".into());
            }
            deliver(&app, "t1").await.unwrap();
            assert!(received(&dir).is_empty(), "{mode}");
            assert_eq!(app.task("t1").unwrap().review_fix.rounds, 0);
            if mode == "busy" {
                term.write(b"\x1b").unwrap();
                tokio::time::sleep(Duration::from_millis(150)).await;
            } else if mode == "idle" {
                app.compacting.lock().unwrap().remove("t1");
            }
            if mode != "dialog" {
                deliver(&app, "t1").await.unwrap();
                assert!(received(&dir).contains("Review r1 asked for changes"));
            }
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn a_paused_worker_wakes_with_its_session_before_delivery_and_errors_send_nothing() {
        let (dir, app, term) = fixture("idle").await;
        term.pause().unwrap();
        app.with_run("t1", |run| {
            run.paused = true;
            run.hibernated = true;
        })
        .unwrap();
        assert!(app.active_task_agents().is_empty());
        deliver(&app, "t1").await.unwrap();
        assert!(!app.run("t1").unwrap().hibernated);
        assert_eq!(app.run("t1").unwrap().session.unwrap().id, "saved-worker");
        assert_eq!(app.active_task_agents(), ["t1"]);
        assert!(received(&dir).is_empty());
        deliver(&app, "t1").await.unwrap();
        assert!(received(&dir).contains("Review r1 asked for changes"));
        term.kill_and_wait().await;
        let (dir, app, term) = fixture("idle").await;
        app.with_task("t1", |task| {
            task.review.as_mut().unwrap().state = ReviewState::Running;
            Ok(())
        })
        .unwrap();
        app.review_exits
            .lock()
            .unwrap()
            .insert("r1".into(), now_ms());
        assert_eq!(
            app.review_view(&app.task("t1").unwrap()).unwrap().state,
            ReviewState::Failed
        );
        deliver(&app, "t1").await.unwrap();
        assert!(received(&dir).is_empty());
        term.kill_and_wait().await;
    }
}
