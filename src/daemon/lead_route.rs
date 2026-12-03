//! Routes a worker's question to the agent that dispatched it, once per need.
//!
//! The human still sees every need on the board; the lead's tell is extra.
//! A task with no lead keeps its need with the human alone.

use super::lifecycle::owner_lifecycle;
use super::{App, ROOT, Shared, tell};
use crate::agent_screen::BlockedKind;
use crate::model::{LeadNeed, LeadOutcome, StateView, TaskRecord, TaskStatus, TaskView, now_ms};
use crate::workspace_status::Need;
use std::time::Duration;

const PROMPT_CHARS: usize = 300;
const RETRY_MS: u64 = 30_000;
const TELL_TIMEOUT: u64 = 15;

enum Lead {
    Ready,
    /// Starting or restarting; decide on a later pass.
    Later,
    /// Hibernated, exited or itself needing you.
    Away,
}

/// Called from the monitor tick with the state view it already computed.
pub(super) fn schedule(app: &Shared, state: &StateView) {
    for view in &state.tasks {
        let Ok(record) = app.task(&view.id) else {
            continue;
        };
        // No lead, such as a task dispatched from a plain shell, or a task
        // that leads itself: nothing is told or recorded, and the need stays
        // on the human's Needs you list and in their notification.
        let Some(lead) = record.lead.clone().filter(|lead| *lead != view.id) else {
            continue;
        };
        if record.settled {
            continue;
        }
        let Some(need) = view
            .attention_id
            .clone()
            .filter(|id| id.starts_with("need:"))
        else {
            continue;
        };
        if record
            .lead_need
            .as_ref()
            .is_some_and(|routed| !retry_due(routed, &need))
        {
            continue;
        }
        let Some(question) = routable(app, view) else {
            continue;
        };
        match lead_state(app, state, &lead) {
            Lead::Later => {}
            Lead::Away => {
                let _ = app.with_task(&view.id, |task| {
                    task.lead_need = Some(LeadNeed {
                        need: need.clone(),
                        lead: lead.clone(),
                        at: now_ms(),
                        outcome: LeadOutcome::Skipped,
                    });
                    Ok(())
                });
            }
            Lead::Ready => {
                let text = message(view, &question);
                let app = app.clone();
                let id = view.id.clone();
                tokio::spawn(async move {
                    if let Err(error) = deliver(&app, &id, &lead, &need, text).await {
                        eprintln!("treadle: route {id}'s question to {lead}: {error:#}");
                    }
                });
            }
        }
    }
}

fn retry_due(routed: &LeadNeed, need: &str) -> bool {
    routed.need != need || routed.outcome == LeadOutcome::Failed && now_ms() >= routed.at + RETRY_MS
}

/// The agent's own need, not a workspace-level one such as a missing plan.
fn own_need<'a>(view: &'a TaskView, id: &str) -> Option<&'a Need> {
    let status = &view.workspace_status;
    match status.agents.iter().find(|agent| agent.task == id) {
        Some(agent) => agent.needs.as_ref(),
        None => status
            .is_source(id)
            .then_some(status.needs.as_ref())
            .flatten(),
    }
}

/// ` · asked <lead> <age> ago` while the routed question is still open.
pub(super) fn asked(app: &App, task: &TaskRecord) -> Option<String> {
    let routed = task
        .lead_need
        .as_ref()
        .filter(|routed| routed.outcome == LeadOutcome::Told)?;
    if current_need(app, &task.id).as_deref() != Some(routed.need.as_str()) {
        return None;
    }
    let minutes = now_ms().saturating_sub(routed.at) / 60_000;
    let age = match minutes {
        0 => "<1m".to_owned(),
        1..60 => format!("{minutes}m"),
        _ => format!("{}h", minutes / 60),
    };
    Some(format!(" · asked {} {age} ago", routed.lead))
}

fn current_need(app: &App, id: &str) -> Option<String> {
    let store = app.store.lock().unwrap();
    store
        .need_identities
        .get(id)
        .map(|identity| format!("need:{}", identity.id))
}

/// The question text when the worker waits on a question or menu. Approval,
/// update and trust prompts stay with the user.
fn routable(app: &App, view: &TaskView) -> Option<String> {
    let Some(Need::Reply { prompt }) = own_need(view, &view.id) else {
        return None;
    };
    let term = app
        .term(&view.id)
        .filter(|term| term.exit_code().is_none())?;
    let blocking = app.blocking_prompt(&view.id, &term);
    if matches!(
        blocking,
        Some(BlockedKind::Approval | BlockedKind::Update | BlockedKind::Trust)
    ) {
        return None;
    }
    let catalog = app
        .question_catalog(&view.id)
        .filter(|catalog| catalog.kind != "permission")
        .map(|catalog| catalog.prompt);
    let dialog = || {
        let adapter = app.adapter(app.run_agent(&view.id))?;
        let lines = term.read_screen(usize::MAX, 0).lines;
        let text = crate::agent_screen::dialog_region(&adapter, &lines).join("\n");
        (!text.trim().is_empty()).then_some(text)
    };
    let text = catalog
        .or_else(|| blocking.is_some().then(dialog).flatten())
        .unwrap_or_else(|| prompt.clone());
    Some(clip(&text))
}

fn clip(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > PROMPT_CHARS {
        let mut clipped: String = flat.chars().take(PROMPT_CHARS - 1).collect();
        clipped.push('…');
        clipped
    } else {
        flat
    }
}

fn message(view: &TaskView, question: &str) -> String {
    let title = if view.title.trim().is_empty() {
        view.label.as_deref().unwrap_or_default()
    } else {
        &view.title
    };
    let id = &view.id;
    format!(
        "{id} ({title}) needs an answer: \"{question}\". Reply with treadle send {id} \"<answer>\" (or --key for a menu), or leave it for the user."
    )
}

fn lead_state(app: &App, state: &StateView, lead: &str) -> Lead {
    let view = if lead == ROOT {
        Some(&state.root)
    } else {
        state.tasks.iter().find(|task| task.id == lead)
    };
    let Some(view) = view.filter(|view| !view.settled) else {
        return Lead::Away;
    };
    if app.starting.lock().unwrap().contains(lead) {
        return Lead::Later;
    }
    match view.status {
        TaskStatus::Starting | TaskStatus::SettingUp => return Lead::Later,
        TaskStatus::Working | TaskStatus::Idle | TaskStatus::Done => {}
        _ => return Lead::Away,
    }
    if own_need(view, lead).is_some() || !free(app, lead) {
        return Lead::Away;
    }
    Lead::Ready
}

/// Live checks repeated under the lead's lock, just before typing.
pub(super) fn free(app: &App, lead: &str) -> bool {
    app.run_agent(lead)
        .and_then(crate::agent_message::MessageAdapter::new)
        .is_some()
        && app.run(lead).is_ok_and(|run| !run.hibernated)
        && app.term(lead).is_some_and(|term| {
            term.exit_code().is_none()
                && !term.paused()
                && app.blocking_prompt(lead, &term).is_none()
        })
        && app.queued_codex_count(lead).is_none()
        && !matches!(
            app.live_status(lead, app.run_agent(lead), app.term(lead).as_ref()),
            TaskStatus::Waiting | TaskStatus::Stuck | TaskStatus::Exited | TaskStatus::Hibernated
        )
}

async fn deliver(
    app: &Shared,
    id: &str,
    lead: &str,
    need: &str,
    text: String,
) -> anyhow::Result<()> {
    if crate::pty::Host::in_blocking_pool() {
        return deliver_blocking(&app, &id, &lead, &need, text).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let lead = lead.to_string();
    let need = need.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(deliver_blocking(&app, &id, &lead, &need, text))
    })
    .await
}

async fn deliver_blocking(
    app: &Shared,
    id: &str,
    lead: &str,
    need: &str,
    text: String,
) -> anyhow::Result<()> {
    let Ok(_route) = app.lifecycle(&format!("lead-route:{id}")).try_lock_owned() else {
        return Ok(());
    };
    let task = app.task(id).map_err(|error| anyhow::anyhow!(error.1))?;
    if task
        .lead_need
        .as_ref()
        .is_some_and(|routed| !retry_due(routed, need))
        || current_need(app, id).as_deref() != Some(need)
    {
        return Ok(());
    }
    let owner = owner_lifecycle(app, lead).map_err(|error| anyhow::anyhow!(error.1))?;
    let _owner_guard = match owner.as_ref().map(|owner| owner.try_lock()) {
        Some(Ok(guard)) => Some(guard),
        Some(Err(_)) => return Ok(()),
        None => None,
    };
    let Ok(_guard) = app.lifecycle(lead).try_lock_owned() else {
        return Ok(());
    };
    if !free(app, lead) {
        return Ok(());
    }
    let request = tell::Request {
        sender: None,
        text,
        now: false,
        timeout: TELL_TIMEOUT,
    };
    let report = tell::deliver_locked(
        app,
        lead,
        &request,
        tokio::time::Instant::now() + Duration::from_secs(request.timeout),
        false,
    )
    .await
    .unwrap_or_else(|error| tell::Report::failed(format!("{error:#}")));
    tell::remember(app, lead, &request, &report);
    let outcome = match report.state {
        tell::DeliveryState::Failed => LeadOutcome::Failed,
        tell::DeliveryState::Unverified => LeadOutcome::Unverified,
        _ => LeadOutcome::Told,
    };
    app.with_task(id, |task| {
        task.lead_need = Some(LeadNeed {
            need: need.into(),
            lead: lead.into(),
            at: now_ms(),
            outcome,
        });
        Ok(())
    })
    .map_err(|error| anyhow::anyhow!(error.1))?;
    app.flush_store()
        .await
        .map_err(|error| anyhow::anyhow!(error.1))?;
    eprintln!(
        "treadle: {id}: question routed to {lead}; {:?}{}",
        report.state,
        report
            .reason
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default()
    );
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::daemon::test_support::{self, TestDir};
    use crate::model::{Agent, AgentState, Session, TaskRecord};
    use crate::pty::{Spawn, Terminal};
    use std::sync::Arc;

    const QUESTION: &str = "Port 4317 is taken by a server in the main worktree.\nUse 4318 or stop it?\n❯ 1. Use 4318\n  2. Stop the server\nEnter to select · Esc to cancel";

    async fn screen(text: &str) -> Arc<Terminal> {
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "printf '%s' \"$1\"; exec sleep 60".into(),
                    "sh".into(),
                    text.into(),
                ],
                cwd: std::path::Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 100,
                rows: 30,
            },
            |_| {},
        )
        .unwrap();
        let last = text.lines().last().unwrap_or_default().trim().to_owned();
        crate::test_wait::timeout(async {
            while !term
                .read_screen(usize::MAX, 0)
                .lines
                .iter()
                .any(|line| line.contains(&last))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term
    }

    fn told(dir: &TestDir) -> Vec<String> {
        std::fs::read_to_string(dir.0.join("events"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|event| event["event"] == "text")
            .filter_map(|event| event["value"].as_str().map(str::to_owned))
            .collect()
    }

    fn worker() -> TaskRecord {
        TaskRecord {
            id: "t3".into(),
            title: "Voicebook API".into(),
            manual: true,
            agent: Some(Agent::Claude),
            dispatched_at: Some(1),
            lead: Some(ROOT.into()),
            ..test_support::task()
        }
    }

    /// A Claude lead in a scripted terminal and a worker showing `text`.
    async fn fixture(worker_screen: &str) -> (TestDir, Shared, Arc<Terminal>) {
        let (dir, app, lead) = tell::message_fixture(Agent::Claude, "idle").await;
        app.root.lock().unwrap().dispatched_at = Some(1);
        app.store.lock().unwrap().tasks.push(worker());
        let term = screen(worker_screen).await;
        app.terms.lock().unwrap().insert("t3".into(), term);
        (dir, app, lead)
    }

    async fn pass(app: &Shared) -> TaskView {
        let state = {
            let app = app.clone();
            tokio::task::spawn_blocking(move || app.state_view())
                .await
                .unwrap()
        };
        schedule(app, &state);
        state
            .tasks
            .into_iter()
            .find(|task| task.id == "t3")
            .unwrap()
    }

    async fn until_routed(app: &Shared, need: &str) -> LeadNeed {
        crate::test_wait::timeout(async {
            loop {
                if let Some(routed) = app
                    .task("t3")
                    .unwrap()
                    .lead_need
                    .filter(|routed| routed.need == need)
                {
                    return routed;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap()
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    async fn stop(app: &Shared) {
        let terms: Vec<_> = app.terms.lock().unwrap().values().cloned().collect();
        for term in terms {
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn each_new_question_tells_the_running_lead_once_and_a_restart_sends_none() {
        let (dir, app, lead) = fixture(QUESTION).await;
        let view = pass(&app).await;
        let need = view.attention_id.clone().unwrap();
        assert!(need.starts_with("need:"));
        let routed = until_routed(&app, &need).await;
        assert_eq!(routed.lead, ROOT);
        assert_eq!(routed.outcome, LeadOutcome::Told);
        let messages = told(&dir);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(
            messages[0].starts_with("t3 (Voicebook API) needs an answer: \"Port 4317 is taken by a server in the main worktree. Use 4318 or stop it? ❯ 1. Use 4318 2. Stop the server"),
            "{}",
            messages[0]
        );
        assert!(messages[0].ends_with(
            "\". Reply with treadle send t3 \"<answer>\" (or --key for a menu), or leave it for the user."
        ));
        // Later ticks see the same need and stay quiet.
        for _ in 0..3 {
            pass(&app).await;
        }
        settle().await;
        assert_eq!(told(&dir).len(), 1);

        // The board, show and phone detail say the lead has it; the age moves
        // without changing the need.
        let view = pass(&app).await;
        let detail = &view.workspace_status.detail;
        assert_eq!(
            detail,
            "The agent is waiting for you to choose an option. · asked root <1m ago"
        );
        assert!(crate::client::task_text(&view).contains(&format!("Detail: {detail}\n")));
        let own = &view.workspace_status.agents[0].status;
        assert!(
            own.detail.ends_with(" · asked root <1m ago"),
            "{}",
            own.detail
        );
        assert!(matches!(
            &own.needs,
            Some(Need::Reply { prompt }) if !prompt.contains("asked")
        ));
        app.with_task("t3", |task| {
            task.lead_need.as_mut().unwrap().at -= 5 * 60_000;
            Ok(())
        })
        .unwrap();
        let view = pass(&app).await;
        assert!(
            view.workspace_status
                .detail
                .ends_with(" · asked root 5m ago")
        );
        assert_eq!(view.attention_id.as_deref(), Some(need.as_str()));
        settle().await;
        assert_eq!(told(&dir).len(), 1);

        // Answered: the worker works again, then asks something else.
        let old = app
            .terms
            .lock()
            .unwrap()
            .insert("t3".into(), screen("Working on it").await);
        old.unwrap().kill_and_wait().await;
        app.agent_states.lock().unwrap().insert(
            "t3".into(),
            crate::monitor::HookState::from_hook(AgentState::Working, now_ms()),
        );
        assert!(pass(&app).await.attention_id.is_none());
        app.agent_states.lock().unwrap().remove("t3");
        let second = "Which voice should the sample use?\n❯ 1. Ava\n  2. Leo\nEnter to select · Esc to cancel";
        let old = app
            .terms
            .lock()
            .unwrap()
            .insert("t3".into(), screen(second).await);
        old.unwrap().kill_and_wait().await;
        let view = pass(&app).await;
        assert_ne!(view.attention_id.as_deref(), Some(need.as_str()));
        crate::test_wait::timeout(async {
            while told(&dir).len() < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(told(&dir)[1].contains("Which voice should the sample use?"));
        let need = view.attention_id.clone().unwrap();
        assert_eq!(until_routed(&app, &need).await.outcome, LeadOutcome::Told);

        // A restarted server reloads the routed need and does not repeat it.
        app.flush_store().await.unwrap();
        let restarted = test_support::app();
        *restarted.store.lock().unwrap() =
            serde_json::from_slice(&std::fs::read(&app.state_file).unwrap()).unwrap();
        {
            let mut root = restarted.root.lock().unwrap();
            root.agent = Some(Agent::Claude);
            root.run.running = true;
            root.dispatched_at = Some(1);
        }
        let terms = app.terms.lock().unwrap().clone();
        *restarted.terms.lock().unwrap() = terms;
        let view = pass(&restarted).await;
        assert_eq!(view.attention_id, Some(need));
        settle().await;
        assert_eq!(told(&dir).len(), 2);
        drop(lead);
        stop(&app).await;
    }

    #[tokio::test]
    async fn approval_update_and_trust_prompts_stay_with_the_user() {
        let (dir, app, _lead) = fixture(QUESTION).await;
        for prompt in [
            "Bash command: rm -rf build\nDo you want to proceed?\n❯ 1. Yes\n  2. No",
            "Update available\n› 1. Update now\n  2. Skip",
            "Do you trust the files in this folder?\n❯ 1. Yes, proceed\n  2. No, exit",
        ] {
            let old = app
                .terms
                .lock()
                .unwrap()
                .insert("t3".into(), screen(prompt).await);
            old.unwrap().kill_and_wait().await;
            let view = pass(&app).await;
            assert!(view.workspace_status.needs_you(), "{prompt}");
            assert!(view.need_id.is_some(), "{prompt}");
            settle().await;
            assert!(app.task("t3").unwrap().lead_need.is_none(), "{prompt}");
        }
        assert!(told(&dir).is_empty());
        stop(&app).await;
    }

    #[tokio::test]
    async fn no_tell_without_a_lead_or_to_a_lead_that_is_away() {
        let (dir, app, lead) = fixture(QUESTION).await;
        app.with_task("t3", |task| {
            task.lead = None;
            Ok(())
        })
        .unwrap();
        assert!(pass(&app).await.need_id.is_some());
        settle().await;
        assert!(app.task("t3").unwrap().lead_need.is_none());
        app.with_task("t3", |task| {
            task.lead = Some(ROOT.into());
            Ok(())
        })
        .unwrap();

        let reset = |app: &Shared| {
            app.with_task("t3", |task| {
                task.lead_need = None;
                Ok(())
            })
            .unwrap();
        };
        let skipped = |app: &Shared| {
            let routed = app.task("t3").unwrap().lead_need.unwrap();
            assert_eq!(routed.outcome, LeadOutcome::Skipped);
        };
        // The lead is itself waiting for the user.
        app.agent_states.lock().unwrap().insert(
            ROOT.into(),
            crate::monitor::HookState::from_hook(AgentState::Waiting, now_ms()),
        );
        pass(&app).await;
        skipped(&app);
        app.agent_states.lock().unwrap().remove(ROOT);
        // Skipped needs stay skipped once the lead is free again.
        let view = pass(&app).await;
        settle().await;
        skipped(&app);
        assert!(!view.workspace_status.detail.contains("asked"));

        reset(&app);
        {
            let mut root = app.root.lock().unwrap();
            root.run.hibernated = true;
            root.run.session = Some(Session {
                agent: Agent::Claude,
                id: "lead-session".into(),
            });
        }
        pass(&app).await;
        skipped(&app);
        app.root.lock().unwrap().run.hibernated = false;

        reset(&app);
        lead.kill_and_wait().await;
        pass(&app).await;
        skipped(&app);
        settle().await;
        assert!(told(&dir).is_empty());
        stop(&app).await;
    }

    #[tokio::test]
    async fn an_unverified_tell_is_not_repeated_or_shown_as_asked() {
        let (dir, app, _lead) = tell::message_fixture(Agent::Claude, "changed_quiet_retry").await;
        app.root.lock().unwrap().dispatched_at = Some(1);
        app.store.lock().unwrap().tasks.push(worker());
        let term = screen(QUESTION).await;
        app.terms.lock().unwrap().insert("t3".into(), term);
        let need = pass(&app).await.attention_id.unwrap();
        assert_eq!(
            until_routed(&app, &need).await.outcome,
            LeadOutcome::Unverified
        );
        for _ in 0..3 {
            let view = pass(&app).await;
            assert!(!view.workspace_status.detail.contains("asked"));
        }
        settle().await;
        assert_eq!(told(&dir).len(), 1);
        stop(&app).await;
    }

    #[tokio::test]
    async fn without_a_lead_a_closing_question_stays_on_the_humans_needs_you_list() {
        use crate::daemon::views::claude_question_tests::{ASKED, asking_worker};
        let app = test_support::app();
        let worker = TaskRecord {
            lead: None,
            ..worker()
        };
        asking_worker(&app, worker).await;
        let view = pass(&app).await;
        assert!(view.workspace_status.needs_you());
        assert_eq!(
            own_need(&view, "t3"),
            Some(&Need::Reply {
                prompt: ASKED.into()
            })
        );
        assert!(view.need_id.is_some());
        assert!(view.attention_id.as_ref().unwrap().starts_with("need:"));
        assert!(view.unseen, "the human has not seen it yet");
        settle().await;
        assert!(app.task("t3").unwrap().lead_need.is_none());
        stop(&app).await;
    }

    #[tokio::test]
    async fn with_a_lead_a_closing_question_is_told_to_it_and_the_human_still_sees_it() {
        use crate::daemon::views::claude_question_tests::{ASKED, asking_worker};
        let (dir, app, _lead) = tell::message_fixture(Agent::Claude, "idle").await;
        app.root.lock().unwrap().dispatched_at = Some(1);
        asking_worker(&app, worker()).await;
        let view = pass(&app).await;
        assert!(view.workspace_status.needs_you());
        let need = view.attention_id.clone().unwrap();
        assert_eq!(until_routed(&app, &need).await.outcome, LeadOutcome::Told);
        let messages = told(&dir);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(
            messages[0].starts_with(&format!("t3 (Voicebook API) needs an answer: \"{ASKED}\"")),
            "{}",
            messages[0]
        );
        stop(&app).await;
    }

    #[test]
    fn long_questions_are_flattened_and_clipped() {
        let text = clip(&format!("first\n\n  second {}", "x".repeat(400)));
        assert!(text.starts_with("first second x"));
        assert_eq!(text.chars().count(), PROMPT_CHARS);
        assert!(text.ends_with('…'));
    }
}
