//! Folder workspace copies and their content-addressed base snapshots.
mod copy_back;
mod diff;
mod files;
pub(super) use files::retained_file;
mod settle;
#[cfg(test)]
mod tests;
use copy_back::Options;
pub(super) use diff::{facts, read};
pub(super) use settle::{endpoint, settle_default};

use super::{ApiError, Shared, conflict};
use anyhow::{Context, Result, ensure};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    hash: String,
    mode: u32,
    link: bool,
}

#[derive(Serialize, Deserialize)]
struct Base {
    repo: PathBuf,
    files: BTreeMap<String, Entry>,
}

fn metadata(repo: &Path, workspace: &Path) -> Result<PathBuf> {
    let name = workspace.file_name().context("workspace has no name")?;
    ensure!(
        workspace == repo.join(".treadle/worktrees").join(name),
        "folder workspace must be under .treadle/worktrees"
    );
    for path in [
        repo.join(".treadle"),
        repo.join(".treadle/worktrees"),
        workspace.to_owned(),
        repo.join(".treadle/folder-workspaces"),
    ] {
        if let Ok(meta) = fs::symlink_metadata(&path) {
            ensure!(
                !meta.file_type().is_symlink(),
                "{} is a symlink",
                path.display()
            );
        }
    }
    Ok(repo.join(".treadle/folder-workspaces").join(name))
}

fn exclusions(repo: &Path) -> Result<Gitignore> {
    let mut builder = GitignoreBuilder::new(repo);
    // Folder copies honor the project's gitignore-style worktree exclusions.
    for name in [".gitignore", ".worktreeignore"] {
        let path = repo.join(name);
        if path.exists() {
            ensure!(
                !fs::symlink_metadata(&path)?.file_type().is_symlink(),
                "{name} must not be a symlink"
            );
            if let Some(error) = builder.add(path) {
                return Err(error.into());
            }
        }
    }
    builder.build().map_err(Into::into)
}

fn entry(path: &Path) -> Result<(Entry, Vec<u8>)> {
    let meta = fs::symlink_metadata(path)?;
    let link = meta.file_type().is_symlink();
    ensure!(
        meta.is_file() || link,
        "{} is not a regular file or symlink",
        path.display()
    );
    let bytes = if link {
        fs::read_link(path)?.as_os_str().as_encoded_bytes().to_vec()
    } else {
        fs::read(path)?
    };
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o777
    };
    #[cfg(not(unix))]
    let mode = u32::from(meta.permissions().readonly());
    Ok((
        Entry {
            hash: format!("{:x}", Sha256::digest(&bytes)),
            mode,
            link,
        },
        bytes,
    ))
}

fn scan(root: &Path, excluded: Option<&Gitignore>) -> Result<BTreeMap<String, Entry>> {
    fn visit(
        root: &Path,
        dir: &Path,
        excluded: Option<&Gitignore>,
        files: &mut BTreeMap<String, Entry>,
    ) -> Result<()> {
        for child in fs::read_dir(dir)? {
            let child = child?;
            let path = child.path();
            let relative = path.strip_prefix(root)?;
            let kind = child.file_type()?;
            if child.file_name() == ".treadle"
                || child.file_name() == ".git"
                || excluded.is_some_and(|matcher| {
                    matcher
                        .matched_path_or_any_parents(&path, kind.is_dir())
                        .is_ignore()
                })
            {
                continue;
            }
            if kind.is_dir() {
                visit(root, &path, excluded, files)?;
            } else {
                let name = relative
                    .to_str()
                    .context("folder workspace paths must be UTF-8")?;
                files.insert(name.to_owned(), entry(&path)?.0);
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(root, root, excluded, &mut files)?;
    Ok(files)
}

fn write_entry(path: &Path, value: &Entry, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().context("file has no parent")?)?;
    if value.link {
        let target = Path::new(std::str::from_utf8(bytes)?);
        ensure!(
            !target.is_absolute(),
            "absolute symlinks cannot be copied into folder workspaces"
        );
        let mut depth = path.parent().unwrap().components().count();
        for component in target.components() {
            match component {
                Component::ParentDir => {
                    ensure!(depth > 0, "symlink escapes folder");
                    depth -= 1;
                }
                Component::Normal(_) => depth += 1,
                _ => {}
            }
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path)?;
        #[cfg(not(unix))]
        anyhow::bail!("symlinks are unsupported on this platform");
    } else {
        fs::write(path, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(value.mode))?;
        }
    }
    Ok(())
}

pub(super) async fn create(app: &Shared, workspace: &Path) -> Result<(), ApiError> {
    let repo = app.repo.clone();
    let workspace = workspace.to_owned();
    tokio::task::spawn_blocking(move || create_copy(&repo, &workspace))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|error| conflict(format!("Cannot create folder workspace: {error:#}")))
}

fn create_copy(repo: &Path, workspace: &Path) -> Result<()> {
    let storage = metadata(repo, workspace)?;
    ensure!(
        fs::symlink_metadata(workspace).is_err(),
        "workspace already exists"
    );
    ensure!(!storage.exists(), "base snapshot already exists");
    let files = scan(repo, Some(&exclusions(repo)?))?;
    fs::create_dir_all(workspace.parent().unwrap())?;
    fs::create_dir(workspace)?;
    let result = (|| -> Result<()> {
        fs::create_dir_all(storage.join("blobs"))?;
        let matcher = exclusions(repo)?;
        let mut walk = ignore::WalkBuilder::new(repo);
        walk.hidden(false)
            .ignore(false)
            .git_ignore(false)
            .git_exclude(false)
            .git_global(false)
            .parents(false)
            .follow_links(false)
            .filter_entry(move |entry| {
                entry.depth() == 0
                    || (entry.file_name() != ".treadle"
                        && entry.file_name() != ".git"
                        && !matcher
                            .matched_path_or_any_parents(
                                entry.path(),
                                entry.file_type().is_some_and(|kind| kind.is_dir()),
                            )
                            .is_ignore())
            });
        for entry in walk.build() {
            let entry = entry?;
            if entry.depth() > 0 && entry.file_type().is_some_and(|kind| kind.is_dir()) {
                fs::create_dir_all(workspace.join(entry.path().strip_prefix(repo)?))?;
            }
        }
        for (name, expected) in &files {
            let (value, bytes) = entry(&repo.join(name))?;
            ensure!(&value == expected, "{} changed while copying; retry", name);
            if value.link {
                let target = fs::canonicalize(repo.join(name))?;
                ensure!(
                    target.starts_with(repo) && !target.starts_with(repo.join(".treadle")),
                    "symlink {} points outside project files",
                    name
                );
            }
            write_entry(&workspace.join(name), &value, &bytes)?;
            fs::write(storage.join("blobs").join(&value.hash), bytes)?;
        }
        fs::write(
            storage.join("base.json"),
            serde_json::to_vec(&Base {
                repo: repo.to_owned(),
                files,
            })?,
        )?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(workspace);
        let _ = fs::remove_dir_all(storage);
    }
    result
}

pub(super) fn verify(repo: &Path, workspace: &Path) -> Result<()> {
    let base: Base =
        serde_json::from_slice(&fs::read(metadata(repo, workspace)?.join("base.json"))?)?;
    ensure!(
        base.repo == repo,
        "folder workspace belongs to another project"
    );
    ensure!(workspace.is_dir(), "folder workspace is missing");
    Ok(())
}

#[cfg(test)]
mod creation_tests {
    use super::*;
    use crate::daemon::test_support::TestDir;

    #[tokio::test]
    async fn folder_workspace_launches_shell_and_agent_in_copy() {
        use crate::daemon::{dispatch, lifecycle, test_support, workspaces};
        use axum::{
            Json,
            extract::{Path as UrlPath, State},
        };
        let app = test_support::app();
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        fs::write(app.repo.join("idea"), "main").unwrap();
        let workspace = workspaces::create_workspace(
            State(app.clone()),
            Json(
                serde_json::from_value(serde_json::json!({"name":"Draft", "branch":"draft"}))
                    .unwrap(),
            ),
        )
        .await
        .unwrap()
        .0;
        let path = workspace.worktree.unwrap();
        assert_eq!(path, app.dot.join("worktrees/draft"));
        assert!(workspace.branch.is_none());
        assert_eq!(fs::read_to_string(path.join("idea")).unwrap(), "main");
        verify(&app.repo, &path).unwrap();
        let _ = lifecycle::kill(State(app.clone()), UrlPath(workspace.id.clone()))
            .await
            .unwrap();
        let mut config = app.reload_config();
        config.agents.insert("codex".into(), serde_json::from_value(serde_json::json!({"command":"/bin/sh", "args":["-c", "pwd > agent-cwd; printf workspace > idea"], "brief":null, "kickoff":"none", "session":{"strategy":"none"}, "approval":{"ask":[],"auto":[]}})).unwrap());
        config.write_atomic(&app.config_file).unwrap();
        let _ = dispatch::dispatch(
            State(app.clone()),
            UrlPath(workspace.id.clone()),
            Json(serde_json::from_value(serde_json::json!({"agent":"codex"})).unwrap()),
        )
        .await
        .unwrap();
        crate::test_wait::timeout(async {
            while fs::read_to_string(path.join("agent-cwd"))
                .unwrap_or_default()
                .trim()
                != path.to_str().unwrap()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(path.join("agent-cwd")).unwrap().trim(),
            path.to_str().unwrap()
        );
        assert_eq!(fs::read_to_string(app.repo.join("idea")).unwrap(), "main");
        let _ = lifecycle::kill(State(app.clone()), UrlPath(workspace.id))
            .await
            .unwrap();
    }

    #[test]
    fn folder_copy_has_hash_snapshot_and_excludes_state_and_patterns() {
        let dir = TestDir::new();
        fs::write(dir.0.join("idea.txt"), "draft\n").unwrap();
        fs::create_dir(dir.0.join("empty")).unwrap();
        fs::write(dir.0.join(".worktreeignore"), "cache/\n*.secret\n").unwrap();
        fs::create_dir(dir.0.join("cache")).unwrap();
        fs::write(dir.0.join("cache/large"), "excluded").unwrap();
        fs::write(dir.0.join("private.secret"), "excluded").unwrap();
        fs::create_dir(dir.0.join(".treadle")).unwrap();
        fs::write(dir.0.join(".treadle/state.json"), "state").unwrap();
        let workspace = dir.0.join(".treadle/worktrees/draft");
        create_copy(&dir.0, &workspace).unwrap();
        verify(&dir.0, &workspace).unwrap();
        assert_eq!(
            fs::read_to_string(workspace.join("idea.txt")).unwrap(),
            "draft\n"
        );
        assert!(workspace.join("empty").is_dir());
        assert!(!workspace.join("cache").exists());
        assert!(!workspace.join("private.secret").exists());
        assert!(!workspace.join(".treadle").exists());
        let base: Base = serde_json::from_slice(
            &fs::read(metadata(&dir.0, &workspace).unwrap().join("base.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            base.files["idea.txt"].hash,
            entry(&workspace.join("idea.txt")).unwrap().0.hash
        );
        fs::write(workspace.join("idea.txt"), "changed").unwrap();
        assert_eq!(
            fs::read_to_string(dir.0.join("idea.txt")).unwrap(),
            "draft\n"
        );
        assert!(create_copy(&dir.0, &workspace).is_err());
    }
}
