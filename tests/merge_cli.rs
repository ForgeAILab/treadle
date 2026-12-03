#![cfg(unix)]
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

mod support;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

#[test]
fn cancel_merge_uses_delete_and_conflicting_options_are_rejected() {
    use std::io::{Read, Write};
    let listener = support::Listener::bind().unwrap();
    let socket = listener.path();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut data = Vec::new();
        while !data.windows(4).any(|value| value == b"\r\n\r\n") {
            let mut buffer = [0; 1024];
            let n = stream.read(&mut buffer).unwrap();
            assert!(n > 0);
            data.extend_from_slice(&buffer[..n]);
        }
        assert!(String::from_utf8_lossy(&data).starts_with("DELETE /api/tasks/t1/merge HTTP/1.1"));
        let body = r#"{"stage":"cancelled"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let result = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["--socket", &socket, "merge", "--cancel", "t1"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("t1: merge cancelled"));
    server.join().unwrap();
    for args in [
        vec!["merge", "--cancel", "t1", "--status"],
        vec!["merge", "--cancel", "t1", "--keep"],
        vec!["merge", "t1", "--settle"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(args)
            .output()
            .unwrap();
        assert!(!result.status.success());
    }
}

#[test]
fn merge_settles_by_default_and_keep_opts_out_in_the_request() {
    use std::io::{Read, Write};
    for keep in [false, true] {
        let listener = support::Listener::bind().unwrap();
        let socket = listener.path();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buffer = [0; 1024];
                let n = stream.read(&mut buffer).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buffer[..n]);
                let Some(end) = bytes.windows(4).position(|value| value == b"\r\n\r\n") else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap();
                if bytes.len() < end + 4 + length {
                    continue;
                }
                assert!(headers.starts_with("POST /api/merges HTTP/1.1"));
                let body: Value =
                    serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                assert_eq!(
                    body,
                    json!({"tasks":["t1"],"settle":!keep,"when_ready":true})
                );
                break;
            }
            let body = r#"{"queue":[]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command.args(["--socket", &socket, "merge", "t1", "--when-ready"]);
        if keep {
            command.arg("--keep");
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        server.join().unwrap();
    }
}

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
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = support::cleanup_fixture(&self.root);
    }
}

fn git(path: &Path, args: &[&str], success: bool) -> String {
    let result = Command::new("git")
        .current_dir(path)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8_lossy(&result.stdout).trim().to_owned()
}

fn cli(path: &Path, _url: &str, args: &[&str], transcript: &mut String) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .current_dir(path)
        .args(args)
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .output()
        .unwrap();
    let command = args
        .iter()
        .map(|arg| {
            if arg
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "_./:=-".contains(ch))
            {
                (*arg).to_owned()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    transcript.push_str(&format!(
        "$ treadle {}\n{}{}[exit {}]\n\n",
        command,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
        result.status.code().unwrap_or(-1)
    ));
    assert!(result.status.success(), "{transcript}");
    result
}

async fn task(client: &reqwest::Client, url: &str, id: &str) -> Value {
    let state: Value = client
        .get(format!("{url}/api/state"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == id)
        .unwrap()
        .clone()
}

async fn wait_state(client: &reqwest::Client, url: &str, id: &str, expected: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let task = task(client, url, id).await;
            if task["merge"]["state"] == expected {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{id} did not reach {expected}"))
}

#[tokio::test]
async fn queued_conflicting_workspaces_resolve_and_land_with_a_cli_transcript() {
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "treadle-merge-fixture-{}-{}",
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
    git(&repo, &["init", "--quiet", "-b", "main"], true);
    git(&repo, &["config", "user.name", "Fixture"], true);
    git(
        &repo,
        &["config", "user.email", "fixture@example.invalid"],
        true,
    );
    git(&repo, &["config", "commit.gpgsign", "false"], true);
    std::fs::write(repo.join("feature.txt"), "base\n").unwrap();
    git(&repo, &["add", "feature.txt"], true);
    git(&repo, &["commit", "--quiet", "-m", "Base"], true);
    std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"], true);
    let mut records = Vec::new();
    for (id, title, side) in [
        ("t1", "First feature", "first side\n"),
        ("t2", "Second feature", "second side\n"),
        ("t3", "Overlapping feature", "third side\n"),
    ] {
        let path = repo.join(".treadle/worktrees").join(id);
        let branch = format!("treadle/{id}");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                &branch,
                path.to_str().unwrap(),
                &base,
            ],
            true,
        );
        support::create_fixture_dirs(path.join(".treadle")).unwrap();
        std::fs::write(
            path.join(".treadle/task.json"),
            json!({"task_id":id,"repo":repo}).to_string(),
        )
        .unwrap();
        std::fs::write(
            path.join(".treadle/TASK.md"),
            "Preserve both feature sides when resolving a conflict.\n",
        )
        .unwrap();
        std::fs::write(path.join("feature.txt"), side).unwrap();
        git(&path, &["add", "feature.txt"], true);
        git(&path, &["commit", "--quiet", "-m", title], true);
        records.push(json!({"id":id,"title":title,"module":"core","profile":"repair","prompt":"Preserve both feature sides","worktree":path,"branch":branch,"base_branch":"main","base_sha":base,"created_at":1,"dispatched_at":1,"steps":[{"id":"1","title":"Feature","status":"done","kind":"work","summary":"Feature implemented","verification":"fixture","note":null}]}));
    }
    std::fs::write(
        repo.join(".treadle/state.json"),
        json!({"next_task":3,"tasks":records}).to_string(),
    )
    .unwrap();
    std::fs::write(repo.join(".treadle/config.json"), json!({"profiles":{"repair":{"agent":"shell","args":["-c","printf resolver-ready; exec sleep 120"]}},"review":{"enabled":false},"hibernate":"off","merge":{"check":"printf 'checked\\n' >> .treadle/check-runs","resolve_timeout":600}}).to_string()).unwrap();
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
    let marker = repo.join(".treadle/daemon.json");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        assert!(
            fixture.daemon.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let marker: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
    let url = "http://localhost".to_string();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(marker["socket"].as_str().unwrap())
        .timeout(test_wait::LIMIT)
        .build()
        .unwrap();
    let one = repo.join(".treadle/worktrees/t1");
    let two = repo.join(".treadle/worktrees/t2");
    let mut transcript = String::from(
        "Three queued workspaces edit feature.txt differently; unrelated work can land during resolution.\n\n",
    );
    cli(&one, &url, &["check", "--list"], &mut transcript);
    cli(&one, &url, &["check", "--all"], &mut transcript);
    cli(
        &repo,
        &url,
        &["merge", "t1", "t2", "t3", "--when-ready", "--keep"],
        &mut transcript,
    );
    let conflict = wait_state(&client, &url, "t2", "conflicts").await;
    assert_eq!(task(&client, &url, "t1").await["merge"]["state"], "merged");
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "first side\n"
    );
    assert!(git(&repo, &["status", "--porcelain"], true).is_empty());
    assert!(git(&two, &["status", "--porcelain"], true).is_empty());
    assert_eq!(conflict["steps"][1]["kind"], "merge");
    assert!(
        conflict["steps"][1]["note"]
            .as_str()
            .unwrap()
            .contains("feature.txt")
    );
    let predicted = cli(&repo, &url, &["merge", "--status"], &mut transcript);
    assert!(
        String::from_utf8_lossy(&predicted.stdout).contains("predicted conflicts: feature.txt")
    );
    assert!(!String::from_utf8_lossy(&predicted.stdout).contains("held behind"));
    assert!(String::from_utf8_lossy(&predicted.stdout).contains("Queued #1"));
    let detailed = cli(
        &repo,
        &url,
        &["merge", "--status", "--json"],
        &mut transcript,
    );
    let detailed: Value = serde_json::from_slice(&detailed.stdout).unwrap();
    let mut position = 0;
    for item in detailed["queue"].as_array().unwrap() {
        if item["merge"]["position"].is_null() {
            assert!(item["position"].is_null());
            assert!(item["workspace_status"]["merge"]["position"].is_null());
        } else {
            position += 1;
            assert_eq!(item["position"], position);
            assert_eq!(item["merge"]["position"], position);
        }
        for reason in item["blockers"].as_array().unwrap() {
            let reason = reason.as_str().unwrap();
            assert!(!reason.contains("held behind") && !reason.contains("feature.txt"));
        }
    }
    assert_eq!(task(&client, &url, "t3").await["merge"]["state"], "queued");
    assert_eq!(
        task(&client, &url, "t3").await["steps"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "overlap must not start another worker round"
    );
    transcript.push_str(
        "Unrelated clean work lands while t2's head resolver is running; t3 keeps its queue number.\n\n",
    );
    let created = cli(
        &repo,
        &url,
        &[
            "task",
            "create",
            "Clean settlement",
            "--module",
            "core",
            "--step",
            "Clean feature",
        ],
        &mut transcript,
    );
    let id = String::from_utf8(created.stdout).unwrap().trim().to_owned();
    cli(
        &repo,
        &url,
        &["dispatch", &id, "--agent", "shell", "--", "-c", "exit 0"],
        &mut transcript,
    );
    tokio::time::timeout(test_wait::LIMIT, async {
        loop {
            if task(&client, &url, &id).await["activity_status"] == "exited" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let clean = repo.join(".treadle/worktrees").join(&id);
    std::fs::write(clean.join("clean.txt"), "clean feature\n").unwrap();
    git(&clean, &["add", "clean.txt"], true);
    git(&clean, &["commit", "--quiet", "-m", "Clean feature"], true);
    cli(
        &repo,
        &url,
        &["step", "done", "1", "--task", &id],
        &mut transcript,
    );
    let landed = cli(&repo, &url, &["merge", &id], &mut transcript);
    let landed = String::from_utf8_lossy(&landed.stdout);
    for stage in [
        "refuse:",
        "check:",
        "land:",
        "merged:",
        "settle: workspace settled",
    ] {
        assert!(landed.contains(stage), "{landed}");
    }
    assert_eq!(task(&client, &url, &id).await["settled"], true);
    assert!(repo.join("clean.txt").exists());

    assert_eq!(task(&client, &url, "t3").await["merge"]["state"], "queued");
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "first side\n"
    );
    cli(
        &repo,
        &url,
        &["step", "start", "2", "--task", "t2"],
        &mut transcript,
    );
    git(&two, &["merge", "--no-edit", "main"], false);
    std::fs::write(two.join("feature.txt"), "first side\nsecond side\n").unwrap();
    git(&two, &["add", "feature.txt"], true);
    git(
        &two,
        &["commit", "--quiet", "-m", "Resolve both features"],
        true,
    );
    transcript.push_str("$ worker: merge main, resolve feature.txt keeping both sides, commit\n[resolved in t2; main untouched]\n\n");
    cli(&two, &url, &["check"], &mut transcript);
    cli(
        &repo,
        &url,
        &[
            "step",
            "done",
            "2",
            "--task",
            "t2",
            "--summary",
            "Kept both feature sides",
            "--verify",
            "treadle check passed",
        ],
        &mut transcript,
    );
    let merged = wait_state(&client, &url, "t2", "merged").await;
    assert!(!merged["settled"].as_bool().unwrap());
    assert!(merged["review"].is_null());
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "first side\nsecond side\n"
    );
    assert_eq!(
        std::fs::read_to_string(one.join(".treadle/check-runs"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(two.join(".treadle/check-runs"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    cli(&repo, &url, &["merge", "--status"], &mut transcript);
    let report = cli(&repo, &url, &["workspace", "report", "t2"], &mut transcript);
    assert_eq!(
        serde_json::from_slice::<Value>(&report.stdout).unwrap()["merged"],
        true
    );
    transcript.push_str(&format!(
        "Main contains both sides. Merge commit: {}\n",
        merged["merge"]["commit"].as_str().unwrap()
    ));
    let transcript = transcript.replace(fixture.root.to_str().unwrap(), "$FIXTURE");
    if let Some(destination) = std::env::var_os("TREADLE_MERGE_TRANSCRIPT") {
        std::fs::write(destination, format!("{}\n", transcript.trim_end())).unwrap();
    }
    println!("{transcript}");
}

#[tokio::test]
async fn a_merge_whose_archive_step_fails_reports_it_exits_non_zero_and_settle_finishes_it() {
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "treadle-settle-archive-{}-{}",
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
    git(&repo, &["init", "--quiet", "-b", "main"], true);
    git(&repo, &["config", "user.name", "Fixture"], true);
    git(
        &repo,
        &["config", "user.email", "fixture@example.invalid"],
        true,
    );
    git(&repo, &["config", "commit.gpgsign", "false"], true);
    std::fs::write(repo.join("feature.txt"), "base\n").unwrap();
    git(&repo, &["add", "feature.txt"], true);
    git(&repo, &["commit", "--quiet", "-m", "Base"], true);
    std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"], true);
    let path = repo.join(".treadle/worktrees/t1");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "treadle/t1",
            path.to_str().unwrap(),
            &base,
        ],
        true,
    );
    std::fs::write(path.join("feature.txt"), "feature\n").unwrap();
    git(&path, &["add", "feature.txt"], true);
    git(&path, &["commit", "--quiet", "-m", "Feature"], true);
    let record = json!({"id":"t1","title":"Feature","module":"core","profile":"repair","prompt":"Feature","worktree":path,"branch":"treadle/t1","base_branch":"main","base_sha":base,"created_at":1,"dispatched_at":1,"steps":[{"id":"1","title":"Feature","status":"done","kind":"work","summary":"Feature implemented","verification":"fixture","note":null}]});
    std::fs::write(
        repo.join(".treadle/state.json"),
        json!({"next_task":1,"tasks":[record]}).to_string(),
    )
    .unwrap();
    std::fs::write(repo.join(".treadle/config.json"), json!({"profiles":{"repair":{"agent":"shell","args":["-c","exec sleep 120"]}},"review":{"enabled":false},"hibernate":"off","merge":{"check":"true"}}).to_string()).unwrap();
    // The archive stays readable, but writing a settled row fails.
    let archive = repo.join(".treadle/archive.db");
    let db = rusqlite::Connection::open(&archive).unwrap();
    db.execute_batch(
        "CREATE TABLE settled (
            id TEXT PRIMARY KEY, title TEXT NOT NULL, module TEXT NOT NULL,
            branch TEXT, merged_commit TEXT, settled_at INTEGER,
            added INTEGER NOT NULL, removed INTEGER NOT NULL, files INTEGER NOT NULL,
            workspace TEXT, review_of TEXT, summary TEXT NOT NULL, record BLOB NOT NULL
        );
        CREATE TABLE blobs (
            task_id TEXT NOT NULL REFERENCES settled(id) ON DELETE CASCADE,
            kind TEXT NOT NULL, name TEXT NOT NULL, data BLOB NOT NULL,
            PRIMARY KEY(task_id,kind,name)
        );
        CREATE TRIGGER refuse_settled BEFORE INSERT ON settled
        BEGIN SELECT RAISE(ABORT, 'archive refused'); END;",
    )
    .unwrap();
    drop(db);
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
    let marker = repo.join(".treadle/daemon.json");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        assert!(
            fixture.daemon.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_treadle"))
            .current_dir(&repo)
            .args(args)
            .env_remove("TREADLE_SOCKET")
            .env_remove("TREADLE_TASK")
            .env_remove("TREADLE_WORKTREE")
            .output()
            .unwrap()
    };
    let stored = |id: &str| {
        let state: Value =
            serde_json::from_slice(&std::fs::read(repo.join(".treadle/state.json")).unwrap())
                .unwrap();
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == id)
            .cloned()
    };

    let merged = run(&["merge", "t1"]);
    let stdout = String::from_utf8_lossy(&merged.stdout);
    let stderr = String::from_utf8_lossy(&merged.stderr);
    assert_ne!(merged.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("t1: merged:"), "{stdout}{stderr}");
    assert!(
        stdout.contains("t1: settle: workspace settled; archiving failed:"),
        "{stdout}{stderr}"
    );
    assert!(
        stderr.contains("t1: merged and settled; archiving failed:"),
        "{stdout}{stderr}"
    );
    assert!(stderr.contains("archive refused"), "{stderr}");
    assert!(
        stderr.contains("treadle: one or more merges stopped"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "feature\n"
    );
    assert!(stored("t1").is_some_and(|task| task["settled"] == true));

    rusqlite::Connection::open(&archive)
        .unwrap()
        .execute_batch("DROP TRIGGER refuse_settled;")
        .unwrap();
    let settled = run(&["settle", "t1"]);
    assert!(
        settled.status.success(),
        "{}",
        String::from_utf8_lossy(&settled.stderr)
    );
    assert!(stored("t1").is_none());
    let archived: u32 = rusqlite::Connection::open(&archive)
        .unwrap()
        .query_row("SELECT count(*) FROM settled WHERE id='t1'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(archived, 1);
}

#[tokio::test]
async fn a_dirty_default_checkout_reads_waiting_in_status_show_and_watch_then_lands_when_clean() {
    use std::io::BufRead;
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "treadle-merge-waiting-{}-{}",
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
    git(&repo, &["init", "--quiet", "-b", "main"], true);
    git(&repo, &["config", "user.name", "Fixture"], true);
    git(
        &repo,
        &["config", "user.email", "fixture@example.invalid"],
        true,
    );
    git(&repo, &["config", "commit.gpgsign", "false"], true);
    std::fs::write(repo.join("feature.txt"), "base\n").unwrap();
    std::fs::write(repo.join("notes.txt"), "base notes\n").unwrap();
    git(&repo, &["add", "feature.txt", "notes.txt"], true);
    git(&repo, &["commit", "--quiet", "-m", "Base"], true);
    std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"], true);
    let path = repo.join(".treadle/worktrees/t1");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "treadle/t1",
            path.to_str().unwrap(),
            &base,
        ],
        true,
    );
    std::fs::write(path.join("feature.txt"), "feature\n").unwrap();
    git(&path, &["add", "feature.txt"], true);
    git(&path, &["commit", "--quiet", "-m", "Feature"], true);
    let record = json!({"id":"t1","title":"Feature","module":"core","profile":"repair","prompt":"Feature","worktree":path,"branch":"treadle/t1","base_branch":"main","base_sha":base,"created_at":1,"dispatched_at":1,"steps":[{"id":"1","title":"Feature","status":"done","kind":"work","summary":"Feature implemented","verification":"fixture","note":null}]});
    std::fs::write(
        repo.join(".treadle/state.json"),
        json!({"next_task":1,"tasks":[record]}).to_string(),
    )
    .unwrap();
    std::fs::write(repo.join(".treadle/config.json"), json!({"profiles":{"repair":{"agent":"shell","args":["-c","exec sleep 120"]}},"review":{"enabled":false},"hibernate":"off","merge":{"check":"true"}}).to_string()).unwrap();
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
    let marker = repo.join(".treadle/daemon.json");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        assert!(
            fixture.daemon.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let marker: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(marker["socket"].as_str().unwrap())
        .timeout(test_wait::LIMIT)
        .build()
        .unwrap();
    let url = "http://localhost".to_string();
    let mut transcript =
        String::from("Default's checkout has an uncommitted notes.txt while t1 is queued.\n\n");

    let mut watch = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .current_dir(&repo)
        .args(["watch", "--interval", "1"])
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (sender, lines) = std::sync::mpsc::channel::<String>();
    let reader = std::io::BufReader::new(watch.stdout.take().unwrap());
    std::thread::spawn(move || {
        for line in reader.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let line = |timeout: Duration| lines.recv_timeout(timeout).ok();
    // Watch diffs against its first poll: a task created after it is reported
    // only once that baseline exists.
    tokio::time::timeout(test_wait::LIMIT, async {
        loop {
            cli(
                &repo,
                &url,
                &["task", "create", "--module", "core", "Marker"],
                &mut transcript,
            );
            if line(Duration::from_secs(3)).is_some_and(|line| line.ends_with("created  Marker")) {
                return;
            }
        }
    })
    .await
    .expect("watch reports a new task");

    std::fs::write(repo.join("notes.txt"), "Default's own edit\n").unwrap();
    let waiting = "Waiting: Default has uncommitted changes: notes.txt";
    cli(
        &repo,
        &url,
        &["merge", "t1", "--when-ready"],
        &mut transcript,
    );
    let shown = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let task = task(&client, &url, "t1").await;
            if task["workspace_status"]["name"] == "Waiting" {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("t1 reads Waiting");
    assert_eq!(
        shown["workspace_status"]["merge"]["detail"],
        "Default has uncommitted changes: notes.txt"
    );
    assert_eq!(
        shown["merge"]["blockers"],
        json!(["Default has uncommitted changes: notes.txt"])
    );
    assert!(shown["merge"]["blockers_at"].is_u64());
    assert_eq!(shown["merge"]["state"], "queued");

    let status = cli(&repo, &url, &["merge", "--status"], &mut transcript);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(status.contains(&format!("t1: {waiting}")), "{transcript}");
    let show = cli(&repo, &url, &["show", "t1"], &mut transcript);
    let show = String::from_utf8_lossy(&show.stdout);
    assert!(show.contains("Status: Waiting\n"), "{transcript}");
    assert!(
        show.contains("Detail: Default has uncommitted changes: notes.txt\n"),
        "{transcript}"
    );
    let t1 = |timeout: Duration| loop {
        match line(timeout) {
            Some(text) if text.starts_with("t1 ") => return Some(text),
            Some(_) => continue,
            None => return None,
        }
    };
    let mut seen = Vec::new();
    while !seen.iter().any(|line: &String| line.contains(waiting)) {
        seen.push(t1(test_wait::LIMIT).unwrap_or_else(|| panic!("watch printed {seen:?}")));
    }

    git(&repo, &["checkout", "--", "notes.txt"], true);
    wait_state(&client, &url, "t1", "merged").await;
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "feature\n"
    );
    let cleared = task(&client, &url, "t1").await;
    assert!(cleared["merge"]["blockers"].as_array().unwrap().is_empty());
    assert!(cleared["workspace_status"]["merge"]["detail"].is_null());
    let after = seen.len();
    seen.push(t1(test_wait::LIMIT).unwrap_or_else(|| panic!("watch printed {seen:?}")));
    while let Some(next) = t1(Duration::from_millis(2500)) {
        seen.push(next);
    }
    let _ = watch.kill();
    let _ = watch.wait();
    transcript.push_str(&format!(
        "$ treadle watch (t1 lines)\n{}\n",
        seen.join("\n")
    ));
    assert_eq!(
        seen.iter().filter(|line| line.contains("Waiting")).count(),
        1,
        "{transcript}"
    );
    assert_eq!(seen[after - 1], format!("t1 {waiting}"), "{transcript}");
    assert!(
        seen[after..]
            .iter()
            .all(|line| line.starts_with("t1 ") && line.len() > "t1 ".len()),
        "{transcript}"
    );
    let status = cli(&repo, &url, &["merge", "--status"], &mut transcript);
    assert!(!String::from_utf8_lossy(&status.stdout).contains("Waiting"));
    drop(fixture);
    println!("{transcript}");
}

#[tokio::test]
async fn a_failed_landing_check_reports_the_repair_wait_and_lands_after_the_repair() {
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "treadle-merge-repair-{}-{}",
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
    git(&repo, &["init", "--quiet", "-b", "main"], true);
    git(&repo, &["config", "user.name", "Fixture"], true);
    git(
        &repo,
        &["config", "user.email", "fixture@example.invalid"],
        true,
    );
    git(&repo, &["config", "commit.gpgsign", "false"], true);
    std::fs::write(repo.join("feature.txt"), "base\n").unwrap();
    git(&repo, &["add", "feature.txt"], true);
    git(&repo, &["commit", "--quiet", "-m", "Base"], true);
    std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"], true);
    let mut records = Vec::new();
    for (id, file) in [("t1", "feature.txt"), ("t2", "other.txt")] {
        let path = repo.join(".treadle/worktrees").join(id);
        let branch = format!("treadle/{id}");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                &branch,
                path.to_str().unwrap(),
                &base,
            ],
            true,
        );
        support::create_fixture_dirs(path.join(".treadle")).unwrap();
        std::fs::write(
            path.join(".treadle/task.json"),
            json!({"task_id":id,"repo":repo}).to_string(),
        )
        .unwrap();
        std::fs::write(path.join(file), "feature\n").unwrap();
        git(&path, &["add", file], true);
        git(&path, &["commit", "--quiet", "-m", "Feature"], true);
        records.push(json!({"id":id,"title":"Feature","module":"core","profile":"repair","prompt":"Feature","worktree":path,"branch":branch,"base_branch":"main","base_sha":base,"created_at":1,"dispatched_at":1,"steps":[{"id":"1","title":"Feature","status":"done","kind":"work","summary":"Feature implemented","verification":"fixture","note":null}]}));
    }
    // t2 already used its repair round: its Fix checks step is done and the
    // merge record still says check_failed from the earlier run.
    let repaired = &mut records[1];
    repaired["steps"].as_array_mut().unwrap().push(json!({"id":"2","title":"Fix checks","status":"done","kind":"merge","summary":"Tried","verification":"fixture","note":null}));
    repaired["prepared_steps"] = json!(2);
    repaired["last_step_kind"] = json!("merge");
    repaired["merge"] = json!({"state":"check_failed","stage":"resolved","resolve_step":"2","resolve_bases":[base]});
    let path = repo.join(".treadle/worktrees/t1");
    std::fs::write(
        repo.join(".treadle/state.json"),
        json!({"next_task":2,"tasks":records}).to_string(),
    )
    .unwrap();
    // The landing check fails until the repair creates `fixed`.
    let fixed = root.join("fixed");
    let check = format!(
        "test -e '{}' || {{ echo still-broken; exit 1; }}",
        fixed.display()
    );
    std::fs::write(repo.join(".treadle/config.json"), json!({"profiles":{"repair":{"agent":"shell","args":["-c","printf resolver-ready; exec sleep 120"]}},"review":{"enabled":false},"hibernate":"off","recovery":{"check_main_on_failure":false},"merge":{"check":check,"resolve_timeout":600}}).to_string()).unwrap();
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
    let marker = repo.join(".treadle/daemon.json");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        assert!(
            fixture.daemon.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(fixture.root.join("daemon.log")).unwrap()
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let marker: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
    let url = "http://localhost".to_string();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(marker["socket"].as_str().unwrap())
        .timeout(test_wait::LIMIT)
        .build()
        .unwrap();
    let mut transcript = String::new();
    let held = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .current_dir(&repo)
        .args(["merge", "t2", "--keep"])
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&held.stdout);
    let stderr = String::from_utf8_lossy(&held.stderr);
    assert_ne!(held.status.code(), Some(0), "{stdout}{stderr}");
    assert!(
        stdout.starts_with("t2: waiting for the repair step\n"),
        "{stdout}{stderr}"
    );
    assert!(
        !stdout.lines().any(|line| line == "t2: Checks failed"),
        "{stdout}{stderr}"
    );
    assert!(
        stderr.contains("t2: Checks failed after resolution"),
        "{stdout}{stderr}"
    );
    assert_eq!(task(&client, &url, "t2").await["merge"]["held"], true);
    let stopped = cli(&repo, &url, &["merge", "t1", "--keep"], &mut transcript);
    let stdout = String::from_utf8_lossy(&stopped.stdout);
    assert!(
        stdout.contains("t1: waiting for the repair step"),
        "{transcript}"
    );
    assert!(
        !stdout.lines().any(|line| line == "t1: Checks failed"),
        "{transcript}"
    );
    let repairing = task(&client, &url, "t1").await;
    assert_eq!(repairing["steps"][1]["title"], "Fix checks", "{transcript}");
    assert_eq!(repairing["merge"]["state"], "check_failed");
    std::fs::write(&fixed, "").unwrap();
    cli(&path, &url, &["check"], &mut transcript);
    cli(
        &repo,
        &url,
        &[
            "step",
            "done",
            "2",
            "--task",
            "t1",
            "--summary",
            "Fixed the check",
            "--verify",
            "treadle check passed",
        ],
        &mut transcript,
    );
    // No second merge command: the queue takes the repaired item back.
    wait_state(&client, &url, "t1", "merged").await;
    assert_eq!(
        std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
        "feature\n"
    );
    drop(fixture);
    println!("{transcript}");
}

#[tokio::test]
async fn one_item_error_stays_visible_while_other_queued_work_lands() {
    use std::io::BufRead;
    let root = std::path::PathBuf::from("/tmp").join(format!(
        "treadle-merge-stopped-{}-{}",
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
    git(&repo, &["init", "--quiet", "-b", "main"], true);
    git(&repo, &["config", "user.name", "Fixture"], true);
    git(
        &repo,
        &["config", "user.email", "fixture@example.invalid"],
        true,
    );
    git(&repo, &["config", "commit.gpgsign", "false"], true);
    std::fs::write(repo.join("base.txt"), "base\n").unwrap();
    git(&repo, &["add", "base.txt"], true);
    git(&repo, &["commit", "--quiet", "-m", "Base"], true);
    std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
    let base = git(&repo, &["rev-parse", "HEAD"], true);
    let mut records = Vec::new();
    for id in ["t1", "t2"] {
        let path = repo.join(".treadle/worktrees").join(id);
        let branch = format!("treadle/{id}");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                &branch,
                path.to_str().unwrap(),
                &base,
            ],
            true,
        );
        std::fs::write(path.join(format!("{id}.txt")), "feature\n").unwrap();
        git(&path, &["add", "."], true);
        git(&path, &["commit", "--quiet", "-m", "Feature"], true);
        records.push(json!({"id":id,"title":"Feature","module":"core","profile":"repair","prompt":"Feature","worktree":path,"branch":branch,"base_branch":"main","base_sha":base,"created_at":1,"dispatched_at":1,"steps":[{"id":"1","title":"Feature","status":"done","kind":"work","summary":"Feature implemented","verification":"fixture","note":null}]}));
    }
    std::fs::write(
        repo.join(".treadle/state.json"),
        json!({"next_task":2,"tasks":records}).to_string(),
    )
    .unwrap();
    std::fs::write(repo.join(".treadle/config.json"), json!({"profiles":{"repair":{"agent":"shell","args":["-c","exec sleep 120"]}},"review":{"enabled":false},"hibernate":"off","merge":{"check":"true"}}).to_string()).unwrap();
    let log = root.join("daemon.log");
    let file = std::fs::File::create(&log).unwrap();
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
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .spawn()
        .unwrap();
    let mut fixture = Fixture { root, daemon };
    let marker = repo.join(".treadle/daemon.json");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        assert!(
            fixture.daemon.try_wait().unwrap().is_none(),
            "{}",
            std::fs::read_to_string(&log).unwrap()
        );
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let marker: Value = serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "X-Treadle-Project",
        marker["project"].as_str().unwrap().parse().unwrap(),
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .unix_socket(marker["socket"].as_str().unwrap())
        .timeout(test_wait::LIMIT)
        .build()
        .unwrap();
    let url = "http://localhost".to_string();
    let mut transcript = String::from(
        "t2's worktree is moved away; its own error remains visible while t1 lands.\n\n",
    );
    let broken = repo.join(".treadle/worktrees/t2");
    let away = broken.with_extension("away");
    std::fs::rename(&broken, &away).unwrap();
    cli(
        &repo,
        &url,
        &["merge", "t2", "--when-ready"],
        &mut transcript,
    );
    let mut waiting = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .current_dir(&repo)
        .args(["merge", "t1"])
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (sender, lines) = std::sync::mpsc::channel::<String>();
    let reader = std::io::BufReader::new(waiting.stdout.take().unwrap());
    std::thread::spawn(move || {
        for line in reader.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut printed = Vec::new();
    while !printed
        .iter()
        .any(|line: &String| line.starts_with("t1: merged:"))
    {
        printed.push(
            lines
                .recv_timeout(test_wait::LIMIT)
                .unwrap_or_else(|_| panic!("treadle merge t1 printed {printed:?}")),
        );
    }
    let merged = wait_state(&client, &url, "t1", "merged").await;
    assert_ne!(merged["workspace_status"]["key"], "queue_stopped");
    assert_ne!(merged["workspace_status"]["merge"]["key"], "queue_stopped");
    let failed = task(&client, &url, "t2").await;
    let error = failed["merge"]["error"]
        .as_str()
        .expect("t2 retains its own git error");
    assert!(!error.is_empty());
    assert_ne!(failed["workspace_status"]["key"], "queue_stopped");
    assert_ne!(failed["workspace_status"]["merge"]["key"], "queue_stopped");
    let detail = failed["workspace_status"]["merge"]["detail"]
        .as_str()
        .unwrap();
    assert_eq!(detail, error);
    assert!(!detail.contains('\n'), "{failed}");
    let status = cli(&repo, &url, &["merge", "--status"], &mut transcript);
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(status.contains("t2: Waiting:"), "{transcript}");
    assert!(status.contains(error), "{transcript}");
    assert!(!status.contains("Merge queue stopped"), "{transcript}");
    let logged = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        logged.matches("treadle: merge queue:").count(),
        0,
        "{logged}"
    );

    std::fs::rename(&away, &broken).unwrap();
    let recovered = wait_state(&client, &url, "t2", "merged").await;
    assert!(recovered["merge"]["error"].is_null(), "{recovered}");
    assert_ne!(recovered["workspace_status"]["key"], "queue_stopped");
    assert_ne!(
        recovered["workspace_status"]["merge"]["key"],
        "queue_stopped"
    );
    let finished = waiting.wait_with_output().unwrap();
    assert!(
        finished.status.success(),
        "{}",
        String::from_utf8_lossy(&finished.stderr)
    );
    printed.extend(lines.try_iter());
    transcript.push_str(&format!("$ treadle merge t1\n{}\n\n", printed.join("\n")));
    assert!(
        !printed
            .iter()
            .any(|line| line.contains("Merge queue stopped")),
        "{transcript}"
    );
    let status = cli(&repo, &url, &["merge", "--status"], &mut transcript);
    assert!(!String::from_utf8_lossy(&status.stdout).contains("Merge queue stopped"));
    drop(fixture);
    println!("{transcript}");
}
