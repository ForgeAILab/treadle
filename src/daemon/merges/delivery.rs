use super::super::{App, ROOT, Shared, tell};
use crate::agent_message::MessageAdapter;
use crate::model::{DeliveryPurpose, PendingDelivery, StepStatus, TaskRecord, TaskStatus, now_ms};
use anyhow::Result;
use axum::{
    Json,
    extract::{Path, State},
};

pub(in crate::daemon) fn failed(
    app: &Shared,
    owner: &str,
    target: &str,
    request: &tell::Request,
    purpose: DeliveryPurpose,
    report: &tell::Report,
) -> Result<()> {
    if report.state != tell::DeliveryState::Failed || agentless_root(app, target) {
        return Ok(());
    }
    let limit = app.config.lock().unwrap().recovery.delivery_retries;
    let idle_ready = idle_empty(app, target);
    let inserted = app
        .with_run(owner, |run| {
            if run.delivery_retries.iter().any(|pending| {
                pending.target == target
                    && pending.text == request.text
                    && pending.purpose == purpose
            }) {
                return None;
            }
            let pending = PendingDelivery {
                target: target.into(),
                text: request.text.clone(),
                timeout: request.timeout,
                purpose,
                retries: 0,
                failed_at: now_ms(),
                idle_ready,
                reason: report
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Delivery failed".into()),
                exhausted: false,
            };
            run.delivery_retries.push(pending.clone());
            Some(pending)
        })
        .map_err(|error| anyhow::anyhow!(error.1))?;
    if let Some(pending) = inserted.filter(|_| limit == 0) {
        exhaust(app, owner, &pending)?;
    }
    Ok(())
}

pub(in crate::daemon) async fn send(app: &Shared, id: &str, request: tell::Request) {
    if crate::pty::Host::in_blocking_pool() {
        return send_blocking(&app, &id, request).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(send_blocking(&app, &id, request))).await
}

async fn send_blocking(app: &Shared, id: &str, request: tell::Request) {
    if agentless_root(app, id) {
        return;
    }
    let report = tell::tell(
        State(app.clone()),
        Path(id.into()),
        Json(tell::Request {
            sender: None,
            text: request.text.clone(),
            now: request.now,
            timeout: request.timeout,
        }),
    )
    .await
    .0;
    if let Err(error) = failed(app, id, id, &request, DeliveryPurpose::Message, &report) {
        eprintln!("treadle: saving delivery for {id}: {error:#}");
    }
}

pub(in crate::daemon) fn repairing(task: &TaskRecord) -> bool {
    task.run
        .delivery_retries
        .iter()
        .any(|pending| matches!(pending.purpose, DeliveryPurpose::Merge { .. }))
}

fn agentless_root(app: &App, target: &str) -> bool {
    target == ROOT
        && (app
            .run_agent(target)
            .is_none_or(|agent| agent == crate::model::Agent::Shell)
            || app
                .term(target)
                .is_none_or(|term| term.exit_code().is_some()))
}

fn idle_empty(app: &App, target: &str) -> bool {
    let Some(term) = app.term(target).filter(|term| term.exit_code().is_none()) else {
        return false;
    };
    let agent = app.run_agent(target);
    app.live_status(target, agent, Some(&term)) == TaskStatus::Idle
        && !app.compacting.lock().unwrap().contains(target)
        && app.blocking_prompt(target, &term).is_none()
        && !app.busy_indicator(agent, &term.tail(16))
        && agent
            .and_then(MessageAdapter::new)
            .and_then(|adapter| adapter.composer(&term.read_screen(usize::MAX, 0)))
            .is_some_and(|composer| composer.empty)
}

fn current(task: &TaskRecord, pending: &PendingDelivery) -> bool {
    if task.settled || task.run.stopped {
        return false;
    }
    match &pending.purpose {
        DeliveryPurpose::Kickoff { started_at } => task.run.started_at == Some(*started_at),
        DeliveryPurpose::Merge { step } => task.merge.as_ref().is_some_and(|record| {
            !record.cancel_requested
                && record.state != crate::merge::State::Merged
                && record.resolve_step.as_ref() == Some(step)
                && task
                    .steps
                    .iter()
                    .any(|s| &s.id == step && s.status != StepStatus::Done)
        }),
        DeliveryPurpose::Review { review, .. } => task.review.as_ref().is_some_and(|r| {
            r.delivery_id() == *review
                && r.state == crate::review::ReviewState::Changes
                && r.at_steps == task.work_steps()
        }),
        _ => !task.run.stopped,
    }
}

pub(in crate::daemon) fn schedule(app: &Shared) {
    let mut tasks = app.store.lock().unwrap().tasks.clone();
    if let Ok(root) = snapshot(app, super::super::ROOT) {
        tasks.push(root);
    }
    for task in tasks
        .into_iter()
        .filter(|task| !task.run.delivery_retries.is_empty())
    {
        let Ok(guard) = app
            .lifecycle(&format!("delivery:{}", task.id))
            .try_lock_owned()
        else {
            continue;
        };
        let app = app.clone();
        tokio::spawn(async move {
            let _guard = guard;
            if let Err(error) = retry(&app, &task.id, now_ms()).await {
                eprintln!("treadle: retry message for {}: {error:#}", task.id);
            }
        });
    }
}

pub(in crate::daemon) async fn retry(app: &Shared, owner: &str, now: u64) -> Result<()> {
    if crate::pty::Host::in_blocking_pool() {
        return retry_blocking(&app, &owner, now).await;
    }
    let app = app.clone();
    let owner = owner.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(retry_blocking(&app, &owner, now))).await
}

async fn retry_blocking(app: &Shared, owner: &str, now: u64) -> Result<()> {
    let task = snapshot(app, owner)?;
    let config = app.config.lock().unwrap().recovery.clone();
    for pending in task.run.delivery_retries.clone() {
        if agentless_root(app, &pending.target) || owner == ROOT && pending.exhausted {
            remove(app, owner, &pending)?;
            continue;
        }
        if !current(&task, &pending) {
            remove(app, owner, &pending)?;
            continue;
        }
        if matches!(pending.purpose, DeliveryPurpose::Kickoff { .. }) {
            if super::super::kickoff::confirmed(app, &pending.target) {
                remove(app, owner, &pending)?;
                continue;
            }
            if app.term(&pending.target).is_some_and(|term| {
                term.paused() || app.blocking_prompt(&pending.target, &term).is_some()
            }) {
                continue;
            }
        }
        if pending.exhausted {
            continue;
        }
        if let DeliveryPurpose::Collision { key } = &pending.purpose {
            match super::super::collisions::notices::retry_current(app, key).await? {
                Some(true) => {}
                Some(false) => {
                    remove(app, owner, &pending)?;
                    continue;
                }
                None => continue,
            }
        }
        if pending.retries >= config.delivery_retries {
            exhaust(app, owner, &pending)?;
            continue;
        }
        let ready = idle_empty(app, &pending.target);
        let timed_out = now.saturating_sub(pending.failed_at)
            >= config.delivery_retry_after_s.saturating_mul(1000);
        if !timed_out && (!ready || pending.idle_ready) {
            if ready != pending.idle_ready {
                edit(app, owner, &pending, |saved| saved.idle_ready = ready)?;
            }
            continue;
        }
        edit(app, owner, &pending, |saved| {
            saved.retries += 1;
            saved.failed_at = now;
            saved.idle_ready = ready;
        })?;
        app.flush_store()
            .await
            .map_err(|error| anyhow::anyhow!(error.1))?;
        if matches!(pending.purpose, DeliveryPurpose::Merge { .. }) {
            let _ = super::queue::resume_existing(app, &pending.target).await;
        }
        let report = if let DeliveryPurpose::Kickoff { started_at } = pending.purpose {
            match super::super::kickoff::retry(app, &pending.target, &pending, started_at).await {
                Ok(()) => {
                    remove(app, owner, &pending)?;
                    continue;
                }
                Err(reason) => tell::Report::failed(reason),
            }
        } else {
            tell::tell(
                State(app.clone()),
                Path(pending.target.clone()),
                Json(tell::Request {
                    sender: None,
                    text: pending.text.clone(),
                    now: false,
                    timeout: pending.timeout,
                }),
            )
            .await
            .0
        };
        if !current(&snapshot(app, owner)?, &pending) {
            remove(app, owner, &pending)?;
            continue;
        }
        if report.state == tell::DeliveryState::Failed {
            let ready = idle_empty(app, &pending.target);
            edit(app, owner, &pending, |saved| {
                saved.reason = report.reason.clone().unwrap_or_default();
                saved.failed_at = now_ms();
                saved.idle_ready = ready;
            })?;
            let saved = snapshot(app, owner)?
                .run
                .delivery_retries
                .into_iter()
                .find(|saved| same(saved, &pending));
            if let Some(saved) = saved.filter(|saved| saved.retries >= config.delivery_retries) {
                exhaust(app, owner, &saved)?;
            }
        } else {
            if let DeliveryPurpose::Collision { key } = &pending.purpose {
                super::super::collisions::notices::retry_finished(app, key, &report).await?;
            }
            if owner == super::super::ROOT {
                remove(app, owner, &pending)?;
                continue;
            }
            app.with_task(owner, |task| {
                match &pending.purpose {
                    DeliveryPurpose::Review {
                        review,
                        round,
                        limit,
                    } => {
                        task.review_fix.rounds = *round;
                        task.review_fix.limit = *limit;
                        task.review_fix.sent_for = Some(review.clone());
                        task.review_fix.exhausted = false;
                    }
                    DeliveryPurpose::Merge { .. } => {
                        if let Some(record) = &mut task.merge {
                            record.resolve_at = Some(now_ms());
                        }
                    }
                    _ => {}
                }
                task.run
                    .delivery_retries
                    .retain(|saved| !same(saved, &pending));
                Ok(())
            })
            .map_err(|error| anyhow::anyhow!(error.1))?;
        }
    }
    Ok(())
}

fn same(a: &PendingDelivery, b: &PendingDelivery) -> bool {
    a.target == b.target && a.text == b.text && a.purpose == b.purpose
}

fn snapshot(app: &App, owner: &str) -> Result<TaskRecord> {
    if owner == super::super::ROOT {
        Ok(TaskRecord {
            id: owner.into(),
            run: app.run(owner).map_err(|error| anyhow::anyhow!(error.1))?,
            ..Default::default()
        })
    } else {
        app.task(owner).map_err(|error| anyhow::anyhow!(error.1))
    }
}

fn edit(
    app: &App,
    owner: &str,
    pending: &PendingDelivery,
    f: impl FnOnce(&mut PendingDelivery),
) -> Result<()> {
    app.with_run(owner, |run| {
        if let Some(saved) = run
            .delivery_retries
            .iter_mut()
            .find(|saved| same(saved, pending))
        {
            f(saved);
        }
    })
    .map_err(|error| anyhow::anyhow!(error.1))
}

fn remove(app: &App, owner: &str, pending: &PendingDelivery) -> Result<()> {
    app.with_run(owner, |run| {
        run.delivery_retries.retain(|saved| !same(saved, pending));
    })
    .map_err(|error| anyhow::anyhow!(error.1))
}

pub(in crate::daemon) fn presentation(
    task: &TaskRecord,
    status: &mut crate::workspace_status::WorkspaceStatus,
) {
    use crate::workspace_status::{ColourRole, Gate, Need};
    if matches!(status.gate, Gate::Merged | Gate::Settled) {
        return;
    }
    if task.id != ROOT
        && let Some(pending) = task
            .run
            .delivery_retries
            .iter()
            .find(|pending| pending.exhausted)
    {
        status.key = "waiting".into();
        status.name = "Needs you".into();
        status.colour = ColourRole::Amber;
        status.detail = "Message not delivered".into();
        status.needs = Some(Need::Reply {
            prompt: failure_detail(pending),
        });
        status.source_task = Some(task.id.clone());
    } else if task
        .run
        .delivery_retries
        .iter()
        .any(|pending| !pending.exhausted)
    {
        status.detail = "Retrying message".into();
    }
}

fn failure_detail(pending: &PendingDelivery) -> String {
    format!(
        "Message not delivered to {}: {}\n\nMessage:\n{}",
        pending.target, pending.reason, pending.text
    )
}

fn exhaust(app: &Shared, owner: &str, pending: &PendingDelivery) -> Result<()> {
    if owner == ROOT {
        return remove(app, owner, pending);
    }
    let first = app
        .with_run(owner, |run| {
            let Some(saved) = run
                .delivery_retries
                .iter_mut()
                .find(|saved| same(saved, pending))
            else {
                return false;
            };
            if saved.exhausted {
                return false;
            }
            saved.exhausted = true;
            true
        })
        .map_err(|error| anyhow::anyhow!(error.1))?;
    if !first {
        return Ok(());
    }
    app.with_task(owner, |task| {
        if let DeliveryPurpose::Merge { step } = &pending.purpose
            && let Some(record) = task
                .merge
                .as_mut()
                .filter(|record| record.resolve_step.as_ref() == Some(step))
        {
            record.held = true;
            record.held_for_step = None;
            record.stage = "held".into();
            record.reason = Some("Needs you".into());
            record.error = Some(failure_detail(pending));
            record.messages.push(failure_detail(pending));
        }
        Ok(())
    })
    .map_err(|error| anyhow::anyhow!(error.1))?;
    super::queue::notify(
        app,
        format!(
            "{owner}: Message not delivered to {}: {}. See Report for the message.",
            pending.target, pending.reason
        ),
    );
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::daemon::test_support::{TestDir, task};
    use crate::model::{Agent, AgentState, StepKind};
    use crate::pty::Terminal;
    use std::sync::Arc;

    async fn fixture(mode: &str) -> (TestDir, Shared, Arc<Terminal>) {
        let (dir, mut app, term) = tell::message_fixture(Agent::Codex, mode).await;
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.state_file = dir.0.join("state.json");
        std::fs::create_dir_all(&inner.dot).unwrap();
        let mut worker = task();
        worker.agent = Some(Agent::Codex);
        worker.run.running = true;
        worker.dispatched_at = Some(1);
        app.store.lock().unwrap().tasks.push(worker);
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        idle(&app);
        (dir, app, term)
    }

    fn idle(app: &App) {
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
    }

    fn request() -> tell::Request {
        tell::Request {
            sender: None,
            text: "Fix checks: retry fixture".into(),
            now: false,
            timeout: crate::test_wait::LIMIT.as_secs(),
        }
    }

    #[tokio::test]
    async fn daemon_notices_to_agentless_default_are_dropped() {
        for state in ["no agent", "no terminal", "exited", "shell"] {
            let (_dir, app, term) = fixture("idle").await;
            let root = ROOT;
            match state {
                "no agent" => app.root.lock().unwrap().agent = None,
                "no terminal" => {
                    app.terms.lock().unwrap().remove(root);
                }
                "exited" => term.kill_and_wait().await,
                "shell" => app.root.lock().unwrap().agent = Some(Agent::Shell),
                _ => unreachable!(),
            }
            let before = app.root_view(app.overall()).workspace_status;
            send(
                &app,
                root,
                tell::Request {
                    text: "t537: merged".into(),
                    ..request()
                },
            )
            .await;
            assert!(
                app.run(root).unwrap().delivery_retries.is_empty(),
                "{state}"
            );
            assert_eq!(
                app.root_view(app.overall()).workspace_status,
                before,
                "{state}"
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn default_notice_retries_then_drops_without_attention() {
        for budget in [0, 1, 3] {
            let (dir, app, term) = fixture("draft").await;
            let root = ROOT;
            app.agent_states.lock().unwrap().insert(
                root.into(),
                crate::monitor::HookState::new(AgentState::Working, now_ms()),
            );
            app.config.lock().unwrap().recovery.delivery_retries = budget;
            let before = app.root_view(app.overall()).workspace_status;
            send(&app, root, request()).await;
            for attempt in 0..budget {
                let run = app.run(root).unwrap();
                let pending = &run.delivery_retries[0];
                assert_eq!(pending.retries, attempt);
                assert!(!pending.exhausted);
                let status = app.root_view(app.overall()).workspace_status;
                assert_eq!(status.key, before.key);
                assert!(status.needs.is_none());
                assert_eq!(status.description(), "Retrying message");
                retry(&app, root, pending.failed_at + 59_999).await.unwrap();
                assert_eq!(app.run(root).unwrap().delivery_retries[0].retries, attempt);
                retry(&app, root, pending.failed_at + 60_000).await.unwrap();
            }
            assert!(app.run(root).unwrap().delivery_retries.is_empty());
            assert_eq!(app.root_view(app.overall()).workspace_status, before);
            retry(&app, root, now_ms() + 1_000_000).await.unwrap();
            assert!(app.run(root).unwrap().delivery_retries.is_empty());
            assert!(app.recent_tells.lock().unwrap().is_empty());
            assert!(
                std::fs::read_to_string(dir.0.join("events"))
                    .unwrap_or_default()
                    .is_empty()
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn existing_exhausted_default_notice_does_not_change_presentation() {
        let (_dir, app, term) = fixture("idle").await;
        let root = ROOT;
        let before = app.root_view(app.overall()).workspace_status;
        app.with_run(root, |run| {
            run.delivery_retries.push(PendingDelivery {
                target: root.into(),
                text: "t537: merged".into(),
                timeout: request().timeout,
                purpose: DeliveryPurpose::Message,
                retries: 3,
                failed_at: 1,
                idle_ready: false,
                reason: "task has no agent".into(),
                exhausted: true,
            });
        })
        .unwrap();
        assert_eq!(app.root_view(app.overall()).workspace_status, before);
        assert_eq!(app.run(root).unwrap().delivery_retries.len(), 1);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn default_notice_is_dropped_when_its_agent_exits_before_retry() {
        let (_dir, app, term) = fixture("draft").await;
        let root = ROOT;
        send(&app, root, request()).await;
        let pending = app.run(root).unwrap().delivery_retries[0].clone();
        term.kill_and_wait().await;
        let before = app.root_view(app.overall()).workspace_status;
        retry(&app, root, pending.failed_at).await.unwrap();
        assert!(app.run(root).unwrap().delivery_retries.is_empty());
        assert_eq!(
            app.root_view(app.overall()).workspace_status.key,
            before.key
        );
        assert!(
            app.root_view(app.overall())
                .workspace_status
                .needs
                .is_none()
        );
    }

    #[tokio::test]
    async fn failed_repair_retries_on_idle_then_finished_hold_releases() {
        let (_dir, app, term) = fixture("draft").await;
        app.with_task("t1", |task| {
            let step = task.add_step("Fix checks".into(), None);
            task.steps[0].kind = StepKind::Merge;
            task.merge = Some(crate::merge::Record {
                state: crate::merge::State::CheckFailed,
                resolve_step: Some(step.id),
                resolve_at: Some(1),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        assert!(
            super::super::queue::deliver_existing(&app, "t1", "t1", &request().text)
                .await
                .unwrap()
        );
        let worker = app.task("t1").unwrap();
        assert!(!worker.merge.as_ref().unwrap().held);
        assert_eq!(worker.run.delivery_retries.len(), 1);
        let at = worker.run.delivery_retries[0].failed_at;
        retry(&app, "t1", at).await.unwrap();
        assert_eq!(app.task("t1").unwrap().run.delivery_retries[0].retries, 0);
        super::super::queue::schedule_resolvers(&app);
        assert!(!app.task("t1").unwrap().merge.unwrap().held);
        super::super::queue::hold(
            &app,
            "t1",
            crate::merge::State::CheckFailed,
            "delivery pending",
        )
        .unwrap();
        assert_eq!(app.task("t1").unwrap().merge.unwrap().held_for_step, None);
        term.kill_and_wait().await;
        let (dir, _transport, ready) = tell::message_fixture(Agent::Codex, "idle").await;
        app.terms.lock().unwrap().insert("t1".into(), ready.clone());
        idle(&app);
        retry(&app, "t1", at).await.unwrap();
        assert!(app.task("t1").unwrap().run.delivery_retries.is_empty());
        assert!(
            std::fs::read_to_string(dir.0.join("events"))
                .unwrap()
                .contains(&request().text)
        );
        super::super::queue::hold(
            &app,
            "t1",
            crate::merge::State::CheckFailed,
            "repair pending",
        )
        .unwrap();
        assert_eq!(
            app.task("t1")
                .unwrap()
                .merge
                .unwrap()
                .held_for_step
                .as_deref(),
            Some("1")
        );
        app.with_task("t1", |task| {
            task.steps[0].status = StepStatus::Done;
            Ok(())
        })
        .unwrap();
        super::super::queue::release_finished_repairs(&app);
        let record = app.task("t1").unwrap().merge.unwrap();
        assert!(!record.held);
        assert_eq!(record.state, crate::merge::State::Queued);
        ready.kill_and_wait().await;
    }

    #[tokio::test]
    async fn timer_retries_without_idle_and_budget_survives_reload() {
        let (dir, app, term) = fixture("draft").await;
        let req = request();
        failed(
            &app,
            "t1",
            "t1",
            &req,
            DeliveryPurpose::Message,
            &tell::Report::failed("draft"),
        )
        .unwrap();
        let before = app.task("t1").unwrap().run.delivery_retries[0].failed_at;
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Working, now_ms()),
        );
        retry(&app, "t1", before + 59_999).await.unwrap();
        assert_eq!(app.task("t1").unwrap().run.delivery_retries[0].retries, 0);
        retry(&app, "t1", before + 60_000).await.unwrap();
        assert_eq!(app.task("t1").unwrap().run.delivery_retries[0].retries, 1);
        app.flush_store().await.unwrap();
        *app.store.lock().unwrap() =
            serde_json::from_slice(&std::fs::read(dir.0.join("state.json")).unwrap()).unwrap();
        assert_eq!(app.task("t1").unwrap().run.delivery_retries[0].retries, 1);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn sent_and_uncertain_receipts_are_never_retried_and_user_tell_stays_explicit() {
        let (_dir, app, term) = fixture("draft").await;
        for state in [
            tell::DeliveryState::Delivered,
            tell::DeliveryState::Steered,
            tell::DeliveryState::Queued,
            tell::DeliveryState::Held,
            tell::DeliveryState::Unverified,
        ] {
            let report = serde_json::from_value(serde_json::json!({"state": state})).unwrap();
            failed(
                &app,
                "t1",
                "t1",
                &request(),
                DeliveryPurpose::Message,
                &report,
            )
            .unwrap();
        }
        let report = tell::tell(State(app.clone()), Path("t1".into()), Json(request()))
            .await
            .0;
        assert_eq!(report.state, tell::DeliveryState::Failed);
        assert!(app.task("t1").unwrap().run.delivery_retries.is_empty());
        term.kill_and_wait().await;
    }
    #[tokio::test]
    async fn exhaustion_including_zero_needs_you_shows_the_message_and_notifies_once() {
        for budget in [0, 1, 3] {
            let (_dir, app, term) = fixture("draft").await;
            let (manager_dir, _transport, manager) =
                tell::message_fixture(Agent::Codex, "idle").await;
            app.terms
                .lock()
                .unwrap()
                .insert("root".into(), manager.clone());
            app.config.lock().unwrap().recovery.delivery_retries = budget;
            app.with_task("t1", |task| {
                let step = task.add_step("Fix checks".into(), None);
                task.steps[0].kind = StepKind::Merge;
                task.merge = Some(crate::merge::Record {
                    state: crate::merge::State::CheckFailed,
                    resolve_step: Some(step.id),
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
            let req = request();
            failed(
                &app,
                "t1",
                "t1",
                &req,
                DeliveryPurpose::Merge { step: "1".into() },
                &tell::Report::failed("composer contains a draft"),
            )
            .unwrap();
            for attempt in 1..=budget {
                let before = app.task("t1").unwrap();
                let view = app.view(&before).workspace_status;
                assert_eq!(view.key, "check_failed");
                assert_eq!(view.description(), "Retrying message");
                retry(
                    &app,
                    "t1",
                    before.run.delivery_retries[0].failed_at + 60_000,
                )
                .await
                .unwrap();
                assert_eq!(
                    app.task("t1").unwrap().run.delivery_retries[0].retries,
                    attempt
                );
            }
            let task = app.task("t1").unwrap();
            assert!(task.run.delivery_retries[0].exhausted);
            let record = task.merge.as_ref().unwrap();
            assert!(record.held);
            assert_eq!(record.held_for_step, None);
            let status = app.view(&task).workspace_status;
            assert_eq!(status.name, "Needs you");
            assert_eq!(status.glyph(), "◐");
            assert_eq!(status.colour, crate::workspace_status::ColourRole::Amber);
            assert_eq!(status.description(), "Message not delivered");
            let report =
                crate::daemon::workspaces::get_report(State(app.clone()), Path("t1".into()))
                    .await
                    .unwrap()
                    .0;
            let Some(crate::workspace_status::Need::Reply { prompt }) =
                &report.agents[0].workspace_status.needs
            else {
                panic!("Report needs the failure detail");
            };
            assert!(prompt.contains("draft"));
            assert!(prompt.contains(&req.text));
            crate::test_wait::timeout(async {
                while !app.recent_tells.lock().unwrap().contains_key("root") {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            retry(&app, "t1", now_ms() + 1_000_000).await.unwrap();
            failed(
                &app,
                "t1",
                "t1",
                &req,
                DeliveryPurpose::Merge { step: "1".into() },
                &tell::Report::failed("draft"),
            )
            .unwrap();
            assert_eq!(app.recent_tells.lock().unwrap()["root"].len(), 1);
            assert_eq!(
                std::fs::read_to_string(manager_dir.0.join("events"))
                    .unwrap()
                    .matches("\"event\": \"text\"")
                    .count(),
                1
            );
            term.kill_and_wait().await;
            manager.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn stale_review_and_cancelled_repairs_are_removed_without_delivery() {
        let (_dir, app, term) = fixture("idle").await;
        for purpose in [
            DeliveryPurpose::Review {
                review: "old".into(),
                round: 1,
                limit: 2,
            },
            DeliveryPurpose::Merge { step: "old".into() },
        ] {
            failed(
                &app,
                "t1",
                "t1",
                &request(),
                purpose,
                &tell::Report::failed("draft"),
            )
            .unwrap();
        }
        retry(&app, "t1", now_ms() + 60_000).await.unwrap();
        assert!(app.task("t1").unwrap().run.delivery_retries.is_empty());
        assert_eq!(app.task("t1").unwrap().review_fix.rounds, 0);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn an_already_idle_empty_failure_waits_for_the_timer_or_a_new_idle_transition() {
        let (_dir, app, term) = fixture("idle").await;
        failed(
            &app,
            "t1",
            "t1",
            &request(),
            DeliveryPurpose::Message,
            &tell::Report::failed("temporary lock"),
        )
        .unwrap();
        let pending = app.task("t1").unwrap().run.delivery_retries[0].clone();
        assert!(pending.idle_ready);
        retry(&app, "t1", pending.failed_at).await.unwrap();
        assert_eq!(app.task("t1").unwrap().run.delivery_retries[0].retries, 0);
        app.agent_states.lock().unwrap().insert(
            "t1".into(),
            crate::monitor::HookState::new(AgentState::Working, now_ms()),
        );
        retry(&app, "t1", pending.failed_at).await.unwrap();
        idle(&app);
        retry(&app, "t1", pending.failed_at).await.unwrap();
        assert!(app.task("t1").unwrap().run.delivery_retries.is_empty());
        term.kill_and_wait().await;
    }
}
