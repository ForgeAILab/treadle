use super::*;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::daemon) enum Choice {
    KeepMain,
    UseWorkspace,
}

#[derive(Debug, Deserialize, Serialize)]
pub(in crate::daemon) struct Conflict {
    pub path: String,
    pub reason: String,
}

#[derive(Default, Deserialize)]
pub(in crate::daemon) struct Options {
    #[serde(default)]
    pub copy_back: bool,
    #[serde(default)]
    pub resolutions: BTreeMap<String, Choice>,
}

// Refuse symlink parents and directory replacements even when Use workspace is chosen.
fn destination(repo: &Path, name: &str) -> Result<PathBuf> {
    diff::validate_path(name)?;
    let path = repo.join(name);
    let mut parent = path.parent();
    while let Some(dir) = parent.filter(|dir| *dir != repo) {
        match fs::symlink_metadata(dir) {
            Ok(meta) => ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "main folder parent is not a directory"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        parent = dir.parent();
    }
    if let Ok(meta) = fs::symlink_metadata(&path) {
        ensure!(!meta.is_dir(), "main path is a directory");
    }
    Ok(path)
}

pub(in crate::daemon) fn apply(
    repo: &Path,
    workspace: &Path,
    options: &Options,
) -> Result<Vec<Conflict>> {
    verify(repo, workspace)?;
    let (_, base) = diff::base(repo, workspace)?;
    let current = scan(workspace, None)?;
    let mut conflicts = Vec::new();
    let mut changes = Vec::new();
    for name in diff::changed(&base, &current) {
        if matches!(options.resolutions.get(&name), Some(Choice::KeepMain)) {
            continue;
        }
        let path = match destination(repo, &name) {
            Ok(path) => path,
            Err(error) => {
                conflicts.push(Conflict {
                    path: name,
                    reason: error.to_string(),
                });
                continue;
            }
        };
        let main = match entry(&path) {
            Ok((value, _)) => Some(value),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        if main.as_ref() == current.get(&name) {
            continue;
        }
        if main.as_ref() != base.files.get(&name) {
            match options.resolutions.get(&name) {
                Some(Choice::KeepMain) => continue,
                Some(Choice::UseWorkspace) => {}
                None => {
                    conflicts.push(Conflict {
                        path: name,
                        reason: "Main folder changed since this workspace was created".into(),
                    });
                    continue;
                }
            }
        }
        let contents = current
            .get(&name)
            .map(|value| {
                let (actual, bytes) = entry(&workspace.join(&name))?;
                ensure!(actual == *value, "workspace file changed during copy-back");
                if value.link {
                    let target = workspace.join(&name).canonicalize()?;
                    ensure!(
                        target.starts_with(workspace)
                            && !target.starts_with(workspace.join(".treadle")),
                        "workspace symlink points outside project files"
                    );
                }
                Ok::<_, anyhow::Error>((value.clone(), bytes))
            })
            .transpose()?;
        changes.push((name, main, contents));
    }
    if !conflicts.is_empty() {
        return Ok(conflicts);
    }
    for (name, expected, contents) in changes {
        let path = destination(repo, &name)?;
        let actual = match entry(&path) {
            Ok((value, _)) => Some(value),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        ensure!(
            actual == expected,
            "main file {name} changed during copy-back; retry"
        );
        if let Some((value, bytes)) = contents {
            fs::create_dir_all(path.parent().unwrap())?;
            let temp = path
                .parent()
                .unwrap()
                .join(format!(".treadle-copy-{}", crate::model::now_ms()));
            ensure!(
                fs::symlink_metadata(&temp).is_err(),
                "copy-back temporary path exists"
            );
            write_entry(&temp, &value, &bytes)?;
            if let Err(error) = fs::rename(&temp, &path) {
                let _ = fs::remove_file(temp);
                return Err(error.into());
            }
        } else if path.symlink_metadata().is_ok() {
            fs::remove_file(path)?;
        }
    }
    Ok(Vec::new())
}
