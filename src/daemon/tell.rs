//! Verified, adapter-aware messages, shared by the CLI and future app composer.

use super::{App, Shared};
use crate::agent_message::{self, Composer, MessageAdapter};
use crate::client::Client;
use crate::model::{Agent, AgentState, now_ms};
use crate::pty::Terminal;
use crate::terminal_screen::Screen;
use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use clap::Args;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const MAX_MESSAGE_BYTES: usize = 64 * 1024;
fn default_timeout() -> u64 {
    15
}

#[derive(Args)]
pub struct TellArgs {
    /// Agent task id, including root.
    task: String,
    /// Message, or - to read UTF-8 text from stdin.
    #[arg(required_unless_present = "status", conflicts_with = "status")]
    text: Option<String>,
    /// Show messages still waiting in the agent's pending area.
    #[arg(long, conflicts_with = "now")]
    status: bool,
    /// Steer now, interrupting the current turn when needed.
    #[arg(long)]
    now: bool,
    /// Delivery deadline in seconds, plus up to two seconds to finish a paste.
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(1..=300))]
    timeout: u64,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Request {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    pub text: String,
    #[serde(default)]
    pub now: bool,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Delivered,
    Steered,
    Queued,
    Held,
    Unverified,
    Failed,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Report {
    pub state: DeliveryState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip)]
    reused: bool,
}

impl Report {
    pub(super) fn reused(&self) -> bool {
        self.reused
    }
    pub(super) fn failed(reason: impl Into<String>) -> Self {
        Self {
            state: DeliveryState::Failed,
            reason: Some(reason.into()),
            reused: false,
        }
    }

    fn unverified(reason: impl Into<String>) -> Self {
        Self {
            state: DeliveryState::Unverified,
            reason: Some(reason.into()),
            reused: false,
        }
    }

    fn held(adapter: &MessageAdapter, screen: &Screen) -> Self {
        Self {
            state: DeliveryState::Held,
            reason: Some(if adapter.startup_hold(screen) {
                "Codex is holding the message while startup finishes. It sends automatically when startup and the current turn finish. Esc cancels sending and keeps the draft."
            } else {
                "Codex still holds the submitted message in the composer. Delivery has not been confirmed; tell --status tracks the draft."
            }.into()),
            reused: false,
        }
    }

    fn for_existing(mut self, tell: &RecentTell, requested: &str) -> Self {
        let mut reason = format!("Earlier held message: {:?}.", tell.preview);
        if requested != tell.text {
            reason.push_str(" The new message was not typed.");
        }
        if let Some(detail) = self.reason {
            reason.push(' ');
            reason.push_str(&detail);
        }
        self.reason = Some(reason);
        self.reused = true;
        self
    }
}

#[derive(Debug)]
pub struct TellFailed;
impl std::fmt::Display for TellFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("message delivery failed")
    }
}
impl std::error::Error for TellFailed {}
pub fn failed(error: &anyhow::Error) -> bool {
    error.is::<TellFailed>()
}

#[derive(Debug)]
pub struct TellUnverified;
impl std::fmt::Display for TellUnverified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("message submission was not verified")
    }
}
impl std::error::Error for TellUnverified {}
pub fn unverified(error: &anyhow::Error) -> bool {
    error.is::<TellUnverified>()
}

pub async fn run(client: &Client, args: TellArgs) -> Result<()> {
    if args.status {
        let screen: crate::terminals::Screen = client
            .get(&format!("/api/terminals/{}/screen?lines=0", args.task))
            .await?;
        if screen.pending.is_empty() {
            println!("No messages waiting for {}.", args.task);
        } else {
            print_pending(&screen.pending);
        }
        return Ok(());
    }
    let sender = std::env::var("TREADLE_TASK").ok();
    check_sender(sender.as_deref(), &args.task)?;
    let result: Result<Report> = async {
        let text = args
            .text
            .context("a message is required unless --status is given")?;
        let text = if text == "-" {
            let mut text = String::new();
            std::io::stdin()
                .take(MAX_MESSAGE_BYTES as u64 + 1)
                .read_to_string(&mut text)
                .context("reading message from stdin")?;
            text
        } else {
            text
        };
        validate(&text, args.timeout)?;
        client
            .post(
                &format!("/api/tasks/{}/tell", args.task),
                serde_json::to_value(Request {
                    sender,
                    text,
                    now: args.now,
                    timeout: args.timeout,
                })?,
            )
            .await
    }
    .await;
    let report = result.unwrap_or_else(|error| Report::failed(error.to_string()));
    match report.state {
        DeliveryState::Delivered => println!("delivered"),
        DeliveryState::Steered => println!(
            "steered: {} reads it after its current tool call",
            args.task
        ),
        DeliveryState::Queued => println!("queued: waits until {}'s current turn ends", args.task),
        DeliveryState::Held => println!(
            "held: {}",
            report
                .reason
                .as_deref()
                .unwrap_or("the submitted message is still in the composer")
        ),
        DeliveryState::Unverified => {
            println!(
                "unverified: {}",
                report
                    .reason
                    .as_deref()
                    .unwrap_or("submitted, but no receipt appeared; peek before resending")
            );
            return Err(TellUnverified.into());
        }
        DeliveryState::Failed => {
            println!(
                "failed: {}",
                report
                    .reason
                    .as_deref()
                    .unwrap_or("delivery was not verified")
            );
            return Err(TellFailed.into());
        }
    }
    if matches!(
        report.state,
        DeliveryState::Delivered | DeliveryState::Steered | DeliveryState::Queued
    ) && let Some(reason) = report.reason
    {
        println!("{reason}");
    }
    Ok(())
}

fn validate(text: &str, timeout: u64) -> Result<()> {
    ensure!(
        (1..=300).contains(&timeout),
        "timeout must be 1–300 seconds"
    );
    ensure!(!text.trim().is_empty(), "message is empty");
    ensure!(text.len() <= MAX_MESSAGE_BYTES, "message exceeds 64 KiB");
    ensure!(
        !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t')),
        "message contains terminal control characters"
    );
    Ok(())
}

pub(super) async fn tell(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<Request>,
) -> Json<Report> {
    if let Err(error) = check_sender(request.sender.as_deref(), &id) {
        return Json(Report::failed(error.to_string()));
    }
    if let Err(error) = validate(&request.text, request.timeout) {
        return Json(Report::failed(error.to_string()));
    }
    super::agent_errors::cancel(&app, &id);
    let deadline = Instant::now() + Duration::from_secs(request.timeout);
    let mut report = deliver(&app, &id, &request, deadline)
        .await
        .unwrap_or_else(|error| Report::failed(error.to_string()));
    if matches!(
        report.state,
        DeliveryState::Delivered | DeliveryState::Steered | DeliveryState::Queued
    ) && id != super::ROOT
        && let Ok(task) = app.task(&id)
        && let Err(error) = crate::review::module_scope::record_allowance(
            &app.repo,
            &task,
            request.sender.as_deref().unwrap_or("root"),
            &request.text,
        )
    {
        report.reason = Some(format!(
            "Message sent, but the lead allowance could not be recorded: {error:#}"
        ));
    }
    Json(report)
}

pub(crate) fn check_sender(sender: Option<&str>, target: &str) -> Result<()> {
    ensure!(
        sender.is_none_or(|sender| sender == super::ROOT || sender == target),
        "Only the lead or the user can message other agents. Write your question in your own terminal."
    );
    Ok(())
}

#[test]
fn only_user_lead_or_self_can_send_messages() {
    for sender in [None, Some("root"), Some("t1")] {
        assert!(check_sender(sender, "t1").is_ok());
    }
    assert_eq!(
        check_sender(Some("t2"), "t1").unwrap_err().to_string(),
        "Only the lead or the user can message other agents. Write your question in your own terminal."
    );
}

#[tokio::test]
async fn worker_tell_is_refused_before_accessing_another_terminal() {
    let axum::Json(report) = tell(
        State(super::test_support::app()),
        UrlPath("t2".into()),
        Json(Request {
            sender: Some("t1".into()),
            text: "Hello".into(),
            now: false,
            timeout: 1,
        }),
    )
    .await;
    assert_eq!(report.state, DeliveryState::Failed);
    assert!(
        report
            .reason
            .unwrap()
            .starts_with("Only the lead or the user")
    );
}

pub(super) fn remember(app: &App, id: &str, request: &Request, report: &Report) {
    super::agent_errors::cancel(app, id);
    if report.reused {
        if matches!(
            report.state,
            DeliveryState::Delivered | DeliveryState::Steered | DeliveryState::Queued
        ) && let Some(tells) = app.recent_tells.lock().unwrap().get_mut(id)
        {
            for tell in tells {
                tell.draft = None;
            }
        }
        return;
    }
    let draft = if matches!(
        report.state,
        DeliveryState::Held | DeliveryState::Unverified
    ) {
        app.term(id).and_then(|term| {
            let adapter = MessageAdapter::new(app.run_agent(id)?)?;
            let composer = adapter.composer(&term.read_screen(usize::MAX, 0))?;
            adapter
                .holds_message(&composer, &request.text)
                .then(|| agent_message::canonical(&composer.text))
        })
    } else {
        None
    };
    let mut recent = app.recent_tells.lock().unwrap();
    let tells = recent.entry(id.into()).or_default();
    tells.push(RecentTell {
        preview: request.text.chars().take(240).collect(),
        probes: agent_message::probes(&request.text),
        state: report.state,
        at: now_ms(),
        text: request.text.clone(),
        sender: request.sender.clone(),
        draft,
        resume_failure: None,
    });
    if tells.len() > 32 {
        tells.remove(0);
    }
}

#[derive(Clone)]
pub(super) struct RecentTell {
    preview: String,
    probes: Vec<String>,
    state: DeliveryState,
    at: u64,
    text: String,
    sender: Option<String>,
    draft: Option<String>,
    pub(super) resume_failure: Option<super::restore::ResumeFailure>,
}

pub(super) fn last_human_instruction(app: &App, id: &str) -> Option<serde_json::Value> {
    let recent = app.recent_tells.lock().unwrap();
    let tell = recent.get(id)?.iter().rev().find(|tell| {
        tell.sender
            .as_deref()
            .is_none_or(|sender| sender == super::ROOT)
            && matches!(
                tell.state,
                DeliveryState::Delivered | DeliveryState::Steered | DeliveryState::Queued
            )
    })?;
    Some(serde_json::json!({"task":id,"at":tell.at,"text":tell.text}))
}

fn owned_draft(app: &App, id: &str, composer: &Composer) -> Option<RecentTell> {
    if composer.empty || app.run_agent(id) != Some(Agent::Codex) {
        return None;
    }
    let draft = agent_message::canonical(&composer.text);
    app.recent_tells
        .lock()
        .unwrap()
        .get(id)?
        .iter()
        .rev()
        .find(|tell| tell.draft.as_deref() == Some(draft.as_str()))
        .cloned()
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PendingMessage {
    pub kind: agent_message::PendingKind,
    pub text: String,
    pub since: Option<u64>,
}

pub(crate) fn pending(app: &App, id: &str, screen: &Screen) -> Vec<PendingMessage> {
    if app.term(id).is_some_and(|term| term.exit_code().is_some()) {
        return Vec::new();
    }
    let agent = app.run_agent(id);
    let Some(adapter) = agent.and_then(MessageAdapter::new) else {
        return Vec::new();
    };
    let mut recent = app.recent_tells.lock().unwrap();
    if adapter
        .composer(screen)
        .is_some_and(|composer| composer.empty)
        && let Some(tells) = recent.get_mut(id)
    {
        for tell in tells {
            tell.draft = None;
        }
    }
    let tells = recent.get(id).map(Vec::as_slice).unwrap_or_default();
    let mut used = vec![false; tells.len()];
    let held = if agent == Some(Agent::Codex) {
        adapter
            .composer(screen)
            .filter(|composer| !composer.empty)
            .and_then(|composer| {
                let draft = agent_message::canonical(&composer.text);
                tells
                    .iter()
                    .rposition(|tell| tell.draft.as_deref() == Some(draft.as_str()))
            })
    } else {
        None
    };
    if let Some(index) = held {
        used[index] = true;
    }
    let mut messages: Vec<_> = adapter
        .pending(screen)
        .into_iter()
        .rev()
        .map(|preview| {
            let matching = tells.iter().enumerate().rev().find(|(index, tell)| {
                !used[*index]
                    && tell.state != DeliveryState::Failed
                    && tell.probes.iter().any(|probe| {
                        !probe.is_empty() && agent_message::occurrences(&preview.text, probe) > 0
                    })
            });
            let (text, since) = if let Some((index, tell)) = matching {
                used[index] = true;
                (tell.preview.clone(), Some(tell.at))
            } else {
                (preview.text, None)
            };
            PendingMessage {
                kind: preview.kind,
                text,
                since,
            }
        })
        .collect();
    messages.reverse();
    if let Some(index) = held {
        let tell = &tells[index];
        messages.push(PendingMessage {
            kind: agent_message::PendingKind::Held,
            text: tell.preview.clone(),
            since: Some(tell.at),
        });
    }
    messages
}

pub(crate) fn print_pending(pending: &[PendingMessage]) {
    if pending.len() > 1 {
        println!("{} messages waiting", pending.len());
    }
    for message in pending {
        let age = message
            .since
            .map(|since| {
                let seconds = now_ms().saturating_sub(since) / 1000;
                if seconds >= 3600 {
                    format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60)
                } else if seconds >= 60 {
                    format!("{}m {}s", seconds / 60, seconds % 60)
                } else {
                    format!("{seconds}s")
                }
            })
            .unwrap_or_else(|| "age unknown".into());
        let kind = match message.kind {
            agent_message::PendingKind::Steer => "steer",
            agent_message::PendingKind::Queued => "queued",
            agent_message::PendingKind::Held => "held",
        };
        let text: String = message
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(160)
            .collect();
        let prefix = if pending.len() == 1 {
            "1 message waiting "
        } else {
            "  "
        };
        println!("{prefix}{age} ({kind}): {text:?}");
    }
}

fn read(app: &App, id: &str, term: &Arc<Terminal>) -> Result<Screen> {
    ensure!(
        term.transport_error().is_none(),
        "host attachment is uncertain; message was not sent"
    );
    ensure!(
        app.term(id)
            .is_some_and(|current| Arc::ptr_eq(&current, term)),
        "agent terminal was replaced"
    );
    Ok(term.read_screen(usize::MAX, 0))
}

fn guard(app: &App, id: &str, agent: Agent, screen: &Screen, owned: Option<&str>) -> Result<()> {
    let mut lines = screen.lines.clone();
    if let Some(text) = owned
        && let Some(adapter) = MessageAdapter::new(agent)
        && let Some(composer) = adapter.composer(screen)
        && adapter.holds_message(&composer, text)
    {
        // The message we just pasted is data, even when it quotes dialog labels.
        for line in lines
            .iter_mut()
            .take(usize::from(screen.cursor.row) + 1)
            .skip(composer.start)
        {
            line.clear();
        }
    }
    if let Some(kind) = app.blocking_lines(Some(agent), &lines) {
        bail!(
            "{id} is showing {}'s {kind} prompt; read it with peek and answer with send --key",
            crate::agents::agent_name(agent)
        );
    }
    Ok(())
}

fn check(
    app: &App,
    id: &str,
    term: &Arc<Terminal>,
    agent: Agent,
    owned: Option<&str>,
) -> Result<Screen> {
    let screen = read(app, id, term)?;
    guard(app, id, agent, &screen, owned)?;
    Ok(screen)
}

fn write(
    app: &App,
    id: &str,
    term: &Arc<Terminal>,
    agent: Agent,
    bytes: &[u8],
    owned: Option<&str>,
) -> Result<()> {
    super::machine::remote::actions::ongoing(app, id)?;
    let generation = term.input_generation();
    check(app, id, term, agent, owned)?;
    ensure!(term.exit_code().is_none(), "agent exited");
    term.typed_input_at(bytes, generation)
}

fn busy(app: &App, agent: Agent, screen: &Screen) -> bool {
    let mut lines = screen.lines.clone();
    if let Some(adapter) = MessageAdapter::new(agent)
        && let Some(composer) = adapter.composer(screen)
    {
        for line in lines
            .iter_mut()
            .take(usize::from(screen.cursor.row) + 1)
            .skip(composer.start)
        {
            line.clear();
        }
    }
    app.busy_indicator(Some(agent), &lines)
}

async fn ready(
    app: &App,
    id: &str,
    term: &Arc<Terminal>,
    agent: Agent,
    adapter: &MessageAdapter,
    require_idle: bool,
) -> Result<Screen> {
    let mut empty_since = None;
    let mut escapes = 0;
    loop {
        let Some(screen) = stable_screen(app, id, term, adapter).await? else {
            continue;
        };
        let owned = adapter
            .composer(&screen)
            .and_then(|composer| owned_draft(app, id, &composer));
        guard(
            app,
            id,
            agent,
            &screen,
            owned.as_ref().map(|tell| tell.text.as_str()),
        )?;
        ensure!(term.exit_code().is_none(), "agent exited");
        if adapter.transcript_navigation(&screen) {
            ensure!(
                escapes < 2,
                "transcript navigation did not close after two escapes; nothing was typed"
            );
            write(app, id, term, agent, b"\x1b", None)?;
            escapes += 1;
            empty_since = None;
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        if term.has_live_screen()
            && let Some(composer) = adapter.composer(&screen)
        {
            if owned.is_some() {
                return Ok(screen);
            }
            ensure!(
                composer.empty,
                "composer already contains a draft; it was left untouched"
            );
            if !require_idle || !busy(app, agent, &screen) {
                let since = empty_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= Duration::from_millis(200) {
                    return Ok(screen);
                }
            } else {
                empty_since = None;
            }
        } else {
            empty_since = None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn stable_screen(
    app: &App,
    id: &str,
    term: &Arc<Terminal>,
    adapter: &MessageAdapter,
) -> Result<Option<Screen>> {
    let first = read(app, id, term)?;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let second = read(app, id, term)?;
    let composer = |screen: &Screen| {
        adapter
            .composer(screen)
            .map(|composer| (composer.start, composer.text, composer.empty))
    };
    Ok(
        (first.cursor.row == second.cursor.row && composer(&first) == composer(&second))
            .then_some(second),
    )
}

async fn before_paste<T>(
    deadline: Instant,
    phase: &str,
    future: impl std::future::Future<Output = T>,
) -> Result<T> {
    tokio::time::timeout_at(deadline, future)
        .await
        .map_err(|_| anyhow!("timed out waiting for {phase}; nothing was typed"))
}

fn evidence(screen: &Screen, composer: &Composer) -> String {
    // Alternate-screen history can contain earlier composer paints, not receipts.
    screen.lines[..composer.start].join("\n")
}

async fn deliver(app: &Shared, id: &str, request: &Request, deadline: Instant) -> Result<Report> {
    if crate::pty::Host::in_blocking_pool() {
        return deliver_blocking(&app, &id, &request, deadline).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let request = request.clone();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(deliver_blocking(&app, &id, &request, deadline))
    })
    .await
}

async fn deliver_blocking(
    app: &Shared,
    id: &str,
    request: &Request,
    deadline: Instant,
) -> Result<Report> {
    let agent = app.run_agent(id).context("task has no agent")?;
    let _maintenance =
        super::agent_updates::launch_guard(app, Some(agent)).map_err(|error| anyhow!(error.1))?;
    let owner = super::lifecycle::owner_lifecycle(app, id).map_err(|error| anyhow!(error.1))?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(before_paste(deadline, "the workspace lock", owner.lock()).await?)
    } else {
        None
    };
    let _guard = before_paste(deadline, "the task lock", app.lifecycle(id).lock_owned()).await?;
    let report = deliver_locked(app, id, request, deadline, false).await?;
    remember(app, id, request, &report);
    Ok(report)
}

/// Caller holds the workspace and task lifecycle locks.
/// Errors precede a new paste; uncertainty after pasting is returned in the report.
pub(super) async fn deliver_locked(
    app: &Shared,
    id: &str,
    request: &Request,
    deadline: Instant,
    require_idle: bool,
) -> Result<Report> {
    if crate::pty::Host::in_blocking_pool() {
        return deliver_locked_blocking(&app, &id, &request, deadline, require_idle).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let request = request.clone();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(deliver_locked_blocking(
            &app,
            &id,
            &request,
            deadline,
            require_idle,
        ))
    })
    .await
}

async fn deliver_locked_blocking(
    app: &Shared,
    id: &str,
    request: &Request,
    deadline: Instant,
    require_idle: bool,
) -> Result<Report> {
    super::machine::remote::actions::ongoing(app, id)?;
    validate(&request.text, request.timeout)?;
    let agent = app.run_agent(id).context("task has no agent")?;
    let _maintenance =
        super::agent_updates::launch_guard(app, Some(agent)).map_err(|error| anyhow!(error.1))?;
    let adapter = MessageAdapter::new(agent)
        .context("tell requires a coding agent; use send for shell terminals")?;
    ensure!(
        !super::input::input_blocked(app, id).map_err(|error| anyhow!(error.1))?,
        "task is settled; unsettle it before messaging"
    );
    ensure!(
        !app.wake_inputs
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|queue| queue.active()),
        "raw wake input is still pending; wait before messaging"
    );
    if app.run(id).map_err(|error| anyhow!(error.1))?.hibernated {
        before_paste(
            deadline,
            "the agent to wake",
            super::lifecycle::wake_locked(app, id),
        )
        .await?
        .map_err(|error| anyhow!(error.1))?;
    }
    let term = app.term(id).context("agent terminal is unavailable")?;
    if app.queued_codex_count(id).is_some() {
        ensure!(
            !require_idle,
            "agent has a queued question; automatic messages must wait"
        );
        let composer = adapter
            .composer(&term.read_screen(usize::MAX, 0))
            .context("agent composer is not recognized")?;
        ensure!(
            composer.empty,
            "composer already contains a draft; it was left untouched"
        );
        let (question, identity) = app
            .queued_codex_question(id)
            .context("The question changed; refresh before answering")?;
        let confirmed =
            match super::away::submit_queued_question(app, id, &question, &identity, &request.text)
                .await
            {
                Ok(confirmed) => confirmed,
                Err(error) if error.is::<super::away::QuestionAnswerUnverified>() => {
                    return Ok(Report::unverified(format!("{error:#}")));
                }
                Err(error) => return Err(error),
            };
        return Ok(if confirmed {
            Report {
                state: DeliveryState::Delivered,
                reason: None,
                reused: false,
            }
        } else {
            Report::unverified(
                "question answer was submitted, but no receipt appeared; peek before resending",
            )
        });
    }
    let mut initial = before_paste(
        deadline,
        "a ready composer",
        ready(app, id, &term, agent, &adapter, require_idle),
    )
    .await??;
    let existing = adapter
        .composer(&initial)
        .and_then(|composer| owned_draft(app, id, &composer));
    if let Some(tell) = &existing
        && adapter.startup_hold(&initial)
    {
        return Ok(Report::held(&adapter, &initial).for_existing(tell, &request.text));
    }
    let requested = request;
    let retry = existing.as_ref().map(|tell| Request {
        sender: request.sender.clone(),
        text: tell.text.clone(),
        now: request.now,
        timeout: request.timeout,
    });
    let request = retry.as_ref().unwrap_or(request);
    if existing.is_none()
        && request.now
        && busy(app, agent, &initial)
        && adapter.interrupt_before_now()
    {
        write(app, id, &term, agent, b"\x1b", None)?;
        initial = before_paste(
            deadline,
            "an idle composer",
            ready(app, id, &term, agent, &adapter, true),
        )
        .await??;
    }
    let composer = adapter
        .composer(&initial)
        .context("agent composer is not recognized")?;
    let baseline: Vec<_> = agent_message::probes(&request.text)
        .into_iter()
        .map(|probe| {
            let count = agent_message::occurrences(&evidence(&initial, &composer), &probe);
            (probe, count)
        })
        .collect();
    ensure!(
        initial.bracketed_paste || !request.text.contains(['\n', '\t']),
        "agent has not enabled bracketed paste; multi-line messages cannot be delivered safely"
    );
    let bytes = if initial.bracketed_paste {
        format!("\x1b[200~{}\x1b[201~", request.text).into_bytes()
    } else {
        request.text.as_bytes().to_vec()
    };
    let was_busy = busy(app, agent, &initial);
    if existing.is_none()
        && let Err(error) = write(app, id, &term, agent, &bytes, None)
    {
        return Ok(Report::unverified(format!(
            "paste could not be confirmed: {error}; peek before resending"
        )));
    }

    // Once text has been pasted, cancellation must not strand the draft.
    let pasted_at = Instant::now();
    let finish_by = deadline + Duration::from_secs(2);
    let mut attempts = 0;
    let mut submitted_at = Instant::now();
    let mut submitted_output = 0;
    let result: Result<Report> = async {
        loop {
            let screen = stable_screen(app, id, &term, &adapter).await?;
            if let Some(screen) = screen {
                if let Some(composer) = adapter.composer(&screen) {
                    let text = evidence(&screen, &composer);
                    let observed = baseline.iter().any(|(probe, count)| agent_message::occurrences(&text, probe) > *count);
                    if composer.empty && observed {
                        let kind = adapter.pending(&screen).into_iter().find(|preview| {
                            baseline.iter().any(|(probe, _)| !probe.is_empty() && agent_message::occurrences(&preview.text, probe) > 0)
                        }).map(|preview| preview.kind);
                        let state = match kind {
                            Some(agent_message::PendingKind::Steer) => DeliveryState::Steered,
                            Some(agent_message::PendingKind::Queued) => DeliveryState::Queued,
                            Some(agent_message::PendingKind::Held) => DeliveryState::Held,
                            None if was_busy && busy(app, agent, &screen) && adapter.transcript_steers() => DeliveryState::Steered,
                            None => DeliveryState::Delivered,
                        };
                        return Ok(Report { state, reason: None, reused: false });
                    }
                    guard(app, id, agent, &screen, Some(&request.text))?;
                    ensure!(term.exit_code().is_none(), "agent exited before delivery was verified");
                    let held = adapter.holds_message(&composer, &request.text);
                    let exact = agent_message::canonical(&composer.text) == agent_message::canonical(&request.text);
                    ensure!(composer.empty || held, "composer changed before delivery; peek before resending");
                    if attempts > 0 && held && adapter.startup_hold(&screen) {
                        return Ok(Report::held(&adapter, &screen));
                    }
                    // An ignored Enter may produce no output. Re-read the draft before retrying.
                    if held && !observed
                        && ((attempts == 0 && (pasted_at.elapsed() >= Duration::from_millis(450) || Instant::now() >= deadline))
                            || (attempts == 1 && (term.output_at() != submitted_output || exact && submitted_at.elapsed() >= Duration::from_millis(1500)) && Instant::now() < deadline && submitted_at.elapsed() >= Duration::from_millis(750)))
                    {
                        let current = check(app, id, &term, agent, Some(&request.text))?;
                        let Some(current_composer) = adapter.composer(&current) else { continue; };
                        let current_text = evidence(&current, &current_composer);
                        if !adapter.holds_message(&current_composer, &request.text)
                            || baseline.iter().any(|(probe, count)| agent_message::occurrences(&current_text, probe) > *count) {
                            continue;
                        }
                        submitted_output = term.output_at();
                        ensure!(term.exit_code().is_none(), "agent exited");
                        super::machine::remote::actions::ongoing(app,id)?;
                        term.typed_input(adapter.submit_key())?;
                        app.agent_states.lock().unwrap().insert(id.into(), crate::monitor::HookState::new(AgentState::Working, now_ms()));
                        attempts += 1;
                        submitted_at = Instant::now();
                    }
                    if attempts > 0 && Instant::now() >= deadline && submitted_at.elapsed() >= Duration::from_millis(250) {
                        if held && agent == Agent::Codex {
                            return Ok(Report::held(&adapter, &screen));
                        }
                        return Ok(Report::unverified(if held {
                            "submitted, but the draft is still in the composer; peek before resending"
                        } else {
                            "submitted, but no receipt appeared; peek before resending"
                        }));
                    }
                } else {
                    guard(app, id, agent, &screen, None)?;
                }
            }
            if Instant::now() >= finish_by {
                return Ok(Report::unverified("paste or submission has no receipt; the draft may still be in the composer; peek before resending"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }.await;
    let report = result.unwrap_or_else(|error| {
        Report::unverified(format!(
            "{}: {error}; peek before resending",
            if attempts > 0 {
                "submitted, but delivery could not be confirmed"
            } else {
                "pasted, but submission could not be confirmed"
            }
        ))
    });
    Ok(if let Some(tell) = existing {
        report.for_existing(&tell, &requested.text)
    } else {
        report
    })
}

#[cfg(all(test, unix))]
pub(super) async fn message_fixture(
    agent: Agent,
    mode: &str,
) -> (super::test_support::TestDir, Shared, Arc<Terminal>) {
    tests::fixture(agent, mode).await
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::test_support::{TestDir, app};
    use super::*;
    use crate::pty::Spawn;
    use serde_json::Value;
    use std::path::Path;

    pub(super) async fn fixture(agent: Agent, mode: &str) -> (TestDir, Shared, Arc<Terminal>) {
        let cols = if mode.starts_with("claude_capture_") {
            120
        } else {
            160
        };
        fixture_with_columns(agent, mode, cols).await
    }

    async fn fixture_with_columns(
        agent: Agent,
        mode: &str,
        cols: u16,
    ) -> (TestDir, Shared, Arc<Terminal>) {
        let dir = TestDir::new();
        let mut app = app();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.repo = dir.0.clone();
        inner.dot = dir.0.join(".treadle");
        inner.global_config_file = dir.0.join("global/config.json");
        {
            let mut root = app.root.lock().unwrap();
            root.agent = Some(agent);
            root.run.running = true;
        }
        let term = Terminal::spawn_hosted(
            Spawn {
                program: "/usr/bin/python3",
                args: &[
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join(if mode.starts_with("held") {
                            "src/daemon/tell/held.py"
                        } else if mode.contains("quiet_retry") {
                            "src/daemon/tell/quiet_retry.py"
                        } else if mode.starts_with("claude_capture_") {
                            "tests/data/claude_21317_suggestion/agent.py"
                        } else {
                            "tests/data/message_agent.py"
                        })
                        .to_string_lossy()
                        .into_owned(),
                    crate::agents::agent_name(agent).into(),
                    mode.into(),
                    dir.0.join("events").to_string_lossy().into_owned(),
                ],
                cwd: &dir.0,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols,
                rows: if mode.starts_with("claude_capture_") {
                    48
                } else {
                    40
                },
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
        (dir, app, term)
    }

    fn events(dir: &TestDir, kind: &str) -> Vec<Value> {
        std::fs::read_to_string(dir.0.join("events"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|event| event["event"] == kind)
            .map(|event| event["value"].clone())
            .collect()
    }

    #[tokio::test]
    async fn claude_retries_one_ignored_enter_without_output_and_preserves_changed_drafts() {
        for mode in ["quiet_retry", "busy_quiet_retry", "changed_quiet_retry"] {
            let (dir, app, term) = fixture(Agent::Claude, mode).await;
            let report = message(&app, "Submit this exact draft", false, 5).await;
            assert_eq!(events(&dir, "text"), ["Submit this exact draft"]);
            let changed = mode == "changed_quiet_retry";
            assert_eq!(events(&dir, "key").len(), if changed { 1 } else { 2 });
            assert_eq!(
                report.state,
                if changed {
                    DeliveryState::Unverified
                } else if mode == "busy_quiet_retry" {
                    DeliveryState::Steered
                } else {
                    DeliveryState::Delivered
                },
                "{mode}: {report:?}"
            );
            term.kill_and_wait().await;
        }
    }

    async fn message(app: &Shared, text: &str, now: bool, timeout: u64) -> Report {
        tell(
            State(app.clone()),
            UrlPath(super::super::ROOT.into()),
            Json(Request {
                sender: None,
                text: text.into(),
                now,
                timeout,
            }),
        )
        .await
        .0
    }

    #[tokio::test]
    async fn codex_and_claude_deliver_idle_and_busy_messages_with_their_own_keys() {
        for agent in [Agent::Codex, Agent::Claude] {
            for mode in ["idle", "busy"] {
                let (dir, app, term) = fixture(agent, mode).await;
                let report = message(
                    &app,
                    "verify this exact message",
                    false,
                    crate::test_wait::LIMIT.as_secs(),
                )
                .await;
                assert_eq!(
                    report.state,
                    if mode == "busy" && agent == Agent::Codex {
                        DeliveryState::Steered
                    } else if mode == "busy" {
                        DeliveryState::Queued
                    } else {
                        DeliveryState::Delivered
                    },
                    "{report:?}"
                );
                assert_eq!(events(&dir, "text"), ["verify this exact message"]);
                assert_eq!(events(&dir, "key"), ["\r"]);
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn captured_claude_suggestion_allows_tells_and_automatic_delivery() {
        for require_idle in [false, true] {
            for text in [
                "review findings: fix the failing check",
                "go ahead and implement it",
            ] {
                let (dir, app, term) = fixture(Agent::Claude, "claude_capture_suggestion").await;
                let request = Request {
                    sender: None,
                    text: text.into(),
                    now: false,
                    timeout: crate::test_wait::LIMIT.as_secs(),
                };
                let report = deliver_locked(
                    &app,
                    super::super::ROOT,
                    &request,
                    Instant::now() + crate::test_wait::LIMIT,
                    require_idle,
                )
                .await
                .unwrap();
                assert_eq!(report.state, DeliveryState::Delivered, "{report:?}");
                assert_eq!(events(&dir, "text"), [text]);
                assert_eq!(events(&dir, "key"), ["\r"]);
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn captured_claude_real_drafts_block_delivery_even_with_the_cursor_at_start() {
        for mode in ["claude_capture_draft", "claude_capture_draft_at_start"] {
            for require_idle in [false, true] {
                let (dir, app, term) = fixture(Agent::Claude, mode).await;
                let before = term.read_screen(usize::MAX, 0);
                let request = Request {
                    sender: None,
                    text: "resume: continue resolving the merge".into(),
                    now: false,
                    timeout: crate::test_wait::LIMIT.as_secs(),
                };
                let error = deliver_locked(
                    &app,
                    super::super::ROOT,
                    &request,
                    Instant::now() + crate::test_wait::LIMIT,
                    require_idle,
                )
                .await
                .unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "composer already contains a draft; it was left untouched"
                );
                assert!(events(&dir, "text").is_empty());
                assert!(events(&dir, "key").is_empty());
                let after = term.read_screen(usize::MAX, 0);
                assert_eq!(after.lines, before.lines);
                assert_eq!(after.cursor.row, before.cursor.row);
                assert_eq!(after.cursor.col, before.cursor.col);
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn module_scope_records_allowances_only_after_verified_tell_delivery() {
        for mode in ["idle", "dialog"] {
            let (dir, app, term) = fixture(Agent::Claude, mode).await;
            let task = crate::model::TaskRecord {
                id: "t1".into(),
                module: "review".into(),
                agent: Some(Agent::Claude),
                worktree: Some(dir.0.clone()),
                run: crate::model::RunRecord {
                    running: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            app.store.lock().unwrap().tasks.push(task.clone());
            app.terms.lock().unwrap().insert("t1".into(), term.clone());
            let report = tell(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Request {
                    sender: Some("root".into()),
                    text: "Allow src/board/b.rs: required plumbing".into(),
                    now: false,
                    timeout: crate::test_wait::LIMIT.as_secs(),
                }),
            )
            .await
            .0;
            let notes = crate::review::module_scope::allowances(&app.repo, &task).unwrap();
            if mode == "idle" {
                assert_eq!(report.state, DeliveryState::Delivered, "{report:?}");
                assert_eq!(notes.len(), 1);
                assert_eq!(notes[0].from, "root");
            } else {
                assert_eq!(report.state, DeliveryState::Failed, "{report:?}");
                assert!(notes.is_empty());
            }
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn a_delayed_receipt_does_not_trigger_an_extra_submit_key() {
        let (dir, app, term) = fixture(Agent::Claude, "slow_submit").await;
        let report = message(&app, "review this evidence", false, 5).await;
        assert_eq!(report.state, DeliveryState::Delivered, "{report:?}");
        assert_eq!(events(&dir, "text"), ["review this evidence"]);
        assert_eq!(events(&dir, "key"), ["\r"]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn paste_bursts_retry_only_the_submit_key_and_verify_truncated_long_previews() {
        let text = format!(
            "distinct payload {} end",
            "long pasted message ".repeat(100)
        );
        for agent in [Agent::Codex, Agent::Claude] {
            for mode in ["paste", "busy_paste"] {
                let (dir, app, term) = fixture(agent, mode).await;
                let report = message(&app, &text, false, crate::test_wait::LIMIT.as_secs()).await;
                assert_eq!(
                    report.state,
                    if mode == "busy_paste" && agent == Agent::Codex {
                        DeliveryState::Steered
                    } else if mode == "busy_paste" {
                        DeliveryState::Queued
                    } else {
                        DeliveryState::Delivered
                    },
                    "{report:?}"
                );
                assert_eq!(events(&dir, "text"), [text.clone()]);
                assert_eq!(events(&dir, "key").len(), 2);
                term.kill_and_wait().await;
            }
        }
    }

    #[tokio::test]
    async fn wrapped_queue_previews_keep_the_cursor_on_the_empty_composer() {
        let text = format!(
            "a distinct stdin message\n{}",
            "large payload from stdin ".repeat(100)
        );
        for cols in [40, 80, 120] {
            let (dir, app, term) = fixture_with_columns(Agent::Codex, "busy", cols).await;
            assert_eq!(
                message(
                    &app,
                    "first instruction",
                    false,
                    crate::test_wait::LIMIT.as_secs()
                )
                .await
                .state,
                DeliveryState::Steered
            );
            let report = message(&app, &text, false, crate::test_wait::LIMIT.as_secs()).await;
            assert_eq!(
                report.state,
                DeliveryState::Steered,
                "{cols} columns: {report:?}"
            );
            let screen = term.read_screen(usize::MAX, 0);
            let composer = MessageAdapter::new(Agent::Codex)
                .unwrap()
                .composer(&screen)
                .unwrap();
            assert!(composer.empty, "{screen:?}");
            assert_eq!(usize::from(screen.cursor.row), composer.start, "{screen:?}");
            assert!(
                screen.lines[..composer.start].len() > 4,
                "queue preview should wrap: {screen:?}"
            );
            assert_eq!(events(&dir, "text"), ["first instruction", text.as_str()]);
            let keys = events(&dir, "key");
            assert!((2..=4).contains(&keys.len()), "{keys:?}");
            assert!(keys.iter().all(|key| key == "\r"), "{keys:?}");
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn now_interrupts_codex_and_claude_but_uses_smith_steering() {
        for agent in [Agent::Codex, Agent::Claude, Agent::Smith] {
            let (dir, app, term) = fixture(agent, "busy_now").await;
            let report = message(
                &app,
                "handle this now",
                true,
                crate::test_wait::LIMIT.as_secs(),
            )
            .await;
            assert_eq!(
                report.state,
                if agent == Agent::Smith {
                    DeliveryState::Steered
                } else {
                    DeliveryState::Delivered
                },
                "{report:?}"
            );
            let expected = if agent == Agent::Smith {
                vec!["\r"]
            } else {
                vec!["\u{1b}", "\r"]
            };
            assert_eq!(events(&dir, "key"), expected);
            term.kill_and_wait().await;
        }
        let (dir, app, term) = fixture(Agent::Smith, "busy").await;
        assert_eq!(
            message(
                &app,
                "next Smith turn",
                false,
                crate::test_wait::LIMIT.as_secs()
            )
            .await
            .state,
            DeliveryState::Steered
        );
        assert_eq!(events(&dir, "key"), ["\r"]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn dialogs_drafts_stale_transcripts_and_unsubmitted_composers_never_count_as_delivery() {
        let mut cases = tokio::task::JoinSet::new();
        for agent in [Agent::Codex, Agent::Claude] {
            for (mode, texts, keys) in [
                ("dialog", 0, 0),
                ("draft", 0, 0),
                ("dialog_after_paste", 1, 0),
                ("stale", 1, 1),
                ("stale_alt", 1, 1),
                ("never", 1, 2),
            ] {
                cases.spawn(async move {
                    let (dir, app, term) = fixture(agent, mode).await;
                    let report = message(
                        &app,
                        "repeat this message",
                        false,
                        crate::test_wait::LIMIT.as_secs().min(3),
                    )
                    .await;
                    assert_eq!(
                        report.state,
                        if texts == 0 {
                            DeliveryState::Failed
                        } else if agent == Agent::Codex && mode == "never" {
                            DeliveryState::Held
                        } else {
                            DeliveryState::Unverified
                        },
                        "{agent:?} {mode}: {report:?}"
                    );
                    assert_eq!(events(&dir, "text").len(), texts, "{mode}: {report:?}");
                    let observed = events(&dir, "key");
                    let maximum = if keys == 1 { 2 } else { keys };
                    assert!(
                        (keys..=maximum).contains(&observed.len()),
                        "{mode}: {report:?}: {observed:?}"
                    );
                    assert!(
                        observed.iter().all(|key| key == "\r"),
                        "{mode}: {observed:?}"
                    );
                    term.kill_and_wait().await;
                });
            }
        }
        while let Some(result) = cases.join_next().await {
            result.unwrap();
        }
    }

    #[tokio::test]
    async fn concurrent_messages_are_serial_and_multiline_text_is_one_paste() {
        let (dir, app, term) = fixture(Agent::Codex, "idle").await;
        let (first, second) = tokio::join!(
            message(
                &app,
                "first line\nsecond line",
                false,
                crate::test_wait::LIMIT.as_secs()
            ),
            message(
                &app,
                "another message",
                false,
                crate::test_wait::LIMIT.as_secs()
            )
        );
        assert_eq!(first.state, DeliveryState::Delivered, "{first:?}");
        assert_eq!(second.state, DeliveryState::Delivered, "{second:?}");
        assert_eq!(events(&dir, "text").len(), 2);
        assert!(events(&dir, "text").contains(&Value::String("first line\nsecond line".into())));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_message_may_quote_dialog_labels_without_answering_a_dialog() {
        let (dir, app, term) = fixture(Agent::Claude, "idle").await;
        let text = "Explain 'Do you trust' and 'esc to interrupt' labels";
        let report = message(&app, text, false, crate::test_wait::LIMIT.as_secs()).await;
        assert_eq!(report.state, DeliveryState::Delivered, "{report:?}");
        assert_eq!(events(&dir, "text"), [text]);
        assert_eq!(events(&dir, "key"), ["\r"]);
        term.kill_and_wait().await;
    }

    // Claude Code 2.1.314 paints a queued message above the spinner and shows
    // "Press up to edit queued messages" in the empty composer.
    #[tokio::test]
    async fn busy_claude_queue_hint_is_an_empty_composer_for_this_and_the_next_message() {
        let (dir, app, term) = fixture(Agent::Claude, "busy_hint").await;
        for text in [
            "first note for the busy agent",
            "second note for the busy agent",
        ] {
            let report = message(&app, text, false, crate::test_wait::LIMIT.as_secs()).await;
            assert_ne!(report.state, DeliveryState::Failed, "{text}: {report:?}");
        }
        assert_eq!(events(&dir, "text").len(), 2);
        assert_eq!(events(&dir, "key"), ["\r", "\r"]);
        term.kill_and_wait().await;
    }

    // A long draft scrolls inside Claude Code's box, so only its tail is visible.
    #[tokio::test]
    async fn busy_claude_long_draft_in_a_scrolled_box_is_submitted_not_left_behind() {
        let (dir, app, term) = fixture(Agent::Claude, "busy_scroll").await;
        let text = format!(
            "freeze evidence {} end of note",
            "the daemon waited on disk ".repeat(20)
        );
        let report = message(&app, &text, false, crate::test_wait::LIMIT.as_secs()).await;
        assert_ne!(report.state, DeliveryState::Failed, "{report:?}");
        assert_eq!(events(&dir, "text"), [text.clone()]);
        assert_eq!(events(&dir, "key"), ["\r"]);
        let screen = term.read_screen(usize::MAX, 0);
        let composer = MessageAdapter::new(Agent::Claude)
            .unwrap()
            .composer(&screen)
            .unwrap();
        assert!(!composer.text.contains("end of note"), "{}", composer.text);
        term.kill_and_wait().await;
    }

    // Codex 0.166: Enter steers into the running turn; Tab queues a follow-up
    // that waits for the turn to end.
    #[tokio::test]
    async fn busy_codex_message_steers_into_the_running_turn() {
        let (dir, app, term) = fixture(Agent::Codex, "busy_steer").await;
        let report = message(
            &app,
            "manager note for the running turn",
            false,
            crate::test_wait::LIMIT.as_secs(),
        )
        .await;
        assert_eq!(events(&dir, "key"), ["\r"], "{report:?}");
        assert_eq!(serde_json::to_value(&report).unwrap()["state"], "steered");
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn codex_startup_holds_are_visible_and_retries_keep_the_original_message_and_age() {
        let (dir, app, term) = fixture(Agent::Codex, "held").await;
        let text = "Startup delivery probe: reply RECEIVED. Do not run commands or change files.";
        let report = message(&app, text, false, 5).await;
        assert_eq!(serde_json::to_value(&report).unwrap()["state"], "held");
        let reason = report.reason.unwrap();
        assert!(reason.contains("startup"));
        assert!(reason.contains("automatically"));
        assert!(!reason.contains("MCP"));
        let original_age = now_ms() - 16 * 60 * 1000;
        app.recent_tells
            .lock()
            .unwrap()
            .get_mut(super::super::ROOT)
            .unwrap()[0]
            .at = original_age;
        for now in [false, true] {
            let report = message(&app, "a different new instruction", now, 5).await;
            assert_eq!(report.state, DeliveryState::Held, "{report:?}");
            assert!(report.reason.unwrap().contains("new message was not typed"));
            let screen = crate::terminals::screen_for(&app, super::super::ROOT, 0, 0).unwrap();
            assert_eq!(screen.pending.len(), 1);
            assert_eq!(screen.pending[0].kind, agent_message::PendingKind::Held);
            assert_eq!(screen.pending[0].text, text);
            assert_eq!(screen.pending[0].since, Some(original_age));
        }
        let captured: Screen =
            serde_json::from_str(include_str!("../../tests/data/codex_0166_held/held.json"))
                .unwrap();
        assert_eq!(
            pending(&app, super::super::ROOT, &captured)[0].since,
            Some(original_age)
        );
        assert_eq!(events(&dir, "text"), [text]);
        assert_eq!(events(&dir, "key"), ["\r"]);
        assert_eq!(
            app.recent_tells.lock().unwrap()[super::super::ROOT].len(),
            1
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn codex_automatically_consumed_holds_and_failed_startups_stop_waiting() {
        for mode in ["held_auto", "held"] {
            let (dir, app, term) = fixture(Agent::Codex, mode).await;
            let report = message(&app, "hold this until startup completes", false, 5).await;
            assert_eq!(report.state, DeliveryState::Held, "{report:?}");
            assert_eq!(
                crate::terminals::screen_for(&app, super::super::ROOT, 0, 0)
                    .unwrap()
                    .pending
                    .len(),
                1
            );
            if mode == "held" {
                term.typed_input(b"\x18").unwrap();
            }
            crate::test_wait::timeout(async {
                loop {
                    let screen =
                        crate::terminals::screen_for(&app, super::super::ROOT, 0, 0).unwrap();
                    if screen.pending.is_empty() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(events(&dir, "text").len(), 1);
            assert_eq!(
                events(&dir, "delivered").len(),
                usize::from(mode == "held_auto")
            );
            if mode == "held_auto" {
                term.typed_input(b"\x1b[200~hold this until startup completes\x1b[201~")
                    .unwrap();
                let report = message(&app, "a new instruction", true, 5).await;
                assert_eq!(report.state, DeliveryState::Failed, "{report:?}");
                assert_eq!(events(&dir, "key"), ["\r"]);
            }
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn concurrent_codex_tells_share_one_held_draft_without_pasting_twice() {
        let (dir, app, term) = fixture(Agent::Codex, "held").await;
        let (first, second) = tokio::join!(
            message(&app, "first instruction", false, 5),
            message(&app, "second instruction", true, 5)
        );
        assert_eq!(first.state, DeliveryState::Held, "{first:?}");
        assert_eq!(second.state, DeliveryState::Held, "{second:?}");
        assert_eq!(events(&dir, "text").len(), 1);
        assert_eq!(events(&dir, "key"), ["\r"]);
        assert_eq!(
            app.recent_tells.lock().unwrap()[super::super::ROOT].len(),
            1
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn identical_queued_and_held_messages_keep_separate_ages() {
        let (_dir, app, term) = fixture(Agent::Codex, "held").await;
        let text = "Startup delivery probe: reply RECEIVED. Do not run commands or change files.";
        assert_eq!(
            message(&app, text, false, 5).await.state,
            DeliveryState::Held
        );
        let held_at = {
            let mut recent = app.recent_tells.lock().unwrap();
            let tells = recent.get_mut(super::super::ROOT).unwrap();
            let mut queued = tells[0].clone();
            queued.at = 1;
            queued.state = DeliveryState::Queued;
            queued.draft = None;
            tells.insert(0, queued);
            tells[1].at
        };
        let mut captured: Screen =
            serde_json::from_str(include_str!("../../tests/data/codex_0166_held/held.json"))
                .unwrap();
        captured.lines.splice(
            0..0,
            [
                "• Queued follow-up inputs".into(),
                format!("  ↳ {text}"),
                "".into(),
            ],
        );
        captured.cursor.row += 3;
        let messages = pending(&app, super::super::ROOT, &captured);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[0].kind, agent_message::PendingKind::Queued);
        assert_eq!(messages[0].since, Some(1));
        assert_eq!(messages[1].kind, agent_message::PendingKind::Held);
        assert_eq!(messages[1].since, Some(held_at));
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn codex_retries_cancelled_and_unknown_holds_by_submitting_without_retyping() {
        for mode in ["held", "held_unknown"] {
            let (dir, app, term) = fixture(Agent::Codex, mode).await;
            let text = "a long original instruction ".repeat(30);
            // test-wait: timeout path. An unknown hold paints no footer, so
            // Held is reported only once the 1 s deadline passes; the footer
            // of a known hold reports it at once.
            let first = if mode == "held" {
                crate::test_wait::LIMIT.as_secs()
            } else {
                1
            };
            let report = message(&app, &text, false, first).await;
            assert_eq!(report.state, DeliveryState::Held, "{report:?}");
            if mode == "held_unknown" {
                assert!(!report.reason.unwrap().contains("automatically"));
            } else {
                term.typed_input(b"\x1b").unwrap();
                // The next tell reads the screen, so it must not see the
                // footer Esc is about to clear. Ctrl-E needs no wait: the
                // agent reads it before the Enter the tell types.
                crate::test_wait::timeout(async {
                    while term
                        .read_screen(usize::MAX, 0)
                        .lines
                        .iter()
                        .any(|line| line.contains("Waiting for startup"))
                    {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
            }
            term.typed_input(b"\x05").unwrap();
            let report = message(
                &app,
                "a new request",
                true,
                crate::test_wait::LIMIT.as_secs(),
            )
            .await;
            assert_eq!(report.state, DeliveryState::Delivered, "{report:?}");
            assert!(report.reason.unwrap().contains("new message was not typed"));
            assert_eq!(events(&dir, "text"), [text.clone()]);
            assert_eq!(events(&dir, "delivered"), [text]);
            assert!(
                crate::terminals::screen_for(&app, super::super::ROOT, 0, 0)
                    .unwrap()
                    .pending
                    .is_empty()
            );
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn codex_held_user_drafts_and_replaced_paste_placeholders_are_left_untouched() {
        let (dir, app, term) = fixture(Agent::Codex, "held_user").await;
        let report = message(&app, "do not type over this", true, 5).await;
        assert_eq!(report.state, DeliveryState::Failed);
        assert!(events(&dir, "text").is_empty());
        assert!(events(&dir, "key").is_empty());
        assert!(
            crate::terminals::screen_for(&app, super::super::ROOT, 0, 0)
                .unwrap()
                .pending
                .is_empty()
        );
        term.kill_and_wait().await;

        let (dir, app, term) = fixture(Agent::Codex, "held").await;
        let text = "long draft with a compressed paste placeholder ".repeat(30);
        assert_eq!(
            message(&app, &text, false, 5).await.state,
            DeliveryState::Held
        );
        term.typed_input(b"\x06").unwrap();
        crate::test_wait::timeout(async {
            while !term
                .read_screen(usize::MAX, 0)
                .lines
                .iter()
                .any(|line| line.contains("#2"))
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let report = message(&app, "leave the user's replacement alone", true, 5).await;
        assert_eq!(report.state, DeliveryState::Failed, "{report:?}");
        assert_eq!(events(&dir, "text"), [text]);
        assert_eq!(events(&dir, "key"), ["\r", "\u{6}"]);
        assert!(
            crate::terminals::screen_for(&app, super::super::ROOT, 0, 0)
                .unwrap()
                .pending
                .is_empty()
        );
        term.kill_and_wait().await;
    }

    // The lost 07:34 note: the deadline passed before anything was typed, but
    // the report sent the manager to inspect the composer.
    #[tokio::test]
    async fn a_deadline_spent_waiting_for_the_lock_says_nothing_was_typed() {
        let (dir, app, term) = fixture(Agent::Claude, "busy").await;
        let lock = app.lifecycle(super::super::ROOT).lock_owned().await;
        let report = message(&app, "freeze evidence", false, 1).await;
        drop(lock);
        assert_eq!(report.state, DeliveryState::Failed);
        assert!(events(&dir, "text").is_empty());
        let reason = report.reason.unwrap();
        assert!(reason.contains("nothing was typed"), "{reason}");
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_post_paste_deadline_still_submits_the_draft_once() {
        let (dir, app, term) = fixture(Agent::Claude, "slow_paste").await;
        // test-wait: timeout path. The paste paints 1.1 s after typing, so a
        // 1 s deadline must pass mid-paste; a LIMIT deadline never would.
        let report = message(&app, "submit this even after the deadline", false, 1).await;
        assert_eq!(report.state, DeliveryState::Delivered, "{report:?}");
        assert_eq!(
            events(&dir, "text"),
            ["submit this even after the deadline"]
        );
        assert_eq!(events(&dir, "key"), ["\r"]);
        assert!(
            MessageAdapter::new(Agent::Claude)
                .unwrap()
                .composer(&term.read_screen(usize::MAX, 0))
                .unwrap()
                .empty
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn an_unresponsive_codex_composer_reports_held_without_retyping() {
        let (dir, app, term) = fixture(Agent::Codex, "never").await;
        let report = message(&app, "do not duplicate this instruction", false, 1).await;
        assert_eq!(report.state, DeliveryState::Held, "{report:?}");
        assert!(
            report
                .reason
                .as_deref()
                .unwrap()
                .contains("holds the submitted message in the composer")
        );
        assert!(
            report
                .reason
                .as_deref()
                .unwrap()
                .contains("tell --status tracks the draft")
        );
        assert_eq!(events(&dir, "text"), ["do not duplicate this instruction"]);
        assert_eq!(events(&dir, "key"), ["\r"]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn pending_steers_and_transient_cursor_repaints_have_verified_receipts() {
        let _load = crate::test_wait::CpuLoad::start();
        for (agent, mode) in [
            (Agent::Codex, "busy_tool"),
            (Agent::Claude, "busy_repaint"),
            (Agent::Claude, "busy_hint"),
        ] {
            let (dir, app, term) = fixture(agent, mode).await;
            let report = message(
                &app,
                "message for the next tool boundary",
                false,
                crate::test_wait::LIMIT.as_secs(),
            )
            .await;
            assert_eq!(report.state, DeliveryState::Steered, "{mode}: {report:?}");
            assert_eq!(events(&dir, "key"), ["\r"]);
            if mode == "busy_repaint" {
                assert_eq!(events(&dir, "repaint"), [true]);
            }
            term.kill_and_wait().await;
        }
        let (dir, app, term) = fixture(Agent::Codex, "busy_queue").await;
        let report = message(
            &app,
            "waits until the turn ends",
            false,
            crate::test_wait::LIMIT.as_secs(),
        )
        .await;
        assert_eq!(report.state, DeliveryState::Queued, "{report:?}");
        assert_eq!(events(&dir, "text"), ["waits until the turn ends"]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn codex_navigation_exits_before_pasting_and_preserves_real_drafts() {
        for (mode, escapes, succeeds) in [
            ("transcript", 2, true),
            ("new_activity", 1, true),
            ("transcript_draft", 2, false),
            ("transcript_stuck", 2, false),
        ] {
            let (dir, app, term) = fixture(Agent::Codex, mode).await;
            let footer = if mode == "new_activity" {
                "New activity · ↓ Back to bottom"
            } else {
                "↑ previous · ↓ next · enter details · esc back"
            };
            crate::test_wait::timeout(async {
                loop {
                    let screen = term.read_screen(usize::MAX, 0);
                    let text = screen.lines.join("\n");
                    if screen.bracketed_paste
                        && screen.cursor.row == 0
                        && screen.cursor.col == 2
                        && text.contains(footer)
                        && (mode != "transcript_draft" || text.contains("someone else's draft"))
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let report = message(
                &app,
                "repair the merge",
                false,
                crate::test_wait::LIMIT.as_secs(),
            )
            .await;
            assert_eq!(
                report.state == DeliveryState::Delivered,
                succeeds,
                "{mode}: {report:?}"
            );
            assert_eq!(
                events(&dir, "key")
                    .iter()
                    .filter(|key| **key == "\u{1b}")
                    .count(),
                escapes
            );
            assert_eq!(events(&dir, "text").len(), usize::from(succeeds));
            if mode == "transcript_draft" {
                assert!(
                    report.reason.as_ref().unwrap().contains("draft"),
                    "{mode}: {report:?}"
                );
            }
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn waiting_messages_follow_the_pending_area_keep_their_age_and_clear_when_consumed() {
        for (agent, mode, kind) in [
            (Agent::Codex, "busy_tool", agent_message::PendingKind::Steer),
            (
                Agent::Claude,
                "busy_hint",
                agent_message::PendingKind::Steer,
            ),
            (
                Agent::Codex,
                "busy_queue",
                agent_message::PendingKind::Queued,
            ),
            (Agent::Claude, "busy", agent_message::PendingKind::Queued),
        ] {
            let (dir, app, term) = fixture_with_columns(agent, mode, 40).await;
            for _ in 0..2 {
                let report = message(
                    &app,
                    "the same instruction twice",
                    false,
                    crate::test_wait::LIMIT.as_secs(),
                )
                .await;
                assert!(
                    matches!(report.state, DeliveryState::Steered | DeliveryState::Queued),
                    "{mode}: {report:?}"
                );
            }
            let old = now_ms() - (3 * 3600 + 2 * 60) * 1000;
            app.recent_tells
                .lock()
                .unwrap()
                .get_mut(super::super::ROOT)
                .unwrap()[0]
                .at = old;
            let screen = crate::terminals::screen_for(&app, super::super::ROOT, 1, 0).unwrap();
            let pending = screen.pending;
            assert_eq!(pending.len(), 2, "{mode}: {pending:?}");
            assert_eq!(pending[0].kind, kind);
            assert_eq!(pending[0].since, Some(old));
            assert!(pending[1].since.unwrap() > old);
            let again = crate::terminals::screen_for(&app, super::super::ROOT, 0, 0).unwrap();
            assert_eq!(again.pending[0].since, pending[0].since);
            assert_eq!(
                serde_json::to_value(&again).unwrap()["pending"][0]["text"],
                "the same instruction twice"
            );
            term.typed_input(b"\x04").unwrap();
            crate::test_wait::timeout(async {
                while !crate::terminals::screen_for(&app, super::super::ROOT, 0, 0)
                    .unwrap()
                    .pending
                    .is_empty()
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(events(&dir, "text").len(), 2);
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn a_raw_tab_queued_codex_message_is_visible_without_a_recorded_age() {
        let (_dir, app, term) = fixture(Agent::Codex, "busy_steer").await;
        term.typed_input(b"\x1b[200~queued by Tab\x1b[201~")
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        term.typed_input(b"\t").unwrap();
        crate::test_wait::timeout(async {
            loop {
                let screen = crate::terminals::screen_for(&app, super::super::ROOT, 0, 0).unwrap();
                if !screen.pending.is_empty() {
                    assert_eq!(screen.pending[0].kind, agent_message::PendingKind::Queued);
                    assert_eq!(screen.pending[0].text, "queued by Tab");
                    assert_eq!(screen.pending[0].since, None);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        term.kill_and_wait().await;
    }
}
