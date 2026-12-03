//! Zero-Git filesystem stamp for collision-radar worktrees.
//!
//! Captures HEAD, the base branch ref, `.git/index`, Git config metadata, and
//! an order-independent hash of non-ignored worktree entries so unchanged
//! workspaces skip spawning `git` on every 2-second poll tick.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

type FileMeta = Option<(SystemTime, u64)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorktreeStamp {
    head_raw: String,
    head_sha: String,
    base_sha: String,
    index: FileMeta,
    configs: [FileMeta; 3],
    worktree_xor: u64,
    worktree_sum: u64,
    worktree_count: u64,
}

impl WorktreeStamp {
    /// Reads the current worktree stamp from `.git` and file metadata without
    /// spawning Git. Returns `None` if Git metadata cannot be read reliably.
    pub(super) fn read(worktree: &Path, base_ref: &str) -> Option<Self> {
        let (git_dir, common) = resolve_git_dirs(worktree)?;
        let head_raw = std::fs::read_to_string(git_dir.join("HEAD"))
            .ok()?
            .trim()
            .to_owned();
        let head_sha = resolve_ref_chain(&git_dir, &common, &head_raw)?;
        let base_ref_name = format!("refs/heads/{base_ref}");
        let base_sha = read_ref(&git_dir, &common, &base_ref_name)?;
        let index = file_meta(&git_dir.join("index"));
        let configs = [
            file_meta(&common.join("config")),
            file_meta(&git_dir.join("config")),
            global_git_config_meta(),
        ];
        let (worktree_xor, worktree_sum, worktree_count) = hash_worktree(worktree)?;
        Some(Self {
            head_raw,
            head_sha,
            base_sha,
            index,
            configs,
            worktree_xor,
            worktree_sum,
            worktree_count,
        })
    }
}

fn resolve_git_dirs(worktree: &Path) -> Option<(PathBuf, PathBuf)> {
    let dot = worktree.join(".git");
    let git_dir = if dot.is_file() {
        let text = std::fs::read_to_string(&dot).ok()?;
        let target = text.trim().strip_prefix("gitdir: ")?;
        worktree.join(target)
    } else if dot.is_dir() {
        dot
    } else {
        return None;
    };
    let common = std::fs::read_to_string(git_dir.join("commondir"))
        .map_or_else(|_| git_dir.clone(), |rel| git_dir.join(rel.trim()));
    Some((git_dir, common))
}

fn resolve_ref_chain(git_dir: &Path, common: &Path, initial: &str) -> Option<String> {
    let mut current = initial.to_owned();
    for _ in 0..5 {
        let Some(name) = current.strip_prefix("ref: ") else {
            return (!current.is_empty()).then_some(current);
        };
        current = read_ref(git_dir, common, name)?;
    }
    None
}

fn read_ref(git_dir: &Path, common: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(git_dir.join(name))
        .or_else(|_| std::fs::read_to_string(common.join(name)))
        .ok()
        .or_else(|| packed_ref(common, name))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn packed_ref(common: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(common.join("packed-refs"))
        .ok()?
        .lines()
        .find_map(|line| {
            let (sha, reference) = line.split_once(' ')?;
            (reference == name).then(|| sha.to_owned())
        })
}

fn file_meta(path: &Path) -> FileMeta {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn global_git_config_meta() -> FileMeta {
    if let Some(config) = std::env::var_os("GIT_CONFIG_GLOBAL") {
        return file_meta(Path::new(&config));
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    file_meta(&home.join(".gitconfig"))
        .or_else(|| file_meta(&home.join(".config/git/config")))
}

fn hash_worktree(worktree: &Path) -> Option<(u64, u64, u64)> {
    let mut xor_acc = 0u64;
    let mut sum_acc = 0u64;
    let mut count = 0u64;
    let mut walker = ignore::WalkBuilder::new(worktree);
    walker
        .hidden(false)
        .parents(false)
        .ignore(false)
        .filter_entry(|entry| entry.file_name() != ".git" && entry.file_name() != ".treadle");
    for entry in walker.build() {
        let entry = entry.ok()?;
        let rel = entry.path().strip_prefix(worktree).unwrap_or(entry.path());
        let meta = std::fs::symlink_metadata(entry.path()).ok()?;
        let mut hasher = DefaultHasher::new();
        rel.hash(&mut hasher);
        meta.file_type().is_dir().hash(&mut hasher);
        meta.file_type().is_symlink().hash(&mut hasher);
        meta.len().hash(&mut hasher);
        meta.modified().ok()?.hash(&mut hasher);
        let h = hasher.finish();
        xor_acc ^= h;
        sum_acc = sum_acc.wrapping_add(h);
        count += 1;
    }
    Some((xor_acc, sum_acc, count))
}
