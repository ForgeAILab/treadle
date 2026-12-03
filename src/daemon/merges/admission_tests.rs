use super::lock_tests::wait_for;
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::workspace_status::CheckKind;

fn configure(app: &App, timeout: u64) {
    let mut config = app.reload_config();
    config.checks.max_parallel = 2;
    config.merge.check_timeout = timeout;
    config.merge.check = Some(merge::Checks::Command(
        "echo started >> .treadle/starts; while [ ! -e .treadle/release ]; do sleep 0.01; done; echo final-output".into(),
    ));
    config.write_atomic(&app.config_file).unwrap();
}

fn ask(app: &Shared, focused: bool) -> tokio::task::JoinHandle<CheckResponse> {
    let app = app.clone();
    tokio::spawn(async move {
        check_task_response(
            State(app),
            UrlPath("t1".into()),
            Json(CheckRequest {
                focused,
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .0
    })
}

#[tokio::test]
async fn two_tenants_drain_before_handoff_and_focused_runs_never_make_tree_proofs() {
    let one_dir = TestDir::new();
    let two_dir = TestDir::new();
    let one = git_workspace(&one_dir).await;
    let two = git_workspace(&two_dir).await;
    configure(&one, 30);
    configure(&two, 30);
    // Each tenant keeps separate records; their production slot pool is shared.
    let pool = slot_pool(&one);
    let slots = one.dot.join("check-slots");
    std::fs::create_dir_all(&slots).unwrap();
    std::os::unix::fs::symlink(&slots, two.dot.join("check-slots")).unwrap();
    let path_one = one.task("t1").unwrap().worktree.unwrap();
    let path_two = two.task("t1").unwrap().worktree.unwrap();
    let full = ask(&one, false);
    let focused = ask(&two, true);
    wait_for(|| {
        path_one.join(".treadle/starts").exists() && path_two.join(".treadle/starts").exists()
    })
    .await;
    let update = pool.close_admission().unwrap().unwrap();
    assert!(update.try_ready().unwrap().is_none());
    std::fs::write(path_one.join(".treadle/release"), "").unwrap();
    let report = crate::test_wait::timeout(full)
        .await
        .unwrap()
        .unwrap()
        .report
        .unwrap();
    assert!(report.passed() && report.reusable);
    assert_eq!(one.store.lock().unwrap().checks.len(), 1);
    assert!(one.task("t1").unwrap().check.is_some());
    assert!(
        update.try_ready().unwrap().is_none(),
        "the other tenant is still running"
    );
    std::fs::write(path_two.join(".treadle/release"), "").unwrap();
    let report = crate::test_wait::timeout(focused)
        .await
        .unwrap()
        .unwrap()
        .report
        .unwrap();
    assert!(report.passed() && !report.reusable);
    assert!(two.store.lock().unwrap().checks.is_empty());
    assert!(two.task("t1").unwrap().check.is_none());
    assert!(
        std::fs::read_to_string(report.log)
            .unwrap()
            .contains("final-output")
    );
    assert!(update.try_ready().unwrap().is_some());
    drop(update);
    // Reopening does not replay a completed command; a full request reuses proof.
    assert!(
        crate::test_wait::timeout(ask(&one, false))
            .await
            .unwrap()
            .unwrap()
            .reused
            .is_some()
    );
    assert_eq!(
        std::fs::read_to_string(path_one.join(".treadle/starts")).unwrap(),
        "started\n"
    );
}

#[tokio::test]
async fn closed_admission_holds_worker_preparation_train_landing_and_main_entries() {
    for entry in [
        "worker",
        "focused",
        "review-prep",
        "train",
        "landing",
        "main",
    ] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(&app, 30);
        let path = app.task("t1").unwrap().worktree.unwrap();
        std::fs::create_dir_all(path.join(".treadle")).unwrap();
        std::fs::write(path.join(".treadle/release"), "").unwrap();
        let update = slot_pool(&app).close_admission().unwrap().unwrap();
        let checking = app.clone();
        let worker = tokio::spawn(async move {
            match entry {
                "worker" | "focused" => {
                    let report = ask(&checking, entry == "focused").await.unwrap();
                    assert!(report.report.unwrap().passed());
                }
                "review-prep" => {
                    assert!(prepare::prepare(&checking, "t1").await.unwrap().is_none());
                }
                "main" => {
                    let sha = git::head_sha(&checking.repo).await.unwrap();
                    match main_check::command(
                        &checking,
                        &sha,
                        &checking.reload_config().merge,
                        "echo main-check",
                    )
                    .await
                    .unwrap()
                    {
                        main_check::Run::Checked(report) => assert!(report.passed()),
                        main_check::Run::Unprepared { error, .. } => panic!("{error}"),
                    }
                }
                _ => {
                    let task = checking.task("t1").unwrap();
                    let kind = if entry == "train" {
                        CheckKind::Train
                    } else {
                        CheckKind::Landing
                    };
                    let report = check_locked(
                        &checking,
                        &task,
                        &checking.reload_config().merge,
                        &["echo checked".into()],
                        kind,
                    )
                    .await
                    .unwrap();
                    assert!(report.passed());
                }
            }
        });
        wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
        assert!(!worker.is_finished(), "{entry}");
        assert!(app.shell_views("t1").is_empty(), "{entry} launched a child");
        assert!(!path.join(".treadle/starts").exists());
        assert!(
            update.try_ready().unwrap().is_some(),
            "queued {entry} blocks no update"
        );
        drop(update);
        crate::test_wait::timeout(worker).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn check_deadline_records_failure_before_update_is_ready() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, 1);
    let path = app.task("t1").unwrap().worktree.unwrap();
    let checking = ask(&app, false);
    wait_for(|| path.join(".treadle/starts").exists()).await;
    let update = slot_pool(&app).close_admission().unwrap().unwrap();
    assert!(update.try_ready().unwrap().is_none());
    let report = crate::test_wait::timeout(checking)
        .await
        .unwrap()
        .unwrap()
        .report
        .unwrap();
    assert!(!report.passed());
    assert!(
        std::fs::read_to_string(&report.log)
            .unwrap()
            .contains("check timed out after 1 seconds")
    );
    assert_eq!(app.store.lock().unwrap().checks.len(), 1);
    assert!(app.task("t1").unwrap().check.is_some());
    assert!(update.try_ready().unwrap().is_some());
    drop(update);
    assert_eq!(
        std::fs::read_to_string(path.join(".treadle/starts")).unwrap(),
        "started\n"
    );
}
