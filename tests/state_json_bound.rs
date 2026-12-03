#![cfg(unix)]
//! `state.json` stays bounded: settled check reports and attention leave it,
//! and a live agent's time accounting does not rewrite it for nothing.
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Fixture {
    root: PathBuf,
    repo: PathBuf,
    daemon: Child,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.daemon.id() as i32, libc::SIGTERM);
        }
        let deadline = test_wait::deadline();
        while self.daemon.try_wait().is_ok_and(|result| result.is_none())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = support::cleanup_fixture(&self.root);
    }
}

impl Fixture {
    /// Starts a daemon on a git repo whose `state.json` is `seed(.treadle)`.
    fn start(name: &str, seed: impl FnOnce(&Path) -> Value) -> Self {
        // The daemon canonicalizes its repo, and report logs must name the same path.
        let root = std::fs::canonicalize("/tmp").unwrap().join(format!(
            "treadle-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = root.join("project");
        let home = root.join("home");
        let dot = repo.join(".treadle");
        support::create_fixture_dirs(dot.join("merges")).unwrap();
        support::create_fixture_dirs(&home).unwrap();
        git(&repo, &["init", "--quiet", "-b", "main"]);
        git(&repo, &["config", "user.name", "Fixture"]);
        git(&repo, &["config", "user.email", "fixture@example.invalid"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        commit(&repo, "README.txt");
        std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
        // The seed is pretty-printed, the way the daemon wrote it before compact JSON.
        std::fs::write(
            dot.join("state.json"),
            serde_json::to_vec_pretty(&seed(&dot)).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dot.join("config.json"),
            json!({
                "profiles": {"sh": {"agent": "shell", "args": ["-c", "exec sleep 600"]}},
                "review": {"enabled": false},
                "hibernate": "off",
                "merge": {"check": "true"},
            })
            .to_string(),
        )
        .unwrap();
        let log = std::fs::File::create(root.join("daemon.log")).unwrap();
        let daemon = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args([
                "server",
                "--no-lease",
                "--no-root",
                "--no-restore",
                "--repo",
            ])
            .arg(&repo)
            .env("HOME", &home)
            .env("TREADLE_HOME", home.join(".treadle"))
            .env("TREADLE_FIXTURE_RUN", "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let mut fixture = Fixture { root, repo, daemon };
        let deadline = test_wait::deadline();
        while !fixture.dot().join("daemon.json").exists() {
            assert!(
                fixture.daemon.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
            );
            assert!(Instant::now() < deadline, "daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        fixture
    }

    fn dot(&self) -> PathBuf {
        self.repo.join(".treadle")
    }

    fn state_file(&self) -> PathBuf {
        self.dot().join("state.json")
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.state_file()).unwrap()).unwrap()
    }

    fn task(&self, id: &str) -> Option<Value> {
        self.state()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == id)
            .cloned()
    }
}

fn git(path: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8_lossy(&result.stdout).trim().to_owned()
}

fn commit(path: &Path, file: &str) {
    support::create_fixture_dirs(path.join(file).parent().unwrap()).unwrap();
    std::fs::write(path.join(file), format!("{file}\n")).unwrap();
    git(path, &["add", file]);
    git(path, &["commit", "--quiet", "-m", file]);
}

/// Runs the CLI in `path`; it must succeed.
fn treadle(path: &Path, args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .current_dir(path)
        .args(args)
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
    assert!(
        result.status.success(),
        "treadle {}:\n{stdout}{}",
        args.join(" "),
        String::from_utf8_lossy(&result.stderr)
    );
    stdout
}

/// A check report shaped like the daemon's: two commands and an output tail.
fn report(dot: &Path, task: &str, number: usize, at: u64) -> Value {
    let tail = format!("test result: ok. {number} passed; 0 failed\n").repeat(8);
    json!({
        "tree": format!("{number:040x}"),
        "reusable": true,
        "result": "passed",
        "entries": [
            {"command": "cargo test --workspace", "passed": true, "at": at, "tail": tail, "stopped": false},
            {"command": "cargo clippy -- -D warnings", "passed": true, "at": at + 1, "tail": "", "stopped": false},
        ],
        "log": dot.join("merges").join(format!("{task}-{number}.log")),
    })
}

fn settled_task(id: &str) -> Value {
    json!({
        "id": id, "title": format!("Task {id}"), "module": "core", "profile": "sh",
        "prompt": "Work", "created_at": 1, "dispatched_at": 1, "settled": true, "settled_at": 2,
        "steps": [{"id": "1", "title": "Work", "status": "done", "kind": "work",
                   "summary": "Done", "verification": "fixture"}],
    })
}

fn total_time(task: &Value) -> u64 {
    [
        "working_ms",
        "waiting_ms",
        "idle_ms",
        "stuck_ms",
        "hibernated_ms",
    ]
    .iter()
    .map(|field| task["time"][field].as_u64().unwrap_or(0))
    .sum()
}

#[test]
fn archiving_874_check_reports_and_366_attention_entries_shrinks_state_json() {
    let fixture = Fixture::start("state-bytes", |dot| {
        let attention: serde_json::Map<String, Value> = (1..=366)
            .map(|n| {
                let identity = format!("finished:{n:064x}");
                (
                    format!("t{n}"),
                    json!({"identity": identity, "seen": identity, "since": 1, "seen_at": 2}),
                )
            })
            .collect();
        json!({
            "next_task": 367,
            "tasks": (1..=366).map(|n| settled_task(&format!("t{n}"))).collect::<Vec<_>>(),
            "attention": attention,
            "checks": (1..=874).map(|n| report(dot, "t1", n, 1_000 + n as u64)).collect::<Vec<_>>(),
        })
    });
    let before = std::fs::metadata(fixture.state_file()).unwrap().len();
    treadle(&fixture.repo, &["archive", "--apply"]);
    let after = std::fs::metadata(fixture.state_file()).unwrap().len();
    let state = fixture.state();
    let checks = state["checks"].as_array().map_or(0, Vec::len);
    let attention = state["attention"].as_object().map_or(0, |map| map.len());
    eprintln!(
        "state.json: {before} bytes before archiving, {after} after; {checks} checks and {attention} attention entries remain"
    );
    assert!(state["tasks"].as_array().unwrap().is_empty());
    assert_eq!(checks, 0, "archived check reports leave state.json");
    assert_eq!(
        attention, 0,
        "archived tasks' attention entries are dropped"
    );
    assert_eq!(archived_checks(&fixture.dot(), "t1"), 874);
    let text = std::fs::read(fixture.state_file()).unwrap();
    assert!(!text.contains(&b'\n'), "state.json is compact JSON");
    assert!(after * 10 < before, "{before} -> {after} bytes");
}

fn archived_checks(dot: &Path, task: &str) -> u32 {
    rusqlite::Connection::open(dot.join("archive.db"))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM checks WHERE task_id=?",
            [task],
            |row| row.get(0),
        )
        .unwrap()
}

fn client(fixture: &Fixture) -> reqwest::Client {
    let marker: Value =
        serde_json::from_slice(&std::fs::read(fixture.dot().join("daemon.json")).unwrap()).unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(marker["socket"].as_str().unwrap())
        .timeout(test_wait::LIMIT)
        .build()
        .unwrap()
}

/// The check logs `/api/tasks/<id>/events` (the Check tab and away summary) shows.
async fn event_logs(fixture: &Fixture, id: &str) -> std::collections::BTreeSet<String> {
    let events: Value = client(fixture)
        .get(format!("http://localhost/api/tasks/{id}/events?since=0"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "check")
        .filter_map(|event| event["target"]["log"].as_str())
        .map(|log| {
            Path::new(log)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn memory_logs(fixture: &Fixture) -> Vec<String> {
    fixture.state()["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|report| {
            Path::new(report["log"].as_str().unwrap())
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[tokio::test]
async fn a_round_dropped_from_memory_reads_back_for_a_live_and_a_settled_task() {
    let fixture = Fixture::start("state-rounds", |dot| {
        let repo = dot.parent().unwrap();
        let base = git(repo, &["rev-parse", "HEAD"]);
        let worktree = dot.join("worktrees/t1");
        git(
            repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "treadle/t1",
                worktree.to_str().unwrap(),
                &base,
            ],
        );
        support::create_fixture_dirs(worktree.join(".treadle")).unwrap();
        std::fs::write(
            worktree.join(".treadle/task.json"),
            json!({"task_id": "t1", "repo": repo}).to_string(),
        )
        .unwrap();
        commit(&worktree, "src/a.rs");
        json!({
            "next_task": 2,
            "tasks": [{
                "id": "t1", "title": "Live", "module": "core", "profile": "sh", "prompt": "Work",
                "worktree": worktree, "branch": "treadle/t1", "base_branch": "main",
                "base_sha": base, "created_at": 1, "dispatched_at": 1,
                "steps": [{"id": "1", "title": "Work", "status": "in_progress", "kind": "work"}],
            }],
            "checks": (1..=20).map(|n| report(dot, "t1", n, 1_000 + n as u64)).collect::<Vec<_>>(),
        })
    });
    let all: std::collections::BTreeSet<String> = (1..=21).map(|n| format!("t1-{n}.log")).collect();
    // The 21st round pushes the first one out of memory.
    treadle(&fixture.dot().join("worktrees/t1"), &["check"]);
    let kept = memory_logs(&fixture);
    assert_eq!(kept.len(), 20, "{kept:?}");
    assert!(!kept.contains(&"t1-1.log".to_string()), "{kept:?}");
    assert_eq!(kept.last().map(String::as_str), Some("t1-21.log"));
    assert_eq!(archived_checks(&fixture.dot(), "t1"), 1);
    assert_eq!(event_logs(&fixture, "t1").await, all);

    treadle(&fixture.repo, &["settle", "t1"]);
    assert!(fixture.task("t1").is_none());
    assert!(memory_logs(&fixture).is_empty());
    assert_eq!(archived_checks(&fixture.dot(), "t1"), 21);
    assert_eq!(event_logs(&fixture, "t1").await, all);
}

#[test]
fn one_live_agent_over_100_ticks_writes_state_json_only_for_changes() {
    let fixture = Fixture::start("state-writes", |_| {
        json!({"next_task": 2, "tasks": [{
            "id": "t1", "title": "Live", "module": "core", "profile": "sh",
            "prompt": "Work", "created_at": 1,
            "steps": [{"id": "1", "title": "Work", "status": "pending", "kind": "work"}],
        }]})
    });
    treadle(&fixture.repo, &["dispatch", "t1"]);
    test_wait::until("t1 to start", || {
        fixture
            .task("t1")
            .filter(|task| task["started_at"].is_u64())
            .map(|_| ())
    });
    // `account_time` runs every 10 ticks and adds 5 s per live agent, so 50 s
    // of accounted time is 100 ticks whatever the machine's speed.
    let stamp = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.len()))
    };
    let start = total_time(&fixture.task("t1").unwrap());
    let mut last = stamp(&fixture.state_file());
    let mut writes = 0;
    // A hang guard, not a time budget: 100 ticks take about 50 s.
    let deadline = Instant::now() + Duration::from_secs(300);
    let bytes = loop {
        let current = stamp(&fixture.state_file());
        if let Some(written) = current.filter(|_| current != last) {
            writes += 1;
            last = current;
            let accounted = fixture.task("t1").map_or(start, |task| total_time(&task)) - start;
            if accounted >= 50_000 {
                break written.3;
            }
        }
        assert!(
            Instant::now() < deadline,
            "100 ticks did not finish: {writes} writes"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    eprintln!(
        "state.json: {writes} writes over 100 ticks with one live agent; last write {bytes} bytes"
    );
    // Each of the 10 samples adds live time, which is a change; little else writes.
    assert!(writes <= 15, "{writes} writes over 100 ticks");
    assert!(
        !std::fs::read(fixture.state_file())
            .unwrap()
            .contains(&b'\n'),
        "state.json is compact JSON"
    );
    treadle(&fixture.repo, &["kill", "t1"]);
}

#[allow(dead_code)]
mod support;
