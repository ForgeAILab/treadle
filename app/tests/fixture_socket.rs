#![cfg(target_os = "macos")]

#[allow(dead_code)]
#[path = "../../src/test_wait.rs"]
mod test_wait;

use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

struct Fixture {
    root: PathBuf,
    child: Child,
    daemons: Vec<u32>,
}
impl Fixture {
    fn stop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
            let _ = self.child.wait();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while self
            .daemons
            .iter()
            .any(|pid| unsafe { libc::kill(*pid as i32, 0) } == 0)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        for pid in &self.daemons {
            if unsafe { libc::kill(*pid as i32, 0) } == 0 {
                unsafe {
                    libc::kill(*pid as i32, libc::SIGKILL);
                }
            }
        }
        let deadline = test_wait::deadline();
        while self
            .daemons
            .iter()
            .any(|pid| unsafe { libc::kill(*pid as i32, 0) } == 0)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn reviewer_fixture_directory_starts_a_live_terminal_over_the_short_socket() {
    let output = Command::new("/usr/bin/mktemp")
        .args(["-d", "/tmp/treadle-review-long-fixture.XXXXXX"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let root = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../target/debug/treadle")
        .canonicalize()
        .unwrap();
    let log = fs::File::create(root.join("app.log")).unwrap();
    use std::os::unix::process::CommandExt;
    let child = Command::new(env!("CARGO_BIN_EXE_treadle-app"))
        .args([
            "--fixture",
            root.to_str().unwrap(),
            "--screen",
            "workspace",
            "--select",
            "workspace",
            "--projects",
            "1",
        ])
        .env("TREADLE_BIN", &cli)
        .env_remove("TREADLE_FIXTURE_RUN")
        .env_remove("TREADLE_HOME")
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_URL")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .process_group(0)
        .spawn()
        .unwrap();
    let mut fixture = Fixture {
        root,
        child,
        daemons: vec![],
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let (repo, marker) = loop {
        let marker = fs::read_dir(&fixture.root)
            .unwrap()
            .filter_map(Result::ok)
            .find_map(|entry| {
                let repo = entry.path().join("treadle");
                fs::read(repo.join(".treadle/daemon.json"))
                    .ok()
                    .map(|bytes| (repo, serde_json::from_slice::<Value>(&bytes).unwrap()))
            });
        if let Some(marker) = marker {
            break marker;
        }
        assert!(
            fixture.child.try_wait().unwrap().is_none(),
            "{}",
            fs::read_to_string(fixture.root.join("app.log")).unwrap()
        );
        assert!(
            Instant::now() < deadline,
            "{}",
            fs::read_to_string(fixture.root.join("app.log")).unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    fixture.daemons.push(marker["pid"].as_u64().unwrap() as u32);
    let socket = marker["socket"].as_str().unwrap();
    assert!(socket.len() < 104);
    assert!(socket.starts_with(&format!("/tmp/treadle-{}-", unsafe { libc::geteuid() })));
    let run = |args: &[&str]| -> Output {
        let result = Command::new(&cli)
            .args(["--socket", socket])
            .args(args)
            .current_dir(&repo)
            .env_remove("TREADLE_TASK")
            .env_remove("TREADLE_WORKTREE")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {result:?}\n{}\n{}",
            fs::read_to_string(fixture.root.join("app.log")).unwrap_or_default(),
            fs::read_to_string(repo.parent().unwrap().join("treadle-daemon.log"))
                .unwrap_or_default()
        );
        result
    };
    run(&["status", "--json"]);
    let output = run(&["shell", "new", "workspace", "--title", "Review socket test"]);
    let id = String::from_utf8(output.stdout).unwrap();
    run(&["send", id.trim(), "printf '%s_%s\\n' REVIEW SOCKET_READY"]);
    run(&[
        "wait",
        id.trim(),
        "--text",
        "REVIEW_SOCKET_READY",
        "--timeout",
        "5",
    ]);
    let screen: Value =
        serde_json::from_slice(&run(&["peek", id.trim(), "--json"]).stdout).unwrap();
    assert!(
        screen["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line.as_str().unwrap().contains("REVIEW_SOCKET_READY"))
    );
    run(&["shell", "close", id.trim()]);
    fixture.stop();
    for pid in &fixture.daemons {
        assert_eq!(
            unsafe { libc::kill(*pid as i32, 0) },
            -1,
            "fixture daemon {pid} leaked"
        );
    }
}
