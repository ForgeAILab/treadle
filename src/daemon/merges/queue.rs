use super::*;
use crate::client::Client;
use crate::merge::QueueItem;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub(super) const WAITING_TO_START: &str = "Waiting for the task to start";

pub(super) fn item_error(app: &App, task: &TaskRecord, error: &anyhow::Error) -> Result<()> {
    let message = format!("{error:#}");
    let current = app.task(&task.id).map_err(|error| anyhow::anyhow!(error.1))?;
    if current.merge.as_ref().is_some_and(|record| {
        record.error.as_deref() == Some(message.as_str())
            && record.blockers.as_slice() == [message.as_str()]
            && record.reason.as_deref() == Some("Workspace not ready")
            && record.stage == "waiting"
            && record.state != MergeState::Running
            && record.ready_at.is_none()
            && record.position.is_none()
    }) {
        return Ok(());
    }
    update(app, &task.id, |record| {
        record.error = Some(message.clone());
        record.blockers = vec![message];
        record.blockers_at = Some(now_ms());
        record.reason = Some("Workspace not ready".into());
        record.stage = "waiting".into();
        if record.state == MergeState::Running {
            record.state = MergeState::Queued;
        }
        record.ready_at = None;
        record.position = None;
    })?;
    Ok(())
}

#[derive(Default, Deserialize, Serialize)]
pub struct Enqueue {
    pub tasks: Vec<String>,
    #[serde(default)]
    pub settle: bool,
    #[serde(default)]
    pub when_ready: bool,
}

#[derive(Deserialize, Serialize)]
pub struct Item {
    pub workspace_status: crate::workspace_status::WorkspaceStatus,
    pub merge_status: crate::workspace_status::MergeStatus,
    pub task: String,
    #[serde(default)]
    pub position: Option<usize>,
    pub merge: Record,
    pub blockers: Vec<String>,
    pub predicted_conflicts: Vec<String>,
}

#[derive(Deserialize, Serialize)]
pub struct Status {
    pub queue: Vec<Item>,
}

pub async fn run_cli(client: &Client, args: MergeArgs) -> Result<()> {
    if let Some(id) = args.cancel {
        let _: serde_json::Value = client.delete(&format!("/api/tasks/{id}/merge")).await?;
        println!("{id}: merge cancelled");
        return Ok(());
    }
    if args.status {
        ensure!(args.tasks.is_empty(), "--status takes no tasks");
        let status: Status = client.get("/api/merges").await?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&status)?);
            return Ok(());
        }
        for item in status.queue {
            println!(
                "{}: {}{}",
                item.task,
                item.merge_status.line(),
                if item.predicted_conflicts.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; predicted conflicts: {}",
                        item.predicted_conflicts.join(", ")
                    )
                }
            );
        }
        return Ok(());
    }
    ensure!(!args.tasks.is_empty(), "pass at least one task");
    let status: Status = client
        .post(
            "/api/merges",
            serde_json::to_value(Enqueue {
                tasks: args.tasks,
                settle: !args.keep,
                when_ready: args.when_ready,
            })?,
        )
        .await?;
    let mut cursors = std::collections::HashMap::new();
    // Items whose last printed line is the repair wait.
    let mut waiting = std::collections::HashSet::new();
    // Items last reported as waiting on a stopped queue.
    let mut stopped = std::collections::HashSet::new();
    let mut failed = false;
    for item in &status.queue {
        if repair_pending(&item.merge) {
            println!("{}: {REPAIR_WAIT}", item.task);
            waiting.insert(item.task.clone());
        } else {
            println!("{}: {}", item.task, item.merge_status.line());
        }
        if item.merge_status.key == "queue_stopped" {
            stopped.insert(item.task.clone());
        }
    }
    let mut pending: Vec<_> = status.queue.into_iter().map(|item| item.task).collect();
    if args.when_ready {
        return Ok(());
    }
    while !pending.is_empty() {
        let mut done = Vec::new();
        for id in &pending {
            let record: Record = client.get(&format!("/api/tasks/{id}/merge")).await?;
            let cursor = cursors.entry(id.clone()).or_insert(0);
            for line in record.messages.iter().skip(*cursor) {
                println!("{id}: {line}");
                waiting.remove(id);
            }
            *cursor = record.messages.len();
            if record.reason.as_deref() != Some(super::health::STOPPED) {
                stopped.remove(id);
            } else if stopped.insert(id.clone()) {
                println!(
                    "{id}: {}; treadle merge --status shows why",
                    super::health::STOPPED
                );
            }
            if repair_pending(&record) {
                if waiting.insert(id.clone()) {
                    println!("{id}: {REPAIR_WAIT}");
                }
                // Out of the queue, the repair is the agent's; the queue takes
                // the item back when it passes, so no further command is due.
                if !record.queued {
                    done.push(id.clone());
                }
                continue;
            }
            if record.held
                || record.auto_stopped && !record.queued
                || !matches!(record.state, MergeState::Queued | MergeState::Running)
            {
                failed |= record.held
                    || record.error.is_some()
                    || matches!(
                        record.state,
                        MergeState::CheckFailed | MergeState::Conflicts
                    );
                if let Some(error) = record.error {
                    eprintln!("{id}: {error}");
                }
                done.push(id.clone());
            }
        }
        pending.retain(|id| !done.contains(id));
        if !pending.is_empty() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    ensure!(!failed, "one or more merges stopped");
    Ok(())
}

/// What `treadle merge` prints for an item that waits on its repair step.
const REPAIR_WAIT: &str = "waiting for the repair step";

/// The merge stopped for a repair step and is not held: the queue lands it
/// once that step's checks pass. `enqueue` marks such an item `resolve`.
fn repair_pending(record: &Record) -> bool {
    record.resolve_step.is_some()
        && !record.held
        && !record.cancel_requested
        && record.stage != "cancelled"
        && (matches!(
            record.state,
            MergeState::CheckFailed | MergeState::Conflicts
        ) || record.state == MergeState::Queued && record.stage == "resolve")
}

fn owner(app: &App, id: &str) -> Result<TaskRecord> {
    let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
    let task = if let Some(owner) = &task.workspace {
        app.task(owner).map_err(|error| anyhow::anyhow!(error.1))?
    } else {
        task
    };
    ensure!(
        task.id != super::super::ROOT,
        "Default is the base, not a mergeable workspace"
    );
    ensure!(
        !task.settled,
        "{} is settled",
        super::super::workspace_status::name(&task)
    );
    Ok(task)
}

pub(in crate::daemon) async fn enqueue(
    State(app): State<Shared>,
    Json(request): Json<Enqueue>,
) -> ApiResult<Status> {
    app.require_git()?;
    if request.tasks.is_empty() {
        return Err(conflict("pass at least one task"));
    }
    let mut tasks = Vec::new();
    let mut refused = Vec::new();
    for id in &request.tasks {
        let task = owner(&app, id)?;
        if let Some(record) = task
            .merge
            .as_ref()
            .filter(|record| record.state == MergeState::Merged)
            && !super::rounds::has_new_commits(&app, &task).await?
        {
            remove(&app, &task.id);
            app.flush_store().await?;
            return Err(conflict(format!(
                "Nothing new to merge; {} merged at {}",
                super::super::workspace_status::name(&task),
                record.commit.as_deref().unwrap_or("unknown")
            )));
        }
        if !request.when_ready {
            refused.extend(
                blockers(&app, &task, true)
                    .await?
                    .into_iter()
                    .map(|reason| {
                        format!("{}: {reason}", super::super::workspace_status::name(&task))
                    }),
            );
        }
        if !tasks.iter().any(|other: &TaskRecord| other.id == task.id) {
            tasks.push(task);
        }
    }
    if !refused.is_empty() {
        return Err(conflict(format!("Merge blocked:\n{}", refused.join("\n"))));
    }
    for task in &tasks {
        super::super::machine::remote::actions::verify(&app, &task.id)?;
    }
    let mut retried = Vec::new();
    {
        let mut store = app.store.lock().unwrap();
        for task in &tasks {
            let stored = store
                .tasks
                .iter_mut()
                .find(|candidate| candidate.id == task.id)
                .unwrap();
            if let Some(record) = stored.merge.as_mut() {
                record.main_note = None;
                record.error = None;
            }
            // Only this command re-queues a main failure, on a fresh baseline.
            if let Some(record) = stored.merge.as_mut()
                && let Some(failure) = record.main_failure.take()
            {
                record.stage = "waiting".into();
                record.reason = None;
                record.blockers.clear();
                retried.push(failure);
            }
            let restarting = stored.merge.as_ref().is_some_and(|record| record.held);
            if restarting {
                let record = stored.merge.as_mut().unwrap();
                record.held = false;
                record.resolve_step = None;
                record.resolve_bases.clear();
                record.resolution_started_at = None;
                record.changed_files.clear();
                record.fallback_used = false;
                record.resolution_failures = 0;
                record.requeue = None;
                record.state = MergeState::Queued;
                record.stage = "waiting".into();
                record.error = None;
            }
            if let Some(at) = store
                .merge_queue
                .iter()
                .position(|item| item.task == task.id)
            {
                let queued = &mut store.merge_queue[at];
                queued.when_ready |= request.when_ready;
                queued.settle |= request.settle;
                if restarting {
                    queued.waiting_resolution = false;
                }
                continue;
            }
            let task = store
                .tasks
                .iter_mut()
                .find(|candidate| candidate.id == task.id)
                .unwrap();
            let record = task.merge.get_or_insert_with(Record::default);
            if record.state == MergeState::Merged {
                let mut history = std::mem::take(&mut record.history);
                if let Some(commit) = record.commit.take() {
                    history.push(merge::Round {
                        commit,
                        at: record.at,
                        log: record.log.take(),
                        attempt: record.attempt,
                    });
                }
                *record = Record {
                    history,
                    attempt: record.attempt,
                    ..Default::default()
                };
            }
            record.auto_stopped = false;
            record.automatic = false;
            record.queued = true;
            // This command places the item; a stored repair place is spent.
            record.requeue = None;
            record.blockers.clear();
            record.reason = None;
            record.cancel_requested = false;
            let repairing = record.resolve_step.is_some();
            if !repairing {
                record.state = MergeState::Queued;
            }
            record.stage = if repairing { "resolve" } else { "waiting" }.into();
            record.error = None;
            record.messages.clear();
            record.resolution_failures = 0;
            let task_id = task.id.clone();
            let item = QueueItem {
                task: task_id,
                when_ready: request.when_ready,
                settle: request.settle,
                waiting_resolution: repairing,
            };
            store.merge_queue.push(item);
        }
        app.persist(&store);
    }
    for failure in &retried {
        super::main_check::retry(&app, failure)?;
    }
    app.flush_store().await?;
    landing_order(&app).await?;
    let mut queue = Vec::new();
    for task in &tasks {
        let task = app.task(&task.id).unwrap();
        let mut merge = task.merge.clone().unwrap();
        merge.reason = reason(&app, &task, &listed_blockers(&app, &task).await?);
        let workspace_status = super::super::workspace_status::workspace_status(&app, &task);
        queue.push(Item {
            merge_status: workspace_status.merge.clone(),
            position: workspace_status.merge.position,
            workspace_status,
            task: task.id.clone(),
            merge,
            blockers: Vec::new(),
            predicted_conflicts: Vec::new(),
        });
    }
    schedule(&app);
    Ok(Json(Status { queue }))
}

pub(in crate::daemon) async fn enqueue_one(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Request>,
) -> ApiResult<Record> {
    let Json(status) = enqueue(
        State(app),
        Json(Enqueue {
            tasks: vec![id],
            settle: request.settle,
            when_ready: request.when_ready,
        }),
    )
    .await?;
    Ok(Json(status.queue.into_iter().next().unwrap().merge))
}

pub(in crate::daemon) async fn get_record(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Record> {
    let task =
        owner(&app, &id).or_else(|_| app.task(&id).map_err(|error| anyhow::anyhow!(error.1)))?;
    if task.settled || task.merge.as_ref().is_none_or(|record| !record.queued) {
        return Ok(Json(task.merge.unwrap_or_default()));
    }
    listed_order(&app).await?;
    let task = app.task(&task.id)?;
    let blocked = listed_blockers(&app, &task).await?;
    let task = app.task(&task.id)?;
    let phrase = reason(&app, &task, &blocked);
    let mut record = task.merge.unwrap_or_default();
    record.blockers = blocked;
    record.reason = phrase;
    Ok(Json(record))
}

pub(in crate::daemon) async fn cancel(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Record> {
    super::super::machine::remote::actions::verify(&app, &id)?;
    let task = owner(&app, &id)?;
    let task_id = task.id.clone();
    let record = {
        let mut store = app.store.lock().unwrap();
        if !store.merge_queue.iter().any(|item| item.task == task.id) {
            return Err(conflict("This workspace has no queued merge"));
        }
        let task = store
            .tasks
            .iter_mut()
            .find(|item| item.id == task.id)
            .unwrap();
        let record = task.merge.get_or_insert_with(Record::default);
        if record.state == MergeState::Running {
            record.cancel_requested = true;
            record.auto_stopped = true;
            record.stage = "cancelling".into();
        } else {
            record.stage = "cancelled".into();
        }
        record.queued = false;
        record.position = None;
        record.auto_stopped = true;
        record.blockers.clear();
        record.reason = None;
        record.messages.push("Merge cancelled".into());
        let record = record.clone();
        store.merge_queue.retain(|item| item.task != task_id);
        app.persist(&store);
        record
    };
    app.flush_store().await?;
    Ok(Json(record))
}

pub(super) async fn changed_files(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    #[cfg(test)]
    if app
        .repo
        .join(format!(".error-changed-files-{}", task.id))
        .exists()
    {
        git::run_git(&app.repo, &["diff", "--injected-bad-option"]).await?;
    }
    #[cfg(test)]
    if app
        .repo
        .join(format!(".timeout-changed-files-{}", task.id))
        .exists()
    {
        git::git_output_timeout(
            &app.repo,
            &["-c", "alias.stall=!exec sleep 30", "stall"],
            Duration::from_millis(50),
        )
        .await?;
    }
    let base = base(app, task)?;
    let branch = task.branch.as_deref().ok_or_else(|| {
        anyhow::anyhow!(
            "{} has no branch",
            super::super::workspace_status::name(task)
        )
    })?;
    async fn names(cwd: &std::path::Path, args: &[&str], task: &TaskRecord) -> Result<Vec<String>> {
        let output = git::git_output(cwd, args).await?;
        ensure!(
            output.status.success(),
            "cannot list changed files for {}: {}",
            super::super::workspace_status::name(task),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|path| !path.is_empty() && !path.split('/').any(|part| part == ".treadle"))
            .map(str::to_owned)
            .collect())
    }
    let mut paths = names(
        &app.repo,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &format!("{base}...{branch}"),
        ],
        task,
    )
    .await?;
    if let Some(worktree) = task.worktree.as_deref().filter(|path| path.exists()) {
        paths.extend(
            names(
                worktree,
                &["diff", "--name-only", "--no-renames", "-z", "HEAD"],
                task,
            )
            .await?,
        );
        paths.extend(
            names(
                worktree,
                &["ls-files", "--others", "--exclude-standard", "-z"],
                task,
            )
            .await?,
        );
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn guarded(task: &TaskRecord) -> bool {
    !task.settled
        && task.merge.as_ref().is_some_and(|record| {
            record.queued && record.resolve_step.is_some() && record.state != MergeState::Merged
        })
}

async fn work_ready(app: &App, task: &TaskRecord) -> bool {
    let landed = super::rounds::landed_members(app, task)
        .await
        .unwrap_or_default();
    members(app, task).iter().all(|member| {
        landed.contains(&member.id)
            || member.plan.state != crate::model::PlanState::Pending
                && member
                    .steps
                    .iter()
                    .filter(|step| step.kind == StepKind::Work)
                    .all(|step| step.status == StepStatus::Done)
                && (member.review_of.is_some()
                    || member.merge_of.is_some()
                    || !app.review_enabled(member)
                    || member.work_steps() <= member.plan.planning_steps
                    || member.review.as_ref().is_some_and(|review| {
                        review.state == crate::review::ReviewState::Passed
                            && review.at_steps == member.work_steps()
                    }))
    })
}

async fn active(app: &App, task: &TaskRecord) -> bool {
    if !work_ready(app, task).await {
        return false;
    }
    task.merge.as_ref().is_some_and(|record| {
        !record.held
            && (record.state == MergeState::Running
                || record.ready_at.is_some() && resolution_open(app, &task.id) && {
                    let resolver = record.resolver.as_deref().unwrap_or(&task.id);
                    app.merge_resolving.lock().unwrap().contains(&task.id)
                        || app.starting.lock().unwrap().contains(resolver)
                        || app
                            .term(resolver)
                            .is_some_and(|term| term.exit_code().is_none())
                })
    })
}

async fn landing_order(app: &App) -> Result<Vec<QueueItem>> {
    let queued = { app.store.lock().unwrap().merge_queue.clone() };
    let mut order = Vec::new();
    let mut clock = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter_map(|task| task.merge.as_ref().and_then(|record| record.ready_at))
        .max()
        .unwrap_or(0)
        .max(now_ms());
    for item in queued {
        let Ok(task) = app.task(&item.task) else {
            continue;
        };
        if task.settled {
            continue;
        }
        let readiness = match queue_readiness(app, &task).await {
            Ok(readiness) => readiness,
            Err(error) => {
                item_error(app, &task, &error)?;
                order.push((item, None));
                continue;
            }
        };
        let ready = !task
            .merge
            .as_ref()
            .is_some_and(|record| record.held || record.main_failure.is_some())
            && task.worktree.is_some()
            && task.setup.is_none()
            && readiness.is_empty();
        let running = active(app, &task).await;
        let mut at = task.merge.as_ref().and_then(|record| record.ready_at);
        if ready && at.is_none() {
            clock = clock.saturating_add(1);
            at = Some(clock);
        } else if !task.merge.as_ref().is_some_and(|record| record.held)
            && (!work_ready(app, &task).await
                || !ready
                    && !running
                    && !task
                        .merge
                        .as_ref()
                        .is_some_and(|record| record.resolve_step.is_some()))
        {
            at = None;
        }
        if task.merge.as_ref().and_then(|record| record.ready_at) != at {
            update(app, &task.id, |record| record.ready_at = at)?;
        }
        order.push((item, if ready || running { at } else { None }));
    }
    order.sort_by_key(|(_, at)| at.unwrap_or(u64::MAX));
    let mut number = 0;
    for (item, ready_at) in &order {
        let unnumbered = app
            .task(&item.task)
            .ok()
            .and_then(|task| task.merge)
            .is_some_and(|record| {
                record.held
                    || matches!(
                        record.state,
                        MergeState::Conflicts | MergeState::CheckFailed
                    )
            });
        let position = if unnumbered || ready_at.is_none() {
            None
        } else {
            number += 1;
            Some(number)
        };
        if app
            .task(&item.task)
            .ok()
            .and_then(|task| task.merge)
            .and_then(|record| record.position)
            != position
        {
            update(app, &item.task, |record| record.position = position)?;
        }
    }
    Ok(order.into_iter().map(|(item, _)| item).collect())
}

fn visible_blockers(blocked: Vec<String>) -> Vec<String> {
    blocked
        .into_iter()
        .filter(|text| !text.starts_with("held behind "))
        .map(|text| {
            if text.starts_with("task worktree has uncommitted changes:") {
                "task worktree has uncommitted changes".into()
            } else {
                text
            }
        })
        .collect()
}

fn log_overlaps(app: &App, task: &TaskRecord, overlaps: &[String]) -> Result<()> {
    use std::io::Write;
    let message = format!(
        "overlap: {}",
        if overlaps.is_empty() {
            "clear".into()
        } else {
            overlaps.join("; ")
        }
    );
    let previous = task.merge.as_ref().and_then(|record| {
        record
            .messages
            .iter()
            .rev()
            .find(|message| message.starts_with("overlap: "))
    });
    if previous == Some(&message) || previous.is_none() && overlaps.is_empty() {
        return Ok(());
    }
    let log = task
        .merge
        .as_ref()
        .and_then(|record| record.log.clone())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            app.dot
                .join("merges")
                .join(format!("{}-queue.log", task.id))
        });
    std::fs::create_dir_all(log.parent().unwrap())?;
    writeln!(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)?,
        "{message}"
    )?;
    update(app, &task.id, |record| {
        record.log = Some(log.display().to_string());
        record.messages.push(message);
    })?;
    Ok(())
}

pub(super) async fn overlap_blockers(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    let details = overlap_details(app, task).await?;
    log_overlaps(app, task, &details)?;
    if details.is_empty() {
        return Ok(Vec::new());
    }
    let position = app
        .task(&task.id)
        .ok()
        .and_then(|task| task.merge)
        .and_then(|record| record.position);
    Ok(vec![
        position
            .map(|n| format!("Queued #{n}"))
            .unwrap_or_else(|| "Workspace not ready".into()),
    ])
}

async fn overlap_details(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    let order = landing_order(app).await?;
    let mut guards = Vec::new();
    for (position, item) in order
        .iter()
        .take_while(|item| item.task != task.id)
        .enumerate()
    {
        let guard = app
            .task(&item.task)
            .map_err(|error| anyhow::anyhow!(error.1))?;
        if guarded(&guard) && !guard.merge.as_ref().unwrap().held {
            let readiness = match queue_readiness(app, &guard).await {
                Ok(readiness) => readiness,
                Err(error) => {
                    item_error(app, &guard, &error)?;
                    continue;
                }
            };
            if readiness.is_empty() || position == 0 && active(app, &guard).await {
                guards.push(guard);
            }
        }
    }
    if guards.is_empty() {
        return Ok(Vec::new());
    }
    let paths = changed_files(app, task).await?;
    let mut blockers = Vec::new();
    for guard in guards {
        let mut protected = guard.merge.as_ref().unwrap().changed_files.clone();
        match changed_files(app, &guard).await {
            Ok(current) => protected.extend(current),
            Err(error) => {
                item_error(app, &guard, &error)?;
            }
        }
        let overlap: Vec<_> = paths
            .iter()
            .filter(|path| protected.contains(path))
            .cloned()
            .collect();
        if !overlap.is_empty() {
            blockers.push(format!(
                "held behind {} (overlapping files: {})",
                name(&guard),
                overlap.join(", ")
            ));
        }
    }
    Ok(blockers)
}

pub(super) fn release_finished_repairs(app: &App) {
    let mut store = app.store.lock().unwrap();
    let mut changed = false;
    for task in &mut store.tasks {
        if super::delivery::repairing(task) {
            continue;
        }
        let Some(record) = &mut task.merge else {
            continue;
        };
        let repair = record.held_for_step.as_ref().or_else(|| {
            record
                .error
                .as_deref()
                .is_some_and(|reason| {
                    reason
                        .starts_with("Existing resolver could resume, but message delivery failed:")
                })
                .then_some(record.resolve_step.as_ref())
                .flatten()
        });
        if record.held
            && repair.is_some_and(|id| {
                task.steps
                    .iter()
                    .any(|step| &step.id == id && step.status == StepStatus::Done)
            })
        {
            record.held = false;
            record.held_for_step = None;
            if record.state != MergeState::Conflicts {
                record.state = MergeState::Queued;
            }
            record.stage = "waiting".into();
            record.error = None;
            record.reason = None;
            record.resolve_message = None;
            record
                .messages
                .push("Repair completed; waiting for review".into());
            changed = true;
        }
    }
    if changed {
        app.persist(&store);
    }
}

pub(super) fn hold(app: &Shared, id: &str, state: MergeState, reason: &str) -> Result<()> {
    let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
    let repair = task
        .merge
        .as_ref()
        .and_then(|record| record.resolve_step.as_ref())
        .filter(|id| {
            !super::delivery::repairing(&task)
                && task
                    .steps
                    .iter()
                    .any(|step| &step.id == *id && step.status != StepStatus::Done)
        })
        .cloned();
    let mut notify_manager = false;
    update(app, id, |record| {
        notify_manager = !record.held;
        record.held = true;
        record.held_for_step = repair;
        // A hold needs a person; its repair never rejoins the queue by itself.
        record.requeue = None;
        record.state = state;
        record.stage = "held".into();
        record.reason = Some("Needs you".into());
        record.error = Some(reason.into());
        record.resolution_failures = 1;
        if notify_manager {
            record.messages.push(format!("held: {reason}"));
        }
    })?;
    if notify_manager {
        notify(
            app,
            format!("{id}: merge held; {reason}. Manager intervention required."),
        );
    }
    Ok(())
}

/// The landing order for a listing. A stopped queue may fail the same way
/// here; its items are still listed and carry the stopped status instead.
async fn listed_order(app: &App) -> Result<Vec<QueueItem>> {
    match landing_order(app).await {
        Err(_) if super::health::stopped(app).is_some() => {
            Ok(app.store.lock().unwrap().merge_queue.clone())
        }
        order => order,
    }
}

/// The visible blockers for a listing, read the same way as `listed_order`.
async fn listed_blockers(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    if let Some(wait) = slot_wait_reason(app, task) {
        return Ok(vec![wait]);
    }
    match blockers(app, task, true).await {
        Ok(blocked) => Ok(visible_blockers(blocked)),
        Err(_) if super::health::stopped(app).is_some() => Ok(Vec::new()),
        Err(error) => {
            item_error(app, task, &error)?;
            Ok(Vec::new())
        }
    }
}

pub(in crate::daemon) async fn status(State(app): State<Shared>) -> ApiResult<Status> {
    let queue = listed_order(&app).await?;
    let mut items = Vec::new();
    for item in queue {
        if let Ok(task) = app.task(&item.task) {
            let blocked = listed_blockers(&app, &task).await?;
            let task = app.task(&item.task)?;
            let mut merge = task.merge.clone().unwrap_or_default();
            merge.blockers = blocked.clone();
            if !merge.held {
                merge.reason = reason(&app, &task, &blocked);
            }
            let workspace_status = super::super::workspace_status::workspace_status(&app, &task);
            items.push(Item {
                merge_status: workspace_status.merge.clone(),
                position: workspace_status.merge.position,
                workspace_status,
                task: task.id.clone(),
                merge,
                blockers: blocked,
                predicted_conflicts: prediction(&app, &task).await.unwrap_or_default(),
            });
        }
    }
    Ok(Json(Status { queue: items }))
}

pub(super) async fn prediction(app: &App, task: &TaskRecord) -> Result<Vec<String>> {
    let Some(branch) = &task.branch else {
        return Ok(Vec::new());
    };
    let base = base(app, task)?;
    let output = git::git_output(
        &app.repo,
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "-z",
            &base,
            branch,
        ],
    )
    .await?;
    if output.status.success() {
        return Ok(Vec::new());
    }
    ensure!(
        output.status.code() == Some(1),
        "cannot check merge conflicts: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let files = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .skip(1)
        .take_while(|path| !path.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ensure!(!files.is_empty(), "merge conflict check returned no files");
    Ok(files)
}

pub(in crate::daemon) fn schedule(app: &Shared) {
    super::rounds::schedule_views(app);
    release_finished_repairs(app);
    let idle = app.store.lock().unwrap().merge_queue.is_empty();
    if (idle && app.config.lock().unwrap().merge.auto == merge::Auto::Off)
        || app.merge_running.swap(true, Ordering::SeqCst)
    {
        return;
    }
    struct Running(Shared);
    impl Drop for Running {
        fn drop(&mut self) {
            self.0.merge_running.store(false, Ordering::SeqCst);
        }
    }
    let running = Running(app.clone());
    tokio::spawn(async move {
        let running = running;
        tick(&running.0).await;
    });
}

/// One pass of the queue loop. Its outcome feeds the stopped-queue status.
pub(super) async fn tick(app: &Shared) {
    #[cfg(test)]
    if app.repo.join(".panic-tick").exists() {
        panic!("injected tick panic");
    }
    let result = drain(app).await;
    super::health::observe(app, &result);
}

async fn drain(app: &Shared) -> Result<()> {
    release_finished_repairs(app);
    enqueue_automatic(app)?;
    // Prepare completed repairs without changing their queue position.
    let waiting = { app.store.lock().unwrap().merge_queue.clone() };
    for item in waiting.into_iter().filter(|item| item.waiting_resolution) {
        let Ok(task) = owner(app, &item.task) else {
            continue;
        };
        if task
            .merge
            .as_ref()
            .is_some_and(|record| record.held || record.main_failure.is_some())
        {
            continue;
        }
        match readiness_async(app, &task, false).await {
            Ok(readiness) if readiness.is_empty() => {}
            Ok(_) => continue,
            Err(error) => {
                item_error(app, &task, &error)?;
                continue;
            }
        }
        let prepared = match super::prepare::before_landing(app, &task.id).await {
            Ok(prepared) => prepared,
            Err(error) => {
                item_error(app, &task, &error)?;
                continue;
            }
        };
        if !prepared {
            continue;
        }
        let mut store = app.store.lock().unwrap();
        if let Some(at) = store
            .merge_queue
            .iter()
            .position(|queued| queued.task == item.task)
        {
            store.merge_queue[at].waiting_resolution = false;
            app.persist(&store);
        }
    }
    let queued = landing_order(app).await?;
    let mut train = super::train::Train::default();
    for (index, mut item) in queued.iter().cloned().enumerate() {
        let task = match owner(app, &item.task) {
            Ok(task) => task,
            Err(_) => {
                train.discard(app).await?;
                remove(app, &item.task);
                continue;
            }
        };
        if task
            .merge
            .as_ref()
            .is_some_and(|record| record.main_failure.is_some())
        {
            train.discard(app).await?;
            continue;
        }
        let inspection = async {
            let reasons = visible_blockers(blockers(app, &task, true).await?);
            if reasons.iter().any(|reason| reason == WAITING_TO_START) {
                return Ok((reasons, Vec::new()));
            }
            changed_files(app, &task).await?;
            let overlaps = overlap_details(app, &task).await?;
            log_overlaps(app, &task, &overlaps)?;
            Ok::<_, anyhow::Error>((reasons, overlaps))
        }
        .await;
        let (reasons, overlaps) = match inspection {
            Ok(result) => result,
            Err(error) => {
                train.discard(app).await?;
                item_error(app, &task, &error)?;
                continue;
            }
        };
        let phrase = reason(
            app,
            &app.task(&task.id)
                .map_err(|error| anyhow::anyhow!(error.1))?,
            &reasons,
        );
        if task
            .merge
            .as_ref()
            .is_some_and(|record| record.blockers != reasons || record.reason != phrase)
        {
            update(app, &task.id, |record| {
                record.blockers = reasons.clone();
                record.reason = phrase;
                record.blockers_at = Some(now_ms());
                if !reasons.is_empty() {
                    record
                        .messages
                        .push(format!("blockers: {}", reasons.join("; ")));
                }
            })?;
        }
        tell_default(app, &task, &reasons)?;
        if item.waiting_resolution
            || task.merge.as_ref().is_some_and(|record| record.held)
            || !reasons.is_empty()
            || !overlaps.is_empty()
        {
            train.discard(app).await?;
            continue;
        }
        if let Err(error) = train.start(app, &queued[index..]).await {
            train.discard(app).await?;
            item_error(app, &task, &error)?;
            continue;
        }
        let tested = match train.take(app, &task).await {
            Ok(tested) => tested,
            Err(error) => {
                train.discard(app).await?;
                item_error(app, &task, &error)?;
                continue;
            }
        };
        let resolved = task
            .merge
            .as_ref()
            .is_some_and(|record| record.resolve_step.is_some());
        let result = merge_task_checked(
            app.clone(),
            task.id.clone(),
            Request {
                settle: item.settle,
                when_ready: item.when_ready,
            },
            tested,
        )
        .await;
        if app.task(&task.id).is_ok_and(|task| {
            task.merge.is_some_and(|record| {
                record.stage == "cancelled" || record.auto_stopped && !record.queued
            })
        }) {
            train.discard(app).await?;
            continue;
        }
        let mut record = match result {
            Ok(Json(record)) => record,
            Err(error) if error.1.starts_with("Merge blocked:") => {
                train.discard(app).await?;
                let mut blocked = visible_blockers(
                    error
                        .1
                        .lines()
                        .skip(1)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                );
                blocked.retain(|text| !text.starts_with("Queued #"));
                let phrase = reason(app, &task, &blocked);
                update(app, &task.id, |record| {
                    record.state = MergeState::Queued;
                    record.stage = "waiting".into();
                    if record.blockers != blocked || record.reason != phrase {
                        record.blockers_at = Some(now_ms());
                    }
                    record.blockers = blocked;
                    record.reason = phrase;
                    record.error = None;
                })?;
                continue;
            }
            Err(error) if resolved => {
                hold(
                    app,
                    &task.id,
                    MergeState::CheckFailed,
                    &format!("Cannot land after one resolution: {}", error.1),
                )?;
                app.task(&task.id)
                    .map_err(|error| anyhow::anyhow!(error.1))?
                    .merge
                    .unwrap()
            }
            Err(error) => update(app, &task.id, |record| {
                record.stage = "waiting".into();
                record.error = Some(error.1.clone());
                record.reason = Some("Workspace not ready".into());
                record.state = if item.when_ready {
                    MergeState::Queued
                } else {
                    MergeState::CheckFailed
                };
            })?,
        };
        if record.state != MergeState::Merged {
            train.discard(app).await?;
        }
        if record.main_failure.is_some() {
            continue;
        }
        if record.automatic
            && (record.held
                || record.state == MergeState::CheckFailed
                || (record.state == MergeState::Queued && record.error.is_some()))
        {
            let reason = record
                .error
                .clone()
                .unwrap_or_else(|| "Automatic merge stopped".into());
            hold(app, &task.id, record.state, &reason)?;
            record = update(app, &task.id, |record| record.auto_stopped = true)?;
        }
        if item.when_ready && record.state != MergeState::Merged && !record.auto_stopped {
            let mut store = app.store.lock().unwrap();
            if let Some(record) = store
                .tasks
                .iter_mut()
                .find(|task| task.id == item.task)
                .and_then(|task| task.merge.as_mut())
            {
                record.queued = true;
            }
            item.waiting_resolution = record.resolve_step.is_some();
            if let Some(queued) = store
                .merge_queue
                .iter_mut()
                .find(|queued| queued.task == item.task)
            {
                queued.waiting_resolution = item.waiting_resolution;
            }
            app.persist(&store);
        } else {
            remove(app, &task.id);
        }
        if record.state == MergeState::Merged {
            notify(
                app,
                format!(
                    "{}: merged{}",
                    task.id,
                    record
                        .error
                        .map(|error| format!("; {error}"))
                        .unwrap_or_default()
                ),
            );
        }
    }
    train.discard(app).await?;
    app.flush_store()
        .await
        .map_err(|error| anyhow::anyhow!(error.1))?;
    Ok(())
}

/// Tells a running Default agent, once per distinct file list across the
/// queue, that its uncommitted checkout holds up `task`. A clear blocker
/// forgets the list; a Default that is not running is left to the board.
fn tell_default(app: &Shared, task: &TaskRecord, blockers: &[String]) -> Result<()> {
    let files = blockers
        .iter()
        .find_map(|text| text.strip_prefix(super::DEFAULT_DIRTY));
    let told = task
        .merge
        .as_ref()
        .and_then(|record| record.default_told.as_deref());
    if files == told {
        return Ok(());
    }
    let Some(files) = files else {
        update(app, &task.id, |record| record.default_told = None)?;
        return Ok(());
    };
    let already = app.store.lock().unwrap().tasks.iter().any(|other| {
        !other.settled
            && other.merge.as_ref().is_some_and(|record| {
                record.queued && record.default_told.as_deref() == Some(files)
            })
    });
    if !already && !default_running(app) {
        return Ok(());
    }
    update(app, &task.id, |record| {
        record.default_told = Some(files.into())
    })?;
    if !already {
        notify(
            app,
            format!(
                "A queued merge ({} {}) is waiting because the Default checkout has uncommitted changes: {files}. Commit or stash them so it can land.",
                task.id, task.title
            ),
        );
    }
    Ok(())
}

fn default_running(app: &App) -> bool {
    let root = super::super::ROOT;
    let agent = app.run_agent(root);
    let term = app.term(root);
    agent.is_some_and(|agent| agent != crate::model::Agent::Shell)
        && !app.run(root).is_ok_and(|run| run.hibernated)
        && !matches!(
            app.live_status(root, agent, term.as_ref()),
            TaskStatus::Hibernated | TaskStatus::Exited
        )
}

/// Takes `id` out of the queue. An item stopped by a repair step the queue
/// just added keeps its place, so the passing repair rejoins there.
pub(super) fn remove(app: &App, id: &str) {
    let mut store = app.store.lock().unwrap();
    let place = store
        .merge_queue
        .iter()
        .position(|item| item.task == id)
        .map(|at| (at, store.merge_queue[at].clone()));
    store.merge_queue.retain(|item| item.task != id);
    if let Some(task) = store.tasks.iter_mut().find(|task| task.id == id) {
        let repairing = open_repair(task);
        if let Some(record) = task.merge.as_mut() {
            record.queued = false;
            record.position = None;
            if let Some((at, item)) = place.filter(|_| repairing) {
                record.requeue = Some(merge::Requeue {
                    at,
                    when_ready: item.when_ready,
                    settle: item.settle,
                });
            }
        }
    }
    app.persist(&store);
}

/// A merge stopped, not held, with its repair step still open.
fn open_repair(task: &TaskRecord) -> bool {
    task.merge.as_ref().is_some_and(|record| {
        !record.held
            && !record.cancel_requested
            && record.stage != "cancelled"
            && matches!(
                record.state,
                MergeState::CheckFailed | MergeState::Conflicts
            )
            && task.steps.iter().any(|step| {
                Some(&step.id) == record.resolve_step.as_ref() && step.status != StepStatus::Done
            })
    })
}

fn enqueue_automatic(app: &Shared) -> Result<()> {
    let mode = app.config.lock().unwrap().merge.auto;
    if mode == merge::Auto::Off || !app.git.load(Ordering::SeqCst) {
        return Ok(());
    }
    let tasks = app.store.lock().unwrap().tasks.clone();
    for task in tasks {
        if task.workspace.is_some()
            || task.review_of.is_some()
            || task.merge_of.is_some()
            || task.settled
            || task.worktree.is_none()
            || task.branch.is_none()
            || task.setup.is_some()
            || task.merge.as_ref().is_some_and(|record| {
                record.held
                    || record.auto_stopped
                    || record.queued
                    || record.state == MergeState::Merged
            })
        {
            continue;
        }
        let members = members(app, &task);
        if !members.iter().any(|member| member.progress().total > 0)
            || members
                .iter()
                .any(|member| member.progress().done != member.progress().total)
        {
            continue;
        }
        let mut store = app.store.lock().unwrap();
        if store.merge_queue.iter().any(|item| item.task == task.id) {
            continue;
        }
        let stored = store
            .tasks
            .iter_mut()
            .find(|item| item.id == task.id)
            .unwrap();
        stored.merge = Some(Record {
            automatic: true,
            queued: true,
            stage: "waiting".into(),
            ..Record::default()
        });
        store.merge_queue.push(QueueItem {
            task: task.id,
            when_ready: true,
            settle: mode == merge::Auto::LandAndSettle,
            waiting_resolution: false,
        });
        app.persist(&store);
    }
    Ok(())
}

#[cfg(test)]
static NOTICES: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());

/// The messages `notify` sent for this project, for tests.
#[cfg(test)]
pub(super) fn notices(app: &App) -> Vec<String> {
    NOTICES
        .lock()
        .unwrap()
        .iter()
        .filter(|(dot, _)| *dot == app.dot)
        .map(|(_, message)| message.clone())
        .collect()
}

pub(in crate::daemon) fn notify(app: &Shared, message: String) {
    #[cfg(test)]
    NOTICES
        .lock()
        .unwrap()
        .push((app.dot.clone(), message.clone()));
    let app = app.clone();
    tokio::spawn(async move {
        super::delivery::send(
            &app,
            super::super::ROOT,
            super::super::tell::Request {
                sender: None,
                text: message,
                now: false,
                timeout: 15,
            },
        )
        .await;
    });
}

fn resolution_open(app: &App, id: &str) -> bool {
    app.task(id).ok().is_some_and(|task| {
        task.merge.as_ref().is_some_and(|record| {
            !record.held
                && record.state != MergeState::Merged
                && record.resolve_step.as_ref().is_some_and(|id| {
                    task.steps
                        .iter()
                        .any(|step| &step.id == id && step.status != StepStatus::Done)
                })
        })
    })
}

pub(super) async fn resume_existing(app: &Shared, id: &str) -> Result<bool> {
    let run = app.run(id).map_err(|error| anyhow::anyhow!(error.1))?;
    if !run.hibernated && app.term(id).is_some_and(|term| term.exit_code().is_none()) {
        return Ok(true);
    }
    if run.session.is_none() && !run.paused {
        return Ok(false);
    }
    let owner = super::super::lifecycle::owner_lifecycle(app, id)
        .map_err(|error| anyhow::anyhow!(error.1))?;
    let _owner = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let _guard = app.lifecycle(id).lock_owned().await;
    let run = app.run(id).map_err(|error| anyhow::anyhow!(error.1))?;
    if !run.hibernated && app.term(id).is_some_and(|term| term.exit_code().is_none()) {
        return Ok(true);
    }
    if !run.hibernated {
        app.with_run(id, |run| {
            run.hibernated = true;
            run.paused = false;
            run.running = false;
        })
        .map_err(|error| anyhow::anyhow!(error.1))?;
    }
    super::super::lifecycle::wake_locked(app, id)
        .await
        .map_err(|error| anyhow::anyhow!(error.1))?;
    Ok(true)
}

pub(super) async fn deliver_existing(
    app: &Shared,
    owner: &str,
    target: &str,
    message: &str,
) -> Result<bool> {
    if !resume_existing(app, target).await? {
        return Ok(false);
    }
    if !resolution_open(app, owner) {
        return Ok(true);
    }
    let request = super::super::tell::Request {
        sender: None,
        text: message.into(),
        now: false,
        timeout: 15,
    };
    let report = super::super::tell::tell(
        State(app.clone()),
        UrlPath(target.into()),
        Json(super::super::tell::Request {
            sender: None,
            text: request.text.clone(),
            now: false,
            timeout: request.timeout,
        }),
    )
    .await
    .0;
    let task = app.task(owner).map_err(|error| anyhow::anyhow!(error.1))?;
    if resolution_open(app, owner)
        && let Some(step) = task.merge.and_then(|record| record.resolve_step)
    {
        super::delivery::failed(
            app,
            owner,
            target,
            &request,
            crate::model::DeliveryPurpose::Merge { step },
            &report,
        )?;
    }
    Ok(true)
}

fn resolution_targets(app: &App, task: &TaskRecord) -> Vec<String> {
    let record = task.merge.as_ref();
    if record.is_some_and(|record| record.fallback_used) {
        return vec![
            record
                .and_then(|record| record.resolver.clone())
                .unwrap_or_else(|| task.id.clone()),
        ];
    }
    let resumable = |member: &TaskRecord| {
        !member.settled
            && !member.run.stopped
            && (member.run.session.is_some()
                || app
                    .term(&member.id)
                    .is_some_and(|term| term.exit_code().is_none()))
    };
    let mut candidates = members(app, task)
        .into_iter()
        .filter(|member| {
            member.id != task.id
                && member.review_of.is_none()
                && member.merge_of.is_none()
                && resumable(member)
        })
        .filter_map(|member| {
            let implemented_at = member
                .steps
                .iter()
                .filter(|step| step.kind == StepKind::Work && step.status != StepStatus::Pending)
                .map(|step| {
                    step.completed_at.unwrap_or_else(|| {
                        member
                            .run
                            .last_progress_at
                            .or(member.dispatched_at)
                            .unwrap_or(member.created_at)
                    })
                })
                .max()?;
            Some((
                (implemented_at, member.dispatched_at, member.created_at),
                member.id,
            ))
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|a, b| b.cmp(a));
    let mut targets = candidates.into_iter().map(|(_, id)| id).collect::<Vec<_>>();
    if let Some(id) = record.and_then(|record| record.resolver.as_ref())
        && id != &task.id
        && app.task(id).is_ok_and(|member| resumable(&member))
    {
        targets.retain(|target| target != id);
        targets.insert(0, id.clone());
    }
    targets.push(task.id.clone());
    targets
}

pub(super) fn schedule_resolution(app: &Shared, id: &str, message: String) {
    if !app.merge_resolving.lock().unwrap().insert(id.into()) {
        return;
    }
    let app = app.clone();
    let id = id.to_owned();
    tokio::spawn(async move {
        let targets = app
            .task(&id)
            .ok()
            .map(|task| resolution_targets(&app, &task))
            .unwrap_or_default();
        for target in targets {
            if !resolution_open(&app, &id) {
                break;
            }
            let _ = update(&app, &id, |record| {
                record.resolver = (target != id).then(|| target.clone());
            });
            if matches!(
                deliver_existing(&app, &id, &target, &message).await,
                Ok(true)
            ) {
                app.merge_resolving.lock().unwrap().remove(&id);
                return;
            }
        }
        if resolution_open(&app, &id) {
            if let Err(error) = fresh_resolver(&app, &id).await {
                // Capacity or launch failures do not consume another agent round.
                if !app
                    .task(&id)
                    .ok()
                    .and_then(|task| task.merge)
                    .is_some_and(|record| record.held)
                {
                    let _ = stage(
                        &app,
                        &id,
                        "resolve",
                        format!("waiting for resolver: {error}"),
                    );
                    let _ = update(&app, &id, |record| {
                        record.resolver_retry_at = now_ms() + 30_000
                    });
                }
            }
        }
        app.merge_resolving.lock().unwrap().remove(&id);
    });
}

pub(in crate::daemon) fn schedule_resolvers(app: &Shared) {
    super::delivery::schedule(app);
    let tasks = { app.store.lock().unwrap().tasks.clone() };
    let timeout = app
        .config
        .lock()
        .unwrap()
        .merge
        .resolve_timeout
        .saturating_mul(1000);
    for task in tasks {
        let Some(record) = &task.merge else {
            continue;
        };
        if super::delivery::repairing(&task)
            || record.held
            || now_ms() < record.resolver_retry_at
            || !matches!(
                record.state,
                MergeState::Conflicts | MergeState::CheckFailed
            )
        {
            continue;
        }
        let Some(step) = record
            .resolve_step
            .as_ref()
            .and_then(|id| task.steps.iter().find(|step| &step.id == id))
        else {
            continue;
        };
        if step.status == StepStatus::Done || app.merge_resolving.lock().unwrap().contains(&task.id)
        {
            continue;
        }
        let resolver = record.resolver.as_deref().unwrap_or(&task.id);
        let needs_resume = app
            .term(resolver)
            .is_none_or(|term| term.exit_code().is_some())
            || app.run(resolver).is_ok_and(|run| run.hibernated);
        if needs_resume {
            schedule_resolution(
                app,
                &task.id,
                record.resolve_message.clone().unwrap_or_else(|| {
                    repair_message(&task, step, &base(app, &task).unwrap_or_default())
                }),
            );
        } else if step.status == StepStatus::Pending
            && record
                .resolve_at
                .is_some_and(|at| now_ms().saturating_sub(at) >= timeout)
        {
            let _ = hold(
                app,
                &task.id,
                record.state,
                "Existing resolver did not respond within merge.resolve_timeout; no replacement agent round was started",
            );
        }
    }
}

async fn fresh_resolver(app: &Shared, id: &str) -> Result<()> {
    if !resolution_open(app, id) {
        return Ok(());
    }
    let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
    let record = task.merge.as_ref().unwrap();
    if record.held {
        return Ok(());
    }
    if record.fallback_used {
        hold(
            app,
            id,
            record.state,
            "Fallback resolver cannot resume; no second agent round",
        )?;
        return Ok(());
    }
    if task.run.hibernated {
        let _ = super::super::lifecycle::kill(State(app.clone()), UrlPath(id.into())).await;
        let guard = app.lifecycle(id).lock_owned().await;
        drop(guard);
    }
    let Json(guest) = super::super::workspaces::add_agent_task(
        app,
        id,
        super::super::workspaces::AddAgent {
            force: false,
            owns: Vec::new(),
            shares: Vec::new(),
            cols: None,
            rows: None,
            merge_of: Some(id.into()),
            title: Some(format!(
                "Resolve merge for {}",
                super::super::workspace_status::name(&task)
            )),
            agent: if task.profile.is_none() {
                task.agent
            } else {
                None
            },
            profile: task.profile.clone(),

            prompt: record.resolve_brief.clone().unwrap_or_default(),
        },
        None,
    )
    .await
    .map_err(|error| anyhow::anyhow!(error.1))?;
    update(app, id, |record| {
        record.resolver = Some(guest.id);
        record.fallback_used = true;
        record.resolve_at = Some(now_ms());
    })?;
    Ok(())
}

#[cfg(test)]
#[path = "train_tests.rs"]
mod train_tests;

#[cfg(test)]
#[path = "main_tests.rs"]
mod main_tests;

#[cfg(test)]
#[path = "remerge_tests.rs"]
mod remerge_tests;

#[cfg(test)]
#[path = "requeue_tests.rs"]
mod requeue_tests;

#[cfg(test)]
#[path = "health_tests.rs"]
mod health_tests;

#[cfg(test)]
#[path = "stability_tests.rs"]
mod stability_tests;

#[cfg(all(test, unix))]
#[path = "default_tell_tests.rs"]
mod default_tell_tests;

#[cfg(all(test, unix))]
#[path = "pin_tests.rs"]
mod pin_tests;

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::merge::Checks;
    use std::path::Path;

    #[tokio::test]
    async fn a_panicking_tick_releases_the_flag_and_the_next_schedule_runs() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        queue(&app, &["t1"], true).await;
        app.merge_running.store(false, Ordering::SeqCst);
        std::fs::write(app.repo.join(".panic-tick"), "").unwrap();
        schedule(&app);
        let released = crate::test_wait::timeout(async {
            while app.merge_running.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        std::fs::remove_file(app.repo.join(".panic-tick")).unwrap();
        assert!(released, "a tick panic latched merge_running");
        schedule(&app);
        wait_for(|| !app.merge_running.load(Ordering::SeqCst)).await;
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
    }

    pub(in crate::daemon::merges) async fn commit(path: &Path, name: &str, text: &str) {
        std::fs::write(path.join(name), text).unwrap();
        git::run_git(path, &["add", name]).await.unwrap();
        git::run_git(path, &["commit", "--quiet", "-m", name])
            .await
            .unwrap();
    }

    pub(in crate::daemon::merges) async fn add_workspace(app: &App, id: &str) {
        let path = app.dot.join("worktrees").join(id);
        let branch = format!("treadle/{id}");
        git::create_worktree(&app.repo, &branch, &path, "main")
            .await
            .unwrap();
        commit(&path, &format!("{id}.txt"), id).await;
        let mut task = crate::daemon::test_support::task();
        task.id = id.into();
        task.worktree = Some(path);
        task.branch = Some(branch);
        task.base_branch = Some("main".into());
        app.store.lock().unwrap().tasks.push(task);
    }

    pub(in crate::daemon::merges) async fn queue(app: &Shared, tasks: &[&str], when_ready: bool) {
        app.merge_running.store(true, Ordering::SeqCst);
        let _ = enqueue(
            State(app.clone()),
            Json(Enqueue {
                tasks: tasks.iter().map(|id| id.to_string()).collect(),
                settle: false,
                when_ready,
            }),
        )
        .await
        .unwrap();
    }

    async fn wait_for(mut ready: impl FnMut() -> bool) {
        crate::test_wait::timeout(async {
            while !ready() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn queued_landing_gets_the_slot_before_review_preparation() {
        for repaired in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            add_workspace(&app, "t2").await;
            add_workspace(&app, "t3").await;
            let mut config = app.reload_config();
            config.checks.max_parallel = 1;
            config.merge.check = Some(Checks::Command(format!(
                "echo \"$PWD\" >> '{}/order'; touch .treadle/check-started; while [ ! -e .treadle/release ]; do sleep 0.02; done",
                app.dot.display()
            )));
            config.write_atomic(&app.config_file).unwrap();
            app.with_task("t2", |task| {
                task.review_enabled = Some(true);
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.last_step_kind = Some(StepKind::Work);
                Ok(())
            })
            .unwrap();
            if repaired {
                app.with_task("t1", |task| {
                    task.add_step("Resolve merge".into(), None);
                    task.steps[0].kind = StepKind::Merge;
                    task.steps[0].status = StepStatus::Done;
                    task.last_step_kind = Some(StepKind::Merge);
                    Ok(())
                })
                .unwrap();
            }
            queue(&app, &["t2", "t1"], true).await;
            if repaired {
                update(&app, "t1", |record| record.resolve_step = Some("1".into())).unwrap();
                app.store.lock().unwrap().merge_queue[1].waiting_resolution = true;
            }
            let path = |id: &str| app.task(id).unwrap().worktree.unwrap();
            let worker_app = app.clone();
            let worker = tokio::spawn(async move {
                check_task_response(
                    State(worker_app),
                    UrlPath("t3".into()),
                    Json(CheckRequest::default()),
                )
                .await
                .unwrap()
            });
            wait_for(|| path("t3").join(".treadle/check-started").exists()).await;
            let prep_app = app.clone();
            let prep =
                tokio::spawn(
                    async move { super::super::prepare::before_review(&prep_app, "t2").await },
                );
            wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
            assert!(app.merge_gate.try_lock().is_ok());
            let record = get_record(State(app.clone()), UrlPath("t2".into()))
                .await
                .unwrap()
                .0;
            assert!(
                record
                    .reason
                    .unwrap()
                    .starts_with("Waiting for a check slot")
            );
            assert!(
                record
                    .blockers
                    .iter()
                    .all(|reason| !reason.contains("review has not passed"))
            );
            let draining_app = app.clone();
            let draining = tokio::spawn(async move { drain(&draining_app).await });
            wait_for(|| slot_pool(&app).status().unwrap().waiting == 2).await;
            assert_eq!(
                slot_pool(&app).status().unwrap().positions[0].0,
                format!("{}#t1", app.repo.display())
            );
            wait_for(|| {
                app.task("t1")
                    .unwrap()
                    .merge
                    .unwrap()
                    .reason
                    .is_some_and(|reason| reason.starts_with("Waiting for a check slot"))
            })
            .await;
            assert!(app.merge_gate.try_lock().is_ok());
            for id in ["t1", "t2", "t3"] {
                assert!(
                    app.check_lock(id).try_lock_owned().is_err(),
                    "{id} must stay serialized"
                );
            }
            std::fs::write(path("t3").join(".treadle/release"), "").unwrap();
            wait_for(|| path("t1").join(".treadle/check-started").exists()).await;
            assert!(!path("t2").join(".treadle/check-started").exists());
            assert!(app.merge_gate.try_lock().is_ok());
            std::fs::write(path("t1").join(".treadle/release"), "").unwrap();
            wait_for(|| path("t2").join(".treadle/check-started").exists()).await;
            crate::test_wait::timeout(draining)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert!(app.merge_gate.try_lock().is_ok());
            std::fs::write(path("t2").join(".treadle/release"), "").unwrap();
            assert!(worker.await.unwrap().0.report.unwrap().passed());
            assert!(
                crate::test_wait::timeout(prep)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap()
            );
            assert_eq!(
                app.task("t1").unwrap().merge.unwrap().state,
                MergeState::Merged
            );
            let order = std::fs::read_to_string(app.dot.join("order")).unwrap();
            assert_eq!(
                order.lines().collect::<Vec<_>>(),
                [
                    path("t3").to_str().unwrap(),
                    path("t1").to_str().unwrap(),
                    path("t2").to_str().unwrap()
                ]
            );
        }
    }

    #[tokio::test]
    async fn train_checks_in_parallel_and_reuses_the_speculative_tree() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command(format!(
            "echo start:$PWD >> '{0}/events'; touch '{0}/'$(test -f t2.txt && echo second || echo first); while [ ! -e '{0}/first' ] || [ ! -e '{0}/second' ]; do sleep 0.01; done; test -f new.txt; echo end:$PWD >> '{0}/events'",
            app.dot.display()
        )));
        config.write_atomic(&app.config_file).unwrap();
        queue(&app, &["t1", "t2"], true).await;
        crate::test_wait::timeout(drain(&app))
            .await
            .unwrap()
            .unwrap();
        let events = std::fs::read_to_string(app.dot.join("events")).unwrap();
        assert_eq!(
            events
                .lines()
                .filter(|line| line.starts_with("start:"))
                .count(),
            2,
            "{events}"
        );
        assert!(
            events
                .lines()
                .take(2)
                .all(|line| line.starts_with("start:")),
            "{events}"
        );
        assert!(events.contains("merges/train-1"));
        for id in ["t1", "t2"] {
            assert_eq!(
                app.task(id).unwrap().merge.unwrap().state,
                MergeState::Merged
            );
        }
        let checks = app.store.lock().unwrap().checks.clone();
        assert_eq!(checks.len(), 2);
        let started = ["t1", "t2"].map(|id| {
            app.shells
                .lock()
                .unwrap()
                .live
                .values()
                .find(|session| session.shell.task == id)
                .unwrap()
                .shell
                .check
                .as_ref()
                .unwrap()
                .started_at
        });
        assert!(started[0] <= checks[1].entries[0].at);
        assert!(started[1] <= checks[0].entries[0].at);
        assert_eq!(checks[1].tree, merge::tree(&app.repo).await.unwrap());
        assert!(app.repo.join("new.txt").exists() && app.repo.join("t2.txt").exists());
        assert!(!app.dot.join("merges/train-1").exists());
    }

    #[tokio::test]
    async fn cancellation_releases_a_guard_even_with_a_resolve_step() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        queue(&app, &["t1"], true).await;
        update(&app, "t1", |record| {
            record.resolve_step = Some("repair".into())
        })
        .unwrap();
        assert!(guarded(&app.task("t1").unwrap()));
        let _ = cancel(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert!(!guarded(&app.task("t1").unwrap()));
        assert!(
            app.task("t1")
                .unwrap()
                .merge
                .unwrap()
                .resolve_step
                .is_some()
        );
    }

    #[tokio::test]
    async fn completing_a_delivery_held_repair_lands_without_requeue() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        queue(&app, &["t1"], true).await;
        app.with_task("t1", |task| {
            let step = task.add_step("Resolve merge".into(), None);
            task.step_mut(&step.id).unwrap().kind = StepKind::Merge;
            task.merge.as_mut().unwrap().resolve_step = Some(step.id);
            Ok(())
        })
        .unwrap();
        hold(
            &app,
            "t1",
            MergeState::Conflicts,
            "Existing resolver could resume, but message delivery failed: draft",
        )
        .unwrap();
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        release_finished_repairs(&app);
        let task = app.task("t1").unwrap();
        assert!(!task.merge.as_ref().unwrap().held);
        assert_eq!(task.merge.as_ref().unwrap().stage, "waiting");
        assert_eq!(app.store.lock().unwrap().merge_queue.len(), 1);
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
    }

    #[tokio::test]
    async fn killed_unplanned_workspaces_wait_without_attempts_or_logs() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        for id in ["t2", "t3", "t4"] {
            add_workspace(&app, id).await;
        }
        for id in ["t1", "t2", "t3", "t4"] {
            let path = app.task(id).unwrap().worktree.unwrap();
            git::run_git(&path, &["reset", "--hard", "main"])
                .await
                .unwrap();
            app.with_task(id, |task| {
                task.dispatched_at = Some(1);
                task.exit_code = Some(137);
                Ok(())
            })
            .unwrap();
        }
        queue(&app, &["t1", "t2", "t3", "t4"], true).await;
        for _ in 0..3 {
            drain(&app).await.unwrap();
        }
        let Json(status) = status(State(app.clone())).await.unwrap();
        assert_eq!(status.queue.len(), 4);
        for item in status.queue {
            assert_eq!(
                item.merge.attempt, 0,
                "{} must not attempt empty merges",
                item.task
            );
            assert!(
                item.blockers
                    .iter()
                    .any(|reason| reason == WAITING_TO_START)
            );
            let _ = cancel(State(app.clone()), UrlPath(item.task))
                .await
                .unwrap();
        }
        assert!(!app.dot.join("merges").exists());
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
    }

    #[tokio::test]
    async fn cancellation_during_checks_finishes_without_landing_or_requeueing() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command(
            "touch .treadle/check-started; while [ ! -e .treadle/release ]; do sleep 0.02; done"
                .into(),
        ));
        config.write_atomic(&app.config_file).unwrap();
        let base = git::head_sha(&app.repo).await.unwrap();
        queue(&app, &["t1"], true).await;
        let worker = app.clone();
        let running = tokio::spawn(async move { drain(&worker).await });
        let path = app.task("t1").unwrap().worktree.unwrap();
        crate::test_wait::timeout(async {
            while !path.join(".treadle/check-started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let Json(record) = cancel(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert!(record.cancel_requested);
        std::fs::write(path.join(".treadle/release"), "").unwrap();
        running.await.unwrap().unwrap();
        drain(&app).await.unwrap();
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        assert_eq!(app.task("t1").unwrap().merge.unwrap().stage, "cancelled");
        assert_eq!(git::head_sha(&app.repo).await.unwrap(), base);
    }

    #[tokio::test]
    async fn finished_steps_with_nothing_to_land_wait_without_attempts_or_a_log() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        git::run_git(&path, &["reset", "--hard", "main"])
            .await
            .unwrap();
        app.with_task("t1", |task| {
            task.add_step("No changes needed".into(), None);
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        queue(&app, &["t1"], true).await;
        for _ in 0..3 {
            drain(&app).await.unwrap();
        }
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.attempt, 0);
        assert_eq!(record.reason.as_deref(), Some(WAITING_TO_START));
        assert!(!record.auto_stopped && record.queued);
        assert!(!app.dot.join("merges").exists());
    }

    #[tokio::test]
    async fn approved_planning_steps_need_no_merge_review_but_implementation_does() {
        for implementer in ["t1", "t2"] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            let mut config = app.reload_config();
            config.review.enabled = true;
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            app.with_task("t1", |task| {
                task.dispatched_at = Some(1);
                task.add_step("Plan the next work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.plan.state = crate::model::PlanState::Approved;
                task.plan.planning_steps = 1;
                Ok(())
            })
            .unwrap();
            if implementer == "t2" {
                let mut guest = crate::daemon::test_support::task();
                guest.id = "t2".into();
                guest.workspace = Some("t1".into());
                guest.dispatched_at = Some(1);
                app.store.lock().unwrap().tasks.push(guest);
            }
            let owner = app.task("t1").unwrap();
            assert_eq!(app.phase(&owner), "done");
            assert!(readiness(&app, &owner, true).is_empty());
            assert_eq!(reason(&app, &owner, &[]), None);
            assert!(work_ready(&app, &owner).await);

            app.with_task(implementer, |task| {
                task.add_step("Implement the plan".into(), None);
                Ok(())
            })
            .unwrap();
            assert!(!work_ready(&app, &app.task("t1").unwrap()).await);
            app.with_task(implementer, |task| {
                task.steps.last_mut().unwrap().status = StepStatus::Done;
                Ok(())
            })
            .unwrap();
            let owner = app.task("t1").unwrap();
            assert!(!work_ready(&app, &owner).await);
            assert!(
                reason(&app, &owner, &readiness(&app, &owner, true))
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("waiting for review")
            );
            app.with_task(implementer, |task| {
                task.review = Some(
                    serde_json::from_value(serde_json::json!({
                        "reviewer":"reviewer", "state":"passed", "at_steps":task.work_steps(),
                        "requested_at":1, "finished_at":2
                    }))
                    .unwrap(),
                );
                Ok(())
            })
            .unwrap();
            let owner = app.task("t1").unwrap();
            assert!(work_ready(&app, &owner).await);
            assert!(readiness(&app, &owner, true).is_empty());
            assert_eq!(reason(&app, &owner, &[]), None);
        }
    }

    #[tokio::test]
    async fn short_reasons_prioritize_activity_steps_review_and_guest_blockers() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            Ok(())
        })
        .unwrap();
        let phrase = || {
            let task = app.task("t1").unwrap();
            reason(&app, &task, &readiness(&app, &task, true)).unwrap()
        };
        assert_eq!(phrase(), "Steps not finished");
        app.compacting.lock().unwrap().insert("t1".into());
        assert_eq!(phrase(), "Still working");
        app.compacting.lock().unwrap().clear();
        let terminal = crate::daemon::test_support::test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert("t1".into(), terminal.clone());
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(crate::model::AgentState::Waiting, now_ms()),
        );
        assert_eq!(phrase(), "Needs you");
        terminal.kill_and_wait().await;
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        assert_eq!(phrase(), "Waiting for review");
        for (state, expected) in [
            (crate::review::ReviewState::Running, "In review"),
            (crate::review::ReviewState::Changes, "Changes requested"),
        ] {
            app.with_task("t1", |task| {
                task.review = Some(crate::review::Review {
                    criteria: Vec::new(),
                    visual: None,
                    reviewer: "r".into(),
                    state,
                    summary: None,
                    at_steps: 1,
                    requested_at: 1,
                    finished_at: None,
                    pin: Default::default(),
                });
                Ok(())
            })
            .unwrap();
            assert_eq!(phrase(), expected);
        }
        app.with_task("t1", |task| {
            task.label = Some("report-pages".into());
            Ok(())
        })
        .unwrap();
        let mut guest = app.task("t1").unwrap();
        guest.id = "t119".into();
        guest.label = Some("Hidden agent label".into());
        guest.workspace = Some("t1".into());
        app.store.lock().unwrap().tasks.push(guest);
        app.starting.lock().unwrap().insert("t119".into());
        assert_eq!(phrase(), "report-pages still working");
        queue(&app, &["t1"], true).await;
        drain(&app).await.unwrap();
        let Json(status) = status(State(app.clone())).await.unwrap();
        let json = serde_json::to_value(status).unwrap();
        assert_eq!(
            json["queue"][0]["merge"]["reason"],
            "report-pages still working"
        );
        assert!(json["queue"][0]["blockers"].as_array().unwrap().len() > 1);
    }

    #[tokio::test]
    async fn cancelling_waiting_merge_persists_and_does_not_auto_requeue() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            Ok(())
        })
        .unwrap();
        queue(&app, &["t1"], true).await;
        drain(&app).await.unwrap();
        assert!(
            app.view(&app.task("t1").unwrap()).merge.unwrap().blockers[0].contains("open steps")
        );
        let busy_other_merge = app.merge_gate.lock().await;
        let _ = crate::test_wait::timeout(cancel(State(app.clone()), UrlPath("t1".into())))
            .await
            .unwrap()
            .unwrap();
        drop(busy_other_merge);
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        assert!(app.task("t1").unwrap().merge.unwrap().auto_stopped);
        assert!(
            cancel(State(app.clone()), UrlPath("t1".into()))
                .await
                .is_err()
        );
        let restored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(restored.tasks[0].merge.as_ref().unwrap().stage, "cancelled");
    }

    #[tokio::test]
    async fn armed_work_has_no_position_and_cancelled_is_never_queued() {
        use crate::pty::{Spawn, Terminal};
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.steps.clear();
            task.add_step("Build".into(), None);
            task.agent = Some(crate::model::Agent::Codex);
            task.dispatched_at = Some(now_ms());
            Ok(())
        })
        .unwrap();
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "printf 'Working (esc to interrupt)'; exec sleep 30".into(),
                ],
                cwd: &app.repo,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 80,
                rows: 24,
            },
            |_| {},
        )
        .unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        queue(&app, &["t1"], true).await;
        let Json(queue) = status(State(app.clone())).await.unwrap();
        let view = app.view(&app.task("t1").unwrap());
        assert_eq!(view.workspace_status.key, "working");
        assert_eq!(view.workspace_status.merge.key, "armed");
        assert_eq!(view.workspace_status, queue.queue[0].workspace_status);
        assert_eq!(queue.queue[0].merge_status, view.workspace_status.merge);
        let json = serde_json::to_value(&queue).unwrap();
        assert!(json["queue"][0]["position"].is_null());
        assert_eq!(json["queue"][0]["merge_status"]["key"], "armed");
        let _ = cancel(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        let cancelled = app.view(&app.task("t1").unwrap()).workspace_status;
        assert_eq!(cancelled.key, "working");
        assert_eq!(cancelled.merge.key, "cancelled");
        assert_eq!(cancelled.merge.position, None);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn automatic_landing_is_opt_in_and_stops_once_on_check_failure() {
        for mode in [
            merge::Auto::Off,
            merge::Auto::Land,
            merge::Auto::LandAndSettle,
        ] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            app.with_task("t1", |task| {
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.review = Some(crate::review::Review {
                    reviewer: "r1".into(),
                    state: crate::review::ReviewState::Passed,
                    summary: Some("Passed".into()),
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
            config.merge.auto = mode;
            config.review.enabled = true;
            config.merge.check = Some(Checks::Command("true".into()));
            config.write_atomic(&app.config_file).unwrap();
            app.reload_config();
            drain(&app).await.unwrap();
            let task = app.task("t1").unwrap();
            if mode == merge::Auto::Off {
                assert!(task.merge.is_none());
            } else {
                assert_eq!(task.merge.unwrap().state, MergeState::Merged);
                assert_eq!(task.settled, mode == merge::Auto::LandAndSettle);
            }
        }
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let mut config = app.reload_config();
        config.merge.auto = merge::Auto::Land;
        config.merge.check = Some(Checks::Command("echo broken; exit 1".into()));
        config.recovery.check_main_on_failure = false;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        drain(&app).await.unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert!(record.held && record.auto_stopped && !record.queued);
        assert!(record.resolve_step.is_none());
        let messages = record.messages;
        drain(&app).await.unwrap();
        assert_eq!(app.task("t1").unwrap().merge.unwrap().messages, messages);
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
    }

    #[tokio::test]
    async fn automatic_landing_counts_guest_work_in_an_empty_host() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut guest = app.task("t1").unwrap();
        guest.id = "guest".into();
        guest.workspace = Some("t1".into());
        guest.add_step("Guest implementation".into(), None);
        guest.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks.push(guest);
        let mut config = app.reload_config();
        config.merge.auto = merge::Auto::LandAndSettle;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        drain(&app).await.unwrap();
        let owner = app.task("t1").unwrap();
        assert!(owner.steps.is_empty() && owner.settled);
        assert_eq!(owner.merge.unwrap().state, MergeState::Merged);
    }

    #[tokio::test]
    async fn busy_reviewer_waits_after_resolution_and_lands_when_idle() {
        for race in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            app.with_task("t1", |task| {
                task.label = Some("report-pages".into());
                task.add_step("Work".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.add_step("Resolve merge".into(), None);
                task.steps[1].kind = StepKind::Merge;
                task.steps[1].status = StepStatus::Done;
                task.review = Some(crate::review::Review {
                    reviewer: "reviewer".into(),
                    state: crate::review::ReviewState::Passed,
                    at_steps: 1,
                    summary: Some("Passed".into()),
                    requested_at: 1,
                    finished_at: Some(2),
                    pin: Default::default(),
                    criteria: Vec::new(),
                    visual: None,
                });
                Ok(())
            })
            .unwrap();
            let mut reviewer = crate::daemon::test_support::task();
            reviewer.id = "reviewer".into();
            reviewer.label = Some("Review session".into());
            reviewer.workspace = Some("t1".into());
            reviewer.review_of = Some("t1".into());
            app.store.lock().unwrap().tasks.push(reviewer);
            queue(&app, &["t1"], true).await;
            update(&app, "t1", |record| {
                record.resolve_step = Some("2".into());
                record.automatic = true;
            })
            .unwrap();
            if race {
                let checking = app.check_lock("t1").lock_owned().await;
                let running = app.clone();
                let mut drain = tokio::spawn(async move { drain(&running).await });
                assert!(
                    // test-wait: timeout path; the drain must still be blocked.
                    tokio::time::timeout(Duration::from_millis(100), &mut drain)
                        .await
                        .is_err()
                );
                assert!(app.merge_gate.try_lock().is_ok());
                app.starting.lock().unwrap().insert("reviewer".into());
                drop(checking);
                drain.await.unwrap().unwrap();
            } else {
                let term = crate::daemon::test_support::test_terminal().await;
                app.terms
                    .lock()
                    .unwrap()
                    .insert("reviewer".into(), term.clone());
                app.agent_states.lock().unwrap().insert(
                    "reviewer".into(),
                    crate::monitor::HookState::new(crate::model::AgentState::Working, now_ms()),
                );
                drain(&app).await.unwrap();
                term.kill_and_wait().await;
            }
            let record = app.task("t1").unwrap().merge.unwrap();
            assert!(!record.held && !record.auto_stopped && record.queued);
            assert_eq!(record.state, MergeState::Queued);
            assert_eq!(record.attempt, 0);
            assert!(
                record
                    .blockers
                    .iter()
                    .any(|text| text.starts_with("report-pages is "))
            );
            app.starting.lock().unwrap().clear();
            drain(&app).await.unwrap();
            let record = app.task("t1").unwrap().merge.unwrap();
            assert_eq!(record.state, MergeState::Merged);
            assert!(!record.held);
        }
    }

    #[tokio::test]
    async fn reviewer_starting_during_checks_returns_to_waiting_after_resolution() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command(
            "touch .treadle/checking; while test ! -f .treadle/release; do sleep 0.01; done".into(),
        ));
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.label = Some("report-pages".into());
            task.add_step("Resolve merge".into(), None);
            task.steps[0].kind = StepKind::Merge;
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let mut reviewer = crate::daemon::test_support::task();
        reviewer.id = "reviewer".into();
        reviewer.label = Some("Review session".into());
        reviewer.workspace = Some("t1".into());
        reviewer.review_of = Some("t1".into());
        app.store.lock().unwrap().tasks.push(reviewer);
        queue(&app, &["t1"], true).await;
        update(&app, "t1", |record| record.resolve_step = Some("1".into())).unwrap();
        let running = app.clone();
        let pending = tokio::spawn(async move { drain(&running).await });
        crate::test_wait::timeout(async {
            while !path.join(".treadle/checking").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.starting.lock().unwrap().insert("reviewer".into());
        std::fs::write(path.join(".treadle/release"), "").unwrap();
        pending.await.unwrap().unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert!(record.queued && !record.held && record.error.is_none());
        assert_eq!(record.state, MergeState::Queued);
        assert!(
            record
                .blockers
                .iter()
                .any(|text| text == "report-pages is starting")
        );
        app.starting.lock().unwrap().clear();
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
    }

    #[tokio::test]
    async fn undispatched_queue_items_wait_and_dirty_blockers_do_not_list_files() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        app.with_task("t1", |task| {
            task.worktree = None;
            Ok(())
        })
        .unwrap();
        queue(&app, &["t1", "t2"], true).await;
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t2").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        let Json(view) = status(State(app.clone())).await.unwrap();
        assert_eq!(view.queue[0].blockers, [WAITING_TO_START]);
        assert_eq!(
            view.queue[0].merge.reason.as_deref(),
            Some(WAITING_TO_START)
        );

        let path = app.dot.join("worktrees/t1");
        app.with_task("t1", |task| {
            task.worktree = Some(path.clone());
            Ok(())
        })
        .unwrap();
        std::fs::write(path.join("file.txt"), "dirty\n").unwrap();
        let Json(preview) =
            super::super::preview::preview(State(app.clone()), UrlPath("t1".into()))
                .await
                .unwrap();
        assert_eq!(
            serde_json::to_value(preview).unwrap()["blockers"],
            serde_json::json!(["task worktree has uncommitted changes"])
        );
    }

    #[tokio::test]
    async fn dirty_default_checkout_is_stored_named_and_clears_when_clean() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        queue(&app, &["t1"], true).await;
        std::fs::write(dir.0.join("file.txt"), "dirty base\n").unwrap();
        drain(&app).await.unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Queued);
        assert_eq!(
            record.blockers,
            ["Default has uncommitted changes: file.txt"]
        );
        assert_eq!(record.reason.as_deref(), Some("Waiting"));
        let stored_at = record.blockers_at.expect("blocker change is timed");

        // The state view reads the stored record and runs no git.
        let worktree = app.task("t1").unwrap().worktree.unwrap();
        let _ = app.state_view();
        let calls = (git::git_calls(&app.repo), git::git_calls(&worktree));
        let state = app.state_view();
        assert_eq!(
            (git::git_calls(&app.repo), git::git_calls(&worktree)),
            calls,
            "no git per state request"
        );
        let task = state.tasks.iter().find(|task| task.id == "t1").unwrap();
        assert_eq!(
            task.merge.as_ref().unwrap().blockers,
            ["Default has uncommitted changes: file.txt"]
        );
        let shown = &task.workspace_status;
        assert_eq!(
            (shown.key.as_str(), shown.name.as_str()),
            ("merge_queued", "Waiting")
        );
        assert_eq!(shown.detail, "Default has uncommitted changes: file.txt");
        assert_eq!(
            shown.merge.line(),
            "Waiting: Default has uncommitted changes: file.txt"
        );
        let Json(listed) = status(State(app.clone())).await.unwrap();
        assert_eq!(listed.queue[0].merge_status, shown.merge);

        // An unchanged blocker keeps its time.
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().blockers_at,
            Some(stored_at)
        );

        git::run_git(&app.repo, &["checkout", "--", "file.txt"])
            .await
            .unwrap();
        drain(&app).await.unwrap();
        let record = app.task("t1").unwrap().merge.unwrap();
        assert_eq!(record.state, MergeState::Merged);
        assert!(record.blockers.is_empty(), "{:?}", record.blockers);
        let shown =
            super::super::super::workspace_status::workspace_status(&app, &app.task("t1").unwrap());
        assert_eq!(shown.merge.key, "merged");
        assert!(shown.merge.detail.is_empty() && !shown.detail.contains("uncommitted"));
    }

    #[tokio::test]
    async fn three_requests_land_in_order_and_each_checks_its_integrated_tree() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        add_workspace(&app, "t3").await;
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command(format!(
            "git rev-parse 'HEAD^{{tree}}' >> '{}'",
            app.dot.join("order").display()
        )));
        config.write_atomic(&app.config_file).unwrap();
        queue(&app, &["t1", "t2"], false).await;
        queue(&app, &["t3"], false).await;
        drain(&app).await.unwrap();
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        let order = std::fs::read_to_string(app.dot.join("order")).unwrap();
        let mut checked = order.lines().map(str::to_owned).collect::<Vec<_>>();
        let mut landed = Vec::new();
        for id in ["t1", "t2", "t3"] {
            let record = app.task(id).unwrap().merge.unwrap();
            assert_eq!(record.state, MergeState::Merged);
            landed.push(
                git::run_git(
                    &app.repo,
                    &["rev-parse", &format!("{}^{{tree}}", record.commit.unwrap())],
                )
                .await
                .unwrap(),
            );
        }
        checked.sort();
        landed.sort();
        assert_eq!(checked, landed);
        assert_eq!(
            git::run_git(&app.repo, &["log", "--first-parent", "-3", "--format=%s"])
                .await
                .unwrap(),
            "Merge t3: Workspace\nMerge t2: Workspace\nMerge t1: Workspace"
        );
        let restored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(
            restored
                .tasks
                .iter()
                .filter(|task| task
                    .merge
                    .as_ref()
                    .is_some_and(|record| record.state == MergeState::Merged))
                .count(),
            3
        );
    }

    #[tokio::test]
    async fn when_ready_waits_for_steps_and_review_and_is_persisted() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            Ok(())
        })
        .unwrap();
        queue(&app, &["t1"], true).await;
        drain(&app).await.unwrap();
        assert_eq!(app.store.lock().unwrap().merge_queue.len(), 1);
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Queued
        );
        let Json(status) = status(State(app.clone())).await.unwrap();
        assert!(status.queue[0].blockers[0].contains("open steps"));
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Queued
        );
        app.with_task("t1", |task| {
            task.review = Some(crate::review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "r".into(),
                state: crate::review::ReviewState::Passed,
                summary: Some("pass".into()),
                at_steps: 1,
                requested_at: 1,
                finished_at: Some(2),
                pin: Default::default(),
            });
            Ok(())
        })
        .unwrap();
        drain(&app).await.unwrap();
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        let restored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert!(restored.merge_queue.is_empty());
    }

    #[tokio::test]
    async fn stopped_request_steps_aside_and_rejoins_once_after_repair() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Command("echo broken; exit 1".into()));
        config.recovery.check_main_on_failure = false;
        config.write_atomic(&app.config_file).unwrap();
        queue(&app, &["t1"], false).await;
        drain(&app).await.unwrap();
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        assert!(!app.task("t1").unwrap().merge.unwrap().queued);
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        config.merge.check = Some(Checks::Command("true".into()));
        config.write_atomic(&app.config_file).unwrap();
        assert!(
            super::super::prepare::before_review(&app, "t1")
                .await
                .unwrap()
        );
        assert_eq!(app.store.lock().unwrap().merge_queue.len(), 1);
        // A merge command by hand is still accepted and adds no second entry.
        queue(&app, &["t1"], false).await;
        assert_eq!(app.store.lock().unwrap().merge_queue.len(), 1);
        drain(&app).await.unwrap();
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
    }

    #[tokio::test]
    async fn conflict_steps_aside_and_when_ready_rejoins_at_front_after_resolution() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        commit(&app.repo, "file.txt", "main side\n").await;
        queue(&app, &["t1", "t2"], true).await;
        let Json(predicted) = status(State(app.clone())).await.unwrap();
        assert_eq!(predicted.queue[0].predicted_conflicts, vec!["file.txt"]);
        assert!(app.task("t1").unwrap().steps.is_empty());
        assert!(app.merge_resolving.lock().unwrap().is_empty());
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Conflicts
        );
        assert_eq!(
            app.task("t2").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        assert_eq!(
            app.store
                .lock()
                .unwrap()
                .merge_queue
                .iter()
                .map(|item| item.task.as_str())
                .collect::<Vec<_>>(),
            vec!["t1"]
        );
        add_workspace(&app, "t3").await;
        queue(&app, &["t3"], true).await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        assert!(git::run_git(&path, &["merge", "main"]).await.is_err());
        commit(&path, "file.txt", "main side\nafter\nsecond\n").await;
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        let landed = git::run_git(&app.repo, &["log", "--first-parent", "--format=%s"])
            .await
            .unwrap();
        assert!(
            landed.find("Merge t3:").unwrap() < landed.find("Merge t1:").unwrap(),
            "resolved t1 must land before ordinary t3: {landed}"
        );
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
    }
}

#[cfg(all(test, unix))]
pub(super) mod resolver_tests {
    use super::*;
    use crate::config::{Approval, Profile};
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::model::{Agent, AgentState};
    use crate::pty::{Spawn, Terminal};

    pub(in crate::daemon::merges) async fn runner(
        app: &Shared,
        mode: &str,
    ) -> (PathBuf, std::sync::Arc<Terminal>) {
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Claude);
            task.run.hibernated = true;
            task.run.session = Some(crate::model::Session {
                agent: Agent::Claude,
                id: "planner-session".into(),
            });
            Ok(())
        })
        .unwrap();
        let host = app.task("t1").unwrap();
        let mut guest = crate::daemon::test_support::task();
        guest.id = "t2".into();
        guest.workspace = Some(host.id);
        guest.worktree = host.worktree;
        guest.agent = Some(Agent::Codex);
        guest.dispatched_at = Some(10);
        guest.add_step("Implement the plan".into(), None);
        guest.steps[0].status = StepStatus::Done;
        guest.steps[0].completed_at = Some(20);
        guest.last_step_kind = Some(StepKind::Work);
        let events = app.dot.join("runner.jsonl");
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/usr/bin/python3",
                args: &[
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data/message_agent.py")
                        .display()
                        .to_string(),
                    "codex".into(),
                    mode.into(),
                    events.display().to_string(),
                ],
                cwd: guest.worktree.as_deref().unwrap(),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 160,
                rows: 40,
            },
            |_| {},
        )
        .unwrap();
        app.store.lock().unwrap().tasks.push(guest);
        app.terms.lock().unwrap().insert("t2".into(), term.clone());
        app.agent_states.lock().unwrap().insert(
            "t2".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        crate::test_wait::timeout(async {
            while !term.read_screen(0, 0).bracketed_paste {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        (events, term)
    }

    pub(in crate::daemon::merges) async fn wait_resolution(app: &Shared) {
        crate::test_wait::timeout(async {
            while app.merge_resolving.lock().unwrap().contains("t1") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn latest_resumable_implementer_precedes_the_host() {
        let app = crate::daemon::test_support::app();
        let host = crate::daemon::test_support::task();
        let guest = |id: &str, at| {
            let mut task = host.clone();
            task.id = id.into();
            task.workspace = Some(host.id.clone());
            task.dispatched_at = Some(at);
            task.run.session = Some(crate::model::Session {
                agent: Agent::Codex,
                id: id.into(),
            });
            task.add_step("Implement".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.steps[0].completed_at = Some(at);
            task
        };
        let older = guest("older", 10);
        let newest = guest("newest", 20);
        let mut reviewer = guest("reviewer", 30);
        reviewer.review_of = Some(host.id.clone());
        let mut fallback = guest("fallback", 40);
        fallback.merge_of = Some(host.id.clone());
        let mut stopped = guest("stopped", 50);
        stopped.run.stopped = true;
        let mut exited = guest("exited", 60);
        exited.run.session = None;
        let mut settled = guest("settled", 70);
        settled.settled = true;
        let mut pending = guest("pending", 80);
        pending.steps[0].status = StepStatus::Pending;
        let mut other_workspace = guest("elsewhere", 90);
        other_workspace.workspace = Some("other".into());
        app.store.lock().unwrap().tasks = vec![
            host.clone(),
            newest,
            older,
            reviewer,
            fallback,
            stopped,
            exited,
            settled,
            pending,
            other_workspace,
        ];
        assert_eq!(resolution_targets(&app, &host), ["newest", "older", "t1"]);
    }

    #[tokio::test]
    async fn workspace_repairs_go_to_idle_runner_and_keep_the_step_on_the_planner() {
        for fix in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            let (events, term) = runner(&app, "idle").await;
            resolve(
                &app,
                &app.task("t1").unwrap(),
                "main",
                if fix {
                    MergeState::CheckFailed
                } else {
                    MergeState::Conflicts
                },
                "file.txt",
                fix,
                None,
            )
            .await
            .unwrap();
            wait_resolution(&app).await;
            let host = app.task("t1").unwrap();
            let record = host.merge.as_ref().unwrap();
            assert_eq!(record.resolver.as_deref(), Some("t2"));
            assert!(!record.fallback_used);
            assert_short(&received_text(&events));
            assert!(host.run.hibernated);
            assert_eq!(host.run.wakes, 0);
            assert_eq!(host.steps.last().unwrap().kind, StepKind::Merge);
            assert_eq!(app.task("t2").unwrap().steps.len(), 1);
            assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn runner_delivery_failure_retries_on_host_without_waking_the_planner() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let (_events, term) = runner(&app, "draft").await;
        resolve(
            &app,
            &app.task("t1").unwrap(),
            "main",
            MergeState::Conflicts,
            "file.txt",
            false,
            None,
        )
        .await
        .unwrap();
        wait_resolution(&app).await;
        let host = app.task("t1").unwrap();
        assert_eq!(host.run.delivery_retries.len(), 1);
        let pending = &host.run.delivery_retries[0];
        assert_eq!(pending.target, "t2");
        assert_eq!(
            pending.purpose,
            crate::model::DeliveryPurpose::Merge {
                step: host.merge.as_ref().unwrap().resolve_step.clone().unwrap(),
            }
        );
        assert!(host.run.hibernated);
        assert_eq!(host.run.wakes, 0);
        assert!(!host.merge.unwrap().fallback_used);
        assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
        term.kill_and_wait().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn paused_runner_wakes_before_receiving_the_host_repair() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let (events, term) = runner(&app, "idle").await;
        term.pause().unwrap();
        app.with_run("t2", |run| {
            run.hibernated = true;
            run.paused = true;
        })
        .unwrap();
        resolve(
            &app,
            &app.task("t1").unwrap(),
            "main",
            MergeState::Conflicts,
            "file.txt",
            false,
            None,
        )
        .await
        .unwrap();
        wait_resolution(&app).await;
        assert_short(&received_text(&events));
        let runner = app.task("t2").unwrap();
        assert_eq!(runner.run.wakes, 1);
        assert!(!runner.run.hibernated);
        assert!(!term.paused());
        assert!(app.task("t1").unwrap().run.hibernated);
        term.kill_and_wait().await;
    }

    pub(in crate::daemon::merges) fn received_text(path: &std::path::Path) -> String {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                (event["event"] == "text").then(|| event["value"].as_str().unwrap().to_owned())
            })
            .collect()
    }

    pub(in crate::daemon::merges) fn assert_short(text: &str) {
        assert!(
            text.contains("file.txt") && text.contains("treadle check"),
            "{text}"
        );
        assert!(
            text.contains("treadle step done") && text.contains("--task t1"),
            "{text}"
        );
        for excluded in [
            "Keep both sides of the feature",
            "Feature implemented",
            "Task spec:",
            "Step summaries:",
        ] {
            assert!(!text.contains(excluded), "{text}");
        }
    }

    pub(super) fn profile(app: &App) {
        let mut config = app.reload_config();
        config.profiles.insert(
            "repair".into(),
            Profile {
                approve_plan: Default::default(),
                review: None,
                computer_use: false,
                agent: Agent::Shell,
                model: None,
                args: vec!["-c".into(), "printf fresh-resolver; exec sleep 30".into()],
                approval: Approval::Ask,
                about: "fixture resolver".into(),
            },
        );
        config.merge.resolve_timeout = 0;
        config.write_atomic(&app.config_file).unwrap();
        app.reload_config();
        app.with_task("t1", |task| {
            task.profile = Some("repair".into());
            task.agent = Some(Agent::Codex);
            task.prompt = "Keep both sides of the feature".into();
            task.add_step("Feature".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.steps[0].summary = Some("Feature implemented".into());
            Ok(())
        })
        .unwrap();
    }

    async fn wait_for_guest(app: &Shared) -> String {
        crate::test_wait::timeout(async {
            loop {
                if let Some(id) = app
                    .task("t1")
                    .unwrap()
                    .merge
                    .and_then(|record| record.resolver)
                {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn missing_original_starts_fresh_guest_with_profile_spec_and_step_summaries() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        profile(&app);
        let task = app.task("t1").unwrap();
        resolve(
            &app,
            &task,
            "main",
            MergeState::Conflicts,
            "file.txt",
            false,
            None,
        )
        .await
        .unwrap();
        let id = wait_for_guest(&app).await;
        let guest = app.task(&id).unwrap();
        assert_eq!(guest.profile.as_deref(), Some("repair"));
        assert_eq!(guest.workspace.as_deref(), Some("t1"));
        assert_eq!(guest.merge_of.as_deref(), Some("t1"));
        let brief = std::fs::read_to_string(
            guest
                .worktree
                .as_ref()
                .unwrap()
                .join(".treadle")
                .join(guest.brief_name()),
        )
        .unwrap();
        assert!(brief.contains("Do not add guest work steps"));
        assert!(!brief.contains("No steps planned yet"));
        assert_eq!(guest.worktree, task.worktree);
        for text in [
            "file.txt",
            "Keep both sides",
            "Feature implemented",
            "treadle check",
            "--task t1",
        ] {
            assert!(guest.prompt.contains(text), "{}", guest.prompt);
        }
        if let Some(term) = app.term(&id) {
            term.kill_and_wait().await;
        }
        schedule_resolvers(&app);
        crate::test_wait::timeout(async {
            while !app.task("t1").unwrap().merge.unwrap().held {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            app.store.lock().unwrap().tasks.len(),
            2,
            "a failed fallback cannot create another guest"
        );
    }

    #[tokio::test]
    async fn verified_tell_keeps_existing_agent_and_holds_on_timeout() {
        for fix in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            profile(&app);
            let events = dir.0.join("received.jsonl");
            let task = app.task("t1").unwrap();
            let term = Terminal::spawn_hosted(
                Spawn {
                    program: "/usr/bin/python3",
                    args: &[
                        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                            .join("tests/data/message_agent.py")
                            .display()
                            .to_string(),
                        "codex".into(),
                        "idle".into(),
                        events.display().to_string(),
                    ],
                    cwd: task.worktree.as_deref().unwrap(),
                    env: &[("PATH".into(), "/usr/bin:/bin".into())],
                    cols: 160,
                    rows: 40,
                },
                |_| {},
            )
            .unwrap();
            app.terms.lock().unwrap().insert("t1".into(), term.clone());
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(AgentState::Idle, now_ms()),
            );
            crate::test_wait::timeout(async {
                while !term.read_screen(0, 0).bracketed_paste {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            resolve(
                &app,
                &task,
                "main",
                if fix {
                    MergeState::CheckFailed
                } else {
                    MergeState::Conflicts
                },
                "Conflicted files:\nfile.txt\nother.rs",
                fix,
                None,
            )
            .await
            .unwrap();
            crate::test_wait::timeout(async {
                loop {
                    let received = std::fs::read_to_string(&events).unwrap_or_default();
                    if received.contains("file.txt")
                        && received.contains("other.rs")
                        && !app.merge_resolving.lock().unwrap().contains("t1")
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            let received = received_text(&events);
            assert_short(&received);
            let record = app.task("t1").unwrap().merge.unwrap();
            assert_eq!(received, record.resolve_message.unwrap());
            assert!(
                record
                    .resolve_brief
                    .unwrap()
                    .contains("Feature implemented")
            );
            assert!(received.starts_with(if fix {
                "Fix checks"
            } else {
                "Resolve merge with main"
            }));
            assert_eq!(
                app.store.lock().unwrap().tasks.len(),
                1,
                "verified delivery must use the original first"
            );
            schedule_resolvers(&app);
            assert!(app.task("t1").unwrap().merge.unwrap().held);
            assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
            assert!(
                term.exit_code().is_none(),
                "a responsive session is not replaced by another agent"
            );
            term.kill_and_wait().await;
        }
    }
}

#[cfg(test)]
mod policy_tests {
    use super::tests::{add_workspace, commit, queue};
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::merge::{Checks, Entry};

    async fn repair(app: &App) {
        let path = app.task("t1").unwrap().worktree.unwrap();
        assert!(git::run_git(&path, &["merge", "main"]).await.is_err());
        commit(&path, "file.txt", "main side\nafter\nsecond\n").await;
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn ready_work_passes_guards_that_are_working_or_waiting_for_review() {
        for working in [false, true] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            add_workspace(&app, "t2").await;
            let two = app.task("t2").unwrap().worktree.unwrap();
            commit(&two, "file.txt", "ready task\n").await;
            app.with_task("t1", |task| {
                task.review_enabled = Some(true);
                task.add_step("Work".into(), None);
                task.steps[0].status = if working {
                    StepStatus::InProgress
                } else {
                    StepStatus::Done
                };
                task.add_step("Resolve merge".into(), None);
                task.steps[1].kind = StepKind::Merge;
                task.merge = Some(Record {
                    resolve_step: Some("2".into()),
                    ready_at: Some(1),
                    changed_files: vec!["file.txt".into()],
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
            queue(&app, &["t1", "t2"], true).await;
            app.merge_resolving.lock().unwrap().insert("t1".into());
            assert!(
                overlap_blockers(&app, &app.task("t2").unwrap())
                    .await
                    .unwrap()
                    .is_empty()
            );
            drain(&app).await.unwrap();
            assert_eq!(
                app.task("t2").unwrap().merge.unwrap().state,
                MergeState::Merged
            );
            assert!(!app.task("t1").unwrap().merge.unwrap().held);
        }
    }

    #[tokio::test]
    async fn held_conflicted_and_failed_items_leave_the_numbering_with_or_without_a_repair() {
        for state in [
            MergeState::Queued,
            MergeState::Conflicts,
            MergeState::CheckFailed,
        ] {
            for repair in [None, Some("repair".to_string())] {
                let dir = TestDir::new();
                let app = git_workspace(&dir).await;
                add_workspace(&app, "t2").await;
                queue(&app, &["t1", "t2"], true).await;
                update(&app, "t1", |record| {
                    record.state = state;
                    record.held = state == MergeState::Queued;
                    record.resolve_step = repair.clone();
                })
                .unwrap();
                landing_order(&app).await.unwrap();
                assert_eq!(app.task("t1").unwrap().merge.unwrap().position, None);
                assert_eq!(app.task("t2").unwrap().merge.unwrap().position, Some(1));
                assert_eq!(
                    app.view(&app.task("t2").unwrap()).workspace_status.name,
                    "Queued #1"
                );
                assert_eq!(
                    app.view(&app.task("t1").unwrap()).workspace_status.colour,
                    crate::workspace_status::ColourRole::Amber
                );
            }
        }
    }

    #[tokio::test]
    async fn when_ready_items_count_only_after_work_review_and_fixes_are_ready() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        for phase in ["working", "reviewing", "fixing"] {
            app.with_task("t1", |task| {
                task.steps.clear();
                task.add_step("Build".into(), None);
                task.review_enabled = Some(phase != "working");
                task.review = None;
                task.review_fix = Default::default();
                if phase != "working" { task.steps[0].status = StepStatus::Done; }
                if phase == "fixing" {
                    task.review_fix.sent_for = Some("r1".into());
                    task.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"r1","state":"changes","at_steps":1,"requested_at":1})).unwrap());
                }
                Ok(())
            }).unwrap();
            queue(&app, &["t1", "t2"], true).await;
            landing_order(&app).await.unwrap();
            assert_eq!(
                app.task("t1").unwrap().merge.unwrap().position,
                None,
                "{phase}"
            );
            assert_eq!(
                app.task("t2").unwrap().merge.unwrap().position,
                Some(1),
                "{phase}"
            );
        }
        app.with_task("t1", |task| {
            task.review_enabled = Some(false);
            task.review_fix = Default::default();
            task.review = None;
            Ok(())
        })
        .unwrap();
        landing_order(&app).await.unwrap();
        assert_eq!(app.task("t1").unwrap().merge.unwrap().position, Some(2));
        assert_eq!(
            app.view(&app.task("t1").unwrap()).workspace_status.name,
            "Queued #2"
        );
    }

    #[tokio::test]
    async fn ready_order_survives_requeue_and_is_used_for_overlapping_work() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        let two = app.task("t2").unwrap().worktree.unwrap();
        commit(&two, "file.txt", "ready first\n").await;
        app.with_task("t1", |task| {
            task.add_step("Work".into(), None);
            Ok(())
        })
        .unwrap();
        queue(&app, &["t1", "t2"], true).await;
        assert_eq!(landing_order(&app).await.unwrap()[0].task, "t2");
        let Json(view) = status(State(app.clone())).await.unwrap();
        let json = serde_json::to_value(view).unwrap();
        assert_eq!(json["queue"][0]["task"], "t2");
        assert_eq!(json["queue"][0]["position"], 1);
        assert_eq!(json["queue"][0]["merge"]["reason"], "Queued #1");
        assert_eq!(
            json["queue"][1]["merge"]["position"],
            serde_json::Value::Null
        );
        assert_eq!(json["queue"][1]["merge"]["reason"], "Steps not finished");
        let first = app.task("t2").unwrap().merge.unwrap().ready_at;
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        update(&app, "t2", |record| record.held = true).unwrap();
        queue(&app, &["t2"], true).await;
        assert_eq!(app.store.lock().unwrap().merge_queue[1].task, "t2");
        assert_eq!(landing_order(&app).await.unwrap()[0].task, "t2");
        assert_eq!(app.task("t2").unwrap().merge.unwrap().ready_at, first);
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t2").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Conflicts
        );
    }

    #[tokio::test]
    async fn overlaps_wait_while_unrelated_work_lands_then_repaired_item_lands_first() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        add_workspace(&app, "t3").await;
        app.with_task("t1", |task| {
            task.label = Some("report-pages".into());
            Ok(())
        })
        .unwrap();
        let overlap = app.task("t3").unwrap().worktree.unwrap();
        commit(&overlap, "file.txt", "third side\n").await;
        let untouched = git::head_sha(&overlap).await.unwrap();
        commit(&app.repo, "file.txt", "main side\n").await;
        queue(&app, &["t1", "t3", "t2"], true).await;
        app.merge_resolving.lock().unwrap().insert("t1".into());
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().merge.unwrap().state,
            MergeState::Conflicts
        );
        assert_eq!(
            app.task("t2").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        assert_eq!(
            app.task("t3").unwrap().merge.unwrap().state,
            MergeState::Queued
        );
        assert!(app.task("t3").unwrap().steps.is_empty());
        assert_eq!(git::head_sha(&overlap).await.unwrap(), untouched);
        let Json(status) = status(State(app.clone())).await.unwrap();
        let waiting = status.queue.iter().find(|item| item.task == "t3").unwrap();
        assert_eq!(waiting.position, Some(1));
        assert_eq!(waiting.merge.reason.as_deref(), Some("Queued #1"));
        assert!(waiting.blockers.is_empty());
        assert!(waiting.merge.blockers.is_empty());
        assert!(
            waiting
                .merge
                .messages
                .iter()
                .any(|text| text.contains("held behind report-pages") && text.contains("file.txt"))
        );
        assert!(
            std::fs::read_to_string(waiting.merge.log.as_ref().unwrap())
                .unwrap()
                .contains("held behind report-pages")
        );
        let Json(record) = get_record(State(app.clone()), UrlPath("t3".into()))
            .await
            .unwrap();
        assert_eq!(record.reason.as_deref(), Some("Queued #1"));
        assert!(record.blockers.is_empty());
        let Json(preview) =
            super::super::preview::preview(State(app.clone()), UrlPath("t3".into()))
                .await
                .unwrap();
        let preview = serde_json::to_value(preview).unwrap();
        assert_eq!(preview["blockers"], serde_json::json!(["Queued #1"]));
        repair(&app).await;
        add_workspace(&app, "t4").await;
        queue(&app, &["t4"], true).await;
        drain(&app).await.unwrap();
        let resolved = app.task("t1").unwrap();
        assert_eq!(resolved.merge.as_ref().unwrap().state, MergeState::Merged);
        assert_eq!(resolved.steps.len(), 1);
        assert_eq!(resolved.merge.as_ref().unwrap().resolution_failures, 0);
        assert_eq!(
            app.task("t3").unwrap().merge.unwrap().state,
            MergeState::Conflicts,
            "overlap starts its own first round only after t1 lands"
        );
        assert_eq!(
            app.task("t4").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        let order = git::run_git(&app.repo, &["log", "--first-parent", "--format=%s"])
            .await
            .unwrap();
        assert!(order.find("Merge t4:").unwrap() < order.find("Merge report-pages:").unwrap());
    }

    #[tokio::test]
    async fn new_main_conflicts_get_three_rounds_without_another_work_review() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        app.with_task("t1", |task| {
            task.add_step("Reviewed work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            task.prepared_steps = 1;
            task.review = Some(crate::review::Review {
                reviewer: "reviewer".into(),
                state: crate::review::ReviewState::Passed,
                summary: Some("pass".into()),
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
        commit(&app.repo, "file.txt", "main side\n").await;
        queue(&app, &["t1"], true).await;
        app.merge_resolving.lock().unwrap().insert("t1".into());
        for round in 1..=3 {
            drain(&app).await.unwrap();
            let task = app.task("t1").unwrap();
            let record = task.merge.as_ref().unwrap();
            assert!(!record.held, "round {round}: {record:?}");
            assert_eq!(record.state, MergeState::Conflicts);
            assert_eq!(record.resolve_bases.len(), round);
            assert_eq!(task.steps.len(), round + 1);
            assert!(
                task.steps[1..]
                    .iter()
                    .all(|step| step.kind == StepKind::Merge)
            );
            assert_eq!(
                task.review.as_ref().unwrap().state,
                crate::review::ReviewState::Passed
            );
            assert_eq!(task.review.as_ref().unwrap().at_steps, task.work_steps());
            assert!(
                record
                    .resolve_message
                    .as_ref()
                    .unwrap()
                    .contains("run `treadle check`")
            );
            let path = task.worktree.unwrap();
            assert!(git::run_git(&path, &["merge", "main"]).await.is_err());
            commit(&path, "file.txt", &format!("resolved round {round}\n")).await;
            app.with_task("t1", |task| {
                task.steps.last_mut().unwrap().status = StepStatus::Done;
                task.last_step_kind = Some(StepKind::Merge);
                Ok(())
            })
            .unwrap();
            commit(&app.repo, "file.txt", &format!("main round {round}\n")).await;
        }
        drain(&app).await.unwrap();
        let task = app.task("t1").unwrap();
        let record = task.merge.as_ref().unwrap();
        assert!(record.held);
        assert!(
            record
                .error
                .as_ref()
                .unwrap()
                .starts_with("3 merge rounds used")
        );
        assert_eq!(task.steps.len(), 4);
        assert_eq!(task.work_steps(), 1);
        assert_eq!(task.review.unwrap().reviewer, "reviewer");
        let stored: crate::model::Store =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(
            stored.tasks[0].merge.as_ref().unwrap().resolve_bases,
            record.resolve_bases
        );
    }

    #[tokio::test]
    async fn same_main_conflicting_twice_holds_without_another_round() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        commit(&app.repo, "file.txt", "main side\n").await;
        queue(&app, &["t1"], true).await;
        app.merge_resolving.lock().unwrap().insert("t1".into());
        drain(&app).await.unwrap();
        // Closing the step without merging main leaves the same conflict.
        app.with_task("t1", |task| {
            task.steps.last_mut().unwrap().status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        drain(&app).await.unwrap();
        let task = app.task("t1").unwrap();
        let record = task.merge.as_ref().unwrap();
        assert!(record.held);
        assert!(
            record
                .error
                .as_ref()
                .unwrap()
                .starts_with("Conflicts again on the same main")
        );
        assert_eq!(task.steps.len(), 1);
    }

    #[tokio::test]
    async fn unrelated_semantic_break_after_resolution_stops_on_main_without_another_agent_round() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.merge.check = Some(Checks::Scoped(vec![Entry {
            paths: vec!["file.txt".into()],
            run: "test ! -e break.txt".into(),
            focused: None,
        }]));
        config.write_atomic(&app.config_file).unwrap();
        add_workspace(&app, "t2").await;
        let unrelated = app.task("t2").unwrap().worktree.unwrap();
        commit(&unrelated, "break.txt", "semantic break\n").await;
        commit(&app.repo, "file.txt", "main side\n").await;
        queue(&app, &["t1", "t2"], true).await;
        drain(&app).await.unwrap();
        assert_eq!(
            app.task("t2").unwrap().merge.unwrap().state,
            MergeState::Merged
        );
        repair(&app).await;
        drain(&app).await.unwrap();
        let held = app.task("t1").unwrap();
        let record = held.merge.as_ref().unwrap();
        assert!(record.held && !record.queued);
        assert!(record.main_failure.is_some());
        assert_eq!(record.stage, "main-failing");
        assert!(
            !app.store
                .lock()
                .unwrap()
                .merge_queue
                .iter()
                .any(|item| item.task == "t1")
        );
        assert_eq!(
            held.steps.len(),
            1,
            "failed post-resolution check cannot open another Fix checks round"
        );
        assert_eq!(
            std::fs::read_to_string(app.repo.join("file.txt")).unwrap(),
            "main side\n"
        );
    }

    #[tokio::test]
    async fn repaired_item_starts_its_missing_work_review_automatically() {
        let dir = TestDir::new();
        let mut app = git_workspace(&dir).await;
        crate::daemon::test_support::review_fixture(&mut app);
        let mut config = app.reload_config();
        config.review.enabled = true;
        config.review.profile = Some("codex".into());
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.dispatched_at = Some(1);
            task.add_step("Work".into(), None);
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Work);
            Ok(())
        })
        .unwrap();
        commit(&app.repo, "file.txt", "main side\n").await;
        assert!(
            !super::super::prepare::before_review(&app, "t1")
                .await
                .unwrap()
        );
        queue(&app, &["t1"], true).await;
        repair(&app).await;
        drain(&app).await.unwrap();
        let task = app.task("t1").unwrap();
        assert!(!task.merge.as_ref().unwrap().held);
        assert_eq!(task.merge.as_ref().unwrap().state, MergeState::Queued);
        assert!(
            readiness(&app, &task, true)
                .iter()
                .any(|reason| reason.contains("review has not passed"))
        );
        assert!(task.review.is_none());
        crate::daemon::test_support::await_review(&app, "t1").await;
    }

    #[tokio::test]
    async fn snapshot_keeps_deleted_or_renamed_paths_protected_and_earlier_guards_win() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        add_workspace(&app, "t2").await;
        let two = app.task("t2").unwrap().worktree.unwrap();
        commit(&two, "file.txt", "second\n").await;
        queue(&app, &["t1", "t2"], true).await;
        for (id, at) in [("t1", 1), ("t2", 2)] {
            app.with_task(id, |task| {
                task.merge = Some(Record {
                    resolve_step: Some("1".into()),
                    queued: true,
                    resolution_started_at: Some(at),
                    changed_files: vec!["file.txt".into()],
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
        }
        assert!(
            overlap_blockers(&app, &app.task("t1").unwrap())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !overlap_blockers(&app, &app.task("t2").unwrap())
                .await
                .unwrap()
                .is_empty()
        );
        let one = app.task("t1").unwrap().worktree.unwrap();
        git::run_git(&one, &["mv", "file.txt", "renamed.txt"])
            .await
            .unwrap();
        git::run_git(&one, &["commit", "--quiet", "-m", "Rename during repair"])
            .await
            .unwrap();
        let paths = changed_files(&app, &app.task("t1").unwrap()).await.unwrap();
        assert!(paths.contains(&"file.txt".into()) && paths.contains(&"renamed.txt".into()));
        assert!(
            !overlap_blockers(&app, &app.task("t2").unwrap())
                .await
                .unwrap()
                .is_empty()
        );
        std::fs::write(one.join("new-path.txt"), "new path during resolution").unwrap();
        add_workspace(&app, "t3").await;
        let three = app.task("t3").unwrap().worktree.unwrap();
        commit(&three, "new-path.txt", "other queued work").await;
        queue(&app, &["t3"], true).await;
        assert!(
            overlap_details(&app, &app.task("t3").unwrap())
                .await
                .unwrap()
                .iter()
                .any(|reason| reason.contains("new-path.txt"))
        );
        git::run_git(&one, &["add", "new-path.txt"]).await.unwrap();
        assert!(
            overlap_details(&app, &app.task("t3").unwrap())
                .await
                .unwrap()
                .iter()
                .any(|reason| reason.contains("new-path.txt"))
        );
    }
}

#[cfg(all(test, unix))]
mod session_tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, git_workspace};
    use crate::model::{Agent, Session};
    use crate::pty::{Spawn, Terminal};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    async fn wait_text(path: &std::path::Path, text: &str) {
        crate::test_wait::timeout(async {
            loop {
                if std::fs::read_to_string(path)
                    .unwrap_or_default()
                    .contains(text)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn exited_original_with_saved_session_resumes_and_receives_the_resolution() {
        for target in ["t1", "t2"] {
            let dir = TestDir::new();
            let mut app = git_workspace(&dir).await;
            Arc::get_mut(&mut app).unwrap().exe = dir.0.join("treadle");
            let events = dir.0.join("resumed.jsonl");
            let program = dir.0.join("claude");
            let fake =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\nexec /usr/bin/python3 '{}' claude idle '{}'\n",
                    fake.display(),
                    events.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            if target == "t2" {
                let mut guest = app.task("t1").unwrap();
                guest.id = target.into();
                guest.workspace = Some("t1".into());
                app.store.lock().unwrap().tasks.push(guest);
                app.with_task("t1", |task| {
                    task.run.hibernated = true;
                    task.agent = Some(Agent::Claude);
                    Ok(())
                })
                .unwrap();
            }
            app.with_task(target, |task| {
                task.prompt = "Keep both sides of the feature".into();
                task.add_step("Feature".into(), None);
                task.steps[0].status = StepStatus::Done;
                task.steps[0].summary = Some("Feature implemented".into());
                task.agent = Some(Agent::Claude);
                task.dispatched_at = Some(1);
                task.run.hibernated = true;
                task.run.session = Some(Session {
                    agent: Agent::Claude,
                    id: "original-session".into(),
                });
                Ok(())
            })
            .unwrap();
            resolve(
                &app,
                &app.task("t1").unwrap(),
                "main",
                MergeState::Conflicts,
                "file.txt",
                false,
                None,
            )
            .await
            .unwrap();
            wait_text(&events, "file.txt").await;
            super::resolver_tests::wait_resolution(&app).await;
            super::resolver_tests::assert_short(&super::resolver_tests::received_text(&events));
            assert_eq!(
                app.store.lock().unwrap().tasks.len(),
                if target == "t1" { 1 } else { 2 }
            );
            let task = app.task(target).unwrap();
            assert_eq!(task.run.session.as_ref().unwrap().id, "original-session");
            assert_eq!(task.run.wakes, 1);
            let host = app.task("t1").unwrap();
            let record = host.merge.unwrap();
            assert_eq!(
                record.resolver.as_deref(),
                (target != "t1").then_some(target)
            );
            assert!(!record.fallback_used);
            if target == "t2" {
                assert!(host.run.hibernated);
                assert_eq!(host.run.wakes, 0);
            }
            app.term(target).unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn resumed_fallback_receives_short_message_including_legacy_records() {
        for legacy in [false, true] {
            let dir = TestDir::new();
            let mut app = git_workspace(&dir).await;
            Arc::get_mut(&mut app).unwrap().exe = dir.0.join("treadle");
            super::resolver_tests::profile(&app);
            let events = dir.0.join("fallback.jsonl");
            let program = dir.0.join("claude");
            let fake =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/message_agent.py");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\nexec /usr/bin/python3 '{}' claude idle '{}'\n",
                    fake.display(),
                    events.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            app.merge_resolving.lock().unwrap().insert("t1".into());
            resolve(
                &app,
                &app.task("t1").unwrap(),
                "main",
                MergeState::Conflicts,
                "file.txt",
                false,
                None,
            )
            .await
            .unwrap();
            let record = app.task("t1").unwrap().merge.unwrap();
            let mut guest = crate::daemon::test_support::task();
            guest.id = "fallback".into();
            guest.workspace = Some("t1".into());
            guest.merge_of = Some("t1".into());
            guest.worktree = app.task("t1").unwrap().worktree;
            guest.prompt = record.resolve_brief.clone().unwrap();
            guest.agent = Some(Agent::Claude);
            guest.dispatched_at = Some(1);
            guest.run.hibernated = true;
            guest.run.session = Some(Session {
                agent: Agent::Claude,
                id: "fallback-session".into(),
            });
            app.store.lock().unwrap().tasks.push(guest);
            update(&app, "t1", |record| {
                record.resolver = Some("fallback".into());
                record.fallback_used = true;
                if legacy {
                    record.resolve_message = None;
                }
            })
            .unwrap();
            app.merge_resolving.lock().unwrap().remove("t1");
            schedule_resolvers(&app);
            wait_text(&events, "file.txt").await;
            let delivered = super::resolver_tests::received_text(&events);
            super::resolver_tests::assert_short(&delivered);
            assert_eq!(Some(delivered), record.resolve_message);
            assert_eq!(
                app.task("fallback").unwrap().prompt,
                record.resolve_brief.unwrap()
            );
            assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
            app.term("fallback").unwrap().kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn saved_session_that_exits_on_resume_retries_delivery_before_needing_you() {
        let dir = TestDir::new();
        let mut app = git_workspace(&dir).await;
        Arc::get_mut(&mut app).unwrap().exe = dir.0.join("treadle");
        super::resolver_tests::profile(&app);
        let program = dir.0.join("claude");
        std::fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.with_task("t1", |task| {
            task.agent = Some(Agent::Claude);
            task.dispatched_at = Some(1);
            task.run.session = Some(Session {
                agent: Agent::Claude,
                id: "cannot-resume".into(),
            });
            Ok(())
        })
        .unwrap();
        resolve(
            &app,
            &app.task("t1").unwrap(),
            "main",
            MergeState::Conflicts,
            "file.txt",
            false,
            None,
        )
        .await
        .unwrap();
        crate::test_wait::timeout(async {
            while app.task("t1").unwrap().run.delivery_retries.is_empty()
                || app.merge_resolving.lock().unwrap().contains("t1")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        app.config.lock().unwrap().recovery.delivery_retries = 1;
        let pending = app.task("t1").unwrap().run.delivery_retries[0].clone();
        super::super::delivery::retry(&app, "t1", pending.failed_at + 60_000)
            .await
            .unwrap();
        let task = app.task("t1").unwrap();
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
        assert_eq!(task.run.delivery_retries[0].retries, 1);
        assert!(task.run.delivery_retries[0].exhausted);
        let record = task.merge.unwrap();
        assert!(record.held);
        assert_eq!(record.held_for_step, None);
        assert!(!record.fallback_used);
        assert!(record.resolver.is_none());
        app.term("t1").unwrap().kill_and_wait().await;
    }

    #[tokio::test]
    async fn held_resolution_notifies_manager_once_and_never_opens_a_second_round() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let events = dir.0.join("manager.jsonl");
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/usr/bin/python3",
                args: &[
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("tests/data/message_agent.py")
                        .display()
                        .to_string(),
                    "codex".into(),
                    "idle".into(),
                    events.display().to_string(),
                ],
                cwd: &dir.0,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 160,
                rows: 40,
            },
            |_| {},
        )
        .unwrap();
        app.root.lock().unwrap().agent = Some(Agent::Codex);
        app.terms
            .lock()
            .unwrap()
            .insert(crate::daemon::ROOT.into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.read_screen(0, 0).bracketed_paste {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        app.merge_resolving.lock().unwrap().insert("t1".into());
        resolve(
            &app,
            &app.task("t1").unwrap(),
            "main",
            MergeState::Conflicts,
            "file.txt",
            false,
            None,
        )
        .await
        .unwrap();
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::Done;
            task.last_step_kind = Some(StepKind::Merge);
            Ok(())
        })
        .unwrap();
        resolve(
            &app,
            &app.task("t1").unwrap(),
            "main",
            MergeState::CheckFailed,
            "failed after resolution",
            true,
            None,
        )
        .await
        .unwrap();
        wait_text(&events, "merge held").await;
        resolve(
            &app,
            &app.task("t1").unwrap(),
            "main",
            MergeState::Conflicts,
            "another conflict",
            false,
            None,
        )
        .await
        .unwrap();
        schedule_resolvers(&app);
        let records: Vec<serde_json::Value> = std::fs::read_to_string(&events)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            records
                .iter()
                .filter(|record| record["event"] == "text")
                .count(),
            1
        );
        assert!(records.iter().any(|record| {
            record["value"].as_str().is_some_and(|text| {
                text.contains("Manager intervention required")
                    && !text.contains("Overlapping items")
            })
        }));
        assert_eq!(app.task("t1").unwrap().steps.len(), 1);
        assert!(app.task("t1").unwrap().merge.unwrap().held);
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
        term.kill_and_wait().await;
    }
}
