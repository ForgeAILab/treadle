use super::lifecycle::stop_task_processes;
use super::monitor::note_progress;
use super::{ApiError, ApiResult, ROOT, Shared, not_found};
use crate::config::{Approval, PlanApproval, SettleCleanup};
use crate::git;
use crate::model::{
    CleanupOutcome, PruneReport, ReportGit, RunRecord, Step, StepStatus, Store, TaskRecord,
    TaskView, now_ms,
};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

#[derive(Default, Deserialize)]
pub(super) struct CreateTask {
    #[serde(default)]
    pub(super) owns: Vec<String>,
    #[serde(default)]
    pub(super) shares: Vec<String>,
    pub(super) spec_file: Option<std::path::PathBuf>,
    pub(super) review: Option<bool>,
    pub(super) approve_plan: Option<bool>,
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) title: String,
    #[serde(default)]
    pub(super) module: String,
    pub(super) profile: Option<String>,
    #[serde(default)]
    pub(super) steps: Vec<String>,
    #[serde(default)]
    pub(super) prompt: String,
}

pub(super) async fn create_task(
    State(app): State<Shared>,
    Json(body): Json<CreateTask>,
) -> ApiResult<TaskView> {
    tokio::task::spawn_blocking(move || create_task_record(&app, body, false))
        .await
        .map_err(|error| ApiError::from(anyhow::anyhow!("task creation failed: {error}")))?
}

#[derive(Deserialize)]
pub(super) struct SpecApproval {
    pub sender: Option<String>,
}

/// Archives a never-started task's spec like `treadle spec archive` and drops
/// the task, as the spec sync does once its file leaves `.treadle/tasks/`.
pub(super) async fn archive_spec(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<serde_json::Value> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    let task = app.task(&id)?;
    if task.dispatched_at.is_some() || task.settled {
        return Err(super::conflict("task is already dispatched or settled"));
    }
    let path = task
        .spec_file
        .clone()
        .ok_or_else(|| not_found("task spec"))?;
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|_| path.parent() == Some(std::path::Path::new(".treadle/tasks")))
        .ok_or_else(|| super::conflict("only specs in .treadle/tasks can be archived"))?
        .to_owned();
    let repo = app.repo.clone();
    let moves = tokio::task::spawn_blocking(move || {
        crate::task_specs::archive_unassigned(&repo, &name, false)
    })
    .await
    .map_err(anyhow::Error::from)?
    .map_err(|error| super::conflict(format!("{error:#}")))?;
    let mut store = app.store.lock().unwrap();
    store
        .tasks
        .retain(|task| task.id != id || task.dispatched_at.is_some());
    app.persist(&store);
    Ok(Json(serde_json::json!({
        "moved": moves.iter().map(|entry| entry.summary()).collect::<Vec<_>>()
    })))
}

pub(super) async fn approve_spec(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    approval: Option<Json<SpecApproval>>,
) -> ApiResult<TaskView> {
    let guard = std::sync::Arc::new(app.lifecycle(&id).lock_owned().await);
    let task = app.task(&id)?;
    if task.dispatched_at.is_some() || task.settled {
        return Err(super::conflict("task is already dispatched or settled"));
    }
    let path = task
        .spec_file
        .clone()
        .ok_or_else(|| not_found("task spec"))?;
    crate::task_specs::resolve(&app.repo, Some(&path), None)
        .map_err(super::views::task_spec_error)?;
    let original =
        crate::specs::read_text(&app.repo, &path).map_err(super::views::task_spec_error)?;
    let approved = crate::specs::activate_task(&original, &crate::specs::scan(&app.repo))
        .map_err(super::views::task_spec_error)?;
    let parsed =
        crate::specs::read_task(&app.repo, &path).map_err(super::views::task_spec_error)?;
    let inputs =
        crate::model::SpecInputs::from_spec(&parsed, approved.as_deref().unwrap_or(&original));
    let sender = approval
        .and_then(|Json(body)| body.sender)
        .filter(|sender| sender != &id);
    app.with_task(&id, |saved| {
        saved.spec = Some(path.clone());
        if saved.spec_inputs.revision != inputs.revision {
            saved.spec_inputs = inputs;
        }
        saved.spec_inputs.approved = true;
        if sender.is_some() {
            saved.lead = sender.clone();
        }
        Ok(())
    })?;
    if let Some(approved) = &approved {
        std::fs::write(app.repo.join(&path), approved).map_err(anyhow::Error::from)?;
    }
    let waiting_app = app.clone();
    let waiting_id = id.clone();
    let view = tokio::task::spawn_blocking(move || -> ApiResult<TaskView> {
        Ok(Json(waiting_app.view(&waiting_app.task(&waiting_id)?)))
    })
    .await
    .map_err(|error| anyhow::anyhow!("spec inputs: {error}"))??;
    if !matches!(
        view.input_state,
        crate::model::SpecInputState::None | crate::model::SpecInputState::Ready
    ) {
        app.flush_store().await?;
        return Ok(view);
    }
    let body = serde_json::from_value(serde_json::json!({"sender": sender})).unwrap();
    let result = super::dispatch::dispatch_locked(
        app.clone(),
        id.clone(),
        body,
        None,
        std::time::Duration::from_secs(120),
        guard.clone(),
    )
    .await;
    if result.is_err() && approved.is_some() {
        std::fs::write(app.repo.join(&path), original).map_err(anyhow::Error::from)?;
        app.with_task(&id, |saved| {
            saved.spec_inputs = task.spec_inputs;
            Ok(())
        })?;
    }
    result
}

pub(super) fn create_task_record(
    app: &Shared,
    body: CreateTask,
    manual: bool,
) -> ApiResult<TaskView> {
    create_task_record_checked(app, body, manual, true)
}

pub(super) fn spec_plan_required(
    app: &Shared,
    config: &crate::config::Config,
    requested: Option<bool>,
    spec: PlanApproval,
    profile: Option<&str>,
) -> bool {
    requested.unwrap_or_else(|| {
        let policy = profile
            .and_then(|name| {
                config
                    .profiles
                    .get(name)
                    .cloned()
                    .or_else(|| app.native_profiles.lock().unwrap().get(name).cloned())
            })
            .map(|profile| profile.approve_plan)
            .unwrap_or_default();
        spec.resolve(policy.resolve(config.requests.approve_plan))
    })
}

fn create_task_record_checked(
    app: &Shared,
    mut body: CreateTask,
    manual: bool,
    check_profile: bool,
) -> ApiResult<TaskView> {
    let requested_name = body.name.clone();
    let spec_file =
        crate::task_specs::resolve(&app.repo, body.spec_file.as_deref(), body.name.as_deref())
            .map_err(|error| ApiError(StatusCode::BAD_REQUEST, format!("{error:#}")))?;
    let spec = body.spec_file.as_ref().and(spec_file.clone());
    let mut acceptance = Vec::new();
    let mut spec_approval = PlanApproval::Inherit;
    let mut spec_inputs = crate::model::SpecInputs::default();
    if let Some(path) = &spec {
        let parsed = crate::specs::read_task(&app.repo, path)
            .map_err(|error| ApiError(StatusCode::BAD_REQUEST, format!("{error:#}")))?;
        spec_inputs = crate::model::SpecInputs::from_spec(
            &parsed,
            &crate::specs::read_text(&app.repo, path).map_err(super::views::task_spec_error)?,
        );
        spec_approval = parsed.approve_plan;
        body.title = parsed.title;
        body.module = parsed.parent;
        body.profile = parsed.profile;
        body.prompt = parsed.prompt;
        body.steps = parsed.steps;
        acceptance = parsed.acceptance;
        if body.name.is_none() {
            body.name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_owned);
        }
    }
    if body.title.trim().is_empty() || body.module.trim().is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "title and module are required".into(),
        ));
    }
    let config = app.reload_config();
    if check_profile && let Some(profile) = body.profile.as_deref() {
        config
            .resolve(
                &app.native_profiles.lock().unwrap(),
                None,
                Some(profile),
                None,
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    }
    crate::path_ownership::validate(&body.owns)
        .and_then(|_| crate::path_ownership::validate(&body.shares))
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let worktrees = crate::worktrees::root(
        &app.repo,
        config.worktree_dir.as_deref(),
        dirs::home_dir().as_deref(),
    )
    .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    let mut store = app.store.lock().unwrap();
    if let Some(path) = &spec_file
        && let Some(index) = store
            .tasks
            .iter()
            .position(|task| task.spec_file.as_ref() == Some(path))
    {
        let task = &store.tasks[index];
        if !check_profile || task.dispatched_at.is_some() || task.settled {
            return Err(super::conflict(format!(
                "spec {} already belongs to a task",
                path.display()
            )));
        }
        if let Some(name) = requested_name.as_deref() {
            crate::task_name::validate(name)
                .map_err(|message| ApiError(StatusCode::BAD_REQUEST, message))?;
            check_name(app, &store, name, Some(&task.id))?;
        }
        let task = &mut store.tasks[index];
        let updated_spec = spec.is_some();
        if updated_spec {
            task.spec_inputs = spec_inputs;
            task.title = body.title.trim().into();
            task.module = body.module.trim().into();
            task.profile = body.profile;
            task.prompt = body.prompt;
            task.acceptance = acceptance;
            task.spec = spec;
            task.steps.clear();
            for title in body
                .steps
                .into_iter()
                .filter(|title| !title.trim().is_empty())
            {
                task.add_step_with_origin(
                    title.trim().into(),
                    None,
                    crate::model::StepOrigin::Spec,
                );
            }
        }
        if let Some(name) = requested_name {
            task.branch = Some(format!("treadle/{name}"));
        }
        if !body.owns.is_empty() {
            task.owns = body.owns;
        }
        if !body.shares.is_empty() {
            task.shares = body.shares;
        }
        if body.review.is_some() {
            task.review_enabled = body.review;
        }
        if body.approve_plan.is_some() && !task.manual {
            task.approve_plan = body.approve_plan;
            task.plan.required = body.approve_plan.unwrap();
        }
        if updated_spec && !task.manual {
            task.plan.required = spec_plan_required(
                app,
                &config,
                task.approve_plan,
                spec_approval,
                task.profile.as_deref(),
            );
        }
        let task = task.clone();
        save_store(app, &store)?;
        drop(store);
        return Ok(Json(app.view(&task)));
    }
    if let Some(name) = body.name.as_deref() {
        crate::task_name::validate(name)
            .map_err(|message| ApiError(StatusCode::BAD_REQUEST, message))?;
        check_name(app, &store, name, None)?;
    }
    // A reset board must not reuse worktrees from before or after a folder change.
    let id = loop {
        store.next_task += 1;
        let id = format!("t{}", store.next_task);
        if !worktrees.join(&id).exists()
            && !app.repo.join(".treadle/worktrees").join(&id).exists()
            && !store.tasks.iter().any(|task| task.id == id)
            && !store
                .tasks
                .iter()
                .any(|task| task.branch.as_deref() == Some(&format!("treadle/{id}")))
            && (!app.has_git() || !git::local_branch_exists(&app.repo, &format!("treadle/{id}")))
        {
            break id;
        }
    };
    let required = !manual
        && if spec.is_some() {
            spec_plan_required(
                app,
                &config,
                body.approve_plan,
                spec_approval,
                body.profile.as_deref(),
            )
        } else {
            body.approve_plan.unwrap_or(false)
        };
    let mut task = TaskRecord {
        archive_files_removed: false,
        spec_inputs,
        merge_message_times: Vec::new(),
        merge_updated_at: None,
        review_history: Vec::new(),
        stage: None,
        plan: crate::model::Plan {
            required,
            ..Default::default()
        },
        approve_plan: body.approve_plan,
        review_fix: Default::default(),
        spec_archive: Vec::new(),
        spec_file,
        spec,
        acceptance,
        merge_of: None,
        check: None,
        prepared_steps: 0,
        review_blocked: None,
        last_step_kind: None,
        merge: None,
        base_branch: None,
        review_enabled: body.review,
        setup: None,
        review: None,
        review_of: None,
        run: RunRecord::default(),
        id,
        title: body.title.trim().to_string(),
        label: None,
        module: body.module.trim().to_string(),
        prompt: body.prompt,
        manual,
        agent: None,
        profile: body.profile,
        approval: Approval::Ask,
        steps: Vec::new(),
        settled: false,
        settled_at: None,
        workspace: None,
        owns: body.owns,
        starting_reason: None,
        warnings: Vec::new(),
        shares: body.shares,
        worktree: None,
        branch: body.name.map(|name| format!("treadle/{name}")),
        base_sha: None,
        report_git: None,
        cleanup: None,
        created_at: now_ms(),
        dispatched_at: None,
        lead: None,
        lead_need: None,
        exit_code: None,
        events_offset: 0,
    };
    for title in body.steps.into_iter().filter(|s| !s.trim().is_empty()) {
        task.add_step_with_origin(
            title.trim().to_string(),
            None,
            crate::model::StepOrigin::Spec,
        );
    }
    store.tasks.push(task.clone());
    save_store(app, &store)?;
    drop(store);
    Ok(Json(app.view(&task)))
}

#[derive(Default)]
pub(super) struct TaskSpecSync {
    rejected: std::collections::BTreeMap<std::path::PathBuf, u64>,
}

impl TaskSpecSync {
    pub(super) async fn refresh(&mut self, app: &Shared) {
        use std::hash::{Hash, Hasher};
        let repo = app.repo.clone();
        let Ok(Ok(files)) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            Ok(crate::task_specs::inbox(&repo)?
                .into_iter()
                .map(|path| {
                    let text = crate::task_specs::resolve(&repo, Some(&path), None)
                        .and_then(|_| crate::specs::read_task(&repo, &path))
                        .and_then(|_| crate::specs::read_text(&repo, &path))
                        .map_err(|error| format!("{error:#}"));
                    (path, text)
                })
                .collect::<std::collections::BTreeMap<_, _>>())
        })
        .await
        else {
            return;
        };
        self.rejected.retain(|path, _| files.contains_key(path));
        let pending: Vec<_> = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|task| task.dispatched_at.is_none())
            .filter_map(|task| {
                task.spec_file
                    .as_ref()
                    .filter(|path| path.parent() == Some(std::path::Path::new(".treadle/tasks")))
                    .map(|path| (task.id.clone(), path.clone()))
            })
            .collect();
        for (id, path) in pending {
            if !files.contains_key(&path) {
                let Ok(_guard) = app.lifecycle(&id).try_lock_owned() else {
                    continue;
                };
                let mut store = app.store.lock().unwrap();
                let before = store.tasks.len();
                store
                    .tasks
                    .retain(|task| task.id != id || task.dispatched_at.is_some());
                if store.tasks.len() != before {
                    app.persist(&store);
                }
            }
        }
        let parents = app.specs.lock().unwrap().clone();
        let config = app.reload_config();
        for (path, text) in files {
            let owner = app
                .store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .find(|task| task.spec_file.as_ref() == Some(&path))
                .cloned();
            if owner
                .as_ref()
                .is_some_and(|task| task.dispatched_at.is_some())
            {
                continue;
            }
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut hash);
            let fingerprint = hash.finish();
            if self.rejected.get(&path) == Some(&fingerprint) {
                continue;
            }
            let parsed = text
                .as_ref()
                .ok()
                .and_then(|text| crate::specs::parse_task(text, &parents).ok());
            let Some(parsed) = parsed else {
                self.rejected.insert(path, fingerprint);
                continue;
            };
            let inputs = crate::model::SpecInputs::from_spec(&parsed, text.as_ref().unwrap());
            if let Some(task) = owner {
                let Ok(_guard) = app.lifecycle(&task.id).try_lock_owned() else {
                    continue;
                };
                let Ok(task) = app.task(&task.id) else {
                    continue;
                };
                if task.dispatched_at.is_some() {
                    continue;
                }
                let required = !task.manual
                    && spec_plan_required(
                        app,
                        &config,
                        task.approve_plan,
                        parsed.approve_plan,
                        parsed.profile.as_deref(),
                    );
                if task.spec_inputs.revision != inputs.revision
                    || task.title != parsed.title
                    || task.module != parsed.parent
                    || task.profile != parsed.profile
                    || task.prompt != parsed.prompt
                    || task.acceptance != parsed.acceptance
                    || !task
                        .steps
                        .iter()
                        .map(|step| &step.title)
                        .eq(parsed.steps.iter())
                    || task.spec.as_ref() != Some(&path)
                {
                    let _ = app.with_task(&task.id, |saved| {
                        saved.spec_inputs = inputs;
                        saved.title = parsed.title;
                        saved.module = parsed.parent;
                        saved.profile = parsed.profile;
                        saved.prompt = parsed.prompt;
                        saved.acceptance = parsed.acceptance;
                        saved.spec = Some(path);
                        saved.plan.required = required;
                        saved.steps.clear();
                        for title in parsed.steps {
                            saved.add_step_with_origin(title, None, crate::model::StepOrigin::Spec);
                        }
                        Ok(())
                    });
                } else if task.plan.required != required {
                    let _ = app.with_task(&task.id, |saved| {
                        saved.plan.required = required;
                        Ok(())
                    });
                }
            } else {
                let body = CreateTask {
                    spec_file: Some(path.clone()),
                    ..Default::default()
                };
                let app = app.clone();
                if !matches!(
                    tokio::task::spawn_blocking(move || create_task_record_checked(
                        &app, body, false, false
                    ))
                    .await,
                    Ok(Ok(_))
                ) {
                    self.rejected.insert(path, fingerprint);
                }
            }
        }
    }
}

pub(super) fn check_name(
    app: &Shared,
    store: &Store,
    name: &str,
    exclude: Option<&str>,
) -> Result<(), ApiError> {
    let branch = format!("treadle/{name}");
    let owner = store.tasks.iter().find(|task| {
        Some(task.id.as_str()) != exclude
            && task
                .branch
                .clone()
                .unwrap_or_else(|| format!("treadle/{}", task.id))
                == branch
    });
    let root = crate::worktrees::root(
        &app.repo,
        app.reload_config().worktree_dir.as_deref(),
        dirs::home_dir().as_deref(),
    )
    .map_err(|message| ApiError(StatusCode::BAD_REQUEST, message))?;
    if owner.is_some()
        || [root, app.dot.join("worktrees")]
            .iter()
            .any(|root| root.join(name).symlink_metadata().is_ok())
        || (app.has_git() && git::local_branch_exists(&app.repo, &branch))
    {
        let by = owner
            .map(|task| format!(" (by {})", task.id))
            .unwrap_or_default();
        return Err(super::conflict(format!(
            "name `{name}` is taken{by}; choose another"
        )));
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct AddStep {
    sender: Option<String>,
    #[serde(default)]
    kind: crate::model::StepKind,
    title: String,
    after: Option<String>,
}

pub(super) async fn add_step(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<AddStep>,
) -> ApiResult<Step> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    let step = app.with_task(&id, |t| {
        if body.kind == crate::model::StepKind::Work {
            t.review_fix = Default::default();
        }
        use crate::model::StepOrigin;
        let origin = match body.sender.as_deref() {
            None | Some(ROOT) => StepOrigin::Root,
            Some(sender) if sender != t.id && t.workspace.as_deref() == Some(sender) => {
                StepOrigin::WorkspaceOwner(sender.into())
            }
            Some(sender) => StepOrigin::Worker(sender.into()),
        };
        let step = t.add_step_with_origin(body.title, body.after.as_deref(), origin);
        let step = t.step_mut(&step.id).unwrap();
        step.kind = body.kind;
        Ok(step.clone())
    })?;
    note_progress(&app, &id);
    super::plans::refresh_brief(&app, &id)?;
    Ok(Json(step))
}

#[derive(Deserialize)]
pub(super) struct UpdateStep {
    title: Option<String>,
    status: Option<StepStatus>,
    summary: Option<String>,
    verification: Option<String>,
    note: Option<String>,
}

pub(super) async fn update_step(
    State(app): State<Shared>,
    UrlPath((id, step)): UrlPath<(String, String)>,
    Json(body): Json<UpdateStep>,
) -> ApiResult<Step> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    let done = body.status == Some(StepStatus::Done);
    let step = app.with_task(&id, |t| {
        if t.plan.required
            && t.plan.state != crate::model::PlanState::Approved
            && body
                .status
                .is_some_and(|status| status != StepStatus::Pending)
        {
            return Err(super::conflict("approve the plan before starting steps"));
        }
        let s = t.step_mut(&step).ok_or_else(|| not_found("step"))?;
        if let Some(title) = body.title {
            if s.status != StepStatus::Pending || title.trim().is_empty() {
                return Err(super::conflict(
                    "only pending steps can be renamed with a nonblank title",
                ));
            }
            s.title = title.trim().into();
        }
        let reopened = apply_step(s, body.status, body.summary, body.verification, body.note);
        let step = s.clone();
        if done {
            t.last_step_kind = Some(step.kind);
        }
        if reopened && step.kind == crate::model::StepKind::Work {
            t.review = None;
            t.review_fix = Default::default();
        }
        Ok(step)
    })?;
    note_progress(&app, &id);
    super::plans::refresh_brief(&app, &id)?;
    if done {
        super::cua::close_apps_locked(&app, &id).await?;
    }
    Ok(Json(step))
}

pub(super) fn apply_step(
    s: &mut Step,
    status: Option<StepStatus>,
    summary: Option<String>,
    verification: Option<String>,
    note: Option<String>,
) -> bool {
    let reopened =
        s.status == StepStatus::Done && status.is_some_and(|status| status != StepStatus::Done);
    if let Some(v) = status {
        if v == StepStatus::Done && s.status != StepStatus::Done {
            s.completed_at = Some(now_ms());
        } else if v != StepStatus::Done {
            s.completed_at = None;
        }
        s.status = v;
    }
    if summary.is_some() {
        s.summary = summary;
    }
    if verification.is_some() {
        s.verification = verification;
    }
    if note.is_some() {
        s.note = note;
    }
    reopened
}

#[derive(Deserialize)]
pub(super) struct Settle {
    pub(super) settled: bool,
    #[serde(default)]
    pub(super) force: bool,
}

#[derive(Deserialize)]
pub(super) struct UpdateTask {
    label: String,
}

pub(super) async fn update_task(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<UpdateTask>,
) -> ApiResult<TaskView> {
    crate::task_name::validate_label(&body.label)
        .map_err(|message| ApiError(StatusCode::BAD_REQUEST, message))?;
    let task = app.with_task(&id, |task| {
        task.label = Some(body.label.trim().into());
        Ok(task.clone())
    })?;
    Ok(Json(app.view(&task)))
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[tokio::test]
    async fn labels_are_validated_persisted_and_returned_in_state() {
        let app = super::super::test_support::app();
        app.store
            .lock()
            .unwrap()
            .tasks
            .push(super::super::test_support::task());
        let result = update_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(UpdateTask {
                label: "  Login repair  ".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(result.label.as_deref(), Some("Login repair"));
        assert_eq!(app.state_view().tasks[0].label, result.label);
        for label in ["", "two\nlines", &"界".repeat(33)] {
            assert!(
                update_task(
                    State(app.clone()),
                    UrlPath("t1".into()),
                    Json(UpdateTask {
                        label: label.into()
                    })
                )
                .await
                .is_err()
            );
        }
        assert_eq!(
            app.task("t1").unwrap().label.as_deref(),
            Some("Login repair")
        );
    }
}

#[derive(Debug)]
pub(super) enum SettleError {
    Api(ApiError),
    Uncommitted { task: String, count: usize },
}

impl From<ApiError> for SettleError {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl IntoResponse for SettleError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(error) => error.into_response(),
            Self::Uncommitted { task, count } => (StatusCode::CONFLICT, Json(serde_json::json!({
                "error": format!("{task} has {count} uncommitted file{}; commit them or run treadle settle {task} --force", if count == 1 { "" } else { "s" }),
                "code": "uncommitted_changes",
                "uncommitted": count,
            }))).into_response(),
        }
    }
}

pub(super) async fn save_report(app: &Shared, id: &str, facts: ReportGit) -> Result<(), ApiError> {
    if !app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .any(|task| task.id == id)
    {
        return app.with_task(id, |task| {
            task.report_git = Some(facts);
            Ok(())
        });
    }
    let saving = {
        let mut store = app.store.lock().unwrap();
        let task = store
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| not_found("task"))?;
        task.report_git = Some(facts);
        save_store_async(app, &store)?
    };
    // Cleanup must observe a successful durable save, not persist's logged error.
    saving.await
}

pub(super) fn save_store(app: &super::App, store: &Store) -> Result<(), ApiError> {
    app.board_revision
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    app.settled_revision
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    let writer = app.store_writer().map_err(anyhow::Error::from)?;
    writer
        .write_checkpoint(&writer.checkpoint(store))
        .map_err(anyhow::Error::from)
        .map_err(ApiError::from)
}

fn save_store_async(
    app: &super::App,
    store: &Store,
) -> Result<impl std::future::Future<Output = Result<(), ApiError>> + Send + 'static, ApiError> {
    app.board_revision
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    app.settled_revision
        .fetch_add(1, std::sync::atomic::Ordering::Release);
    let writer = app.store_writer().map_err(anyhow::Error::from)?;
    let job = writer.checkpoint(store);
    Ok(async move {
        tokio::task::spawn_blocking(move || writer.write_checkpoint(&job))
            .await
            .map_err(|error| anyhow::anyhow!("state checkpoint failed: {error}"))?
            .map_err(anyhow::Error::from)
            .map_err(ApiError::from)
    })
}

pub(super) async fn cleanup_task(
    app: &Shared,
    id: &str,
    dry_run: bool,
) -> Result<CleanupOutcome, ApiError> {
    let task = app.task(id)?;
    let mut out = CleanupOutcome {
        task: id.into(),
        worktree: task.worktree.clone(),
        branch: task.branch.clone(),
        remove_worktree: false,
        remove_branch: false,
        bytes: 0,
        reason: String::new(),
    };
    if id == ROOT || !task.settled || task.workspace.is_some() {
        out.reason = "kept: active or shared workspace".into();
        return Ok(out);
    }
    if task
        .branch
        .as_deref()
        .is_some_and(|branch| branch.starts_with("treadle/shared/"))
    {
        out.reason = "kept: shared part branches are managed by shared-part cleanup".into();
        return Ok(out);
    }
    let mut guest_guards = Vec::new();
    for guest in app.guests(id) {
        guest_guards.push(app.lifecycle(&guest).lock_owned().await);
    }
    let mut rejected_worktree = None;
    let worktree = match app.verified_worktree(&task).await {
        Ok(path) => path,
        Err(error) => {
            if task
                .worktree
                .as_ref()
                .is_some_and(|path| path.join(".git").exists())
            {
                rejected_worktree = Some(error.to_string());
            }
            None
        }
    };
    let mut facts = if let (Some(path), Some(base)) = (worktree, task.base_sha.as_deref()) {
        Some(
            git::report_facts(&app.repo, path, base)
                .await
                .map_err(ApiError::from)?,
        )
    } else {
        task.report_git.clone()
    };
    if let Some(facts) = &mut facts {
        facts.merged = !facts.commits.is_empty()
            && git::run_git(
                &app.repo,
                &["merge-base", "--is-ancestor", &facts.tip_sha, "HEAD"],
            )
            .await
            .is_ok();
    }
    if !dry_run && let Some(facts) = facts.clone() {
        save_report(app, id, facts).await?;
    }
    if app.reload_config().settle_cleanup == SettleCleanup::Keep {
        out.reason = "kept: settle_cleanup is keep".into();
    } else if let Some(error) = rejected_worktree {
        out.reason = format!("kept: {error}");
    } else if facts.is_none() {
        out.reason = "kept: report git facts unavailable".into();
    } else if task.branch.is_none() {
        out.reason = "kept: no recorded branch to restore".into();
    } else {
        let busy = app.store.lock().unwrap().tasks.iter().any(|other| {
            let shares = other.id == task.id
                || other.workspace.as_deref() == Some(id)
                || (other.worktree.is_some() && other.worktree == task.worktree)
                || (other.branch.is_some() && other.branch == task.branch);
            shares
                && (!other.settled
                    || other.run.running
                    || app.starting.lock().unwrap().contains(&other.id)
                    || app
                        .term(&other.id)
                        .is_some_and(|term| term.exit_code().is_none())
                    || !app.shell_views(&other.id).is_empty())
        });
        if busy {
            out.reason = "kept: workspace is in use".into();
        } else if let Some(path) = worktree {
            match git::removable_worktree(&app.repo, path, task.branch.as_deref()).await {
                Err(error) => out.reason = format!("kept: {error}"),
                Ok(()) if !git::cleanup_is_clean(path).await.map_err(ApiError::from)? => {
                    out.reason = "kept: dirty worktree".into();
                }
                Ok(()) => {
                    out.bytes = super::worktree_size::directory_bytes(path)
                        .map_err(anyhow::Error::from)
                        .map_err(ApiError::from)?;
                    out.remove_worktree = true;
                }
            }
        }
        if out.reason.is_empty() {
            if let Some(branch) = &task.branch {
                let main_branch =
                    git::run_git(&app.repo, &["symbolic-ref", "--quiet", "--short", "HEAD"])
                        .await
                        .ok();
                if main_branch.as_ref() == Some(branch) {
                    out.reason = "branch kept: main checkout is protected".into();
                } else if facts.as_ref().is_some_and(|facts| facts.merged) {
                    out.remove_branch = git::branch_exists(&app.repo, branch).await;
                } else {
                    out.reason = "branch kept: not merged".into();
                }
            }
        }
    }
    if !dry_run {
        if out.remove_worktree
            && let Some(path) = worktree
        {
            if let Err(error) = git::run_git(
                &app.repo,
                &["worktree", "remove", "--", &path.to_string_lossy()],
            )
            .await
            {
                out.remove_worktree = false;
                out.remove_branch = false;
                out.bytes = 0;
                out.reason = format!("warning: settled; couldn't remove the worktree: {error:#}");
            }
        }
        if out.remove_branch
            && let Some(branch) = &task.branch
        {
            if let Err(error) = git::run_git(&app.repo, &["branch", "-d", "--", branch]).await {
                out.remove_branch = false;
                out.reason = format!("warning: settled; couldn't remove the branch: {error:#}");
            }
        }
        let mut summary = Vec::new();
        if out.remove_worktree {
            summary.push("worktree removed".to_string());
        }
        if out.remove_branch {
            summary.push("merged branch deleted".to_string());
        }
        if !out.reason.is_empty() {
            summary.push(out.reason.clone());
        }
        out.reason = summary.join("; ");
        app.with_task(id, |task| {
            task.cleanup = Some(out.reason.clone());
            Ok(())
        })?;
    }
    Ok(out)
}

#[derive(Default, Deserialize)]
pub(super) struct Prune {
    #[serde(default)]
    pub dry_run: bool,
}

pub(super) async fn prune(
    State(app): State<Shared>,
    Json(body): Json<Prune>,
) -> ApiResult<PruneReport> {
    app.require_git()?;
    let mut candidates: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| task.settled && task.workspace.is_none() && task.id != ROOT)
        .map(|task| task.id.clone())
        .collect();
    for task in super::archive::summaries(&app)?
        .iter()
        .filter(|task| task.workspace.is_none() && task.id != ROOT)
    {
        if !candidates.contains(&task.id) {
            candidates.push(task.id.clone());
        }
    }
    let mut tasks = Vec::new();
    for id in candidates {
        let _guard = app.lifecycle(&id).lock_owned().await;
        // Recheck after taking the same lock used by dispatch and unsettle.
        if !app.task(&id)?.settled {
            continue;
        }
        match cleanup_task(&app, &id, body.dry_run).await {
            Ok(outcome) => tasks.push(outcome),
            Err(error) => {
                let task = app.task(&id)?;
                tasks.push(CleanupOutcome {
                    task: id,
                    worktree: task.worktree,
                    branch: task.branch,
                    remove_worktree: false,
                    remove_branch: false,
                    bytes: 0,
                    reason: format!("kept: {}", error.1),
                });
            }
        }
    }
    Ok(Json(PruneReport {
        dry_run: body.dry_run,
        tasks,
    }))
}

async fn restore_worktree(app: &Shared, task: &TaskRecord) -> Result<(), ApiError> {
    let owner = if let Some(owner) = &task.workspace {
        app.task(owner)?
    } else {
        task.clone()
    };
    if let (Some(path), Some(branch)) = (&owner.worktree, &owner.branch)
        && !path.exists()
    {
        let tip = owner
            .report_git
            .as_ref()
            .map(|facts| facts.tip_sha.as_str());
        if !git::branch_exists(&app.repo, branch).await {
            let tip =
                tip.ok_or_else(|| super::conflict("cannot restore branch: no stored tip sha"))?;
            git::run_git(&app.repo, &["branch", "--", branch, tip])
                .await
                .map_err(ApiError::from)?;
        }
        git::create_worktree(&app.repo, branch, path, tip.unwrap_or("HEAD"))
            .await
            .map_err(ApiError::from)?;
    }
    Ok(())
}

async fn check_uncommitted(task: &TaskRecord, force: bool) -> Result<(), SettleError> {
    if !force
        && let Some(worktree) = &task.worktree
        && worktree.exists()
    {
        let count = git::uncommitted_files(worktree)
            .await
            .map_err(ApiError::from)?;
        if count > 0 {
            return Err(SettleError::Uncommitted {
                task: task.id.clone(),
                count,
            });
        }
    }
    Ok(())
}

fn move_specs(
    app: &Shared,
    ids: &[String],
    settled: bool,
) -> Result<Vec<crate::task_specs::SpecMove>, ApiError> {
    use crate::task_specs::{self, SpecMove};
    let mut store = app.store.lock().unwrap();
    let previous: Vec<_> = store
        .tasks
        .iter()
        .filter(|task| ids.contains(&task.id))
        .cloned()
        .collect();
    let mut updated = previous.clone();
    let mut moves = Vec::new();
    for task in &mut updated {
        if settled {
            if !task.spec_archive.is_empty() {
                continue;
            }
            let spec = task.spec_file.clone();
            let Some(spec) = spec else {
                continue;
            };
            if !app
                .repo
                .join(&spec)
                .try_exists()
                .map_err(anyhow::Error::from)
                .map_err(ApiError::from)?
            {
                continue;
            }
            if store
                .tasks
                .iter()
                .any(|other| other.id != task.id && other.spec_file.as_ref() == Some(&spec))
                || moves.iter().any(|entry: &SpecMove| entry.from == spec)
            {
                return Err(super::conflict(format!(
                    "spec {} belongs to another task",
                    spec.display()
                )));
            }
            task.spec_archive = task_specs::archive_plan(&app.repo, &spec, false, &moves)
                .map_err(ApiError::from)?;
            task.spec_file = Some(spec);
            moves.extend(task.spec_archive.clone());
        } else {
            moves.extend(task.spec_archive.iter().rev().map(SpecMove::reversed));
            task.spec_archive.clear();
        }
    }
    if moves.is_empty() {
        return Ok(moves);
    }
    task_specs::apply_moves(&app.repo, &moves).map_err(ApiError::from)?;
    for task in updated {
        if let Some(record) = store.tasks.iter_mut().find(|t| t.id == task.id) {
            *record = task;
        }
    }
    if let Err(error) = save_store(app, &store) {
        let rollback: Vec<_> = moves.iter().rev().map(SpecMove::reversed).collect();
        let result = task_specs::apply_moves(&app.repo, &rollback);
        for task in previous {
            if let Some(record) = store.tasks.iter_mut().find(|t| t.id == task.id) {
                *record = task;
            }
        }
        result.map_err(ApiError::from)?;
        return Err(error);
    }
    Ok(moves)
}

pub(super) async fn settle(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Settle>,
) -> std::result::Result<Json<TaskView>, SettleError> {
    if !app.has_git() {
        return super::folder_workspaces::settle_default(app, id, body).await;
    }
    if id == ROOT {
        return Err(ApiError(StatusCode::BAD_REQUEST, "Default cannot be settled".into()).into());
    }
    if body.settled && app.setups.lock().unwrap().contains_key(&id) {
        check_uncommitted(&app.task(&id)?, body.force).await?;
        app.cancel_setup(&id);
    }
    // Wait for workspace checks before taking a lock used by task commands.
    let _check = app.check_lock(&id).lock_owned().await;
    let lifecycle = app.lifecycle(&id);
    let _guard = lifecycle.lock().await;
    if !body.settled {
        super::archive::restore(&app, &id)?;
    }
    let task = app.task(&id)?;
    if body.settled
        && task.settled
        && !app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .any(|task| task.id == id)
    {
        return Ok(Json(app.view(&task)));
    }
    if task.workspace.as_deref() == Some(ROOT) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Default agents cannot be settled; stop or hibernate them instead".into(),
        )
        .into());
    }
    if body.settled && task.settled {
        // An earlier settle stopped before its archive step; finish only that step.
        let mut ids = vec![id.clone()];
        let guests = app.guests(&id);
        ids.extend(
            app.store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .filter(|guest| guest.settled && guests.contains(&guest.id))
                .map(|guest| guest.id.clone()),
        );
        let view = app.view(&task);
        super::archive::archive_tasks(&app, &ids).await?;
        return Ok(Json(view));
    }
    if !body.settled {
        restore_worktree(&app, &task).await?;
    }
    if body.settled {
        check_uncommitted(&task, body.force).await?;
    }
    // Settling a workspace settles every agent sharing its worktree.
    let mut ids = vec![id.clone()];
    ids.extend(app.guests(&id));
    if body.settled {
        let results = futures_util::future::join_all(ids.iter().map(|task| {
            let app = app.clone();
            let guest = task != &id;
            async move {
                let _guest_guard = if guest {
                    Some(app.lifecycle(task).lock_owned().await)
                } else {
                    None
                };
                stop_task_processes(&app, task).await
            }
        }))
        .await;
        for result in results {
            result?;
        }
    }
    let spec_moves = {
        let app = app.clone();
        let ids = ids.clone();
        let settled = body.settled;
        tokio::task::spawn_blocking(move || move_specs(&app, &ids, settled))
            .await
            .map_err(|error| {
                ApiError::from(anyhow::anyhow!("spec transaction failed: {error}"))
            })??
    };
    let at = body.settled.then(now_ms);
    for task in &ids {
        if body.settled {
            if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(task) {
                queue.clear();
            }
        }
        app.with_task(task, |task| {
            task.settled = body.settled;
            task.settled_at = at;
            if body.settled {
                super::review::archive_on_settle(task);
                if let Some(stage) = &mut task.stage {
                    stage.queued = false;
                }
            }
            if !body.settled {
                task.cleanup = None;
                task.review_fix = Default::default();
            }
            Ok(())
        })?;
    }
    if body.settled {
        let saving = {
            let store = app.store.lock().unwrap();
            save_store_async(&app, &store)?
        };
        saving.await?;
        if let Err(error) = cleanup_task(&app, &id, false).await {
            app.with_task(&id, |task| {
                task.cleanup = Some(format!(
                    "warning: settled; couldn't clean up the worktree: {}",
                    error.1
                ));
                Ok(())
            })?;
        }
    }
    if !spec_moves.is_empty() {
        app.with_task(&id, |task| {
            let mut messages: Vec<_> = task.cleanup.take().into_iter().collect();
            messages.extend(spec_moves.iter().map(crate::task_specs::SpecMove::summary));
            task.cleanup = Some(messages.join("; "));
            Ok(())
        })?;
    }
    if body.settled {
        let _ = super::diffs::get_diff(
            State(app.clone()),
            UrlPath(id.clone()),
            axum::http::HeaderMap::new(),
        )
        .await;
    }
    app.flush_store().await?;
    let view = app.view(&app.task(&id)?);
    if body.settled {
        super::archive::archive_tasks(&app, &ids).await?;
    }
    Ok(Json(view))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn settle_keeps_review_evidence_in_task_detail_show_and_report_without_duplicate_rounds()
    {
        use crate::review::{Criterion, Review, ReviewState, VisualCheck};
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let directory = app.dot.join("reviews/t1/round-2");
        std::fs::create_dir_all(&directory).unwrap();
        let screenshot = directory.join("verified.png");
        let png = include_bytes!("../../app/assets/icon/treadle-256.png");
        std::fs::write(&screenshot, png).unwrap();
        app.with_task("t1", |task| {
            task.acceptance = vec![crate::specs::Acceptance {
                id: "AC1".into(),
                text: "Keeps verdict evidence".into(),
            }];
            task.review = Some(Review {
                reviewer: "r2".into(),
                state: ReviewState::Passed,
                summary: Some(format!(
                    "Verified the fix\nScreenshots:\n- {}",
                    screenshot.display()
                )),
                criteria: vec![Criterion {
                    id: "AC1".into(),
                    pass: true,
                    note: Some("Confirmed".into()),
                }],
                at_steps: 0,
                requested_at: 2,
                finished_at: Some(3),
                pin: Default::default(),
                visual: Some(VisualCheck {
                    directory: directory.clone(),
                    screenshots: vec![screenshot.clone()],
                    captures: Vec::new(),
                    skipped: false,
                    terminal_allowed: false,
                }),
            });
            Ok(())
        })
        .unwrap();
        let before = crate::watch::snapshot(&app.state_view());
        for _ in 0..2 {
            let detail = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: false,
                }),
            )
            .await
            .unwrap()
            .0;
            let shown = crate::client::task_text(&detail);
            assert!(
                detail.review_history.is_empty(),
                "the report must show the current round once"
            );
            assert!(
                shown.contains("Verified the fix")
                    && shown.contains("AC1 [pass]")
                    && shown.contains(&screenshot.display().to_string())
            );
        }
        assert_eq!(app.task("t1").unwrap().review_history.len(), 1);
        let state = app.state_view();
        assert!(state.tasks[0].review_history.is_empty());
        let detail = super::super::views::get_task(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        let round = detail.review.as_ref().unwrap();
        assert_eq!(round.state, ReviewState::Passed);
        assert_eq!(round.criteria[0].note.as_deref(), Some("Confirmed"));
        assert_eq!(
            round.visual.as_ref().unwrap().screenshots,
            vec![screenshot.clone()]
        );
        assert!(
            !screenshot.exists(),
            "settlement moves retained evidence into the archive"
        );
        let _ = super::super::archive::get_task(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert_eq!(std::fs::read(&screenshot).unwrap(), png);
        let events = crate::watch::changes(&before, &crate::watch::snapshot(&state), false);
        let verdict = events.iter().position(|event| {
            matches!(
                event,
                crate::watch::Event::Review {
                    state: ReviewState::Passed,
                    ..
                }
            )
        });
        let settled = events.iter().position(
            |event| matches!(event, crate::watch::Event::Phase { phase, .. } if phase == "settled"),
        );
        // The previous snapshot already included this verdict, so it is not repeated.
        assert!(verdict.is_none() && settled.is_some());
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(saved.tasks.is_empty());
        assert_eq!(
            app.task("t1").unwrap().review_history[0].criteria[0].id,
            "AC1"
        );
    }

    #[tokio::test]
    async fn settle_archives_specs_and_assets_with_guests_collisions_and_durable_undo() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let tasks = app.dot.join("tasks");
        for name in ["owner", "guest", "unrelated"] {
            std::fs::create_dir_all(tasks.join(name)).unwrap();
            std::fs::write(tasks.join(format!("{name}.md")), name).unwrap();
            std::fs::write(tasks.join(name).join("asset.txt"), name).unwrap();
        }
        std::fs::create_dir_all(tasks.join("settled/owner-2")).unwrap();
        std::fs::write(tasks.join("settled/owner.md"), "previous").unwrap();
        std::fs::write(tasks.join("t1.md"), "name match must lose to explicit spec").unwrap();
        {
            let mut store = app.store.lock().unwrap();
            store.tasks[0].spec_file = Some(".treadle/tasks/owner.md".into());
            let owner = store.tasks[0].clone();
            store.tasks.push(TaskRecord {
                id: "t2".into(),
                workspace: Some("t1".into()),
                spec_file: Some(".treadle/tasks/guest.md".into()),
                spec_archive: Vec::new(),
                ..owner
            });
        }
        let result = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap()
        .0;
        let summary = result.cleanup.unwrap();
        for path in [
            "owner-3.md",
            "owner-3/asset.txt",
            "guest.md",
            "guest/asset.txt",
        ] {
            assert!(tasks.join("settled").join(path).is_file(), "missing {path}");
        }
        assert!(summary.contains("owner-3.md") && summary.contains("guest.md"));
        assert!(!tasks.join("owner.md").exists() && !tasks.join("guest").exists());
        assert!(tasks.join("t1.md").is_file() && tasks.join("unrelated/asset.txt").is_file());
        assert_eq!(
            std::fs::read_to_string(tasks.join("settled/owner.md")).unwrap(),
            "previous"
        );
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(
            saved
                .tasks
                .iter()
                .all(|task| task.settled && task.spec_archive.len() == 2)
        );
        *app.store.lock().unwrap() = saved;
        let _ = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap();
        assert!(!tasks.join("settled/owner-4.md").exists());
        std::fs::write(tasks.join("owner.md"), "new file").unwrap();
        assert!(
            settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: false,
                    force: false
                })
            )
            .await
            .is_err()
        );
        assert!(app.task("t1").unwrap().settled);
        assert_eq!(
            std::fs::read_to_string(tasks.join("owner.md")).unwrap(),
            "new file"
        );
        assert!(tasks.join("settled/guest.md").is_file());
        std::fs::remove_file(tasks.join("owner.md")).unwrap();
        let restored = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: false,
                force: false,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(
            restored
                .cleanup
                .unwrap()
                .contains("settled/owner-3.md → .treadle/tasks/owner.md")
        );
        for name in ["owner", "guest"] {
            assert_eq!(
                std::fs::read_to_string(tasks.join(format!("{name}.md"))).unwrap(),
                name
            );
            assert_eq!(
                std::fs::read_to_string(tasks.join(name).join("asset.txt")).unwrap(),
                name
            );
        }
        assert!(
            app.store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .all(|task| !task.settled && task.spec_archive.is_empty())
        );
    }

    #[tokio::test]
    async fn settle_rolls_back_spec_moves_if_the_board_cannot_be_saved() {
        use super::super::test_support::git_workspace_named;
        let dir = TestDir::new();
        let mut app = git_workspace_named(&dir, "recorded").await;
        std::fs::create_dir_all(app.dot.join("tasks/recorded")).unwrap();
        std::fs::write(app.dot.join("tasks/recorded.md"), "recorded").unwrap();
        std::fs::write(app.dot.join("tasks/recorded/asset"), "asset").unwrap();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("missing/state.json");
        assert!(
            settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: false
                })
            )
            .await
            .is_err()
        );
        assert!(app.dot.join("tasks/recorded.md").is_file());
        assert!(app.dot.join("tasks/recorded/asset").is_file());
        assert!(!app.task("t1").unwrap().settled);
        assert!(app.task("t1").unwrap().spec_archive.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn settle_refuses_symlinked_assets_and_archive_destinations_before_moving_specs() {
        use super::super::test_support::git_workspace_named;
        use std::os::unix::fs::symlink;
        for target in ["recorded", "settled"] {
            let dir = TestDir::new();
            let app = git_workspace_named(&dir, "recorded").await;
            let outside = TestDir::new();
            std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
            std::fs::write(app.dot.join("tasks/recorded.md"), "recorded").unwrap();
            std::fs::write(outside.0.join("untouched"), "outside").unwrap();
            symlink(&outside.0, app.dot.join("tasks").join(target)).unwrap();
            assert!(
                settle(
                    State(app.clone()),
                    UrlPath("t1".into()),
                    Json(Settle {
                        settled: true,
                        force: true
                    })
                )
                .await
                .is_err()
            );
            assert!(app.dot.join("tasks/recorded.md").is_file());
            assert!(!app.task("t1").unwrap().settled);
            assert_eq!(
                std::fs::read_to_string(outside.0.join("untouched")).unwrap(),
                "outside"
            );
        }
    }

    #[tokio::test]
    async fn archiving_a_draft_spec_moves_it_and_drops_the_unstarted_task() {
        use axum::{
            Json,
            extract::{Path as UrlPath, State},
        };
        let (_dir, app, id, _) = spec_inbox_fixture("codex").await;
        let Json(result) = super::archive_spec(State(app.clone()), UrlPath(id.clone()))
            .await
            .unwrap();
        assert!(!result["moved"].as_array().unwrap().is_empty(), "{result}");
        assert!(!app.dot.join("tasks/proposal.md").exists());
        assert!(app.task(&id).is_err(), "the draft is gone at once");
        super::TaskSpecSync::default().refresh(&app).await;
        assert!(
            app.store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .all(|task| task.branch.as_deref() != Some("treadle/proposal")),
            "an archived spec is not imported again"
        );
        assert_eq!(
            super::archive_spec(State(app.clone()), UrlPath("t1".into()))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::CONFLICT,
            "a dispatched task keeps its spec"
        );
    }

    async fn spec_inbox_fixture(profile: &str) -> (TestDir, super::Shared, String, String) {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            Ok(())
        })
        .unwrap();
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        let original = format!(
            "---\r\nid: proposal\r\ntype: task-spec\r\ntitle: Proposed work\r\nparent: core\r\nprofile: {profile}\r\nstatus: draft  # approval\r\n---\r\n\r\n## Request\r\nKeep status: draft in the body.\r\n## Steps\r\n1. Implement\r\n## Acceptance\r\n- AC1: Works\r\n"
        );
        std::fs::write(app.dot.join("tasks/proposal.md"), &original).unwrap();
        super::TaskSpecSync::default().refresh(&app).await;
        let id = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| task.branch.as_deref() == Some("treadle/proposal"))
            .unwrap()
            .id
            .clone();
        (dir, app, id, original)
    }

    #[tokio::test]
    async fn approval_with_unfinished_inputs_stays_active_without_dispatching() {
        use axum::extract::{Path as UrlPath, State};
        let (_dir, app, id, original) = spec_inbox_fixture("unknown-profile").await;
        let upstream = "---\nid: upstream\ntype: task-spec\ntitle: Upstream\nparent: core\nstatus: active\n---\n";
        std::fs::write(app.dot.join("tasks/upstream.md"), upstream).unwrap();
        app.with_task("t1", |task| {
            task.spec_inputs.id = "upstream".into();
            task.label = Some("B3".into());
            Ok(())
        })
        .unwrap();
        std::fs::write(
            app.dot.join("tasks/proposal.md"),
            original.replace("parent: core", "parent: core\r\nafter: [upstream]"),
        )
        .unwrap();
        let view = super::approve_spec(
            State(app.clone()),
            UrlPath(id.clone()),
            Some(axum::Json(super::SpecApproval {
                sender: Some("root".into()),
            })),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(
            view.input_state,
            crate::model::SpecInputState::Waiting { name: "B3".into() }
        );
        assert_eq!(view.input_task_ids, ["t1"]);
        let task = app.task(&id).unwrap();
        assert!(task.dispatched_at.is_none() && task.worktree.is_none());
        assert!(task.spec_inputs.approved);
        assert_eq!(task.lead.as_deref(), Some("root"));
        assert!(
            std::fs::read_to_string(app.dot.join("tasks/proposal.md"))
                .unwrap()
                .contains("status: active")
        );
    }

    #[tokio::test]
    async fn task_spec_reads_follow_settlement_through_archive_restore_and_undo() {
        use super::super::{archive, test_support::git_workspace_named, views::get_task_spec};
        let dir = TestDir::new();
        let app = git_workspace_named(&dir, "recorded").await;
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        let path = ".treadle/tasks/recorded.md";
        let archived_path = ".treadle/tasks/settled/recorded-2.md";
        let body = "## Request\nKeep the settled spec readable.\n## Steps\n1. Implement\n";
        let original = format!(
            "---\nid: recorded\ntype: task-spec\ntitle: Recorded work\nparent: core\nstatus: active\n---\n\n{body}"
        );
        std::fs::create_dir_all(app.dot.join("tasks/settled")).unwrap();
        std::fs::write(app.repo.join(path), &original).unwrap();
        std::fs::write(app.dot.join("tasks/settled/recorded.md"), "previous").unwrap();

        settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap();
        assert!(app.store.lock().unwrap().tasks.is_empty());
        assert!(!app.repo.join(path).exists());
        let archived = archive::record(&app.dot, "t1").unwrap().unwrap();
        assert_eq!(
            archived.spec_file.as_deref(),
            Some(std::path::Path::new(path))
        );
        assert_eq!(
            archived.spec_archive[0].to,
            std::path::Path::new(archived_path)
        );
        let Json(document) = get_task_spec(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert_eq!(document.path, archived_path);
        assert_eq!(document.id, "recorded");
        assert_eq!(document.title, "Recorded work");
        assert_eq!(document.status, "active");
        assert_eq!(document.body, body);

        archive::restore(&app, "t1").unwrap();
        assert!(app.store.lock().unwrap().tasks[0].settled);
        let Json(document) = get_task_spec(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert_eq!(document.path, archived_path);
        assert_eq!(document.body, body);

        settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: false,
                force: false,
            }),
        )
        .await
        .unwrap();
        assert!(app.task("t1").unwrap().spec_archive.is_empty());
        assert!(!app.repo.join(archived_path).exists());
        let Json(document) = get_task_spec(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert_eq!(document.path, path);
        assert_eq!(document.body, body);
        assert_eq!(
            std::fs::read_to_string(app.repo.join(path)).unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn task_spec_reads_follow_only_the_matching_move_including_superseded_specs() {
        use super::super::views::get_task_spec;
        use crate::task_specs::{SpecMove, apply_moves, archive_plan};
        let (_dir, app, id, original) = spec_inbox_fixture("codex").await;
        app.with_task(&id, |task| {
            task.spec_archive = vec![SpecMove {
                from: ".treadle/tasks/other.md".into(),
                to: ".treadle/tasks/superseded/other.md".into(),
            }];
            Ok(())
        })
        .unwrap();
        let Json(before) = get_task_spec(State(app.clone()), UrlPath(id.clone()))
            .await
            .unwrap();
        assert_eq!(before.path, ".treadle/tasks/proposal.md");

        let moves = archive_plan(&app.repo, std::path::Path::new(&before.path), true, &[]).unwrap();
        apply_moves(&app.repo, &moves).unwrap();
        app.with_task(&id, |task| {
            task.spec_archive.extend(moves);
            Ok(())
        })
        .unwrap();
        std::fs::write(
            app.repo.join(&before.path),
            original.replace("Proposed", "Replacement"),
        )
        .unwrap();
        let Json(document) = get_task_spec(State(app.clone()), UrlPath(id.clone()))
            .await
            .unwrap();
        assert_eq!(document.path, ".treadle/tasks/superseded/proposal.md");
        assert_eq!(document.title, before.title);
        assert_eq!(document.body, before.body);

        std::fs::remove_file(app.repo.join(&document.path)).unwrap();
        let error = get_task_spec(State(app.clone()), UrlPath(id.clone()))
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::NOT_FOUND);
        assert_eq!(error.1, "task spec not found");
        app.with_task(&id, |task| {
            task.spec_file = None;
            Ok(())
        })
        .unwrap();
        let error = get_task_spec(State(app), UrlPath(id)).await.unwrap_err();
        assert_eq!(error.0, StatusCode::NOT_FOUND);
        assert_eq!(error.1, "task spec not found");
    }

    #[tokio::test]
    async fn task_spec_endpoints_read_the_main_file_and_approve_using_its_profile() {
        use axum::http::StatusCode;
        use axum::{
            Json,
            extract::{Path as UrlPath, State},
        };
        let (_dir, app, id, original) = spec_inbox_fixture("spec-shell").await;
        let mut config = crate::config::Config::default();
        let mut profile = config.profiles["codex"].clone();
        profile.agent = crate::model::Agent::Shell;
        profile.args = vec!["-c".into(), "exit 0".into()];
        config.profiles.insert("spec-shell".into(), profile);
        config.write_atomic(&app.config_file).unwrap();
        let Json(document) =
            super::super::views::get_task_spec(State(app.clone()), UrlPath(id.clone()))
                .await
                .unwrap();
        assert_eq!(document.id, "proposal");
        assert_eq!(document.title, "Proposed work");
        assert_eq!(document.status, "draft");
        assert_eq!(document.path, ".treadle/tasks/proposal.md");
        assert!(document.body.starts_with("## Request\r\n"));
        assert!(document.body.contains("Keep status: draft in the body."));
        let path = app.dot.join("tasks/proposal.md");
        let expected =
            original.replacen("status: draft  # approval", "status: active  # approval", 1);
        app.with_task(&id, |task| {
            task.spec = None;
            Ok(())
        })
        .unwrap();
        let Json(view) = super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
            .await
            .unwrap();
        assert!(view.dispatched_at.is_some());
        assert_eq!(view.profile.as_deref(), Some("spec-shell"));
        assert_eq!(
            serde_json::to_value(&view).unwrap()["spec_file"],
            ".treadle/tasks/proposal.md"
        );
        assert_eq!(std::fs::read(&path).unwrap(), expected.as_bytes());
        assert_eq!(
            super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::CONFLICT
        );
        if let Some(term) = app.term(&id) {
            term.kill_and_wait().await;
        }
        app.with_task("t1", |task| {
            task.spec_file = None;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            super::super::views::get_task_spec(State(app.clone()), UrlPath("t1".into()))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            super::super::views::get_task_spec(State(app.clone()), UrlPath("missing".into()))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            super::super::views::get_task_spec(State(app.clone()), UrlPath(id))
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn task_spec_approval_rolls_back_rejections_and_validates_before_writing() {
        use axum::extract::{Path as UrlPath, State};
        use axum::http::StatusCode;
        let (_dir, app, id, original) = spec_inbox_fixture("unknown-profile").await;
        let path = app.dot.join("tasks/proposal.md");
        let error = super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
            .await
            .err()
            .unwrap();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert!(error.1.contains("unknown profile"));
        assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
        assert!(app.task(&id).unwrap().dispatched_at.is_none());
        let active = original.replacen("status: draft", "status: active", 1);
        std::fs::write(&path, &active).unwrap();
        assert_eq!(
            super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(std::fs::read(&path).unwrap(), active.as_bytes());
        let invalid = original.replace("1. Implement", "not a step");
        std::fs::write(&path, &invalid).unwrap();
        assert_eq!(
            super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(std::fs::read(&path).unwrap(), invalid.as_bytes());
        std::fs::write(&path, &original).unwrap();
        app.with_task(&id, |task| {
            task.settled = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::CONFLICT
        );
        assert_eq!(std::fs::read(&path).unwrap(), original.as_bytes());
        app.with_task(&id, |task| {
            task.settled = false;
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
        app.with_task(&id, |task| {
            task.spec_file = None;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            super::approve_spec(State(app.clone()), UrlPath(id), None)
                .await
                .err()
                .unwrap()
                .0,
            StatusCode::NOT_FOUND
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn task_spec_approval_succeeds_when_dispatch_is_queued() {
        use axum::extract::{Path as UrlPath, State};
        use std::os::unix::fs::PermissionsExt;
        let (_dir, mut app, id, original) = spec_inbox_fixture("claude").await;
        let inner = std::sync::Arc::get_mut(&mut app).unwrap();
        inner.exe = inner.dot.join("treadle");
        let stub = inner.dot.join("claude");
        std::fs::write(&stub, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
        std::fs::set_permissions(stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = crate::config::Config::default();
        config.max_workers = 1;
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.agent = Some(crate::model::Agent::Codex);
            Ok(())
        })
        .unwrap();
        let holder = super::super::test_support::test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert("t1".into(), holder.clone());
        let view = super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
            .await
            .unwrap()
            .0;
        assert_eq!(
            view.starting_reason.as_deref(),
            Some(super::super::dispatch::WAITING_FOR_SLOT)
        );
        assert!(app.task(&id).unwrap().run.queued_dispatch.is_some());
        assert!(app.term(&id).is_none());
        let repeated = super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
            .await
            .unwrap()
            .0;
        assert_eq!(repeated.starting_reason, view.starting_reason);
        assert_eq!(
            std::fs::read(app.dot.join("tasks/proposal.md")).unwrap(),
            original
                .replacen("status: draft", "status: active", 1)
                .as_bytes()
        );
        holder.kill_and_wait().await;
    }

    #[tokio::test]
    async fn approval_waits_for_the_same_task_lock_as_dispatch() {
        use axum::extract::{Path as UrlPath, State};
        let (_dir, app, id, original) = spec_inbox_fixture("unknown-profile").await;
        let held = app.lifecycle(&id).lock_owned().await;
        let worker_app = app.clone();
        let request =
            tokio::spawn(
                async move { super::approve_spec(State(worker_app), UrlPath(id), None).await },
            );
        tokio::task::yield_now().await;
        assert!(!request.is_finished());
        assert_eq!(
            std::fs::read(app.dot.join("tasks/proposal.md")).unwrap(),
            original.as_bytes()
        );
        drop(held);
        assert!(request.await.unwrap().is_err());
        assert_eq!(
            std::fs::read(app.dot.join("tasks/proposal.md")).unwrap(),
            original.as_bytes()
        );
    }

    #[tokio::test]
    async fn inbox_specs_follow_files_until_dispatch_and_survive_restart() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            Ok(())
        })
        .unwrap();
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        let inbox = app.dot.join("tasks");
        std::fs::create_dir_all(inbox.join("later")).unwrap();
        let original = "---\nid: idea\ntype: task-spec\ntitle: First\nparent: core\nprofile: missing-profile\nstatus: draft\n---\n## Request\nFirst request\n## Acceptance\n- AC1: First criterion\n## Steps\n1. First step\n";
        std::fs::write(inbox.join("idea.md"), original).unwrap();
        std::fs::write(inbox.join("later/hidden.md"), original).unwrap();
        std::fs::write(inbox.join("invalid.md"), "broken").unwrap();
        std::fs::write(
            inbox.join("invalid-plan.md"),
            original.replace("status: draft", "status: draft\napprove-plan: yes"),
        )
        .unwrap();
        let mut sync = super::TaskSpecSync::default();
        sync.refresh(&app).await;
        let task = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| task.branch.as_deref() == Some("treadle/idea"))
            .cloned()
            .unwrap();
        assert_eq!(task.branch.as_deref(), Some("treadle/idea"));
        assert_eq!(task.profile.as_deref(), Some("missing-profile"));
        assert!(task.dispatched_at.is_none() && task.worktree.is_none() && task.agent.is_none());
        assert_eq!(sync.rejected.len(), 2);
        assert!(!app.store.lock().unwrap().tasks.iter().any(|task| {
            task.spec_file.as_deref()
                == Some(std::path::Path::new(".treadle/tasks/invalid-plan.md"))
        }));
        let count = app.store.lock().unwrap().tasks.len();
        sync.refresh(&app).await;
        assert_eq!(app.store.lock().unwrap().tasks.len(), count);
        super::TaskSpecSync::default().refresh(&app).await;
        assert_eq!(app.store.lock().unwrap().tasks.len(), count);
        std::fs::write(
            app.repo.join("OTHER.md"),
            "---\nid: other\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        std::fs::write(
            inbox.join("idea.md"),
            original
                .replace("First", "Second")
                .replace("parent: core", "parent: other")
                .replace("missing-profile", "another-profile"),
        )
        .unwrap();
        sync.refresh(&app).await;
        let updated = app.task(&task.id).unwrap();
        assert_eq!(updated.title, "Second");
        assert_eq!(updated.module, "other");
        assert_eq!(updated.profile.as_deref(), Some("another-profile"));
        assert!(updated.prompt.contains("Second request"));
        assert_eq!(updated.acceptance[0].text, "Second criterion");
        assert_eq!(updated.steps[0].title, "Second step");
        let valid_inputs = original.replace("status: draft", "status: active\nafter: []");
        std::fs::write(inbox.join("idea.md"), &valid_inputs).unwrap();
        sync.refresh(&app).await;
        let inputs = app.task(&task.id).unwrap().spec_inputs;
        assert!(inputs.approved);
        assert_eq!(inputs.id, "idea");
        let invalid_inputs = valid_inputs.replace("after: []", "after: [missing]");
        std::fs::write(inbox.join("idea.md"), invalid_inputs).unwrap();
        sync.refresh(&app).await;
        assert_eq!(
            app.task(&task.id).unwrap().spec_inputs.revision,
            inputs.revision
        );
        // Restore the other fields before testing the frozen dispatched record.
        std::fs::write(
            inbox.join("idea.md"),
            original
                .replace("First", "Second")
                .replace("parent: core", "parent: other")
                .replace("missing-profile", "another-profile"),
        )
        .unwrap();
        sync.refresh(&app).await;
        std::fs::write(inbox.join("idea.md"), "invalid edit").unwrap();
        sync.refresh(&app).await;
        assert_eq!(app.task(&task.id).unwrap().title, "Second");
        std::fs::write(inbox.join("idea.md"), original).unwrap();
        app.with_task(&task.id, |task| {
            task.dispatched_at = Some(crate::model::now_ms());
            Ok(())
        })
        .unwrap();
        sync.refresh(&app).await;
        assert_eq!(app.task(&task.id).unwrap().title, "Second");
        std::fs::remove_file(inbox.join("idea.md")).unwrap();
        sync.refresh(&app).await;
        assert!(app.task(&task.id).is_ok());
        std::fs::write(inbox.join("removable.md"), original).unwrap();
        sync.refresh(&app).await;
        let removable = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| task.branch.as_deref() == Some("treadle/removable"))
            .cloned()
            .unwrap();
        std::fs::rename(inbox.join("removable.md"), inbox.join("later/removable.md")).unwrap();
        sync.refresh(&app).await;
        assert!(app.task(&removable.id).is_err());
        std::fs::write(inbox.join("deleted.md"), original).unwrap();
        sync.refresh(&app).await;
        let deleted = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| task.branch.as_deref() == Some("treadle/deleted"))
            .cloned()
            .unwrap();
        std::fs::remove_file(inbox.join("deleted.md")).unwrap();
        sync.refresh(&app).await;
        assert!(app.task(&deleted.id).is_err());
    }

    #[tokio::test]
    async fn rejected_inbox_names_are_not_retried_until_the_file_changes() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            Ok(())
        })
        .unwrap();
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        let text =
            "---\nid: clash\ntype: task-spec\ntitle: Clash\nparent: core\nstatus: draft\n---\n";
        std::fs::write(app.dot.join("tasks/clash.md"), text).unwrap();
        app.with_task("t1", |task| {
            task.branch = Some("treadle/clash".into());
            Ok(())
        })
        .unwrap();
        let mut sync = super::TaskSpecSync::default();
        sync.refresh(&app).await;
        assert_eq!(sync.rejected.len(), 1);
        app.with_task("t1", |task| {
            task.branch = None;
            Ok(())
        })
        .unwrap();
        sync.refresh(&app).await;
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
        std::fs::write(app.dot.join("tasks/clash.md"), format!("{text}\n")).unwrap();
        sync.refresh(&app).await;
        assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
    }

    #[tokio::test]
    async fn approval_resolves_request_then_spec_then_profile_then_project() {
        use crate::config::PlanApproval::{Inherit, Off, On};
        let app = super::super::test_support::app();
        let mut config = crate::config::Config::default();
        for project in [false, true] {
            config.requests.approve_plan = project;
            for profile in [Inherit, On, Off] {
                config.profiles.get_mut("codex").unwrap().approve_plan = profile;
                for spec in [Inherit, On, Off] {
                    for requested in [None, Some(true), Some(false)] {
                        let inherited = match profile {
                            Inherit => project,
                            On => true,
                            Off => false,
                        };
                        let expected = requested.unwrap_or(match spec {
                            Inherit => inherited,
                            On => true,
                            Off => false,
                        });
                        assert_eq!(
                            super::spec_plan_required(
                                &app,
                                &config,
                                requested,
                                spec,
                                Some("codex")
                            ),
                            expected,
                            "request={requested:?}, spec={spec:?}, profile={profile:?}, project={project}"
                        );
                    }
                }
            }
            assert_eq!(
                super::spec_plan_required(&app, &config, None, Inherit, None),
                project
            );
            assert_eq!(
                super::spec_plan_required(&app, &config, None, Inherit, Some("unavailable")),
                project
            );
        }
        let mut native = config.profiles["codex"].clone();
        native.approve_plan = On;
        app.native_profiles
            .lock()
            .unwrap()
            .insert("codex:native-plan".into(), native);
        config.requests.approve_plan = false;
        assert!(super::spec_plan_required(
            &app,
            &config,
            None,
            Inherit,
            Some("codex:native-plan")
        ));
    }

    #[tokio::test]
    async fn spec_plan_gate_follows_metadata_and_config_until_dispatch() {
        let (_dir, app, id, original) = spec_inbox_fixture("codex").await;
        let path = app.dot.join("tasks/proposal.md");
        let mut sync = super::TaskSpecSync::default();
        let mut config = app.reload_config();
        assert!(!app.task(&id).unwrap().plan.required);
        for (value, expected) in [("on", true), ("off", false), ("inherit", true)] {
            config.requests.approve_plan = true;
            config.write_atomic(&app.config_file).unwrap();
            std::fs::write(
                &path,
                original.replace(
                    "parent: core",
                    &format!("parent: core\r\napprove-plan: {value}"),
                ),
            )
            .unwrap();
            sync.refresh(&app).await;
            let view = super::super::views::get_task(State(app.clone()), UrlPath(id.clone()))
                .await
                .unwrap()
                .0;
            assert_eq!(view.plan.required, expected);
            assert_eq!(view.status, crate::model::TaskStatus::Draft);
            assert_eq!(view.phase, "draft");
            assert_eq!(view.workspace_status.key, "draft");
            assert!(view.workspace_status.needs.is_none());
            assert!(view.need_id.is_none());
            assert_eq!(view.plan.state, crate::model::PlanState::Planning);
        }
        config.requests.approve_plan = false;
        config.write_atomic(&app.config_file).unwrap();
        sync.refresh(&app).await;
        assert!(!app.task(&id).unwrap().plan.required);
        config.profiles.get_mut("codex").unwrap().approve_plan = crate::config::PlanApproval::On;
        config.write_atomic(&app.config_file).unwrap();
        sync.refresh(&app).await;
        assert!(app.task(&id).unwrap().plan.required);
        app.with_task(&id, |task| {
            task.dispatched_at = Some(1);
            task.plan.state = crate::model::PlanState::Pending;
            Ok(())
        })
        .unwrap();
        std::fs::write(
            &path,
            original.replace("parent: core", "parent: core\r\napprove-plan: off"),
        )
        .unwrap();
        sync.refresh(&app).await;
        let frozen = app.task(&id).unwrap();
        assert!(frozen.plan.required);
        assert_eq!(frozen.plan.state, crate::model::PlanState::Pending);
    }

    #[tokio::test]
    async fn spec_plan_gates_dispatch_and_spec_approval_until_plan_approval() {
        use super::super::{dispatch, plans, views};
        use crate::model::{PlanState, StepStatus};
        for approve_spec in [false, true] {
            for steps in [false, true] {
                let (_dir, app, _, original) = spec_inbox_fixture("spec-shell").await;
                let mut config = app.reload_config();
                let mut profile = config.profiles["codex"].clone();
                profile.agent = crate::model::Agent::Shell;
                profile.args = vec!["-c".into(), "exit 0".into()];
                profile.approve_plan = crate::config::PlanApproval::Off;
                config.profiles.insert("spec-shell".into(), profile);
                config.write_atomic(&app.config_file).unwrap();
                let mut text = original
                    .replace("id: proposal", "id: gated")
                    .replace("parent: core", "parent: core\r\napprove-plan: on");
                if !approve_spec {
                    text = text.replace("status: draft", "status: active");
                }
                if !steps {
                    text = text.replace("## Steps\r\n1. Implement\r\n", "");
                }
                let path = app.dot.join("tasks/gated.md");
                std::fs::write(&path, text).unwrap();
                let body = serde_json::from_value(
                    serde_json::json!({"spec_file": ".treadle/tasks/gated.md"}),
                )
                .unwrap();
                let draft = super::create_task(State(app.clone()), Json(body))
                    .await
                    .unwrap()
                    .0;
                let id = draft.id;
                let view = views::get_task(State(app.clone()), UrlPath(id.clone()))
                    .await
                    .unwrap()
                    .0;
                assert!(view.plan.required);
                assert_eq!(view.phase, "draft");
                let view = if approve_spec {
                    super::approve_spec(State(app.clone()), UrlPath(id.clone()), None)
                        .await
                        .unwrap()
                        .0
                } else {
                    let body = serde_json::from_value(serde_json::json!({})).unwrap();
                    dispatch::dispatch(State(app.clone()), UrlPath(id.clone()), Json(body))
                        .await
                        .unwrap()
                        .0
                };
                assert!(view.plan.required);
                let brief = std::fs::read_to_string(
                    view.worktree.as_ref().unwrap().join(".treadle/TASK.md"),
                )
                .unwrap();
                assert!(brief.contains("plan ready` and stop"));
                if !steps {
                    assert!(
                        plans::ready(State(app.clone()), UrlPath(id.clone()))
                            .await
                            .is_err()
                    );
                    super::add_step(
                        State(app.clone()),
                        UrlPath(id.clone()),
                        Json(
                            serde_json::from_value(serde_json::json!({"title":"Implement"}))
                                .unwrap(),
                        ),
                    )
                    .await
                    .unwrap();
                }
                let start = || {
                    Json(
                        serde_json::from_value(serde_json::json!({"status":"in_progress"}))
                            .unwrap(),
                    )
                };
                let error = super::update_step(
                    State(app.clone()),
                    UrlPath((id.clone(), "1".into())),
                    start(),
                )
                .await
                .err()
                .unwrap();
                assert_eq!(error.0, StatusCode::CONFLICT);
                let pending = plans::ready(State(app.clone()), UrlPath(id.clone()))
                    .await
                    .unwrap()
                    .0;
                assert_eq!(pending.phase, "plan_pending");
                assert_eq!(pending.plan.state, PlanState::Pending);
                assert_eq!(
                    super::update_step(
                        State(app.clone()),
                        UrlPath((id.clone(), "1".into())),
                        start()
                    )
                    .await
                    .err()
                    .unwrap()
                    .0,
                    StatusCode::CONFLICT
                );
                if let Some(term) = app.term(&id) {
                    term.kill_and_wait().await;
                }
                let frozen = app.task(&id).unwrap().plan;
                std::fs::remove_file(&path).unwrap();
                config.requests.approve_plan = false;
                config.write_atomic(&app.config_file).unwrap();
                let body = serde_json::from_value(serde_json::json!({"fresh": true})).unwrap();
                let redispatched =
                    dispatch::dispatch(State(app.clone()), UrlPath(id.clone()), Json(body))
                        .await
                        .unwrap()
                        .0;
                assert!(redispatched.plan.required);
                assert_eq!(redispatched.plan.state, PlanState::Pending);
                assert_eq!(redispatched.plan.documents, frozen.documents);
                let approved = plans::approve(State(app.clone()), UrlPath(id.clone()))
                    .await
                    .unwrap()
                    .0;
                assert_eq!(approved.plan.state, PlanState::Approved);
                let started = super::update_step(
                    State(app.clone()),
                    UrlPath((id.clone(), "1".into())),
                    start(),
                )
                .await
                .unwrap()
                .0;
                assert_eq!(started.status, StepStatus::InProgress);
                if let Some(term) = app.term(&id) {
                    term.kill_and_wait().await;
                }
                let body = serde_json::from_value(serde_json::json!({"fresh": true})).unwrap();
                let redispatched =
                    dispatch::dispatch(State(app.clone()), UrlPath(id.clone()), Json(body))
                        .await
                        .unwrap()
                        .0;
                assert!(redispatched.plan.required);
                assert_eq!(redispatched.plan.state, PlanState::Approved);
                assert_eq!(redispatched.steps[0].status, StepStatus::InProgress);
                if let Some(term) = app.term(&id) {
                    term.kill_and_wait().await;
                }
            }
        }
    }

    #[tokio::test]
    async fn first_spec_dispatch_resolves_the_effective_profile_and_keeps_request_overrides() {
        use super::super::dispatch;
        for requested in [None, Some(true), Some(false)] {
            let (_dir, app, id, original) = spec_inbox_fixture("spec-shell").await;
            let mut config = app.reload_config();
            let mut profile = config.profiles["codex"].clone();
            profile.agent = crate::model::Agent::Shell;
            profile.args = vec!["-c".into(), "exit 0".into()];
            profile.approve_plan = crate::config::PlanApproval::Off;
            config.profiles.insert("spec-shell".into(), profile.clone());
            profile.approve_plan = crate::config::PlanApproval::On;
            config.profiles.insert("override-shell".into(), profile);
            config.write_atomic(&app.config_file).unwrap();
            std::fs::write(
                app.dot.join("tasks/proposal.md"),
                original.replace("status: draft", "status: active"),
            )
            .unwrap();
            let body = serde_json::from_value(serde_json::json!({"spec_file": ".treadle/tasks/proposal.md", "approve_plan": requested})).unwrap();
            let draft = super::create_task(State(app.clone()), Json(body))
                .await
                .unwrap()
                .0;
            assert_eq!(draft.id, id);
            assert_eq!(draft.plan.required, requested.unwrap_or(false));
            super::TaskSpecSync::default().refresh(&app).await;
            let body =
                serde_json::from_value(serde_json::json!({"profile": "override-shell"})).unwrap();
            let dispatched =
                dispatch::dispatch(State(app.clone()), UrlPath(id.clone()), Json(body))
                    .await
                    .unwrap()
                    .0;
            assert_eq!(dispatched.profile.as_deref(), Some("override-shell"));
            assert_eq!(dispatched.plan.required, requested.unwrap_or(true));
            if let Some(term) = app.term(&id) {
                term.kill_and_wait().await;
            }
            let frozen = app.task(&id).unwrap().plan;
            config.requests.approve_plan = true;
            config.write_atomic(&app.config_file).unwrap();
            let body =
                serde_json::from_value(serde_json::json!({"profile": "spec-shell", "fresh": true}))
                    .unwrap();
            let redispatched =
                dispatch::dispatch(State(app.clone()), UrlPath(id.clone()), Json(body))
                    .await
                    .unwrap()
                    .0;
            assert_eq!(redispatched.plan.required, frozen.required);
            assert_eq!(redispatched.plan.state, frozen.state);
            if let Some(term) = app.term(&id) {
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn task_plan_request_override_updates_an_auto_imported_task_and_persists() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        std::fs::write(app.dot.join("tasks/approval.md"), "---\nid: approval\ntype: task-spec\ntitle: Approval\nparent: core\nstatus: draft\napprove-plan: on\n---\n## Steps\n1. Implement\n").unwrap();
        let mut sync = super::TaskSpecSync::default();
        sync.refresh(&app).await;
        let count = app.store.lock().unwrap().tasks.len();
        assert!(
            app.store
                .lock()
                .unwrap()
                .tasks
                .last()
                .unwrap()
                .plan
                .required
        );
        for required in [false, true] {
            let body = serde_json::from_value(serde_json::json!({"spec_file": ".treadle/tasks/approval.md", "approve_plan": required})).unwrap();
            let view = super::create_task(State(app.clone()), Json(body))
                .await
                .unwrap()
                .0;
            assert_eq!(app.store.lock().unwrap().tasks.len(), count);
            assert_eq!(view.plan.required, required);
            sync.refresh(&app).await;
            let saved = app.task(&view.id).unwrap();
            assert_eq!(saved.approve_plan, Some(required));
            assert_eq!(saved.plan.required, required);
            let body = serde_json::from_value(
                serde_json::json!({"spec_file": ".treadle/tasks/approval.md"}),
            )
            .unwrap();
            assert_eq!(
                super::create_task_record(&app, body, false)
                    .unwrap()
                    .0
                    .plan
                    .required,
                required
            );
            let store: Store =
                serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
            let restored = store.tasks.iter().find(|task| task.id == view.id).unwrap();
            assert_eq!(restored.approve_plan, Some(required));
            assert_eq!(restored.plan.required, required);
        }
    }

    #[tokio::test]
    async fn inferred_spec_update_preserves_spec_plan_approval() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        *app.specs.lock().unwrap() = crate::specs::scan(&app.repo);
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        std::fs::write(
            app.dot.join("tasks/inferred-gate.md"),
            "---\nid: inferred-gate\ntype: task-spec\ntitle: Inferred gate\nparent: core\nstatus: draft\napprove-plan: on\n---\n## Steps\n1. Implement\n",
        )
        .unwrap();
        let mut sync = super::TaskSpecSync::default();
        sync.refresh(&app).await;
        let original = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| {
                task.spec_file.as_deref()
                    == Some(std::path::Path::new(".treadle/tasks/inferred-gate.md"))
            })
            .unwrap()
            .clone();
        assert!(original.plan.required);
        assert_eq!(original.approve_plan, None);
        let body = serde_json::from_value(serde_json::json!({
            "title": "Inferred gate",
            "module": "core",
            "name": "inferred-gate",
            "owns": ["src/a.rs"],
        }))
        .unwrap();
        let updated = super::create_task(State(app.clone()), Json(body))
            .await
            .unwrap()
            .0;
        assert_eq!(updated.id, original.id);
        assert!(updated.plan.required);
        assert_eq!(app.task(&original.id).unwrap().owns, vec!["src/a.rs"]);
    }

    #[tokio::test]
    async fn non_spec_tasks_only_gate_explicit_requests_and_manual_tasks_stay_ungated() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.requests.approve_plan = true;
        config.write_atomic(&app.config_file).unwrap();
        for manual in [false, true] {
            for requested in [None, Some(true), Some(false)] {
                let body = serde_json::from_value(serde_json::json!({"title": "Request", "module": "core", "approve_plan": requested})).unwrap();
                let view = super::create_task_record(&app, body, manual).unwrap().0;
                assert_eq!(view.plan.required, !manual && requested.unwrap_or(false));
                assert_eq!(app.task(&view.id).unwrap().approve_plan, requested);
            }
        }
    }

    #[tokio::test]
    async fn task_specs_are_inferred_overridden_and_persisted() {
        use super::super::test_support::git_workspace;
        use super::{CreateTask, create_task_record};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: manual\ntype: module-design\n---\n",
        )
        .unwrap();
        for name in ["inferred", "override", "selected"] {
            std::fs::write(app.dot.join(format!("tasks/{name}.md")), format!("---\nid: {name}\ntype: task-spec\ntitle: {name}\nparent: manual\nstatus: draft\n---\n")).unwrap();
        }
        for (name, explicit, expected) in [
            ("inferred", None, Some(".treadle/tasks/inferred.md")),
            (
                "override",
                Some(".treadle/tasks/selected.md"),
                Some(".treadle/tasks/selected.md"),
            ),
            ("no-spec", None, None),
        ] {
            let body: CreateTask = serde_json::from_value(serde_json::json!({
                "name": name, "title": name, "module": "manual", "spec_file": explicit
            }))
            .unwrap();
            let view = create_task_record(&app, body, false).unwrap().0;
            assert_eq!(
                view.spec_file.as_deref(),
                expected.map(std::path::Path::new)
            );
            let json = serde_json::to_value(&view).unwrap();
            assert_eq!(json["spec_file"], serde_json::json!(expected));
            let saved: Store =
                serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
            assert_eq!(saved.tasks.last().unwrap().spec_file, view.spec_file);
        }
        let original = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|task| {
                task.spec_file.as_deref()
                    == Some(std::path::Path::new(".treadle/tasks/selected.md"))
            })
            .cloned()
            .unwrap();
        let body = serde_json::from_value(serde_json::json!({
            "spec_file": ".treadle/tasks/selected.md", "name": "renamed", "owns": ["src/"], "shares": ["docs/"], "review": false
        }))
        .unwrap();
        let updated = create_task_record(&app, body, false).unwrap().0;
        assert_eq!(updated.id, original.id);
        assert_eq!(updated.branch.as_deref(), Some("treadle/renamed"));
        let saved = app.task(&updated.id).unwrap();
        assert_eq!(saved.owns, ["src/"]);
        assert_eq!(saved.shares, ["docs/"]);
        assert_eq!(saved.review_enabled, Some(false));
        let body =
            serde_json::from_value(serde_json::json!({"spec_file": ".treadle/tasks/selected.md"}))
                .unwrap();
        assert_eq!(
            create_task_record(&app, body, false).unwrap().0.branch,
            updated.branch
        );
        app.with_task(&updated.id, |task| {
            task.dispatched_at = Some(1);
            Ok(())
        })
        .unwrap();
        let body =
            serde_json::from_value(serde_json::json!({"spec_file": ".treadle/tasks/selected.md"}))
                .unwrap();
        assert!(
            create_task_record(&app, body, false)
                .err()
                .unwrap()
                .1
                .contains("already belongs")
        );
        assert!(app.dot.join("tasks/override.md").is_file());
        let next = app.store.lock().unwrap().next_task;
        for path in ["../outside.md", ".treadle/tasks/missing.md", "file.txt"] {
            let body = serde_json::from_value(serde_json::json!({
                "title": "Invalid", "module": "manual", "spec_file": path
            }))
            .unwrap();
            assert_eq!(
                create_task_record(&app, body, false).err().unwrap().0,
                StatusCode::BAD_REQUEST
            );
            assert_eq!(app.store.lock().unwrap().next_task, next);
        }
    }

    #[tokio::test]
    async fn task_specs_define_the_whole_task_and_default_the_name_to_the_stem() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        let path = app.dot.join("tasks/session-fix.md");
        let text = "---\nid: fix\ntype: task-spec\ntitle: Session fix\nparent: core\nstatus: draft\nprofile: codex\n---\n## Request\nFix sessions.\n## Steps\n1. Implement\n## Acceptance\n- AC1: Sessions work.\n";
        std::fs::write(&path, text).unwrap();
        let body = serde_json::from_value(
            serde_json::json!({"spec_file": ".treadle/tasks/session-fix.md"}),
        )
        .unwrap();
        let view = super::create_task_record(&app, body, false).unwrap().0;
        assert_eq!(view.title, "Session fix");
        assert_eq!(view.module, "core");
        assert_eq!(view.profile.as_deref(), Some("codex"));
        assert_eq!(view.prompt, "## Request\nFix sessions.\n");
        assert_eq!(view.steps[0].title, "Implement");
        assert_eq!(view.branch.as_deref(), Some("treadle/session-fix"));
        assert_eq!(view.status, TaskStatus::Draft);
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        let task = saved.tasks.last().unwrap();
        assert_eq!(task.acceptance[0].id, "AC1");
        assert_eq!(
            task.spec.as_deref(),
            Some(std::path::Path::new(".treadle/tasks/session-fix.md"))
        );
        for (from, to, line) in [
            ("type: task-spec", "type: module-design", 3),
            ("parent: core", "parent: missing", 5),
            ("- AC1: Sessions work.", "stray", 14),
        ] {
            std::fs::write(&path, text.replace(from, to)).unwrap();
            let body = serde_json::from_value(
                serde_json::json!({"spec_file": ".treadle/tasks/session-fix.md"}),
            )
            .unwrap();
            let error = super::create_task_record(&app, body, false).err().unwrap();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert!(error.1.contains(&format!("line {line}:")), "{}", error.1);
        }
    }

    use super::super::shells::ShellSession;
    use super::super::{ApiError, ROOT};
    use super::{Settle, SettleError, settle};
    use crate::git;
    use crate::model::{Agent, Progress, Store, TaskRecord, TaskStatus};
    use axum::Json;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::test_support::{TestDir, app, task, test_terminal};

    #[tokio::test]
    async fn named_branch_settle_prune_restore_and_report_keep_the_recorded_branch() {
        use super::super::test_support::git_workspace_named;
        use super::super::workspaces::get_report;
        for merged in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace_named(&dir, "settings-zed").await;
            let path = app.task("t1").unwrap().worktree.unwrap();
            let report = || get_report(State(app.clone()), UrlPath("t1".into()));
            let before = report().await.unwrap().0;
            assert_eq!(before.branch.as_deref(), Some("treadle/settings-zed"));
            assert_eq!(before.commits.len(), 1);
            if merged {
                git::run_git(&dir.0, &["merge", "--ff-only", "treadle/settings-zed"])
                    .await
                    .unwrap();
            }
            let _ = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: false,
                }),
            )
            .await
            .unwrap();
            assert!(!path.exists());
            assert_eq!(
                git::branch_exists(&dir.0, "treadle/settings-zed").await,
                !merged
            );
            let after = report().await.unwrap().0;
            assert_eq!(after.branch, before.branch);
            assert_eq!(after.commits[0].sha, before.commits[0].sha);
            assert_eq!(after.diff.files, before.diff.files);
            assert_eq!(after.merged, merged);
            let _ = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: false,
                    force: false,
                }),
            )
            .await
            .unwrap();
            assert!(path.exists());
            assert_eq!(
                git::run_git(&path, &["branch", "--show-current"])
                    .await
                    .unwrap(),
                "treadle/settings-zed"
            );
            app.with_task("t1", |task| {
                task.settled = true;
                Ok(())
            })
            .unwrap();
            let preview = super::prune(State(app.clone()), Json(super::Prune { dry_run: true }))
                .await
                .unwrap()
                .0;
            assert_eq!(
                preview.tasks[0].branch.as_deref(),
                Some("treadle/settings-zed")
            );
            assert!(preview.tasks[0].remove_worktree);
            assert!(path.exists());
            let _ = super::prune(State(app.clone()), Json(super::Prune { dry_run: false }))
                .await
                .unwrap();
            assert!(!path.exists());
            assert_eq!(report().await.unwrap().0.branch, before.branch);
        }
    }

    #[tokio::test]
    async fn cleanup_errors_after_settle_are_persisted_warnings_in_the_response_and_report() {
        use super::super::test_support::git_workspace;
        use super::super::workspaces::get_report;
        for locked_worktree in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            let worktree = app.task("t1").unwrap().worktree.unwrap();
            if locked_worktree {
                git::run_git(&app.repo, &["worktree", "lock", worktree.to_str().unwrap()])
                    .await
                    .unwrap();
            } else {
                app.with_task("t1", |task| {
                    task.base_sha = Some("missing-fixture-base".into());
                    Ok(())
                })
                .unwrap();
            }
            let Json(view) = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: false,
                }),
            )
            .await
            .unwrap();
            assert!(view.settled && view.settled_at.is_some());
            let warning = view.cleanup.as_deref().unwrap();
            assert!(
                warning.starts_with("warning: settled; couldn't"),
                "{warning}"
            );
            assert!(warning.contains("worktree"), "{warning}");
            assert!(worktree.exists());
            let report = get_report(State(app.clone()), UrlPath("t1".into()))
                .await
                .unwrap()
                .0;
            assert_eq!(report.cleanup.as_deref(), Some(warning));
            let saved: Store =
                serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
            assert!(saved.tasks.is_empty());
            let archived = app.task("t1").unwrap();
            assert!(archived.settled);
            assert_eq!(archived.cleanup.as_deref(), Some(warning));
        }
    }

    #[tokio::test]
    async fn report_git_survives_removed_worktree_and_branch_and_live_reads_win() {
        use super::super::test_support::git_workspace;
        use super::super::workspaces::get_report;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        crate::config::Config {
            settle_cleanup: crate::config::SettleCleanup::Keep,
            ..Default::default()
        }
        .write_atomic(&app.config_file)
        .unwrap();
        let report = || get_report(State(app.clone()), UrlPath("t1".into()));
        let before = serde_json::to_value(report().await.unwrap().0).unwrap();
        let _ = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap();
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(saved.tasks.is_empty());
        let archived = app.task("t1").unwrap();
        let facts = archived.report_git.as_ref().unwrap();
        assert_eq!(facts.commits.len(), 1);
        assert_eq!(facts.diff.files, 2);
        assert_eq!(facts.diff.insertions, 3);
        assert_eq!(facts.diff.deletions, 1);
        assert!(!facts.merged);
        let worktree = app.task("t1").unwrap().worktree.unwrap();
        std::fs::write(worktree.join("live.txt"), "live\n").unwrap();
        assert_eq!(report().await.unwrap().0.files.len(), 3);
        std::fs::remove_file(worktree.join("live.txt")).unwrap();
        git::run_git(&dir.0, &["worktree", "remove", worktree.to_str().unwrap()])
            .await
            .unwrap();
        git::run_git(&dir.0, &["merge", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        git::run_git(&dir.0, &["branch", "-d", "treadle/t1"])
            .await
            .unwrap();
        let after = serde_json::to_value(report().await.unwrap().0).unwrap();
        for key in ["diff", "files", "commits", "merged"] {
            assert_eq!(before[key], after[key], "{key}");
        }
    }

    #[tokio::test]
    async fn settle_removes_clean_builds_and_restores_merged_and_unmerged_branches() {
        use super::super::test_support::git_workspace;
        use super::super::workspaces::get_report;
        for merged in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            let path = app.task("t1").unwrap().worktree.unwrap();
            std::fs::create_dir(path.join("target")).unwrap();
            std::fs::write(path.join("target/build"), vec![0; 8192]).unwrap();
            let tip = git::head_sha(&path).await.unwrap();
            if merged {
                git::run_git(&dir.0, &["merge", "--ff-only", "treadle/t1"])
                    .await
                    .unwrap();
            }
            let before = serde_json::to_value(
                get_report(State(app.clone()), UrlPath("t1".into()))
                    .await
                    .unwrap()
                    .0,
            )
            .unwrap();
            let view = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: false,
                }),
            )
            .await
            .unwrap()
            .0;
            assert!(!path.exists(), "{:?}", view.cleanup);
            assert_eq!(git::branch_exists(&dir.0, "treadle/t1").await, !merged);
            let after = serde_json::to_value(
                get_report(State(app.clone()), UrlPath("t1".into()))
                    .await
                    .unwrap()
                    .0,
            )
            .unwrap();
            for key in ["diff", "files", "commits", "merged"] {
                assert_eq!(before[key], after[key], "{key}");
            }
            if !merged {
                assert!(view.cleanup.unwrap().contains("not merged"));
            }
            let view = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: false,
                    force: false,
                }),
            )
            .await
            .unwrap()
            .0;
            assert!(!view.settled);
            assert!(view.cleanup.is_none());
            assert_eq!(git::head_sha(&path).await.unwrap(), tip);
            assert!(git::branch_exists(&dir.0, "treadle/t1").await);
            assert_eq!(
                std::fs::read_to_string(path.join("new.txt")).unwrap(),
                "new\n"
            );
        }
    }

    #[tokio::test]
    async fn zero_commit_tasks_are_not_merged_and_keep_their_branch_on_settle_and_prune() {
        use super::super::test_support::git_workspace;
        use super::super::workspaces::get_report;
        use super::{Prune, prune};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        let tip = git::head_sha(&path).await.unwrap();
        git::run_git(&dir.0, &["merge", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.base_sha = Some(tip.clone());
            Ok(())
        })
        .unwrap();

        let live = get_report(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(live.commits.is_empty());
        assert!(!live.merged);
        let view = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(!path.exists());
        assert!(git::branch_exists(&dir.0, "treadle/t1").await);
        assert!(view.cleanup.unwrap().contains("not merged"));
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(saved.tasks.is_empty());
        let archived = app.task("t1").unwrap();
        let facts = archived.report_git.as_ref().unwrap();
        assert_eq!(facts.tip_sha, tip);
        assert_eq!(archived.base_sha.as_deref(), Some(tip.as_str()));
        assert!(facts.commits.is_empty());
        assert!(!facts.merged);
        let stored = get_report(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert!(stored.commits.is_empty());
        assert!(!stored.merged);
        for dry_run in [true, false] {
            let report = prune(State(app.clone()), Json(Prune { dry_run }))
                .await
                .unwrap()
                .0;
            assert_eq!(report.tasks.len(), 1);
            assert!(!report.tasks[0].remove_branch);
            assert!(report.tasks[0].reason.contains("not merged"));
            assert!(git::branch_exists(&dir.0, "treadle/t1").await);
            assert!(!app.task("t1").unwrap().report_git.unwrap().merged);
        }
    }

    #[tokio::test]
    async fn cleanup_keeps_dirty_worktrees_and_keep_mode_keeps_merged_branches() {
        use super::super::test_support::git_workspace;
        for kind in ["tracked", "staged", "untracked", "state", "keep"] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            let path = app.task("t1").unwrap().worktree.unwrap();
            git::run_git(&dir.0, &["merge", "--ff-only", "treadle/t1"])
                .await
                .unwrap();
            match kind {
                "tracked" | "staged" => {
                    std::fs::write(path.join("file.txt"), "dirty\n").unwrap();
                    if kind == "staged" {
                        git::run_git(&path, &["add", "file.txt"]).await.unwrap();
                    }
                }
                "untracked" => std::fs::write(path.join("untracked.txt"), "keep\n").unwrap(),
                "state" => {
                    // Cleanup must not use the report's blanket state-path exclusion.
                    std::fs::write(dir.0.join(".git/info/exclude"), "").unwrap();
                    std::fs::create_dir(path.join(".treadle")).unwrap();
                    std::fs::write(path.join(".treadle/notes"), "keep\n").unwrap();
                }
                "keep" => crate::config::Config {
                    settle_cleanup: crate::config::SettleCleanup::Keep,
                    ..Default::default()
                }
                .write_atomic(&app.config_file)
                .unwrap(),
                _ => unreachable!(),
            }
            let view = settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: true,
                }),
            )
            .await
            .unwrap()
            .0;
            assert!(path.exists());
            assert!(git::branch_exists(&dir.0, "treadle/t1").await);
            assert!(view.cleanup.unwrap().contains(if kind == "keep" {
                "settle_cleanup is keep"
            } else {
                "dirty worktree"
            }));
        }
    }

    #[tokio::test]
    async fn cleanup_requires_saved_facts_and_protects_main_checkout() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let mut app = git_workspace(&dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("missing/state.json");
        assert!(
            settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: false
                })
            )
            .await
            .is_err()
        );
        assert!(path.exists());
        let mut app = app;
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join(".treadle/state.json");
        app.with_task("t1", |task| {
            task.worktree = Some(dir.0.clone());
            task.branch = Some("main".into());
            Ok(())
        })
        .unwrap();
        let out = super::cleanup_task(&app, "t1", false).await.unwrap();
        assert!(!out.remove_worktree && !out.remove_branch);
        assert!(out.reason.contains("main checkout is protected"));
        assert!(dir.0.join(".git").exists());
        assert!(git::branch_exists(&dir.0, "main").await);
    }

    #[tokio::test]
    async fn prune_dry_run_preserves_everything_and_apply_skips_active_dirty_and_shared_tasks() {
        use super::super::test_support::git_workspace;
        use super::{Prune, prune};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut owner = app.task("t1").unwrap();
        owner.settled = true;
        let clean = owner.worktree.clone().unwrap();
        std::fs::create_dir(clean.join("target")).unwrap();
        std::fs::write(clean.join("target/build"), vec![0; 16384]).unwrap();
        git::run_git(&dir.0, &["merge", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        let mut members = vec![owner.clone()];
        for (id, settled) in [("t2", false), ("t3", true)] {
            let path = app.dot.join(format!("worktrees/{id}"));
            let branch = format!("treadle/{id}");
            git::create_worktree(&dir.0, &branch, &path, "HEAD")
                .await
                .unwrap();
            if settled {
                std::fs::write(path.join("dirty.txt"), "keep\n").unwrap();
            }
            members.push(TaskRecord {
                id: id.into(),
                settled,
                worktree: Some(path),
                branch: Some(branch),
                ..owner.clone()
            });
        }
        members.push(TaskRecord {
            id: "t4".into(),
            workspace: Some("t1".into()),
            ..owner.clone()
        });
        app.store.lock().unwrap().tasks = members;
        let before = serde_json::to_value(&*app.store.lock().unwrap()).unwrap();
        let refs = git::run_git(&dir.0, &["show-ref"]).await.unwrap();
        let trees = git::run_git(&dir.0, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();
        let git_dir = git::run_git(&clean, &["rev-parse", "--absolute-git-dir"])
            .await
            .unwrap();
        let index_path = std::path::Path::new(&git_dir).join("index");
        let index = std::fs::read(&index_path).unwrap();
        let report = prune(State(app.clone()), Json(Prune { dry_run: true }))
            .await
            .unwrap()
            .0;
        assert!(report.dry_run);
        assert_eq!(report.tasks.len(), 2);
        let plan = &report.tasks[0];
        assert!(plan.remove_worktree && plan.remove_branch);
        assert!(plan.bytes >= 16384);
        assert!(!report.tasks[1].remove_worktree);
        assert!(report.tasks[1].reason.contains("dirty"));
        assert!(!app.state_file.exists());
        assert_eq!(std::fs::read(&index_path).unwrap(), index);
        assert_eq!(
            serde_json::to_value(&*app.store.lock().unwrap()).unwrap(),
            before
        );
        assert_eq!(git::run_git(&dir.0, &["show-ref"]).await.unwrap(), refs);
        assert_eq!(
            git::run_git(&dir.0, &["worktree", "list", "--porcelain"])
                .await
                .unwrap(),
            trees
        );
        let report = prune(State(app.clone()), Json(Prune::default()))
            .await
            .unwrap()
            .0;
        assert!(!report.dry_run);
        assert!(!clean.exists());
        assert!(!git::branch_exists(&dir.0, "treadle/t1").await);
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(saved.tasks[0].report_git.as_ref().unwrap().files.len(), 2);
        for id in ["t2", "t3"] {
            assert!(app.task(id).unwrap().worktree.unwrap().exists());
            assert!(git::branch_exists(&dir.0, &format!("treadle/{id}")).await);
        }
        let active = app.task("t2").unwrap();
        assert!(!active.settled && active.report_git.is_none() && active.cleanup.is_none());
        let again = prune(State(app.clone()), Json(Prune::default()))
            .await
            .unwrap()
            .0;
        assert!(
            again
                .tasks
                .iter()
                .all(|task| !task.remove_worktree && !task.remove_branch)
        );
    }

    #[tokio::test]
    async fn prune_keeps_an_active_guest_workspace_and_nested_worktrees() {
        use super::super::test_support::git_workspace;
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut owner = app.task("t1").unwrap();
        owner.settled = true;
        let guest = TaskRecord {
            id: "t2".into(),
            settled: false,
            workspace: Some("t1".into()),
            ..owner.clone()
        };
        app.store.lock().unwrap().tasks = vec![owner.clone(), guest];
        let out = super::cleanup_task(&app, "t1", false).await.unwrap();
        assert!(!out.remove_worktree && !out.remove_branch);
        assert!(out.reason.contains("in use"));
        app.store.lock().unwrap().tasks.pop();
        let path = owner.worktree.unwrap();
        let nested = path.join(".treadle/nested");
        git::create_worktree(&dir.0, "treadle/nested", &nested, "HEAD")
            .await
            .unwrap();
        let out = super::cleanup_task(&app, "t1", false).await.unwrap();
        assert!(!out.remove_worktree && !out.remove_branch);
        assert!(out.reason.contains("another worktree"));
        assert!(nested.exists());
    }

    #[test]
    fn settled_defaults_to_false_for_old_records_and_is_stored() {
        let mut old = serde_json::to_value(task()).unwrap();
        old.as_object_mut().unwrap().remove("settled");
        let mut task: TaskRecord = serde_json::from_value(old).unwrap();
        assert!(!task.settled);
        assert!(!app().view(&task).settled);

        task.settled = true;
        let store = Store {
            attention: Default::default(),
            need_identities: Default::default(),
            merge_queue: Vec::new(),
            checks: Vec::new(),
            next_task: 1,
            tasks: vec![task],
        };
        let bytes = serde_json::to_vec(&store).unwrap();
        let restored: Store = serde_json::from_slice(&bytes).unwrap();
        assert!(restored.tasks[0].settled);
        assert!(app().view(&restored.tasks[0]).settled);
    }

    #[tokio::test]
    async fn root_cannot_be_settled_or_unsettled() {
        let app = app();
        for settled in [true, false] {
            let result = settle(
                State(app.clone()),
                UrlPath(ROOT.into()),
                Json(Settle {
                    settled,
                    force: false,
                }),
            )
            .await;
            assert!(matches!(
                result,
                Err(SettleError::Api(ApiError(StatusCode::BAD_REQUEST, _)))
            ));
            assert!(!app.root_view(Progress::default()).settled);
        }
    }

    #[tokio::test]
    async fn settling_an_unknown_task_returns_not_found() {
        for settled in [true, false] {
            let result = settle(
                State(app()),
                UrlPath("unknown".into()),
                Json(Settle {
                    settled,
                    force: false,
                }),
            )
            .await;
            assert!(matches!(
                result,
                Err(SettleError::Api(ApiError(StatusCode::NOT_FOUND, _)))
            ));
        }
    }

    #[tokio::test]
    async fn settle_warns_without_changing_any_agent_and_force_preserves_dirty_files() {
        let dir = TestDir::new();
        git::run_git(&dir.0, &["init", "--quiet"]).await.unwrap();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join(".treadle/state.json");
        std::fs::create_dir(dir.0.join(".treadle")).unwrap();
        let common = dir.0.join(".git");
        git::ensure_excluded(&common, ".treadle/").await.unwrap();
        for name in ["staged.txt", "untracked.txt", "line\nname.txt"] {
            std::fs::write(dir.0.join(name), "keep this code").unwrap();
        }
        git::run_git(&dir.0, &["add", "staged.txt"]).await.unwrap();
        let mut owner = task();
        owner.worktree = Some(dir.0.clone());
        let guest = TaskRecord {
            id: "t2".into(),
            workspace: Some(owner.id.clone()),
            worktree: Some(dir.0.clone()),
            ..Default::default()
        };
        app.store.lock().unwrap().tasks = vec![owner, guest];
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert("t2".into(), term.clone());
        let before = serde_json::to_value(&*app.store.lock().unwrap()).unwrap();
        let body: Settle = serde_json::from_value(serde_json::json!({"settled":true})).unwrap();
        let response = settle(State(app.clone()), UrlPath("t1".into()), Json(body))
            .await
            .err()
            .expect("dirty worktree needs confirmation")
            .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let warning: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(warning["uncommitted"], 3);
        assert_eq!(
            warning["error"],
            "t1 has 3 uncommitted files; commit them or run treadle settle t1 --force"
        );
        assert_eq!(
            serde_json::to_value(&*app.store.lock().unwrap()).unwrap(),
            before
        );
        assert!(term.exit_code().is_none());
        let _ = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: true,
                force: true,
            }),
        )
        .await
        .unwrap();
        assert!(app.store.lock().unwrap().tasks.iter().all(|t| t.settled));
        assert!(term.exit_code().is_some());
        assert_eq!(git::uncommitted_files(&dir.0).await.unwrap(), 3);
        // Unsettle must work even if git is no longer available at this path.
        std::fs::remove_dir_all(&common).unwrap();
        let _ = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: false,
                force: false,
            }),
        )
        .await
        .unwrap();
        assert!(app.store.lock().unwrap().tasks.iter().all(|t| !t.settled));
    }

    #[tokio::test]
    async fn settling_waits_for_owned_processes_and_undo_preserves_the_board() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let worktree = dir.0.join("worktree");
        std::fs::create_dir(&worktree).unwrap();
        std::fs::write(worktree.join("keep.txt"), "keep this worktree").unwrap();
        let mut task = task();
        task.worktree = Some(worktree.clone());
        task.branch = Some("treadle/t1".into());
        task.agent = Some(Agent::Shell);
        task.dispatched_at = Some(1);
        task.add_step("Unfinished work".into(), None);
        let mut before = serde_json::to_value(&task).unwrap();
        before["stopped"] = serde_json::json!(true);
        app.store.lock().unwrap().tasks.push(task);

        let agent = test_terminal().await;
        let root_agent = test_terminal().await;
        app.terms.lock().unwrap().extend([
            ("t1".into(), agent.clone()),
            (ROOT.into(), root_agent.clone()),
        ]);
        let first_shell = test_terminal().await;
        let second_shell = test_terminal().await;
        let root_shell = test_terminal().await;
        let other_shell = test_terminal().await;
        {
            let mut shells = app.shells.lock().unwrap();
            for (id, term) in [
                ("t1", &first_shell),
                ("t1", &second_shell),
                (ROOT, &root_shell),
                ("t10", &other_shell),
            ] {
                let (shell, number) = shells.allocate(id, worktree.clone());
                shells.live.insert(
                    shell.id.clone(),
                    ShellSession {
                        shell,
                        number,
                        term: term.clone(),
                    },
                );
            }
        }
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            settle(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Settle {
                    settled: true,
                    force: true,
                }),
            ),
        )
        .await
        .expect("settlement finishes");
        let view = result.unwrap_or_else(|e| panic!("settle failed: {e:?}")).0;
        assert!(view.settled);
        assert_eq!(view.status, TaskStatus::Exited);
        assert!(view.shells.is_empty());
        assert!(agent.exit_code().is_some());
        assert!(first_shell.exit_code().is_some());
        assert!(second_shell.exit_code().is_some());
        assert!(root_agent.exit_code().is_none());
        assert!(root_shell.exit_code().is_none());
        assert!(other_shell.exit_code().is_none());
        assert_eq!(view.worktree.as_ref(), Some(&worktree));
        assert_eq!(view.branch.as_deref(), Some("treadle/t1"));
        assert_eq!(view.steps.len(), 1);
        assert_eq!(
            std::fs::read_to_string(worktree.join("keep.txt")).unwrap(),
            "keep this worktree"
        );
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(!saved.tasks.iter().any(|task| task.id == "t1"));
        assert!(app.task("t1").unwrap().settled);

        let view = settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Settle {
                settled: false,
                force: false,
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("undo failed: {e:?}"))
        .0;
        assert!(!view.settled);
        assert_eq!(view.status, TaskStatus::Exited);
        assert!(view.shells.is_empty());
        assert!(Arc::ptr_eq(&app.term("t1").unwrap(), &agent));
        assert_eq!(
            serde_json::to_value(app.task("t1").unwrap_or_else(|e| panic!("{}", e.1))).unwrap(),
            before
        );
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(!saved.tasks[0].settled);
        futures_util::future::join_all(
            [&root_agent, &root_shell, &other_shell]
                .into_iter()
                .map(|term| term.kill_and_wait()),
        )
        .await;
    }
}
