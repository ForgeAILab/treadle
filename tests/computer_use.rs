#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
mod support;
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use support::Listener;

fn mock_daemon(response: Value) -> (String, std::thread::JoinHandle<Value>) {
    let listener = Listener::bind().unwrap();
    let url = listener.path();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = test_wait::deadline();
        let (stream, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "CLI never called daemon");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e}"),
            }
        };
        read_request(stream, response)
    });
    (url, server)
}
fn read_request(mut stream: UnixStream, response: Value) -> Value {
    // macOS can inherit O_NONBLOCK from the listening socket.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(test_wait::LIMIT))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "POST /api/tasks/t50/cua HTTP/1.1");
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let response = response.to_string();
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
    serde_json::from_slice(&body).unwrap()
}
#[test]
fn screenshot_show_prints_inline_png_and_keeps_the_capture_path() {
    let png = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../app/assets/icon/treadle-256.png"));
    let (url, server) = mock_daemon(json!({"path":"/task/.treadle/cua/42.png","image":png}));
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["cua", "screenshot", "--window", "42", "--show"])
        .env("TREADLE_SOCKET", url)
        .env("TREADLE_TASK", "t50")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("\x1b_Ga=T,f=100,t=d,q=2,c="));
    assert!(stdout.ends_with("\x1b\\\r\n/task/.treadle/cua/42.png\n"));
    assert_eq!(
        server.join().unwrap(),
        json!({"action":"screenshot","window":42,"pid":null})
    );
}

#[test]
fn mcp_stdio_returns_image_content_and_only_protocol_messages() {
    let png = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../app/assets/icon/treadle-256.png"));
    let (url, server) =
        mock_daemon(json!({"path":"/task/.treadle/cua/42.png","window":{"id":42},"image":png}));
    let mut child = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["mcp", "--task", "t50"])
        .env("TREADLE_SOCKET", url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"screenshot","arguments":{"window":42}}}),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let messages: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["result"]["tools"].as_array().unwrap().len(), 11);
    assert_eq!(messages[2]["result"]["isError"], false);
    assert_eq!(messages[2]["result"]["content"][0]["mimeType"], "image/png");
    assert_eq!(messages[2]["result"]["content"][0]["data"], png);
    assert!(
        messages[2]["result"]["content"][1]["text"]
            .as_str()
            .unwrap()
            .contains("/task/.treadle/cua/42.png")
    );
    assert_eq!(
        server.join().unwrap(),
        json!({"action":"screenshot","window":42,"pid":null})
    );
}
#[test]
fn launch_cli_sends_literal_arguments_and_prints_only_the_pid() {
    let (url, server) = mock_daemon(json!({"pid":1234}));
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args([
            "cua",
            "launch",
            "a b.app",
            "--env",
            "K=value=with spaces",
            "--",
            "--fixture",
            "/tmp/x",
        ])
        .env("TREADLE_TASK", "t50")
        .env("TREADLE_SOCKET", url)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "1234\n");
    assert_eq!(
        server.join().unwrap(),
        json!({"action":"launch","path":"a b.app","env":["K=value=with spaces"],"args":["--fixture","/tmp/x"]})
    );
}

#[test]
fn close_cli_sends_pid_or_all_and_requires_exactly_one() {
    for (args, expected) in [
        (
            vec!["cua", "close", "1234"],
            json!({"action":"close", "pid":1234,"all":false}),
        ),
        (
            vec!["cua", "close", "--all"],
            json!({"action":"close", "pid":null,"all":true}),
        ),
    ] {
        let (url, server) = mock_daemon(json!({"closed":[1234]}));
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(args)
            .env("TREADLE_TASK", "t50")
            .env("TREADLE_SOCKET", url)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            json!({"closed":[1234]})
        );
        assert_eq!(server.join().unwrap(), expected);
    }
    for args in [
        vec!["cua", "close"],
        vec!["cua", "close", "1234", "--all"],
        vec!["cua", "close", "0"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(args)
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains("daemon unreachable") && !stderr.contains("start it from the app")
        );
    }
}

#[test]
fn close_mcp_tool_reaches_the_task_scoped_http_action() {
    let (url, server) = mock_daemon(json!({"closed":[1234]}));
    let mut child = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["mcp", "--task", "t50"])
        .env("TREADLE_SOCKET", url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":"close", "arguments":{"pid":1234}}})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["result"]["isError"], false);
    let closed: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(closed, json!({"closed":[1234]}));
    assert_eq!(
        server.join().unwrap(),
        json!({"action":"close", "pid":1234,"all":false})
    );
}

#[test]
fn input_cli_forwards_elements_modes_and_delivery_receipts() {
    for (args, action, element, mode) in [
        (
            vec!["click", "--element", "7", "--mode", "background"],
            "click",
            Some(7),
            "background",
        ),
        (
            vec![
                "type",
                "background text",
                "--element",
                "9",
                "--mode",
                "background",
            ],
            "type",
            Some(9),
            "background",
        ),
        (
            vec!["key", "enter", "--element", "9", "--mode", "foreground"],
            "key",
            Some(9),
            "foreground",
        ),
        (
            vec!["scroll", "10", "20", "0", "-120", "--mode", "background"],
            "scroll",
            None,
            "background",
        ),
        (vec!["drag", "1", "2", "3", "4"], "drag", None, "auto"),
    ] {
        let receipt = json!({"ok":true,"window":42,"rung":"ax","verified":true,"verification":"ax_value","attempts":[{"rung":"ax","verified":true,"verification":"ax_value","error":null}]});
        let (socket, server) = mock_daemon(receipt.clone());
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .arg("cua")
            .args(args)
            .env("TREADLE_TASK", "t50")
            .env("TREADLE_SOCKET", socket)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            receipt
        );
        let request = server.join().unwrap();
        assert_eq!(request["action"], action);
        assert_eq!(request["mode"], mode);
        assert_eq!(request["element"].as_u64(), element);
        if action == "click" {
            assert!(request["x"].is_null() && request["y"].is_null());
        }
    }
}

#[test]
fn invalid_click_forms_and_modes_fail_before_calling_the_daemon() {
    for args in [
        vec!["click"],
        vec!["click", "10"],
        vec!["click", "10", "20", "--element", "7"],
        vec!["click", "--element", "-1"],
        vec!["type", "text", "--mode", "unrecognized"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .arg("cua")
            .args(args)
            .env("TREADLE_SOCKET", "/tmp/treadle-no-daemon.sock")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains("daemon unreachable") && !stderr.contains("start it from the app")
        );
    }
}

#[test]
fn unverified_cli_input_keeps_its_receipt_and_exits_unsuccessfully() {
    let receipt = json!({"ok":false,"window":42,"rung":"authenticated","verified":false,"verification":null,"attempts":[{"rung":"process","verified":false},{"rung":"authenticated","verified":false}]});
    let (socket, server) = mock_daemon(receipt.clone());
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["cua", "click", "10", "20", "--mode", "background"])
        .env("TREADLE_TASK", "t50")
        .env("TREADLE_SOCKET", socket)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        receipt
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("not verified"));
    assert_eq!(server.join().unwrap()["mode"], "background");
}

#[test]
fn mcp_element_actions_preserve_receipts_and_flag_unverified_delivery() {
    for verified in [true, false] {
        let receipt = json!({"ok":verified,"rung":"ax","verified":verified,"verification":if verified {json!("ax_value")} else {Value::Null},"attempts":[]});
        let (socket, server) = mock_daemon(receipt.clone());
        let mut child = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["mcp", "--task", "t50"])
            .env("TREADLE_SOCKET", socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"click","arguments":{"element":7,"mode":"background","window":42}}})).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["result"]["isError"], !verified);
        let actual: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(actual, receipt);
        let request = server.join().unwrap();
        assert_eq!(request["element"], 7);
        assert_eq!(request["mode"], "background");
        assert_eq!(request["window"], 42);
    }
}
