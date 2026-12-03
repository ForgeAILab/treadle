use super::tests::{commit, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace, task};
use crate::review::{Pin, Review, ReviewState};

fn pass(app: &App, id: &str, head: &str) {
    app.with_task(id, |task| {
        task.add_step("Work".into(), None);
        task.steps.last_mut().unwrap().status = StepStatus::Done;
        task.last_step_kind = Some(StepKind::Work);
        task.review_enabled = Some(true);
        task.review = Some(Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "you".into(),
            state: ReviewState::Passed,
            summary: None,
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

async fn kept() -> (TestDir, Shared, PathBuf, Record) {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let path = app.task("t1").unwrap().worktree.unwrap();
    let head = git::head_sha(&path).await.unwrap();
    pass(&app, "t1", &head);
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let first = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(first.state, MergeState::Merged);
    (dir, app, path, first)
}

async fn peer(app: &Shared, path: &std::path::Path, id: &str) -> String {
    app.store.lock().unwrap().tasks.push(TaskRecord {
        id: id.into(),
        workspace: Some("t1".into()),
        ..task()
    });
    commit(path, &format!("{id}.txt"), id).await;
    git::run_git(
        path,
        &[
            "commit",
            "--amend",
            "-qm",
            &format!("Peer work\n\nTreadle-Task: {id}"),
        ],
    )
    .await
    .unwrap();
    let head = git::head_sha(path).await.unwrap();
    pass(app, id, &head);
    super::super::refresh_landed(app, &app.task("t1").unwrap())
        .await
        .unwrap();
    head
}

#[tokio::test]
async fn new_peer_commits_start_another_kept_merge_round_through_both_actions() {
    for when_ready in [false, true] {
        let (_dir, app, path, first) = kept().await;
        let tip = peer(&app, &path, "t2").await;
        let mut config = app.reload_config();
        config.merge.check = Some(merge::Checks::Command("test -f t2.txt".into()));
        config.write_atomic(&app.config_file).unwrap();
        let response = if when_ready {
            enqueue(
                State(app.clone()),
                Json(Enqueue {
                    tasks: vec!["t2".into()],
                    when_ready,
                    settle: false,
                }),
            )
            .await
            .unwrap()
            .0
            .queue
            .remove(0)
            .merge
        } else {
            enqueue_one(
                State(app.clone()),
                UrlPath("t2".into()),
                Json(Request {
                    when_ready,
                    settle: false,
                }),
            )
            .await
            .unwrap()
            .0
        };
        assert_eq!(response.state, MergeState::Queued);
        assert!(response.queued);
        assert!(
            response.commit.is_none(),
            "the previous landing belongs to history"
        );
        drain(&app).await.unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Merged, "{record:?}");
        assert_ne!(record.commit, first.commit);
        assert_eq!(record.attempt, first.attempt + 1);
        let json = serde_json::to_value(&record).unwrap();
        assert_eq!(json["history"][0]["commit"], first.commit.unwrap());
        assert!(app.task("t1").unwrap().check.unwrap().passed());
        assert!(!app.task("t1").unwrap().settled);
        git::run_git(&app.repo, &["merge-base", "--is-ancestor", &tip, "main"])
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn nothing_new_is_explicit_and_never_persists_queue_authorization() {
    for integration_only in [false, true] {
        let (_dir, app, path, first) = kept().await;
        if integration_only {
            commit(&app.repo, "main.txt", "base advanced\n").await;
            git::run_git(
                &path,
                &[
                    "merge",
                    "--no-ff",
                    "-m",
                    "Merge main into treadle/t1 (treadle)",
                    "main",
                ],
            )
            .await
            .unwrap();
        }
        // Repair state left by the old enqueue skip as well.
        update(&app, "t1", |record| record.queued = true).unwrap();
        for when_ready in [false, true] {
            let result = enqueue(
                State(app.clone()),
                Json(Enqueue {
                    tasks: vec!["t1".into()],
                    settle: false,
                    when_ready,
                }),
            )
            .await;
            let error = result
                .err()
                .expect("nothing new must be an explicit response");
            assert_eq!(
                error.1,
                format!(
                    "Nothing new to merge; t1 merged at {}",
                    first.commit.as_ref().unwrap()
                )
            );
            assert!(app.store.lock().unwrap().merge_queue.is_empty());
            let stored = app.task("t1").unwrap().merge.unwrap();
            assert!(!stored.queued);
            assert_eq!(stored.attempt, first.attempt);
            assert_eq!(stored.commit, first.commit);
        }
    }
}

#[tokio::test]
async fn landed_stale_and_changes_requested_members_do_not_block_the_next_round() {
    for state in [ReviewState::Passed, ReviewState::Changes] {
        let (_dir, app, path, _) = kept().await;
        app.with_task("t1", |task| {
            let round = task.review.as_mut().unwrap();
            round.state = state;
            round.pin.stale = true;
            Ok(())
        })
        .unwrap();
        let original = app.task("t1").unwrap().review.unwrap();
        peer(&app, &path, "t2").await;
        assert!(readiness(&app, &app.task("t1").unwrap(), true).is_empty());
        queue(&app, &["t2"], true).await;
        assert!(app.task("t1").unwrap().merge.unwrap().position.is_some());
        landing_order(&app).await.unwrap();
        assert!(
            app.task("t1").unwrap().merge.unwrap().position.is_some(),
            "a landed member cannot clear the round's queue number"
        );
        drain(&app).await.unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Merged, "{record:?}");
        assert!(app.repo.join("t2.txt").exists());
        let host = app.task("t1").unwrap();
        let round = host.review.unwrap();
        assert_eq!(round.pin.head, original.pin.head);
        assert_eq!(round.state, original.state);
        assert_eq!(round.requested_at, original.requested_at);
        assert!(
            host.review_history.is_empty(),
            "no replacement review round"
        );
    }
}

#[tokio::test]
async fn hand_landed_peers_show_merged_and_do_not_block_unlanded_work() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let path = app.task("t1").unwrap().worktree.unwrap();
    let first = peer(&app, &path, "t2").await;
    git::run_git(
        &app.repo,
        &["merge", "--no-ff", "-m", "Land by hand", &first],
    )
    .await
    .unwrap();
    app.with_task("t2", |task| {
        task.review.as_mut().unwrap().pin.stale = true;
        Ok(())
    })
    .unwrap();
    peer(&app, &path, "t3").await;
    let shown =
        super::super::super::workspace_status::workspace_status(&app, &app.task("t2").unwrap());
    assert_eq!(shown.key, "merged");
    assert_eq!(shown.merge.key, "merged");
    queue(&app, &["t3"], true).await;
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Merged, "{record:?}");
    assert!(app.repo.join("t3.txt").exists());
}

#[tokio::test]
async fn unlanded_stale_or_changes_requested_work_still_blocks_a_second_round() {
    for state in [ReviewState::Passed, ReviewState::Changes] {
        let (_dir, app, path, first) = kept().await;
        peer(&app, &path, "t2").await;
        app.with_task("t2", |task| {
            let round = task.review.as_mut().unwrap();
            round.state = state;
            round.pin.stale = true;
            Ok(())
        })
        .unwrap();
        queue(&app, &["t2"], true).await;
        drain(&app).await.unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Queued, "{record:?}");
        assert!(!record.blockers.is_empty());
        assert_eq!(
            git::head_sha(&app.repo).await.unwrap(),
            first.commit.unwrap()
        );
    }
}

#[tokio::test]
async fn a_landed_pin_does_not_cover_new_commits_by_the_same_peer() {
    let (_dir, app, path, _) = kept().await;
    let first = peer(&app, &path, "t2").await;
    git::run_git(
        &app.repo,
        &["merge", "--no-ff", "-m", "Land peer by hand", &first],
    )
    .await
    .unwrap();
    commit(&path, "t2.txt", "follow-up\n").await;
    git::run_git(
        &path,
        &[
            "commit",
            "--amend",
            "-qm",
            "Peer follow-up\n\nTreadle-Task: t2",
        ],
    )
    .await
    .unwrap();
    app.with_task("t2", |task| {
        task.review.as_mut().unwrap().pin.landed = true;
        Ok(())
    })
    .unwrap();
    let main = git::head_sha(&app.repo).await.unwrap();
    let shown =
        super::super::super::workspace_status::workspace_status(&app, &app.task("t2").unwrap());
    assert_ne!(shown.key, "merged");
    queue(&app, &["t2"], true).await;
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert_eq!(record.state, MergeState::Queued, "{record:?}");
    assert!(!record.blockers.is_empty());
    assert_eq!(git::head_sha(&app.repo).await.unwrap(), main);
}

#[tokio::test]
async fn a_second_round_can_settle_and_retains_the_previous_landing() {
    let (_dir, app, path, first) = kept().await;
    let mut config = app.reload_config();
    config.settle_cleanup = crate::config::SettleCleanup::Keep;
    config.write_atomic(&app.config_file).unwrap();
    let tip = peer(&app, &path, "t2").await;
    let _ = enqueue_one(
        State(app.clone()),
        UrlPath("t2".into()),
        Json(Request {
            settle: true,
            when_ready: true,
        }),
    )
    .await
    .unwrap();
    drain(&app).await.unwrap();
    let host = app.task("t1").unwrap();
    let record = host.merge.unwrap();
    assert!(host.settled);
    assert!(app.task("t2").unwrap().settled);
    assert_eq!(record.state, MergeState::Merged, "{record:?}");
    assert_eq!(record.stage, "settle");
    assert!(record.error.is_none(), "{record:?}");
    assert!(!record.queued);
    assert_eq!(record.history.len(), 1);
    assert_eq!(record.history[0].commit, first.commit.unwrap());
    assert_eq!(record.history[0].at, first.at);
    assert_eq!(record.history[0].log, first.log);
    let restored: Record = serde_json::from_value(serde_json::to_value(&record).unwrap()).unwrap();
    assert_eq!(restored.history[0].commit, record.history[0].commit);
    git::run_git(&app.repo, &["merge-base", "--is-ancestor", &tip, "main"])
        .await
        .unwrap();
}
