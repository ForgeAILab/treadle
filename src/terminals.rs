//! One namespace for agent PTYs and workspace shell tabs, shared by HTTP and CLI.

use super::*;
use crate::client::Client;
use crate::terminal_screen::{self, Size};
use clap::{Args, Subcommand};
use regex::Regex;

#[derive(Args)]
#[command(group(clap::ArgGroup::new("condition").required(true).multiple(false).args(["text", "gone", "idle", "ready"])))]
pub struct WaitArgs {
    /// Task id (agent) or shell tab id.
    target: String,
    /// Match this regular expression anywhere on the visible screen.
    #[arg(long)]
    text: Option<Regex>,
    /// Return when this regular expression no longer matches the screen.
    #[arg(long)]
    gone: Option<Regex>,
    /// Wait for an idle/waiting agent or quiet shell output.
    #[arg(long)]
    idle: bool,
    /// Wait for an idle agent with no blocking dialog (or a quiet shell).
    #[arg(long)]
    ready: bool,
    /// Milliseconds of output silence required for a shell to be idle.
    #[arg(long, default_value_t = 1000, requires = "condition", conflicts_with_all = ["text", "gone"])]
    quiet: u64,
    /// Maximum seconds to wait; zero checks once.
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    /// Print the screen on match, timeout or exit.
    #[arg(long)]
    print: bool,
    /// Print the result state and blocking kind as JSON.
    #[arg(long)]
    json: bool,
}

impl WaitArgs {
    fn matches(&self, screen: &Screen) -> bool {
        if let Some(regex) = &self.text {
            return regex.is_match(&screen.screen.lines.join("\n"));
        }
        if let Some(regex) = &self.gone {
            return !regex.is_match(&screen.screen.lines.join("\n"));
        }
        (self.idle || self.ready)
            && match screen.kind {
                Kind::Agent => {
                    (self.idle && screen.blocked.is_some())
                        || (screen.blocked.is_none()
                            && (screen.status == "idle"
                                || (self.idle && screen.status == "waiting")))
                }
                Kind::Shell => screen
                    .quiet_for
                    .is_some_and(|seconds| seconds * 1000. >= self.quiet as f64),
            }
    }
}

#[derive(Debug)]
struct WaitExit {
    code: i32,
    message: String,
}

impl std::fmt::Display for WaitExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WaitExit {}

pub fn exit_code(error: &anyhow::Error) -> Option<i32> {
    error.downcast_ref::<WaitExit>().map(|exit| exit.code)
}

struct WaitResult {
    code: i32,
    screen: Option<Screen>,
}

async fn wait_for(client: &Client, args: &WaitArgs) -> Result<WaitResult> {
    let deadline = tokio::time::Instant::now()
        .checked_add(Duration::from_secs(args.timeout))
        .context("wait timeout is too large")?;
    let path = format!("/api/terminals/{}/screen?lines={}", args.target, usize::MAX);
    let mut last = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if last.is_some() && remaining.is_zero() {
            return Ok(WaitResult {
                code: 1,
                screen: last,
            });
        }
        let request_budget = if args.timeout == 0 {
            Duration::from_millis(250)
        } else {
            remaining
        };
        let fetched = tokio::time::timeout(request_budget, client.get::<Screen>(&path)).await;
        let screen = match fetched {
            Ok(Ok(screen)) => screen,
            Ok(Err(error))
                if error
                    .downcast_ref::<crate::client::HttpError>()
                    .is_some_and(|error| matches!(error.status, 404 | 410)) =>
            {
                return Ok(WaitResult {
                    code: 2,
                    screen: last,
                });
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Ok(WaitResult {
                    code: 1,
                    screen: last,
                });
            }
        };
        let code = if screen.status == "exited" {
            Some(2)
        } else if args.matches(&screen) {
            Some(if args.idle && screen.blocked.is_some() {
                3
            } else {
                0
            })
        } else if tokio::time::Instant::now() >= deadline {
            Some(1)
        } else {
            None
        };
        if let Some(code) = code {
            return Ok(WaitResult {
                code,
                screen: Some(screen),
            });
        }
        last = Some(screen);
        tokio::time::sleep(
            Duration::from_millis(250)
                .min(deadline.saturating_duration_since(tokio::time::Instant::now())),
        )
        .await;
    }
}

pub async fn wait(client: &Client, args: WaitArgs) -> Result<()> {
    let result = wait_for(client, &args).await?;
    let kind = result.screen.as_ref().and_then(|screen| screen.blocked);
    let state = match result.code {
        0 if args.idle || args.ready => "idle",
        0 => "matched",
        1 => "timeout",
        2 => "exited",
        _ => "blocked",
    };
    if args.json {
        let mut output = serde_json::json!({"target": args.target, "state": state, "kind": kind});
        output["needs"] = serde_json::to_value(
            result
                .screen
                .as_ref()
                .and_then(|screen| screen.needs.as_ref()),
        )?;
        if args.print {
            output["screen"] = serde_json::to_value(&result.screen)?;
        }
        println!("{}", output);
    } else {
        if result.code == 3 {
            println!(
                "blocked: {}",
                kind.map(|kind| kind.to_string())
                    .unwrap_or_else(|| "prompt".into())
            );
        } else if result.code == 0 && (args.idle || args.ready) {
            println!("idle");
        }
        if (args.idle || args.ready)
            && let Some(crate::workspace_status::Need::Reply { prompt }) = result
                .screen
                .as_ref()
                .and_then(|screen| screen.needs.as_ref())
        {
            println!("{prompt}");
        }
        if args.print
            && let Some(screen) = &result.screen
        {
            for line in &screen.screen.lines {
                println!("{line}");
            }
        }
    }
    match result.code {
        0 => Ok(()),
        code => Err(WaitExit {
            code,
            message: if code == 3 {
                format!(
                    "{} is blocked: {}",
                    args.target,
                    kind.map(|kind| kind.to_string())
                        .unwrap_or_else(|| "prompt".into())
                )
            } else if code == 2 {
                format!(
                    "terminal target {:?} has exited or does not exist",
                    args.target
                )
            } else {
                format!("timed out waiting for terminal target {:?}", args.target)
            },
        }
        .into()),
    }
}

#[derive(Args)]
pub struct ListArgs {
    /// Only terminals hosted in this workspace.
    #[arg(long)]
    workspace: Option<String>,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
pub enum ShellCmd {
    /// Open a shell tab in a workspace and print its target id.
    New {
        workspace: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        command: Option<String>,
    },
    /// Close a shell tab.
    Close { id: String },
}

pub async fn shell(client: &Client, cmd: ShellCmd) -> Result<()> {
    match cmd {
        ShellCmd::New {
            workspace,
            title,
            command,
        } => {
            let shell: Shell = client
                .post(
                    &format!("/api/tasks/{workspace}/shells"),
                    serde_json::json!({"title": title, "command": command}),
                )
                .await?;
            println!("{}", shell.id);
        }
        ShellCmd::Close { id } => {
            let _: serde_json::Value = client.delete(&format!("/api/shells/{id}")).await?;
        }
    }
    Ok(())
}

#[derive(Args)]
pub struct RunArgs {
    #[arg(default_value = "root")]
    workspace: String,
    #[arg(long, conflicts_with = "restart")]
    stop: bool,
    #[arg(long)]
    restart: bool,
}

pub async fn run(client: &Client, args: RunArgs) -> Result<()> {
    let shell: Option<Shell> = client.post(&format!("/api/tasks/{}/run", args.workspace),
        serde_json::json!({"action": if args.stop { "stop" } else if args.restart { "restart" } else { "start" }})).await?;
    if let Some(shell) = shell {
        println!("{}", shell.id);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Agent,
    Shell,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Info {
    #[serde(default)]
    program_status: Vec<crate::pty::program_status::Record>,
    #[serde(default)]
    ports: Vec<u16>,
    id: String,
    kind: Kind,
    workspace: String,
    title: String,
    /// The program's sanitized OSC 0/2 title; a display label only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat_title: Option<String>,
    status: String,
    size: Size,
    cwd: PathBuf,
    quiet_for: Option<f64>,
}

struct Target {
    info: Info,
    term: Option<Arc<Terminal>>,
    snapshot: Option<Snapshot>,
}

fn unknown(id: &str) -> ApiError {
    not_found(&format!("terminal target {id:?}"))
}

fn resolve(app: &App, id: &str) -> std::result::Result<Target, ApiError> {
    let shell = app
        .shells
        .lock()
        .unwrap()
        .live
        .get(id)
        .map(|s| (s.shell.clone(), s.term.clone()));
    if let Some((shell, term)) = shell {
        let (rows, cols) = term.size();
        return Ok(Target {
            info: Info {
                program_status: term.program_status(),
                ports: shell.ports,
                id: id.into(),
                kind: Kind::Shell,
                workspace: shell.task,
                title: shell.title,
                chat_title: term.chat_title(),
                status: if term.closed_when_idle() {
                    "closed_when_idle"
                } else if term.transport_error().is_some() {
                    "lost_control"
                } else if term.exit_code().is_some() {
                    "exited"
                } else {
                    "running"
                }
                .into(),
                size: Size { rows, cols },
                cwd: shell.cwd,
                quiet_for: Some(term.quiet_ms(now_ms()) as f64 / 1000.),
            },
            term: Some(term),
            snapshot: None,
        });
    }
    let (workspace, title, cwd, agent, hibernated, paused) = if id == ROOT {
        let root = app.root.lock().unwrap();
        (
            ROOT.into(),
            "Default".into(),
            app.repo.clone(),
            root.agent,
            root.run.hibernated,
            root.run.paused,
        )
    } else {
        let task = app.task(id).map_err(|_| unknown(id))?;
        (
            task.workspace.unwrap_or_else(|| id.into()),
            task.title,
            task.worktree.unwrap_or_else(|| app.repo.clone()),
            task.agent,
            task.run.hibernated,
            task.run.paused,
        )
    };
    let term = app.term(id);
    let snapshot = app
        .snapshots
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .or(super::archive::snapshot(&app.dot, id)?);
    if term.is_none()
        && snapshot.is_none()
        && !hibernated
        && !app.starting.lock().unwrap().contains(id)
    {
        return Err(unknown(id));
    }
    let (rows, cols) = if hibernated && !paused {
        snapshot
            .as_ref()
            .map(|s| (s.rows, s.cols))
            .or_else(|| term.as_ref().map(|t| t.size()))
    } else {
        term.as_ref().map(|t| t.size())
    }
    .unwrap_or_else(|| {
        let (cols, rows) = *app.term_size.lock().unwrap();
        (rows, cols)
    });
    let status = if hibernated {
        TaskStatus::Hibernated
    } else {
        app.live_status(id, agent, term.as_ref())
    };
    let (program_status, chat_title) = match &term {
        Some(term) => {
            let run = app.run(id)?;
            (term.program_status_for(&run), term.chat_title_for(&run))
        }
        None => (Vec::new(), None),
    };
    Ok(Target {
        info: Info {
            program_status,
            ports: Vec::new(),
            id: id.into(),
            kind: Kind::Agent,
            workspace,
            title,
            chat_title,
            status: serde_json::to_value(status)
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
            size: Size { rows, cols },
            cwd,
            quiet_for: None,
        },
        term,
        snapshot,
    })
}

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route(
            "/api/tasks/{target}/evidence",
            get(get_evidence)
                .post(capture_evidence)
                .layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/terminals", get(get_terminals))
        .route("/api/terminals/{target}/screen", get(get_screen))
        .route("/api/terminals/{target}/history", get(get_history))
        .route("/api/terminals/{target}/input", post(send_input))
        .route("/api/terminals/{target}/reset", post(reset_modes))
}

async fn get_evidence(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Vec<crate::evidence::Evidence>> {
    if id != super::ROOT {
        app.task(&id)?;
    }
    let evidence = super::archive::evidence(&app.dot, &id)?;
    super::archive::materialize(&app.dot, &id)?;
    Ok(Json(evidence))
}

async fn capture_evidence(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(request): Json<crate::evidence::Request>,
) -> ApiResult<crate::evidence::Evidence> {
    let _guard = app.lifecycle(&id).lock_owned().await;
    Ok(Json(capture_for(&app, &id, request)?))
}

pub(super) fn capture_for(
    app: &App,
    id: &str,
    request: crate::evidence::Request,
) -> Result<crate::evidence::Evidence, ApiError> {
    use crate::evidence::{Content, Evidence};
    use base64::Engine;
    let task = if id == super::ROOT {
        None
    } else {
        Some(app.task(id)?)
    };
    let step = if let Some(step) = request.step {
        let mut task = task.clone().ok_or_else(|| conflict("root has no steps"))?;
        Some(
            task.step_mut(&step)
                .ok_or_else(|| not_found("step"))?
                .id
                .clone(),
        )
    } else {
        task.as_ref()
            .and_then(|t| {
                t.steps
                    .iter()
                    .find(|s| s.status == crate::model::StepStatus::InProgress)
            })
            .map(|s| s.id.clone())
    };
    let mut image = None;
    let content = match (request.terminal, request.image) {
        (Some(name), None) => {
            if request
                .lines
                .is_some_and(|n| n == 0 || n > crate::evidence::MAX_ROWS)
            {
                return Err(conflict("lines must be between 1 and 300"));
            }
            let target = resolve(app, &name)?;
            let snapshot = if target.info.status == "hibernated" {
                target
                    .snapshot
                    .or_else(|| target.term.map(|t| t.snapshot()))
            } else {
                target.term.map(|t| t.snapshot()).or(target.snapshot)
            }
            .ok_or_else(|| conflict("terminal is still starting"))?;
            crate::evidence::terminal(&snapshot.terminal(), name, request.lines)?
        }
        (None, Some(encoded)) => {
            image = Some(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|e| conflict(e.to_string()))?,
            );
            Content::Image {
                path: Default::default(),
            }
        }
        _ => return Err(conflict("provide exactly one terminal or image")),
    };
    Ok(crate::evidence::store(
        &app.dot,
        Evidence {
            id: crate::sessions::uuid()?,
            task: id.into(),
            step,
            label: request.label,
            at: crate::model::now_ms(),
            content,
        },
        image.as_deref(),
    )?)
}

async fn reset_modes(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<serde_json::Value> {
    let target = resolve(&app, &id)?;
    if let Some(term) = target.term {
        term.reset_modes();
    } else if let Some(snapshot) = target.snapshot {
        let reset = snapshot.sanitized();
        super::restore::save_snapshot(&app, &id, &reset).await?;
    } else {
        return Err(conflict("terminal is still starting; retry after it opens"));
    }
    Ok(Json(serde_json::json!({})))
}

#[derive(Args)]
pub struct SendArgs {
    /// Task id (agent) or shell tab id.
    target: String,
    #[arg(required_unless_present = "keys")]
    text: Option<String>,
    /// Send a special key after the text. Repeat to send several keys in order.
    /// Arrows and tab accept shift-, alt- and ctrl- prefixes.
    #[arg(long = "key", value_name = "NAME", value_parser = valid_key)]
    keys: Vec<String>,
    /// Paste multi-line text, using bracketed paste when enabled by the application.
    #[arg(long)]
    paste: bool,
    /// Do not add Enter after text; explicit keys are still sent.
    #[arg(long)]
    no_enter: bool,
    /// Type even while the agent is showing a blocking dialog.
    #[arg(long)]
    force: bool,
}

pub(super) fn key_bytes(key: &str) -> std::result::Result<Vec<u8>, String> {
    let bytes: &[u8] = match key {
        "enter" => b"\r",
        "esc" => b"\x1b",
        "tab" => b"\t",
        "shift-tab" => b"\x1b[Z",
        "alt-tab" => b"\x1b\t",
        "ctrl-tab" => b"\x1b[9;5u",
        "backspace" => b"\x7f",
        "up" => b"\x1b[A",
        "down" => b"\x1b[B",
        "right" => b"\x1b[C",
        "left" => b"\x1b[D",
        "shift-up" => b"\x1b[1;2A",
        "shift-down" => b"\x1b[1;2B",
        "shift-right" => b"\x1b[1;2C",
        "shift-left" => b"\x1b[1;2D",
        "alt-up" => b"\x1b[1;3A",
        "alt-down" => b"\x1b[1;3B",
        "alt-right" => b"\x1b[1;3C",
        "alt-left" => b"\x1b[1;3D",
        "ctrl-up" => b"\x1b[1;5A",
        "ctrl-down" => b"\x1b[1;5B",
        "ctrl-right" => b"\x1b[1;5C",
        "ctrl-left" => b"\x1b[1;5D",
        "home" => b"\x1b[H",
        "end" => b"\x1b[F",
        "pageup" => b"\x1b[5~",
        "pagedown" => b"\x1b[6~",
        _ => {
            if let Some(letter) = key
                .strip_prefix("ctrl-")
                .filter(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_lowercase())
            {
                return Ok(vec![letter.as_bytes()[0] - b'a' + 1]);
            }
            return Err(format!(
                "unknown key {key:?}; use enter, esc, tab, backspace, up/down/left/right, home, end, pageup, pagedown or ctrl-a through ctrl-z; arrows and tab accept shift-, alt- and ctrl- prefixes"
            ));
        }
    };
    Ok(bytes.to_vec())
}

fn valid_key(key: &str) -> std::result::Result<String, String> {
    key_bytes(key).map(|_| key.to_string())
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Input {
    sender: Option<String>,
    text: String,
    keys: Vec<String>,
    paste: bool,
    enter: bool,
    typed: bool,
    force: bool,
}

impl Input {
    fn into_input(self) -> std::result::Result<interaction::Input, String> {
        if !self.paste && self.text.contains(['\n', '\r']) {
            return Err("multi-line text requires --paste (API: paste: true)".into());
        }
        let mut keys = Vec::new();
        for key in &self.keys {
            keys.extend(key_bytes(key)?);
        }
        Ok(interaction::Input {
            guard: None,
            data: self.text.into_bytes(),
            keys,
            paste: self.paste,
            enter: self.enter,
            typed: self.typed,
            force: self.force,
        })
    }
}

async fn send_input(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Input>,
) -> ApiResult<serde_json::Value> {
    super::tell::check_sender(body.sender.as_deref(), id.split('.').next().unwrap_or(&id))
        .map_err(|error| ApiError(StatusCode::FORBIDDEN, error.to_string()))?;
    let input = body
        .into_input()
        .map_err(|error| ApiError(StatusCode::BAD_REQUEST, error))?;
    if !input.data.is_empty() || !input.keys.is_empty() || input.enter {
        super::machine::remote::terminal::mac_input(&app, &id);
    }
    let target = {
        let app = app.clone();
        let id = id.clone();
        crate::pty::Host::blocking(move || resolve(&app, &id)).await?
    };
    if target.info.status == "exited" {
        return Err(ApiError(
            StatusCode::GONE,
            format!("terminal target {id:?} has exited"),
        ));
    }
    if target.info.kind == Kind::Agent {
        super::agent_input(&app, &id, input, false).await?;
    } else {
        let term = target.term.ok_or_else(|| unknown(&id))?;
        write_input(&term, input).await?;
    }
    Ok(Json(serde_json::json!({})))
}

#[tokio::test]
async fn worker_send_is_refused_before_accessing_another_terminal() {
    let result = send_input(
        State(super::test_support::app()),
        UrlPath("t2".into()),
        Json(Input {
            sender: Some("t1".into()),
            text: "Hello".into(),
            ..Default::default()
        }),
    )
    .await;
    let error = result.unwrap_err();
    assert_eq!(error.0, StatusCode::FORBIDDEN);
    assert_eq!(
        error.1,
        "Only the lead or the user can message other agents. Write your question in your own terminal."
    );
}

fn input_bytes(input: &interaction::Input, bracketed_paste: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if input.paste && bracketed_paste && !input.data.is_empty() {
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(&input.data);
        bytes.extend_from_slice(b"\x1b[201~");
    } else {
        bytes.extend_from_slice(&input.data);
    }
    bytes.extend_from_slice(&input.keys);
    bytes
}

pub(super) async fn write_input(term: &Terminal, input: interaction::Input) -> Result<()> {
    write_checked(term, input, None, "", false).await
}

pub(super) async fn write_agent_input(
    term: &Terminal,
    adapter: Option<&crate::adapters::Adapter>,
    id: &str,
    input: interaction::Input,
) -> Result<()> {
    let guarded = !input.force && (!input.data.is_empty() || input.enter);
    write_checked(term, input, adapter, id, guarded).await
}

async fn check_input(
    term: &Terminal,
    adapter: Option<&crate::adapters::Adapter>,
    id: &str,
    guarded: bool,
) -> Result<()> {
    if guarded {
        let screen = term.blocking(|term| term.read_screen(usize::MAX, 0)).await;
        if let Some(kind) = crate::agent_screen::blocking_adapter(adapter, &screen.lines) {
            anyhow::bail!(
                "{}",
                crate::agent_screen::refusal(id, adapter.and_then(|adapter| adapter.name), kind)
            );
        }
    }
    Ok(())
}

pub(super) async fn check_guard(input: &interaction::Input) -> std::result::Result<(), String> {
    match input.guard.clone() {
        Some(guard) => crate::pty::Host::blocking(move || guard()).await,
        None => Ok(()),
    }
}

async fn write_checked(
    term: &Terminal,
    input: interaction::Input,
    adapter: Option<&crate::adapters::Adapter>,
    id: &str,
    guarded: bool,
) -> Result<()> {
    check_input(term, adapter, id, guarded).await?;
    let bracketed = input.paste
        && term
            .blocking(|term| term.read_screen(0, 0).bracketed_paste)
            .await;
    let bytes = input_bytes(&input, bracketed);
    check_guard(&input).await.map_err(anyhow::Error::msg)?;
    if input.typed {
        term.typed_input_async(bytes).await?;
    } else {
        term.viewer_input_async(bytes).await?;
    }
    if input.enter {
        tokio::time::sleep(Duration::from_millis(150)).await;
        check_input(term, adapter, id, guarded).await?;
        check_guard(&input).await.map_err(anyhow::Error::msg)?;
        if input.typed {
            term.typed_input_async(b"\r".to_vec()).await?;
        } else {
            term.viewer_input_async(b"\r".to_vec()).await?;
        }
    }
    Ok(())
}

pub async fn send(client: &Client, args: SendArgs) -> Result<()> {
    let sender = std::env::var("TREADLE_TASK").ok();
    super::tell::check_sender(
        sender.as_deref(),
        args.target.split('.').next().unwrap_or(&args.target),
    )?;
    let body = Input {
        sender,
        text: args.text.unwrap_or_default(),
        enter: !args.no_enter && args.keys.is_empty(),
        keys: args.keys,
        paste: args.paste,
        typed: true,
        force: args.force,
    };
    if !body.paste && body.text.contains(['\n', '\r']) {
        anyhow::bail!("multi-line text requires --paste");
    }
    let _: serde_json::Value = client
        .post(
            &format!("/api/terminals/{}/input", args.target),
            serde_json::to_value(body)?,
        )
        .await?;
    Ok(())
}

#[derive(Args)]
pub struct PeekArgs {
    /// Task id (agent) or shell tab id.
    target: String,
    /// Show the last N lines of the visible screen.
    #[arg(long, default_value_t = 40)]
    lines: usize,
    /// Include up to N retained history lines above the screen.
    #[arg(long, default_value_t = 0)]
    scrollback: usize,
    #[arg(long)]
    json: bool,
}

#[derive(Default, Deserialize)]
struct ScreenQuery {
    lines: Option<usize>,
    #[serde(default)]
    scrollback: usize,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Screen {
    #[serde(default)]
    pub pending: Vec<crate::daemon::tell::PendingMessage>,
    id: String,
    kind: Kind,
    status: String,
    quiet_for: Option<f64>,
    #[serde(default)]
    blocked: Option<crate::agent_screen::BlockedKind>,
    #[serde(default)]
    needs: Option<crate::workspace_status::Need>,
    #[serde(flatten)]
    screen: terminal_screen::Screen,
}

pub(super) fn screen_for(
    app: &App,
    id: &str,
    lines: usize,
    scrollback: usize,
) -> std::result::Result<Screen, ApiError> {
    crate::pty::Host::fresh_reads(|| current_screen_for(app, id, lines, scrollback))
}

fn current_screen_for(
    app: &App,
    id: &str,
    lines: usize,
    scrollback: usize,
) -> std::result::Result<Screen, ApiError> {
    let scrollback = scrollback.min(app.terminal_settings.read().unwrap().scrollback_lines);
    let target = resolve(app, id)?;
    let pending = if target.info.kind == Kind::Agent {
        target
            .term
            .as_ref()
            .map(|term| term.read_screen(usize::MAX, 0))
            .or_else(|| {
                target
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.read_screen(usize::MAX, 0))
            })
            .map(|screen| crate::daemon::tell::pending(app, id, &screen))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let run = if target.info.kind == Kind::Agent {
        Some(app.run(id)?)
    } else {
        None
    };
    let blocked = if target.info.kind == Kind::Agent
        && target.info.status != "exited"
        && target.info.status != "hibernated"
    {
        target
            .term
            .as_ref()
            .and_then(|term| app.blocking_prompt(id, term))
            .or_else(|| {
                (target.info.status == "waiting")
                    .then_some(crate::agent_screen::BlockedKind::Prompt)
            })
    } else {
        None
    };
    let needs = if target.info.kind == Kind::Agent && target.info.status == "waiting" {
        if id == ROOT {
            app.root_view(Default::default()).workspace_status.needs
        } else {
            super::workspace_status::workspace_status(app, &app.task(id)?).needs
        }
    } else {
        None
    };
    let screen = if run.is_some_and(|run| run.hibernated && !run.paused)
        || (target.term.is_none() && target.snapshot.is_some())
    {
        target.snapshot.map(|s| s.read_screen(lines, scrollback))
    } else {
        target.term.map(|t| t.read_screen(lines, scrollback))
    }
    .unwrap_or_else(|| terminal_screen::Screen {
        lines: vec!["No saved screen. Type to resume.".into()],
        cursor: terminal_screen::Cursor { row: 0, col: 0 },
        cursor_suffix_faint: false,
        size: target.info.size,
        bracketed_paste: false,
        modes: Default::default(),
        images: Vec::new(),
    });
    Ok(Screen {
        pending,
        id: target.info.id,
        kind: target.info.kind,
        status: target.info.status,
        quiet_for: target.info.quiet_for,
        blocked,
        needs,
        screen,
    })
}

async fn get_screen(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ScreenQuery>,
) -> ApiResult<Screen> {
    Ok(Json(screen_for(
        &app,
        &id,
        q.lines.unwrap_or(40),
        q.scrollback,
    )?))
}

#[derive(Deserialize)]
struct HistoryQuery {
    #[serde(default)]
    before: u64,
    #[serde(default = "history_page_lines")]
    lines: u32,
}
fn history_page_lines() -> u32 {
    200
}

async fn get_history(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HistoryQuery>,
) -> ApiResult<crate::pty_host::retention::Page> {
    if query.lines == 0 || query.lines > 1000 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "history pages contain 1 to 1000 lines".into(),
        ));
    }
    let target = resolve(&app, &id)?;
    let term = target
        .term
        .ok_or_else(|| conflict("terminal has no hosted history"))?;
    Ok(Json(term.read_history(query.before, query.lines)?))
}

pub async fn peek(client: &Client, args: PeekArgs) -> Result<()> {
    let screen: Screen = client
        .get(&format!(
            "/api/terminals/{}/screen?lines={}&scrollback={}",
            args.target, args.lines, args.scrollback
        ))
        .await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&screen)?);
    } else {
        crate::daemon::tell::print_pending(&screen.pending);
        for line in screen.screen.lines {
            println!("{line}");
        }
    }
    Ok(())
}

#[derive(Default, Deserialize)]
struct ListQuery {
    workspace: Option<String>,
}

async fn get_terminals(
    State(app): State<Shared>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Vec<Info>> {
    if let Some(workspace) = &q.workspace {
        if workspace != ROOT {
            app.task(workspace)?;
        }
    }
    let mut ids = vec![ROOT.to_string()];
    ids.extend(app.store.lock().unwrap().tasks.iter().map(|t| t.id.clone()));
    ids.extend(app.shells.lock().unwrap().live.keys().cloned());
    ids.sort();
    ids.dedup();
    let infos = ids
        .into_iter()
        .filter_map(|id| resolve(&app, &id).ok())
        .map(|target| target.info)
        .filter(|info| q.workspace.as_ref().is_none_or(|w| w == &info.workspace))
        .collect();
    Ok(Json(infos))
}

pub async fn list(client: &Client, args: ListArgs) -> Result<()> {
    let path = match args.workspace {
        Some(workspace) => format!("/api/terminals?workspace={workspace}"),
        None => "/api/terminals".into(),
    };
    let infos: Vec<Info> = client.get(&path).await?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&infos)?);
    } else {
        for info in infos {
            let kind = match info.kind {
                Kind::Agent => "agent",
                Kind::Shell => "shell",
            };
            let quiet = info
                .quiet_for
                .map(|s| format!(" quiet {s:.1}s"))
                .unwrap_or_default();
            println!(
                "{}\t{}\t{}\t{}{}\t{}x{}\t{}\t{}",
                info.id,
                kind,
                info.workspace,
                info.status,
                quiet,
                info.size.cols,
                info.size.rows,
                info.cwd.display(),
                info.title
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::shells::ShellSession;
    use super::*;
    use crate::monitor;
    use crate::pty::Spawn;
    use clap::Parser;

    #[tokio::test]
    async fn reset_endpoint_updates_the_model_and_all_viewers() {
        let app = super::super::test_support::app();
        let term = terminal_script("printf '\\033[?1049h\\033[?1003h\\033[?1006h\\033[?1007h\\033[?1004h\\033[?2004hREADY'; exec sleep 30").await;
        app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
        let (frame, _, mut first) = term.subscribe();
        let (_, _, mut second) = term.subscribe();
        assert!(
            screen_for(&app, ROOT, 100, 0)
                .unwrap()
                .screen
                .modes
                .mouse_tracking
        );
        let _ = reset_modes(State(app.clone()), UrlPath(ROOT.into()))
            .await
            .unwrap();
        let expected = crate::terminal_modes::Modes::default();
        assert_eq!(
            screen_for(&app, ROOT, 100, 0).unwrap().screen.modes,
            expected
        );
        for rx in [&mut first, &mut second] {
            let mut viewer = terminal_screen::new(10, 50, 100);
            viewer.vt_write(&frame);
            crate::test_wait::timeout(async {
                while crate::terminal_modes::read(&viewer) != expected {
                    let crate::pty::TermEvent::Data(bytes) = rx.recv().await.unwrap() else {
                        panic!("reset output")
                    };
                    viewer.vt_write(&bytes);
                }
            })
            .await
            .unwrap();
        }
        assert!(term.exit_code().is_none());
        term.kill_and_wait().await;
        assert!(matches!(
            reset_modes(State(app), UrlPath("missing".into())).await,
            Err(ApiError(StatusCode::NOT_FOUND, _))
        ));
    }

    #[test]
    fn wait_requires_one_condition_and_accepts_valid_regexes() {
        for args in [
            vec!["treadle", "wait", "root"],
            vec!["treadle", "wait", "root", "--text", "ready", "--idle"],
            vec!["treadle", "wait", "root", "--text", "["],
            vec!["treadle", "wait", "root", "--gone", "ready", "--quiet", "2"],
        ] {
            assert!(
                crate::Cli::try_parse_from(args.clone()).is_err(),
                "{args:?}"
            );
        }
        for condition in ["--text", "--gone"] {
            assert!(
                crate::Cli::try_parse_from([
                    "treadle",
                    "wait",
                    "root.1",
                    condition,
                    "(?m)^ready$",
                    "--timeout",
                    "0"
                ])
                .is_ok()
            );
        }
        assert!(
            crate::Cli::try_parse_from(["treadle", "wait", "root", "--idle", "--quiet", "250"])
                .is_ok()
        );
    }

    #[test]
    fn agent_idle_uses_live_status_and_shell_idle_uses_output_silence() {
        let mut args = WaitArgs {
            target: ROOT.into(),
            text: None,
            gone: None,
            idle: true,
            ready: false,
            quiet: 1000,
            timeout: 120,
            print: false,
            json: false,
        };
        let mut screen = Screen {
            pending: Vec::new(),
            needs: None,
            id: ROOT.into(),
            kind: Kind::Agent,
            status: "working".into(),
            quiet_for: Some(10.),
            blocked: None,
            screen: terminal_screen::Screen {
                lines: vec!["ready".into()],
                cursor: terminal_screen::Cursor { row: 0, col: 5 },
                cursor_suffix_faint: false,
                size: Size { rows: 10, cols: 50 },
                bracketed_paste: false,
                modes: Default::default(),
                images: Vec::new(),
            },
        };
        for status in [
            "working",
            "starting",
            "done",
            "stuck",
            "hibernated",
            "exited",
        ] {
            screen.status = status.into();
            assert!(!args.matches(&screen), "{status}");
        }
        for status in ["idle", "waiting"] {
            screen.status = status.into();
            assert!(args.matches(&screen));
        }
        screen.blocked = Some(crate::agent_screen::BlockedKind::Update);
        assert!(args.matches(&screen));
        args.idle = false;
        args.ready = true;
        assert!(!args.matches(&screen));
        screen.blocked = None;
        assert!(!args.matches(&screen));
        screen.status = "idle".into();
        assert!(args.matches(&screen));
        screen.kind = Kind::Shell;
        screen.status = "running".into();
        screen.quiet_for = Some(0.999);
        assert!(!args.matches(&screen));
        screen.quiet_for = Some(1.);
        assert!(args.matches(&screen));
    }

    #[test]
    fn special_keys_and_multiline_validation_are_explicit() {
        for (name, bytes) in [
            ("enter", b"\r".as_slice()),
            ("esc", b"\x1b"),
            ("tab", b"\t"),
            ("shift-tab", b"\x1b[Z"),
            ("alt-tab", b"\x1b\t"),
            ("ctrl-tab", b"\x1b[9;5u"),
            ("backspace", b"\x7f"),
            ("up", b"\x1b[A"),
            ("down", b"\x1b[B"),
            ("left", b"\x1b[D"),
            ("right", b"\x1b[C"),
            ("shift-up", b"\x1b[1;2A"),
            ("shift-down", b"\x1b[1;2B"),
            ("shift-right", b"\x1b[1;2C"),
            ("shift-left", b"\x1b[1;2D"),
            ("alt-up", b"\x1b[1;3A"),
            ("alt-down", b"\x1b[1;3B"),
            ("alt-right", b"\x1b[1;3C"),
            ("alt-left", b"\x1b[1;3D"),
            ("ctrl-up", b"\x1b[1;5A"),
            ("ctrl-down", b"\x1b[1;5B"),
            ("ctrl-right", b"\x1b[1;5C"),
            ("ctrl-left", b"\x1b[1;5D"),
            ("home", b"\x1b[H"),
            ("end", b"\x1b[F"),
            ("pageup", b"\x1b[5~"),
            ("pagedown", b"\x1b[6~"),
        ] {
            assert_eq!(key_bytes(name).unwrap(), bytes, "{name}");
        }
        for letter in b'a'..=b'z' {
            assert_eq!(
                key_bytes(&format!("ctrl-{}", char::from(letter))).unwrap(),
                [letter - b'a' + 1]
            );
        }
        for name in ["escape", "ctrl-C", "ctrl-aa", "ctrl-1", "f1"] {
            assert!(key_bytes(name).is_err());
        }
        assert!(
            Input {
                text: "a\nb".into(),
                ..Default::default()
            }
            .into_input()
            .err()
            .unwrap()
            .contains("--paste")
        );
        assert!(
            Input {
                text: "a\rb".into(),
                ..Default::default()
            }
            .into_input()
            .is_err()
        );
        assert!(
            Input {
                text: "a\nb".into(),
                paste: true,
                ..Default::default()
            }
            .into_input()
            .is_ok()
        );
    }

    #[tokio::test]
    async fn raw_pty_receives_paste_and_keys_in_order_and_cli_input_wakes_a_paused_agent() {
        for bracketed in [false, true] {
            let expected: &[u8] = if bracketed {
                b"\x1b[200~a\nb\x1b[201~\x1b\x03\x1b[1;2D\x1b[Z\x1b[1;3A\x1b[1;5C\r"
            } else {
                b"a\nb\x1b\x03\x1b[1;2D\x1b[Z\x1b[1;3A\x1b[1;5C\r"
            };
            let path = std::env::temp_dir().join(format!(
                "treadle-input-{}-{}-{bracketed}",
                std::process::id(),
                now_ms()
            ));
            let term = Terminal::spawn_hosted(Spawn {
                program: "/bin/sh",
                args: &["-c".into(), r#"stty raw -echo; printf '%sREADY' "$3"; dd bs=1 count="$2" of="$1" 2>/dev/null; printf DONE; exec sleep 30"#.into(),
                    "fixture".into(), path.to_string_lossy().into(), expected.len().to_string(),
                    if bracketed { "\x1b[?2004h".into() } else { String::new() }],
                cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 50, rows: 10,
            }, |_| {}).unwrap();
            crate::test_wait::timeout(async {
                while !term.lines(1).iter().any(|s| s.contains("READY")) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let app = super::super::test_support::app();
            let id = if bracketed {
                app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
                term.pause().unwrap();
                let mut root = app.root.lock().unwrap();
                root.run.paused = true;
                root.run.hibernated = true;
                ROOT.to_string()
            } else {
                let mut shells = app.shells.lock().unwrap();
                let (shell, number) = shells.allocate(ROOT, app.repo.clone());
                let id = shell.id.clone();
                shells.live.insert(
                    id.clone(),
                    ShellSession {
                        shell,
                        number,
                        term: term.clone(),
                    },
                );
                id
            };
            let before = term.last_output_at();
            term.note_viewer_activity();
            tokio::time::sleep(Duration::from_millis(10)).await;
            let _ = send_input(
                State(app.clone()),
                UrlPath(id),
                Json(Input {
                    sender: None,
                    text: "a\nb".into(),
                    paste: true,
                    keys: [
                        "esc",
                        "ctrl-c",
                        "shift-left",
                        "shift-tab",
                        "alt-up",
                        "ctrl-right",
                        "enter",
                    ]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                    enter: false,
                    typed: true,
                    force: false,
                }),
            )
            .await
            .unwrap();
            crate::test_wait::timeout(async {
                while !term.lines(1).iter().any(|s| s.contains("DONE")) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), expected);
            assert!(
                term.last_output_at() > before,
                "CLI output must count as activity"
            );
            if bracketed {
                assert!(!term.paused());
                assert!(!app.root.lock().unwrap().run.hibernated);
            }
            term.kill_and_wait().await;
            std::fs::remove_file(path).unwrap();
        }
    }

    async fn terminal() -> Arc<Terminal> {
        terminal_script("printf ready; exec sleep 30").await
    }

    #[tokio::test]
    async fn evidence_captures_agent_shell_and_explicit_step() {
        use crate::evidence::{Content, Request};
        let dir = super::super::test_support::TestDir::new();
        let mut app = super::super::test_support::app();
        Arc::get_mut(&mut app).unwrap().dot = dir.0.clone();
        let mut task = super::super::test_support::task();
        task.add_step("check".into(), None);
        task.steps[0].status = crate::model::StepStatus::InProgress;
        app.store.lock().unwrap().tasks.push(task);
        let agent = terminal_script("printf '\\033[1;31mREADY\\033[0m'; exec sleep 30").await;
        app.terms.lock().unwrap().insert("t1".into(), agent.clone());
        let first = capture_for(
            &app,
            "t1",
            Request {
                terminal: Some("t1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(first.step.as_deref(), Some("1"));
        assert!(
            matches!(first.content, Content::Terminal { plain, vt, .. } if plain.contains("READY") && vt.contains('\x1b'))
        );
        {
            let mut shells = app.shells.lock().unwrap();
            let (view, number) = shells.allocate(ROOT, app.repo.clone());
            shells.live.insert(
                view.id.clone(),
                ShellSession {
                    shell: view,
                    number,
                    term: agent.clone(),
                },
            );
        }
        let second = capture_for(
            &app,
            "t1",
            Request {
                terminal: Some("root.1".into()),
                step: Some("t1.1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(second.step.as_deref(), Some("1"));
        assert_eq!(crate::evidence::list(&app.dot, "t1").unwrap().len(), 2);
        agent.kill_and_wait().await;
    }

    async fn terminal_script(script: &str) -> Arc<Terminal> {
        let term = Terminal::spawn_hosted_shell(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), script.into()],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 50,
                rows: 10,
            },
            |_| {},
        )
        .unwrap();
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term
    }

    #[tokio::test]
    async fn live_and_hibernated_screens_include_retained_history_and_metadata() {
        let app = super::super::test_support::app();
        let term = Terminal::spawn(Spawn {
            program: "/bin/sh",
            args: &["-c".into(), r#"i=0; while [ "$i" -lt 210 ]; do printf 'line %s\r\n' "$i"; i=$((i+1)); done; printf 'END\033[?2004h'; exec sleep 30"#.into()],
            cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 50, rows: 10,
        }, |_| {}).unwrap();
        crate::test_wait::timeout(async {
            while !term.lines(1).iter().any(|s| s == "END") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
        let plain = screen_for(&app, ROOT, 40, 0).unwrap();
        assert_eq!(plain.screen.lines, term.lines(40));
        let text = WaitArgs {
            target: ROOT.into(),
            text: Some(Regex::new("END").unwrap()),
            gone: None,
            idle: false,
            ready: false,
            quiet: 0,
            timeout: 0,
            print: false,
            json: false,
        };
        assert!(text.matches(&plain));
        let gone = WaitArgs {
            text: None,
            gone: Some(Regex::new("line 0$").unwrap()),
            ..text
        };
        assert!(gone.matches(&plain));
        let live = screen_for(&app, ROOT, 1, 200).unwrap();
        assert_eq!(live.screen.lines.len(), 201);
        assert_eq!(live.screen.lines[0], "line 1");
        assert_eq!(live.screen.lines.last().unwrap(), "END");
        let json = serde_json::to_value(&live).unwrap();
        assert_eq!(json["size"]["rows"], 10);
        assert_eq!(json["size"]["cols"], 50);
        assert_eq!(json["cursor"]["row"], 9);
        assert_eq!(json["cursor"]["col"], 3);
        assert_eq!(json["bracketed_paste"], true);
        let snapshot = Snapshot::decode(&term.snapshot().encode()).unwrap();
        app.snapshots.lock().unwrap().insert(ROOT.into(), snapshot);
        app.root.lock().unwrap().run.hibernated = true;
        term.kill_and_wait().await;
        app.terms.lock().unwrap().remove(ROOT);
        let saved = screen_for(&app, ROOT, 1, 200).unwrap();
        assert_eq!(saved.screen.lines, live.screen.lines);
        assert_eq!(saved.status, "hibernated");
        assert!(!saved.screen.bracketed_paste);
        assert!(!saved.screen.modes.bracketed_paste);
        assert!(
            screen_for(&app, "unknown.1", 40, 0)
                .err()
                .unwrap()
                .1
                .contains("unknown.1")
        );
    }

    #[tokio::test]
    async fn list_resolves_agents_shells_and_corrected_status() {
        let app = super::super::test_support::app();
        let agent = terminal().await;
        let shell = terminal().await;
        app.terms.lock().unwrap().insert(ROOT.into(), agent.clone());
        app.agent_states.lock().unwrap().insert(
            ROOT.into(),
            monitor::HookState::new(AgentState::Waiting, now_ms()),
        );
        {
            let mut shells = app.shells.lock().unwrap();
            let (view, number) = shells.allocate(ROOT, app.repo.clone());
            shells.live.insert(
                view.id.clone(),
                ShellSession {
                    shell: view,
                    number,
                    term: shell.clone(),
                },
            );
        }
        let Json(infos) = get_terminals(State(app.clone()), Query(ListQuery::default()))
            .await
            .unwrap();
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].kind, Kind::Agent);
        assert_eq!(infos[0].status, "waiting");
        assert_eq!(infos[0].chat_title, None);
        agent.fixture_output("\x1b]2;\u{280b} Fix lease expiry\x1b\\".as_bytes());
        shell.fixture_output(b"\x1b]0;npm run dev\x07");
        let Json(titled) = get_terminals(State(app.clone()), Query(ListQuery::default()))
            .await
            .unwrap();
        let json = serde_json::to_value(&titled).unwrap();
        assert_eq!(json[0]["chat_title"], "Fix lease expiry");
        assert_eq!(json[0]["title"], "Default", "the task title stays");
        assert_eq!(json[1]["chat_title"], "npm run dev");
        assert_eq!(infos[1].id, "root.1");
        assert_eq!(infos[1].workspace, ROOT);
        assert_eq!(infos[1].size.cols, 50);
        assert_eq!(infos[1].cwd, app.repo);
        assert!(infos[1].quiet_for.is_some());
        assert!(
            resolve(&app, "missing")
                .err()
                .unwrap()
                .1
                .contains("missing")
        );
        agent.kill_and_wait().await;
        shell.kill_and_wait().await;
        assert_eq!(resolve(&app, "root.1").unwrap().info.status, "exited");
    }
}
