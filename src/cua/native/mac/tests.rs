use super::*;
use crate::cua::{Service, Target, delivery::Mode};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
mod capture;

#[test]
fn authenticated_record_probe_returns_normally_for_supported_or_unknown_abis() {
    let event = Owned(unsafe { CGEventCreateKeyboardEvent(ptr::null(), 0, true) });
    if event.0.is_null() {
        return;
    }
    // The recipient is this test process, which has no UI or keyboard handler.
    // Exercise the record ABI without a GUI fixture or user input target.
    if let Err(error) = skylight::post(std::process::id(), event.0, None) {
        assert!(!error.to_string().is_empty());
    }
}

struct Fixture {
    directory: PathBuf,
    children: Vec<Child>,
    remote: Option<(PathBuf, String, u32)>,
    previous: ProcessSerialNumber,
    pointer: Point,
}
impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "treadle-cua-native-{}",
            crate::sessions::uuid().unwrap()
        ));
        crate::fixture_cleanup::create_fixture_dir(&directory).unwrap();
        let mut previous = ProcessSerialNumber::default();
        assert_eq!(unsafe { GetFrontProcess(&mut previous) }, 0);
        Self {
            directory,
            children: vec![],
            remote: None,
            previous,
            pointer: pointer().unwrap(),
        }
    }
    fn launch(&mut self, binary: &Path, args: &[&str]) -> u32 {
        let child = Command::new(binary)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let pid = child.id();
        self.children.push(child);
        pid
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some((socket, task, pid)) = &self.remote {
            let _ = std::panic::catch_unwind(|| {
                request(
                    socket,
                    task,
                    &Action::Close {
                        pid: Some(*pid),
                        all: false,
                    },
                )
            });
        }
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        unsafe {
            SetFrontProcessWithOptions(&self.previous, 1);
        }
        if let Ok(point) = pointer() {
            if point.x != self.pointer.x || point.y != self.pointer.y {
                unsafe {
                    CGWarpMouseCursorPosition(self.pointer);
                }
            }
        }
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.directory);
    }
}
fn wait_window(pid: u32) -> Window {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(window) = windows()
            .unwrap()
            .into_iter()
            .find(|w| w.pid == pid && !w.title.is_empty())
        {
            return window;
        }
        assert!(Instant::now() < deadline, "fixture window did not appear");
        std::thread::sleep(Duration::from_millis(50));
    }
}
fn find(tree: &Value, label: &str) -> Option<Value> {
    if tree["label"].as_str() == Some(label) || tree["description"].as_str() == Some(label) {
        return Some(tree.clone());
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|node| find(node, label))
}
fn canvas_clicks(tree: &Value) -> Option<u64> {
    match tree {
        Value::String(value) => value
            .strip_prefix("Clicks ")?
            .split(',')
            .next()?
            .parse()
            .ok(),
        Value::Array(values) => values.iter().find_map(canvas_clicks),
        Value::Object(values) => values.values().find_map(canvas_clicks),
        _ => None,
    }
}
fn request(socket: &Path, task: &str, action: &Action) -> Value {
    eprintln!(
        "native fixture action: {}",
        serde_json::to_string(action).unwrap()
    );
    let body = serde_json::to_vec(action).unwrap();
    let mut stream = UnixStream::connect(socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    write!(stream, "POST /api/tasks/{task}/cua HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
    stream.write_all(&body).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("fixture daemon closed the connection without an HTTP response");
    assert!(
        response.starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&response)
    );
    let result = serde_json::from_slice(&response[split + 4..]).unwrap();
    if !matches!(action, Action::Ax { .. }) {
        eprintln!("native fixture receipt: {result}");
    }
    result
}

#[test]
#[ignore = "requires a GUI session and Accessibility; run through cua launch as documented"]
fn background_fixture_preserves_focus_pointer_and_reports_delivery() {
    permissions().input().unwrap();
    let mut fixture = Fixture::new();
    let binary = fixture.directory.join("native-fixture");
    let built = Command::new("/usr/bin/xcrun")
        .args(["swiftc", "-module-cache-path"])
        .arg(fixture.directory.join("swift-cache"))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cua/fixtures/native.swift"))
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let service = Service::default();
    let socket = std::env::var_os("TREADLE_CUA_FIXTURE_SOCKET").map(PathBuf::from);
    let task = std::env::var("TREADLE_CUA_FIXTURE_TASK").unwrap_or_else(|_| "root".into());
    let directory = fixture.directory.clone();
    let execute = |action: Action| -> Value {
        match &socket {
            Some(socket) => request(socket, &task, &action),
            None => service
                .execute(&task, &directory, action)
                .unwrap_or_else(|error| crate::cua::error_value(&error)),
        }
    };
    let target_pid = execute(Action::Launch {
        path: binary.clone(),
        build: None,
        env: vec![],
        args: vec![],
    })["pid"]
        .as_u64()
        .unwrap() as u32;
    fixture.remote = socket
        .as_ref()
        .map(|socket| (socket.clone(), task.clone(), target_pid));
    let target = wait_window(target_pid);
    let cover_pid = fixture.launch(&binary, &["--cover"]);
    let cover = wait_window(cover_pid);
    let deadline = crate::test_wait::deadline();
    while front_pid() != cover_pid {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
    let selector = || Target {
        window: Some(target.id),
        pid: None,
    };
    let baseline = pointer().unwrap();
    let unchanged = || {
        assert_eq!(front_pid(), cover_pid, "foreground changed");
        let current = pointer().unwrap();
        assert_eq!(
            (current.x, current.y),
            (baseline.x, baseline.y),
            "real pointer moved"
        );
    };
    let mut receipts = vec![];
    let tree = execute(Action::Ax {
        target: selector(),
        frames: true,
        actionable: false,
    });
    let toggle = find(&tree, "Background toggle").unwrap();
    let text = find(&tree, "Background text").unwrap();
    let canvas = find(&tree, "Event canvas").unwrap();
    let index = |node: &Value| node["index"].as_u64().unwrap() as usize;
    let click = execute(Action::Click {
        mode: Mode::Background,
        x: None,
        y: None,
        element: Some(index(&toggle).into()),
        right: false,
        double: false,
        target: selector(),
    });
    assert_eq!(click["rung"], "ax");
    assert_eq!(click["verified"], true);
    unchanged();
    receipts.push(click);
    let value = execute(Action::Type {
        mode: Mode::Background,
        element: Some(index(&text).into()),
        text: "AX background text".into(),
        target: selector(),
    });
    assert_eq!(value["rung"], "ax");
    assert_eq!(value["verification"], "ax_value");
    assert_eq!(value["changes"]["ax"]["available"], true);
    assert!(
        value["changes"]["ax"]["changed"]
            .as_array()
            .is_some_and(|nodes| !nodes.is_empty())
    );
    unchanged();
    receipts.push(value);
    let rename = find(&tree, "Rename control").unwrap();
    let rename_action = || Action::Click {
        mode: Mode::Background,
        x: None,
        y: None,
        element: Some(
            format!("{}:{}", tree["snapshot"].as_str().unwrap(), index(&rename))
                .parse()
                .unwrap(),
        ),
        right: false,
        double: false,
        target: selector(),
    };
    let renamed = execute(rename_action());
    assert_eq!(renamed["verified"], true);
    let stale = execute(rename_action());
    assert_eq!(stale["code"], "stale_element");
    assert_eq!(stale["retry"], "safe");
    unchanged();
    let state = execute(Action::Ax {
        target: selector(),
        frames: true,
        actionable: false,
    });
    let stale = execute(rename_action());
    assert_eq!(stale["code"], "snapshot_mismatch");
    assert_eq!(stale["retry"], "safe");
    assert_eq!(
        find(&state, "Background text").unwrap()["value"],
        "AX background text"
    );
    assert_ne!(
        find(&state, "Background toggle").unwrap()["value"],
        toggle["value"]
    );
    let frame = &canvas["frame"];
    let x = frame["x"].as_f64().unwrap() + frame["width"].as_f64().unwrap() / 2.;
    let y = frame["y"].as_f64().unwrap() + frame["height"].as_f64().unwrap() / 2.;
    let coordinate = |mode| Action::Click {
        mode,
        x: Some(x),
        y: Some(y),
        element: None,
        right: false,
        double: false,
        target: selector(),
    };
    let click = execute(coordinate(Mode::Background));
    unchanged();
    if click["verified"] != true {
        eprintln!("Covered AppKit canvas needs foreground delivery on this OS: {click}");
        let fallback = execute(coordinate(Mode::Auto));
        assert_eq!(fallback["verified"], true);
        unchanged();
        receipts.push(fallback);
    }
    let before_foreground = canvas_clicks(&execute(Action::Ax {
        target: selector(),
        frames: true,
        actionable: false,
    }))
    .unwrap();
    assert!(
        before_foreground > 0,
        "coordinate input did not change the canvas state"
    );
    receipts.push(click);
    let foreground = execute(coordinate(Mode::Foreground));
    assert_eq!(foreground["rung"], "foreground");
    assert_eq!(foreground["verified"], true);
    assert_eq!(
        canvas_clicks(&execute(Action::Ax {
            target: selector(),
            frames: true,
            actionable: false
        }))
        .unwrap(),
        before_foreground + 1,
        "foreground click did not change the canvas state"
    );
    unchanged();
    receipts.push(foreground);
    let key = execute(Action::Key {
        force: false,
        mode: Mode::Background,
        element: Some(index(&text).into()),
        combo: "end".into(),
        target: selector(),
    });
    unchanged();
    receipts.push(key);
    let scroll = execute(Action::Scroll {
        mode: Mode::Background,
        element: None,
        x,
        y,
        dx: 0,
        dy: -120,
        target: selector(),
    });
    unchanged();
    receipts.push(scroll);
    for receipt in &receipts {
        assert!(receipt["rung"].is_string());
        assert!(receipt["verified"].is_boolean());
        assert!(!receipt["attempts"].as_array().unwrap().is_empty());
        assert!(receipt["changes"]["ax"]["available"].is_boolean());
        assert!(receipt["changes"]["windows"]["available"].is_boolean());
    }
    if let Some(directory) = std::env::var_os("TREADLE_CUA_PROOF_DIR").map(PathBuf::from) {
        std::fs::create_dir_all(&directory).unwrap();
        // Keep delivery active across the app's one-second state poll.
        let producer = socket.as_ref().map(|socket| {
            let socket = socket.clone();
            let task = task.clone();
            let action = coordinate(Mode::Background);
            std::thread::spawn(move || {
                for _ in 0..5 {
                    request(&socket, &task, &action);
                }
            })
        });
        if producer.is_none() {
            execute(coordinate(Mode::Background));
        }
        std::thread::sleep(Duration::from_millis(1100));
        let overlay_pid = std::env::var("TREADLE_CUA_OVERLAY_PID")
            .ok()
            .map(|p| p.parse::<u32>().unwrap());
        capture::save(
            &target,
            &cover,
            overlay_pid,
            &directory.join("background-cursor.png"),
        )
        .unwrap();
        if let Some(producer) = producer {
            producer.join().unwrap();
        }
        std::thread::sleep(Duration::from_millis(5500));
        capture::save(
            &target,
            &cover,
            overlay_pid,
            &directory.join("cursor-expired.png"),
        )
        .unwrap();
        unchanged();
        std::fs::write(directory.join("receipts.json"), serde_json::to_vec_pretty(&json!({"target_pid":target_pid,"frontmost_pid":cover_pid,"pointer":{"x":baseline.x,"y":baseline.y},"receipts":receipts})).unwrap()).unwrap();
    }
}
