use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use ignore::gitignore::GitignoreBuilder;

pub fn create_log(worktree: &Path) -> Result<std::fs::File> {
    metadata_dir(worktree)?;
    safe_destination(worktree, Path::new(".treadle/setup.log"))?;
    Ok(std::fs::File::create(worktree.join(".treadle/setup.log"))?)
}

pub fn metadata_dir(worktree: &Path) -> Result<()> {
    safe_destination(worktree, Path::new(".treadle"))?;
    std::fs::create_dir_all(worktree.join(".treadle"))?;
    Ok(())
}

pub fn append_error(worktree: &Path, message: &str) {
    use std::io::Write;
    if safe_destination(worktree, Path::new(".treadle/setup.log")).is_ok()
        && let Ok(mut log) = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(worktree.join(".treadle/setup.log"))
    {
        let _ = writeln!(log, "\nSetup failed: {message}");
    }
}

/// Read a bounded suffix even when a setup command writes a very large log.
pub fn log_tail(worktree: &Path) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut log) = std::fs::File::open(worktree.join(".treadle/setup.log")) else {
        return Vec::new();
    };
    let Ok(size) = log.metadata().map(|metadata| metadata.len()) else {
        return Vec::new();
    };
    let start = size.saturating_sub(8192);
    if log.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if log.take(8192).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = text.lines().skip(usize::from(start > 0)).collect();
    lines[lines.len().saturating_sub(20)..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

pub async fn run_command(
    worktree: &Path,
    command: &str,
    timeout: std::time::Duration,
    log: &std::fs::File,
    env: &[(String, String)],
) -> Result<()> {
    use std::io::Write;
    writeln!(log.try_clone()?, "$ {command}")?;
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut process = tokio::process::Command::new(shell);
    process
        .args(["-c", command])
        .current_dir(worktree)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .kill_on_drop(true);
    #[cfg(unix)]
    process.process_group(0);
    let mut child = process.spawn().context("start worktree_setup shell")?;
    #[cfg(unix)]
    let _group = SetupProcessGroup(child.id().context("setup shell has no process id")?);
    let status = tokio::time::timeout(timeout, child.wait()).await;
    match status {
        Ok(status) => {
            let status = status?;
            ensure!(status.success(), "worktree_setup exited with {status}");
        }
        Err(_) => {
            #[cfg(unix)]
            _group.kill();
            let _ = child.kill().await;
            let _ = child.wait().await;
            bail!(
                "worktree_setup timed out after {} seconds",
                timeout.as_secs()
            );
        }
    }
    Ok(())
}

#[cfg(unix)]
struct SetupProcessGroup(u32);

#[cfg(unix)]
impl SetupProcessGroup {
    fn kill(&self) {
        // The setup shell gets its own group, so timeout also stops its children.
        unsafe {
            libc::kill(-(self.0 as i32), libc::SIGKILL);
        }
    }
}

#[cfg(unix)]
impl Drop for SetupProcessGroup {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Prepare a fresh checkout as a new task worktree is prepared: the
/// `.worktreeinclude` copies, then `setup` unless it is blank, both logged.
pub async fn prepare(
    repo: &Path,
    worktree: &Path,
    setup: Option<&str>,
    timeout: std::time::Duration,
    log: &std::fs::File,
    env: &[(String, String)],
) -> Result<()> {
    use std::io::Write;
    let copied = copy_included(repo, worktree).await?;
    writeln!(
        log.try_clone()?,
        "Copied {copied} local files from .worktreeinclude."
    )?;
    if let Some(command) = setup.filter(|command| !command.trim().is_empty()) {
        run_command(worktree, command, timeout, log, env).await?;
    }
    Ok(())
}

/// Copy only local paths selected by the repository's gitignore-style manifest.
pub async fn copy_included(repo: &Path, worktree: &Path) -> Result<usize> {
    let repo = repo.to_owned();
    let worktree = worktree.to_owned();
    tokio::task::spawn_blocking(move || copy_local(&repo, &worktree).map(|copied| copied.files))
        .await?
}

#[derive(Debug, Default)]
struct Copied {
    /// Files and symlinks placed, including those inside cloned directories.
    files: usize,
    /// Entries the walk visited below the repository root.
    visited: usize,
    /// Directories cloned whole, one clonefile call each.
    cloned: Vec<PathBuf>,
}

struct Selected {
    relative: PathBuf,
    kind: std::fs::FileType,
    link: Option<PathBuf>,
    /// The planned whole-directory clone this entry lies in.
    within: Option<PathBuf>,
    whole: bool,
}

/// Literal leading components of the positive manifest patterns. No path
/// below a directory that disagrees with all of them can be selected.
struct Reach(Option<Vec<Vec<String>>>);

impl Reach {
    fn new<'a>(lines: impl IntoIterator<Item = &'a str>) -> Self {
        let mut prefixes = Vec::new();
        for line in lines {
            if line.trim().is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let pattern = line.strip_suffix('/').unwrap_or(line);
            // Without an inner slash a pattern matches at any depth. Trailing
            // spaces are the matcher's to interpret.
            if !pattern.contains('/') || line.ends_with(char::is_whitespace) {
                return Self(None);
            }
            prefixes.push(
                pattern
                    .strip_prefix('/')
                    .unwrap_or(pattern)
                    .split('/')
                    .take_while(|part| {
                        !part.is_empty() && !part.contains(['*', '?', '[', '{', '\\'])
                    })
                    .map(str::to_owned)
                    .collect(),
            );
        }
        Self(Some(prefixes))
    }

    fn may_select_under(&self, dir: &Path) -> bool {
        self.0.as_ref().is_none_or(|prefixes| {
            prefixes.iter().any(|prefix| {
                dir.components()
                    .zip(prefix)
                    .all(|(part, literal)| part.as_os_str() == literal.as_str())
            })
        })
    }
}

fn tracked(repo: &Path) -> Result<std::collections::HashSet<PathBuf>> {
    let output = std::process::Command::new("git")
        .args(["ls-files", "--cached", "-z"])
        .current_dir(repo)
        .output()?;
    ensure!(output.status.success(), "cannot list tracked files");
    output
        .stdout
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|bytes| {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStrExt;
                Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
            }
            #[cfg(not(unix))]
            {
                Ok(PathBuf::from(std::str::from_utf8(bytes)?))
            }
        })
        .collect()
}

fn copy_local(repo: &Path, worktree: &Path) -> Result<Copied> {
    let repo = repo.canonicalize()?;
    let worktree = worktree.canonicalize()?;
    ensure!(
        repo != worktree,
        "cannot copy local files into the source checkout"
    );
    let manifest = repo.join(".worktreeinclude");
    match std::fs::symlink_metadata(&manifest) {
        Ok(_) => ensure!(
            manifest.canonicalize()?.starts_with(&repo),
            ".worktreeinclude points outside the repository"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Copied::default());
        }
        Err(error) => return Err(error.into()),
    }
    let contents = match std::fs::read_to_string(&manifest) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Copied::default());
        }
        Err(error) => return Err(error).context("read .worktreeinclude"),
    };
    let mut builder = GitignoreBuilder::new(&repo);
    for (number, line) in contents.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Leading / anchors a gitignore pattern; parent components never do.
        let unescaped = line.replace('\\', "");
        ensure!(
            !unescaped.split('/').any(|part| part == "..")
                && !unescaped.contains(':')
                && !line.contains('\0'),
            ".worktreeinclude line {} escapes the repository",
            number + 1
        );
        builder.add_line(Some(manifest.clone()), line)?;
    }
    let matcher = builder.build()?;
    let reach = Reach::new(contents.lines());
    let mut tracked = tracked(&repo)?;
    tracked.extend(self::tracked(&worktree)?);
    let destination = worktree.clone();
    let tracked_paths = tracked.clone();
    let source_root = repo.clone();
    let skipped = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let walk_skipped = skipped.clone();
    let walker = ignore::WalkBuilder::new(&repo)
        .hidden(false)
        .ignore(false)
        .git_ignore(false)
        .git_exclude(false)
        .git_global(false)
        .parents(false)
        .follow_links(false)
        .filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let Ok(relative) = entry.path().strip_prefix(&source_root) else {
                return false;
            };
            let keep = entry.file_name() != ".git"
                && entry.file_name() != ".treadle"
                && !entry.path().starts_with(&destination)
                && !tracked_paths.contains(relative)
                && (!entry.file_type().is_some_and(|kind| kind.is_dir())
                    || reach.may_select_under(relative));
            if !keep {
                walk_skipped
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(relative.to_owned());
            }
            keep
        })
        .build();
    let mut copied = Copied::default();
    // Paths left out of the copy; no directory holding one is cloned whole.
    let mut left_out = Vec::new();
    let mut selected = Vec::new();
    for entry in walker {
        let entry = entry?;
        if entry.depth() == 0 {
            continue;
        }
        copied.visited += 1;
        let source = entry.path();
        let relative = source.strip_prefix(&repo)?;
        let kind = entry
            .file_type()
            .context("cannot determine local file type")?;
        // Sockets, FIFOs and devices are runtime artifacts of a running tool
        // (for example a code index daemon); they can't be copied, so skip them.
        if tracked.contains(relative)
            || !matcher
                .matched_path_or_any_parents(source, kind.is_dir())
                .is_ignore()
            || !(kind.is_file() || kind.is_dir() || kind.is_symlink())
        {
            left_out.push(relative.to_owned());
            continue;
        }
        let link = if kind.is_symlink() {
            let target = source
                .canonicalize()
                .with_context(|| format!("resolve symlink {}", source.display()))?;
            ensure!(
                target.starts_with(&repo),
                "symlink {} points outside the repository",
                source.display()
            );
            let relative_target = target.strip_prefix(&repo)?;
            ensure!(
                !relative_target
                    .components()
                    .any(|part| part.as_os_str() == ".git" || part.as_os_str() == ".treadle"),
                "symlink {} points into private metadata",
                source.display()
            );
            Some(worktree.join(relative_target))
        } else {
            None
        };
        if let Some(link) = &link {
            safe_destination(
                &worktree,
                relative.parent().context("local path has no parent")?,
            )?;
            if std::fs::read_link(worktree.join(relative)).is_ok_and(|existing| existing == *link) {
                continue;
            }
        }
        selected.push(Selected {
            relative: relative.to_owned(),
            kind,
            link,
            within: None,
            whole: false,
        });
    }
    let skipped = std::mem::take(
        &mut *skipped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    let mut partial = std::collections::HashSet::new();
    for path in left_out.iter().chain(&skipped) {
        for parent in path.ancestors().skip(1) {
            if !partial.insert(parent.to_owned()) {
                break;
            }
        }
    }
    // A selected directory with nothing left out below it, and no destination
    // yet, is cloned with one call.
    let mut wholes = std::collections::HashSet::new();
    for entry in &mut selected {
        entry.within = entry
            .relative
            .ancestors()
            .skip(1)
            .find(|parent| wholes.contains(*parent))
            .map(Path::to_owned);
        entry.whole = entry.within.is_none()
            && entry.kind.is_dir()
            && !partial.contains(&entry.relative)
            && std::fs::symlink_metadata(worktree.join(&entry.relative))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        if entry.whole {
            wholes.insert(entry.relative.clone());
        }
    }
    for entry in &selected {
        if entry.within.is_none() {
            safe_destination(&worktree, &entry.relative)?;
        }
    }
    let mut cloned = std::collections::HashSet::new();
    let mut can_clone = true;
    for entry in selected {
        let target = worktree.join(&entry.relative);
        if entry
            .within
            .as_ref()
            .is_some_and(|root| cloned.contains(root))
        {
            // Already in place; internal links still move to the new worktree.
            if let Some(link) = entry.link {
                std::fs::remove_file(&target)?;
                symlink(&link, &target)?;
            }
            if !entry.kind.is_dir() {
                copied.files += 1;
            }
            continue;
        }
        safe_destination(&worktree, &entry.relative)?;
        if entry.whole && can_clone {
            std::fs::create_dir_all(target.parent().context("local path has no parent")?)?;
            if clonefile(&repo.join(&entry.relative), &target)? {
                cloned.insert(entry.relative.clone());
                copied.cloned.push(entry.relative);
                continue;
            }
            // Off APFS copy file by file, without anything a failed clone left.
            can_clone = false;
            if std::fs::symlink_metadata(&target).is_ok_and(|metadata| metadata.is_dir()) {
                std::fs::remove_dir_all(&target)?;
            }
        }
        if entry.kind.is_dir() {
            std::fs::create_dir_all(&target)?;
        } else {
            std::fs::create_dir_all(target.parent().context("local path has no parent")?)?;
            if let Some(link) = entry.link {
                symlink(&link, &target)?;
            } else {
                clone_or_copy(&repo.join(&entry.relative), &target)
                    .with_context(|| format!("copy {}", entry.relative.display()))?;
            }
            copied.files += 1;
        }
    }
    Ok(copied)
}

fn symlink(link: &Path, target: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(link, target)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        bail!(
            "copying symlinks is unsupported on this platform: {} -> {}",
            target.display(),
            link.display()
        )
    }
}

fn safe_destination(root: &Path, relative: &Path) -> Result<()> {
    let mut path = root.to_owned();
    for part in relative.components() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "local path escapes the repository"
        );
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_symlink() => {
                bail!("destination {} is a symlink", path.display())
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn clone_or_copy(source: &Path, target: &Path) -> Result<()> {
    if !clonefile(source, target)? {
        std::fs::copy(source, target)?;
    }
    Ok(())
}

/// Make a copy-on-write APFS clone; a directory is cloned with its whole tree.
/// Returns false where cloning is unavailable, such as other filesystems.
fn clonefile(source: &Path, target: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let source = std::ffi::CString::new(source.as_os_str().as_bytes())?;
        let target = std::ffi::CString::new(target.as_os_str().as_bytes())?;
        Ok(unsafe { libc::clonefile(source.as_ptr(), target.as_ptr(), 0) } == 0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (source, target);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        worktree: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.root);
        }
    }

    impl Fixture {
        async fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "treadle-include-{}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let repo = root.join("repo");
            let worktree = root.join("worker");
            crate::fixture_cleanup::create_fixture_dirs(&repo).unwrap();
            for args in [
                vec!["init", "--quiet"],
                vec![
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "commit",
                    "--allow-empty",
                    "--quiet",
                    "-m",
                    "fixture",
                ],
            ] {
                crate::git::run_git(&repo, &args).await.unwrap();
            }
            crate::git::create_worktree(&repo, "worker", &worktree, "HEAD")
                .await
                .unwrap();
            Self {
                root,
                repo,
                worktree,
            }
        }
        fn write(&self, name: &str, contents: &str) {
            let path = self.repo.join(name);
            crate::fixture_cleanup::create_fixture_dirs(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
    }

    #[tokio::test]
    async fn setup_command_uses_the_worktree_and_logs_both_streams_and_exit_status() {
        let f = Fixture::new().await;
        let log = create_log(&f.worktree).unwrap();
        let env = crate::agents::env(
            "t1",
            &f.worktree,
            Path::new("/usr/bin/treadle"),
            &Default::default(),
            &Default::default(),
        );
        run_command(
            &f.worktree,
            "pwd > cwd; echo output; echo error >&2",
            std::time::Duration::from_secs(5),
            &log,
            &env,
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(f.worktree.join("cwd"))
                .unwrap()
                .trim(),
            f.worktree.to_str().unwrap()
        );
        let output = log_tail(&f.worktree).join("\n");
        assert!(output.contains("output") && output.contains("error"));
        let error = run_command(
            &f.worktree,
            "exit 17",
            std::time::Duration::from_secs(5),
            &log,
            &env,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("17"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_the_shell_and_its_background_children() {
        let f = Fixture::new().await;
        let log = create_log(&f.worktree).unwrap();
        let env = crate::agents::env(
            "t1",
            &f.worktree,
            Path::new("/usr/bin/treadle"),
            &Default::default(),
            &Default::default(),
        );
        let error = run_command(
            &f.worktree,
            "(sleep 0.5; echo escaped > escaped) & wait",
            std::time::Duration::from_millis(100),
            &log,
            &env,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("timed out"));
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        assert!(!f.worktree.join("escaped").exists());
    }

    #[tokio::test]
    async fn setup_log_tail_is_bounded() {
        let f = Fixture::new().await;
        create_log(&f.worktree).unwrap();
        let mut content = "x".repeat(20_000);
        for line in 0..30 {
            content.push_str(&format!("\nline {line}"));
        }
        std::fs::write(f.worktree.join(".treadle/setup.log"), content).unwrap();
        assert_eq!(
            log_tail(&f.worktree),
            (10..30)
                .map(|line| format!("line {line}"))
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn copies_local_globs_directories_and_negations_without_tracked_files() {
        let f = Fixture::new().await;
        f.write(".gitignore", ".env\n.cache/\n");
        f.write(
            ".worktreeinclude",
            "# shared local paths\n/.env\n.cache/\n!.cache/private*\n*.local\n\\#literal\ntracked-dir/\n",
        );
        f.write(".env", "SECRET=local");
        f.write(".cache/sub/index", "index");
        f.write(".cache/private.key", "secret");
        f.write("sub/settings.local", "untracked");
        f.write("#literal", "literal");
        f.write("tracked.local", "tracked");
        f.write("tracked-dir/source", "tracked gitlink content");
        f.write("unselected", "skip");
        crate::git::run_git(&f.repo, &["add", "tracked.local"])
            .await
            .unwrap();
        let sha = crate::git::head_sha(&f.repo).await.unwrap();
        crate::git::run_git(
            &f.repo,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{sha},tracked-dir"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(copy_included(&f.repo, &f.worktree).await.unwrap(), 4);
        for path in [".env", ".cache/sub/index", "sub/settings.local", "#literal"] {
            assert_eq!(
                std::fs::read(f.repo.join(path)).unwrap(),
                std::fs::read(f.worktree.join(path)).unwrap()
            );
        }
        for path in [".cache/private.key", "tracked.local", "unselected"] {
            assert!(!f.worktree.join(path).exists());
        }
        assert!(!f.worktree.join("tracked-dir/source").exists());
        std::fs::write(f.worktree.join(".cache/sub/index"), "worker").unwrap();
        assert_eq!(
            std::fs::read_to_string(f.repo.join(".cache/sub/index")).unwrap(),
            "index"
        );
    }

    #[tokio::test]
    async fn directory_negations_skip_lock_and_pid_files() {
        for manifest in [
            ".codegraph/\n!.codegraph/*.lock\n!.codegraph/*.pid\n",
            include_str!("../.worktreeinclude"),
        ] {
            let f = Fixture::new().await;
            f.write(".worktreeinclude", manifest);
            let included = [
                ".codegraph/index.db",
                ".codegraph/config.json",
                ".codegraph/sub/index.db",
            ];
            let excluded = [
                ".codegraph/codegraph.lock",
                ".codegraph/daemon.pid",
                ".codegraph/writer.pid",
            ];
            for path in included.iter().chain(excluded.iter()) {
                f.write(path, path);
            }
            assert_eq!(
                copy_included(&f.repo, &f.worktree).await.unwrap(),
                included.len(),
                "manifest: {manifest}"
            );
            for path in included {
                assert_eq!(
                    std::fs::read_to_string(f.worktree.join(path)).unwrap(),
                    path
                );
            }
            for path in excluded {
                assert!(!f.worktree.join(path).exists(), "copied {path}");
            }
        }
    }

    #[tokio::test]
    async fn missing_manifest_is_a_noop_and_parent_patterns_are_refused() {
        let f = Fixture::new().await;
        assert_eq!(copy_included(&f.repo, &f.worktree).await.unwrap(), 0);
        for pattern in [
            "../outside",
            "cache/../../outside",
            "\\.\\./outside",
            "C:/outside",
        ] {
            f.write(".worktreeinclude", pattern);
            assert!(
                copy_included(&f.repo, &f.worktree)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("escapes")
            );
        }
    }

    #[tokio::test]
    async fn broad_patterns_never_copy_git_or_treadle_metadata() {
        let f = Fixture::new().await;
        f.write(".worktreeinclude", "*\n");
        f.write(".treadle/config.json", "private");
        f.write("sub/.git/config", "nested metadata");
        f.write("local", "copy");
        copy_included(&f.repo, &f.worktree).await.unwrap();
        assert!(f.worktree.join(".git").is_file());
        assert!(!f.worktree.join(".treadle").exists());
        assert!(!f.worktree.join("sub/.git").exists());
        assert!(f.worktree.join("local").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn included_sockets_are_skipped_not_fatal() {
        let f = Fixture::new().await;
        f.write(".worktreeinclude", "cache/\n");
        f.write("cache/index.db", "index");
        let _listener =
            std::os::unix::net::UnixListener::bind(f.repo.join("cache/d.sock")).unwrap();
        copy_included(&f.repo, &f.worktree).await.unwrap();
        assert!(f.worktree.join("cache/index.db").is_file());
        assert!(!f.worktree.join("cache/d.sock").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinks_are_confined_in_both_source_and_destination() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let f = Fixture::new().await;
        f.write(".worktreeinclude", "cache/\n");
        f.write("cache/run", "script");
        std::fs::set_permissions(
            f.repo.join("cache/run"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        symlink(&f.root, f.repo.join("cache/outside")).unwrap();
        assert!(
            copy_included(&f.repo, &f.worktree)
                .await
                .unwrap_err()
                .to_string()
                .contains("outside")
        );
        assert!(!f.worktree.join("cache/run").exists());
        std::fs::remove_file(f.repo.join("cache/outside")).unwrap();
        symlink(f.repo.join("cache/run"), f.repo.join("cache/link")).unwrap();
        copy_included(&f.repo, &f.worktree).await.unwrap();
        assert_eq!(
            std::fs::canonicalize(f.worktree.join("cache/link")).unwrap(),
            f.worktree.join("cache/run").canonicalize().unwrap()
        );
        assert_eq!(
            std::fs::metadata(f.worktree.join("cache/run"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        std::fs::remove_dir_all(f.worktree.join("cache")).unwrap();
        copy_included(&f.repo, &f.worktree).await.unwrap();
        copy_included(&f.repo, &f.worktree).await.unwrap();
        std::fs::remove_dir_all(f.worktree.join("cache")).unwrap();
        symlink(&f.root, f.worktree.join("cache")).unwrap();
        assert!(
            copy_included(&f.repo, &f.worktree)
                .await
                .unwrap_err()
                .to_string()
                .contains("destination")
        );
        symlink(&f.root, f.worktree.join(".treadle")).unwrap();
        assert!(metadata_dir(&f.worktree).is_err());
        std::fs::remove_file(f.repo.join(".worktreeinclude")).unwrap();
        std::fs::write(f.root.join("outside-manifest"), "cache/\n").unwrap();
        symlink(
            f.root.join("outside-manifest"),
            f.repo.join(".worktreeinclude"),
        )
        .unwrap();
        assert!(
            copy_included(&f.repo, &f.worktree)
                .await
                .unwrap_err()
                .to_string()
                .contains(".worktreeinclude points outside")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn included_directory_is_cloned_whole_with_identical_contents() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let f = Fixture::new().await;
        f.write(".worktreeinclude", "/cache/\n");
        f.write("cache/index", "index");
        f.write("cache/sub/data", "data");
        f.write("cache/run", "script");
        std::fs::set_permissions(
            f.repo.join("cache/run"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        symlink("sub/data", f.repo.join("cache/link")).unwrap();
        let copied = copy_local(&f.repo, &f.worktree).unwrap();
        assert_eq!(copied.files, 4);
        #[cfg(target_os = "macos")]
        assert_eq!(copied.cloned, [PathBuf::from("cache")]);
        for path in ["cache/index", "cache/sub/data", "cache/run"] {
            assert_eq!(
                std::fs::read(f.repo.join(path)).unwrap(),
                std::fs::read(f.worktree.join(path)).unwrap()
            );
        }
        assert_eq!(
            std::fs::metadata(f.worktree.join("cache/run"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        // Internal links point into the new worktree, as with per-file copies.
        assert_eq!(
            std::fs::read_link(f.worktree.join("cache/link")).unwrap(),
            f.worktree.canonicalize().unwrap().join("cache/sub/data")
        );
        std::fs::write(f.worktree.join("cache/sub/data"), "worker").unwrap();
        assert_eq!(
            std::fs::read_to_string(f.repo.join("cache/sub/data")).unwrap(),
            "data"
        );
    }

    #[tokio::test]
    async fn excluded_children_leave_the_rest_of_a_build_directory_cloned_whole() {
        for manifest in [
            "/target/\n!/target/flycheck0/\n!/target/tmp/\n/app/target/\n!/app/target/flycheck0/\n!/app/target/tmp/\n",
            include_str!("../.worktreeinclude"),
        ] {
            let f = Fixture::new().await;
            f.write(".worktreeinclude", manifest);
            let included = [
                "target/CACHEDIR.TAG",
                "target/debug/deps/libdep.rlib",
                "target/debug/.fingerprint/dep/lib-dep",
                "target/release/build/out",
                "app/target/debug/treadle-app",
            ];
            let excluded = [
                "target/flycheck0/stdout",
                "target/tmp/scratch",
                "app/target/flycheck0/stderr",
                "app/target/tmp/scratch",
            ];
            for path in included.iter().chain(excluded.iter()) {
                f.write(path, path);
            }
            let copied = copy_local(&f.repo, &f.worktree).unwrap();
            assert_eq!(copied.files, included.len(), "manifest: {manifest}");
            for path in included {
                assert_eq!(
                    std::fs::read_to_string(f.worktree.join(path)).unwrap(),
                    path
                );
            }
            for path in excluded {
                assert!(!f.worktree.join(path).exists(), "copied {path}");
            }
            #[cfg(target_os = "macos")]
            {
                let mut cloned = copied.cloned;
                cloned.sort();
                assert_eq!(
                    cloned,
                    ["app/target/debug", "target/debug", "target/release"].map(PathBuf::from)
                );
            }
        }
    }

    #[tokio::test]
    async fn directories_no_pattern_can_reach_are_not_walked() {
        let f = Fixture::new().await;
        f.write(".worktreeinclude", "/cache/\n/app/target/\n");
        f.write("cache/index", "index");
        f.write("app/target/debug/treadle-app", "app");
        for n in 0..20 {
            f.write(&format!("app/src/deep/{n}"), "source");
            f.write(&format!("node_modules/package/{n}"), "package");
        }
        let copied = copy_local(&f.repo, &f.worktree).unwrap();
        // .worktreeinclude, cache, cache/index, app, app/target,
        // app/target/debug and app/target/debug/treadle-app.
        assert_eq!(copied.visited, 7);
        assert_eq!(copied.files, 2);
        assert!(f.worktree.join("app/target/debug/treadle-app").is_file());
        assert!(!f.worktree.join("app/src").exists());
    }
}
