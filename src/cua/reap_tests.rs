use super::reap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "treadle-reap-{}-{}",
                std::process::id(),
                crate::sessions::uuid().unwrap()
            ));
        crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
        Self(path)
    }
    /// A fixture run owned by the app `pid`, with an optional server marker.
    fn run(&self, parent: &str, app: u32, created: u64, server: Option<u32>) -> PathBuf {
        let run = self
            .0
            .join(parent)
            .join(format!("treadle-fixture-{app}-{created}"));
        crate::fixture_cleanup::create_fixture_dirs(run.join("home/.treadle/run")).unwrap();
        if let Some(pid) = server {
            std::fs::write(
                run.join("home/.treadle/run/server.json"),
                format!(r#"{{"build_id":"test","pid":{pid},"socket":"/unused"}}"#),
            )
            .unwrap();
        }
        run
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
    }
}

fn dead_pid() -> u32 {
    let mut child = Command::new("/usr/bin/true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

#[test]
fn owned_fixture_teardown_removes_immutable_host_copies() {
    use std::os::unix::fs::PermissionsExt;
    let root = Root::new();
    let run = root.run("review", dead_pid(), 1, None);
    let bin = run.join("home/.treadle/run/pty-hosts/bin/fixture-build");
    crate::fixture_cleanup::create_fixture_dirs(&bin).unwrap();
    std::fs::write(bin.join("treadle-pty-host"), "fixture copy").unwrap();
    std::fs::set_permissions(
        bin.join("treadle-pty-host"),
        std::fs::Permissions::from_mode(0o500),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o500)).unwrap();
    reap::tear_down(&[run.clone()], crate::test_wait::LIMIT);
    assert!(!run.exists());
}

/// Starts `command` as a `setsid` child, so it leads its own group as
/// Codex's daemons do.
fn start(mut command: Command, cwd: &Path) -> Child {
    use std::os::unix::process::CommandExt;
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    command.spawn().unwrap()
}

fn shell(cwd: &Path, script: &str) -> Child {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    start(command, cwd)
}

/// This test binary, sleeping with `HOME` set. macOS hides a platform
/// binary's environment (`/bin/sleep`), but not this one's.
fn sleeper(home: &Path) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "cua::reap_tests::sleep_when_asked", "--ignored"])
        .env("TREADLE_REAP_SLEEP", "1")
        .env("HOME", home);
    start(command, Path::new("/"))
}

#[test]
#[ignore = "helper: sleeps only when the reap tests start it"]
fn sleep_when_asked() {
    if std::env::var_os("TREADLE_REAP_SLEEP").is_some() {
        std::thread::sleep(Duration::from_secs(120));
    }
}

fn exited(child: &mut Child) -> bool {
    let deadline = crate::test_wait::deadline();
    while Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn end(mut child: Child) {
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
}

#[test]
fn sweep_ends_groups_under_stale_fixtures_and_spares_runs_with_a_live_owner() {
    let root = Root::new();
    let now = crate::model::now_ms();
    let dead = dead_pid();
    let me = std::process::id();
    let stale = root.run("t1-fixture", dead, now, Some(dead_pid()));
    let top_level = root.run(".", dead, now + 1, None);
    let live_app = root.run("t1-fixture", me, now + 2, Some(dead));
    let live_server = root.run("t1-fixture", dead, now + 3, Some(me));
    // A live process that started after the run was made only reuses its pid.
    let mut reused = shell(&root.0, "exec sleep 120");
    let reused_pid = root.run("t1-fixture", reused.id(), now - 60_000, None);
    crate::fixture_cleanup::create_fixture_dirs(stale.join("home/work")).unwrap();
    let mut by_environment = sleeper(&stale.join("home"));
    let mut by_cwd = shell(&stale.join("home/work"), "exec sleep 120");
    let mut top = shell(&top_level.join("home"), "exec sleep 120");
    let mut spared: Vec<_> = [&live_app, &live_server]
        .into_iter()
        .flat_map(|run| {
            [
                sleeper(&run.join("home")),
                shell(&run.join("home"), "exec sleep 120"),
            ]
        })
        .collect();

    let mut removed = reap::sweep(std::slice::from_ref(&root.0));
    removed.sort();
    let mut expected = vec![stale.clone(), top_level.clone(), reused_pid.clone()];
    expected.sort();
    assert_eq!(removed, expected);
    assert!(!stale.exists() && !top_level.exists());
    assert!(exited(&mut by_environment), "HOME under a stale fixture");
    assert!(exited(&mut by_cwd), "cwd under a stale fixture");
    assert!(exited(&mut top), "fixture directly under the root");
    assert!(live_app.exists() && live_server.exists());
    assert!(
        reused.try_wait().unwrap().is_none(),
        "not under the fixture"
    );
    end(reused);
    for child in &mut spared {
        assert!(
            child.try_wait().unwrap().is_none(),
            "a live fixture's child"
        );
    }
    for child in spared {
        end(child);
    }
}

#[test]
fn tear_down_kills_a_group_that_ignores_sigterm_and_leaves_others_alone() {
    let root = Root::new();
    let run = root.run(
        "t2-fixture",
        std::process::id(),
        crate::model::now_ms(),
        None,
    );
    let home = run.join("home");
    let ready = root.0.join("ready");
    let mut stubborn = shell(
        &home,
        &format!(
            "trap '' TERM; sleep 120 & echo > '{}'; exec sleep 120",
            ready.display()
        ),
    );
    let mut outside = shell(&root.0, "exec sleep 120");
    crate::test_wait::until("the stubborn child to trap SIGTERM", || {
        ready.exists().then_some(())
    });
    let start = Instant::now();
    reap::tear_down(std::slice::from_ref(&run), Duration::from_millis(300));
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert!(exited(&mut stubborn));
    assert_eq!(
        unsafe { libc::kill(-(stubborn.id() as i32), 0) },
        -1,
        "its background child in the same group was killed too"
    );
    assert!(!run.exists());
    assert!(outside.try_wait().unwrap().is_none(), "an unrelated group");
    end(outside);
}

#[test]
fn this_process_group_is_never_a_target() {
    let root = Root::new();
    let run = root.run(
        "t3-fixture",
        std::process::id(),
        crate::model::now_ms(),
        None,
    );
    let home = run.join("home");
    // Same group as the test process: the fixture app is in this position.
    let mut sibling = Command::new("/bin/sleep")
        .arg("120")
        .current_dir(&home)
        .spawn()
        .unwrap();
    let mut own = sleeper(&home);
    let groups = reap::groups_under(std::slice::from_ref(&home));
    assert_eq!(groups, vec![own.id() as i32]);
    assert!(sibling.try_wait().unwrap().is_none());
    let _ = sibling.kill();
    let _ = sibling.wait();
    let _ = own.kill();
    let _ = own.wait();
}

#[test]
fn stale_needs_a_fixture_name_and_this_users_dead_owners() {
    let root = Root::new();
    let dead = dead_pid();
    crate::fixture_cleanup::create_fixture_dirs(root.0.join("t4/treadle-fixture-x-1/home"))
        .unwrap();
    crate::fixture_cleanup::create_fixture_dirs(root.0.join("t4/treadle-fixture-1/home")).unwrap();
    crate::fixture_cleanup::create_fixture_dirs(root.0.join("t4/deeper/treadle-fixture-1-1/home"))
        .unwrap();
    crate::fixture_cleanup::create_fixture_dirs(root.0.join("t4/other-1-1/home")).unwrap();
    let stale = root.run("t4", dead, 5, None);
    assert_eq!(reap::stale(std::slice::from_ref(&root.0)), vec![stale]);
}
