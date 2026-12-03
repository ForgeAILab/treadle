use super::*;
use crate::daemon::{
    tasks::{self, Settle},
    test_support, workspaces,
};
use axum::{
    Json,
    extract::{Path as UrlPath, State},
};

fn fixture() -> (Shared, crate::model::TaskRecord) {
    let app = test_support::app();
    app.git.store(false, std::sync::atomic::Ordering::Relaxed);
    for (path, text) in [
        ("changed", "before\n"),
        ("removed", "gone\n"),
        ("kept", "same\n"),
    ] {
        fs::write(app.repo.join(path), text).unwrap();
    }
    let mut task = test_support::task();
    let path = app.dot.join("worktrees/t1");
    create_copy(&app.repo, &path).unwrap();
    task.worktree = Some(path.clone());
    app.store.lock().unwrap().tasks.push(task.clone());
    fs::write(path.join("changed"), "after\n").unwrap();
    fs::write(path.join("added"), "new\n").unwrap();
    fs::remove_file(path.join("removed")).unwrap();
    (app, task)
}

#[tokio::test]
async fn folder_report_diff_and_drop_retain_added_changed_removed() {
    let (app, task) = fixture();
    let view = read(&app.repo, &task, true).unwrap();
    assert_eq!(view.files.len(), 3);
    assert!(
        view.patch.contains("+after")
            && view.patch.contains("-before")
            && view.patch.contains("-gone")
            && view.patch.contains("+new")
    );
    let report = workspaces::get_report(State(app.clone()), UrlPath("t1".into()))
        .await
        .unwrap()
        .0;
    assert_eq!(report.diff.files, 3);
    let response = crate::daemon::diffs::get_diff(
        State(app.clone()),
        UrlPath("t1".into()),
        Default::default(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let _ = tasks::settle(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Settle {
            settled: true,
            force: false,
        }),
    )
    .await
    .unwrap();
    assert!(!task.worktree.as_ref().unwrap().exists());
    assert_eq!(
        fs::read_to_string(app.repo.join("changed")).unwrap(),
        "before\n"
    );
    assert!(!app.repo.join("added").exists());
    assert!(app.repo.join("removed").exists());
    let saved = read(&app.repo, &app.task("t1").unwrap(), true).unwrap();
    assert!(saved.read_only && saved.patch.contains("+after"));
    assert_eq!(
        workspaces::get_report(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0
            .diff
            .files,
        3
    );
}

#[tokio::test]
async fn folder_settled_scoped_patch_and_final_contents_survive_drop() {
    let (app, task) = fixture();
    let _ = tasks::settle(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Settle {
            settled: true,
            force: false,
        }),
    )
    .await
    .unwrap();
    let mut task = app.task(&task.id).unwrap();
    task.owns = vec!["changed".into()];
    let scoped = read(&app.repo, &task, false).unwrap();
    assert_eq!(scoped.files.len(), 1);
    assert!(scoped.patch.contains("+after"));
    assert!(!scoped.patch.contains("+new") && !scoped.patch.contains("-gone"));
    let path = diff::retained_file(&app.repo, &task, "changed")
        .unwrap()
        .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "after\n");
    assert!(
        diff::retained_file(&app.repo, &task, "removed")
            .unwrap()
            .is_none()
    );
    assert!(diff::retained_file(&app.repo, &task, "../outside").is_err());
}

#[tokio::test]
async fn folder_copy_back_conflicts_keep_workspace_then_resolve_per_file() {
    let (app, task) = fixture();
    fs::write(app.repo.join("changed"), "main edit\n").unwrap();
    fs::write(app.repo.join("added"), "main new\n").unwrap();
    let request = || Settle {
        settled: true,
        force: false,
    };
    let error = settle::settle(
        app.clone(),
        "t1".into(),
        request(),
        Options {
            copy_back: true,
            ..Default::default()
        },
    )
    .await
    .err()
    .unwrap();
    let settle::Error::Conflicts(conflicts) = error else {
        panic!("expected per-file conflicts")
    };
    assert_eq!(
        conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["added", "changed"]
    );
    assert!(!app.task("t1").unwrap().settled);
    assert!(task.worktree.as_ref().unwrap().exists());
    assert!(
        app.repo.join("removed").exists(),
        "preflight must not partially apply on conflicts"
    );
    let options = Options {
        copy_back: true,
        resolutions: BTreeMap::from([
            ("added".into(), copy_back::Choice::KeepMain),
            ("changed".into(), copy_back::Choice::UseWorkspace),
        ]),
    };
    let _ = settle::settle(app.clone(), "t1".into(), request(), options)
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(app.repo.join("changed")).unwrap(),
        "after\n"
    );
    assert_eq!(
        fs::read_to_string(app.repo.join("added")).unwrap(),
        "main new\n"
    );
    assert!(!app.repo.join("removed").exists());
    assert!(!task.worktree.as_ref().unwrap().exists());
}

#[test]
fn folder_copy_back_applies_all_changes_and_rejects_symlink_parent() {
    let (app, task) = fixture();
    let workspace = task.worktree.unwrap();
    let options = Options {
        copy_back: true,
        ..Default::default()
    };
    assert!(
        copy_back::apply(&app.repo, &workspace, &options)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(app.repo.join("changed")).unwrap(),
        "after\n"
    );
    assert_eq!(fs::read_to_string(app.repo.join("added")).unwrap(), "new\n");
    assert!(!app.repo.join("removed").exists());
    assert!(
        copy_back::apply(&app.repo, &workspace, &options)
            .unwrap()
            .is_empty(),
        "retry is idempotent"
    );
    #[cfg(unix)]
    {
        let outside = test_support::TestDir::new();
        std::os::unix::fs::symlink(&outside.0, app.repo.join("linked")).unwrap();
        fs::create_dir(workspace.join("linked")).unwrap();
        fs::write(workspace.join("linked/file"), "unsafe").unwrap();
        let conflicts = copy_back::apply(&app.repo, &workspace, &options).unwrap();
        assert_eq!(conflicts[0].path, "linked/file");
        assert!(!outside.0.join("file").exists());
    }
}

#[tokio::test]
async fn folder_settled_file_endpoint_uses_workspace_contents_and_deletions() {
    use crate::daemon::workspace_files::{FileQuery, get_file};
    use axum::extract::Query;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let (app, _) = fixture();
    let _ = tasks::settle(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Settle {
            settled: true,
            force: false,
        }),
    )
    .await
    .unwrap();
    let file = get_file(
        State(app.clone()),
        UrlPath("t1".into()),
        Query(FileQuery {
            path: "changed".into(),
        }),
    )
    .await
    .unwrap()
    .0;
    assert!(!file.showing_main);
    assert_eq!(file.status, "present");
    assert_eq!(STANDARD.decode(file.contents.unwrap()).unwrap(), b"after\n");
    let file = get_file(
        State(app.clone()),
        UrlPath("t1".into()),
        Query(FileQuery {
            path: "removed".into(),
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(file.status, "deleted");
    assert!(file.main_exists);
}

#[tokio::test]
async fn folder_reviews_are_refused_without_creating_reviewers() {
    let (app, task) = fixture();
    assert!(!app.review_enabled(&task));
    assert_eq!(app.human_review(&task), crate::review::Human::Off);
    let error =
        crate::daemon::review::request_review(State(app.clone()), UrlPath("t1".into()), Ok(None))
            .await
            .err()
            .unwrap();
    assert_eq!(error.0, axum::http::StatusCode::BAD_REQUEST);
    assert!(error.1.contains("isn't a git repository"));
    assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
}
