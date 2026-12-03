#![cfg(unix)]
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Fixture {
    root: PathBuf,
    daemon: Child,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if matches!(self.daemon.try_wait(), Ok(None)) {
            unsafe {
                libc::kill(self.daemon.id() as i32, libc::SIGTERM);
            }
        }
        let deadline = test_wait::deadline();
        while matches!(self.daemon.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = support::cleanup_fixture(&self.root);
    }
}

#[tokio::test]
async fn terminated_cua_app_releases_its_private_server_lease() {
    fixture_lifetime(false).await;
}

#[tokio::test]
async fn cua_close_reaps_the_app_and_stops_its_real_fixture_daemon() {
    fixture_lifetime(true).await;
}

async fn fixture_lifetime(close: bool) {
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "treadle-cua-lifetime-{}-{close}",
        std::process::id()
    ));
    let repo = root.join("launcher");
    let private_repo = root.join("fixture");
    let home = root.join("home");
    for project in [&repo, &private_repo] {
        support::create_fixture_dirs(project.join(".treadle")).unwrap();
        std::fs::write(
            project.join(".treadle/config.json"),
            r#"{"hibernate":"off"}"#,
        )
        .unwrap();
    }
    support::create_fixture_dirs(&home).unwrap();
    let binary = env!("CARGO_BIN_EXE_treadle");
    let log = std::fs::File::create(root.join("launcher.log")).unwrap();
    let daemon = Command::new(binary)
        .args([
            "server",
            "--no-lease",
            "--no-root",
            "--no-restore",
            "--repo",
        ])
        .arg(&repo)
        .env("HOME", &home)
        .env("TREADLE_HOME", home.join("launcher"))
        .env(
            "TREADLE_FIXTURE_RUN",
            if close {
                PathBuf::from("1")
            } else {
                root.clone()
            },
        )
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut fixture = Fixture { root, daemon };
    let marker_file = repo.join(".treadle/daemon.json");
    let deadline = test_wait::deadline();
    while !marker_file.exists() {
        assert!(fixture.daemon.try_wait().unwrap().is_none());
        assert!(Instant::now() < deadline, "launching daemon did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let marker: Value = serde_json::from_slice(&std::fs::read(marker_file).unwrap()).unwrap();
    let socket = marker["socket"].as_str().unwrap();
    let url = "http://localhost";
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(socket)
        .build()
        .unwrap();
    let launched: Value = client
        .post(format!("{url}/api/tasks/root/cua"))
        .json(&serde_json::json!({
            "action": "launch",
            "path": "/usr/bin/python3",
            "args": [
                "-c", include_str!("../app/tests/data/fixture_app.py"),
                "fixture-lease",
                fixture.root.join("private.pid"), binary,
                "serve", "--no-root", "--no-restore", "--repo", private_repo
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let app_pid = launched["pid"].as_i64().unwrap() as i32;
    let slots = repo.join(".treadle/check-slots");
    let sequence: u64 = std::fs::read_to_string(slots.join("sequence"))
        .expect("fixture launch never acquired its private slot")
        .parse()
        .unwrap();
    assert!(sequence > 0);
    let machine = PathBuf::from(format!("/tmp/treadle-check-slots-{}", unsafe {
        libc::geteuid()
    }));
    if let Ok(entries) = std::fs::read_dir(machine) {
        for entry in entries.filter_map(Result::ok).filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "ticket")
        }) {
            let bytes = std::fs::read(entry.path()).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(fixture.root.to_str().unwrap()),
                "fixture leaked a machine-wide ticket: {}",
                entry.path().display()
            );
        }
    }
    let private_marker = private_repo.join(".treadle/daemon.json");
    let deadline = test_wait::deadline();
    while !private_marker.exists() || !fixture.root.join("private.pid.ready").exists() {
        assert!(
            Instant::now() < deadline,
            "private fixture daemon did not start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let private_marker: Value =
        serde_json::from_slice(&std::fs::read(private_marker).unwrap()).unwrap();
    let private_pid = private_marker["pid"].as_i64().unwrap() as i32;
    if close {
        let output = Command::new(binary)
            .args(["cua", "close", &app_pid.to_string()])
            .current_dir(&repo)
            .env("TREADLE_TASK", "root")
            .env("TREADLE_SOCKET", socket)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            serde_json::json!({"closed":[app_pid]})
        );
    } else {
        assert_eq!(unsafe { libc::kill(app_pid, libc::SIGTERM) }, 0);
    }
    tokio::time::timeout(test_wait::LIMIT, async {
        while unsafe { libc::kill(app_pid, 0) } == 0 || unsafe { libc::kill(private_pid, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("app reaped and private server stopped");
    assert!(
        fixture.daemon.try_wait().unwrap().is_none(),
        "launching project daemon must survive"
    );
    assert!(
        client
            .get(format!("{url}/api/state"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
}

#[tokio::test]
async fn fixture_settings_routes_skip_native_discovery_even_with_a_blocked_agent_cli() {
    let root = std::path::PathBuf::from("/tmp")
        .join(format!("treadle-fixture-api-{}", std::process::id()));
    let _cleanup = support::FixtureRoot::new(root.clone()).unwrap();
    let repo = root.join("project");
    let home = root.join("home");
    let bin = root.join("bin");
    let global = home.join("custom-treadle");
    for dir in [
        repo.join(".treadle"),
        home.clone(),
        bin.clone(),
        global.clone(),
    ] {
        support::create_fixture_dirs(dir).unwrap();
    }
    std::fs::write(
        repo.join(".treadle/config.json"),
        r#"{"review":{"enabled":false},"hibernate":"off"}"#,
    )
    .unwrap();
    std::fs::write(
        global.join("config.json"),
        r#"{"profiles":{"reusable":{"agent":"codex","model":"one"}},"max_workers":9}"#,
    )
    .unwrap();
    let smith = bin.join("smith");
    std::fs::write(
        &smith,
        "#!/bin/sh\ntouch \"$HOME/discovery-called\"\nexec /bin/sleep 30\n",
    )
    .unwrap();
    std::fs::set_permissions(&smith, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let log = std::fs::File::create(root.join("daemon.log")).unwrap();
    let daemon = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["server", "--no-lease", "--no-root", "--repo"])
        .arg(&repo)
        .env("HOME", &home)
        .env("CODEX_HOME", home.join(".codex"))
        .env("TREADLE_FIXTURE_RUN", &root)
        .env("TREADLE_HOME", &global)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut fixture = Fixture { root, daemon };
    let marker = repo.join(".treadle/daemon.json");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !marker.exists() {
        assert!(fixture.daemon.try_wait().unwrap().is_none());
        assert!(
            Instant::now() < deadline,
            "fixture discovery blocked startup"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let marker: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
    let socket = marker["socket"].as_str().unwrap();
    let url = "http://localhost";
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(socket)
        .timeout(test_wait::LIMIT)
        .build()
        .unwrap();
    for route in ["state", "config", "profiles", "models", "skills"] {
        let response = client
            .get(format!("{url}/api/{route}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        if route == "profiles" {
            let profiles = response.as_array().unwrap();
            assert_eq!(profiles.len(), 4);
            assert_eq!(
                profiles
                    .iter()
                    .filter(|profile| profile["source"] == "global")
                    .count(),
                3
            );
            let native = profiles
                .iter()
                .find(|profile| profile["name"] == "codex:fixture")
                .unwrap();
            assert_eq!(native["agent"], "codex");
            assert_eq!(native["source"], "native");
            assert_eq!(native["model"], "native-model");
            assert_eq!(native["config_path"], "~/.codex/fixture.config.toml");
        }
    }
    std::fs::write(
        global.join("config.json"),
        r#"{"profiles":{"reusable":{"agent":"codex","model":"two"}},"max_workers":12}"#,
    )
    .unwrap();
    let config: Value = client
        .get(format!("{url}/api/config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(config["max_workers"], 12);
    assert_eq!(config["profiles"]["reusable"]["model"], "two");
    let listing = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .arg("profiles")
        .env("TREADLE_SOCKET", socket)
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(listing.status.success());
    let listing = String::from_utf8(listing.stdout).unwrap();
    assert!(
        listing
            .lines()
            .any(|line| line.contains("reusable  global  codex  two"))
    );
    assert!(!home.join("discovery-called").exists());
}

#[allow(dead_code)]
mod support;
