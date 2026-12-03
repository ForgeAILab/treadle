#![cfg(unix)]
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::path::PathBuf::from("/tmp").join(format!(
            "treadle-updates-cli-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        support::create_fixture_dirs(root.join("bin")).unwrap();
        let fixture = Self(root.canonicalize().unwrap());
        for name in ["codex", "claude", "smith"] {
            fixture.executable(
                name,
                r#"#!/bin/sh
if [ "$1" = --version ]; then printf '1.0.0\n'; exit 0; fi
if [ "$1" = config ] || [ "$1" = sessions ]; then exit 0; fi
if [ "$1" = update ]; then
    printf 'update\n' >> updates
    touch updating
    sleep 0.8
    rm updating
    printf updated
    exit 0
fi
printf '%s\n' "$@" > last-arguments
printf '%s' "$DISABLE_AUTOUPDATER" > child-environment
if [ "$(basename "$0")" = codex ]; then
    disabled=false
    for arg do [ "$arg" = check_for_update_on_startup=false ] && disabled=true; done
    if [ "$disabled" = false ]; then printf 'Update available\n1. Update now\n2. Skip'; exit 1; fi
fi
stty -echo
printf 'READY\n'
if [ -f busy ]; then printf 'Working (esc to interrupt)\n'; fi
while IFS= read -r line; do
    case "$line" in
        dialog)
            printf '\033[2J\033[HUpdate available\n› 1. Update now\n  2. Skip\n'
            IFS= read -r answer
            printf '\033[2J\033[HREADY\n'
            ;;
        exit) exit 0;;
        *) printf 'RECEIVED:%s\n' "$line";;
    esac
done
"#,
            );
        }
        fixture.executable("npm", "#!/bin/sh\n[ \"$1\" = view ] || exit 9\nprintf 'check\\n' >> version-checks\nprintf '9.9.9\\n'\n");
        fixture
    }

    fn recording_agent(&self, name: &str) {
        self.executable(name, r#"#!/bin/sh
printf '%s\n' "$@" > last-arguments
printf '%s\n' "PI_SKIP_VERSION_CHECK=${PI_SKIP_VERSION_CHECK-unset}" "AI_AGENT=${AI_AGENT-unset}" "PI_CODING_AGENT=${PI_CODING_AGENT-unset}" "PI_SESSION_ID=${PI_SESSION_ID-unset}" "PI_SESSION_FILE=${PI_SESSION_FILE-unset}" "PARENT_CONTEXT=${PARENT_CONTEXT-unset}" "CUSTOM=${CUSTOM-unset}" > adapter-environment
stty -echo
if [ -f trust ]; then printf 'Trust project folder?\n'; else printf 'READY\n'; fi
while IFS= read -r line; do
    printf '%s\n' "$line" >> received-inputs
    printf '\033[2J\033[HREADY\nRECEIVED:%s\n' "$line"
done
"#);
    }

    fn executable(&self, name: &str, contents: &str) {
        let path = self.0.join("bin").join(name);
        std::fs::write(&path, contents).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn daemon(&self, name: &str) -> Daemon {
        let repo = self.0.join(name);
        support::create_fixture_dirs(repo.join(".treadle")).unwrap();
        std::fs::write(
            repo.join(".treadle/config.json"),
            r#"{"orchestrator":null,"hibernate":"off","review":{"enabled":false}}"#,
        )
        .unwrap();
        let log = std::fs::File::create(repo.join("daemon.log")).unwrap();
        let existing = self.0.join("home/run/server.json");
        let child = if let Ok(bytes) = std::fs::read(existing) {
            use std::io::{Read, Write};
            let marker: Value = serde_json::from_slice(&bytes).unwrap();
            let mut socket =
                std::os::unix::net::UnixStream::connect(marker["socket"].as_str().unwrap())
                    .unwrap();
            let body = serde_json::json!({"repo":repo}).to_string();
            write!(socket,"POST /api/projects HTTP/1.0\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            let mut response = String::new();
            socket.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.0 200"), "{response}");
            None
        } else {
            Some(
                Command::new(env!("CARGO_BIN_EXE_treadle"))
                    .args([
                        "server",
                        "--no-lease",
                        "--no-root",
                        "--no-restore",
                        "--repo",
                    ])
                    .arg(&repo)
                    .current_dir(&repo)
                    .env(
                        "PATH",
                        format!("{}:/usr/bin:/bin", self.0.join("bin").display()),
                    )
                    .env("HOME", self.0.join("home"))
                    .env("TREADLE_HOME", self.0.join("home"))
                    .env("CODEX_HOME", repo.join("codex-home"))
                    .env("AI_AGENT", "parent-marker")
                    .env("PI_CODING_AGENT", "parent-marker")
                    .env("PI_SESSION_ID", "parent-session")
                    .env("PI_SESSION_FILE", "parent-file")
                    .env("PI_SKIP_VERSION_CHECK", "0")
                    .env("PARENT_CONTEXT", "parent-marker")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(log)
                    .spawn()
                    .unwrap(),
            )
        };
        let mut daemon = Daemon {
            repo,
            child,
            url: String::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(bytes) = std::fs::read(daemon.repo.join(".treadle/daemon.json")) {
                let marker: Value = serde_json::from_slice(&bytes).unwrap();
                daemon.url = marker["socket"].as_str().unwrap().to_string();
                return daemon;
            }
            assert!(
                daemon
                    .child
                    .as_mut()
                    .is_none_or(|child| child.try_wait().unwrap().is_none()),
                "{}",
                std::fs::read_to_string(daemon.repo.join("daemon.log")).unwrap()
            );
            assert!(Instant::now() < deadline, "daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = support::cleanup_fixture(&self.0);
    }
}

struct Daemon {
    repo: PathBuf,
    child: Option<Child>,
    url: String,
}

impl Daemon {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command
            .args(args)
            .env("TREADLE_SOCKET", &self.url)
            .current_dir(&self.repo);
        command
    }
    fn cli(&self, args: &[&str]) -> Output {
        self.command(args)
            .output()
            .unwrap_or_else(|error| panic!("{args:?} in {}: {error}", self.repo.display()))
    }
    fn ok(&self, args: &[&str]) -> String {
        let output = self.cli(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }
    fn configure(&self, value: Value) {
        std::fs::write(
            self.repo.join(".treadle/config.json"),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
    }
    fn arguments(&self) -> Vec<String> {
        std::fs::read_to_string(self.repo.join("last-arguments"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn state(&self) -> Value {
        serde_json::from_str(&self.ok(&["status", "--json"])).unwrap()
    }

    fn wait_status(&self, expected: &str) -> Value {
        test_wait::until(&format!("root status {expected}"), || {
            let state = self.state();
            (state["root"]["status"] == expected).then_some(state)
        })
    }

    fn wait_blocked(&self) -> Output {
        test_wait::until("root blocking dialog", || {
            let output = self.cli(&["wait", "root", "--idle", "--json", "--timeout", "0"]);
            assert!(
                matches!(output.status.code(), Some(0 | 1 | 3)),
                "{output:?}"
            );
            (output.status.code() == Some(3)).then_some(output)
        })
    }

    fn get(&self, path: &str) -> Value {
        use std::io::{Read, Write};
        let mut stream = std::os::unix::net::UnixStream::connect(&self.url).unwrap();
        let marker: Value =
            serde_json::from_slice(&std::fs::read(self.repo.join(".treadle/daemon.json")).unwrap())
                .unwrap();
        let project = marker["project"].as_str().unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nX-Treadle-Project: {project}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("HTTP/1.1 200"), "{response}");
        serde_json::from_str(body).unwrap()
    }
}

#[test]
fn default_dispatch_ignores_legacy_roles_and_has_no_brief_or_typed_kickoff() {
    let fixture = Fixture::new();
    fixture.recording_agent("claude");
    let daemon = fixture.daemon("default-profile");
    daemon.configure(serde_json::json!({
        "orchestrator":"missing", "root_role":"also-missing",
        "review":{"enabled":false},
        "profiles":{"selected":{"agent":"claude","model":"selected/model","approval":"ask"}}
    }));
    let status = daemon.ok(&["status"]);
    assert!(!status.contains("orchestrator"), "{status}");
    assert!(!status.contains("Default"), "{status}");
    daemon.ok(&["dispatch", "root"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    assert_eq!(daemon.state()["root"]["agent"], "claude");
    assert!(daemon.state()["root"]["profile"].is_null());
    daemon.ok(&["kill", "root"]);
    daemon.ok(&["dispatch", "root", "--profile", "selected"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    let state = daemon.state();
    assert_eq!(state["root"]["agent"], "claude");
    assert_eq!(state["root"]["profile"], "selected");
    let args = daemon.arguments();
    assert!(
        args.windows(2)
            .any(|args| args == ["--model", "selected/model"])
    );
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--append-system-prompt" || arg.contains("Read .treadle/"))
    );
    assert!(!daemon.repo.join(".treadle/ROOT.md").exists());
    std::thread::sleep(Duration::from_millis(1800));
    assert!(!daemon.ok(&["peek", "root"]).contains("RECEIVED:"));
    let status = daemon.ok(&["status"]);
    assert!(status.contains("Default"), "{status}");
    assert!(!status.contains("orchestrator"), "{status}");
    daemon.ok(&["kill", "root"]);
    assert!(!daemon.ok(&["status"]).contains("Default"));
}

#[test]
fn registry_endpoint_and_versions_follow_the_daemon_path_and_configured_adapters() {
    let fixture = Fixture::new();
    for name in ["pi", "grok", "custom-cli"] {
        fixture.executable(name, "#!/bin/sh\nprintf '1.2.3\\n'\n");
    }
    let daemon = fixture.daemon("registry-project");
    daemon.configure(serde_json::json!({"agents":{"custom":{"command":"custom-cli","update":{"version":["custom-cli","--latest"],"run":["custom-cli","update"]}}}}));
    let names = |agents: &Value| {
        agents
            .as_array()
            .unwrap()
            .iter()
            .map(|agent| agent["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let expected = ["claude", "codex", "smith", "custom", "grok", "pi", "shell"];
    assert_eq!(names(&daemon.get("/api/agents")), expected);
    assert_eq!(names(&daemon.state()["agents"]), expected);
    let versions: Value =
        serde_json::from_str(&daemon.ok(&["agents", "versions", "--json"])).unwrap();
    assert_eq!(
        versions
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["agent"].as_str().unwrap())
            .collect::<Vec<_>>(),
        &expected[..6]
    );
    assert_eq!(versions[4]["latest_source"], "npm:@xai-official/grok");
    assert_eq!(
        versions[5]["latest_source"],
        "npm:@earendil-works/pi-coding-agent"
    );
    assert_eq!(versions[3]["latest"], "1.2.3");
    std::fs::remove_file(fixture.0.join("bin/pi")).unwrap();
    assert_eq!(
        names(&daemon.get("/api/agents")),
        ["claude", "codex", "smith", "custom", "grok", "shell"]
    );
    let all = daemon.get("/api/agents?all=true");
    assert_eq!(names(&all), expected);
    assert_eq!(all[5]["installed"], false);
    let versions: Value =
        serde_json::from_str(&daemon.ok(&["agents", "versions", "--json"])).unwrap();
    assert!(
        !versions
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["agent"] == "pi")
    );
    fixture.executable("pi", "#!/bin/sh\nprintf '1.2.3\\n'\n");
    for agent in ["pi", "grok", "custom"] {
        daemon.ok(&["agents", "update", agent]);
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        unsafe {
            libc::kill(child.id() as i32, libc::SIGTERM);
        }
        let deadline = test_wait::deadline();
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[test]
fn codex_update_suppression_send_guards_and_ready_work_through_the_real_cli() {
    let fixture = Fixture::new();
    let daemon = fixture.daemon("project");
    daemon.ok(&["dispatch", "root", "--agent", "codex"]);
    daemon.ok(&["wait", "root", "--ready", "--timeout", "10"]);
    daemon.ok(&["send", "root", "dialog"]);
    let blocked = daemon.wait_blocked();
    assert_eq!(blocked.status.code(), Some(3));
    let blocked: Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(blocked["state"], "blocked");
    assert_eq!(blocked["kind"], "update");
    let refused = daemon.cli(&["send", "root", "continue"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Codex's update prompt"));
    let mut ready = daemon
        .command(&["wait", "root", "--ready", "--timeout", "10", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(ready.try_wait().unwrap().is_none());
    daemon.ok(&["send", "root", "--key", "enter"]);
    assert!(ready.wait_with_output().unwrap().status.success());
    daemon.ok(&["send", "root", "dialog"]);
    daemon.ok(&[
        "wait",
        "root",
        "--text",
        "Update available",
        "--timeout",
        "5",
    ]);
    daemon.ok(&["send", "root", "skip", "--force"]);
    daemon.ok(&["wait", "root", "--ready", "--timeout", "10"]);
}

#[test]
fn updates_coordinate_two_projects_and_wake_uses_the_recorded_session() {
    let fixture = Fixture::new();
    let first = fixture.daemon("first");
    let second = fixture.daemon("second");
    std::fs::write(second.repo.join("busy"), "").unwrap();
    second.ok(&["dispatch", "root", "--agent", "claude"]);
    second.ok(&[
        "wait",
        "root",
        "--text",
        "esc to interrupt",
        "--timeout",
        "5",
    ]);
    let session = second.state()["root"]["session"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        std::fs::read_to_string(second.repo.join("child-environment")).unwrap(),
        "1"
    );
    let refused = first.cli(&["agents", "update", "claude"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("second:root"),
        "{refused:?}"
    );
    assert!(!first.repo.join("updates").exists());
    first.ok(&["agents", "update", "claude", "--hibernate"]);
    assert_eq!(second.state()["root"]["status"], "hibernated");
    assert_eq!(second.state()["root"]["session"]["id"], session);
    let mut updating = first
        .command(&["agents", "update", "claude"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = test_wait::deadline();
    while !first.repo.join("updating").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let refused = second.cli(&["agents", "update", "claude"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("already in progress"));
    assert!(!second.cli(&["wake", "root"]).status.success());
    assert!(updating.wait().unwrap().success());
    assert_eq!(
        std::fs::read_to_string(first.repo.join("updates"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    second.ok(&["wake", "root"]);
    second.ok(&["wait", "root", "--text", "READY", "--timeout", "5"]);
    assert!(
        std::fs::read_to_string(second.repo.join("last-arguments"))
            .unwrap()
            .contains(&format!("--resume\n{session}"))
    );
    let versions: Value =
        serde_json::from_str(&first.ok(&["agents", "versions", "--json"])).unwrap();
    assert_eq!(versions[0]["latest"], "9.9.9");
    first.ok(&["agents", "versions"]);
    assert_eq!(
        std::fs::read_to_string(first.repo.join("version-checks"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn tell_cli_reads_stdin_reports_receipts_and_uses_failure_exit_four() {
    use std::io::Write;
    let fixture = Fixture::new();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py");
    fixture.executable("codex", &format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then printf '1.0.0\\n'; exit 0; fi\nexec /usr/bin/python3 '{}' codex busy \"$PWD/tell-events\"\n", script.to_string_lossy().replace('\'', "'\\''")
    ));
    let daemon = fixture.daemon("messaging");
    daemon.ok(&["dispatch", "root", "--agent", "codex"]);
    assert_eq!(
        daemon
            .ok(&["tell", "root", "first instruction", "--timeout", "5"])
            .trim(),
        "steered: root reads it after its current tool call"
    );
    let text = format!(
        "a distinct stdin message\n{}",
        "large payload from stdin ".repeat(100)
    );
    let mut piped = daemon
        .command(&["tell", "root", "-", "--timeout", "5"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    piped
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let output = piped.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{output:?}\nscreen: {}",
        daemon.ok(&["peek", "root", "--json"])
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "steered: root reads it after its current tool call"
    );
    let waiting = daemon.ok(&["tell", "--status", "root"]);
    assert!(waiting.contains("2 messages waiting"), "{waiting}");
    assert!(waiting.contains("(steer)"), "{waiting}");
    let plain = daemon.ok(&["peek", "root", "--lines", "1"]);
    assert!(plain.contains("messages waiting"), "{plain}");
    let screen: Value =
        serde_json::from_str(&daemon.ok(&["peek", "root", "--json", "--lines", "1"])).unwrap();
    assert_eq!(screen["pending"].as_array().unwrap().len(), 2);
    assert!(screen["pending"][0]["since"].is_u64());
    assert_eq!(
        daemon
            .ok(&[
                "tell",
                "root",
                "handle this immediately",
                "--now",
                "--timeout",
                "5"
            ])
            .trim(),
        "delivered"
    );
    assert_eq!(
        daemon.ok(&["tell", "--status", "root"]).trim(),
        "No messages waiting for root."
    );
    let output = daemon.cli(&["tell", "missing", "hello", "--timeout", "1"]);
    assert_eq!(output.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("failed: "));
    let events: Vec<Value> = std::fs::read_to_string(daemon.repo.join("tell-events"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events
            .iter()
            .filter(|event| event["event"] == "text")
            .count(),
        3
    );
    assert!(
        events
            .iter()
            .any(|event| event["event"] == "text" && event["value"] == text)
    );
}

#[test]
fn tell_cli_distinguishes_held_drafts_from_exit_five_for_a_missing_receipt() {
    for (mode, code, prefix, reason) in [
        (
            "never",
            0,
            "held: ",
            "holds the submitted message in the composer",
        ),
        ("stale", 5, "unverified: ", "no receipt appeared"),
    ] {
        let fixture = Fixture::new();
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py");
        fixture.executable("codex", &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then printf '1.0.0\\n'; exit 0; fi\nexec /usr/bin/python3 '{}' codex {mode} \"$PWD/tell-events\"\n", script.to_string_lossy().replace('\'', "'\\''")
        ));
        let daemon = fixture.daemon(mode);
        daemon.ok(&["dispatch", "root", "--agent", "codex"]);
        let output = daemon.cli(&["tell", "root", "one instruction", "--timeout", "1"]);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.starts_with(prefix), "{stdout}");
        assert!(stdout.contains(reason), "{stdout}");
        let status = daemon.ok(&["tell", "root", "--status"]);
        if mode == "never" {
            assert!(status.contains("(held): \"one instruction\""), "{status}");
        } else {
            assert!(stdout.contains("peek before resending"), "{stdout}");
            assert_eq!(status.trim(), "No messages waiting for root.");
        }
        let events = std::fs::read_to_string(daemon.repo.join("tell-events")).unwrap();
        for event in ["text", "key"] {
            assert_eq!(
                events
                    .lines()
                    .filter(|line| line.contains(&format!("\"event\": \"{event}\"")))
                    .count(),
                1
            );
        }
    }
}

#[test]
fn tell_status_and_peek_show_claude_steers_and_end_of_turn_queues() {
    for (agent, mode, kind, receipt) in [
        (
            "claude",
            "busy_hint",
            "steer",
            "steered: root reads it after its current tool call",
        ),
        (
            "codex",
            "busy_queue",
            "queued",
            "queued: waits until root's current turn ends",
        ),
    ] {
        let fixture = Fixture::new();
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py");
        fixture.executable(agent, &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then printf '1.0.0\\n'; exit 0; fi\nexec /usr/bin/python3 '{}' {agent} {mode} \"$PWD/tell-events\"\n", script.to_string_lossy().replace('\'', "'\\''")
        ));
        let daemon = fixture.daemon("pending-status");
        daemon.ok(&["dispatch", "root", "--agent", agent]);
        assert_eq!(
            daemon
                .ok(&["tell", "root", "a note still waiting", "--timeout", "5"])
                .trim(),
            receipt
        );
        let status = daemon.ok(&["tell", "--status", "root"]);
        assert!(status.contains(&format!("({kind})")), "{status}");
        assert!(status.contains("a note still waiting"), "{status}");
        let screen: Value =
            serde_json::from_str(&daemon.ok(&["peek", "root", "--json", "--lines", "0"])).unwrap();
        assert_eq!(screen["pending"][0]["kind"], kind);
        assert!(screen["pending"][0]["since"].is_u64());
    }
}

#[test]
fn pi_requires_yolo_and_launches_and_wakes_the_assigned_session() {
    let fixture = Fixture::new();
    fixture.recording_agent("pi");
    let daemon = fixture.daemon("pi-project");
    let refused = daemon.cli(&["dispatch", "root", "--agent", "pi"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("pi has no approval layer; enable allow_yolo")
    );
    assert!(!daemon.repo.join("last-arguments").exists());
    daemon.configure(serde_json::json!({
        "allow_yolo":true, "hibernate":"close", "review":{"enabled":false},
        "profiles":{"pi-worker":{"agent":"pi","model":"test/model","approval":"auto"}}
    }));
    daemon.ok(&["dispatch", "root", "--profile", "pi-worker"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    let state = daemon.state();
    assert_eq!(state["root"]["agent"], "pi");
    assert_eq!(state["root"]["approval"], "yolo");
    let session = state["root"]["session"]["id"].as_str().unwrap();
    assert_eq!(session.len(), 36);
    let args = daemon.arguments();
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--session-id", session])
    );
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--model", "test/model"])
    );
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--append-system-prompt" || arg.contains("Read .treadle/"))
    );
    assert!(!daemon.repo.join(".treadle/ROOT.md").exists());
    let environment = std::fs::read_to_string(daemon.repo.join("adapter-environment")).unwrap();
    for expected in [
        "PI_SKIP_VERSION_CHECK=1",
        "AI_AGENT=unset",
        "PI_CODING_AGENT=unset",
        "PI_SESSION_ID=unset",
        "PI_SESSION_FILE=unset",
    ] {
        assert!(
            environment.lines().any(|line| line == expected),
            "{environment}"
        );
    }
    daemon.ok(&["hibernate", "root"]);
    daemon.ok(&["wake", "root"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    assert_eq!(
        daemon.arguments(),
        ["--model", "test/model", "--session-id", session]
    );
    assert_eq!(daemon.state()["root"]["session"]["id"], session);
}

#[test]
fn grok_default_dispatch_has_no_brief_or_kickoff_and_wakes_the_same_session() {
    let fixture = Fixture::new();
    fixture.executable("grok", r#"#!/bin/sh
printf '%s\n' "$@" > last-arguments
printf '%s' "$GROK_DISABLE_AUTOUPDATER" > child-environment
stty -echo
printf 'READY\n'
while IFS= read -r line; do
    case "$line" in
        trust) printf '\033[2J\033[HDo you trust the contents of this directory?\n';;
        auth) printf '\033[2J\033[HSign in to Grok\n';;
        approval) printf '\033[2J\033[H2 (●) Yes, proceed\n3 (○) No, reject (type to add feedback)\n';;
        *) printf '\033[2J\033[HREADY\nRECEIVED:%s\n' "$line";;
    esac
done
"#);
    let daemon = fixture.daemon("grok-project");
    daemon.configure(serde_json::json!({
        "hibernate":"close", "review":{"enabled":false},
        "profiles":{"grok-worker":{"agent":"grok","model":"test/model","approval":"auto"}}
    }));
    daemon.ok(&["dispatch", "root", "--profile", "grok-worker"]);
    daemon.ok(&["wait", "root", "--ready", "--timeout", "10"]);
    let state = daemon.wait_status("idle");
    let session = state["root"]["session"]["id"].as_str().unwrap();
    assert_eq!(session.len(), 36);
    assert_eq!(state["root"]["agent"], "grok");
    assert_eq!(state["root"]["status"], "idle");
    let args = daemon.arguments();
    for pair in [
        ["-s", session],
        ["-m", "test/model"],
        ["--permission-mode", "auto"],
    ] {
        assert!(args.windows(2).any(|args| args == pair));
    }
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--rules" || arg.contains("Read .treadle/"))
    );
    assert_eq!(
        std::fs::read_to_string(daemon.repo.join("child-environment")).unwrap(),
        "1"
    );
    for (screen, kind) in [
        ("trust", "trust"),
        ("auth", "prompt"),
        ("approval", "approval"),
    ] {
        daemon.ok(&["send", "root", screen]);
        let blocked = daemon.wait_blocked();
        assert_eq!(blocked.status.code(), Some(3), "{blocked:?}");
        let blocked: Value = serde_json::from_slice(&blocked.stdout).unwrap();
        assert_eq!(blocked["kind"], kind);
        assert_eq!(daemon.wait_status("waiting")["root"]["status"], "waiting");
        assert!(
            !daemon
                .cli(&["send", "root", "must not reach dialog"])
                .status
                .success()
        );
        daemon.ok(&["send", "root", "--key", "enter"]);
        daemon.ok(&["wait", "root", "--ready", "--timeout", "10"]);
    }
    daemon.ok(&["hibernate", "root"]);
    daemon.ok(&["wake", "root"]);
    daemon.ok(&["wait", "root", "--ready", "--timeout", "10"]);
    assert_eq!(
        daemon.arguments(),
        [
            "-m",
            "test/model",
            "--permission-mode",
            "auto",
            "--resume",
            session
        ]
    );
    assert_eq!(daemon.state()["root"]["session"]["id"], session);
}

#[test]
fn configured_adapters_layer_global_and_project_fields_and_resume_without_a_kickoff() {
    let fixture = Fixture::new();
    fixture.recording_agent("custom-cli");
    let daemon = fixture.daemon("custom-project");
    support::create_fixture_dirs(fixture.0.join("home")).unwrap();
    std::fs::write(fixture.0.join("home/config.json"), serde_json::json!({
        "agents":{"custom":{
            "command":fixture.0.join("bin/custom-cli"),
            "args":["--cwd","{worktree}","--session-copy","{id}"],
            "env":{"CUSTOM":"global"},"env_drop":["PARENT_CONTEXT"],
            "approval":{"ask":[],"auto":["--mode","safe"],"yolo":["--mode","unsafe"],"read_only":[],"strip":["--mode"]},
            "model":["-m","{model}"],"brief":{"flag":"--instructions"},"kickoff":"arg",
            "session":{"strategy":"assigned","id":"uuid","launch":["--chat","{id}"],"resume":["--resume-chat","{id}"]},
            "state":"screen"
        }},
        "profiles":{"custom-profile":{"agent":"custom","model":"global/model","approval":"auto"}}
    }).to_string()).unwrap();
    daemon.configure(serde_json::json!({
        "hibernate":"close","review":{"enabled":false},
        "agents":{"custom":{"env":{"CUSTOM":"project"}}},
        "profiles":{"custom-profile":{"model":"project/model"}}
    }));
    daemon.ok(&["dispatch", "root", "--profile", "custom-profile"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    let state = daemon.state();
    let session = state["root"]["session"]["id"].as_str().unwrap();
    let args = daemon.arguments();
    for pair in [
        ["-m", "project/model"],
        ["--chat", session],
        ["--session-copy", session],
        ["--mode", "safe"],
    ] {
        assert!(args.windows(2).any(|actual| actual == pair), "{args:?}");
    }
    assert!(
        args.windows(2)
            .any(|actual| actual == ["--cwd", daemon.repo.to_str().unwrap()])
    );
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--instructions" || arg.contains("Read .treadle/"))
    );
    let environment = std::fs::read_to_string(daemon.repo.join("adapter-environment")).unwrap();
    for expected in ["CUSTOM=project", "PARENT_CONTEXT=unset", "AI_AGENT=unset"] {
        assert!(
            environment.lines().any(|line| line == expected),
            "{environment}"
        );
    }
    daemon.ok(&["hibernate", "root"]);
    daemon.ok(&["wake", "root"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    let args = daemon.arguments();
    assert!(
        args.windows(2)
            .any(|actual| actual == ["--resume-chat", session])
    );
    assert!(
        !args
            .iter()
            .any(|arg| arg == "--instructions" || arg.starts_with("Read .treadle/ROOT.md:"))
    );
    assert_eq!(args.iter().filter(|arg| *arg == "--cwd").count(), 1);
    daemon.ok(&["hibernate", "root"]);
    daemon.ok(&["dispatch", "root", "--fresh", "--agent", "custom"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    assert_eq!(daemon.state()["root"]["agent"], "custom");
    assert_eq!(
        daemon
            .arguments()
            .iter()
            .filter(|arg| *arg == "--cwd")
            .count(),
        1
    );
    daemon.ok(&["hibernate", "root"]);
    let unknown = daemon.cli(&["dispatch", "root", "--fresh", "--agent", "unknown"]);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown agent `unknown`"));
}

#[test]
fn invalid_adapter_errors_are_visible_in_status() {
    let fixture = Fixture::new();
    let daemon = fixture.daemon("config-errors");
    for (adapter, reason) in [
        (serde_json::json!({}), "missing command"),
        (
            serde_json::json!({"command":"tool","model":["{unknown}"]}),
            "unknown placeholder",
        ),
        (
            serde_json::json!({"command":"tool","screens":{"trust":["["]}}),
            "bad regex",
        ),
    ] {
        daemon.configure(serde_json::json!({"agents":{"broken":adapter}}));
        let output = daemon.ok(&["status"]);
        assert!(
            output.contains("agents.broken") && output.contains(reason),
            "{output}"
        );
        assert!(
            daemon.state()["config_errors"][0]
                .as_str()
                .unwrap()
                .contains(reason)
        );
    }
}

#[test]
fn pi_trust_screen_blocks_text_and_ready_until_the_human_answers() {
    let fixture = Fixture::new();
    fixture.recording_agent("pi");
    let daemon = fixture.daemon("pi-trust");
    daemon.configure(serde_json::json!({"allow_yolo":true,"review":{"enabled":false}}));
    std::fs::write(daemon.repo.join("trust"), "").unwrap();
    daemon.ok(&["dispatch", "root", "--agent", "pi"]);
    let blocked = daemon.wait_blocked();
    assert_eq!(blocked.status.code(), Some(3), "{blocked:?}");
    let blocked: Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(blocked["kind"], "trust");
    assert_eq!(daemon.wait_status("waiting")["root"]["status"], "waiting");
    let refused = daemon.cli(&["send", "root", "do not answer the trust prompt"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("pi's trust prompt"));
    daemon.ok(&["send", "root", "--key", "enter"]);
    daemon.ok(&["wait", "root", "--ready", "--timeout", "10"]);
}

#[test]
fn default_dispatch_types_no_kickoff_after_a_trust_screen_clears() {
    let fixture = Fixture::new();
    fixture.recording_agent("custom-cli");
    let daemon = fixture.daemon("custom-trust");
    daemon.configure(serde_json::json!({
        "review":{"enabled":false},
        "agents":{"custom":{
            "command":fixture.0.join("bin/custom-cli"),"approval":{"ask":[]},
            "kickoff":"type","screens":{"trust":["Trust project folder\\?"]}
        }}
    }));
    std::fs::write(daemon.repo.join("trust"), "").unwrap();
    daemon.ok(&["dispatch", "root", "--agent", "custom"]);
    daemon.ok(&[
        "wait",
        "root",
        "--text",
        "Trust project folder?",
        "--timeout",
        "5",
    ]);
    std::thread::sleep(Duration::from_millis(1800));
    assert!(
        !daemon
            .ok(&["peek", "root"])
            .contains("Read .treadle/ROOT.md:")
    );
    assert_eq!(daemon.wait_status("waiting")["root"]["status"], "waiting");
    daemon.ok(&["send", "root", "--key", "enter"]);
    daemon.ok(&["wait", "root", "--text", "READY", "--timeout", "10"]);
    std::thread::sleep(Duration::from_millis(1800));
    assert_eq!(
        std::fs::read_to_string(daemon.repo.join("received-inputs")).unwrap(),
        "\n"
    );
}

#[allow(dead_code)]
mod support;
