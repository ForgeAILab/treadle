use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub directory: bool,
}

fn walker(root: &Path, ignored: bool) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(root);
    walk.hidden(false)
        .git_ignore(!ignored)
        .git_exclude(!ignored)
        .git_global(!ignored)
        .filter_entry(|entry| entry.file_name() != ".git");
    walk
}

pub fn children(root: &Path, ignored: bool) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for result in walker(root, ignored).max_depth(Some(1)).build() {
        let entry = result.map_err(|error| error.to_string())?;
        if entry.depth() == 0 {
            continue;
        }
        entries.push(Entry {
            path: entry.path().into(),
            directory: entry.file_type().is_some_and(|ty| ty.is_dir()),
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(entries)
}

pub fn fuzzy(path: &str, query: &str) -> bool {
    let path = path.to_lowercase();
    let mut chars = path.chars();
    query
        .to_lowercase()
        .chars()
        .all(|needle| chars.by_ref().any(|c| c == needle))
}

pub fn search(root: &Path, ignored: bool, query: &str) -> Result<Vec<Entry>, String> {
    let mut results = Vec::new();
    for entry in walker(root, ignored).build() {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().is_some_and(|ty| ty.is_file()) {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .to_string_lossy();
        if fuzzy(&relative, query) {
            results.push(Entry {
                path: entry.path().into(),
                directory: false,
            });
        }
        if results.len() == 2000 {
            break;
        }
    }
    results.sort_by_key(|entry| entry.path.as_os_str().len());
    Ok(results)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Added,
    Untracked,
    Modified,
    Deleted,
    Renamed,
    Conflict,
}

impl Status {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Untracked => "U",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Conflict => "C",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Added => "Added",
            Self::Untracked => "Untracked",
            Self::Modified => "Modified",
            Self::Deleted => "Deleted",
            Self::Renamed => "Renamed",
            Self::Conflict => "Conflict",
        }
    }
    pub fn color(self) -> u32 {
        use crate::theme::{AMBER, GREEN, RED};
        match self {
            Self::Added | Self::Untracked => GREEN,
            Self::Modified | Self::Renamed => AMBER,
            Self::Deleted | Self::Conflict => RED,
        }
    }
    fn strength(self) -> u8 {
        match self {
            Self::Added | Self::Untracked => 0,
            Self::Modified | Self::Renamed => 1,
            Self::Deleted => 2,
            Self::Conflict => 3,
        }
    }
}

pub fn folder_status(status: &BTreeMap<PathBuf, Status>, folder: &Path) -> Option<Status> {
    status
        .iter()
        .filter(|(path, _)| path.starts_with(folder))
        .map(|(_, status)| *status)
        .max_by_key(|status| status.strength())
}

pub fn change_status(
    root: &Path,
    diff: &crate::daemon::Diff,
    patch: &str,
) -> BTreeMap<PathBuf, Status> {
    use crate::workspace_report::changes::{FileChange, file_changes};
    let changes = file_changes(patch.lines());
    let conflicts: BTreeSet<_> = diff
        .conflicts
        .iter()
        .map(|conflict| conflict.path.as_str())
        .collect();
    diff.files
        .iter()
        .map(|file| {
            let status = if conflicts.contains(file.path.as_str()) {
                Status::Conflict
            } else if file.untracked {
                Status::Untracked
            } else {
                match changes.get(&file.path) {
                    Some(FileChange::Added) => Status::Added,
                    Some(FileChange::Deleted) => Status::Deleted,
                    Some(FileChange::Renamed) => Status::Renamed,
                    Some(FileChange::Modified) | None => Status::Modified,
                }
            };
            (root.join(&file.path), status)
        })
        .collect()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Memory {
    pub expanded: BTreeSet<PathBuf>,
    pub scroll: usize,
    pub ignored: bool,
}

impl Memory {
    pub fn load(root: &Path) -> Self {
        fs::read(root.join(".treadle/files-view.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, root: &Path) {
        if !root.is_dir() {
            return;
        }
        let directory = root.join(".treadle");
        if let Err(error) = fs::create_dir(&directory) {
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return;
            }
        }
        if let Ok(bytes) = serde_json::to_vec(self) {
            let temporary = directory.join("files-view.json.tmp");
            if fs::write(&temporary, bytes).is_ok() {
                let _ = fs::rename(temporary, directory.join("files-view.json"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn diff(paths: &[(&str, bool)]) -> crate::daemon::Diff {
        serde_json::from_value(serde_json::json!({
            "stat": {"files": paths.len(), "insertions": 0, "deletions": 0},
            "files": paths.iter().map(|(path, untracked)| serde_json::json!({
                "path": path, "untracked": untracked, "insertions": 0, "deletions": 0,
            })).collect::<Vec<_>>()
        }))
        .unwrap()
    }

    #[test]
    fn change_markers_use_the_panels_workspace_or_default_snapshot() {
        let root =
            std::env::temp_dir().join(format!("treadle-change-markers-{}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(&root)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        };
        git(&["init", "-q"]);
        fs::write(root.join("src/committed.rs"), "base\n").unwrap();
        fs::write(root.join("src/dirty.rs"), "base\n").unwrap();
        fs::write(root.join("src/deleted.rs"), "gone\n").unwrap();
        git(&["add", "src"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-qm",
            "base",
        ]);
        let base = git(&["rev-parse", "HEAD"]);
        fs::write(root.join("src/committed.rs"), "workspace\n").unwrap();
        fs::write(root.join("src/added.rs"), "new\n").unwrap();
        git(&["add", "src"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-qm",
            "workspace",
        ]);
        fs::write(root.join("src/dirty.rs"), "dirty\n").unwrap();
        fs::write(root.join("src/untracked.rs"), "new\n").unwrap();
        fs::remove_file(root.join("src/deleted.rs")).unwrap();
        let workspace = diff(&[
            ("src/committed.rs", false),
            ("src/added.rs", false),
            ("src/dirty.rs", false),
            ("src/untracked.rs", true),
            ("src/deleted.rs", false),
        ]);
        let markers = change_status(&root, &workspace, &git(&["diff", base.trim(), "--", "src"]));
        assert_eq!(markers.len(), workspace.files.len());
        for (file, status) in [
            ("committed.rs", Status::Modified),
            ("added.rs", Status::Added),
            ("dirty.rs", Status::Modified),
            ("untracked.rs", Status::Untracked),
            ("deleted.rs", Status::Deleted),
        ] {
            assert_eq!(markers[&root.join("src").join(file)], status);
        }
        assert_eq!(
            folder_status(&markers, &root.join("src")),
            Some(Status::Deleted)
        );
        assert!(
            !children(&root.join("src"), false)
                .unwrap()
                .iter()
                .any(|entry| entry.path.ends_with("deleted.rs"))
        );
        let default = diff(&[
            ("src/dirty.rs", false),
            ("src/untracked.rs", true),
            ("src/deleted.rs", false),
        ]);
        let markers = change_status(&root, &default, &git(&["diff", "HEAD", "--", "src"]));
        assert_eq!(markers.len(), default.files.len());
        assert!(!markers.contains_key(&root.join("src/committed.rs")));
        assert!(!markers.contains_key(&root.join("src/added.rs")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn conflict_and_rename_markers_preserve_status_precedence_and_labels() {
        let root = Path::new("/repo");
        let mut changes = diff(&[("a.rs", false), ("renamed.rs", false), ("new.rs", true)]);
        changes.conflicts.push(crate::daemon::FileConflict {
            path: "a.rs".into(),
            with: None,
            hunks: vec![],
        });
        let markers = change_status(
            root,
            &changes,
            "diff --git a/old.rs b/renamed.rs\nsimilarity index 100%\nrename from old.rs\nrename to renamed.rs\n",
        );
        assert_eq!(markers[&root.join("renamed.rs")], Status::Renamed);
        assert_eq!(folder_status(&markers, root), Some(Status::Conflict));
        for (status, letter, name) in [
            (Status::Added, "A", "Added"),
            (Status::Untracked, "U", "Untracked"),
            (Status::Modified, "M", "Modified"),
            (Status::Deleted, "D", "Deleted"),
            (Status::Renamed, "R", "Renamed"),
            (Status::Conflict, "C", "Conflict"),
        ] {
            assert_eq!((status.letter(), status.name()), (letter, name));
        }
    }

    #[test]
    fn one_pass_statuses_match_file_patch_for_git_headers_and_quoted_names() {
        let patch = concat!(
            "diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+new\n",
            "diff --git a/deleted.bin b/deleted.bin\ndeleted file mode 100644\nBinary files differ\n",
            "diff --git a/old name.rs b/new name.rs\nsimilarity index 100%\nrename from old name.rs\nrename to new name.rs\n",
            "diff --git \"a/\\303\\251.rs\" \"b/\\303\\251.rs\"\nnew file mode 100644\nBinary files differ\n",
            "diff --git \"a/tab\\tname.rs\" \"b/tab\\tname.rs\"\ndeleted file mode 100644\n--- \"a/tab\\tname.rs\"\n+++ /dev/null\n",
            "diff --git a/path with b/slash.rs b/path with b/slash.rs\nnew file mode 100644\nBinary files differ\n",
            "diff --git a/modified.rs b/modified.rs\n--- a/modified.rs\n+++ b/modified.rs\n@@ -1 +1 @@\n--- a/new.rs\n+++ b/new.rs\n+new file mode 100644\n",
            "diff --git a/new name.rs b/renamed.rs\nrename from new name.rs\nrename to renamed.rs\n--- a/new name.rs\n+++ b/renamed.rs\n",
        );
        let mut changes = diff(&[
            ("new.rs", false),
            ("deleted.bin", false),
            ("new name.rs", false),
            ("old name.rs", false),
            ("é.rs", false),
            ("tab\tname.rs", false),
            ("path with b/slash.rs", false),
            ("modified.rs", false),
            ("renamed.rs", false),
            ("untracked.rs", true),
            ("missing.rs", false),
        ]);
        changes.conflicts.push(crate::daemon::FileConflict {
            path: "new.rs".into(),
            with: None,
            hunks: vec![],
        });
        let root = Path::new("/repo");
        let actual = change_status(root, &changes, patch);
        for file in &changes.files {
            let text = crate::workspace_report::changes::file_patch(patch, &file.path);
            let expected = if changes
                .conflicts
                .iter()
                .any(|conflict| conflict.path == file.path)
            {
                Status::Conflict
            } else if file.untracked {
                Status::Untracked
            } else if text.lines().any(|line| line.starts_with("new file mode ")) {
                Status::Added
            } else if text
                .lines()
                .any(|line| line.starts_with("deleted file mode "))
            {
                Status::Deleted
            } else if text.lines().any(|line| line.starts_with("rename to ")) {
                Status::Renamed
            } else {
                Status::Modified
            };
            assert_eq!(actual[&root.join(&file.path)], expected, "{}", file.path);
        }
    }

    #[test]
    fn two_hundred_files_visit_each_patch_line_once() {
        use crate::workspace_report::changes::{FileChange, file_changes};
        let paths: Vec<_> = (0..200).map(|i| format!("file-{i:03}.rs")).collect();
        let changes = diff(
            &paths
                .iter()
                .map(|path| (path.as_str(), false))
                .collect::<Vec<_>>(),
        );
        let patch: String = paths.iter().map(|path| format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,140 @@\n{}",
            "+fixture changed line\n".repeat(140)
        )).collect();
        let mut visits = 0;
        let headers = file_changes(patch.lines().inspect(|_| visits += 1));
        assert_eq!(visits, 200 * 145);
        assert_eq!(headers.len(), 200);
        assert!(headers.values().all(|kind| *kind == FileChange::Added));
        let statuses = change_status(Path::new("/repo"), &changes, &patch);
        assert_eq!(statuses.len(), 200);
        assert!(statuses.values().all(|status| *status == Status::Added));
    }
    #[test]
    fn saving_memory_never_recreates_a_removed_workspace() {
        let root = std::env::temp_dir().join(format!(
            "treadle-tree-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Memory::default().save(&root);
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        Memory::default().save(&root);
        assert!(root.join(".treadle/files-view.json").is_file());
        fs::remove_dir_all(&root).unwrap();
        Memory::default().save(&root);
        assert!(!root.exists());
    }

    #[test]
    fn lazy_children_ignore_toggle_status_filter_and_memory() {
        let root = std::env::temp_dir().join(format!("treadle-tree-{}", std::process::id()));
        fs::create_dir_all(root.join("src/deep")).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        fs::write(root.join(".gitignore"), "ignored.txt\n.treadle/\n").unwrap();
        fs::write(root.join("ignored.txt"), "secret").unwrap();
        fs::write(root.join("src/deep/main.rs"), "fn main() {}\n").unwrap();
        let entries = children(&root, false).unwrap();
        assert!(entries.iter().any(|e| e.path.ends_with("src")));
        assert!(!entries.iter().any(|e| e.path.ends_with("main.rs")
            || e.path.ends_with(".git")
            || e.path.ends_with("ignored.txt")));
        let all = children(&root, true).unwrap();
        assert!(all.iter().any(|e| e.path.ends_with("ignored.txt")));
        assert!(!all.iter().any(|e| e.path.ends_with(".git")));
        assert_eq!(search(&root, false, "s/d/mrs").unwrap().len(), 1);
        let memory = Memory {
            expanded: [root.join("src")].into(),
            scroll: 12,
            ignored: true,
        };
        memory.save(&root);
        assert_eq!(Memory::load(&root), memory);
        fs::remove_dir_all(root).unwrap();
    }
}
