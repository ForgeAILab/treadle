#![cfg(unix)]
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

struct Fixture {
    root: PathBuf,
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
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = support::cleanup_fixture(&self.root);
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

/// Runs the CLI where a worker would and returns (stdout, stderr); it must succeed.
fn treadle(path: &Path, args: &[&str]) -> (String, String) {
    let result = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .current_dir(path)
        .args(args)
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&result.stderr).into_owned();
    assert!(
        result.status.success(),
        "treadle {}:\n{stdout}{stderr}",
        args.join(" ")
    );
    (stdout, stderr)
}

fn lines(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

fn configure(repo: &Path, check: Value) {
    std::fs::write(
        repo.join(".treadle/config.json"),
        json!({
            "profiles": {"sh": {"agent": "shell", "args": ["-c", "exec sleep 120"]}},
            "review": {"enabled": false},
            "hibernate": "off",
            "merge": {"check": check},
        })
        .to_string(),
    )
    .unwrap();
}

fn start() -> (Fixture, PathBuf, PathBuf) {
    let root = PathBuf::from("/tmp").join(format!(
        "treadle-check-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let repo = root.join("project");
    let home = root.join("home");
    support::create_fixture_dirs(repo.join(".treadle")).unwrap();
    support::create_fixture_dirs(&home).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    git(&repo, &["config", "user.name", "Fixture"]);
    git(&repo, &["config", "user.email", "fixture@example.invalid"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    commit(&repo, "README.txt");
    std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let worktree = repo.join(".treadle/worktrees/t1");
    git(
        &repo,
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
    for file in ["src/a.rs", "src/b.rs", "src/c.rs"] {
        commit(&worktree, file);
    }
    let tasks = json!([
        {"id": "t1", "title": "Scoped work", "module": "core", "profile": "sh",
         "prompt": "Work", "worktree": worktree, "branch": "treadle/t1",
         "base_branch": "main", "base_sha": base, "created_at": 1, "dispatched_at": 1,
         "steps": [{"id": "1", "title": "Work", "status": "in_progress", "kind": "work"}]},
        {"id": "t2", "title": "Relies on checks", "module": "core", "profile": "sh",
         "prompt": "Run treadle check once, at the last step.", "created_at": 1,
         "steps": [{"id": "1", "title": "Work", "status": "pending", "kind": "work"}]},
        {"id": "t3", "title": "No checks named", "module": "core", "profile": "sh",
         "prompt": "Edit the readme.", "created_at": 1,
         "steps": [{"id": "1", "title": "Work", "status": "pending", "kind": "work"}]},
    ]);
    std::fs::write(
        repo.join(".treadle/state.json"),
        json!({"next_task": 4, "tasks": tasks}).to_string(),
    )
    .unwrap();
    configure(
        &repo,
        json!([
            {"paths": ["src/**"], "run": "echo full >> .treadle/full-runs",
             "focused": "echo focused >> .treadle/focused-runs"},
            {"paths": ["app/**"], "run": "true"},
            {"paths": ["docs/**"], "run": "true"},
        ]),
    );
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
    let mut fixture = Fixture { root, daemon };
    let deadline = test_wait::deadline();
    while !repo.join(".treadle/daemon.json").exists() {
        assert!(
            fixture.daemon.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
        );
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (fixture, repo, worktree)
}

#[test]
fn check_says_what_runs_reuses_a_passed_tree_hints_focused_and_warns_without_checks() {
    let (_fixture, repo, worktree) = start();
    let full = worktree.join(".treadle/full-runs");
    let focused = worktree.join(".treadle/focused-runs");
    let selected = "1 of 3 checks: src/** (src/a.rs and 2 more changed)";

    let (out, _) = treadle(&worktree, &["check", "--list"]);
    assert_eq!(
        out,
        format!("Would run {selected}\necho full >> .treadle/full-runs\n")
    );

    let (out, _) = treadle(&worktree, &["check"]);
    assert!(out.starts_with(&format!("Running {selected}\n")), "{out}");
    assert!(
        out.contains("pass: echo full >> .treadle/full-runs\n"),
        "{out}"
    );
    assert!(!out.contains("--focused"), "first run has no hint: {out}");
    assert_eq!(lines(&full), 1);

    let tree = git(&worktree, &["rev-parse", "HEAD^{tree}"]);
    let (out, _) = treadle(&worktree, &["check"]);
    let prefix = "reused pass from ";
    assert!(out.starts_with(prefix), "{out}");
    assert!(
        out.ends_with(&format!(" ago (tree {})\n", &tree[..7])),
        "{out}"
    );
    assert_eq!(out.lines().count(), 1, "{out}");
    assert_eq!(lines(&full), 1, "a reused pass runs nothing");

    commit(&worktree, "src/d.rs");
    let (out, _) = treadle(&worktree, &["check"]);
    let mut printed = out.lines();
    assert_eq!(
        printed.next(),
        Some("Running 1 of 3 checks: src/** (src/a.rs and 3 more changed)")
    );
    assert!(
        printed
            .next()
            .is_some_and(|line| line.contains("use treadle check --focused for the inner loop")),
        "{out}"
    );
    assert_eq!(lines(&full), 2);

    let (out, _) = treadle(&worktree, &["check", "--focused"]);
    assert!(
        out.starts_with("Running 1 of 3 checks: src/** (src/a.rs and 3 more changed)\n"),
        "{out}"
    );
    assert!(
        out.contains("pass: echo focused >> .treadle/focused-runs\n"),
        "{out}"
    );
    assert!(out.ends_with("focused (not a landing proof)\n"), "{out}");
    assert!(!out.contains("--focused for the inner loop"), "{out}");
    assert_eq!((lines(&full), lines(&focused)), (2, 1));
    let (out, _) = treadle(&worktree, &["check"]);
    assert!(
        out.starts_with(prefix),
        "a focused run leaves the full pass reusable: {out}"
    );

    configure(&repo, Value::Null);
    let message = "No merge checks are configured for this project; nothing ran. Add merge.check to .treadle/config.json.\n";
    let (out, _) = treadle(&worktree, &["check"]);
    assert_eq!(out, message);
    assert_eq!(lines(&full), 2);

    let warning = "warning: No merge checks are configured for this project, but t2's spec mentions treadle check. Add merge.check to .treadle/config.json.";
    let (_, err) = treadle(&repo, &["dispatch", "t2", "--skip-setup"]);
    assert_eq!(err.matches(warning).count(), 1, "{err}");
    let (_, err) = treadle(&repo, &["dispatch", "t3", "--skip-setup"]);
    assert!(!err.contains("No merge checks"), "{err}");
}

#[allow(dead_code)]
mod support;
