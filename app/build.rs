#[path = "../build.rs"]
mod build_id;

fn main() {
    build_id::main();
    println!("cargo:rerun-if-changed=../build.rs");
    println!("cargo:rustc-check-cfg=cfg(macos_sdk_26_or_later)");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let sdk = std::env::var("SDKROOT").unwrap_or_else(|_| "macosx".into());
        let version = std::process::Command::new("xcrun")
            .args(["--sdk", &sdk, "--show-sdk-version"])
            .output()
            .ok();
        if version
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|version| version.trim().split('.').next()?.parse::<u32>().ok())
            .is_some_and(|major| major >= 26)
        {
            println!("cargo:rustc-cfg=macos_sdk_26_or_later");
        }
    }
}
