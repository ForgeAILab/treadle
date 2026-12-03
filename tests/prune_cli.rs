#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use serde_json::json;
use std::io::{Read, Write};
mod support;
use std::process::Command;
use support::Listener;

#[test]
fn prune_sends_the_dry_run_flag_and_prints_removals_and_space() {
    for dry_run in [true, false] {
        let listener = Listener::bind().unwrap();
        let address = listener.path();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(test_wait::LIMIT))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            let header_end = loop {
                let count = stream.read(&mut chunk).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&chunk[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            assert!(request.starts_with(b"POST /api/prune HTTP/1.1\r\n"));
            let headers = String::from_utf8_lossy(&request[..header_end]);
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|value| value.trim().parse().unwrap())
                })
                .unwrap();
            while request.len() < header_end + length {
                let count = stream.read(&mut chunk).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&chunk[..count]);
            }
            let body: serde_json::Value = serde_json::from_slice(&request[header_end..]).unwrap();
            assert_eq!(body, json!({"dry_run": dry_run}));
            let body = json!({"dry_run": dry_run, "tasks": [
                {"task":"t1", "worktree":"/fixture/worktrees/settings-zed", "branch":"treadle/settings-zed", "remove_worktree":true, "remove_branch":true, "bytes":1073741824_u64, "reason":""},
                {"task":"t2", "worktree":"/fixture/worktrees/t2", "branch":"treadle/t2", "remove_worktree":false, "remove_branch":false, "bytes":0, "reason":"kept: dirty worktree"}
            ]}).to_string();
            // Report the CLI's own build, as a current daemon would, so no
            // mismatch warning reaches stderr.
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Treadle-Build: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", env!("TREADLE_BUILD_ID"), body.len()).unwrap();
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_treadle"));
        command.arg("prune").env("TREADLE_SOCKET", address);
        if dry_run {
            command.arg("--dry-run");
        }
        let output = command.output().unwrap();
        server.join().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("/fixture/worktrees/settings-zed"));
        assert!(text.contains("branch treadle/settings-zed"));
        assert!(text.contains("kept: dirty worktree"));
        assert!(
            text.contains("1 worktrees, 1 merged branches, 1073741824 bytes (1.00 GiB estimated)")
        );
        assert!(text.contains(if dry_run { "Would free:" } else { "Freed:" }));
    }
}
