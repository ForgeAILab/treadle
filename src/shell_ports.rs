use std::collections::BTreeSet;

pub fn listening(pid: u32) -> Vec<u16> {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn treadle_listening_ports(pid: i32, ports: *mut u16, capacity: i32) -> i32;
        }
        let mut pending = vec![pid as i32];
        let mut seen = BTreeSet::new();
        let mut result = BTreeSet::new();
        while let Some(pid) = pending.pop() {
            if pid <= 0 || !seen.insert(pid) || seen.len() > 4096 {
                continue;
            }
            let mut ports = [0u16; 1024];
            let count =
                unsafe { treadle_listening_ports(pid, ports.as_mut_ptr(), ports.len() as i32) }
                    .max(0) as usize;
            result.extend(&ports[..count.min(ports.len())]);
            // PROC_PPID_ONLY returns bytes, including for its sizing query.
            let size = unsafe { libc::proc_listpids(6, pid as u32, std::ptr::null_mut(), 0) };
            if !(0..=1024 * 1024).contains(&size) {
                continue;
            }
            let mut children = vec![0i32; size as usize / 4 + 32];
            let bytes = unsafe {
                libc::proc_listpids(
                    6,
                    pid as u32,
                    children.as_mut_ptr().cast(),
                    (children.len() * 4) as i32,
                )
            }
            .max(0) as usize;
            pending.extend(
                children
                    .into_iter()
                    .take(bytes / 4)
                    .filter(|child| *child > 0),
            );
        }
        result.into_iter().collect()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pid, BTreeSet::<u16>::new());
        Vec::new()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[tokio::test]
    async fn child_listener_is_detected_and_stop_kills_it_after_its_leader_exits() {
        let directory = std::path::Path::new("/tmp")
            .join(format!("check-ports-{}", crate::sessions::uuid().unwrap()));
        let _root = crate::fixture_cleanup::FixtureRoot::new(directory.clone()).unwrap();
        let io = std::sync::Arc::new(crate::pty::CheckIo {
            log: std::sync::Mutex::new(std::fs::File::create(directory.join("check.log")).unwrap()),
            stopped: Default::default(),
            error: Default::default(),
        });
        let term = crate::pty::Terminal::spawn_check(crate::pty::Spawn {
            program: "/bin/sh",
            args: &["-c".into(), r#"python3 -u -c 'import http.server,signal; signal.signal(signal.SIGINT,signal.SIG_IGN); signal.signal(signal.SIGHUP,signal.SIG_IGN); s=http.server.HTTPServer(("127.0.0.1",0),http.server.SimpleHTTPRequestHandler); print("PORT_READY",s.server_port,flush=True); s.serve_forever()' & wait"#.into()],
            cwd: std::path::Path::new("/"), env: &[("PATH".into(),"/usr/bin:/bin".into())], cols: 100, rows: 10,
        }, None, Default::default(), io).unwrap();
        let port = crate::test_wait::timeout(async {
            loop {
                if let Some(port) = term.lines(20).iter().find_map(|line| {
                    line.strip_prefix("PORT_READY ")
                        .and_then(|value| value.trim().parse::<u16>().ok())
                }) {
                    break port;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(listening(term.pid().unwrap()).contains(&port));
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
        term.write(b"\x03").unwrap();
        term.kill_and_wait().await;
        assert!(term.exit_code().is_some());
        crate::test_wait::timeout(async {
            while std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the killed child releases its listening socket");
    }
    #[test]
    fn finds_ipv4_and_ipv6_listeners_and_removes_closed_ports() {
        let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let second = std::net::TcpListener::bind("[::1]:0").unwrap();
        let a = first.local_addr().unwrap().port();
        let b = second.local_addr().unwrap().port();
        let ports = listening(std::process::id());
        assert!(ports.contains(&a) && ports.contains(&b), "{ports:?}");
        drop(first);
        drop(second);
        let ports = listening(std::process::id());
        assert!(!ports.contains(&a) && !ports.contains(&b));
    }
}
