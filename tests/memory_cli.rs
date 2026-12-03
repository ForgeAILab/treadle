use serde_json::json;
use std::process::Command;

#[test]
fn offline_search_uses_only_the_mirrored_index_and_writes_queue_locally() {
    let path = std::env::temp_dir().join(format!("tr-memory-cli-{}", std::process::id()));
    let _cleanup = support::FixtureRoot::new(path.clone()).unwrap();
    let dot = path.join(".treadle");
    support::create_fixture_dirs(dot.join("memory")).unwrap();
    std::fs::write(
        dot.join("task.json"),
        json!({"task_id":"t1", "repo":"/unreachable"}).to_string(),
    )
    .unwrap();
    let note = |id, scope, kind| {
        json!({
            "id":id, "scope":scope, "kind":kind, "area":"general", "title":"Zig from brew",
            "author":"user", "created":1, "updated":1, "status":"active", "body":"Use this compiler"
        })
    };
    std::fs::write(dot.join("memory/index.json"), json!({"notes":[note("m1","project","fact"),note("u1","user","environment")], "tokens":{"zig":[0,1], "brew":[0,1]}}).to_string()).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_treadle"))
            .current_dir(&path)
            .env("TREADLE_SOCKET", "/tmp/tr-memory-missing.sock")
            .env_remove("TREADLE_TASK")
            .args(args)
            .output()
            .unwrap()
    };
    let search = run(&["memory", "search", "zig", "--scope", "user"]);
    assert!(
        search.status.success(),
        "{}",
        String::from_utf8_lossy(&search.stderr)
    );
    let output = String::from_utf8(search.stdout).unwrap();
    assert!(output.contains("u1 · user"));
    assert!(!output.contains("m1"));
    assert!(!dot.join("memory/u1.md").exists());
    let add = run(&[
        "memory",
        "add",
        "--kind",
        "fact",
        "--title",
        "Learned fact",
        "--body",
        "Literal body",
    ]);
    assert!(add.status.success());
    let event: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(dot.join("events.jsonl"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert_eq!(event["type"], "memory");
    assert_eq!(event["write"]["action"], "add");
    for (args, action) in [
        (
            vec!["memory", "edit", "m1", "--body", "Corrected fact"],
            "edit",
        ),
        (vec!["memory", "retire", "m1"], "retire"),
        (
            vec!["memory", "promote", "m1", "--to", "AGENTS.md"],
            "promote",
        ),
    ] {
        let output = run(&args);
        assert!(output.status.success());
        let events = std::fs::read_to_string(dot.join("events.jsonl")).unwrap();
        let event: serde_json::Value =
            serde_json::from_str(events.lines().last().unwrap()).unwrap();
        assert_eq!(event["write"]["action"], action);
    }
    assert!(!dot.join("memory/log.jsonl").exists());
    support::cleanup_fixture(&path).unwrap();
}
#[test]
fn main_checkout_memory_writes_post_to_the_api_instead_of_an_unread_events_file() {
    use serde_json::Value;
    use std::io::{Read, Write};
    let path = std::env::temp_dir().join(format!("tr-memory-main-{}", std::process::id()));
    let _cleanup = support::FixtureRoot::new(path.clone()).unwrap();
    let dot = path.join(".treadle");
    support::create_fixture_dirs(&dot).unwrap();
    std::fs::write(
        dot.join("task.json"),
        json!({"task_id":"root", "repo":path}).to_string(),
    )
    .unwrap();
    for with_root_env in [false, true] {
        for (args, action) in [
            (
                vec![
                    "memory",
                    "add",
                    "--kind",
                    "fact",
                    "--title",
                    "Stored through API",
                ],
                "add",
            ),
            (vec!["memory", "edit", "m1", "--body", "Correction"], "edit"),
            (vec!["memory", "retire", "m1"], "retire"),
            (
                vec!["memory", "promote", "m1", "--to", "AGENTS.md"],
                "promote",
            ),
        ] {
            let listener = support::Listener::bind().unwrap();
            let socket = listener.path();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
                let mut bytes = Vec::new();
                let (end, length) = loop {
                    let mut chunk = [0; 4096];
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&bytes[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|n| n.parse::<usize>().unwrap())
                            })
                            .unwrap();
                        break (end + 4, length);
                    }
                };
                while bytes.len() < end + length {
                    let mut chunk = [0; 4096];
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&chunk[..n]);
                }
                assert!(String::from_utf8_lossy(&bytes).starts_with("POST /api/memory "));
                let write: Value = serde_json::from_slice(&bytes[end..end + length]).unwrap();
                assert_eq!(write["action"], action);
                let note = json!({"id":"m1", "scope":"project", "kind":"fact", "area":"general", "title":"Stored through API", "body":"", "author":"user", "created":1, "updated":1, "status":"active"}).to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{note}", note.len()).unwrap();
            });
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_treadle"));
            cmd.current_dir(&path)
                .env("TREADLE_SOCKET", socket)
                .env_remove("TREADLE_TASK")
                .env_remove("TREADLE_WORKTREE")
                .args(args);
            if with_root_env {
                cmd.env("TREADLE_TASK", "root")
                    .env("TREADLE_WORKTREE", &path);
            }
            let output = cmd.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("m1: Stored through API"));
            server.join().unwrap();
            assert!(!dot.join("events.jsonl").exists());
        }
    }
    support::cleanup_fixture(&path).unwrap();
}

mod support;
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
