mod support;
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use std::io::{Read, Write};
use std::process::Command;

#[test]
fn plan_ready_reports_the_daemons_refusal_instead_of_claiming_success() {
    let listener = support::Listener::bind().unwrap();
    let socket = listener.path();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let mut chunk = [0; 1024];
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0);
            request.extend_from_slice(&chunk[..count]);
        }
        assert!(request.starts_with(b"POST /api/tasks/t1/plan/ready HTTP/1.1\r\n"));
        let body = r#"{"error":"add pending steps before submitting a plan"}"#;
        write!(stream, "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["plan", "ready", "--task", "t1"])
        .env("TREADLE_SOCKET", socket)
        .output()
        .unwrap();
    server.join().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("add pending steps"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Plan ready"));
}

#[test]
fn plan_ready_sends_each_document_in_order() {
    let listener = support::Listener::bind().unwrap();
    let socket = listener.path();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut request = Vec::new();
        loop {
            let mut chunk = [0; 2048];
            let count = stream.read(&mut chunk).unwrap();
            assert!(count > 0);
            request.extend_from_slice(&chunk[..count]);
            if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]).to_lowercase();
                let len: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if request.len() >= end + 4 + len {
                    let body: serde_json::Value =
                        serde_json::from_slice(&request[end + 4..end + 4 + len]).unwrap();
                    assert_eq!(
                        body["documents"],
                        serde_json::json!(["docs/plan.md", "docs/details.md"])
                    );
                    break;
                }
            }
        }
        let body = r#"{"error":"test completed"}"#;
        write!(stream, "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args([
            "plan",
            "ready",
            "--task",
            "t1",
            "--doc",
            "docs/plan.md",
            "--doc",
            "docs/details.md",
        ])
        .env("TREADLE_SOCKET", socket)
        .output()
        .unwrap();
    server.join().unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("test completed"));
}
