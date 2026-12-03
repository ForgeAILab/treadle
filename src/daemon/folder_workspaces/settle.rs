use super::*;
use crate::daemon::{
    ROOT,
    lifecycle::stop_task_processes,
    tasks::{Settle, SettleError},
};
use crate::model::{TaskView, now_ms};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

pub(in crate::daemon) async fn settle(
    app: Shared,
    id: String,
    body: Settle,
    options: Options,
) -> Result<Json<TaskView>, Error> {
    if id == ROOT {
        return Err(ApiError(StatusCode::BAD_REQUEST, "Default cannot be settled".into()).into());
    }
    let _check = app.check_lock(&id).lock_owned().await;
    let _guard = app.lifecycle(&id).lock_owned().await;
    let task = app.task(&id)?;
    if task.workspace.is_some() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Settle the folder workspace that owns this agent".into(),
        )
        .into());
    }
    if !body.settled {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Dropped folder workspaces cannot be restored; create a new workspace".into(),
        )
        .into());
    }
    if task.settled {
        return Ok(Json(app.view(&task)));
    }
    let workspace = task.worktree.as_ref().ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "Folder workspace has not been created".into(),
        )
    })?;
    verify(&app.repo, workspace)
        .map_err(|error| conflict(format!("Cannot settle folder workspace: {error:#}")))?;
    app.cancel_setup(&id);
    let mut ids = vec![id.clone()];
    ids.extend(app.guests(&id));
    let mut guards = Vec::new();
    for guest in ids.iter().skip(1) {
        guards.push(app.lifecycle(guest).lock_owned().await);
    }
    for member in &ids {
        stop_task_processes(&app, member).await?;
    }
    let _copy = app.lifecycle("folder-copy-back").lock_owned().await;
    let job = {
        let repo = app.repo.clone();
        let task = task.clone();
        tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
            let workspace = task.worktree.as_ref().unwrap();
            let view = diff::read(&repo, &task, true).map_err(ApiError::from)?;
            if options.copy_back {
                let conflicts = copy_back::apply(&repo, workspace, &options).map_err(|error| {
                    conflict(format!("Copy-back failed; workspace kept: {error:#}"))
                })?;
                if !conflicts.is_empty() {
                    return Ok(Err(conflicts));
                }
            }
            diff::save(&repo, &task, &view).map_err(ApiError::from)?;
            Ok(Ok(diff::facts(&view)))
        })
        .await
        .map_err(|error| ApiError::from(anyhow::anyhow!(error)))??
    };
    let facts = job.map_err(Error::Conflicts)?;
    // Save report facts durably before dropping the only workspace copy.
    super::super::tasks::save_report(&app, &id, facts).await?;
    fs::remove_dir_all(workspace)
        .map_err(|error| conflict(format!("Couldn't drop folder workspace: {error}")))?;
    for member in &ids {
        app.with_task(member, |task| {
            task.settled = true;
            task.settled_at = Some(now_ms());
            task.setup = None;
            task.cleanup = Some("Folder workspace copy removed".into());
            if let Some(stage) = &mut task.stage {
                stage.queued = false;
            }
            Ok(())
        })?;
    }
    Ok(Json(app.view(&app.task(&id)?)))
}

#[derive(Deserialize)]
pub(in crate::daemon) struct Request {
    #[serde(flatten)]
    body: Settle,
    #[serde(flatten)]
    options: Options,
}

pub(in crate::daemon) async fn endpoint(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(request): Json<Request>,
) -> Result<Json<TaskView>, Error> {
    if !app.has_git() {
        return settle(app, id, request.body, request.options).await;
    }
    if request.options.copy_back {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Copy-back is only available for folder workspaces; merge git workspaces instead"
                .into(),
        )
        .into());
    }
    super::super::tasks::settle(
        axum::extract::State(app),
        axum::extract::Path(id),
        Json(request.body),
    )
    .await
    .map_err(Error::Api)
}

#[derive(Debug)]
pub(in crate::daemon) enum Error {
    Api(SettleError),
    Conflicts(Vec<copy_back::Conflict>),
}
impl From<ApiError> for Error {
    fn from(error: ApiError) -> Self {
        Self::Api(error.into())
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        match self {
        Self::Api(error) => error.into_response(),
        Self::Conflicts(conflicts) => (StatusCode::CONFLICT, Json(serde_json::json!({"error":format!("Main folder changed in {}; choose Keep main or Use workspace for each conflict", conflicts.iter().map(|conflict| conflict.path.as_str()).collect::<Vec<_>>().join(", ")), "code":"folder_copy_conflicts", "conflicts":conflicts}))).into_response(),
    }
    }
}
pub(in crate::daemon) async fn settle_default(
    app: Shared,
    id: String,
    body: Settle,
) -> Result<Json<TaskView>, SettleError> {
    settle(app, id, body, Options::default())
        .await
        .map_err(|error| match error {
            Error::Api(error) => error,
            Error::Conflicts(_) => ApiError(
                StatusCode::CONFLICT,
                "Copy-back has unresolved conflicts".into(),
            )
            .into(),
        })
}
