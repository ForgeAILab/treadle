use super::*;
use crate::daemon::test_support;
use crate::model::StepStatus;

#[test]
fn shared_base_prefers_committed_progress_then_earlier_dispatch_and_declared_lead() {
    let mut a = test_support::task();
    a.dispatched_at = Some(1);
    let mut b = a.clone();
    b.id = "t2".into();
    b.dispatched_at = Some(2);
    let files = vec!["src/shared.rs".into()];
    assert_eq!(preferred(&a, &b, &files, [true, true]).id, a.id);
    let step = b.add_step("Done".into(), None);
    b.step_mut(&step.id).unwrap().status = StepStatus::Done;
    assert_eq!(preferred(&a, &b, &files, [true, true]).id, b.id);
    assert_eq!(preferred(&a, &b, &files, [true, false]).id, a.id);
    a.owns = vec!["src/**".into()];
    b.shares = vec!["src/**".into()];
    assert_eq!(preferred(&a, &b, &files, [false, true]).id, a.id);
}

#[tokio::test]
async fn shared_base_choice_can_flip_either_side_and_rejects_a_third_task() {
    let app = test_support::app();
    let a = test_support::task();
    let mut b = a.clone();
    b.id = "t2".into();
    app.store.lock().unwrap().tasks = vec![a, b];
    assert_eq!(
        base_side(&app, "t1", "t2", &[], Some("t2")).await.unwrap(),
        "t2"
    );
    assert_eq!(
        base_side(&app, "t1", "t2", &[], Some("t1")).await.unwrap(),
        "t1"
    );
    assert!(base_side(&app, "t1", "t2", &[], Some("t3")).await.is_err());
}

async fn fixture() -> (test_support::TestDir, Shared) {
    let dir = test_support::TestDir::new();
    let app = test_support::git_workspace(&dir).await;
    app.shutting_down.store(true, Ordering::Relaxed);
    app.with_task("t1", |task| {
        task.base_branch = Some("main".into());
        task.dispatched_at = Some(1);
        Ok(())
    })
    .unwrap();
    let mut peer = test_support::task();
    peer.id = "t2".into();
    peer.dispatched_at = Some(2);
    peer.branch = Some("treadle/t2".into());
    peer.base_branch = Some("main".into());
    git::run_git(&app.repo, &["branch", "treadle/t2", "main"])
        .await
        .unwrap();
    app.store.lock().unwrap().tasks.push(peer);
    (dir, app)
}

#[tokio::test]
async fn shared_part_copies_only_committed_overlap_and_checks_without_touching_main() {
    let (_dir, app) = fixture().await;
    let main = head(&app, "main").await.unwrap();
    let path = app.task("t1").unwrap().worktree.unwrap();
    std::fs::write(path.join("file.txt"), "dirty edit\n").unwrap();
    let record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    assert_eq!(record.branch, "treadle/shared/t1-t2");
    assert_eq!(
        git::run_git(&app.repo, &["show", &format!("{}:file.txt", record.commit)])
            .await
            .unwrap(),
        "after\nsecond"
    );
    assert!(
        git::run_git(
            &app.repo,
            &["cat-file", "-e", &format!("{}:new.txt", record.commit)]
        )
        .await
        .is_err()
    );
    assert_eq!(head(&app, "main").await.unwrap(), main);
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).unwrap(),
        "dirty edit\n"
    );
    cycle(&app).await.unwrap();
    let ready = records(&app, "t1").remove(0);
    assert_eq!(ready.state, State::Ready);
    assert!(ready.check.passed);
    assert!(!worktree(&app, &record).exists());
    let saved: Ledger =
        serde_json::from_slice(&std::fs::read(app.dot.join("shared-parts.json")).unwrap()).unwrap();
    assert_eq!(saved.records[&record.branch].commit, record.commit);
}

#[tokio::test]
async fn shared_land_part_cherry_picks_onto_main_and_refuses_conflicts_without_changing_ref() {
    let (_dir, app) = fixture().await;
    let mut record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    record.state = State::NeedsHand;
    save(&app, &record).unwrap();
    let source = head(&app, "treadle/t1").await.unwrap();
    assert!(
        land(&app, "t1", &source, None)
            .await
            .unwrap_err()
            .to_string()
            .contains("only the overlapping files")
    );
    let path = app.task("t1").unwrap().worktree.unwrap();
    std::fs::write(path.join("file.txt"), "independent part\n").unwrap();
    git::run_git(&path, &["add", "file.txt"]).await.unwrap();
    git::run_git(&path, &["commit", "-qm", "part"])
        .await
        .unwrap();
    // This commit depends on the previous file version, so it conflicts on main.
    let dependent = head(&app, "treadle/t1").await.unwrap();
    let error = land(&app, "t1", &dependent, None).await.unwrap_err();
    assert!(format!("{error:#}").contains("cherry-pick refused"));
    assert_eq!(head(&app, &record.branch).await.unwrap(), record.commit);
    assert!(!worktree(&app, &record).exists());
    // A single-file commit based on main is accepted instead.
    git::run_git(
        &app.repo,
        &[
            "worktree",
            "add",
            "--detach",
            &app.dot.join("part-source").to_string_lossy(),
            "main",
        ],
    )
    .await
    .unwrap();
    let clean = app.dot.join("part-source");
    std::fs::write(clean.join("file.txt"), "self contained\n").unwrap();
    git::run_git(&clean, &["add", "file.txt"]).await.unwrap();
    git::run_git(&clean, &["commit", "-qm", "self-contained part"])
        .await
        .unwrap();
    let source = git::head_sha(&clean).await.unwrap();
    let next = land(&app, "t1", &source, None).await.unwrap();
    assert_eq!(next.state, State::Checking);
    let parent = git::run_git(&app.repo, &["rev-parse", &format!("{}^", next.commit)])
        .await
        .unwrap();
    assert_eq!(parent, head(&app, "main").await.unwrap());
    cycle(&app).await.unwrap();
    assert_eq!(records(&app, "t2")[0].state, State::Ready);
    remove_worktree(&app, &clean).await.unwrap();
}

#[tokio::test]
async fn shared_part_failed_checks_and_interrupted_checks_survive_restart() {
    let (_dir, mut app) = fixture().await;
    std::fs::write(
        &app.config_file,
        r#"{"merge":{"check":"echo missing-dependency; exit 1"}}"#,
    )
    .unwrap();
    let record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let failure = records(&app, "t1").remove(0);
    assert_eq!(failure.state, State::NeedsHand);
    assert!(failure.check.summary.contains("missing-dependency"));
    assert!(std::path::Path::new(&failure.check.log).exists());
    assert!(!worktree(&app, &record).exists());
    std::sync::Arc::get_mut(&mut app).unwrap().collisions.parts = Cache::default();
    load(&app).unwrap();
    assert_eq!(records(&app, "t1")[0].state, State::NeedsHand);
    let mut interrupted = failure;
    interrupted.state = State::Checking;
    save(&app, &interrupted).unwrap();
    std::sync::Arc::get_mut(&mut app).unwrap().collisions.parts = Cache::default();
    cycle(&app).await.unwrap();
    assert_eq!(records(&app, "t1")[0].state, State::NeedsHand);
    git::run_git(
        &app.repo,
        &["update-ref", "-d", &format!("refs/heads/{}", record.branch)],
    )
    .await
    .unwrap();
    cycle(&app).await.unwrap();
    assert!(records(&app, "t1")[0].lost);
    assert!(!git::branch_exists(&app.repo, &record.branch).await);
}

#[tokio::test]
async fn shared_part_checks_run_in_a_checkout_prepared_like_a_task_worktree() {
    for (setup, passed) in [
        ("echo setup-ran; mkdir -p dist && touch dist/out.txt", true),
        ("echo setup-broke; exit 4", false),
    ] {
        let (_dir, app) = fixture().await;
        git::ensure_excluded(&app.common, "dist/").await.unwrap();
        std::fs::write(
            &app.config_file,
            serde_json::json!({
                "worktree_setup": setup,
                "merge": {"check": "test -e dist/out.txt"},
            })
            .to_string(),
        )
        .unwrap();
        let record = create(&app, "t1", "t2", vec!["file.txt".into()])
            .await
            .unwrap();
        cycle(&app).await.unwrap();
        let checked = records(&app, "t1").remove(0);
        assert_eq!(checked.check.passed, passed, "{:?}", checked.check);
        let log = std::fs::read_to_string(&checked.check.log).unwrap();
        assert!(log.contains(&format!("$ {setup}")), "{log}");
        if !passed {
            assert_eq!(checked.state, State::NeedsHand);
            assert!(
                checked
                    .check
                    .summary
                    .contains("worktree_setup exited with exit status: 4"),
                "{}",
                checked.check.summary
            );
        }
        assert!(!worktree(&app, &record).exists());
    }
}

#[tokio::test]
async fn shared_part_tracks_manual_merges_and_deletes_only_after_both_consumed_it() {
    let (_dir, app) = fixture().await;
    let main = head(&app, "main").await.unwrap();
    let record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let base = app.task("t1").unwrap().worktree.unwrap();
    git::run_git(&base, &["merge", "--no-edit", &record.branch])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let one = records(&app, "t1").remove(0);
    assert_eq!(one.state, State::Ready);
    assert!(one.merged_by.contains_key("t1"));
    assert!(!one.merged_by.contains_key("t2"));
    assert!(git::branch_exists(&app.repo, &record.branch).await);
    git::run_git(&app.repo, &["merge", "--no-edit", "treadle/t1"])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    assert!(records(&app, "t1")[0].landed_by.contains_key("t1"));
    assert!(git::branch_exists(&app.repo, &record.branch).await);
    let peer = app.dot.join("peer");
    git::run_git(
        &app.repo,
        &["worktree", "add", &peer.to_string_lossy(), "treadle/t2"],
    )
    .await
    .unwrap();
    git::run_git(&peer, &["merge", "--no-edit", "main"])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let done = records(&app, "t1").remove(0);
    assert_eq!(done.state, State::Done);
    assert!(done.merged_by.contains_key("t2"));
    assert!(!git::branch_exists(&app.repo, &record.branch).await);
    assert_ne!(head(&app, "main").await.unwrap(), main);
    remove_worktree(&app, &peer).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn shared_ready_tells_both_agents_exactly_once_across_restart() {
    use crate::daemon::{collisions::notices, tell};
    use crate::model::Agent;
    let (_dir, mut app) = fixture().await;
    let (messages, _transport_app, term) = tell::message_fixture(Agent::Codex, "idle").await;
    for id in ["t1", "t2"] {
        app.with_task(id, |task| {
            task.agent = Some(Agent::Codex);
            Ok(())
        })
        .unwrap();
        app.terms.lock().unwrap().insert(id.into(), term.clone());
    }
    create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    for _ in 0..2 {
        notices::deliver_next(&app, now_ms()).await.unwrap();
    }
    cycle(&app).await.unwrap();
    assert_eq!(records(&app, "t1")[0].delivered_tell_ids.len(), 2);
    let texts = || {
        std::fs::read_to_string(messages.0.join("events"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|event| event["event"] == "text")
            .collect::<Vec<_>>()
    };
    assert_eq!(texts().len(), 2);
    assert!(texts().iter().all(|event| {
        event["value"]
            .as_str()
            .unwrap()
            .contains("Merge `treadle/shared/t1-t2` into your branch now")
    }));
    let inner = std::sync::Arc::get_mut(&mut app).unwrap();
    inner.collisions.parts = Cache::default();
    inner.collisions.notices_reset_for_test();
    cycle(&app).await.unwrap();
    notices::deliver_next(&app, now_ms() + 60_000)
        .await
        .unwrap();
    assert_eq!(texts().len(), 2);
    term.kill_and_wait().await;
}

#[tokio::test]
async fn shared_cancellation_invalidates_notifications() {
    let (_dir, app) = fixture().await;
    let record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let notice = crate::daemon::collisions::notices::PartNotice {
        branch: record.branch.clone(),
        revision: record.revision,
        ready: true,
    };
    assert!(notice_current(&app, &notice));
    let _ = cancel(
        axum::extract::State(app.clone()),
        axum::extract::Path("t1".into()),
        axum::Json(CancelRequest {
            branch: record.branch,
        }),
    )
    .await
    .unwrap();
    assert_eq!(records(&app, "t1")[0].state, State::Cancelled);
    assert!(!notice_current(&app, &notice));
}

#[tokio::test]
async fn shared_cancel_then_resolve_recreates_the_part_and_rejects_old_notifications() {
    let (_dir, app) = fixture().await;
    let main = head(&app, "main").await.unwrap();
    let first = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let old_notice = crate::daemon::collisions::notices::PartNotice {
        branch: first.branch.clone(),
        revision: first.revision,
        ready: true,
    };
    let _ = cancel(
        axum::extract::State(app.clone()),
        axum::extract::Path("t1".into()),
        axum::Json(CancelRequest {
            branch: first.branch.clone(),
        }),
    )
    .await
    .unwrap();
    assert!(!git::branch_exists(&app.repo, &first.branch).await);
    let second = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    assert_eq!(second.state, State::Checking);
    assert!(second.created_at > first.created_at);
    assert!(second.revision > first.revision);
    cycle(&app).await.unwrap();
    assert_eq!(records(&app, "t1")[0].state, State::Ready);
    assert_eq!(head(&app, &second.branch).await.unwrap(), second.commit);
    assert!(!notice_current(&app, &old_notice));
    assert_eq!(head(&app, "main").await.unwrap(), main);
}

#[tokio::test]
async fn shared_cancel_cleanup_survives_restart_and_resolve_can_finish_pending_cleanup() {
    let (_dir, mut app) = fixture().await;
    let mut first = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    first.state = State::Cancelled;
    save(&app, &first).unwrap();
    std::sync::Arc::get_mut(&mut app).unwrap().collisions.parts = Cache::default();
    cycle(&app).await.unwrap();
    assert!(!git::branch_exists(&app.repo, &first.branch).await);
    let mut second = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    second.state = State::Cancelled;
    save(&app, &second).unwrap();
    let third = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    assert_eq!(third.state, State::Checking);
    assert!(third.revision > second.revision);
    assert_eq!(head(&app, &third.branch).await.unwrap(), third.commit);
}

#[tokio::test]
async fn shared_cancel_and_retry_preserve_a_manually_changed_ref() {
    let (_dir, app) = fixture().await;
    let first = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    let manual = head(&app, "main").await.unwrap();
    git::run_git(
        &app.repo,
        &[
            "update-ref",
            &format!("refs/heads/{}", first.branch),
            &manual,
            &first.commit,
        ],
    )
    .await
    .unwrap();
    assert!(
        cancel(
            axum::extract::State(app.clone()),
            axum::extract::Path("t1".into()),
            axum::Json(CancelRequest {
                branch: first.branch.clone()
            })
        )
        .await
        .is_err()
    );
    assert!(
        create(&app, "t1", "t2", vec!["file.txt".into()])
            .await
            .is_err()
    );
    assert_eq!(head(&app, &first.branch).await.unwrap(), manual);
}

#[tokio::test]
async fn shared_cancel_during_extraction_retains_the_completed_commit_for_cleanup() {
    let (_dir, app) = fixture().await;
    let completed = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    let mut interrupted = completed.clone();
    interrupted.commit.clear();
    interrupted.state = State::Cancelled;
    save(&app, &interrupted).unwrap();
    save(&app, &completed).unwrap();
    let cancelled = records(&app, "t1").remove(0);
    assert_eq!(cancelled.state, State::Cancelled);
    assert_eq!(cancelled.commit, completed.commit);
    cycle(&app).await.unwrap();
    assert!(!git::branch_exists(&app.repo, &completed.branch).await);
    assert_eq!(
        create(&app, "t1", "t2", vec!["file.txt".into()])
            .await
            .unwrap()
            .state,
        State::Checking
    );
}

#[tokio::test]
async fn shared_context_names_workspaces_and_keeps_structured_ids() {
    let (_dir, app) = fixture().await;
    for (id, label) in [("t1", "report-pages"), ("t2", "home-page")] {
        app.with_task(id, |task| {
            task.label = Some(label.into());
            Ok(())
        })
        .unwrap();
    }
    let mut record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    assert_eq!(
        git::run_git(&app.repo, &["show", "-s", "--format=%s", &record.commit])
            .await
            .unwrap(),
        "Part of report-pages: file.txt"
    );
    record.merged_by.insert("t2".into(), "abcdef0".into());
    record.landed_by.insert("t1".into(), "abcdef1".into());
    save(&app, &record).unwrap();
    let mut status = crate::workspace_status::WorkspaceStatus::new("working");
    context(&app, "t1", &mut status);
    let context = &status.context[0];
    assert!(context.detail.contains("Base: report-pages"));
    assert!(context.detail.contains("Merged by: home-page"));
    assert!(context.detail.contains("Landed by: report-pages"));
    assert_eq!(context.peer.as_deref(), Some("t2"));
    assert_eq!(context.shared_part.as_ref().unwrap().base_task, "t1");
}

#[tokio::test]
async fn shared_failure_and_cancel_states_reach_show_and_preserve_primary_status() {
    let (_dir, app) = fixture().await;
    std::fs::write(
        &app.config_file,
        r#"{"merge":{"check":"echo missing-part-dependency; exit 1"}}"#,
    )
    .unwrap();
    let record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    let status = crate::daemon::workspace_status::workspace_status(&app, &task);
    assert!(!status.context[0].conflict);
    assert!(status.context[0].resolve_pending);
    assert!(status.context[0].detail.contains("missing-part-dependency"));
    assert_eq!(
        status.context[0].shared_part.as_ref().unwrap().state,
        "needs_hand"
    );
    assert!(
        crate::client::task_text(&app.view(&task)).contains("Shared branch: treadle/shared/t1-t2")
    );
    assert!(crate::client::task_text(&app.view(&task)).contains("Shared part needs a hand"));
    let cancelled = cancel(
        axum::extract::State(app.clone()),
        axum::extract::Path("t1".into()),
        axum::Json(CancelRequest {
            branch: record.branch,
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(cancelled.workspace_status.key, status.key);
    assert!(!cancelled.workspace_status.context[0].resolve_pending);
    assert_eq!(
        cancelled.workspace_status.context[0]
            .shared_part
            .as_ref()
            .unwrap()
            .state,
        "cancelled"
    );
}

#[tokio::test]
async fn shared_refs_are_protected_from_settle_and_prune_cleanup() {
    let (_dir, app) = fixture().await;
    let record = create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    app.with_task("t2", |task| {
        task.branch = Some(record.branch.clone());
        task.settled = true;
        Ok(())
    })
    .unwrap();
    let cleanup = crate::daemon::tasks::cleanup_task(&app, "t2", false)
        .await
        .unwrap();
    assert!(!cleanup.remove_branch);
    assert!(cleanup.reason.contains("shared part branches"));
    assert!(git::branch_exists(&app.repo, &record.branch).await);
}

#[tokio::test]
async fn shared_part_with_only_dirty_overlap_requests_help_instead_of_certifying_empty_work() {
    let (_dir, app) = fixture().await;
    let record = create(&app, "t2", "t1", vec!["file.txt".into()])
        .await
        .unwrap();
    assert_eq!(record.state, State::NeedsHand);
    assert!(record.commit.is_empty());
    assert!(
        record
            .check
            .summary
            .contains("no committed overlap changes")
    );
    assert!(!git::branch_exists(&app.repo, &record.branch).await);
}

#[cfg(unix)]
#[tokio::test]
async fn shared_check_failure_asks_running_root_to_choose_the_fallback() {
    use crate::daemon::{collisions::notices, tell};
    use crate::model::Agent;
    let (_dir, app) = fixture().await;
    let (messages, _transport, term) = tell::message_fixture(Agent::Codex, "idle").await;
    app.root.lock().unwrap().agent = Some(Agent::Codex);
    app.terms
        .lock()
        .unwrap()
        .insert(crate::daemon::ROOT.into(), term.clone());
    std::fs::write(
        &app.config_file,
        r#"{"merge":{"check":"echo dependency-failed; exit 1"}}"#,
    )
    .unwrap();
    create(&app, "t1", "t2", vec!["file.txt".into()])
        .await
        .unwrap();
    cycle(&app).await.unwrap();
    assert_eq!(
        records(&app, "t1")[0].fallback_to.as_deref(),
        Some(crate::daemon::ROOT)
    );
    notices::deliver_next(&app, now_ms()).await.unwrap();
    let events = std::fs::read_to_string(messages.0.join("events")).unwrap();
    assert!(events.contains("Choose the fallback"));
    assert!(events.contains("dependency-failed"));
    assert!(events.contains("t1 and t2"));
    assert!(events.contains("file.txt"));
    term.kill_and_wait().await;
}
