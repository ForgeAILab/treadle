use super::{
    store::{Blob, Entry},
    *,
};
use anyhow::{Context, bail};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, PathBuf},
};

fn relative(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    ensure!(
        !name.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_))),
        "invalid archive path"
    );
    Ok(path)
}

fn regular_tree(dot: &Path, path: &Path, kind: &str, blobs: &mut Vec<Blob>) -> Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        !meta.is_symlink(),
        "archive refuses symlink {}",
        path.display()
    );
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            regular_tree(dot, &entry?.path(), kind, blobs)?;
        }
    } else {
        ensure!(
            meta.is_file(),
            "archive requires a regular file: {}",
            path.display()
        );
        blobs.push(Blob {
            kind: kind.into(),
            name: path
                .strip_prefix(dot)?
                .to_str()
                .context("non-UTF8 archive path")?
                .into(),
            data: fs::read(path)?,
        });
    }
    Ok(())
}

pub(super) fn collect(app: &App, task: &TaskRecord) -> Result<Vec<Blob>> {
    ensure!(
        !task.id.is_empty()
            && task
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        "invalid archive task id"
    );
    let mut blobs = Vec::new();
    for (directory, kind) in [
        ("reviews", "review"),
        ("evidence", "review"),
        ("merges", "merge_log"),
    ] {
        let dir = app.dot.join(directory);
        if !dir.try_exists()? {
            continue;
        }
        ensure!(
            !fs::symlink_metadata(&dir)?.is_symlink(),
            "archive refuses symlink directory"
        );
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let name = item.file_name().to_string_lossy().into_owned();
            if name == task.id
                || (directory == "merges" && name.starts_with(&format!("{}-", task.id)))
                || (directory == "reviews"
                    && name == format!("module-allowances-{}.jsonl", task.id))
            {
                regular_tree(&app.dot, &item.path(), kind, &mut blobs)?;
            }
        }
    }
    if let Some(check) = &task.check {
        let path = Path::new(&check.log);
        if let Ok(name) = path.strip_prefix(&app.dot) {
            relative(name.to_str().context("non-UTF8 check log")?)?;
            if !blobs.iter().any(|blob| app.dot.join(&blob.name) == path) {
                regular_tree(&app.dot, path, "check_log", &mut blobs)?;
            }
        }
    }
    let snapshot = app
        .snapshots
        .lock()
        .unwrap()
        .get(&task.id)
        .cloned()
        .or_else(|| app.term(&task.id).map(|term| term.snapshot()))
        .or_else(|| {
            task.worktree.as_ref().and_then(|worktree| {
                let file = worktree.join(".treadle").join(crate::model::snapshot_name(
                    &task.id,
                    task.workspace.is_some(),
                ));
                fs::read(file)
                    .ok()
                    .and_then(|bytes| crate::snapshot::Snapshot::decode(&bytes).ok())
            })
        });
    if let Some(snapshot) = snapshot {
        blobs.push(Blob {
            kind: "screen".into(),
            name: "@snapshot".into(),
            data: snapshot.encode(),
        });
    }
    blobs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(blobs)
}

/// Renames are reversible until the smaller live state has been durably saved.
pub(super) struct Moved {
    root: PathBuf,
    paths: Vec<(PathBuf, PathBuf)>,
    committed: bool,
}

impl Moved {
    pub(super) fn stage(dot: &Path, entries: &[Entry]) -> Result<Self> {
        let root = dot.join(format!(".archive-{}", crate::sessions::uuid()?));
        fs::create_dir(&root)?;
        let mut moved = Self {
            root,
            paths: Vec::new(),
            committed: false,
        };
        let mut names = BTreeSet::new();
        for entry in entries {
            for blob in &entry.blobs {
                if !blob.name.starts_with('@') {
                    names.insert(blob.name.clone());
                }
            }
        }
        for name in names {
            let original = dot.join(relative(&name)?);
            let expected = entries
                .iter()
                .flat_map(|entry| &entry.blobs)
                .find(|blob| blob.name == name)
                .unwrap();
            ensure!(
                fs::read(&original)? == expected.data,
                "archive source changed during verification: {}",
                original.display()
            );
            let staged = moved.root.join(&name);
            fs::create_dir_all(staged.parent().unwrap())?;
            fs::rename(&original, &staged)
                .with_context(|| format!("move {} into archive", original.display()))?;
            moved.paths.push((original, staged));
        }
        Ok(moved)
    }

    pub(super) fn finish(mut self) {
        self.committed = true;
        // Empty source directories have no retained content.
        for (path, _) in &self.paths {
            if let Some(parent) = path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
}

impl Drop for Moved {
    fn drop(&mut self) {
        if !self.committed {
            for (original, staged) in self.paths.iter().rev() {
                if let Err(error) = fs::rename(staged, original) {
                    eprintln!(
                        "treadle: could not roll back {}: {error}",
                        original.display()
                    );
                }
            }
        }
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!("treadle: archive temporary files: {error}");
        }
    }
}

pub(super) struct Restored {
    paths: Vec<PathBuf>,
    committed: bool,
}

impl Restored {
    pub(super) fn write(dot: &Path, entries: &[Entry]) -> Result<Self> {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut restored = Self {
            paths: Vec::new(),
            committed: false,
        };
        for entry in entries {
            for blob in &entry.blobs {
                if blob.name.starts_with('@') {
                    continue;
                }
                let path = dot.join(relative(&blob.name)?);
                let mut parent = dot.to_path_buf();
                for component in relative(&blob.name)?.parent().unwrap().components() {
                    parent.push(component);
                    if parent.try_exists()? {
                        ensure!(
                            fs::symlink_metadata(&parent)?.is_dir(),
                            "restore refuses non-directory parent"
                        );
                    }
                }
                fs::create_dir_all(path.parent().unwrap())?;
                if path.try_exists()? {
                    ensure!(
                        !fs::symlink_metadata(&path)?.is_symlink(),
                        "restore refuses symlink"
                    );
                    if fs::read(&path)? == blob.data {
                        continue;
                    }
                    bail!("archive restore would overwrite {}", path.display());
                }
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)?;
                restored.paths.push(path.clone());
                file.write_all(&blob.data)?;
                file.sync_all()?;
                ensure!(
                    fs::read(&path)? == blob.data,
                    "archive restore verification failed"
                );
            }
        }
        Ok(restored)
    }
    pub(super) fn finish(mut self) {
        self.committed = true;
    }
}

impl Drop for Restored {
    fn drop(&mut self) {
        if !self.committed {
            for path in self.paths.iter().rev() {
                let _ = fs::remove_file(path);
            }
        }
    }
}
