use super::*;
use crate::model::{DiffFile, DiffView, ReportGit, TaskRecord};

pub(in crate::daemon) fn base(repo: &Path, workspace: &Path) -> Result<(PathBuf, Base)> {
    let storage = metadata(repo, workspace)?;
    let base: Base = serde_json::from_slice(&fs::read(storage.join("base.json"))?)?;
    ensure!(
        base.repo == repo,
        "folder snapshot belongs to another project"
    );
    for (name, value) in &base.files {
        validate_path(name)?;
        ensure!(
            value.hash.len() == 64 && value.hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid snapshot hash"
        );
    }
    Ok((storage, base))
}

pub(in crate::daemon) fn validate_path(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && Path::new(name).components().all(
                |c| matches!(c, Component::Normal(part) if part != ".treadle" && part != ".git")
            ),
        "invalid folder file path"
    );
    Ok(())
}

pub(super) fn changed(base: &Base, current: &BTreeMap<String, Entry>) -> Vec<String> {
    base.files
        .keys()
        .chain(current.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|name| base.files.get(*name) != current.get(*name))
        .cloned()
        .collect()
}

pub(in crate::daemon) fn read(repo: &Path, task: &TaskRecord, all: bool) -> Result<DiffView> {
    let workspace = task
        .worktree
        .as_ref()
        .context("workspace has not been created")?;
    let (storage, base) = base(repo, workspace)?;
    let current = if task.settled {
        let tip: Base = serde_json::from_slice(&fs::read(storage.join("tip.json"))?)?;
        ensure!(
            tip.repo == repo,
            "folder snapshot belongs to another project"
        );
        for (name, value) in &tip.files {
            validate_path(name)?;
            ensure!(
                value.hash.len() == 64 && value.hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid snapshot hash"
            );
        }
        tip.files
    } else {
        verify(repo, workspace)?;
        scan(workspace, None)?
    };
    let mut view = DiffView {
        read_only: task.settled,
        ..Default::default()
    };
    for name in changed(&base, &current) {
        if !all && !crate::path_ownership::allowed(task, &name) {
            continue;
        }
        let before = base
            .files
            .get(&name)
            .map(|value| fs::read(storage.join("blobs").join(&value.hash)))
            .transpose()?
            .unwrap_or_default();
        let after = if let Some(value) = current.get(&name) {
            if task.settled {
                fs::read(storage.join("blobs").join(&value.hash))?
            } else {
                entry(&workspace.join(&name))?.1
            }
        } else {
            Vec::new()
        };
        let mut file = DiffFile {
            path: name.clone(),
            insertions: 0,
            deletions: 0,
            untracked: !base.files.contains_key(&name),
            note: None,
        };
        if before.contains(&0)
            || after.contains(&0)
            || std::str::from_utf8(&before).is_err()
            || std::str::from_utf8(&after).is_err()
        {
            file.note = Some("Binary file changed".into());
        } else if before.len() + after.len() > 2 * 1024 * 1024 {
            file.note = Some("Large file changed; text diff not shown".into());
        } else {
            let old_hash = format!("{:x}", Sha256::digest(&before));
            let new_hash = format!("{:x}", Sha256::digest(&after));
            let old_path = storage.join("blobs").join(old_hash);
            let new_path = storage.join("blobs").join(new_hash);
            if !old_path.exists() {
                fs::write(&old_path, &before)?;
            }
            if !new_path.exists() {
                fs::write(&new_path, &after)?;
            }
            let output = std::process::Command::new("git")
                .args([
                    "diff",
                    "--no-index",
                    "--no-ext-diff",
                    "--no-color",
                    "--text",
                    "--",
                ])
                .arg(old_path)
                .arg(new_path)
                .output()?;
            ensure!(
                matches!(output.status.code(), Some(0 | 1)),
                "cannot compute folder text diff"
            );
            let patch = String::from_utf8(output.stdout)?;
            let hunk = patch.find("@@").map(|start| &patch[start..]).unwrap_or("");
            file.insertions = hunk.lines().filter(|line| line.starts_with('+')).count();
            file.deletions = hunk.lines().filter(|line| line.starts_with('-')).count();
            let old_label = if base.files.contains_key(&name) {
                format!("a/{name}")
            } else {
                "/dev/null".into()
            };
            let new_label = if current.contains_key(&name) {
                format!("b/{name}")
            } else {
                "/dev/null".into()
            };
            view.patch.push_str(&format!(
                "diff --git a/{name} b/{name}\n--- {old_label}\n+++ {new_label}\n{hunk}"
            ));
        }
        view.files.push(file);
    }
    view.stat = crate::git::stat_of(&view.files);
    Ok(view)
}

pub(in crate::daemon) fn facts(view: &DiffView) -> ReportGit {
    ReportGit {
        diff: view.stat,
        files: view.files.clone(),
        ..Default::default()
    }
}

pub(in crate::daemon) fn save(repo: &Path, task: &TaskRecord, view: &DiffView) -> Result<()> {
    let workspace = task.worktree.as_ref().context("missing workspace")?;
    let storage = metadata(repo, workspace)?;
    let files = scan(workspace, None)?;
    for (name, value) in &files {
        let (actual, bytes) = entry(&workspace.join(name))?;
        ensure!(
            actual == *value,
            "workspace changed while saving its final files"
        );
        fs::write(storage.join("blobs").join(&value.hash), bytes)?;
    }
    fs::write(
        storage.join("tip.json"),
        serde_json::to_vec(&Base {
            repo: repo.to_owned(),
            files,
        })?,
    )?;
    fs::write(storage.join("diff.json"), serde_json::to_vec(view)?)?;
    Ok(())
}

pub(in crate::daemon) fn retained_file(
    repo: &Path,
    task: &TaskRecord,
    name: &str,
) -> Result<Option<PathBuf>> {
    validate_path(name)?;
    let storage = metadata(repo, task.worktree.as_ref().context("missing workspace")?)?;
    let tip: Base = serde_json::from_slice(&fs::read(storage.join("tip.json"))?)?;
    ensure!(
        tip.repo == repo,
        "folder snapshot belongs to another project"
    );
    tip.files
        .get(name)
        .map(|value| {
            ensure!(
                value.hash.len() == 64 && value.hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid snapshot hash"
            );
            Ok(storage.join("blobs").join(&value.hash))
        })
        .transpose()
}
