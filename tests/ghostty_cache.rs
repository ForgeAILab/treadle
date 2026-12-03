#![cfg(unix)]

use std::process::Command;

#[test]
fn upgrade_fixture_cache_enforces_offline_reuse_and_clear_failures() {
    let output = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/scripts/pty-host-upgrade-fixture.py"
        ))
        .args(["--repo", env!("CARGO_MANIFEST_DIR"), "--self-test"])
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("run Ghostty cache self-tests");
    assert!(
        output.status.success(),
        "Ghostty cache self-tests failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
