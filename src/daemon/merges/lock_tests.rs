use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::daemon::{tasks, tell};
use crate::merge::Checks;
use crate::pty::{Spawn, Terminal};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(super) async fn wait_for(mut ready: impl FnMut() -> bool) {
    crate::test_wait::timeout(async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

fn configure(app: &App, limit: usize) {
    let mut config = app.reload_config();
    config.checks.max_parallel = limit;
    config.merge.check = Some(Checks::Command(format!(
        "echo active >> '{0}/active'; while [ ! -e '{0}/release' ]; do sleep 0.02; done",
        app.dot.display()
    )));
    config.write_atomic(&app.config_file).unwrap();
}

pub(super) async fn agent(app: &Shared, id: &str) -> Arc<Terminal> {
    agent_mode(app, id, "idle").await
}

pub(super) async fn agent_mode(app: &Shared, id: &str, mode: &str) -> Arc<Terminal> {
    let path = app.task(id).unwrap().worktree.unwrap();
    std::fs::create_dir_all(path.join(".treadle")).unwrap();
    let term = Terminal::spawn_hosted(
        Spawn {
            program: "/usr/bin/python3",
            args: &[
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/data/message_agent.py")
                    .display()
                    .to_string(),
                "codex".into(),
                mode.into(),
                path.join(".treadle/messages").display().to_string(),
            ],
            cwd: &path,
            env: &[("PATH".into(), "/usr/bin:/bin".into())],
            cols: 160,
            rows: 40,
        },
        |_| {},
    )
    .unwrap();
    app.with_task(id, |task| {
        task.agent = Some(crate::model::Agent::Codex);
        task.review_enabled = Some(false);
        task.dispatched_at = Some(1);
        task.add_step("Work".into(), None);
        task.steps[0].status = StepStatus::Done;
        task.last_step_kind = Some(StepKind::Work);
        Ok(())
    })
    .unwrap();
    app.terms.lock().unwrap().insert(id.into(), term.clone());
    wait_for(|| {
        let screen = term.read_screen(usize::MAX, 0);
        screen.bracketed_paste
            && crate::agent_message::MessageAdapter::new(crate::model::Agent::Codex)
                .unwrap()
                .composer(&screen)
                .is_some_and(|composer| composer.empty)
    })
    .await;
    app.agent_states.lock().unwrap().insert(
        id.into(),
        crate::monitor::HookState::new(crate::model::AgentState::Idle, now_ms()),
    );
    term
}

async fn commands_respond(app: &Shared, id: &str) {
    assert!(app.lifecycle(id).try_lock_owned().is_ok(), "{id} locked");
    let step = app.task(id).unwrap().steps[0].id.clone();
    let _ = crate::test_wait::timeout(tasks::update_step(
        State(app.clone()),
        UrlPath((id.into(), step)),
        Json(serde_json::from_value(serde_json::json!({"summary": "Still responsive"})).unwrap()),
    ))
    .await
    .expect("step waited behind a check")
    .unwrap();
    // `wait` polls this screen endpoint, including its live agent status.
    crate::terminals::screen_for(app, id, 40, 0).unwrap();
    let report = tell::tell(
        State(app.clone()),
        UrlPath(id.into()),
        Json(tell::Request {
            sender: None,
            text: "Continue while checks run".into(),
            now: false,
            timeout: crate::test_wait::LIMIT.as_secs(),
        }),
    )
    .await
    .0;
    assert_eq!(
        report.state,
        tell::DeliveryState::Delivered,
        "{id}: {report:?}"
    );
    app.agent_states.lock().unwrap().insert(
        id.into(),
        crate::monitor::HookState::new(crate::model::AgentState::Idle, now_ms()),
    );
}

#[tokio::test]
async fn prepare_slot_wait_and_running_check_leave_task_commands_available() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    queue::tests::add_workspace(&app, "t2").await;
    configure(&app, 1);
    let one = agent(&app, "t1").await;
    let two = agent(&app, "t2").await;
    let checking_app = app.clone();
    let checking = tokio::spawn(async move {
        check_task_response(
            State(checking_app),
            UrlPath("t2".into()),
            Json(CheckRequest::default()),
        )
        .await
        .unwrap()
    });
    wait_for(|| app.dot.join("active").exists()).await;
    let preparing_app = app.clone();
    let preparing =
        tokio::spawn(async move { prepare::prepare(&preparing_app, "t1").await.unwrap() });
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
    commands_respond(&app, "t1").await;
    commands_respond(&app, "t2").await;
    assert!(!preparing.is_finished() && !checking.is_finished());
    std::fs::write(app.dot.join("release"), "").unwrap();
    assert!(
        crate::test_wait::timeout(preparing)
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    assert!(checking.await.unwrap().0.report.unwrap().passed());
    one.kill_and_wait().await;
    two.kill_and_wait().await;
}

#[tokio::test]
async fn landing_check_and_settle_wait_do_not_take_the_lifecycle_lock() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, 1);
    let term = agent(&app, "t1").await;
    let landing_app = app.clone();
    let landing = tokio::spawn(async move {
        merge_task(
            State(landing_app),
            UrlPath("t1".into()),
            Json(Request::default()),
        )
        .await
        .unwrap()
    });
    wait_for(|| app.dot.join("active").exists()).await;
    let settling_app = app.clone();
    let settling = tokio::spawn(async move {
        tasks::settle(
            State(settling_app),
            UrlPath("t1".into()),
            Json(tasks::Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap()
    });
    commands_respond(&app, "t1").await;
    assert!(!landing.is_finished() && !settling.is_finished());
    std::fs::write(app.dot.join("release"), "").unwrap();
    assert_eq!(
        crate::test_wait::timeout(landing)
            .await
            .unwrap()
            .unwrap()
            .0
            .state,
        MergeState::Merged
    );
    let _ = crate::test_wait::timeout(settling).await.unwrap().unwrap();
    term.kill_and_wait().await;
}

#[tokio::test]
async fn train_checks_and_slot_wait_leave_both_tasks_available() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    queue::tests::add_workspace(&app, "t2").await;
    queue::tests::add_workspace(&app, "t3").await;
    configure(&app, 3);
    let one = agent(&app, "t2").await;
    let two = agent(&app, "t3").await;
    queue::tests::queue(&app, &["t1", "t2", "t3"], true).await;
    let first_holder = check_slot(&app, "holder-1", crate::workspace_status::CheckKind::Worker)
        .await
        .unwrap();
    let second_holder = check_slot(&app, "holder-2", crate::workspace_status::CheckKind::Worker)
        .await
        .unwrap();
    let mut train = train::Train::default();
    let queued = app.store.lock().unwrap().merge_queue.clone();
    assert_eq!(queued.len(), 3);
    train.start(&app, &queued).await.unwrap();
    for id in ["t2", "t3"] {
        assert!(
            app.task(id)
                .unwrap()
                .merge
                .as_ref()
                .unwrap()
                .stage
                .starts_with("train-check:"),
            "{id}: {:?}",
            blockers(&app, &app.task(id).unwrap(), true).await.unwrap()
        );
    }
    wait_for(|| app.dot.join("active").exists() && slot_pool(&app).status().unwrap().waiting == 1)
        .await;
    commands_respond(&app, "t2").await;
    commands_respond(&app, "t3").await;
    std::fs::write(app.dot.join("release"), "").unwrap();
    drop(first_holder);
    drop(second_holder);
    for id in ["t2", "t3"] {
        assert!(
            train
                .take(&app, &app.task(id).unwrap())
                .await
                .unwrap()
                .unwrap()
                .report
                .passed()
        );
    }
    one.kill_and_wait().await;
    two.kill_and_wait().await;
}

#[tokio::test]
async fn preparation_revalidates_the_tree_after_slot_waits_and_running_checks() {
    for waiting in [true, false] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(&app, 1);
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        let holder = if waiting {
            Some(
                check_slot(&app, "worker", crate::workspace_status::CheckKind::Worker)
                    .await
                    .unwrap(),
            )
        } else {
            None
        };
        let preparing_app = app.clone();
        let preparing = tokio::spawn(async move { prepare::prepare(&preparing_app, "t1").await });
        wait_for(|| {
            if waiting {
                slot_pool(&app).status().unwrap().waiting == 1
            } else {
                app.dot.join("active").exists()
            }
        })
        .await;
        assert!(app.check_lock("t1").try_lock_owned().is_err());
        let gate = app
            .merge_gate
            .try_lock()
            .expect("preparation held the merge gate");
        let path = app.task("t1").unwrap().worktree.unwrap();
        queue::tests::commit(&path, "changed.txt", "changed while the gate was released").await;
        drop(gate);
        std::fs::write(app.dot.join("release"), "").unwrap();
        drop(holder);
        let error = crate::test_wait::timeout(preparing)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(
            error.to_string().contains("changed during preparation"),
            "{error}"
        );
        assert_eq!(app.task("t1").unwrap().prepared_steps, 0);
    }
}

#[tokio::test]
async fn landing_rejects_a_tree_changed_while_waiting_for_its_slot() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, 1);
    let base = git::head_sha(&app.repo).await.unwrap();
    let holder = check_slot(&app, "worker", crate::workspace_status::CheckKind::Worker)
        .await
        .unwrap();
    let landing_app = app.clone();
    let landing = tokio::spawn(async move {
        merge_task(
            State(landing_app),
            UrlPath("t1".into()),
            Json(Request::default()),
        )
        .await
        .unwrap()
    });
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
    assert!(app.check_lock("t1").try_lock_owned().is_err());
    let gate = app
        .merge_gate
        .try_lock()
        .expect("landing held the merge gate while waiting");
    let path = app.task("t1").unwrap().worktree.unwrap();
    queue::tests::commit(&path, "changed.txt", "changed while queued").await;
    drop(gate);
    std::fs::write(app.dot.join("release"), "").unwrap();
    drop(holder);
    let record = crate::test_wait::timeout(landing).await.unwrap().unwrap().0;
    assert_eq!(record.state, MergeState::CheckFailed);
    assert!(
        record
            .error
            .unwrap()
            .contains("task worktree changed during checks")
    );
    assert_eq!(git::head_sha(&app.repo).await.unwrap(), base);
}

#[tokio::test]
async fn preparation_takes_the_check_lock_while_a_worker_request_waits_for_a_slot() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, 1);
    let term = agent(&app, "t1").await;
    let holder = check_slot(&app, "holder", crate::workspace_status::CheckKind::Worker)
        .await
        .unwrap();
    let worker_app = app.clone();
    let worker = tokio::spawn(async move {
        check_task_response(
            State(worker_app),
            UrlPath("t1".into()),
            Json(CheckRequest::default()),
        )
        .await
        .unwrap()
        .0
    });
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
    assert!(
        app.check_lock("t1").try_lock_owned().is_ok(),
        "a waiting worker request holds no check lock"
    );
    let preparing_app = app.clone();
    let preparing =
        tokio::spawn(async move { prepare::prepare(&preparing_app, "t1").await.unwrap() });
    // Preparation takes the lock and its check queues behind the worker request.
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 2).await;
    drop(holder);
    // The worker request keeps its place but cannot take the lock, so the slot goes on.
    wait_for(|| app.dot.join("active").exists()).await;
    let status = slot_pool(&app).status().unwrap();
    assert_eq!((status.running, status.waiting), (1, 1));
    assert!(!worker.is_finished());
    std::fs::write(app.dot.join("release"), "").unwrap();
    assert!(
        crate::test_wait::timeout(preparing)
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    let response = crate::test_wait::timeout(worker).await.unwrap().unwrap();
    assert!(
        response.reused.is_some(),
        "the worker reused preparation's pass"
    );
    assert_eq!(
        std::fs::read_to_string(app.dot.join("active"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    term.kill_and_wait().await;
}
