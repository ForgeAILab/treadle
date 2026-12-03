#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::Value;
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Daemon {
    child: Child,
    root: PathBuf,
    marker: Value,
}
impl Daemon {
    async fn start(tcp: bool) -> Self {
        Self::start_with_home(tcp, false).await
    }
    async fn start_with_home(tcp: bool, long_home: bool) -> Self {
        Self::start_with_state(tcp, long_home, None).await
    }
    async fn start_with_state(tcp: bool, long_home: bool, state: Option<Value>) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = PathBuf::from(format!(
            "/tmp/tr-transport-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        support::create_fixture_dirs(root.join("repo/.treadle")).unwrap();
        std::fs::write(
            root.join("repo/.treadle/config.json"),
            r#"{"hibernate":"off"}"#,
        )
        .unwrap();
        if let Some(state) = state {
            std::fs::write(
                root.join("repo/.treadle/state.json"),
                serde_json::to_vec(&state).unwrap(),
            )
            .unwrap();
        }
        let log = std::fs::File::create(root.join("daemon.log")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command
            .args([
                "server",
                "--no-lease",
                "--no-root",
                "--no-restore",
                "--repo",
            ])
            .arg(root.join("repo"))
            .env(
                "TREADLE_HOME",
                root.join(if long_home {
                    "home-".to_string() + &"x".repeat(180)
                } else {
                    "home".into()
                }),
            )
            .env("TREADLE_FIXTURE_RUN", "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        if tcp {
            command.args(["--tcp", "127.0.0.1:0"]);
        }
        let mut daemon = Self {
            child: command.spawn().unwrap(),
            root,
            marker: Value::Null,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(bytes) = std::fs::read(daemon.root.join("repo/.treadle/daemon.json")) {
                daemon.marker = serde_json::from_slice(&bytes).unwrap();
                return daemon;
            }
            assert!(
                daemon.child.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(daemon.root.join("daemon.log")).unwrap()
            );
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    fn socket(&self) -> &str {
        self.marker["socket"].as_str().unwrap()
    }
}

#[tokio::test]
async fn a_long_home_uses_a_private_short_socket_discovered_from_its_marker() {
    let daemon = Daemon::start_with_home(true, true).await;
    let path = PathBuf::from(daemon.socket());
    assert!(daemon.socket().len() < 104);
    assert!(
        path.parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&format!("treadle-{}-", unsafe { libc::geteuid() }))
    );
    for (path, mode) in [
        (path.clone(), 0o600),
        (path.parent().unwrap().to_path_buf(), 0o700),
        (path.with_extension("token"), 0o600),
    ] {
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["status", "--json"])
        .env_remove("TREADLE_SOCKET")
        .current_dir(daemon.root.join("repo"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let state: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        state["repo"],
        daemon
            .root
            .join("repo")
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );
}
impl Drop for Daemon {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGTERM);
        }
        let deadline = test_wait::deadline();
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = support::cleanup_fixture(&self.root);
    }
}

#[tokio::test]
async fn default_listener_is_private_has_no_tcp_port_and_cli_obeys_socket_precedence() {
    let daemon = Daemon::start(false).await;
    assert!(daemon.marker.get("url").is_none());
    assert!(daemon.marker.get("token").is_none());
    assert!(daemon.marker.get("port").is_none());
    for (path, mode) in [
        (PathBuf::from(daemon.socket()), 0o600),
        (daemon.root.join("home/run"), 0o700),
        (daemon.root.join("repo/.treadle/daemon.json"), 0o600),
    ] {
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
    #[cfg(target_os = "macos")]
    {
        let ports = Command::new("/usr/sbin/lsof")
            .args([
                "-nP",
                "-a",
                "-p",
                &daemon.child.id().to_string(),
                "-iTCP",
                "-sTCP:LISTEN",
            ])
            .output()
            .unwrap();
        assert_eq!(ports.status.code(), Some(1), "{ports:?}");
        assert!(
            ports.stdout.is_empty() && ports.stderr.is_empty(),
            "{ports:?}"
        );
    }
    for (explicit, environment) in [
        (Some(daemon.socket()), Some("/tmp/no-daemon.sock")),
        (None, Some(daemon.socket())),
        (None, None),
    ] {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_treadle"));
        cli.args(["status", "--json"])
            .current_dir(daemon.root.join("repo"))
            .env_remove("TREADLE_SOCKET");
        if let Some(socket) = explicit {
            cli.args(["--socket", socket]);
        }
        if let Some(socket) = environment {
            cli.env("TREADLE_SOCKET", socket);
        }
        let output = cli.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let state: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            state["repo"],
            daemon
                .root
                .join("repo")
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
    }
}

#[tokio::test]
async fn explicit_tcp_keeps_the_socket_and_protects_the_real_daemon_api() {
    let daemon = Daemon::start(true).await;
    let token = daemon.marker["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    let token_path = PathBuf::from(daemon.socket()).with_extension("token");
    assert_eq!(std::fs::read_to_string(&token_path).unwrap(), token);
    assert_eq!(
        std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let url = format!("{}/api/state", daemon.marker["url"].as_str().unwrap());
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        daemon.marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let http = reqwest::Client::builder()
        .default_headers(headers.clone())
        .build()
        .unwrap();
    assert_eq!(http.get(&url).send().await.unwrap().status(), 401);
    assert_eq!(
        http.get(&url)
            .bearer_auth("wrong")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        http.get(&url)
            .bearer_auth(token)
            .header("Origin", "https://foreign.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        http.get(&url)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let local = reqwest::Client::builder()
        .unix_socket(daemon.socket())
        .default_headers(headers)
        .build()
        .unwrap();
    assert_eq!(
        local
            .get("http://localhost/api/state")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let second = daemon.root.join("second");
    support::create_fixture_dir(&second).unwrap();
    let scoped = reqwest::Client::new();
    let project: Value = scoped
        .post(format!(
            "{}/api/projects",
            daemon.marker["url"].as_str().unwrap()
        ))
        .bearer_auth(token)
        .json(&serde_json::json!({"repo":second}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let marker: Value =
        serde_json::from_slice(&std::fs::read(second.join(".treadle/daemon.json")).unwrap())
            .unwrap();
    assert_eq!(marker["token"].as_str(), Some(token));
    assert_eq!(marker["url"], daemon.marker["url"]);
    let route = format!(
        "{}/p/{}/api/state",
        marker["url"].as_str().unwrap(),
        project["id"].as_str().unwrap()
    );
    assert_eq!(
        reqwest::Client::new()
            .get(&route)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        scoped
            .get(&route)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test]
async fn unsupported_stage_rejects_project_startup_without_overwriting_state() {
    let root = PathBuf::from(format!(
        "/tmp/tr-transport-{}-0-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let dot = root.join("repo/.treadle");
    support::create_fixture_dirs(&dot).unwrap();
    let original = serde_json::to_vec(&serde_json::json!({
        "version":1, "next_task":2, "tasks":[{
            "id":"t1", "title":"Settled history", "module":"manual", "prompt":"Keep these bytes",
            "steps":[], "settled":true, "settled_at":2, "created_at":0, "dispatched_at":1,
            "stage":{"kind":"start", "after":"removed", "queued":true}
        }]
    }))
    .unwrap();
    std::fs::write(dot.join("state.json"), &original).unwrap();
    let log = std::fs::File::create(root.join("daemon.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["server", "--no-lease", "--no-restore", "--repo"])
        .arg(root.join("repo"))
        .env("TREADLE_HOME", root.join("home"))
        .env("TREADLE_FIXTURE_RUN", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let daemon = Daemon {
        child,
        root,
        marker: Value::Null,
    };
    let deadline = test_wait::deadline();
    loop {
        let log = std::fs::read_to_string(daemon.root.join("daemon.log")).unwrap();
        if log.contains("unknown variant `start`") {
            assert!(log.contains("state.json"), "{log}");
            assert!(log.contains("state.json.last-good"), "{log}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "missing startup parse error: {log}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(std::fs::read(dot.join("state.json")).unwrap(), original);
    assert!(!dot.join("daemon.json").exists());
}

#[allow(dead_code)]
mod support;
