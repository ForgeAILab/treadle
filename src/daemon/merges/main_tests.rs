use super::tests::{add_workspace, commit, queue};
use super::*;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::merge::Checks;

fn configure(app: &App, command: &str) {
    let mut config = app.reload_config();
    config.merge.check = Some(Checks::Command(command.into()));
    config.write_atomic(&app.config_file).unwrap();
}

/// An item that left the queue at "Main is failing checks".
fn stopped(app: &App, id: &str) -> Record {
    let task = app.task(id).unwrap();
    assert!(task.steps.is_empty(), "main must not create a repair step");
    let record = task.merge.unwrap();
    assert!(record.main_failure.is_some());
    assert!(!record.queued && record.held);
    assert_eq!(
        record.reason.as_deref(),
        Some(super::super::main_check::FAILING)
    );
    assert!(record.resolve_step.is_none() && record.position.is_none());
    assert!(
        !app.store
            .lock()
            .unwrap()
            .merge_queue
            .iter()
            .any(|item| item.task == id)
    );
    record
}

#[tokio::test]
async fn broken_main_stops_each_item_on_one_baseline_without_repair() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    add_workspace(&app, "t2").await;
    configure(&app, "test -e fixed.txt");
    queue(&app, &["t1", "t2"], false).await;
    drain(&app).await.unwrap();
    let first = stopped(&app, "t1");
    let second = stopped(&app, "t2");
    let failure = first.main_failure.as_ref().unwrap();
    assert_eq!(failure.log, second.main_failure.unwrap().log);
    assert_eq!(
        std::fs::read_to_string(&failure.log)
            .unwrap()
            .matches("$ test")
            .count(),
        2,
        "both items share one baseline run, retried once"
    );
    let told = super::notices(&app);
    assert_eq!(told.len(), 2, "{told:?}");
    for (id, text) in ["t1", "t2"].iter().zip(&told) {
        assert!(text.starts_with(&format!("{id}: merge stopped")), "{text}");
        assert!(text.contains("test -e fixed.txt") && text.contains(&failure.log));
    }
    let task = app.task("t1").unwrap();
    let worker = super::super::check(&app, &task, &app.reload_config().merge, &["true".into()])
        .await
        .unwrap();
    assert!(worker.passed());
    assert_ne!(worker.log, failure.log);
    assert_eq!(
        app.task("t1").unwrap().merge.unwrap().log.as_ref(),
        Some(&failure.log)
    );
    drain(&app).await.unwrap();
    assert_eq!(stopped(&app, "t1").attempt, first.attempt);
    assert_eq!(super::notices(&app).len(), 2);
}

#[tokio::test]
async fn automatic_merge_stops_on_broken_main_and_is_not_queued_again() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "false");
    let mut config = app.reload_config();
    config.merge.auto = merge::Auto::Land;
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
    app.with_task("t1", |task| {
        task.add_step("Work".into(), None);
        task.steps[0].status = StepStatus::Done;
        Ok(())
    })
    .unwrap();
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.main_failure.is_some() && record.held && record.auto_stopped);
    assert!(!record.queued);
    assert_eq!(app.task("t1").unwrap().steps.len(), 1);
    let attempt = record.attempt;
    drain(&app).await.unwrap();
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.main_failure.is_some() && !record.queued);
    assert_eq!(record.attempt, attempt);
    assert!(app.store.lock().unwrap().merge_queue.is_empty());
}

#[tokio::test]
async fn passing_main_still_assigns_fix_checks_for_a_task_failure() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "test ! -e new.txt");
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    assert_eq!(task.steps.last().unwrap().title, "Fix checks");
    assert!(task.merge.unwrap().main_failure.is_none());
}

#[tokio::test]
async fn preparation_stops_at_main_without_authorizing_an_unrequested_merge() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "test -e fixed.txt");
    app.with_task("t1", |task| {
        task.add_step("Resolve merge".into(), None);
        task.steps[0].status = StepStatus::Done;
        task.steps[0].kind = StepKind::Merge;
        task.last_step_kind = Some(StepKind::Merge);
        Ok(())
    })
    .unwrap();
    assert!(
        !super::super::prepare::before_review(&app, "t1")
            .await
            .unwrap()
    );
    let task = app.task("t1").unwrap();
    assert_eq!(task.steps.len(), 1);
    let record = task.merge.unwrap();
    assert!(record.main_failure.is_some() && record.held && !record.queued);
    assert!(app.store.lock().unwrap().merge_queue.is_empty());
    let checks = app.store.lock().unwrap().checks.len();
    commit(&app.repo, "fixed.txt", "fixed").await;
    drain(&app).await.unwrap();
    assert!(
        !super::super::prepare::before_review(&app, "t1")
            .await
            .unwrap()
    );
    let record = app.task("t1").unwrap().merge.unwrap();
    assert!(record.main_failure.is_some() && !record.queued);
    assert_eq!(
        app.store.lock().unwrap().checks.len(),
        checks,
        "no new checks"
    );
    assert!(app.store.lock().unwrap().merge_queue.is_empty());
}

fn setup(app: &App, command: &str, timeout: u64) {
    let mut config = app.reload_config();
    config.worktree_setup = Some(command.into());
    config.worktree_setup_timeout = timeout;
    config.write_atomic(&app.config_file).unwrap();
}

/// The need `id` raises: shown in Needs you with `note` as its text.
fn raised(app: &App, id: &str, key: &str, note: &str) -> String {
    let view = crate::daemon::views::task_view(app, id).unwrap();
    let status = &view.workspace_status;
    assert_eq!(status.key, key);
    assert!(status.needs_you());
    assert_eq!(
        status.needs,
        Some(crate::workspace_status::Need::Blocked {
            reason: note.into()
        })
    );
    assert!(status.detail.starts_with(note), "{}", status.detail);
    view.need_id.expect("the need has an identity")
}

#[tokio::test]
async fn a_prepared_main_passes_so_the_item_fixes_its_own_check() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    commit(&app.repo, ".gitignore", "target/\ndist/\n").await;
    setup(&app, "mkdir -p dist && touch dist/out.txt", 600);
    configure(&app, "test -e dist/out.txt && test ! -e new.txt");
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    assert_eq!(task.steps.last().unwrap().title, "Fix checks");
    let record = task.merge.unwrap();
    assert!(record.main_failure.is_none() && record.main_note.is_none());
}

#[tokio::test]
async fn a_main_build_failure_leaves_the_item_its_own_failing_tests() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let command = "if test -e new.txt; then echo 'test gateway::signals_stop ... FAILED'; \
                   else echo 'error: frontendDist path does not exist'; fi; exit 1";
    configure(&app, command);
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let task = app.task("t1").unwrap();
    let step = task.steps.last().unwrap();
    assert_eq!(step.title, "Fix checks");
    assert!(
        step.note
            .as_ref()
            .unwrap()
            .contains("gateway::signals_stop"),
        "{step:?}"
    );
    let record = task.merge.unwrap();
    assert!(record.main_failure.is_none());
    assert_ne!(
        record.reason.as_deref(),
        Some(super::super::main_check::FAILING)
    );
    let note = record.main_note.unwrap();
    assert!(note.starts_with("Main fails differently on "), "{note}");
    for part in [
        command,
        "error: frontendDist path does not exist",
        "gateway::signals_stop",
    ] {
        assert!(note.contains(part), "{note}");
    }
    raised(&app, "t1", "check_failed", &note);
}

#[tokio::test]
async fn main_failing_the_same_test_stops_the_item_and_each_failing_commit_raises_a_need() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let command = "echo 'test shared::check ... FAILED'; exit 1";
    configure(&app, command);
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let note = stopped(&app, "t1").main_note.unwrap();
    let sha = git::head_sha(&app.repo).await.unwrap();
    assert!(
        note.starts_with(&format!(
            "{} on {}: {command}",
            super::super::main_check::FAILING,
            &sha[..12]
        )),
        "{note}"
    );
    assert!(note.contains("shared::check"), "{note}");
    let first = raised(&app, "t1", "main_failing", &note);
    commit(&app.repo, "other.txt", "other").await;
    queue(&app, &["t1"], true).await;
    drain(&app).await.unwrap();
    let next = stopped(&app, "t1").main_note.unwrap();
    let sha = git::head_sha(&app.repo).await.unwrap();
    assert!(next.contains(&sha[..12]), "{next}");
    assert_ne!(raised(&app, "t1", "main_failing", &next), first);
}

#[tokio::test]
async fn a_failed_setup_never_stops_an_item_at_main_and_raises_a_need() {
    for (command, timeout, error) in [
        (
            "echo setup-broke; exit 3",
            600,
            "worktree_setup exited with exit status: 3: setup-broke",
        ),
        (
            "echo installing; echo 'ERR_PNPM_OUTDATED_LOCKFILE error: lockfile is stale'; exit 1",
            600,
            "exit status: 1: ERR_PNPM_OUTDATED_LOCKFILE error: lockfile is stale",
        ),
        ("sleep 30", 1, "worktree_setup timed out after 1 seconds"),
    ] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        setup(&app, command, timeout);
        configure(&app, "test ! -e new.txt");
        queue(&app, &["t1"], true).await;
        drain(&app).await.unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.steps.last().unwrap().title, "Fix checks", "{command}");
        let record = task.merge.unwrap();
        assert!(record.main_failure.is_none(), "{command}");
        let note = record.main_note.unwrap();
        assert!(
            note.starts_with("Main's checkout setup failed on "),
            "{note}"
        );
        assert!(
            note.contains(error) && note.contains("test ! -e new.txt"),
            "{note}"
        );
        raised(&app, "t1", "check_failed", &note);
        assert!(
            super::super::health::stopped(&app).is_none(),
            "a failed setup is not a queue error"
        );
    }
}
