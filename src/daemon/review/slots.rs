use super::*;
use crate::daemon::dispatch::{Dispatch, dispatch};
use crate::daemon::test_support::{TestDir, restore_fixture, task, test_terminal};
use crate::workspace_status::{ColourRole, Gate};
use std::sync::Arc;

fn hook(app: &App, id: &str, state: crate::model::AgentState) {
    app.agent_states.lock().unwrap().insert(
        id.into(),
        crate::monitor::HookState::from_hook(state, now_ms()),
    );
}

async fn fixture(dir: &TestDir) -> Shared {
    let mut app = restore_fixture(
        dir,
        "#!/bin/sh\nprintf ready\nwhile IFS= read -r line; do :; done\n",
    );
    let config_file = app.dot.join("config.json");
    Arc::get_mut(&mut app).unwrap().config_file = config_file;
    super::fixtures::git_project(&mut app).await;
    let mut config = app.reload_config();
    config.max_workers = 2;
    config.review.enabled = true;
    config.review.profile = Some("claude".into());
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
    let mut finished = task();
    finished.agent = Some(Agent::Claude);
    finished.worktree = Some(app.repo.clone());
    finished.workspace = Some(ROOT.into());
    finished.dispatched_at = Some(1);
    finished.add_step("Build".into(), None);
    finished.steps[0].status = StepStatus::Done;
    let mut second = finished.clone();
    second.id = "t2".into();
    let mut new = task();
    new.id = "t3".into();
    app.store.lock().unwrap().tasks = vec![finished, second, new];
    app
}

fn dispatch_body() -> Json<Dispatch> {
    Json(serde_json::from_value(serde_json::json!({"agent":"claude", "workspace":"root"})).unwrap())
}

fn saved_reviewer(app: &Shared) {
    let mut reviewer = task();
    reviewer.id = "t4".into();
    reviewer.review_of = Some("t1".into());
    reviewer.workspace = Some(ROOT.into());
    reviewer.worktree = Some(app.repo.clone());
    reviewer.agent = Some(Agent::Claude);
    reviewer.profile = Some("claude".into());
    reviewer.dispatched_at = Some(1);
    reviewer.run.hibernated = true;
    reviewer.run.session = Some(crate::model::Session {
        agent: Agent::Claude,
        id: "saved-reviewer".into(),
    });
    {
        let mut store = app.store.lock().unwrap();
        store.next_task = 4;
        store.tasks.push(reviewer);
    }
    app.with_task("t1", |task| {
        task.review = Some(
            serde_json::from_value(serde_json::json!({
                "reviewer":"t4", "state":"running", "at_steps":1, "requested_at":1
            }))
            .unwrap(),
        );
        Ok(())
    })
    .unwrap();
}

async fn review_started(app: &Shared) -> String {
    crate::test_wait::timeout(async {
        loop {
            let target = app.task("t1").unwrap();
            if !app.review_starting.lock().unwrap().contains("t1")
                && target
                    .review
                    .as_ref()
                    .is_some_and(|round| round.reviewer != "t4")
                && app.reviewer_running(&target)
            {
                break target.review.unwrap().reviewer;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a fresh reviewer starts")
}

#[tokio::test]
async fn a_fix_turn_with_a_missing_stop_hook_automatically_starts_a_fresh_review() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    saved_reviewer(&app);
    app.with_task("t1", |task| {
        let mut previous = task.review.take().unwrap();
        previous.state = review::ReviewState::Changes;
        previous.finished_at = Some(2);
        task.review_fix.sent_for = Some(previous.delivery_id());
        task.review_fix.rounds = 1;
        task.review_history.push(previous);
        // The fix's final step report has invalidated its old verdict.
        Ok(())
    })
    .unwrap();
    let term = crate::pty::Terminal::spawn_hosted(
        crate::pty::Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "printf '❯ '; exec sleep 120".into()],
            cwd: &app.repo,
            env: &[("PATH".into(), "/usr/bin:/bin".into())],
            cols: 91,
            rows: 27,
        },
        |_| {},
    )
    .unwrap();
    crate::test_wait::timeout(async {
        while !term.lines(27).join("\n").contains('❯') {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.terms.lock().unwrap().insert("t1".into(), term.clone());
    hook(&app, "t1", crate::model::AgentState::Working);
    assert!(!review_due(&app, &app.task("t1").unwrap()));
    let at = app.agent_states.lock().unwrap()["t1"]
        .at
        .max(term.last_output_at().unwrap());
    app.agent_states
        .lock()
        .unwrap()
        .get_mut("t1")
        .unwrap()
        .idle_since = None;
    assert_eq!(
        app.live_status_at("t1", Some(Agent::Claude), Some(&term), at),
        TaskStatus::Working
    );
    assert_eq!(
        app.live_status_at("t1", Some(Agent::Claude), Some(&term), at + 59_999),
        TaskStatus::Working
    );
    assert_eq!(
        app.live_status_at("t1", Some(Agent::Claude), Some(&term), at + 60_000),
        TaskStatus::Idle
    );
    assert!(review_due(&app, &app.task("t1").unwrap()));
    schedule_reviews(&app);
    let reviewer = review_started(&app).await;
    assert_ne!(reviewer, "t4");
    assert_eq!(app.task("t1").unwrap().review_history.len(), 1);
    app.term(&reviewer).unwrap().kill_and_wait().await;
    term.kill_and_wait().await;
}

#[tokio::test]
async fn failed_reviewer_restore_ends_the_round_and_automatically_requeues() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    let worker = test_terminal().await;
    app.terms
        .lock()
        .unwrap()
        .insert("t1".into(), worker.clone());
    hook(&app, "t1", crate::model::AgentState::Idle);
    saved_reviewer(&app);
    app.with_task("t4", |reviewer| {
        reviewer.run.resume_on_launch = true;
        reviewer.worktree = None;
        Ok(())
    })
    .unwrap();
    let result = crate::daemon::restore::restore_one(&app, "t4").await;
    assert!(result.is_err());
    assert!(app.term("t4").is_none());
    assert!(app.review_starting.lock().unwrap().is_empty());
    assert!(app.active_task_agents().is_empty());
    let target = app.task("t1").unwrap();
    let round = app.review_view(&target).unwrap();
    assert_eq!(round.state, review::ReviewState::Failed, "{round:?}");
    assert_eq!(
        round.summary.as_deref(),
        Some("Reviewer stopped without a verdict")
    );
    assert_eq!(target.review.unwrap().state, review::ReviewState::Failed);
    app.flush_store().await.unwrap();
    let stored: crate::model::Store =
        serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert_eq!(
        stored.tasks[0].review.as_ref().unwrap().state,
        review::ReviewState::Failed
    );
    assert!(automatic_ready(&app, &app.task("t1").unwrap()));
    schedule_reviews(&app);
    let next = review_started(&app).await;
    let target = app.task("t1").unwrap();
    assert_eq!(target.review_history.len(), 1);
    assert_eq!(target.review_history[0].reviewer, "t4");
    assert_eq!(target.review_history[0].state, review::ReviewState::Failed);
    app.term(&next).unwrap().kill_and_wait().await;
    worker.kill_and_wait().await;
}

#[tokio::test]
async fn failed_reviewer_start_ends_the_round_and_can_retry_automatically() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    let mut config = app.reload_config();
    config.profiles.get_mut("claude").unwrap().agent = serde_json::from_str("\"grok\"").unwrap();
    config.write_atomic(&app.config_file).unwrap();
    let result = start_review(&app, "t1", None, false).await;
    assert!(result.is_err());
    let target = app.task("t1").unwrap();
    let failed = target.review.unwrap();
    assert_eq!(failed.state, review::ReviewState::Failed);
    assert_eq!(
        failed.summary.as_deref(),
        Some("Reviewer stopped without a verdict")
    );
    assert!(automatic_ready(&app, &app.task("t1").unwrap()));
    config.profiles.get_mut("claude").unwrap().agent = Agent::Claude;
    config.write_atomic(&app.config_file).unwrap();
    start_review(&app, "t1", None, true).await.unwrap();
    let next = app.task("t1").unwrap().review.unwrap();
    assert_ne!(next.reviewer, failed.reviewer);
    assert!(app.reviewer_running(&app.task("t1").unwrap()));
    app.term(&next.reviewer).unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn live_and_starting_reviewers_still_block_duplicate_review_requests() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    saved_reviewer(&app);
    let term = test_terminal().await;
    app.terms.lock().unwrap().insert("t4".into(), term.clone());
    let result = queue_review(&app, "t1", None);
    assert_eq!(result.err().unwrap().1, "a review is already running");
    assert!(!automatic_ready(&app, &app.task("t1").unwrap()));
    app.terms.lock().unwrap().remove("t4");
    app.starting.lock().unwrap().insert("t4".into());
    let result = queue_review(&app, "t1", None);
    assert_eq!(result.err().unwrap().1, "a review is already running");
    assert!(!automatic_ready(&app, &app.task("t1").unwrap()));
    app.starting.lock().unwrap().remove("t4");
    app.with_task("t4", |task| {
        task.run.resume_on_launch = true;
        Ok(())
    })
    .unwrap();
    assert!(!automatic_ready(&app, &app.task("t1").unwrap()));
    app.with_run("t4", |run| run.stopped = true).unwrap();
    assert!(automatic_ready(&app, &app.task("t1").unwrap()));
    assert!(validate_review_start(&app, "t1", None, false).unwrap());
    term.kill_and_wait().await;
}

#[tokio::test]
async fn an_inactive_reviewer_without_an_exit_receipt_is_replaced_automatically() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    saved_reviewer(&app);
    assert!(app.review_exits.lock().unwrap().is_empty());
    assert!(automatic_ready(&app, &app.task("t1").unwrap()));
    start_review(&app, "t1", None, true).await.unwrap();
    let target = app.task("t1").unwrap();
    let next = target.review.as_ref().unwrap();
    assert_ne!(next.reviewer, "t4");
    assert!(app.reviewer_running(&target));
    assert_eq!(target.review_history[0].state, review::ReviewState::Failed);
    assert_eq!(
        target.review_history[0].summary.as_deref(),
        Some("Reviewer stopped without a verdict")
    );
    app.term(&next.reviewer).unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn manual_review_replaces_hibernated_exited_missing_and_paused_reviewers() {
    for mode in ["hibernated", "exited", "missing", "paused"] {
        let dir = TestDir::new();
        let app = fixture(&dir).await;
        saved_reviewer(&app);
        if mode == "exited" || mode == "paused" {
            let term = test_terminal().await;
            if mode == "exited" {
                term.kill_and_wait().await;
            } else {
                term.pause().unwrap();
            }
            app.terms.lock().unwrap().insert("t4".into(), term);
        } else if mode == "missing" {
            app.store
                .lock()
                .unwrap()
                .tasks
                .retain(|task| task.id != "t4");
        }
        let result = request_review(
            State(app.clone()),
            UrlPath("t1".into()),
            Ok(Some(Json(ReviewRequest::default()))),
        )
        .await;
        assert!(result.is_ok(), "{mode}: {}", result.err().unwrap().1);
        let next = review_started(&app).await;
        let target = app.task("t1").unwrap();
        assert_eq!(
            target.review_history[0].state,
            review::ReviewState::Failed,
            "{mode}"
        );
        app.term(&next).unwrap().kill_and_wait().await;
    }
}

#[tokio::test]
async fn reviews_take_both_slots_before_a_new_dispatch() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    schedule_reviews(&app);
    crate::test_wait::timeout(async {
        while !app.review_starting.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for id in ["t1", "t2"] {
        let target = app.task(id).unwrap();
        let reviewer = target.review.as_ref().unwrap();
        let terminal = app.term(&reviewer.reviewer);
        assert!(
            app.reviewer_running(&target),
            "{}: terminal {:?}, output {:?}",
            reviewer.reviewer,
            terminal
                .as_ref()
                .map(|term| (term.exit_code(), term.paused())),
            terminal.as_ref().map(|term| term.tail(20))
        );
        assert_eq!(app.view(&target).workspace_status.key, "reviewing");
    }
    assert_eq!(app.active_task_agents().len(), 2);
    let mut body = dispatch_body();
    body.workspace = None;
    let queued = dispatch(State(app.clone()), UrlPath("t3".into()), body)
        .await
        .unwrap()
        .0;
    assert_eq!(queued.status, TaskStatus::Starting);
    assert_eq!(
        queued.starting_reason.as_deref(),
        Some("Waiting for a slot")
    );
    assert_eq!(queued.workspace_status.detail, "Waiting for a slot");
    let own = queued.workspace_status.agent("t3");
    assert_eq!(own.key, "starting");
    assert_eq!(own.detail, "Waiting for a slot");
    assert_eq!(own.name, "Starting");
    assert!(app.task("t3").unwrap().dispatched_at.is_none());
    crate::daemon::dispatch::schedule_queued(&app);
    assert!(app.term("t3").is_none());
    for id in ["t1", "t2"] {
        let reviewer = app.task(id).unwrap().review.unwrap().reviewer;
        app.with_task(id, |task| {
            task.review.as_mut().unwrap().state = review::ReviewState::Passed;
            Ok(())
        })
        .unwrap();
        app.term(&reviewer).unwrap().kill_and_wait().await;
    }
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while app.term("t3").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.term("t3").unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn a_free_slot_dispatches_at_once_while_a_review_is_queued_elsewhere() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    let mut config = app.reload_config();
    config.max_workers = 6;
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
    assert_eq!(app.queued_reviews(), 1);
    let mut body = dispatch_body();
    body.workspace = None;
    let started = dispatch(State(app.clone()), UrlPath("t3".into()), body)
        .await
        .unwrap()
        .0;
    assert_ne!(
        started.starting_reason.as_deref(),
        Some(crate::daemon::dispatch::WAITING_FOR_SLOT)
    );
    assert!(app.task("t3").unwrap().run.queued_dispatch.is_none());
    assert!(app.term("t3").is_some());
    assert_eq!(app.queued_reviews(), 1);
    app.term("t3").unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn a_ready_review_takes_a_freed_slot_before_a_queued_dispatch() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    let mut worker = task();
    worker.id = "t5".into();
    worker.agent = Some(Agent::Claude);
    app.store.lock().unwrap().tasks.push(worker);
    let first = test_terminal().await;
    let second = test_terminal().await;
    app.terms.lock().unwrap().insert("t2".into(), first.clone());
    app.terms
        .lock()
        .unwrap()
        .insert("t5".into(), second.clone());
    assert_eq!(app.active_task_agents(), ["t2", "t5"]);
    assert_eq!(app.queued_reviews(), 1);
    assert!(review_eligible(&app, &app.task("t1").unwrap()));
    let mut body = dispatch_body();
    body.workspace = None;
    let queued = dispatch(State(app.clone()), UrlPath("t3".into()), body)
        .await
        .unwrap()
        .0;
    assert_eq!(
        queued.starting_reason.as_deref(),
        Some(crate::daemon::dispatch::WAITING_FOR_SLOT)
    );
    second.kill_and_wait().await;
    // The monitor tick's order: reviews are scheduled, then queued dispatches.
    schedule_reviews(&app);
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while !app.review_starting.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let target = app.task("t1").unwrap();
    assert!(app.reviewer_running(&target), "{target:?}");
    assert!(app.term("t3").is_none());
    assert!(app.task("t3").unwrap().run.queued_dispatch.is_some());
    crate::daemon::dispatch::schedule_queued(&app);
    assert!(app.term("t3").is_none());
    first.kill_and_wait().await;
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while app.term("t3").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the queued dispatch takes the next free slot");
    app.term("t3").unwrap().kill_and_wait().await;
    app.term(&target.review.unwrap().reviewer)
        .unwrap()
        .kill_and_wait()
        .await;
}

#[tokio::test]
async fn a_review_waiting_on_its_prep_check_does_not_hold_a_queued_dispatch() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    app.with_task("t1", |task| {
        task.workspace = None;
        Ok(())
    })
    .unwrap();
    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
    // A started review whose prep check is still running.
    let _preparing = app
        .review_starting
        .lock()
        .unwrap()
        .insert("t1".into())
        .unwrap();
    let target = app.task("t1").unwrap();
    assert_ne!(target.prepared_steps, target.steps.len());
    assert!(!review_eligible(&app, &target));
    assert_eq!(app.queued_reviews(), 1);
    let holder = test_terminal().await;
    app.terms.lock().unwrap().insert("t2".into(), holder.clone());
    let mut body = dispatch_body();
    body.workspace = None;
    let queued = dispatch(State(app.clone()), UrlPath("t3".into()), body)
        .await
        .unwrap()
        .0;
    assert_eq!(
        queued.starting_reason.as_deref(),
        Some(crate::daemon::dispatch::WAITING_FOR_SLOT)
    );
    holder.kill_and_wait().await;
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while app.term("t3").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a review still in its prep check does not hold the free slot");
    assert_eq!(app.queued_reviews(), 1);
    app.term("t3").unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn unready_workspace_reviews_do_not_block_queued_dispatch_elsewhere() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t1", |task| {
        task.workspace = None;
        Ok(())
    })
    .unwrap();
    app.with_task("t2", |task| {
        task.workspace = Some("t1".into());
        task.steps[0].status = StepStatus::Pending;
        Ok(())
    })
    .unwrap();
    let target = app.task("t1").unwrap();
    assert!(review_due(&app, &target));
    assert!(!automatic_ready(&app, &target));
    assert_eq!(app.queued_reviews(), 0);
    assert_visible_queue(&app);
    schedule_reviews(&app);
    assert!(app.review_starting.lock().unwrap().is_empty());

    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    let holder = test_terminal().await;
    app.terms.lock().unwrap().insert("t2".into(), holder.clone());
    let queued = dispatch(State(app.clone()), UrlPath("t3".into()), dispatch_body())
        .await
        .unwrap()
        .0;
    assert_eq!(queued.starting_reason.as_deref(), Some("Waiting for a slot"));
    holder.kill_and_wait().await;
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while app.term("t3").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("an unready workspace does not reserve the free dispatch slot");
    assert!(app.task("t1").unwrap().review.is_none());
    app.term("t3").unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn queued_dispatch_never_waits_on_its_own_workspace_review() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    let holder = test_terminal().await;
    app.terms.lock().unwrap().insert("t2".into(), holder.clone());
    assert_eq!(app.queued_reviews_ahead(Some(ROOT)), 0);
    assert_eq!(app.queued_reviews_ahead(Some("t1")), 0);
    let mut body = dispatch_body();
    body.workspace = Some("t1".into());
    let queued = dispatch(State(app.clone()), UrlPath("t3".into()), body)
        .await
        .unwrap()
        .0;
    assert_eq!(queued.starting_reason.as_deref(), Some("Waiting for a slot"));
    holder.kill_and_wait().await;
    assert_eq!(app.queued_reviews(), 1);
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while app.term("t3").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the queued dispatch starts ahead of its own workspace's review");
    assert!(app.task("t1").unwrap().review.is_none());
    app.term("t3").unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn approving_an_owned_workspace_plan_starts_its_runner_and_other_dispatches() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    app.with_task("t1", |task| {
        task.workspace = None;
        task.branch = Some("main".into());
        task.run.hibernated = true;
        task.profile = Some("planner".into());
        task.add_step("Implement approved plan".into(), None);
        task.plan.required = true;
        task.plan.state = crate::model::PlanState::Pending;
        Ok(())
    })
    .unwrap();
    let _ = crate::daemon::plans::approve_with_agent(
        State(app.clone()),
        UrlPath("t1".into()),
        Ok(Some(Json(
            serde_json::from_value(serde_json::json!({"profile":"claude"})).unwrap(),
        ))),
    )
    .await
    .unwrap();
    let runner = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .find(|task| task.workspace.as_deref() == Some("t1"))
        .unwrap()
        .clone();
    assert!(runner.run.queued_dispatch.is_none());
    assert!(app.term(&runner.id).is_some());
    let planner = app.task("t1").unwrap();
    assert!(!review_due(&app, &planner));
    assert_eq!(app.queued_reviews(), 0);
    assert_visible_queue(&app);
    schedule_reviews(&app);
    assert!(app.review_starting.lock().unwrap().is_empty());
    let elsewhere = dispatch(State(app.clone()), UrlPath("t3".into()), dispatch_body())
        .await
        .unwrap()
        .0;
    assert!(app.task(&elsewhere.id).unwrap().run.queued_dispatch.is_none());
    assert!(app.term(&elsewhere.id).is_some());
    app.term(&elsewhere.id).unwrap().kill_and_wait().await;
    app.term(&runner.id).unwrap().kill_and_wait().await;
    assert!(app.task("t1").unwrap().review.is_none());
}

#[tokio::test]
async fn approved_planning_steps_do_not_queue_a_review_ahead_of_the_runner() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    app.with_task("t1", |task| {
        task.profile = Some("planner".into());
        task.run.hibernated = true;
        for title in ["Guard proposal", "Plan the next work"] {
            let step = task.add_step(title.into(), None);
            task.step_mut(&step.id).unwrap().status = StepStatus::Done;
        }
        task.add_step("Implement approved plan".into(), None);
        task.plan.required = true;
        task.plan.state = crate::model::PlanState::Pending;
        Ok(())
    })
    .unwrap();
    let _ = crate::daemon::plans::approve_with_agent(
        State(app.clone()),
        UrlPath("t1".into()),
        Ok(Some(Json(
            serde_json::from_value(serde_json::json!({"profile":"claude"})).unwrap(),
        ))),
    )
    .await
    .unwrap();
    let planner = app.task("t1").unwrap();
    assert_eq!(planner.steps.len(), 3);
    assert!(!review_due(&app, &planner));
    assert_eq!(app.phase(&planner), "done");
    assert_eq!(app.queued_reviews(), 0);
    let runner = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .find(|task| task.id != "t1" && task.plan.state == crate::model::PlanState::Approved)
        .unwrap()
        .clone();
    assert!(runner.run.queued_dispatch.is_none());
    assert!(app.term(&runner.id).is_some());
    schedule_reviews(&app);
    assert!(app.review_starting.lock().unwrap().is_empty());
    assert!(app.task("t1").unwrap().review.is_none());

    app.term(&runner.id).unwrap().kill_and_wait().await;
    app.with_task(&runner.id, |task| {
        task.steps[0].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    assert!(review_due(&app, &app.task(&runner.id).unwrap()));
    schedule_reviews(&app);
    crate::test_wait::timeout(async {
        while !app.reviewer_running(&app.task(&runner.id).unwrap()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("implementation work receives a review");
    let reviewer = app.task(&runner.id).unwrap().review.unwrap().reviewer;
    app.term(&reviewer).unwrap().kill_and_wait().await;
    assert!(app.task("t1").unwrap().review.is_none());

    app.with_task("t1", |task| {
        let step = task.add_step("Planner implementation follow-up".into(), None);
        task.step_mut(&step.id).unwrap().status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    assert!(review_due(&app, &app.task("t1").unwrap()));
}

#[tokio::test]
async fn approving_without_a_profile_reviews_only_after_implementation_finishes() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    app.with_task("t1", |task| {
        task.add_step("Implement approved plan".into(), None);
        task.plan.required = true;
        task.plan.state = crate::model::PlanState::Pending;
        Ok(())
    })
    .unwrap();
    let _ = crate::daemon::plans::approve(State(app.clone()), UrlPath("t1".into()))
        .await
        .unwrap();
    assert!(!review_due(&app, &app.task("t1").unwrap()));
    assert_eq!(app.queued_reviews(), 0);
    schedule_reviews(&app);
    assert!(app.review_starting.lock().unwrap().is_empty());
    app.with_task("t1", |task| {
        task.steps[1].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    assert!(review_due(&app, &app.task("t1").unwrap()));
    schedule_reviews(&app);
    crate::test_wait::timeout(async {
        while !app.reviewer_running(&app.task("t1").unwrap()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the planner's implementation receives a review");
    let reviewer = app.task("t1").unwrap().review.unwrap().reviewer;
    app.term(&reviewer).unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn approved_planning_boundary_survives_store_reload() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t1", |task| {
        task.add_step("Implement approved plan".into(), None);
        task.plan.required = true;
        task.plan.state = crate::model::PlanState::Pending;
        Ok(())
    })
    .unwrap();
    let _ = crate::daemon::plans::approve(State(app.clone()), UrlPath("t1".into()))
        .await
        .unwrap();
    app.flush_store().await.unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    let mut restored: TaskRecord = serde_json::from_value(
        saved["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == "t1")
            .unwrap()
            .clone(),
    )
    .unwrap();
    assert_eq!(restored.plan.planning_steps, 1);
    restored.steps.pop();
    assert!(!review::eligible(&restored, TaskStatus::Idle, false, false));
    let step = restored.add_step("Implementation after restart".into(), None);
    restored.step_mut(&step.id).unwrap().status = StepStatus::Done;
    assert!(review::eligible(&restored, TaskStatus::Idle, false, false));

    let legacy: crate::model::Plan =
        serde_json::from_value(serde_json::json!({"state":"approved"})).unwrap();
    assert_eq!(legacy.planning_steps, 0);
    restored.steps.pop();
    restored.plan = legacy;
    assert!(review::eligible(&restored, TaskStatus::Idle, false, false));
}

#[tokio::test]
async fn workspace_add_and_profile_plan_approval_accept_queued_work() {
    for full in [false, true] {
        let dir = TestDir::new();
        let app = fixture(&dir).await;
        for id in ["t1", "t2"] {
            app.with_task(id, |task| {
                task.workspace = None;
                Ok(())
            })
            .unwrap();
        }
        let holder = test_terminal().await;
        if full {
            for id in ["t1", "t2"] {
                app.with_task(id, |task| {
                    task.review_enabled = Some(false);
                    Ok(())
                })
                .unwrap();
                app.terms.lock().unwrap().insert(id.into(), holder.clone());
            }
        }
        let mut started = Vec::new();
        for prompt in ["", "Implement the requested fix"] {
            let added = crate::daemon::workspaces::add_agent(
                State(app.clone()),
                UrlPath(ROOT.into()),
                Json(
                    serde_json::from_value(serde_json::json!({"agent":"claude", "prompt":prompt}))
                        .unwrap(),
                ),
            )
            .await
            .unwrap()
            .0;
            if full {
                assert_eq!(added.status, TaskStatus::Starting);
                assert_eq!(added.starting_reason.as_deref(), Some("Waiting for a slot"));
                assert!(app.task(&added.id).unwrap().run.queued_dispatch.is_some());
                assert!(app.term(&added.id).is_none());
            } else {
                // Reviews still waiting on their prep checks hold no slot; the
                // prompted agent takes one and the manual session none.
                assert!(app.task(&added.id).unwrap().run.queued_dispatch.is_none());
                assert!(app.term(&added.id).is_some());
                started.push(added.id);
            }
        }
        app.with_task("t3", |task| {
            task.worktree = Some(app.repo.clone());
            task.workspace = Some(ROOT.into());
            task.agent = Some(Agent::Claude);
            task.dispatched_at = Some(1);
            task.add_step("Implement approved plan".into(), None);
            task.plan.required = true;
            task.plan.state = crate::model::PlanState::Pending;
            Ok(())
        })
        .unwrap();
        let _ = crate::daemon::plans::approve_with_agent(
            State(app.clone()),
            UrlPath("t3".into()),
            Ok(Some(Json(
                serde_json::from_value(serde_json::json!({"profile":"claude"})).unwrap(),
            ))),
        )
        .await
        .unwrap();
        assert_eq!(
            app.task("t3").unwrap().plan.state,
            crate::model::PlanState::Approved
        );
        let runner = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| {
                task.steps
                    .iter()
                    .any(|step| step.title == "Implement approved plan")
            })
            .unwrap()
            .clone();
        assert_ne!(runner.id, "t3");
        assert_eq!(runner.plan.state, crate::model::PlanState::Approved);
        if full {
            assert!(runner.run.queued_dispatch.is_some());
            assert!(app.term(&runner.id).is_none());
        } else {
            assert!(runner.run.queued_dispatch.is_none());
            assert!(app.term(&runner.id).is_some());
            started.push(runner.id.clone());
        }
        assert_eq!(app.active_task_agents().len(), 2);
        holder.kill_and_wait().await;
        for id in started {
            app.term(&id).unwrap().kill_and_wait().await;
        }
    }
}

#[tokio::test]
async fn queued_dispatch_survives_reopening_the_server_and_can_be_cancelled() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    for id in ["t1", "t2"] {
        app.with_task(id, |task| {
            task.review_enabled = Some(false);
            Ok(())
        })
        .unwrap();
    }
    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    let holder = test_terminal().await;
    app.terms
        .lock()
        .unwrap()
        .insert("t1".into(), holder.clone());
    let mut body = dispatch_body();
    body.args = vec!["--model".into(), "fixture-model".into()];
    body.skip_setup = true;
    body.fresh = true;
    let queued = dispatch(State(app.clone()), UrlPath("t3".into()), body)
        .await
        .unwrap()
        .0;
    assert_eq!(queued.status, TaskStatus::Starting);
    let repo = app.repo.clone();
    app.flush_store().await.unwrap();
    holder.kill_and_wait().await;
    drop(app);
    let (mut app, router) = crate::daemon::open_project_with_config(
        &repo,
        Default::default(),
        dir.0.join("global/config.json"),
    )
    .await
    .unwrap();
    drop(router);
    Arc::get_mut(&mut app).unwrap().exe = dir.0.join("treadle");
    let saved = app.task("t3").unwrap();
    let request = saved.run.queued_dispatch.as_ref().unwrap();
    assert_eq!(request.args, ["--model", "fixture-model"]);
    assert!(request.skip_setup && request.fresh);
    assert_eq!(app.view(&saved).status, TaskStatus::Starting);
    assert!(app.active_task_agents().is_empty());
    crate::daemon::dispatch::schedule_queued(&app);
    crate::test_wait::timeout(async {
        while app.term("t3").is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(app.task("t3").unwrap().run.queued_dispatch.is_none());
    assert!(
        app.task("t3")
            .unwrap()
            .run
            .launch_args
            .contains(&"fixture-model".into())
    );
    app.term("t3").unwrap().kill_and_wait().await;
    // A stopped queued request stays cancelled when the scheduler runs again.
    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    let holder = test_terminal().await;
    app.terms
        .lock()
        .unwrap()
        .insert("t1".into(), holder.clone());
    let _ = dispatch(State(app.clone()), UrlPath("t3".into()), dispatch_body())
        .await
        .unwrap();
    let _ = crate::daemon::lifecycle::kill(State(app.clone()), UrlPath("t3".into()))
        .await
        .unwrap();
    holder.kill_and_wait().await;
    crate::daemon::dispatch::schedule_queued(&app);
    assert!(app.task("t3").unwrap().run.queued_dispatch.is_none());
    assert!(app.term("t3").is_none());
}

#[tokio::test]
async fn review_status_requires_a_live_current_reviewer_and_explains_capacity() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    let target = app.task("t1").unwrap();
    let status = app.view(&target).workspace_status;
    assert_eq!(status.key, "review_queued");
    assert_eq!(status.name, "Review queued");
    assert_eq!(status.colour, ColourRole::Muted);
    assert_eq!(status.gate, Gate::Review);
    assert!(status.needs.is_none());
    let term = test_terminal().await;
    for id in ["t4", "t5"] {
        let mut holder = task();
        holder.id = id.into();
        holder.agent = Some(Agent::Codex);
        app.store.lock().unwrap().tasks.push(holder);
        app.terms.lock().unwrap().insert(id.into(), term.clone());
    }
    assert_eq!(
        app.view(&target).workspace_status.detail,
        "Waiting for a worker slot (2 of 2)"
    );
    app.terms.lock().unwrap().clear();
    app.with_task("t1", |task| {
        task.review = Some(
            serde_json::from_value(serde_json::json!({
                "reviewer":"t6", "state":"running", "at_steps":1, "requested_at":1
            }))
            .unwrap(),
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(
        app.view(&app.task("t1").unwrap()).workspace_status.key,
        "review_queued"
    );
    app.terms.lock().unwrap().insert("t6".into(), term.clone());
    assert_eq!(
        app.view(&app.task("t1").unwrap()).workspace_status.key,
        "reviewing"
    );
    term.pause().unwrap();
    assert_eq!(
        app.view(&app.task("t1").unwrap()).workspace_status.key,
        "review_queued"
    );
    term.resume().unwrap();
    app.with_task("t1", |task| {
        task.add_step("More work".into(), None);
        task.steps[1].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        app.view(&app.task("t1").unwrap()).workspace_status.key,
        "review_queued"
    );
    term.kill_and_wait().await;
}

#[tokio::test]
async fn finished_workers_release_both_slots_and_keep_their_sessions() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    let mut workers = Vec::new();
    for id in ["t1", "t2"] {
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert(id.into(), term.clone());
        app.with_task(id, |task| {
            task.run.running = true;
            task.run.session = Some(crate::model::Session {
                agent: Agent::Claude,
                id: format!("saved-{id}"),
            });
            Ok(())
        })
        .unwrap();
        hook(&app, id, crate::model::AgentState::Idle);
        workers.push(term);
    }
    assert!(app.active_task_agents().is_empty());
    schedule_reviews(&app);
    // Poll, don't spin: both launches run on this test's runtime thread.
    crate::test_wait::timeout(async {
        while !app.review_starting.lock().unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(app.active_task_agents().len(), 2);
    for id in ["t1", "t2"] {
        let worker = app.task(id).unwrap();
        assert!(app.reviewer_running(&worker));
        assert_eq!(worker.run.session.unwrap().id, format!("saved-{id}"));
        assert!(!worker.run.hibernated);
        let term = app.term(id).unwrap();
        assert!(term.exit_code().is_none() && !term.paused());
        app.term(&worker.review.unwrap().reviewer)
            .unwrap()
            .kill_and_wait()
            .await;
    }
    for term in workers {
        term.kill_and_wait().await;
    }
}

#[tokio::test]
async fn questions_followup_work_conflicts_and_changes_count_again() {
    use crate::model::{AgentState, StepKind};
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    let term = test_terminal().await;
    app.terms.lock().unwrap().insert("t1".into(), term.clone());
    hook(&app, "t1", AgentState::Idle);
    assert!(app.active_task_agents().is_empty());
    for state in [AgentState::Waiting, AgentState::Working] {
        hook(&app, "t1", state);
        assert_eq!(app.active_task_agents(), ["t1"]);
    }
    hook(&app, "t1", AgentState::Idle);
    app.compacting.lock().unwrap().insert("t1".into());
    assert_eq!(app.active_task_agents(), ["t1"]);
    app.compacting.lock().unwrap().clear();
    app.with_task("t1", |task| {
        let step = task.add_step("Resolve merge conflict".into(), None);
        task.step_mut(&step.id).unwrap().kind = StepKind::Merge;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.active_task_agents(), ["t1"]);
    app.with_task("t1", |task| {
        task.steps[1].status = StepStatus::Done;
        task.review = Some(
            serde_json::from_value(serde_json::json!({
                "reviewer":"t4", "state":"running", "at_steps":1, "requested_at":1
            }))
            .unwrap(),
        );
        Ok(())
    })
    .unwrap();
    assert!(app.active_task_agents().is_empty());
    hook(&app, "t1", AgentState::Working);
    assert_eq!(app.active_task_agents(), ["t1"]);
    hook(&app, "t1", AgentState::Idle);
    app.with_task("t1", |task| {
        task.review.as_mut().unwrap().state = review::ReviewState::Changes;
        Ok(())
    })
    .unwrap();
    assert_eq!(app.active_task_agents(), ["t1"]);
    term.kill_and_wait().await;
}

#[tokio::test]
async fn reviewer_prompt_names_its_own_terminal_and_exact_capture_command() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    start_review(&app, "t1", None, false).await.unwrap();
    let round = app.task("t1").unwrap().review.unwrap();
    let reviewer = app.task(&round.reviewer).unwrap();
    assert_ne!(reviewer.id, "t1");
    let brief =
        std::fs::read_to_string(app.repo.join(".treadle").join(reviewer.brief_name())).unwrap();
    for text in [&reviewer.prompt, &brief] {
        assert!(text.contains(&format!("Your reviewer task id is `{}`", reviewer.id)));
        assert!(text.contains(&format!(
            "Your own terminal id for evidence is `{}`",
            reviewer.id
        )));
        assert!(text.contains(&format!(
            "review pass --summary \"<findings and verification>\" --capture {}=verification",
            reviewer.id
        )));
    }
    app.term(&reviewer.id).unwrap().kill_and_wait().await;
}

#[tokio::test]
async fn review_post_returns_queued_before_waiting_for_a_check_slot() {
    use crate::daemon::test_support::{git_workspace, review_fixture};
    use tower::ServiceExt;
    let dir = TestDir::new();
    let mut app = git_workspace(&dir).await;
    review_fixture(&mut app);
    let mut config = app.reload_config();
    config.review.profile = Some("codex".into());
    config.checks.max_parallel = 1;
    config.merge.check = Some(crate::merge::Checks::Command("true".into()));
    config.write_atomic(&app.config_file).unwrap();
    app.with_task("t1", |task| {
        task.dispatched_at = Some(1);
        task.add_step("Build".into(), None);
        task.steps[0].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
    let holder = pool.acquire("other-check".into(), 1, false).await.unwrap();
    let router = axum::Router::new()
        .route(
            "/api/tasks/{id}/review",
            axum::routing::post(request_review),
        )
        .with_state(app.clone());
    // The slot stays held, so a POST that waited for it would not return.
    let response = crate::test_wait::timeout(
        router.oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/tasks/t1/review")
                .header("content-type", "application/json")
                .body(axum::body::Body::from("{}"))
                .unwrap(),
        ),
    )
    .await
    .expect("review POST must not wait for the held check slot")
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let view: TaskView = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(view.workspace_status.key, "review_queued");
    assert!(view.review.is_none());
    crate::test_wait::timeout(async {
        while pool.status().unwrap().waiting != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // The base is merged, so the reviewer starts while prep waits for the slot.
    crate::test_wait::timeout(async {
        while app.review_starting.lock().unwrap().contains("t1") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let target = app.task("t1").unwrap();
    assert!(app.reviewer_running(&target), "{target:?}");
    assert_eq!(pool.status().unwrap().waiting, 1);
    assert_eq!(target.prepared_steps, 0);
    let round = target.review.unwrap();
    assert_eq!(round.pin.checks, Some(review::PrepChecks::Running));
    drop(holder);
    crate::test_wait::timeout(async {
        while app.task("t1").unwrap().prepared_steps == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.term(&round.reviewer).unwrap().kill_and_wait().await;
}

fn assert_visible_queue(app: &Shared) {
    let tasks = app.store.lock().unwrap().tasks.clone();
    let visible = tasks
        .iter()
        .filter(|task| app.view(task).workspace_status.key == "review_queued")
        .count();
    assert_eq!(app.queued_reviews(), visible);
}

#[tokio::test]
async fn queued_dispatches_do_not_become_review_queue_reservations() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    assert_eq!(app.queued_reviews(), 1);
    app.with_task("t1", |task| {
        task.run.queued_dispatch = Some(crate::model::QueuedDispatch {
            agent: Some(Agent::Claude),
            profile: None,
            args: Vec::new(),
            workspace: None,
            force: false,
            skip_setup: false,
            fresh: false,
            viewport: None,
            requested_at: 1,
        });
        task.starting_reason = Some(crate::daemon::dispatch::WAITING_FOR_SLOT.into());
        Ok(())
    })
    .unwrap();
    assert_eq!(app.queued_reviews(), 0);
    assert_eq!(
        app.view(&app.task("t1").unwrap()).workspace_status.key,
        "starting"
    );
    assert_visible_queue(&app);
}

#[tokio::test]
async fn counted_starts_remain_visible_while_waiting_for_the_launch_lock() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    app.with_task("t2", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    let lock = app.lifecycle("review-launch").lock_owned().await;
    let Json(view) = queue_review(&app, "t1", None).unwrap();
    assert_eq!(view.workspace_status.key, "review_queued");
    assert_eq!(app.queued_reviews(), 1);
    assert_visible_queue(&app);
    let Json(duplicate) = queue_review(&app, "t1", None).unwrap();
    assert_eq!(duplicate.workspace_status.key, "review_queued");
    assert_eq!(app.queued_reviews(), 1);
    app.with_task("t1", |task| {
        task.review_enabled = Some(false);
        Ok(())
    })
    .unwrap();
    drop(lock);
    crate::test_wait::timeout(async {
        while !app.review_starting.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(app.queued_reviews(), 0);
    assert_visible_queue(&app);
}

#[tokio::test]
async fn cancelled_start_futures_cannot_leave_invisible_queue_reservations() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    for id in ["t1", "t2"] {
        app.with_task(id, |task| {
            task.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"t4", "state":"passed", "at_steps":1, "requested_at":1, "finished_at":2})).unwrap());
            Ok(())
        }).unwrap();
    }
    assert_eq!(app.queued_reviews(), 0);
    let token = app
        .review_starting
        .lock()
        .unwrap()
        .insert("t1".into())
        .unwrap();
    assert_eq!(app.queued_reviews(), 1);
    assert_visible_queue(&app);
    let worker = tokio::spawn(async move {
        let _start = token;
        std::future::pending::<()>().await;
    });
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    assert_eq!(app.queued_reviews(), 0);
    assert!(app.review_starting.lock().unwrap().tokens.is_empty());
    assert_visible_queue(&app);
    // A later attempt can reserve the same task immediately.
    let token = app
        .review_starting
        .lock()
        .unwrap()
        .insert("t1".into())
        .unwrap();
    assert_eq!(app.queued_reviews(), 1);
    drop(token);
    assert_eq!(app.queued_reviews(), 0);
}

#[tokio::test]
async fn queued_requests_keep_the_selected_profile_and_do_not_duplicate_reviewers() {
    let dir = TestDir::new();
    let app = fixture(&dir).await;
    let term = test_terminal().await;
    for id in ["t4", "t5"] {
        let mut holder = task();
        holder.id = id.into();
        holder.agent = Some(Agent::Claude);
        app.store.lock().unwrap().tasks.push(holder);
        app.terms.lock().unwrap().insert(id.into(), term.clone());
    }
    let Json(view) = queue_review(&app, "t1", None).unwrap();
    assert_eq!(view.workspace_status.key, "review_queued");
    assert_eq!(
        view.workspace_status.detail,
        "Waiting for a worker slot (2 of 2)"
    );
    let Json(again) = queue_review(&app, "t1", None).unwrap();
    assert_eq!(again.workspace_status.key, "review_queued");
    let _ = queue_review(&app, "t2", None).unwrap();
    set_review_enabled(&app, "t2", false).await.unwrap();
    crate::test_wait::timeout(async {
        while app.review_starting.lock().unwrap().contains("t2") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(app.task("t2").unwrap().review.is_none());
    let mut config = app.reload_config();
    config.review.profile = Some("codex".into());
    config.write_atomic(&app.config_file).unwrap();
    app.terms.lock().unwrap().clear();
    term.kill_and_wait().await;
    crate::test_wait::timeout(async {
        while app.review_starting.lock().unwrap().contains("t1") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let reviewer = app.task("t1").unwrap().review.unwrap().reviewer;
    assert_eq!(
        app.task(&reviewer).unwrap().profile.as_deref(),
        Some("claude")
    );
    assert_eq!(
        app.store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|task| task.review_of.as_deref() == Some("t1"))
            .count(),
        1
    );
    let previous = app.term(&reviewer).unwrap();
    app.with_task("t1", |task| {
        task.review.as_mut().unwrap().state = review::ReviewState::Passed;
        Ok(())
    })
    .unwrap();
    let mut config = app.reload_config();
    config.max_workers = 1;
    config.write_atomic(&app.config_file).unwrap();
    let _ = queue_review(&app, "t1", Some("claude".into())).unwrap();
    crate::test_wait::timeout(async {
        while app.review_starting.lock().unwrap().contains("t1") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let next = app.task("t1").unwrap().review.unwrap().reviewer;
    assert_ne!(next, reviewer);
    assert!(previous.exit_code().is_some());
    app.term(&next).unwrap().kill_and_wait().await;
}
