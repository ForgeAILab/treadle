use super::{App, ROOT};
use crate::merge::State as MergeState;
use crate::model::{TaskRecord, TaskStatus};
use crate::workspace_status::{
    self, AgentStatus, Check, CheckKind, Gate, Interruption, MergeStatus, Need, Overlays, Work,
    WorkspaceStatus,
};

/// The detail of an idle or working agent that is compacting its conversation.
const COMPACTING: &str = "Compacting the conversation";
/// How long a worker may sit idle with unfinished work before it needs you.
const STOPPED_AFTER_MS: u64 = 60_000;

pub(super) fn name(task: &TaskRecord) -> &str {
    if task.id == ROOT {
        "Default"
    } else {
        crate::task_name::display(task.label.as_deref(), task.branch.as_deref(), &task.title)
    }
}

pub(super) fn name_for_id(app: &App, id: &str) -> String {
    let Ok(task) = app.task(id) else {
        return "the other workspace".into();
    };
    let owner = task.workspace.as_deref().and_then(|id| app.task(id).ok());
    name(owner.as_ref().unwrap_or(&task)).to_owned()
}

pub(super) fn branch_name(app: &App, branch: &str) -> String {
    app.store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .find(|task| {
            task.id != ROOT && task.workspace.is_none() && task.branch.as_deref() == Some(branch)
        })
        .map(|task| name(task).to_owned())
        .unwrap_or_else(|| crate::task_name::display(None, Some(branch), branch).into())
}

pub(super) fn workspace_status(app: &App, task: &TaskRecord) -> WorkspaceStatus {
    let landed_peer = task.workspace.is_some() && super::merges::landed(app, task);
    let terminal_status = if task.settled
        || landed_peer
        || task
            .merge
            .as_ref()
            .is_some_and(|record| record.state == MergeState::Merged)
    {
        let gate = if task.settled {
            Gate::Settled
        } else {
            Gate::Merged
        };
        let merge = if task
            .merge
            .as_ref()
            .is_some_and(|record| record.state == MergeState::Merged)
            || landed_peer
        {
            MergeStatus::new("merged", None)
        } else {
            MergeStatus::default()
        };
        let detail = task
            .merge
            .as_ref()
            .and_then(|record| record.commit.as_ref())
            .map(|commit| format!("Merged {}", &commit[..commit.len().min(7)]))
            .unwrap_or_else(|| {
                workspace_status::definition(if task.settled { "settled" } else { "merged" })
                    .meaning
                    .into()
            });
        Some(workspace_status::display(
            gate,
            &Work {
                key: String::new(),
                detail,
                source_task: Some(task.id.clone()),
            },
            &Overlays::default(),
            &merge,
        ))
    } else {
        None
    };
    let host = task.workspace.as_deref().unwrap_or(&task.id);
    let live_check = app
        .shells
        .lock()
        .unwrap()
        .live
        .values()
        .filter(|session| session.shell.task == host)
        .filter_map(|session| session.shell.check.clone())
        .find(|check| check.passed.is_none());
    // The ticker reads the pool once per tick; views use that reading.
    let pool = crate::check_slots::Pool::project(&app.dot);
    let slot_kind = pool.latest().ok().and_then(|status| {
        status
            .waiting_kinds
            .into_iter()
            .find(|(key, _)| key == &format!("{}#{host}", app.repo.display()))
            .map(|(_, kind)| kind)
    });
    let host_merge = if host == task.id {
        task.merge.clone()
    } else if terminal_status.is_none()
        && live_check
            .as_ref()
            .is_some_and(|check| check.kind == CheckKind::Train)
    {
        app.task(host).ok().and_then(|task| task.merge)
    } else {
        None
    };
    let check = live_check
        .map(|check| Check {
            kind: check.kind,
            command: check.command,
            index: check.index,
            total: check.total,
            minutes: 0,
            ahead: host_merge
                .as_ref()
                .and_then(|record| record.position)
                .unwrap_or(1)
                .saturating_sub(1),
            slot_wait: false,
        })
        .or_else(|| {
            slot_kind.map(|kind| Check {
                kind,
                command: String::new(),
                index: 0,
                total: 0,
                minutes: 0,
                ahead: 0,
                slot_wait: true,
            })
        });
    let check_slot_wait = check.as_ref().is_some_and(|check| check.slot_wait);
    if task.agent.is_none()
        && let Some(mut status) = terminal_status.clone()
    {
        status.check_slot_wait = check_slot_wait;
        super::parts::context(app, host, &mut status);
        return status;
    }
    let record = task.merge.as_ref();
    let resolution = record
        .filter(|record| record.state == MergeState::Conflicts && !record.held)
        .and_then(|record| {
            task.steps.iter().find(|step| {
                Some(&step.id) == record.resolve_step.as_ref()
                    && step.status != crate::model::StepStatus::Done
            })?;
            let timeout = app
                .config
                .lock()
                .unwrap()
                .merge
                .resolve_timeout
                .saturating_mul(1000);
            if record
                .resolve_at
                .is_some_and(|at| crate::model::now_ms().saturating_sub(at) >= timeout)
            {
                return None;
            }
            let resolver = match record.resolver.as_deref() {
                Some(id) if id != task.id => app.task(id).ok()?,
                _ => task.clone(),
            };
            if resolver.run.hibernated || resolver.settled {
                return None;
            }
            let term = app.term(&resolver.id);
            let live = app.live_status(&resolver.id, resolver.agent, term.as_ref());
            let checking = check
                .as_ref()
                .is_some_and(|check| check.kind == CheckKind::Worker);
            (matches!(
                live,
                TaskStatus::Working | TaskStatus::Starting | TaskStatus::Waiting
            ) || live == TaskStatus::Idle && checking)
                .then_some((resolver, live))
        });
    let conflict_detail = || {
        let record = record.unwrap();
        let mut detail = record
            .error
            .clone()
            .or_else(|| record.reason.clone())
            .unwrap_or_else(|| workspace_status::definition("conflicts").meaning.into());
        for file in &record.changed_files {
            if !detail.contains(file) {
                detail.push_str(&format!("\n{file}"));
            }
        }
        detail
    };
    let mut members = vec![task.clone()];
    if terminal_status.is_none() && task.workspace.is_none() && task.review_of.is_none() {
        members.extend(
            app.store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .filter(|member| {
                    member.workspace.as_deref() == Some(&task.id)
                        && !member.settled
                        && member.review_of.is_none()
                        && member.merge_of.is_none()
                })
                .cloned(),
        );
    }
    if let Some((resolver, _)) = &resolution
        && !members.iter().any(|member| member.id == resolver.id)
    {
        members.push(resolver.clone());
    }
    let mut agents = Vec::new();
    let mut statuses = members
        .iter()
        .map(|member| {
            let term = app.term(&member.id);
            let resolving = resolution
                .as_ref()
                .filter(|(resolver, _)| resolver.id == member.id);
            let queued = member.run.queued_dispatch.is_some();
            let live = if queued {
                TaskStatus::Starting
            } else {
                resolving.map_or_else(
                    || app.live_status(&member.id, member.agent, term.as_ref()),
                    |(_, live)| *live,
                )
            };
            let enabled = app.review_enabled(member);
            let compacting = app.compacting.lock().unwrap().contains(&member.id);
            let queued_review = app.review_queued(member);
            let phase = if queued_review {
                "review_queued"
            } else {
                match app.phase(member) {
                    "reviewing" if !app.reviewer_running(member) => live.as_str(),
                    phase => phase,
                }
            };
            let mut status = WorkspaceStatus::new(phase);
            if queued {
                status = WorkspaceStatus::new("starting");
                status.detail = super::dispatch::WAITING_FOR_SLOT.into();
            } else if queued_review {
                status.detail = app.review_queue_reason(member);
            } else if let Some(stage) = member.stage.as_ref().filter(|stage| stage.queued) {
                let reason =
                    super::stages::dependency_reason(app, stage).or_else(|| stage.reason.clone());
                status = WorkspaceStatus::new(if reason.is_some() {
                    "blocked"
                } else {
                    "workspace_wait"
                });
                status.detail = if let Some(reason) = reason {
                    format!("Waiting: {reason}")
                } else {
                    let predecessor = app.task(&stage.after).ok();
                    let name = predecessor
                        .as_ref()
                        .map(|task| {
                            crate::task_name::display(
                                task.label.as_deref(),
                                task.branch.as_deref(),
                                &task.title,
                            )
                        })
                        .filter(|name| !name.is_empty())
                        .unwrap_or("the preceding workspace");
                    format!("Waiting for {name} to finish.")
                };
            } else if let Some(stage) = member.stage.as_ref().filter(|stage| {
                stage.kind == crate::model::StageKind::Resume
                    && !stage.paused_agents.is_empty()
                    && stage.reason.is_some()
            }) {
                status = WorkspaceStatus::new("blocked");
                status.detail = format!(
                    "Cannot resume after {}: {}",
                    name_for_id(app, &stage.after),
                    stage.reason.as_deref().unwrap()
                );
            } else if let Some(reason) = &member.starting_reason {
                status = WorkspaceStatus::new(if reason.to_lowercase().contains("blocked") {
                    "blocked"
                } else {
                    "starting"
                });
                status.detail = if status.key == "blocked" {
                    format!("Waiting: {reason}.")
                } else {
                    reason.clone()
                };
            } else if matches!(
                live,
                TaskStatus::Working
                    | TaskStatus::Starting
                    | TaskStatus::Waiting
                    | TaskStatus::Stuck
            ) && (phase == "done"
                || matches!(phase, "reviewing" | "review_queued" | "fixing")
                    && matches!(live, TaskStatus::Waiting | TaskStatus::Stuck))
            {
                status = WorkspaceStatus::new(live.as_str());
            } else if phase == "done" && !enabled {
                status.detail = "All steps are finished.".into();
            } else if phase == "review_queued" {
                status.detail = app.review_queue_reason(member);
            } else if phase == "review_blocked" {
                status.detail = member.review_blocked.clone().unwrap_or(status.detail);
            } else if phase == "setup_failed" {
                status.detail = member
                    .setup
                    .as_ref()
                    .and_then(|setup| setup.error.clone())
                    .unwrap_or(status.detail);
            }
            if status.key == "reviewing"
                && let Some(detail) = super::review::early::status_detail(member)
            {
                status.detail = detail.into();
            }
            if matches!(status.key.as_str(), "changes" | "fixing")
                && let Some(detail) =
                    super::review::fix::shell_detail(member, &app.config.lock().unwrap().review)
            {
                status.detail = detail;
            }
            if resolving.is_some() {
                status = WorkspaceStatus::new(live.as_str());
            }
            if compacting && matches!(status.key.as_str(), "idle" | "working") {
                status.detail = COMPACTING.into();
            }
            if status.key == "stuck"
                && let Some(at) = app
                    .activity
                    .lock()
                    .unwrap()
                    .get(&member.id)
                    .and_then(|activity| activity.last_progress_at)
            {
                let _ = at;
                status.detail = "No recent output".into();
            }
            if status.key == "waiting" || live == TaskStatus::Waiting {
                let blocking = term
                    .as_ref()
                    .and_then(|term| app.blocking_prompt(&member.id, term));
                status.detail = match blocking {
                    Some(crate::agent_screen::BlockedKind::Update) => {
                        "An update prompt is waiting for your response."
                    }
                    Some(crate::agent_screen::BlockedKind::Trust) => {
                        "The agent is waiting for you to trust this workspace."
                    }
                    Some(crate::agent_screen::BlockedKind::Approval) => {
                        "A command needs your approval."
                    }
                    Some(crate::agent_screen::BlockedKind::Selection) => {
                        "The agent is waiting for you to choose an option."
                    }
                    _ => "The agent is waiting for your response.",
                }
                .into();
                if let Some(reason) = super::restore::resume_failure(app, &member.id) {
                    status.detail = reason;
                } else {
                    let report = term
                        .as_ref()
                        .and_then(|term| app.program_status_record(&member.id, term));
                    if (blocking.is_none() || report.is_some())
                        && let Some(question) = app.codex_question(&member.id)
                    {
                        status.detail = question;
                    } else if let Some(report) = report
                        .filter(|report| report.state == crate::pty::program_status::State::Blocked)
                    {
                        status.detail = report.msg.unwrap_or_else(|| match report.kind {
                            Some(crate::pty::program_status::Kind::Auth) => {
                                "The agent needs you to sign in.".into()
                            }
                            _ => status.detail.clone(),
                        });
                    }
                }
            }
            let program_error = term
                .as_ref()
                .and_then(|term| app.program_status_record(&member.id, term))
                .filter(|report| report.state == crate::pty::program_status::State::Error)
                .map(|report| {
                    report
                        .msg
                        .unwrap_or_else(|| "The agent reported an error.".into())
                });
            if status.key == "stuck"
                && let Some(message) = &program_error
            {
                status.detail = message.clone();
            }
            // A running worker check is the agent's own work in progress.
            let checking = check
                .as_ref()
                .is_some_and(|check| check.kind == CheckKind::Worker);
            let stopped = (matches!(status.key.as_str(), "idle" | "fixing") && !checking)
                .then(|| {
                    stopped(
                        app,
                        member,
                        live,
                        status.key == "fixing",
                        crate::model::now_ms(),
                    )
                })
                .flatten();
            if let Some(prompt) = &stopped {
                status = WorkspaceStatus::new("waiting");
                status.detail = prompt.clone();
            }
            status.source_task = Some(member.id.clone());
            status.needs = match status.key.as_str() {
                "plan_pending" => Some(Need::ApprovePlan),
                "no_plan" => Some(Need::NoPlan),
                "stuck" => Some(Need::Stuck),
                "waiting" => Some(Need::Reply {
                    prompt: status.detail.clone(),
                }),
                "setup_failed" => Some(Need::SetupFailed),
                "changes" | "review_blocked" | "awaiting_you" => Some(Need::Review),
                "blocked" => Some(Need::Blocked {
                    reason: status.detail.clone(),
                }),
                _ => None,
            };
            let error_row = super::agent_errors::row(app, &member.id);
            if let Some(row) = &error_row {
                status = row.clone();
            }
            if let Some(agent) = member.agent
                && (member.dispatched_at.is_some() || live != TaskStatus::Exited)
            {
                let own_key = if member.run.hibernated {
                    "hibernated"
                } else if stopped.is_some() {
                    "waiting"
                } else {
                    live.as_str()
                };
                let mut own = WorkspaceStatus::new(own_key);
                if compacting && matches!(own_key, "idle" | "working") {
                    own.detail = COMPACTING.into();
                }
                if queued {
                    own.detail = super::dispatch::WAITING_FOR_SLOT.into();
                }
                own.source_task = Some(member.id.clone());
                if own_key == "hibernated" && member.run.paused {
                    own.name = "Paused".into();
                    own.detail = "The agent is paused.".into();
                }
                if own_key == "stuck"
                    && let Some(at) = app
                        .activity
                        .lock()
                        .unwrap()
                        .get(&member.id)
                        .and_then(|activity| activity.last_progress_at)
                {
                    let _ = at;
                    own.detail = "No recent output".into();
                }
                if own_key == "waiting" {
                    own.detail = status.detail.clone();
                    if let Some(check) = check.as_ref().filter(|check| {
                        check.kind == CheckKind::Worker
                            && app.queued_codex_count(&member.id).is_some()
                    }) {
                        let checking = workspace_status::display(
                            Gate::Work,
                            &Work::default(),
                            &Overlays {
                                check: Some(check.clone()),
                                ..Default::default()
                            },
                            &MergeStatus::default(),
                        );
                        own.detail.push_str(&format!("\n{}", checking.name));
                    }
                    own.needs = Some(Need::Reply {
                        prompt: own.detail.clone(),
                    });
                } else if own_key == "stuck"
                    && let Some(message) = &program_error
                {
                    own.detail = message.clone();
                } else if matches!(own_key, "working" | "starting" | "idle")
                    && resolution
                        .as_ref()
                        .map_or(member.id == task.id, |(resolver, _)| {
                            resolver.id == member.id
                        })
                    && let Some(check) = check
                        .as_ref()
                        .filter(|check| check.kind == CheckKind::Worker)
                {
                    own = workspace_status::display(
                        Gate::Work,
                        &Work {
                            key: own.key,
                            detail: own.detail,
                            source_task: own.source_task,
                        },
                        &Overlays {
                            check: Some(check.clone()),
                            ..Default::default()
                        },
                        &MergeStatus::default(),
                    );
                }
                super::merges::delivery::presentation(member, &mut own);
                if own.key == "waiting"
                    && let Some(asked) = super::lead_route::asked(app, member)
                {
                    own.detail.push_str(&asked);
                }
                let mut now = member
                    .steps
                    .iter()
                    .find(|step| step.status == crate::model::StepStatus::InProgress)
                    .map_or_else(
                        || own.name.clone(),
                        |step| format!("{} · step {}", own.name, step.id),
                    );
                if let Some(row) = error_row {
                    now = row.name.clone();
                    own = row;
                }
                agents.push(AgentStatus {
                    task: member.id.clone(),
                    who: member
                        .profile
                        .clone()
                        .unwrap_or_else(|| crate::agents::agent_name(agent)),
                    now,
                    needs: own.needs.clone(),
                    colour: own.colour,
                    status: own,
                });
            }
            // After the needs are built, so the question stays the need's identity.
            if status.key == "waiting"
                && let Some(asked) = super::lead_route::asked(app, member)
            {
                status.detail.push_str(&asked);
            }
            if members.len() > 1 && super::merges::landed(app, member) {
                status = WorkspaceStatus::new("done");
                status.source_task = Some(member.id.clone());
            }
            status
        })
        .collect::<Vec<_>>();
    if let Some(mut result) = terminal_status {
        super::parts::context(app, host, &mut result);
        result.check_slot_wait = check_slot_wait;
        result.agents = agents;
        return result;
    }
    if resolution.is_some()
        || members.iter().any(|member| {
            member.plan.state == crate::model::PlanState::Pending
                || member.steps.iter().any(|step| {
                    step.kind == crate::model::StepKind::Work
                        && step.status != crate::model::StepStatus::Done
                })
        })
    {
        statuses.retain(|status| {
            !matches!(
                status.key.as_str(),
                "reviewing" | "review_queued" | "review_blocked" | "awaiting_you" | "done"
            )
        });
    }
    statuses.retain(|status| {
        !members.iter().any(|member| {
            status.source_task.as_deref() == Some(&member.id)
                && member.id != task.id
                && member.manual
                && member.steps.is_empty()
                && matches!(status.key.as_str(), "exited" | "hibernated")
        })
    });
    // An empty owner is a container when a guest has the workspace's work plan.
    if members.len() > 1
        && task.progress().total == 0
        && members
            .iter()
            .skip(1)
            .any(|member| member.progress().total > 0)
    {
        statuses.retain(|status| status.source_task.as_deref() != Some(&task.id));
    }
    let priority = |key: &str| match key {
        "blocked" => 0,
        "workspace_wait" => 1,
        "changes" => 2,
        "fixing" => 3,
        "awaiting_you" => 4,
        "review_blocked" | "setup_failed" => 5,
        "plan_pending" => 6,
        "waiting" | "stuck" | "agent_error" => 7,
        "retrying" => 8,
        "no_plan" => 8,
        "reviewing" | "review_queued" => 9,
        "working" | "setting_up" | "starting" => 10,
        "idle" => 11,
        "hibernated" => 12,
        "exited" => 13,
        "draft" => 14,
        "done" | "settled" => 100,
        _ => 10,
    };
    let status = statuses
        .into_iter()
        .min_by_key(|status| priority(&status.key))
        .unwrap_or_default();
    let mut gate = if task.settled {
        Gate::Settled
    } else if record.is_some_and(|record| record.state == MergeState::Merged) {
        Gate::Merged
    } else if record.is_some_and(|record| record.state == MergeState::Running)
        || check
            .as_ref()
            .is_some_and(|check| check.kind != CheckKind::Worker)
    {
        Gate::Merging
    } else if status.key == "review_queued" {
        Gate::Review
    } else if check
        .as_ref()
        .is_some_and(|check| check.kind == CheckKind::Worker)
    {
        Gate::Work
    } else if status.key == "done"
        && task.id != ROOT
        && task.workspace.is_none()
        && task.review_of.is_none()
        && task.worktree.is_some()
        && task.branch.is_some()
    {
        Gate::Ready
    } else if matches!(
        status.key.as_str(),
        "reviewing" | "review_queued" | "changes" | "review_blocked" | "awaiting_you"
    ) {
        Gate::Review
    } else {
        Gate::Work
    };
    let queued = record.is_some_and(|record| record.queued);
    let position = record.and_then(|record| record.position).filter(|n| *n > 0);
    if queued
        && position.is_some()
        && matches!(
            status.key.as_str(),
            "ready" | "done" | "draft" | "idle" | "exited" | "no_plan"
        )
        && super::merges::readiness(app, task, true).is_empty()
        && !matches!(gate, Gate::Settled | Gate::Merged | Gate::Merging)
    {
        gate = Gate::Queued;
    }
    if resolution.is_some() {
        gate = Gate::Work;
    }
    let queued_question = status
        .source_task
        .as_deref()
        .is_some_and(|id| app.queued_codex_count(id).is_some());
    let mut interruption_source = task.id.clone();
    let queue_stopped = super::merges::health::stopped(app);
    let mut interruption = record.and_then(|record| {
        let key = if record.state == MergeState::Conflicts {
            if resolution.is_some() {
                return None;
            }
            "conflicts"
        } else if record.state == MergeState::CheckFailed {
            "check_failed"
        } else if record.stage == "main-failing" {
            "main_failing"
        } else if record.held {
            "held"
        } else if record.queued && queue_stopped.is_some() {
            "queue_stopped"
        } else {
            return None;
        };
        let reason = if key == "conflicts" {
            conflict_detail()
        } else if key == "queue_stopped" {
            queue_stopped.clone().unwrap_or_default()
        } else {
            let reason = record
                .error
                .clone()
                .or_else(|| record.reason.clone())
                .unwrap_or_else(|| workspace_status::definition(key).meaning.into());
            // Main's baseline note leads: it names main's failure beside the item's.
            match (&record.main_note, key) {
                (Some(note), "main_failing") => note.clone(),
                (Some(note), "check_failed") => format!("{note}\n\n{reason}"),
                _ => reason,
            }
        };
        let name = if key == "conflicts" {
            Some(format!(
                "Conflicts with {}",
                branch_name(app, task.base_branch.as_deref().unwrap_or("main"))
            ))
        } else if key == "check_failed" && reason.contains("Stopped by the user") {
            Some("Stopped by the user".into())
        } else if key == "check_failed" {
            task.check
                .as_ref()
                .and_then(|report| report.entries.iter().find(|entry| !entry.passed))
                .map(|entry| format!("Check failed · {}", entry.command))
        } else {
            None
        };
        Some(Interruption {
            key: key.into(),
            name,
            reason,
        })
    });
    // A stop at a failing main, and an item failure beside a main that fails
    // differently or could not be prepared, are needs: they notify.
    let main_need = interruption
        .as_ref()
        .and_then(|interruption| {
            let note = record.and_then(|record| record.main_note.clone());
            match interruption.key.as_str() {
                "main_failing" => Some(note.unwrap_or_else(|| interruption.reason.clone())),
                "check_failed" => note,
                _ => None,
            }
        })
        .map(|reason| Need::Blocked { reason });
    if interruption.is_none()
        && check.is_none()
        && matches!(
            status.key.as_str(),
            "review_queued" | "done" | "idle" | "hibernated" | "exited"
        )
        && task.review_of.is_none()
        && task.merge_of.is_none()
        && host != task.id
        && let Ok(owner) = app.task(host)
        && owner.merge.as_ref().is_some_and(|record| {
            matches!(
                record.state,
                MergeState::Conflicts | MergeState::CheckFailed
            ) && owner.steps.iter().any(|step| {
                Some(&step.id) == record.resolve_step.as_ref()
                    && step.status != crate::model::StepStatus::Done
            })
        })
    {
        let repair = workspace_status(app, &owner);
        if matches!(repair.key.as_str(), "conflicts" | "check_failed") {
            interruption_source = owner.id;
            interruption = Some(Interruption {
                key: repair.key,
                name: Some(repair.name),
                reason: repair.detail,
            });
        }
    }
    if interruption.is_none() && matches!(status.key.as_str(), "retrying" | "agent_error") {
        interruption = Some(Interruption {
            key: status.key.clone(),
            name: Some(status.name.clone()),
            reason: status.detail.clone(),
        });
    }
    if interruption.is_none() && status.key == "waiting" && queued_question {
        interruption = Some(Interruption {
            key: "waiting".into(),
            name: None,
            reason: if let Some(check) = &check {
                let checking = workspace_status::display(
                    Gate::Work,
                    &Work::default(),
                    &Overlays {
                        check: Some(check.clone()),
                        ..Default::default()
                    },
                    &MergeStatus::default(),
                );
                format!("{}\n{}", status.detail, checking.name)
            } else {
                status.detail.clone()
            },
        });
    }
    let merge_key = if record.is_some_and(|record| record.state == MergeState::Merged) {
        "merged"
    } else if record.is_some_and(|record| {
        record.cancel_requested || matches!(record.stage.as_str(), "cancelled" | "cancelling")
    }) {
        "cancelled"
    } else if let Some(interruption) = &interruption.as_ref().filter(|interruption| {
        !matches!(
            interruption.key.as_str(),
            "waiting" | "retrying" | "agent_error"
        )
    }) {
        &interruption.key
    } else if record.is_some_and(|record| record.state == MergeState::Conflicts) {
        "conflicts"
    } else if gate == Gate::Merging {
        "merging"
    } else if gate == Gate::Queued {
        "queued"
    } else if queued && !task.settled {
        "armed"
    } else {
        "none"
    };
    // The worker stores blockers as it tries the item; reading them runs no git.
    let mut merge = MergeStatus::new(merge_key, position);
    if merge_key == "queue_stopped" {
        merge.detail = queue_stopped.unwrap_or_default();
    }
    if let Some(blocker) = record.and_then(|record| {
        record
            .blockers
            .iter()
            .find(|text| !text.starts_with("Waiting for a check slot"))
    }) {
        merge = merge.waiting(blocker);
    }
    let (collisions, radar_issue) = collision_facts(app, host);
    let overlays = Overlays {
        collisions,
        radar_issue,
        needs: if interruption.as_ref().is_some_and(|interruption| {
            !matches!(
                interruption.key.as_str(),
                "waiting" | "retrying" | "agent_error"
            )
        }) {
            main_need
        } else {
            status.needs
        },
        check: if status.key == "review_queued" || (resolution.is_some() && status.key == "waiting")
        {
            None
        } else {
            check
        },
        interruption,
        armed: merge.key == "armed",
        ..Default::default()
    };
    let work = Work {
        key: status.key,
        detail: status.detail,
        source_task: if overlays.interruption.as_ref().is_some_and(|interruption| {
            !matches!(interruption.key.as_str(), "retrying" | "agent_error")
        }) {
            Some(interruption_source)
        } else {
            status.source_task
        },
    };
    let mut result = workspace_status::display(gate, &work, &overlays, &merge);
    for context in &mut result.context {
        context.tell = false;
        if let Some(peer) = &context.peer {
            (context.fingerprint, context.told_fingerprint) =
                app.collisions.fingerprints(host, peer);
            context.resolve_base = app.collisions.base(host, peer);
            (context.ignored, context.resolve_pending) = app.collisions.choices(host, peer);
            context.peer_landed = app.task(peer).ok().is_some_and(|peer| {
                peer.merge
                    .as_ref()
                    .is_some_and(|merge| merge.state == MergeState::Merged)
            });
        }
        context.told_at = context
            .peer
            .as_ref()
            .and_then(|peer| app.collisions.told_at(host, peer));
    }
    super::parts::context(app, host, &mut result);
    result.check_slot_wait = check_slot_wait;
    result.agents = agents;
    let mut delivery_tasks = members.clone();
    for member in &members {
        if let Some(round) = app.review_view(member).filter(|round| {
            round.state == crate::review::ReviewState::Running
                && round.at_steps == member.work_steps()
        }) && let Ok(reviewer) = app.task(&round.reviewer)
        {
            delivery_tasks.push(reviewer);
        }
    }
    if let Some(member) = delivery_tasks
        .iter()
        .filter(|member| !member.run.delivery_retries.is_empty())
        .min_by_key(|member| {
            !member
                .run
                .delivery_retries
                .iter()
                .any(|pending| pending.exhausted)
        })
    {
        super::merges::delivery::presentation(member, &mut result);
    }
    result
}

fn collision_facts(
    app: &App,
    host: &str,
) -> (
    Vec<workspace_status::CollisionFact>,
    Option<workspace_status::RadarIssue>,
) {
    use crate::collisions::{Mode, detect::Risk};
    use workspace_status::{CollisionFact, CollisionPlace, CollisionRisk, RadarIssue};
    let mode = app.config.lock().unwrap().collisions.mode;
    if mode == Mode::Off {
        return (Vec::new(), None);
    }
    let observations = app.collisions.observations(host, crate::model::now_ms());
    let pending_resolves = app.collisions.pending_resolves(host);
    if observations.is_empty()
        && pending_resolves.is_empty()
        && app.collisions.issue(host).is_none()
    {
        return (Vec::new(), None);
    }
    let store = app.store.lock().unwrap();
    let active = |task: &&TaskRecord| {
        task.dispatched_at.is_some()
            && !task.settled
            && !task
                .merge
                .as_ref()
                .is_some_and(|merge| merge.state == MergeState::Merged)
    };
    if !store
        .tasks
        .iter()
        .filter(active)
        .any(|task| task.id == host)
    {
        return (Vec::new(), None);
    }
    let to_risk = |risk: Risk| match risk {
        Risk::MergeTree => CollisionRisk::MergeTree,
        Risk::Hunks => CollisionRisk::Hunks,
        Risk::Clean => CollisionRisk::Clean,
        Risk::Unknown => CollisionRisk::Pending,
    };
    let mut facts: Vec<CollisionFact> = observations
        .into_iter()
        .filter_map(|observation| {
            let peer = store
                .tasks
                .iter()
                .filter(active)
                .find(|task| task.id == observation.peer.id)?;
            let risk = if observation.problem.is_some() {
                CollisionRisk::Unavailable
            } else {
                observation
                    .risk
                    .map(to_risk)
                    .unwrap_or(CollisionRisk::Pending)
            };
            let locations: Vec<_> = observation
                .other
                .iter()
                .map(|place| CollisionPlace {
                    path: place.path.clone(),
                    function: place.function.clone(),
                    line: place.line,
                    summary: place.summary.clone(),
                    risk: if observation.risk.is_some() {
                        to_risk(place.risk)
                    } else {
                        risk
                    },
                })
                .collect();
            let mut primary = locations
                .iter()
                .find(|place| {
                    place.risk == risk
                        && place.function.is_some()
                        && observation
                            .own
                            .iter()
                            .any(|own| own.path == place.path && own.function == place.function)
                })
                .cloned();
            if primary.is_none() {
                primary = locations.first().cloned().map(|mut place| {
                    place.function = None;
                    if risk == CollisionRisk::Clean {
                        place.line = 0;
                    }
                    place
                });
            }
            Some(CollisionFact {
                peer: peer.id.clone(),
                title: name(peer).to_owned(),
                locations,
                primary,
                paths: observation.paths,
                risk,
                problem: observation.problem,
                branch: observation.peer.branch,
                head: observation.head,
                dirty: observation.dirty,
                wait: None,
            })
        })
        .collect();
    for (peer, paths) in pending_resolves {
        if facts.iter().any(|fact| fact.peer == peer) {
            continue;
        }
        let Some(task) = store.tasks.iter().find(|task| task.id == peer) else {
            continue;
        };
        facts.push(CollisionFact {
            peer, title: name(task).to_owned(), locations: Vec::new(), primary: None, paths,
            risk: CollisionRisk::Pending,
            problem: Some("Resolve requested. Treadle will tell the agent to merge main after the peer lands, when the agent is idle.".into()),
            branch: task.branch.clone().unwrap_or_default(), head: String::new(), dirty: false, wait: None,
        });
    }
    drop(store);
    let issue = app.collisions.issue(host).map(|message| {
        if message == "Overlap check pending" {
            RadarIssue::Pending
        } else {
            RadarIssue::Unavailable(message)
        }
    });
    (facts, issue)
}

/// The reply prompt for a worker that stopped before finishing: idle with no
/// progress in its session record (or, without one, on its screen) for
/// [`STOPPED_AFTER_MS`], with open steps or review findings still to fix, and
/// not waiting for background work it started. A Codex
/// question its turn left unanswered is the prompt, even one it worked past.
fn stopped(
    app: &App,
    member: &TaskRecord,
    live: TaskStatus,
    fixing: bool,
    now: u64,
) -> Option<String> {
    use crate::model::{Agent, StepStatus};
    let open = member
        .steps
        .iter()
        .find(|step| step.status != StepStatus::Done);
    if live != TaskStatus::Idle
        || (open.is_none() && !fixing)
        || member.id == ROOT
        || member.review_of.is_some()
        || member.merge_of.is_some()
        || member.run.hibernated
        || member
            .run
            .delivery_retries
            .iter()
            .any(|pending| !pending.exhausted)
        || member.agent.is_none_or(|agent| agent == Agent::Shell)
        || app.compacting.lock().unwrap().contains(&member.id)
        || app
            .wake_inputs
            .lock()
            .unwrap()
            .get(&member.id)
            .is_some_and(|queue| queue.active())
    {
        return None;
    }
    let session = member.run.session.as_ref();
    // The agent's own record, when it has one, ignores resizes and drafts on
    // its screen.
    let recorded = session.and_then(|session| {
        app.codex_questions
            .lock()
            .unwrap()
            .last_progress(session.agent, &session.id)
    });
    let last = recorded.or_else(|| {
        app.activity
            .lock()
            .unwrap()
            .get(&member.id)
            .and_then(|activity| activity.last_progress_at)
    });
    if last.is_none_or(|at| now.saturating_sub(at) < STOPPED_AFTER_MS) {
        return None;
    }
    let mut questions = app.codex_questions.lock().unwrap();
    match session {
        Some(session)
            if session.agent == Agent::Claude
                && questions.claude_background(&session.id, member.run.started_at) =>
        {
            return None;
        }
        Some(session) if session.agent == Agent::Codex => {
            if let Some(question) = questions.unanswered(&session.id) {
                return Some(question);
            }
        }
        _ => {}
    }
    Some(match open {
        Some(step) => format!("Stopped with step {} open: {}", step.id, step.title),
        None => "Stopped before fixing the review findings.".into(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn boards_read_the_busy_count_each_peer_stored() {
        use super::super::test_support::{app, task};
        let (main, peer) = (app(), app());
        let peers = vec![
            std::sync::Arc::downgrade(&main),
            std::sync::Arc::downgrade(&peer),
        ];
        *main.machine_peers.lock().unwrap() = peers.clone();
        *peer.machine_peers.lock().unwrap() = peers;
        let mut live = task();
        live.agent = Some(crate::model::Agent::Codex);
        peer.store.lock().unwrap().tasks.push(live);
        peer.state_view();
        assert_eq!(main.state_view().server_busy_agents, Some(0));
        let starting = peer.starting("t1");
        assert_eq!(
            main.state_view().server_busy_agents,
            Some(0),
            "a peer's count changes when the peer builds its board, not when a peer reads it"
        );
        peer.state_view();
        assert_eq!(main.state_view().server_busy_agents, Some(1));
        drop(starting);
        peer.state_view();
        assert_eq!(main.state_view().server_busy_agents, Some(0));
    }

    #[test]
    fn workspace_name_lookup_uses_the_owner_for_guest_ids() {
        let app = super::super::test_support::app();
        let mut owner = super::super::test_support::task();
        owner.label = Some("report-pages".into());
        let mut guest = owner.clone();
        guest.id = "t2".into();
        guest.workspace = Some(owner.id.clone());
        guest.label = Some("Hidden agent label".into());
        app.store.lock().unwrap().tasks = vec![owner, guest];
        assert_eq!(super::name_for_id(&app, "t2"), "report-pages");
        assert_eq!(app.task("t2").unwrap().id, "t2");
    }

    #[test]
    fn workspace_names_follow_sidebar_label_branch_title_and_default() {
        let mut task = super::super::test_support::task();
        task.title = "Full request title".into();
        task.branch = Some("treadle/report-pages".into());
        assert_eq!(super::name(&task), "report-pages");
        task.label = Some("My report".into());
        assert_eq!(super::name(&task), "My report");
        task.label = None;
        task.branch = None;
        assert_eq!(super::name(&task), "Full request title");
        task.id = super::ROOT.into();
        assert_eq!(super::name(&task), "Default");
    }

    #[tokio::test]
    async fn osc_prompts_and_errors_reach_workspace_and_agent_details() {
        use super::super::test_support;
        use base64::Engine;
        let app = test_support::app();
        let mut task = test_support::task();
        task.agent = Some(crate::model::Agent::Claude);
        task.manual = true;
        task.dispatched_at = Some(1);
        task.review_enabled = Some(false);
        task.add_step("Work".into(), None);
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = test_support::test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), term.clone());
        for kind in ["question", "auth", "permission"] {
            let prompt = format!("Fixture {kind} prompt");
            let encoded = base64::engine::general_purpose::STANDARD.encode(&prompt);
            term.fixture_output(
                format!("\x1b]7501;state=blocked:kind={kind}:msg={encoded}\x07").as_bytes(),
            );
            let view = app.view(&task);
            if kind == "auth" {
                assert_eq!(view.workspace_status.key, "agent_error");
                assert_eq!(view.workspace_status.primary_description(), "Agent error");
                assert!(view.workspace_status.needs_you());
            } else {
                assert_eq!(view.workspace_status.key, "waiting");
                assert_eq!(view.workspace_status.detail, prompt);
                assert_eq!(
                    view.workspace_status.needs,
                    Some(crate::workspace_status::Need::Reply { prompt })
                );
            }
            assert_eq!(
                view.workspace_status.agents[0].status.detail,
                view.workspace_status.detail
            );
            assert_eq!(
                view.workspace_status.agents[0].needs,
                view.workspace_status.needs
            );
            let screen = super::super::terminals::screen_for(&app, &task.id, 10, 0).unwrap();
            let screen = serde_json::to_value(screen).unwrap();
            assert_eq!(
                screen["blocked"],
                if kind == "permission" {
                    "approval"
                } else {
                    "prompt"
                }
            );
        }
        term.fixture_output(b"\x1b]7501;state=error:msg=QnVpbGQgZmFpbGVk\x1b\\");
        let view = app.view(&task);
        assert_eq!(view.status, crate::model::TaskStatus::Stuck);
        assert_eq!(view.workspace_status.detail, "Build failed");
        assert_eq!(
            view.workspace_status.agents[0].status.detail,
            "Build failed"
        );
        term.fixture_output(b"\x1b]7501;state=error\x07");
        assert_eq!(
            app.view(&task).workspace_status.detail,
            "The agent reported an error."
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_compacting_agent_says_so_instead_of_idle() {
        use super::super::test_support;
        let app = test_support::app();
        let term = test_support::test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        for finished in [false, true] {
            let mut task = test_support::task();
            task.agent = Some(crate::model::Agent::Claude);
            task.dispatched_at = Some(1);
            task.review_enabled = Some(true);
            task.add_step("Work".into(), None);
            if finished {
                task.steps[0].status = crate::model::StepStatus::Done;
            }
            app.store.lock().unwrap().tasks = vec![task.clone()];
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::from_hook(
                    crate::model::AgentState::Idle,
                    crate::model::now_ms(),
                ),
            );
            app.compacting.lock().unwrap().insert("t1".into());
            let status = app.view(&task).workspace_status;
            assert_eq!(status.key, "idle", "finished: {finished}");
            assert_eq!(status.detail, "Compacting the conversation");
            assert_eq!(status.agents[0].status.key, "idle");
            assert_eq!(
                status.agents[0].status.detail,
                "Compacting the conversation"
            );
            app.compacting.lock().unwrap().remove("t1");
            let status = app.view(&task).workspace_status;
            assert_ne!(status.detail, "Compacting the conversation");
            assert_ne!(
                status.agents[0].status.detail,
                "Compacting the conversation"
            );
        }
        term.kill_and_wait().await;
    }

    use super::*;
    use crate::{
        merge,
        model::{Step, StepStatus},
        workspace_status::ColourRole,
    };

    fn conflicted_task() -> TaskRecord {
        let mut task = super::super::test_support::task();
        task.agent = Some(crate::model::Agent::Claude);
        task.dispatched_at = Some(crate::model::now_ms());
        task.worktree = Some("/fixture".into());
        task.branch = Some("treadle/fixture".into());
        task.base_branch = Some("main".into());
        task.review_enabled = Some(false);
        task.add_step("Build".into(), None);
        task.steps[0].status = StepStatus::Done;
        task.add_step("Resolve merge with main".into(), None);
        task.steps[1].kind = crate::model::StepKind::Merge;
        task.steps[1].status = StepStatus::InProgress;
        task.merge = Some(merge::Record {
            state: MergeState::Conflicts,
            resolve_step: Some(task.steps[1].id.clone()),
            resolve_at: Some(crate::model::now_ms()),
            changed_files: vec!["app/src/ui/specs/specs_panel.rs".into()],
            ..Default::default()
        });
        task
    }

    async fn live_resolver(
        app: &super::super::Shared,
        id: &str,
    ) -> std::sync::Arc<crate::pty::Terminal> {
        let term = crate::pty::Terminal::spawn_hosted(
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "printf ready; exec sleep 60".into()],
                cwd: &app.repo,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 80,
                rows: 24,
            },
            |_| {},
        )
        .unwrap();
        app.terms.lock().unwrap().insert(id.into(), term.clone());
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        report_agent(app, id, crate::model::AgentState::Working);
        term
    }

    fn report_agent(app: &App, id: &str, state: crate::model::AgentState) {
        app.agent_states.lock().unwrap().insert(
            id.into(),
            crate::monitor::HookState::new(state, crate::model::now_ms()),
        );
    }

    #[tokio::test]
    async fn live_conflict_resolution_is_ordinary_work_and_checks_and_questions_keep_their_names() {
        let app = super::super::test_support::app();
        let mut task = conflicted_task();
        let term = live_resolver(&app, &task.id).await;
        for step_status in [StepStatus::Pending, StepStatus::InProgress] {
            task.steps[1].status = step_status;
            app.store.lock().unwrap().tasks = vec![task.clone()];
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, "working");
            assert_eq!(status.colour, ColourRole::Accent);
            assert_eq!(status.gate, Gate::Work);
            assert_eq!(status.glyph(), "");
            assert!(!status.needs_you());
            assert!(!status.merge_icon());
            assert_eq!(status.merge.key, "conflicts");
            assert_eq!(status.agents[0].status.key, "working");
            assert_eq!(
                app.view(&task).merge.unwrap().changed_files,
                task.merge.as_ref().unwrap().changed_files
            );
            assert_eq!(app.state_view().tasks[0].workspace_status, status);
        }
        app.publish_check(
            &task.id,
            &app.repo,
            term.clone(),
            crate::model::CheckShell {
                kind: CheckKind::Worker,
                command: "cargo test".into(),
                index: 1,
                total: 2,
                started_at: crate::model::now_ms(),
                passed: None,
            },
            true,
        );
        for state in [
            crate::model::AgentState::Working,
            crate::model::AgentState::Idle,
        ] {
            report_agent(&app, &task.id, state);
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, "checking");
            assert!(status.name.starts_with("Checking · cargo test"));
            assert_eq!(status.agents[0].status.name, status.name);
            assert!(!status.needs_you());
        }
        report_agent(&app, &task.id, crate::model::AgentState::Waiting);
        let status = workspace_status(&app, &task);
        assert_eq!(status.key, "waiting");
        assert_eq!(status.name, "Needs you");
        assert!(matches!(status.needs, Some(Need::Reply { .. })));
        assert_eq!(status.agents[0].status.key, "waiting");
        assert!(status.needs_you());
        app.finish_check(&task.id, true);
        term.kill_and_wait().await;
        app.terms.lock().unwrap().remove(&task.id);
        app.starting.lock().unwrap().insert(task.id.clone());
        assert_eq!(workspace_status(&app, &task).key, "starting");
    }

    #[tokio::test]
    async fn unattended_conflicts_are_amber_only_on_the_workspace() {
        let app = super::super::test_support::app();
        let task = conflicted_task();
        let term = live_resolver(&app, &task.id).await;
        for case in [
            "no_step",
            "missing_step",
            "done",
            "timeout",
            "held",
            "stuck",
            "hibernated",
            "exited",
        ] {
            let mut task = task.clone();
            app.activity.lock().unwrap().clear();
            match case {
                "no_step" => task.merge.as_mut().unwrap().resolve_step = None,
                "missing_step" => {
                    task.merge.as_mut().unwrap().resolve_step = Some("missing".into())
                }
                "done" => task.steps[1].status = StepStatus::Done,
                "timeout" => {
                    app.config.lock().unwrap().merge.resolve_timeout = 1;
                    task.merge.as_mut().unwrap().resolve_at =
                        Some(crate::model::now_ms().saturating_sub(1001));
                }
                "held" => task.merge.as_mut().unwrap().held = true,
                "stuck" => {
                    app.config.lock().unwrap().stuck_after_min = 1;
                    app.activity
                        .lock()
                        .unwrap()
                        .entry(task.id.clone())
                        .or_default()
                        .progress(crate::model::now_ms().saturating_sub(60_001));
                }
                "hibernated" => task.run.hibernated = true,
                "exited" => {
                    app.terms.lock().unwrap().remove(&task.id);
                }
                _ => unreachable!(),
            }
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, "conflicts", "{case}");
            assert_eq!(status.name, "Conflicts with main", "{case}");
            assert_eq!(status.colour, ColourRole::Amber);
            assert_eq!(status.branch_colour(), ColourRole::Amber);
            assert_eq!(status.glyph(), "!");
            if case == "stuck" {
                let own = status.agent(&task.id);
                assert_eq!(own.key, "stuck");
                assert_eq!(own.detail, "No recent output");
                assert!(own.agent_row_mark());
            }
            assert!(status.needs_you());
            assert!(!status.merge_icon());
            assert!(status.detail.contains("app/src/ui/specs/specs_panel.rs"));
            assert!(!matches!(
                status.agents[0].status.key.as_str(),
                "conflicts" | "held"
            ));
        }
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn guest_resolver_liveness_is_used_instead_of_the_exited_owner() {
        let app = super::super::test_support::app();
        let mut owner = conflicted_task();
        owner.merge.as_mut().unwrap().resolver = Some("t2".into());
        let mut guest = super::super::test_support::task();
        guest.id = "t2".into();
        guest.workspace = Some(owner.id.clone());
        guest.merge_of = Some(owner.id.clone());
        guest.agent = owner.agent;
        guest.dispatched_at = owner.dispatched_at;
        app.store.lock().unwrap().tasks = vec![owner.clone(), guest];
        let term = live_resolver(&app, "t2").await;
        let status = workspace_status(&app, &owner);
        assert_eq!(status.key, "working");
        assert_eq!(status.source_task.as_deref(), Some("t2"));
        assert_eq!(status.agents[0].status.key, "exited");
        assert_eq!(status.agents[1].status.key, "working");
        let mut unattended = owner.clone();
        unattended.merge.as_mut().unwrap().resolve_step = None;
        app.store.lock().unwrap().tasks[1].merge_of = None;
        let status = workspace_status(&app, &unattended);
        assert_eq!(status.key, "conflicts");
        assert_eq!(status.source_task.as_deref(), Some(owner.id.as_str()));
        report_agent(&app, "t2", crate::model::AgentState::Waiting);
        let status = workspace_status(&app, &unattended);
        assert_eq!(status.needs, None);
        assert!(matches!(status.agent("t2").needs, Some(Need::Reply { .. })));
        term.kill_and_wait().await;
        assert_eq!(workspace_status(&app, &owner).key, "conflicts");
    }

    #[tokio::test]
    async fn queued_runner_shows_the_hosts_pending_repair_instead_of_preparation() {
        let dir = super::super::test_support::TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut owner = conflicted_task();
        owner.steps[0].title = "Plan the implementation".into();
        owner.plan.state = crate::model::PlanState::Approved;
        owner.plan.planning_steps = 1;
        owner.run.hibernated = true;
        owner.merge.as_mut().unwrap().resolver = Some("t2".into());
        let mut runner = owner.clone();
        runner.id = "t2".into();
        runner.workspace = Some(owner.id.clone());
        runner.run.hibernated = false;
        runner.merge = None;
        runner.steps.truncate(1);
        runner.steps[0].title = "Implement the approved plan".into();
        runner.plan.planning_steps = 0;
        runner.review_enabled = Some(true);
        let term = live_resolver(&app, &runner.id).await;
        report_agent(&app, &runner.id, crate::model::AgentState::Idle);
        for state in [MergeState::Conflicts, MergeState::CheckFailed] {
            owner.merge.as_mut().unwrap().state = state;
            for held in [false, true] {
                owner.merge.as_mut().unwrap().held = held;
                app.store.lock().unwrap().tasks = vec![owner.clone(), runner.clone()];
                assert!(crate::review::eligible(
                    &runner,
                    TaskStatus::Idle,
                    false,
                    false
                ));
                // The runner finished implementation, but the host's open repair
                // prevents a review from starting or reserving queue priority.
                assert!(!app.review_queued(&runner));
                assert!(!super::super::review::automatic_ready(&app, &runner));
                assert_eq!(app.queued_reviews(), 0);
                assert_eq!(
                    app.review_queue_reason(&runner),
                    "Waiting for review preparation and checks."
                );
                let status = app.view(&runner).workspace_status;
                let (key, name) = if state == MergeState::Conflicts {
                    ("conflicts", "Conflicts with main")
                } else {
                    ("check_failed", "Checks failed")
                };
                assert_eq!(status.key, key);
                assert_eq!(status.name, name);
                assert_eq!(status.merge.key, key);
                assert_eq!(status.source_task.as_deref(), Some("t1"));
                assert_eq!(status.colour, ColourRole::Amber);
                assert_eq!(status.agent("t2").key, "idle");
                assert!(!status.detail.contains("Waiting for review preparation"));
                assert_eq!(app.state_view().tasks[1].workspace_status, status);
            }
        }
        owner.steps[1].status = StepStatus::Done;
        app.store.lock().unwrap().tasks[0] = owner.clone();
        assert_eq!(app.phase(&owner), "done");
        assert!(app.review_queued(&runner));
        assert!(super::super::review::automatic_ready(&app, &runner));
        assert_eq!(app.queued_reviews(), 1);
        assert_eq!(workspace_status(&app, &runner).key, "review_queued");
        owner.steps[1].status = StepStatus::Pending;
        owner.merge.as_mut().unwrap().state = MergeState::Queued;
        app.store.lock().unwrap().tasks[0] = owner;
        assert!(!app.review_queued(&runner));
        assert!(!super::super::review::automatic_ready(&app, &runner));
        assert_eq!(app.queued_reviews(), 0);
        let status = workspace_status(&app, &runner);
        assert_eq!(status.key, "idle");
        assert!(!status.detail.contains("Waiting for review preparation"));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn host_repair_does_not_replace_runner_work_or_a_question() {
        let app = super::super::test_support::app();
        let mut owner = conflicted_task();
        owner.run.hibernated = true;
        owner.merge.as_mut().unwrap().resolver = Some("t2".into());
        let mut runner = owner.clone();
        runner.id = "t2".into();
        runner.workspace = Some(owner.id.clone());
        runner.run.hibernated = false;
        runner.merge = None;
        runner.steps.truncate(1);
        runner.steps[0].status = StepStatus::InProgress;
        app.store.lock().unwrap().tasks = vec![owner.clone(), runner.clone()];
        let term = live_resolver(&app, &runner.id).await;
        assert_eq!(workspace_status(&app, &runner).key, "working");
        for state in [MergeState::Conflicts, MergeState::CheckFailed] {
            owner.merge.as_mut().unwrap().state = state;
            app.store.lock().unwrap().tasks[0] = owner.clone();
            report_agent(&app, &runner.id, crate::model::AgentState::Waiting);
            let status = workspace_status(&app, &runner);
            assert_eq!(status.key, "waiting");
            assert!(matches!(status.needs, Some(Need::Reply { .. })));
            assert_eq!(status.source_task.as_deref(), Some("t2"));
        }
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn merge_failures_holds_queue_and_landing_never_replace_the_agents_own_state() {
        let app = super::super::test_support::app();
        let mut task = conflicted_task();
        let term = live_resolver(&app, &task.id).await;
        for state in [
            MergeState::Conflicts,
            MergeState::CheckFailed,
            MergeState::Queued,
            MergeState::Merged,
        ] {
            task.merge.as_mut().unwrap().state = state;
            for held in [false, true] {
                task.merge.as_mut().unwrap().held = held;
                let status = workspace_status(&app, &task);
                let own = status.agent(&task.id);
                assert_eq!(own.key, "working", "{state:?}, held={held}");
                assert_eq!(own.colour, ColourRole::Accent);
                assert_eq!(own.merge.key, "none");
                assert!(!own.needs_you());
                assert!(own.agents.is_empty());
                assert_eq!(status.merge_icon(), state == MergeState::Merged);
            }
        }
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn paused_hibernated_and_finished_reviewers_have_quiet_agent_rows() {
        let app = super::super::test_support::app();
        let mut task = conflicted_task();
        let term = live_resolver(&app, &task.id).await;
        term.pause().unwrap();
        task.run.hibernated = true;
        task.run.paused = true;
        let own = workspace_status(&app, &task).agent(&task.id);
        assert_eq!(own.name, "Paused");
        assert!(own.agent_dimmed());
        assert!(!own.agent_row_mark());
        term.kill_and_wait().await;
        app.terms.lock().unwrap().remove(&task.id);
        task.run.paused = false;
        let own = workspace_status(&app, &task).agent(&task.id);
        assert_eq!(own.name, "Hibernated");
        assert!(own.agent_dimmed());
        assert!(!own.agent_row_mark());
        task.run.hibernated = false;
        task.merge = None;
        task.review_of = Some("owner".into());
        task.steps
            .iter_mut()
            .for_each(|step| step.status = StepStatus::Done);
        let own = workspace_status(&app, &task).agent(&task.id);
        assert_eq!(own.key, "exited");
        assert!(!own.agent_row_mark());
    }

    #[tokio::test]
    async fn worker_train_and_landing_checks_keep_their_kind_on_shells_and_slot_tickets() {
        use super::super::test_support;
        use crate::pty::{Spawn, Terminal};
        let app = test_support::app();
        let mut task = test_support::task();
        task.add_step("Build".into(), None);
        task.worktree = Some(app.repo.clone());
        task.branch = Some("treadle/fixture".into());
        app.store.lock().unwrap().tasks = vec![task.clone()];
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "exec sleep 30".into()],
                cwd: &app.repo,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 80,
                rows: 24,
            },
            |_| {},
        )
        .unwrap();
        for (kind, key, colour) in [
            (CheckKind::Worker, "checking", ColourRole::Accent),
            (CheckKind::Train, "merging", ColourRole::Green),
            (CheckKind::Landing, "merging", ColourRole::Green),
        ] {
            app.publish_check(
                &task.id,
                &app.repo,
                term.clone(),
                crate::model::CheckShell {
                    kind,
                    command: "cargo test".into(),
                    index: 1,
                    total: 2,
                    started_at: crate::model::now_ms(),
                    passed: None,
                },
                true,
            );
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, key);
            assert_eq!(status.colour, colour);
            assert!(!status.check_slot_wait);
            assert!(!status.merge_icon());
            assert_eq!(
                status.merge.key,
                if kind == CheckKind::Worker {
                    "none"
                } else {
                    "merging"
                }
            );
            app.finish_check(&task.id, true);
            let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
            let holder = pool.acquire("holder".into(), 1, false).await.unwrap();
            let waiting_pool = pool.clone();
            let slot_key = format!("{}#{}", app.repo.display(), task.id);
            let waiter =
                tokio::spawn(
                    async move { waiting_pool.acquire_kind(slot_key, || 1, true, kind).await },
                );
            crate::test_wait::timeout(async {
                while pool.status().unwrap().waiting != 1 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, key);
            assert_eq!(status.name, "Waiting for a check slot");
            assert!(status.check_slot_wait);
            waiter.abort();
            let _ = waiter.await;
            drop(holder);
        }
        task.settled = true;
        task.merge = Some(merge::Record {
            state: MergeState::Merged,
            commit: Some("abc12345678".into()),
            ..Default::default()
        });
        let status = workspace_status(&app, &task);
        assert_eq!(status.key, "settled");
        assert_eq!(status.detail, "Merged abc1234");
        term.kill_and_wait().await;
    }

    #[test]
    fn human_review_gates_are_published_before_merge_readiness() {
        let app = super::super::test_support::app();
        let mut task = super::super::test_support::task();
        task.add_step("Build".into(), None);
        task.steps[0].status = StepStatus::Done;
        task.worktree = Some("/fixture".into());
        task.branch = Some("treadle/fixture".into());
        task.review_enabled = Some(false);
        app.config.lock().unwrap().review.human = crate::review::Human::InsteadOfAgent;
        assert_eq!(workspace_status(&app, &task).key, "awaiting_you");
        task.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"you","state":"passed","at_steps":1,"requested_at":1})).unwrap());
        assert_eq!(workspace_status(&app, &task).key, "ready");
        task.review.as_mut().unwrap().state = crate::review::ReviewState::Changes;
        assert_eq!(workspace_status(&app, &task).key, "changes");
    }

    #[test]
    fn queue_position_uses_the_daemons_landing_order() {
        let app = super::super::test_support::app();
        let mut task = super::super::test_support::task();
        task.add_step("Build".into(), None);
        task.steps[0].status = StepStatus::Done;
        task.review_enabled = Some(false);
        task.worktree = Some("/fixture".into());
        task.branch = Some("treadle/fixture".into());
        task.merge = Some(merge::Record {
            queued: true,
            position: Some(7),
            ..Default::default()
        });
        let status = workspace_status(&app, &task);
        assert_eq!(status.merge.position, Some(7));
        assert_eq!(status.name, "Queued #7");
    }

    #[test]
    fn merge_hold_overrides_finished_review_on_every_endpoint() {
        let app = super::super::test_support::app();
        let mut task = super::super::test_support::task();
        task.review_enabled = Some(false);
        task.steps.push(Step::new("1".into(), "Build".into()));
        task.steps[0].status = StepStatus::Done;
        task.worktree = Some("/fixture".into());
        task.branch = Some("treadle/fixture".into());
        assert_eq!(workspace_status(&app, &task).key, "ready");
        for (record, expected) in [
            (
                merge::Record {
                    stage: "main-failing".into(),
                    held: false,
                    ..Default::default()
                },
                "main_failing",
            ),
            (
                merge::Record {
                    held: true,
                    ..Default::default()
                },
                "held",
            ),
            (
                merge::Record {
                    state: MergeState::Conflicts,
                    ..Default::default()
                },
                "conflicts",
            ),
            (
                merge::Record {
                    state: MergeState::CheckFailed,
                    ..Default::default()
                },
                "check_failed",
            ),
        ] {
            task.merge = Some(record);
            app.store.lock().unwrap().tasks = vec![task.clone()];
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, expected);
            assert_eq!(status.colour, ColourRole::Amber);
            assert_eq!(status.merge.key, expected);
            assert_eq!(app.view(&task).workspace_status, status);
            assert_eq!(app.state_view().tasks[0].workspace_status, status);
        }
    }

    #[tokio::test]
    async fn when_ready_authorization_preserves_work_review_and_fixing_statuses() {
        use super::super::test_support;
        use crate::pty::{Spawn, Terminal};
        let app = test_support::app();
        let mut task = test_support::task();
        task.worktree = Some(app.repo.clone());
        task.branch = Some("treadle/fixture".into());
        task.steps.clear();
        task.add_step("Build".into(), None);
        task.agent = Some(crate::model::Agent::Codex);
        task.dispatched_at = Some(crate::model::now_ms());
        task.review_enabled = Some(false);
        task.merge = Some(merge::Record {
            queued: true,
            position: Some(9),
            ..Default::default()
        });
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "printf 'Working (esc to interrupt)'; sleep 30".into(),
                ],
                cwd: task.worktree.as_deref().unwrap(),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 80,
                rows: 24,
            },
            |_| {},
        )
        .unwrap();
        app.terms
            .lock()
            .unwrap()
            .insert(task.id.clone(), term.clone());
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        for expected in ["working", "review_queued", "fixing"] {
            if expected != "working" {
                app.terms.lock().unwrap().remove(&task.id);
                term.kill_and_wait().await;
                task.steps[0].status = StepStatus::Done;
                task.review_enabled = Some(true);
                if expected == "fixing" {
                    task.review_fix.sent_for = Some("r1".into());
                    task.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"r1","state":"changes","at_steps":1,"requested_at":1})).unwrap());
                }
            }
            app.store.lock().unwrap().tasks = vec![task.clone()];
            let status = workspace_status(&app, &task);
            assert_eq!(status.key, expected, "{status:?}");
            assert_eq!(status.merge.position, None);
            assert!(!status.name.contains("Queued"));
            assert!(status.detail.contains("Merges automatically when ready"));
            assert_eq!(app.view(&task).workspace_status, status);
            assert_eq!(app.state_view().tasks[0].workspace_status, status);
        }
        task.review_enabled = Some(false);
        task.review_fix = Default::default();
        task.review = None;
        app.store.lock().unwrap().tasks = vec![task.clone()];
        assert_eq!(workspace_status(&app, &task).name, "Queued #9");
    }

    #[test]
    fn empty_owner_waits_for_guest_review() {
        let app = super::super::test_support::app();
        let mut owner = super::super::test_support::task();
        owner.worktree = Some("/fixture".into());
        owner.branch = Some("treadle/fixture".into());
        let mut guest = owner.clone();
        guest.id = "t2".into();
        guest.workspace = Some(owner.id.clone());
        guest.review_enabled = Some(true);
        guest.steps.push(Step::new("1".into(), "Build".into()));
        guest.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks = vec![owner.clone(), guest.clone()];
        assert_eq!(workspace_status(&app, &owner).key, "review_queued");
        guest.review_enabled = Some(false);
        app.store.lock().unwrap().tasks = vec![owner.clone(), guest];
        assert_eq!(workspace_status(&app, &owner).key, "ready");
    }

    #[test]
    fn default_workspace_uses_guest_status_and_ignores_settled_history() {
        let app = super::super::test_support::app();
        let mut guest = super::super::test_support::task();
        guest.workspace = Some(ROOT.into());
        guest.review_enabled = Some(true);
        guest.steps.push(Step::new("1".into(), "Build".into()));
        guest.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks = vec![guest];
        assert_eq!(
            app.root_view(Default::default()).workspace_status.key,
            "review_queued"
        );
        app.store.lock().unwrap().tasks[0].settled = true;
        assert_eq!(
            app.root_view(Default::default()).workspace_status.key,
            "draft"
        );
    }

    #[test]
    fn exited_manual_guests_without_work_do_not_vote() {
        let app = super::super::test_support::app();
        let mut guest = super::super::test_support::task();
        guest.workspace = Some(ROOT.into());
        guest.manual = true;
        guest.agent = Some(crate::model::Agent::Claude);
        guest.dispatched_at = Some(1);
        guest.exit_code = Some(0);
        app.store.lock().unwrap().tasks = vec![guest];
        let status = app.root_view(Default::default()).workspace_status;
        assert_eq!(status.key, "draft");
        assert_eq!(status.agents.len(), 1);
        assert_eq!(status.agents[0].now, "Exited");
    }

    #[test]
    fn undispatched_guest_agents_stay_hidden() {
        let app = super::super::test_support::app();
        let host = super::super::test_support::task();
        let regular = crate::model::TaskRecord {
            id: "regular".into(),
            workspace: Some(host.id.clone()),
            agent: Some(crate::model::Agent::Claude),
            manual: true,
            exit_code: Some(1),
            ..Default::default()
        };
        app.store.lock().unwrap().tasks = vec![host.clone(), regular];
        let status = workspace_status(&app, &host);
        assert!(!status.agents.iter().any(|agent| agent.task == "regular"));
    }

    #[tokio::test]
    async fn state_and_merge_queue_publish_identical_status_after_a_hold() {
        use super::super::test_support::{TestDir, git_workspace};
        let directory = TestDir::new();
        let app = git_workspace(&directory).await;
        app.with_task("t1", |task| {
            task.merge = Some(merge::Record {
                held: true,
                error: Some("Choose a review profile.".into()),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        app.store
            .lock()
            .unwrap()
            .merge_queue
            .push(merge::QueueItem {
                task: "t1".into(),
                settle: false,
                when_ready: true,
                waiting_resolution: false,
            });
        let queue = super::super::merges::queue::status(axum::extract::State(app.clone()))
            .await
            .unwrap()
            .0;
        let task = app
            .state_view()
            .tasks
            .into_iter()
            .find(|task| task.id == "t1")
            .unwrap();
        assert_eq!(queue.queue[0].workspace_status, task.workspace_status);
        assert_eq!(task.workspace_status.key, "held");
        assert!(!task.workspace_status.detail.contains(['{', '}']));
    }

    #[tokio::test]
    async fn a_question_asked_while_fixing_review_findings_needs_you() {
        use crate::daemon::views::claude_question_tests::{ASKED, asking_worker};
        use crate::workspace_status::Need;
        let app = super::super::test_support::app();
        let mut task = super::super::test_support::task();
        task.review_fix.sent_for = Some("r1".into());
        task.review = Some(crate::review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "r1".into(),
            state: crate::review::ReviewState::Changes,
            summary: Some("Two files are outside the module".into()),
            at_steps: 1,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        let task = asking_worker(&app, task).await;
        let view = app.view(&task);
        assert_eq!(view.phase, "fixing");
        let status = &view.workspace_status;
        assert_eq!(status.key, "waiting", "{status:?}");
        assert_eq!(
            status.needs,
            Some(Need::Reply {
                prompt: ASKED.into()
            })
        );
        app.term(&task.id).unwrap().kill_and_wait().await;
    }

    /// A dispatched `agent` worker at the prompt with step 1 in progress,
    /// last seen making progress at `since`.
    async fn idle_worker(
        app: &super::super::Shared,
        agent: crate::model::Agent,
        since: u64,
    ) -> crate::model::TaskRecord {
        use crate::model::{AgentState, Session, StepStatus};
        *app.codex_questions.lock().unwrap() =
            crate::codex_questions::Cache::with_home(app.repo.join("home"));
        let mut task = super::super::test_support::task();
        task.agent = Some(agent);
        task.review_enabled = Some(false);
        task.dispatched_at = Some(1);
        task.run.running = true;
        task.run.session = Some(Session {
            agent,
            id: "session".into(),
        });
        task.add_step("Draft the spec".into(), None);
        task.steps[0].status = StepStatus::InProgress;
        app.store.lock().unwrap().tasks.push(task.clone());
        let term = super::super::test_support::test_terminal().await;
        app.terms.lock().unwrap().insert(task.id.clone(), term);
        app.agent_states.lock().unwrap().insert(
            task.id.clone(),
            crate::monitor::HookState::from_hook(AgentState::Idle, since),
        );
        quiet_since(app, &task.id, since);
        task
    }

    fn quiet_since(app: &super::super::Shared, id: &str, since: u64) {
        app.activity
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .last_progress_at = Some(since);
    }

    #[tokio::test]
    async fn a_worker_that_stops_with_open_steps_needs_you() {
        use crate::model::{Agent, StepStatus, now_ms};
        let app = super::super::test_support::app();
        let mut task = idle_worker(&app, Agent::Claude, now_ms()).await;
        let status = super::workspace_status(&app, &task);
        assert_eq!(
            status.key, "idle",
            "a turn that just ended gets a grace period"
        );
        assert_eq!(status.needs, None);

        quiet_since(&app, &task.id, now_ms() - super::STOPPED_AFTER_MS);
        let status = super::workspace_status(&app, &task);
        let need = Some(Need::Reply {
            prompt: "Stopped with step 1 open: Draft the spec".into(),
        });
        assert_eq!(status.key, "waiting", "{status:?}");
        assert_eq!(status.needs, need);
        assert_eq!(status.agents[0].needs, need);
        assert_eq!(status.agents[0].now, "Needs you · step 1");

        task.steps[0].status = StepStatus::Done;
        app.store.lock().unwrap().tasks = vec![task.clone()];
        let status = super::workspace_status(&app, &task);
        assert_ne!(
            status.key, "waiting",
            "finished work is complete, not stopped"
        );
        assert_eq!(status.needs, None);

        // A fix round is unfinished even before the worker adds its repair step.
        task.review_enabled = Some(true);
        task.review_fix.sent_for = Some("r1".into());
        task.review = Some(crate::review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "r1".into(),
            state: crate::review::ReviewState::Changes,
            summary: Some("Two files are outside the module".into()),
            at_steps: 1,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        app.store.lock().unwrap().tasks = vec![task.clone()];
        let status = super::workspace_status(&app, &task);
        assert_eq!(app.view(&task).phase, "fixing");
        assert_eq!(
            status.needs,
            Some(Need::Reply {
                prompt: "Stopped before fixing the review findings.".into()
            })
        );
        app.term(&task.id).unwrap().kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_codex_worker_that_stops_while_fixing_asks_its_unanswered_question() {
        use crate::model::{Agent, StepStatus};
        let app = super::super::test_support::app();
        let mut task = idle_worker(&app, Agent::Codex, 0).await;
        let logs = app.repo.join("home/.codex/sessions/2026/11/01");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("rollout-fixture-session.jsonl"),
            include_str!("../../tests/data/codex_0166_questions/t276.jsonl"),
        )
        .unwrap();
        task.steps[0].status = StepStatus::Done;
        task.add_step("Address review round 1".into(), None);
        task.steps[1].status = StepStatus::InProgress;
        task.review_enabled = Some(true);
        task.review_fix.sent_for = Some("r1".into());
        task.review = Some(crate::review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "r1".into(),
            state: crate::review::ReviewState::Changes,
            summary: Some("Two files are outside the module".into()),
            at_steps: 1,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        app.store.lock().unwrap().tasks = vec![task.clone()];
        let view = app.view(&task);
        assert_eq!(view.phase, "fixing");
        assert_eq!(view.workspace_status.key, "fixing", "its log just grew");
        assert_eq!(view.need_id, None);

        // A resize or a draft on the screen is not the agent's progress.
        quiet_since(&app, &task.id, crate::model::now_ms());
        app.codex_questions
            .lock()
            .unwrap()
            .age(Agent::Codex, "session", super::STOPPED_AFTER_MS);
        let view = app.view(&task);
        let need = Some(Need::Reply {
            prompt: "When should I apply the antislop skill?\n- During the work\n- After the work"
                .into(),
        });
        assert_eq!(
            view.workspace_status.key, "waiting",
            "{:?}",
            view.workspace_status
        );
        assert_eq!(view.workspace_status.needs, need);
        assert_eq!(view.workspace_status.agents[0].needs, need);
        assert!(view.need_id.is_some());
        app.term(&task.id).unwrap().kill_and_wait().await;
    }

    #[tokio::test]
    async fn stopped_skips_background_waits_and_asks_a_codex_question_left_unanswered() {
        use crate::model::{Agent, TaskStatus, now_ms};
        use std::io::Write;
        let app = super::super::test_support::app();
        let task = idle_worker(&app, Agent::Claude, 0).await;
        let logs = app.repo.join("home/.claude/projects/-fixture-project");
        std::fs::create_dir_all(&logs).unwrap();
        let path = logs.join("session.jsonl");
        std::fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::json!({"type":"assistant","message":{"content":[
                    {"type":"tool_use","id":"toolu_verify","name":"Bash","input":{"command":"tools/verify_all.sh","run_in_background":true}}
                ]}})
            ),
        )
        .unwrap();
        let later = || now_ms() + 10 * super::STOPPED_AFTER_MS;
        super::super::monitor::observe_session_progress(&app, &task.id, now_ms());
        assert_eq!(
            super::stopped(&app, &task, TaskStatus::Idle, false, later()),
            None,
            "the worker waits for its own background run"
        );
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"user","message":{"role":"user","content":"<task-notification>\n<tool-use-id>toolu_verify</tool-use-id>\n<status>completed</status>\n</task-notification>"}})
        )
        .unwrap();
        super::super::monitor::observe_session_progress(&app, &task.id, now_ms());
        assert_eq!(
            super::stopped(&app, &task, TaskStatus::Idle, false, later()).as_deref(),
            Some("Stopped with step 1 open: Draft the spec")
        );
        app.term(&task.id).unwrap().kill_and_wait().await;

        let app = super::super::test_support::app();
        let task = idle_worker(&app, Agent::Codex, 0).await;
        let logs = app.repo.join("home/.codex/sessions/2026/11/01");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("rollout-fixture-session.jsonl"),
            include_str!("../../tests/data/codex_0166_questions/t276.jsonl"),
        )
        .unwrap();
        super::super::monitor::observe_session_progress(&app, &task.id, now_ms());
        assert_eq!(
            super::stopped(&app, &task, TaskStatus::Idle, false, later()).as_deref(),
            Some("When should I apply the antislop skill?\n- During the work\n- After the work"),
            "a question the worker worked past is still unanswered"
        );
        app.term(&task.id).unwrap().kill_and_wait().await;
    }
}
