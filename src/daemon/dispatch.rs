use super::input::type_when_settled;
use super::{ApiError, ApiResult, App, ROOT, RootRecord, Shared, conflict};
use crate::agents;
use crate::git;
use crate::model::{
    Agent, AgentState, HostedRun, RunRecord, Session, TaskMarker, TaskRecord, TaskView,
    WorktreeSetup, now_ms,
};
use crate::monitor;
use crate::pty::{Host, Spawn};
use crate::pty_host::{
    discovery, runtime,
    wire::{Id, TerminalKind},
};
use crate::sessions;
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

impl App {
    pub(super) fn active_task_agents(&self) -> Vec<String> {
        let candidates: Vec<_> = {
            let store = self.store.lock().unwrap();
            let terms = self.terms.lock().unwrap();
            store
                .tasks
                .iter()
                .filter(|task| {
                    task.id != ROOT
                        && task.run.queued_dispatch.is_none()
                        && !task.manual
                        && task.agent.is_some_and(|agent| agent != Agent::Shell)
                        && (task.starting_reason.is_some()
                            || task.setup.as_ref().is_some_and(|setup| setup.running)
                            || terms
                                .get(&task.id)
                                .is_some_and(|term| term.exit_code().is_none() && !term.paused()))
                })
                .cloned()
                .collect()
        };
        let mut ids: Vec<_> = candidates
            .into_iter()
            .filter(|task| !self.worker_waiting_for_review(task))
            .map(|task| task.id)
            .collect();
        ids.sort();
        ids
    }

    pub(super) fn check_worker_capacity(&self, max_workers: usize) -> Result<(), ApiError> {
        let holders = self.active_task_agents();
        if holders.len() >= max_workers {
            return Err(conflict(format!(
                "worker limit reached ({} of {max_workers}: {}); hibernate or stop one, or raise max_workers",
                holders.len(),
                holders.join(", ")
            )));
        }
        Ok(())
    }

    /// Reviews outside `workspace` that are queued with their prep check done;
    /// one waiting on its check holds no slot.
    fn ready_reviews_ahead(&self, workspace: &str) -> usize {
        let workspace = self
            .workspace_host(workspace, "")
            .map_or_else(|_| workspace.to_owned(), |host| host.id);
        let tasks = self.store.lock().unwrap().tasks.clone();
        tasks
            .iter()
            .filter(|task| {
                task.workspace.as_deref().unwrap_or(&task.id) != workspace
                    && self.review_queued(task)
                    && (!self.has_git()
                        || task.prepared_steps == task.steps.len()
                        || task.workspace.as_deref() == Some(ROOT))
            })
            .count()
    }
}

#[derive(Deserialize)]
pub(super) struct Dispatch {
    #[serde(skip)]
    pub(super) queued_only: bool,
    #[serde(default)]
    pub(super) force: bool,
    #[serde(default)]
    pub(super) owns: Option<Vec<String>>,
    #[serde(default)]
    pub(super) shares: Option<Vec<String>>,
    #[serde(default)]
    pub(super) skip_setup: bool,
    #[serde(default)]
    pub(super) fresh: bool,
    pub(super) agent: Option<Agent>,
    pub(super) profile: Option<String>,
    #[serde(default)]
    pub(super) args: Vec<String>,
    /// Run in this task's worktree instead of a new one.
    #[serde(default)]
    pub(super) workspace: Option<String>,
    /// The CLI caller's `TREADLE_TASK`; recorded as the task's lead at first dispatch.
    #[serde(default)]
    pub(super) sender: Option<String>,
}

pub(super) const WAITING_FOR_SLOT: &str = "Waiting for a slot";

async fn queue_dispatch(
    app: &Shared,
    task: &TaskRecord,
    body: &Dispatch,
    viewport: Option<(u16, u16)>,
    agent: Agent,
    profile: Option<String>,
) -> ApiResult<TaskView> {
    let queued = app.with_task(&task.id, |saved| {
        let requested_at = saved
            .run
            .queued_dispatch
            .as_ref()
            .map_or_else(now_ms, |queued| queued.requested_at);
        saved.run.queued_dispatch = Some(crate::model::QueuedDispatch {
            agent: body.agent,
            profile: body.profile.clone(),
            args: body.args.clone(),
            workspace: body.workspace.clone(),
            force: body.force,
            skip_setup: body.skip_setup,
            fresh: body.fresh,
            viewport,
            requested_at,
        });
        saved.agent = Some(agent);
        saved.profile = profile;
        saved.workspace = body.workspace.clone().or_else(|| task.workspace.clone());
        saved.starting_reason = Some(WAITING_FOR_SLOT.into());
        saved.run.running = false;
        saved.run.hibernated = false;
        saved.run.paused = false;
        saved.run.resume_on_launch = false;
        saved.run.stopped = false;
        Ok(saved.clone())
    })?;
    app.flush_store_durable().await?;
    Ok(Json(app.view(&queued)))
}

pub(super) fn schedule_queued(app: &Shared) {
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let max_workers = app.config.lock().unwrap().max_workers;
    let free = max_workers.saturating_sub(app.active_task_agents().len());
    if free == 0 {
        return;
    }
    let mut tasks: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| !task.settled)
        .filter_map(|task| {
            task.run.queued_dispatch.clone().map(|queued| {
                let workspace = queued
                    .workspace
                    .as_deref()
                    .or(task.workspace.as_deref())
                    .unwrap_or(&task.id)
                    .to_owned();
                (task.id.clone(), queued, workspace)
            })
        })
        .collect();
    tasks.sort_by_key(|(_, queued, _)| queued.requested_at);
    // One launch per tick preserves arrival order and avoids contending on slots.
    // Ready reviews take freed slots first; schedule_reviews launches them.
    if let Some((id, queued, _)) = tasks
        .into_iter()
        .find(|(_, _, workspace)| app.ready_reviews_ahead(workspace) < free)
    {
        let app = app.clone();
        tokio::spawn(async move {
            let result = dispatch_at_size(
                State(app.clone()),
                UrlPath(id.clone()),
                Json(Dispatch {
                    queued_only: true,
                    force: queued.force,
                    owns: None,
                    shares: None,
                    skip_setup: queued.skip_setup,
                    fresh: queued.fresh,
                    agent: queued.agent,
                    profile: queued.profile,
                    args: queued.args,
                    workspace: queued.workspace,
                    sender: None,
                }),
                queued.viewport,
            )
            .await;
            if let Err(error) = result {
                if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let _ = app.with_task(&id, |task| {
                    task.run.queued_dispatch = None;
                    task.starting_reason = None;
                    task.warnings
                        .push(format!("Queued dispatch could not start: {}", error.1));
                    Ok(())
                });
            }
        });
    }
}

pub(super) async fn dispatch(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Dispatch>,
) -> ApiResult<TaskView> {
    dispatch_at_size(State(app), UrlPath(id), Json(body), None).await
}

pub(super) async fn dispatch_at_size(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Dispatch>,
    viewport: Option<(u16, u16)>,
) -> ApiResult<TaskView> {
    dispatch_with_wait(
        State(app),
        UrlPath(id),
        Json(body),
        viewport,
        Duration::from_secs(120),
    )
    .await
}

async fn dispatch_with_wait(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Dispatch>,
    viewport: Option<(u16, u16)>,
    discovery_wait: Duration,
) -> ApiResult<TaskView> {
    if id == ROOT {
        return Ok(Json(
            start_root_with(
                &app,
                body.agent,
                body.profile.as_deref(),
                &body.args,
                body.fresh,
            )
            .await?,
        ));
    }
    let lifecycle = app.lifecycle(&id);
    let guard = Arc::new(lifecycle.lock_owned().await);
    dispatch_locked(app, id, body, viewport, discovery_wait, guard).await
}

pub(super) async fn dispatch_locked(
    app: Shared,
    id: String,
    body: Dispatch,
    viewport: Option<(u16, u16)>,
    discovery_wait: Duration,
    guard: Arc<tokio::sync::OwnedMutexGuard<()>>,
) -> ApiResult<TaskView> {
    super::restore::reconcile_agent(&app, &id).await?;
    let mut task = app.task(&id)?;
    let mut spec_approval = None;
    if body.queued_only && task.run.queued_dispatch.is_none() {
        return Ok(Json(app.view(&task)));
    }
    if task.settled {
        return Err(conflict("unsettle the task before dispatching it"));
    }
    if task.dispatched_at.is_none()
        && let Some(path) = &task.spec
    {
        let parsed = crate::specs::read_task(&app.repo, path)
            .map_err(|error| ApiError(StatusCode::BAD_REQUEST, format!("{error:#}")))?;
        if parsed.status != "active" {
            return Err(conflict(format!(
                "task spec {} is draft; set status: active before dispatch",
                path.display()
            )));
        }
        spec_approval = Some(parsed.approve_plan);
        task.title = parsed.title;
        task.module = parsed.parent;
        task.profile = parsed.profile;
        task.prompt = parsed.prompt;
        task.acceptance = parsed.acceptance;
        task.steps.clear();
        for title in parsed.steps {
            task.add_step_with_origin(title, None, crate::model::StepOrigin::Spec);
        }
    }
    if let Some(owns) = &body.owns {
        task.owns = owns.clone();
    }
    if let Some(shares) = &body.shares {
        task.shares = shares.clone();
    }
    crate::path_ownership::validate(&task.owns)
        .and_then(|_| crate::path_ownership::validate(&task.shares))
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let host = match body.workspace.as_deref().or(task.workspace.as_deref()) {
        Some(workspace) => Some(app.workspace_host(workspace, &id)?),
        None => None,
    };
    if let Some(host) = &host {
        super::stages::wait::ensure_not_waiting(host)?;
    }
    let _starting = app.starting(&id);
    {
        let terms = app.terms.lock().unwrap();
        if terms.get(&id).is_some_and(|t| t.exit_code().is_none()) {
            return Err(conflict(format!("{id} already has a running agent")));
        }
    }
    // Serialize membership checks across simultaneous joins to the same worktree.
    let workspace_key = format!(
        "workspace:{}",
        host.as_ref().map(|h| h.id.as_str()).unwrap_or(&id)
    );
    let _workspace_join = app.lifecycle(&workspace_key).lock_owned().await;
    if let Some(worktree) = host
        .as_ref()
        .and_then(|h| h.worktree.as_ref())
        .or(task.worktree.as_ref())
    {
        let peers: Vec<_> = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|p| p.id != id && !p.settled && p.worktree.as_ref() == Some(worktree))
            .cloned()
            .collect();
        task.warnings = crate::path_ownership::join(&task, &peers, worktree, body.force)
            .map_err(|e| conflict(e.to_string()))?;
    }
    app.with_task(&id, |saved| {
        if saved.dispatched_at.is_none() && task.spec.is_some() {
            saved.title = task.title.clone();
            saved.module = task.module.clone();
            saved.profile = task.profile.clone();
            saved.prompt = task.prompt.clone();
            saved.acceptance = task.acceptance.clone();
            saved.steps = task.steps.clone();
        }
        if saved.dispatched_at.is_none() && saved.lead.is_none() && !body.queued_only {
            saved.lead = body.sender.clone().filter(|sender| *sender != id);
        }
        saved.owns = task.owns.clone();
        saved.shares = task.shares.clone();
        saved.warnings = task.warnings.clone();
        Ok(())
    })?;
    let config = app.reload_config();
    let _capacity_guard = app.lifecycle("worker-slots").lock_owned().await;
    if !body.fresh
        && task.setup.is_none()
        && task.worktree.is_some()
        && body
            .workspace
            .as_ref()
            .is_none_or(|workspace| task.workspace.as_ref() == Some(workspace))
        && body
            .profile
            .as_ref()
            .is_none_or(|profile| task.profile.as_ref() == Some(profile))
        && let Some(session) = task.run.session.clone()
        && body.agent.is_none_or(|agent| agent == session.agent)
    {
        let worktree = task.worktree.as_ref().unwrap();
        if app.has_git() {
            git::verify_worktree(worktree, &app.common, task.branch.as_deref(), false)
                .await
                .map_err(|error| {
                    conflict(format!(
                        "Cannot use worktree {}: {error:#}",
                        worktree.display()
                    ))
                })?;
        }
        if task.settled {
            return Err(conflict("unsettle the task before resuming it"));
        }
        if session.agent != Agent::Shell {
            if let Err(error) = app.check_worker_capacity(config.max_workers) {
                if task.review_of.is_some()
                    || (body.queued_only && task.run.queued_dispatch.is_none())
                {
                    return Err(error);
                }
                return queue_dispatch(
                    &app,
                    &task,
                    &body,
                    viewport,
                    session.agent,
                    task.profile.clone(),
                )
                .await;
            }
        }
        let mut args = task.run.launch_args;
        args.extend(body.args);
        spawn_run(&app, &id, session.agent, args, Some(session), true).await?;
        return Ok(Json(app.view(&app.task(&id)?)));
    }
    let mut resolved = config
        .resolve(
            &app.native_profiles.lock().unwrap(),
            body.agent,
            body.profile.as_deref(),
            task.profile.as_deref(),
        )
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    if body.agent.is_none()
        && body.profile.is_none()
        && ((task.setup.is_some() && body.args.is_empty())
            || (body.fresh && task.agent.is_some() && task.profile.is_none()))
    {
        // Recovery and an unqualified fresh launch retain the selected CLI recipe.
        resolved.agent = task.agent.unwrap_or(resolved.agent);
        resolved.args = task.run.launch_args.clone();
        resolved.profile = task.profile.clone();
        resolved.approval = task.approval;
    }
    let agent = resolved.agent;
    let mut args = resolved.args;
    args.extend(body.args.clone());
    let adapter = config.registry()?.get(agent)?;
    let (args, approval) = agents::checked_approval_args(
        &adapter,
        &args,
        resolved.approval,
        config.allow_yolo,
        task.review_of.is_some(),
    )?;
    let kickoff = (!task.manual).then(|| agents::kickoff(&task.brief_name()));
    agents::launch(&adapter, &app.exe, &args, kickoff.as_deref())
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    if agent != Agent::Shell
        && let Err(error) = app.check_worker_capacity(config.max_workers)
    {
        if task.review_of.is_some() || (body.queued_only && task.run.queued_dispatch.is_none()) {
            return Err(error);
        }
        return queue_dispatch(
            &app,
            &task,
            &body,
            viewport,
            agent,
            resolved.profile.clone(),
        )
        .await;
    }
    let about = if let Some(profile) = resolved.profile.as_deref() {
        let native = app.native_profiles.lock().unwrap();
        config
            .profiles
            .get(profile)
            .or_else(|| native.get(profile))
            .map(|p| p.about.clone())
    } else {
        None
    };

    let (worktree, branch, base_sha) = match &host {
        Some(host) if host.id == ROOT => (
            app.repo.clone(),
            if app.has_git() {
                git::run_git(&app.repo, &["symbolic-ref", "--short", "HEAD"])
                    .await
                    .ok()
            } else {
                None
            },
            if app.has_git() {
                git::head_sha(&app.repo).await.ok()
            } else {
                None
            },
        ),
        Some(host) => (
            host.worktree
                .clone()
                .expect("workspace_host checks the worktree"),
            host.branch.clone(),
            if app.has_git() {
                Some(match &host.base_sha {
                    Some(sha) => sha.clone(),
                    None => git::head_sha(&app.repo).await?,
                })
            } else {
                None
            },
        ),
        None => (
            match &task.worktree {
                Some(path) => path.clone(),
                None if !app.has_git() => app.dot.join("worktrees").join(
                    task.branch
                        .as_deref()
                        .and_then(|branch| branch.strip_prefix("treadle/"))
                        .unwrap_or(&id),
                ),
                None => crate::worktrees::root(
                    &app.repo,
                    config.worktree_dir.as_deref(),
                    dirs::home_dir().as_deref(),
                )
                .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?
                .join(
                    task.branch
                        .as_deref()
                        .and_then(|branch| branch.strip_prefix("treadle/"))
                        .unwrap_or(&id),
                ),
            },
            app.has_git().then(|| {
                task.branch
                    .clone()
                    .unwrap_or_else(|| format!("treadle/{id}"))
            }),
            if app.has_git() {
                Some(match &task.base_sha {
                    Some(sha) => sha.clone(),
                    None => git::head_sha(&app.repo).await.map_err(|_| {
                        ApiError(
                            StatusCode::BAD_REQUEST,
                            "Make a first commit; workspaces branch from it.".into(),
                        )
                    })?,
                })
            } else {
                None
            },
        ),
    };
    if host.is_none() && task.worktree.is_none() {
        if let Some(name) = task
            .branch
            .as_deref()
            .and_then(|branch| branch.strip_prefix("treadle/"))
            .filter(|name| *name != id)
        {
            super::tasks::check_name(&app, &app.store.lock().unwrap(), name, Some(&id))?;
        }
    }
    let worktree_exists = match tokio::fs::symlink_metadata(&worktree).await {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(conflict(format!(
                "Cannot inspect worktree {}: {error}",
                worktree.display()
            )));
        }
    };
    if app.has_git() && worktree_exists {
        let own_worktree = host.is_none() && task.worktree.as_ref() == Some(&worktree);
        git::verify_worktree(&worktree, &app.common, branch.as_deref(), !own_worktree)
            .await
            .map_err(|error| {
                conflict(format!(
                    "Cannot use worktree {}: {error:#}",
                    worktree.display()
                ))
            })?;
    }
    if !app.has_git() && worktree_exists && host.as_ref().is_none_or(|host| host.id != ROOT) {
        super::folder_workspaces::verify(&app.repo, &worktree)
            .map_err(|error| conflict(format!("Cannot use folder workspace: {error:#}")))?;
    }
    if app.has_git() {
        git::ensure_excluded(&app.common, ".treadle/").await?;
    }
    if host.is_none() && !worktree_exists {
        tokio::fs::create_dir_all(worktree.parent().expect("worktree has a parent"))
            .await
            .map_err(anyhow::Error::from)?;
        if !app.has_git() {
            super::folder_workspaces::create(&app, &worktree).await?;
        } else {
            git::create_worktree(
                &app.repo,
                branch.as_deref().unwrap(),
                &worktree,
                base_sha.as_deref().unwrap(),
            )
            .await?;
        }
    }
    // Smith's brief goes into the worktree's project config; keep it out of diffs.
    if app.has_git() {
        git::ensure_excluded(&app.common, ".smith/config.toml").await?;
    }

    let needs_setup = host.is_none()
        && !body.skip_setup
        && (task.setup.is_some()
            || (!worktree_exists
                && ((app.has_git()
                    && app.repo.join(".worktreeinclude").symlink_metadata().is_ok())
                    || config.worktree_setup.is_some())));
    let setup = needs_setup.then(|| {
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        app.setups.lock().unwrap().insert(id.clone(), cancel);
        (
            SetupRegistration {
                app: app.clone(),
                id: id.clone(),
            },
            cancelled,
        )
    });
    let copy_pending = app.has_git()
        && (!worktree_exists || task.setup.as_ref().is_some_and(|setup| setup.copy_pending));
    crate::worktree_setup::metadata_dir(&worktree)?;
    let task = app.with_task(&id, |t| {
        t.agent = Some(agent);
        t.profile = resolved.profile.clone();
        t.approval = approval;
        t.workspace = host.as_ref().map(|h| h.id.clone());
        t.worktree = Some(worktree.clone());
        t.branch = branch.clone();
        t.base_sha = base_sha.clone();
        if t.base_branch.is_none() {
            t.base_branch = git::local_branch(&app.repo);
        }
        if t.dispatched_at.is_none()
            && !t.manual
            && let Some(policy) = spec_approval
        {
            t.plan.required = super::tasks::spec_plan_required(
                &app,
                &config,
                t.approve_plan,
                policy,
                resolved.profile.as_deref(),
            );
        }
        t.dispatched_at = Some(now_ms());
        t.run.queued_dispatch = None;
        t.starting_reason = None;
        if let Some(stage) = &mut t.stage {
            stage.queued = false;
            stage.reason = None;
        }
        t.exit_code = None;
        t.setup = needs_setup.then_some(WorktreeSetup {
            running: true,
            copy_pending,
            error: None,
        });
        if needs_setup {
            t.run.running = false;
            t.run.hibernated = false;
            t.run.paused = false;
        }
        t.run.launch_args = args.clone();
        Ok(t.clone())
    })?;
    let dot = worktree.join(".treadle");
    app.flush_store_durable().await?;
    tokio::fs::create_dir_all(&dot)
        .await
        .map_err(anyhow::Error::from)?;
    // task.json names the worktree's owner; an agent sharing it keeps its own files.
    if host.is_none() {
        let marker = TaskMarker {
            task_id: id.clone(),
            repo: app.repo.clone(),
        };
        tokio::fs::write(
            dot.join("task.json"),
            serde_json::to_vec_pretty(&marker).unwrap(),
        )
        .await
        .map_err(anyhow::Error::from)?;
    } else if host.as_ref().is_some_and(|host| host.id == ROOT) {
        // Local step reporting needs a marker even without an agent in Default.
        use tokio::io::AsyncWriteExt as _;
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dot.join("task.json"))
            .await
        {
            Ok(mut file) => file
                .write_all(
                    &serde_json::to_vec_pretty(&TaskMarker {
                        task_id: ROOT.into(),
                        repo: app.repo.clone(),
                    })
                    .unwrap(),
                )
                .await
                .map_err(anyhow::Error::from)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(anyhow::Error::from(error).into()),
        }
    }
    for message in &task.warnings {
        crate::client::append_event(
            &dot,
            &crate::model::events_name(&task.id, task.workspace.is_some()),
            &crate::model::AgentEvent::Warning {
                message: message.clone(),
            },
        )?;
    }
    if let Some((registration, cancelled)) = setup {
        let view = app.view(&task);
        drop(_starting);
        let app = app.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let _registration = registration;
            let _starting = app.starting(&id);
            let result =
                setup_and_launch(&app, &task, args, about.as_deref(), &config, cancelled).await;
            if let Err(error) = result {
                let message = error.1;
                crate::worktree_setup::append_error(&worktree, &message);
                let _ = app.with_task(&id, |task| {
                    if let Some(setup) = &mut task.setup {
                        setup.running = false;
                        setup.error = Some(message);
                    }
                    Ok(())
                });
            }
        });
        return Ok(Json(view));
    }
    if matches!(agent, Agent::Codex | Agent::Smith) {
        if let Some(peer) = pending_discovery(&app, &id, &worktree) {
            let reason = format!("waiting for {peer}'s session");
            let queued = app.with_task(&id, |task| {
                task.starting_reason = Some(reason);
                Ok(task.clone())
            })?;
            let view = app.view(&queued);
            let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
            app.setups.lock().unwrap().insert(id.clone(), cancel);
            let registration = SetupRegistration {
                app: app.clone(),
                id: id.clone(),
            };
            drop(_starting);
            let app = app.clone();
            tokio::spawn(async move {
                let _guard = guard;
                let _registration = registration;
                let _starting = app.starting(&id);
                let result = tokio::select! {
                    biased;
                    _ = &mut cancelled => None,
                    result = staggered_launch(&app, &task, args, about.as_deref(), viewport, discovery_wait) => Some(result),
                };
                let failed = matches!(result, Some(Err(_)));
                if let Some(Err(error)) = result {
                    let _ =
                        launch_warning(&app, &id, format!("agent could not start: {}", error.1));
                }
                let _ = app.with_task(&id, |task| {
                    task.starting_reason = None;
                    if failed {
                        task.run.running = false;
                        task.exit_code = Some(1);
                    }
                    Ok(())
                });
            });
            return Ok(Json(view));
        }
    }
    launch_task(&app, &task, args, about.as_deref(), viewport).await?;
    let task = app.task(&id)?;
    Ok(Json(app.view(&task)))
}

fn pending_discovery(app: &Shared, joining: &str, cwd: &std::path::Path) -> Option<String> {
    let tasks = app.store.lock().unwrap().tasks.clone();
    let starting = app.starting.lock().unwrap().clone();
    let mut pending: Vec<_> = tasks
        .iter()
        .filter(|task| {
            task.id != joining
                && !task.settled
                && task.worktree.as_deref() == Some(cwd)
                && task.run.session.is_none()
                && matches!(task.agent, Some(Agent::Codex | Agent::Smith))
                && !task.run.stopped
                && !task.run.hibernated
                && ((task.run.running && task.run.started_at.is_some())
                    || (starting.contains(&task.id) && task.starting_reason.is_none()))
        })
        .filter(|task| {
            app.term(&task.id)
                .is_none_or(|term| term.exit_code().is_none())
        })
        .map(|task| task.id.clone())
        .collect();
    if joining != ROOT && app.repo == cwd {
        let root = app.root.lock().unwrap();
        if matches!(root.agent, Some(Agent::Codex | Agent::Smith))
            && root.run.session.is_none()
            && !root.run.stopped
            && !root.run.hibernated
            && ((root.run.running && root.run.started_at.is_some()) || starting.contains(ROOT))
            && app.term(ROOT).is_none_or(|term| term.exit_code().is_none())
        {
            pending.push(ROOT.into());
        }
    }
    pending.sort();
    pending.into_iter().next()
}

fn launch_warning(app: &Shared, id: &str, message: String) -> Result<(), ApiError> {
    eprintln!("treadle: {message}");
    let task = app.with_task(id, |task| {
        task.warnings.push(message.clone());
        Ok(task.clone())
    })?;
    if let Some(events) = task.events_file() {
        crate::client::append_event(
            events.parent().unwrap(),
            events.file_name().unwrap().to_str().unwrap(),
            &crate::model::AgentEvent::Warning { message },
        )?;
    }
    Ok(())
}

async fn staggered_launch(
    app: &Shared,
    task: &TaskRecord,
    args: Vec<String>,
    about: Option<&str>,
    viewport: Option<(u16, u16)>,
    timeout: Duration,
) -> Result<(), ApiError> {
    let cwd = task.worktree.as_deref().expect("dispatch set the worktree");
    let deadline = tokio::time::Instant::now() + timeout;
    let gate = app.lifecycle(&format!("discovery:{}", cwd.display()));
    let serial = tokio::time::timeout_at(deadline, gate.lock_owned())
        .await
        .ok();
    loop {
        if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(conflict("daemon is shutting down"));
        }
        let Some(peer) = pending_discovery(app, &task.id, cwd) else {
            break;
        };
        let reason = format!("waiting for {peer}'s session");
        if app.task(&task.id)?.starting_reason.as_deref() != Some(&reason) {
            app.with_task(&task.id, |task| {
                task.starting_reason = Some(reason);
                Ok(())
            })?;
        }
        if tokio::time::Instant::now() >= deadline {
            launch_warning(
                app,
                &task.id,
                format!(
                    "session discovery timed out after {}s: starting {} while waiting for {peer}'s session",
                    timeout.as_secs_f64(),
                    task.id
                ),
            )?;
            break;
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + Duration::from_millis(100)),
        )
        .await;
    }
    app.with_task(&task.id, |task| {
        task.starting_reason = None;
        Ok(())
    })?;
    let result = launch_task(app, task, args, about, viewport).await;
    drop(serial);
    result
}

fn refresh_path_briefs(app: &Shared, task: &TaskRecord) {
    let peers = app.store.lock().unwrap().tasks.clone();
    for peer in peers
        .iter()
        .filter(|p| p.id != task.id && !p.settled && p.worktree == task.worktree)
    {
        let Some(worktree) = &peer.worktree else {
            continue;
        };
        let path = worktree.join(".treadle").join(peer.brief_name());
        let Ok(mut brief) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(start) = brief.find("\n<!-- treadle:paths -->") {
            if let Some(end) = brief[start..].find("<!-- /treadle:paths -->\n") {
                brief.replace_range(
                    start..start + end + "<!-- /treadle:paths -->\n".len(),
                    &agents::paths_md(peer, &peers),
                );
                if let Err(error) = std::fs::write(path, brief) {
                    eprintln!("treadle: refresh {} paths: {error}", peer.id);
                }
            }
        }
    }
}

struct SetupRegistration {
    app: Shared,
    id: String,
}

impl Drop for SetupRegistration {
    fn drop(&mut self) {
        self.app.setups.lock().unwrap().remove(&self.id);
    }
}

async fn setup_and_launch(
    app: &Shared,
    task: &TaskRecord,
    args: Vec<String>,
    about: Option<&str>,
    config: &crate::config::Config,
    mut cancelled: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), ApiError> {
    check_setup_cancelled(&mut cancelled)?;
    let worktree = task.worktree.as_ref().expect("dispatch set the worktree");
    let mut log = crate::worktree_setup::create_log(worktree)?;
    if task.setup.as_ref().is_some_and(|setup| setup.copy_pending) {
        let copied = crate::worktree_setup::copy_included(&app.repo, worktree).await?;
        use std::io::Write as _;
        writeln!(log, "Copied {copied} local files from .worktreeinclude.")
            .map_err(anyhow::Error::from)?;
        app.with_task(&task.id, |task| {
            if let Some(setup) = &mut task.setup {
                setup.copy_pending = false;
            }
            Ok(())
        })?;
    }
    check_setup_cancelled(&mut cancelled)?;
    if let Some(command) = config
        .worktree_setup
        .as_deref()
        .filter(|command| !command.trim().is_empty())
    {
        let env = agents::env(
            &task.id,
            worktree,
            &app.exe,
            &app.terminal_settings.read().unwrap(),
            &config.agent_env,
        );
        let setup = crate::worktree_setup::run_command(
            worktree,
            command,
            Duration::from_secs(config.worktree_setup_timeout),
            &log,
            &env,
        );
        tokio::select! {
            biased;
            _ = &mut cancelled => return Err(conflict("worktree setup was cancelled")),
            result = setup => result?,
        }
    }
    check_setup_cancelled(&mut cancelled)?;
    // Keep the setup gate closed until all preparation has finished.
    launch_task(app, task, args, about, None).await?;
    app.with_task(&task.id, |task| {
        task.setup = None;
        Ok(())
    })?;
    Ok(())
}

fn check_setup_cancelled(
    cancelled: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<(), ApiError> {
    match cancelled.try_recv() {
        Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Ok(()),
        _ => Err(conflict("worktree setup was cancelled")),
    }
}

async fn launch_task(
    app: &Shared,
    task: &TaskRecord,
    args: Vec<String>,
    about: Option<&str>,
    viewport: Option<(u16, u16)>,
) -> Result<(), ApiError> {
    let dot = task
        .worktree
        .as_ref()
        .expect("dispatch set the worktree")
        .join(".treadle");
    let task = super::stages::with_results(app, task).await?;
    super::memory::sync(app)?;
    let brief =
        agents::task_md_with_peers(&task, &app.exe, about, &app.store.lock().unwrap().tasks);
    tokio::fs::write(dot.join(task.brief_name()), brief)
        .await
        .map_err(anyhow::Error::from)?;
    refresh_path_briefs(app, &task);
    let events = task.events_file().expect("dispatch set the worktree");
    let offset = match tokio::fs::metadata(&events).await {
        Ok(m) => m.len(),
        Err(_) => {
            tokio::fs::write(&events, b"")
                .await
                .map_err(anyhow::Error::from)?;
            0
        }
    };
    app.with_task(&task.id, |t| {
        t.events_offset = offset;
        Ok(())
    })?;
    spawn_run_at_size(
        app,
        &task.id,
        task.agent.expect("dispatch set the agent"),
        args,
        None,
        false,
        false,
        viewport,
    )
    .await
}

/// Start the selected profile in Default without a task brief or kickoff.
async fn start_root_with(
    app: &Shared,
    explicit: Option<Agent>,
    profile: Option<&str>,
    extra: &[String],
    fresh: bool,
) -> std::result::Result<TaskView, ApiError> {
    let lifecycle = app.lifecycle(ROOT);
    let _guard = lifecycle.lock().await;
    super::restore::reconcile_agent(app, ROOT).await?;
    if app.term(ROOT).is_some_and(|t| t.exit_code().is_none()) {
        return Err(conflict("Default already has a running agent"));
    }
    let _starting = app.starting(ROOT);
    let config = app.reload_config();
    let (saved, saved_profile) = {
        let root = app.root.lock().unwrap();
        (root.run.clone(), root.profile.clone())
    };
    if fresh
        && explicit.is_none()
        && profile.is_none()
        && let Some(session) = saved.session.as_ref()
    {
        let mut args = saved.launch_args;
        args.extend_from_slice(extra);
        spawn_run(app, ROOT, session.agent, args, None, false).await?;
        return Ok(app.root_view(app.overall()));
    }
    if !fresh
        && profile.is_none_or(|profile| saved_profile.as_deref() == Some(profile))
        && let Some(session) = saved.session
        && explicit.is_none_or(|agent| agent == session.agent)
    {
        let mut args = saved.launch_args;
        args.extend_from_slice(extra);
        spawn_run(app, ROOT, session.agent, args, Some(session), true).await?;
        return Ok(app.root_view(app.overall()));
    }
    let resolved = config
        .resolve(
            &app.native_profiles.lock().unwrap(),
            explicit,
            profile,
            None,
        )
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let agent = resolved.agent;
    let mut args = resolved.args;
    args.extend_from_slice(extra);
    let adapter = config.registry()?.get(agent)?;
    let (args, approval) = agents::checked_approval_args(
        &adapter,
        &args,
        resolved.approval,
        config.allow_yolo,
        false,
    )?;

    let marker = TaskMarker {
        task_id: ROOT.into(),
        repo: app.repo.clone(),
    };
    tokio::fs::write(
        app.dot.join("task.json"),
        serde_json::to_vec_pretty(&marker).unwrap(),
    )
    .await
    .map_err(anyhow::Error::from)?;
    let events = app.dot.join("events.jsonl");
    let offset = match tokio::fs::metadata(&events).await {
        Ok(m) => m.len(),
        Err(_) => {
            tokio::fs::write(&events, b"")
                .await
                .map_err(anyhow::Error::from)?;
            0
        }
    };
    let branch = git::run_git(&app.repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .ok();
    if let Some(previous) = app.term(ROOT) {
        super::lifecycle::release_agent_host(app, ROOT, &previous).await?;
    }
    *app.root.lock().unwrap() = RootRecord {
        run: RunRecord::default(),
        agent: Some(agent),
        profile: resolved.profile,
        approval,
        dispatched_at: Some(now_ms()),
        branch,
        events_offset: offset,
    };
    spawn_run(app, ROOT, agent, args, None, false).await?;
    Ok(app.root_view(app.overall()))
}

pub(super) async fn spawn_run(
    app: &Shared,
    id: &str,
    agent: Agent,
    base_args: Vec<String>,
    session: Option<Session>,
    resume: bool,
) -> std::result::Result<(), ApiError> {
    spawn_run_with(app, id, agent, base_args, session, resume, false).await
}

pub(super) async fn spawn_run_with(
    app: &Shared,
    id: &str,
    agent: Agent,
    base_args: Vec<String>,
    session: Option<Session>,
    resume: bool,
    bare: bool,
) -> std::result::Result<(), ApiError> {
    spawn_run_at_size(app, id, agent, base_args, session, resume, bare, None).await
}

async fn spawn_run_at_size(
    app: &Shared,
    id: &str,
    agent: Agent,
    base_args: Vec<String>,
    session: Option<Session>,
    resume: bool,
    bare: bool,
    viewport: Option<(u16, u16)>,
) -> std::result::Result<(), ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return spawn_run_at_size_blocking(
            app, id, agent, base_args, session, resume, bare, viewport,
        )
        .await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(spawn_run_at_size_blocking(
            &app, &id, agent, base_args, session, resume, bare, viewport,
        ))
    })
    .await
}

async fn spawn_run_at_size_blocking(
    app: &Shared,
    id: &str,
    agent: Agent,
    base_args: Vec<String>,
    session: Option<Session>,
    resume: bool,
    bare: bool,
    viewport: Option<(u16, u16)>,
) -> std::result::Result<(), ApiError> {
    let _starting = app.starting(id);
    super::restore::reconcile_agent(app, id).await?;
    if app.term(id).is_some_and(|term| term.exit_code().is_none()) {
        return Err(conflict(
            "agent is still running; stop it before launching another run",
        ));
    }
    let previous_terminal = app.run(id)?.hosted.and_then(|_| app.term(id));
    let _update_guard = super::agent_updates::launch_guard(app, Some(agent))?;
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(conflict("daemon is shutting down"));
    }
    let cwd = run_cwd(app, id)?;
    if app.has_git() {
        let hook_key = format!("hooks:{}", cwd.display());
        let _hooks = app.lifecycle(&hook_key).lock_owned().await;
        let tasks = app.store.lock().unwrap().tasks.clone();
        crate::commit_guard::install(&app.repo, &cwd, &tasks, &app.exe).await?;
    }
    let requested = if id == ROOT {
        app.root.lock().unwrap().approval
    } else {
        app.task(id)?.approval
    };
    let config = app.config.lock().unwrap().clone();
    let allow_yolo = config.allow_yolo;
    let mut adapter = config.registry()?.get(agent)?;
    let task = if id == ROOT {
        None
    } else {
        Some(app.task(id)?)
    };
    let reviewing = task.as_ref().is_some_and(|task| task.review_of.is_some());
    let mut configured_args = adapter.args.clone();
    configured_args.extend_from_slice(&base_args);
    adapter.args.clear();
    let (configured_args, approval) = agents::checked_approval_args(
        &adapter,
        &configured_args,
        requested,
        allow_yolo,
        reviewing,
    )?;
    let saved_args =
        agents::checked_approval_args(&adapter, &base_args, approval, allow_yolo, reviewing)?.0;
    let session = if !resume {
        sessions::prepare(&adapter, &cwd).await?
    } else {
        session
    };
    let previous: Vec<String> =
        if !resume && adapter.session.strategy == crate::adapters::Strategy::Discovered {
            sessions::candidates(&adapter, &cwd)
                .await
                .into_iter()
                .map(|s| s.0)
                .collect()
        } else {
            Vec::new()
        };
    let mut args = configured_args;
    let selected_profile = if id == ROOT {
        app.root.lock().unwrap().profile.clone()
    } else {
        app.task(id)?.profile
    };
    let computer_use = selected_profile.as_ref().is_some_and(|name| {
        let config = app.config.lock().unwrap();
        let native = app.native_profiles.lock().unwrap();
        config
            .profiles
            .get(name)
            .or_else(|| native.get(name))
            .is_some_and(|p| p.computer_use)
    });
    agents::computer_use_args(agent, computer_use, &app.exe, id, &mut args)?;
    let (brief_file, shared, reviewing, manual) = if id == ROOT {
        (String::new(), false, false, true)
    } else {
        let task = app.task(id)?;
        (
            task.brief_name(),
            task.workspace.is_some(),
            task.review_of.is_some(),
            task.manual,
        )
    };
    if app.has_git() && !reviewing {
        agents::sandbox_args(&adapter, approval, &cwd, &mut args).await?;
    }
    agents::persistent_args(
        &adapter,
        &app.exe,
        id,
        &cwd,
        (!manual && !bare && !resume).then_some(brief_file.as_str()),
        shared,
        reviewing,
        &mut args,
    )
    .await?;
    let kickoff = if manual || bare {
        None
    } else if reviewing {
        Some(agents::review_kickoff(&brief_file))
    } else {
        Some(agents::kickoff(&brief_file))
    };
    let mut launch = agents::session_launch(
        &adapter,
        &app.exe,
        &args,
        kickoff.as_deref(),
        session.as_ref(),
        resume,
    )?;
    let model = selected_profile
        .as_ref()
        .and_then(|name| {
            config
                .profiles
                .get(name)
                .cloned()
                .or_else(|| app.native_profiles.lock().unwrap().get(name).cloned())
        })
        .and_then(|p| p.model)
        .unwrap_or_default();
    let session_id = session.as_ref().map_or("", |session| session.id.as_str());
    let brief = if manual || bare || resume {
        String::new()
    } else {
        agents::brief_text(&app.exe, id, &cwd, &brief_file, reviewing)
    };
    let worktree = cwd.to_string_lossy();
    let values = [
        ("model", model.as_str()),
        ("id", session_id),
        ("brief", brief.as_str()),
        (
            "kickoff",
            if resume {
                ""
            } else {
                kickoff.as_deref().unwrap_or("")
            },
        ),
        ("worktree", worktree.as_ref()),
    ];
    launch.args = crate::adapters::expand(&launch.args, &values);
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(conflict("daemon is shutting down"));
    }
    let started = now_ms();
    if !resume {
        if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(id) {
            queue.clear();
        }
    }
    app.review_exits.lock().unwrap().remove(id);
    let host = app.pty_host()?;
    let binding = host_binding(&host)?;
    app.with_run(id, |run| {
        run.hosted = Some(binding.clone());
        run.reattached = false;
        run.session = session.clone();
        run.previous_sessions = previous;
        run.launch_args = saved_args;
        run.last_progress_at = Some(started);
        run.started_at = Some(started);
        run.hibernated = false;
        run.paused = false;
        run.running = true;
        run.stopped = false;
    })?;
    if id == ROOT {
        let mut root = app.root.lock().unwrap();
        root.approval = approval;
        app.persist_root(&root);
    } else {
        app.with_task(id, |t| {
            t.approval = approval;
            t.exit_code = None;
            t.run.queued_dispatch = None;
            t.starting_reason = None;
            Ok(())
        })?;
    }
    app.flush_store_durable().await?;
    {
        let mut states = app.agent_states.lock().unwrap();
        if let Some(state) = initial_agent_state(&adapter, resume) {
            states.insert(id.into(), monitor::HookState::new(state, started));
        } else {
            states.remove(id);
        }
    }
    app.compacting.lock().unwrap().remove(id);
    let mut activity = monitor::Activity::default();
    activity.progress(started);
    app.activity.lock().unwrap().insert(id.into(), activity);
    if !resume {
        app.snapshots.lock().unwrap().remove(id);
    }
    let mut env = agents::session_env(
        &adapter,
        id,
        &cwd,
        &app.exe,
        &app.terminal_settings.read().unwrap(),
        &config.agent_env,
    );
    for (_, value) in &mut env {
        *value = crate::adapters::expand(std::slice::from_ref(value), &values).remove(0);
    }
    let (cols, rows) = viewport.unwrap_or_else(|| *app.term_size.lock().unwrap());
    let result = host.create_info(
        Id::new(binding.nonce.clone()).map_err(anyhow::Error::msg)?,
        agent_terminal_kind(agent),
        app.host_owner(id)?,
        Spawn {
            program: &launch.program,
            args: &launch.args,
            cwd: &cwd,
            env: &env,
            cols,
            rows,
        },
        &app.terminal_settings.read().unwrap(),
    );
    let info = match result {
        Ok(info) => info,
        Err(e) => {
            if e.is::<crate::pty_host::client::RemoteError>() {
                app.with_run(id, |run| {
                    if run
                        .hosted
                        .as_ref()
                        .is_some_and(|host| host.nonce == binding.nonce)
                    {
                        run.hosted = None;
                        run.running = false;
                        run.hibernated = resume;
                        run.paused = false;
                    }
                })?;
                app.flush_store().await?;
            }
            // A lost response retains the nonce: the child may already exist.
            return Err(e.into());
        }
    };
    app.with_run(id, |run| {
        run.hosted.as_mut().unwrap().target = Some((
            info.target.terminal.as_str().into(),
            info.target.run.as_str().into(),
        ));
    })?;
    app.flush_store_durable().await?;
    let term = host.reattach(
        info,
        app.terminal_settings.clone(),
        agent_exit(app, id, binding.nonce),
    )?;
    term.bind_known_session(&app.run(id)?)?;
    app.terms.lock().unwrap().insert(id.into(), term.clone());
    if let Some(previous) = previous_terminal {
        previous.acknowledge_exit()?;
    }
    if resume {
        term.note_viewer_activity();
    }
    if !resume
        && adapter.kickoff != crate::adapters::Kickoff::None
        && let Some(text) = kickoff
    {
        let typed = launch.type_after_start.is_some();
        let app = app.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            if typed {
                type_when_settled(app.clone(), id.clone(), term.clone(), agent, text.clone()).await;
            }
            super::kickoff::confirm(&app, &id, &term, agent, &text, started).await;
        });
    }
    schedule_discovery(app, id);
    Ok(())
}

pub(super) fn host_binding(host: &Host) -> anyhow::Result<HostedRun> {
    Ok(HostedRun {
        directory: host.manifest.directory.clone(),
        machine: host.manifest.identity.machine.as_str().into(),
        host: host.manifest.identity.host.as_str().into(),
        nonce: runtime::new_id()?.as_str().into(),
        target: None,
        closed_when_idle: false,
    })
}

pub(super) fn agent_terminal_kind(agent: Agent) -> TerminalKind {
    if agent == Agent::Shell {
        TerminalKind::Shell
    } else {
        TerminalKind::Agent
    }
}

pub(super) fn known_host(
    app: &App,
    binding: &HostedRun,
    workspace: &str,
    kind: TerminalKind,
) -> anyhow::Result<(Arc<Host>, runtime::Info)> {
    let manifest = binding_manifest(binding)?;
    let host = if discovery::confirmed_dead(&manifest) {
        Host::closed(manifest)?
    } else {
        Host::shared(manifest)?
    };
    let info = if host.offline() {
        let (terminal, _) = binding
            .target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("host creation outcome uncertain; do not restart"))?;
        discovery::read_info(
            &host.manifest,
            &Id::new(terminal.clone()).map_err(anyhow::Error::msg)?,
        )?
    } else {
        host.list()?
            .into_iter()
            .find(|info| info.nonce.as_str() == binding.nonce)
            .ok_or_else(|| anyhow::anyhow!("host creation outcome uncertain; do not restart"))?
    };
    validate_host_run(app, binding, workspace, kind, &info)?;
    Ok((host, info))
}

fn binding_manifest(binding: &HostedRun) -> anyhow::Result<discovery::Manifest> {
    let manifest = discovery::read_manifest(&binding.directory)?;
    anyhow::ensure!(
        manifest.identity.machine.as_str() == binding.machine
            && manifest.identity.host.as_str() == binding.host,
        "host identity changed; do not restart"
    );
    Ok(manifest)
}

fn validate_host_run(
    app: &App,
    binding: &HostedRun,
    workspace: &str,
    kind: TerminalKind,
    info: &runtime::Info,
) -> anyhow::Result<()> {
    let owner = app.host_owner(workspace)?;
    anyhow::ensure!(
        info.owner.tenant == owner.tenant
            && info.owner.workspace == owner.workspace
            && info.kind == kind
            && info.nonce.as_str() == binding.nonce
            && binding
                .target
                .as_ref()
                .is_none_or(|(terminal, run)| info.target.terminal.as_str() == terminal
                    && info.target.run.as_str() == run),
        "host run association mismatch; do not restart"
    );
    Ok(())
}

pub(super) fn consumed_idle_receipt(
    app: &App,
    binding: &HostedRun,
    workspace: &str,
    kind: TerminalKind,
) -> anyhow::Result<Option<(discovery::Manifest, runtime::Info)>> {
    if !binding.closed_when_idle {
        return Ok(None);
    }
    let manifest = binding_manifest(binding)?;
    let (terminal, run) = binding
        .target
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("host creation outcome uncertain; do not restart"))?;
    let target = crate::pty_host::wire::Target {
        terminal: Id::new(terminal.clone()).map_err(anyhow::Error::msg)?,
        run: Id::new(run.clone()).map_err(anyhow::Error::msg)?,
    };
    let info = match crate::pty_host::generation::receipt(&manifest, &target) {
        Ok(info) => info,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    validate_host_run(app, binding, workspace, kind, &info)?;
    anyhow::ensure!(
        info.exit
            .as_ref()
            .is_some_and(|exit| exit.reason == crate::pty_host::wire::CloseReason::ClosedWhenIdle),
        "consumed receipt is not an idle close; do not restart"
    );
    Ok(Some((manifest, info)))
}

pub(super) fn agent_exit(
    app: &Shared,
    id: &str,
    nonce: String,
) -> impl FnOnce(i32) + Send + 'static {
    let app = Arc::downgrade(app);
    let id = id.to_owned();
    move |code| {
        let Some(app) = app.upgrade() else { return };
        let matches = |run: &RunRecord| {
            !run.stopped && run.hosted.as_ref().is_some_and(|host| host.nonce == nonce)
        };
        if id == ROOT {
            let _ = app.with_run(&id, |run| {
                if matches(run) {
                    run.running = false;
                    run.paused = false;
                }
            });
        } else {
            let _ = app.with_task(&id, |task| {
                if matches(&task.run) {
                    task.run.running = false;
                    task.run.paused = false;
                    task.exit_code = Some(code);
                    if task.review_of.is_some() {
                        app.review_exits
                            .lock()
                            .unwrap()
                            .insert(id.clone(), now_ms());
                    }
                }
                Ok(())
            });
        }
    }
}

fn initial_agent_state(
    agent: impl Into<crate::adapters::Adapter>,
    resume: bool,
) -> Option<AgentState> {
    (resume && agent.into().state == crate::adapters::State::ClaudeHooks)
        .then_some(AgentState::Idle)
}

pub(super) fn run_cwd(app: &App, id: &str) -> std::result::Result<PathBuf, ApiError> {
    if id == ROOT {
        Ok(app.repo.clone())
    } else {
        app.task(id)?
            .worktree
            .ok_or_else(|| conflict("task has no worktree"))
    }
}

pub(super) fn schedule_discovery(app: &Shared, id: &str) {
    let Ok(run) = app.run(id) else {
        return;
    };
    if run.session.is_some() || run.started_at.is_none() || run.stopped || run.hibernated {
        return;
    }
    let agent = if id == ROOT {
        app.root.lock().unwrap().agent
    } else {
        app.task(id).ok().and_then(|t| t.agent)
    };
    let Some(agent) = agent else {
        return;
    };
    let Ok(adapter) = app
        .config
        .lock()
        .unwrap()
        .registry()
        .and_then(|registry| registry.get(agent))
    else {
        return;
    };
    if adapter.session.strategy != crate::adapters::Strategy::Discovered {
        return;
    }
    if !app.discovering.lock().unwrap().insert(id.into()) {
        return;
    }
    let app = app.clone();
    let id = id.to_string();
    tokio::spawn(async move {
        if let Ok(cwd) = run_cwd(&app, &id) {
            for _ in 0..40 {
                let same_run = app
                    .run(&id)
                    .is_ok_and(|r| r.started_at == run.started_at && r.session.is_none());
                if !same_run {
                    break;
                }
                if let Some(session) = sessions::new_session(
                    sessions::candidates(&adapter, &cwd).await,
                    &run.previous_sessions,
                ) {
                    let _ = app.with_run(&id, |current| {
                        if current.started_at == run.started_at {
                            current.session = Some(Session { agent, id: session });
                        }
                    });
                    if app.flush_store().await.is_ok()
                        && let Some(term) = app.term(&id)
                        && let Ok(current) = app.run(&id)
                    {
                        let _ = term
                            .blocking(move |term| term.bind_known_session(&current))
                            .await;
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        app.discovering.lock().unwrap().remove(&id);
    });
}

pub(super) async fn restart_update_exit(
    app: &Shared,
    id: &str,
    now: u64,
) -> Result<bool, ApiError> {
    let owner = super::lifecycle::owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let _guard = app.lifecycle(id).lock_owned().await;
    if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed)
        || !app.config.lock().unwrap().auto_restart_after_update
    {
        return Ok(false);
    }
    let run = app.run(id)?;
    if run.hibernated
        || run.stopped
        || run
            .last_update_restart_at
            .is_some_and(|at| now.saturating_sub(at) < 600_000)
        || (id != ROOT && app.task(id)?.settled)
    {
        return Ok(false);
    }
    let Some(session) = run.session else {
        return Ok(false);
    };
    let Some(term) = app.term(id).filter(|term| term.exit_code().is_some()) else {
        return Ok(false);
    };
    if !crate::agent_screen::restart_requested(
        session.agent,
        &term.read_screen(usize::MAX, 0).lines,
    ) {
        return Ok(false);
    }
    let Ok(_update_guard) = super::agent_updates::launch_guard(app, Some(session.agent)) else {
        return Ok(false);
    };
    let max_workers = app.config.lock().unwrap().max_workers;
    if id != ROOT
        && {
            let task = app.task(id)?;
            !task.manual
        }
        && app.check_worker_capacity(max_workers).is_err()
    {
        return Ok(false);
    }
    app.with_run(id, |run| run.last_update_restart_at = Some(now))?;
    spawn_run(app, id, session.agent, run.launch_args, Some(session), true).await?;
    eprintln!("treadle: {id} resumed its session after an agent update exit");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::lifecycle::{kill, wake};
    use super::super::tasks::{CreateTask, create_task_record};
    use super::super::views::task_view;
    use super::super::workspaces::{CreateWorkspace, create_workspace};
    use super::super::{ApiError, ApiResult, Shared, finish_stops};
    use super::{Dispatch, dispatch, initial_agent_state};
    use super::{WAITING_FOR_SLOT, schedule_queued};
    use crate::config::Config;
    use crate::git;
    use crate::model::{Agent, AgentState, TaskStatus, TaskView};
    use axum::Json;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use std::path::Path;
    use std::sync::Arc;

    use super::super::test_support::{TestDir, app, task, test_terminal};

    #[cfg(unix)]
    fn discovery_fixture(dir: &TestDir, agent: Agent) -> Shared {
        use std::os::unix::fs::PermissionsExt;
        let mut app = super::super::test_support::restore_fixture(dir, "#!/bin/sh\nexit 0\n");
        let config_file = app.dot.join("config.json");
        Arc::get_mut(&mut app).unwrap().config_file = config_file;
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        app.store.lock().unwrap().tasks.clear();
        let executable = dir.0.join("fake-agent");
        std::fs::write(&executable, "#!/bin/sh\nprintf '%s\n' \"$TREADLE_TASK\" >> launches\nprintf ready\nwhile IFS= read -r line; do :; done\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sessions = app.dot.join("discovered");
        std::fs::write(&sessions, "").unwrap();
        let mut config = Config {
            max_workers: 8,
            ..Config::default()
        };
        config.agents.insert(agent.as_str().into(), serde_json::json!({
            "command": executable, "brief": null, "kickoff":"none",
            "session":{"strategy":"discovered", "scanner":null,
                "command":["/bin/cat", sessions], "pattern":"(session-[0-9]+)", "launch":[], "resume":["{id}"]}
        }));
        let adapter = config
            .registry()
            .expect("valid fake discovery adapter")
            .get(agent)
            .unwrap();
        assert_eq!(adapter.command, executable.to_string_lossy());
        config.write_atomic(&app.config_file).unwrap();
        app
    }

    fn discovery_task(app: &Shared) -> String {
        create_task_record(
            app,
            serde_json::from_value(
                serde_json::json!({"title":"Coder", "module":"core", "prompt":"Work"}),
            )
            .unwrap(),
            false,
        )
        .unwrap()
        .0
        .id
    }

    async fn discovery_dispatch(
        app: &Shared,
        id: &str,
        agent: Agent,
        timeout: std::time::Duration,
    ) -> TaskView {
        super::dispatch_with_wait(
            State(app.clone()),
            UrlPath(id.into()),
            Json(
                serde_json::from_value(serde_json::json!({"agent":agent, "workspace":"root"}))
                    .unwrap(),
            ),
            None,
            timeout,
        )
        .await
        .unwrap()
        .0
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_and_smith_guests_wait_for_the_previous_session_before_launching() {
        use std::time::Duration;
        for agent in [Agent::Codex, Agent::Smith] {
            let dir = TestDir::new();
            let app = discovery_fixture(&dir, agent);
            let first = discovery_task(&app);
            discovery_dispatch(&app, &first, agent, Duration::from_secs(120)).await;
            assert!(app.term(&first).is_some());
            let second = discovery_task(&app);
            let view = discovery_dispatch(&app, &second, agent, Duration::from_secs(120)).await;
            assert_eq!(view.status, TaskStatus::Starting);
            assert_eq!(
                view.starting_reason,
                Some(format!("waiting for {first}'s session"))
            );
            assert!(view.last_lines.iter().any(|line| line.contains(&first)));
            assert!(app.term(&second).is_none());
            assert!(app.active_task_agents().contains(&second));
            std::fs::write(app.dot.join("discovered"), "session-1\n").unwrap();
            super::schedule_discovery(&app, &first);
            crate::test_wait::timeout(async {
                while app.term(&second).is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("guest starts after discovery");
            assert_eq!(app.run(&first).unwrap().session.unwrap().id, "session-1");
            assert!(app.task(&second).unwrap().starting_reason.is_none());
            assert!(app.task(&second).unwrap().warnings.is_empty());
            assert!(
                app.run(&second)
                    .unwrap()
                    .previous_sessions
                    .contains(&"session-1".into())
            );
            std::fs::write(app.dot.join("discovered"), "session-1\nsession-2\n").unwrap();
            for id in [&first, &second] {
                let _ = kill(State(app.clone()), UrlPath(id.clone())).await.unwrap();
            }
            finish_stops(&app).await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pending_discovery_times_out_with_a_warning_and_a_waiting_guest_can_be_stopped() {
        use std::time::Duration;
        let dir = TestDir::new();
        let app = discovery_fixture(&dir, Agent::Codex);
        let first = discovery_task(&app);
        discovery_dispatch(&app, &first, Agent::Codex, Duration::from_secs(120)).await;
        let second = discovery_task(&app);
        let view = discovery_dispatch(&app, &second, Agent::Codex, Duration::from_millis(30)).await;
        assert_eq!(view.status, TaskStatus::Starting);
        crate::test_wait::timeout(async {
            while app.term(&second).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let second_task = app.task(&second).unwrap();
        assert!(
            second_task
                .warnings
                .iter()
                .any(|w| w.contains("session discovery timed out") && w.contains(&first))
        );
        assert!(
            std::fs::read_to_string(second_task.events_file().unwrap())
                .unwrap()
                .contains("session discovery timed out")
        );
        let third = discovery_task(&app);
        discovery_dispatch(&app, &third, Agent::Codex, Duration::from_secs(120)).await;
        let _ = crate::test_wait::timeout(kill(State(app.clone()), UrlPath(third.clone())))
            .await
            .expect("stop cancels discovery wait")
            .unwrap();
        assert!(app.term(&third).is_none());
        assert!(app.task(&third).unwrap().starting_reason.is_none());
        for id in [&first, &second] {
            let _ = kill(State(app.clone()), UrlPath(id.clone())).await.unwrap();
        }
        finish_stops(&app).await;
    }

    #[cfg(unix)]
    fn exited_codex_fixture(dir: &TestDir, restart: bool) -> Shared {
        use std::os::unix::fs::PermissionsExt;
        let app = super::super::test_support::restore_fixture(dir, "#!/bin/sh\nexit 0\n");
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > arguments\nprintf 'launch\\n' >> launches\nprintf '{}'\n",
            if restart {
                "Please restart Codex"
            } else {
                "Session ended"
            }
        );
        std::fs::write(dir.0.join("codex"), script).unwrap();
        std::fs::set_permissions(dir.0.join("codex"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Codex);
            task.manual = true;
            task.workspace = Some("root".into());
            task.run.hibernated = false;
            task.run.session.as_mut().unwrap().agent = Agent::Codex;
            task.exit_code = Some(0);
            Ok(())
        })
        .unwrap();
        app
    }

    async fn await_exit(app: &Shared, id: &str) {
        crate::test_wait::timeout(async {
            while app.term(id).is_none_or(|term| term.exit_code().is_none()) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dispatch_resumes_exited_codex_sessions_unless_fresh_is_requested() {
        let dir = TestDir::new();
        let app = exited_codex_fixture(&dir, false);
        for fresh in [false, true] {
            let body = serde_json::from_value(serde_json::json!({"fresh": fresh})).unwrap();
            let _ = dispatch(State(app.clone()), UrlPath("t1".into()), Json(body))
                .await
                .unwrap();
            await_exit(&app, "t1").await;
            let args = std::fs::read_to_string(dir.0.join("arguments")).unwrap();
            assert_eq!(args.lines().any(|arg| arg == "resume"), !fresh, "{args}");
            assert_eq!(
                args.lines().any(|arg| arg == "saved-session"),
                !fresh,
                "{args}"
            );
            assert!(args.contains("check_for_update_on_startup=false"));
            assert_eq!(app.run("t1").unwrap().session.is_some(), !fresh);
        }
        app.root.lock().unwrap().agent = Some(Agent::Codex);
        app.with_run(super::ROOT, |run| {
            run.session = Some(crate::model::Session {
                agent: Agent::Codex,
                id: "root-session".into(),
            })
        })
        .unwrap();
        for fresh in [false, true] {
            let body = serde_json::from_value(serde_json::json!({"fresh":fresh})).unwrap();
            let _ = dispatch(State(app.clone()), UrlPath(super::ROOT.into()), Json(body))
                .await
                .unwrap();
            await_exit(&app, super::ROOT).await;
            let args = std::fs::read_to_string(dir.0.join("arguments")).unwrap();
            assert_eq!(args.lines().any(|arg| arg == "resume"), !fresh);
            assert_eq!(app.run_agent(super::ROOT), Some(Agent::Codex));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_update_exit_restart_keeps_the_session_and_is_limited_to_ten_minutes() {
        let dir = TestDir::new();
        let app = exited_codex_fixture(&dir, true);
        let run = app.run("t1").unwrap();
        super::spawn_run(&app, "t1", Agent::Codex, vec![], run.session, true)
            .await
            .unwrap();
        await_exit(&app, "t1").await;
        assert!(
            super::restart_update_exit(&app, "t1", 1_000_000)
                .await
                .unwrap()
        );
        await_exit(&app, "t1").await;
        assert!(
            !super::restart_update_exit(&app, "t1", 1_000_001)
                .await
                .unwrap()
        );
        assert!(
            !super::restart_update_exit(&app, "t1", 1_599_999)
                .await
                .unwrap()
        );
        assert!(
            super::restart_update_exit(&app, "t1", 1_600_000)
                .await
                .unwrap()
        );
        await_exit(&app, "t1").await;
        let args = std::fs::read_to_string(dir.0.join("arguments")).unwrap();
        assert!(args.contains("resume\nsaved-session"));
        assert_eq!(
            std::fs::read_to_string(dir.0.join("launches"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        app.config.lock().unwrap().auto_restart_after_update = false;
        assert!(
            !super::restart_update_exit(&app, "t1", 2_200_000)
                .await
                .unwrap()
        );
        app.config.lock().unwrap().auto_restart_after_update = true;
        app.with_run("t1", |run| run.stopped = true).unwrap();
        assert!(
            !super::restart_update_exit(&app, "t1", 2_200_000)
                .await
                .unwrap()
        );
    }

    async fn setup_fixture(command: &str) -> (TestDir, Shared) {
        let (dir, repo, worktree) = codex_worktree().await;
        git::run_git(
            &repo,
            &["worktree", "remove", "--force", worktree.to_str().unwrap()],
        )
        .await
        .unwrap();
        git::run_git(&repo, &["branch", "-D", "treadle/t1"])
            .await
            .unwrap();
        let mut app = super::super::test_support::restore_fixture(&dir, "#!/bin/sh\nexit 0\n");
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.repo = repo.clone();
        inner.common = git::common_dir(&repo).await.unwrap();
        inner.dot = repo.join(".treadle");
        inner.state_file = inner.dot.join("state.json");
        inner.config_file = inner.dot.join("config.json");
        std::fs::create_dir_all(&inner.dot).unwrap();
        *inner.store.lock().unwrap() = crate::model::Store {
            attention: Default::default(),
            need_identities: Default::default(),
            merge_queue: Vec::new(),
            checks: Vec::new(),
            next_task: 2,
            tasks: vec![task()],
        };
        Config {
            worktree_setup: Some(command.into()),
            ..Config::default()
        }
        .write_atomic(&inner.config_file)
        .unwrap();
        (dir, app)
    }

    fn setup_request(skip_setup: bool, script: &str) -> Json<Dispatch> {
        Json(Dispatch {
            queued_only: false,
            force: false,
            owns: None,
            shares: None,
            fresh: false,
            skip_setup,
            agent: Some(Agent::Shell),
            profile: None,
            workspace: None,
            args: vec!["-c".into(), script.into()],
            sender: None,
        })
    }

    #[tokio::test]
    async fn task_spec_dispatch_requires_approval_refreshes_once_and_then_uses_the_board() {
        let (_dir, app) = setup_fixture("true").await;
        std::fs::write(
            app.repo.join("SPEC.md"),
            "---\nid: core\ntype: module-design\n---\n",
        )
        .unwrap();
        std::fs::create_dir_all(app.dot.join("tasks")).unwrap();
        let path = app.dot.join("tasks/spec-fix.md");
        let original = "---\nid: fix\ntype: task-spec\ntitle: Fix\nparent: core\nstatus: draft\n---\n## Request\nOriginal prose.\n## Steps\n1. Original step\n## Acceptance\n- AC1: Original criterion.\n";
        std::fs::write(&path, original).unwrap();
        let body =
            serde_json::from_value(serde_json::json!({"spec_file": ".treadle/tasks/spec-fix.md"}))
                .unwrap();
        let created = create_task_record(&app, body, false).unwrap().0;
        let result = dispatch(
            State(app.clone()),
            UrlPath(created.id.clone()),
            setup_request(true, "exit 0"),
        )
        .await;
        assert_eq!(result.err().unwrap().0, axum::http::StatusCode::CONFLICT);
        assert!(app.task(&created.id).unwrap().dispatched_at.is_none());
        std::fs::write(
            &path,
            original
                .replace("draft", "active")
                .replace("Original", "Approved"),
        )
        .unwrap();
        let _ = dispatch(
            State(app.clone()),
            UrlPath(created.id.clone()),
            setup_request(true, "exit 0"),
        )
        .await
        .unwrap();
        await_exit(&app, &created.id).await;
        let frozen = app.task(&created.id).unwrap();
        assert!(frozen.prompt.contains("Approved prose"));
        assert_eq!(frozen.steps[0].title, "Approved step");
        assert_eq!(frozen.acceptance[0].text, "Approved criterion.");
        let brief_path = frozen.worktree.as_ref().unwrap().join(".treadle/TASK.md");
        let brief = std::fs::read_to_string(&brief_path).unwrap();
        assert!(brief.contains("Approved prose"));
        assert!(brief.contains("1. Approved step"));
        assert!(brief.contains("- AC1: Approved criterion."));
        assert!(brief.contains("## Reporting progress"));
        assert!(!brief.contains("type: task-spec"));
        for deleted in [false, true] {
            if deleted {
                std::fs::remove_file(&path).unwrap();
            } else {
                std::fs::write(&path, original.replace("Original", "Later")).unwrap();
            }
            let _ = dispatch(
                State(app.clone()),
                UrlPath(created.id.clone()),
                setup_request(true, "exit 0"),
            )
            .await
            .unwrap();
            await_exit(&app, &created.id).await;
            let task = app.task(&created.id).unwrap();
            assert_eq!(task.prompt, frozen.prompt);
            assert_eq!(task.steps[0].title, frozen.steps[0].title);
            assert_eq!(task.acceptance, frozen.acceptance);
            assert_eq!(std::fs::read_to_string(&brief_path).unwrap(), brief);
        }
    }

    #[tokio::test]
    async fn named_tasks_keep_ids_and_dispatch_into_the_named_branch_and_folder() {
        let (_dir, app) = setup_fixture("true").await;
        for name in [Some("settings-zed"), None] {
            let task = create_task_record(
                &app,
                CreateTask {
                    owns: Vec::new(),
                    shares: Vec::new(),
                    spec_file: None,
                    review: None,
                    approve_plan: None,
                    name: name.map(str::to_owned),
                    title: "Settings".into(),
                    module: "manual".into(),

                    profile: None,
                    steps: vec![],
                    prompt: String::new(),
                },
                false,
            )
            .unwrap()
            .0;
            assert!(task.id.starts_with('t'));
            let folder = name.unwrap_or(&task.id);
            let expected_branch = format!("treadle/{folder}");
            let launched = dispatch(
                State(app.clone()),
                UrlPath(task.id.clone()),
                setup_request(true, "exit 0"),
            )
            .await
            .unwrap()
            .0;
            let path = app.dot.join("worktrees").join(folder);
            assert_eq!(launched.worktree.as_ref(), Some(&path));
            assert_eq!(launched.branch.as_deref(), Some(expected_branch.as_str()));
            assert_eq!(
                git::run_git(&path, &["branch", "--show-current"])
                    .await
                    .unwrap(),
                expected_branch
            );
            assert!(path.join(".treadle/TASK.md").is_file());
            assert!(
                std::fs::read_to_string(path.join(".treadle/TASK.md"))
                    .unwrap()
                    .contains(&format!("Task {}:", task.id))
            );
            let _ = kill(State(app.clone()), UrlPath(task.id)).await.unwrap();
        }
    }

    #[tokio::test]
    async fn names_reject_invalid_input_and_collisions_without_allocating_an_id() {
        let (_dir, app) = setup_fixture("true").await;
        let create = |name: &str| {
            create_task_record(
                &app,
                CreateTask {
                    owns: Vec::new(),
                    shares: Vec::new(),
                    spec_file: None,
                    review: None,
                    approve_plan: None,
                    name: Some(name.into()),
                    title: "Settings".into(),
                    module: "manual".into(),

                    profile: None,
                    steps: vec![],
                    prompt: String::new(),
                },
                false,
            )
        };
        let next = app.store.lock().unwrap().next_task;
        for name in [
            "",
            "x",
            "Fix Login",
            "1login",
            "bad--name",
            "bad-",
            "../escape",
            &"a".repeat(41),
        ] {
            let error = create(name).err().unwrap();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert!(error.1.contains("try `"), "{}", error.1);
        }
        assert_eq!(app.store.lock().unwrap().next_task, next);
        let owner = create("settings-zed").unwrap().0;
        let error = create("settings-zed").err().unwrap();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(
            error.1,
            format!(
                "name `settings-zed` is taken (by {}); choose another",
                owner.id
            )
        );
        git::run_git(&app.repo, &["branch", "treadle/branch-taken"])
            .await
            .unwrap();
        std::fs::create_dir_all(app.dot.join("worktrees/folder-taken")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("missing", app.dot.join("worktrees/link-taken")).unwrap();
        for name in ["branch-taken", "folder-taken", "link-taken"] {
            let error = create(name).err().unwrap();
            assert_eq!(error.0, StatusCode::CONFLICT);
            assert_eq!(error.1, format!("name `{name}` is taken; choose another"));
        }
        assert_eq!(app.store.lock().unwrap().next_task, next + 1);
        // A branch created between draft and dispatch must not be adopted.
        git::run_git(&app.repo, &["branch", "treadle/settings-zed"])
            .await
            .unwrap();
        let error = dispatch(
            State(app.clone()),
            UrlPath(owner.id),
            setup_request(true, "exit 0"),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.0, StatusCode::CONFLICT);
    }

    async fn setup_finished(app: &Shared, id: &str) -> TaskView {
        let lock = app.lifecycle(id);
        let _guard = tokio::time::timeout(std::time::Duration::from_secs(10), lock.lock())
            .await
            .unwrap();
        task_view(app, id).unwrap()
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_and_settle_cancel_setup_before_launch_and_kill_its_process_group() {
        use super::super::tasks::{Settle, settle};
        use std::time::Duration;

        for settling in [false, true] {
            for wait_for_command in [false, true] {
                let (_dir, app) = setup_fixture(
                    "echo $$ > .treadle/setup-shell.pid; /bin/sh -c 'trap \"\" TERM; echo $$ > .treadle/setup-child.pid; while :; do sleep 1; done' & wait",
                ).await;
                let Json(view) = dispatch(
                    State(app.clone()),
                    UrlPath("t1".into()),
                    setup_request(false, "touch agent-started"),
                )
                .await
                .unwrap();
                let worktree = view.worktree.unwrap();
                let mut pids = Vec::new();
                if wait_for_command {
                    crate::test_wait::timeout(async {
                        for name in ["setup-shell.pid", "setup-child.pid"] {
                            let path = worktree.join(".treadle").join(name);
                            loop {
                                if let Ok(text) = std::fs::read_to_string(&path)
                                    && let Ok(pid) = text.trim().parse::<i32>()
                                {
                                    pids.push(pid);
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                        }
                    })
                    .await
                    .expect("setup shell and child started");
                }
                if settling && wait_for_command {
                    std::fs::write(worktree.join("dirty.txt"), "keep this").unwrap();
                    let refused = settle(
                        State(app.clone()),
                        UrlPath("t1".into()),
                        Json(Settle {
                            settled: true,
                            force: false,
                        }),
                    )
                    .await;
                    assert!(matches!(
                        refused,
                        Err(super::super::tasks::SettleError::Uncommitted { .. })
                    ));
                    assert!(app.task("t1").unwrap().setup.unwrap().running);
                    assert!(app.setups.lock().unwrap().contains_key("t1"));
                    std::fs::remove_file(worktree.join("dirty.txt")).unwrap();
                }
                let request_app = app.clone();
                let stopping = tokio::spawn(async move {
                    if settling {
                        settle(
                            State(request_app),
                            UrlPath("t1".into()),
                            Json(Settle {
                                settled: true,
                                force: true,
                            }),
                        )
                        .await
                        .map(|result| result.0)
                        .unwrap()
                    } else {
                        kill(State(request_app), UrlPath("t1".into()))
                            .await
                            .unwrap()
                            .0
                    }
                });
                crate::test_wait::timeout(async {
                    while !app.setups.lock().unwrap().is_empty()
                        || pids.iter().any(|pid| unsafe { libc::kill(*pid, 0) } == 0)
                    {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("stop must interrupt setup without waiting for its timeout");
                // Durable saves and git cleanup can outlast the interruption.
                let stopped = tokio::time::timeout(Duration::from_secs(60), stopping)
                    .await
                    .expect("stop/settle response completes after setup was interrupted")
                    .unwrap();
                assert_eq!(stopped.settled, settling);
                assert!(
                    stopped
                        .setup_error
                        .as_deref()
                        .unwrap()
                        .contains("cancelled")
                );
                assert!(app.task("t1").unwrap().run.stopped);
                assert!(app.term("t1").is_none());
                assert!(!worktree.join("agent-started").exists());
                assert!(app.setups.lock().unwrap().is_empty());
                let saved: crate::model::Store =
                    serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
                let saved_task = if settling {
                    assert!(saved.tasks.is_empty());
                    super::super::archive::record(&app.dot, "t1")
                        .unwrap()
                        .unwrap()
                } else {
                    saved.tasks[0].clone()
                };
                assert!(
                    saved_task
                        .setup
                        .as_ref()
                        .unwrap()
                        .error
                        .as_deref()
                        .unwrap()
                        .contains("cancelled")
                );
            }
        }
    }

    #[tokio::test]
    async fn new_worktrees_copy_then_setup_then_launch_and_redispatch_skips_preparation() {
        let (_dir, app) = setup_fixture(
            "test -f .env && printf run >> setup-count && pwd > setup-cwd && touch setup-ok",
        )
        .await;
        std::fs::write(app.repo.join(".worktreeinclude"), ".env\n.codegraph/\n").unwrap();
        std::fs::write(app.repo.join(".env"), "local").unwrap();
        std::fs::create_dir(app.repo.join(".codegraph")).unwrap();
        std::fs::write(app.repo.join(".codegraph/index"), "fixture").unwrap();
        let Json(view) = dispatch(
            State(app.clone()),
            UrlPath("t1".into()),
            setup_request(
                false,
                "test -f .env && test -f setup-ok && touch agent-started",
            ),
        )
        .await
        .unwrap();
        assert_eq!(view.status, TaskStatus::SettingUp);
        assert!(!view.has_terminal);
        let view = setup_finished(&app, "t1").await;
        let worktree = view.worktree.unwrap();
        assert_eq!(
            std::fs::read_to_string(worktree.join("setup-cwd"))
                .unwrap()
                .trim(),
            worktree.to_str().unwrap()
        );
        crate::test_wait::timeout(async {
            while !worktree.join("agent-started").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            std::fs::read_to_string(worktree.join(".treadle/TASK.md"))
                .unwrap()
                .contains("codegraph explore")
        );
        app.term("t1").unwrap().kill_and_wait().await;
        std::fs::remove_file(worktree.join(".env")).unwrap();
        let log_before = std::fs::read(worktree.join(".treadle/setup.log")).unwrap();
        let mut config = Config::load(&app.config_file).unwrap();
        config.worktree_setup = Some("exit 99".into());
        config.write_atomic(&app.config_file).unwrap();
        let _ = dispatch(
            State(app.clone()),
            UrlPath("t1".into()),
            setup_request(false, "exit 0"),
        )
        .await
        .unwrap();
        assert!(!worktree.join(".env").exists());
        assert_eq!(
            std::fs::read_to_string(worktree.join("setup-count")).unwrap(),
            "run"
        );
        assert_eq!(
            std::fs::read(worktree.join(".treadle/setup.log")).unwrap(),
            log_before
        );
        app.term("t1").unwrap().kill_and_wait().await;
    }

    #[tokio::test]
    async fn setup_failure_blocks_launch_and_supports_retry_and_start_anyway() {
        for skip in [false, true] {
            let (_dir, app) =
                setup_fixture("echo setup-output; echo setup-error >&2; exit 7").await;
            let _ = dispatch(
                State(app.clone()),
                UrlPath("t1".into()),
                setup_request(false, "touch agent-started"),
            )
            .await
            .unwrap();
            let view = setup_finished(&app, "t1").await;
            assert_eq!(view.status, TaskStatus::SetupFailed);
            assert_eq!(view.activity_status, TaskStatus::SetupFailed);
            assert!(!view.has_terminal);
            assert!(app.term("t1").is_none());
            assert!(view.setup_error.unwrap().contains('7'));
            assert!(view.last_lines.iter().any(|line| line == "setup-error"));
            assert!(
                !view
                    .worktree
                    .as_ref()
                    .unwrap()
                    .join("agent-started")
                    .exists()
            );
            assert!(app.workspace_host("t1", "t2").is_err());
            assert!(
                super::super::shells::create_shell(State(app.clone()), UrlPath("t1".into()), None)
                    .await
                    .is_err()
            );
            if !skip {
                let mut config = Config::load(&app.config_file).unwrap();
                config.worktree_setup = Some("touch retried".into());
                config.write_atomic(&app.config_file).unwrap();
            }
            let _ = dispatch(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Dispatch {
                    queued_only: false,
                    force: false,
                    owns: None,
                    shares: None,
                    fresh: false,
                    skip_setup: skip,
                    agent: None,
                    profile: None,
                    workspace: None,
                    args: Vec::new(),
                    sender: None,
                }),
            )
            .await
            .unwrap();
            let view = setup_finished(&app, "t1").await;
            assert!(app.task("t1").unwrap().setup.is_none());
            assert_eq!(app.task("t1").unwrap().agent, Some(Agent::Shell));
            assert_eq!(
                app.task("t1").unwrap().run.launch_args,
                ["-c", "touch agent-started"]
            );
            assert!(app.term("t1").is_some());
            assert_eq!(view.worktree.unwrap().join("retried").exists(), !skip);
            app.term("t1").unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn copy_failure_is_retriable_and_skip_setup_also_works_on_fresh_worktrees() {
        let (_dir, app) = setup_fixture("touch setup-ran").await;
        std::fs::write(app.repo.join(".worktreeinclude"), "../outside\n").unwrap();
        let _ = dispatch(
            State(app.clone()),
            UrlPath("t1".into()),
            setup_request(false, "exit 0"),
        )
        .await
        .unwrap();
        assert_eq!(
            setup_finished(&app, "t1").await.status,
            TaskStatus::SetupFailed
        );
        assert!(app.task("t1").unwrap().setup.unwrap().copy_pending);
        std::fs::write(app.repo.join(".worktreeinclude"), ".env\n").unwrap();
        std::fs::write(app.repo.join(".env"), "local").unwrap();
        let _ = dispatch(
            State(app.clone()),
            UrlPath("t1".into()),
            setup_request(false, "exit 0"),
        )
        .await
        .unwrap();
        let view = setup_finished(&app, "t1").await;
        assert!(view.worktree.unwrap().join(".env").exists());
        app.term("t1").unwrap().kill_and_wait().await;
        let mut second = task();
        second.id = "t2".into();
        app.store.lock().unwrap().tasks.push(second);
        let Json(view) = dispatch(
            State(app.clone()),
            UrlPath("t2".into()),
            setup_request(true, "exit 0"),
        )
        .await
        .unwrap();
        let worktree = view.worktree.unwrap();
        assert!(!worktree.join("setup-ran").exists());
        assert!(!worktree.join(".env").exists());
        assert!(
            !std::fs::read_to_string(worktree.join(".treadle/TASK.md"))
                .unwrap()
                .contains("codegraph explore")
        );
        app.term("t2").unwrap().kill_and_wait().await;
    }

    async fn codex_worktree() -> (TestDir, std::path::PathBuf, std::path::PathBuf) {
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git::run_git(&repo, &["init", "--quiet", "--initial-branch=main"])
            .await
            .unwrap();
        for (key, value) in [
            ("user.name", "Treadle"),
            ("user.email", "test@example.invalid"),
            ("core.hooksPath", "/dev/null"),
            ("commit.gpgsign", "false"),
        ] {
            git::run_git(&repo, &["config", key, value]).await.unwrap();
        }
        git::run_git(
            &repo,
            &["commit", "--allow-empty", "--quiet", "-m", "fixture"],
        )
        .await
        .unwrap();
        let worktree = dir.0.join("worker");
        git::create_worktree(&repo, "treadle/t1", &worktree, "HEAD")
            .await
            .unwrap();
        (dir, repo, worktree)
    }

    #[tokio::test]
    async fn codex_auto_grants_only_linked_git_metadata_and_treadle_refs() {
        use crate::agents::sandbox_args;
        use crate::config::Approval;
        let (_dir, repo, worktree) = codex_worktree().await;
        let common = git::common_dir(&worktree).await.unwrap();
        let mut args = Vec::new();
        sandbox_args(Agent::Codex, Approval::Auto, &worktree, &mut args)
            .await
            .unwrap();
        let paths: Vec<_> = args
            .chunks_exact(2)
            .map(|pair| {
                assert_eq!(pair[0], "--add-dir");
                std::path::PathBuf::from(&pair[1])
            })
            .collect();
        assert_eq!(
            paths,
            [
                common.join("worktrees/worker"),
                common.join("objects"),
                common.join("refs/heads/treadle"),
                common.join("logs/refs/heads/treadle"),
            ]
        );
        assert!(paths.iter().all(|path| path.is_dir()));
        for protected in [
            "refs/heads/main",
            "refs/heads/other",
            "logs/refs/heads/main",
            "config",
            "worktrees/other/index",
        ] {
            assert!(
                paths
                    .iter()
                    .all(|path| !common.join(protected).starts_with(path))
            );
        }
        for (agent, mode, cwd) in [
            (Agent::Codex, Approval::Yolo, &worktree),
            (Agent::Codex, Approval::Ask, &worktree),
            (Agent::Claude, Approval::Auto, &worktree),
            (Agent::Codex, Approval::Auto, &repo),
        ] {
            let mut args = Vec::new();
            sandbox_args(agent, mode, cwd, &mut args).await.unwrap();
            assert!(args.is_empty());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "requires Codex CLI and a host that permits nested Seatbelt sandboxes"]
    async fn codex_sandbox_commits_but_cannot_write_main() {
        let (dir, repo, worktree) = codex_worktree().await;
        let home = dir.0.join("codex-home");
        std::fs::create_dir(&home).unwrap();
        let mut args = Vec::new();
        crate::agents::sandbox_args(
            Agent::Codex,
            crate::config::Approval::Auto,
            &worktree,
            &mut args,
        )
        .await
        .unwrap();
        let paths: Vec<_> = args.chunks_exact(2).map(|pair| pair[1].clone()).collect();
        let sandbox = |paths: &[String], script: &str| {
            let mut command = tokio::process::Command::new("codex");
            command
                .current_dir(&worktree)
                .env("CODEX_HOME", &home)
                .args([
                    "sandbox",
                    "-c",
                    "sandbox_mode=\"workspace-write\"",
                    "-c",
                    "sandbox_workspace_write.exclude_tmpdir_env_var=true",
                    "-c",
                    "sandbox_workspace_write.exclude_slash_tmp=true",
                    "-c",
                    &format!(
                        "sandbox_workspace_write.writable_roots={}",
                        serde_json::to_string(paths).unwrap()
                    ),
                    "--",
                    "/bin/sh",
                    "-c",
                    script,
                ]);
            command
        };
        std::fs::write(worktree.join("change"), "worker change\n").unwrap();
        let denied = sandbox(&[], "git add change").output().await.unwrap();
        assert!(!denied.status.success());
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("index.lock"),
            "{denied:?}"
        );
        let before = git::head_sha(&repo).await.unwrap();
        let commit = sandbox(
            &paths,
            "git add change && git -c maintenance.auto=false commit -m 'worker commit'",
        )
        .output()
        .await
        .unwrap();
        assert!(commit.status.success(), "{commit:?}");
        assert_ne!(git::head_sha(&worktree).await.unwrap(), before);
        let denied = sandbox(&paths, "git update-ref refs/heads/main HEAD")
            .output()
            .await
            .unwrap();
        assert!(!denied.status.success(), "{denied:?}");
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("refs/heads/main"),
            "{denied:?}"
        );
        assert_eq!(git::head_sha(&repo).await.unwrap(), before);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dispatch_queues_at_capacity_and_starts_when_a_slot_is_available() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::restore_fixture(
            &dir,
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\n",
        );
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        let live = test_terminal().await;
        let mut holder = task();
        holder.id = "t2".into();
        holder.agent = Some(Agent::Codex);
        app.store.lock().unwrap().tasks.push(holder);
        app.terms.lock().unwrap().insert("t2".into(), live.clone());
        let mut config = Config {
            max_workers: 1,
            ..Config::default()
        };
        config.write_atomic(&app.config_file).unwrap();
        let request = || {
            Json(Dispatch {
                queued_only: false,
                force: false,
                owns: None,
                shares: None,
                fresh: false,
                skip_setup: false,
                agent: Some(Agent::Claude),
                profile: None,
                args: vec![],
                workspace: Some("root".into()),
                sender: None,
            })
        };
        let Json(queued) = dispatch(State(app.clone()), UrlPath("t1".into()), request())
            .await
            .unwrap();
        assert_eq!(queued.status, crate::model::TaskStatus::Starting);
        assert_eq!(queued.starting_reason.as_deref(), Some(WAITING_FOR_SLOT));
        assert!(app.task("t1").unwrap().run.queued_dispatch.is_some());
        assert!(app.term("t1").is_none());
        assert_eq!(app.active_task_agents(), ["t2"]);
        assert_eq!(app.config.lock().unwrap().max_workers, 1);

        config.max_workers = 2;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        schedule_queued(&app);
        crate::test_wait::timeout(async {
            while app.term("t1").is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(app.task("t1").unwrap().run.queued_dispatch.is_none());
        assert_eq!(app.active_task_agents(), ["t1", "t2"]);

        config.max_workers = 1;
        config.write_atomic(&app.config_file).unwrap();
        for (id, manual, agent) in [("t3", true, Agent::Claude), ("t4", false, Agent::Shell)] {
            let mut candidate = task();
            candidate.id = id.into();
            candidate.manual = manual;
            app.store.lock().unwrap().tasks.push(candidate);
            let mut body = request();
            body.agent = Some(agent);
            let Json(view) = dispatch(State(app.clone()), UrlPath(id.into()), body)
                .await
                .unwrap();
            assert_eq!(view.starting_reason.is_some(), agent != Agent::Shell);
        }
        assert_eq!(app.active_task_agents(), ["t1", "t2"]);
        let _ = kill(State(app.clone()), UrlPath("t3".into()))
            .await
            .unwrap();
        let cancelled = app.task("t3").unwrap();
        assert!(cancelled.run.queued_dispatch.is_none());
        assert!(cancelled.run.stopped);
        assert!(cancelled.starting_reason.is_none());
        for id in ["t1", "t2", "t3", "t4"] {
            if let Some(term) = app.term(id) {
                term.kill_and_wait().await;
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn first_dispatch_records_the_sender_as_lead_and_redispatch_keeps_it() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::restore_fixture(
            &dir,
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\n",
        );
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        Config {
            max_workers: 8,
            ..Config::default()
        }
        .write_atomic(&app.config_file)
        .unwrap();
        for id in ["t2", "t3"] {
            let mut record = task();
            record.id = id.into();
            app.store.lock().unwrap().tasks.push(record);
        }
        let request = |sender: Option<&str>| {
            Json(
                serde_json::from_value::<Dispatch>(serde_json::json!({
                    "agent": Agent::Claude, "workspace": "root", "sender": sender
                }))
                .unwrap(),
            )
        };
        let Json(view) = dispatch(
            State(app.clone()),
            UrlPath("t2".into()),
            request(Some("root")),
        )
        .await
        .unwrap();
        assert_eq!(view.lead.as_deref(), Some("root"));
        assert!(crate::client::task_text(&view).contains("\nLead: root\n"));
        assert_eq!(serde_json::to_value(&view).unwrap()["lead"], "root");
        app.term("t2").unwrap().kill_and_wait().await;
        let Json(view) = dispatch(
            State(app.clone()),
            UrlPath("t2".into()),
            request(Some("t9")),
        )
        .await
        .unwrap();
        assert_eq!(
            view.lead.as_deref(),
            Some("root"),
            "redispatch keeps the lead"
        );

        let Json(view) = dispatch(State(app.clone()), UrlPath("t3".into()), request(None))
            .await
            .unwrap();
        assert_eq!(view.lead, None);
        assert!(!crate::client::task_text(&view).contains("Lead:"));
        assert!(serde_json::to_value(&view).unwrap().get("lead").is_none());

        app.flush_store().await.unwrap();
        let saved: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        let lead = |id: &str| {
            saved
                .tasks
                .iter()
                .find(|t| t.id == id)
                .unwrap()
                .lead
                .clone()
        };
        assert_eq!(lead("t2").as_deref(), Some("root"));
        assert_eq!(lead("t3"), None);
        for id in ["t2", "t3"] {
            if let Some(term) = app.term(id) {
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn worker_slots_count_only_live_unpaused_automatic_task_agents() {
        let app = app();
        let live = test_terminal().await;
        let paused = test_terminal().await;
        paused.pause().unwrap();
        let exited = test_terminal().await;
        exited.kill_and_wait().await;
        for (id, agent, manual, reviewer, term) in [
            ("t1", Some(Agent::Codex), false, false, Some(&live)),
            ("t2", Some(Agent::Claude), false, false, Some(&paused)),
            ("t3", Some(Agent::Shell), false, false, Some(&live)),
            ("t4", Some(Agent::Claude), true, false, Some(&live)),
            ("t5", Some(Agent::Smith), false, true, Some(&live)),
            ("t6", Some(Agent::Codex), false, true, Some(&paused)),
            ("t7", Some(Agent::Codex), false, false, Some(&exited)),
            ("t8", Some(Agent::Codex), false, false, None),
            ("t9", None, false, false, Some(&live)),
        ] {
            let mut task = task();
            task.id = id.into();
            task.agent = agent;
            task.manual = manual;
            task.review_of = reviewer.then(|| "t1".into());
            app.store.lock().unwrap().tasks.push(task);
            if let Some(term) = term {
                app.terms.lock().unwrap().insert(id.into(), term.clone());
            }
        }
        for id in ["root", "root.1", "unknown"] {
            app.terms.lock().unwrap().insert(id.into(), live.clone());
        }
        assert_eq!(app.active_task_agents(), ["t1", "t5"]);
        assert_eq!(
            app.check_worker_capacity(2).unwrap_err().1,
            "worker limit reached (2 of 2: t1, t5); hibernate or stop one, or raise max_workers"
        );
        let mut preparing = task();
        preparing.id = "t10".into();
        preparing.agent = Some(Agent::Codex);
        preparing.setup = Some(crate::model::WorktreeSetup {
            running: true,
            copy_pending: true,
            error: None,
        });
        app.store.lock().unwrap().tasks.push(preparing);
        assert_eq!(app.active_task_agents(), ["t1", "t10", "t5"]);
        app.store
            .lock()
            .unwrap()
            .tasks
            .last_mut()
            .unwrap()
            .setup
            .as_mut()
            .unwrap()
            .running = false;
        assert_eq!(app.active_task_agents(), ["t1", "t5"]);
        live.kill_and_wait().await;
        paused.kill_and_wait().await;
    }

    #[tokio::test]
    async fn paused_agent_wakes_even_when_worker_slots_are_full() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let live = test_terminal().await;
        let max_workers = Config::default().max_workers;
        for n in 1..=max_workers {
            let mut task = task();
            task.id = format!("t{n}");
            task.agent = Some(Agent::Codex);
            app.terms
                .lock()
                .unwrap()
                .insert(task.id.clone(), live.clone());
            app.store.lock().unwrap().tasks.push(task);
        }
        let paused = test_terminal().await;
        paused.pause().unwrap();
        let mut task = task();
        task.id = "paused".into();
        task.agent = Some(Agent::Claude);
        task.dispatched_at = Some(1);
        task.run.running = true;
        task.run.hibernated = true;
        task.run.paused = true;
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), paused.clone());
        app.store.lock().unwrap().tasks.push(task);
        assert_eq!(app.active_task_agents().len(), max_workers);
        let Json(view) = wake(State(app.clone()), UrlPath("paused".into()))
            .await
            .unwrap();
        assert!(!paused.paused());
        assert!(!view.paused);
        assert_eq!(app.run("paused").unwrap().wakes, 1);
        assert!(Arc::ptr_eq(&paused, &app.term("paused").unwrap()));
        assert_eq!(app.active_task_agents().len(), max_workers + 1);
        live.kill_and_wait().await;
        paused.kill_and_wait().await;
    }

    #[test]
    fn resumed_claude_starts_idle_until_its_hooks_report_work() {
        assert_eq!(
            initial_agent_state(Agent::Claude, true),
            Some(AgentState::Idle)
        );
        assert_eq!(initial_agent_state(Agent::Claude, false), None);
        for agent in [Agent::Codex, Agent::Smith, Agent::Shell] {
            assert_eq!(initial_agent_state(agent, true), None);
        }
    }

    #[tokio::test]
    async fn dispatch_registration_gap_is_starting_and_keeps_the_terminal_listed() {
        let app = app();
        let mut task = task();
        task.dispatched_at = Some(1);
        task.agent = Some(Agent::Claude);
        app.store.lock().unwrap().tasks.push(task);
        let previous = test_terminal().await;
        previous.kill_and_wait().await;
        app.terms.lock().unwrap().insert("t1".into(), previous);
        {
            let _launch = app.starting("t1");
            let view = task_view(&app, "t1").unwrap();
            assert_eq!(view.status, TaskStatus::Starting);
            assert!(view.has_terminal);
            assert!(view.exit_code.is_none());
            assert_eq!(
                app.state_view().tasks[0].activity_status,
                TaskStatus::Starting
            );
        }
        assert_eq!(task_view(&app, "t1").unwrap().status, TaskStatus::Exited);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dispatch_reloads_worktree_folder_and_preserves_old_tasks_and_ids() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();
        git::run_git(&repo, &["init", "--quiet"]).await.unwrap();
        git::run_git(
            &repo,
            &[
                "-c",
                "user.name=Treadle",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--allow-empty",
                "--quiet",
                "-m",
                "fixture",
            ],
        )
        .await
        .unwrap();
        let mut app = app();
        {
            let app = Arc::get_mut(&mut app).unwrap();
            app.repo = repo.clone();
            app.common = repo.join(".git");
            app.dot = repo.join(".treadle");
            app.state_file = app.dot.join("state.json");
            app.config_file = app.dot.join("config.json");
            app.exe = app.dot.join("bin/treadle");
        }
        let bin = app.exe.parent().unwrap();
        std::fs::create_dir_all(bin).unwrap();
        let stub = bin.join("claude");
        std::fs::write(&stub, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let custom = dir.0.join("absolute tasks");
        std::fs::create_dir_all(custom.join("t1")).unwrap();
        std::fs::create_dir_all(app.dot.join("worktrees/t2")).unwrap();
        std::fs::create_dir_all(custom.join("t3")).unwrap();
        git::run_git(&repo, &["branch", "treadle/t4"])
            .await
            .unwrap();
        let mut config = Config {
            worktree_dir: Some(custom.to_string_lossy().into_owned()),
            ..Config::default()
        };
        config.write_atomic(&app.config_file).unwrap();
        let Json(first) = create_task_record(
            &app,
            CreateTask {
                owns: Vec::new(),
                shares: Vec::new(),
                spec_file: None,
                review: None,
                approve_plan: None,
                name: None,
                title: "Draft before folder change".into(),
                module: "manual".into(),

                profile: None,
                steps: vec![],
                prompt: String::new(),
            },
            true,
        )
        .unwrap();
        assert_eq!(first.id, "t5");
        config.worktree_dir = None;
        config.write_atomic(&app.config_file).unwrap();
        let Json(first) = dispatch(
            State(app.clone()),
            UrlPath(first.id),
            Json(Dispatch {
                queued_only: false,
                force: false,
                owns: None,
                shares: None,
                fresh: false,
                skip_setup: false,
                agent: Some(Agent::Claude),
                profile: None,
                args: vec![],
                workspace: None,
                sender: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(first.worktree.as_ref(), Some(&app.dot.join("worktrees/t5")));
        let _ = kill(State(app.clone()), UrlPath(first.id)).await.unwrap();
        assert_eq!(
            git::run_git(&repo, &["status", "--porcelain"])
                .await
                .unwrap(),
            ""
        );

        for (folder, expected) in [
            (custom.to_string_lossy().into_owned(), custom.clone()),
            (
                ".treadle/relative tasks".into(),
                app.dot.join("relative tasks"),
            ),
        ] {
            config.worktree_dir = Some(folder);
            config.write_atomic(&app.config_file).unwrap();
            let Json(workspace) = create_workspace(
                State(app.clone()),
                Json(CreateWorkspace {
                    approve_plan: None,
                    prompt: String::new(),
                    name: "Next folder".into(),
                    branch: None,
                    agent: Some(Agent::Claude),
                    profile: None,
                    module: None,
                }),
            )
            .await
            .unwrap();
            assert_eq!(
                workspace.worktree.as_ref(),
                Some(&expected.join(&workspace.id))
            );
            let _ = kill(State(app.clone()), UrlPath(workspace.id))
                .await
                .unwrap();
        }

        let old_path = dir.0.join("previous-folder/t8");
        let base = git::head_sha(&repo).await.unwrap();
        git::create_worktree(&repo, "treadle/t8", &old_path, &base)
            .await
            .unwrap();
        let mut old = task();
        old.id = "t8".into();
        old.manual = true;
        old.worktree = Some(old_path.clone());
        old.branch = Some("treadle/t8".into());
        old.base_sha = Some(base);
        app.store.lock().unwrap().tasks.push(old);
        let Json(old) = dispatch(
            State(app.clone()),
            UrlPath("t8".into()),
            Json(Dispatch {
                queued_only: false,
                force: false,
                owns: None,
                shares: None,
                fresh: false,
                skip_setup: false,
                agent: Some(Agent::Claude),
                profile: None,
                args: vec![],
                workspace: None,
                sender: None,
            }),
        )
        .await
        .unwrap();
        assert_eq!(old.worktree.as_ref(), Some(&old_path));
        assert!(!app.dot.join("relative tasks/t8").exists());
        let _ = kill(State(app.clone()), UrlPath(old.id)).await.unwrap();
        assert_eq!(
            git::run_git(&repo, &["status", "--porcelain"])
                .await
                .unwrap(),
            ""
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dispatch_refuses_foreign_or_wrong_branch_worktrees_in_a_shared_folder() {
        use std::os::unix::fs::PermissionsExt as _;

        async fn project(repo: &Path, shared: &Path) -> Shared {
            std::fs::create_dir(repo).unwrap();
            let repo = repo.canonicalize().unwrap();
            git::run_git(&repo, &["init", "--quiet", "--initial-branch=main"])
                .await
                .unwrap();
            git::run_git(
                &repo,
                &[
                    "-c",
                    "user.name=Treadle",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--allow-empty",
                    "--quiet",
                    "-m",
                    "fixture",
                ],
            )
            .await
            .unwrap();
            let mut app = app();
            {
                let app = Arc::get_mut(&mut app).unwrap();
                app.repo = repo.clone();
                app.common = repo.join(".git");
                app.dot = repo.join(".treadle");
                app.state_file = app.dot.join("state.json");
                app.config_file = app.dot.join("config.json");
                app.exe = app.dot.join("bin/treadle");
            }
            std::fs::create_dir_all(app.exe.parent().unwrap()).unwrap();
            let stub = app.exe.with_file_name("claude");
            std::fs::write(&stub, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n").unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            Config {
                worktree_dir: Some(shared.to_string_lossy().into_owned()),
                ..Config::default()
            }
            .write_atomic(&app.config_file)
            .unwrap();
            app
        }

        fn draft(app: &Shared) -> String {
            create_task_record(
                app,
                CreateTask {
                    owns: Vec::new(),
                    shares: Vec::new(),
                    spec_file: None,
                    review: None,
                    name: None,
                    title: "Collision candidate".into(),
                    approve_plan: None,
                    module: "manual".into(),

                    profile: None,
                    steps: vec![],
                    prompt: String::new(),
                },
                true,
            )
            .unwrap()
            .0
            .id
        }

        async fn launch(app: &Shared, id: &str) -> ApiResult<TaskView> {
            dispatch(
                State(app.clone()),
                UrlPath(id.into()),
                Json(Dispatch {
                    queued_only: false,
                    force: false,
                    owns: None,
                    shares: None,
                    fresh: false,
                    skip_setup: false,
                    agent: Some(Agent::Claude),
                    profile: None,
                    args: vec![],
                    workspace: None,
                    sender: None,
                }),
            )
            .await
        }

        fn refused(result: ApiResult<TaskView>, path: &Path, reason: &str) {
            let Err(ApiError(status, message)) = result else {
                panic!("dispatch should refuse the path");
            };
            assert_eq!(status, StatusCode::CONFLICT);
            assert!(message.contains(&path.display().to_string()), "{message}");
            assert!(message.contains(reason), "{message}");
        }

        let dir = TestDir::new();
        let shared = dir.0.canonicalize().unwrap().join("shared-worktrees");
        let first = project(&dir.0.join("first"), &shared).await;
        let second = project(&dir.0.join("second"), &shared).await;
        // Both drafts reserve t1 before either repo creates its worktree.
        let first_id = draft(&first);
        let second_id = draft(&second);
        assert_eq!(first_id, "t1");
        assert_eq!(second_id, first_id);
        let path = shared.join(&first_id);
        let _ = launch(&first, &first_id).await.unwrap();
        let _ = kill(State(first.clone()), UrlPath(first_id.clone()))
            .await
            .unwrap();
        finish_stops(&first).await;
        let marker = std::fs::read(path.join(".treadle/task.json")).unwrap();
        let brief = std::fs::read(path.join(".treadle/TASK.md")).unwrap();

        refused(
            launch(&second, &second_id).await,
            &path,
            "another repository",
        );
        assert!(second.task(&second_id).unwrap().worktree.is_none());
        assert!(second.term(&second_id).is_none());
        assert_eq!(
            std::fs::read(path.join(".treadle/task.json")).unwrap(),
            marker
        );
        assert_eq!(std::fs::read(path.join(".treadle/TASK.md")).unwrap(), brief);

        second
            .with_task(&second_id, |task| {
                task.worktree = Some(path.clone());
                Ok(())
            })
            .unwrap();
        refused(
            launch(&second, &second_id).await,
            &path,
            "another repository",
        );
        second
            .with_task(&second_id, |task| {
                task.worktree = None;
                Ok(())
            })
            .unwrap();

        git::run_git(&path, &["checkout", "--quiet", "-b", "other-branch"])
            .await
            .unwrap();
        let _ = launch(&first, &first_id).await.unwrap();
        let _ = kill(State(first.clone()), UrlPath(first_id.clone()))
            .await
            .unwrap();
        finish_stops(&first).await;
        git::run_git(&path, &["checkout", "--quiet", "--detach"])
            .await
            .unwrap();
        let _ = launch(&first, &first_id).await.unwrap();
        assert_eq!(
            git::run_git(&path, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await
                .unwrap(),
            "HEAD"
        );
        let _ = kill(State(first.clone()), UrlPath(first_id.clone()))
            .await
            .unwrap();
        finish_stops(&first).await;
        first
            .with_task(&first_id, |task| {
                task.worktree = None;
                Ok(())
            })
            .unwrap();
        refused(launch(&first, &first_id).await, &path, "detached HEAD");
        git::run_git(&path, &["checkout", "--quiet", "other-branch"])
            .await
            .unwrap();
        refused(
            launch(&first, &first_id).await,
            &path,
            "expected refs/heads/treadle/t1",
        );
        assert!(first.term(&first_id).is_none());
        assert_eq!(std::fs::read(path.join(".treadle/TASK.md")).unwrap(), brief);

        git::run_git(&second.repo, &["checkout", "--quiet", "-b", "treadle/t1"])
            .await
            .unwrap();
        for folder in [dir.0.join("plain-folder"), second.dot.join("plain-folder")] {
            let path = folder.join(&second_id);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("keep"), "untouched").unwrap();
            let mut config = second.reload_config();
            config.worktree_dir = Some(folder.to_string_lossy().into_owned());
            config.write_atomic(&second.config_file).unwrap();
            refused(
                launch(&second, &second_id).await,
                &path,
                "Cannot use worktree",
            );
            assert!(!path.join(".treadle").exists());
            assert_eq!(
                std::fs::read_to_string(path.join("keep")).unwrap(),
                "untouched"
            );
        }

        git::run_git(&path, &["checkout", "--quiet", "treadle/t1"])
            .await
            .unwrap();
        let _ = launch(&first, &first_id).await.unwrap();
        let _ = kill(State(first.clone()), UrlPath(first_id)).await.unwrap();
        finish_stops(&first).await;
    }
}
