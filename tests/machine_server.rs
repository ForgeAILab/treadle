use serde_json::{Value, json};
#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server {
    child: Child,
    root: PathBuf,
    http: reqwest::Client,
}
impl Server {
    async fn start(extra: &[&str]) -> Self {
        Self::prepared(extra, |_| {}).await
    }
    async fn prepared(extra: &[&str], prepare: impl FnOnce(&std::path::Path)) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = PathBuf::from(format!(
            "/tmp/tr-machine-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        support::create_fixture_dirs(root.join("one/.treadle")).unwrap();
        support::create_fixture_dirs(root.join("two/.treadle")).unwrap();
        prepare(&root);
        let log = std::fs::File::create(root.join("server.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["server", "--no-restore", "--repo"])
            .arg(root.join("one"))
            .args(extra)
            .env("TREADLE_HOME", root.join("home"))
            .env("TREADLE_FIXTURE_RUN", "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let http = reqwest::Client::builder()
            .pool_max_idle_per_host(0)
            .unix_socket(root.join("home/run/treadle.sock"))
            .build()
            .unwrap();
        let mut server = Self { child, root, http };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(response) = server
                .http
                .get("http://localhost/api/projects")
                .send()
                .await
            {
                if response.status().is_success() {
                    if let Ok(listing) = response.json::<Value>().await {
                        assert_eq!(listing["pid"].as_u64(), Some(u64::from(server.child.id())));
                        break;
                    }
                }
            }
            assert!(
                server.child.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(server.root.join("server.log")).unwrap()
            );
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        server
    }
    async fn open(&self, name: &str) -> Value {
        self.http
            .post("http://localhost/api/projects")
            .json(&json!({"repo":self.root.join(name)}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGTERM);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = support::cleanup_fixture(&self.root);
    }
}

#[tokio::test]
async fn opening_tenants_never_starts_an_agent_or_writes_a_root_brief() {
    for legacy_flags in [vec!["--no-lease"], vec!["--no-lease", "--no-root"]] {
        let server = Server::prepared(&legacy_flags, |root| {
            use std::os::unix::fs::PermissionsExt;
            let agent = root.join("agent");
            std::fs::write(&agent, "#!/bin/sh\nprintf launched > launched\n").unwrap();
            std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
            for name in ["one", "two"] {
                std::fs::write(
                    root.join(name).join(".treadle/config.json"),
                    json!({"agents":{"claude":{"command":agent}},
                        "orchestrator":"claude", "root_role":"claude"})
                    .to_string(),
                )
                .unwrap();
            }
        })
        .await;
        let first = server.open("one").await;
        let second = server.open("two").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        for (name, project) in [("one", first), ("two", second)] {
            let state: Value = server
                .http
                .get("http://localhost/api/state")
                .header("X-Treadle-Project", project["id"].as_str().unwrap())
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert!(state["root"]["agent"].is_null(), "{state}");
            assert_eq!(state["root"]["has_terminal"], false);
            assert!(!server.root.join(name).join(".treadle/ROOT.md").exists());
            assert!(!server.root.join(name).join("launched").exists());
        }
    }
}

#[tokio::test]
async fn two_tenants_share_one_socket_route_cli_and_isolate_failures() {
    let server = Server::start(&["--no-lease"]).await;
    let first = server.open("one").await;
    let second = server.open("two").await;
    assert_eq!(first["pid"], second["pid"]);
    assert_eq!(first["socket"], second["socket"]);
    assert_ne!(first["id"], second["id"]);
    for (name, project) in [("one", &first), ("two", &second)] {
        let state: Value = server
            .http
            .get("http://localhost/api/state")
            .header("X-Treadle-Project", project["id"].as_str().unwrap())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            state["repo"],
            server
                .root
                .join(name)
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["status", "--json"])
            .current_dir(server.root.join(name))
            .env("TREADLE_HOME", server.root.join("home"))
            .env_remove("TREADLE_SOCKET")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["repo"],
            state["repo"]
        );
    }
    assert_eq!(
        server
            .http
            .get("http://localhost/api/state")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert!(server.open("missing").await.get("error").is_some());
    let listing: Value = server
        .http
        .get("http://localhost/api/projects")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listing["projects"].as_array().unwrap().len(), 2);
    assert!(
        server
            .http
            .delete(format!(
                "http://localhost/api/projects/{}",
                first["id"].as_str().unwrap()
            ))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        server
            .http
            .get("http://localhost/api/state")
            .header("X-Treadle-Project", second["id"].as_str().unwrap())
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
}

async fn lease(server: &Server) -> tokio_tungstenite::WebSocketStream<tokio::net::UnixStream> {
    use futures_util::StreamExt;
    let stream = tokio::net::UnixStream::connect(server.root.join("home/run/treadle.sock"))
        .await
        .unwrap();
    let (mut lease, _) = tokio_tungstenite::client_async("ws://localhost/api/lease", stream)
        .await
        .unwrap();
    assert!(
        lease
            .next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("lease")
    );
    lease
}
async fn exited(server: &mut Server, seconds: u64) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while server.child.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "server failed to exit within {seconds}s"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The exit line in server.log and `run/last-exit.json` agree on the reason and pid.
fn assert_exit(server: &Server, reason: &str) {
    let pid = server.child.id();
    let record: Value = serde_json::from_slice(
        &std::fs::read(server.root.join("home/run/last-exit.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record["pid"], pid);
    assert_eq!(record["reason"], reason);
    assert_eq!(record["build_id"], env!("TREADLE_BUILD_ID"));
    assert!(record["at_ms"].as_u64().unwrap() > 0);
    let log = std::fs::read_to_string(server.root.join("server.log")).unwrap();
    let exits: Vec<_> = log
        .lines()
        .filter(|line| line.contains("treadle: server exit: "))
        .collect();
    assert_eq!(exits.len(), 1, "{log}");
    assert!(
        exits[0].contains(&format!(
            "treadle: server exit: {reason} (pid {pid}, uptime "
        )),
        "{log}"
    );
    assert!(log.contains("treadle: open-file limit "), "{log}");
    for line in log.lines() {
        assert!(
            timestamped(line),
            "every server.log line is timestamped: {line}"
        );
    }
}

/// `2026-11-05T21:26:35.123+01:00 ` starts the line.
fn timestamped(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() > 30
        && bytes[29] == b' '
        && bytes[10] == b'T'
        && bytes[19] == b'.'
        && matches!(bytes[23], b'+' | b'-')
        && bytes[..29]
            .iter()
            .enumerate()
            .all(|(at, byte)| [4, 7, 10, 13, 16, 19, 23, 26].contains(&at) || byte.is_ascii_digit())
}

fn cli_status(server: &Server) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args(["status", "--json"])
        .current_dir(server.root.join("one"))
        .env("TREADLE_HOME", server.root.join("home"))
        .env_remove("TREADLE_SOCKET")
        .output()
        .unwrap()
}

#[tokio::test]
async fn cli_against_a_stopped_server_says_when_and_why_or_that_it_is_not_running() {
    let mut server = Server::start(&["--lease-grace", "1"]).await;
    drop(lease(&server).await);
    exited(&mut server, 4).await;
    let output = cli_status(&server);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    let time = stderr
        .strip_prefix("treadle: the server stopped at ")
        .and_then(|rest| {
            rest.strip_suffix(" (no app for 1s and nothing running); start it from the app\n")
        })
        .unwrap_or_else(|| panic!("{stderr}"));
    assert!(
        time.len() == 5
            && time.as_bytes()[2] == b':'
            && time.chars().filter(char::is_ascii_digit).count() == 4,
        "{stderr}"
    );

    let mut server = Server::start(&["--no-lease"]).await;
    unsafe {
        libc::kill(server.child.id() as i32, libc::SIGKILL);
    }
    exited(&mut server, 4).await;
    assert!(!server.root.join("home/run/last-exit.json").exists());
    let output = cli_status(&server);
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "treadle: the server isn't running; start it from the app\n"
    );
}

async fn server_info(server: &Server) -> Value {
    server
        .http
        .get("http://localhost/api/server")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn lease_disconnect_has_grace_reconnect_preserves_server_and_release_exits() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let mut server = Server::start(&["--lease-grace", "1"]).await;
    let info = server_info(&server).await;
    assert_eq!(info["pid"], server.child.id());
    assert_eq!(info["build_id"], env!("TREADLE_BUILD_ID"));
    assert_eq!(
        info["socket"],
        server
            .root
            .join("home/run/treadle.sock")
            .to_string_lossy()
            .as_ref()
    );
    assert!(info["started_at"].as_u64().unwrap() > 0);
    assert_eq!(info["lease_state"], "starting");
    assert_eq!(info["busy_agents"], 0);
    let socket = lease(&server).await;
    assert_eq!(server_info(&server).await["lease_state"], "connected");
    drop(socket);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(server.child.try_wait().unwrap().is_none());
    assert_eq!(server_info(&server).await["lease_state"], "reconnecting");
    let mut socket = lease(&server).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(server.child.try_wait().unwrap().is_none());
    assert_eq!(server_info(&server).await["lease_state"], "connected");
    socket
        .send(Message::Text("{\"shutdown_now\":true}".into()))
        .await
        .unwrap();
    exited(&mut server, 10).await;
    assert!(!server.root.join("home/run/treadle.sock").exists());
    assert_exit(&server, "app quit");
}

#[tokio::test]
async fn the_lease_pushes_open_projects_when_a_client_opens_or_closes_one() {
    use futures_util::StreamExt;
    let server = Server::start(&["--no-lease"]).await;
    let stream = tokio::net::UnixStream::connect(server.root.join("home/run/treadle.sock"))
        .await
        .unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async("ws://localhost/api/lease", stream)
        .await
        .unwrap();
    let repo = |name: &str| {
        std::fs::canonicalize(server.root.join(name))
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let mut listed = async |expected: Vec<String>| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let message = tokio::time::timeout_at(deadline.into(), socket.next())
                .await
                .unwrap_or_else(|_| panic!("no project list {expected:?}"))
                .unwrap()
                .unwrap();
            let value: Value = serde_json::from_str(&message.into_text().unwrap()).unwrap();
            if value["projects"] == json!(expected) {
                return;
            }
        }
    };
    listed(vec![repo("one")]).await;
    let opened = server.open("two").await;
    listed(vec![repo("one"), repo("two")]).await;
    let closed = server
        .http
        .delete(format!(
            "http://localhost/api/projects/{}",
            opened["id"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert!(closed.status().is_success());
    listed(vec![repo("one")]).await;
}

#[tokio::test]
async fn a_second_app_quitting_leaves_the_server_running_for_the_first() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let mut server = Server::start(&["--lease-grace", "1"]).await;
    let mut main = lease(&server).await;
    let mut disposable = lease(&server).await;
    disposable
        .send(Message::Text("{\"shutdown_now\":true}".into()))
        .await
        .unwrap();
    assert!(
        disposable
            .next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("released")
    );
    drop(disposable);
    // Longer than the grace period: neither the quit nor an expiry may stop it.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(server.child.try_wait().unwrap().is_none());
    assert_eq!(server_info(&server).await["lease_state"], "connected");
    main.send(Message::Text("{\"heartbeat\":true}".into()))
        .await
        .unwrap();
    assert!(
        main.next()
            .await
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap()
            .contains("heartbeat"),
        "the first app keeps its lease"
    );
    main.send(Message::Text("{\"shutdown_now\":true}".into()))
        .await
        .unwrap();
    exited(&mut server, 10).await;
    assert_exit(&server, "app quit");
}

#[tokio::test]
async fn expired_lease_stops_server_and_headless_ignores_release_and_expiry() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let mut server = Server::start(&["--lease-grace", "1"]).await;
    drop(lease(&server).await);
    exited(&mut server, 4).await;
    assert_exit(&server, "no app for 1s and nothing running");
    let mut server = Server::start(&["--no-lease", "--lease-grace", "1"]).await;
    let mut socket = lease(&server).await;
    socket
        .send(Message::Text("{\"shutdown_now\":true}".into()))
        .await
        .unwrap();
    drop(socket);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(server.child.try_wait().unwrap().is_none());
}

#[tokio::test]
async fn server_restart_reopens_every_registered_tenant() {
    let mut server = Server::start(&["--no-lease"]).await;
    let one = server.open("one").await;
    let two = server.open("two").await;
    unsafe {
        libc::kill(server.child.id() as i32, libc::SIGTERM);
    }
    exited(&mut server, 10).await;
    let log = std::fs::File::create(server.root.join("restart.log")).unwrap();
    server.child = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args([
            "server",
            "--no-root",
            "--no-restore",
            "--no-lease",
            "--repo",
        ])
        .arg(server.root.join("one"))
        .env("TREADLE_HOME", server.root.join("home"))
        .env("TREADLE_FIXTURE_RUN", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(response) = server
            .http
            .get("http://localhost/api/projects")
            .send()
            .await
        {
            let listing: Value = response.json().await.unwrap();
            let projects = listing["projects"].as_array().unwrap();
            assert_eq!(projects.len(), 2);
            assert!(projects.iter().any(|p| p["id"] == one["id"]));
            assert!(projects.iter().any(|p| p["id"] == two["id"]));
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn opening_a_git_subdirectory_reuses_the_project_identity() {
    let server = Server::start(&["--no-lease"]).await;
    let one = server.open("one").await;
    assert!(
        Command::new("git")
            .args(["init", "--quiet"])
            .arg(server.root.join("one"))
            .status()
            .unwrap()
            .success()
    );
    support::create_fixture_dir(server.root.join("one/nested")).unwrap();
    let nested = server.open("one/nested").await;
    assert_eq!(nested["id"], one["id"]);
    assert_eq!(nested["repo"], one["repo"]);
    let listing: Value = server
        .http
        .get("http://localhost/api/projects")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listing["projects"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn memory_add_from_main_is_stored_by_the_server_as_the_user() {
    let server = Server::start(&["--no-lease"]).await;
    let project = server.open("one").await;
    let repo = server.root.join("one");
    std::fs::write(
        repo.join(".treadle/task.json"),
        json!({"task_id":"root", "repo":repo}).to_string(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_treadle"))
        .args([
            "memory",
            "add",
            "--kind",
            "fact",
            "--title",
            "Main checkout note",
            "--body",
            "Saved by API",
        ])
        .current_dir(&repo)
        .env("TREADLE_HOME", server.root.join("home"))
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_TASK")
        .env_remove("TREADLE_WORKTREE")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let notes: Value = server
        .http
        .get("http://localhost/api/memory")
        .header("X-Treadle-Project", project["id"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let note = notes
        .as_array()
        .unwrap()
        .iter()
        .find(|note| note["title"] == "Main checkout note")
        .unwrap();
    assert_eq!(note["author"], "user");
    assert_eq!(note["body"], "Saved by API");
    assert!(String::from_utf8_lossy(&output.stdout).contains(note["id"].as_str().unwrap()));
    assert!(!repo.join(".treadle/events.jsonl").exists());
}

#[tokio::test]
async fn one_term_or_shutdown_now_exits_a_busy_queue_after_hibernating_agents() {
    use futures_util::SinkExt;
    use std::os::unix::fs::PermissionsExt;
    use tokio_tungstenite::tungstenite::Message;
    for signal in [true, false] {
        let mut server = Server::prepared(&["--lease-grace", "60"], |root| {
            let repo = root.join("one");
            let git = |path: &std::path::Path, args: &[&str]| {
                let output = Command::new("git").current_dir(path).args(args).output().unwrap();
                assert!(output.status.success(), "{output:?}");
                String::from_utf8(output.stdout).unwrap().trim().to_owned()
            };
            git(&repo, &["init", "--quiet", "-b", "main"]);
            git(&repo, &["config", "user.name", "Test"]);
            git(&repo, &["config", "user.email", "test@example.invalid"]);
            std::fs::write(repo.join(".git/info/exclude"), ".treadle/\n").unwrap();
            std::fs::write(repo.join("file.txt"), "base\n").unwrap();
            git(&repo, &["add", "file.txt"]);
            git(&repo, &["commit", "--quiet", "-m", "base"]);
            let base = git(&repo, &["rev-parse", "HEAD"]);
            let worktree = repo.join(".treadle/worktrees/t1");
            git(&repo, &["worktree", "add", "--quiet", "-b", "treadle/t1", worktree.to_str().unwrap()]);
            support::create_fixture_dirs(worktree.join(".treadle")).unwrap();
            std::fs::write(worktree.join("file.txt"), "work\n").unwrap();
            git(&worktree, &["commit", "--quiet", "-am", "work"]);
            std::fs::write(repo.join(".treadle/state.json"), json!({
                "next_task":1, "tasks":[{
                    "id":"t1", "title":"Ready to merge", "module":"test", "prompt":"", "agent":null,
                    "steps":[], "worktree":worktree, "branch":"treadle/t1", "base_branch":"main", "base_sha":base,
                    "created_at":1, "dispatched_at":1, "exit_code":0
                }]
            }).to_string()).unwrap();
            let fake = root.join("fake-claude");
            std::fs::write(&fake, "#!/bin/sh\necho $$ > .treadle/agent.pid\nprintf 'Saved before shutdown\\n'\nexec sleep 300\n").unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(repo.join(".treadle/config.json"), json!({
                "hibernate":"off", "review":{"enabled":false},
                "agents":{"claude":{"command":fake}},
                "merge":{"check":"echo $$ > .treadle/check.pid; touch .treadle/check-started; exec sleep 300"}
            }).to_string()).unwrap();
        }).await;
        let project = server.open("one").await;
        let http = reqwest::Client::builder()
            .unix_socket(server.root.join("home/run/treadle.sock"))
            .default_headers(reqwest::header::HeaderMap::from_iter([(
                reqwest::header::HeaderName::from_static("x-treadle-project"),
                project["id"].as_str().unwrap().parse().unwrap(),
            )]))
            .build()
            .unwrap();
        let response = http
            .post("http://localhost/api/tasks/root/dispatch")
            .json(&json!({"agent":"claude"}))
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_success(),
            "{}",
            response.text().await.unwrap()
        );
        let response = http
            .post("http://localhost/api/merges")
            .json(&json!({"tasks":["t1"], "when_ready":true}))
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_success(),
            "{}",
            response.text().await.unwrap()
        );
        let repo = server.root.join("one");
        let worktree = repo.join(".treadle/worktrees/t1");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let state: Value = http
                .get("http://localhost/api/state")
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if worktree.join(".treadle/check-started").exists()
                && repo.join(".treadle/agent.pid").exists()
                && !state["tasks"][0]["diff"].is_null()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "queue and refresher did not start: {state}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let agent_pid: i32 = std::fs::read_to_string(repo.join(".treadle/agent.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let check_pid: i32 = std::fs::read_to_string(worktree.join(".treadle/check.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut socket = if signal {
            None
        } else {
            Some(lease(&server).await)
        };
        if signal {
            assert_eq!(
                unsafe { libc::kill(server.child.id() as i32, libc::SIGTERM) },
                0
            );
        } else {
            socket
                .as_mut()
                .unwrap()
                .send(Message::Text("{\"shutdown_now\":true}".into()))
                .await
                .unwrap();
        }
        exited(&mut server, 10).await;
        assert!(server.child.wait().unwrap().success());
        assert_exit(&server, if signal { "signal SIGTERM" } else { "app quit" });
        let root: Value =
            serde_json::from_slice(&std::fs::read(repo.join(".treadle/root.json")).unwrap())
                .unwrap();
        assert_eq!(root["hibernated"], true);
        assert!(repo.join(".treadle/snapshot.bin").metadata().unwrap().len() > 0);
        tokio::time::timeout(test_wait::LIMIT, async {
            while unsafe { libc::kill(agent_pid, 0) } == 0
                || unsafe { libc::kill(check_pid, 0) } == 0
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("agent and queue check stop after shutdown");
        assert!(!server.root.join("home/run/treadle.sock").exists());
    }
}

#[allow(dead_code)]
mod support;
