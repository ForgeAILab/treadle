use super::{ApiError, TaskRecord};
use axum::http::StatusCode;
use std::path::{Component, Path};

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, message.into())
}

#[derive(serde::Serialize)]
pub(super) struct Document {
    path: String,
    body: String,
    pub(super) error: Option<String>,
}

pub(super) fn read(task: &TaskRecord, paths: &[String]) -> Vec<Document> {
    paths
        .iter()
        .map(|path| {
            let body = (|| {
                let root = task.worktree.as_ref()?.canonicalize().ok()?;
                if Path::new(path)
                    .components()
                    .any(|part| !matches!(part, Component::Normal(_)))
                {
                    return None;
                }
                let full = root.join(path).canonicalize().ok()?;
                if !full.starts_with(root) {
                    return None;
                }
                std::fs::read_to_string(full).ok()
            })();
            Document {
                path: path.clone(),
                error: body
                    .is_none()
                    .then(|| format!("Cannot read plan document: {path}")),
                body: body.unwrap_or_default(),
            }
        })
        .collect()
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, ApiError> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .map_err(anyhow::Error::from)?;
    if !output.status.success() {
        return Err(invalid(
            "plan documents must be committed in the task worktree",
        ));
    }
    Ok(output.stdout)
}

pub(super) fn select(task: &TaskRecord, requested: &[String]) -> Result<Vec<String>, ApiError> {
    let Some(root) = task.worktree.as_deref() else {
        return if requested.is_empty() {
            Ok(Vec::new())
        } else {
            Err(invalid("the task has no worktree for plan documents"))
        };
    };
    let mut paths = requested.to_vec();
    if paths.is_empty() {
        if let Some(base) = &task.base_sha {
            let range = format!("{base}...HEAD");
            if let Ok(changed) = git(
                root,
                &[
                    "diff",
                    "--name-only",
                    "--diff-filter=ACMR",
                    "-z",
                    &range,
                    "--",
                    "docs/",
                ],
            ) {
                paths = changed
                    .split(|byte| *byte == 0)
                    .filter_map(|path| std::str::from_utf8(path).ok())
                    .filter(|path| {
                        Path::new(path)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                    })
                    .map(str::to_owned)
                    .collect();
            }
        }
        if paths.is_empty()
            && let Some(spec) = &task.spec_file
            && root.join(spec).is_file()
        {
            paths.push(spec.to_string_lossy().into_owned());
        }
    }
    let root = root.canonicalize().map_err(anyhow::Error::from)?;
    let mut selected = Vec::new();
    for path in paths {
        let relative = Path::new(&path);
        if path.is_empty()
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(invalid(format!(
                "plan document must be a repo-relative path: {path}"
            )));
        }
        let full = root
            .join(relative)
            .canonicalize()
            .map_err(|_| invalid(format!("plan document does not exist: {path}")))?;
        if !full.starts_with(&root) || !full.is_file() {
            return Err(invalid(format!(
                "plan document must be a file inside the task worktree: {path}"
            )));
        }
        let committed = git(&root, &["show", &format!("HEAD:{path}")])?;
        let content = std::fs::read(&full).map_err(anyhow::Error::from)?;
        if committed != content {
            return Err(invalid(format!(
                "commit the plan document before submitting: {path}"
            )));
        }
        // Compare the index as well: staged edits must not be hidden by an unstaged reversal.
        let staged = git(
            &root,
            &[
                "diff",
                "--cached",
                "--name-only",
                "HEAD",
                "--",
                &format!(":(literal){path}"),
            ],
        )?;
        if !staged.is_empty() {
            return Err(invalid(format!(
                "commit the plan document before submitting: {path}"
            )));
        }
        if !selected.contains(&path) {
            selected.push(path);
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::git::run_git;

    #[tokio::test]
    async fn documents_validate_commits_and_fall_back_without_repairing_old_plans() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut task = app.task("t1").unwrap();
        let root = task.worktree.clone().unwrap();
        std::fs::create_dir_all(root.join("docs/research")).unwrap();
        std::fs::write(root.join("docs/research/plan.md"), "# Plan\n").unwrap();
        std::fs::write(root.join("docs/research/notes.md"), "# Notes\n").unwrap();
        std::fs::write(root.join("spec.md"), "# Spec\n").unwrap();
        task.spec_file = Some("spec.md".into());
        let requested = vec![
            "docs/research/plan.md".into(),
            "docs/research/notes.md".into(),
        ];
        assert!(select(&task, &requested).is_err());
        run_git(&root, &["add", "docs", "spec.md"]).await.unwrap();
        assert!(select(&task, &requested).is_err());
        run_git(&root, &["commit", "-qm", "Plan"]).await.unwrap();
        assert_eq!(select(&task, &requested).unwrap(), requested);
        assert_eq!(
            select(&task, &[]).unwrap(),
            ["docs/research/notes.md", "docs/research/plan.md"]
        );
        for path in [
            "/etc/hosts",
            "../spec.md",
            "docs/../spec.md",
            "missing.md",
            "docs",
        ] {
            assert!(select(&task, &[path.into()]).is_err(), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.0.join("file.txt"), root.join("escape.md")).unwrap();
            assert!(select(&task, &["escape.md".into()]).is_err());
        }
        std::fs::write(root.join(&requested[0]), "Uncommitted\n").unwrap();
        assert!(select(&task, &requested).is_err());
        run_git(&root, &["add", &requested[0]]).await.unwrap();
        std::fs::write(root.join(&requested[0]), "# Plan\n").unwrap();
        assert!(select(&task, &requested).is_err());
        run_git(&root, &["reset", "-q", "HEAD", "--", &requested[0]])
            .await
            .unwrap();
        task.base_sha = Some(run_git(&root, &["rev-parse", "HEAD"]).await.unwrap());
        assert_eq!(select(&task, &[]).unwrap(), ["spec.md"]);
        task.plan.state = crate::model::PlanState::Pending;
        assert_eq!(super::super::plan_view(&task).documents, ["spec.md"]);
        assert!(task.plan.documents.is_empty());
    }

    #[tokio::test]
    async fn pending_documents_survive_reload_and_are_in_state_show_and_report() {
        use axum::extract::{Path, State};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let root = app.task("t1").unwrap().worktree.unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/plan.md"), "# Proposed work\n").unwrap();
        run_git(&root, &["add", "docs/plan.md"]).await.unwrap();
        run_git(&root, &["commit", "-qm", "Plan"]).await.unwrap();
        app.with_task("t1", |task| {
            task.add_step("Build".into(), None);
            Ok(())
        })
        .unwrap();
        let task = super::super::submit(app.clone(), "t1".into(), vec!["docs/plan.md".into()])
            .await
            .unwrap()
            .0;
        assert_eq!(task.plan.documents, ["docs/plan.md"]);
        assert_eq!(
            app.view(&app.task("t1").unwrap()).plan.documents,
            task.plan.documents
        );
        let state = crate::daemon::views::get_state(State(app.clone()))
            .await
            .unwrap()
            .0;
        assert_eq!(state.tasks[0].plan.documents, task.plan.documents);
        let report = crate::daemon::workspaces::get_report(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(report.agents[0].plan.documents, task.plan.documents);
        app.flush_store().await.unwrap();
        let stored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(stored.tasks[0].plan.documents, task.plan.documents);
    }
}
