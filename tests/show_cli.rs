#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::process::Command;
mod support;
use support::Listener;

fn show(json_output: bool) -> String {
    show_fixture(json_output, false)
}

fn show_fixture(json_output: bool, waiting: bool) -> String {
    let listener = Listener::bind().unwrap();
    let address = listener.path();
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
        assert!(request.starts_with(b"GET /api/tasks/t1 HTTP/1.1\r\n"));
        let mut body = json!({
            "id":"t1", "title":"Fix sessions", "module":"core", "status":"done", "phase":"changes",
            "workspace_status":{"key":"changes","name":"Changes requested","detail":"The last review asked for fixes; the findings went back to the agent.","colour":"amber","agents":[{"task":"t1","who":"codex","now":"Checking cargo test","needs":null,"colour":"accent"}]},
            "spec":".treadle/tasks/fix.md", "prompt":"Session intent", "created_at":1,
            "module_scope":{"module":"core-review","summary":"Modules: core-review (8 files) · core-board (2 files, outside)","tooltip":"core-board (outside):\nsrc/daemon/views.rs", "modules":[{"module":"core-board","outside":true,"files":["src/daemon/views.rs","src/workspace_status.rs"]}]},
            "progress":{"done":1,"total":1}, "last_lines":[], "has_terminal":false,
            "steps":[{"id":"1","title":"Implement","status":"done","summary":"Fixed token expiry","verification":"Expiry test passed","note":null}],
            "acceptance":[
                {"id":"AC1","text":"Expires","ruling":{"id":"AC1","pass":true}},
                {"id":"AC2","text":"Persists","ruling":{"id":"AC2","pass":false,"note":"Restart lost expiry"}},
                {"id":"AC3","text":"Logs failures","ruling":null}
            ],
            "review":{"reviewer":"r1","state":"changes","summary":"Changes requested.\n1. Blocking: persist expiry.\nVerified: restart test.","at_steps":1,"requested_at":1,"finished_at":2}
        });
        if waiting {
            let prompt = "Which verification should I run?\n- Run focused tests\n- Run full checks";
            body["status"] = json!("waiting");
            body["workspace_status"]["key"] = json!("waiting");
            body["workspace_status"]["name"] = json!("Needs you");
            body["workspace_status"]["detail"] = json!(prompt);
            body["workspace_status"]["needs"] = json!({"kind":"reply","prompt":prompt});
        }
        let body = body.to_string();
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
    command.args(["show", "t1"]).env("TREADLE_SOCKET", address);
    if json_output {
        command.arg("--json");
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn show_prints_the_daemon_question_and_options() {
    let text = show_fixture(false, true);
    assert!(text.contains("Status: Needs you"));
    assert!(
        text.contains("Which verification should I run?\n- Run focused tests\n- Run full checks")
    );
    let value: Value = serde_json::from_str(&show_fixture(true, true)).unwrap();
    assert_eq!(value["workspace_status"]["needs"]["kind"], "reply");
}

#[test]
fn show_prints_spec_steps_verification_acceptance_and_review_in_one_request() {
    let text = show(false);
    for expected in [
        "t1: Fix sessions",
        "Modules: core-review (8 files) · core-board (2 files, outside)",
        "Status: Changes requested",
        "Agent: codex · Checking cargo test",
        ".treadle/tasks/fix.md",
        "1. [done] Implement",
        "Fixed token expiry",
        "Expiry test passed",
        "AC1 [pass]",
        "AC2 [fail]",
        "Restart lost expiry",
        "AC3 [unreviewed]",
        "Blocking: persist expiry",
        "Verified: restart test.",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(!text.contains("Run status:"));
    assert_eq!(text.matches("Status:").count(), 1);
    let value: Value = serde_json::from_str(&show(true)).unwrap();
    assert_eq!(value["spec"], ".treadle/tasks/fix.md");
    assert_eq!(value["acceptance"][1]["ruling"]["pass"], false);
    assert_eq!(value["steps"][0]["verification"], "Expiry test passed");
    assert_eq!(value["review"]["state"], "changes");
}
