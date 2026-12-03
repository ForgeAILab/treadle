use super::*;
use crate::model::{TaskView, WorkspaceReport};

#[derive(Serialize)]
pub(in crate::daemon) struct Preview {
    base: String,
    base_sha: String,
    head_sha: String,
    report: WorkspaceReport,
    tasks: Vec<TaskView>,
    checks: Vec<String>,
    conflicts: Vec<String>,
    conflict_preview: String,
    blockers: Vec<String>,
}

pub(in crate::daemon) async fn preview(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Preview> {
    app.require_git()?;
    let task = app.workspace_host(&id, "")?;
    let base = base(&app, &task)?;
    let base_sha = git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?;
    let path = task.worktree.as_deref().unwrap();
    let head_sha = git::head_sha(path).await?;
    let common = git::run_git(&app.repo, &["merge-base", &base_sha, &head_sha]).await?;
    let facts = git::report_facts(&app.repo, path, &base_sha).await?;
    let Json(mut report) =
        super::super::workspaces::get_report(State(app.clone()), UrlPath(task.id.clone())).await?;
    report.commits = facts.commits;
    report.files = git::diff_files(path, &common).await?;
    report.diff = git::stat_of(&report.files);
    let config = app.reload_config().merge;
    let checks = config.select(
        &report
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        false,
    )?;
    let output = git::git_output(
        &app.repo,
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            "--messages",
            &base_sha,
            &head_sha,
        ],
    )
    .await?;
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(conflict(format!(
            "Conflict preview failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let conflicts = if output.status.success() {
        Vec::new()
    } else {
        text.split('\0')
            .skip(1)
            .take_while(|part| !part.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let conflict_preview = if conflicts.is_empty() {
        format!("No conflicts against {base}")
    } else {
        let messages = text
            .split('\0')
            .filter(|part| {
                part.starts_with("Auto-merging ")
                    || part.starts_with("CONFLICT ") && part.contains(':')
            })
            .collect::<Vec<_>>();
        if messages.is_empty() {
            format!("Conflicts in {}", conflicts.join(", "))
        } else {
            messages.join("\n")
        }
    };
    let mut blockers = blockers(&app, &task, true).await?;
    blockers.extend(queue::overlap_blockers(&app, &task).await?);
    Ok(Json(Preview {
        base,
        base_sha,
        head_sha,
        report,
        tasks: members(&app, &task)
            .iter()
            .map(|task| app.view(task))
            .collect(),
        checks,
        conflicts,
        conflict_preview,
        blockers,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};

    #[tokio::test]
    async fn preview_reads_current_base_checks_reviews_and_conflicts_without_merging() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Implement feature".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.steps[0].summary = Some("Added two lines".into());
            task.review = Some(crate::review::Review {
                reviewer: "r1".into(),
                state: crate::review::ReviewState::Passed,
                summary: Some("Checked feature".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: Default::default(),
                criteria: Vec::new(),
                visual: None,
            });
            Ok(())
        })
        .unwrap();
        let mut config = app.reload_config();
        config.merge.check = Some(merge::Checks::Scoped(vec![
            merge::Entry {
                paths: vec!["*.txt".into()],
                run: "test feature".into(),
                focused: None,
            },
            merge::Entry {
                paths: vec!["app/**".into()],
                run: "test app".into(),
                focused: None,
            },
        ]));
        config.write_atomic(&app.config_file).unwrap();
        std::fs::write(app.repo.join("file.txt"), "base side\n").unwrap();
        git::run_git(&app.repo, &["commit", "-am", "Base moved"])
            .await
            .unwrap();
        let before = git::head_sha(&app.repo).await.unwrap();
        let task_before = git::head_sha(app.task("t1").unwrap().worktree.as_deref().unwrap())
            .await
            .unwrap();
        let Json(preview) = preview(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert_eq!(preview.base_sha, before);
        assert_eq!(preview.head_sha, task_before);
        assert_eq!(preview.conflicts, ["file.txt"]);
        assert!(preview.conflict_preview.contains("CONFLICT"));
        assert_eq!(preview.checks, ["test feature"]);
        assert_eq!(preview.report.commits.len(), 1);
        assert_eq!(preview.report.commits[0].subject, "Task changes");
        assert_eq!(preview.report.files.len(), 2);
        assert_eq!(
            preview.tasks[0].steps[0].summary.as_deref(),
            Some("Added two lines")
        );
        assert_eq!(
            preview.tasks[0].review.as_ref().unwrap().state,
            crate::review::ReviewState::Passed
        );
        assert_eq!(git::head_sha(&app.repo).await.unwrap(), before);
        assert_eq!(
            git::head_sha(app.task("t1").unwrap().worktree.as_deref().unwrap())
                .await
                .unwrap(),
            task_before
        );
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
    }
}
