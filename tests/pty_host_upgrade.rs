#![cfg(unix)]

use std::{path::PathBuf, process::Command, sync::OnceLock};

#[allow(dead_code)]
mod support;

#[allow(dead_code)]
#[path = "../src/test_wait.rs"]
mod test_wait;

fn artifacts() -> &'static PathBuf {
    static BUILDS: OnceLock<PathBuf> = OnceLock::new();
    BUILDS.get_or_init(|| {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let output = Command::new("python3")
            .arg(repo.join("scripts/pty-host-upgrade-fixture.py"))
            .arg("--repo")
            .arg(&repo)
            .arg("--output")
            .arg(repo.join("target/pty-host-upgrade"))
            .output()
            .expect("build isolated A/B fixtures");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    })
}

fn scenario(name: &str) {
    let output = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/pty_host_protocol/upgrade.py"
        ))
        .args(["--case", name, "--artifacts"])
        .arg(artifacts())
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("TREADLE_TEST_BUILD_ID", env!("TREADLE_BUILD_ID"))
        .output()
        .expect("run disposable upgrade scenario");
    assert!(
        output.status.success(),
        "{name}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn distinct_builds_start_two_tenants_with_agents_shells_runs_and_descendants() {
    scenario("tenants");
}

#[test]
fn real_binary_handoff_preserves_identity_both_screens_history_and_split_query_owner() {
    scenario("swap");
}

#[test]
fn lost_input_acknowledgements_and_stale_epochs_never_replay_human_input() {
    scenario("input_loss");
}

#[test]
fn ring_overflow_resize_ordered_tail_and_gap_exit_reconcile_through_replacement() {
    scenario("overflow");
}

#[test]
fn pause_and_close_wake_keep_the_known_session_and_retire_only_an_empty_old_host() {
    scenario("lifecycle");
}

#[test]
fn failed_launch_incompatibility_rollback_and_hard_kills_preserve_or_report_children() {
    scenario("failures");
}

#[test]
fn fixture_app_lease_heartbeats_while_the_test_thread_waits() {
    scenario("lease_heartbeats");
}

#[test]
fn real_checks_fence_the_swap_and_quit_or_idle_lease_expiry_close_every_tenant() {
    scenario("checks_quit");
}

#[test]
fn orphan_output_and_reconnect_cancel_expiry_including_at_the_commit_deadline() {
    scenario("timer_races");
}

#[test]
fn quiet_and_paused_agents_shells_and_runs_close_durably_and_wake_only_explicitly() {
    scenario("orphan_receipts");
}

#[test]
fn integrated_one_six_twenty_four_terminal_history_budget_and_disk_paging() {
    let result = artifacts()
        .parent()
        .unwrap()
        .join("check-measurements.json");
    let output = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/pty_host_protocol/measure.py"
        ))
        .arg("--artifacts")
        .arg(artifacts())
        .arg("--output")
        .arg(&result)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("TREADLE_TEST_BUILD_ID", env!("TREADLE_BUILD_ID"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let measured: serde_json::Value =
        serde_json::from_slice(&std::fs::read(result).unwrap()).unwrap();
    assert_eq!(measured["rows"].as_array().unwrap().len(), 5);
    assert!(
        measured["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["all_started"] == true && row["live_screens_unchanged"] == true)
    );
}

#[test]
fn panic_teardown_reaps_a_real_host_and_deletes_its_immutable_copy_and_home() {
    let root = PathBuf::from(format!(
        "/tmp/treadle-cleanup-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    support::create_fixture_dir(&root).unwrap();
    let pid = std::sync::Mutex::new(None);
    let result = std::panic::catch_unwind(|| {
        let _owner = support::FixtureRoot::new(root.clone()).unwrap();
        let hosts = root.join("home/run/pty-hosts");
        let output = Command::new(env!("CARGO_BIN_EXE_treadle-pty-host"))
            .args(["--publish-and-launch", "--directory"])
            .arg(&hosts)
            .args(["--machine", "cleanup", "--host", "owned"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let started: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        *pid.lock().unwrap() = started["pid"].as_i64();
        test_wait::until("fixture host manifest", || {
            hosts.join("owned/host.json").exists().then_some(())
        });
        panic!("exercise fixture panic teardown");
    });
    assert!(result.is_err());
    assert!(!root.exists(), "immutable host copy kept the home behind");
    let pid = pid.into_inner().unwrap().unwrap() as i32;
    test_wait::until("host reaped after panic teardown", || {
        ((unsafe { libc::kill(pid, 0) }) != 0).then_some(())
    });
}

#[test]
fn cleanup_refuses_roots_it_did_not_create_and_preserves_their_files() {
    let root = PathBuf::from(format!(
        "/tmp/treadle-cleanup-refusal-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _owner = support::FixtureRoot::new(root.clone()).unwrap();
    let unowned = root.join("unowned");
    std::fs::create_dir(&unowned).unwrap();
    std::fs::write(unowned.join("keep"), "must survive refused cleanup").unwrap();
    assert_eq!(
        support::cleanup_fixture(&unowned).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        std::fs::read_to_string(unowned.join("keep")).unwrap(),
        "must survive refused cleanup"
    );
    support::create_fixture_dirs(&unowned).unwrap();
    assert!(support::require_owned_root(&unowned).is_err());
    let link = root.join("link");
    std::os::unix::fs::symlink(&unowned, &link).unwrap();
    assert_eq!(
        support::cleanup_fixture(&link).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(unowned.join("keep").exists());
    let replaced = root.join("replaced");
    support::create_fixture_dir(&replaced).unwrap();
    let original = root.join("original");
    std::fs::rename(&replaced, &original).unwrap();
    std::fs::create_dir(&replaced).unwrap();
    std::fs::write(replaced.join("keep"), "replacement directory").unwrap();
    assert_eq!(
        support::cleanup_fixture(&replaced).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(replaced.join("keep").exists());
    let cache = root.join("target/pty-host-upgrade");
    support::create_fixture_dirs(&cache).unwrap();
    std::fs::write(cache.join("keep"), "build artifact").unwrap();
    assert_eq!(
        support::cleanup_fixture(&cache).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(cache.join("keep").exists());
}
