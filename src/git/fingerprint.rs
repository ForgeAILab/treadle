use super::{EXCLUDE_STATE, git_output, head_sha};
use anyhow::{Result, ensure};
use std::collections::{BTreeSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(crate) struct DiffFingerprint {
    pub value: u64,
    stamp: u64,
    tracked: Vec<PathBuf>,
}

impl DiffFingerprint {
    pub async fn read(worktree: &Path, previous: Option<&Self>) -> Result<Self> {
        if let Some(previous) = previous
            && snapshot(worktree, &previous.tracked).await? == previous.stamp
        {
            return Ok(previous.clone());
        }
        let tracked = git_output(
            worktree,
            &["ls-files", "--cached", "-z", "--", ".", EXCLUDE_STATE],
        )
        .await?;
        ensure!(tracked.status.success(), "couldn't list tracked files");
        let tracked: Vec<_> = tracked
            .stdout
            .split(|&b| b == 0)
            .filter(|p| !p.is_empty())
            .map(path_bytes)
            .collect();
        // Save metadata before reading Git and generating the patch, so edits
        // during either operation invalidate the next request.
        let stamp = snapshot(worktree, &tracked).await?;
        let mut hash = DefaultHasher::new();
        head_sha(worktree).await?.hash(&mut hash);
        let status = git_output(
            worktree,
            &[
                "status",
                "--porcelain=v2",
                "--untracked-files=all",
                "-z",
                "--",
                ".",
                EXCLUDE_STATE,
            ],
        )
        .await?;
        ensure!(status.status.success(), "couldn't read worktree status");
        status.stdout.hash(&mut hash);
        let mut records = status.stdout.split(|&b| b == 0);
        while let Some(record) = records.next() {
            let fields = match record.first() {
                Some(b'1') => 9,
                Some(b'2') => 10,
                Some(b'u') => 11,
                Some(b'?') => 2,
                _ => continue,
            };
            if let Some(path) = record.splitn(fields, |&b| b == b' ').nth(fields - 1) {
                hash_metadata(&worktree.join(path_bytes(path)), &mut hash)?;
            }
            if record.first() == Some(&b'2') {
                records.next();
            }
        }
        Ok(Self {
            value: hash.finish(),
            stamp,
            tracked,
        })
    }
}

#[cfg(unix)]
fn path_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(bytes.to_vec()).into()
}

#[cfg(not(unix))]
fn path_bytes(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

fn hash_metadata(path: &Path, hash: &mut DefaultHasher) -> Result<()> {
    path.hash(hash);
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            metadata.len().hash(hash);
            metadata.modified().ok().hash(hash);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                (
                    metadata.ctime(),
                    metadata.ctime_nsec(),
                    metadata.mode(),
                    metadata.ino(),
                )
                    .hash(hash);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0u8.hash(hash),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

async fn snapshot(worktree: &Path, tracked: &[PathBuf]) -> Result<u64> {
    let worktree = worktree.to_path_buf();
    let tracked = tracked.to_vec();
    tokio::task::spawn_blocking(move || snapshot_blocking(&worktree, &tracked)).await?
}

fn snapshot_blocking(worktree: &Path, tracked: &[PathBuf]) -> Result<u64> {
    let mut paths: BTreeSet<_> = tracked.iter().map(|path| worktree.join(path)).collect();
    let mut walker = ignore::WalkBuilder::new(worktree);
    walker
        .hidden(false)
        .parents(false)
        .ignore(false)
        .filter_entry(|entry| entry.file_name() != ".git" && entry.file_name() != ".treadle");
    for entry in walker.build() {
        paths.insert(entry?.into_path());
    }
    let mut hash = DefaultHasher::new();
    for path in paths {
        hash_metadata(&path, &mut hash)?;
    }
    let dot = worktree.join(".git");
    let git_dir = if dot.is_file() {
        let link = std::fs::read_to_string(&dot)?;
        worktree.join(
            link.trim()
                .strip_prefix("gitdir: ")
                .ok_or_else(|| anyhow::anyhow!("invalid .git file"))?,
        )
    } else {
        dot
    };
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(path) => git_dir.join(path.trim()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(error) => return Err(error.into()),
    };
    for dir in [&git_dir, &common] {
        for name in [
            "HEAD",
            "index",
            "packed-refs",
            "config",
            "config.worktree",
            "info/exclude",
            "info/attributes",
        ] {
            hash_metadata(&dir.join(name), &mut hash)?;
        }
    }
    let mut head = std::fs::read_to_string(git_dir.join("HEAD"))?;
    for _ in 0..5 {
        let Some(reference) = head.trim().strip_prefix("ref: ") else {
            break;
        };
        let path = common.join(reference);
        hash_metadata(&path, &mut hash)?;
        head = std::fs::read_to_string(path).unwrap_or_default();
    }
    Ok(hash.finish())
}
