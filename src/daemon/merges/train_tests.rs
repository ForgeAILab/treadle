use super::tests::{add_workspace, commit, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::merge::Checks;

fn configure(app: &App, command: &str, limit: usize) {
    let mut config = app.reload_config();
    config.merge.check = Some(Checks::Command(command.into()));
    config.checks.max_parallel = limit;
    config.write_atomic(&app.config_file).unwrap();
}

async fn wait_for(mut ready: impl FnMut() -> bool) {
    crate::test_wait::timeout(async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn train_failure_discards_even_a_finished_downstream_proof() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!(
            "if [ ! -f new.txt ] && [ ! -f t2.txt ]; then true; elif [ -f t2.txt ]; then if [ -f new.txt ]; then echo speculative >> '{0}/events'; touch '{0}/speculative'; else echo independent >> '{0}/events'; fi; else while [ ! -e '{0}/speculative' ]; do sleep 0.01; done; false; fi",
            app.dot.display()
        ),
        2,
    );
    queue(&app, &["t1", "t2"], true).await;
    update(&app, "t1", |record| record.automatic = true).unwrap();
    crate::test_wait::timeout(drain(&app))
        .await
        .unwrap()
        .unwrap();
    let events = std::fs::read_to_string(app.dot.join("events")).unwrap();
    assert_eq!(events, "speculative\nindependent\n");
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.held);
    assert_eq!(record.state, MergeState::CheckFailed);
    assert!(record.position.is_none());
    assert_eq!(
        app.task("t2").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert!(!app.repo.join("new.txt").exists());
    assert!(app.repo.join("t2.txt").exists());
    assert_eq!(app.store.lock().unwrap().checks.len(), 2);
}

#[tokio::test]
async fn train_conflict_waits_for_its_own_normal_resolve_round() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    let path = app.task("t2").unwrap().worktree.unwrap();
    commit(&path, "file.txt", "conflicts with item one\n").await;
    let original = git::head_sha(&path).await.unwrap();
    configure(
        &app,
        &format!("echo checked >> '{}/events'", app.dot.display()),
        2,
    );
    queue(&app, &["t1", "t2"], true).await;
    crate::test_wait::timeout(drain(&app))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(app.dot.join("events")).unwrap(),
        "checked\n"
    );
    let first = app.task("t1").unwrap().merge.unwrap().commit.unwrap();
    let task = app.task("t2").unwrap();
    let record = task.merge.unwrap();
    assert_eq!(record.state, MergeState::Conflicts);
    assert_eq!(record.resolve_bases, vec![first]);
    assert_eq!(
        task.steps
            .iter()
            .filter(|step| step.kind == StepKind::Merge)
            .count(),
        1
    );
    assert!(record.resolve_step.is_some());
    assert_eq!(git::head_sha(&path).await.unwrap(), original);
    assert!(!app.dot.join("merges/train-1").exists());
    assert!(
        git::run_git(&path, &["rev-parse", "--verify", "MERGE_HEAD"])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn train_preserves_normal_main_and_task_merge_history() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    add_workspace(&app, "t3").await;
    configure(&app, "true", 3);
    let base = git::head_sha(&app.repo).await.unwrap();
    let second = app.task("t2").unwrap().worktree.unwrap();
    let original = git::head_sha(&second).await.unwrap();
    queue(&app, &["t1", "t2", "t3"], true).await;
    crate::test_wait::timeout(drain(&app))
        .await
        .unwrap()
        .unwrap();
    let subjects = git::run_git(
        &app.repo,
        &[
            "log",
            "--first-parent",
            "--format=%s",
            &format!("{base}..main"),
        ],
    )
    .await
    .unwrap();
    assert_eq!(
        subjects,
        "Merge t3: Workspace\nMerge t2: Workspace\nMerge t1: Workspace"
    );
    let reachable = git::run_git(&app.repo, &["log", "--format=%s", "main"])
        .await
        .unwrap();
    assert!(!reachable.contains("speculative"), "{reachable}");
    let first_landed = app.task("t1").unwrap().merge.unwrap().commit.unwrap();
    assert_eq!(
        git::run_git(&second, &["show", "-s", "--format=%P", "HEAD"])
            .await
            .unwrap(),
        format!("{original} {first_landed}")
    );
    assert_eq!(
        git::run_git(&second, &["show", "-s", "--format=%s", "HEAD"])
            .await
            .unwrap(),
        "Merge main into treadle/t2 (treadle)"
    );
    assert_eq!(app.store.lock().unwrap().checks.len(), 3);
}

#[tokio::test]
async fn train_refills_and_publishes_the_same_status_and_check_tab() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    add_workspace(&app, "t3").await;
    configure(
        &app,
        &format!(
            "if [ -f t2.txt ]; then touch '{0}/second'; while [ ! -e '{0}/release' ]; do sleep 0.01; done; else while [ ! -e '{0}/first-release' ]; do sleep 0.01; done; fi; if [ -f t3.txt ]; then touch '{0}/third'; fi",
            app.dot.display()
        ),
        2,
    );
    queue(&app, &["t1", "t2", "t3"], true).await;
    let worker_app = app.clone();
    let running = tokio::spawn(async move { drain(&worker_app).await });
    wait_for(|| app.dot.join("second").exists()).await;
    let task = app.task("t2").unwrap();
    let expected = super::super::super::workspace_status::workspace_status(&app, &task);
    assert!(
        expected.name.starts_with("Checking with #1 ahead ·"),
        "{}",
        expected.name
    );
    let response = status(State(app.clone())).await.unwrap().0;
    assert_eq!(
        response
            .queue
            .iter()
            .find(|item| item.task == "t2")
            .unwrap()
            .workspace_status
            .name,
        expected.name
    );
    {
        let shells = app.shells.lock().unwrap();
        let shell = &shells
            .live
            .values()
            .find(|session| session.shell.task == "t2")
            .unwrap()
            .shell;
        assert_eq!(shell.title, "Check");
        assert_eq!(shell.cwd, app.dot.join("merges/train-1"));
        assert!(shell.running);
        assert!(shell.check.as_ref().unwrap().passed.is_none());
    }
    // Third must start while the second is still checking, after the first lands.
    std::fs::write(app.dot.join("first-release"), "").unwrap();
    wait_for(|| {
        app.shells
            .lock()
            .unwrap()
            .live
            .values()
            .any(|session| session.shell.task == "t3" && session.shell.running)
    })
    .await;
    assert_eq!(
        app.task("t1").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert_ne!(
        app.task("t2").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    std::fs::write(app.dot.join("release"), "").unwrap();
    crate::test_wait::timeout(running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(app.dot.join("third").exists());
    assert_eq!(app.store.lock().unwrap().checks.len(), 3);
}

#[tokio::test]
async fn train_rechecks_when_the_base_tree_changes_during_checks() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!(
            "echo $PWD >> '{0}/events'; if [ -f t2.txt ]; then touch '{0}/second'; else touch '{0}/first'; fi; while [ ! -e '{0}/release' ]; do sleep 0.01; done",
            app.dot.display()
        ),
        2,
    );
    queue(&app, &["t1", "t2"], true).await;
    let worker_app = app.clone();
    let running = tokio::spawn(async move { drain(&worker_app).await });
    wait_for(|| app.dot.join("first").exists() && app.dot.join("second").exists()).await;
    commit(&app.repo, "external.txt", "main moved\n").await;
    std::fs::write(app.dot.join("release"), "").unwrap();
    crate::test_wait::timeout(running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let events = std::fs::read_to_string(app.dot.join("events")).unwrap();
    assert_eq!(events.lines().count(), 4, "{events}");
    assert!(app.repo.join("external.txt").exists());
    assert_eq!(
        app.task("t2").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert_eq!(app.store.lock().unwrap().checks.len(), 3);
}

#[tokio::test]
async fn unregistered_train_directory_is_cleared_and_the_queue_lands() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!("echo $PWD >> '{}/events'", app.dot.display()),
        2,
    );
    // Left behind by a crash: on disk, but git no longer lists it.
    let stale = app.dot.join("merges/train-1");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("leftover.txt"), "old train\n").unwrap();
    queue(&app, &["t1", "t2"], true).await;
    crate::test_wait::timeout(drain(&app))
        .await
        .unwrap()
        .unwrap();
    for id in ["t1", "t2"] {
        assert_eq!(
            app.task(id).unwrap().merge.unwrap().state,
            MergeState::Merged,
            "{id}"
        );
    }
    let events = std::fs::read_to_string(app.dot.join("events")).unwrap();
    assert!(events.contains("merges/train-1"), "{events}");
    assert!(!stale.exists());
    assert_eq!(super::super::train::logged(&stale), 1);
    assert!(app.store.lock().unwrap().merge_queue.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn train_directory_that_cannot_be_cleared_is_logged_once_and_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    add_workspace(&app, "t3").await;
    configure(
        &app,
        &format!("echo $PWD >> '{}/events'", app.dot.display()),
        2,
    );
    // Unregistered and undeletable: its file cannot be unlinked.
    let stuck = app.dot.join("merges/train-1");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("leftover.txt"), "old train\n").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o500)).unwrap();
    queue(&app, &["t1", "t2", "t3"], true).await;
    let drained = crate::test_wait::timeout(drain(&app)).await;
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
    drained.unwrap().unwrap();
    for id in ["t1", "t2", "t3"] {
        assert_eq!(
            app.task(id).unwrap().merge.unwrap().state,
            MergeState::Merged,
            "{id}"
        );
    }
    // Both t2's and t3's turns tried the slot; one line was written.
    assert_eq!(super::super::train::logged(&stuck), 1);
    let events = std::fs::read_to_string(app.dot.join("events")).unwrap();
    assert!(!events.contains("merges/train-"), "{events}");
    assert!(stuck.join("leftover.txt").exists());
}

#[tokio::test]
async fn train_respects_a_single_check_slot() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!("echo $PWD >> '{}/events'", app.dot.display()),
        1,
    );
    queue(&app, &["t1", "t2"], true).await;
    crate::test_wait::timeout(drain(&app))
        .await
        .unwrap()
        .unwrap();
    let events = std::fs::read_to_string(app.dot.join("events")).unwrap();
    assert_eq!(events.lines().count(), 2);
    assert!(!events.contains("merges/train-"));
}

#[tokio::test]
async fn train_middle_failure_rechecks_the_entire_remaining_prefix() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    add_workspace(&app, "t3").await;
    configure(
        &app,
        &format!(
            "if [ -f t3.txt ]; then if [ -f t2.txt ]; then echo speculative >> '{0}/events'; touch '{0}/third'; else echo independent >> '{0}/events'; fi; elif [ -f t2.txt ]; then while [ ! -e '{0}/third' ]; do sleep 0.01; done; false; else while [ ! -e '{0}/third' ]; do sleep 0.01; done; fi",
            app.dot.display()
        ),
        3,
    );
    queue(&app, &["t1", "t2", "t3"], true).await;
    update(&app, "t2", |record| record.automatic = true).unwrap();
    crate::test_wait::timeout(drain(&app))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(app.dot.join("events")).unwrap(),
        "speculative\nindependent\n"
    );
    assert!(app.task("t2").unwrap().merge.unwrap().held);
    assert_eq!(
        app.task("t3").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert!(app.repo.join("new.txt").exists());
    assert!(!app.repo.join("t2.txt").exists());
    assert!(app.repo.join("t3.txt").exists());
}

#[tokio::test]
async fn train_cancellation_discards_a_running_follower_and_releases_slots() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!(
            "if [ -f t2.txt ] && [ -f new.txt ]; then touch '{0}/second'; while :; do sleep 0.01; done; elif [ ! -f t2.txt ]; then touch '{0}/first'; while [ ! -e '{0}/release' ]; do sleep 0.01; done; else echo independent > '{0}/result'; fi",
            app.dot.display()
        ),
        2,
    );
    queue(&app, &["t1", "t2"], true).await;
    let worker_app = app.clone();
    let running = tokio::spawn(async move { drain(&worker_app).await });
    wait_for(|| app.dot.join("first").exists() && app.dot.join("second").exists()).await;
    let _ = cancel(State(app.clone()), UrlPath("t1".into()))
        .await
        .unwrap();
    std::fs::write(app.dot.join("release"), "").unwrap();
    crate::test_wait::timeout(running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(app.task("t1").unwrap().merge.unwrap().stage, "cancelled");
    assert_eq!(
        app.task("t2").unwrap().merge.unwrap().state,
        MergeState::Merged
    );
    assert_eq!(
        std::fs::read_to_string(app.dot.join("result")).unwrap(),
        "independent\n"
    );
    let pool = slot_pool(&app).status().unwrap();
    assert_eq!((pool.running, pool.waiting), (0, 0));
    assert!(!app.dot.join("merges/train-1").exists());
}

#[tokio::test]
async fn discarded_train_drains_before_handoff_without_publishing_its_proof() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(
        &app,
        &format!("touch '{}/active'; exec sleep 30", app.dot.display()),
        2,
    );
    queue(&app, &["t1", "t2"], true).await;
    let mut train = train::Train::default();
    let queued = app.store.lock().unwrap().merge_queue.clone();
    train.start(&app, &queued).await.unwrap();
    wait_for(|| app.dot.join("active").exists()).await;
    let update = slot_pool(&app).close_admission().unwrap().unwrap();
    assert!(update.try_ready().unwrap().is_none());
    train.discard(&app).await.unwrap();
    wait_for(|| update.try_ready().unwrap().is_some()).await;
    assert_eq!(slot_pool(&app).status().unwrap().running, 0);
    assert!(app.store.lock().unwrap().checks.is_empty());
    assert!(app.task("t2").unwrap().check.is_none());
    let shell = app
        .shell_views("t2")
        .into_iter()
        .find(|shell| shell.check.is_some())
        .unwrap();
    assert!(app.shell_term(&shell.id).unwrap().exit_code().is_some());
    let log = app.task("t2").unwrap().merge.unwrap().log.unwrap();
    assert!(
        std::fs::read_to_string(log)
            .unwrap()
            .contains("Speculative check discarded")
    );
}
