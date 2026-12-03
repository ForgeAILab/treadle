use super::tests::{add_workspace, commit, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::merge::Checks;

fn configure(app: &App, command: &str) {
    let mut config = app.reload_config();
    config.merge.check = Some(Checks::Command(command.into()));
    config.review.enabled = false;
    config.write_atomic(&app.config_file).unwrap();
}

/// Gives `id` a finished work step, so its readiness reads no git.
fn finished(app: &App, id: &str) {
    app.with_task(id, |task| {
        task.add_step("Work".into(), None);
        task.steps[0].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
}

fn shown(app: &App, id: &str) -> crate::workspace_status::WorkspaceStatus {
    super::super::super::workspace_status::workspace_status(app, &app.task(id).unwrap())
}

fn queued(app: &App) -> Vec<String> {
    app.store
        .lock()
        .unwrap()
        .merge_queue
        .iter()
        .map(|item| item.task.clone())
        .collect()
}

/// Baseline runs on main, told apart from task checks by their directory.
/// A failing check runs twice: it is retried once.
fn baselines(runs: &std::path::Path) -> usize {
    std::fs::read_to_string(runs)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("/merges/main/"))
        .count()
}

/// An item that left the queue at "Main is failing checks".
fn stopped_at_main(app: &App, id: &str) -> Record {
    let task = app.task(id).unwrap();
    assert!(task.steps.is_empty(), "main must not create a repair step");
    let record = task.merge.unwrap();
    assert!(record.main_failure.is_some(), "{record:?}");
    assert!(!record.queued && record.held, "{record:?}");
    assert!(!queued(app).contains(&id.to_owned()));
    let status = shown(app, id);
    assert_eq!(status.key, "main_failing");
    assert_eq!(status.merge.key, "main_failing");
    record
}

#[tokio::test]
async fn an_unreadable_item_does_not_stop_other_items_or_the_queue() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(&app, "true");
    for id in ["t1", "t2"] {
        finished(&app, id);
    }
    queue(&app, &["t1", "t2"], true).await;
    let worktree = app.task("t1").unwrap().worktree.unwrap();
    let away = worktree.with_extension("away");
    std::fs::rename(&worktree, &away).unwrap();
    for _ in 0..4 {
        tick(&app).await;
    }
    assert!(app.task("t1").unwrap().merge.unwrap().error.is_some());
    assert_eq!(
        app.task("t2").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert!(super::super::health::stopped(&app).is_none());
    assert_ne!(shown(&app, "t1").key, "queue_stopped");
    std::fs::rename(&away, &worktree).unwrap();
    tick(&app).await;
    assert_eq!(
        app.task("t1").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
}

#[tokio::test]
async fn a_failing_main_stops_the_item_and_a_new_main_commit_leaves_it_stopped() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let runs = app.dot.join("runs");
    configure(
        &app,
        &format!("echo \"$PWD\" >> '{}'; test -e fixed.txt", runs.display()),
    );
    queue(&app, &["t1"], false).await;
    drain(&app).await.unwrap();
    stopped_at_main(&app, "t1");
    let told = notices(&app);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("t1") && told[0].contains("test -e fixed.txt"));
    let ran = std::fs::read_to_string(&runs).unwrap();

    commit(&app.repo, "fixed.txt", "fixed").await;
    for _ in 0..2 {
        tick(&app).await;
    }
    let record = stopped_at_main(&app, "t1");
    assert_ne!(record.state, MergeState::Merged);
    assert_eq!(notices(&app).len(), 1);
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        ran,
        "no check reruns"
    );
}

#[tokio::test]
async fn an_explicit_merge_reruns_the_main_baseline_and_lands_once_main_passes() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let runs = app.dot.join("runs");
    let healthy = app.dot.join("main-healthy");
    configure(
        &app,
        &format!(
            "echo \"$PWD\" >> '{}'; test -e '{}'",
            runs.display(),
            healthy.display()
        ),
    );
    queue(&app, &["t1"], false).await;
    drain(&app).await.unwrap();
    stopped_at_main(&app, "t1");
    assert_eq!(baselines(&runs), 2);

    // Main is still broken at the same commit: the retry runs the baseline again.
    queue(&app, &["t1"], false).await;
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.queued && !record.held && record.main_failure.is_none());
    assert_eq!(queued(&app), ["t1"]);
    drain(&app).await.unwrap();
    stopped_at_main(&app, "t1");
    assert_eq!(baselines(&runs), 4, "the cached failure must not be reused");

    std::fs::write(&healthy, "").unwrap();
    queue(&app, &["t1"], false).await;
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Merged);
    assert!(record.main_failure.is_none());
}

#[tokio::test]
async fn queued_items_land_after_the_app_is_rebuilt_from_the_saved_store() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(&app, "true");
    queue(&app, &["t1", "t2"], false).await;
    // The server stopped while t1 was landing.
    app.with_task("t1", |task| {
        let record = task.merge.as_mut().unwrap();
        record.state = MergeState::Running;
        record.stage = "check".into();
        Ok(())
    })
    .unwrap();
    app.flush_store().await.unwrap();
    let repo = app.repo.clone();
    drop(app);
    let (app, router) = crate::daemon::open_project_with_config(
        &repo,
        Default::default(),
        dir.0.join("global/config.json"),
    )
    .await
    .unwrap();
    drop(router);
    assert_eq!(queued(&app), ["t1", "t2"]);
    for id in ["t1", "t2"] {
        let record = app.task(id).unwrap().merge.unwrap();
        assert!(record.queued && record.state == MergeState::Queued, "{id}");
    }
    schedule(&app);
    crate::test_wait::timeout(async {
        while app.merge_running.load(std::sync::atomic::Ordering::SeqCst)
            || ["t1", "t2"]
                .iter()
                .any(|id| app.task(id).unwrap().merge.unwrap().state != MergeState::Merged)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both queued items land after the restart");
    assert!(queued(&app).is_empty());
}
