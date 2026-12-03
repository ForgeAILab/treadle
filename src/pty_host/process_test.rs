#[test]
fn independent_client_proves_standalone_host_reconnect_and_receipt_lifecycle() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/pty_host/process_probe.py"
        ))
        .arg(env!("CARGO_BIN_EXE_treadle-pty-host"))
        .output()
        .expect("run independent host client");
    assert!(
        output.status.success(),
        "host process probe:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn signed_immutable_copies_survive_bundle_replacement_and_only_retire_after_ack() {
    let output = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/pty_host/package_probe.py"
        ))
        .arg(env!("CARGO_BIN_EXE_treadle-pty-host"))
        .output()
        .expect("run host packaging probe");
    assert!(
        output.status.success(),
        "host packaging probe:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
