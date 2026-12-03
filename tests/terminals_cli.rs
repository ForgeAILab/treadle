#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::Value;
use std::io::{Read, Write};
mod support;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use support::Listener;

struct Daemon {
    child: Child,
    dir: PathBuf,
    url: String,
}

#[test]
fn osc_program_status_sequence_reaches_agent_status_and_terminal_json() {
    let daemon = Daemon::start();
    let fixture = daemon.dir.join("program_status.sh");
    std::fs::write(&fixture, include_str!("data/program_status.sh")).unwrap();
    let command = format!("exec /bin/sh '{}'", fixture.display());
    daemon.ok(&["dispatch", "root", "--agent", "shell"]);
    daemon.ok(&["send", "root", &command]);
    let shell = daemon
        .ok(&["shell", "new", "root", "--command", &command])
        .trim()
        .to_owned();
    for (state, status) in [
        ("idle", "idle"),
        ("working", "working"),
        ("blocked", "waiting"),
        ("done", "idle"),
        ("clear", "idle"),
    ] {
        for target in ["root", shell.as_str()] {
            daemon.await_screen(target, &format!("OSC_{}", state.to_uppercase()));
        }
        if state == "clear" {
            daemon.ok(&["wait", "root", "--idle", "--timeout", "10"]);
        }
        let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
        for (target, expected_status) in [("root", status), (shell.as_str(), "running")] {
            let terminal = terminals
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == target)
                .unwrap();
            assert_eq!(terminal["status"], expected_status, "{target} at {state}");
            let records = terminal["program_status"].as_array().unwrap();
            if state == "clear" {
                assert!(records.is_empty());
            } else {
                assert_eq!(records.len(), 1);
                assert_eq!(records[0]["id"], "");
                assert_eq!(records[0]["state"], state);
                assert_eq!(records[0]["app"], "fixture");
                assert!(records[0]["received_at"].as_u64().unwrap() > 0);
                if state == "working" {
                    assert_eq!(records[0]["progress"], 25);
                }
                if state == "blocked" {
                    assert_eq!(records[0]["kind"], "question");
                    assert_eq!(records[0]["msg"], "Continue fixture?");
                }
            }
        }
        let screen: Value = serde_json::from_str(&daemon.ok(&["peek", "root", "--json"])).unwrap();
        assert_eq!(screen["status"], status);
        if state == "blocked" {
            assert_eq!(screen["needs"]["kind"], "reply");
            assert_eq!(screen["needs"]["prompt"], "Continue fixture?");
            let board: Value = serde_json::from_str(&daemon.ok(&["status", "--json"])).unwrap();
            assert_eq!(
                board["root"]["workspace_status"]["detail"],
                "Continue fixture?"
            );
        }
        let visible = screen["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !visible.contains("7501;"),
            "reports do not paint the screen"
        );
        if state != "clear" {
            for target in ["root", shell.as_str()] {
                daemon.ok(&["send", target, "next", "--force"]);
            }
        }
    }
    daemon.ok(&["send", "root", "exit", "--force"]);
    let deadline = test_wait::deadline();
    loop {
        let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
        let agent = terminals
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "root")
            .unwrap();
        if agent["status"] == "exited" {
            assert!(agent["program_status"].as_array().unwrap().is_empty());
            break;
        }
        assert!(Instant::now() < deadline, "fixture did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
    daemon.ok(&["shell", "close", &shell]);
}

#[test]
fn captures_resolve_task_flags_environment_and_print_plain_status() {
    let daemon = Daemon::start();
    let shell = daemon
        .ok(&[
            "shell",
            "new",
            "root",
            "--command",
            "printf '\\033[1;31mCAPTURE_READY\\033[0m'; exec sleep 30",
        ])
        .trim()
        .to_owned();
    daemon.await_screen(&shell, "CAPTURE_READY");
    daemon.ok(&[
        "capture",
        &shell,
        "--task",
        "root",
        "--label",
        "Red terminal",
    ]);
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["capture", &shell, "--lines", "2"])
        .env("TREADLE_SOCKET", &daemon.url)
        .env("TREADLE_TASK", "root")
        .current_dir(&daemon.dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let entries: Value = serde_json::from_slice(
        &std::fs::read(daemon.dir.join(".treadle/evidence/root/index.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["label"], "Red terminal");
    assert!(
        entries[0]["plain"]
            .as_str()
            .unwrap()
            .contains("CAPTURE_READY")
    );
    assert!(entries[0]["vt"].as_str().unwrap().contains('\x1b'));
    assert!(entries[1]["rows"].as_u64().unwrap() <= 2);
    assert!(
        entries[1]["plain"]
            .as_str()
            .unwrap()
            .contains("CAPTURE_READY")
    );
    let status = daemon.ok(&["status", "--task", "root", "--evidence"]);
    assert!(status.contains("CAPTURE_READY"));
    assert!(!status.contains('\x1b'));
    let task = daemon
        .ok(&[
            "task",
            "create",
            "Evidence task",
            "--module",
            "manual",
            "--step",
            "Verify capture",
        ])
        .trim()
        .to_owned();
    daemon.ok(&["step", "start", "1", "--task", &task]);
    daemon.ok(&[
        "step",
        "done",
        "1",
        "--task",
        &task,
        "--capture",
        &format!("{shell}=Step verification"),
        "--summary",
        "Verified",
    ]);
    let entries: Value = serde_json::from_slice(
        &std::fs::read(
            daemon
                .dir
                .join(format!(".treadle/evidence/{task}/index.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(entries[0]["step"], "1");
    assert_eq!(entries[0]["label"], "Step verification");
    let png = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("app/docs/fixtures/review-status/report-reviewing.png");
    daemon.ok(&[
        "capture",
        "--image",
        png.to_str().unwrap(),
        "--task",
        &task,
        "--label",
        "Fixture image",
    ]);
    let entries: Value = serde_json::from_slice(
        &std::fs::read(
            daemon
                .dir
                .join(format!(".treadle/evidence/{task}/index.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(entries[1]["kind"], "image");
    let copied = std::path::Path::new(entries[1]["path"].as_str().unwrap());
    assert_ne!(copied, png);
    assert_eq!(std::fs::read(copied).unwrap(), std::fs::read(png).unwrap());
    daemon.ok(&["shell", "close", &shell]);
}

#[test]
fn run_and_shell_command_cli_use_the_api_and_retain_run_identity() {
    let daemon = Daemon::start();
    let missing = daemon.cli(&["run"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("workspaces.run"));
    std::fs::write(daemon.dir.join(".treadle/config.json"), serde_json::json!({
            "workspaces":{"run":r#"printf 'RUN_ENV:%s:%s\n' "$TREADLE_WORKSPACE" "$TREADLE_PORT"; exec sleep 30"#}
    }).to_string()).unwrap();
    let id = daemon.ok(&["run"]).trim().to_string();
    assert!(id.starts_with("root."));
    daemon.await_screen(&id, "RUN_ENV:root:[0-9]+");
    assert_eq!(daemon.ok(&["run", "root"]).trim(), id);
    daemon.ok(&["run", "--stop"]);
    let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
    assert_eq!(
        terminals
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .unwrap()["status"],
        "exited"
    );
    assert_eq!(daemon.ok(&["run", "--restart"]).trim(), id);
    daemon.await_screen(&id, "RUN_ENV:root:[0-9]+");
    daemon.ok(&["run", "--stop"]);
    let shell = daemon
        .ok(&[
            "shell",
            "new",
            "root",
            "--command",
            "printf COMMAND_READY; exec sleep 30",
        ])
        .trim()
        .to_string();
    daemon.await_screen(&shell, "COMMAND_READY");
    daemon.ok(&["shell", "close", &shell]);
}

#[cfg(target_os = "macos")]
#[test]
fn shell_server_ports_appear_within_three_seconds_and_clear_when_stopped() {
    let daemon = Daemon::start();
    let id = daemon.ok(&["shell", "new", "root", "--command",
        "python3 -u -c 'import http.server; s=http.server.HTTPServer((\"127.0.0.1\",0),http.server.SimpleHTTPRequestHandler); print(\"PORT_READY\",s.server_port,flush=True); s.serve_forever()'"])
        .trim().to_string();
    let screen = daemon.await_screen(&id, "PORT_READY [0-9]+");
    let port: u16 = screen
        .split("PORT_READY ")
        .last()
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let start = Instant::now();
    loop {
        let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
        let shell = terminals
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .unwrap();
        if shell["ports"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(port))
        {
            break;
        }
        assert!(start.elapsed() < test_wait::LIMIT, "port missing: {shell}");
        std::thread::sleep(Duration::from_millis(50));
    }
    daemon.ok(&["send", &id, "--key", "ctrl-c"]);
    let start = Instant::now();
    loop {
        let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
        if terminals
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["id"] != id || t["ports"].as_array().unwrap().is_empty())
        {
            break;
        }
        assert!(start.elapsed() < test_wait::LIMIT, "port was retained");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn wait_usage_errors_exit_three_and_help_and_version_exit_zero() {
    for args in [
        vec!["wait", "root", "--text", "["],
        vec!["wait", "root", "--gone", "["],
        vec!["wait", "root"],
        vec!["wait", "root", "--idle", "--text", "ready"],
        vec!["wait", "root", "--idle", "--timeout", "invalid"],
        vec!["wait", "root", "--unknown"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(&args)
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(3), "{args:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("error:"));
    }
    for args in [vec!["wait", "--help"], vec!["--help"], vec!["--version"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(!output.stdout.is_empty());
    }
}

impl Daemon {
    fn reset_modes(&self, id: &str) {
        let mut socket = std::os::unix::net::UnixStream::connect(&self.url).unwrap();
        socket.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let marker: Value =
            serde_json::from_slice(&std::fs::read(self.dir.join(".treadle/daemon.json")).unwrap())
                .unwrap();
        let project = marker["project"].as_str().unwrap();
        write!(socket, "POST /api/terminals/{id}/reset HTTP/1.1\r\nX-Treadle-Project: {project}\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }
    fn start() -> Self {
        // Parallel tests can read the same clock tick, so a counter keeps each
        // daemon in its own folder with its own lock.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::path::PathBuf::from("/tmp").join(format!(
            "treadle-terminals-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        support::create_fixture_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let stderr = std::fs::File::create(dir.join("daemon-stderr.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["server", "--no-lease", "--no-root", "--repo"])
            .arg(&dir)
            .env("SHELL", "/bin/sh")
            .env("TREADLE_HOME", &dir)
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .unwrap();
        let mut daemon = Self {
            child,
            dir,
            url: String::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(bytes) = std::fs::read(daemon.dir.join(".treadle/daemon.json")) {
                let marker: Value = serde_json::from_slice(&bytes).unwrap();
                daemon.url = marker["socket"].as_str().unwrap().to_string();
                return daemon;
            }
            if let Some(status) = daemon.child.try_wait().unwrap() {
                let stderr = std::fs::read_to_string(daemon.dir.join("daemon-stderr.log")).unwrap();
                panic!("daemon exited before startup ({status}):\n{stderr}");
            }
            assert!(Instant::now() < deadline, "daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(args)
            .env("TREADLE_SOCKET", &self.url)
            .current_dir(&self.dir)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.cli(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "matching daemon adds no stderr: {output:?}"
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn await_screen(&self, id: &str, text: &str) -> String {
        self.ok(&["wait", id, "--text", text, "--timeout", "5", "--print"])
    }
}

#[test]
fn task_create_name_reaches_the_daemon_and_dispatches_with_a_numeric_id() {
    let daemon = Daemon::start();
    for args in [
        vec!["init", "--quiet", "-b", "main"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Base",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&daemon.dir)
                .status()
                .unwrap()
                .success()
        );
    }
    for name in [Some("settings-zed"), None] {
        let mut args = vec!["task", "create", "Settings", "--module", "manual"];
        if let Some(name) = name {
            args.extend(["--name", name]);
        }
        let id = daemon.ok(&args).trim().to_string();
        assert!(id.starts_with('t'));
        let folder = name.unwrap_or(&id);
        daemon.ok(&[
            "dispatch",
            &id,
            "--agent",
            "shell",
            "--",
            "-c",
            "printf named",
        ]);
        let path = daemon.dir.join(".treadle/worktrees").join(folder);
        assert!(path.is_dir());
        let branch = Command::new("git")
            .args(["branch", "--show-current"])
            .current_dir(&path)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(branch.stdout).unwrap().trim(),
            format!("treadle/{folder}")
        );
        let report: Value =
            serde_json::from_str(&daemon.ok(&["workspace", "report", &id])).unwrap();
        assert_eq!(report["id"], id);
        assert_eq!(report["branch"], format!("treadle/{folder}"));
        daemon.ok(&["kill", &id]);
    }
    let duplicate = daemon.cli(&[
        "task",
        "create",
        "Duplicate",
        "--module",
        "manual",
        "--name",
        "settings-zed",
    ]);
    assert!(!duplicate.status.success());
    assert!(
        String::from_utf8_lossy(&duplicate.stderr)
            .contains("name `settings-zed` is taken (by t1); choose another")
    );
}

#[test]
fn wait_distinguishes_matches_timeout_exit_and_shell_quiet_time() {
    let daemon = Daemon::start();
    daemon.ok(&["shell", "new", "root"]);
    daemon.ok(&[
        "wait",
        "root.1",
        "--gone",
        "NOT_ON_SCREEN",
        "--timeout",
        "0",
    ]);
    let missing = daemon.cli(&["wait", "missing.1", "--idle", "--timeout", "0"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("missing.1"));
    daemon.ok(&["send", "root.1", "printf 'WAIT_%s\\n' MATCH"]);
    assert!(
        daemon
            .await_screen("root.1", "WAIT_MATCH")
            .contains("WAIT_MATCH")
    );
    let timed_out = daemon.cli(&[
        "wait",
        "root.1",
        "--text",
        "NOT_ON_SCREEN",
        "--timeout",
        "0",
        "--print",
    ]);
    assert_eq!(timed_out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&timed_out.stdout).contains("WAIT_MATCH"));
    let started = Instant::now();
    daemon.ok(&[
        "send",
        "root.1",
        "printf 'RUN_%s\\n' A; sleep 0.3; printf 'RUN_%s\\n' B; sleep 0.3; printf 'RUN_%s\\n' C",
    ]);
    let screen = daemon.ok(&[
        "wait",
        "root.1",
        "--idle",
        "--quiet",
        "400",
        "--timeout",
        "5",
        "--print",
    ]);
    assert!(
        screen.contains("RUN_C"),
        "idle must wait through intermediate output gaps"
    );
    assert!(started.elapsed() >= Duration::from_millis(900));
    daemon.ok(&["send", "root.1", "printf '\\033[2J\\033[H'"]);
    daemon.ok(&["wait", "root.1", "--gone", "WAIT_MATCH", "--timeout", "5"]);
    daemon.ok(&["send", "root.1", "exit"]);
    for condition in [
        ["--idle", "--timeout", "5"].as_slice(),
        ["--gone", "anything", "--print"].as_slice(),
    ] {
        let mut args = vec!["wait", "root.1"];
        args.extend_from_slice(condition);
        assert_eq!(daemon.cli(&args).status.code(), Some(2));
    }
    let deadline = test_wait::deadline();
    loop {
        let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
        if terminals.as_array().unwrap().is_empty() {
            break;
        }
        assert_eq!(terminals[0]["status"], "exited");
        assert!(Instant::now() < deadline, "exited shell was not freed");
        std::thread::sleep(Duration::from_millis(50));
    }
    let state: Value = serde_json::from_str(&daemon.ok(&["status", "--json"])).unwrap();
    assert!(state["root"]["shells"].as_array().unwrap().is_empty());
    assert_eq!(
        daemon.cli(&["wait", "root.1", "--idle"]).status.code(),
        Some(2)
    );
    daemon.ok(&["dispatch", "root", "--agent", "shell"]);
    daemon.ok(&["send", "root", "printf 'AGENT_%s\\n' DONE"]);
    assert!(
        daemon
            .await_screen("root", "AGENT_DONE")
            .contains("AGENT_DONE")
    );
    daemon.ok(&["wait", "root", "--gone", "NOT_ON_SCREEN", "--timeout", "0"]);
    daemon.ok(&["wait", "root", "--idle", "--timeout", "5"]);
    let terminals: Value = serde_json::from_str(&daemon.ok(&["terminals", "--json"])).unwrap();
    assert_eq!(terminals[0]["kind"], "agent");
    assert_eq!(terminals[0]["status"], "idle");
    daemon.ok(&["send", "root", "exit"]);
    assert_eq!(
        daemon
            .cli(&["wait", "root", "--idle", "--timeout", "5"])
            .status
            .code(),
        Some(2)
    );
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = support::cleanup_fixture(&self.dir);
    }
}

#[test]
fn peek_reports_live_modes_and_shell_foreground_return_clears_them() {
    let daemon = Daemon::start();
    daemon.ok(&["shell", "new", "root"]);
    daemon.ok(&["send", "root.1", "printf '\\033[?1049h\\033[?1003h\\033[?1006h\\033[?1007h\\033[?1004h\\033[?2004hMODE_%s' LIVE; sleep 30"]);
    daemon.await_screen("root.1", "MODE_LIVE");
    let screen: Value = serde_json::from_str(&daemon.ok(&["peek", "root.1", "--json"])).unwrap();
    assert_eq!(
        screen["modes"],
        serde_json::json!({
            "mouse_tracking": true, "alternate_screen": true, "alternate_scroll": true,
            "focus_reporting": true, "bracketed_paste": true
        })
    );
    daemon.ok(&["send", "root.1", "--key", "ctrl-c"]);
    let deadline = test_wait::deadline();
    loop {
        let screen: Value =
            serde_json::from_str(&daemon.ok(&["peek", "root.1", "--json"])).unwrap();
        if screen["modes"]["mouse_tracking"] == false {
            assert_eq!(
                screen["modes"],
                serde_json::json!({
                    "mouse_tracking": false, "alternate_screen": false, "alternate_scroll": false,
                    "focus_reporting": false, "bracketed_paste": false
                })
            );
            break;
        }
        assert!(Instant::now() < deadline, "shell did not recover: {screen}");
        std::thread::sleep(Duration::from_millis(10));
    }
    daemon.ok(&["shell", "close", "root.1"]);
}

#[test]
fn manual_reset_endpoint_recovers_a_live_shell_without_stopping_it() {
    let daemon = Daemon::start();
    daemon.ok(&["shell", "new", "root"]);
    daemon.ok(&[
        "send",
        "root.1",
        "printf '\\033[?1003h\\033[?1007hRESET_%s' READY; sleep 30",
    ]);
    daemon.await_screen("root.1", "RESET_READY");
    let before: Value = serde_json::from_str(&daemon.ok(&["peek", "root.1", "--json"])).unwrap();
    assert_eq!(before["modes"]["mouse_tracking"], true);
    daemon.reset_modes("root.1");
    let after: Value = serde_json::from_str(&daemon.ok(&["peek", "root.1", "--json"])).unwrap();
    assert_eq!(after["modes"]["mouse_tracking"], false);
    assert_eq!(after["modes"]["alternate_scroll"], false);
    assert_eq!(after["status"], "running");
    assert!(
        after["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line.as_str().unwrap().contains("RESET_READY"))
    );
    daemon.ok(&["shell", "close", "root.1"]);
}

#[test]
fn wait_reports_discovery_connection_and_request_errors_separately_from_timeout() {
    let exe = env!("CARGO_BIN_EXE_treadle");
    let output = Command::new(exe)
        .args(["wait", "root", "--idle"])
        .env_remove("TREADLE_SOCKET")
        .current_dir(std::path::PathBuf::from("/tmp"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(!output.stderr.is_empty());

    let listener = Listener::bind().unwrap();
    let url = listener.path();
    drop(listener);
    let output = Command::new(exe)
        .args(["wait", "root", "--idle"])
        .env("TREADLE_SOCKET", url)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("the server isn't running; start it from the app"),
        "{output:?}"
    );

    for (status, body, code) in [
        (
            "500 Internal Server Error",
            r#"{"error":"fixture failure"}"#,
            3,
        ),
        ("200 OK", r#"{"unexpected":"screen"}"#, 3),
        ("404 Not Found", r#"{"error":"missing target"}"#, 2),
        ("410 Gone", r#"{"error":"exited target"}"#, 2),
    ] {
        let listener = Listener::bind().unwrap();
        let url = listener.path();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let output = Command::new(exe)
            .args(["wait", "root", "--idle", "--timeout", "5"])
            .env("TREADLE_SOCKET", url)
            .output()
            .unwrap();
        server.join().unwrap();
        assert_eq!(output.status.code(), Some(code), "{status}: {output:?}");
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn wait_idle_reports_blocked_and_ready_waits_past_the_update_dialog() {
    for (condition, json, responses, expected_code) in [
        ("--idle", false, vec![true], 3),
        ("--idle", true, vec![true], 3),
        ("--ready", true, vec![true, true, false], 0),
    ] {
        let listener = Listener::bind().unwrap();
        let url = listener.path();
        let server = std::thread::spawn(move || {
            for blocked in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let body = serde_json::json!({
                    "id": "t92", "kind": "agent", "status": if blocked { "waiting" } else { "idle" },
                    "blocked": if blocked { Some("update") } else { None },
                    "quiet_for": 2.0, "lines": if blocked { vec!["Update available", "1. Update now", "2. Skip"] } else { vec!["›"] },
                    "cursor": {"row":0,"col":0}, "size":{"rows":24,"cols":80}, "bracketed_paste":false
                }).to_string();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command
            .args(["wait", "t92", condition, "--timeout", "5"])
            .env("TREADLE_SOCKET", url);
        if json {
            command.arg("--json");
        }
        let output = command.output().unwrap();
        server.join().unwrap();
        assert_eq!(output.status.code(), Some(expected_code), "{output:?}");
        if json {
            let result: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                result["state"],
                if expected_code == 3 {
                    "blocked"
                } else {
                    "idle"
                }
            );
            assert_eq!(
                result["kind"],
                if expected_code == 3 {
                    serde_json::json!("update")
                } else {
                    Value::Null
                }
            );
        } else {
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "blocked: update"
            );
        }
    }
}

#[test]
fn wait_idle_prints_an_async_question_from_the_daemon_need() {
    let prompt = "Which verification should I run?\n- Run focused tests\n- Run full checks";
    for json in [false, true] {
        let listener = Listener::bind().unwrap();
        let url = listener.path();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let body = serde_json::json!({
                "id":"t92", "kind":"agent", "status":"waiting", "blocked":"prompt",
                "needs":{"kind":"reply", "prompt":prompt},
                "lines":["› Ask Codex to do anything"], "quiet_for":2.0,
                "cursor":{"row":0,"col":0}, "size":{"rows":24,"cols":80}, "bracketed_paste":false
            })
            .to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command
            .args(["wait", "t92", "--idle", "--timeout", "5"])
            .env("TREADLE_SOCKET", url);
        if json {
            command.arg("--json");
        }
        let output = command.output().unwrap();
        server.join().unwrap();
        assert_eq!(output.status.code(), Some(3));
        if json {
            let result: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(result["state"], "blocked");
            assert_eq!(result["needs"]["prompt"], prompt);
        } else {
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("blocked: prompt"));
            assert!(text.contains(prompt));
        }
    }
}

#[test]
fn shell_commands_share_the_apps_shell_registry() {
    let daemon = Daemon::start();
    let id = daemon.ok(&["shell", "new", "root", "--title", "Build logs"]);
    assert_eq!(id.trim(), "root.1");
    let terminals: Value =
        serde_json::from_str(&daemon.ok(&["terminals", "--workspace", "root", "--json"])).unwrap();
    assert_eq!(terminals[0]["id"], "root.1");
    assert_eq!(terminals[0]["kind"], "shell");
    assert_eq!(terminals[0]["title"], "Build logs");
    assert_eq!(terminals[0]["workspace"], "root");
    assert_eq!(terminals[0]["status"], "running");
    assert_eq!(terminals[0]["cwd"], daemon.dir.to_string_lossy().as_ref());
    let state: Value = serde_json::from_str(&daemon.ok(&["status", "--json"])).unwrap();
    assert_eq!(state["root"]["shells"][0]["id"], "root.1");
    assert_eq!(state["root"]["shells"][0]["title"], "Build logs");
    let screen: Value =
        serde_json::from_str(&daemon.ok(&["peek", "root.1", "--json", "--scrollback", "200"]))
            .unwrap();
    assert_eq!(screen["id"], "root.1");
    assert_eq!(screen["kind"], "shell");
    assert!(screen["cursor"]["row"].is_number());
    assert!(screen["cursor"]["col"].is_number());
    assert!(screen["size"]["rows"].is_number());
    assert!(screen["bracketed_paste"].is_boolean());
    assert_eq!(
        screen["modes"],
        serde_json::json!({
            "mouse_tracking": false, "alternate_screen": false, "alternate_scroll": false,
            "focus_reporting": false, "bracketed_paste": false
        })
    );
    assert!(!daemon.cli(&["peek", "missing.1"]).status.success());
    daemon.ok(&["send", "root.1", "printf 'DEFAULT_%s\\n' DONE"]);
    daemon.await_screen("root.1", "DEFAULT_DONE");
    daemon.ok(&["send", "root.1", "printf 'KEY_%s\\n' DONE", "--no-enter"]);
    assert!(!daemon.ok(&["peek", "root.1"]).contains("KEY_DONE"));
    daemon.ok(&["send", "root.1", "--key", "enter"]);
    daemon.await_screen("root.1", "KEY_DONE");
    let invalid = daemon.cli(&["send", "root.1", "a\nb"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("--paste"));
    let invalid = daemon.cli(&["send", "root.1", "--key", "invalid"]);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("unknown key"));
    daemon.ok(&[
        "send",
        "root.1",
        "printf 'PASTE_%s\\n' ONE\nprintf 'PASTE_%s\\n' TWO",
        "--paste",
    ]);
    daemon.await_screen("root.1", "PASTE_TWO");
    assert!(!daemon.cli(&["send", "missing.1", "hello"]).status.success());
    daemon.ok(&[
        "send",
        "root.1",
        "--key",
        "shift-left",
        "--key",
        "alt-up",
        "--key",
        "ctrl-right",
        "--key",
        "shift-tab",
        "--key",
        "alt-tab",
        "--key",
        "ctrl-tab",
    ]);
    daemon.ok(&["shell", "close", "root.1"]);
    assert_eq!(daemon.ok(&["terminals", "--json"]).trim(), "[]");
    assert!(!daemon.cli(&["shell", "close", "root.1"]).status.success());
    assert!(!daemon.cli(&["shell", "new", "missing"]).status.success());
    assert!(
        !daemon
            .cli(&["shell", "new", "root", "--title", " "])
            .status
            .success()
    );
    assert_eq!(daemon.ok(&["shell", "new", "root"]).trim(), "root.2");
    daemon.ok(&["shell", "close", "root.2"]);
}

#[cfg(unix)]
#[test]
fn ownership_guard_scopes_commits_chains_hooks_and_leaves_other_checkouts_alone() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    fn git(path: &Path, args: &[&str], task: Option<&str>) -> Output {
        let mut command = Command::new("git");
        command
            .current_dir(path)
            .env_remove("TREADLE_TASK")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args);
        if let Some(task) = task {
            command.env("TREADLE_TASK", task);
        }
        command.output().unwrap()
    }
    fn ok(output: Output) -> String {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    let daemon = Daemon::start();
    ok(git(&daemon.dir, &["init", "--quiet", "-b", "main"], None));
    ok(git(
        &daemon.dir,
        &["commit", "--quiet", "--allow-empty", "-m", "Base"],
        None,
    ));
    let original = daemon.dir.join(".treadle/original-hooks");
    support::create_fixture_dirs(&original).unwrap();
    let disabled_hook = original.join("commit-msg");
    std::fs::write(&disabled_hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&disabled_hook, std::fs::Permissions::from_mode(0o644)).unwrap();
    for hook in ["pre-commit", "post-commit"] {
        let path = original.join(hook);
        std::fs::write(
            &path,
            format!("#!/bin/sh\nprintf ran >> .treadle/{hook}-ran\n"),
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    ok(git(
        &daemon.dir,
        &["config", "core.hooksPath", original.to_str().unwrap()],
        None,
    ));
    let owner = daemon
        .ok(&[
            "task",
            "create",
            "Owner",
            "--module",
            "core",
            "--owns",
            "src/**",
            "--shares",
            "shared.md",
        ])
        .trim()
        .to_string();
    daemon.ok(&["dispatch", &owner, "--agent", "shell"]);
    let state: Value = serde_json::from_str(&daemon.ok(&["status", "--json"])).unwrap();
    let wt = PathBuf::from(
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == owner)
            .unwrap()["worktree"]
            .as_str()
            .unwrap(),
    );
    let added = daemon.ok(&[
        "workspace",
        "add",
        &owner,
        "--agent",
        "shell",
        "--owns",
        "tests/**",
        "--shares",
        "shared.md",
    ]);
    let guest = added.split_whitespace().next().unwrap();
    for dir in ["src", "tests"] {
        support::create_fixture_dirs(wt.join(dir)).unwrap();
    }
    for path in [
        "src/own.rs",
        "tests/theirs.rs",
        "shared.md",
        "unowned name\nwith newline",
    ] {
        std::fs::write(wt.join(path), "work\n").unwrap();
    }
    ok(git(&wt, &["add", "src/own.rs", "shared.md"], Some(&owner)));
    ok(git(
        &wt,
        &["commit", "--quiet", "-m", "Owned and shared"],
        Some(&owner),
    ));
    assert!(wt.join(".treadle/pre-commit-ran").exists());
    assert!(wt.join(".treadle/post-commit-ran").exists());
    ok(git(
        &wt,
        &["add", "tests/theirs.rs", "unowned name\nwith newline"],
        Some(&owner),
    ));
    let rejected = git(&wt, &["commit", "--quiet", "-m", "Foreign"], Some(&owner));
    assert!(!rejected.status.success());
    let error = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        error.contains("tests/theirs.rs")
            && error.contains(guest)
            && error.contains("nobody owns it"),
        "{error}"
    );
    ok(git(&wt, &["reset", "--quiet"], None));
    ok(git(&wt, &["add", "tests/theirs.rs"], Some(guest)));
    ok(git(
        &wt,
        &["commit", "--quiet", "-m", "Guest work"],
        Some(guest),
    ));
    ok(git(&wt, &["add", "unowned name\nwith newline"], None));
    ok(git(&wt, &["commit", "--quiet", "-m", "Human work"], None));
    ok(git(
        &wt,
        &["mv", "src/own.rs", "tests/renamed.rs"],
        Some(&owner),
    ));
    assert!(
        !git(
            &wt,
            &["commit", "--quiet", "-m", "Cross-owner rename"],
            Some(&owner)
        )
        .status
        .success()
    );
    ok(git(&wt, &["reset", "--hard", "--quiet"], None));
    std::fs::write(wt.join(".treadle/allowed"), "state").unwrap();
    ok(git(&wt, &["add", "-f", ".treadle/allowed"], Some(&owner)));
    ok(git(
        &wt,
        &["commit", "--quiet", "-m", "Local state"],
        Some(&owner),
    ));
    // Existing hook failure is still a commit failure.
    std::fs::write(original.join("pre-commit"), "#!/bin/sh\nexit 7\n").unwrap();
    std::fs::write(wt.join("src/own.rs"), "another\n").unwrap();
    ok(git(&wt, &["add", "src/own.rs"], Some(&owner)));
    assert!(
        !git(
            &wt,
            &["commit", "--quiet", "-m", "Hook failure"],
            Some(&owner)
        )
        .status
        .success()
    );
    std::fs::write(original.join("pre-commit"), "#!/bin/sh\nexit 0\n").unwrap();
    // The main checkout retains its existing hook and has no ownership policy.
    let hooks = ok(git(
        &daemon.dir,
        &["config", "--get", "core.hooksPath"],
        None,
    ));
    assert_eq!(hooks.trim(), original.to_str().unwrap());
    std::fs::write(daemon.dir.join("main-only"), "main\n").unwrap();
    ok(git(&daemon.dir, &["add", "main-only"], Some(&owner)));
    ok(git(
        &daemon.dir,
        &["commit", "--quiet", "-m", "Main unaffected"],
        Some(&owner),
    ));
    let sibling = daemon.dir.join(".treadle/sibling");
    ok(git(
        &daemon.dir,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "sibling",
            sibling.to_str().unwrap(),
        ],
        None,
    ));
    std::fs::write(sibling.join("sibling-only"), "sibling\n").unwrap();
    ok(git(&sibling, &["add", "sibling-only"], Some(&owner)));
    ok(git(
        &sibling,
        &["commit", "--quiet", "-m", "Sibling unaffected"],
        Some(&owner),
    ));
    // A legacy agent without owns keeps unrestricted commits in the guarded worktree.
    let legacy = daemon.ok(&["workspace", "add", &owner, "--agent", "shell"]);
    let legacy = legacy.split_whitespace().next().unwrap();
    std::fs::write(wt.join("legacy-only"), "legacy\n").unwrap();
    ok(git(&wt, &["reset", "--quiet"], None));
    ok(git(&wt, &["add", "legacy-only"], Some(legacy)));
    ok(git(
        &wt,
        &["commit", "--quiet", "-m", "Legacy unrestricted"],
        Some(legacy),
    ));
}
