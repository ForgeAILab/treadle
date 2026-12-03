#![cfg(unix)]

mod support;
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Output};
use support::Listener;

fn tell(args: &[&str], response: Value) -> (Output, String, Value) {
    let listener = Listener::bind().unwrap();
    let address = listener.path();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(test_wait::LIMIT)).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        let mut length = 0;
        loop {
            let mut line = String::new();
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
        let payload = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        let response = response.to_string();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        (request, payload)
    });
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .arg("tell")
        .args(args)
        .env("TREADLE_SOCKET", address)
        .output()
        .unwrap();
    let (request, payload) = server.join().unwrap();
    (output, request, payload)
}

#[test]
fn held_is_a_confirmed_hold_with_a_reason_and_a_success_exit_code() {
    let (output, request, payload) = tell(
        &["t9", "a note", "--now"],
        json!({
            "state": "held",
            "reason": "Codex is holding the message while startup finishes. It sends automatically when startup and the current turn finish. Esc cancels sending and keeps the draft."
        }),
    );
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("held: Codex is holding the message"));
    assert!(text.contains("automatically"));
    assert!(!text.contains("unverified"));
    assert_eq!(request, "POST /api/tasks/t9/tell HTTP/1.1\r\n");
    assert_eq!(payload["text"], "a note");
    assert_eq!(payload["now"], true);
}

#[test]
fn status_shows_the_held_age_and_stops_listing_a_consumed_draft() {
    let mut screen: Value =
        serde_json::from_str(include_str!("data/codex_0166_held/held.json")).unwrap();
    screen["id"] = json!("t9");
    screen["kind"] = json!("agent");
    screen["status"] = json!("working");
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 15 * 60 * 1000;
    screen["pending"] = json!([{"kind":"held","text":"a note","since":since}]);
    let (output, request, _) = tell(&["t9", "--status"], screen.clone());
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("1 message waiting 15m "), "{text}");
    assert!(text.contains("(held): \"a note\""));
    assert_eq!(request, "GET /api/terminals/t9/screen?lines=0 HTTP/1.1\r\n");
    screen["pending"] = json!([]);
    let (output, _, _) = tell(&["t9", "--status"], screen);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "No messages waiting for t9.\n"
    );
}
