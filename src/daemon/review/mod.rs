pub(super) mod early;
pub(super) mod fix;
#[cfg(all(test, unix))]
mod fixtures;
pub(super) mod pin;
#[cfg(all(test, unix))]
mod slots;

use super::lifecycle::{hibernate_as_locked, owner_lifecycle, stop_task_processes};
use super::restore::save_snapshot;
use super::workspaces::{AddAgent, add_agent_task};
use super::{ApiError, ApiResult, App, ROOT, Shared, conflict};
use crate::config::Hibernate;
use crate::model::{Agent, StepStatus, TaskRecord, TaskStatus, TaskView, now_ms};
use crate::review;
use anyhow::Result;
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

const REVIEW_PROFILE_REQUIRED: &str = "No review profile is set. Choose one in Settings › Review.";

/// Review starts in flight, and the early-start marks review prep leaves
/// while its check runs.
#[derive(Default)]
pub(super) struct Starts {
    tokens: HashMap<String, Weak<()>>,
    early: early::Marks,
}

impl Starts {
    fn prune(&mut self) {
        self.tokens.retain(|_, token| token.strong_count() > 0);
    }

    fn insert(&mut self, id: String) -> Option<Arc<()>> {
        self.prune();
        if self.tokens.contains_key(&id) {
            return None;
        }
        let token = Arc::new(());
        self.tokens.insert(id, Arc::downgrade(&token));
        Some(token)
    }

    pub(super) fn contains(&mut self, id: &str) -> bool {
        self.prune();
        self.tokens.contains_key(id)
    }

    fn remove(&mut self, id: &str) {
        self.tokens.remove(id);
    }

    #[cfg(test)]
    pub(super) fn is_empty(&mut self) -> bool {
        self.prune();
        self.tokens.is_empty()
    }
}

pub(super) async fn validate_module_verdict(
    app: &Shared,
    reviewer: &str,
    verdict: review::Verdict,
    summary: &str,
) -> Result<()> {
    let target = app
        .task(reviewer)
        .map_err(|error| anyhow::anyhow!(error.1))?
        .review_of
        .ok_or_else(|| anyhow::anyhow!("not a reviewer"))?;
    let task = app
        .task(&target)
        .map_err(|error| anyhow::anyhow!(error.1))?;
    review::current_round(&task, reviewer)?;
    if verdict != review::Verdict::Pass {
        return Ok(());
    }
    let repo = app.repo.clone();
    let summary = summary.to_owned();
    let module_scope = review::module_scope::for_task(&repo, &task).await?;
    tokio::task::spawn_blocking(move || {
        review::module_scope::validate_findings(
            module_scope.as_ref(),
            &task,
            &review::module_scope::allowances(&repo, &task)?,
            verdict,
            &summary,
        )
    })
    .await?
}

#[cfg(test)]
mod reason_tests {
    use super::*;

    #[tokio::test]
    async fn module_scope_rejects_a_forged_pass_event_without_a_file_ruling() {
        let app = super::super::test_support::app();
        for (path, id, parent) in [
            ("src/SPEC.md", "core", "architecture"),
            ("src/review/SPEC.md", "review", "core"),
            ("src/board/SPEC.md", "board", "core"),
        ] {
            let path = app.repo.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(
                path,
                format!("---\nid: {id}\ntype: module-design\nparent: {parent}\n---\n"),
            )
            .unwrap();
        }
        let mut target = super::super::test_support::task();
        target.module = "review".into();
        target.worktree = Some(app.repo.join("removed"));
        target.base_sha = Some("base".into());
        target.report_git = Some(crate::model::ReportGit {
            files: vec![crate::model::DiffFile {
                path: "src/board/b.rs".into(),
                insertions: 1,
                deletions: 0,
                untracked: false,
                note: None,
            }],
            ..Default::default()
        });
        target.review = Some(review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t2".into(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps: 0,
            requested_at: 1,
            finished_at: None,
            pin: Default::default(),
        });
        let reviewer = TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            module: "review".into(),
            worktree: Some(app.repo.clone()),
            ..Default::default()
        };
        app.store.lock().unwrap().tasks = vec![target, reviewer];
        for (summary, expected) in [
            ("Passed.", review::ReviewState::Running),
            (
                "Passed.\n1. Non-blocking: src/board/b.rs (board), mechanical call-site update for a changed signature.",
                review::ReviewState::Passed,
            ),
        ] {
            crate::client::append_event(
                &app.dot,
                "events.jsonl",
                &crate::model::AgentEvent::Review {
                    verdict: review::Verdict::Pass,
                    summary: summary.into(),
                    criteria: Vec::new(),
                },
            )
            .unwrap();
            super::super::monitor::apply_events(&app).await.unwrap();
            assert_eq!(app.task("t1").unwrap().review.unwrap().state, expected);
        }
    }

    #[tokio::test]
    async fn missing_review_profile_explains_the_settings_action_without_placeholders() {
        let app = super::super::test_support::app();
        app.config.lock().unwrap().review.profile = None;
        app.store
            .lock()
            .unwrap()
            .tasks
            .push(super::super::test_support::task());
        let reason = start_review(&app, "t1", None, false).await.unwrap_err().1;
        assert_eq!(reason, REVIEW_PROFILE_REQUIRED);
        assert!(!reason.contains(['{', '}']));
        assert!(!include_str!("mod.rs").contains(concat!("provide ", "{", "profile", "}")));
    }
}

impl App {
    pub(super) fn worker_waiting_for_review(&self, task: &TaskRecord) -> bool {
        if task.starting_reason.is_some()
            || task.review.as_ref().is_some_and(|round| round.pin.landed)
            || task.setup.is_some()
            || task.settled
            || task.review_of.is_some()
            || task.merge_of.is_some()
            || task.dispatched_at.is_none()
            || task.work_steps() <= task.plan.planning_steps
            || task
                .steps
                .iter()
                .any(|step| step.status != StepStatus::Done)
            || !self.review_enabled(task)
            || self.human_review(task) == review::Human::InsteadOfAgent
            || super::plans::workspace_has_pending_plan(self, task)
            || self.compacting.lock().unwrap().contains(&task.id)
        {
            return false;
        }
        let pending = task.review.as_ref().is_none_or(|round| {
            !review::current(task, round)
                || round.state == review::ReviewState::Running
                || (round.state == review::ReviewState::Failed && !round.evidence_rejected())
                || review::evidence_retry_due(task)
        });
        let term = self.term(&task.id);
        pending && self.live_status(&task.id, task.agent, term.as_ref()) == TaskStatus::Idle
    }

    /// A reviewer is at work on the latest steps, or its pass waits for checks.
    pub(super) fn reviewer_running(&self, task: &TaskRecord) -> bool {
        task.review.as_ref().is_some_and(|round| {
            round.at_steps == task.work_steps()
                && round.state == review::ReviewState::Running
                && (round.held()
                    || self
                        .term(&round.reviewer)
                        .is_some_and(|term| term.exit_code().is_none() && !term.paused()))
        })
    }

    fn reviewer_starting(&self, id: &str) -> bool {
        self.starting.lock().unwrap().contains(id)
            || self.task(id).is_ok_and(|reviewer| {
                reviewer.run.hibernated && reviewer.run.resume_on_launch && !reviewer.run.stopped
            })
    }

    fn reviewer_active(&self, id: &str) -> bool {
        self.term(id).is_some_and(|term| term.exit_code().is_none()) || self.reviewer_starting(id)
    }

    fn review_in_progress(&self, task: &TaskRecord) -> bool {
        self.review_view(task).is_some_and(|round| {
            round.state == review::ReviewState::Running
                && self.reviewer_active(&round.reviewer)
                && self.term(&round.reviewer).is_none_or(|term| !term.paused())
        })
    }

    #[cfg(test)]
    pub(super) fn queued_reviews(&self) -> usize {
        self.queued_reviews_ahead(None)
    }

    #[cfg(test)]
    pub(super) fn queued_reviews_ahead(&self, workspace: Option<&str>) -> usize {
        let workspace = workspace.map(|id| {
            self.workspace_host(id, "")
                .map_or_else(|_| id.to_owned(), |host| host.id)
        });
        let tasks = self.store.lock().unwrap().tasks.clone();
        tasks
            .iter()
            .filter(|task| {
                workspace.as_deref() != Some(task.workspace.as_deref().unwrap_or(&task.id))
                    && self.review_queued(task)
            })
            .count()
    }

    pub(super) fn review_queued(&self, task: &TaskRecord) -> bool {
        let starting = self.review_starting.lock().unwrap().contains(&task.id);
        let term = self.term(&task.id);
        !task.settled
            && !task.review.as_ref().is_some_and(|round| round.pin.landed)
            && task.run.queued_dispatch.is_none()
            && task.review_of.is_none()
            && task.merge_of.is_none()
            && task.review_blocked.is_none()
            && task.work_steps() > task.plan.planning_steps
            && task
                .steps
                .iter()
                .all(|step| step.status == StepStatus::Done)
            && self.review_enabled(task)
            && self.human_review(task) != review::Human::InsteadOfAgent
            && !task
                .merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Merged)
            && !self.reviewer_running(task)
            && workspace_review_ready(self, task)
            && !matches!(
                self.live_status(&task.id, task.agent, term.as_ref()),
                TaskStatus::Waiting | TaskStatus::Stuck
            )
            && (starting || review_due(self, task) || self.phase(task) == "reviewing")
    }

    pub(super) fn review_queue_reason(&self, task: &TaskRecord) -> String {
        let used = self.active_task_agents().len();
        let max = self.config.lock().unwrap().max_workers;
        if used >= max {
            format!("Waiting for a worker slot ({used} of {max})")
        } else if self.has_git()
            && task.prepared_steps != task.steps.len()
            && early::checking_tree(self, task).is_none()
        {
            "Waiting for review preparation and checks.".into()
        } else {
            let term = self.term(&task.id);
            if matches!(
                self.live_status(&task.id, task.agent, term.as_ref()),
                TaskStatus::Working
                    | TaskStatus::Starting
                    | TaskStatus::Waiting
                    | TaskStatus::Stuck
            ) || self.compacting.lock().unwrap().contains(&task.id)
            {
                "Waiting for the worker to become idle.".into()
            } else {
                "Waiting for a reviewer to start.".into()
            }
        }
    }

    pub(super) fn human_review(&self, task: &TaskRecord) -> review::Human {
        if !self.has_git() {
            return review::Human::Off;
        }
        self.config
            .lock()
            .unwrap()
            .task_human_review(task, &self.native_profiles.lock().unwrap())
    }
    pub(super) fn review_enabled(&self, task: &TaskRecord) -> bool {
        if !self.has_git() {
            return false;
        }
        self.config
            .lock()
            .unwrap()
            .task_review_enabled(task, &self.native_profiles.lock().unwrap())
    }

    pub(super) fn review_view(&self, task: &TaskRecord) -> Option<review::Review> {
        task.review.as_ref().map(|review| {
            if review.state != review::ReviewState::Running {
                return review.clone();
            }
            let term = self.term(&review.reviewer);
            let starting = self.reviewer_starting(&review.reviewer);
            let stopped =
                if starting || term.as_ref().is_some_and(|term| term.exit_code().is_none()) {
                    None
                } else {
                    self.review_exits
                        .lock()
                        .unwrap()
                        .get(&review.reviewer)
                        .copied()
                        .or_else(|| {
                            term.filter(|term| term.exit_code().is_some())
                                .map(|_| now_ms())
                        })
                };
            review.view(stopped)
        })
    }
}

pub(super) fn reviewer_failed(app: &Shared, id: &str) {
    let mut store = app.store.lock().unwrap();
    let mut changed = false;
    for task in &mut store.tasks {
        if let Some(round) = task.review.as_mut()
            && round.reviewer == id
            && ((round.state == review::ReviewState::Running && !round.held())
                || (round.state == review::ReviewState::Failed
                    && round
                        .summary
                        .as_deref()
                        .is_some_and(|summary| summary.starts_with("Reviewer could not start:"))))
        {
            round.state = review::ReviewState::Failed;
            round.summary = Some("Reviewer stopped without a verdict".into());
            round.finished_at = Some(now_ms());
            changed = true;
        }
    }
    if changed {
        app.persist(&store);
    }
}

pub(super) fn archive_on_settle(task: &mut TaskRecord) {
    let Some(round) = task.review.as_mut() else {
        return;
    };
    if round.state == review::ReviewState::Running {
        round.state = review::ReviewState::Failed;
        round.summary = Some("Task settled before review finished".into());
        round.finished_at = Some(now_ms());
    }
    if let Some(saved) = task
        .review_history
        .iter_mut()
        .find(|saved| saved.reviewer == round.reviewer && saved.requested_at == round.requested_at)
    {
        *saved = round.clone();
    } else {
        task.review_history.push(round.clone());
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReviewRequest {
    profile: Option<String>,
    enabled: Option<bool>,
    verdict: Option<review::Verdict>,
    note: Option<String>,
    #[serde(default)]
    comments: Vec<HumanComment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HumanComment {
    step: Option<String>,
    evidence: Option<String>,
    note: String,
}

async fn human_verdict(
    app: &Shared,
    id: &str,
    verdict: review::Verdict,
    note: String,
    comments: Vec<HumanComment>,
) -> std::result::Result<(), ApiError> {
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = match &owner {
        Some(owner) => Some(owner.lock().await),
        None => None,
    };
    let _guard = app.lifecycle(id).lock_owned().await;
    super::machine::remote::actions::verify(app, id)?;
    let task = app.task(id)?;
    if let Some(error) = task.human_review_error() {
        return Err(conflict(error));
    }
    let mut captures = crate::evidence::list(&app.dot, id)?;
    for round in task.review_history.iter().chain(task.review.iter()) {
        if let Some(visual) = &round.visual {
            captures.extend(visual.captures.clone());
            captures.extend(visual.screenshots.iter().enumerate().map(|(index, path)| {
                crate::evidence::Evidence {
                    id: format!("review-image-{}-{index}", round.requested_at),
                    task: id.into(),
                    step: None,
                    label: path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned()),
                    at: round.requested_at,
                    content: crate::evidence::Content::Image { path: path.clone() },
                }
            }));
        }
    }
    let mut summary = note.trim().to_owned();
    for comment in comments {
        let step = comment
            .step
            .as_ref()
            .map(|id| {
                task.steps
                    .iter()
                    .find(|step| &step.id == id)
                    .ok_or_else(|| {
                        ApiError(
                            StatusCode::BAD_REQUEST,
                            "comment refers to an unknown step".into(),
                        )
                    })
            })
            .transpose()?;
        if comment.note.trim().is_empty() {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "comment must not be blank".into(),
            ));
        }
        let label = if let Some(evidence) = comment.evidence {
            let capture = captures
                .iter()
                .find(|capture| {
                    capture.id == evidence
                        && step.is_none_or(|step| capture.step.as_deref() == Some(&step.id))
                })
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::BAD_REQUEST,
                        "comment refers to unknown evidence for this step".into(),
                    )
                })?;
            capture.label.as_deref().unwrap_or(&capture.id)
        } else if let Some(step) = step {
            &step.title
        } else {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "a comment needs a step or evidence".into(),
            ));
        };
        if !summary.is_empty() {
            summary.push_str("\n\n");
        }
        let location = step
            .map(|step| format!(" (step {})", step.id))
            .unwrap_or_default();
        summary.push_str(&format!("On '{label}'{location}: {}", comment.note.trim()));
    }
    if verdict == review::Verdict::Changes && summary.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "request changes needs a note".into(),
        ));
    }
    if summary.is_empty() {
        summary = "Approved".into();
    }
    let at = now_ms().max(
        task.review
            .as_ref()
            .map_or(0, |round| round.requested_at.saturating_add(1)),
    );
    let pin = pin::capture_for(app, &task).await?;
    let round = review::Review {
        reviewer: "you".into(),
        state: match verdict {
            review::Verdict::Pass => review::ReviewState::Passed,
            review::Verdict::Changes => review::ReviewState::Changes,
        },
        summary: Some(summary.clone()),
        at_steps: task.work_steps(),
        requested_at: at,
        finished_at: Some(at),
        pin,
        criteria: Vec::new(),
        visual: None,
    };
    let relative = std::path::PathBuf::from("reviews")
        .join(id)
        .join(format!("round-{at}"))
        .join("REVIEW.md");
    let text = format!(
        "# Review by you\n\nVerdict: {:?}\nSteps: {}\n\n{summary}\n",
        verdict, round.at_steps
    );
    for dot in std::iter::once(app.dot.clone())
        .chain(task.worktree.as_ref().map(|path| path.join(".treadle")))
    {
        let path = dot.join(&relative);
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .map_err(anyhow::Error::from)?;
        tokio::fs::write(path, &text)
            .await
            .map_err(anyhow::Error::from)?;
    }
    if let Some(previous) = task
        .review
        .as_ref()
        .filter(|review| review.state == review::ReviewState::Running && review.reviewer != "you")
    {
        let _reviewer_guard = app.lifecycle(&previous.reviewer).lock_owned().await;
        close_reviewer(app, &previous.reviewer).await?;
    }
    app.with_task(id, |task| {
        if let Some(mut previous) = task.review.replace(round.clone()) {
            if previous.state == review::ReviewState::Running {
                previous.state = review::ReviewState::Failed;
                previous.summary = Some("Superseded by your review".into());
                previous.finished_at = Some(at);
            }
            task.review_history.push(previous);
        }
        task.review_blocked = None;
        task.review_fix.exhausted = false;
        Ok(())
    })?;
    app.flush_store().await?;
    fix::schedule(app);
    hibernate_passed_workers(app);
    Ok(())
}

pub(super) async fn request_review(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    body: Result<Option<Json<ReviewRequest>>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<TaskView> {
    app.require_git()?;
    let body = body.map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.body_text()))?;
    let body = body.map(|body| body.0).unwrap_or_default();
    if let Some(verdict) = body.verdict {
        if body.profile.is_some() || body.enabled.is_some() {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "a verdict cannot change review policy".into(),
            ));
        }
        human_verdict(
            &app,
            &id,
            verdict,
            body.note.unwrap_or_default(),
            body.comments,
        )
        .await?;
    } else if body.note.is_some() || !body.comments.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "a note needs a verdict".into(),
        ));
    } else if let Some(enabled) = body.enabled {
        if body.profile.is_some() {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "choose enabled or profile, not both".into(),
            ));
        }
        set_review_enabled(&app, &id, enabled).await?;
    } else {
        return queue_review(&app, &id, body.profile);
    }
    Ok(Json(app.view(&app.task(&id)?)))
}

async fn set_review_enabled(
    app: &Shared,
    id: &str,
    enabled: bool,
) -> std::result::Result<(), ApiError> {
    if id == ROOT {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the orchestrator is not a reviewable task".into(),
        ));
    }
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let _guard = app.lifecycle(id).lock_owned().await;
    let task = app.task(id)?;
    if task.review_of.is_some() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "reviewer tasks cannot be reviewed".into(),
        ));
    }
    if !enabled {
        let reviewers: Vec<_> = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .filter(|reviewer| reviewer.review_of.as_deref() == Some(id))
            .map(|reviewer| reviewer.id.clone())
            .collect();
        for reviewer in reviewers {
            let _guard = app.lifecycle(&reviewer).lock_owned().await;
            close_reviewer(app, &reviewer).await?;
        }
    }
    app.with_task(id, |task| {
        task.review_enabled = Some(enabled);
        if !enabled
            && task
                .review
                .as_ref()
                .is_some_and(|review| review.state == review::ReviewState::Running)
        {
            task.review = None;
        }
        if !enabled {
            task.review_blocked = None;
        }
        Ok(())
    })?;
    app.flush_store().await
}

fn validate_review_start(
    app: &Shared,
    id: &str,
    profile: Option<&str>,
    automatic: bool,
) -> std::result::Result<bool, ApiError> {
    if id == ROOT {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the orchestrator is not a reviewable task".into(),
        ));
    }
    let target = app.task(id)?;
    if super::plans::workspace_has_pending_plan(app, &target) {
        return Err(conflict(
            "approve or send back the pending plan before review",
        ));
    }
    if target.review_of.is_some() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "reviewer tasks cannot be reviewed".into(),
        ));
    }
    if target.settled {
        return Err(conflict("unsettle the task before requesting review"));
    }
    let config = app.reload_config();
    if app.human_review(&target) == review::Human::InsteadOfAgent {
        return Err(conflict(
            "this task requires your review instead of an agent review",
        ));
    }
    if target
        .review
        .as_ref()
        .is_some_and(|round| round.reviewer == "you" && review::current(&target, round))
    {
        return Err(conflict(
            "your verdict takes precedence for these steps; add a work step before another agent review",
        ));
    }
    if !automatic {
        if app.review_in_progress(&target) {
            return Err(conflict("a review is already running"));
        }
        let selected = profile
            .or(config.review.profile.as_deref())
            .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, REVIEW_PROFILE_REQUIRED.into()))?;
        config
            .resolve(
                &app.native_profiles.lock().unwrap(),
                None,
                Some(selected),
                None,
            )
            .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error.to_string()))?;
    }
    if automatic && !automatic_ready(app, &target) {
        return Ok(false);
    }
    Ok(true)
}

fn queue_review(app: &Shared, id: &str, profile: Option<String>) -> ApiResult<TaskView> {
    validate_review_start(app, id, profile.as_deref(), false)?;
    let target = app.task(id)?;
    if target.work_steps() == 0 || target.progress().done != target.progress().total {
        return Err(conflict("finish the task's steps before reviewing"));
    }
    app.workspace_host(id, "")?;
    let profile = profile.or_else(|| app.config.lock().unwrap().review.profile.clone());
    let start = app.review_starting.lock().unwrap().insert(id.into());
    let Some(start) = start else {
        return Ok(Json(app.view(&app.task(id)?)));
    };
    let previous = app
        .review_view(&target)
        .map(|round| round.view(Some(now_ms())));
    let task = app.with_task(id, |task| {
        task.review_enabled = Some(true);
        task.review_blocked = None;
        task.review = None;
        if let Some(previous) = previous {
            task.review_history.push(previous);
        }
        Ok(task.clone())
    })?;
    let view = app.view(&task);
    let app = app.clone();
    let id = id.to_owned();
    tokio::spawn(async move {
        let _start = start;
        loop {
            let Ok(task) = app.task(&id) else { break };
            if task.settled
                || !app.review_enabled(&task)
                || app.shutting_down.load(std::sync::atomic::Ordering::Relaxed)
            {
                break;
            }
            let max = app.reload_config().max_workers;
            let occupied = app
                .active_task_agents()
                .iter()
                .filter(|worker| {
                    app.task(worker)
                        .is_ok_and(|worker| worker.review_of.as_deref() != Some(&id))
                })
                .count();
            if occupied >= max {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                continue;
            }
            let result = start_review(&app, &id, profile.clone(), false).await;
            if result
                .as_ref()
                .is_err_and(|error| error.1.starts_with("worker limit reached"))
            {
                continue;
            }
            set_review_blocked(&app, &id, result.err().map(|error| error.1));
            break;
        }
        app.review_starting.lock().unwrap().remove(&id);
    });
    Ok(Json(view))
}

async fn start_review(
    app: &Shared,
    id: &str,
    profile: Option<String>,
    automatic: bool,
) -> std::result::Result<(), ApiError> {
    if !validate_review_start(app, id, profile.as_deref(), automatic)? {
        return Ok(());
    }
    // Prep merges the base first; the reviewer may start while its check runs.
    let reason = if early::prepared(app, &app.task(id)?) {
        super::merges::prepare::prepare(app, id).await?
    } else {
        early::prepare(app, id).await?
    };
    if let Some(reason) = reason {
        return Err(conflict(reason));
    }
    // Serialize review launches so a lost capacity race cannot consume a round.
    let _launch_guard = app.lifecycle("review-launch").lock_owned().await;
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let lifecycle = app.lifecycle(id);
    let _guard = lifecycle.lock().await;
    let task = app.task(id)?;
    if app.review_starting.lock().unwrap().contains(id) && !app.review_enabled(&task) {
        return Ok(());
    }
    if task.review_of.is_some() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "reviewer tasks cannot be reviewed".into(),
        ));
    }
    if task.settled {
        return Err(conflict("unsettle the task before requesting review"));
    }
    let current = app.review_view(&task).map(|round| {
        if !app.reviewer_active(&round.reviewer) || (!automatic && !app.review_in_progress(&task)) {
            round.view(Some(now_ms()))
        } else {
            round
        }
    });
    if app.human_review(&task) == review::Human::InsteadOfAgent
        || task
            .review
            .as_ref()
            .is_some_and(|round| round.reviewer == "you" && review::current(&task, round))
    {
        return Err(conflict("your review takes precedence for these steps"));
    }
    let running = current
        .as_ref()
        .is_some_and(|r| r.state == review::ReviewState::Running);
    let config = app.reload_config();
    if automatic {
        if !automatic_ready(app, &task) || !review_eligible(app, &task) {
            return Ok(());
        }
    } else if running {
        return Err(conflict("a review is already running"));
    }
    // Read under the task lock: a check that ends meanwhile settles this
    // round only after it is recorded.
    let checking = if early::prepared(app, &task) {
        None
    } else {
        let host = app.workspace_host(id, "")?;
        let tree = match (early::checking_tree(app, &task), host.worktree.as_deref()) {
            (Some(tree), Some(worktree)) => crate::merge::tree(worktree)
                .await
                .is_ok_and(|current| current == tree)
                .then_some(tree),
            _ => None,
        };
        if tree.is_none() {
            return if automatic {
                Ok(())
            } else {
                Err(conflict(
                    "review preparation ended before its checks passed; see the task's open steps",
                ))
            };
        }
        tree
    };
    if let Some(current) = current
        && current.state == review::ReviewState::Failed
    {
        app.with_task(id, |task| {
            task.review = Some(current);
            Ok(())
        })?;
    }
    let profile = profile
        .or(config.review.profile.clone())
        .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, REVIEW_PROFILE_REQUIRED.into()))?;
    config
        .resolve(
            &app.native_profiles.lock().unwrap(),
            None,
            Some(&profile),
            None,
        )
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let previous: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|reviewer| reviewer.review_of.as_deref() == Some(id))
        .map(|reviewer| reviewer.id.clone())
        .collect();
    let other_workers = app
        .active_task_agents()
        .iter()
        .filter(|id| !previous.contains(id))
        .count();
    if other_workers >= config.max_workers
        && let Err(error) = app.check_worker_capacity(config.max_workers)
    {
        return if automatic { Ok(()) } else { Err(error) };
    }
    // A fresh id isolates each round's file-channel verdicts.
    for id in previous {
        let _guard = app.lifecycle(&id).lock_owned().await;
        if config.review.previous_reviewers == crate::config::PreviousReviewers::Close {
            close_reviewer(app, &id).await?;
        } else {
            hibernate_previous_reviewer(app, &id, config.hibernate).await?;
        }
    }
    let host = app.workspace_host(id, "")?;
    let pin = pin::capture_for(app, &task).await?;
    let recorded = task.base_sha.clone().or(host.base_sha.clone());
    let base = if let Some(range) = &pin.range {
        review::module_scope::Base::Commits(range.clone())
    } else {
        match host.worktree.clone() {
            Some(worktree) if app.git.load(std::sync::atomic::Ordering::Relaxed) => {
                review::module_scope::review_base(&app.repo, &worktree, &task, recorded.as_deref())
                    .await
            }
            _ => review::module_scope::Base::Recorded(recorded),
        }
    };
    let mut terminal_allowed = false;
    let visual_directory = if !app.git.load(std::sync::atomic::Ordering::Relaxed) {
        None
    } else if let (Some(worktree), Some(base)) = (host.worktree.as_deref(), base.sha()) {
        let app_changed = if let Some(range) = &pin.range {
            range
                .files
                .iter()
                .any(|path| path.starts_with("app/") && !test_path(path))
        } else {
            touches_app_for(worktree, base, &task).await?
        };
        terminal_allowed = !app_changed
            && if let Some(range) = &pin.range {
                range
                    .files
                    .iter()
                    .any(|path| path.starts_with("src/") && !test_path(path))
            } else {
                touches_code_for(worktree, base, &task, "src/").await?
            };
        if app_changed || terminal_allowed {
            let directory = worktree
                .join(".treadle")
                .join("reviews")
                .join(id)
                .join(format!("round-{}", now_ms()));
            std::fs::create_dir_all(&directory).map_err(anyhow::Error::from)?;
            review::EvidenceSource {
                head: if changed_paths(worktree, "HEAD", &task).await?.is_empty() {
                    Some(crate::git::head_sha(worktree).await?)
                } else {
                    None
                },
                reused: if pin.range.is_some() {
                    None
                } else {
                    reusable_visual(worktree, &task).await?
                },
            }
            .write(&directory)?;
            Some(directory)
        } else {
            None
        }
    } else {
        None
    };
    let scope_repo = app.repo.clone();
    let scope_task = task.clone();
    let scope_base = base.sha().map(str::to_owned);
    let scope_range = pin.range.clone();
    let fallback_scope = if scope_range.is_none() {
        review::module_scope::for_base(&scope_repo, &scope_task, scope_base.as_deref()).await?
    } else {
        None
    };
    let (module_scope, allowances) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        Ok((
            if let Some(range) = &scope_range {
                review::module_scope::for_range(&scope_repo, &scope_task, range)
            } else {
                fallback_scope
            },
            review::module_scope::allowances(&scope_repo, &scope_task)?,
        ))
    })
    .await
    .map_err(|error| anyhow::anyhow!("module scope failed: {error}"))??;
    let mut prompt = review::prompt_with_module_scope(
        &task,
        &app.exe,
        visual_directory.as_deref().filter(|_| !terminal_allowed),
        &app.store.lock().unwrap().tasks,
        module_scope.as_ref(),
        &allowances,
        &base,
        checking.as_deref(),
    );
    if let Some(previous) = task
        .review
        .as_ref()
        .filter(|review| review.evidence_rejected())
    {
        prompt.push_str(&format!(
            "\nReview evidence retry (one automatic retry only): the previous pass was overturned. No findings were sent to the worker and no fix round was used. Supply the missing evidence and submit a new verdict. Previous review:\n{}\n",
            previous.summary.as_deref().unwrap_or_default()
        ));
    }
    if terminal_allowed {
        prompt.push_str(&format!("\nTerminal evidence required for this scoped CLI/daemon diff. {}Exercise the changed behaviour in your terminal and attach it using your reviewer task id and the exact capture command in this brief. No Screen Recording permission is needed.\n", if checking.is_some() { "Wait for Treadle's check result first; it builds what you run. " } else { "" }));
    }
    review::append_instructions(&mut prompt, &config);
    let result = add_agent_task(
        app,
        id,
        AddAgent {
            force: false,
            owns: Vec::new(),
            shares: Vec::new(),
            merge_of: None,
            cols: None,
            rows: None,
            title: Some(format!("Review: {}", task.title)),
            agent: None,
            profile: Some(profile),

            prompt,
        },
        Some((&task, visual_directory.as_deref(), terminal_allowed)),
    )
    .await;
    if result.is_err()
        && let Some(round) = app.task(id)?.review
        && task
            .review
            .as_ref()
            .is_none_or(|previous| previous.reviewer != round.reviewer)
    {
        reviewer_failed(app, &round.reviewer);
    }
    let reviewer = result?.0.id;
    app.with_task(id, |task| {
        if let Some(round) = task.review.as_mut().filter(|round| {
            round.reviewer == reviewer && round.state == review::ReviewState::Running
        }) {
            round.pin = pin;
            round.pin.checks = checking.is_some().then_some(review::PrepChecks::Running);
        }
        Ok(())
    })?;
    set_review_blocked(app, id, None);
    if !automatic {
        app.with_task(id, |task| {
            task.review_enabled = Some(true);
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
async fn touches_app(worktree: &std::path::Path, base: &str) -> Result<bool> {
    touches_app_for(worktree, base, &TaskRecord::default()).await
}

/// Whether the diff from `base` changes `app/` code other than tests, which
/// requires a fixture launch and screenshot.
async fn touches_app_for(
    worktree: &std::path::Path,
    base: &str,
    task: &TaskRecord,
) -> Result<bool> {
    for path in code_paths(worktree, base, task, "app/").await? {
        if !(test_path(&path)
            || path.ends_with(".rs") && test_module_only(worktree, base, &path).await?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn touches_code_for(
    worktree: &std::path::Path,
    base: &str,
    task: &TaskRecord,
    directory: &str,
) -> Result<bool> {
    Ok(!code_paths(worktree, base, task, directory)
        .await?
        .is_empty())
}

/// The task's changed and untracked paths under `directory` since `base`.
async fn code_paths(
    worktree: &std::path::Path,
    base: &str,
    task: &TaskRecord,
    directory: &str,
) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for args in [
        vec![
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            base,
            "--",
            directory,
        ],
        vec![
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            directory,
        ],
    ] {
        let output = crate::git::git_output(worktree, &args).await?;
        anyhow::ensure!(
            output.status.success(),
            "cannot inspect visual review paths"
        );
        paths.extend(
            output
                .stdout
                .split(|b| *b == 0)
                .filter(|p| !p.is_empty())
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .filter(|path| crate::path_ownership::allowed(task, path)),
        );
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Test code by path: under a `tests/` directory, or `tests.rs` / `*_tests.rs`.
fn test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.starts_with("tests/")
        || path.contains("/tests/")
        || name == "tests.rs"
        || name.ends_with("_tests.rs")
}

async fn changed_paths(
    worktree: &std::path::Path,
    head: &str,
    task: &TaskRecord,
) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for args in [
        vec!["diff", "--name-only", "--no-renames", "-z", head, "--"],
        vec!["ls-files", "--others", "--exclude-standard", "-z"],
    ] {
        let output = crate::git::git_output(worktree, &args).await?;
        anyhow::ensure!(
            output.status.success(),
            "cannot inspect review evidence changes"
        );
        for path in output.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            let path = std::str::from_utf8(path)?;
            if !path.starts_with(".treadle/") && crate::path_ownership::allowed(task, path) {
                paths.push(path.to_owned());
            }
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

async fn reusable_visual(
    worktree: &std::path::Path,
    task: &TaskRecord,
) -> Result<Option<review::VisualCheck>> {
    for round in task.review.iter().chain(task.review_history.iter().rev()) {
        let Some(visual) = &round.visual else {
            continue;
        };
        if visual.screenshots.is_empty() && visual.captures.is_empty() {
            continue;
        }
        let Some(head) = review::EvidenceSource::read(&visual.directory)
            .ok()
            .and_then(|source| source.head)
        else {
            continue;
        };
        if only_tests_changed(worktree, &head, task).await? {
            return Ok(Some(visual.clone()));
        }
    }
    Ok(None)
}

async fn only_tests_changed(
    worktree: &std::path::Path,
    head: &str,
    task: &TaskRecord,
) -> Result<bool> {
    for path in changed_paths(worktree, head, task).await? {
        if path.starts_with("app/") {
            return Ok(false);
        }
        if path.starts_with("tests/") || path.contains("/tests/") {
            continue;
        }
        if !path.ends_with(".rs") || !test_module_only(worktree, head, &path).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether the Rust file at `path` changed since `base` only inside a trailing
/// `#[cfg(test)]` module.
async fn test_module_only(worktree: &std::path::Path, base: &str, path: &str) -> Result<bool> {
    let old = crate::git::git_output(worktree, &["show", &format!("{base}:{path}")]).await?;
    let Ok(old) = std::str::from_utf8(&old.stdout) else {
        return Ok(false);
    };
    let new = match std::fs::read_to_string(worktree.join(path)) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Ok(false),
    };
    let old_production = production_source(old);
    let new_production = production_source(&new);
    Ok(old != new
        && !(old_production == old.trim_end() && new_production == new.trim_end())
        && old_production == new_production)
}

fn production_source(source: &str) -> &str {
    static TEST_MODULE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?m)^#\[cfg\((?:test|all\(test, unix\))\)\]\nmod [a-zA-Z_][a-zA-Z_0-9]* \{",
        )
        .unwrap()
    });
    let end = TEST_MODULE
        .find_iter(source)
        .filter(|found| {
            test_module_end(&source[found.end()..])
                .is_some_and(|end| source[found.end() + end..].trim().is_empty())
        })
        .last()
        .map_or(source.len(), |found| found.start());
    source[..end].trim_end()
}

fn test_module_end(body: &str) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut depth = 1usize;
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            b'"' => {
                index += 1;
                loop {
                    match bytes.get(index)? {
                        b'\\' => index += 2,
                        b'"' => break,
                        _ => index += 1,
                    }
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while bytes.get(index).is_some_and(|&byte| byte != b'\n') {
                    index += 1;
                }
                continue;
            }
            // Decline reuse for Rust literals or comments this scanner cannot
            // delimit, rather than mistake their braces for module boundaries.
            b'\'' => return None,
            b'/' if bytes.get(index + 1) == Some(&b'*') => return None,
            b'r' if matches!(bytes.get(index + 1), Some(b'#' | b'"')) => return None,
            _ => {}
        }
        index += 1;
    }
    None
}

/// Due, with review prep finished or past its base merge.
fn review_eligible(app: &App, task: &TaskRecord) -> bool {
    review_due(app, task)
        && (early::prepared(app, task) || early::checking_tree(app, task).is_some())
        && app.workspace_host(&task.id, "").is_ok()
}

pub(super) fn schedule_reviews(app: &Shared) {
    early::schedule(app);
    // The ticker refreshes both scopes before scheduling; start_review checks
    // again before each launch.
    let tasks = app.store.lock().unwrap().tasks.clone();
    for task in tasks {
        if !automatic_ready(app, &task) {
            if task.review_blocked.is_some() {
                set_review_blocked(app, &task.id, None);
            }
        } else if let Some(start) = app.review_starting.lock().unwrap().insert(task.id.clone()) {
            let app = app.clone();
            tokio::spawn(async move {
                let _start = start;
                let reason = start_review(&app, &task.id, None, true)
                    .await
                    .err()
                    .map(|error| error.1);
                set_review_blocked(&app, &task.id, reason);
                app.review_starting.lock().unwrap().remove(&task.id);
            });
        }
    }
}

fn review_due(app: &App, task: &TaskRecord) -> bool {
    if task.review.as_ref().is_some_and(|round| round.pin.landed) {
        return false;
    }
    if task.run.queued_dispatch.is_some() {
        return false;
    }
    if super::plans::workspace_has_pending_plan(app, task) {
        return false;
    }
    if !app.review_enabled(task) || app.human_review(task) == review::Human::InsteadOfAgent {
        return false;
    }
    let term = app.term(&task.id);
    let activity = app.live_status(&task.id, task.agent, term.as_ref());
    let compacting = app.compacting.lock().unwrap().contains(&task.id);
    let current = app.review_view(task);
    // A held pass waits for its checks, not for a reviewer.
    let running = current.as_ref().is_some_and(|round| {
        round.state == review::ReviewState::Running
            && (round.held() || app.reviewer_active(&round.reviewer))
    });
    let mut retry;
    let task = if current.as_ref().is_some_and(|round| {
        (round.state == review::ReviewState::Failed && !round.evidence_rejected())
            || (round.state == review::ReviewState::Running && !running)
    }) {
        retry = task.clone();
        retry.review = None;
        &retry
    } else {
        task
    };
    review::eligible(task, activity, compacting, running)
}

pub(in crate::daemon) fn automatic_ready(app: &App, task: &TaskRecord) -> bool {
    if !review_due(app, task) || !workspace_review_ready(app, task) {
        return false;
    }
    let previous: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|reviewer| reviewer.review_of.as_deref() == Some(&task.id))
        .map(|reviewer| reviewer.id.clone())
        .collect();
    let max_workers = app.config.lock().unwrap().max_workers;
    if app
        .active_task_agents()
        .iter()
        .filter(|id| !previous.contains(id))
        .count()
        >= max_workers
    {
        return false;
    }
    true
}

fn workspace_review_ready(app: &App, task: &TaskRecord) -> bool {
    let Ok(host) = app.workspace_host(&task.id, "") else {
        return false;
    };
    !app.has_git() || host.id == ROOT || super::merges::readiness(app, &host, false).is_empty()
}

fn set_review_blocked(app: &Shared, id: &str, reason: Option<String>) {
    let Ok(task) = app.task(id) else { return };
    let reason = reason.filter(|_| automatic_ready(app, &task));
    if task.review_blocked == reason {
        return;
    }
    let mut changed = false;
    let _ = app.with_task(id, |task| {
        changed = task.review_blocked != reason;
        if changed {
            task.review_blocked = reason.clone();
        }
        Ok(())
    });
    if changed && let Some(reason) = reason {
        super::merges::queue::notify(app, format!("{id}: review blocked; {reason}"));
    }
}

pub(super) fn release_reviewer(app: Shared, verdict: review::Review, immediate: bool) {
    tokio::spawn(release(app, verdict, immediate));
}

pub(super) fn hibernate_passed_workers(app: &Shared) {
    let tasks = app.store.lock().unwrap().tasks.clone();
    let ids: Vec<_> = tasks
        .iter()
        .filter(|task| passed_worker(task) && app.phase(task) == "done")
        .map(|task| task.id.clone())
        .collect();
    for id in ids {
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(error) = hibernate_passed_worker(&app, &id).await {
                eprintln!("treadle: hibernate passed worker {id}: {}", error.1);
            }
        });
    }
}

fn passed_worker(task: &TaskRecord) -> bool {
    task.id != ROOT
        && !task.manual
        && task.review_of.is_none()
        && task.agent.is_some_and(|agent| agent != Agent::Shell)
        && !task.settled
        && task.run.running
        && !task.run.hibernated
        && task.run.session.is_some()
        && !task.steps.is_empty()
        && task
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Done)
        && task.review.as_ref().is_some_and(|review| {
            review::pass_current(task, review)
                && task.run.hibernated_review.as_ref() != Some(&review.delivery_id())
        })
}

async fn hibernate_passed_worker(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let _guard = app.lifecycle(id).lock_owned().await;
    let task = app.task(id)?;
    let mode = {
        let config = app.config.lock().unwrap();
        if !config.review.hibernate_on_pass || config.hibernate == Hibernate::Off {
            return Ok(());
        }
        config.hibernate
    };
    if !passed_worker(&task)
        || app.phase(&task) != "done"
        || app.compacting.lock().unwrap().contains(id)
    {
        return Ok(());
    }
    let Some(term) = app.term(id).filter(|term| term.exit_code().is_none()) else {
        return Ok(());
    };
    if app.live_status(id, task.agent, Some(&term)) != TaskStatus::Idle
        || !term.quiet_for(now_ms(), 1500)
        || app.blocking_prompt(id, &term).is_some()
        || app.busy_indicator(task.agent, &term.tail(16))
    {
        return Ok(());
    }
    hibernate_as_locked(app, id, false, mode).await?;
    app.with_run(id, |run| {
        run.hibernated_review = task.review.map(|review| review.delivery_id());
    })?;
    eprintln!("treadle: {id} hibernated after review passed");
    Ok(())
}

async fn release(app: Shared, verdict: review::Review, immediate: bool) {
    if crate::pty::Host::in_blocking_pool() {
        return release_blocking(app, verdict, immediate).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(release_blocking(app, verdict, immediate)))
        .await
}

async fn release_blocking(app: Shared, verdict: review::Review, immediate: bool) {
    let id = &verdict.reviewer;
    let Ok(owner) = owner_lifecycle(&app, id) else {
        return;
    };
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let lifecycle = app.lifecycle(id);
    let _guard = lifecycle.lock().await;
    let Ok(task) = app.task(id) else { return };
    let term = app.term(id);
    let activity = app.live_status(id, task.agent, term.as_ref());
    let quiet_since = term.as_ref().and_then(|t| t.last_output_at());
    let compacting = app.compacting.lock().unwrap().contains(id);
    let (close, mode) = {
        let config = app.config.lock().unwrap();
        (config.review.close_after_verdict, config.hibernate)
    };
    if !close && mode == Hibernate::Off {
        return;
    }
    if !review::release_ready(
        &task,
        &verdict,
        activity,
        compacting,
        quiet_since,
        now_ms(),
        immediate && close,
    ) {
        return;
    }
    // Pause only after the final response has finished painting. Manual
    // hibernation would otherwise fall back to closing a busy terminal.
    if !close
        && mode == Hibernate::Pause
        && term.as_ref().is_none_or(|term| {
            app.blocking_prompt(id, term).is_some()
                || app.busy_indicator(task.agent, &term.tail(16))
        })
    {
        return;
    }
    if close {
        if let Err(error) = close_reviewer(&app, id).await {
            eprintln!("treadle: close reviewer {id}: {}", error.1);
        }
        return;
    }
    if let Err(error) = hibernate_as_locked(&app, id, false, mode).await {
        eprintln!("treadle: release reviewer {id}: {}", error.1);
        return;
    }
}

/// Caller holds the workspace and reviewer lifecycle locks.
async fn hibernate_previous_reviewer(
    app: &Shared,
    id: &str,
    mode: Hibernate,
) -> std::result::Result<(), ApiError> {
    let task = app.task(id)?;
    // An explicit close (including close_after_verdict) stays closed.
    if task.run.stopped || task.settled {
        return Ok(());
    }
    if task.run.session.is_none() {
        return close_reviewer(app, id).await;
    }
    if app.term(id).is_none_or(|term| term.exit_code().is_some()) {
        app.with_run(id, |run| {
            run.hibernated = true;
            run.paused = false;
            run.running = false;
            run.resume_on_launch = false;
        })?;
        return Ok(());
    }
    // Off disables automatic idle hibernation, not retirement of an ended round.
    let mode = if mode == Hibernate::Off {
        Hibernate::Close
    } else {
        mode
    };
    hibernate_as_locked(app, id, false, mode).await
}

/// Caller holds the workspace and reviewer lifecycle locks.
async fn close_reviewer(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return close_reviewer_blocking(&app, &id).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(close_reviewer_blocking(&app, &id))).await
}

async fn close_reviewer_blocking(app: &Shared, id: &str) -> std::result::Result<(), ApiError> {
    let term = app.term(id);
    if let Some(term) = &term {
        save_snapshot(app, id, &term.snapshot()).await?;
    }
    stop_task_processes(app, id).await?;
    app.terms.lock().unwrap().remove(id);
    app.snapshots.lock().unwrap().remove(id);
    app.agent_states.lock().unwrap().remove(id);
    app.compacting.lock().unwrap().remove(id);
    app.wake_inputs.lock().unwrap().remove(id);
    app.review_exits.lock().unwrap().insert(id.into(), now_ms());
    app.with_task(id, |task| {
        task.exit_code = term
            .and_then(|term| term.exit_code())
            .or(task.exit_code)
            .or(Some(0));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn module_scope_created_spec_and_internal_steps_record_origins() {
        use crate::daemon::{tasks, test_support};
        use crate::model::StepOrigin;
        use crate::review::module_scope::permission;

        let app = test_support::app();
        let created = tasks::create_task_record(
            &app,
            tasks::CreateTask {
                title: "Spec steps".into(),
                module: "review".into(),
                steps: vec!["Update src/board/c.rs".into()],
                ..Default::default()
            },
            false,
        )
        .unwrap()
        .0;
        let mut task = app.task(&created.id).unwrap();
        assert!(matches!(task.steps[0].origin, Some(StepOrigin::Spec)));
        assert!(permission(&task, "src/board/c.rs", &[]).is_some());
        task.steps.clear();
        let internal = task.add_step("Fix checks for src/board/c.rs".into(), None);
        assert!(matches!(internal.origin, Some(StepOrigin::Treadle)));
        assert!(permission(&task, "src/board/c.rs", &[]).is_none());
    }

    #[tokio::test]
    async fn module_scope_http_steps_record_the_sender_instead_of_a_claimed_origin() {
        use crate::daemon::{tasks, test_support};
        use crate::review::module_scope::permission;
        use axum::{
            Json,
            extract::{Path as UrlPath, State},
        };

        let app = test_support::app();
        let mut task = test_support::task();
        task.workspace = Some("lead".into());
        app.store.lock().unwrap().tasks.push(task);
        for (sender, origin, allowed) in [
            (None, serde_json::json!("root"), true),
            (Some("root"), serde_json::json!("root"), true),
            (
                Some("lead"),
                serde_json::json!({"workspace_owner": "lead"}),
                true,
            ),
            (Some("t1"), serde_json::json!({"worker": "t1"}), false),
            (Some("peer"), serde_json::json!({"worker": "peer"}), false),
        ] {
            let added = tasks::add_step(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(
                    serde_json::from_value(serde_json::json!({
                        "title": "Scope allowance: src/board/c.rs",
                        "sender": sender,
                        "origin": "spec"
                    }))
                    .unwrap(),
                ),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(serde_json::to_value(&added).unwrap()["origin"], origin);
            let mut task = app.task("t1").unwrap();
            task.steps = vec![added];
            assert_eq!(permission(&task, "src/board/c.rs", &[]).is_some(), allowed);
        }
    }

    #[tokio::test]
    async fn module_scope_events_file_steps_never_grant_permission_even_in_approved_plans() {
        use crate::daemon::{monitor, test_support};
        use crate::model::{AgentEvent, PlanState, StepKind};
        use crate::review::module_scope::permission;

        let app = test_support::app();
        let mut task = test_support::task();
        task.worktree = Some(app.repo.clone());
        task.plan.required = true;
        task.plan.state = PlanState::Approved;
        let path = task.events_file().unwrap();
        crate::client::append_event(
            path.parent().unwrap(),
            path.file_name().unwrap().to_str().unwrap(),
            &AgentEvent::StepAdd {
                kind: StepKind::Work,
                title: "Scope allowance: src/board/c.rs".into(),
                after: None,
            },
        )
        .unwrap();
        app.store.lock().unwrap().tasks.push(task);
        monitor::apply_events(&app).await.unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.steps.len(), 1);
        assert_eq!(
            serde_json::to_value(&task.steps[0]).unwrap()["origin"],
            serde_json::json!({"worker": "t1"})
        );
        assert!(permission(&task, "src/board/c.rs", &[]).is_none());
    }

    #[tokio::test]
    async fn human_round_quotes_steps_persists_history_and_defeats_late_agent_verdicts() {
        let dir = TestDir::new();
        let mut app = app();
        {
            let inner = std::sync::Arc::get_mut(&mut app).unwrap();
            inner.dot = dir.0.join(".treadle");
            inner.state_file = inner.dot.join("state.json");
        }
        let mut target = task();
        target.worktree = Some(dir.0.clone());
        target.add_step("Build report".into(), None);
        target.steps[0].status = StepStatus::Done;
        target.review = Some(review::Review {
            reviewer: "r1".into(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps: 1,
            requested_at: 1,
            finished_at: None,
            pin: Default::default(),
            criteria: Vec::new(),
            visual: None,
        });
        let mut reviewer = task();
        reviewer.id = "r1".into();
        reviewer.review_of = Some(target.id.clone());
        app.store.lock().unwrap().tasks = vec![target, reviewer];
        let capture = crate::evidence::store(
            &app.dot,
            crate::evidence::Evidence {
                id: "capture-1".into(),
                task: "t1".into(),
                step: Some("1".into()),
                label: Some("pi idle".into()),
                at: 1,
                content: crate::evidence::Content::Terminal {
                    terminal: "t1".into(),
                    rows: 1,
                    cols: 10,
                    vt: "ready".into(),
                    plain: "ready".into(),
                },
            },
            None,
        )
        .unwrap();
        super::human_verdict(
            &app,
            "t1",
            review::Verdict::Changes,
            "Please adjust".into(),
            vec![
                super::HumanComment {
                    step: Some("1".into()),
                    evidence: None,
                    note: "Make the note readable".into(),
                },
                super::HumanComment {
                    step: Some("1".into()),
                    evidence: Some(capture.id),
                    note: "Keep the prompt".into(),
                },
            ],
        )
        .await
        .unwrap();
        let target = app.task("t1").unwrap();
        let round = target.review.as_ref().unwrap();
        assert_eq!(round.reviewer, "you");
        assert!(
            round
                .summary
                .as_ref()
                .unwrap()
                .contains("On 'Build report' (step 1): Make the note readable")
        );
        assert_eq!(target.review_history.len(), 1);
        assert!(
            round
                .summary
                .as_ref()
                .unwrap()
                .contains("On 'pi idle' (step 1): Keep the prompt")
        );
        assert_eq!(app.view(&target).phase, "changes");
        let saved = dir.0.join(format!(
            ".treadle/reviews/t1/round-{}/REVIEW.md",
            round.requested_at
        ));
        assert!(
            std::fs::read_to_string(saved)
                .unwrap()
                .contains("Make the note readable")
        );
        assert!(!review::apply_verdict(
            &mut app.store.lock().unwrap().tasks,
            "r1",
            review::Verdict::Pass,
            "Late pass",
            &[],
            99
        ));
        super::human_verdict(
            &app,
            "t1",
            review::Verdict::Pass,
            "Approved after inspection".into(),
            Vec::new(),
        )
        .await
        .unwrap();
        let target = app.task("t1").unwrap();
        assert_eq!(app.view(&target).phase, "done");
        assert_eq!(target.review_history.len(), 2);
        assert_ne!(
            round.delivery_id(),
            target.review.as_ref().unwrap().delivery_id()
        );
    }

    #[tokio::test]
    async fn app_diff_detection_includes_untracked_committed_and_renamed_files() {
        let dir = TestDir::new();
        crate::git::run_git(&dir.0, &["init", "-b", "main"])
            .await
            .unwrap();
        crate::git::run_git(
            &dir.0,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-m",
                "Base",
            ],
        )
        .await
        .unwrap();
        let base = crate::git::run_git(&dir.0, &["rev-parse", "HEAD"])
            .await
            .unwrap();
        std::fs::write(dir.0.join("README.md"), "backend only").unwrap();
        assert!(!super::touches_app(&dir.0, &base).await.unwrap());
        std::fs::create_dir(dir.0.join("app")).unwrap();
        std::fs::write(dir.0.join("app/view.rs"), "app source").unwrap();
        assert!(super::touches_app(&dir.0, &base).await.unwrap());
        crate::git::run_git(&dir.0, &["add", "app"]).await.unwrap();
        crate::git::run_git(
            &dir.0,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "App",
            ],
        )
        .await
        .unwrap();
        assert!(super::touches_app(&dir.0, &base).await.unwrap());
        let current = crate::git::run_git(&dir.0, &["rev-parse", "HEAD"])
            .await
            .unwrap();
        assert!(!super::touches_app(&dir.0, &current).await.unwrap());
        std::fs::rename(dir.0.join("app/view.rs"), dir.0.join("view.rs")).unwrap();
        assert!(super::touches_app(&dir.0, &current).await.unwrap());
        crate::git::run_git(&dir.0, &["add", "app/view.rs", "view.rs"])
            .await
            .unwrap();
        assert!(super::touches_app(&dir.0, &current).await.unwrap());
    }

    #[tokio::test]
    async fn base_app_changes_do_not_trigger_the_review_visual_gate() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            task.steps[0].status = crate::model::StepStatus::Done;
            Ok(())
        })
        .unwrap();
        std::fs::create_dir_all(dir.0.join("app")).unwrap();
        std::fs::write(dir.0.join("app/main.rs"), "Main's app change\n").unwrap();
        crate::git::run_git(&dir.0, &["add", "app/main.rs"])
            .await
            .unwrap();
        crate::git::run_git(&dir.0, &["commit", "--quiet", "-m", "Main app change"])
            .await
            .unwrap();
        let base = crate::git::head_sha(&dir.0).await.unwrap();
        assert!(
            super::super::merges::prepare::before_review(&app, "t1")
                .await
                .unwrap()
        );
        let task = app.task("t1").unwrap();
        let wt = task.worktree.as_deref().unwrap();
        let visual = super::touches_app_for(wt, task.base_sha.as_deref().unwrap(), &task)
            .await
            .unwrap();
        let prompt = crate::review::prompt(&task, &app.exe, visual.then_some(wt));
        assert!(!prompt.contains("Visual check required"));
        assert!(prompt.contains(&format!("Inspect the diff vs base {base}")));
        std::fs::write(wt.join("app/main.rs"), "Task's app change\n").unwrap();
        assert!(
            super::touches_app_for(wt, task.base_sha.as_deref().unwrap(), &task)
                .await
                .unwrap()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn review_range_starts_at_the_merge_base_when_base_sha_lags_a_conflicted_main_merge() {
        use crate::git::run_git;
        let dir = TestDir::new();
        let mut app = super::super::test_support::git_workspace(&dir).await;
        super::super::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        // Main lands other work, including app/ and src/ files, and edits the
        // task's file so merging it into the task branch conflicts.
        for (path, text) in [
            ("app/main.rs", "Main's app change\n"),
            ("src/landed.rs", "fn landed() {}\n"),
            ("file.txt", "main\n"),
        ] {
            std::fs::create_dir_all(dir.0.join(path).parent().unwrap()).unwrap();
            std::fs::write(dir.0.join(path), text).unwrap();
        }
        run_git(&dir.0, &["add", "app", "src", "file.txt"])
            .await
            .unwrap();
        run_git(&dir.0, &["commit", "--quiet", "-m", "Landed work"])
            .await
            .unwrap();
        let main = crate::git::head_sha(&dir.0).await.unwrap();
        // Module specs are read from the main checkout; keep them out of main's diff.
        std::fs::write(
            dir.0.join("src/SPEC.md"),
            "---\nid: core\ntype: module-design\nparent: architecture\n---\n",
        )
        .unwrap();
        let task = app.task("t1").unwrap();
        let original = task.base_sha.clone().unwrap();
        let wt = task.worktree.clone().unwrap();
        assert!(
            run_git(&wt, &["merge", "--quiet", "--no-edit", "main"])
                .await
                .is_err()
        );
        std::fs::write(wt.join("file.txt"), "after\nsecond\nmain\n").unwrap();
        run_git(&wt, &["add", "file.txt"]).await.unwrap();
        run_git(&wt, &["commit", "--quiet", "--no-edit"])
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.module = "core".into();
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(crate::model::StepKind::Work);
            // The conflict resolution was prepared without advancing base_sha.
            task.prepared_steps = 1;
            Ok(())
        })
        .unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(task.base_sha.as_deref(), Some(original.as_str()));
        // The recorded base would pull main's work into every part of the review.
        assert!(super::touches_app_for(&wt, &original, &task).await.unwrap());

        let base = review::module_scope::review_base(&app.repo, &wt, &task, Some(&original)).await;
        assert_eq!(
            base,
            review::module_scope::Base::MergeBase {
                sha: main.clone(),
                branch: "main".into()
            }
        );
        assert!(!super::touches_app_for(&wt, &main, &task).await.unwrap());
        assert!(
            !super::touches_code_for(&wt, &main, &task, "src/")
                .await
                .unwrap()
        );
        let scope = review::module_scope::for_task(&app.repo, &task)
            .await
            .unwrap()
            .unwrap();
        let files: Vec<_> = scope
            .modules
            .iter()
            .flat_map(|group| group.files.iter().map(String::as_str))
            .collect();
        assert_eq!(files, ["file.txt", "new.txt"]);

        start_review(&app, "t1", None, false).await.unwrap();
        let reviewer = app.task("t1").unwrap().review.unwrap().reviewer;
        let prompt = app.task(&reviewer).unwrap().prompt;
        assert!(prompt.contains(&format!(
            "Inspect the diff vs base {main} (the merge-base of main and HEAD), plus untracked files"
        )));
        assert!(!prompt.contains(&original));
        assert!(!prompt.contains("Visual check required"));
        assert!(!prompt.contains("Terminal evidence required"));
        assert!(prompt.contains("`new.txt`") && prompt.contains("`file.txt`"));
        assert!(!prompt.contains("app/main.rs") && !prompt.contains("src/landed.rs"));
        {
            let _owner = app.lifecycle("t1").lock_owned().await;
            let _guard = app.lifecycle(&reviewer).lock_owned().await;
            super::close_reviewer(&app, &reviewer).await.unwrap();
        }
        app.flush_store().await.unwrap();
    }

    #[tokio::test]
    async fn review_base_falls_back_to_the_recorded_base_and_says_so() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut task = app.task("t1").unwrap();
        let wt = task.worktree.clone().unwrap();
        let recorded = task.base_sha.clone().unwrap();
        task.base_branch = Some("missing".into());
        let base = review::module_scope::review_base(&app.repo, &wt, &task, Some(&recorded)).await;
        assert_eq!(
            base,
            review::module_scope::Base::Fallback {
                sha: Some(recorded.clone()),
                branch: "missing".into()
            }
        );
        let prompt =
            review::prompt_with_module_scope(&task, &app.exe, None, &[], None, &[], &base, None);
        assert!(prompt.contains(&format!(
            "Inspect the diff vs base {recorded} and the commits on this branch. The merge-base of missing and HEAD could not be computed, so this is the task's recorded base"
        )));
        // The default checkout is the base branch itself; its merge-base is HEAD.
        assert_eq!(
            review::module_scope::review_base(&app.repo, &app.repo, &task, Some(&recorded)).await,
            review::module_scope::Base::Recorded(Some(recorded.clone()))
        );
    }

    #[tokio::test]
    async fn a_landed_task_keeps_its_module_scope_from_the_recorded_base() {
        use crate::git::run_git;
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        std::fs::create_dir_all(dir.0.join("src")).unwrap();
        std::fs::write(
            dir.0.join("src/SPEC.md"),
            "---\nid: core\ntype: module-design\nparent: architecture\n---\n",
        )
        .unwrap();
        run_git(&dir.0, &["merge", "--quiet", "--ff-only", "treadle/t1"])
            .await
            .unwrap();
        let mut task = app.task("t1").unwrap();
        task.module = "core".into();
        task.settled = true;
        let wt = task.worktree.clone().unwrap();
        // After landing, the merge-base with main is the task's own tip.
        assert_eq!(
            run_git(&wt, &["merge-base", "main", "HEAD"]).await.unwrap(),
            crate::git::head_sha(&wt).await.unwrap()
        );
        let scope = review::module_scope::for_task(&app.repo, &task)
            .await
            .unwrap()
            .unwrap();
        let files: Vec<_> = scope
            .modules
            .iter()
            .flat_map(|group| group.files.iter().map(String::as_str))
            .collect();
        assert_eq!(files, ["file.txt", "new.txt"]);
    }

    #[tokio::test]
    async fn test_only_app_changes_do_not_trigger_the_visual_gate() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.clone().unwrap();
        let source = "fn value() -> u8 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() { assert_eq!(super::value(), 1); }\n}\n";
        for (path, text) in [
            ("app/src/lib.rs", source),
            ("app/src/x/tests.rs", "fn check() {}\n"),
        ] {
            std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
            std::fs::write(wt.join(path), text).unwrap();
        }
        crate::git::run_git(&wt, &["add", "app"]).await.unwrap();
        crate::git::run_git(&wt, &["commit", "--quiet", "-m", "App"])
            .await
            .unwrap();
        let base = crate::git::head_sha(&wt).await.unwrap();
        let write = |path: &str, text: &str| {
            std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
            std::fs::write(wt.join(path), text).unwrap();
        };
        write("app/src/x/tests.rs", "fn check() { assert!(true); }\n");
        write("app/tests/foo.rs", "#[test]\nfn foo() {}\n");
        write("app/src/view_tests.rs", "fn view() {}\n");
        write("app/tests/fixtures/state.json", "{}\n");
        write(
            "app/src/lib.rs",
            &source.replace("fn one() {", "fn one() {\n        let _ = 2;"),
        );
        assert!(!super::touches_app_for(&wt, &base, &task).await.unwrap());
        for (path, text) in [
            ("app/src/lib.rs", format!("{source}fn production() {{}}\n")),
            ("app/src/x.rs", "fn x() {}\n".into()),
            ("app/fixtures/state.json", "{}\n".into()),
            ("app/assets/icon.svg", "<svg/>\n".into()),
        ] {
            let before = std::fs::read_to_string(wt.join(path)).ok();
            write(path, &text);
            assert!(
                super::touches_app_for(&wt, &base, &task).await.unwrap(),
                "{path} is not test code"
            );
            match before {
                Some(before) => write(path, &before),
                None => std::fs::remove_file(wt.join(path)).unwrap(),
            }
        }
        // A deleted production file is a production change.
        std::fs::remove_file(wt.join("app/src/lib.rs")).unwrap();
        assert!(super::touches_app_for(&wt, &base, &task).await.unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_test_only_app_pass_without_a_screenshot_stays_a_pass() {
        for (paths, gated) in [
            (&["app/src/x/tests.rs", "app/tests/foo.rs"][..], false),
            (&["app/src/x.rs"][..], true),
        ] {
            let dir = TestDir::new();
            let mut app = super::super::test_support::git_workspace(&dir).await;
            super::super::test_support::review_fixture(&mut app);
            let mut config = app.reload_config();
            config.review.profile = Some("codex".into());
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            let wt = app.task("t1").unwrap().worktree.unwrap();
            for path in paths {
                std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
                std::fs::write(wt.join(path), "fn value() {}\n").unwrap();
                crate::git::run_git(&wt, &["add", path]).await.unwrap();
            }
            crate::git::run_git(&wt, &["commit", "--quiet", "-m", "Work"])
                .await
                .unwrap();
            app.with_task("t1", |task| {
                task.dispatched_at = Some(1);
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.last_step_kind = Some(crate::model::StepKind::Work);
                Ok(())
            })
            .unwrap();
            start_review(&app, "t1", None, false).await.unwrap();
            let round = app.task("t1").unwrap().review.unwrap();
            assert_eq!(round.visual.is_some(), gated, "{paths:?}");
            let prompt = app.task(&round.reviewer).unwrap().prompt;
            assert_eq!(prompt.contains("Visual check required"), gated);
            assert!(!prompt.contains("Terminal evidence required"));
            let events = app.task(&round.reviewer).unwrap().events_file().unwrap();
            crate::client::append_event(
                events.parent().unwrap(),
                events.file_name().unwrap().to_str().unwrap(),
                &AgentEvent::Review {
                    criteria: vec![],
                    verdict: review::Verdict::Pass,
                    summary: "Tests cover the change.".into(),
                },
            )
            .unwrap();
            apply_events(&app).await.unwrap();
            let review = app.task("t1").unwrap().review.unwrap();
            // An app diff other than tests overturns a pass without a screenshot.
            assert_eq!(review.evidence_rejected(), gated, "{paths:?}");
            assert_eq!(review.state == review::ReviewState::Passed, !gated);
            {
                let _owner = app.lifecycle("t1").lock_owned().await;
                let _guard = app.lifecycle(&round.reviewer).lock_owned().await;
                super::close_reviewer(&app, &round.reviewer).await.unwrap();
            }
            app.flush_store().await.unwrap();
        }
    }

    #[tokio::test]
    async fn scoped_review_visual_gate_and_prompt_follow_owns_and_shares() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut target = app.task("t1").unwrap();
        let wt = target.worktree.clone().unwrap();
        for directory in ["src", "app"] {
            std::fs::create_dir_all(wt.join(directory)).unwrap();
        }
        std::fs::write(wt.join("src/own.rs"), "owned\n").unwrap();
        std::fs::write(wt.join("app/view.rs"), "peer\n").unwrap();
        target.owns = vec!["src/**".into()];
        let mut peer = target.clone();
        peer.id = "t83".into();
        peer.owns = vec!["app/**".into()];
        let base = target.base_sha.as_deref().unwrap();
        let visual = super::touches_app_for(&wt, base, &target).await.unwrap();
        assert!(!visual);
        let prompt = crate::review::prompt_with_peers(
            &target,
            &app.exe,
            visual.then_some(wt.as_path()),
            &[peer.clone()],
        );
        assert!(!prompt.contains("Visual check required"));
        assert!(
            prompt.contains("diff t1")
                && prompt.contains("Workspace peer t83")
                && prompt.contains("src/**")
        );
        target.shares = vec!["app/view.rs".into()];
        let visual = super::touches_app_for(&wt, base, &target).await.unwrap();
        assert!(visual);
        let prompt = crate::review::prompt_with_peers(
            &target,
            &app.exe,
            visual.then_some(wt.as_path()),
            &[peer],
        );
        assert!(
            prompt.contains("Visual check required") && prompt.contains("shares (app/view.rs)")
        );
        target.owns.clear();
        assert!(super::touches_app_for(&wt, base, &target).await.unwrap());
    }

    #[tokio::test]
    async fn capture_reuse_requires_only_tests_outside_app_to_have_changed() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let wt = task.worktree.as_deref().unwrap();
        let original = "fn value() -> u8 { 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn value_is_one() { assert_eq!(super::value(), 1); }\n}\n";
        for path in ["src/value.rs", "tests/value.rs", "app/tests/value.rs"] {
            std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
            std::fs::write(wt.join(path), original).unwrap();
        }
        std::fs::write(wt.join("src/plain.rs"), "fn plain() {}\n").unwrap();
        crate::git::run_git(wt, &["add", "src", "tests", "app"])
            .await
            .unwrap();
        crate::git::run_git(wt, &["commit", "--quiet", "-m", "Captured source"])
            .await
            .unwrap();
        let head = crate::git::head_sha(wt).await.unwrap();
        assert!(super::only_tests_changed(wt, &head, &task).await.unwrap());
        for (path, changed, expected) in [
            (
                "src/value.rs",
                original.replace("assert_eq!", "assert_ne!"),
                true,
            ),
            ("src/value.rs", original.replace("{ 1 }", "{ 2 }"), false),
            (
                "src/value.rs",
                format!("{original}fn production() {{}}\n"),
                false,
            ),
            ("tests/value.rs", "new test\n".into(), true),
            ("app/tests/value.rs", "new test\n".into(), false),
        ] {
            std::fs::write(wt.join(path), changed).unwrap();
            assert_eq!(
                super::only_tests_changed(wt, &head, &task).await.unwrap(),
                expected,
                "{path}"
            );
            std::fs::write(wt.join(path), original).unwrap();
        }
        std::fs::write(wt.join("src/plain.rs"), "fn plain() {}\n\n").unwrap();
        assert!(!super::only_tests_changed(wt, &head, &task).await.unwrap());
        std::fs::write(wt.join("src/plain.rs"), "fn plain() {}\n").unwrap();
        std::fs::write(wt.join("tests/new.rs"), "new test\n").unwrap();
        assert!(super::only_tests_changed(wt, &head, &task).await.unwrap());
        crate::git::run_git(wt, &["add", "tests/new.rs"])
            .await
            .unwrap();
        assert!(super::only_tests_changed(wt, &head, &task).await.unwrap());
        std::fs::write(wt.join("src/new.rs"), "fn production() {}\n").unwrap();
        assert!(!super::only_tests_changed(wt, &head, &task).await.unwrap());
    }

    #[test]
    fn test_module_detection_does_not_hide_production_after_an_indented_brace() {
        let source = "fn value() {}\n#[cfg(test)]\nmod tests {\n    fn check() {}\n    }\n    fn production() {\n}\n";
        assert_eq!(super::production_source(source), source.trim_end());
        let source = "fn value() {}\n#[cfg(test)]\nmod tests {\n    fn check() { assert_eq!(\"}\", \"}\"); } // }\n}\n";
        assert_eq!(super::production_source(source), "fn value() {}");
        let source =
            "fn value() {}\n#[cfg(test)]\nmod tests {\n    fn check() { let _ = r#\"}\"#; }\n}\n";
        assert_eq!(super::production_source(source), source.trim_end());
    }

    #[tokio::test]
    async fn later_test_only_rounds_retain_captures_from_the_captured_round() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut task = app.task("t1").unwrap();
        let wt = task.worktree.as_deref().unwrap();
        let head = crate::git::head_sha(wt).await.unwrap();
        let original_file = std::fs::read(wt.join("file.txt")).unwrap();
        for terminal_allowed in [true, false] {
            let captured = dir.0.join(format!("captured-{terminal_allowed}"));
            std::fs::create_dir_all(&captured).unwrap();
            let content = if terminal_allowed {
                crate::evidence::Content::Terminal {
                    terminal: "t2".into(),
                    rows: 1,
                    cols: 10,
                    vt: "verified".into(),
                    plain: "verified".into(),
                }
            } else {
                let path = captured.join("workspace.png");
                std::fs::write(
                    &path,
                    include_bytes!("../../../app/assets/icon/treadle-256.png"),
                )
                .unwrap();
                crate::evidence::Content::Image { path }
            };
            let mut round = review::Review {
                reviewer: "t2".into(),
                state: review::ReviewState::Passed,
                summary: Some("Verified".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: Default::default(),
                criteria: vec![],
                visual: Some(review::VisualCheck {
                    terminal_allowed,
                    directory: captured.clone(),
                    screenshots: vec![],
                    skipped: false,
                    captures: vec![crate::evidence::Evidence {
                        id: "original".into(),
                        task: "t2".into(),
                        step: None,
                        label: Some("Original behaviour".into()),
                        at: 1,
                        content,
                    }],
                }),
            };
            review::EvidenceSource {
                head: Some(head.clone()),
                reused: None,
            }
            .write(&captured)
            .unwrap();
            review::finish_visual(&mut round, &captured);
            task.review = Some(round.clone());
            std::fs::create_dir_all(wt.join("tests")).unwrap();
            std::fs::write(wt.join("tests/new.rs"), "new test\n").unwrap();
            let next = dir.0.join(format!("next-{terminal_allowed}"));
            std::fs::create_dir_all(&next).unwrap();
            review::EvidenceSource {
                head: None,
                reused: super::reusable_visual(wt, &task).await.unwrap(),
            }
            .write(&next)
            .unwrap();
            round.visual = Some(review::VisualCheck {
                terminal_allowed,
                directory: next.clone(),
                screenshots: vec![],
                skipped: false,
                captures: vec![],
            });
            round.summary = Some("Tests pass".into());
            review::finish_visual(&mut round, &next);
            assert_eq!(round.state, review::ReviewState::Passed);
            let visual = round.visual.unwrap();
            assert_eq!(visual.captures[0].id, "original");
            assert_eq!(
                visual.captures[0].label.as_deref(),
                Some("Original behaviour")
            );
            if !terminal_allowed {
                assert_eq!(visual.screenshots, vec![next.join("workspace.png")]);
                assert!(visual.screenshots[0].exists());
            }
            std::fs::write(wt.join("file.txt"), "production changed\n").unwrap();
            assert!(super::reusable_visual(wt, &task).await.unwrap().is_none());
            std::fs::write(wt.join("file.txt"), &original_file).unwrap();
            // Old rounds without a recorded source cannot prove safe reuse.
            std::fs::remove_file(captured.join("evidence-source.json")).unwrap();
            assert!(super::reusable_visual(wt, &task).await.unwrap().is_none());
        }
    }

    use super::super::ApiError;
    use super::super::config_routes::{get_models, get_profiles};
    use super::super::monitor::apply_events;
    use super::{hibernate_passed_worker, release, start_review};
    use crate::config::{Config, Hibernate};
    use crate::model::{
        Agent, AgentEvent, AgentState, Session, StepStatus, TaskRecord, TaskStatus, events_name,
        now_ms,
    };
    use crate::review;
    use axum::extract::State;
    use axum::http::StatusCode;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::test_support::{TestDir, app, task, test_terminal};

    async fn scheduled(app: &super::Shared) {
        super::schedule_reviews(app);
        crate::test_wait::timeout(async {
            while !app.review_starting.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn overturned_pass_retries_once_with_evidence_instructions_and_no_worker_round() {
        for app_diff in [false, true] {
            let dir = TestDir::new();
            let mut app = super::super::test_support::git_workspace(&dir).await;
            super::super::test_support::review_fixture(&mut app);
            let mut config = app.reload_config();
            config.max_workers = 1;
            config.review.enabled = true;
            config.review.profile = Some("codex".into());
            config.review.instructions = Some("Keep the review rules on every retry.".into());
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            let wt = app.task("t1").unwrap().worktree.unwrap();
            let path = if app_diff {
                "app/value.rs"
            } else {
                "src/value.rs"
            };
            std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
            std::fs::write(wt.join(path), "fn value() {}\n").unwrap();
            crate::git::run_git(&wt, &["add", path]).await.unwrap();
            crate::git::run_git(&wt, &["commit", "--quiet", "-m", "Work"])
                .await
                .unwrap();
            app.with_task("t1", |task| {
                task.dispatched_at = Some(1);
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.last_step_kind = Some(crate::model::StepKind::Work);
                task.review_fix.rounds = 1;
                Ok(())
            })
            .unwrap();
            start_review(&app, "t1", None, false).await.unwrap();
            let mut reviewers = Vec::new();
            for attempt in 0..2 {
                let round = app.task("t1").unwrap().review.unwrap();
                reviewers.push(round.reviewer.clone());
                let events = app.task(&round.reviewer).unwrap().events_file().unwrap();
                crate::client::append_event(
                    events.parent().unwrap(),
                    events.file_name().unwrap().to_str().unwrap(),
                    &AgentEvent::Review {
                        criteria: vec![],
                        verdict: review::Verdict::Pass,
                        summary: "All code passes; visual check skipped: no app screens changed"
                            .into(),
                    },
                )
                .unwrap();
                apply_events(&app).await.unwrap();
                let task = app.task("t1").unwrap();
                assert!(task.review.as_ref().unwrap().evidence_rejected());
                assert_eq!(task.review_fix.rounds, 1);
                assert_eq!(task.steps.len(), 1);
                assert_eq!(review::evidence_retry_due(&task), attempt == 0);
                // Retry eligibility survives a daemon restart through persisted history.
                app.flush_store().await.unwrap();
                let restored: crate::model::Store =
                    serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
                *app.store.lock().unwrap() = restored;
                if attempt == 0 {
                    crate::test_wait::timeout(async {
                        loop {
                            scheduled(&app).await;
                            if app.task("t1").unwrap().review.unwrap().reviewer != round.reviewer {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    })
                    .await
                    .expect("evidence retry starts after the previous reviewer becomes idle");
                } else {
                    scheduled(&app).await;
                }
                let next = app.task("t1").unwrap();
                let next = next.review.as_ref().unwrap();
                if attempt == 0 {
                    assert_ne!(next.reviewer, round.reviewer);
                    assert_eq!(next.state, review::ReviewState::Running);
                    let prompt = app.task(&next.reviewer).unwrap().prompt;
                    assert!(prompt.contains("Review evidence retry (one automatic retry only)"));
                    assert!(prompt.ends_with("Keep the review rules on every retry.\n"));
                    if app_diff {
                        assert!(prompt.contains("attach and inspect a fixture screenshot"));
                        assert!(
                            prompt.contains(
                                "\"visual check skipped: no Screen Recording permission\""
                            )
                        );
                    } else {
                        assert!(prompt.contains(&format!(
                            "attach a terminal capture with `{} review pass --capture <your id>=<label>`",
                            crate::guide::command(&app.exe)
                        )));
                    }
                } else {
                    assert_eq!(next.reviewer, round.reviewer);
                    assert!(next.evidence_rejected());
                    assert_eq!(app.task("t1").unwrap().review_history.len(), 1);
                }
            }
            assert_ne!(reviewers[0], reviewers[1]);
            assert_eq!(app.task("t1").unwrap().review_fix.rounds, 1);
            {
                let _owner = app.lifecycle("t1").lock_owned().await;
                for reviewer in reviewers {
                    let _guard = app.lifecycle(&reviewer).lock_owned().await;
                    super::close_reviewer(&app, &reviewer).await.unwrap();
                }
            }
            app.flush_store().await.unwrap();
        }
    }

    #[tokio::test]
    async fn manual_and_automatic_reviews_start_despite_merge_holds() {
        for automatic in [false, true] {
            let dir = TestDir::new();
            let mut app = super::super::test_support::git_workspace(&dir).await;
            super::super::test_support::review_fixture(&mut app);
            let mut config = app.reload_config();
            config.review.enabled = true;
            config.review.profile = Some("codex".into());
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            app.with_task("t1", |task| {
                task.dispatched_at = Some(1);
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.last_step_kind = Some(crate::model::StepKind::Work);
                task.merge = Some(crate::merge::Record {
                    held: true,
                    error: Some("overlap hold".into()),
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
            let mut guard = app.task("t1").unwrap();
            guard.id = "t2".into();
            guard.steps.clear();
            guard.review_enabled = Some(false);
            guard.merge = Some(crate::merge::Record {
                queued: true,
                ready_at: Some(1),
                resolve_step: Some("repair".into()),
                changed_files: vec!["file.txt".into()],
                ..Default::default()
            });
            {
                let mut store = app.store.lock().unwrap();
                store.tasks.push(guard);
                store.merge_queue = ["t2", "t1"]
                    .map(|task| crate::merge::QueueItem {
                        task: task.into(),
                        when_ready: true,
                        settle: false,
                        waiting_resolution: false,
                    })
                    .into();
            }
            start_review(&app, "t1", None, automatic).await.unwrap();
            let round = app.task("t1").unwrap().review.unwrap();
            assert_eq!(round.state, crate::review::ReviewState::Running);
            if let Some(term) = app.term(&round.reviewer) {
                term.kill_and_wait().await;
            }
        }
    }

    async fn manager_terminal(app: &super::Shared, dir: &TestDir) -> Arc<crate::pty::Terminal> {
        use crate::pty::{Spawn, Terminal};
        app.root.lock().unwrap().agent = Some(Agent::Codex);
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/usr/bin/python3",
                args: &[
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data/message_agent.py")
                        .to_string_lossy()
                        .into_owned(),
                    "codex".into(),
                    "idle".into(),
                    dir.0.join("messages").to_string_lossy().into_owned(),
                ],
                cwd: &dir.0,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 160,
                rows: 40,
            },
            |_| {},
        )
        .unwrap();
        app.terms
            .lock()
            .unwrap()
            .insert(super::super::ROOT.into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.read_screen(0, 0).bracketed_paste {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term
    }

    #[tokio::test]
    async fn busy_compacting_and_capacity_waits_skip_preparation_and_notifications_then_review_when_quiet()
     {
        use crate::model::AgentState;
        let dir = TestDir::new();
        let mut app = super::super::test_support::git_workspace(&dir).await;
        super::super::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.merge.check = Some(crate::merge::Checks::Command(
            "echo checked >> .treadle/prepare-runs".into(),
        ));
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Codex);
            task.dispatched_at = Some(1);
            task.run.running = true;
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(crate::model::StepKind::Work);
            Ok(())
        })
        .unwrap();
        let manager = manager_terminal(&app, &dir).await;
        let worker = test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert("t1".into(), worker.clone());
        let path = app.task("t1").unwrap().worktree.unwrap();
        let original = crate::git::head_sha(&path).await.unwrap();
        std::fs::write(app.repo.join("base-moved.txt"), "new base\n").unwrap();
        crate::git::run_git(&app.repo, &["add", "base-moved.txt"])
            .await
            .unwrap();
        crate::git::run_git(&app.repo, &["commit", "--quiet", "-m", "Move base"])
            .await
            .unwrap();
        let gate = app.merge_gate.lock().await;
        let mut holder = task();
        holder.id = "capacity-holder".into();
        holder.agent = Some(Agent::Codex);
        app.store.lock().unwrap().tasks.push(holder);
        for (state, compacting, capacity) in [
            (AgentState::Working, false, 2),
            (AgentState::Idle, true, 2),
            (AgentState::Idle, false, 1),
        ] {
            if capacity == 1 {
                app.terms
                    .lock()
                    .unwrap()
                    .insert("capacity-holder".into(), worker.clone());
            }
            app.agent_states
                .lock()
                .unwrap()
                .insert("t1".into(), crate::monitor::HookState::new(state, u64::MAX));
            if compacting {
                app.compacting.lock().unwrap().insert("t1".into());
            } else {
                app.compacting.lock().unwrap().remove("t1");
            }
            config.max_workers = capacity;
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            for _ in 0..2 {
                app.agent_states
                    .lock()
                    .unwrap()
                    .insert("t1".into(), crate::monitor::HookState::new(state, now_ms()));
                super::super::merges::prepare::schedule(&app);
                scheduled(&app).await;
                assert!(app.merge_preparing.lock().unwrap().is_empty());
                app.agent_states
                    .lock()
                    .unwrap()
                    .insert("t1".into(), crate::monitor::HookState::new(state, now_ms()));
                crate::test_wait::timeout(start_review(&app, "t1", None, true))
                    .await
                    .expect("normal waits never enter preparation or wait for its gate")
                    .unwrap();
                let task = app.task("t1").unwrap();
                assert!(task.review_blocked.is_none());
                assert!(task.review.is_none());
                assert_eq!(task.prepared_steps, 0);
                assert!(app.store.lock().unwrap().checks.is_empty());
            }
        }
        assert_eq!(crate::git::head_sha(&path).await.unwrap(), original);
        assert!(!path.join(".treadle/prepare-runs").exists());
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(
            std::fs::read_to_string(dir.0.join("messages"))
                .unwrap_or_default()
                .is_empty(),
            "normal waits never notify the manager"
        );
        drop(gate);
        app.terms.lock().unwrap().remove("capacity-holder");
        config.max_workers = 2;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        super::super::merges::prepare::schedule(&app);
        super::super::test_support::await_review(&app, "t1").await;
        let task = app.task("t1").unwrap();
        assert_eq!(task.prepared_steps, 1);
        assert!(task.review_blocked.is_none());
        assert!(path.join("base-moved.txt").exists());
        assert_eq!(
            std::fs::read_to_string(path.join(".treadle/prepare-runs")).unwrap(),
            "checked\n"
        );
        worker.kill_and_wait().await;
        manager.kill_and_wait().await;
    }

    #[tokio::test]
    async fn manager_closing_the_last_work_step_starts_an_automatic_review() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::git_workspace(&dir).await;
        super::super::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        let step = app
            .with_task("t1", |task| {
                task.dispatched_at = Some(1);
                Ok(task.add_step("Work".into(), None).id)
            })
            .unwrap();
        let body = serde_json::from_value(serde_json::json!({"status": "done"})).unwrap();
        let _ = super::super::tasks::update_step(
            State(app.clone()),
            axum::extract::Path(("t1".into(), step)),
            axum::Json(body),
        )
        .await
        .unwrap();
        super::super::test_support::await_review(&app, "t1").await;
        assert!(app.task("t1").unwrap().review_blocked.is_none());
    }

    #[tokio::test]
    async fn blocked_review_notifies_once_then_starts_after_the_worktree_is_committed() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::git_workspace(&dir).await;
        super::super::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(crate::model::StepKind::Work);
            Ok(())
        })
        .unwrap();
        let term = manager_terminal(&app, &dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        std::fs::write(path.join("unfinished.txt"), "unfinished").unwrap();
        scheduled(&app).await;
        let task = app.task("t1").unwrap();
        assert!(
            task.review_blocked
                .as_deref()
                .unwrap()
                .contains("unfinished.txt")
        );
        assert_eq!(app.view(&task).phase, "review_blocked");
        crate::test_wait::timeout(async {
            loop {
                let messages = std::fs::read_to_string(dir.0.join("messages")).unwrap_or_default();
                if messages.lines().any(|line| line.contains("key")) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        scheduled(&app).await;
        // A repeat note from that pass would already be spawned. On this
        // current-thread runtime it reaches the manager's lock before a
        // marker sent now, so once the marker arrives any repeat has too.
        super::super::merges::queue::notify(&app, "marker after the second pass".into());
        let messages = crate::test_wait::timeout(async {
            loop {
                let messages = std::fs::read_to_string(dir.0.join("messages")).unwrap_or_default();
                if messages.contains("marker after the second pass") {
                    break messages;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            messages
                .lines()
                .filter(
                    |line| line.contains("\"event\": \"text\"") && line.contains("review blocked")
                )
                .count(),
            1,
            "{messages}"
        );
        crate::git::run_git(&path, &["add", "unfinished.txt"])
            .await
            .unwrap();
        crate::git::run_git(&path, &["commit", "--quiet", "-m", "Finish"])
            .await
            .unwrap();
        super::super::test_support::await_review(&app, "t1").await;
        assert!(app.task("t1").unwrap().review_blocked.is_none());
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn manual_review_conflict_returns_queued_then_opens_a_resolve_step() {
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.merge_resolving.lock().unwrap().insert("t1".into());
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(crate::model::StepKind::Work);
            Ok(())
        })
        .unwrap();
        std::fs::write(app.repo.join("file.txt"), "base conflict").unwrap();
        crate::git::run_git(&app.repo, &["commit", "--quiet", "-am", "Base moved"])
            .await
            .unwrap();
        let axum::Json(view) = super::request_review(
            State(app.clone()),
            axum::extract::Path("t1".into()),
            Ok(None),
        )
        .await
        .unwrap();
        assert_eq!(view.workspace_status.key, "review_queued");
        crate::test_wait::timeout(async {
            while app.review_starting.lock().unwrap().contains("t1") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let task = app.task("t1").unwrap();
        assert!(task.review.is_none());
        assert!(
            task.steps
                .iter()
                .any(|step| step.kind == crate::model::StepKind::Merge
                    && step.status != StepStatus::Done)
        );
        scheduled(&app).await;
        assert!(
            app.task("t1").unwrap().review_blocked.is_none(),
            "an open resolve step is ongoing work"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn review_off_cancels_queued_and_running_rounds_and_ignores_late_verdicts() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::restore_fixture(
            &dir,
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\n",
        );
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        super::fixtures::git_project(&mut app).await;
        let mut config = Config::default();
        config.review.enabled = true;
        config.review.profile = Some("claude".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.add_step("Build".into(), None);
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        assert_eq!(app.view(&app.task("t1").unwrap()).phase, "reviewing");
        config.profiles.get_mut("claude").unwrap().review =
            Some(review::ProfileReview::Enabled(false));
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.profile = Some("claude".into());
            Ok(())
        })
        .unwrap();
        start_review(&app, "t1", None, true).await.unwrap();
        assert!(app.task("t1").unwrap().review.is_none());
        assert_eq!(app.view(&app.task("t1").unwrap()).phase, "done");
        for running in [false, true] {
            config.review.enabled = false;
            config.write_atomic(&app.config_file).unwrap();
            super::set_review_enabled(&app, "t1", true).await.unwrap();
            let reviewer = if running {
                start_review(&app, "t1", None, true).await.unwrap();
                let id = app.task("t1").unwrap().review.unwrap().reviewer;
                Some((id.clone(), app.term(&id).unwrap()))
            } else {
                None
            };
            super::set_review_enabled(&app, "t1", false).await.unwrap();
            let target = app.task("t1").unwrap();
            assert_eq!(target.review_enabled, Some(false));
            assert!(!app.view(&target).review_enabled);
            assert_eq!(app.view(&target).phase, "done");
            assert!(target.review.is_none());
            if let Some((id, term)) = reviewer {
                assert!(app.term(&id).is_none());
                assert!(term.exit_code().is_some());
                assert!(!review::apply_verdict(
                    &mut app.store.lock().unwrap().tasks,
                    &id,
                    review::Verdict::Pass,
                    "Late",
                    &[],
                    now_ms()
                ));
            }
            let count = app.store.lock().unwrap().tasks.len();
            start_review(&app, "t1", None, true).await.unwrap();
            assert_eq!(app.store.lock().unwrap().tasks.len(), count);
            let persisted: crate::model::Store =
                serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
            assert_eq!(persisted.tasks[0].review_enabled, Some(false));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn review_reloads_max_workers_and_automatic_review_waits_for_capacity() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::restore_fixture(
            &dir,
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\n",
        );
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        super::fixtures::git_project(&mut app).await;
        {
            let mut store = app.store.lock().unwrap();
            let target = &mut store.tasks[0];
            target.add_step("Complete the work".into(), None);
            target.steps[0].status = crate::model::StepStatus::Done;
        }
        let mut holder = task();
        holder.id = "t2".into();
        holder.agent = Some(Agent::Codex);
        holder.review_of = Some("other".into());
        app.store.lock().unwrap().tasks.push(holder);
        let live = test_terminal().await;
        app.terms.lock().unwrap().insert("t2".into(), live.clone());
        let mut config = Config {
            max_workers: 1,
            review: crate::config::ReviewConfig {
                enabled: true,
                profile: Some("claude".into()),
                ..Default::default()
            },
            ..Config::default()
        };
        config.write_atomic(&app.config_file).unwrap();
        let error = start_review(&app, "t1", None, false).await.unwrap_err();
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(
            error.1,
            "worker limit reached (1 of 1: t2); hibernate or stop one, or raise max_workers"
        );
        start_review(&app, "t1", None, true).await.unwrap();
        assert!(app.task("t1").unwrap().review_blocked.is_none());
        assert!(app.task("t1").unwrap().review.is_none());
        assert_eq!(app.store.lock().unwrap().tasks.len(), 2);

        config.max_workers = 2;
        config.write_atomic(&app.config_file).unwrap();
        start_review(&app, "t1", None, true).await.unwrap();
        let review = app.task("t1").unwrap().review.unwrap();
        assert_eq!(review.state, review::ReviewState::Running);
        let reviewer = app.task(&review.reviewer).unwrap();
        assert!(!reviewer.manual);
        assert_eq!(reviewer.review_of.as_deref(), Some("t1"));
        assert_eq!(app.active_task_agents().len(), 2);
        app.term(&review.reviewer).unwrap().kill_and_wait().await;
        live.kill_and_wait().await;
    }

    #[tokio::test]
    async fn cached_model_and_profile_api_shapes_and_manual_review_conflicts() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        let mut config = Config::default();
        config.disabled_profiles.push("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        *app.config.lock().unwrap() = config;
        let profiles = get_profiles(State(app.clone())).await.0;
        let codex = profiles.iter().find(|p| p.name == "codex").unwrap();
        assert!(!codex.enabled);
        assert!(codex.model.is_none());
        let models = get_models(State(app.clone())).await.0;
        assert!(models.claude.contains(&"claude-fable-5-1".to_string()));
        assert!(models.codex.contains(&"gpt-6.1-sol".to_string()));
        let mut target = task();
        target.review = Some(review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "pending".into(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps: 1,
            requested_at: 1,
            finished_at: None,
            pin: Default::default(),
        });
        app.store.lock().unwrap().tasks.push(target);
        app.starting.lock().unwrap().insert("pending".into());
        assert!(matches!(
            start_review(&app, "t1", Some("claude".into()), false).await,
            Err(ApiError(StatusCode::CONFLICT, _))
        ));
        app.starting.lock().unwrap().remove("pending");
        app.review_exits.lock().unwrap().insert("pending".into(), 2);
        assert!(
            matches!(start_review(&app, "t1", Some("codex".into()), false).await, Err(ApiError(StatusCode::BAD_REQUEST, ref message)) if message.contains("disabled"))
        );
        assert!(matches!(
            start_review(&app, "t1", None, false).await,
            Err(ApiError(StatusCode::BAD_REQUEST, _))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn later_rounds_replace_paused_closed_and_follow_up_reviewers_at_capacity() {
        use crate::config::PreviousReviewers::{Close, Hibernate as Keep};
        for (close, mode, automatic, previous_policy) in [
            (false, Hibernate::Pause, false, Keep),
            (false, Hibernate::Close, true, Keep),
            (false, Hibernate::Off, true, Keep),
            (true, Hibernate::Pause, true, Keep),
            (false, Hibernate::Pause, false, Close),
            (false, Hibernate::Close, true, Close),
            (false, Hibernate::Off, true, Close),
        ] {
            let dir = TestDir::new();
            let mut app = super::super::test_support::restore_fixture(
                &dir,
                "#!/bin/sh\nwhile IFS= read -r line; do :; done\n",
            );
            Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
            super::fixtures::git_project(&mut app).await;
            Config {
                max_workers: 1,
                hibernate: mode,
                review: crate::config::ReviewConfig {
                    enabled: true,
                    profile: Some("claude".into()),
                    close_after_verdict: close,
                    previous_reviewers: previous_policy,
                    ..Default::default()
                },
                ..Default::default()
            }
            .write_atomic(&app.config_file)
            .unwrap();
            {
                let mut store = app.store.lock().unwrap();
                let target = &mut store.tasks[0];
                target.add_step("Complete the work".into(), None);
                target.steps[0].status = crate::model::StepStatus::Done;
                target.review = Some(review::Review {
                    criteria: Vec::new(),
                    visual: None,
                    reviewer: "t2".into(),
                    state: review::ReviewState::Passed,
                    summary: Some("Previous round".into()),
                    at_steps: 0,
                    requested_at: 1,
                    finished_at: Some(2),
                    pin: Default::default(),
                });
                store.tasks.push(TaskRecord {
                    id: "t2".into(),
                    review_of: Some("t1".into()),
                    workspace: Some("t1".into()),
                    worktree: Some(dir.0.clone()),
                    agent: Some(Agent::Claude),
                    ..Default::default()
                });
            }
            let previous = test_terminal().await;
            app.terms
                .lock()
                .unwrap()
                .insert("t2".into(), previous.clone());
            app.with_run("t2", |run| {
                run.running = true;
                run.session = Some(Session {
                    agent: Agent::Claude,
                    id: "old-session".into(),
                });
            })
            .unwrap();
            match mode {
                Hibernate::Pause if !close => {
                    previous.pause().unwrap();
                    app.with_run("t2", |run| {
                        run.paused = true;
                        run.hibernated = true;
                    })
                    .unwrap();
                }
                Hibernate::Close => {
                    super::super::lifecycle::hibernate_as_locked(&app, "t2", false, mode)
                        .await
                        .unwrap();
                }
                _ if close => {
                    super::close_reviewer(&app, "t2").await.unwrap();
                }
                _ => {}
            }
            if mode == Hibernate::Off {
                app.reload_config();
                super::schedule_reviews(&app);
                crate::test_wait::timeout(async {
                    loop {
                        let round = app.task("t1").unwrap().review.unwrap();
                        if round.reviewer != "t2" && app.term(&round.reviewer).is_some() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .expect("automatic replacement can reclaim its previous reviewer's slot");
            } else {
                start_review(&app, "t1", None, automatic).await.unwrap();
            }
            let round = app.task("t1").unwrap().review.unwrap();
            assert_ne!(round.reviewer, "t2");
            assert_eq!(round.state, review::ReviewState::Running);
            let kept = previous_policy == Keep && !close;
            let earlier = app.task("t2").unwrap();
            assert_eq!(earlier.run.hibernated, kept);
            assert_eq!(earlier.run.stopped, !kept);
            assert_eq!(earlier.run.paused, kept && mode == Hibernate::Pause);
            assert_eq!(previous.exit_code().is_none(), earlier.run.paused);
            assert_eq!(app.active_task_agents(), [round.reviewer.clone()]);
            let reviewers: Vec<_> = app
                .store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .filter(|task| task.review_of.as_deref() == Some("t1"))
                .cloned()
                .collect();
            let listed: Vec<_> = reviewers
                .iter()
                .filter(|task| app.view(task).has_terminal)
                .map(|task| task.id.clone())
                .collect();
            assert_eq!(
                listed,
                if kept {
                    vec!["t2".into(), round.reviewer.clone()]
                } else {
                    vec![round.reviewer.clone()]
                }
            );
            assert_eq!(
                app.task("t2").unwrap().run.session.unwrap().id,
                "old-session"
            );
            client_review_event(&dir.0.join(".treadle"));
            apply_events(&app).await.unwrap();
            assert_eq!(
                app.task("t1").unwrap().review.unwrap().state,
                review::ReviewState::Running
            );
            assert!(matches!(
                start_review(&app, "t1", None, false).await,
                Err(ApiError(StatusCode::CONFLICT, _))
            ));
            if kept {
                let _ = super::super::lifecycle::wake(
                    State(app.clone()),
                    axum::extract::Path("t2".into()),
                )
                .await
                .unwrap();
                assert!(!app.task("t2").unwrap().run.hibernated);
                assert_eq!(app.active_task_agents().len(), 2);
                app.flush_store().await.unwrap();
                let error = crate::client::submit_review(
                    &dir.0.join(".treadle"),
                    &events_name("t2", true),
                    "t2",
                    review::Verdict::Changes,
                    "Follow-up findings".into(),
                    Vec::new(),
                )
                .await
                .unwrap_err();
                assert_eq!(
                    error.to_string(),
                    format!("review round ended; current reviewer is {}", round.reviewer)
                );
                assert_eq!(
                    app.task("t1").unwrap().review.unwrap().state,
                    review::ReviewState::Running
                );
                assert_eq!(app.task("t1").unwrap().review_history.len(), 1);
                app.term("t2").unwrap().kill_and_wait().await;
            }
            app.term(&round.reviewer).unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn review_freezes_attached_captures_without_an_app_gate() {
        let dir = TestDir::new();
        let mut app = app();
        let dot = dir.0.join(".treadle");
        std::fs::create_dir(&dot).unwrap();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        Arc::get_mut(&mut app).unwrap().dot = dot.clone();
        let mut target = task();
        target.worktree = Some(dir.0.clone());
        target.review = Some(review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t2".into(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps: 1,
            requested_at: 1,
            finished_at: None,
            pin: Default::default(),
        });
        let reviewer = TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            workspace: Some("t1".into()),
            worktree: Some(dir.0.clone()),
            ..Default::default()
        };
        app.store.lock().unwrap().tasks = vec![target, reviewer];
        crate::evidence::store(
            &dot,
            crate::evidence::Evidence {
                id: "capture".into(),
                task: "t2".into(),
                step: None,
                label: Some("Behaviour".into()),
                at: 2,
                content: crate::evidence::Content::Terminal {
                    terminal: "root.1".into(),
                    rows: 1,
                    cols: 20,
                    vt: "verified".into(),
                    plain: "verified".into(),
                },
            },
            None,
        )
        .unwrap();
        client_review_event(&dot);
        apply_events(&app).await.unwrap();
        let review = app.task("t1").unwrap().review.unwrap();
        assert_eq!(review.state, review::ReviewState::Passed);
        assert_eq!(
            review.visual.unwrap().captures[0].label.as_deref(),
            Some("Behaviour")
        );
    }

    #[tokio::test]
    async fn review_verdict_file_channel_updates_the_target_after_the_reviewer_exits() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let dot = dir.0.join(".treadle");
        std::fs::create_dir(&dot).unwrap();
        Arc::get_mut(&mut app).unwrap().dot = dot.clone();
        let source = dir.0.join("worktree/.treadle/reviews/t1/round-1");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(
            source.join("report.png"),
            include_bytes!("../../../app/assets/icon/treadle-256.png"),
        )
        .unwrap();
        let mut target = task();
        target.worktree = Some(dir.0.clone());
        target.review = Some(review::Review {
            criteria: Vec::new(),
            visual: Some(review::VisualCheck {
                terminal_allowed: false,
                captures: Vec::new(),
                directory: source,
                screenshots: Vec::new(),
                skipped: false,
            }),
            reviewer: "t2".into(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps: 1,
            requested_at: 1,
            finished_at: None,
            pin: Default::default(),
        });
        let reviewer = TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            workspace: Some("t1".into()),
            worktree: Some(dir.0.clone()),
            ..Default::default()
        };
        app.store.lock().unwrap().tasks = vec![target, reviewer];
        app.review_exits.lock().unwrap().insert("t2".into(), 2);
        assert_eq!(
            app.review_view(&app.task("t1").unwrap_or_else(|e| panic!("{}", e.1)))
                .unwrap()
                .state,
            review::ReviewState::Failed
        );
        client_review_event(&dot);
        apply_events(&app).await.unwrap();
        let task = app.task("t1").unwrap_or_else(|e| panic!("{}", e.1));
        let result = app.review_view(&task).unwrap();
        assert_eq!(result.state, review::ReviewState::Passed);
        assert!(
            result
                .summary
                .as_deref()
                .unwrap()
                .starts_with("Ready for review")
        );
        let retained = dot.join("reviews/t1/round-1/report.png");
        assert_eq!(
            result.visual.as_ref().unwrap().screenshots,
            vec![retained.clone()]
        );
        assert!(retained.is_file());
        let saved: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(
            saved.tasks[0]
                .review
                .as_ref()
                .unwrap()
                .visual
                .as_ref()
                .unwrap()
                .screenshots,
            vec![retained]
        );
        let at = result.finished_at;
        apply_events(&app).await.unwrap();
        assert_eq!(
            app.review_view(&app.task("t1").unwrap_or_else(|e| panic!("{}", e.1)))
                .unwrap()
                .finished_at,
            at
        );
    }

    fn client_review_event(dot: &Path) {
        crate::client::append_event(
            dot,
            &events_name("t2", true),
            &AgentEvent::Review {
                criteria: Vec::new(),
                verdict: review::Verdict::Pass,
                summary: "Ready for review".into(),
            },
        )
        .unwrap();
    }

    async fn passed_worker_fixture(dir: &TestDir, mode: Hibernate) -> super::Shared {
        let mut app = super::super::test_support::restore_fixture(
            dir,
            "#!/bin/sh\nprintf ready\nwhile IFS= read -r line; do :; done\n",
        );
        Arc::get_mut(&mut app).unwrap().config_file = dir.0.join("config.json");
        super::fixtures::git_project(&mut app).await;
        app.config.lock().unwrap().hibernate = mode;
        let _ = super::super::lifecycle::wake(State(app.clone()), axum::extract::Path("t1".into()))
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.review = Some(review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "t2".into(),
                state: review::ReviewState::Running,
                summary: None,
                at_steps: 1,
                requested_at: 1,
                finished_at: None,
                pin: Default::default(),
            });
            Ok(())
        })
        .unwrap();
        app.store.lock().unwrap().tasks.push(TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            workspace: Some("t1".into()),
            worktree: Some(dir.0.clone()),
            ..Default::default()
        });
        client_review_event(&dir.0.join(".treadle"));
        apply_events(&app).await.unwrap();
        crate::test_wait::timeout(async {
            loop {
                let term = app.term("t1").unwrap();
                if term.has_live_screen()
                    && term.quiet_for(now_ms(), 1500)
                    && app.live_status("t1", Some(Agent::Claude), Some(&term)) == TaskStatus::Idle
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("fixture painted and became quiet before testing hibernation");
        app
    }

    #[tokio::test]
    async fn human_approval_releases_workers_only_after_the_human_gate_passes() {
        let dir = TestDir::new();
        let app = passed_worker_fixture(&dir, Hibernate::Pause).await;
        app.config.lock().unwrap().review.human = review::Human::AfterAgent;
        hibernate_passed_worker(&app, "t1").await.unwrap();
        assert!(!app.task("t1").unwrap().run.hibernated);
        app.with_task("t1", |task| {
            task.review.as_mut().unwrap().reviewer = "you".into();
            Ok(())
        })
        .unwrap();
        hibernate_passed_worker(&app, "t1").await.unwrap();
        assert!(app.task("t1").unwrap().run.hibernated);
        if let Some(term) = app.term("t1") {
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn passed_workers_hibernate_in_each_mode_and_all_input_paths_preserve_the_session() {
        for mode in [Hibernate::Pause, Hibernate::Close, Hibernate::Off] {
            for input in ["typed", "send", "wake"] {
                let dir = TestDir::new();
                let app = passed_worker_fixture(&dir, mode).await;
                let term = app.term("t1").unwrap();
                let session = app.run("t1").unwrap().session;
                hibernate_passed_worker(&app, "t1").await.unwrap();
                let run = app.run("t1").unwrap();
                if mode == Hibernate::Off {
                    assert!(!run.hibernated && term.exit_code().is_none());
                    term.kill_and_wait().await;
                    continue;
                }
                assert!(run.hibernated);
                assert_eq!(run.paused, mode == Hibernate::Pause);
                assert_eq!(run.hibernated_review.as_deref(), Some("t2"));
                assert_eq!(
                    app.view(&app.task("t1").unwrap()).status,
                    TaskStatus::Hibernated
                );
                assert_eq!(run.session, session);
                match input {
                    "typed" => super::super::input::agent_input(
                        &app,
                        "t1",
                        crate::interaction::Input {
                            data: b"follow up".to_vec(),
                            typed: true,
                            ..Default::default()
                        },
                        false,
                    )
                    .await
                    .unwrap(),
                    "send" => {
                        let _ = super::super::input::send_input(
                            State(app.clone()),
                            axum::extract::Path("t1".into()),
                            axum::Json(
                                serde_json::from_value(serde_json::json!({"text":"follow up"}))
                                    .unwrap(),
                            ),
                        )
                        .await
                        .unwrap();
                    }
                    _ => {
                        let _ = super::super::lifecycle::wake(
                            State(app.clone()),
                            axum::extract::Path("t1".into()),
                        )
                        .await
                        .unwrap();
                    }
                }
                assert!(!app.run("t1").unwrap().hibernated);
                assert_eq!(app.run("t1").unwrap().session, session);
                hibernate_passed_worker(&app, "t1").await.unwrap();
                assert!(!app.run("t1").unwrap().hibernated);
                app.term("t1").unwrap().kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn pass_defers_busy_workers_and_excludes_other_verdicts_stale_steps_and_opt_outs() {
        for mode in [Hibernate::Pause, Hibernate::Close] {
            let dir = TestDir::new();
            let app = passed_worker_fixture(&dir, mode).await;
            let original = app.task("t1").unwrap();
            for case in [
                "working",
                "waiting",
                "compacting",
                "changes",
                "failed",
                "stale",
                "disabled",
                "manual",
                "shell",
                "reviewer",
                "root",
            ] {
                let mut task = original.clone();
                let mut state = AgentState::Idle;
                match case {
                    "working" => state = AgentState::Working,
                    "waiting" => state = AgentState::Waiting,
                    "compacting" => {
                        app.compacting.lock().unwrap().insert("t1".into());
                    }
                    "changes" => task.review.as_mut().unwrap().state = review::ReviewState::Changes,
                    "failed" => task.review.as_mut().unwrap().state = review::ReviewState::Failed,
                    "stale" => {
                        task.add_step("More work".into(), None);
                        task.steps[1].status = StepStatus::Done;
                    }
                    "disabled" => app.config.lock().unwrap().review.hibernate_on_pass = false,
                    "manual" => task.manual = true,
                    "shell" => task.agent = Some(Agent::Shell),
                    "reviewer" => task.review_of = Some("other".into()),
                    "root" => {
                        task.id = super::ROOT.into();
                        assert!(!super::passed_worker(&task));
                        continue;
                    }
                    _ => unreachable!(),
                }
                app.store.lock().unwrap().tasks[0] = task;
                app.agent_states
                    .lock()
                    .unwrap()
                    .insert("t1".into(), crate::monitor::HookState::new(state, now_ms()));
                hibernate_passed_worker(&app, "t1").await.unwrap();
                assert!(!app.run("t1").unwrap().hibernated, "{mode:?} {case}");
                app.compacting.lock().unwrap().clear();
                app.config.lock().unwrap().review.hibernate_on_pass = true;
            }
            app.store.lock().unwrap().tasks[0] = original;
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(AgentState::Idle, now_ms()),
            );
            hibernate_passed_worker(&app, "t1").await.unwrap();
            assert!(app.run("t1").unwrap().hibernated);
            app.term("t1").unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn reopening_steps_invalidates_a_deferred_pass_in_both_channels() {
        for channel in ["api", "event"] {
            let dir = TestDir::new();
            let app = passed_worker_fixture(&dir, Hibernate::Pause).await;
            if channel == "api" {
                let _ = super::super::tasks::update_step(
                    State(app.clone()),
                    axum::extract::Path(("t1".into(), "1".into())),
                    axum::Json(
                        serde_json::from_value(serde_json::json!({"status":"in_progress"}))
                            .unwrap(),
                    ),
                )
                .await
                .unwrap();
            } else {
                crate::client::append_event(
                    &dir.0.join(".treadle"),
                    &crate::model::events_name("t1", app.task("t1").unwrap().workspace.is_some()),
                    &AgentEvent::Step {
                        id: "1".into(),
                        status: Some(StepStatus::InProgress),
                        summary: None,
                        verification: None,
                        note: None,
                    },
                )
                .unwrap();
                apply_events(&app).await.unwrap();
            }
            assert!(app.task("t1").unwrap().review.is_none());
            app.store.lock().unwrap().tasks[0].steps[0].status = StepStatus::Done;
            hibernate_passed_worker(&app, "t1").await.unwrap();
            assert!(!app.run("t1").unwrap().hibernated);
            assert!(review::eligible(
                &app.task("t1").unwrap(),
                TaskStatus::Idle,
                false,
                false
            ));
            app.term("t1").unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn a_new_review_round_does_not_wake_a_passed_worker() {
        for mode in [Hibernate::Pause, Hibernate::Close] {
            let dir = TestDir::new();
            let app = passed_worker_fixture(&dir, mode).await;
            hibernate_passed_worker(&app, "t1").await.unwrap();
            let session = app.run("t1").unwrap().session;
            app.store.lock().unwrap().next_task = 3;
            start_review(&app, "t1", Some("claude".into()), false)
                .await
                .unwrap();
            assert!(app.run("t1").unwrap().hibernated);
            assert_eq!(app.run("t1").unwrap().session, session);
            let review = app.task("t1").unwrap().review.unwrap();
            assert_eq!(review.state, review::ReviewState::Running);
            assert_ne!(review.reviewer, "t2");
            app.term(&review.reviewer).unwrap().kill_and_wait().await;
            app.term("t1").unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn passed_hibernated_workers_can_merge_settle_and_unsettle_without_waking() {
        for mode in [Hibernate::Pause, Hibernate::Close] {
            let dir = TestDir::new();
            let app = super::super::test_support::git_workspace(&dir).await;
            app.config.lock().unwrap().hibernate = mode;
            let term = test_terminal().await;
            app.terms.lock().unwrap().insert("t1".into(), term.clone());
            app.with_task("t1", |task| {
                task.agent = Some(Agent::Claude);
                task.dispatched_at = Some(1);
                task.run.running = true;
                task.run.session = Some(Session {
                    agent: Agent::Claude,
                    id: "same-session".into(),
                });
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.review = Some(review::Review {
                    criteria: Vec::new(),
                    visual: None,
                    reviewer: "t2".into(),
                    state: review::ReviewState::Passed,
                    summary: Some("Ready".into()),
                    at_steps: 1,
                    requested_at: 1,
                    finished_at: Some(2),
                    pin: Default::default(),
                });
                Ok(())
            })
            .unwrap();
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(AgentState::Idle, now_ms()),
            );
            tokio::time::sleep(Duration::from_millis(1_600)).await;
            hibernate_passed_worker(&app, "t1").await.unwrap();
            assert!(app.run("t1").unwrap().hibernated);
            super::super::monitor::account_time(&app, 5_000);
            let report = super::super::workspaces::get_report(
                State(app.clone()),
                axum::extract::Path("t1".into()),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(report.time.hibernated_ms, 5_000);
            assert_eq!(report.time.idle_ms, 0);
            crate::git::run_git(&dir.0, &["merge", "--ff-only", "treadle/t1"])
                .await
                .unwrap();
            for settled in [true, false] {
                let _ = super::super::tasks::settle(
                    State(app.clone()),
                    axum::extract::Path("t1".into()),
                    axum::Json(super::super::tasks::Settle {
                        settled,
                        force: false,
                    }),
                )
                .await
                .unwrap();
                let run = app.run("t1").unwrap();
                assert!(!run.hibernated && !run.running && run.stopped);
                assert_eq!(run.session.unwrap().id, "same-session");
            }
            assert!(term.exit_code().is_some());
        }
    }

    #[tokio::test]
    async fn verdict_keeps_the_reviewer_paused_and_input_resumes_it_without_releasing_again() {
        verdict_release(false, Hibernate::Pause).await;
    }

    #[tokio::test]
    async fn verdict_keeps_a_closed_snapshot_in_close_mode() {
        verdict_release(false, Hibernate::Close).await;
    }

    #[tokio::test]
    async fn verdict_respects_disabled_automatic_hibernation() {
        verdict_release(false, Hibernate::Off).await;
    }

    #[tokio::test]
    async fn close_after_verdict_removes_the_terminal_in_every_hibernate_mode() {
        for mode in [Hibernate::Pause, Hibernate::Close, Hibernate::Off] {
            verdict_release(true, mode).await;
        }
    }

    async fn verdict_release(close: bool, mode: Hibernate) {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        {
            let mut config = app.config.lock().unwrap();
            config.hibernate = mode;
            config.review.close_after_verdict = close;
        }
        let dot = dir.0.join(".treadle");
        std::fs::create_dir(&dot).unwrap();
        let mut target = task();
        target.worktree = Some(dir.0.clone());
        target.review = Some(review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t2".into(),
            state: review::ReviewState::Running,
            summary: None,
            at_steps: 1,
            requested_at: 1,
            finished_at: None,
            pin: Default::default(),
        });
        let mut reviewer = TaskRecord {
            id: "t2".into(),
            review_of: Some("t1".into()),
            workspace: Some("t1".into()),
            worktree: Some(dir.0.clone()),
            agent: Some(Agent::Claude),
            ..Default::default()
        };
        reviewer.run.running = true;
        reviewer.run.started_at = Some(1);
        reviewer.run.session = Some(Session {
            agent: Agent::Claude,
            id: "review-session".into(),
        });
        app.store.lock().unwrap().tasks = vec![target, reviewer];
        let term = test_terminal().await;
        app.terms.lock().unwrap().insert("t2".into(), term.clone());
        app.agent_states.lock().unwrap().insert(
            "t2".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        assert_eq!(app.active_task_agents(), ["t2"]);
        client_review_event(&dot);
        apply_events(&app).await.unwrap();
        // The event callback must let the final response finish before pausing.
        tokio::time::sleep(Duration::from_millis(1_600)).await;
        let verdict = app.task("t1").unwrap().review.unwrap();
        release(app.clone(), verdict.clone(), false).await;
        let run = app.run("t2").unwrap();
        assert_eq!(run.session.unwrap().id, "review-session");
        let view = app.view(&app.task("t2").unwrap());
        if close {
            assert!(term.exit_code().is_some());
            assert!(!view.has_terminal && !run.hibernated && run.stopped);
            assert!(app.active_task_agents().is_empty());
        } else if mode == Hibernate::Off {
            assert!(view.has_terminal && !run.hibernated);
            term.kill_and_wait().await;
        } else {
            assert!(view.has_terminal && run.hibernated);
            assert_eq!(run.paused, mode == Hibernate::Pause);
            assert!(app.active_task_agents().is_empty());
            let screen = super::super::input::get_screen(
                State(app.clone()),
                axum::extract::Path("t2".into()),
                axum::extract::Query(super::super::input::ScreenQuery { lines: None }),
            )
            .await
            .unwrap()
            .0;
            assert!(screen.to_string().contains("ready"));
            if mode == Hibernate::Pause {
                assert!(term.paused() && term.exit_code().is_none());
                assert!(!term.snapshot().lines(100).is_empty());
                super::super::input::agent_input(
                    &app,
                    "t2",
                    crate::interaction::Input {
                        data: b"follow up".to_vec(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
                assert!(!term.paused() && !app.run("t2").unwrap().hibernated);
                release(app.clone(), verdict, true).await;
                assert!(!term.paused());
                term.kill_and_wait().await;
            } else {
                assert!(term.exit_code().is_some() && view.saved_screen);
            }
            let _ =
                super::super::lifecycle::kill(State(app.clone()), axum::extract::Path("t2".into()))
                    .await
                    .unwrap();
            super::super::finish_stops(&app).await;
            assert!(!app.view(&app.task("t2").unwrap()).has_terminal);
        }
        assert_eq!(
            app.task("t1")
                .unwrap_or_else(|e| panic!("{}", e.1))
                .review
                .unwrap()
                .state,
            review::ReviewState::Passed
        );
    }
}
