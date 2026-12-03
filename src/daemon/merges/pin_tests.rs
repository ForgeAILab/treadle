//! Landing re-checks the passed review's pin against the exact head it lands.
use super::tests::{commit, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::review::{Pin, Review, ReviewState};

/// t1 with finished work and a pass pinned at its current head.
async fn passed(dir: &TestDir) -> (Shared, PathBuf, String) {
    let app = git_workspace(dir).await;
    let worktree = app.task("t1").unwrap().worktree.unwrap();
    let head = git::head_sha(&worktree).await.unwrap();
    pass(&app, &head);
    (app, worktree, head)
}

fn pass(app: &App, head: &str) {
    app.with_task("t1", |task| {
        if task.steps.is_empty() {
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
        }
        task.review_enabled = Some(true);
        task.review = Some(Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "r1".into(),
            state: ReviewState::Passed,
            summary: Some("Passed".into()),
            at_steps: task.work_steps(),
            requested_at: 1,
            finished_at: Some(2),
            pin: Pin {
                head: Some(head.into()),
                ..Default::default()
            },
        });
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn treadles_own_base_integration_lands_on_the_passed_pin() {
    let dir = TestDir::new();
    let (app, worktree, pinned) = passed(&dir).await;
    commit(&app.repo, "other.txt", "main moved\n").await;
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Merged, "{:?}", record.blockers);
    assert_ne!(git::head_sha(&worktree).await.unwrap(), pinned);
    assert_eq!(
        git::run_git(&worktree, &["log", "-1", "--format=%s"])
            .await
            .unwrap(),
        "Merge main into treadle/t1 (treadle)"
    );
}

#[tokio::test]
async fn a_task_commit_after_the_pass_stops_landing_until_a_new_round_passes() {
    let dir = TestDir::new();
    let (app, worktree, pinned) = passed(&dir).await;
    let base = git::head_sha(&app.repo).await.unwrap();
    queue(&app, &["t1"], true).await;
    // Arrives before the metadata tick could mark the pass stale.
    commit(&worktree, "late.txt", "unreviewed\n").await;
    let tip = git::head_sha(&worktree).await.unwrap();
    assert!(!app.task("t1").unwrap().review.unwrap().pin.stale);
    drain(&app).await.unwrap();

    let task = app.task("t1").unwrap();
    let record = task.merge.clone().unwrap();
    assert_eq!(record.state, MergeState::Queued);
    assert!(record.queued);
    assert_eq!(
        record.blockers.first(),
        Some(&format!(
            "review is for {}; branch is at {}",
            &pinned[..7],
            &tip[..7]
        )),
        "the pin blocker is the one shown"
    );
    assert_eq!(
        git::head_sha(&app.repo).await.unwrap(),
        base,
        "nothing landed"
    );
    let round = task.review.unwrap();
    assert!(round.stale(), "the pass no longer covers the branch");
    assert_eq!(round.pin.moved_to.as_deref(), Some(tip.as_str()));

    drain(&app).await.unwrap();
    assert_eq!(
        app.task("t1").unwrap().merge.unwrap().state,
        MergeState::Queued,
        "it waits for a new round"
    );
    assert_eq!(git::head_sha(&app.repo).await.unwrap(), base);

    pass(&app, &tip);
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Merged, "{:?}", record.blockers);
    assert!(
        git::run_git(&app.repo, &["ls-files", "late.txt"])
            .await
            .unwrap()
            .contains("late.txt")
    );
}
