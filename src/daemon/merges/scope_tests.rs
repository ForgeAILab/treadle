use super::*;
use crate::config::SettleCleanup;
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::merge::Checks;
use std::path::Path;

fn configure(app: &App, check: Option<Checks>) {
    let mut config = app.reload_config();
    config.merge.check = check;
    config.settle_cleanup = SettleCleanup::Keep;
    config.write_atomic(&app.config_file).unwrap();
    app.reload_config();
}

async fn commit(path: &Path, file: &str, text: &str) {
    if let Some(parent) = path.join(file).parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path.join(file), text).unwrap();
    git::run_git(path, &["add", file]).await.unwrap();
    git::run_git(path, &["commit", "--quiet", "-m", file])
        .await
        .unwrap();
}

async fn check(app: &Shared, request: CheckRequest) -> CheckResponse {
    check_task_response(State(app.clone()), UrlPath("t1".into()), Json(request))
        .await
        .unwrap()
        .0
}

async fn land(app: &Shared) -> Record {
    merge_task(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Request {
            settle: false,
            when_ready: false,
        }),
    )
    .await
    .unwrap()
    .0
}

const PRINT_ENV: &str = r#"out=".treadle/env-$TREADLE_CHECK_KIND"; printf 'base=%s\nci=%s\nfiles=%s\n' "$TREADLE_CHECK_BASE" "$CI" "$TREADLE_CHANGED_FILES" >> "$out"; cat "$TREADLE_CHANGED_FILES" >> "$out""#;

fn expected(base: &str, log: &str) -> String {
    let ci = std::env::var("CI").unwrap_or_else(|_| "true".into());
    format!(
        "base={base}\nci={ci}\nfiles={}\nfile.txt\nnew.txt\n",
        merge::changed_files_path(Path::new(log)).display()
    )
}

#[tokio::test]
async fn worker_and_merge_checks_see_their_base_changed_files_kind_and_ci() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, Some(Checks::Command(PRINT_ENV.into())));
    let path = app.task("t1").unwrap().worktree.unwrap();
    let branch_point = app.task("t1").unwrap().base_sha.unwrap();
    let worker = check(&app, CheckRequest::default()).await.report.unwrap();
    assert!(worker.passed(), "{worker:?}");
    assert_eq!(
        std::fs::read_to_string(path.join(".treadle/env-worker")).unwrap(),
        expected(&branch_point, &worker.log)
    );
    // A moved base makes landing check again, measured against the base it lands on.
    commit(&dir.0, "base.txt", "new base\n").await;
    let landing_base = git::run_git(&dir.0, &["rev-parse", "main"]).await.unwrap();
    let record = land(&app).await;
    assert_eq!(record.state, MergeState::Merged, "{:?}", record.messages);
    let landing = app.task("t1").unwrap().check.unwrap();
    assert_ne!(landing.log, worker.log);
    assert_eq!(
        std::fs::read_to_string(path.join(".treadle/env-merge")).unwrap(),
        expected(&landing_base, &landing.log)
    );
}

fn runs(path: &Path, name: &str) -> usize {
    std::fs::read_to_string(path.join(".treadle").join(name))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

#[tokio::test]
async fn focused_checks_run_the_fast_loop_and_never_skip_the_merge_check() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(
        &app,
        Some(Checks::Scoped(vec![
            merge::Entry {
                paths: vec!["*.txt".into()],
                run: "echo full >> .treadle/full".into(),
                focused: Some("echo focused >> .treadle/focused".into()),
            },
            // Without `focused`, a focused run uses `run`; that pass still proves nothing.
            merge::Entry {
                paths: vec!["new.txt".into()],
                run: "echo plain >> .treadle/plain".into(),
                focused: None,
            },
            merge::Entry {
                paths: vec!["app/**".into()],
                run: "echo app >> .treadle/app".into(),
                focused: Some("echo app-focused >> .treadle/app".into()),
            },
        ])),
    );
    let path = app.task("t1").unwrap().worktree.unwrap();
    let listed = check(
        &app,
        CheckRequest {
            list: true,
            focused: true,
            ..CheckRequest::default()
        },
    )
    .await;
    assert_eq!(
        listed.commands,
        [
            "echo focused >> .treadle/focused",
            "echo plain >> .treadle/plain"
        ]
    );
    let focused = check(
        &app,
        CheckRequest {
            focused: true,
            ..CheckRequest::default()
        },
    )
    .await
    .report
    .unwrap();
    assert!(focused.passed() && !focused.reusable, "{focused:?}");
    assert_eq!(
        (
            runs(&path, "focused"),
            runs(&path, "plain"),
            runs(&path, "full")
        ),
        (1, 1, 0)
    );
    assert!(app.store.lock().unwrap().checks.is_empty());
    assert!(app.task("t1").unwrap().check.is_none());
    let tree = merge::tree(&path).await.unwrap();
    assert!(merge::proof(&[focused], &tree, &["echo plain >> .treadle/plain".into()]).is_none());
    let record = land(&app).await;
    assert_eq!(record.state, MergeState::Merged, "{:?}", record.messages);
    assert!(
        record
            .messages
            .iter()
            .any(|line| line.starts_with("check:"))
    );
    assert_eq!(
        (
            runs(&path, "focused"),
            runs(&path, "plain"),
            runs(&path, "full")
        ),
        (1, 2, 1)
    );
    assert_eq!(runs(&path, "app"), 0);
}
