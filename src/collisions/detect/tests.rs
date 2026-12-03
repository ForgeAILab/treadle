use super::*;

const SOURCE: &str = "fn first() {\n    let a = 1;\n}\n\nfn second() {\n    let b = 2;\n}\n";

struct Fixture {
    root: PathBuf,
    left: PathBuf,
    right: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.root);
    }
}

async fn command(path: &Path, args: &[&str]) -> String {
    let output = tokio::process::Command::new("git")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(path)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

impl Fixture {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "collision-detector-{}-{}-{}",
            std::process::id(),
            crate::model::now_ms(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        crate::fixture_cleanup::create_fixture_dir(&root).unwrap();
        let repo = root.join("repo");
        crate::fixture_cleanup::create_fixture_dir(&repo).unwrap();
        command(&repo, &["init", "-b", "main"]).await;
        std::fs::write(repo.join("code.rs"), SOURCE).unwrap();
        command(&repo, &["add", "."]).await;
        command(&repo, &["commit", "-m", "Base"]).await;
        let left = root.join("left");
        let right = root.join("right");
        for (path, branch) in [(&left, "left"), (&right, "right")] {
            command(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-b",
                    branch,
                    path.to_str().unwrap(),
                    "main",
                ],
            )
            .await;
        }
        Self { root, left, right }
    }

    async fn snapshots(&self) -> (Snapshot, Snapshot) {
        let config = Config::default();
        let a = probe(&self.left, "main", "left", &config).await.unwrap();
        let b = probe(&self.right, "main", "right", &config).await.unwrap();
        let left = capture(&a, &config).await.unwrap();
        let right = capture(&b, &config).await.unwrap();
        assert_eq!(left.key, a.key);
        assert_eq!(right.key, b.key);
        assert_eq!(left.dirty, !a.dirty.is_empty());
        assert_eq!(right.dirty, !b.dirty.is_empty());
        assert!(left.bytes <= MAX_OUTPUT && right.bytes <= MAX_OUTPUT);
        (left, right)
    }

    async fn bytes(&self, path: &Path) -> (Vec<u8>, String, BTreeMap<String, Vec<u8>>) {
        let index = command(path, &["rev-parse", "--git-path", "index"]).await;
        let files = std::fs::read_dir(path)
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| entry.file_name() != ".git")
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        (
            std::fs::read(index).unwrap(),
            command(path, &["rev-parse", "HEAD"]).await,
            files,
        )
    }
}

#[tokio::test]
async fn dirty_snapshot_covers_staged_unstaged_untracked_delete_and_reversion_without_mutation() {
    for case in [
        "unstaged",
        "staged",
        "clean",
        "untracked",
        "delete",
        "reverted",
        "added_deleted",
        "identical",
        "rename",
        "binary",
        "mode",
    ] {
        let f = Fixture::new().await;
        std::fs::write(f.left.join("code.rs"), SOURCE.replace("a = 1", "a = 3")).unwrap();
        std::fs::write(f.right.join("code.rs"), SOURCE.replace("a = 1", "a = 4")).unwrap();
        match case {
            "staged" => {
                command(&f.left, &["add", "code.rs"]).await;
            }
            "clean" => {
                std::fs::write(f.right.join("code.rs"), SOURCE.replace("b = 2", "b = 4")).unwrap();
            }
            "untracked" => {
                for path in [&f.left, &f.right] {
                    std::fs::write(path.join("code.rs"), SOURCE).unwrap();
                    std::fs::write(path.join("new.rs"), path.as_os_str().as_encoded_bytes())
                        .unwrap();
                }
            }
            "delete" => {
                std::fs::remove_file(f.left.join("code.rs")).unwrap();
            }
            "reverted" => {
                command(&f.left, &["add", "code.rs"]).await;
                command(&f.left, &["commit", "-m", "Committed edit"]).await;
                std::fs::write(f.left.join("code.rs"), SOURCE).unwrap();
            }
            "added_deleted" => {
                std::fs::write(f.left.join("code.rs"), SOURCE).unwrap();
                std::fs::write(f.left.join("gone.rs"), "new").unwrap();
                command(&f.left, &["add", "gone.rs"]).await;
                std::fs::remove_file(f.left.join("gone.rs")).unwrap();
            }
            "identical" => {
                std::fs::write(f.right.join("code.rs"), SOURCE.replace("a = 1", "a = 3")).unwrap();
            }
            "rename" => {
                command(&f.left, &["mv", "code.rs", "renamed.rs"]).await;
            }
            "binary" => {
                std::fs::write(f.left.join("code.rs"), b"left\0binary").unwrap();
                std::fs::write(f.right.join("code.rs"), b"right\0binary").unwrap();
            }
            "mode" => {
                std::fs::write(f.left.join("code.rs"), SOURCE).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(
                        f.left.join("code.rs"),
                        std::fs::Permissions::from_mode(0o755),
                    )
                    .unwrap();
                }
            }
            _ => {}
        }
        let a = f.bytes(&f.left).await;
        let b = f.bytes(&f.right).await;
        let (left, right) = f.snapshots().await;
        let overlap = compare(&left, &right).await.unwrap();
        match case {
            "reverted" | "added_deleted" => assert!(overlap.is_none(), "{case}"),
            "clean" | "identical" | "rename" => {
                assert_eq!(overlap.unwrap().risk, Risk::Clean, "{case}")
            }
            "mode" => {
                if let Some(overlap) = overlap {
                    assert_eq!(overlap.risk, Risk::Clean);
                }
            }
            _ => assert_eq!(overlap.unwrap().risk, Risk::MergeTree, "{case}"),
        }
        assert_eq!(a, f.bytes(&f.left).await, "left {case}");
        assert_eq!(b, f.bytes(&f.right).await, "right {case}");
    }
}

#[tokio::test]
async fn refuses_external_materialization_and_merge_drivers_without_running_them() {
    let f = Fixture::new().await;
    std::fs::write(f.left.join("code.rs"), SOURCE.replace("a = 1", "a = 3")).unwrap();
    std::fs::write(f.right.join("code.rs"), SOURCE.replace("a = 1", "a = 4")).unwrap();
    command(
        &f.left,
        &["config", "filter.fixture.clean", "touch FILTER_RAN; cat"],
    )
    .await;
    std::fs::write(f.left.join(".gitattributes"), "code.rs filter=fixture\n").unwrap();
    let config = Config::default();
    let probe = probe(&f.left, "main", "left", &config).await.unwrap();
    assert!(
        capture(&probe, &config)
            .await
            .unwrap_err()
            .to_string()
            .contains("external Git filter")
    );
    assert!(!f.left.join("FILTER_RAN").exists());
    std::fs::remove_file(f.left.join(".gitattributes")).unwrap();
    command(
        &f.right,
        &["config", "merge.fixture.driver", "touch MERGE_RAN; false"],
    )
    .await;
    std::fs::write(f.right.join(".gitattributes"), "code.rs merge=fixture\n").unwrap();
    let (a, b) = f.snapshots().await;
    assert!(
        compare(&a, &b)
            .await
            .unwrap_err()
            .to_string()
            .contains("external Git merge")
    );
    assert!(!f.left.join("MERGE_RAN").exists());
    assert!(!f.right.join("MERGE_RAN").exists());
}

#[tokio::test]
async fn output_and_changed_path_caps_report_unavailable() {
    assert!(limited(&b"12345"[..], 4).await.is_err());
    let f = Fixture::new().await;
    for index in 0..=MAX_PATHS {
        std::fs::write(f.left.join(format!("file-{index}")), "x").unwrap();
    }
    assert!(
        probe(&f.left, "main", "left", &Config::default())
            .await
            .unwrap_err()
            .to_string()
            .contains("changed-path limit")
    );
}

#[tokio::test]
async fn inherited_main_changes_and_ignored_paths_do_not_blame_a_peer() {
    let f = Fixture::new().await;
    let repo = f.root.join("repo");
    std::fs::write(repo.join("code.rs"), SOURCE.replace("a = 1", "a = 3")).unwrap();
    command(&repo, &["commit", "-am", "Base changed"]).await;
    command(&f.right, &["merge", "--ff-only", "main"]).await;
    std::fs::write(f.left.join("code.rs"), SOURCE.replace("a = 1", "a = 4")).unwrap();
    for path in [&f.left, &f.right] {
        std::fs::write(path.join("Cargo.lock"), path.to_string_lossy().as_bytes()).unwrap();
    }
    let (a, b) = f.snapshots().await;
    assert!(!a.files.contains_key("Cargo.lock"));
    assert!(b.files.is_empty());
    assert!(compare(&a, &b).await.unwrap().is_none());
    let config = Config {
        ignore: Vec::new(),
        ..Default::default()
    };
    let a = capture(
        &probe(&f.left, "main", "left", &config).await.unwrap(),
        &config,
    )
    .await
    .unwrap();
    let b = capture(
        &probe(&f.right, "main", "right", &config).await.unwrap(),
        &config,
    )
    .await
    .unwrap();
    let overlap = compare(&a, &b).await.unwrap().unwrap();
    assert_eq!(overlap.left[0].path, "Cargo.lock");
}

#[tokio::test]
async fn dirty_fingerprint_notices_same_size_edits_and_capture_rejects_changed_heads_and_limits() {
    let f = Fixture::new().await;
    let config = Config::default();
    std::fs::write(f.left.join("code.rs"), SOURCE.replace("a = 1", "a = 3")).unwrap();
    let a = probe(&f.left, "main", "left", &config).await.unwrap();
    std::fs::write(f.left.join("code.rs"), SOURCE.replace("a = 1", "a = 4")).unwrap();
    let b = probe(&f.left, "main", "left", &config).await.unwrap();
    assert_ne!(a.key, b.key);
    command(&f.left, &["commit", "-am", "Moved head"]).await;
    assert!(capture(&b, &config).await.is_err());
    std::fs::write(f.left.join("large"), vec![b'x'; MAX_FILE + 1]).unwrap();
    assert!(
        probe(&f.left, "main", "left", &config)
            .await
            .unwrap_err()
            .to_string()
            .contains("file-size limit")
    );
}

#[tokio::test]
async fn path_names_modes_and_symlinks_remain_confined() {
    let f = Fixture::new().await;
    let name = "日本語 file\tname.rs";
    for path in [&f.left, &f.right] {
        std::fs::write(path.join(name), path.to_string_lossy().as_bytes()).unwrap();
    }
    let (a, b) = f.snapshots().await;
    let overlap = compare(&a, &b).await.unwrap().unwrap();
    assert_eq!(overlap.left[0].path, name);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../../outside", f.left.join("link")).unwrap();
        let a = capture(
            &probe(&f.left, "main", "left", &Config::default())
                .await
                .unwrap(),
            &Config::default(),
        )
        .await
        .unwrap();
        assert!(a.files.contains_key("link"));
    }
}

#[test]
fn patch_headers_are_context_not_invented_functions_and_literal_header_lines_are_edits() {
    let patch=b"diff --git a/file.rs b/file.rs\n--- a/file.rs\n+++ b/file.rs\n@@ -2 +2 @@ impl App {\n--- literal\n+++ literal\n@@ -8,0 +9,1 @@ pub async fn live_status_at(\n+new\n";
    let changes = parse_patch(patch).unwrap();
    let edits = &changes["file.rs"];
    assert_eq!(edits[0].function, None);
    assert_eq!(edits[0].removed, ["-- literal"]);
    assert_eq!(edits[0].inserted, ["++ literal"]);
    assert_eq!(edits[1].function.as_deref(), Some("live_status_at"));
    assert_eq!(unquote("\"a/\\346\\227\\245.rs\"").unwrap(), "a/日.rs");
}

#[test]
fn function_names_accept_real_signatures_and_do_not_match_a_quoted_constant() {
    for (header, expected) in [
        ("const MESSAGE: &str = \"fn invented()\";", None),
        ("pub(crate) async fn r#type(", Some("type")),
        ("def 日本語(", Some("日本語")),
        (
            "export default async function live_status_at(",
            Some("live_status_at"),
        ),
    ] {
        let patch = format!(
            "diff --git a/file b/file\n--- a/file\n+++ b/file\n@@ -1 +1 @@ {header}\n-old\n+new\n"
        );
        assert_eq!(
            parse_patch(patch.as_bytes()).unwrap()["file"][0]
                .function
                .as_deref(),
            expected
        );
    }
}

#[test]
fn hunk_detail_limit_bounds_region_metadata_without_a_clean_verdict() {
    let mut patch = "diff --git a/file b/file\n--- a/file\n+++ b/file\n".to_owned();
    for _ in 0..=MAX_HUNKS {
        patch.push_str("@@ -1 +1 @@ fn changed() {\n-old\n+new\n");
    }
    assert!(
        parse_patch(patch.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("hunk limit")
    );
}

#[tokio::test]
#[ignore = "requires the retained task history from t251 research"]
async fn retained_historical_pairs_match_the_research() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for (base, left, right, expected) in [
        ("e722b8f", "b4a0872b", "f1ba0773", None),
        ("7a14694", "f5e551ae", "1186f495", Some(1)),
        ("20d53e1", "be714260", "4b8ae1f0", Some(6)),
    ] {
        let f = Fixture::new().await;
        let mut snapshots = Vec::new();
        for tip in [left, right] {
            let git = Git::at(&repo);
            let common = git.text(&["merge-base", base, tip]).await.unwrap();
            let files = names(
                &git.bytes(&["diff", "--name-only", "--no-renames", "-z", &common, tip])
                    .await
                    .unwrap(),
            )
            .unwrap();
            let files = git.patch(&common, tip, &files).await.unwrap();
            let dir = f.root.join(tip);
            std::fs::create_dir(&dir).unwrap();
            let mut git = git;
            git.objects = Some(dir.clone());
            git.alternates = vec![repo.join(".git")];
            let common_dir = PathBuf::from(
                Git::at(&repo)
                    .text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
                    .await
                    .unwrap(),
            );
            git.alternates = vec![common_dir.join("objects")];
            snapshots.push(Snapshot {
                key: Key {
                    base: base.into(),
                    head: tip.into(),
                    dirty: 0,
                },
                files,
                dirty: false,
                bytes: 0,
                revision: tip.into(),
                git,
                _objects: Arc::new(Objects(dir)),
            });
        }
        let overlap = compare(&snapshots[0], &snapshots[1]).await.unwrap();
        if let Some(count) = expected {
            let overlap = overlap.unwrap();
            assert_eq!(overlap.risk, Risk::MergeTree);
            assert_eq!(
                overlap
                    .left
                    .iter()
                    .filter(|l| l.risk == Risk::MergeTree)
                    .map(|l| &l.path)
                    .collect::<BTreeSet<_>>()
                    .len(),
                count
            );
        } else {
            assert!(overlap.is_none());
        }
    }
}
