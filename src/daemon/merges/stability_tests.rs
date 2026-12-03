use super::tests::{add_workspace, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};

#[tokio::test]
async fn a_task_queued_before_dispatch_waits_while_a_ready_task_lands() {
    for state in ["no-branch", "missing-branch", "no-commits"] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut task = crate::daemon::test_support::task();
        task.id = "t2".into();
        if state == "missing-branch" {
            task.branch = Some("treadle/not-created".into());
        }
        if state == "no-commits" {
            let path = app.dot.join("worktrees/t2");
            git::create_worktree(&app.repo, "treadle/t2", &path, "main")
                .await
                .unwrap();
            task.branch = Some("treadle/t2".into());
            task.worktree = Some(path);
            task.base_branch = Some("main".into());
            task.add_step("Finished without a commit".into(), None);
            task.steps[0].status = StepStatus::Done;
        }
        app.store.lock().unwrap().tasks.push(task);
        queue(&app, &["t2", "t1"], true).await;
        drain(&app).await.unwrap();
        let waiting = app.task("t2").unwrap().merge.unwrap();
        assert!(waiting.queued);
        assert_eq!(waiting.reason.as_deref(), Some(WAITING_TO_START));
        assert!(waiting.error.is_none(), "{waiting:?}");
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
    }
}

#[tokio::test]
async fn changed_files_errors_and_timeouts_stay_on_the_item() {
    for failure in ["error", "timeout"] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        queue(&app, &["t1", "t2"], true).await;
        let marker = app.repo.join(format!(".{failure}-changed-files-t1"));
        std::fs::write(&marker, "").unwrap();
        tick(&app).await;
        let record = app.task("t1").unwrap().merge.unwrap();
        let error = record.error.unwrap();
        assert!(error.contains("git "), "{error}");
        let shown =
            crate::daemon::workspace_status::workspace_status(&app, &app.task("t1").unwrap());
        assert!(shown.merge.detail.contains(&error), "{:?}", shown.merge);
        if failure == "timeout" {
            assert!(
                error.contains("stall") && error.contains("timed out"),
                "{error}"
            );
        }
        assert_eq!(
            app.task("t2").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        assert!(super::super::health::stopped(&app).is_none());
        std::fs::remove_file(marker).unwrap();
        tick(&app).await;
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Merged);
        assert!(record.error.is_none());
    }
}

#[tokio::test]
async fn requeue_clears_an_error_even_when_the_item_is_already_queued() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    queue(&app, &["t1"], true).await;
    update(&app, "t1", |record| {
        record.error = Some("Interrupted by a restart".into())
    })
    .unwrap();
    queue(&app, &["t1"], true).await;
    assert!(app.task("t1").unwrap().merge.unwrap().error.is_none());
}

#[tokio::test]
async fn repeated_item_errors_and_status_reads_keep_the_original_timestamp() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    queue(&app, &["t1"], true).await;
    app.with_task("t1", |task| {
        task.worktree = Some(task.worktree.as_ref().unwrap().with_extension("missing"));
        Ok(())
    })
    .unwrap();
    let _ = status(State(app.clone())).await.unwrap();
    update(&app, "t1", |record| record.blockers_at = Some(1)).unwrap();
    let before = serde_json::to_value(app.task("t1").unwrap()).unwrap();
    for _ in 0..3 {
        let _ = status(State(app.clone())).await.unwrap();
        tick(&app).await;
    }
    let after = serde_json::to_value(app.task("t1").unwrap()).unwrap();
    assert_eq!(
        after, before,
        "a persistent error must not rewrite its first-observed timestamp or task record"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kills_waiting_for_lifecycle_do_not_consume_pty_blocking_slots() {
    let app = crate::daemon::test_support::app();
    app.store
        .lock()
        .unwrap()
        .tasks
        .push(crate::daemon::test_support::task());
    let guard = app.lifecycle("t1").lock_owned().await;
    let mut kills = Vec::new();
    for _ in 0..32 {
        let app = app.clone();
        kills.push(tokio::spawn(async move {
            crate::daemon::lifecycle::kill(State(app), UrlPath("t1".into())).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let probe = crate::test_wait::timeout(crate::pty::Host::blocking(|| 7)).await;
    drop(guard);
    for kill in kills {
        let _ = kill.await.unwrap();
    }
    assert_eq!(
        probe.expect("lifecycle waiters exhausted the PTY blocking pool"),
        7
    );
}
