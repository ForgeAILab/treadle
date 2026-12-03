//! Git plumbing. `run_git` and the worktree calls follow open-forge's `git` crate
//! (crates/git/src/lib.rs, MIT, same author), trimmed to what treadle needs.

use crate::model::{CommitInfo, DiffFile, DiffStat, DiffView, ReportGit, TaskRecord};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use tokio::process::Command;

mod fingerprint;
pub(crate) use fingerprint::DiffFingerprint;

const EXCLUDE_STATE: &str = ":(exclude,glob)**/.treadle/**";
const UNTRACKED_MAX_BYTES: u64 = 1_000_000;
const UNTRACKED_MAX_FILES: usize = 200;
/// Most untracked files a diff response lists, so a stray folder of build
/// output can't make every poll ship megabytes. `stat` still counts them all.
const UNTRACKED_LIST_MAX: usize = 1_000;

pub(crate) async fn git_output(cwd: &Path, args: &[&str]) -> Result<std::process::Output> {
    git_output_timeout(cwd, args, std::time::Duration::from_secs(120)).await
}

pub(crate) async fn git_output_timeout(
    cwd: &Path,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<std::process::Output> {
    #[cfg(test)]
    {
        *git_call_counts()
            .lock()
            .unwrap()
            .entry(cwd.to_path_buf())
            .or_default() += 1;
    }
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn git {}", args.join(" ")))?;
    struct Group(Option<u32>);
    impl Drop for Group {
        fn drop(&mut self) {
            #[cfg(unix)]
            if let Some(pid) = self.0 {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
        }
    }
    let mut group = Group(child.id());
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let read = |mut pipe: Box<dyn tokio::io::AsyncRead + Unpin + Send>| async move {
        use tokio::io::AsyncReadExt;
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).await.map(|_| bytes)
    };
    let result = tokio::time::timeout(timeout, async {
        let (status, stdout, stderr) =
            tokio::try_join!(child.wait(), read(Box::new(stdout)), read(Box::new(stderr)))?;
        Ok::<_, std::io::Error>(std::process::Output {
            status,
            stdout,
            stderr,
        })
    })
    .await;
    match result {
        Ok(result) => {
            group.0 = None;
            result.with_context(|| format!("git {}", args.join(" ")))
        }
        Err(_) => {
            drop(group);
            let _ = child.kill().await;
            let _ = child.wait().await;
            bail!(
                "git {} timed out after {}s",
                args.join(" "),
                timeout.as_secs_f64()
            );
        }
    }
}

#[cfg(all(test, unix))]
mod timeout_tests {
    use super::*;
    use std::time::Duration;

    pub(super) struct Dir(pub(super) PathBuf);
    impl Dir {
        pub(super) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "treadle-git-{}-{}",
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
    impl Drop for Dir {
        fn drop(&mut self) {
            crate::fixture_cleanup::cleanup_fixture(&self.0).unwrap();
        }
    }

    #[tokio::test]
    async fn timed_out_git_names_the_command_and_kills_the_child() {
        let dir = Dir::new();
        let command = "alias.stall=!(sleep 0.5; echo escaped > escaped) & wait";
        let result = crate::test_wait::timeout(git_output_timeout(
            &dir.0,
            &["-c", command, "stall"],
            Duration::from_millis(100),
        ))
        .await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        let error = result
            .expect("git must enforce its own timeout")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("git -c") && error.contains("stall") && error.contains("timed out"),
            "{error}"
        );
        assert!(
            !dir.0.join("escaped").exists(),
            "timed-out git descendants kept running"
        );
    }
}

#[cfg(test)]
mod local_ref_tests {
    use super::*;

    #[tokio::test]
    async fn local_refs_handle_linked_worktrees_packed_refs_and_detached_head() {
        let dir = super::timeout_tests::Dir::new();
        run_git(&dir.0, &["init", "--initial-branch=main"])
            .await
            .unwrap();
        run_git(
            &dir.0,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "Initial",
            ],
        )
        .await
        .unwrap();
        let worktree = dir.0.join("worktree");
        create_worktree(&dir.0, "feature", &worktree, "main")
            .await
            .unwrap();
        assert_eq!(local_branch(&dir.0).as_deref(), Some("main"));
        assert_eq!(local_branch(&worktree).as_deref(), Some("feature"));
        run_git(&dir.0, &["pack-refs", "--all"]).await.unwrap();
        assert!(local_branch_exists(&worktree, "main"));
        assert!(!local_branch_exists(&worktree, "missing"));
        assert_eq!(
            local_object_id(&worktree, "HEAD"),
            Some(head_sha(&worktree).await.unwrap())
        );
        run_git(&worktree, &["checkout", "--detach"]).await.unwrap();
        assert_eq!(local_branch(&worktree), None);
    }
}

#[cfg(test)]
fn git_call_counts() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, usize>> {
    static COUNTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, usize>>,
    > = std::sync::OnceLock::new();
    COUNTS.get_or_init(Default::default)
}

#[cfg(test)]
pub(crate) fn git_calls(path: &Path) -> usize {
    git_call_counts()
        .lock()
        .unwrap()
        .get(path)
        .copied()
        .unwrap_or_default()
}

#[cfg(test)]
fn untracked_read_threads()
-> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, std::thread::ThreadId>> {
    static THREADS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, std::thread::ThreadId>>,
    > = std::sync::OnceLock::new();
    THREADS.get_or_init(Default::default)
}

/// The thread that last read untracked files for `worktree`.
#[cfg(test)]
pub(crate) fn untracked_read_thread(worktree: &Path) -> Option<std::thread::ThreadId> {
    untracked_read_threads()
        .lock()
        .unwrap()
        .get(worktree)
        .copied()
}

pub async fn run_git(cwd: &Path, args: &[&str]) -> Result<String> {
    let output = git_output(cwd, args).await?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub async fn repo_root(path: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(
        run_git(path, &["rev-parse", "--show-toplevel"]).await?,
    ))
}

pub async fn common_dir(path: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(
        run_git(
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?,
    ))
}

/// Whether Git can still read `path` as a checkout: its `.git` is a folder,
/// or a file whose `gitdir:` target still exists. A task folder left behind
/// after Git pruned the worktree's metadata is not a checkout, so readers
/// use the task's saved report instead.
pub fn is_checkout(path: &Path) -> bool {
    let dot = path.join(".git");
    dot.is_dir()
        || std::fs::read_to_string(&dot).is_ok_and(|text| {
            text.trim()
                .strip_prefix("gitdir: ")
                .is_some_and(|dir| path.join(dir).is_dir())
        })
}

pub async fn verify_worktree(
    path: &Path,
    common: &Path,
    branch: Option<&str>,
    check_branch: bool,
) -> Result<()> {
    anyhow::ensure!(
        repo_root(path).await?.canonicalize()? == path.canonicalize()?,
        "path is not a worktree root"
    );
    anyhow::ensure!(
        common_dir(path).await?.canonicalize()? == common.canonicalize()?,
        "worktree belongs to another repository"
    );
    if !check_branch {
        return Ok(());
    }
    let output = git_output(path, &["symbolic-ref", "--quiet", "HEAD"]).await?;
    let actual = match output.status.code() {
        Some(0) => Some(String::from_utf8_lossy(&output.stdout).trim().to_owned()),
        Some(1) => None,
        _ => bail!("could not read the worktree branch"),
    };
    let expected = branch.map(|name| format!("refs/heads/{name}"));
    anyhow::ensure!(
        actual == expected,
        "expected {}, found {}",
        expected.as_deref().unwrap_or("detached HEAD"),
        actual.as_deref().unwrap_or("detached HEAD")
    );
    Ok(())
}

pub async fn head_sha(path: &Path) -> Result<String> {
    run_git(path, &["rev-parse", "HEAD"]).await
}

fn local_git_dir(path: &Path) -> Option<PathBuf> {
    for parent in path.ancestors() {
        let dot = parent.join(".git");
        if dot.is_dir() {
            return Some(dot);
        }
        if let Ok(pointer) = std::fs::read_to_string(&dot) {
            return Some(parent.join(pointer.trim().strip_prefix("gitdir: ")?));
        }
    }
    None
}

/// Reads local ref metadata without starting git, including linked worktrees.
pub fn local_branch(path: &Path) -> Option<String> {
    std::fs::read_to_string(local_git_dir(path)?.join("HEAD"))
        .ok()?
        .trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_owned)
}

pub(crate) fn local_object_id(path: &Path, reference: &str) -> Option<String> {
    if reference != "HEAD" && !reference.starts_with("refs/")
        || reference
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    let git = local_git_dir(path)?;
    let common = std::fs::read_to_string(git.join("commondir"))
        .ok()
        .map(|dir| git.join(dir.trim()))
        .unwrap_or_else(|| git.clone());
    let mut reference = reference.to_owned();
    for _ in 0..8 {
        let value = std::fs::read_to_string(git.join(&reference))
            .or_else(|_| std::fs::read_to_string(common.join(&reference)))
            .ok();
        if let Some(value) = value {
            if let Some(symbolic) = value.trim().strip_prefix("ref: ") {
                reference = symbolic.to_owned();
                continue;
            }
            return Some(value.trim().to_owned());
        }
        return std::fs::read_to_string(common.join("packed-refs"))
            .ok()?
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find_map(|(sha, name)| (name == reference).then(|| sha.to_owned()));
    }
    None
}

/// Count paths with staged, unstaged or untracked changes, including renames once.
pub async fn uncommitted_files(worktree: &Path) -> Result<usize> {
    let output = git_output(
        worktree,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
            EXCLUDE_STATE,
        ],
    )
    .await?;
    if !output.status.success() {
        bail!(
            "git status failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(porcelain_count(&output.stdout))
}

/// Cleanup includes state paths too; only Git-ignored files may be discarded.
pub async fn cleanup_is_clean(worktree: &Path) -> Result<bool> {
    Ok(run_git(
        worktree,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )
    .await?
    .is_empty())
}

pub async fn removable_worktree(repo: &Path, worktree: &Path, branch: Option<&str>) -> Result<()> {
    let common = common_dir(repo).await?;
    verify_worktree(worktree, &common, branch, true).await?;
    anyhow::ensure!(
        worktree.canonicalize()? != repo.canonicalize()?
            && PathBuf::from(run_git(worktree, &["rev-parse", "--absolute-git-dir"]).await?)
                .canonicalize()?
                != common.canonicalize()?,
        "main checkout is protected"
    );
    let list = run_git(repo, &["worktree", "list", "--porcelain", "-z"]).await?;
    for path in list
        .split('\0')
        .filter_map(|field| field.strip_prefix("worktree "))
    {
        let path = Path::new(path);
        anyhow::ensure!(
            !path.starts_with(worktree) || path == worktree,
            "contains another worktree"
        );
    }
    Ok(())
}

fn porcelain_count(bytes: &[u8]) -> usize {
    let mut paths = bytes.split(|b| *b == 0).filter(|p| !p.is_empty());
    let mut count = 0;
    while let Some(record) = paths.next() {
        count += 1;
        if record
            .get(..2)
            .is_some_and(|status| status.contains(&b'R') || status.contains(&b'C'))
        {
            paths.next();
        }
    }
    count
}

#[cfg(test)]
mod status_tests {
    #[test]
    fn porcelain_counts_renames_once_and_preserves_unusual_filenames() {
        assert_eq!(super::porcelain_count(b""), 0);
        assert_eq!(
            super::porcelain_count(b" M a\0?? line\nname\0R  new name\0old name\0"),
            3
        );
        assert_eq!(super::porcelain_count(b" C copied\0source\0MM both\0"), 2);
    }
}

pub async fn branch_exists(repo: &Path, branch: &str) -> bool {
    run_git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await
    .is_ok()
}

pub fn local_branch_exists(repo: &Path, branch: &str) -> bool {
    local_object_id(repo, &format!("refs/heads/{branch}")).is_some()
}

/// Create `path` on a new `branch` from `base`, or reattach an existing branch.
pub async fn create_worktree(repo: &Path, branch: &str, path: &Path, base: &str) -> Result<()> {
    let path = path.to_string_lossy();
    if branch_exists(repo, branch).await {
        run_git(repo, &["worktree", "add", &path, branch]).await?;
    } else {
        run_git(repo, &["worktree", "add", "-b", branch, &path, base]).await?;
    }
    Ok(())
}

/// Make every worktree of this repo ignore `.treadle/` without touching tracked files.
pub async fn ensure_excluded(common: &Path, pattern: &str) -> Result<()> {
    let info = common.join("info");
    tokio::fs::create_dir_all(&info).await?;
    let exclude = info.join("exclude");
    let current = tokio::fs::read_to_string(&exclude)
        .await
        .unwrap_or_default();
    if current.lines().any(|l| l.trim() == pattern) {
        return Ok(());
    }
    let mut next = current;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(pattern);
    next.push('\n');
    tokio::fs::write(&exclude, next).await?;
    Ok(())
}

async fn untracked(worktree: &Path) -> Result<Vec<String>> {
    let out = git_output(
        worktree,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
            EXCLUDE_STATE,
        ],
    )
    .await?;
    anyhow::ensure!(out.status.success(), "cannot list untracked files");
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

fn untracked_text(path: &Path) -> std::result::Result<Vec<u8>, String> {
    use std::io::Read;
    let metadata =
        std::fs::symlink_metadata(path).map_err(|_| "file unavailable, not shown".to_owned())?;
    if !metadata.is_file() {
        return Err("not a regular text file, not shown".into());
    }
    if metadata.len() >= UNTRACKED_MAX_BYTES {
        return Err(format!("large file, {} bytes, not shown", metadata.len()));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(UNTRACKED_MAX_BYTES).read_to_end(&mut bytes))
        .map_err(|_| "file unavailable, not shown".to_owned())?;
    if bytes.len() as u64 >= UNTRACKED_MAX_BYTES {
        return Err(format!(
            "large file, {} bytes, not shown",
            std::fs::metadata(path).map_or(bytes.len() as u64, |m| m.len())
        ));
    }
    if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
        return Err("binary file, not shown".into());
    }
    Ok(bytes)
}

/// Working tree (committed + uncommitted + untracked) against `base`.
pub async fn diff_files(worktree: &Path, base: &str) -> Result<Vec<DiffFile>> {
    diff_files_for(worktree, base, None).await
}

pub async fn diff_files_scoped(
    worktree: &Path,
    base: &str,
    task: &TaskRecord,
) -> Result<Vec<DiffFile>> {
    diff_files_for(worktree, base, (!task.owns.is_empty()).then_some(task)).await
}

async fn diff_files_for(
    worktree: &Path,
    base: &str,
    task: Option<&TaskRecord>,
) -> Result<Vec<DiffFile>> {
    let mut files = if task.is_some() {
        let out = git_output(
            worktree,
            &[
                "diff",
                "--numstat",
                "--no-renames",
                "-z",
                base,
                "--",
                ".",
                EXCLUDE_STATE,
            ],
        )
        .await?;
        anyhow::ensure!(out.status.success(), "cannot read scoped diff statistics");
        out.stdout
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .filter_map(|line| {
                let mut parts = line.splitn(3, |b| *b == b'\t');
                let insertions = std::str::from_utf8(parts.next()?)
                    .ok()?
                    .parse()
                    .unwrap_or(0);
                let deletions = std::str::from_utf8(parts.next()?)
                    .ok()?
                    .parse()
                    .unwrap_or(0);
                Some(DiffFile {
                    path: String::from_utf8_lossy(parts.next()?).into_owned(),
                    insertions,
                    deletions,
                    untracked: false,
                    note: None,
                })
            })
            .collect::<Vec<_>>()
    } else {
        let numstat = run_git(
            worktree,
            &["diff", "--numstat", base, "--", ".", EXCLUDE_STATE],
        )
        .await?;
        numstat_files(&numstat)
    };
    files.retain(|file| task.is_none_or(|task| crate::path_ownership::allowed(task, &file.path)));
    let untracked: Vec<_> = untracked(worktree)
        .await?
        .into_iter()
        .filter(|path| task.is_none_or(|task| crate::path_ownership::allowed(task, path)))
        .collect();
    let untracked = if untracked.len() > UNTRACKED_MAX_FILES {
        spread_by_folder(untracked, 0)
    } else {
        untracked
    };
    let worktree = worktree.to_path_buf();
    files.extend(tokio::task::spawn_blocking(move || untracked_files(&worktree, untracked)).await?);
    Ok(files)
}

/// Orders paths so that any prefix spreads across folders: each round takes
/// one path from every folder, smallest folders first. Only the first
/// untracked files get read and listed, so without this a few new files can
/// sort behind thousands in one stray folder and never be shown. A flat list
/// of files keeps its order.
fn spread_by_folder(paths: Vec<String>, depth: usize) -> Vec<String> {
    // Lossy decoding can turn two non-UTF-8 names into the same string, and
    // equal paths would otherwise never split into smaller groups.
    if paths.len() <= 1
        || paths
            .iter()
            .all(|path| path.split('/').nth(depth).is_none())
    {
        return paths;
    }
    let mut groups = std::collections::BTreeMap::<String, Vec<String>>::new();
    for path in paths {
        let key = path.split('/').nth(depth).unwrap_or_default().to_owned();
        groups.entry(key).or_default().push(path);
    }
    let mut groups: Vec<_> = groups
        .into_values()
        .map(|group| spread_by_folder(group, depth + 1).into_iter())
        .collect();
    groups.sort_by_key(|group| group.len());
    let mut ordered = Vec::new();
    while !groups.is_empty() {
        groups.retain_mut(|group| group.next().map(|path| ordered.push(path)).is_some());
    }
    ordered
}

fn bound_untracked_files(files: &mut Vec<DiffFile>) -> usize {
    let untracked = files.iter().filter(|file| file.untracked).count();
    if untracked <= UNTRACKED_LIST_MAX {
        return 0;
    }
    let mut kept = 0;
    files.retain(|file| {
        kept += usize::from(file.untracked);
        !file.untracked || kept <= UNTRACKED_LIST_MAX
    });
    untracked - UNTRACKED_LIST_MAX
}

/// Drops untracked files past `UNTRACKED_LIST_MAX` from what a client is sent.
/// `files` arrives in `spread_by_folder` order, so the files kept span every
/// folder; `stat` is left as it was and still counts every file.
pub fn bound_untracked_list(view: &mut DiffView) {
    let dropped = bound_untracked_files(&mut view.files);
    if dropped > 0 {
        view.notes
            .push(format!("{dropped} more untracked files not listed"));
    }
}

fn untracked_files(worktree: &Path, paths: Vec<String>) -> Vec<DiffFile> {
    #[cfg(test)]
    untracked_read_threads()
        .lock()
        .unwrap()
        .insert(worktree.to_path_buf(), std::thread::current().id());
    paths
        .into_iter()
        .enumerate()
        .map(|(index, path)| {
            let (insertions, note) = if index >= UNTRACKED_MAX_FILES {
                (0, Some("untracked file limit reached, not shown".into()))
            } else {
                match untracked_text(&worktree.join(&path)) {
                    Ok(bytes) => (
                        bytes.iter().filter(|&&b| b == b'\n').count()
                            + usize::from(bytes.last().is_some_and(|&b| b != b'\n')),
                        None,
                    ),
                    Err(note) => (0, Some(note)),
                }
            };
            DiffFile {
                insertions,
                deletions: 0,
                untracked: true,
                path,
                note,
            }
        })
        .collect()
}

fn numstat_files(numstat: &str) -> Vec<DiffFile> {
    numstat
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let ins = parts.next()?.parse().unwrap_or(0);
            let del = parts.next()?.parse().unwrap_or(0);
            Some(DiffFile {
                path: parts.next()?.to_string(),
                insertions: ins,
                deletions: del,
                untracked: false,
                note: None,
            })
        })
        .collect()
}

pub fn stat_of(files: &[DiffFile]) -> DiffStat {
    DiffStat {
        files: files.len(),
        insertions: files.iter().map(|f| f.insertions).sum(),
        deletions: files.iter().map(|f| f.deletions).sum(),
    }
}

pub async fn report_facts(repo: &Path, worktree: &Path, base: &str) -> Result<ReportGit> {
    let files = diff_files(worktree, base).await?;
    let tip_sha = head_sha(worktree).await?;
    report_with_files(repo, base, tip_sha, files).await
}

async fn report_with_files(
    repo: &Path,
    base: &str,
    tip_sha: String,
    mut files: Vec<DiffFile>,
) -> Result<ReportGit> {
    let log = run_git(
        repo,
        &[
            "log",
            "--format=%H%x1f%s%x1f%ct",
            &format!("{base}..{tip_sha}"),
        ],
    )
    .await?;
    let commits: Vec<CommitInfo> = log
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\x1f');
            Some(CommitInfo {
                sha: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
                at: parts.next()?.parse::<u64>().ok()? * 1000,
            })
        })
        .collect();
    let merged = !commits.is_empty()
        && run_git(repo, &["merge-base", "--is-ancestor", &tip_sha, "HEAD"])
            .await
            .is_ok();
    let diff = stat_of(&files);
    bound_untracked_files(&mut files);
    Ok(ReportGit {
        diff,
        files,
        commits,
        tip_sha,
        merged,
    })
}

pub async fn diff(worktree: &Path, base: &str) -> Result<DiffView> {
    diff_for(worktree, base, None).await
}

pub async fn diff_scoped(worktree: &Path, base: &str, task: &TaskRecord) -> Result<DiffView> {
    diff_for(worktree, base, (!task.owns.is_empty()).then_some(task)).await
}

async fn diff_for(worktree: &Path, base: &str, task: Option<&TaskRecord>) -> Result<DiffView> {
    let files = diff_files_for(worktree, base, task).await?;
    let mut patch = if task.is_some() {
        patch_paths(
            worktree,
            &[base],
            &files
                .iter()
                .filter(|f| !f.untracked)
                .map(|f| f.path.clone())
                .collect::<Vec<_>>(),
        )
        .await?
    } else {
        run_git(worktree, &["diff", base, "--", ".", EXCLUDE_STATE]).await?
    };
    let untracked = files.iter().filter(|file| file.untracked).count();
    let notes: Vec<_> = (untracked > UNTRACKED_MAX_FILES)
        .then(|| {
            format!(
                "{} more untracked files not shown",
                untracked - UNTRACKED_MAX_FILES
            )
        })
        .into_iter()
        .collect();
    for file in files
        .iter()
        .filter(|f| f.untracked)
        .take(UNTRACKED_MAX_FILES)
    {
        if let Some(note) = &file.note {
            patch.push_str(&format!("\n# {}: {note}\n", file.path));
            continue;
        }
        // `--no-index` exits 1 when the files differ, which is always here.
        let out = git_output(
            worktree,
            &["diff", "--no-index", "--", "/dev/null", &file.path],
        )
        .await?;
        anyhow::ensure!(
            matches!(out.status.code(), Some(0 | 1)),
            "couldn't diff untracked file {}",
            file.path
        );
        if !patch.is_empty() && !patch.ends_with('\n') {
            patch.push('\n');
        }
        patch.push_str(&String::from_utf8_lossy(&out.stdout));
    }
    for note in &notes {
        patch.push_str(&format!("\n# {note}\n"));
    }
    Ok(DiffView {
        stat: stat_of(&files),
        files,
        patch,
        notes,
        ..Default::default()
    })
}

pub async fn patch_between(repo: &Path, base: &str, tip: &str) -> Result<String> {
    run_git(repo, &["diff", base, tip, "--", ".", EXCLUDE_STATE]).await
}

async fn patch_paths(repo: &Path, revisions: &[&str], paths: &[String]) -> Result<String> {
    if paths.is_empty() {
        return Ok(String::new());
    }
    let literal: Vec<_> = paths.iter().map(|p| format!(":(top,literal){p}")).collect();
    let mut args = vec!["diff", "--no-renames"];
    args.extend_from_slice(revisions);
    args.push("--");
    args.extend(literal.iter().map(String::as_str));
    run_git(repo, &args).await
}

pub async fn patch_between_scoped(
    repo: &Path,
    base: &str,
    tip: &str,
    task: &TaskRecord,
) -> Result<String> {
    if task.owns.is_empty() {
        return patch_between(repo, base, tip).await;
    }
    let out = git_output(
        repo,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            base,
            tip,
            "--",
            ".",
            EXCLUDE_STATE,
        ],
    )
    .await?;
    anyhow::ensure!(out.status.success(), "cannot list retained diff paths");
    let paths = out
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .filter(|p| crate::path_ownership::allowed(task, p))
        .collect::<Vec<_>>();
    patch_paths(repo, &[base, tip], &paths).await
}

#[cfg(test)]
mod untracked_tests {
    use super::*;

    #[test]
    fn spreading_takes_turns_by_folder_and_survives_equal_paths() {
        let paths = [
            "big/1",
            "big/2",
            "big/3",
            "same",
            "same",
            "small/a/x",
            "top",
        ];
        let spread = spread_by_folder(paths.map(String::from).to_vec(), 0);
        assert_eq!(
            spread,
            [
                "small/a/x",
                "top",
                "same",
                "big/1",
                "same",
                "big/2",
                "big/3"
            ]
        );
    }

    #[test]
    fn text_limit_is_strict_and_non_text_files_are_skipped() {
        let path = std::env::temp_dir().join(format!(
            "treadle-untracked-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, vec![b'x'; 999_999]).unwrap();
        assert_eq!(untracked_text(&path).unwrap().len(), 999_999);
        std::fs::write(&path, vec![b'x'; 1_000_000]).unwrap();
        assert_eq!(
            untracked_text(&path).unwrap_err(),
            "large file, 1000000 bytes, not shown"
        );
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert_eq!(untracked_text(&path).unwrap_err(), "binary file, not shown");
        #[cfg(unix)]
        {
            let link = path.with_extension("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert_eq!(
                untracked_text(&link).unwrap_err(),
                "not a regular text file, not shown"
            );
            std::fs::remove_file(link).unwrap();
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn bound_untracked_files_keeps_tracked_and_caps_untracked() {
        let mut files = vec![DiffFile {
            path: "src/lib.rs".into(),
            insertions: 5,
            deletions: 1,
            untracked: false,
            note: None,
        }];
        for index in 0..(UNTRACKED_LIST_MAX + 7) {
            files.push(DiffFile {
                path: format!("build/out-{index}.txt"),
                insertions: 1,
                deletions: 0,
                untracked: true,
                note: None,
            });
        }
        let stat = stat_of(&files);
        assert_eq!(stat.files, UNTRACKED_LIST_MAX + 8);
        assert_eq!(bound_untracked_files(&mut files), 7);
        assert_eq!(files.len(), UNTRACKED_LIST_MAX + 1);
        assert!(files.iter().any(|f| f.path == "src/lib.rs" && !f.untracked));
        assert_eq!(
            files.iter().filter(|f| f.untracked).count(),
            UNTRACKED_LIST_MAX
        );
    }
}
