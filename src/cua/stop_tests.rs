use super::*;
use std::time::{Duration, Instant};

/// Exits on SIGTERM and leaves a marker, so the test can tell SIGTERM ended it.
const PLAIN: &str =
    "trap 'echo > terminated-$$; exit 0' TERM; echo > ready-$$; while :; do sleep 1; done";
/// Ignores SIGTERM, with a grandchild in the same group that ignores it too.
const TRAPPING: &str = "trap '' TERM; sleep 120 & echo > ready-$$; exec sleep 120";

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "treadle-cua-stop-{}-{}",
            std::process::id(),
            crate::sessions::uuid().unwrap()
        ));
        crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
        Self(path)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
    }
}

fn launch(service: &Service, dir: &Dir, task: &str, script: &str) -> i32 {
    let result = service
        .execute(
            task,
            &dir.0,
            Action::Launch {
                build: None,
                path: "/bin/sh".into(),
                env: vec![],
                args: vec!["-c".into(), script.into()],
            },
        )
        .unwrap();
    let pid = result["pid"].as_i64().unwrap() as i32;
    let ready = dir.0.join(format!("ready-{pid}"));
    crate::test_wait::until("the app to become ready", || ready.exists().then_some(()));
    pid
}

fn group_alive(pgid: i32) -> bool {
    unsafe { libc::kill(-pgid, 0) == 0 }
}

/// Records how long after `start` each group disappeared.
fn watch(groups: Vec<i32>, start: Instant) -> std::thread::JoinHandle<HashMap<i32, Duration>> {
    std::thread::spawn(move || {
        let mut gone = HashMap::new();
        let deadline = start + crate::test_wait::LIMIT;
        while gone.len() < groups.len() && Instant::now() < deadline {
            for &pgid in &groups {
                if !gone.contains_key(&pgid) && !group_alive(pgid) {
                    gone.insert(pgid, start.elapsed());
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        gone
    })
}

/// True once `pid` has exited and waits, unreaped, for its parent.
fn exited_unreaped(pid: i32) -> bool {
    let stat = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&stat.stdout)
        .trim_start()
        .starts_with('Z')
}

fn assert_reaped(pid: i32) {
    assert!(!group_alive(pid), "group {pid} still has members");
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "app {pid} still exists");
    assert_eq!(
        unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
        -1,
        "app {pid} was left unreaped"
    );
}

#[test]
fn stop_ends_a_plain_app_with_sigterm_and_kills_a_trapping_one_after_three_seconds() {
    let dir = Dir::new();
    let service = Service::default();
    let plain = launch(&service, &dir, "t1", PLAIN);
    let trapping = launch(&service, &dir, "t1", TRAPPING);
    let other = launch(&service, &dir, "t2", PLAIN);
    let start = Instant::now();
    let watcher = watch(vec![plain, trapping], start);
    service.stop("t1");
    let elapsed = start.elapsed();
    let gone = watcher.join().unwrap();
    // The lower bounds show the grace period; the upper bound only rules out
    // a hang, so it is the shared budget.
    assert!(elapsed >= Duration::from_secs(3), "{elapsed:?}");
    assert!(elapsed < crate::test_wait::LIMIT, "{elapsed:?}");
    assert!(
        dir.0.join(format!("terminated-{plain}")).exists(),
        "SIGTERM handler ran"
    );
    // SIGTERM ended the plain app before the grace ran out for the trapping one.
    assert!(gone[&plain] < gone[&trapping], "{gone:?}");
    assert!(gone[&trapping] >= Duration::from_secs(3), "{gone:?}");
    assert_reaped(plain);
    assert_reaped(trapping);
    assert!(!service.has_children("t1"));
    assert!(service.has_children("t2"), "another task's app was stopped");
    assert!(group_alive(other));
    service.stop("t2");
    assert_reaped(other);
}

#[test]
fn stop_all_ends_every_tasks_groups_within_one_grace_period() {
    let dir = Dir::new();
    let service = Service::default();
    let plain = [
        launch(&service, &dir, "t1", PLAIN),
        launch(&service, &dir, "t2", PLAIN),
        launch(&service, &dir, crate::daemon::ROOT, PLAIN),
    ];
    let trapping = [
        launch(&service, &dir, "t1", TRAPPING),
        launch(&service, &dir, "t2", TRAPPING),
    ];
    let start = Instant::now();
    let watcher = watch(plain.into_iter().chain(trapping).collect(), start);
    service.stop_all();
    let elapsed = start.elapsed();
    let gone = watcher.join().unwrap();
    assert!(elapsed >= Duration::from_secs(3), "{elapsed:?}");
    assert!(elapsed < crate::test_wait::LIMIT, "{elapsed:?}");
    // One shared deadline, not three seconds for each task: every task's plain
    // app got SIGTERM and ended before any trapping app was killed. Stopping
    // the tasks one after another would end a later task's plain app only
    // after an earlier task's grace period.
    let last_plain = plain.iter().map(|pid| gone[pid]).max().unwrap();
    let first_trapping = trapping.iter().map(|pid| gone[pid]).min().unwrap();
    assert!(last_plain < first_trapping, "{gone:?}");
    for pid in plain {
        assert!(
            dir.0.join(format!("terminated-{pid}")).exists(),
            "SIGTERM handler ran for {pid}"
        );
    }
    for pid in plain.into_iter().chain(trapping) {
        assert_reaped(pid);
    }
    for task in ["t1", "t2", crate::daemon::ROOT] {
        assert!(!service.has_children(task));
    }
    assert!(service.owners().is_empty());
}

#[test]
fn stopping_apps_that_already_exited_returns_at_once() {
    let dir = Dir::new();
    let service = Service::default();
    let pid = launch(&service, &dir, "t1", "echo > ready-$$");
    crate::test_wait::until("the app to exit", || exited_unreaped(pid).then_some(()));
    let start = Instant::now();
    service.stop("t1");
    service.stop_all();
    // Time is the only signal here, so the bound is the shared budget: it
    // rules out a hang, not a wait of the 3 s grace period.
    assert!(start.elapsed() < crate::test_wait::LIMIT);
    assert_reaped(pid);
}
