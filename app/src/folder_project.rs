//! Folder inspection reads paths and ignore rules, never the contents of candidate files.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
};

static CANONICAL_SCRATCH: OnceLock<Mutex<Option<(PathBuf, Option<PathBuf>)>>> = OnceLock::new();

fn canonical_scratch(scratch: &Path) -> Option<PathBuf> {
    let cache = CANONICAL_SCRATCH.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((raw, canonical)) = guard.as_ref()
        && raw == scratch
    {
        return canonical.clone();
    }
    let canonical = fs::canonicalize(scratch).ok();
    *guard = Some((scratch.to_path_buf(), canonical.clone()));
    canonical
}

fn update_canonical_scratch(scratch: &Path, canonical: Option<PathBuf>) {
    let cache = CANONICAL_SCRATCH.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((scratch.to_path_buf(), canonical));
}

pub fn scratch_path() -> Option<PathBuf> {
    std::env::var_os("TREADLE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".treadle")))
        .map(|home| home.join("scratch"))
}

pub fn is_scratch(path: &Path) -> bool {
    scratch_path().is_some_and(|scratch| {
        path == scratch || canonical_scratch(&scratch).is_some_and(|canonical| path == canonical)
    })
}

pub fn ensure_scratch(path: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(path).map_err(|error| format!("Could not create Home's folder: {error}"))?;
    let canonical = fs::canonicalize(path).map_err(|error| error.to_string())?;
    update_canonical_scratch(path, Some(canonical.clone()));
    Ok(canonical)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub files: usize,
    pub total: usize,
    pub secrets: Vec<String>,
}
impl Scan {
    pub fn commit_default(&self) -> bool {
        self.secrets.is_empty()
    }
    pub fn large(&self) -> bool {
        self.total > 1000
    }
}

pub fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.starts_with("id_")
}

pub fn inspect(path: &Path) -> Result<Scan, String> {
    let mut scan = Scan::default();
    let mut secrets = BTreeSet::new();
    for ignored in [false, true] {
        let mut walk = ignore::WalkBuilder::new(path);
        walk.hidden(false)
            .follow_links(false)
            .ignore(false)
            .git_global(false)
            .git_ignore(ignored)
            .git_exclude(ignored)
            .parents(false)
            .require_git(false)
            .filter_entry(|entry| {
                entry.depth() == 0
                    || (entry.file_name() != ".treadle" && entry.file_name() != ".git")
            });
        for entry in walk.build() {
            let entry = entry.map_err(|error| error.to_string())?;
            if entry.depth() == 0 {
                continue;
            }
            if !ignored && secret_name(&entry.file_name().to_string_lossy()) {
                secrets.insert(
                    entry
                        .path()
                        .strip_prefix(path)
                        .unwrap_or(entry.path())
                        .to_string_lossy()
                        .into_owned(),
                );
                if secrets.len() > 3 {
                    secrets.pop_last();
                }
            }
            if entry
                .file_type()
                .is_some_and(|kind| kind.is_file() || kind.is_symlink())
            {
                if ignored {
                    scan.files += 1;
                } else {
                    scan.total += 1;
                }
            }
        }
    }
    scan.secrets = secrets.into_iter().take(3).collect();
    Ok(scan)
}

#[derive(Debug)]
pub struct InitError {
    pub message: String,
    pub initialized: bool,
}
fn git(path: &Path, config: &[&str], args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    for value in config {
        command.args(["-c", value]);
    }
    let result = command
        .args(args)
        .current_dir(path)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .map_err(|error| error.to_string())?;
    if result.status.success() {
        Ok(String::from_utf8_lossy(&result.stdout).trim().into())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&result.stderr),
            String::from_utf8_lossy(&result.stdout)
        )
        .trim()
        .to_owned())
    }
}

pub fn initialize(path: &Path, commit: bool) -> Result<(), InitError> {
    initialize_with(path, commit, &[])
}
fn initialize_with(path: &Path, commit: bool, config: &[&str]) -> Result<(), InitError> {
    git(path, config, &["init"]).map_err(|message| InitError {
        message,
        initialized: false,
    })?;
    let run = || -> Result<(), String> {
        let common = git(
            path,
            config,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let info = PathBuf::from(common).join("info");
        fs::create_dir_all(&info).map_err(|error| error.to_string())?;
        let exclude = info.join("exclude");
        let existing = fs::read_to_string(&exclude).unwrap_or_default();
        if !existing.lines().any(|line| line.trim() == ".treadle/") {
            fs::write(exclude, format!("{existing}\n.treadle/\n"))
                .map_err(|error| error.to_string())?;
        }
        if commit {
            git(path, config, &["add", "-A"])?;
            git(path, config, &["commit", "-m", "Initial commit"])?;
        }
        Ok(())
    };
    run().map_err(|message| InitError {
        message,
        initialized: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "treadle-init-{}-{}-{sequence}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            crate::fixture_cleanup::create_fixture_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }
    #[test]
    fn scratch_is_created_on_first_use_without_git_and_keeps_its_files() {
        let home = Temp::new();
        let path = home.0.join(".treadle/scratch");
        assert!(!path.exists());
        let scratch = ensure_scratch(&path).unwrap();
        assert!(!scratch.join(".git").exists());
        fs::write(scratch.join("ideas.txt"), "keep my drafts").unwrap();
        let again = ensure_scratch(&path).unwrap();
        assert_eq!(again, scratch);
        assert_eq!(
            fs::read_to_string(again.join("ideas.txt")).unwrap(),
            "keep my drafts"
        );
    }

    #[test]
    fn canonical_scratch_cache_tracks_raw_key_and_ensure_scratch_updates_it() {
        let first = Temp::new();
        let first_scratch = first.0.join(".treadle/scratch");
        assert_eq!(canonical_scratch(&first_scratch), None);
        let first_canonical = ensure_scratch(&first_scratch).unwrap();
        assert_eq!(
            canonical_scratch(&first_scratch),
            Some(first_canonical.clone())
        );

        let second = Temp::new();
        let second_scratch = second.0.join(".treadle/scratch");
        let second_canonical = ensure_scratch(&second_scratch).unwrap();
        assert_eq!(canonical_scratch(&second_scratch), Some(second_canonical));
        assert_eq!(canonical_scratch(&first_scratch), Some(first_canonical));
    }

    #[test]
    fn scan_counts_added_files_but_also_warns_for_ignored_secret_names() {
        let dir = Temp::new();
        crate::fixture_cleanup::create_fixture_dir(dir.0.join(".treadle")).unwrap();
        fs::write(dir.0.join(".treadle/.env-private"), "not inspected").unwrap();
        fs::write(dir.0.join(".gitignore"), ".env*\nignored\n").unwrap();
        for file in [
            "readme",
            "ignored",
            ".env",
            "private.pem",
            "server.key",
            "id_rsa",
        ] {
            fs::write(dir.0.join(file), "not inspected").unwrap();
        }
        let scan = inspect(&dir.0).unwrap();
        assert_eq!(scan.files, 5);
        assert_eq!(scan.total, 7);
        assert_eq!(scan.secrets.len(), 3);
        assert!(scan.secrets.contains(&".env".into()));
        assert!(!scan.commit_default());
        assert!(!dir.0.join(".git").exists());
    }
    #[test]
    fn large_folder_warns_without_changing_the_normal_commit_default() {
        let dir = Temp::new();
        for n in 0..1001 {
            fs::write(dir.0.join(format!("file-{n}")), b"").unwrap();
        }
        let scan = inspect(&dir.0).unwrap();
        assert!(scan.large());
        assert!(scan.commit_default());
        assert_eq!(scan.files, 1001);
    }
    #[test]
    fn nested_worktrees_do_not_inflate_folder_counts_or_secret_warnings() {
        let dir = Temp::new();
        let nested = dir.0.join(".treadle/worktrees/t1");
        crate::fixture_cleanup::create_fixture_dirs(nested.join("target")).unwrap();
        fs::write(nested.join(".env"), "not inspected").unwrap();
        fs::write(nested.join("target/output"), b"build output").unwrap();
        fs::write(dir.0.join(".ignore"), "!.treadle/\n").unwrap();
        fs::write(dir.0.join("readme"), "main checkout").unwrap();
        let scan = inspect(&dir.0).unwrap();
        assert_eq!(scan.files, 2);
        assert_eq!(scan.total, 2);
        assert!(scan.secrets.is_empty());
    }
    #[test]
    fn initialization_excludes_state_and_commit_failure_leaves_the_repo_ready_to_retry() {
        let dir = Temp::new();
        crate::fixture_cleanup::create_fixture_dir(dir.0.join(".treadle")).unwrap();
        fs::write(dir.0.join(".treadle/state.json"), "state").unwrap();
        fs::write(dir.0.join("readme"), "hello").unwrap();
        let error = initialize_with(
            &dir.0,
            true,
            &["user.useConfigOnly=true", "user.name=", "user.email="],
        )
        .unwrap_err();
        assert!(error.initialized);
        assert!(!error.message.is_empty());
        assert!(dir.0.join(".git/HEAD").is_file());
        assert!(
            !git(&dir.0, &[], &["ls-files"])
                .unwrap()
                .contains(".treadle")
        );
        initialize_with(
            &dir.0,
            true,
            &[
                "user.name=Treadle",
                "user.email=test@example.invalid",
                "core.hooksPath=/dev/null",
                "commit.gpgsign=false",
            ],
        )
        .unwrap();
        assert_eq!(
            git(&dir.0, &[], &["log", "-1", "--format=%s"]).unwrap(),
            "Initial commit"
        );
        assert_eq!(git(&dir.0, &[], &["ls-files"]).unwrap(), "readme");
        let other = Temp::new();
        initialize(&other.0, false).unwrap();
        assert!(git(&other.0, &[], &["rev-parse", "--verify", "HEAD"]).is_err());
    }
}
