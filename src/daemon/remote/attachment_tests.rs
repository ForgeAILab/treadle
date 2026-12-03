use super::super::tests::{json_response, server};
use super::*;
use crate::daemon::test_support::{self, TestDir};

const PROJECT: &str = "1111222233334444";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nphoto bytes";
const JPEG: &[u8] = b"\xff\xd8\xffscreenshot bytes";
const LIMIT: usize = 10 * 1024 * 1024;

async fn fixture(app: Shared, target: &str) -> (TestDir, Machine, String, Device) {
    let dir = TestDir::new();
    let s = server(&dir.0);
    s.tenants.lock().await.insert(
        PROJECT.into(),
        Tenant {
            app: app.clone(),
            router: Router::new(),
        },
    );
    let token = secret();
    let device = Device {
        device_id: uuid(),
        name: "Phone".into(),
        scope: scope(),
        created_at: 0,
        last_seen_at: None,
        revoked_at: None,
        digest: digest(&token),
    };
    {
        let mut data = s.remote.data.lock().unwrap();
        data.config.enabled = true;
        data.devices.push(device.clone());
    }
    s.remote
        .selected
        .lock()
        .unwrap()
        .insert(device.device_id.clone(), (PROJECT.into(), target.into()));
    control(&app, target).acquire(&device).unwrap();
    (dir, s, token, device)
}

fn upload(target: &str, token: &str, media: &str, body: Body) -> Request {
    Request::builder()
        .method("POST")
        .uri(format!(
            "/p/{PROJECT}{PREFIX}/terminals/{target}/attachments"
        ))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, media)
        .body(body)
        .unwrap()
}

async fn send(s: &Machine, token: &str, target: &str, media: &str, bytes: &[u8]) -> (u16, Value) {
    json_response(
        super::super::remote(
            State(s.clone()),
            upload(target, token, media, Body::from(bytes.to_vec())),
        )
        .await,
    )
    .await
}

fn audit(s: &Machine) -> Vec<Value> {
    std::fs::read_to_string(s.remote.dir.join("actions.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn assert_audit(s: &Machine, results: &[&str]) {
    let rows = audit(s);
    assert_eq!(rows.len(), results.len());
    for (row, result) in rows.iter().zip(results) {
        assert_eq!(row["action"], "terminal_attachment");
        assert_eq!(row["result"], *result);
        assert_eq!(row["project_id"], PROJECT);
        assert!(row["request_id"].is_null());
        assert_eq!(row.as_object().unwrap().len(), 7);
    }
}

fn assert_empty(directory: &Path) {
    assert!(!directory.exists() || std::fs::read_dir(directory).unwrap().next().is_none());
}

async fn agent() -> (Shared, Arc<Terminal>) {
    let app = test_support::app();
    let mut task = test_support::task();
    task.worktree = Some(app.repo.clone());
    app.store.lock().unwrap().tasks.push(task);
    let term = test_support::test_terminal().await;
    app.terms.lock().unwrap().insert("t1".into(), term.clone());
    (app, term)
}

#[tokio::test]
async fn attachments_save_exact_bytes_in_task_worktree_without_git_changes() {
    let repo = TestDir::new();
    let app = test_support::git_workspace(&repo).await;
    let worktree = app.task("t1").unwrap().worktree.unwrap();
    let term = test_support::test_terminal().await;
    app.terms.lock().unwrap().insert("t1".into(), term.clone());
    let (_dir, s, token, _) = fixture(app.clone(), "t1").await;
    let (status, value) = send(&s, &token, "t1", "image/png", PNG).await;
    term.kill_and_wait().await;
    assert_eq!(status, 200, "{value}");
    let path = Path::new(value["path"].as_str().unwrap());
    assert!(path.is_absolute());
    assert_eq!(
        path.parent().unwrap(),
        worktree.join(".treadle/attachments")
    );
    assert_eq!(std::fs::read(path).unwrap(), PNG);
    assert!(
        crate::git::run_git(
            &worktree,
            &["status", "--porcelain", "--untracked-files=all"]
        )
        .await
        .unwrap()
        .is_empty()
    );
    assert_audit(&s, &["accepted"]);
}

#[tokio::test]
async fn attachments_default_guest_and_shell_use_the_owning_workspace() {
    let (app, term) = agent().await;
    let workspace = app.repo.join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    app.with_task("t1", |task| {
        task.worktree = Some(workspace.clone());
        Ok(())
    })
    .unwrap();
    let mut guest = test_support::task();
    guest.id = "t2".into();
    guest.workspace = Some("t1".into());
    app.store.lock().unwrap().tasks.push(guest);
    for id in [ROOT, "t2"] {
        app.terms.lock().unwrap().insert(id.into(), term.clone());
    }
    app.shells.lock().unwrap().live.insert(
        "t1.1".into(),
        crate::daemon::shells::ShellSession {
            shell: crate::model::Shell {
                check: None,
                run_generation: 0,
                ports: vec![],
                is_run: false,
                foreground: None,
                running: false,
                id: "t1.1".into(),
                task: "t1".into(),
                title: "Shell".into(),
                cwd: workspace.join("subdirectory"),
                process: None,
            },
            number: 1,
            term: term.clone(),
        },
    );
    let (_dir, s, token, device) = fixture(app.clone(), ROOT).await;
    for (id, expected) in [
        (ROOT, app.repo.clone()),
        ("t2", workspace.clone()),
        ("t1.1", workspace),
    ] {
        s.remote
            .selected
            .lock()
            .unwrap()
            .insert(device.device_id.clone(), (PROJECT.into(), id.into()));
        control(&app, id).acquire(&device).unwrap();
        let (status, value) = send(&s, &token, id, "image/jpeg", JPEG).await;
        if status != 200 {
            term.kill_and_wait().await;
        }
        assert_eq!(status, 200, "{value}");
        let path = Path::new(value["path"].as_str().unwrap());
        assert_eq!(
            path.parent().unwrap(),
            expected.join(".treadle/attachments")
        );
        assert_eq!(std::fs::read(path).unwrap(), JPEG);
        assert_eq!(path.extension().unwrap(), "jpg");
    }
    term.kill_and_wait().await;
    assert_audit(&s, &["accepted", "accepted", "accepted"]);
}

#[tokio::test]
async fn attachments_require_control_and_selection_and_refuse_exited_targets() {
    let (app, term) = agent().await;
    let (_dir, s, token, device) = fixture(app.clone(), "t1").await;
    control(&app, "t1").release(&device.device_id);
    let first = send(&s, &token, "t1", "image/png", PNG).await;
    control(&app, "t1").acquire(&device).unwrap();
    s.remote.selected.lock().unwrap().clear();
    let second = send(&s, &token, "t1", "image/png", PNG).await;
    s.remote
        .selected
        .lock()
        .unwrap()
        .insert(device.device_id.clone(), (PROJECT.into(), "t1".into()));
    term.kill_and_wait().await;
    let third = send(&s, &token, "t1", "image/png", PNG).await;
    for (value, status, code) in [
        (first, 409, "control_required"),
        (second, 409, "control_required"),
        (third, 410, "terminal_gone"),
    ] {
        assert_eq!(value.0, status, "{}", value.1);
        assert_eq!(value.1["error"]["code"], code);
    }
    assert_empty(&app.repo.join(".treadle/attachments"));
    assert_audit(
        &s,
        &["control_required", "control_required", "terminal_gone"],
    );
}

#[tokio::test]
async fn attachments_reject_empty_oversized_and_mismatched_media_without_partial_files() {
    let (app, term) = agent().await;
    let (_dir, s, token, _) = fixture(app.clone(), "t1").await;
    let oversized = vec![0; LIMIT + 1];
    let cases: Vec<(&str, &[u8], u16, &str)> = vec![
        ("image/png", b"", 400, "invalid_request"),
        ("image/png", &oversized, 413, "attachment_too_large"),
        ("image/heic", PNG, 415, "unsupported_media_type"),
        (
            "application/octet-stream",
            PNG,
            415,
            "unsupported_media_type",
        ),
        ("image/png", JPEG, 415, "unsupported_media_type"),
        ("image/jpeg", PNG, 415, "unsupported_media_type"),
        ("image/png", &PNG[..7], 415, "unsupported_media_type"),
        ("image/jpeg", b"\xff\xd8", 415, "unsupported_media_type"),
    ];
    for (media, bytes, status, code) in &cases {
        let value = send(&s, &token, "t1", media, bytes).await;
        if value.0 != *status {
            term.kill_and_wait().await;
        }
        assert_eq!(value.0, *status, "{}", value.1);
        assert_eq!(value.1["error"]["code"], *code);
        assert_empty(&app.repo.join(".treadle/attachments"));
    }
    term.kill_and_wait().await;
    assert_audit(&s, &cases.iter().map(|case| case.3).collect::<Vec<_>>());
}

#[tokio::test]
async fn attachments_accept_the_limit_and_stop_polling_an_oversized_stream() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (app, term) = agent().await;
    let (_dir, s, token, _) = fixture(app.clone(), "t1").await;
    let mut bytes = vec![0; LIMIT];
    bytes[..PNG.len()].copy_from_slice(PNG);
    let valid = send(&s, &token, "t1", "image/png", &bytes).await;
    let polls = Arc::new(AtomicUsize::new(0));
    let observed = polls.clone();
    let stream = futures_util::stream::poll_fn(move |_| {
        let i = observed.fetch_add(1, Ordering::SeqCst);
        assert!(i < 2, "must stop reading once the size exceeds 10 MiB");
        std::task::Poll::Ready(Some(Ok::<_, std::io::Error>(bytes::Bytes::from(vec![
            0;
            if i == 0 {
                LIMIT
            } else {
                1
            }
        ]))))
    });
    let refused = json_response(
        super::super::remote(
            State(s.clone()),
            upload("t1", &token, "image/png", Body::from_stream(stream)),
        )
        .await,
    )
    .await;
    term.kill_and_wait().await;
    assert_eq!(valid.0, 200, "{}", valid.1);
    assert_eq!(
        std::fs::read(valid.1["path"].as_str().unwrap()).unwrap(),
        bytes
    );
    assert_eq!(refused.0, 413);
    assert_eq!(refused.1["error"]["code"], "attachment_too_large");
    assert_eq!(polls.load(Ordering::SeqCst), 2);
    assert_eq!(
        std::fs::read_dir(app.repo.join(".treadle/attachments"))
            .unwrap()
            .count(),
        1
    );
    assert_audit(&s, &["accepted", "attachment_too_large"]);
}

#[tokio::test]
async fn attachments_recheck_control_after_receiving_the_body() {
    let (app, term) = agent().await;
    let (_dir, s, token, _) = fixture(app.clone(), "t1").await;
    let changed = app.clone();
    let stream = futures_util::stream::once(async move {
        mac_input(&changed, "t1");
        Ok::<_, std::io::Error>(bytes::Bytes::from_static(PNG))
    });
    let value = json_response(
        super::super::remote(
            State(s.clone()),
            upload("t1", &token, "image/png", Body::from_stream(stream)),
        )
        .await,
    )
    .await;
    term.kill_and_wait().await;
    assert_eq!(value.0, 409, "{}", value.1);
    assert_eq!(value.1["error"]["code"], "control_required");
    assert_empty(&app.repo.join(".treadle/attachments"));
    assert_audit(&s, &["control_required"]);
}

#[tokio::test]
async fn attachments_choose_unique_names_and_log_each_upload_once_without_content() {
    let (app, term) = agent().await;
    let (_dir, s, token, _) = fixture(app.clone(), "t1").await;
    let (first, second) = tokio::join!(
        send(&s, &token, "t1", "image/png", PNG),
        send(&s, &token, "t1", "image/png", PNG)
    );
    let third = send(&s, &token, "t1", "image/png", JPEG).await;
    term.kill_and_wait().await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(third.0, 415);
    assert_ne!(first.1["path"], second.1["path"]);
    let pattern = regex::Regex::new(r"^\d{8}-\d{6}-[0-9a-f]{8}\.png$").unwrap();
    for value in [&first.1, &second.1] {
        let path = Path::new(value["path"].as_str().unwrap());
        assert!(pattern.is_match(path.file_name().unwrap().to_str().unwrap()));
        assert_eq!(std::fs::read(path).unwrap(), PNG);
    }
    let rows = audit(&s);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .filter(|row| row["result"] == "accepted")
            .count(),
        2
    );
    assert!(
        rows.iter().all(
            |row| row["action"] == "terminal_attachment" && row.as_object().unwrap().len() == 7
        )
    );
    let log = serde_json::to_string(&rows).unwrap();
    assert!(!log.contains("photo bytes"));
    assert!(!log.contains(first.1["path"].as_str().unwrap()));
    assert_eq!(
        std::fs::read_dir(app.repo.join(".treadle/attachments"))
            .unwrap()
            .count(),
        2
    );
}

#[tokio::test]
async fn attachments_keep_method_project_and_bearer_boundaries_and_sanitize_unknown_targets() {
    let (app, term) = agent().await;
    let (_dir, s, token, _) = fixture(app.clone(), "t1").await;
    for method in ["GET", "PUT", "DELETE"] {
        let mut request = upload("t1", &token, "image/png", Body::from(PNG));
        *request.method_mut() = method.parse().unwrap();
        let value = json_response(super::super::remote(State(s.clone()), request).await).await;
        assert_eq!(value.0, 404);
        assert_eq!(value.1["error"]["code"], "route_not_allowed");
    }
    let mut no_bearer = upload("t1", &token, "image/png", Body::from(PNG));
    no_bearer.headers_mut().remove(header::AUTHORIZATION);
    assert_eq!(
        super::super::remote(State(s.clone()), no_bearer)
            .await
            .status(),
        401
    );
    let mut unqualified = upload("t1", &token, "image/png", Body::from(PNG));
    *unqualified.uri_mut() = format!("{PREFIX}/terminals/t1/attachments")
        .parse()
        .unwrap();
    assert_eq!(
        super::super::remote(State(s.clone()), unqualified)
            .await
            .status(),
        400
    );
    let mut wrong_project = upload("t1", &token, "image/png", Body::from(PNG));
    wrong_project
        .headers_mut()
        .insert("x-treadle-project", "aaaabbbbccccdddd".parse().unwrap());
    assert_eq!(
        super::super::remote(State(s.clone()), wrong_project)
            .await
            .status(),
        400
    );
    assert!(audit(&s).is_empty());

    let unknown = send(&s, &token, "private-filename", "image/png", PNG).await;
    assert_eq!(unknown.0, 404);
    assert_eq!(unknown.1["error"]["code"], "not_found");
    let mut header_routed = upload("t1", &token, "image/png", Body::from(PNG));
    *header_routed.uri_mut() = format!("{PREFIX}/terminals/%741/attachments")
        .parse()
        .unwrap();
    header_routed
        .headers_mut()
        .insert("x-treadle-project", PROJECT.parse().unwrap());
    let valid = json_response(super::super::remote(State(s.clone()), header_routed).await).await;
    term.kill_and_wait().await;
    assert_eq!(valid.0, 200, "{}", valid.1);
    let rows = audit(&s);
    assert_eq!(rows.len(), 2);
    assert!(rows[0]["task_id"].is_null());
    assert_eq!(rows[0]["result"], "not_found");
    assert_eq!(rows[1]["result"], "accepted");
    assert!(
        !serde_json::to_string(&rows)
            .unwrap()
            .contains("private-filename")
    );
}
