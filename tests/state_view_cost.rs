//! Cost of `/api/state` with a long settled history and peer tenants.
//!
//! The fixture is a project with 500 archived (settled) rows and a few live
//! tasks, plus three peer tenants with unsettled tasks, all in one machine
//! server. The measurement records numbers only: wall-clock budgets flake
//! under machine load.
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const SETTLED: usize = 500;
const LIVE: usize = 5;
const PEERS: [&str; 3] = ["peer1", "peer2", "peer3"];
const PEER_TASKS: usize = 5;
const CALLS: usize = 100;

struct Server {
    child: Child,
    root: PathBuf,
    http: reqwest::Client,
}

impl Server {
    async fn start(root: &Path, repo: &str) -> Self {
        let log = std::fs::File::create(root.join(format!("{repo}-server.log"))).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_treadle"))
            .args(["server", "--no-restore", "--no-lease", "--repo"])
            .arg(root.join(repo))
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
        let mut server = Self {
            child,
            root: root.to_owned(),
            http,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Ok(response) = server
                .http
                .get("http://localhost/api/projects")
                .send()
                .await
                && response.status().is_success()
                && let Ok(listing) = response.json::<Value>().await
                && listing["pid"].as_u64() == Some(u64::from(server.child.id()))
            {
                break;
            }
            assert!(
                server.child.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(root.join(format!("{repo}-server.log"))).unwrap()
            );
            assert!(Instant::now() < deadline, "server did not start");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        server
    }

    async fn open(&self, name: &str) -> String {
        let project: Value = self
            .http
            .post("http://localhost/api/projects")
            .json(&json!({"repo": self.root.join(name)}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(project.get("error").is_none(), "open {name}: {project}");
        project["id"].as_str().unwrap().to_owned()
    }

    async fn state(&self, project: &str) -> Value {
        let response = self
            .http
            .get("http://localhost/api/state")
            .header("X-Treadle-Project", project)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{response:?}");
        response.json().await.unwrap()
    }

    fn stop(&mut self) {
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
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = support::cleanup_fixture(&self.root);
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn record(id: &str, settled: bool) -> Value {
    json!({
        "id": id,
        "title": format!("Task {id}"),
        "module": "core",
        "prompt": "Measure the state view.",
        "agent": "claude",
        "steps": [],
        "settled": settled,
        "settled_at": settled.then(|| now_ms() - 3_600_000),
        "worktree": null,
        "branch": null,
        "base_sha": null,
        "created_at": 1,
        "dispatched_at": null,
        "exit_code": null,
    })
}

fn write_state(repo: &Path, tasks: Vec<Value>) {
    support::create_fixture_dirs(repo.join(".treadle")).unwrap();
    std::fs::write(
        repo.join(".treadle/state.json"),
        serde_json::to_vec(&json!({"next_task": tasks.len() + 1, "tasks": tasks})).unwrap(),
    )
    .unwrap();
}

/// Writes `count` archived rows whose summaries are copies of `template`.
fn seed_archive(dot: &Path, template: &Value, count: usize) {
    use std::os::unix::fs::PermissionsExt;
    let path = dot.join("archive.db");
    let mut db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS settled (
            id TEXT PRIMARY KEY, title TEXT NOT NULL, module TEXT NOT NULL,
            branch TEXT, merged_commit TEXT, settled_at INTEGER,
            added INTEGER NOT NULL, removed INTEGER NOT NULL, files INTEGER NOT NULL,
            workspace TEXT, review_of TEXT, summary TEXT NOT NULL, record BLOB NOT NULL
        );
        CREATE INDEX IF NOT EXISTS settled_workspace ON settled(workspace);
        CREATE INDEX IF NOT EXISTS settled_review_of ON settled(review_of);
        CREATE TABLE IF NOT EXISTS blobs (
            task_id TEXT NOT NULL REFERENCES settled(id) ON DELETE CASCADE,
            kind TEXT NOT NULL CHECK(kind IN ('report','diff','screen','review','merge_log','check_log')),
            name TEXT NOT NULL, data BLOB NOT NULL, PRIMARY KEY(task_id,kind,name)
        );",
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    for n in 1..=count {
        let id = format!("t{n}");
        let task = record(&id, true);
        let mut summary = template.clone();
        summary["id"] = json!(id);
        summary["title"] = task["title"].clone();
        tx.execute(
            "INSERT INTO settled
            (id,title,module,branch,merged_commit,settled_at,added,removed,files,workspace,review_of,summary,record)
            VALUES (?1,?2,'core',NULL,NULL,?3,0,0,0,NULL,NULL,?4,?5)",
            rusqlite::params![
                id,
                task["title"].as_str().unwrap(),
                task["settled_at"].as_u64().unwrap() as i64,
                summary.to_string(),
                zstd::stream::encode_all(serde_json::to_vec(&task).unwrap().as_slice(), 6)
                    .unwrap(),
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(db);
    for suffix in ["", "-wal", "-shm"] {
        let file = PathBuf::from(format!("{}{suffix}", path.display()));
        if file.exists() {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}

/// Builds the project folders and returns the summary a settled task gets on
/// the board, read from a real server so it stays in step with `TaskView`.
async fn fixture() -> Fixture {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = PathBuf::from(format!(
        "/tmp/tr-state-cost-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        now_ms()
    ));
    support::create_fixture_dirs(&root).unwrap();
    let fixture = Fixture { root: root.clone() };
    write_state(&root.join("template"), vec![record("t1", true)]);
    let template = {
        let mut server = Server::start(&root, "template").await;
        let project = server.open("template").await;
        let state = server.state(&project).await;
        let view = state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == "t1")
            .unwrap_or_else(|| panic!("template task missing: {state}"))
            .clone();
        assert_eq!(view["settled"], true, "{view}");
        server.stop();
        view
    };
    let main = root.join("main");
    write_state(
        &main,
        (SETTLED + 1..=SETTLED + LIVE)
            .map(|n| record(&format!("t{n}"), false))
            .collect(),
    );
    seed_archive(&main.join(".treadle"), &template, SETTLED);
    for peer in PEERS {
        write_state(
            &root.join(peer),
            (1..=PEER_TASKS)
                .map(|n| record(&format!("t{n}"), false))
                .collect(),
        );
    }
    fixture
}

/// Opens the main project and its peers; returns the main project's id.
async fn open_all(server: &Server) -> String {
    let main = server.open("main").await;
    for peer in PEERS {
        server.open(peer).await;
    }
    main
}

fn settled_rows(state: &Value) -> usize {
    state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|task| task["settled"] == true)
        .count()
}

fn percentile(sorted: &[Duration], fraction: f64) -> Duration {
    let rank = ((sorted.len() as f64 * fraction).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

#[tokio::test]
async fn measure_state_view_with_settled_history_and_peer_tenants() {
    let fixture = fixture().await;
    let server = Server::start(&fixture.root, "main").await;
    let main = open_all(&server).await;
    // Let every tenant's ticker run once before timing.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    for _ in 0..5 {
        let state = server.state(&main).await;
        assert_eq!(settled_rows(&state), SETTLED);
        assert_eq!(state["tasks"].as_array().unwrap().len(), SETTLED + LIVE);
    }
    let mut samples = Vec::with_capacity(CALLS);
    for _ in 0..CALLS {
        // Time the server's answer, not this test's JSON parse.
        let started = Instant::now();
        let response = server
            .http
            .get("http://localhost/api/state")
            .header("X-Treadle-Project", &main)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{response:?}");
        let body = response.bytes().await.unwrap();
        samples.push(started.elapsed());
        let state: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(settled_rows(&state), SETTLED);
    }
    samples.sort();
    let median = percentile(&samples, 0.5);
    let p95 = percentile(&samples, 0.95);
    println!(
        "state_view_cost: calls={CALLS} settled={SETTLED} peers={} median_ms={:.2} p95_ms={:.2} max_ms={:.2}",
        PEERS.len(),
        median.as_secs_f64() * 1e3,
        p95.as_secs_f64() * 1e3,
        samples.last().unwrap().as_secs_f64() * 1e3,
    );
}

#[tokio::test]
async fn state_view_with_no_archive_change_opens_no_sqlite() {
    let fixture = fixture().await;
    let server = Server::start(&fixture.root, "main").await;
    let main = open_all(&server).await;
    assert_eq!(settled_rows(&server.state(&main).await), SETTLED);
    // Any sqlite open of the archive from here on fails: it is no longer a file.
    let dot = fixture.root.join("main/.treadle");
    std::fs::rename(dot.join("archive.db"), dot.join("archive.db.moved")).unwrap();
    support::create_fixture_dir(dot.join("archive.db")).unwrap();
    for _ in 0..3 {
        assert_eq!(
            settled_rows(&server.state(&main).await),
            SETTLED,
            "the board reads the cached archive rows"
        );
    }
    let log = std::fs::read_to_string(fixture.root.join("main-server.log")).unwrap();
    assert!(
        !log.contains("could not read archive summaries"),
        "state view opened the archive: {log}"
    );
}

#[tokio::test]
async fn state_view_takes_no_check_slot_gate() {
    use std::os::fd::AsRawFd;
    let fixture = fixture().await;
    let server = Server::start(&fixture.root, "main").await;
    let main = open_all(&server).await;
    // Every tenant's ticker reads its slot pool and builds its board.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    let gates: Vec<_> = std::iter::once("main")
        .chain(PEERS)
        .map(|repo| {
            let slots = fixture.root.join(repo).join(".treadle/check-slots");
            support::create_fixture_dirs(&slots).unwrap();
            let gate = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(slots.join("gate"))
                .unwrap();
            assert_eq!(unsafe { libc::flock(gate.as_raw_fd(), libc::LOCK_EX) }, 0);
            gate
        })
        .collect();
    // A state view that takes any tenant's gate now waits for this test.
    for _ in 0..3 {
        let state: Value = server
            .http
            .get("http://localhost/api/state")
            .header("X-Treadle-Project", &main)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .expect("state view waited for a check-slot gate")
            .json()
            .await
            .unwrap();
        assert_eq!(settled_rows(&state), SETTLED);
    }
    drop(gates);
}

#[allow(dead_code)]
mod support;
