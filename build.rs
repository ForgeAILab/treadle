use std::{env, fs, path::PathBuf, process::Command};
#[path = "src/cua/native/build.rs"]
mod cua_native;

pub fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    if manifest.join("src/daemon").is_dir()
        && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        println!("cargo:rustc-link-arg-bin=treadle-pty-host=-Wl,-dead_strip_dylibs");
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        let source = manifest.join("src/shell_ports.c");
        let object = output.join("shell_ports.o");
        assert!(
            Command::new("xcrun")
                .args(["clang", "-Wall", "-Wextra", "-Werror", "-c"])
                .arg(&source)
                .arg("-o")
                .arg(&object)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("ar")
                .arg("crs")
                .arg(output.join("libshell_ports.a"))
                .arg(object)
                .status()
                .unwrap()
                .success()
        );
        println!("cargo:rerun-if-changed={}", source.display());
        println!("cargo:rustc-link-search=native={}", output.display());
        println!("cargo:rustc-link-lib=static=shell_ports");
        println!("cargo:rustc-link-lib=proc");
        cua_native::build(&manifest, &output);
    }
    let repo = if manifest.join("src/daemon").is_dir() {
        manifest
    } else {
        manifest.parent().unwrap().to_path_buf()
    };
    let package = fs::read_to_string(repo.join("Cargo.toml")).unwrap();
    let version = package
        .lines()
        .find_map(|line| line.strip_prefix("version = "))
        .unwrap()
        .trim_matches('"');
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let commit = git(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let mut id = format!("{version}+{commit}");
    if let Ok(stamp) = env::var("TREADLE_BUNDLE_STAMP")
        && !stamp.is_empty()
    {
        id.push('.');
        id.push_str(&stamp);
    }
    println!("cargo:rustc-env=TREADLE_BUILD_ID={id}");
    println!("cargo:rerun-if-env-changed=TREADLE_BUNDLE_STAMP");
    println!(
        "cargo:rerun-if-changed={}",
        repo.join("Cargo.toml").display()
    );
    for name in [
        Some("HEAD".into()),
        git(&["symbolic-ref", "-q", "HEAD"]),
        Some("packed-refs".into()),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", &name]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}
