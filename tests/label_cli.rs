#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::Command;
mod support;
use support::Listener;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "treadle-label-{}-{stamp}-{sequence}",
            std::process::id()
        ));
        support::create_fixture_dir(&path).unwrap();
        Self(path)
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command
            .current_dir(&self.0)
            .env_remove("TREADLE_TASK")
            .env_remove("TREADLE_WORKTREE")
            .env_remove("TREADLE_SOCKET");
        command
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = support::cleanup_fixture(&self.0);
    }
}

#[test]
fn label_inside_a_worktree_uses_the_local_channel_and_rejects_long_text() {
    let directory = Directory::new();
    let dot = directory.0.join(".treadle");
    support::create_fixture_dir(&dot).unwrap();
    std::fs::write(
        dot.join("task.json"),
        json!({"task_id":"t1","repo":directory.0}).to_string(),
    )
    .unwrap();
    let result = directory
        .command()
        .args(["label", "Login repair"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let events = dot.join("events.jsonl");
    let first = std::fs::read_to_string(&events).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&first).unwrap(),
        json!({"type":"label","text":"Login repair"})
    );
    let result = directory
        .command()
        .args(["label", &"界".repeat(33)])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("1–32 characters"));
    assert_eq!(std::fs::read_to_string(events).unwrap(), first);
}

#[test]
fn label_outside_a_worktree_patches_the_explicit_task() {
    let directory = Directory::new();
    let listener = Listener::bind().unwrap();
    let address = listener.path();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "PATCH /api/tasks/t9 HTTP/1.1\r\n");
        let mut length = 0;
        loop {
            line.clear();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"label":"Login repair"})
        );
        let body = json!({"id":"t9","title":"Task","module":"manual","status":"idle","prompt":"","steps":[],"progress":{"done":0,"total":0},"created_at":0,"last_lines":[],"has_terminal":false,"label":"Login repair"}).to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let result = directory
        .command()
        .args(["label", "Login repair", "--task", "t9"])
        .env("TREADLE_SOCKET", address)
        .output()
        .unwrap();
    server.join().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
