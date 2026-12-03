#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::{Value, json};
use std::io::{Read, Write};
mod support;
use std::process::Command;
use support::Listener;

fn command(args: &[&str], path: &str) -> Value {
    let listener = Listener::bind().unwrap();
    let address = listener.path();
    let path = path.to_owned();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(test_wait::LIMIT))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0; 2048];
        let (offset, length) = loop {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0);
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                let length: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    break (end + 4, length);
                }
            }
        };
        assert!(bytes.starts_with(format!("POST {path} HTTP/1.1\r\n").as_bytes()));
        let request: Value = serde_json::from_slice(&bytes[offset..offset + length]).unwrap();
        let task = json!({"id":"t1","title":"Research","module":"core","prompt":"","steps":[],"status":"draft","phase":"draft","progress":{"done":0,"total":0},"created_at":1,"last_lines":[],"has_terminal":false});
        let body = task.to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Treadle-Build: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", env!("TREADLE_BUILD_ID"), body.len()).unwrap();
        request
    });
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(args)
        .env_remove("TREADLE_TASK")
        .env("TREADLE_SOCKET", address)
        .output()
        .unwrap();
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
    server.join().unwrap()
}

#[test]
fn human_cli_rounds_and_agent_rejection() {
    for verdict in ["pass", "changes"] {
        let request = command(
            &[
                "review",
                verdict,
                "--task",
                "t1",
                "--note",
                "Checked the capture",
            ],
            "/api/tasks/t1/review",
        );
        assert_eq!(
            request,
            json!({"verdict":verdict,"note":"Checked the capture"})
        );
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["review", verdict, "--task", "t1", "--note", "Checked"])
            .env("TREADLE_TASK", "root")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot be submitted inside an agent")
        );
    }
}

#[test]
fn create_and_existing_task_review_send_explicit_overrides() {
    for (mode, enabled) in [("on", true), ("off", false)] {
        let request = command(
            &[
                "task", "create", "Research", "--module", "core", "--review", mode,
            ],
            "/api/tasks",
        );
        assert_eq!(request["review"], enabled);
        assert_eq!(
            command(&["task", "review", "t1", mode], "/api/tasks/t1/review"),
            json!({"enabled":enabled})
        );
    }
    assert!(
        command(
            &["task", "create", "Research", "--module", "core"],
            "/api/tasks"
        )["review"]
            .is_null()
    );
    let invalid = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["task", "review", "t1", "maybe"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
}
