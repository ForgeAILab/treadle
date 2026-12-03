use std::{path::Path, process::Command};

pub fn build(manifest: &Path, output: &Path) {
    let source = manifest.join("src/cua/native/mac/skylight.m");
    let object = output.join("cua_skylight.o");
    assert!(
        Command::new("xcrun")
            .args([
                "clang",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-fobjc-exceptions",
                "-c"
            ])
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
            .arg(output.join("libcua_skylight.a"))
            .arg(object)
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rustc-link-lib=static=cua_skylight");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=objc");
}
