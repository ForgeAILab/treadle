use super::*;
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Daemon {
    child: Child,
    root: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGTERM);
        }
        let _ = self.child.wait();
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.root);
    }
}

fn saved(updates: &Receiver<Update>) -> Config {
    let deadline = crate::test_wait::deadline();
    loop {
        if let Ok(update) = updates.try_recv() {
            return update.saved.expect("scoped write failed");
        }
        assert!(Instant::now() < deadline, "scoped write timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn scoped_resets_remove_only_the_key_preserve_order_and_restore_inheritance() {
    let root = PathBuf::from("/tmp").join(format!(
        "tso-{}-{}",
        std::process::id(),
        crate::workspace_report::now_ms()
    ));
    crate::fixture_cleanup::create_fixture_dirs(root.join("repo/.treadle")).unwrap();
    crate::fixture_cleanup::create_fixture_dirs(root.join("home")).unwrap();
    let repo = root.join("repo");
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let global_path = root.join("home/config.json");
    let project_path = repo.join(".treadle/config.json");
    let global = "{\n  \"notify\" : {\"waiting\":false,\"done\":true},\n  \"max_workers\":3,\n  \"allow_yolo\" : true\n}\n";
    let project = "{\n  \"notify\" : {\"waiting\":true,\"done\":false},\n  \"max_workers\":9,\n  \"allow_yolo\" : false\n}\n";
    fs::write(&global_path, global).unwrap();
    fs::write(&project_path, project).unwrap();
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/debug/treadle");
    let child = Command::new(cli)
        .args([
            "server",
            "--no-lease",
            "--no-root",
            "--no-restore",
            "--repo",
        ])
        .arg(&repo)
        .env("TREADLE_HOME", root.join("home"))
        .env("TREADLE_FIXTURE_RUN", "1")
        .env("HOME", root.join("home"))
        .env_remove("TREADLE_SOCKET")
        .env_remove("TREADLE_URL")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _daemon = Daemon { child, root };
    let deadline = crate::test_wait::deadline();
    let (endpoint, config) = loop {
        let marker = fs::read(repo.join(".treadle/daemon.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if let Some(socket) = marker.as_ref().and_then(|marker| marker["socket"].as_str()) {
            let endpoint = Endpoint::unix(socket)
                .project(marker.as_ref().unwrap()["project"].as_str().unwrap());
            if let Ok(config) =
                daemon::request_json::<Config>(&endpoint, "GET", "/api/config/scopes", None)
            {
                break (endpoint, config);
            }
        }
        assert!(Instant::now() < deadline, "fixture daemon did not start");
        std::thread::sleep(Duration::from_millis(10));
    };
    let (writer, updates) = Writer::new();
    writer.seed(&endpoint, config.global_config());
    writer.seed(&endpoint, config);
    writer.operation(
        &endpoint,
        false,
        "max-workers",
        Config::row_path("max-workers"),
        None,
        None,
    );
    let inherited = saved(&updates);
    assert_eq!(inherited.max_workers, 3);
    assert!(!inherited.row_overridden("max-workers"));
    assert_eq!(fs::read_to_string(&global_path).unwrap(), global);
    let project_without_workers = project.replace("\n  \"max_workers\":9,", "");
    assert_eq!(
        fs::read_to_string(&project_path).unwrap(),
        project_without_workers
    );

    writer.operation(
        &endpoint,
        true,
        "max-workers",
        Config::row_path("max-workers"),
        None,
        None,
    );
    assert_eq!(saved(&updates).max_workers, Config::default().max_workers);
    assert_eq!(
        fs::read_to_string(&global_path).unwrap(),
        global.replace("\n  \"max_workers\":3,", "")
    );
    assert_eq!(
        fs::read_to_string(&project_path).unwrap(),
        project_without_workers
    );

    let before = writer.desired_scoped(&endpoint, false).unwrap();
    writer.enqueue(&endpoint, "max-workers", &before, &before);
    let explicit = saved(&updates);
    assert_eq!(explicit.max_workers, 6);
    assert!(explicit.row_overridden("max-workers"));
    assert_eq!(explicit.layers.as_ref().unwrap().project["max_workers"], 6);

    writer.operation(
        &endpoint,
        false,
        "notify-done",
        Config::row_path("notify-done"),
        None,
        None,
    );
    let inherited = saved(&updates);
    assert!(inherited.notify.done);
    assert!(!inherited.row_overridden("notify-done"));
    assert_eq!(
        inherited.layers.as_ref().unwrap().project["notify"]["waiting"],
        true
    );
    assert!(
        fs::read_to_string(&project_path)
            .unwrap()
            .starts_with("{\n  \"notify\" : {\"waiting\":true},")
    );
    let project_after_reset = fs::read_to_string(&project_path).unwrap();
    writer.operation(
        &endpoint,
        true,
        "notify-done",
        Config::row_path("notify-done"),
        None,
        None,
    );
    assert!(!saved(&updates).notify.done);
    assert_eq!(
        fs::read_to_string(&project_path).unwrap(),
        project_after_reset
    );
    assert_eq!(
        fs::read_to_string(&global_path).unwrap(),
        "{\n  \"notify\" : {\"waiting\":false},\n  \"allow_yolo\" : true\n}\n"
    );
}
