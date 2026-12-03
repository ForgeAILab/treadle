use anyhow::{Context, Result, ensure};
use std::path::{Component, Path, PathBuf};

/// Only files directly in the inbox are candidates; archive and asset folders are excluded.
pub fn inbox(repo: &Path) -> Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(repo.join(".treadle/tasks")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).context("read task spec inbox"),
    };
    let mut paths: Vec<_> = entries
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()))
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
        .map(|entry| Path::new(".treadle/tasks").join(entry.file_name()))
        .collect();
    paths.sort();
    Ok(paths)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SpecMove {
    pub from: PathBuf,
    pub to: PathBuf,
}

impl SpecMove {
    pub fn reversed(&self) -> Self {
        Self {
            from: self.to.clone(),
            to: self.from.clone(),
        }
    }

    pub fn summary(&self) -> String {
        format!("moved {} → {}", self.from.display(), self.to.display())
    }
}

pub fn archive_plan(
    repo: &Path,
    spec: &Path,
    superseded: bool,
    reserved: &[SpecMove],
) -> Result<Vec<SpecMove>> {
    let spec = validate(repo, spec)?;
    let stem = spec.file_stem().context("spec needs a filename")?;
    let tasks = Path::new(".treadle/tasks");
    let assets = (spec.parent() == Some(tasks)).then(|| spec.with_extension(""));
    ensure!(
        assets.is_none() || (stem != "settled" && stem != "superseded"),
        "reserved archive name"
    );
    let assets = if let Some(path) = assets {
        if repo.join(&path).symlink_metadata().is_ok() {
            checked_path(repo, &path)?;
            ensure!(repo.join(&path).is_dir(), "spec assets must be a directory");
            Some(path)
        } else {
            None
        }
    } else {
        None
    };
    let archive = tasks.join(if superseded { "superseded" } else { "settled" });
    for suffix in 1.. {
        let mut name = stem.to_os_string();
        if suffix > 1 {
            name.push(format!("-{suffix}"));
        }
        let folder = archive.join(&name);
        let file = archive.join({
            let mut name = name;
            name.push(".md");
            name
        });
        if [&file, &folder].iter().any(|path| {
            repo.join(path).symlink_metadata().is_ok() || reserved.iter().any(|m| &m.to == *path)
        }) {
            continue;
        }
        let mut moves = vec![SpecMove {
            from: spec,
            to: file,
        }];
        if let Some(from) = assets {
            moves.push(SpecMove { from, to: folder });
        }
        return Ok(moves);
    }
    unreachable!()
}

fn checked_path(repo: &Path, relative: &Path) -> Result<PathBuf> {
    ensure!(
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
        "spec move paths must be repo-relative without traversal"
    );
    let absolute = repo.canonicalize()?.join(relative);
    let mut existing = absolute.as_path();
    while existing.symlink_metadata().is_err() {
        existing = existing.parent().context("missing spec path parent")?;
    }
    ensure!(
        existing.canonicalize()? == existing,
        "spec move paths cannot contain symlinks"
    );
    Ok(absolute)
}

pub fn apply_moves(repo: &Path, moves: &[SpecMove]) -> Result<()> {
    for entry in moves {
        let from = checked_path(repo, &entry.from)?;
        let to = checked_path(repo, &entry.to)?;
        ensure!(
            from.try_exists()?,
            "missing archived spec or assets: {}",
            entry.from.display()
        );
        ensure!(
            to.symlink_metadata().is_err(),
            "refusing to overwrite {}",
            entry.to.display()
        );
    }
    for (index, entry) in moves.iter().enumerate() {
        let result = (|| -> Result<()> {
            let from = checked_path(repo, &entry.from)?;
            let to = checked_path(repo, &entry.to)?;
            std::fs::create_dir_all(to.parent().context("spec destination needs a parent")?)?;
            checked_path(repo, &entry.to)?;
            rename_exclusive(&from, &to).with_context(|| entry.summary())
        })();
        if let Err(error) = result {
            let rollback: Vec<_> = moves[..index]
                .iter()
                .rev()
                .map(SpecMove::reversed)
                .collect();
            apply_moves(repo, &rollback).context(format!("rollback after {error:#}"))?;
            return Err(error);
        }
    }
    Ok(())
}

pub fn archive_unassigned(repo: &Path, name: &str, superseded: bool) -> Result<Vec<SpecMove>> {
    let name = name.strip_suffix(".md").unwrap_or(name);
    ensure!(
        Path::new(name).components().count() == 1
            && matches!(
                Path::new(name).components().next(),
                Some(Component::Normal(_))
            ),
        "spec name must be a filename without directories"
    );
    let spec = Path::new(".treadle/tasks").join(format!("{name}.md"));
    let state = repo.join(".treadle/state.json");
    match std::fs::read(&state) {
        Ok(bytes) => {
            let store: crate::model::Store =
                serde_json::from_slice(&bytes).context("reading task ownership")?;
            if let Some(task) = store
                .tasks
                .iter()
                .find(|task| task.spec_file.as_ref() == Some(&spec) && task.dispatched_at.is_some())
            {
                anyhow::bail!(
                    "spec belongs to {}; use treadle settle {}",
                    task.id,
                    task.id
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let moves = archive_plan(repo, &spec, superseded, &[])?;
    apply_moves(repo, &moves)?;
    Ok(moves)
}

/// Offline validation includes inbox files that never made it into the board.
pub fn validate_inbox(repo: &Path, parents: &[crate::specs::Spec]) -> Result<Vec<String>> {
    let store = match std::fs::read(repo.join(".treadle/state.json")) {
        Ok(bytes) => serde_json::from_slice::<crate::model::Store>(&bytes)
            .context("reading task ownership")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(error.into()),
    };
    let config = crate::config::Config::load(&repo.join(".treadle/config.json"))?;
    let worktrees = crate::worktrees::root(
        repo,
        config.worktree_dir.as_deref(),
        dirs::home_dir().as_deref(),
    )
    .map_err(anyhow::Error::msg)?;
    let mut errors = Vec::new();
    for path in inbox(repo)? {
        let result = (|| -> Result<()> {
            validate(repo, &path)?;
            let task = crate::specs::parse_task(&crate::specs::read_text(repo, &path)?, parents)?;
            validate_inputs(repo, &path, &task, parents)?;
            if store
                .tasks
                .iter()
                .any(|task| task.spec_file.as_ref() == Some(&path))
            {
                return Ok(());
            }
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .context("spec needs a UTF-8 filename")?;
            crate::task_name::validate(name).map_err(anyhow::Error::msg)?;
            let branch = format!("treadle/{name}");
            let owner = store.tasks.iter().find(|task| {
                task.branch
                    .as_deref()
                    .unwrap_or(&format!("treadle/{}", task.id))
                    == branch
            });
            ensure!(
                owner.is_none()
                    && ![&worktrees, &repo.join(".treadle/worktrees")]
                        .iter()
                        .any(|root| root.join(name).symlink_metadata().is_ok())
                    && !(repo.join(".git").exists()
                        && crate::git::local_branch_exists(repo, &branch)),
                "name `{name}` is taken{}; choose another",
                owner
                    .map(|task| format!(" (by {})", task.id))
                    .unwrap_or_default()
            );
            Ok(())
        })();
        if let Err(error) = result {
            errors.push(format!("{}: {error:#}", path.display()));
        }
    }
    Ok(errors)
}

/// Read archived spec declarations only while resolving an explicitly named input.
pub(crate) fn input_spec(
    repo: &Path,
    id: &str,
    parents: &[crate::specs::Spec],
) -> Result<Option<PathBuf>> {
    let active = inbox(repo)?.into_iter().chain(
        parents
            .iter()
            .filter(|spec| spec.kind == "task-spec")
            .map(|spec| PathBuf::from(&spec.path)),
    );
    for path in active {
        if crate::specs::read_text(repo, &path)
            .ok()
            .and_then(|text| crate::specs::task_links(&text))
            .is_some_and(|(candidate, _)| candidate == id)
        {
            return Ok(Some(path));
        }
    }
    for directory in ["settled", "superseded"] {
        let root = Path::new(".treadle/tasks").join(directory);
        let entries = match std::fs::read_dir(repo.join(&root)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let path = root.join(entry?.file_name());
            if path.extension().is_some_and(|ext| ext == "md")
                && crate::specs::read_text(repo, &path)
                    .ok()
                    .and_then(|text| crate::specs::task_links(&text))
                    .is_some_and(|(candidate, _)| candidate == id)
            {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

pub(crate) fn validate_inputs(
    repo: &Path,
    path: &Path,
    task: &crate::specs::TaskSpec,
    parents: &[crate::specs::Spec],
) -> Result<()> {
    fn visit(
        repo: &Path,
        path: &Path,
        id: &str,
        after: &[String],
        parents: &[crate::specs::Spec],
        visiting: &mut Vec<String>,
        done: &mut std::collections::BTreeSet<String>,
    ) -> Result<()> {
        ensure!(
            !visiting.iter().any(|seen| seen == id),
            "{}: spec {id}: after cycle ({})",
            path.display(),
            visiting.join(" -> ")
        );
        if !done.insert(id.to_owned()) {
            return Ok(());
        }
        visiting.push(id.to_owned());
        for input in after {
            ensure!(
                input != id,
                "{}: spec {id}: after names itself",
                path.display()
            );
            let input_path = input_spec(repo, input, parents)?.with_context(|| {
                format!("{}: spec {id}: unknown after id {input}", path.display())
            })?;
            let text = crate::specs::read_text(repo, &input_path)?;
            let (_, inputs) =
                crate::specs::task_links(&text).context("invalid input frontmatter")?;
            visit(repo, &input_path, input, &inputs, parents, visiting, done)?;
        }
        visiting.pop();
        Ok(())
    }
    visit(
        repo,
        path,
        &task.id,
        &task.after,
        parents,
        &mut Vec::new(),
        &mut Default::default(),
    )
    .with_context(|| format!("{}: spec {}", path.display(), task.id))
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn input_validation_names_files_and_ids_and_accepts_settled_specs() {
        let repo = std::env::temp_dir().join(format!(
            "treadle-input-validation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(repo.join(".treadle/tasks/settled")).unwrap();
        std::fs::write(
            repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        let text = |id: &str, after: &str| {
            format!(
                "---\nid: {id}\ntype: task-spec\ntitle: {id}\nparent: core\nstatus: draft\nafter: [{after}]\n---\n"
            )
        };
        let path = Path::new(".treadle/tasks/a.md");
        std::fs::write(repo.join(path), text("a", "missing")).unwrap();
        let error = format!("{:#}", crate::specs::read_task(&repo, path).unwrap_err());
        assert!(error.contains("a.md") && error.contains("spec a") && error.contains("missing"));
        std::fs::write(repo.join(path), text("a", "a")).unwrap();
        let error = format!("{:#}", crate::specs::read_task(&repo, path).unwrap_err());
        assert!(error.contains("a.md") && error.contains("spec a") && error.contains("itself"));
        std::fs::write(repo.join(path), text("a", "b")).unwrap();
        std::fs::write(repo.join(".treadle/tasks/b.md"), text("b", "a")).unwrap();
        let error = format!("{:#}", crate::specs::read_task(&repo, path).unwrap_err());
        assert!(error.contains("a.md") && error.contains("spec a") && error.contains("cycle"));
        std::fs::write(repo.join(".treadle/tasks/b.md"), text("b", "")).unwrap();
        std::fs::rename(
            repo.join(".treadle/tasks/b.md"),
            repo.join(".treadle/tasks/settled/b.md"),
        )
        .unwrap();
        assert_eq!(crate::specs::read_task(&repo, path).unwrap().after, ["b"]);
        assert!(resolve(&repo, Some(Path::new(".treadle/tasks/settled/b.md")), None).is_err());
        std::fs::remove_dir_all(repo).unwrap();
    }
}

fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
        #[cfg(target_os = "macos")]
        let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        if to.symlink_metadata().is_ok() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        std::fs::rename(from, to)
    }
}

pub fn resolve(
    repo: &Path,
    explicit: Option<&Path>,
    name: Option<&str>,
) -> Result<Option<PathBuf>> {
    if let Some(path) = explicit {
        return validate(repo, path).map(Some);
    }
    let Some(name) = name else { return Ok(None) };
    let path = PathBuf::from(".treadle/tasks").join(format!("{name}.md"));
    if !repo.join(&path).try_exists()? {
        return Ok(None);
    }
    validate(repo, &path).map(Some)
}

fn validate(repo: &Path, path: &Path) -> Result<PathBuf> {
    let root = repo.canonicalize()?;
    let relative = if path.is_absolute() {
        path.strip_prefix(repo)
            .or_else(|_| path.strip_prefix(&root))
            .context("spec must be inside the repository")?
    } else {
        path
    };
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "spec must be inside the repository without parent traversal"
    );
    let relative: PathBuf = relative
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    ensure!(
        relative.extension().is_some_and(|ext| ext == "md"),
        "spec must be a Markdown file"
    );
    ensure!(
        !relative.starts_with(".git")
            && !relative.starts_with(".treadle/tasks/settled")
            && !relative.starts_with(".treadle/tasks/superseded"),
        "spec must be an active task spec"
    );
    let absolute = root.join(&relative);
    ensure!(
        absolute
            .canonicalize()
            .with_context(|| format!("spec {}", path.display()))?
            == absolute,
        "spec paths cannot contain symlinks"
    );
    ensure!(absolute.is_file(), "spec must be a regular file");
    Ok(relative)
}
