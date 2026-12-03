use super::workspace_status::{branch_name, name, name_for_id};
use super::{ApiResult, App, Shared, conflict};
use crate::git;
use crate::merge::{self, CheckRequest, CheckResponse, MergeArgs, Record, State as MergeState};
use crate::model::{StepKind, StepStatus, TaskRecord, TaskStatus, now_ms};
use anyhow::{Result, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Deserialize, Serialize)]
pub struct Request {
    #[serde(default)]
    pub settle: bool,
    #[serde(default)]
    pub when_ready: bool,
}

#[cfg(test)]
mod admission_tests;
pub(in crate::daemon) mod delivery;
pub(in crate::daemon) mod health;
#[cfg(test)]
mod lock_tests;
mod main_check;
pub(super) mod prepare;
pub(super) mod preview;
pub(super) mod queue;
mod rounds;
pub(super) use rounds::landed;
#[cfg(test)]
pub(in crate::daemon) async fn refresh_landed(app: &App, task: &TaskRecord) -> Result<()> {
    rounds::landed_members(app, task).await.map(|_| ())
}
#[cfg(test)]
mod scope_tests;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod source_guard_tests;
mod train;
mod worker;
pub use queue::run_cli;

fn base(app: &App, task: &TaskRecord) -> Result<String> {
    task.base_branch
        .clone()
        .or_else(|| git::local_branch(&app.repo))
        .ok_or_else(|| anyhow::anyhow!("base checkout HEAD is detached"))
}

async fn checkout(app: &App, base: &str) -> Result<Option<PathBuf>> {
    let worktrees = git::run_git(&app.repo, &["worktree", "list", "--porcelain", "-z"]).await?;
    for entry in worktrees.split("\0\0") {
        let fields: Vec<_> = entry.split('\0').collect();
        if fields
            .iter()
            .any(|field| *field == format!("branch refs/heads/{base}"))
        {
            return Ok(fields
                .iter()
                .find_map(|field| field.strip_prefix("worktree ").map(PathBuf::from)));
        }
    }
    Ok(None)
}

fn members(app: &App, task: &TaskRecord) -> Vec<TaskRecord> {
    app.store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|member| member.id == task.id || member.workspace.as_deref() == Some(&task.id))
        .cloned()
        .collect()
}

pub(in crate::daemon) fn readiness(app: &App, task: &TaskRecord, review: bool) -> Vec<String> {
    let landed = rounds::cached_members(app, task).ok().flatten().unwrap_or_default();
    member_readiness_except(app, task, review, true, &landed)
}

/// Readiness for review prep. A reviewer may read the tree while prep checks
/// it, so reviewers do not count.
pub(in crate::daemon) fn prep_readiness(app: &App, task: &TaskRecord) -> Vec<String> {
    member_readiness(app, task, false, false)
}

fn member_readiness(app: &App, task: &TaskRecord, review: bool, reviewers: bool) -> Vec<String> {
    member_readiness_except(app, task, review, reviewers, &[])
}

fn member_readiness_except(
    app: &App,
    task: &TaskRecord,
    review: bool,
    reviewers: bool,
    landed: &[String],
) -> Vec<String> {
    let mut blockers = Vec::new();
    let workspace_name = name_for_id(app, &task.id);
    for member in members(app, task)
        .into_iter()
        .filter(|member| reviewers || member.review_of.is_none())
        .filter(|member| !landed.contains(&member.id))
    {
        if member.plan.state == crate::model::PlanState::Pending {
            blockers.push(format!("{workspace_name} has a pending plan"));
        }
        if member.stage.as_ref().is_some_and(|stage| stage.queued) {
            if review {
                blockers.push(format!("{workspace_name} is queued"));
            }
            continue;
        }
        let open: Vec<_> = member
            .steps
            .iter()
            .filter(|step| step.status != StepStatus::Done)
            .map(|step| step.id.as_str())
            .collect();
        if !open.is_empty() {
            blockers.push(format!(
                "{} has open steps: {}",
                workspace_name,
                open.join(", ")
            ));
        }
        let term = app.term(&member.id);
        let status = app.live_status(&member.id, member.agent, term.as_ref());
        if matches!(
            status,
            TaskStatus::Working | TaskStatus::Starting | TaskStatus::Waiting | TaskStatus::Stuck
        ) || app.compacting.lock().unwrap().contains(&member.id)
        {
            blockers.push(format!("{workspace_name} is {}", status.as_str()));
        }
        if review
            && member.review_of.is_none()
            && member.merge_of.is_none()
            && member.work_steps() > member.plan.planning_steps
            && !matches!(app.phase(&member), "done" | "settled")
        {
            blockers.push(format!(
                "{} review has not passed for the latest work.",
                workspace_name
            ));
        }
    }
    blockers
}

pub(in crate::daemon) fn reason(
    app: &App,
    task: &TaskRecord,
    blockers: &[String],
) -> Option<String> {
    if task
        .merge
        .as_ref()
        .is_some_and(|record| record.main_failure.is_some())
    {
        return Some(main_check::FAILING.into());
    }
    if task.merge.as_ref().is_some_and(|record| record.queued) && health::stopped(app).is_some() {
        return Some(health::STOPPED.into());
    }
    if let Some(wait) = slot_wait_reason(app, task) {
        return Some(wait);
    }
    if blockers
        .iter()
        .any(|reason| reason == queue::WAITING_TO_START)
    {
        return Some(queue::WAITING_TO_START.into());
    }
    use crate::review::ReviewState;
    let mut reasons = Vec::new();
    for member in members(app, task) {
        let term = app.term(&member.id);
        let status = app.live_status(&member.id, member.agent, term.as_ref());
        let open = member
            .steps
            .iter()
            .any(|step| step.status != StepStatus::Done);
        let review = app
            .review_view(&member)
            .filter(|review| crate::review::current(&member, review));
        let review_needed = member.review_of.is_none()
            && member.merge_of.is_none()
            && app.review_enabled(&member)
            && member.work_steps() > member.plan.planning_steps
            && !review
                .as_ref()
                .is_some_and(|r| crate::review::pass_current(&member, r));
        let candidate = if matches!(status, TaskStatus::Working | TaskStatus::Starting)
            || app.compacting.lock().unwrap().contains(&member.id)
        {
            Some((0, "Still working"))
        } else if matches!(status, TaskStatus::Waiting | TaskStatus::Stuck) {
            Some((1, "Needs you"))
        } else if open {
            Some((2, "Steps not finished"))
        } else if review_needed {
            Some(match review.as_ref().map(|r| r.state) {
                Some(ReviewState::Running) => (3, "In review"),
                Some(ReviewState::Changes) => (4, "Changes requested"),
                _ => (5, "Waiting for review"),
            })
        } else {
            None
        };
        if let Some((priority, phrase)) = candidate {
            let phrase = if member.id == task.id {
                phrase.to_string()
            } else {
                format!("{} {}", name_for_id(app, &task.id), phrase.to_lowercase())
            };
            reasons.push((priority, phrase));
        }
    }
    reasons.sort_by_key(|(priority, _)| *priority);
    reasons
        .into_iter()
        .next()
        .map(|(_, phrase)| phrase)
        .or_else(|| {
            if blockers.iter().any(|reason| reason == "No work yet") {
                Some("No work yet".into())
            } else if task.merge.as_ref().is_some_and(|record| record.held) {
                Some("Needs you".into())
            } else if task
                .merge
                .as_ref()
                .is_some_and(|r| r.state == MergeState::Running && r.stage == "check")
            {
                Some("Running checks".into())
            } else if blockers.is_empty() {
                task.merge
                    .as_ref()
                    .filter(|record| record.queued)
                    .and_then(|record| record.position)
                    .map(|position| format!("Queued #{position}"))
            } else {
                Some("Waiting".into())
            }
        })
}

fn slot_wait_reason(app: &App, task: &TaskRecord) -> Option<String> {
    if task
        .merge
        .as_ref()
        .is_none_or(|record| !record.queued || record.held)
    {
        return None;
    }
    let key = format!("{}#{}", app.repo.display(), task.id);
    slot_pool(app)
        .status()
        .ok()?
        .positions
        .into_iter()
        .find(|(waiting, _)| *waiting == key)
        .map(|(_, position)| format!("Waiting for a check slot (#{position})"))
}

async fn no_commits(app: &App, task: &TaskRecord) -> Result<bool> {
    let base = base(app, task)?;
    let path = task
        .worktree
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("task has no worktree"))?;
    Ok(git::run_git(path, &["rev-list", "--count", &format!("{base}..HEAD")]).await? == "0")
}

async fn queue_readiness(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    if task.worktree.is_none()
        || task
            .branch
            .as_deref()
            .is_none_or(|branch| !git::local_branch_exists(&app.repo, branch))
    {
        return Ok(vec![queue::WAITING_TO_START.into()]);
    }
    let mut blockers = readiness_async(app, task, true).await?;
    if no_commits(app, task).await? {
        blockers.push(queue::WAITING_TO_START.into());
    }
    Ok(blockers)
}

async fn readiness_async(app: &App, task: &TaskRecord, review: bool) -> Result<Vec<String>> {
    let landed = rounds::landed_members(app, task).await?;
    Ok(member_readiness_except(app, task, review, true, &landed))
}

async fn blockers(app: &App, task: &TaskRecord, review: bool) -> Result<Vec<String>> {
    let blockers = if review {
        queue_readiness(app, task).await?
    } else {
        readiness_async(app, task, false).await?
    };
    if blockers
        .iter()
        .any(|reason| reason == queue::WAITING_TO_START)
    {
        return Ok(blockers);
    }
    worktree_blockers(app, task, blockers, review, true).await
}

/// Review-prep blockers; see `prep_readiness`. Prep merges the committed base
/// into the task worktree, so edits in the base checkout wait for landing only.
async fn prep_blockers(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    worktree_blockers(app, task, prep_readiness(app, task), false, false).await
}

async fn worktree_blockers(
    app: &App,
    task: &TaskRecord,
    mut blockers: Vec<String>,
    review: bool,
    landing: bool,
) -> Result<Vec<String>> {
    let current_branch = git::local_branch(&app.repo);
    let base = task.base_branch.clone().or_else(|| current_branch.clone());
    if current_branch.is_none() {
        blockers.push("base checkout HEAD is detached".into());
    }
    let Some(path) = task.worktree.as_deref() else {
        blockers.push("workspace is not dispatched".into());
        return Ok(blockers);
    };
    if task.setup.is_some() {
        blockers.push("workspace setup is unfinished".into());
    }
    if let Err(error) = git::verify_worktree(path, &app.common, task.branch.as_deref(), true).await
    {
        blockers.push(error.to_string());
    }
    if git::uncommitted_files(path).await? != 0 {
        // Review preparation names the files to finish; landing/UI waits stay short.
        if review {
            blockers.push("task worktree has uncommitted changes".into());
        } else {
            let files = git::run_git(path, &["status", "--short"]).await?;
            blockers.push(format!(
                "task worktree has uncommitted changes: {}",
                files.lines().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if git::run_git(path, &["rev-parse", "--verify", "MERGE_HEAD"])
        .await
        .is_ok()
    {
        blockers.push("task worktree has a merge in progress".into());
    }
    if let Some(base) = base.as_ref().filter(|_| landing) {
        if let Some(checkout) = checkout(app, base).await? {
            // Untrimmed: the first porcelain line can start with a space.
            let output = git::git_output(
                &checkout,
                &["status", "--porcelain=v1", "--untracked-files=no"],
            )
            .await?;
            ensure!(
                output.status.success(),
                "git status failed in the base checkout: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            let status = String::from_utf8_lossy(&output.stdout);
            if !status.trim().is_empty() {
                blockers.push(base_checkout_blocker(app, &checkout, &status));
            }
        }
    }
    if base.is_some() && task.branch.as_deref() == base.as_deref() {
        blockers.push("task branch is the base".into());
    }
    Ok(blockers)
}

/// Blocker for tracked edits in the base checkout. It names up to five paths,
/// and the Default workspace when the checkout is the project's own.
pub(super) const DEFAULT_DIRTY: &str = "Default has uncommitted changes: ";
const BASE_FILES_SHOWN: usize = 5;

fn base_checkout_blocker(app: &App, checkout: &std::path::Path, status: &str) -> String {
    let files: Vec<_> = status
        .lines()
        .filter_map(|line| line.get(3..))
        .map(|path| path.rsplit(" -> ").next().unwrap_or(path).trim_matches('"'))
        .collect();
    let mut list = files
        .iter()
        .take(BASE_FILES_SHOWN)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > BASE_FILES_SHOWN {
        list.push_str(&format!(" and {} more", files.len() - BASE_FILES_SHOWN));
    }
    let same = |a: &std::path::Path, b: &std::path::Path| {
        a == b
            || a.canonicalize()
                .ok()
                .is_some_and(|a| b.canonicalize().ok() == Some(a))
    };
    if same(checkout, &app.repo) {
        format!("{DEFAULT_DIRTY}{list}")
    } else {
        format!("base checkout has tracked changes: {list}")
    }
}

fn update(app: &App, id: &str, edit: impl FnOnce(&mut Record)) -> Result<Record> {
    let mut store = app.store.lock().unwrap();
    if let Some(task) = store.tasks.iter_mut().find(|task| task.id == id) {
        let record = edit_record(task, edit);
        // Publishing Merged also removes the queue item, before persistence can yield.
        if record.state == MergeState::Merged {
            store.merge_queue.retain(|item| item.task != id);
        }
        app.persist(&store);
        return Ok(record);
    }
    drop(store);
    let mut task = super::archive::record(&app.dot, id)?
        .ok_or_else(|| anyhow::anyhow!("task not found"))?;
    let record = edit_record(&mut task, edit);
    if record.state == MergeState::Merged {
        queue::remove(app, id);
    }
    super::archive::update(app, &task).map_err(|error| anyhow::anyhow!(error.1))?;
    Ok(record)
}

fn edit_record(task: &mut TaskRecord, edit: impl FnOnce(&mut Record)) -> Record {
    let facts = |record: &Record| {
        (
            record.state,
            record.held,
            record.queued,
            record.reason.clone(),
            record.error.clone(),
        )
    };
    let before = task.merge.as_ref().map(facts);
    let record = task.merge.get_or_insert_with(Record::default);
    let messages = record.messages.clone();
    edit(record);
    if record.state == MergeState::Merged {
        record.queued = false;
        record.position = None;
    }
    let now = now_ms();
    if before != Some(facts(record)) {
        task.merge_updated_at = Some(now);
    }
    let common = messages
        .iter()
        .zip(&record.messages)
        .take_while(|(a, b)| a == b)
        .count();
    task.merge_message_times.resize(common, None);
    task.merge_message_times
        .resize(record.messages.len(), Some(now));
    record.clone()
}

fn stage(app: &App, id: &str, name: &str, message: String) -> Result<()> {
    update(app, id, |record| {
        record.stage = name.into();
        record.messages.push(format!("{name}: {message}"));
    })?;
    Ok(())
}

pub(super) async fn check_task(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<CheckRequest>,
) -> std::result::Result<axum::response::Response, super::ApiError> {
    worker::start(app, id, request).await
}

#[cfg(test)]
pub(super) async fn check_task_response(
    app: State<Shared>,
    id: UrlPath<String>,
    request: Json<CheckRequest>,
) -> ApiResult<CheckResponse> {
    let response = check_task(app, id, request).await?;
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Ok(Json(serde_json::from_slice(&bytes).unwrap()))
}

#[cfg(test)]
async fn check(
    app: &App,
    task: &TaskRecord,
    config: &merge::Config,
    commands: &[String],
) -> Result<merge::CheckReport> {
    let _guard = app.check_lock(&task.id).lock_owned().await;
    check_locked(
        app,
        task,
        config,
        commands,
        crate::workspace_status::CheckKind::Worker,
    )
    .await
}

// The caller holds the workspace check lock through base integration and checks.
// Worker requests never wait holding it: they take it with their slot (`worker::turn`).
async fn check_locked(
    app: &App,
    task: &TaskRecord,
    config: &merge::Config,
    commands: &[String],
    kind: crate::workspace_status::CheckKind,
) -> Result<merge::CheckReport> {
    let _slot = check_slot(app, &task.id, kind).await?;
    check_with_slot(app, task, config, commands, _slot.path(), kind, false).await
}

pub(super) async fn check_slot(
    app: &App,
    id: &str,
    kind: crate::workspace_status::CheckKind,
) -> Result<crate::check_slots::Permit> {
    let key = slot_key(app, id);
    let pool = slot_pool(app);
    let acquiring = pool.acquire_kind(
        key,
        || app.reload_config().checks.max_parallel,
        kind != crate::workspace_status::CheckKind::Worker,
        kind,
    );
    tokio::pin!(acquiring);
    loop {
        tokio::select! {
            result = &mut acquiring => {
                slot_wait_ended(app, id)?;
                return result;
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => slot_waiting(app, id)?,
        }
    }
}

/// Shows a queued merge's slot position as its reason while its check waits.
fn slot_waiting(app: &App, id: &str) -> Result<()> {
    if let Ok(task) = app.task(id)
        && let Some(wait) = slot_wait_reason(app, &task)
        && task
            .merge
            .as_ref()
            .is_some_and(|record| record.reason.as_ref() != Some(&wait))
    {
        update(app, id, |record| {
            record.reason = Some(wait.clone());
            record.blockers = vec![wait];
        })?;
    }
    Ok(())
}

fn slot_wait_ended(app: &App, id: &str) -> Result<()> {
    if app
        .task(id)
        .ok()
        .and_then(|task| task.merge)
        .is_some_and(|record| {
            record
                .reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("Waiting for a check slot"))
        })
    {
        update(app, id, |record| {
            record.reason = None;
            record.blockers.clear();
        })?;
    }
    Ok(())
}

fn slot_key(app: &App, id: &str) -> String {
    format!("{}#{id}", app.repo.display())
}

fn slot_pool(app: &App) -> crate::check_slots::Pool {
    crate::check_slots::Pool::project(&app.dot)
}

pub(super) async fn check_position(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Option<usize>> {
    let host = if id == super::ROOT {
        id.clone()
    } else {
        app.workspace_host(&id, "")?.id
    };
    let keys = [
        format!("{}#{id}", app.repo.display()),
        format!("{}#{host}", app.repo.display()),
    ];
    let status = slot_pool(&app).status()?;
    Ok(Json(
        status
            .positions
            .into_iter()
            .find(|(waiting, _)| keys.contains(waiting))
            .map(|(_, position)| position),
    ))
}

async fn check_with_slot(
    app: &App,
    task: &TaskRecord,
    config: &merge::Config,
    commands: &[String],
    lease: &std::path::Path,
    kind: crate::workspace_status::CheckKind,
    focused: bool,
) -> Result<merge::CheckReport> {
    check_in_worktree(app, task, config, commands, lease, kind, focused).await
}

// A focused run is the worker's inner loop: never reusable and never recorded as the task's check.
async fn check_in_worktree(
    app: &App,
    task: &TaskRecord,
    config: &merge::Config,
    commands: &[String],
    lease: &std::path::Path,
    kind: crate::workspace_status::CheckKind,
    focused: bool,
) -> Result<merge::CheckReport> {
    let speculative = kind == crate::workspace_status::CheckKind::Train;
    std::fs::create_dir_all(task.worktree.as_deref().unwrap().join(".treadle"))?;
    let context = merge::CheckContext::measure(
        task.worktree.as_deref().unwrap(),
        &base(app, task)?,
        kind.into(),
    )
    .await?;
    let mut n = { app.store.lock().unwrap().checks.len() + 1 };
    let log = loop {
        let log = app.dot.join("merges").join(format!("{}-{n}.log", task.id));
        if !log.exists() {
            break log;
        }
        n += 1;
    };
    app.with_task(&task.id, |task| {
        if let Some(record) = &mut task.merge {
            if record.main_failure.is_none() {
                record.log = (!commands.is_empty()).then(|| log.display().to_string());
            }
        }
        Ok(())
    })
    .map_err(|error| anyhow::anyhow!(error.1))?;
    let host = task.workspace.as_deref().unwrap_or(&task.id);
    struct Interrupted<'a> {
        app: &'a App,
        host: &'a str,
        log: &'a std::path::Path,
        marker: Option<std::path::PathBuf>,
        finished: bool,
        speculative: bool,
    }
    impl Drop for Interrupted<'_> {
        fn drop(&mut self) {
            if !self.finished {
                use std::io::Write;
                let message = if self.speculative {
                    "Speculative check discarded"
                } else {
                    "Interrupted by a restart"
                };
                if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(self.log) {
                    let _ = writeln!(log, "{message}");
                }
                self.app.finish_check(self.host, false);
                let _ = self.app.with_task(self.host, |task| {
                    if let Some(record) = &mut task.merge {
                        if !self.speculative {
                            record.error = Some(message.into());
                        }
                        record.messages.push(message.into());
                    }
                    Ok(())
                });
            }
            if let Some(marker) = &self.marker {
                let _ = std::fs::remove_file(marker);
            }
        }
    }
    let marker = if commands.is_empty() {
        None
    } else {
        let directory = app.dot.join("checks-running");
        std::fs::create_dir_all(&directory)?;
        let marker = directory.join(host);
        std::fs::write(&marker, log.file_name().unwrap().as_encoded_bytes())?;
        Some(marker)
    };
    let mut interrupted = Interrupted {
        app,
        host,
        log: &log,
        marker,
        finished: commands.is_empty(),
        speculative,
    };
    let first = std::sync::atomic::AtomicBool::new(true);
    let publish = |term, mut state: crate::model::CheckShell| {
        state.kind = kind;
        app.publish_check(
            host,
            task.worktree.as_deref().unwrap(),
            term,
            state,
            first.swap(false, std::sync::atomic::Ordering::Relaxed),
        );
        if let Some(session) = app
            .shells
            .lock()
            .unwrap()
            .live
            .values_mut()
            .find(|session| session.shell.task == host && session.shell.check.is_some())
        {
            session.shell.cwd = task.worktree.clone().unwrap();
        }
    };
    let size = *app.term_size.lock().unwrap();
    let report = merge::run_checks_with(
        task.worktree.as_deref().unwrap(),
        config,
        commands,
        &log,
        lease,
        merge::CheckRunner {
            size,
            settings: app.terminal_settings.clone(),
            publish: &publish,
        },
        &context,
    )
    .await;
    interrupted.finished = true;
    let report = report.map(|mut report| {
        report.reusable &= !focused;
        report
    });
    let report = report.inspect_err(|_| {
        if !commands.is_empty() {
            app.finish_check(host, false);
        }
    })?;
    if !commands.is_empty() {
        app.finish_check(host, report.result == "passed");
    }
    if !commands.is_empty() {
        use std::io::Write;
        let mut output = std::fs::OpenOptions::new().append(true).open(&log)?;
        if let Some(record) = app.task(&task.id).ok().and_then(|task| task.merge) {
            for message in record
                .messages
                .iter()
                .filter(|line| line.starts_with("blockers:"))
            {
                writeln!(output, "{message}")?;
            }
        }
    }
    let mut store = app.store.lock().unwrap();
    // Speculative proofs stay in the train until all predecessors have landed.
    if !speculative && !focused {
        store.checks.push(report.clone());
    }
    let stopped = report.entries.iter().any(|entry| entry.stopped);
    let mut stopped_merge = false;
    if let Some(task) = store.tasks.iter_mut().find(|member| member.id == task.id) {
        if !speculative && !focused {
            task.check = Some(report.clone());
        }
        if stopped
            && let Some(record) = task
                .merge
                .as_mut()
                .filter(|record| record.state == MergeState::Running)
        {
            record.held = true;
            record.position = None;
            record.state = MergeState::CheckFailed;
            record.stage = "held".into();
            record.reason = Some("Stopped by the user".into());
            record.error = record.reason.clone();
            stopped_merge = true;
        }
        for entry in &report.entries {
            if entry.passed && entry.tail.starts_with("flaky:") {
                if !task.warnings.contains(&entry.tail) {
                    task.warnings.push(entry.tail.clone());
                }
                if let Some(record) = &mut task.merge {
                    record.messages.push(entry.tail.clone());
                }
            }
        }
    }
    app.persist(&store);
    drop(store);
    if !speculative && !focused {
        super::archive::bound_checks(app, &task.id);
    }
    ensure!(!stopped_merge, "Stopped by the user");
    Ok(report)
}

async fn resolve(
    app: &Shared,
    task: &TaskRecord,
    base: &str,
    state: MergeState,
    note: &str,
    fix: bool,
    revision: Option<&str>,
) -> Result<()> {
    if app
        .task(&task.id)
        .is_ok_and(|task| task.merge.is_some_and(|record| record.cancel_requested))
    {
        update(app, &task.id, |record| record.state = MergeState::Queued)?;
        return Ok(());
    }
    let sha = if let Some(revision) = revision {
        revision.to_owned()
    } else {
        git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?
    };
    let mut bases = task
        .merge
        .as_ref()
        .map(|record| record.resolve_bases.clone())
        .unwrap_or_default();
    // Older records have only the repair step and the last integrated base.
    if bases.is_empty()
        && task
            .merge
            .as_ref()
            .is_some_and(|record| record.resolve_step.is_some())
    {
        bases.push(task.base_sha.clone().unwrap_or_default());
    }
    let held = if fix && !bases.is_empty() {
        Some("Checks failed after resolution")
    } else if bases.contains(&sha) {
        Some("Conflicts again on the same main")
    } else if bases.len() >= 3 {
        Some("3 merge rounds used")
    } else {
        None
    };
    if let Some(reason) = held {
        queue::hold(app, &task.id, state, &format!("{reason}: {note}"))?;
        return Ok(());
    }
    bases.push(sha);
    let changed_files = queue::changed_files(app, task).await?;
    let title = if fix {
        "Fix checks".into()
    } else {
        format!("Resolve merge with {}", branch_name(app, base))
    };
    let step = app
        .with_task(&task.id, |task| {
            let step = task.add_step(title, None);
            let step = task.step_mut(&step.id).unwrap();
            step.kind = StepKind::Merge;
            step.note = Some(note.into());
            Ok(step.clone())
        })
        .map_err(|error| anyhow::anyhow!(error.1))?;
    update(app, &task.id, |record| {
        record.state = state;
        record.stage = if fix { "check" } else { "base" }.into();
        record.error = Some(note.into());
        record.resolve_step = Some(step.id.clone());
        record.resolve_bases = bases;
        record.fallback_used = false;
        record.resolver = None;
        record.resolver_retry_at = 0;
        record.resolve_at = Some(now_ms());
        record.changed_files = changed_files;
        record.resolution_started_at = Some(now_ms());
        record.held = false;
        record
            .messages
            .push(format!("stopped: {}: {note}", step.title));
    })?;
    let message = repair_message(task, &step, base);
    let summaries = task
        .steps
        .iter()
        .map(|step| {
            format!(
                "{}. {}: {}",
                step.id,
                step.title,
                step.summary.as_deref().unwrap_or("unfinished")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let brief = format!(
        "{message}\n{}\nTask spec: .treadle/{}\nStep summaries:\n{summaries}",
        task.prompt,
        task.brief_name()
    );
    update(app, &task.id, |record| {
        record.resolve_message = Some(message.clone());
        record.resolve_brief = Some(brief);
    })?;
    queue::schedule_resolution(app, &task.id, message);
    Ok(())
}

fn repair_message(task: &TaskRecord, step: &crate::model::Step, base: &str) -> String {
    format!(
        "{} (step {} on {}).\n{}\nMerge {base} and resolve, keeping both sides; run `treadle check`; commit; finish the step with `treadle step done {} --task {}`.",
        step.title,
        step.id,
        task.id,
        step.note.as_deref().unwrap_or_default(),
        step.id,
        task.id
    )
}

fn advance_diff_base(app: &Shared, task: &TaskRecord, sha: &str) {
    let mut store = app.store.lock().unwrap();
    let mut changed = false;
    for member in store
        .tasks
        .iter_mut()
        .filter(|member| member.id == task.id || member.workspace.as_deref() == Some(&task.id))
    {
        if member.base_sha.as_deref() != Some(sha) {
            member.base_sha = Some(sha.to_owned());
            changed = true;
        }
    }
    if changed {
        app.persist(&store);
    }
}

async fn merge_base(app: &Shared, task: &TaskRecord, base: &str, sha: &str) -> Result<bool> {
    let path = task.worktree.as_deref().unwrap();
    if git::run_git(path, &["merge-base", "--is-ancestor", sha, "HEAD"])
        .await
        .is_ok()
    {
        advance_diff_base(app, task, sha);
        return Ok(true);
    }
    stage(
        app,
        &task.id,
        "base",
        format!("merge {base} into task worktree"),
    )?;
    let message = format!(
        "Merge {base} into {} (treadle)",
        task.branch.as_deref().unwrap()
    );
    if let Err(error) = git::run_git(
        path,
        &[
            "-c",
            "core.hooksPath=/dev/null",
            "merge",
            "--no-ff",
            "--no-edit",
            "-m",
            &message,
            sha,
        ],
    )
    .await
    {
        let files = git::run_git(path, &["diff", "--name-only", "--diff-filter=U"]).await?;
        let _ = git::run_git(path, &["merge", "--abort"]).await;
        if files.is_empty() {
            return Err(error);
        }
        resolve(
            app,
            task,
            base,
            MergeState::Conflicts,
            &format!("Conflicted files:\n{files}"),
            false,
            Some(sha),
        )
        .await?;
        return Ok(false);
    }
    // Freeze the integrated base before landing: afterward merge-base with the
    // base branch would be the task's tip and erase its settled diff.
    advance_diff_base(app, task, sha);
    Ok(true)
}

#[cfg(test)]
pub(super) async fn merge_task(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Request>,
) -> ApiResult<Record> {
    merge_task_checked(app, id, request, None).await
}

async fn merge_task_checked(
    app: Shared,
    id: String,
    request: Request,
    tested: Option<train::Proof>,
) -> ApiResult<Record> {
    app.require_git()?;
    let task = app.workspace_host(&id, "")?;
    if task
        .merge
        .as_ref()
        .is_some_and(|record| record.stage == "cancelled")
    {
        return Err(conflict("Merge cancelled"));
    }
    let guard = app.check_lock(&task.id).lock_owned().await;
    let gate = app.merge_gate.lock().await;
    let task = app.workspace_host(&id, "")?;
    let config = app.reload_config().merge;
    if task.merge.as_ref().is_some_and(|record| record.held) {
        return Err(conflict(
            "merge is held; explicitly queue it again after manager intervention",
        ));
    }
    let overlap = queue::overlap_blockers(&app, &task).await?;
    if !overlap.is_empty() {
        let position = app.task(&task.id)?.merge.and_then(|record| record.position);
        return Err(conflict(format!(
            "Merge blocked:\n{}",
            position
                .map(|n| format!("Queued #{n}"))
                .unwrap_or_else(|| "Workspace not ready".into())
        )));
    }
    let refused = blockers(&app, &task, true).await?;
    if !refused.is_empty() {
        return Err(conflict(format!("Merge blocked:\n{}", refused.join("\n"))));
    }
    app.with_task(&task.id, |task| {
        let record = task.merge.get_or_insert_with(Record::default);
        if record.stage == "cancelled" {
            return Err(conflict("Merge cancelled"));
        }
        record.state = MergeState::Running;
        record.error = None;
        record.attempt += 1;
        Ok(())
    })?;
    drop(gate);
    let result = land(&app, &task, &config, request.settle, tested).await;
    drop(guard);
    if let Err(error) = result {
        if error.to_string().starts_with("Merge blocked:") {
            return Err(conflict(error.to_string()));
        }
        update(&app, &task.id, |record| {
            record.state = MergeState::CheckFailed;
            record.error = Some(error.to_string());
        })?;
    }
    if app
        .task(&task.id)?
        .merge
        .as_ref()
        .is_some_and(|r| r.cancel_requested)
    {
        update(&app, &task.id, |record| {
            record.cancel_requested = false;
            record.queued = false;
            record.auto_stopped = true;
            if record.stage == "settle" {
                record.state = MergeState::Merged;
                record.stage = "merged".into();
            }
            if record.state != MergeState::Merged {
                record.stage = "cancelled".into();
                record.messages.push("Merge cancelled".into());
            }
        })?;
        let record = app.task(&task.id)?.merge.unwrap();
        if record.state == MergeState::Merged {
            app.flush_store_durable().await?;
        }
        return Ok(Json(record));
    }
    let record = app.task(&task.id)?.merge.unwrap();
    if record.stage == "settle" && record.state == MergeState::Running {
        let result = super::tasks::settle(
            State(app.clone()),
            UrlPath(task.id.clone()),
            Json(super::tasks::Settle {
                settled: true,
                force: false,
            }),
        )
        .await;
        let result = result.map_err(|error| match error {
            super::tasks::SettleError::Api(error) => error.1,
            super::tasks::SettleError::Uncommitted { task, count } => {
                format!("{} has {count} uncommitted files", name_for_id(&app, &task))
            }
        });
        // Settle archives last, so a settled task after an error means only archiving failed.
        let settled = result.is_err() && app.task(&task.id).is_ok_and(|task| task.settled);
        update(&app, &task.id, |record| {
            record.state = MergeState::Merged;
            record.stage = "settle".into();
            // Settlement may already have archived the task, beyond queue removal.
            record.queued = false;
            record.position = None;
            record.ready_at = None;
            match result {
                Ok(_) => record.messages.push("settle: workspace settled".into()),
                Err(error) if settled => {
                    record.error = Some(format!("merged and settled; archiving failed: {error}"));
                    record.messages.push(format!(
                        "settle: workspace settled; archiving failed: {error}"
                    ));
                }
                Err(error) => {
                    record.error = Some(format!("merged, but settlement failed: {error}"));
                    record.messages.push(format!("settle: {error}"));
                }
            }
        })?;
    }
    let record = app.task(&task.id)?.merge.unwrap();
    if record.state == MergeState::Merged {
        app.flush_store_durable().await?;
    }
    Ok(Json(record))
}

/// Passed review rounds that do not cover `tip`, the exact head about to land.
/// A head other than the pinned one is judged by the review pin rules, so
/// Treadle's own base integration lands and a later task commit waits for a
/// new round instead of waiting for the metadata tick to notice.
async fn pin_blockers(app: &Shared, task: &TaskRecord, tip: &str) -> Vec<String> {
    let short = |sha: &str| sha.get(..7).unwrap_or(sha).to_owned();
    let landed = rounds::landed_members(app, task).await.unwrap_or_default();
    let uncovered = |app: &App| -> Vec<String> {
        members(app, task)
            .iter()
            .filter(|member| {
                member.review_of.is_none()
                    && member.merge_of.is_none()
                    && app.review_enabled(member)
                    && !landed.contains(&member.id)
            })
            .filter_map(|member| member.review.clone())
            .filter(|round| round.state == crate::review::ReviewState::Passed)
            .filter_map(|round| {
                let pin = round.pin.head.clone()?;
                let moved = round.pin.moved_to.as_deref() == Some(tip) && !round.pin.stale;
                (pin != tip && !moved).then_some(pin)
            })
            .collect()
    };
    if uncovered(app).is_empty() {
        return Vec::new();
    }
    super::review::pin::refresh(app).await;
    uncovered(app)
        .into_iter()
        .map(|pin| format!("review is for {}; branch is at {}", short(&pin), short(tip)))
        .collect()
}

async fn land(
    app: &Shared,
    task: &TaskRecord,
    config: &merge::Config,
    settle: bool,
    tested: Option<train::Proof>,
) -> Result<()> {
    let base = base(app, task)?;
    let path = task.worktree.as_deref().unwrap();
    if no_commits(app, task).await? {
        update(app, &task.id, |record| {
            record.state = MergeState::Queued;
            record.stage = "waiting".into();
            record.reason = Some("No work yet".into());
            record.error = Some("No work yet".into());
            record.auto_stopped = true;
        })?;
        return Ok(());
    }
    stage(app, &task.id, "refuse", "ready; worktrees are clean".into())?;
    for retry in 0..=1 {
        let gate = app.merge_gate.lock().await;
        let sha = git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?;
        if !merge_base(app, task, &base, &sha).await? {
            return Ok(());
        }
        let tree = merge::tree(path).await?;
        let commands = merge::commands(path, &base, config, false).await?;
        let speculative = tested.as_ref().filter(|proof| {
            proof.report.reusable
                && proof.report.tree == tree
                && commands
                    .iter()
                    .all(|command| proof.commands.contains(command))
        });
        let proven = speculative
            .map(|proof| proof.report.clone())
            .or_else(|| merge::proof(&app.store.lock().unwrap().checks, &tree, &commands));
        drop(gate);
        let report = if let Some(report) = proven {
            report
        } else {
            if !commands.is_empty() {
                stage(
                    app,
                    &task.id,
                    "check",
                    format!("run {} applicable checks", commands.len()),
                )?;
            }
            check_locked(
                app,
                task,
                config,
                &commands,
                crate::workspace_status::CheckKind::Landing,
            )
            .await?
        };
        let _gate = app.merge_gate.lock().await;
        if speculative.is_some() {
            let mut store = app.store.lock().unwrap();
            store.checks.push(report.clone());
            if let Some(task) = store.tasks.iter_mut().find(|member| member.id == task.id) {
                task.check = Some(report.clone());
            }
            app.persist(&store);
            drop(store);
            super::archive::bound_checks(app, &task.id);
        }
        update(app, &task.id, |record| {
            record.log = std::path::Path::new(&report.log)
                .exists()
                .then(|| report.log.clone())
        })?;
        if app
            .task(&task.id)
            .is_ok_and(|task| task.merge.is_some_and(|r| r.cancel_requested))
        {
            update(app, &task.id, |record| record.state = MergeState::Queued)?;
            return Ok(());
        }
        if !report.passed() {
            drop(_gate);
            if main_check::stop(app, task, &sha, config, &report).await? {
                return Ok(());
            }
            let tail = report
                .entries
                .iter()
                .filter(|entry| !entry.passed)
                .map(|entry| format!("{}\n{}", entry.command, entry.tail))
                .collect::<Vec<_>>()
                .join("\n");
            if task.merge.as_ref().is_some_and(|record| record.automatic) {
                queue::hold(app, &task.id, MergeState::CheckFailed, &tail)?;
            } else {
                resolve(
                    app,
                    task,
                    &base,
                    MergeState::CheckFailed,
                    &tail,
                    true,
                    Some(&sha),
                )
                .await?;
            }
            return Ok(());
        }
        ensure!(
            report.reusable && report.tree == tree && tree == merge::tree(path).await?,
            "task worktree changed during checks"
        );
        let current =
            git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")]).await?;
        if current != sha {
            ensure!(retry == 0, "base moved twice; queue the task again");
            stage(
                app,
                &task.id,
                "redo",
                "base moved during checks; retry once".into(),
            )?;
            continue;
        }
        let tip = git::head_sha(path).await?;
        let mut refused = pin_blockers(app, task, &tip).await;
        refused.extend(blockers(app, task, true).await?);
        ensure!(refused.is_empty(), "Merge blocked:\n{}", refused.join("\n"));
        stage(app, &task.id, "land", report.result)?;
        let message = format!("Merge {}: {}", name(&task), task.title);
        let commit = if let Some(checkout) = checkout(app, &base).await? {
            let merging = git::run_git(
                &checkout,
                &[
                    "-c",
                    "core.hooksPath=/dev/null",
                    "merge",
                    "--no-ff",
                    "--no-commit",
                    &tip,
                ],
            )
            .await;
            if let Err(error) = merging {
                if git::run_git(&checkout, &["rev-parse", "--verify", "MERGE_HEAD"])
                    .await
                    .is_ok()
                {
                    git::run_git(&checkout, &["merge", "--abort"]).await?;
                }
                if retry == 0 && git::head_sha(&checkout).await? != sha {
                    continue;
                }
                return Err(error);
            }
            let actual = git::run_git(&checkout, &["write-tree"]).await?;
            if actual != tree
                || git::head_sha(&checkout).await? != sha
                || git::local_branch(&checkout).as_deref() != Some(&base)
            {
                let _ = git::run_git(&checkout, &["merge", "--abort"]).await;
                ensure!(retry == 0, "base moved twice; queue the task again");
                stage(
                    app,
                    &task.id,
                    "redo",
                    "base moved before landing; retry once".into(),
                )?;
                continue;
            }
            if let Err(error) = git::run_git(
                &checkout,
                &["-c", "core.hooksPath=/dev/null", "commit", "-m", &message],
            )
            .await
            {
                git::run_git(&checkout, &["merge", "--abort"]).await?;
                return Err(error);
            }
            git::head_sha(&checkout).await?
        } else {
            let commit = git::run_git(
                &app.repo,
                &["commit-tree", &tree, "-p", &sha, "-p", &tip, "-m", &message],
            )
            .await?;
            if let Err(error) = git::run_git(
                &app.repo,
                &["update-ref", &format!("refs/heads/{base}"), &commit, &sha],
            )
            .await
            {
                if retry == 0
                    && git::run_git(&app.repo, &["rev-parse", &format!("refs/heads/{base}")])
                        .await?
                        != sha
                {
                    continue;
                }
                return Err(error);
            }
            commit
        };
        update(app, &task.id, |record| {
            record.state = if settle {
                MergeState::Running
            } else {
                MergeState::Merged
            };
            record.stage = if settle { "settle" } else { "merged" }.into();
            record.commit = Some(commit.clone());
            record.at = Some(now_ms());
            record.error = None;
            record.messages.push(format!("merged: {commit}"));
        })?;
        app.flush_store_durable()
            .await
            .map_err(|error| anyhow::anyhow!(error.1))?;
        if let Err(error) = super::memory::merged(app, &task.id) {
            // The merge already landed. The next memory sync retries retirement.
            eprintln!("treadle: memory promotion retirement: {error}");
        }
        let _ = rounds::landed_members(app, task).await;
        return Ok(());
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{TestDir, git_workspace};
    use super::*;
    use crate::config::SettleCleanup;
    use crate::merge::{Checks, Entry};
    use std::path::Path;
    use std::time::Duration;

    fn configure(app: &App, check: Option<Checks>) {
        let mut config = app.reload_config();
        config.merge.check = check;
        config.settle_cleanup = SettleCleanup::Keep;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
    }

    async fn commit(path: &Path, file: &str, text: &str) {
        if let Some(parent) = path.join(file).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path.join(file), text).unwrap();
        git::run_git(path, &["add", file]).await.unwrap();
        git::run_git(path, &["commit", "--quiet", "-m", file])
            .await
            .unwrap();
    }

    async fn run(app: &Shared, settle: bool) -> Record {
        merge_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Request {
                settle,
                when_ready: false,
            }),
        )
        .await
        .unwrap()
        .0
    }

    #[tokio::test]
    async fn clean_lands_no_ff_records_commit_time_and_settles_only_on_request() {
        for settle in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            configure(&app, None);
            let base = git::head_sha(&dir.0).await.unwrap();
            let tip = git::head_sha(app.task("t1").unwrap().worktree.as_deref().unwrap())
                .await
                .unwrap();
            let result = run(&app, settle).await;
            assert_eq!(result.state, MergeState::Merged);
            assert!(result.at.is_some());
            let sha = result.commit.unwrap();
            assert_eq!(git::head_sha(&dir.0).await.unwrap(), sha);
            assert_eq!(
                git::run_git(&dir.0, &["show", "-s", "--format=%s", &sha])
                    .await
                    .unwrap(),
                "Merge t1: Workspace"
            );
            assert_eq!(
                git::run_git(&dir.0, &["show", "-s", "--format=%P", &sha])
                    .await
                    .unwrap(),
                format!("{base} {tip}")
            );
            assert!(
                result
                    .messages
                    .iter()
                    .any(|line| line.contains("not verified"))
            );
            assert_eq!(app.task("t1").unwrap().settled, settle);
            assert_eq!(
                serde_json::to_value(app.view(&app.task("t1").unwrap())).unwrap()["merge"]["state"],
                "merged"
            );
        }
    }

    #[tokio::test]
    async fn a_recovered_check_lands_with_a_flaky_warning_and_two_failures_open_one_repair() {
        for recovers in [true, false] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            app.merge_resolving.lock().unwrap().insert("t1".into());
            let command = format!(
                "if test ! -e new.txt; then exit 0; fi; echo run >> .treadle/runs; if {} && test -f .treadle/failed; then exit 0; fi; touch .treadle/failed; echo 'test fixture::under_load ... FAILED'; exit 1",
                if recovers { "true" } else { "false" }
            );
            configure(&app, Some(Checks::Command(command)));
            let result = run(&app, false).await;
            let task = app.task("t1").unwrap();
            let path = task.worktree.as_deref().unwrap();
            assert_eq!(
                std::fs::read_to_string(path.join(".treadle/runs"))
                    .unwrap()
                    .lines()
                    .count(),
                2
            );
            assert_eq!(
                result.state,
                if recovers {
                    MergeState::Merged
                } else {
                    MergeState::CheckFailed
                }
            );
            assert_eq!(
                task.steps
                    .iter()
                    .filter(|step| step.title == "Fix checks")
                    .count(),
                usize::from(!recovers)
            );
            if recovers {
                assert!(
                    task.warnings
                        .iter()
                        .any(|line| line == "flaky: fixture::under_load")
                );
                assert!(
                    std::fs::read_to_string(result.log.unwrap())
                        .unwrap()
                        .contains("flaky: fixture::under_load")
                );
            } else {
                assert!(task.warnings.iter().all(|line| !line.starts_with("flaky:")));
            }
        }
    }

    #[tokio::test]
    async fn waiting_checks_reload_parallel_limits_from_project_config() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.checks.max_parallel = 2;
        config.write_atomic(&app.config_file).unwrap();
        let running = check_slot(&app, "running", crate::workspace_status::CheckKind::Worker)
            .await
            .unwrap();
        let spare = check_slot(&app, "spare", crate::workspace_status::CheckKind::Worker)
            .await
            .unwrap();
        let mut waiters = Vec::new();
        for id in ["first", "second"] {
            let waiting_app = app.clone();
            waiters.push(tokio::spawn(async move {
                check_slot(&waiting_app, id, crate::workspace_status::CheckKind::Worker)
                    .await
                    .unwrap()
            }));
            crate::test_wait::timeout(async {
                while slot_pool(&app).status().unwrap().waiting != waiters.len() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        let positions = slot_pool(&app).status().unwrap().positions;
        config.checks.max_parallel = 1;
        config.write_atomic(&app.config_file).unwrap();
        drop(spare);
        let mut first = waiters.remove(0);
        assert!(
            // test-wait: timeout path; the first waiter must still be blocked.
            tokio::time::timeout(Duration::from_millis(250), &mut first)
                .await
                .is_err()
        );
        let status = slot_pool(&app).status().unwrap();
        assert_eq!(status.running, 1);
        assert_eq!(status.positions, positions);

        config.checks.max_parallel = 2;
        config.write_atomic(&app.config_file).unwrap();
        let first = crate::test_wait::timeout(first).await.unwrap().unwrap();
        assert_eq!(slot_pool(&app).status().unwrap().running, 2);
        assert_eq!(slot_pool(&app).status().unwrap().waiting, 1);
        drop(running);
        drop(first);
        drop(
            crate::test_wait::timeout(waiters.remove(0))
                .await
                .unwrap()
                .unwrap(),
        );
    }

    #[tokio::test]
    async fn a_landing_check_uses_current_queue_priority_even_with_an_older_task_snapshot() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.checks.max_parallel = 1;
        config.write_atomic(&app.config_file).unwrap();
        let stale = app.task("t1").unwrap();
        let holder = check_slot(&app, "holder", crate::workspace_status::CheckKind::Worker)
            .await
            .unwrap();
        let waiting_app = app.clone();
        let waiting = tokio::spawn(async move {
            check_slot(
                &waiting_app,
                "normal",
                crate::workspace_status::CheckKind::Worker,
            )
            .await
            .unwrap()
        });
        crate::test_wait::timeout(async {
            while slot_pool(&app).status().unwrap().waiting != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        update(&app, "t1", |record| record.state = MergeState::Running).unwrap();
        let landing_app = app.clone();
        let landing = tokio::spawn(async move {
            check_locked(
                &landing_app,
                &stale,
                &config.merge,
                &["true".into()],
                crate::workspace_status::CheckKind::Landing,
            )
            .await
            .unwrap()
        });
        crate::test_wait::timeout(async {
            while slot_pool(&app).status().unwrap().waiting != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let status = slot_pool(&app).status().unwrap();
        assert!(status.positions[0].0.ends_with("#t1"));
        assert_eq!(
            app.view(&app.task("t1").unwrap()).workspace_status.name,
            "Waiting for a check slot"
        );
        drop(holder);
        assert!(landing.await.unwrap().passed());
        drop(waiting.await.unwrap());
    }

    #[tokio::test]
    async fn refusal_lists_all_blockers_and_changes_nothing() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(&app, None);
        app.with_task("t1", |task| {
            task.add_step("Still working".into(), None);
            Ok(())
        })
        .unwrap();
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        std::fs::write(dir.0.join("file.txt"), "dirty base").unwrap();
        let task = app.task("t1").unwrap();
        let path = task.worktree.unwrap();
        std::fs::write(path.join("new.txt"), "dirty branch").unwrap();
        let head = git::head_sha(&dir.0).await.unwrap();
        let result = merge_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Request::default()),
        )
        .await
        .err()
        .unwrap();
        for text in [
            "open steps",
            "review has not passed",
            "uncommitted changes",
            "Default has uncommitted changes: file.txt",
        ] {
            assert!(result.1.contains(text), "{}", result.1);
        }
        assert!(app.task("t1").unwrap().merge.is_none());
        assert_eq!(git::head_sha(&dir.0).await.unwrap(), head);
        assert_eq!(
            std::fs::read_to_string(path.join("new.txt")).unwrap(),
            "dirty branch"
        );
    }

    #[tokio::test]
    async fn default_edits_wait_for_landing_but_not_review_prep() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        std::fs::write(dir.0.join("file.txt"), "dirty base").unwrap();
        assert!(prepare::before_review(&app, "t1").await.unwrap());
        let landing = blockers(&app, &app.task("t1").unwrap(), false)
            .await
            .unwrap();
        assert!(
            landing.contains(&"Default has uncommitted changes: file.txt".into()),
            "{landing:?}"
        );
    }

    #[tokio::test]
    async fn base_checkout_blocker_names_five_files_and_the_default_workspace() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let status = " M docs/decisions.md\nM  pnpm-lock.yaml\nR  old.rs -> new.rs\n M \"a b.txt\"\nD  gone.txt\n M six.txt\n M seven.txt\n";
        assert_eq!(
            base_checkout_blocker(&app, &app.repo, " M docs/decisions.md\nM  pnpm-lock.yaml\n"),
            "Default has uncommitted changes: docs/decisions.md, pnpm-lock.yaml"
        );
        assert_eq!(
            base_checkout_blocker(&app, &app.repo, status),
            "Default has uncommitted changes: docs/decisions.md, pnpm-lock.yaml, new.rs, a b.txt, gone.txt and 2 more"
        );
        let other = app.task("t1").unwrap().worktree.unwrap();
        assert_eq!(
            base_checkout_blocker(&app, &other, " M file.txt\n"),
            "base checkout has tracked changes: file.txt"
        );
    }

    #[tokio::test]
    async fn conflicts_abort_only_task_merge_and_record_files_in_merge_step() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(&app, None);
        let original_base = app.task("t1").unwrap().base_sha;
        let path = app.task("t1").unwrap().worktree.unwrap();
        let tip = git::head_sha(&path).await.unwrap();
        commit(&dir.0, "file.txt", "main changed\n").await;
        let base = git::head_sha(&dir.0).await.unwrap();
        let result = run(&app, false).await;
        assert_eq!(result.state, MergeState::Conflicts);
        assert_eq!(git::head_sha(&dir.0).await.unwrap(), base);
        assert_eq!(git::head_sha(&path).await.unwrap(), tip);
        assert_eq!(app.task("t1").unwrap().base_sha, original_base);
        assert_eq!(git::uncommitted_files(&path).await.unwrap(), 0);
        assert!(
            git::run_git(&path, &["rev-parse", "--verify", "MERGE_HEAD"])
                .await
                .is_err()
        );
        let step = app.task("t1").unwrap().steps.pop().unwrap();
        assert_eq!(step.kind, StepKind::Merge);
        assert!(step.note.unwrap().contains("file.txt"));
    }

    #[tokio::test]
    async fn check_pty_streams_both_commands_to_the_tab_and_log_and_keeps_the_result() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let config = merge::Config {
            check: Some(Checks::Command("true".into())),
            ..Default::default()
        };
        let commands = [
            "test -t 1 && printf 'first output\\n'".into(),
            "printf '\\033[31msecond output\\033[0m\\n' >&2".into(),
        ];
        let report = check(&app, &task, &config, &commands).await.unwrap();
        assert!(report.passed() && report.reusable);
        let shells = app.shell_views("t1");
        assert_eq!(shells.len(), 1);
        assert_eq!(shells[0].title, "Check");
        assert_eq!(shells[0].check.as_ref().unwrap().passed, Some(true));
        assert!(!shells[0].running);
        let term = app.shell_term(&shells[0].id).unwrap();
        let screen = term.tail(100).join("\n");
        assert!(screen.contains("second output"), "{screen}");
        let log = std::fs::read_to_string(&report.log).unwrap();
        for text in ["first output", "second output", "(1 of 2)", "(2 of 2)"] {
            assert!(log.contains(text), "{log}");
        }
        let failed = check(
            &app,
            &task,
            &config,
            &["printf '\\033[%smfailure text\\033[m\\n' 31; exit 1".into()],
        )
        .await
        .unwrap();
        assert_eq!(app.shell_views("t1")[0].id, shells[0].id);
        assert!(!failed.entries[0].tail.contains('\u{1b}'));
        assert!(!failed.entries[0].tail.contains("[31m"));
        assert_eq!(
            app.shell_views("t1")[0].check.as_ref().unwrap().passed,
            Some(false)
        );
    }

    #[tokio::test]
    async fn check_input_is_read_only_close_hides_it_and_control_c_stops_without_retry() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let running = app.clone();
        let checking = tokio::spawn(async move {
            let config = merge::Config {
                check: Some(Checks::Command("true".into())),
                ..Default::default()
            };
            check(
                &running,
                &task,
                &config,
                &["printf 'watch me\\n'; sleep 30".into()],
            )
            .await
            .unwrap()
        });
        let shell = crate::test_wait::timeout(async {
            loop {
                if let Some(shell) = app.shell_views("t1").into_iter().next() {
                    if app
                        .shell_term(&shell.id)
                        .unwrap()
                        .tail(30)
                        .join("\n")
                        .contains("watch me")
                    {
                        break shell;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let term = app.shell_term(&shell.id).unwrap();
        let status = app.view(&app.task("t1").unwrap()).workspace_status;
        assert!(
            status.name.starts_with("Checking · printf 'watch me"),
            "{}",
            status.name
        );
        assert!(status.name.contains("(1 of 1)"));
        assert_eq!(app.state_view().tasks[0].workspace_status, status);
        term.write(b"touch injected\n").unwrap();
        let _ = super::super::shells::delete_shell(State(app.clone()), UrlPath(shell.id.clone()))
            .await
            .unwrap();
        assert!(app.shell_views("t1").is_empty());
        assert!(term.exit_code().is_none());
        term.write(b"\x03").unwrap();
        let report = crate::test_wait::timeout(checking).await.unwrap().unwrap();
        assert!(!report.passed());
        assert!(report.entries[0].tail.contains("Stopped by the user"));
        assert!(
            !std::fs::read_to_string(report.log)
                .unwrap()
                .contains("retrying failed check once")
        );
        assert!(!shell.cwd.join("injected").exists());
        super::super::shells::checkpoint(&app).await;
        assert!(super::super::shells::load(&app.dot).unwrap().live.is_empty());
    }

    #[tokio::test]
    async fn stopped_merge_holds_for_retry_and_interrupted_checks_are_never_restored() {
        for stop in [true, false] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            configure(
                &app,
                Some(Checks::Command("echo running-check; sleep 30".into())),
            );
            let running = app.clone();
            let checking = tokio::spawn(async move { run(&running, false).await });
            let shell = crate::test_wait::timeout(async {
                loop {
                    if let Some(shell) = app
                        .shell_views("t1")
                        .into_iter()
                        .find(|shell| shell.check.is_some())
                    {
                        break shell;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let term = app.shell_term(&shell.id).unwrap();
            if stop {
                term.write(b"\x03").unwrap();
                let result = crate::test_wait::timeout(checking).await.unwrap().unwrap();
                assert!(result.held);
                assert_eq!(result.state, MergeState::CheckFailed);
                assert!(result.error.unwrap().contains("Stopped by the user"));
                assert!(result.resolve_step.is_none());
            } else {
                checking.abort();
                assert!(checking.await.unwrap_err().is_cancelled());
                let result = app.task("t1").unwrap().merge.unwrap();
                assert_eq!(result.error.as_deref(), Some("Interrupted by a restart"));
                assert!(
                    std::fs::read_to_string(result.log.unwrap())
                        .unwrap()
                        .contains("Interrupted by a restart")
                );
            }
            super::super::shells::checkpoint(&app).await;
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(app.dot.join("shells.json")).unwrap())
                    .unwrap();
            assert_eq!(saved, serde_json::json!({"version":1, "records":[]}));
            term.kill_and_wait().await;
            let admission = slot_pool(&app).close_admission().unwrap().unwrap();
            crate::test_wait::timeout(async {
                while admission.try_ready().unwrap().is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            drop(admission);
        }
        let dir = TestDir::new();
        std::fs::create_dir_all(dir.0.join("checks-running")).unwrap();
        std::fs::create_dir_all(dir.0.join("merges")).unwrap();
        std::fs::write(dir.0.join("merges/interrupted.log"), "$ sleep 30\n").unwrap();
        std::fs::write(dir.0.join("checks-running/t1"), "interrupted.log").unwrap();
        super::super::shells::load(&dir.0);
        assert!(
            std::fs::read_to_string(dir.0.join("merges/interrupted.log"))
                .unwrap()
                .contains("Interrupted by a restart")
        );
        assert!(!dir.0.join("checks-running/t1").exists());
    }

    #[tokio::test]
    async fn check_failure_logs_tail_and_leaves_base_untouched() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(
            &app,
            Some(Checks::Command(
                "test ! -e new.txt || { echo semantic-failure; exit 1; }".into(),
            )),
        );
        let base = git::head_sha(&dir.0).await.unwrap();
        let result = run(&app, false).await;
        assert_eq!(result.state, MergeState::CheckFailed);
        assert!(
            std::fs::read_to_string(result.log.unwrap())
                .unwrap()
                .contains("semantic-failure")
        );
        assert!(
            app.task("t1")
                .unwrap()
                .steps
                .last()
                .unwrap()
                .note
                .as_deref()
                .unwrap()
                .contains("semantic-failure")
        );
        assert_eq!(git::head_sha(&dir.0).await.unwrap(), base);
    }

    #[tokio::test]
    async fn slow_checks_serialize_without_blocking_tell_or_the_task_lock() {
        use crate::daemon::tell::{self, DeliveryState};
        use crate::pty::{Spawn, Terminal};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        configure(&app, Some(Checks::Command(
            "mkdir .treadle/check-active || exit 1; trap 'rmdir .treadle/check-active' EXIT; echo run >> .treadle/check-runs; while [ ! -e .treadle/release-check ]; do sleep 0.02; done".into()
        )));
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/usr/bin/python3",
                args: &[
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data/message_agent.py")
                        .display()
                        .to_string(),
                    "codex".into(),
                    "idle".into(),
                    path.join(".treadle/messages").display().to_string(),
                ],
                cwd: &path,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 160,
                rows: 40,
            },
            |_| {},
        )
        .unwrap();
        app.with_task("t1", |task| {
            task.agent = Some(crate::model::Agent::Codex);
            Ok(())
        })
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.read_screen(0, 0).bracketed_paste {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let checking = |app: Shared, focused| {
            tokio::spawn(async move {
                check_task_response(
                    State(app),
                    UrlPath("t1".into()),
                    Json(CheckRequest {
                        focused,
                        ..CheckRequest::default()
                    }),
                )
                .await
                .unwrap()
                .0
                .report
                .unwrap()
            })
        };
        let first = checking(app.clone(), false);
        crate::test_wait::timeout(async {
            while !path.join(".treadle/check-runs").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // A focused check runs even after a pass of the same tree, so it shows the wait.
        let second = checking(app.clone(), true);
        let lock_available = app.lifecycle("t1").try_lock_owned().is_ok();
        let Json(delivery) = tell::tell(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(tell::Request {
                sender: None,
                text: "Continue while the check runs".into(),
                now: false,
                timeout: crate::test_wait::LIMIT.as_secs(),
            }),
        )
        .await;
        assert!(
            !first.is_finished(),
            "check remains active throughout delivery"
        );
        std::fs::write(path.join(".treadle/release-check"), "release").unwrap();
        let (one, two) =
            crate::test_wait::timeout(async { (first.await.unwrap(), second.await.unwrap()) })
                .await
                .unwrap();
        term.kill_and_wait().await;
        assert!(
            lock_available,
            "check must not take the task lifecycle lock"
        );
        assert_eq!(delivery.state, DeliveryState::Delivered, "{delivery:?}");
        assert!(one.passed() && two.passed(), "checks cannot overlap");
        assert_eq!(
            std::fs::read_to_string(path.join(".treadle/check-runs"))
                .unwrap()
                .lines()
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn recorded_tree_skips_checks_but_moved_base_runs_again() {
        for moved in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            configure(
                &app,
                Some(Checks::Command("echo ran >> .treadle/runs".into())),
            );
            let response = check_task_response(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(CheckRequest::default()),
            )
            .await
            .unwrap()
            .0;
            assert!(response.report.unwrap().reusable);
            if moved {
                commit(&dir.0, "base.txt", "new base\n").await;
            }
            let result = run(&app, false).await;
            assert_eq!(result.state, MergeState::Merged);
            let path = app.task("t1").unwrap().worktree.unwrap();
            let runs = std::fs::read_to_string(path.join(".treadle/runs")).unwrap();
            assert_eq!(runs.lines().count(), if moved { 2 } else { 1 });
            assert_eq!(
                result
                    .messages
                    .iter()
                    .any(|line| line.starts_with("check:")),
                moved
            );
        }
    }

    #[tokio::test]
    async fn scoped_list_all_and_docs_only_skip_suites() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(
            &app,
            Some(Checks::Scoped(vec![
                Entry {
                    paths: vec!["src/**".into(), "tests/**".into(), "Cargo.*".into()],
                    run: "echo rust".into(),
                    focused: None,
                },
                Entry {
                    paths: vec!["app/**".into(), "src/**".into()],
                    run: "echo app".into(),
                    focused: None,
                },
            ])),
        );
        let list = check_task_response(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(CheckRequest {
                all: false,
                list: true,
                focused: false,
            }),
        )
        .await
        .unwrap()
        .0;
        assert!(list.commands.is_empty() && list.report.is_none());
        let all = check_task_response(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(CheckRequest {
                all: true,
                list: true,
                focused: false,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(all.commands, vec!["echo rust", "echo app"]);
        assert!(app.store.lock().unwrap().checks.is_empty());
        let path = app.task("t1").unwrap().worktree.unwrap();
        commit(&path, "src/new.rs", "// source\n").await;
        let selected = check_task_response(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(CheckRequest {
                all: false,
                list: true,
                focused: false,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(selected.commands, vec!["echo rust", "echo app"]);
        let config = app.reload_config().merge;
        assert_eq!(
            config.select(&["Cargo.toml"], false).unwrap(),
            vec!["echo rust"]
        );
        assert!(config.select(&["docs/guide.md"], false).unwrap().is_empty());
    }

    #[tokio::test]
    async fn moved_base_during_check_is_redone_once() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let command = format!(
            "if [ ! -e .treadle/moved ]; then touch .treadle/moved; git -C '{}' commit --quiet --allow-empty -m moved; fi; echo run >> .treadle/runs",
            dir.0.display()
        );
        configure(&app, Some(Checks::Command(command)));
        let result = run(&app, false).await;
        assert_eq!(result.state, MergeState::Merged);
        assert!(result.messages.iter().any(|line| line.starts_with("redo:")));
        // An empty base commit changes no tree, so its existing proof remains valid.
        let path = app.task("t1").unwrap().worktree.unwrap();
        assert_eq!(
            std::fs::read_to_string(path.join(".treadle/runs"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::merge::Checks;

    #[tokio::test]
    async fn base_ref_landing_keeps_other_checkout_unchanged_and_records_tested_tree() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.base_branch = Some("main".into());
            Ok(())
        })
        .unwrap();
        let path = app.task("t1").unwrap().worktree.unwrap();
        let checked = merge::tree(&path).await.unwrap();
        git::run_git(&app.repo, &["switch", "-c", "other"])
            .await
            .unwrap();
        let other = git::head_sha(&app.repo).await.unwrap();
        let Json(record) = merge_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Request::default()),
        )
        .await
        .unwrap();
        assert_eq!(record.state, MergeState::Merged);
        assert_eq!(git::head_sha(&app.repo).await.unwrap(), other);
        assert_eq!(git::local_branch(&app.repo).as_deref(), Some("other"));
        assert_eq!(
            git::run_git(&app.repo, &["rev-parse", "main^{tree}"])
                .await
                .unwrap(),
            checked
        );
        assert_eq!(
            git::run_git(&app.repo, &["rev-parse", "main"])
                .await
                .unwrap(),
            record.commit.unwrap()
        );
    }

    #[tokio::test]
    async fn failed_landing_commit_aborts_main_checkout() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let before = git::head_sha(&app.repo).await.unwrap();
        git::run_git(&app.repo, &["config", "commit.gpgsign", "true"])
            .await
            .unwrap();
        git::run_git(&app.repo, &["config", "gpg.program", "/does-not-exist"])
            .await
            .unwrap();
        let Json(record) = merge_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Request::default()),
        )
        .await
        .unwrap();
        assert_eq!(record.state, MergeState::CheckFailed);
        assert_eq!(git::head_sha(&app.repo).await.unwrap(), before);
        assert_eq!(git::uncommitted_files(&app.repo).await.unwrap(), 0);
        assert!(
            git::run_git(&app.repo, &["rev-parse", "--verify", "MERGE_HEAD"])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn dirty_check_cannot_prove_committed_tree_and_timeout_is_logged_without_retry() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let task = app.task("t1").unwrap();
        let path = task.worktree.as_deref().unwrap();
        std::fs::write(path.join("file.txt"), "uncommitted\n").unwrap();
        let config = merge::Config {
            check: Some(Checks::Command("true".into())),
            ..Default::default()
        };
        let report = check(&app, &task, &config, &["true".into()]).await.unwrap();
        assert!(report.passed() && !report.reusable);
        assert!(
            merge::proof(
                &[report],
                &merge::tree(path).await.unwrap(),
                &["true".into()]
            )
            .is_none()
        );
        let config = merge::Config {
            check_timeout: 1,
            ..config
        };
        let report = check(&app, &task, &config, &["sleep 30".into()])
            .await
            .unwrap();
        assert!(!report.passed());
        assert!(report.entries[0].tail.contains("timed out"));
        let log = std::fs::read_to_string(&report.log).unwrap();
        assert_eq!(log.matches("$ sleep 30  (1 of 1)").count(), 1, "{log}");
        assert!(!log.contains("retrying failed check once"), "{log}");
    }

    #[tokio::test]
    async fn guests_resolve_to_the_owner_and_busy_guests_block_landing() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.label = Some("home-page".into());
            Ok(())
        })
        .unwrap();
        let owner = app.task("t1").unwrap();
        let mut guest = owner.clone();
        guest.id = "t2".into();
        guest.label = Some("report-pages".into());
        guest.workspace = Some("t1".into());
        guest.add_step("Guest work".into(), None);
        app.store.lock().unwrap().tasks.push(guest);
        let error = merge_task(
            State(app.clone()),
            UrlPath("t2".into()),
            Json(Request::default()),
        )
        .await
        .err()
        .unwrap();
        assert!(error.1.contains("home-page has open steps"));
        app.with_task("t2", |task| {
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let live = crate::daemon::test_support::test_terminal().await;
        app.with_task("t2", |task| {
            task.agent = Some(crate::model::Agent::Codex);
            Ok(())
        })
        .unwrap();
        app.terms.lock().unwrap().insert("t2".into(), live.clone());
        app.agent_states.lock().unwrap().insert(
            "t2".into(),
            crate::monitor::HookState::new(crate::model::AgentState::Working, now_ms()),
        );
        let error = merge_task(
            State(app.clone()),
            UrlPath("t2".into()),
            Json(Request::default()),
        )
        .await
        .err()
        .unwrap();
        assert!(error.1.contains("home-page is working"), "{}", error.1);
        live.kill_and_wait().await;
        let Json(record) = merge_task(
            State(app.clone()),
            UrlPath("t2".into()),
            Json(Request::default()),
        )
        .await
        .unwrap();
        assert_eq!(record.state, MergeState::Merged);
        assert_eq!(
            git::run_git(&app.repo, &["log", "-1", "--format=%s"])
                .await
                .unwrap(),
            "Merge home-page: Workspace"
        );
    }
}
