use super::dispatch::{Dispatch, dispatch, dispatch_at_size};
use super::tasks::{CreateTask, create_task_record};
use super::{ApiError, ApiResult, App, ROOT, Shared, conflict, not_found};
use crate::agents;
use crate::git;
use crate::model::{
    Agent, AgentReport, Progress, ReportGit, StatusTime, TaskRecord, TaskView, Usage,
    WorkspaceReport, now_ms,
};
use crate::review;
use crate::usage;
use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;

impl App {
    /// The task owning the worktree that `workspace` names, for an agent joining it.
    pub(super) fn workspace_host(
        &self,
        workspace: &str,
        joining: &str,
    ) -> std::result::Result<TaskRecord, ApiError> {
        let root_host = || TaskRecord {
            id: ROOT.into(),
            title: "Default".into(),
            module: "manual".into(),
            worktree: Some(self.repo.clone()),
            ..Default::default()
        };
        let mut host = if workspace == ROOT {
            root_host()
        } else {
            self.task(workspace)?
        };
        if let Some(owner) = &host.workspace {
            host = if owner == ROOT {
                root_host()
            } else {
                self.task(owner)?
            };
        }
        if host.id == joining {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "a task cannot join its own workspace".into(),
            ));
        }
        if host.worktree.is_none() {
            return Err(conflict(format!(
                "{} has no worktree yet; dispatch it first",
                host.id
            )));
        }
        if host.settled {
            return Err(conflict(format!(
                "{} is settled; unsettle it first",
                host.id
            )));
        }
        if host.setup.is_some() {
            return Err(conflict(format!(
                "{} has unfinished worktree setup; retry or start anyway first",
                host.id
            )));
        }
        Ok(host)
    }

    /// Tasks running in `id`'s worktree as guests.
    pub(super) fn guests(&self, id: &str) -> Vec<String> {
        let mut guests: Vec<String> = self
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|t| t.workspace.as_deref() == Some(id))
            .map(|t| t.id.clone())
            .collect();
        if let Ok(summaries) = super::archive::summaries(self) {
            for task in summaries
                .iter()
                .filter(|task| task.workspace.as_deref() == Some(id))
            {
                if !guests.contains(&task.id) {
                    guests.push(task.id.clone());
                }
            }
        }
        guests
    }
}

#[derive(Deserialize)]
pub(super) struct CreateWorkspace {
    pub(super) name: String,
    pub(super) branch: Option<String>,
    pub(super) agent: Option<Agent>,
    pub(super) profile: Option<String>,
    pub(super) module: Option<String>,
    #[serde(default)]
    pub(super) prompt: String,
    pub(super) approve_plan: Option<bool>,
}

pub(super) async fn create_workspace(
    State(app): State<Shared>,
    Json(body): Json<CreateWorkspace>,
) -> ApiResult<TaskView> {
    if body.name.trim().is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "name must not be blank".into(),
        ));
    }
    if app.has_git() {
        git::head_sha(&app.repo).await.map_err(|_| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "Make a first commit; workspaces branch from it.".into(),
            )
        })?;
    }
    let manual = body.prompt.trim().is_empty();
    let config = app.reload_config();
    let profile_policy = body
        .profile
        .as_deref()
        .and_then(|name| {
            config
                .profiles
                .get(name)
                .cloned()
                .or_else(|| app.native_profiles.lock().unwrap().get(name).cloned())
        })
        .map(|profile| profile.approve_plan)
        .unwrap_or_default();
    let approve_plan = !manual
        && body
            .approve_plan
            .unwrap_or_else(|| profile_policy.resolve(config.requests.approve_plan));
    let Json(task) = create_task_record(
        &app,
        CreateTask {
            owns: Vec::new(),
            shares: Vec::new(),
            spec_file: None,
            review: None,
            approve_plan: None,
            name: body.branch,
            title: body.name,
            module: body.module.unwrap_or_else(|| "manual".into()),

            profile: body.profile.clone(),
            steps: Vec::new(),
            prompt: body.prompt,
        },
        manual,
    )?;
    app.with_task(&task.id, |task| {
        task.plan.required = approve_plan;
        Ok(())
    })?;
    // A profile picks the agent itself; without one, a workspace is a shell.
    let agent = match (&body.agent, &body.profile) {
        (Some(agent), _) => Some(*agent),
        (None, Some(_)) => None,
        (None, None) if manual => Some(Agent::Shell),
        (None, None) => None,
    };
    dispatch(
        State(app),
        UrlPath(task.id),
        Json(Dispatch {
            queued_only: false,
            force: false,
            owns: None,
            shares: None,
            fresh: false,
            skip_setup: false,
            agent,
            profile: body.profile,
            args: Vec::new(),
            workspace: None,
            sender: None,
        }),
    )
    .await
}

#[derive(Deserialize)]
pub(super) struct AddAgent {
    #[serde(default)]
    pub(super) force: bool,
    #[serde(default)]
    pub(super) owns: Vec<String>,
    #[serde(default)]
    pub(super) shares: Vec<String>,
    #[serde(skip)]
    pub(super) merge_of: Option<String>,
    pub(super) cols: Option<u16>,
    pub(super) rows: Option<u16>,
    pub(super) title: Option<String>,
    pub(super) agent: Option<Agent>,
    pub(super) profile: Option<String>,
    #[serde(default)]
    pub(super) prompt: String,
}

/// Start another agent in an existing workspace's worktree, as a task of its own.
pub(super) async fn add_agent(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<AddAgent>,
) -> ApiResult<TaskView> {
    app.workspace_host(&id, "")?;
    // A close may still be cleaning up the agent this request refers to.
    let guard = app.lifecycle(&id).lock_owned().await;
    drop(guard);
    add_agent_task(&app, &id, body, None).await
}

pub(super) async fn add_agent_task(
    app: &Shared,
    id: &str,
    body: AddAgent,
    review_target: Option<(&TaskRecord, Option<&std::path::Path>, bool)>,
) -> ApiResult<TaskView> {
    let host = app.workspace_host(&id, "")?;
    if review_target.is_none() {
        super::stages::wait::ensure_not_waiting(&host)?;
    }
    let viewport = match (body.cols, body.rows) {
        (Some(cols), Some(rows)) if cols > 0 && rows > 0 => Some((cols, rows)),
        (None, None) => None,
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "cols and rows must both be positive".into(),
            ));
        }
    };
    if body.agent.is_none() && body.profile.is_none() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "pick an agent or a profile".into(),
        ));
    }
    let title = body
        .title
        .filter(|t| !t.trim().is_empty())
        .or_else(|| body.profile.clone())
        .or_else(|| body.agent.map(|a| agents::agent_name(a).to_string()))
        .unwrap_or_default();
    // Added agents have no steps. Reviewer launches always remain automatic.
    let manual = review_target.is_none() && body.prompt.trim().is_empty();
    let Json(task) = create_task_record(
        app,
        CreateTask {
            owns: body.owns,
            shares: body.shares,
            spec_file: None,
            review: None,
            approve_plan: None,
            name: None,
            title,
            module: host.module.clone(),

            profile: body.profile.clone(),
            steps: Vec::new(),
            prompt: body.prompt,
        },
        manual,
    )?;
    if let Some(owner) = &body.merge_of {
        app.with_task(&task.id, |task| {
            task.merge_of = Some(owner.clone());
            Ok(())
        })?;
    }
    if let Some((target, visual_directory, terminal_allowed)) = review_target {
        let at_steps = target.work_steps();
        let mut store = app.store.lock().unwrap();
        let reviewer = store
            .tasks
            .iter_mut()
            .find(|t| t.id == task.id)
            .ok_or_else(|| not_found("reviewer"))?;
        reviewer.review_of = Some(target.id.clone());
        reviewer.prompt = format!(
            "Your reviewer task id is `{id}`. Your own terminal id for evidence is `{id}`. After exercising the change, attach your terminal to the verdict with `{command} review pass --summary \"<findings and verification>\" --capture {id}=verification` (or `review changes` with the same capture argument).\n\n{prompt}",
            id = reviewer.id,
            command = crate::guide::command(&app.exe),
            prompt = reviewer.prompt,
        );
        let target = store
            .tasks
            .iter_mut()
            .find(|t| t.id == target.id)
            .ok_or_else(|| not_found("task"))?;
        if let Some(previous) = target.review.take() {
            target.review_history.push(previous);
        }
        target.review = Some(review::Review {
            criteria: Vec::new(),
            visual: visual_directory.map(|directory| review::VisualCheck {
                terminal_allowed,
                captures: Vec::new(),
                directory: directory.to_owned(),
                screenshots: Vec::new(),
                skipped: false,
            }),
            reviewer: task.id.clone(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps,
            requested_at: now_ms(),
            finished_at: None,
            pin: Default::default(),
        });
        app.persist(&store);
    }
    let result = dispatch_at_size(
        State(app.clone()),
        UrlPath(task.id.clone()),
        Json(Dispatch {
            queued_only: false,
            force: body.force,
            owns: None,
            shares: None,
            fresh: false,
            skip_setup: false,
            agent: body.agent,
            profile: body.profile,
            args: Vec::new(),
            workspace: Some(host.id),
            sender: None,
        }),
        viewport,
    )
    .await;
    if let Err(error) = &result {
        // Don't leave a draft behind for an agent that never started.
        let mut store = app.store.lock().unwrap();
        store.tasks.retain(|t| t.id != task.id);
        if let Some((target, _, _)) = review_target {
            if let Some(review) = store
                .tasks
                .iter_mut()
                .find(|t| t.id == target.id)
                .and_then(|t| t.review.as_mut())
            {
                if review.reviewer == task.id {
                    review.state = review::ReviewState::Failed;
                    review.summary = Some(format!("Reviewer could not start: {}", error.1));
                    review.finished_at = Some(now_ms());
                }
            }
        }
        app.persist(&store);
    }
    result
}

pub(super) async fn get_report(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<WorkspaceReport> {
    let owner = if id == ROOT {
        id
    } else {
        let task = app.task(&id)?;
        task.workspace.unwrap_or(id)
    };
    let host = if owner == ROOT {
        let root = app.root.lock().unwrap();
        TaskRecord {
            id: ROOT.into(),
            title: "Default".into(),
            module: "manual".into(),
            worktree: Some(app.repo.clone()),
            branch: root.branch.clone(),
            agent: root.agent,
            profile: root.profile.clone(),
            approval: root.approval,
            dispatched_at: root.dispatched_at,
            run: root.run.clone(),
            ..Default::default()
        }
    } else {
        app.task(&owner)?
    };
    if host.settled
        && host.worktree.as_ref().is_none_or(|worktree| {
            if app.has_git() {
                !git::is_checkout(worktree)
            } else {
                !worktree.exists()
            }
        })
        && !app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .any(|task| task.id == owner)
    {
        if let Some(bytes) = super::archive::blob(&app.dot, &owner, "report", "@report")? {
            super::archive::materialize(&app.dot, &owner)?;
            let mut report: WorkspaceReport =
                serde_json::from_slice(&bytes).map_err(anyhow::Error::from)?;
            report.archive_files_removed = super::archive::files_removed(&app.dot, &owner)?;
            clear_start_stage_views(&app, &mut report);
            return Ok(Json(report));
        }
    }
    let mut members = vec![host.clone()];
    members.extend(app.guests(&host.id).iter().filter_map(|g| app.task(g).ok()));
    let now = now_ms();

    let mut agents = Vec::new();
    for task in &members {
        let term = app.term(&task.id);
        if task.agent.is_some() && task.dispatched_at.is_none() && term.is_none() {
            continue;
        }
        let sessions: Vec<String> = task.run.session.iter().map(|s| s.id.clone()).collect();
        let usage = match task.agent {
            Some(agent) => {
                let sessions = sessions.clone();
                tokio::task::spawn_blocking(move || usage::usage(agent, &sessions))
                    .await
                    .ok()
                    .flatten()
            }
            None => None,
        };
        // Drop the store guard before live status reads the run's session.
        let mut review_rounds = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|reviewer| reviewer.review_of.as_deref() == Some(&task.id))
            .count()
            + task
                .review_history
                .iter()
                .chain(task.review.iter())
                .filter(|round| round.reviewer == "you")
                .count();
        let live_ids: std::collections::HashSet<_> = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .map(|task| task.id.clone())
            .collect();
        review_rounds += super::archive::summaries(&app)?
            .iter()
            .filter(|reviewer| {
                reviewer.review_of.as_deref() == Some(&task.id) && !live_ids.contains(&reviewer.id)
            })
            .count();
        let mut notes = task
            .run
            .session
            .as_ref()
            .filter(|session| session.agent == Agent::Codex)
            .map(|session| {
                let mut questions = app.codex_questions.lock().unwrap();
                let _ = questions.poll(Agent::Codex, &session.id, now);
                questions.cached_notes(&session.id)
            })
            .unwrap_or_default();
        if let Some(note) = super::agent_errors::report_note(&app, &task.id) {
            notes.push(note);
        }
        agents.push(AgentReport {
            plan: super::plans::plan_view(task),
            workspace_status: super::workspace_status::workspace_status(&app, task),
            phase: if task.id == ROOT {
                app.root_view(task.progress()).phase
            } else {
                app.phase(task).into()
            },
            evidence: super::archive::evidence(&app.dot, &task.id)?,
            review_rounds,
            notes,
            task: task.id.clone(),
            title: task.title.clone(),
            agent: task.agent,

            profile: task.profile.clone(),
            approval: task.approval,
            status: app.status(task, term.as_ref()),
            progress: task.progress(),
            steps: task.steps.clone(),
            sessions,
            time: task.run.time,
            peak_rss_mb: task.run.peak_rss_mb,
            wakes: task.run.wakes,
            usage,
        });
    }
    let mut time = StatusTime::default();
    let mut progress = Progress::default();
    let mut usage: Option<Usage> = None;
    for agent in &agents {
        time.merge(&agent.time);
        progress.done += agent.progress.done;
        progress.total += agent.progress.total;
        if let Some(u) = &agent.usage {
            usage.get_or_insert_with(Usage::default).merge(u);
        }
    }
    let dispatched_at = members.iter().filter_map(|t| t.dispatched_at).min();
    let settled_at = host.settled_at;

    let facts = if !app.has_git() && host.worktree.is_some() && host.id != ROOT {
        let repo = app.repo.clone();
        let task = host.clone();
        let view =
            tokio::task::spawn_blocking(move || super::folder_workspaces::read(&repo, &task, true))
                .await
                .map_err(anyhow::Error::from)??;
        super::folder_workspaces::facts(&view)
    } else if let (Some(worktree), Some(base)) = (&host.worktree, &host.base_sha) {
        if git::is_checkout(worktree) {
            git::report_facts(&app.repo, worktree, base)
                .await
                .unwrap_or_else(|_| host.report_git.clone().unwrap_or_default())
        } else {
            host.report_git.clone().unwrap_or_default()
        }
    } else {
        host.report_git.clone().unwrap_or_default()
    };
    let ReportGit {
        diff,
        files,
        commits,
        merged,
        ..
    } = facts;
    Ok(Json(WorkspaceReport {
        archive_files_removed: members.iter().any(|task| task.archive_files_removed),
        module_scope: crate::review::module_scope::from_files(
            &app.repo,
            &app.specs.lock().unwrap(),
            &host,
            files.iter().map(|file| file.path.clone()),
        ),
        chains: Vec::new(),
        review_rounds: agents.iter().map(|agent| agent.review_rounds).sum(),
        cleanup: host.cleanup.clone(),
        id: host.id.clone(),
        title: host.title.clone(),
        module: host.module.clone(),
        branch: host.branch.clone(),
        created_at: host.created_at,
        dispatched_at,
        settled_at,
        elapsed_ms: dispatched_at
            .map_or(0, |start| settled_at.unwrap_or(now).saturating_sub(start)),
        time,
        progress,
        agents,
        usage,
        diff,
        files,
        commits,
        merged,
    }))
}

#[derive(Default, Deserialize)]
pub(super) struct ReportRead {
    #[serde(default)]
    commits: bool,
    commit: Option<String>,
}

pub(super) async fn report_read(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(options): Query<ReportRead>,
) -> ApiResult<serde_json::Value> {
    let report = get_report(State(app.clone()), UrlPath(id)).await?.0;
    if let Some(sha) = options.commit {
        let commit = report
            .commits
            .iter()
            .find(|commit| commit.sha == sha)
            .ok_or_else(|| not_found("workspace commit"))?;
        return Ok(Json(commit_details(&app.repo, commit, true).await.unwrap_or_else(|_| {
            serde_json::json!({"sha":commit.sha,"subject":commit.subject,"at":commit.at,"unavailable":true})
        })));
    }
    let host = (report.id != ROOT)
        .then(|| app.task(&report.id))
        .transpose()?;
    let mut value = serde_json::to_value(&report).map_err(anyhow::Error::from)?;
    value["check"] = serde_json::to_value(host.as_ref().and_then(|task| task.check.as_ref()))
        .map_err(anyhow::Error::from)?;
    value["merged_commit"] = host
        .as_ref()
        .and_then(|task| task.merge.as_ref())
        .and_then(|record| record.commit.as_ref())
        .map(|sha| serde_json::Value::String(sha.clone()))
        .unwrap_or_default();
    if options.commits {
        let mut commits = Vec::new();
        for commit in &report.commits {
            commits.push(commit_details(&app.repo, commit, false).await.unwrap_or_else(|_| {
                serde_json::json!({"sha":commit.sha,"subject":commit.subject,"at":commit.at,"unavailable":true})
            }));
        }
        value["commits"] = commits.into();
    }
    Ok(Json(value))
}

async fn commit_details(
    repo: &std::path::Path,
    commit: &crate::model::CommitInfo,
    patch: bool,
) -> anyhow::Result<serde_json::Value> {
    let sha = &commit.sha;
    anyhow::ensure!(
        matches!(sha.len(), 40 | 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid commit id"
    );
    let metadata = git::run_git(
        repo,
        &["show", "--no-patch", "--format=%B%x00%an", sha, "--"],
    )
    .await?;
    let (message, author) = metadata
        .split_once('\0')
        .ok_or_else(|| anyhow::anyhow!("missing commit metadata"))?;
    let stats = git::git_output(
        repo,
        &[
            "show",
            "--format=",
            "--numstat",
            "--no-renames",
            "-z",
            sha,
            "--",
            ".",
            ":(exclude,glob)**/.treadle/**",
        ],
    )
    .await?;
    anyhow::ensure!(stats.status.success(), "commit statistics unavailable");
    let files: Vec<_> = stats
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .filter_map(|record| {
            let mut parts = record.splitn(3, |byte| *byte == b'\t');
            let insertions = std::str::from_utf8(parts.next()?).ok()?;
            let deletions = std::str::from_utf8(parts.next()?).ok()?;
            Some(crate::model::DiffFile {
                path: String::from_utf8_lossy(parts.next()?).into_owned(),
                insertions: insertions.parse().unwrap_or(0),
                deletions: deletions.parse().unwrap_or(0),
                untracked: false,
                note: (insertions == "-").then(|| "Binary file".into()),
            })
        })
        .collect();
    let mut text = if patch {
        git::run_git(
            repo,
            &[
                "show",
                "--format=",
                "--patch",
                "--no-ext-diff",
                "--no-renames",
                "--no-color",
                sha,
                "--",
                ".",
                ":(exclude,glob)**/.treadle/**",
            ],
        )
        .await?
    } else {
        String::new()
    };
    let mut notes = Vec::new();
    if text.len() > 1_000_000 {
        let mut end = 1_000_000;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        notes.push("Diff truncated at 1 MB");
    }
    Ok(
        serde_json::json!({"sha":sha,"subject":commit.subject,"message":message.trim_end(),"author":author.trim(),"agent":null,
        "at":commit.at,"stat":git::stat_of(&files),"files":files,"patch":text,"notes":notes,"unavailable":false}),
    )
}

fn clear_start_stage_views(app: &App, report: &mut WorkspaceReport) {
    report.chains.clear();
    report
        .agents
        .retain(|agent| agent.agent.is_none() || agent.status != crate::model::TaskStatus::Draft);
    for agent in &mut report.agents {
        if agent.phase == "queued" || agent.workspace_status.key == "staged" {
            if let Ok(task) = app.task(&agent.task) {
                agent.phase = app.phase(&task).into();
                agent.workspace_status = super::workspace_status::workspace_status(app, &task);
            } else {
                agent.phase = agent.status.as_str().into();
                agent.workspace_status =
                    crate::workspace_status::WorkspaceStatus::new(agent.status.as_str());
            }
        }
        agent
            .workspace_status
            .agents
            .retain(|row| row.status.key != "draft");
    }
}

#[cfg(test)]
mod tests {
    use super::super::dispatch::dispatch;
    use super::super::lifecycle::{hibernate, hibernate_task, kill, wake};
    use super::super::monitor::apply_events;
    use super::super::restore::{load_snapshot, save_snapshot};
    use super::super::tasks::{CreateTask, Settle, SettleError, create_task, settle};
    use super::super::{ApiError, ROOT, finish_stops};
    use super::{AddAgent, CreateWorkspace, add_agent, add_agent_task, create_workspace};
    use crate::config::Hibernate;
    use crate::git;
    use crate::model::{
        Agent, AgentEvent, Progress, Store, TaskStatus, events_name, snapshot_name,
    };
    use crate::snapshot::Snapshot;
    use crate::specs;
    use axum::Json;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::test_support::{TestDir, app, restore_fixture, task};

    #[tokio::test]
    async fn unstarted_guests_have_no_status_or_report_agent_rows() {
        use super::{clear_start_stage_views, get_report};
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut guest = task();
        guest.id = "t2".into();
        guest.workspace = Some("t1".into());
        guest.agent = Some(Agent::Shell);
        assert!(guest.stage.is_none());
        app.store.lock().unwrap().tasks.push(guest.clone());
        let owner = app.task("t1").unwrap();
        assert!(
            !app.view(&owner)
                .workspace_status
                .agents
                .iter()
                .any(|agent| agent.task == "t2")
        );
        assert!(app.view(&guest).workspace_status.agents.is_empty());
        let Json(mut report) = get_report(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert!(!report.agents.iter().any(|agent| agent.task == "t2"));
        assert!(report.chains.is_empty());
        let mut queued = report.agents[0].clone();
        queued.task = "t2".into();
        queued.agent = Some(Agent::Shell);
        queued.status = TaskStatus::Draft;
        queued.phase = "queued".into();
        report.agents.push(queued);
        report.chains.push("Owner → Unstarted guest".into());
        report.agents[0].workspace_status.key = "staged".into();
        clear_start_stage_views(&app, &mut report);
        assert_eq!(report.agents.len(), 1);
        assert!(report.chains.is_empty());
        assert_ne!(report.agents[0].workspace_status.key, "staged");
    }

    #[tokio::test]
    async fn dispatch_and_workspace_add_start_alongside_the_running_owner() {
        use super::dispatch_at_size;
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let Json(owner) = dispatch_at_size(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(
                serde_json::from_value(
                    serde_json::json!({"agent":"shell", "args":["-c", "sleep 60"]}),
                )
                .unwrap(),
            ),
            None,
        )
        .await
        .unwrap();
        let mut guest = task();
        guest.id = "t2".into();
        app.store.lock().unwrap().tasks.push(guest);
        let Json(dispatched) = dispatch_at_size(
            State(app.clone()), UrlPath("t2".into()),
            Json(serde_json::from_value(serde_json::json!({"agent":"shell", "workspace":"t1", "args":["-c", "sleep 60"]})).unwrap()), None,
        ).await.unwrap();
        let Json(added) = add_agent(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(serde_json::from_value(serde_json::json!({"agent":"shell"})).unwrap()),
        )
        .await
        .unwrap();
        for guest in [&dispatched, &added] {
            assert!(guest.dispatched_at.is_some());
            assert!(guest.stage.is_none());
            assert_eq!(guest.worktree, owner.worktree);
            assert_eq!(guest.workspace.as_deref(), Some("t1"));
        }
        for id in ["t1", "t2", added.id.as_str()] {
            let term = app
                .term(id)
                .expect("all three agents have terminals without waiting for a predecessor");
            assert!(term.exit_code().is_none());
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn a_settled_folder_git_no_longer_tracks_reads_the_saved_report() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let worktree = app.task("t1").unwrap().worktree.unwrap();
        let base = app.task("t1").unwrap().base_sha.unwrap();
        let facts = git::report_facts(&app.repo, &worktree, &base)
            .await
            .unwrap();
        assert!(!facts.files.is_empty() && !facts.commits.is_empty());
        app.with_task("t1", |task| {
            task.report_git = Some(facts.clone());
            task.settled = true;
            task.settled_at = Some(1);
            Ok(())
        })
        .unwrap();
        // Git's metadata for the worktree is gone, but its folder is left.
        let gitdir = std::fs::read_to_string(worktree.join(".git")).unwrap();
        let gitdir = worktree.join(gitdir.trim().strip_prefix("gitdir: ").unwrap());
        std::fs::remove_dir_all(&gitdir).unwrap();
        assert!(worktree.is_dir() && !git::is_checkout(&worktree));
        let report = super::get_report(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        assert_eq!(report.files.len(), facts.files.len());
        assert_eq!(report.commits.len(), facts.commits.len());
        super::super::views::get_task(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        super::super::away::get(
            State(app.clone()),
            UrlPath("t1".into()),
            axum::extract::Query(serde_json::from_value(serde_json::json!({"since": 0})).unwrap()),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn report_read_retains_checks_and_reads_commit_details_after_worktree_removal() {
        use super::{ReportRead, report_read};
        use axum::extract::Query;
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let worktree = app.task("t1").unwrap().worktree.unwrap();
        git::run_git(
            &worktree,
            &[
                "commit",
                "--amend",
                "--quiet",
                "-m",
                "Task changes\n\nDetailed reason",
            ],
        )
        .await
        .unwrap();
        let sha = git::head_sha(&worktree).await.unwrap();
        let base = app.task("t1").unwrap().base_sha.unwrap();
        let facts = git::report_facts(&app.repo, &worktree, &base)
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.report_git = Some(facts);
            task.settled_at = Some(1);
            task.check = Some(crate::merge::CheckReport {
                tree: "tree".into(),
                reusable: true,
                result: "passed".into(),
                entries: Vec::new(),
                log: String::new(),
            });
            Ok(())
        })
        .unwrap();
        git::run_git(
            &app.repo,
            &["worktree", "remove", worktree.to_str().unwrap()],
        )
        .await
        .unwrap();
        git::run_git(&app.repo, &["merge", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        git::run_git(&app.repo, &["branch", "-d", "treadle/t1"])
            .await
            .unwrap();
        let before = git::run_git(&app.repo, &["status", "--porcelain"])
            .await
            .unwrap();
        let response = report_read(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(ReportRead {
                commit: Some(sha.clone()),
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(response["message"], "Task changes\n\nDetailed reason");
        assert_eq!(response["stat"]["files"], 2);
        assert!(response["patch"].as_str().unwrap().contains("+after"));
        assert!(response["agent"].is_null());
        let report = report_read(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(ReportRead {
                commits: true,
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(report["check"]["result"], "passed");
        assert_eq!(report["commits"][0]["sha"], sha);
        let error = report_read(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(ReportRead {
                commit: Some(base),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(error.0, StatusCode::NOT_FOUND);
        app.with_task("t1", |task| {
            task.report_git.as_mut().unwrap().commits[0].sha = "a".repeat(40);
            Ok(())
        })
        .unwrap();
        let missing = report_read(
            State(app.clone()),
            UrlPath("t1".into()),
            Query(ReportRead {
                commit: Some("a".repeat(40)),
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(missing["unavailable"], true);
        assert_eq!(
            git::run_git(&app.repo, &["status", "--porcelain"])
                .await
                .unwrap(),
            before
        );
    }

    #[tokio::test]
    async fn module_scope_is_exposed_in_details_and_reports_after_worktree_removal() {
        let app = app();
        for (path, id, parent) in [
            ("src/SPEC.md", "core", "architecture"),
            ("src/review/SPEC.md", "review", "core"),
            ("src/board/SPEC.md", "board", "core"),
        ] {
            let file = app.repo.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(
                file,
                format!("---\nid: {id}\ntype: module-design\nparent: {parent}\n---\n"),
            )
            .unwrap();
        }
        *app.specs.lock().unwrap() = specs::scan(&app.repo);
        let mut task = task();
        task.module = "review".into();
        task.worktree = Some(app.repo.join("removed"));
        task.base_sha = Some("base".into());
        task.report_git = Some(crate::model::ReportGit {
            files: ["src/review/a.rs", "src/board/b.rs"]
                .map(|path| crate::model::DiffFile {
                    path: path.into(),
                    insertions: 1,
                    deletions: 0,
                    untracked: false,
                    note: None,
                })
                .to_vec(),
            ..Default::default()
        });
        app.store.lock().unwrap().tasks.push(task);
        let detail = super::super::views::get_task(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        let report = super::get_report(State(app), UrlPath("t1".into()))
            .await
            .unwrap()
            .0;
        let detail = detail.module_scope.unwrap();
        assert_eq!(
            detail.summary,
            "Modules: review (1 file) · board (1 file, outside)"
        );
        assert_eq!(report.module_scope.unwrap().summary, detail.summary);
    }

    #[tokio::test]
    async fn worked_past_codex_question_is_a_report_note_without_a_reply_need() {
        use crate::model::{AgentState, Session, StepStatus};
        use crate::pty::{Spawn, Terminal};

        let app = app();
        let home = app.repo.join("home");
        let logs = home.join(".codex/sessions/2026/11/01");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("rollout-fixture-session.jsonl"),
            include_str!("../../tests/data/codex_0166_questions/t276.jsonl"),
        )
        .unwrap();
        *app.codex_questions.lock().unwrap() =
            crate::codex_questions::Cache::with_home(home.clone());
        let mut task = task();
        task.agent = Some(Agent::Codex);
        task.dispatched_at = Some(1);
        task.review_enabled = Some(false);
        task.run.session = Some(Session {
            agent: Agent::Codex,
            id: "session".into(),
        });
        task.add_step("Implement".into(), None);
        task.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "while IFS= read -r line; do :; done".into()],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap();
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), term.clone());
        app.agent_states.lock().unwrap().insert(
            task.id.clone(),
            crate::monitor::HookState::new(AgentState::Idle, crate::model::now_ms()),
        );
        let view = app.view(&task);
        assert_eq!(view.status, TaskStatus::Done);
        assert_ne!(view.workspace_status.key, "waiting");
        assert!(view.workspace_status.needs.is_none());
        let Json(report) = super::get_report(State(app.clone()), UrlPath(task.id.clone()))
            .await
            .unwrap();
        let note = "Asked earlier: When should I apply the antislop skill? - During the work - After the work (continued without an answer)";
        assert_eq!(report.agents[0].notes, [note]);
        assert_eq!(report.agents[0].status, TaskStatus::Done);
        assert!(report.agents[0].workspace_status.needs.is_none());
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["agents"][0]["notes"], serde_json::json!([note]));
        let mut old_agent = json["agents"][0].clone();
        old_agent.as_object_mut().unwrap().remove("notes");
        let old_agent: crate::model::AgentReport = serde_json::from_value(old_agent).unwrap();
        assert!(old_agent.notes.is_empty(), "older reports remain readable");

        term.kill();
        app.terms.lock().unwrap().remove(&task.id);
        app.store.lock().unwrap().tasks[0].settled = true;
        *app.codex_questions.lock().unwrap() = crate::codex_questions::Cache::with_home(home);
        let Json(report) = super::get_report(State(app.clone()), UrlPath(task.id))
            .await
            .unwrap();
        assert_eq!(
            report.agents[0].notes,
            [note],
            "settled reports replay the log"
        );
        assert!(report.agents[0].workspace_status.needs.is_none());
    }

    #[tokio::test]
    async fn workspace_join_conflict_is_409_and_force_returns_build_warnings_and_logs_them() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n");
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        app.store.lock().unwrap().tasks.clear();
        std::fs::write(dir.0.join("Cargo.toml"), "[package]\n").unwrap();
        let owner = add_agent(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Json(
                serde_json::from_value(
                    serde_json::json!({"agent":"shell", "owns":["src/**"], "prompt":"Work"}),
                )
                .unwrap(),
            ),
        )
        .await
        .unwrap()
        .0;
        let body = || {
            serde_json::from_value(serde_json::json!({"agent":"shell", "owns":["src/new.rs"]}))
                .unwrap()
        };
        let Err(error) = add_agent(State(app.clone()), UrlPath(ROOT.into()), Json(body())).await
        else {
            panic!("join accepted");
        };
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert!(
            error.1.contains(&owner.id) && error.1.contains("src/new.rs") && error.1.contains("t2")
        );
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
        let mut body: AddAgent = body();
        body.force = true;
        let guest = add_agent(State(app.clone()), UrlPath(ROOT.into()), Json(body))
            .await
            .unwrap()
            .0;
        assert!(guest.warnings[0].contains("both build .;"));
        let events =
            std::fs::read_to_string(app.task(&guest.id).unwrap().events_file().unwrap()).unwrap();
        assert!(events.contains("both build .;") && events.contains("warning"));
        let brief = std::fs::read_to_string(
            dir.0
                .join(".treadle")
                .join(app.task(&owner.id).unwrap().brief_name()),
        )
        .unwrap();
        assert!(brief.contains(&guest.id));
        for id in [&owner.id, &guest.id] {
            let _ = kill(State(app.clone()), UrlPath(id.clone())).await.unwrap();
        }
    }

    #[tokio::test]
    async fn declared_paths_round_trip_create_add_dispatch_store_and_status() {
        let dir = TestDir::new();
        let app = restore_fixture(&dir, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n");
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        app.store.lock().unwrap().tasks.clear();
        let body = serde_json::from_value(serde_json::json!({
            "title":"Owner", "module":"core", "owns":["src/**"], "shares":["docs/contract.md"]
        }))
        .unwrap();
        let owner = super::create_task_record(&app, body, false).unwrap().0;
        assert_eq!(owner.owns, ["src/**"]);
        assert_eq!(owner.shares, ["docs/contract.md"]);
        let guest = add_agent(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Json(
                serde_json::from_value(serde_json::json!({
                    "agent":"shell", "owns":["tests/**"], "shares":["docs/contract.md"]
                }))
                .unwrap(),
            ),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(guest.owns, ["tests/**"]);
        let body = serde_json::from_value(serde_json::json!({
            "agent":"shell", "workspace":"root", "owns":["src/core/**"], "shares":["README.md"]
        }))
        .unwrap();
        let owner = dispatch(State(app.clone()), UrlPath(owner.id.clone()), Json(body))
            .await
            .unwrap()
            .0;
        assert_eq!(owner.owns, ["src/core/**"]);
        assert_eq!(owner.shares, ["README.md"]);
        let state = serde_json::to_value(app.state_view()).unwrap();
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(
            saved
                .tasks
                .iter()
                .any(|t| t.id == owner.id && t.owns == owner.owns)
        );
        assert!(
            state["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == owner.id && t["shares"] == serde_json::json!(["README.md"]))
        );
        let brief = std::fs::read_to_string(
            dir.0
                .join(".treadle")
                .join(app.task(&owner.id).unwrap().brief_name()),
        )
        .unwrap();
        assert!(
            brief.contains("## Paths")
                && brief.contains("src/core/**")
                && brief.contains(&guest.id)
        );
        assert!(brief.contains("never `git add -A`") && brief.contains("wait and retry"));
        for id in [&owner.id, &guest.id] {
            let _ = kill(State(app.clone()), UrlPath(id.clone())).await.unwrap();
        }
    }

    #[tokio::test]
    async fn default_workspace_reports_include_reviewed_guests_after_the_reviewer_closes() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().repo = dir.0.clone();
        let mut target = task();
        target.workspace = Some(ROOT.into());
        target.review = Some(crate::review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t2".into(),
            state: crate::review::ReviewState::Passed,
            summary: Some("Full final review summary".into()),
            at_steps: 0,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        let mut reviewer = task();
        reviewer.id = "t2".into();
        reviewer.workspace = Some(ROOT.into());
        reviewer.review_of = Some("t1".into());
        reviewer.run.stopped = true;
        app.store.lock().unwrap().tasks = vec![target, reviewer];
        for id in [ROOT, "t1"] {
            let report = super::get_report(State(app.clone()), UrlPath(id.into()))
                .await
                .unwrap()
                .0;
            assert_eq!(report.id, ROOT);
            assert_eq!(report.title, "Default");
            assert_eq!(report.review_rounds, 1);
            assert_eq!(
                report
                    .agents
                    .iter()
                    .find(|agent| agent.task == "t1")
                    .unwrap()
                    .review_rounds,
                1
            );
            assert_eq!(
                report
                    .agents
                    .iter()
                    .find(|agent| agent.task == "t2")
                    .unwrap()
                    .review_rounds,
                0
            );
            assert_eq!(
                report
                    .agents
                    .iter()
                    .map(|agent| agent.task.as_str())
                    .collect::<Vec<_>>(),
                [ROOT, "t1", "t2"]
            );
        }
        let target = app.task("t1").unwrap();
        assert_eq!(
            target.review.unwrap().summary.as_deref(),
            Some("Full final review summary")
        );
        assert!(!app.view(&app.task("t2").unwrap()).has_terminal);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn folder_default_agents_keep_local_events_and_snapshots_and_resume() {
        let dir = TestDir::new();
        let mut app = restore_fixture(
            &dir,
            "#!/bin/sh\nprintf 'ready in %s' \"$TREADLE_WORKTREE\"\nwhile IFS= read -r line; do :; done\n",
        );
        {
            let app = Arc::get_mut(&mut app).unwrap();
            app.common = dir.0.join(".git");
            app.config_file = app.dot.join("config.json");
        }
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        app.store.lock().unwrap().tasks.clear();
        app.config.lock().unwrap().hibernate = Hibernate::Close;
        app.config
            .lock()
            .unwrap()
            .write_atomic(&app.config_file)
            .unwrap();
        std::fs::write(dir.0.join("goal.md"),"---\nid: goal\ntype: goal-and-requirements\ntitle: Folder specs\nstatus: active\n---\n\n# Folder project\n").unwrap();
        *app.specs.lock().unwrap() = specs::scan(&dir.0);
        let Json(agent) = add_agent(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Json(AddAgent {
                force: false,
                owns: Vec::new(),
                shares: Vec::new(),
                merge_of: None,
                cols: Some(39),
                rows: Some(9),
                title: None,
                agent: Some(Agent::Claude),
                profile: None,

                prompt: String::new(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(agent.worktree.as_ref(), Some(&dir.0));
        assert_eq!(app.terms.lock().unwrap()[&agent.id].size(), (9, 39));
        assert!(agent.branch.is_none());
        assert!(agent.has_terminal);
        assert!(app.dot.join(format!("events-{}.jsonl", agent.id)).is_file());
        assert!(!app.common.exists());
        let state = app.state_view();
        assert!(!state.git && !state.has_commits);
        assert!(state.root.branch.is_none());
        assert!(!state.modules.is_empty());
        let term = app.term(&agent.id).unwrap();
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        hibernate_task(&app, &agent.id, false).await.unwrap();
        assert!(app.dot.join(snapshot_name(&agent.id, true)).is_file());
        let _ = wake(State(app.clone()), UrlPath(agent.id.clone()))
            .await
            .unwrap();
        assert_eq!(app.run(&agent.id).unwrap().wakes, 1);
        let _ = kill(State(app.clone()), UrlPath(agent.id)).await.unwrap();
        finish_stops(&app).await;
    }

    #[tokio::test]
    async fn folder_git_only_actions_are_clear_client_errors_without_creating_tasks() {
        let dir = TestDir::new();
        let mut app = app();
        {
            let app = Arc::get_mut(&mut app).unwrap();
            app.repo = dir.0.clone();
            app.common = dir.0.join(".git");
        }
        app.git.store(false, std::sync::atomic::Ordering::Relaxed);
        app.store.lock().unwrap().tasks.push(task());
        let merged = super::super::merges::queue::enqueue_one(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Json(super::super::merges::Request::default()),
        )
        .await
        .err()
        .unwrap();
        for error in [merged] {
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert!(error.1.contains("isn't a git repository"));
        }
        assert!(
            matches!(settle(State(app.clone()),UrlPath("t1".into()),Json(Settle{settled:true,force:true})).await,Err(SettleError::Api(ApiError(StatusCode::BAD_REQUEST,message))) if message.contains("has not been created"))
        );
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
    }

    #[tokio::test]
    async fn unborn_repos_explain_the_first_commit_requirement_before_creating_a_workspace() {
        let dir = TestDir::new();
        git::run_git(&dir.0, &["init", "--quiet"]).await.unwrap();
        let mut app = app();
        {
            let app = Arc::get_mut(&mut app).unwrap();
            app.repo = dir.0.clone();
            app.common = dir.0.join(".git");
        }
        let error = create_workspace(
            State(app.clone()),
            Json(CreateWorkspace {
                name: "Work".into(),
                approve_plan: None,
                prompt: String::new(),
                branch: None,
                agent: None,
                profile: None,
                module: None,
            }),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert_eq!(error.1, "Make a first commit; workspaces branch from it.");
        assert!(app.store.lock().unwrap().tasks.is_empty());
    }

    #[tokio::test]
    async fn manual_endpoints_persist_the_mode_and_wake_without_injecting_a_brief() {
        let _load = crate::test_wait::CpuLoad::start();
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new();
        let repo = dir.0.canonicalize().unwrap();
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
        let bin = repo.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let stub = bin.join("claude");
        std::fs::write(&stub, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$TREADLE_WORKTREE/.treadle/launch-$TREADLE_TASK\"\nprintf ready\nwhile IFS= read -r line; do :; done\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut app = app();
        {
            let app = Arc::get_mut(&mut app).unwrap();
            app.repo = repo.clone();
            app.common = repo.join(".git");
            app.dot = repo.join(".treadle");
            app.state_file = app.dot.join("state.json");
            app.config_file = app.dot.join("config.json");
            app.exe = bin.join("treadle");
        }
        std::fs::create_dir_all(&app.dot).unwrap();
        let mut config = app.reload_config();
        config.hibernate = crate::config::Hibernate::Close;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        git::run_git(&repo, &["checkout", "--quiet", "-b", "default-branch"])
            .await
            .unwrap();
        let root_events = b"{\"type\":\"agent_state\",\"state\":\"idle\",\"source\":\"fixture\"}\n";
        std::fs::write(app.dot.join("events.jsonl"), root_events).unwrap();
        let root_snapshot = Snapshot::new(91, 27, b"root-only");
        save_snapshot(&app, ROOT, &root_snapshot).await.unwrap();
        let root_snapshot_bytes = std::fs::read(app.dot.join("snapshot.bin")).unwrap();
        let guest = add_agent(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Json(AddAgent {
                force: false,
                owns: Vec::new(),
                shares: Vec::new(),
                merge_of: None,
                cols: None,
                rows: None,
                title: None,
                agent: Some(Agent::Claude),
                profile: None,

                prompt: String::new(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(guest.manual);
        assert!(!guest.settled);
        assert_eq!(guest.workspace.as_deref(), Some(ROOT));
        assert_eq!(guest.worktree.as_ref(), Some(&repo));
        assert_eq!(guest.branch.as_deref(), Some("default-branch"));
        assert!(app.root.lock().unwrap().dispatched_at.is_none());
        assert_eq!(crate::client::marker(&app.dot).unwrap().task_id, ROOT);
        assert!(app.dot.join(format!("TASK-{}.md", guest.id)).is_file());
        crate::client::append_event(
            &app.dot,
            &events_name(&guest.id, true),
            &AgentEvent::StepAdd {
                kind: crate::model::StepKind::Work,
                title: "User-requested step".into(),
                after: None,
            },
        )
        .unwrap();
        apply_events(&app).await.unwrap();
        assert_eq!(app.task(&guest.id).unwrap().steps.len(), 1);
        assert_eq!(
            std::fs::read(app.dot.join("events.jsonl")).unwrap(),
            root_events
        );
        for settled in [true, false] {
            assert!(matches!(
                settle(
                    State(app.clone()),
                    UrlPath(guest.id.clone()),
                    Json(Settle {
                        settled,
                        force: true
                    })
                )
                .await,
                Err(SettleError::Api(ApiError(StatusCode::BAD_REQUEST, _)))
            ));
        }
        let sleeping = hibernate(State(app.clone()), UrlPath(guest.id.clone()))
            .await
            .unwrap()
            .0;
        assert_eq!(sleeping.status, TaskStatus::Hibernated);
        assert_eq!(
            std::fs::read(app.dot.join("snapshot.bin")).unwrap(),
            root_snapshot_bytes
        );
        assert!(app.dot.join(snapshot_name(&guest.id, true)).is_file());
        app.snapshots.lock().unwrap().remove(&guest.id);
        load_snapshot(&app, &guest.id, &repo, true);
        assert!(app.snapshots.lock().unwrap().contains_key(&guest.id));
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        let mut restarted = saved
            .tasks
            .iter()
            .find(|task| task.id == guest.id)
            .unwrap()
            .clone();
        restarted.run.after_restart();
        assert!(restarted.run.hibernated && restarted.manual);
        assert_eq!(restarted.workspace.as_deref(), Some(ROOT));
        let resumed = wake(State(app.clone()), UrlPath(guest.id.clone()))
            .await
            .unwrap()
            .0;
        assert_eq!(resumed.workspace.as_deref(), Some(ROOT));
        let closed = kill(State(app.clone()), UrlPath(guest.id.clone()))
            .await
            .unwrap()
            .0;
        assert!(!closed.has_terminal && !closed.settled);
        assert!(!app.task(&guest.id).unwrap().run.hibernated);
        assert!(app.term(&guest.id).is_none());
        assert_eq!(
            std::fs::read(app.dot.join("events.jsonl")).unwrap(),
            root_events
        );
        let workspace = create_workspace(
            State(app.clone()),
            Json(CreateWorkspace {
                name: "Manual workspace".into(),
                approve_plan: None,
                prompt: " \n".into(),
                branch: None,
                agent: Some(Agent::Claude),
                profile: None,
                module: None,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(workspace.manual);
        assert!(workspace.steps.is_empty());
        assert!(!app.root_view(Progress::default()).manual);
        let worktree = workspace.worktree.clone().unwrap();
        let launch_file = worktree.join(format!(".treadle/launch-{}", workspace.id));
        let args = read_launch(&app, &workspace.id, &launch_file).await;
        assert!(!args.contains("--append-system-prompt"));
        assert!(!args.contains("Read .treadle/"));
        let request = create_workspace(
            State(app.clone()),
            Json(CreateWorkspace {
                name: "Fix login".into(),
                approve_plan: None,
                branch: Some("fix-login".into()),
                agent: Some(Agent::Claude),
                profile: None,
                module: Some("auth".into()),
                prompt: "Fix the flaky login test".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(!request.manual);
        assert_eq!(request.module, "auth");
        assert_eq!(request.branch.as_deref(), Some("treadle/fix-login"));
        let brief =
            std::fs::read_to_string(request.worktree.as_ref().unwrap().join(".treadle/TASK.md"))
                .unwrap();
        assert!(brief.contains("Fix the flaky login test"));
        assert!(brief.contains("Before editing files, add 2–6 commit-sized steps"));
        let _ = kill(State(app.clone()), UrlPath(request.id)).await.unwrap();
        for (index, (project, profile, workspace, expected)) in [
            (true, crate::config::PlanApproval::Inherit, None, true),
            (false, crate::config::PlanApproval::On, None, true),
            (true, crate::config::PlanApproval::Off, None, false),
            (true, crate::config::PlanApproval::On, Some(false), false),
            (false, crate::config::PlanApproval::Off, Some(true), true),
            (false, crate::config::PlanApproval::Inherit, None, false),
        ]
        .into_iter()
        .enumerate()
        {
            let mut config = app.reload_config();
            config.requests.approve_plan = project;
            config.profiles.get_mut("claude").unwrap().approve_plan = profile;
            config.write_atomic(&app.config_file).unwrap();
            let task = create_workspace(
                State(app.clone()),
                Json(CreateWorkspace {
                    name: format!("Plan case {index}"),
                    branch: Some(format!("plan-case-{index}")),
                    agent: None,
                    profile: Some("claude".into()),
                    module: None,
                    prompt: "Fix the login test".into(),
                    approve_plan: workspace,
                }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(task.plan.required, expected, "case {index}");
            let brief =
                std::fs::read_to_string(task.worktree.as_ref().unwrap().join(".treadle/TASK.md"))
                    .unwrap();
            assert_eq!(brief.contains("plan ready` and stop"), expected);
            let _ = kill(State(app.clone()), UrlPath(task.id)).await.unwrap();
        }
        assert!(worktree.join(".treadle/TASK.md").is_file());
        async fn read_launch(app: &crate::daemon::Shared, id: &str, path: &Path) -> String {
            crate::test_wait::timeout(async {
                loop {
                    if let Ok(args) = std::fs::read_to_string(path)
                        && args.contains("--settings")
                    {
                        break args;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "fixture recorded launch arguments: {error}; {}: {:?}; setup: {:?}; terminal: {:?}",
                    path.display(),
                    std::fs::read_to_string(path),
                    app.task(id).unwrap().setup,
                    app.term(id).map(|term| term.tail(5))
                )
            })
        }
        std::fs::remove_file(&launch_file).unwrap();
        let sleeping = hibernate(State(app.clone()), UrlPath(workspace.id.clone()))
            .await
            .unwrap()
            .0;
        assert!(sleeping.manual);
        assert_eq!(sleeping.status, TaskStatus::Hibernated);
        let resumed = wake(State(app.clone()), UrlPath(workspace.id.clone()))
            .await
            .unwrap()
            .0;
        assert!(resumed.manual);
        let args = read_launch(&app, &workspace.id, &launch_file).await;
        assert!(args.contains("--resume"));
        assert!(!args.contains("--append-system-prompt"));
        for (prompt, manual) in [("", true), (" \n", true), ("Write tests", false)] {
            let guest = add_agent(
                State(app.clone()),
                UrlPath(workspace.id.clone()),
                Json(AddAgent {
                    force: false,
                    owns: Vec::new(),
                    shares: Vec::new(),
                    merge_of: None,
                    cols: None,
                    rows: None,
                    title: None,
                    agent: Some(Agent::Claude),
                    profile: None,

                    prompt: prompt.into(),
                }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(guest.manual, manual);
            assert!(guest.steps.is_empty());
            assert_eq!(guest.workspace.as_deref(), Some(workspace.id.as_str()));
        }
        let target = app.task(&workspace.id).unwrap();
        let reviewer = add_agent_task(
            &app,
            &workspace.id,
            AddAgent {
                force: false,
                owns: Vec::new(),
                shares: Vec::new(),
                merge_of: None,
                cols: None,
                rows: None,
                title: Some("Reviewer".into()),
                agent: Some(Agent::Claude),
                profile: None,

                prompt: String::new(),
            },
            Some((&target, None, false)),
        )
        .await
        .unwrap()
        .0;
        assert!(!reviewer.manual);
        let automatic = create_task(
            State(app.clone()),
            Json(CreateTask {
                owns: Vec::new(),
                shares: Vec::new(),
                spec_file: None,
                review: None,
                name: None,
                title: "Orchestrated".into(),
                approve_plan: None,
                module: "manual".into(),

                profile: None,
                steps: Vec::new(),
                prompt: String::new(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(!automatic.manual);
        let saved: Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(
            saved
                .tasks
                .iter()
                .find(|t| t.id == workspace.id)
                .unwrap()
                .manual
        );
        let terms: Vec<_> = app.terms.lock().unwrap().values().cloned().collect();
        futures_util::future::join_all(terms.iter().map(|term| term.kill_and_wait())).await;
        finish_stops(&app).await;
        assert_eq!(app.task(&guest.id).unwrap().exit_code, Some(0));
    }

    #[tokio::test]
    async fn blank_workspace_names_are_rejected_without_creating_a_task() {
        let app = app();
        for name in ["", " \t\n"] {
            let result = create_workspace(
                State(app.clone()),
                Json(CreateWorkspace {
                    name: name.into(),
                    approve_plan: None,
                    prompt: String::new(),
                    branch: None,
                    agent: None,
                    profile: None,
                    module: None,
                }),
            )
            .await;
            assert!(matches!(result, Err(ApiError(StatusCode::BAD_REQUEST, _))));
        }
        let store = app.store.lock().unwrap();
        assert!(store.tasks.is_empty());
        assert_eq!(store.next_task, 0);
    }
}
