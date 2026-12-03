use super::*;
use crate::daemon::test_support::{self, TestDir};
use crate::model::{AgentState, Session, StepStatus};

#[cfg(unix)]
async fn fixture(mode: &str) -> (TestDir, TestDir, Shared, Arc<Terminal>) {
    let directory = TestDir::new();
    let app = test_support::git_workspace(&directory).await;
    let (terminal_directory, _terminal_app, term) =
        crate::daemon::tell::message_fixture(Agent::Codex, mode).await;
    app.terms.lock().unwrap().insert("t1".into(), term.clone());
    app.with_task("t1", |task| {
        task.agent = Some(Agent::Codex);
        task.dispatched_at = Some(1);
        task.base_branch = Some("main".into());
        task.review_enabled = Some(false);
        task.run.session = Some(Session {
            agent: Agent::Codex,
            id: "saved-fixture".into(),
        });
        task.run.running = true;
        task.run.resume_on_launch = true;
        task.run.started_at = Some(now_ms());
        Ok(())
    })
    .unwrap();
    app.agent_states.lock().unwrap().insert(
        "t1".into(),
        crate::monitor::HookState::new(AgentState::Idle, now_ms()),
    );
    let peer = directory.0.join("peer");
    crate::git::run_git(
        &app.repo,
        &[
            "worktree",
            "add",
            "-b",
            "peer",
            peer.to_str().unwrap(),
            "main",
        ],
    )
    .await
    .unwrap();
    let mut task = test_support::task();
    task.id = "t2".into();
    task.title = "Peer task".into();
    task.worktree = Some(peer);
    task.branch = Some("peer".into());
    task.base_branch = Some("main".into());
    task.dispatched_at = Some(2);
    task.review_enabled = Some(false);
    task.add_step("Implement peer feature".into(), None);
    app.store.lock().unwrap().tasks.push(task);
    (directory, terminal_directory, app, term)
}

#[cfg(unix)]
async fn idle_ready(app: &Shared) {
    crate::test_wait::timeout(async {
        while !action(app, "t1", "t2").enabled {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{}", action(app, "t1", "t2").reason.unwrap_or_default()));
}

#[cfg(unix)]
async fn wait(app: &Shared) -> TaskView {
    set(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Request {
            after: Some("t2".into()),
            cancel: false,
        }),
    )
    .await
    .unwrap_or_else(|error| panic!("{}", error.1))
    .0
}

#[cfg(unix)]
fn messages(directory: &TestDir) -> Vec<serde_json::Value> {
    std::fs::read_to_string(directory.0.join("events"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["event"] == "text")
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_pauses_only_idle_agents_and_cancel_preserves_session_branch_and_dirty_files()
 {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    let before = app.task("t1").unwrap();
    let path = before.worktree.as_ref().unwrap();
    std::fs::write(path.join("dirty.rs"), "pending edit\n").unwrap();
    let head = crate::git::head_sha(path).await.unwrap();
    let index_path = crate::git::run_git(path, &["rev-parse", "--git-path", "index"])
        .await
        .unwrap();
    let index = std::fs::read(&index_path).unwrap();
    let view = wait(&app).await;
    assert!(term.paused());
    let saved = app.task("t1").unwrap();
    assert_eq!(saved.stage.as_ref().unwrap().kind, StageKind::Resume);
    assert_eq!(saved.stage.as_ref().unwrap().paused_agents, ["t1"]);
    assert!(saved.run.hibernated);
    assert!(!saved.run.resume_on_launch);
    assert_eq!(view.workspace_status.key, "workspace_wait");
    assert!(view.workspace_status.detail.contains("Waiting for peer"));
    assert!(action(&app, "t1", "t2").cancel);
    assert!(
        crate::daemon::lifecycle::wake_locked(&app, "t1")
            .await
            .is_err()
    );
    let cancelled = set(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Request {
            after: None,
            cancel: true,
        }),
    )
    .await
    .unwrap()
    .0;
    assert!(!term.paused());
    let saved = app.task("t1").unwrap();
    assert!(!saved.run.hibernated);
    assert!(saved.run.resume_on_launch);
    assert_eq!(saved.run.session.unwrap().id, "saved-fixture");
    assert!(!cancelled.stage.unwrap().queued);
    assert_eq!(crate::git::head_sha(path).await.unwrap(), head);
    assert_eq!(std::fs::read(&index_path).unwrap(), index);
    assert_eq!(
        std::fs::read_to_string(path.join("dirty.rs")).unwrap(),
        "pending edit\n"
    );
    assert_eq!(saved.branch, before.branch);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_busy_draft_and_unknown_session_refuse_without_mutation() {
    for mode in ["busy", "draft"] {
        let (_directory, terminal_directory, app, term) = fixture(mode).await;
        let result = set(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Request {
                after: Some("t2".into()),
                cancel: false,
            }),
        )
        .await;
        assert!(result.is_err());
        assert!(!term.paused());
        assert!(app.task("t1").unwrap().stage.is_none());
        assert!(messages(&terminal_directory).is_empty());
        term.kill_and_wait().await;
    }
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    app.with_task("t1", |task| {
        task.run.session = None;
        Ok(())
    })
    .unwrap();
    assert!(!action(&app, "t1", "t2").enabled);
    assert!(
        set(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Request {
                after: Some("t2".into()),
                cancel: false
            })
        )
        .await
        .is_err()
    );
    assert!(!term.paused());
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_resumes_after_completion_with_results_and_a_commit_without_a_new_session() {
    let (_directory, terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    wait(&app).await;
    assert!(!ready(&app, &app.task("t1").unwrap()));
    app.with_task("t2", |task| {
        for step in &mut task.steps {
            step.status = StepStatus::Done;
            step.summary = Some("Added peer feature".into());
        }
        Ok(())
    })
    .unwrap();
    assert!(ready(&app, &app.task("t1").unwrap()));
    let view = resume(&app, "t1", true, true).await.unwrap();
    assert!(!term.paused());
    assert!(!view.stage.as_ref().unwrap().queued);
    assert!(view.stage.as_ref().unwrap().paused_agents.is_empty());
    let text = messages(&terminal_directory);
    assert_eq!(text.len(), 1);
    assert!(
        text[0]["value"]
            .as_str()
            .unwrap()
            .contains("Added peer feature")
    );
    assert!(text[0]["value"].as_str().unwrap().contains("Commit:"));
    assert_eq!(
        app.task("t1").unwrap().run.session.unwrap().id,
        "saved-fixture"
    );
    assert!(resume(&app, "t1", true, true).await.is_err());
    assert_eq!(messages(&terminal_directory).len(), 1);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_rejects_cycles_and_the_same_worktree() {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    wait(&app).await;
    let original = app.task("t2").unwrap();
    assert!(
        set(
            State(app.clone()),
            UrlPath("t2".into()),
            Json(Request {
                after: Some("t1".into()),
                cancel: false
            })
        )
        .await
        .is_err()
    );
    assert!(app.task("t1").is_ok());
    assert!(ensure_not_waiting(&app.task("t1").unwrap()).is_err());
    resume(&app, "t1", false, false).await.unwrap();
    let same = app.task("t1").unwrap().worktree;
    app.with_task("t2", |task| {
        task.worktree = same;
        Ok(())
    })
    .unwrap();
    assert!(!action(&app, "t1", "t2").enabled);
    app.with_task("t2", |task| {
        task.worktree = original.worktree;
        Ok(())
    })
    .unwrap();
    term.kill_and_wait().await;
}

#[test]
fn workspace_wait_resume_intent_survives_restart_serialization() {
    let stage = WorkspaceStage {
        kind: StageKind::Resume,
        after: "t2".into(),
        queued: true,
        paused_agents: vec!["t1".into()],
        handoff_agents: vec!["t1".into()],
        resume_on_launch: BTreeMap::from([("t1".into(), true)]),
        ..Default::default()
    };
    let copied: WorkspaceStage =
        serde_json::from_slice(&serde_json::to_vec(&stage).unwrap()).unwrap();
    assert_eq!(copied.kind, StageKind::Resume);
    assert_eq!(copied.paused_agents, ["t1"]);
    assert_eq!(copied.handoff_agents, ["t1"]);
    assert_eq!(copied.resume_on_launch["t1"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_partial_pause_failure_resumes_every_previously_paused_process() {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    let (_dead_directory, _dead_app, dead) =
        crate::daemon::tell::message_fixture(Agent::Codex, "idle").await;
    dead.kill_and_wait().await;
    let original = app.task("t1").unwrap();
    let mut other = original.clone();
    other.id = "t3".into();
    assert!(pause_all(&[(original.clone(), term.clone()), (other, dead)]).is_err());
    assert!(!term.paused());
    assert!(app.task("t1").unwrap().stage.is_none());
    assert!(!app.run("t1").unwrap().hibernated);
    term.kill_and_wait().await;
}

#[test]
fn workspace_wait_handoff_is_bounded_and_keeps_complete_repo_relative_paths() {
    let result = crate::model::StageResult {
        id: "t2".into(),
        title: "Peer feature".repeat(1000),
        agent: "codex".into(),
        summaries: vec!["Long summary".repeat(5000); 20],
        files: vec!["src/daemon/views.rs".into(), "app/views.rs".into()],
        review: None,
        commit: Some("abcdef0".into()),
    };
    let text = handoff_text("t2", &[result]);
    assert!(text.len() < 8_000);
    assert!(text.contains("src/daemon/views.rs"));
    assert!(text.contains("app/views.rs"));
    assert!(text.contains("Commit: abcdef0"));
    assert!(text.contains("treadle show t2"));
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_already_sleeping_agents_stay_asleep_and_missing_predecessors_block() {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    term.pause().unwrap();
    app.with_task("t1", |task| {
        task.run.paused = true;
        task.run.hibernated = true;
        Ok(())
    })
    .unwrap();
    wait(&app).await;
    assert!(
        app.task("t1")
            .unwrap()
            .stage
            .unwrap()
            .paused_agents
            .is_empty()
    );
    app.store
        .lock()
        .unwrap()
        .tasks
        .retain(|task| task.id != "t2");
    assert!(!ready(&app, &app.task("t1").unwrap()));
    assert!(reason(&app, "t2").unwrap().contains("removed"));
    resume(&app, "t1", false, false).await.unwrap();
    assert!(term.paused());
    assert!(app.task("t1").unwrap().run.hibernated);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_includes_coding_guests_and_works_with_radar_off() {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    let (_guest_directory, _guest_app, guest_term) =
        crate::daemon::tell::message_fixture(Agent::Codex, "idle").await;
    let mut guest = app.task("t1").unwrap();
    guest.id = "t3".into();
    guest.workspace = Some("t1".into());
    app.store.lock().unwrap().tasks.push(guest);
    app.terms
        .lock()
        .unwrap()
        .insert("t3".into(), guest_term.clone());
    app.agent_states.lock().unwrap().insert(
        "t3".into(),
        crate::monitor::HookState::new(AgentState::Idle, now_ms()),
    );
    app.config.lock().unwrap().collisions.mode = crate::collisions::Mode::Off;
    idle_ready(&app).await;
    wait(&app).await;
    assert!(term.paused());
    assert!(guest_term.paused());
    assert_eq!(
        app.task("t1").unwrap().stage.unwrap().paused_agents,
        ["t1", "t3"]
    );
    resume(&app, "t1", false, false).await.unwrap();
    assert!(!term.paused());
    assert!(!guest_term.paused());
    term.kill_and_wait().await;
    guest_term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_merged_predecessor_uses_saved_files_after_worktree_cleanup() {
    let (_directory, terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    wait(&app).await;
    let commit = crate::git::head_sha(app.task("t2").unwrap().worktree.as_ref().unwrap())
        .await
        .unwrap();
    app.with_task("t2", |task| {
        let mut merge = crate::merge::Record::default();
        merge.state = crate::merge::State::Merged;
        merge.commit = Some(commit.clone());
        merge.changed_files = vec!["src/peer.rs".into()];
        task.merge = Some(merge);
        task.settled = true;
        task.worktree = None;
        Ok(())
    })
    .unwrap();
    assert!(ready(&app, &app.task("t1").unwrap()));
    resume(&app, "t1", true, true).await.unwrap();
    let results = app.task("t1").unwrap().stage.unwrap().results;
    assert_eq!(results[0].commit.as_deref(), Some(commit.as_str()));
    assert_eq!(results[0].files, ["src/peer.rs"]);
    assert!(
        messages(&terminal_directory)[0]["value"]
            .as_str()
            .unwrap()
            .contains("src/peer.rs")
    );
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_does_not_revive_an_agent_stopped_after_the_wait_was_created() {
    let (_directory, terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    wait(&app).await;
    term.kill_and_wait().await;
    app.with_task("t1", |task| {
        task.run.stopped = true;
        task.run.hibernated = false;
        task.run.paused = false;
        task.run.resume_on_launch = false;
        Ok(())
    })
    .unwrap();
    app.with_task("t2", |task| {
        for step in &mut task.steps {
            step.status = StepStatus::Done;
        }
        Ok(())
    })
    .unwrap();
    resume(&app, "t1", true, true).await.unwrap();
    assert!(app.run("t1").unwrap().stopped);
    assert!(!app.run("t1").unwrap().resume_on_launch);
    assert!(messages(&terminal_directory).is_empty());
    assert!(
        app.task("t1")
            .unwrap()
            .stage
            .unwrap()
            .paused_agents
            .is_empty()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_start_overrides_an_unfinished_peer() {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    wait(&app).await;
    let session = app.task("t1").unwrap().run.session.unwrap().id;
    let Json(resumed) = super::super::start(State(app.clone()), UrlPath("t1".into()))
        .await
        .unwrap();
    assert!(!term.paused());
    assert!(!waiting(&app.task("t1").unwrap()));
    assert_eq!(resumed.session.unwrap().id, session);
    term.kill_and_wait().await;
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_wait_does_not_release_while_a_completed_peer_is_also_waiting() {
    let (_directory, _terminal_directory, app, term) = fixture("idle").await;
    idle_ready(&app).await;
    wait(&app).await;
    app.with_task("t2", |peer| {
        for step in &mut peer.steps {
            step.status = StepStatus::Done;
        }
        peer.stage = Some(WorkspaceStage {
            after: "t3".into(), queued: true, ..Default::default()
        });
        Ok(())
    }).unwrap();
    assert_eq!(app.phase(&app.task("t2").unwrap()), "workspace_wait");
    assert!(!ready(&app, &app.task("t1").unwrap()));
    assert!(term.paused());
    resume(&app, "t1", false, false).await.unwrap();
    term.kill_and_wait().await;
}
