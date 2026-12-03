#![allow(dead_code)]
mod support;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Repo {
    path: PathBuf,
    _root: support::FixtureRoot,
}

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

impl Repo {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "treadle-public-tree-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = support::FixtureRoot::new(path.clone()).unwrap();
        let repo = Self { path, _root: root };
        repo.git(&["init", "-q"]);
        repo.git(&["config", "user.name", "Public tree test"]);
        repo.git(&["config", "user.email", "public-tree@example.invalid"]);
        repo.write(
            "scripts/public-tree.sh",
            include_bytes!("../scripts/public-tree.sh"),
        );
        repo.write(
            "scripts/public-tree.exclude",
            b"# Review captures\ndocs/evidence/*\n",
        );
        repo.write("docs/evidence/input-image.png", b"\x89PNG\r\n\x1a\nproof");
        repo.write("app/assets/keep-image.png", b"\x89PNG\r\n\x1a\nasset");
        repo.write("src/main.rs", b"fn main() {}\n");
        repo.git(&["add", "--", "scripts", "docs", "app", "src"]);
        repo.git(&["commit", "-qm", "Initial fixture"]);
        repo
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.path.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn git(&self, args: &[&str]) -> Vec<u8> {
        success(
            Command::new("git")
                .args(args)
                .current_dir(&self.path)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .output()
                .unwrap(),
        )
    }

    fn commit(&self, path: &str, bytes: &[u8]) {
        self.write(path, bytes);
        self.git(&["add", "--", path]);
        self.git(&["commit", "-qm", "Add consumer"]);
    }

    fn run(&self, revision: &str) -> Output {
        Command::new("sh")
            .arg(self.path.join("scripts/public-tree.sh"))
            .arg(revision)
            .current_dir(self.path.join("src"))
            .output()
            .unwrap()
    }

    fn state(&self) -> Vec<Vec<u8>> {
        vec![
            self.git(&["status", "--porcelain=v1", "-z", "--untracked-files=all"]),
            self.git(&["for-each-ref"]),
            self.git(&["diff", "--binary"]),
            self.git(&["diff", "--cached", "--binary"]),
            fs::read(self.path.join(".git/index")).unwrap(),
        ]
    }
}

#[test]
fn public_tree_uses_the_revision_and_preserves_dirty_checkout_index_and_refs() {
    let repo = Repo::new();
    repo.commit("docs/guide.md", b"![Proof](evidence/input-image.png)\n");
    repo.write("src/main.rs", b"// staged change\n");
    repo.git(&["add", "--", "src/main.rs"]);
    repo.write(
        "src/main.rs",
        b"// Uncommitted reference: docs/evidence/input-image.png\n",
    );
    repo.write("untracked file.txt", b"leave me here");
    repo.write(
        ".git/hooks/post-index-change",
        b"#!/bin/sh\nprintf fired > hook-fired\n",
    );
    fs::set_permissions(
        repo.path.join(".git/hooks/post-index-change"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let before = repo.state();
    assert!(!repo.path.join("hook-fired").exists());
    let output = repo.run("HEAD");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let tree = String::from_utf8(success(output)).unwrap();
    let tree = tree.trim();
    assert!(tree.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(stderr.contains("warning: docs/guide.md"), "{stderr}");
    assert!(stderr.contains("Excluded 1 files (13 bytes)"), "{stderr}");
    let files = String::from_utf8(repo.git(&["ls-tree", "-r", "--name-only", tree])).unwrap();
    assert!(!files.contains("docs/evidence/"));
    assert!(files.contains("app/assets/keep-image.png"));
    assert_eq!(
        repo.git(&["show", &format!("{tree}:src/main.rs")]),
        b"fn main() {}\n"
    );
    assert_eq!(tree.as_bytes(), repo.run("HEAD").stdout.trim_ascii());
    assert_eq!(before, repo.state());
    assert!(!repo.path.join("hook-fired").exists());
    assert!(repo.path.join("docs/evidence/input-image.png").exists());
    let invalid = repo.run("missing-revision");
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert_eq!(before, repo.state());
}

#[test]
fn public_tree_rejects_excluded_code_test_script_and_merge_inputs() {
    for (source, consumer) in [
        ("src/main.rs", "// docs/evidence/input-image.png\n"),
        (
            "app/src/view.rs",
            "include_bytes!(\"../../docs/evidence/input-image.png\");",
        ),
        (
            "tests/input.rs",
            "include_str!(r#\"../docs/evidence/input-image.png\"#);",
        ),
        ("app/tests/input.rs", "let image = \"input-image.png\";"),
        (
            "ios/input.swift",
            "let image = \"../docs/evidence/input-image.png\"",
        ),
        ("scripts/input.py", "images = glob(\"docs/evidence/*.png\")"),
        ("scripts/input.sh", "cat ../docs/evidence/input-image.png\n"),
        (
            "docs/merge-checks.json",
            "{\"paths\":[\"docs/evidence/input-image.png\"]}",
        ),
        (
            "other/input.rs",
            "include_bytes!(\n\"../docs/evidence/input-image.png\"\n);",
        ),
    ] {
        let repo = Repo::new();
        repo.commit(source, consumer.as_bytes());
        // Validation must use the commit even when the checkout hides its reference.
        repo.write(source, b"no reference in the checkout\n");
        let before = repo.state();
        let output = repo.run("HEAD");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{source}: {stderr}");
        assert!(output.stdout.is_empty());
        assert!(stderr.contains(source), "{stderr}");
        assert!(stderr.contains("excluded"), "{stderr}");
        assert!(stderr.contains("docs/evidence/input-image.png"), "{stderr}");
        assert_eq!(before, repo.state());
    }
}

#[test]
fn public_tree_preserves_xcode_explicit_folder_and_synchronized_resources() {
    for (reference, phase) in [
        (
            "F = {isa = PBXFileReference; path = \"input-image.png\"; sourceTree = \"<group>\";};",
            "B = {isa = PBXBuildFile; fileRef = F;}; R = {isa = PBXResourcesBuildPhase; files = (B,);};",
        ),
        (
            "F = {isa = PBXFileReference; path = \".\"; lastKnownFileType = folder; sourceTree = \"<group>\";};",
            "B = {isa = PBXBuildFile; fileRef = F;}; R = {isa = PBXResourcesBuildPhase; files = (B,);};",
        ),
        (
            "F = {isa = PBXFileSystemSynchronizedRootGroup; path = \".\"; sourceTree = \"<group>\";};",
            "T = {isa = PBXNativeTarget; fileSystemSynchronizedGroups = (F,);};",
        ),
    ] {
        let repo = Repo::new();
        let project = format!(
            "// !$*UTF8*$!\n{{ objects = {{ /* Resources */
            G = {{isa = PBXGroup; path = ../docs/evidence; children = (F,); sourceTree = SOURCE_ROOT;}};
            {reference} {phase} }}; }}"
        );
        repo.commit("ios/Fixture.xcodeproj/project.pbxproj", project.as_bytes());
        let output = repo.run("HEAD");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert!(stderr.contains("Xcode"), "{stderr}");
        assert!(stderr.contains("docs/evidence/input-image.png"), "{stderr}");
    }
}

#[test]
fn public_tree_handles_literal_git_pathspec_characters_and_spaces() {
    let repo = Repo::new();
    let special = "docs/evidence/shot [1] space.png";
    repo.commit(special, b"proof");
    repo.commit("docs/outside.png", b"keep");
    repo.commit(
        "docs/guide.md",
        b"![Proof](<evidence/shot [1] space.png>)\n",
    );
    let revision = String::from_utf8(repo.git(&["rev-parse", "HEAD"])).unwrap();
    // The private index may disagree with both HEAD and the current checkout.
    repo.commit(special, b"a newer capture");
    let before = repo.state();
    let output = repo.run(revision.trim());
    assert!(String::from_utf8_lossy(&output.stderr).contains("warning: docs/guide.md"));
    let tree = String::from_utf8(success(output)).unwrap();
    let files =
        String::from_utf8(repo.git(&["ls-tree", "-r", "--name-only", tree.trim()])).unwrap();
    assert!(!files.contains("docs/evidence/"));
    assert!(files.contains("docs/outside.png"));
    assert_eq!(before, repo.state());
}
