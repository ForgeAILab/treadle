use super::*;
use crate::agent_message::MessageAdapter;
use crate::model::{Agent, TaskStatus, now_ms};
use crate::pty::Terminal;
use crate::workspace_status::WaitAction;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::daemon) struct Request {
    after: Option<String>,
    #[serde(default)]
    cancel: bool,
}

pub(in crate::daemon) fn waiting(task: &TaskRecord) -> bool {
    task.stage.as_ref().is_some_and(|stage| {
        stage.kind == StageKind::Resume && (stage.queued || !stage.paused_agents.is_empty())
    })
}

pub(in crate::daemon) fn ensure_not_waiting(task: &TaskRecord) -> Result<(), ApiError> {
    if waiting(task) {
        return Err(conflict(format!(
            "{} is waiting; cancel its wait before adding or dispatching an agent",
            task.id
        )));
    }
    Ok(())
}

pub(in crate::daemon) fn input_allowed(app: &App, id: &str) -> Result<(), ApiError> {
    if id == super::super::ROOT {
        return Ok(());
    }
    let task = app.task(id)?;
    let owner = task
        .workspace
        .as_ref()
        .and_then(|id| app.task(id).ok())
        .unwrap_or(task);
    if owner
        .stage
        .as_ref()
        .is_some_and(|stage| stage.kind == StageKind::Resume && stage.queued)
    {
        return Err(conflict(format!(
            "{} is waiting; cancel its wait or use treadle start {} before waking it",
            owner.id, owner.id
        )));
    }
    Ok(())
}

fn members(app: &App, id: &str) -> Vec<TaskRecord> {
    let mut members: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| task.id == id || task.workspace.as_deref() == Some(id))
        .filter(|task| !task.settled && task.review_of.is_none() && task.merge_of.is_none())
        .cloned()
        .collect();
    members.sort_by(|a, b| a.id.cmp(&b.id));
    members
}

fn basic(app: &App, task: &TaskRecord, peer: &TaskRecord) -> Result<(), String> {
    if task.id == peer.id {
        return Err("A workspace cannot wait for itself.".into());
    }
    for candidate in [task, peer] {
        if candidate.id == super::super::ROOT
            || candidate.workspace.is_some()
            || candidate.review_of.is_some()
            || candidate.merge_of.is_some()
            || candidate.dispatched_at.is_none()
            || candidate.worktree.is_none()
            || candidate.branch.is_none()
        {
            return Err("Choose two dispatched workspace owners.".into());
        }
        if candidate.settled
            || candidate
                .merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Merged)
        {
            return Err(format!("{} is no longer active.", candidate.id));
        }
    }
    if task.worktree == peer.worktree {
        return Err("Choose workspaces with different worktrees.".into());
    }
    if task.setup.is_some()
        || task
            .merge
            .as_ref()
            .is_some_and(|merge| merge.queued || merge.state == crate::merge::State::Running)
    {
        return Err("Finish setup or cancel the queued merge before waiting.".into());
    }
    if app.shells.lock().unwrap().live.values().any(|session| {
        session.shell.task == task.id
            && session
                .shell
                .check
                .as_ref()
                .is_some_and(|check| check.passed.is_none())
    }) {
        return Err("Finish the active check before waiting.".into());
    }
    let mut seen = BTreeSet::new();
    let mut cursor = Some(peer.clone());
    while let Some(previous) = cursor {
        if previous.id == task.id || !seen.insert(previous.id.clone()) {
            return Err("The wait would form a dependency cycle.".into());
        }
        cursor = previous
            .stage
            .as_ref()
            .filter(|stage| stage.queued)
            .and_then(|stage| app.task(&stage.after).ok());
    }
    Ok(())
}

fn idle(app: &App, id: &str) -> Result<Vec<(TaskRecord, Arc<Terminal>)>, String> {
    let mut running = Vec::new();
    for task in members(app, id) {
        if task.run.hibernated {
            continue;
        }
        let Some(term) = app.term(&task.id).filter(|term| term.exit_code().is_none()) else {
            continue;
        };
        let agent = task
            .agent
            .or_else(|| task.run.session.as_ref().map(|session| session.agent))
            .ok_or_else(|| format!("{} has no known agent type.", task.id))?;
        if agent == Agent::Shell {
            continue;
        }
        if task
            .run
            .session
            .as_ref()
            .is_none_or(|session| session.id.trim().is_empty())
        {
            return Err(format!("{} has no resumable session yet.", task.id));
        }
        let busy = format!("{id} is working; wait until it is idle, then try again.");
        if app.compacting.lock().unwrap().contains(&task.id)
            || app.live_status(&task.id, Some(agent), Some(&term)) != TaskStatus::Idle
            || app.busy_indicator(Some(agent), &term.tail(16))
            || !term.quiet_for(now_ms(), 1500)
        {
            return Err(busy);
        }
        if app.blocking_prompt(&task.id, &term).is_some() {
            return Err(format!(
                "{} needs your response before it can wait.",
                task.id
            ));
        }
        let screen = term.read_screen(usize::MAX, 0);
        let adapter = MessageAdapter::new(agent)
            .ok_or_else(|| format!("{} has no verified composer.", task.id))?;
        let composer = adapter
            .composer(&screen)
            .ok_or_else(|| format!("{} has no verified composer.", task.id))?;
        if !composer.empty
            || !adapter.pending(&screen).is_empty()
            || app
                .wake_inputs
                .lock()
                .unwrap()
                .get(&task.id)
                .is_some_and(|queue| queue.active())
        {
            return Err(format!("{} has a draft or pending message.", task.id));
        }
        running.push((task, term));
    }
    Ok(running)
}

pub(in crate::daemon) fn action(app: &App, id: &str, after: &str) -> WaitAction {
    let result = (|| {
        let task = app.task(id).map_err(|error| error.1)?;
        if waiting(&task) {
            return Ok(true);
        }
        let peer = app.task(after).map_err(|error| error.1)?;
        basic(app, &task, &peer)?;
        idle(app, id)?;
        Ok(false)
    })();
    match result {
        Ok(cancel) => WaitAction {
            task: id.into(),
            after: after.into(),
            enabled: true,
            reason: None,
            cancel,
        },
        Err(reason) => WaitAction {
            task: id.into(),
            after: after.into(),
            enabled: false,
            reason: Some(reason),
            cancel: false,
        },
    }
}

pub(in crate::daemon) async fn set(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Request>,
) -> ApiResult<TaskView> {
    if crate::pty::Host::in_blocking_pool() {
        return set_blocking(State(app), UrlPath(id), Json(request)).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(set_blocking(State(app), UrlPath(id), Json(request)))
    })
    .await
}

async fn set_blocking(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Request>,
) -> ApiResult<TaskView> {
    if request.cancel == request.after.is_some() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "choose after or cancel".into(),
        ));
    }
    if request.cancel {
        return resume(&app, &id, false, false).await.map(Json);
    }
    let after = request.after.unwrap();
    let _graph = app.lifecycle("workspace-wait-graph").lock_owned().await;
    let task = app.task(&id)?;
    let peer = app.task(&after)?;
    basic(&app, &task, &peer).map_err(conflict)?;
    ensure_not_waiting(&task)?;
    app.verified_worktree(&task)
        .await?
        .ok_or_else(|| conflict("workspace is unavailable"))?;
    app.verified_worktree(&peer)
        .await?
        .ok_or_else(|| conflict("predecessor workspace is unavailable"))?;
    let own = task
        .worktree
        .as_ref()
        .unwrap()
        .canonicalize()
        .map_err(anyhow::Error::from)?;
    let other = peer
        .worktree
        .as_ref()
        .unwrap()
        .canonicalize()
        .map_err(anyhow::Error::from)?;
    if own == other {
        return Err(conflict("choose workspaces with different worktrees"));
    }
    let before = members(&app, &id);
    let mut locks = Vec::new();
    for task in &before {
        locks.push(
            app.lifecycle(&task.id)
                .try_lock_owned()
                .map_err(|_| conflict("workspace is changing; try again"))?,
        );
    }
    let _join = app
        .lifecycle(&format!("workspace:{id}"))
        .try_lock_owned()
        .map_err(|_| conflict("workspace membership is changing; try again"))?;
    let latest = members(&app, &id);
    if before.iter().map(|task| &task.id).collect::<Vec<_>>()
        != latest.iter().map(|task| &task.id).collect::<Vec<_>>()
    {
        return Err(conflict("workspace membership changed; try again"));
    }
    let task = app.task(&id)?;
    basic(&app, &task, &app.task(&after)?).map_err(conflict)?;
    ensure_not_waiting(&task)?;
    let running = idle(&app, &id).map_err(conflict)?;
    pause_all(&running)?;
    let resume_on_launch: BTreeMap<_, _> = running
        .iter()
        .map(|(task, _)| (task.id.clone(), task.run.resume_on_launch))
        .collect();
    let paused_agents: Vec<_> = running.iter().map(|(task, _)| task.id.clone()).collect();
    {
        let mut store = app.store.lock().unwrap();
        for saved in &mut store.tasks {
            if paused_agents.contains(&saved.id) {
                saved.run.paused = true;
                saved.run.hibernated = true;
                saved.run.resume_on_launch = false;
            }
            if saved.id == id {
                saved.stage = Some(WorkspaceStage {
                    kind: StageKind::Resume,
                    after: after.clone(),
                    queued: true,
                    paused_agents: paused_agents.clone(),
                    resume_on_launch: resume_on_launch.clone(),
                    ..Default::default()
                });
            }
        }
        app.persist(&store);
    }
    if let Err(error) = app.flush_store().await {
        for (old, term) in &running {
            let _ = term.resume();
            let _ = app.with_run(&old.id, |run| {
                run.paused = old.run.paused;
                run.hibernated = old.run.hibernated;
                run.resume_on_launch = old.run.resume_on_launch;
            });
        }
        app.with_task(&id, |saved| {
            saved.stage = task.stage;
            Ok(())
        })?;
        return Err(error);
    }
    Ok(Json(app.view(&app.task(&id)?)))
}

fn pause_all(running: &[(TaskRecord, Arc<Terminal>)]) -> Result<(), ApiError> {
    let mut paused: Vec<&Arc<Terminal>> = Vec::new();
    for (_, term) in running {
        if let Err(error) = term.pause() {
            for previous in paused {
                let _ = previous.resume();
            }
            return Err(conflict(format!("could not pause workspace: {error}")));
        }
        paused.push(term);
    }
    Ok(())
}

pub(super) fn reason(app: &App, after: &str) -> Option<String> {
    if app
        .task(after)
        .ok()
        .and_then(|task| task.merge)
        .is_some_and(|merge| merge.state == crate::merge::State::Merged)
    {
        None
    } else {
        super::blocked_reason(app, after)
    }
}

pub(super) fn ready(app: &App, task: &TaskRecord) -> bool {
    if task.settled {
        return false;
    }
    let Some(stage) = task
        .stage
        .as_ref()
        .filter(|stage| stage.kind == StageKind::Resume)
    else {
        return false;
    };
    if now_ms() < stage.retry_at {
        return false;
    }
    if !stage.queued {
        return !stage.paused_agents.is_empty();
    }
    reason(app, &stage.after).is_none()
        && app.task(&stage.after).is_ok_and(|peer| {
            peer.merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Merged)
                || app.phase(&peer) == "done"
        })
}

pub(super) async fn resume(
    app: &Shared,
    id: &str,
    automatic: bool,
    handoff: bool,
) -> Result<TaskView, ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return resume_blocking(&app, &id, automatic, handoff).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(resume_blocking(&app, &id, automatic, handoff))
    })
    .await
}

async fn resume_blocking(
    app: &Shared,
    id: &str,
    automatic: bool,
    handoff: bool,
) -> Result<TaskView, ApiError> {
    let task = app.task(id)?;
    let stage = task
        .stage
        .as_ref()
        .filter(|stage| {
            stage.kind == StageKind::Resume && (stage.queued || !stage.paused_agents.is_empty())
        })
        .ok_or_else(|| conflict("workspace has no active wait"))?;
    if automatic && !ready(app, &task) {
        return Ok(app.view(&task));
    }
    let mut locks = Vec::new();
    for member in members(app, id) {
        match app.lifecycle(&member.id).try_lock_owned() {
            Ok(lock) => locks.push(lock),
            Err(_) if automatic => return Ok(app.view(&task)),
            Err(_) => return Err(conflict("workspace is changing; try again")),
        }
    }
    let _join = match app.lifecycle(&format!("workspace:{id}")).try_lock_owned() {
        Ok(lock) => lock,
        Err(_) if automatic => return Ok(app.view(&task)),
        Err(_) => return Err(conflict("workspace membership is changing; try again")),
    };
    let mut task = if handoff {
        super::with_results(app, &task).await?
    } else {
        task.clone()
    };
    let after = stage.after.clone();
    app.with_task(id, |task| {
        if let Some(stage) = &mut task.stage {
            stage.queued = false;
            stage.reason = None;
            stage.retry_at = 0;
        }
        Ok(())
    })?;
    app.flush_store().await?;
    for agent in stage.paused_agents.clone() {
        let Ok(member) = app.task(&agent) else {
            app.with_task(id, |task| {
                task.stage
                    .as_mut()
                    .unwrap()
                    .paused_agents
                    .retain(|id| id != &agent);
                Ok(())
            })?;
            app.flush_store().await?;
            continue;
        };
        if member.run.stopped {
            app.with_task(id, |task| {
                task.stage
                    .as_mut()
                    .unwrap()
                    .paused_agents
                    .retain(|id| id != &agent);
                Ok(())
            })?;
            app.flush_store().await?;
            continue;
        }
        if !member.settled && app.run(&agent)?.hibernated {
            super::super::lifecycle::wake_locked(app, &agent).await?;
        }
        if handoff
            && !member.settled
            && !task.stage.as_ref().unwrap().handoff_agents.contains(&agent)
        {
            app.with_task(id, |task| {
                task.stage
                    .as_mut()
                    .unwrap()
                    .handoff_agents
                    .push(agent.clone());
                Ok(())
            })?;
            app.flush_store().await?;
            let stage = task.stage.as_ref().unwrap();
            let request = super::super::tell::Request {
                sender: None,
                text: handoff_text(&after, &stage.results),
                now: false,
                timeout: 5,
            };
            let report = super::super::tell::deliver_locked(
                app,
                &agent,
                &request,
                tokio::time::Instant::now() + std::time::Duration::from_secs(request.timeout),
                false,
            )
            .await
            .unwrap_or_else(|error| super::super::tell::Report::failed(error.to_string()));
            super::super::tell::remember(app, &agent, &request, &report);
            super::super::merges::delivery::failed(
                app,
                &agent,
                &agent,
                &request,
                crate::model::DeliveryPurpose::Message,
                &report,
            )
            .map_err(anyhow::Error::from)?;
        }
        let restore = task
            .stage
            .as_ref()
            .unwrap()
            .resume_on_launch
            .get(&agent)
            .copied()
            .unwrap_or(false);
        if !member.settled {
            app.with_run(&agent, |run| run.resume_on_launch = restore)?;
        }
        app.with_task(id, |task| {
            task.stage
                .as_mut()
                .unwrap()
                .paused_agents
                .retain(|id| id != &agent);
            Ok(())
        })?;
        app.flush_store().await?;
        task = app.task(id)?;
    }
    Ok(app.view(&app.task(id)?))
}

fn handoff_text(after: &str, results: &[crate::model::StageResult]) -> String {
    let clean = |text: &str| {
        text.chars()
            .filter(|ch| !ch.is_control())
            .take(256)
            .collect::<String>()
    };
    let mut text = format!("The wait for {after} is over.\nPeer results:\n");
    for result in results.iter().take(4) {
        let header = format!(
            "{}: {}\nCommit: {}\n",
            result.id,
            clean(&result.title),
            result.commit.as_deref().unwrap_or("not recorded")
        );
        if text.len() + header.len() > 6_000 {
            break;
        }
        text.push_str(&header);
        for summary in result.summaries.iter().take(8) {
            let line = format!("{}\n", clean(summary));
            if text.len() + line.len() > 6_000 {
                break;
            }
            text.push_str(&line);
        }
        for path in &result.files {
            let line = format!(
                "File: {}\n",
                path.chars()
                    .flat_map(|ch| if ch.is_control() {
                        ch.escape_default().collect::<Vec<_>>()
                    } else {
                        vec![ch]
                    })
                    .collect::<String>()
            );
            if text.len() + line.len() > 7_000 {
                break;
            }
            text.push_str(&line);
        }
    }
    text.push_str(&format!("\nMore: treadle show {after}; treadle diff {after}\nRead the peer results and current changes. Build on that change rather than reverting it; keep overlapping edits small. Continue your remaining work in your own workspace."));
    text
}

#[cfg(test)]
mod tests;
