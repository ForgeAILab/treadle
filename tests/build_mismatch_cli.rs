#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::json;
use std::io::{Read, Write};
mod support;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use support::Listener;

const WARNING: &str = "the project's daemon is from a different Treadle build; restart it from the app or run `treadle serve` again\n";

#[test]
fn repeated_requests_warn_once_for_different_or_missing_builds_and_never_for_a_match() {
    for build in [
        None,
        Some("previous-bundle"),
        Some(env!("TREADLE_BUILD_ID")),
    ] {
        let listener = Listener::bind().unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = listener.path();
        let finished = Arc::new(AtomicBool::new(false));
        let server_finished = finished.clone();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut polls = 0;
            while !server_finished.load(Ordering::Relaxed) {
                assert!(Instant::now() < deadline, "CLI did not finish its polls");
                let mut socket = match listener.accept() {
                    Ok((socket, _)) => socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                if let Err(error) = socket.set_read_timeout(Some(test_wait::LIMIT)) {
                    use std::os::fd::AsRawFd;
                    let mut fd = libc::pollfd {
                        fd: socket.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    assert_eq!(error.raw_os_error(), Some(libc::EINVAL));
                    assert!(
                        unsafe { libc::poll(&mut fd, 1, 0) } > 0 && fd.revents & libc::POLLHUP != 0
                    );
                }
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    if socket.read_exact(&mut byte).is_err() {
                        break;
                    }
                    request.push(byte[0]);
                }
                if !request.ends_with(b"\r\n\r\n") {
                    continue;
                }
                assert!(request.starts_with(b"GET /api/terminals/root/screen?"));
                let body = json!({
                    "id":"root", "kind":"agent", "status":"idle",
                    "lines":[if polls >= 2 { "ready" } else { "pending" }],
                    "cursor":{"row":0,"col":0}, "size":{"rows":24,"cols":80},
                    "bracketed_paste":false
                })
                .to_string();
                let header = build
                    .map(|build| format!("X-Treadle-Build: {build}\r\n"))
                    .unwrap_or_default();
                if write!(socket, "HTTP/1.1 200 OK\r\n{header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).is_ok() {
                    polls += 1;
                }
            }
            polls
        });
        let address = &url;
        drop(UnixStream::connect(address).unwrap());
        let mut partial = UnixStream::connect(address).unwrap();
        partial
            .write_all(b"GET /api/terminals/root/screen?")
            .unwrap();
        drop(partial);
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args([
                "wait",
                "root",
                "--text",
                "ready",
                "--timeout",
                "5",
                "--print",
            ])
            .env("TREADLE_SOCKET", url)
            .output();
        finished.store(true, Ordering::Relaxed);
        let polls = server.join().unwrap();
        let output = output.unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(polls >= 3, "only {polls} polls: {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("ready"));
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            if build == Some(env!("TREADLE_BUILD_ID")) {
                ""
            } else {
                WARNING
            }
        );
    }
}
