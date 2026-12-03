use super::*;
use crate::daemon::{
    tasks::{Settle, settle},
    test_support::{TestDir, app, git_workspace, task},
};
use axum::{
    Json,
    extract::{Path as UrlPath, State},
};

fn file_tree(
    directory: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn visit(
        root: &std::path::Path,
        path: &std::path::Path,
        files: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
    ) {
        for item in std::fs::read_dir(path).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                visit(root, &path, files);
            } else {
                files.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut files = std::collections::BTreeMap::new();
    visit(directory, directory, &mut files);
    files
}

#[test]
fn archive_maintenance_is_throttled_to_one_background_run_per_hour() {
    let now = std::time::Instant::now();
    let mut maintenance = Maintenance::default();
    assert!(maintenance.start(now));
    assert!(
        !maintenance.start(now + std::time::Duration::from_secs(3600)),
        "a running job never overlaps"
    );
    maintenance.running = false;
    assert!(!maintenance.start(now + std::time::Duration::from_secs(3599)));
    assert!(maintenance.start(now + std::time::Duration::from_secs(3600)));
}

#[tokio::test]
async fn queued_archive_maintenance_does_not_keep_the_project_alive() {
    let app = app();
    let before = std::sync::Arc::strong_count(&app);
    schedule(&app);
    assert_eq!(std::sync::Arc::strong_count(&app), before);
}

#[tokio::test]
async fn a_report_still_opens_after_all_its_blobs_are_removed() {
    let app = app();
    settled_fixture(&app);
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    store::prune(&app.dot, 1).unwrap();
    assert!(blob(&app.dot, "t1", "report", "@report").unwrap().is_none());
    let report = crate::daemon::workspaces::get_report(State(app.clone()), UrlPath("t1".into()))
        .await
        .unwrap()
        .0;
    assert_eq!(report.id, "t1");
    assert!(report.archive_files_removed);
    assert_eq!(summaries(&app).unwrap().len(), 1);
    assert!(record(&app.dot, "t1").unwrap().is_some());
}

#[tokio::test]
async fn bulk_dry_run_changes_no_files_and_apply_backs_up_and_is_idempotent() {
    use std::os::unix::fs::PermissionsExt;
    let app = app();
    settled_fixture(&app);
    let mut active = task();
    active.id = "t2".into();
    app.store.lock().unwrap().tasks.push(active);
    std::fs::create_dir_all(app.dot.join("reviews/t2")).unwrap();
    std::fs::write(app.dot.join("reviews/t2/live.txt"), b"keep live file").unwrap();
    // Match an open project: its board has initialized the check-slot pool.
    let _ = app.state_view();
    crate::daemon::tasks::save_store(&app, &app.store.lock().unwrap()).unwrap();
    let original = file_tree(&app.dot);
    let preview = command::run(State(app.clone()), Json(command::Request::default()))
        .await
        .unwrap()
        .0;
    assert_eq!(preview.count, 1);
    assert!(preview.backup.is_none());
    assert!(
        file_tree(&app.dot) == original,
        "dry run leaves the entire project unchanged"
    );
    assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
    let applied = command::run(State(app.clone()), Json(command::Request { apply: true }))
        .await
        .unwrap()
        .0;
    assert_eq!(applied.count, 1);
    assert_eq!(applied.state_after, preview.state_after);
    assert_eq!(applied.archive_after, preview.archive_after);
    assert_eq!(applied.after, preview.after);
    let backup = applied.backup.unwrap();
    assert_eq!(
        std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::read(backup.join("state.json")).unwrap(),
        original[std::path::Path::new("state.json")]
    );
    let image = "reviews/t1/round-1/test.png";
    assert_eq!(
        std::fs::read(backup.join(image)).unwrap(),
        original[std::path::Path::new(image)]
    );
    assert_eq!(
        std::fs::metadata(backup.join(image))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(!app.dot.join(image).exists());
    assert!(!backup.join("reviews/t2").exists());
    assert_eq!(
        std::fs::read(app.dot.join("reviews/t2/live.txt")).unwrap(),
        b"keep live file"
    );
    assert_eq!(app.store.lock().unwrap().tasks[0].id, "t2");
    let once = file_tree(&app.dot);
    let again = command::run(State(app.clone()), Json(command::Request { apply: true }))
        .await
        .unwrap()
        .0;
    assert_eq!(again.count, 0);
    assert!(again.backup.is_none());
    assert_eq!(again.before, again.after);
    assert_eq!(file_tree(&app.dot), once, "second apply is a no-op");
}

#[tokio::test]
async fn bulk_archive_refuses_running_merges_before_preview_or_backup() {
    use std::sync::atomic::Ordering;
    let app = app();
    settled_fixture(&app);
    let original = file_tree(&app.dot);
    app.merge_running.store(true, Ordering::SeqCst);
    for apply in [false, true] {
        let error = command::run(State(app.clone()), Json(command::Request { apply }))
            .await
            .unwrap_err();
        assert_eq!(error.0, axum::http::StatusCode::CONFLICT);
        assert!(error.1.contains("merge is running"));
    }
    app.merge_running.store(false, Ordering::SeqCst);
    let _merge = app.merge_gate.lock().await;
    assert!(
        command::run(State(app.clone()), Json(command::Request::default()))
            .await
            .is_err()
    );
    assert_eq!(file_tree(&app.dot), original);
}

#[tokio::test]
async fn failed_bulk_verification_keeps_live_data_and_the_backup() {
    let app = app();
    settled_fixture(&app);
    crate::daemon::tasks::save_store(&app, &app.store.lock().unwrap()).unwrap();
    let before = std::fs::read(&app.state_file).unwrap();
    store::write(&app.dot, &[]).unwrap();
    let db = rusqlite::Connection::open(app.dot.join("archive.db")).unwrap();
    db.execute_batch("CREATE TRIGGER corrupt_record AFTER INSERT ON settled BEGIN UPDATE settled SET record=x'00' WHERE id=new.id; END;").unwrap();
    let error = command::run(State(app.clone()), Json(command::Request { apply: true }))
        .await
        .unwrap_err();
    assert!(error.1.contains("backup retained"));
    assert_eq!(std::fs::read(&app.state_file).unwrap(), before);
    assert!(app.dot.join("reviews/t1/round-1/test.png").is_file());
    assert!(app.store.lock().unwrap().tasks[0].settled);
    assert!(record(&app.dot, "t1").unwrap().is_none());
    let backups: Vec<_> = std::fs::read_dir(&app.dot)
        .unwrap()
        .map(|item| item.unwrap().path())
        .filter(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("archive-backup-")
        })
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        std::fs::read(backups[0].join("state.json")).unwrap(),
        before
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "manual CLI dry run against a disposable /private/tmp project copy"]
async fn copied_project_cli_dry_run() {
    use axum::{Router, routing::post};
    let copy = std::path::PathBuf::from(
        std::env::var_os("TREADLE_ARCHIVE_COPY").expect("TREADLE_ARCHIVE_COPY"),
    );
    let binary = std::path::PathBuf::from(
        std::env::var_os("TREADLE_ARCHIVE_BINARY").expect("TREADLE_ARCHIVE_BINARY"),
    );
    let copy = copy.canonicalize().unwrap();
    assert!(copy.starts_with("/private/tmp"));
    let mut app = app();
    let inner = std::sync::Arc::get_mut(&mut app).unwrap();
    inner.repo = copy.clone();
    inner.dot = copy.join(".treadle");
    inner.common = copy.join(".git");
    inner.state_file = inner.dot.join("state.json");
    inner.store = std::sync::Mutex::new(
        serde_json::from_slice::<Store>(&std::fs::read(&inner.state_file).unwrap()).unwrap(),
    );
    let _ = crate::check_slots::Pool::project(&inner.dot)
        .status()
        .unwrap();
    let before = file_tree(&inner.dot);
    let socket = copy.join("archive-test.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let router = Router::new()
        .route("/api/archive", post(command::run))
        .with_state(app.clone())
        .layer(axum::middleware::map_response(crate::daemon::build_header));
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let result = tokio::process::Command::new(binary)
        .current_dir(&copy)
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_SOCKET")
        .args(["--socket", socket.to_str().unwrap(), "archive"])
        .output()
        .await
        .unwrap();
    server.abort();
    let _ = std::fs::remove_file(socket);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    println!("{}", String::from_utf8_lossy(&result.stdout));
    assert!(
        file_tree(&app.dot) == before,
        "CLI dry run changed the copied .treadle"
    );
    assert!(
        !app.dot.join("archive.db").exists(),
        "dry run must not create the project archive"
    );
}

fn settled_fixture(app: &App) -> TaskRecord {
    let mut task = task();
    task.settled = true;
    task.settled_at = Some(123);
    task.prompt = "retained prompt\n".repeat(1000);
    app.store.lock().unwrap().tasks.push(task.clone());
    let directory = app.dot.join("reviews/t1/round-1");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("test.png"), b"test-image\0\xff").unwrap();
    task
}

#[tokio::test]
async fn archive_verifies_compressed_records_and_files_and_restore_is_durable() {
    use std::os::unix::fs::PermissionsExt;
    let app = app();
    let before = settled_fixture(&app);
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    assert!(app.store.lock().unwrap().tasks.is_empty());
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert!(saved.tasks.is_empty());
    assert!(!app.dot.join("reviews/t1/round-1/test.png").exists());
    assert_eq!(
        serde_json::to_value(record(&app.dot, "t1").unwrap().unwrap()).unwrap(),
        serde_json::to_value(&before).unwrap()
    );
    assert_eq!(
        blob(&app.dot, "t1", "review", "reviews/t1/round-1/test.png")
            .unwrap()
            .unwrap(),
        b"test-image\0\xff"
    );
    assert_eq!(
        std::fs::metadata(app.dot.join("archive.db"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let db = rusqlite::Connection::open(app.dot.join("archive.db")).unwrap();
    assert_eq!(
        db.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    let size: usize = db
        .query_row("SELECT length(record) FROM settled", [], |row| row.get(0))
        .unwrap();
    assert!(size < serde_json::to_vec(&before).unwrap().len() / 2);
    restore(&app, "t1").unwrap();
    assert_eq!(
        std::fs::read(app.dot.join("reviews/t1/round-1/test.png")).unwrap(),
        b"test-image\0\xff"
    );
    assert!(record(&app.dot, "t1").unwrap().is_none());
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(&saved.tasks[0]).unwrap(),
        serde_json::to_value(before).unwrap()
    );
}

#[tokio::test]
async fn archive_write_failure_keeps_live_record_and_all_files() {
    let app = app();
    settled_fixture(&app);
    std::fs::create_dir(app.dot.join("archive.db")).unwrap();
    assert!(archive_tasks(&app, &["t1".into()]).await.is_err());
    assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
    assert!(app.dot.join("reviews/t1/round-1/test.png").is_file());
}

#[tokio::test]
async fn verification_failure_rolls_back_the_sql_transaction() {
    let app = app();
    settled_fixture(&app);
    store::write(&app.dot, &[]).unwrap();
    let db = rusqlite::Connection::open(app.dot.join("archive.db")).unwrap();
    db.execute_batch("CREATE TRIGGER corrupt_record AFTER INSERT ON settled BEGIN UPDATE settled SET record=x'00' WHERE id=new.id; END;").unwrap();
    assert!(archive_tasks(&app, &["t1".into()]).await.is_err());
    assert!(record(&app.dot, "t1").unwrap().is_none());
    assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
    assert!(app.dot.join("reviews/t1/round-1/test.png").is_file());
}

#[tokio::test]
async fn failed_live_checkpoint_rolls_back_every_file_move() {
    let mut app = app();
    let blocked = app.dot.join("blocked");
    std::fs::write(&blocked, b"not a directory").unwrap();
    std::sync::Arc::get_mut(&mut app).unwrap().state_file = blocked.join("state.json");
    settled_fixture(&app);
    let merges = app.dot.join("merges");
    std::fs::create_dir_all(&merges).unwrap();
    std::fs::write(merges.join("t1-1.log"), b"merge log").unwrap();
    assert!(archive_tasks(&app, &["t1".into()]).await.is_err());
    assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
    assert!(merges.join("t1-1.log").is_file());
    assert!(app.dot.join("reviews/t1/round-1/test.png").is_file());
}

#[tokio::test]
async fn settle_and_undo_round_trip_archive_and_worktree() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let path = app.task("t1").unwrap().worktree.unwrap();
    let settled = settle(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Settle {
            settled: true,
            force: false,
        }),
    )
    .await
    .unwrap()
    .0;
    assert!(settled.settled);
    assert!(app.store.lock().unwrap().tasks.is_empty());
    assert!(record(&app.dot, "t1").unwrap().is_some());
    let restored = settle(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(Settle {
            settled: false,
            force: false,
        }),
    )
    .await
    .unwrap()
    .0;
    assert!(!restored.settled);
    assert!(path.join(".git").exists());
    assert!(record(&app.dot, "t1").unwrap().is_none());
}

#[tokio::test]
async fn board_summaries_decode_records_once_per_change() {
    let app = app();
    settled_fixture(&app);
    // Free disk space is a live machine fact, not archive state.
    let state = || {
        let mut state = serde_json::to_value(app.state_view()).unwrap();
        state.as_object_mut().unwrap().remove("disk_free_bytes");
        state
    };
    let before = state();
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    assert_eq!(state(), before);
    let db = rusqlite::Connection::open(app.dot.join("archive.db")).unwrap();
    db.execute("UPDATE settled SET record=x'00'", []).unwrap();
    assert_eq!(state(), before);
    assert!(app.task("t1").is_err(), "detail decodes on demand");
}

#[tokio::test]
async fn archived_logs_read_without_recreating_files_and_reject_outside_paths() {
    let app = app();
    settled_fixture(&app);
    let log = app.dot.join("merges/t1-1.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, b"a\xffbc").unwrap();
    app.with_task("t1", |task| {
        task.merge = Some(crate::merge::Record {
            log: Some(log.display().to_string()),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    assert!(!log.exists());
    assert_eq!(
        retained_log(&app.dot, "t1", &log).unwrap().unwrap(),
        b"a\xffbc"
    );
    assert!(
        !log.exists(),
        "a phone log read leaves retained files compressed"
    );
    assert!(retained_log(&app.dot, "t2", &log).unwrap().is_none());
    assert!(
        retained_log(&app.dot, "t1", &app.repo.join("outside.log"))
            .unwrap()
            .is_none()
    );
    assert!(
        retained_log(&app.dot, "t1", &app.dot.join("merges/../state.json"))
            .unwrap()
            .is_none()
    );
    let first = log_chunk(&app, "project", "t1", "merge", &log, 0, 2, None)
        .unwrap()
        .unwrap();
    assert_eq!(first["data_base64"], "Yf8=");
    assert_eq!(first["next_offset"], 2);
    assert_eq!(first["eof"], false);
    let next = log_chunk(
        &app,
        "project",
        "t1",
        "merge",
        &log,
        2,
        2,
        first["log_id"].as_str(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(next["data_base64"], "YmM=");
    assert_eq!(next["eof"], true);
    assert_eq!(next["reset"], false);
    let replaced = log_chunk(
        &app,
        "project",
        "t1",
        "merge",
        &log,
        u64::MAX,
        2,
        Some("old-log"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(replaced["reset_reason"], "replaced");
    assert_eq!(replaced["offset"], 0);
    let truncated = log_chunk(
        &app,
        "project",
        "t1",
        "merge",
        &log,
        u64::MAX,
        2,
        first["log_id"].as_str(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(truncated["reset_reason"], "truncated");
    assert!(!log.exists());
}

#[tokio::test]
async fn archived_terminal_snapshot_is_read_on_demand_and_undo_restores_it() {
    let app = app();
    settled_fixture(&app);
    let screen = crate::snapshot::Snapshot::new(40, 5, b"retained screen\r\n");
    app.snapshots.lock().unwrap().insert("t1".into(), screen);
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    assert!(app.snapshots.lock().unwrap().is_empty());
    assert!(
        snapshot(&app.dot, "t1")
            .unwrap()
            .unwrap()
            .lines(10)
            .iter()
            .any(|line| line.contains("retained screen"))
    );
    let screen = crate::daemon::terminals::screen_for(&app, "t1", 10, 0).unwrap();
    assert!(
        serde_json::to_value(screen).unwrap()["lines"]
            .to_string()
            .contains("retained screen")
    );
    restore(&app, "t1").unwrap();
    assert!(app.snapshots.lock().unwrap().contains_key("t1"));
}

#[tokio::test]
async fn state_show_report_reviews_and_evidence_match_before_and_after_archive() {
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::Request,
        routing::get,
    };
    use tower::ServiceExt;
    let app = app();
    settled_fixture(&app);
    app.with_task("t1", |task| {
        let step = task.add_step("Archive fixture".into(), None);
        task.step_mut(&step.id).unwrap().status = crate::model::StepStatus::Done;
        task.review_history.push(crate::review::Review {
            reviewer: "you".into(),
            state: crate::review::ReviewState::Passed,
            summary: Some("Checked archive output".into()),
            criteria: Vec::new(),
            visual: None,
            at_steps: 1,
            requested_at: 10,
            finished_at: Some(11),
            pin: Default::default(),
        });
        Ok(())
    })
    .unwrap();
    crate::evidence::store(
        &app.dot,
        crate::evidence::Evidence {
            id: "image-1".into(),
            task: "t1".into(),
            step: Some("1".into()),
            label: Some("Fixture".into()),
            at: 12,
            content: crate::evidence::Content::Image {
                path: Default::default(),
            },
        },
        Some(include_bytes!("../../../app/assets/icon/treadle-256.png")),
    )
    .unwrap();
    let mut guest = app.task("t1").unwrap();
    guest.id = "t2".into();
    guest.workspace = Some("t1".into());
    app.store.lock().unwrap().tasks.push(guest);
    let router = Router::new()
        .merge(crate::daemon::terminals::routes())
        .route("/api/state", get(crate::daemon::views::get_state))
        .route("/api/tasks/{id}", get(get_task))
        .route(
            "/api/tasks/{id}/report",
            get(crate::daemon::workspaces::get_report),
        )
        .with_state(app.clone());
    let mut before = Vec::new();
    for path in [
        "/api/state",
        "/api/tasks/t1",
        "/api/tasks/t1/report",
        "/api/tasks/t1/evidence",
    ] {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert!(response.status().is_success());
        let mut value = serde_json::from_slice::<serde_json::Value>(
            &to_bytes(response.into_body(), usize::MAX).await.unwrap(),
        )
        .unwrap();
        // Free disk space is a live machine fact, not archive state.
        if path == "/api/state" {
            value.as_object_mut().unwrap().remove("disk_free_bytes");
        }
        before.push(value);
    }
    let shown = crate::client::task_text(&app.view(&app.task("t1").unwrap()));
    archive_tasks(&app, &["t1".into(), "t2".into()])
        .await
        .unwrap();
    assert!(app.store.lock().unwrap().tasks.is_empty());
    for (path, expected) in [
        "/api/state",
        "/api/tasks/t1",
        "/api/tasks/t1/report",
        "/api/tasks/t1/evidence",
    ]
    .iter()
    .zip(before)
    {
        let response = router
            .clone()
            .oneshot(Request::builder().uri(*path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert!(response.status().is_success(), "{path}");
        let mut actual: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        if *path == "/api/state" {
            actual.as_object_mut().unwrap().remove("disk_free_bytes");
        }
        assert_eq!(actual, expected, "{path}");
    }
    assert_eq!(
        crate::client::task_text(&app.view(&app.task("t1").unwrap())),
        shown
    );
    restore(&app, "t1").unwrap();
    assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
}

/// Rewrites an archived summary's stage the way removed stage kinds were stored.
fn seed_legacy_stage(app: &App, id: &str, stage: serde_json::Value) {
    let db = rusqlite::Connection::open(app.dot.join("archive.db")).unwrap();
    let task = record(&app.dot, id).unwrap().unwrap();
    let mut summary = serde_json::to_value(app.projected_view(&task, false)).unwrap();
    summary["stage"] = stage;
    db.execute(
        "UPDATE settled SET summary=?1 WHERE id=?2",
        rusqlite::params![summary.to_string(), id],
    )
    .unwrap();
}

#[tokio::test]
async fn unsupported_stage_kinds_are_parse_errors_but_unused_summaries_are_ignored() {
    let app = app();
    let mut settled = task();
    settled.settled = true;
    settled.settled_at = Some(123);
    app.store.lock().unwrap().tasks.push(settled);
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    seed_legacy_stage(
        &app,
        "t1",
        serde_json::json!({"kind":"start", "after":"t0", "queued":false}),
    );
    let db = rusqlite::Connection::open(app.dot.join("archive.db")).unwrap();
    let read = || -> String {
        db.query_row("SELECT summary FROM settled WHERE id='t1'", [], |row| row.get(0))
            .unwrap()
    };
    let original = read();
    let error = serde_json::from_str::<crate::model::TaskView>(&original)
        .err()
        .expect("unsupported stage parsed");
    assert!(format!("{error:#}").contains("unknown variant `start`"));
    let archived = summaries(&app).unwrap();
    assert_eq!(archived.len(), 1);
    assert!(archived[0].stage.is_none());
    assert_eq!(read(), original);
}

#[tokio::test]
async fn legacy_stage_kinds_in_archived_summaries_do_not_block_settling_or_the_board() {
    let app = app();
    for (id, stage) in [
        (
            "t1",
            serde_json::json!({"kind":"start","after":"t0","queued":false}),
        ),
        ("t3", serde_json::json!({"after":"t0","queued":true})),
    ] {
        let mut legacy = task();
        legacy.id = id.into();
        legacy.settled = true;
        legacy.settled_at = Some(123);
        app.store.lock().unwrap().tasks.push(legacy);
        archive_tasks(&app, &[id.into()]).await.unwrap();
        seed_legacy_stage(&app, id, stage);
    }
    let archived = summaries(&app).unwrap();
    assert_eq!(archived.len(), 2);
    assert!(archived.iter().all(|view| view.stage.is_none()));

    let mut settling = task();
    settling.id = "t2".into();
    settling.settled = true;
    settling.settled_at = Some(456);
    app.store.lock().unwrap().tasks.push(settling);
    archive_tasks(&app, &["t2".into()]).await.unwrap();
    assert!(app.store.lock().unwrap().tasks.is_empty());
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert!(saved.tasks.is_empty());
    assert!(record(&app.dot, "t2").unwrap().is_some());

    let board = app.state_view();
    for id in ["t1", "t2", "t3"] {
        let view = board.tasks.iter().find(|view| view.id == id);
        assert!(
            view.is_some_and(|view| view.settled),
            "{id} is in archived history"
        );
    }
    assert!(
        board
            .tasks
            .iter()
            .filter(|view| view.id != "t2")
            .all(|view| view.stage.is_none())
    );
}

#[tokio::test]
async fn settling_a_task_stranded_after_a_failed_archive_step_archives_it() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let request = || {
        Json(Settle {
            settled: true,
            force: false,
        })
    };
    std::fs::create_dir(app.dot.join("archive.db")).unwrap();
    assert!(
        settle(State(app.clone()), UrlPath("t1".into()), request())
            .await
            .is_err()
    );
    let stranded = app.task("t1").unwrap();
    assert!(stranded.settled);
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert!(
        saved
            .tasks
            .iter()
            .any(|task| task.id == "t1" && task.settled)
    );

    std::fs::remove_dir(app.dot.join("archive.db")).unwrap();
    let settled = settle(State(app.clone()), UrlPath("t1".into()), request())
        .await
        .unwrap()
        .0;
    assert!(settled.settled);
    assert!(app.store.lock().unwrap().tasks.is_empty());
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert!(saved.tasks.is_empty());
    // Only the archive step runs again; the settle itself is not redone.
    assert_eq!(
        serde_json::to_value(record(&app.dot, "t1").unwrap().unwrap()).unwrap(),
        serde_json::to_value(&stranded).unwrap()
    );
}

fn check_report(app: &App, task: &str, number: usize) -> CheckReport {
    CheckReport {
        tree: format!("{number:040x}"),
        reusable: true,
        result: "passed".into(),
        entries: vec![crate::merge::CheckResult {
            stopped: false,
            command: "cargo test".into(),
            passed: true,
            at: number as u64,
            tail: String::new(),
        }],
        log: app
            .dot
            .join("merges")
            .join(format!("{task}-{number}.log"))
            .display()
            .to_string(),
    }
}

fn log_names<'a>(reports: impl IntoIterator<Item = &'a CheckReport>) -> Vec<String> {
    reports
        .into_iter()
        .map(|report| {
            Path::new(&report.log)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn names(task: &str, numbers: std::ops::RangeInclusive<usize>) -> Vec<String> {
    numbers.map(|n| format!("{task}-{n}.log")).collect()
}

fn own(app: &App, task: &str) -> Vec<CheckReport> {
    app.store
        .lock()
        .unwrap()
        .checks
        .iter()
        .filter(|report| check_task(report) == Some(task))
        .cloned()
        .collect()
}

#[test]
fn check_reports_belong_to_the_task_their_log_names() {
    let report = |log: &str| CheckReport {
        tree: String::new(),
        reusable: false,
        result: String::new(),
        entries: Vec::new(),
        log: log.into(),
    };
    assert_eq!(
        check_task(&report("/p/.treadle/merges/t12-3.log")),
        Some("t12")
    );
    assert_eq!(
        check_task(&report("/p/.treadle/merges/my-task-10.log")),
        Some("my-task")
    );
    for log in [
        "",
        "checks.log",
        "/p/t1-.log",
        "/p/t1-a.log",
        "/p/-3.log",
        "/p/t1-3.txt",
    ] {
        assert_eq!(check_task(&report(log)), None, "{log}");
    }
}

#[tokio::test]
async fn a_live_task_keeps_its_last_20_check_reports_and_older_ones_read_from_the_archive() {
    let app = app();
    app.store.lock().unwrap().tasks.push(task());
    app.store.lock().unwrap().checks = (1..=25)
        .map(|n| check_report(&app, "t1", n))
        .chain((1..=3).map(|n| check_report(&app, "t2", n)))
        .collect();
    bound_checks(&app, "t1");
    assert_eq!(log_names(&own(&app, "t1")), names("t1", 6..=25));
    assert_eq!(log_names(&own(&app, "t2")), names("t2", 1..=3));
    assert_eq!(
        log_names(&checks(&app.dot, "t1").unwrap()),
        names("t1", 1..=5)
    );
    bound_checks(&app, "t1");
    app.store
        .lock()
        .unwrap()
        .checks
        .push(check_report(&app, "t1", 26));
    bound_checks(&app, "t1");
    assert_eq!(log_names(&own(&app, "t1")), names("t1", 7..=26));
    assert_eq!(
        log_names(&checks(&app.dot, "t1").unwrap()),
        names("t1", 1..=6)
    );
    app.flush_store().await.unwrap();
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert_eq!(saved.checks.len(), KEPT_CHECKS + 3);
}

#[test]
fn a_failed_check_archive_write_keeps_every_round_in_memory() {
    let app = app();
    std::fs::create_dir(app.dot.join("archive.db")).unwrap();
    app.store.lock().unwrap().checks = (1..=21).map(|n| check_report(&app, "t1", n)).collect();
    bound_checks(&app, "t1");
    assert_eq!(log_names(&own(&app, "t1")), names("t1", 1..=21));
}

#[tokio::test]
async fn archiving_moves_check_reports_out_of_state_json_and_restore_keeps_the_recent_ones() {
    let app = app();
    settled_fixture(&app);
    app.store.lock().unwrap().checks = (1..=22)
        .map(|n| check_report(&app, "t1", n))
        .chain(std::iter::once(check_report(&app, "t2", 1)))
        .collect();
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    assert_eq!(log_names(&app.store.lock().unwrap().checks), ["t2-1.log"]);
    let saved: Store = serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
    assert_eq!(log_names(&saved.checks), ["t2-1.log"]);
    assert_eq!(
        log_names(&checks(&app.dot, "t1").unwrap()),
        names("t1", 1..=22)
    );
    restore(&app, "t1").unwrap();
    assert_eq!(log_names(&own(&app, "t1")), names("t1", 3..=22));
    archive_tasks(&app, &["t1".into()]).await.unwrap();
    assert!(own(&app, "t1").is_empty());
    assert_eq!(
        log_names(&checks(&app.dot, "t1").unwrap()),
        names("t1", 1..=22),
        "archiving again adds no duplicate rows"
    );
}
