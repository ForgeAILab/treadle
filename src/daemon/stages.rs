use super::conflict;
use super::{ApiError, ApiResult, App, Shared};
use crate::model::{StageKind, TaskRecord, TaskView, WorkspaceStage};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;

pub(super) mod wait;

pub(super) fn blocked_reason(app: &App, after: &str) -> Option<String> {
    let Ok(task) = app.task(after) else {
        return Some("The preceding workspace was removed".into());
    };
    let name = super::workspace_status::name(&task);
    if task.settled {
        return Some(format!("{name} was settled"));
    }
    if task.run.stopped {
        return Some(format!("{name} was stopped"));
    }
    if task.exit_code.is_some_and(|code| code != 0)
        || app
            .term(after)
            .and_then(|term| term.exit_code())
            .is_some_and(|code| code != 0)
    {
        return Some(format!("{name} failed"));
    }
    if app.review_enabled(&task)
        && task.review.as_ref().is_some_and(|review| {
            matches!(
                review.state,
                crate::review::ReviewState::Changes | crate::review::ReviewState::Failed
            )
        })
    {
        return Some(format!("{name} needs changes"));
    }
    match app.phase(&task) {
        "changes" => Some(format!("{name} needs changes")),
        "review_blocked" => Some(format!(
            "{name}: {}",
            task.review_blocked.as_deref().unwrap_or("review blocked")
        )),
        _ => None,
    }
}

pub(super) async fn start(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<TaskView> {
    wait::resume(&app, &id, false, true).await.map(Json)
}

pub(super) fn schedule(app: &Shared) {
    let tasks = app.store.lock().unwrap().tasks.clone();
    for task in tasks.into_iter().filter(|task| wait::ready(app, task)) {
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(error) = wait::resume(&app, &task.id, true, true).await {
                let _ = app.with_task(&task.id, |task| {
                    if let Some(stage) = &mut task.stage {
                        stage.reason = Some(error.1);
                        stage.retry_at = crate::model::now_ms().saturating_add(5_000);
                    }
                    Ok(())
                });
            }
        });
    }
}

pub(super) async fn with_results(app: &Shared, task: &TaskRecord) -> Result<TaskRecord, ApiError> {
    let Some(stage) = &task.stage else {
        return Ok(task.clone());
    };
    if !stage.results.is_empty() {
        return Ok(task.clone());
    }
    let mut results = Vec::new();
    if let Ok(previous) = app.task(&stage.after)
        && (app.phase(&previous) == "done"
            || previous
                .merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Merged))
    {
        let files = if let (Some(path), Some(base)) = (
            previous.worktree.as_ref().filter(|path| path.exists()),
            &previous.base_sha,
        ) {
            crate::git::diff_scoped(path, base, &previous)
                .await?
                .files
                .into_iter()
                .map(|file| file.path)
                .collect()
        } else {
            previous
                .merge
                .as_ref()
                .map(|merge| merge.changed_files.clone())
                .unwrap_or_default()
        };
        results.push(crate::model::StageResult {
            commit: if let Some(commit) = previous
                .merge
                .as_ref()
                .and_then(|merge| merge.commit.clone())
            {
                Some(commit)
            } else if let Some(path) = &previous.worktree {
                crate::git::head_sha(path).await.ok()
            } else {
                None
            },
            id: previous.id.clone(),
            title: previous.title.clone(),
            agent: previous.profile.clone().unwrap_or_else(|| {
                previous
                    .agent
                    .map(crate::agents::agent_name)
                    .unwrap_or_else(|| "unknown".into())
            }),
            summaries: previous
                .steps
                .iter()
                .filter(|step| step.status == crate::model::StepStatus::Done)
                .map(|step| match &step.summary {
                    Some(summary) => format!("{}: {summary}", step.title),
                    None => step.title.clone(),
                })
                .collect(),
            files,
            review: previous
                .review
                .as_ref()
                .and_then(|review| review.summary.clone()),
        });
    }
    app.with_task(&task.id, |task| {
        task.stage.as_mut().unwrap().results = results;
        Ok(task.clone())
    })
}

pub(super) fn dependency_reason(app: &App, stage: &WorkspaceStage) -> Option<String> {
    wait::reason(app, &stage.after)
}
