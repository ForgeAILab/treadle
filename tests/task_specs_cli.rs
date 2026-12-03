#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::{Value, json};
use std::io::{Read, Write};
mod support;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};
use support::Listener;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "treadle-spec-cli-{}-{sequence}",
            std::process::id()
        ));
        support::create_fixture_dirs(path.join(".treadle/tasks")).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = support::cleanup_fixture(&self.0);
    }
}

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
    command
        .env_remove("TREADLE_TASK")
        .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock");
    command
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn archive_moves_unrun_specs_and_assets_to_either_archive_without_a_daemon() {
    let dir = TestDir::new();
    let tasks = dir.0.join(".treadle/tasks");
    for (name, flag, bucket) in [
        ("finished", None, "settled"),
        ("abandoned", Some("--superseded"), "superseded"),
    ] {
        support::create_fixture_dirs(tasks.join(name)).unwrap();
        support::create_fixture_dirs(tasks.join(bucket)).unwrap();
        std::fs::write(tasks.join(format!("{name}.md")), name).unwrap();
        std::fs::write(tasks.join(name).join("asset"), "asset").unwrap();
        std::fs::write(tasks.join(bucket).join(format!("{name}.md")), "old").unwrap();
        let mut command = cli();
        command
            .args(["spec", "archive", name, "--repo"])
            .arg(&dir.0);
        if let Some(flag) = flag {
            command.arg(flag);
        }
        let text = success(command.output().unwrap());
        assert!(text.contains(&format!("{bucket}/{name}-2.md")));
        assert_eq!(
            std::fs::read_to_string(tasks.join(bucket).join(format!("{name}-2.md"))).unwrap(),
            name
        );
        assert!(tasks.join(bucket).join(format!("{name}-2/asset")).is_file());
        assert!(!tasks.join(format!("{name}.md")).exists() && !tasks.join(name).exists());
        assert_eq!(
            std::fs::read_to_string(tasks.join(bucket).join(format!("{name}.md"))).unwrap(),
            "old"
        );
    }
    for name in ["missing", "../escape", "settled"] {
        assert!(
            !cli()
                .args(["spec", "archive", name, "--repo"])
                .arg(&dir.0)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn archive_refuses_a_spec_owned_by_a_started_task() {
    let dir = TestDir::new();
    let spec = dir.0.join(".treadle/tasks/owned.md");
    std::fs::write(&spec, "owned").unwrap();
    std::fs::write(
        dir.0.join(".treadle/state.json"),
        json!({
            "next_task": 1, "tasks": [{
                "id":"t1", "title":"Owned", "module":"core", "prompt":"", "steps":[],
                "created_at":1, "dispatched_at":2, "spec_file":".treadle/tasks/owned.md"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let output = cli()
        .args(["spec", "archive", "owned", "--repo"])
        .arg(&dir.0)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("use treadle settle t1"));
    assert!(spec.is_file());
}

#[test]
fn archive_accepts_a_spec_owned_only_by_an_unstarted_task() {
    let dir = TestDir::new();
    std::fs::write(dir.0.join(".treadle/tasks/owned.md"), "owned").unwrap();
    std::fs::write(
        dir.0.join(".treadle/state.json"),
        json!({
            "next_task":1, "tasks":[{
                "id":"t1", "title":"Owned", "module":"core", "prompt":"", "steps":[],
                "created_at":1, "spec_file":".treadle/tasks/owned.md"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let output = success(
        cli()
            .args(["spec", "archive", "owned", "--repo"])
            .arg(&dir.0)
            .output()
            .unwrap(),
    );
    assert!(output.contains("settled/owned.md"));
    assert!(dir.0.join(".treadle/tasks/settled/owned.md").is_file());
}

#[test]
fn validate_reports_all_unimportable_inbox_files_without_checking_profiles() {
    let dir = TestDir::new();
    std::fs::write(
        dir.0.join("SPEC.md"),
        "---\nid: core\ntype: module-design\n---\n",
    )
    .unwrap();
    let text = "---\nid: idea\ntype: task-spec\ntitle: Idea\nparent: core\nstatus: draft\nprofile: unavailable\n---\n";
    let tasks = dir.0.join(".treadle/tasks");
    std::fs::write(tasks.join("valid.md"), text).unwrap();
    support::create_fixture_dirs(tasks.join("later")).unwrap();
    std::fs::write(tasks.join("later/ignored.md"), "invalid").unwrap();
    success(
        cli()
            .args(["spec", "validate", "--repo"])
            .arg(&dir.0)
            .output()
            .unwrap(),
    );
    std::fs::write(
        tasks.join("invalid.md"),
        text.replace("status: draft", "status: broken"),
    )
    .unwrap();
    std::fs::write(tasks.join("taken.md"), text).unwrap();
    std::fs::write(
        tasks.join("invalid-plan.md"),
        text.replace("status: draft", "status: draft\napprove-plan: yes"),
    )
    .unwrap();
    std::fs::write(
        dir.0.join(".treadle/state.json"),
        json!({
            "next_task":1, "tasks":[{
                "id":"t1", "title":"Owner", "module":"core", "prompt":"", "steps":[],
                "created_at":1, "branch":"treadle/taken"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let output = cli()
        .args(["spec", "validate", "--repo"])
        .arg(&dir.0)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        errors.contains("invalid.md: line 6: status must be draft or active"),
        "{errors}"
    );
    assert!(
        errors.contains("taken.md: name `taken` is taken (by t1)"),
        "{errors}"
    );
    assert!(
        errors.contains("invalid-plan.md: line 7: approve-plan must be on, off or inherit"),
        "{errors}"
    );
    assert!(!errors.contains("unavailable") && !errors.contains("ignored.md"));
}

fn task_response(route: &'static str, expected: Value) -> (String, std::thread::JoinHandle<()>) {
    let listener = Listener::bind().unwrap();
    let url = listener.path();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = test_wait::deadline();
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "CLI did not contact {route}");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut request = Vec::new();
        let mut chunk = [0; 2048];
        let end = loop {
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0);
            request.extend_from_slice(&chunk[..count]);
            if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                break end + 4;
            }
        };
        assert!(request.starts_with(format!("POST {route} HTTP/1.1\r\n").as_bytes()));
        let headers = String::from_utf8_lossy(&request[..end]);
        let length: usize = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse().unwrap())
            })
            .unwrap();
        while request.len() < end + length {
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0);
            request.extend_from_slice(&chunk[..count]);
        }
        let body: Value = serde_json::from_slice(&request[end..]).unwrap();
        for (key, value) in expected.as_object().unwrap() {
            assert_eq!(&body[key], value);
        }
        let body = json!({
            "id":"t1", "title":"Work", "module":"core", "prompt":"", "steps":[],
            "status":"draft", "progress":{"done":0,"total":0}, "created_at":1,
            "worktree":"/fixture/worktree", "last_lines":[], "has_terminal":false,
            "cleanup":"moved .treadle/tasks/work.md → .treadle/tasks/settled/work.md"
        })
        .to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Treadle-Build: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", env!("TREADLE_BUILD_ID"), body.len()).unwrap();
    });
    (url, server)
}

#[test]
fn workspace_new_guard_recommends_a_shell_and_separate_preserves_creation() {
    let output = cli()
        .args(["workspace", "new", "Try a tool"])
        .env("TREADLE_TASK", "t112")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("treadle shell new t112 --title <what>"));
    assert!(error.contains("--separate"));
    assert!(!error.contains("daemon"));
    for in_task in [false, true] {
        let (url, server) =
            task_response("/api/workspaces", json!({"name":"Separate", "agent":null}));
        let mut command = cli();
        command
            .args(["workspace", "new", "Separate"])
            .env("TREADLE_SOCKET", url);
        if in_task {
            command.env("TREADLE_TASK", "t112").arg("--separate");
        }
        let text = success(command.output().unwrap());
        server.join().unwrap();
        assert!(text.contains("t1") && text.contains("/fixture/worktree"));
    }
}

#[test]
fn task_create_sends_the_spec_and_settle_prints_moved_paths() {
    let (url, server) = task_response(
        "/api/tasks",
        json!({"name":"work", "spec_file":".treadle/tasks/selected.md"}),
    );
    assert_eq!(
        success(
            cli()
                .args([
                    "task",
                    "create",
                    "Work",
                    "--name",
                    "work",
                    "--module",
                    "core",
                    "--spec",
                    ".treadle/tasks/selected.md"
                ])
                .env("TREADLE_SOCKET", url)
                .output()
                .unwrap()
        )
        .trim(),
        "t1"
    );
    server.join().unwrap();
    for undo in [false, true] {
        let (url, server) = task_response(
            "/api/tasks/t1/settle",
            json!({"settled":!undo, "force":false}),
        );
        let mut command = cli();
        command.args(["settle", "t1"]).env("TREADLE_SOCKET", url);
        if undo {
            command.arg("--undo");
        }
        assert!(
            success(command.output().unwrap())
                .contains("moved .treadle/tasks/work.md → .treadle/tasks/settled/work.md")
        );
        server.join().unwrap();
    }
}

#[test]
fn task_create_sends_explicit_plan_approval_with_or_without_a_spec() {
    for (mode, required) in [("on", true), ("off", false)] {
        for spec in [false, true] {
            let (url, server) = task_response("/api/tasks", json!({"approve_plan": required}));
            let mut command = cli();
            command.args(["task", "create", "--approve-plan", mode]);
            if spec {
                command.args(["--spec", ".treadle/tasks/work.md"]);
            } else {
                command.args(["Work", "--module", "core"]);
            }
            assert_eq!(
                success(command.env("TREADLE_SOCKET", url).output().unwrap()).trim(),
                "t1"
            );
            server.join().unwrap();
        }
    }
    let output = cli()
        .args([
            "task",
            "create",
            "--spec",
            ".treadle/tasks/work.md",
            "--approve-plan",
            "inherit",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid value 'inherit'"));
}
