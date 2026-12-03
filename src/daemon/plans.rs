use super::{ApiError, ApiResult, Shared, conflict, not_found};
use crate::model::{PlanState, StepStatus, TaskRecord, TaskStatus, TaskView};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;

mod documents;
mod leads;

#[derive(Default, Deserialize)]
pub(super) struct ReadyRequest {
    events_through: Option<u64>,
    #[serde(default)]
    documents: Vec<String>,
}

pub(super) async fn ready_after_events(
    State(app): State<Shared>,
    Path(id): Path<String>,
    body: Result<Option<Json<ReadyRequest>>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<TaskView> {
    let body = body
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.body_text()))?
        .map(|body| body.0)
        .unwrap_or_default();
    if let Some(offset) = body.events_through {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if app.task(&id)?.events_offset >= offset {
                    return Ok::<_, ApiError>(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .map_err(|_| {
            conflict("the daemon has not read the preceding step reports; retry plan ready")
        })??;
    }
    submit(app, id, body.documents).await
}

pub(super) fn ready_task(task: &mut TaskRecord) -> Result<(), ApiError> {
    if task.manual
        || task.settled
        || task.plan.input.is_some()
        || task.plan.state == PlanState::Pending
    {
        return Err(conflict("this task is not awaiting a plan"));
    }
    if !task
        .steps
        .iter()
        .any(|step| step.status == StepStatus::Pending)
        || task
            .steps
            .iter()
            .any(|step| step.status == StepStatus::InProgress)
    {
        return Err(conflict("add pending steps before submitting a plan"));
    }
    task.plan.required = true;
    task.plan.state = PlanState::Pending;
    Ok(())
}

#[cfg(test)]
pub(super) async fn ready(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<TaskView> {
    submit(app, id, Vec::new()).await
}

async fn submit(app: Shared, id: String, documents: Vec<String>) -> ApiResult<TaskView> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    super::machine::remote::actions::verify(&app, &id)?;
    let task = app.task(&id)?;
    let status = super::workspace_status::workspace_status(&app, &task);
    if status.gate != crate::workspace_status::Gate::Work {
        return Err(conflict("plans can only be submitted while work is open"));
    }
    let documents = tokio::task::spawn_blocking(move || documents::select(&task, &documents))
        .await
        .map_err(anyhow::Error::from)??;
    app.with_task(&id, |task| {
        ready_task(task)?;
        task.plan.documents = documents;
        Ok(())
    })?;
    refresh_brief(&app, &id)?;
    Ok(Json(app.view(&app.task(&id)?)))
}

pub(super) fn plan_view(task: &TaskRecord) -> crate::model::Plan {
    let mut plan = task.plan.clone();
    if plan.documents.is_empty() && (plan.required || plan.state != PlanState::Planning) {
        plan.documents = documents::select(task, &[]).unwrap_or_default();
    }
    let documents = read_review_documents(task, &plan.documents);
    update_review_plan(task, &mut plan, &documents);
    plan
}

pub(in crate::daemon) const PLAN_DOCUMENT_BYTES: usize = 256 * 1024;
pub(in crate::daemon) const PLAN_TOTAL_BYTES: usize = 1024 * 1024;

#[derive(serde::Serialize)]
pub(in crate::daemon) struct PlanDocument {
    path: String,
    body: String,
    error: Option<&'static str>,
}

fn read_review_documents(task: &TaskRecord, paths: &[String]) -> Vec<PlanDocument> {
    use std::io::Read;
    use std::os::unix::{
        fs::OpenOptionsExt,
        io::{AsRawFd, FromRawFd},
    };
    use std::path::Component;

    let root = task.worktree.as_ref().and_then(|root| {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)
            .ok()
    });
    let mut remaining = PLAN_TOTAL_BYTES;
    paths
        .iter()
        .map(|path| {
            let read = || -> Result<String, &'static str> {
                let parts: Vec<_> = std::path::Path::new(path).components().collect();
                if parts.is_empty()
                    || parts
                        .iter()
                        .any(|part| !matches!(part, Component::Normal(_)))
                {
                    return Err("document_unavailable");
                }
                let mut directory = root
                    .as_ref()
                    .ok_or("document_unavailable")?
                    .try_clone()
                    .map_err(|_| "document_unavailable")?;
                // Walk from the worktree descriptor so a replaced directory/symlink cannot escape it.
                for (index, part) in parts.iter().enumerate() {
                    let name = std::ffi::CString::new(part.as_os_str().as_encoded_bytes())
                        .map_err(|_| "document_unavailable")?;
                    let last = index + 1 == parts.len();
                    let flags = libc::O_RDONLY
                        | libc::O_NOFOLLOW
                        | libc::O_NONBLOCK
                        | if last { 0 } else { libc::O_DIRECTORY };
                    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
                    if fd < 0 {
                        return Err("document_unavailable");
                    }
                    directory = unsafe { std::fs::File::from_raw_fd(fd) };
                }
                let metadata = directory.metadata().map_err(|_| "document_unavailable")?;
                if !metadata.is_file() {
                    return Err("document_unavailable");
                }
                if metadata.len() > PLAN_DOCUMENT_BYTES as u64 {
                    return Err("document_too_large");
                }
                if metadata.len() > remaining as u64 {
                    return Err("plan_too_large");
                }
                let limit = PLAN_DOCUMENT_BYTES.min(remaining);
                let mut bytes = Vec::new();
                directory
                    .take((limit + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "document_unavailable")?;
                if bytes.len() > limit {
                    return Err(if limit == PLAN_DOCUMENT_BYTES {
                        "document_too_large"
                    } else {
                        "plan_too_large"
                    });
                }
                String::from_utf8(bytes).map_err(|_| "document_unavailable")
            };
            let (body, error) = match read() {
                Ok(body) => {
                    remaining -= body.len();
                    (body, None)
                }
                Err(error) => (String::new(), Some(error)),
            };
            PlanDocument {
                path: path.clone(),
                body,
                error,
            }
        })
        .collect()
}

fn update_review_plan(
    task: &TaskRecord,
    plan: &mut crate::model::Plan,
    documents: &[PlanDocument],
) {
    plan.revision = revision(task, &documents);
    plan.unavailable = if task.settled {
        Some("Workspace settled".into())
    } else if plan.state == PlanState::Approved {
        Some("Plan approved".into())
    } else if plan.state != PlanState::Pending {
        Some("Plan returned to planning".into())
    } else if !task
        .steps
        .iter()
        .any(|step| step.status == StepStatus::Pending)
    {
        Some("This plan has no pending steps".into())
    } else if documents.iter().any(|document| document.error.is_some()) {
        Some("A plan document is unavailable".into())
    } else {
        None
    };
}

pub(in crate::daemon) fn review_snapshot(
    app: &super::App,
    task: &TaskRecord,
) -> (TaskView, Vec<PlanDocument>) {
    let mut view = app.view(task);
    let documents = read_review_documents(task, &view.plan.documents);
    update_review_plan(task, &mut view.plan, &documents);
    (view, documents)
}

fn revision(task: &TaskRecord, documents: &impl serde::Serialize) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(&(
        &task.id,
        task.plan.state,
        &task.plan.notes,
        &task.steps,
        task.settled,
        documents,
    ))
    .expect("plan revision inputs serialize");
    let digest = Sha256::digest(bytes);
    format!("{:016x}", u64::from_be_bytes(digest[..8].try_into().unwrap()))
}

fn check_revision(task: &TaskRecord, expected: Option<&str>) -> Result<(), ApiError> {
    if let Some(expected) = expected {
        let plan = plan_view(task);
        if expected != plan.revision || plan.unavailable.is_some() {
            return Err(conflict(
                "This plan changed or is no longer pending. Reopen Review plan before deciding.",
            ));
        }
    }
    Ok(())
}

pub(super) async fn get_plan(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<serde_json::Value> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    let task = app.task(&id)?;
    let mut view = app.view(&task);
    let documents = documents::read(&task, &view.plan.documents);
    view.plan.revision = revision(&task, &documents);
    let shared_files = leads::shared_files(&app, &task)?;
    Ok(Json(
        serde_json::json!({"task":view,"documents":documents,"shared_files":shared_files}),
    ))
}

#[cfg(test)]
pub(super) async fn approve(
    State(app): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<TaskView> {
    approve_revision(app, id, None).await
}

#[cfg(test)]
async fn approve_revision(
    app: Shared,
    id: String,
    expected: Option<String>,
) -> ApiResult<TaskView> {
    approve_options(app, id, expected, Vec::new()).await
}

async fn approve_options(
    app: Shared,
    id: String,
    expected: Option<String>,
    leads: Vec<leads::Choice>,
) -> ApiResult<TaskView> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    super::machine::remote::actions::verify(&app, &id)?;
    let task = app.task(&id)?;
    check_revision(&task, expected.as_deref())?;
    if task.settled
        || task.plan.state != PlanState::Pending
        || !task
            .steps
            .iter()
            .any(|step| step.status == StepStatus::Pending)
    {
        return Err(conflict("this task has no pending plan"));
    }
    leads::apply(&app, &task, leads).await?;
    app.with_task(&id, |task| {
        check_revision(task, expected.as_deref())?;
        if task.plan.state != PlanState::Pending || task.settled || task.steps.is_empty() {
            return Err(conflict("this task has no pending plan"));
        }
        let next = task
            .steps
            .iter()
            .find(|step| step.status == StepStatus::Pending)
            .ok_or_else(|| conflict("this plan has no pending steps"))?
            .id
            .clone();
        approve_task(task);
        task.plan.input = Some(format!("Plan approved. Start step {next}."));
        Ok(())
    })?;
    refresh_brief(&app, &id)?;
    Ok(Json(app.view(&app.task(&id)?)))
}

#[derive(Default, Deserialize)]
pub(super) struct ApproveRequest {
    profile: Option<String>,
    revision: Option<String>,
    #[serde(default)]
    leads: Vec<leads::Choice>,
}

pub(super) async fn approve_with_agent(
    State(app): State<Shared>,
    Path(id): Path<String>,
    body: Result<Option<Json<ApproveRequest>>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<TaskView> {
    let body = body
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.body_text()))?
        .map(|body| body.0)
        .unwrap_or_default();
    let source = app.task(&id)?;
    check_revision(&source, body.revision.as_deref())?;
    if let Some(profile) = body.profile.as_deref() {
        app.reload_config()
            .resolve(
                &app.native_profiles.lock().unwrap(),
                None,
                Some(profile),
                None,
            )
            .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    }
    let Some(profile) = body
        .profile
        .filter(|profile| source.profile.as_ref() != Some(profile))
    else {
        return approve_options(app, id, body.revision, body.leads).await;
    };
    let guard = app.lifecycle(&id).lock_owned().await;
    let source = app.task(&id)?;
    check_revision(&source, body.revision.as_deref())?;
    if source.settled
        || source.plan.state != PlanState::Pending
        || !source
            .steps
            .iter()
            .any(|step| step.status == StepStatus::Pending)
    {
        return Err(conflict("this task has no pending plan"));
    }
    let host = app.workspace_host(&id, "")?;
    let config = app.reload_config();
    config
        .resolve(
            &app.native_profiles.lock().unwrap(),
            None,
            Some(&profile),
            None,
        )
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    leads::apply(&app, &source, body.leads).await?;
    let source = app.task(&id)?;
    let Json(guest) = super::tasks::create_task_record(
        &app,
        super::tasks::CreateTask {
            owns: source.owns.clone(),
            shares: source.shares.clone(),
            spec_file: None,
            review: source.review_enabled,
            approve_plan: None,
            name: None,
            title: profile.clone(),
            module: source.module.clone(),
            profile: Some(profile.clone()),
            steps: Vec::new(),
            prompt: format!(
                "{}\n\nContinue the approved plan from {}. Read .treadle/TASK.md and your agent brief before working.",
                source.prompt, source.id
            ),
        },
        false,
    )?;
    {
        let mut store = app.store.lock().unwrap();
        let checked = store
            .tasks
            .iter()
            .find(|task| task.id == id)
            .ok_or_else(|| not_found("task"))
            .and_then(|task| check_revision(task, body.revision.as_deref()));
        if let Err(error) = checked {
            store.tasks.retain(|task| task.id != guest.id);
            app.persist(&store);
            return Err(error);
        }
        transfer_plan(&mut store.tasks, &id, &guest.id, &host.id)?;
        app.persist(&store);
    }
    drop(guard);
    let result = super::dispatch::dispatch(
        State(app.clone()),
        Path(guest.id.clone()),
        Json(super::dispatch::Dispatch {
            queued_only: false,
            force: false,
            owns: None,
            shares: None,
            skip_setup: false,
            fresh: false,
            agent: None,
            profile: Some(profile),
            args: Vec::new(),
            workspace: Some(host.id),
            sender: None,
        }),
    )
    .await;
    if let Err(error) = result {
        let mut store = app.store.lock().unwrap();
        let proposal = store
            .tasks
            .iter()
            .find(|task| task.id == guest.id)
            .map(|task| task.steps.clone())
            .unwrap_or_default();
        store.tasks.retain(|task| task.id != guest.id);
        if let Some(task) = store.tasks.iter_mut().find(|task| task.id == id) {
            for mut step in proposal {
                if task.steps.iter().any(|existing| existing.id == step.id) {
                    step.id = task.add_step(step.title.clone(), None).id;
                    task.steps.pop();
                }
                task.steps.push(step);
            }
            task.plan.required = true;
            task.plan.state = PlanState::Pending;
            task.plan.input = None;
        }
        app.persist(&store);
        return Err(error);
    }
    refresh_brief(&app, &id)?;
    Ok(Json(app.view(&app.task(&id)?)))
}

fn approve_task(task: &mut TaskRecord) {
    task.plan.planning_steps = task
        .steps
        .iter()
        .filter(|step| step.kind == crate::model::StepKind::Work && step.status == StepStatus::Done)
        .count();
    task.plan.state = PlanState::Approved;
}

fn transfer_plan(
    tasks: &mut [TaskRecord],
    source: &str,
    guest: &str,
    host: &str,
) -> Result<(), ApiError> {
    let source = tasks
        .iter()
        .position(|task| task.id == source)
        .ok_or_else(|| not_found("task"))?;
    let guest = tasks
        .iter()
        .position(|task| task.id == guest)
        .ok_or_else(|| not_found("agent"))?;
    if source == guest {
        return Err(conflict("the new agent must be a different task"));
    }
    let pending = tasks[source]
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Pending)
        .cloned()
        .collect::<Vec<_>>();
    if tasks[source].plan.state != PlanState::Pending || pending.is_empty() {
        return Err(conflict("this task has no pending plan"));
    }
    tasks[source]
        .steps
        .retain(|step| step.status != StepStatus::Pending);
    approve_task(&mut tasks[source]);
    tasks[source].plan.input = None;
    tasks[guest].steps = pending;
    tasks[guest].workspace = Some(host.into());
    tasks[guest].worktree = tasks[source].worktree.clone();
    tasks[guest].branch = tasks[source].branch.clone();
    tasks[guest].plan.state = PlanState::Approved;
    tasks[guest].plan.documents = tasks[source].plan.documents.clone();
    Ok(())
}

pub(super) fn workspace_has_pending_plan(app: &super::App, task: &TaskRecord) -> bool {
    let host = task.workspace.as_deref().unwrap_or(&task.id);
    task.plan.state == PlanState::Pending
        || app.store.lock().unwrap().tasks.iter().any(|member| {
            !member.settled
                && (member.id == host || member.workspace.as_deref() == Some(host))
                && member.plan.state == PlanState::Pending
        })
}

#[derive(Deserialize)]
pub(super) struct SendBack {
    pub(super) note: String,
    #[serde(default)]
    pub(super) revision: Option<String>,
}

pub(super) async fn send_back(
    State(app): State<Shared>,
    Path(id): Path<String>,
    Json(body): Json<SendBack>,
) -> ApiResult<TaskView> {
    let note = body.note.trim();
    if note.is_empty() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "Write a note first.".into()));
    }
    if note.len() > 16_384
        || note
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "enter a note of at most 16 KiB without terminal control characters".into(),
        ));
    }
    let _guard = app.lifecycle(&id).lock_owned().await;
    super::machine::remote::actions::verify(&app, &id)?;
    app.with_task(&id, |task| {
        check_revision(task, body.revision.as_deref())?;
        if task.plan.state != PlanState::Pending || task.settled { return Err(conflict("this task has no pending plan")); }
        if task.plan.notes.iter().map(String::len).sum::<usize>() + note.len() > 65_536 {
            return Err(conflict("plan notes exceed 64 KiB"));
        }
        task.plan.state = PlanState::Planning;
        task.plan.notes.push(note.into());
        task.plan.input = Some(format!("Plan sent back: {note}\nRe-read .treadle/{} and revise the steps, then run treadle plan ready and stop.", task.brief_name()));
        Ok(())
    })?;
    refresh_brief(&app, &id)?;
    Ok(Json(app.view(&app.task(&id)?)))
}

pub(super) async fn delete_step(
    State(app): State<Shared>,
    Path((id, step)): Path<(String, String)>,
) -> ApiResult<serde_json::Value> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    super::machine::remote::actions::verify(&app, &id)?;
    app.with_task(&id, |task| {
        let index = task
            .steps
            .iter()
            .position(|s| s.id == step || format!("{}.{}", task.id, s.id) == step)
            .ok_or_else(|| not_found("step"))?;
        if task.steps[index].status != StepStatus::Pending {
            return Err(conflict("only pending steps can be removed"));
        }
        task.steps.remove(index);
        if task.plan.required
            && task.plan.state == PlanState::Pending
            && task
                .steps
                .iter()
                .all(|step| step.status == StepStatus::Pending)
        {
            for (index, step) in task.steps.iter_mut().enumerate() {
                step.id = (index + 1).to_string();
            }
        }
        Ok(())
    })?;
    refresh_brief(&app, &id)?;
    Ok(Json(serde_json::json!({})))
}

pub(super) fn refresh_brief(app: &Shared, id: &str) -> Result<(), ApiError> {
    let task = app.task(id)?;
    if task.manual {
        return Ok(());
    }
    if let Some(worktree) = &task.worktree {
        std::fs::create_dir_all(worktree.join(".treadle")).map_err(anyhow::Error::from)?;
        let peers = app.store.lock().unwrap().tasks.clone();
        let about = task.profile.as_ref().and_then(|name| {
            app.reload_config()
                .profiles
                .get(name)
                .map(|p| p.about.clone())
        });
        let text = crate::agents::task_md_with_peers(&task, &app.exe, about.as_deref(), &peers);
        std::fs::write(worktree.join(".treadle").join(task.brief_name()), text)
            .map_err(anyhow::Error::from)?;
    }
    Ok(())
}

pub(super) async fn deliver_inputs(app: &Shared) {
    let ids: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| task.plan.input.is_some() && !task.settled)
        .map(|task| task.id.clone())
        .collect();
    for id in ids {
        let owner = super::lifecycle::owner_lifecycle(app, &id).ok().flatten();
        let _owner_guard = if let Some(owner) = owner {
            let Ok(guard) = owner.try_lock_owned() else {
                continue;
            };
            Some(guard)
        } else {
            None
        };
        let Ok(_guard) = app.lifecycle(&id).try_lock_owned() else {
            continue;
        };
        let Ok(task) = app.task(&id) else {
            continue;
        };
        if task.run.hibernated {
            let _ = super::lifecycle::wake_locked(app, &id).await;
            continue;
        }
        let Some(term) = app.term(&id) else {
            continue;
        };
        if app.live_status(&id, task.agent, Some(&term)) != TaskStatus::Idle
            || app.blocking_prompt(&id, &term).is_some()
            || app.compacting.lock().unwrap().contains(&id)
            || app
                .wake_inputs
                .lock()
                .unwrap()
                .get(&id)
                .is_some_and(|queue| queue.active())
        {
            continue;
        }
        let Some(text) = task.plan.input else {
            continue;
        };
        if super::input::write_input(
            app,
            &id,
            &term,
            crate::interaction::Input {
                data: text.into_bytes(),
                enter: true,
                typed: true,
                ..Default::default()
            },
        )
        .await
        .is_ok()
        {
            let _ = app.with_task(&id, |task| {
                task.plan.input = None;
                Ok(())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{TestDir, restore_fixture};
    use super::*;
    use crate::model::{Agent, AgentState, Step, now_ms};
    use crate::pty::{Spawn, Terminal};

    #[test]
    fn plan_revision_is_the_first_64_bits_of_sha256() {
        let task = super::super::test_support::task();
        assert_eq!(revision(&task, &Vec::<String>::new()), "ccec354e21500ade");
    }

    #[tokio::test]
    async fn review_decisions_refuse_changed_steps_documents_and_completed_plans() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        app.with_task("t1", |task| {
            task.add_step("Build".into(), None);
            Ok(())
        })
        .unwrap();
        let view = ready(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        let original = view.plan.revision;
        app.with_task("t1", |task| {
            task.steps[0].title = "Changed".into();
            Ok(())
        })
        .unwrap();
        for profile in [None, Some("codex".into())] {
            let error = approve_with_agent(
                State(app.clone()),
                Path("t1".into()),
                Ok(Some(Json(ApproveRequest {
                    profile,
                    revision: Some(original.clone()),
                    leads: Vec::new(),
                }))),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.0, StatusCode::CONFLICT);
            assert!(error.1.contains("changed"));
        }
        assert!(
            send_back(
                State(app.clone()),
                Path("t1".into()),
                Json(SendBack {
                    note: "Revise".into(),
                    revision: Some(original),
                })
            )
            .await
            .is_err()
        );
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
        assert!(app.task("t1").unwrap().plan.input.is_none());
        std::fs::write(dir.0.join("plan.md"), "Before").unwrap();
        app.with_task("t1", |task| {
            task.plan.documents = vec!["plan.md".into()];
            Ok(())
        })
        .unwrap();
        let snapshot = get_plan(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        let revision = snapshot["task"]["plan"]["revision"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(snapshot["documents"][0]["body"], "Before");
        std::fs::write(dir.0.join("plan.md"), "After").unwrap();
        assert!(
            approve_revision(app.clone(), "t1".into(), Some(revision))
                .await
                .is_err()
        );
        let current = plan_view(&app.task("t1").unwrap()).revision;
        let _ = approve(State(app.clone()), Path("t1".into()))
            .await
            .unwrap();
        assert!(
            approve_revision(app.clone(), "t1".into(), Some(current))
                .await
                .is_err()
        );
        assert_eq!(
            plan_view(&app.task("t1").unwrap()).unavailable.as_deref(),
            Some("Plan approved")
        );
        app.with_task("t1", |task| {
            task.settled = true;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            plan_view(&app.task("t1").unwrap()).unavailable.as_deref(),
            Some("Workspace settled")
        );
    }

    #[tokio::test]
    async fn selected_profile_is_validated_and_the_proposed_runner_is_reused() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        std::fs::write(
            &app.config_file,
            r#"{"profiles":{"coding":{"agent":"claude"}},"disabled_profiles":["coding"]}"#,
        )
        .unwrap();
        app.with_task("t1", |task| {
            task.profile = Some("coding".into());
            task.add_step("Implement".into(), None);
            task.plan.state = PlanState::Pending;
            Ok(())
        })
        .unwrap();
        let request = || {
            Ok(Some(Json(ApproveRequest {
                profile: Some("coding".into()),
                ..Default::default()
            })))
        };
        let error = approve_with_agent(State(app.clone()), Path("t1".into()), request())
            .await
            .err()
            .unwrap();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert_eq!(app.task("t1").unwrap().plan.state, PlanState::Pending);
        std::fs::write(
            &app.config_file,
            r#"{"profiles":{"coding":{"agent":"claude"}}}"#,
        )
        .unwrap();
        let approved = approve_with_agent(State(app.clone()), Path("t1".into()), request())
            .await
            .unwrap()
            .0;
        assert_eq!(approved.plan.state, PlanState::Approved);
        assert_eq!(approved.profile.as_deref(), Some("coding"));
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
    }

    #[tokio::test]
    async fn guarded_send_back_requires_a_note_and_returns_the_daemons_result() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        app.with_task("t1", |task| {
            task.add_step("Build".into(), None);
            Ok(())
        })
        .unwrap();
        let view = ready(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(
            send_back(
                State(app.clone()),
                Path("t1".into()),
                Json(SendBack {
                    note: "  ".into(),
                    revision: Some(view.plan.revision.clone()),
                })
            )
            .await
            .err().unwrap().1,
            "Write a note first."
        );
        let result = send_back(
            State(app.clone()),
            Path("t1".into()),
            Json(SendBack {
                note: "Keep the assertions".into(),
                revision: Some(view.plan.revision),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(result.plan.state, PlanState::Planning);
        assert_eq!(
            result.plan.unavailable.as_deref(),
            Some("Plan returned to planning")
        );
        assert_eq!(result.plan.notes, ["Keep the assertions"]);
    }

    #[tokio::test]
    async fn plan_decisions_edits_and_brief_survive_reload() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        app.with_task("t1", |task| {
            task.plan.required = true;
            Ok(())
        })
        .unwrap();
        assert!(ready(State(app.clone()), Path("t1".into())).await.is_err());
        app.with_task("t1", |task| {
            task.add_step("Investigate".into(), None);
            task.add_step("Verify".into(), None);
            Ok(())
        })
        .unwrap();
        let view = ready(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(view.phase, "plan_pending");
        assert!(
            std::fs::read_to_string(dir.0.join(".treadle/TASK.md"))
                .unwrap()
                .contains("1. Investigate")
        );
        let body = serde_json::from_value(serde_json::json!({"title":"Reproduce"})).unwrap();
        let _ = super::super::tasks::update_step(
            State(app.clone()),
            Path(("t1".into(), "1".into())),
            Json(body),
        )
        .await
        .unwrap();
        let _ = delete_step(State(app.clone()), Path(("t1".into(), "2".into())))
            .await
            .unwrap();
        let brief = std::fs::read_to_string(dir.0.join(".treadle/TASK.md")).unwrap();
        assert!(brief.contains("1. Reproduce") && !brief.contains("2. Verify"));
        let _ = send_back(
            State(app.clone()),
            Path("t1".into()),
            Json(SendBack {
                note: "Keep the assertions".into(),
                revision: None,
            }),
        )
        .await
        .unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.plan.state, PlanState::Planning);
        assert!(
            task.plan
                .input
                .as_deref()
                .unwrap()
                .contains("Keep the assertions")
        );
        assert!(
            approve(State(app.clone()), Path("t1".into()))
                .await
                .is_err()
        );
        app.with_task("t1", |task| {
            task.plan.input = None;
            Ok(())
        })
        .unwrap();
        let _ = ready(State(app.clone()), Path("t1".into())).await.unwrap();
        let _ = approve(State(app.clone()), Path("t1".into()))
            .await
            .unwrap();
        assert!(
            approve(State(app.clone()), Path("t1".into()))
                .await
                .is_err()
        );
        app.flush_store().await.unwrap();
        let stored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(stored.tasks[0].plan.state, PlanState::Approved);
        assert_eq!(
            stored.tasks[0].plan.input.as_deref(),
            Some("Plan approved. Start step 1.")
        );
        assert_eq!(stored.tasks[0].plan.notes, ["Keep the assertions"]);
    }

    #[tokio::test]
    async fn research_can_propose_more_work_and_pending_plans_hold_review() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        app.with_task("t1", |task| {
            task.add_step("Research".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.add_step("Implement".into(), None);
            task.plan.required = false;
            Ok(())
        })
        .unwrap();
        let view = ready(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(view.workspace_status.key, "plan_pending");
        assert_eq!(
            view.workspace_status.needs,
            Some(crate::workspace_status::Need::ApprovePlan)
        );
        assert_eq!(view.workspace_status.agents[0].now, "Hibernated");
        assert!(!view.workspace_status.agents[0].status.agent_row_mark());
        app.with_task("t1", |task| {
            task.steps[1].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let task = app.task("t1").unwrap();
        assert!(!super::super::review::automatic_ready(&app, &task));
        assert!(
            super::super::merges::readiness(&app, &task, false)
                .iter()
                .any(|s| s.contains("pending plan"))
        );
        app.with_task("t1", |task| {
            task.steps[1].status = StepStatus::Pending;
            Ok(())
        })
        .unwrap();
        let view = approve(State(app.clone()), Path("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(
            view.plan.input.as_deref(),
            Some("Plan approved. Start step 2.")
        );
        assert_eq!(view.steps[0].status, StepStatus::Done);
    }

    #[test]
    fn approving_for_another_agent_moves_only_the_proposal() {
        let mut source = super::super::test_support::task();
        source.add_step("Research".into(), None);
        source.steps[0].status = StepStatus::Done;
        source.add_step("Implement".into(), None);
        ready_task(&mut source).unwrap();
        let mut guest = TaskRecord::default();
        guest.id = "t2".into();
        let mut tasks = vec![source, guest];
        transfer_plan(&mut tasks, "t1", "t2", "t1").unwrap();
        assert_eq!(tasks[0].steps.len(), 1);
        assert_eq!(tasks[0].steps[0].status, StepStatus::Done);
        assert_eq!(tasks[1].steps.len(), 1);
        assert_eq!(tasks[1].steps[0].title, "Implement");
        assert_eq!(tasks[1].workspace.as_deref(), Some("t1"));
        assert_eq!(tasks[0].plan.state, PlanState::Approved);
        assert_eq!(tasks[1].plan.state, PlanState::Approved);
        assert_eq!(tasks[0].plan.planning_steps, 1);
        assert_eq!(tasks[1].plan.planning_steps, 0);
        assert!(transfer_plan(&mut tasks, "t1", "t2", "t1").is_err());
    }

    #[tokio::test]
    async fn pending_input_waits_for_idle_and_dialog_clear_then_types_once() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        let term = Terminal::spawn_hosted(Spawn {
            program: "/bin/sh", args: &["-c".into(), "stty -echo; printf '\\033[2J\\033[HDo you trust the files in this folder?'; IFS= read -r answer; printf '\\033[2J\\033[Hready'; IFS= read -r message; printf '\\nRECEIVED:%s' \"$message\"; exec sleep 30".into()],
            cwd: &dir.0, env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 100, rows: 30,
        }, |_| {}).unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Claude);
            task.run.hibernated = false;
            task.plan.input = Some("Plan approved. Start step 1.".into());
            Ok(())
        })
        .unwrap();
        crate::test_wait::timeout(async {
            while app.blocking_prompt("t1", &term).is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        deliver_inputs(&app).await;
        assert!(app.task("t1").unwrap().plan.input.is_some());
        term.typed_input(b"yes\r").unwrap();
        crate::test_wait::timeout(async {
            while app.blocking_prompt("t1", &term).is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Working, now_ms()),
        );
        deliver_inputs(&app).await;
        assert!(app.task("t1").unwrap().plan.input.is_some());
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        deliver_inputs(&app).await;
        assert!(app.task("t1").unwrap().plan.input.is_none());
        deliver_inputs(&app).await;
        crate::test_wait::timeout(async {
            while !term
                .lines(30)
                .join("\n")
                .contains("RECEIVED:Plan approved. Start step 1.")
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term.kill_and_wait().await;
    }

    #[test]
    fn ready_rejects_manual_and_started_steps() {
        let mut task = TaskRecord::default();
        task.plan.required = true;
        let mut step = Step::new("1".into(), "Build".into());
        step.status = StepStatus::InProgress;
        task.steps.push(step);
        assert!(ready_task(&mut task).is_err());
        task.steps[0].status = StepStatus::Pending;
        task.manual = true;
        assert!(ready_task(&mut task).is_err());
    }
}
