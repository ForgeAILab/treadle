use super::tests::{add_workspace, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::merge::Checks;

fn configure(app: &App, command: &str) {
    let mut config = app.reload_config();
    config.merge.check = Some(Checks::Command(command.into()));
    config.recovery.check_main_on_failure = false;
    config.write_atomic(&app.config_file).unwrap();
}

/// Finishes the open repair step the way `treadle step done` leaves it.
fn finish_repair(app: &App, id: &str) {
    app.with_task(id, |task| {
        task.steps.last_mut().unwrap().status = StepStatus::Done;
        task.last_step_kind = Some(StepKind::Merge);
        Ok(())
    })
    .unwrap();
}

fn order(app: &App) -> Vec<String> {
    app.store
        .lock()
        .unwrap()
        .merge_queue
        .iter()
        .map(|item| item.task.clone())
        .collect()
}

#[tokio::test]
async fn passing_fix_checks_step_rejoins_the_queue_at_its_old_position_and_lands() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!(
            "test -e '{}/fixed' || [ ! -f new.txt ] || {{ echo broken; exit 1; }}",
            app.dot.display()
        ),
    );
    queue(&app, &["t1"], false).await;
    drain(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    assert_eq!(task.steps.last().unwrap().title, "Fix checks");
    assert_eq!(task.merge.as_ref().unwrap().state, MergeState::CheckFailed);
    assert!(order(&app).is_empty());
    // Queued after t1 stepped aside: it must not take t1's turn.
    queue(&app, &["t2"], false).await;
    std::fs::write(app.dot.join("fixed"), "").unwrap();
    finish_repair(&app, "t1");
    assert!(
        super::super::prepare::before_review(&app, "t1")
            .await
            .unwrap()
    );
    assert_eq!(order(&app), ["t1", "t2"]);
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.queued);
    assert_eq!(record.state, MergeState::Queued);
    assert!(record.reason.is_none());
    assert!(record.blockers.is_empty());
    landing_order(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    let status = super::super::super::workspace_status::workspace_status(&app, &task);
    assert_eq!(status.merge.line(), "Queued #1");
    drain(&app).await.unwrap();
    for id in ["t1", "t2"] {
        assert_eq!(
            app.task(id).unwrap().merge.unwrap().state,
            MergeState::Merged,
            "{id}"
        );
    }
    let landed = git::run_git(&app.repo, &["log", "--first-parent", "--format=%s"])
        .await
        .unwrap();
    assert!(
        landed.find("Merge t2:").unwrap() < landed.find("Merge t1:").unwrap(),
        "t1 must land before t2: {landed}"
    );
    assert!(order(&app).is_empty());
}

#[tokio::test]
async fn checks_failed_after_resolution_stays_held_and_out_of_the_queue() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "echo broken; exit 1");
    queue(&app, &["t1"], false).await;
    drain(&app).await.unwrap();
    assert!(order(&app).is_empty());
    finish_repair(&app, "t1");
    assert!(
        !super::super::prepare::before_review(&app, "t1")
            .await
            .unwrap()
    );
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.held);
    assert!(
        record
            .error
            .as_deref()
            .unwrap()
            .starts_with("Checks failed after resolution"),
        "{:?}",
        record.error
    );
    // A later pass of the same step is the manager's call, not the queue's.
    configure(&app, "true");
    super::super::prepare::before_review(&app, "t1")
        .await
        .unwrap();
    drain(&app).await.unwrap();
    assert!(order(&app).is_empty());
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.held);
    assert!(!record.queued);
    assert_ne!(record.state, MergeState::Merged);
}

#[tokio::test]
async fn resolved_base_conflict_rejoins_the_queue_and_lands() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "true");
    super::tests::commit(&app.repo, "file.txt", "main side\n").await;
    queue(&app, &["t1"], false).await;
    drain(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    assert_eq!(task.steps.last().unwrap().title, "Resolve merge with main");
    assert_eq!(task.merge.as_ref().unwrap().state, MergeState::Conflicts);
    assert!(order(&app).is_empty());
    let path = task.worktree.unwrap();
    git::run_git(
        &path,
        &[
            "merge", "--quiet", "--no-ff", "-X", "ours", "-m", "Resolve", "main",
        ],
    )
    .await
    .unwrap();
    finish_repair(&app, "t1");
    assert!(
        super::super::prepare::before_review(&app, "t1")
            .await
            .unwrap()
    );
    assert_eq!(order(&app), ["t1"]);
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Queued);
    assert!(record.queued);
    drain(&app).await.unwrap();
    assert_eq!(
        app.task("t1").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert!(order(&app).is_empty());
}
