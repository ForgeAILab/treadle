//! CLI side: talks to the daemon over HTTP, or — from inside a task worktree —
//! appends to `.treadle/events.jsonl` so it works under any agent sandbox.

use crate::model::*;
use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use tokio_tungstenite::tungstenite::Message;

const BUILD_WARNING: &str = "the project's daemon is from a different Treadle build; restart it from the app or run `treadle serve` again";

fn warn_build(build: Option<&str>) {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if build != Some(crate::build_id::BUILD_ID)
        && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        eprintln!("{BUILD_WARNING}");
    }
}

/// Explains why the server behind `socket` does not answer. A dead marker
/// pid says when and why it stopped, from `run/last-exit.json` when that
/// record names the same pid; a live one keeps the transport error.
fn unreachable(socket: &Path, error: impl std::fmt::Display) -> anyhow::Error {
    let home_run = crate::config::global_config_path()
        .ok()
        .and_then(|path| path.parent().map(|home| home.join("run")));
    let marker = socket
        .parent()
        .map(Path::to_path_buf)
        .into_iter()
        .chain(home_run)
        .find_map(|run| {
            let marker: serde_json::Value =
                serde_json::from_slice(&std::fs::read(run.join("server.json")).ok()?).ok()?;
            if marker["socket"].as_str().map(Path::new) != Some(socket) {
                return None;
            }
            Some((run, marker["pid"].as_u64()? as u32))
        });
    if let Some((_, pid)) = &marker
        && running(*pid)
    {
        return anyhow!("daemon unreachable at {}: {error}", socket.display());
    }
    let stopped = marker.and_then(|(run, pid)| {
        let exit: serde_json::Value =
            serde_json::from_slice(&std::fs::read(run.join("last-exit.json")).ok()?).ok()?;
        if exit["pid"].as_u64() != Some(u64::from(pid)) {
            return None;
        }
        let reason = exit["reason"].as_str()?;
        let reason = if reason.starts_with("lease expired") {
            "lease expired"
        } else {
            reason
        };
        Some(format!(
            "the server stopped at {} ({reason}); start it from the app",
            crate::daemon::log_file::clock(exit["at_ms"].as_u64()?)
        ))
    });
    anyhow!(
        "{}",
        stopped.unwrap_or_else(|| "the server isn't running; start it from the app".into())
    )
}

/// True while `pid` runs; an exited process its parent has not reaped yet
/// (a zombie) still answers `kill(pid, 0)` but is dead.
fn running(pid: u32) -> bool {
    let exists = unsafe { libc::kill(pid as i32, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    #[cfg(target_os = "macos")]
    let zombie = {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let read = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if read == size {
            info.pbi_status == libc::SZOMB
        } else {
            // A zombie has no task, so its process info fails with ESRCH.
            read <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    };
    #[cfg(not(target_os = "macos"))]
    let zombie = false;
    pid > 1 && exists && !zombie
}

pub struct Client {
    base: String,
    http: reqwest::Client,
    socket: PathBuf,
}

#[derive(Debug)]
pub struct HttpError {
    pub status: u16,
    message: String,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HttpError {}

impl Client {
    pub async fn land_part(&self, task: &str, sha: &str, branch: Option<&str>) -> Result<()> {
        let record: serde_json::Value = self
            .post(
                "/api/land-part",
                serde_json::json!({"task":task,"sha":sha,"branch":branch}),
            )
            .await?;
        println!(
            "{}: {} ({})",
            record["branch"].as_str().unwrap_or_default(),
            record["state"].as_str().unwrap_or_default(),
            record["commit"].as_str().unwrap_or_default()
        );
        Ok(())
    }
    pub fn discover() -> Result<Self> {
        let socket = crate::transport::discover_socket(&std::env::current_dir()?)?;
        Ok(Self {
            base: "http://localhost".into(),
            http: reqwest::Client::builder()
                .unix_socket(socket.clone())
                .build()?,
            socket,
        })
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        req: reqwest::RequestBuilder,
    ) -> Result<T> {
        let resp = req
            .header(
                "X-Treadle-Project",
                crate::transport::project_id(
                    &crate::transport::project_repo(&std::env::current_dir()?)
                        .unwrap_or(std::env::current_dir()?),
                ),
            )
            .send()
            .await
            .map_err(|e| unreachable(&self.socket, e))?;
        let status = resp.status();
        let build = resp
            .headers()
            .get("x-treadle-build")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body: serde_json::Value = resp.json().await.unwrap_or(serde_json::Value::Null);
        warn_build(build.as_deref().or_else(|| body["build_id"].as_str()));
        if !status.is_success() {
            return Err(HttpError {
                status: status.as_u16(),
                message: body["error"].as_str().unwrap_or(status.as_str()).into(),
            }
            .into());
        }
        Ok(serde_json::from_value(body)?)
    }

    pub async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.send(self.http.get(format!("{}{path}", self.base)))
            .await
    }

    pub async fn post<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T> {
        self.send(self.http.post(format!("{}{path}", self.base)).json(&body))
            .await
    }

    pub async fn patch<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T> {
        self.send(self.http.patch(format!("{}{path}", self.base)).json(&body))
            .await
    }

    pub async fn delete<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.send(self.http.delete(format!("{}{path}", self.base)))
            .await
    }

    pub async fn archive(&self, apply: bool) -> Result<()> {
        let report: crate::daemon::archive::ArchiveReport = self
            .post("/api/archive", serde_json::json!({"apply":apply}))
            .await?;
        println!(
            "{}: {} settled records",
            if report.apply { "Archived" } else { "Dry run" },
            report.count
        );
        println!(
            "State: {} → {} bytes",
            report.state_before, report.state_after
        );
        println!("Retained files: {} → 0 bytes", report.files_before);
        println!(
            "Archive: {} → {} bytes",
            report.archive_before, report.archive_after
        );
        println!(
            "Affected data: {} → {} bytes (backup excluded)",
            report.before, report.after
        );
        if let Some(backup) = report.backup {
            println!("Backup retained at {}", backup.display());
        }
        Ok(())
    }

    pub fn ws_url(&self, path: &str) -> String {
        format!("{}{path}", self.base.replacen("http", "ws", 1))
    }
}

// ---------- worktree-local event channel ----------

/// The `.treadle` dir of the task worktree containing `start`, if any.
pub fn task_dir(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|d| d.join(".treadle"))
        .find(|d| d.join("task.json").is_file())
}

/// The events file in `dot` that carries `task`'s reports, if this worktree
/// serves it. The worktree's owner (named in task.json) uses `events.jsonl`; an
/// agent sharing the worktree, started here with its own TREADLE_TASK, gets one
/// of its own.
pub fn events_file(dot: &Path, task: Option<&str>) -> Option<String> {
    let owner = marker(dot)
        .ok()
        .map(|m| m.task_id)
        .filter(|id| !id.is_empty() && id != crate::daemon::ROOT);
    let Some(task) = task else {
        return owner.map(|id| events_name(&id, false));
    };
    if owner.as_deref() == Some(task) {
        return Some(events_name(task, false));
    }
    let started_here = task != crate::daemon::ROOT
        && !task.is_empty()
        && std::env::var("TREADLE_TASK").is_ok_and(|t| t == task)
        && std::env::var("TREADLE_WORKTREE").is_ok_and(|w| {
            let here = dot.parent().and_then(|p| p.canonicalize().ok());
            here.is_some() && Path::new(&w).canonicalize().ok() == here
        });
    started_here.then(|| events_name(task, true))
}

pub fn append_event(dot: &Path, file: &str, event: &AgentEvent) -> Result<()> {
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    // One write with O_APPEND keeps concurrent writers' lines whole.
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dot.join(file))?;
    f.write_all(&line)?;
    Ok(())
}

pub async fn submit_review(
    dot: &Path,
    file: &str,
    reviewer: &str,
    verdict: crate::review::Verdict,
    summary: String,
    criteria: Vec<crate::review::Criterion>,
) -> Result<()> {
    use std::io::Read;
    let mut events = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(dot.join(file))?;
    // Serialize verdict submissions, including two arriving before the daemon polls.
    events.lock()?;
    let state_path = marker(dot)?.repo.join(".treadle/state.json");
    let store: Store = serde_json::from_slice(
        &std::fs::read(&state_path).context("read the current review round")?,
    )?;
    let target = store
        .tasks
        .iter()
        .find(|task| task.id == reviewer)
        .and_then(|task| task.review_of.as_deref())
        .ok_or_else(|| anyhow!("review verdicts must be sent from a reviewer task"))?;
    let target_record = store
        .tasks
        .iter()
        .find(|task| task.id == target)
        .ok_or_else(|| anyhow!("no target task {target}"))?;
    let round = crate::review::current_round(target_record, reviewer)?;
    crate::review::validate_criteria(&target_record.acceptance, verdict, &criteria)?;
    if verdict == crate::review::Verdict::Pass {
        let repo = marker(dot)?.repo;
        crate::review::module_scope::validate_findings(
            crate::review::module_scope::for_task(&repo, target_record)
                .await?
                .as_ref(),
            target_record,
            &crate::review::module_scope::allowances(&repo, target_record)?,
            verdict,
            &summary,
        )?;
    }
    let mut bytes = Vec::new();
    events.read_to_end(&mut bytes)?;
    let submitted = bytes.split(|&byte| byte == b'\n').any(|line| {
        matches!(
            serde_json::from_slice::<AgentEvent>(line),
            Ok(AgentEvent::Review { .. })
        )
    });
    if submitted || round.reviewer != reviewer || round.state != crate::review::ReviewState::Running
    {
        bail!(
            "this round already has a verdict; ask the manager to start a new round (POST /api/tasks/{target}/review)"
        );
    }
    let mut line = serde_json::to_vec(&AgentEvent::Review {
        verdict,
        summary,
        criteria,
    })?;
    line.push(b'\n');
    events.write_all(&line)?;
    Ok(())
}

pub fn marker(dot: &Path) -> Result<TaskMarker> {
    Ok(serde_json::from_slice(&std::fs::read(
        dot.join("task.json"),
    )?)?)
}

/// `treadle hook claude`: map Claude Code hook events onto agent state. Never fails loudly.
/// Claude sends Notification both when it needs the human (a permission prompt,
/// a question) and as a reminder after a minute at an idle prompt. Only the
/// first means waiting.
fn notification_state(v: &serde_json::Value) -> Option<AgentState> {
    let idle = match v["notification_type"].as_str() {
        Some(kind) => kind == "idle_prompt",
        None => v["message"]
            .as_str()
            .is_some_and(|m| m.contains("waiting for your input")),
    };
    Some(if idle {
        AgentState::Idle
    } else {
        AgentState::Waiting
    })
}

pub fn claude_hook() -> Result<()> {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)?;
    let v: serde_json::Value = serde_json::from_str(&input).unwrap_or_default();
    let cwd = v["cwd"]
        .as_str()
        .map(PathBuf::from)
        .or_else(|| std::env::var("TREADLE_WORKTREE").ok().map(PathBuf::from))
        .unwrap_or(std::env::current_dir()?);
    let Some(dot) = task_dir(&cwd) else {
        return Ok(());
    };
    let task = std::env::var("TREADLE_TASK").ok();
    let file = events_file(&dot, task.as_deref()).unwrap_or_else(|| events_name("", false));
    report_claude_hook(&dot, &file, &v)
}

/// Appends what one Claude hook call reports to `file` in `dot`.
pub(crate) fn report_claude_hook(dot: &Path, file: &str, v: &serde_json::Value) -> Result<()> {
    let event = v["hook_event_name"].as_str().unwrap_or_default();
    let state = match event {
        "UserPromptSubmit" | "PostToolUse" => Some(AgentState::Working),
        "Notification" => notification_state(v),
        "Stop" => Some(AgentState::Idle),
        _ => None,
    };
    // A turn that ends means no compaction is running, even if its
    // SessionStart never came. The daemon ignores an end with none open.
    let compacting = match event {
        "PreCompact" => Some(true),
        "SessionStart" if v["source"] == "compact" => Some(false),
        "Stop" | "Notification" if state == Some(AgentState::Idle) => Some(false),
        _ => None,
    };
    if let Some(active) = compacting {
        append_event(dot, file, &AgentEvent::Compaction { active })?;
    }
    if let Some(state) = state {
        append_event(
            dot,
            file,
            &AgentEvent::AgentState {
                state,
                source: format!("claude:{event}"),
            },
        )?;
    }
    Ok(())
}

// ---------- rendering ----------

fn phase_mark(task: &TaskView) -> &'static str {
    task.workspace_status.glyph()
}

pub fn phase_word(task: &TaskView) -> String {
    task.workspace_status.name.clone()
}

pub fn print_state(state: &StateView, all: bool, long: bool) {
    print!("{}", state_text(state, all, long));
}

fn status_name(task: &TaskView) -> &str {
    if task.id == "root" {
        "Default"
    } else {
        crate::task_name::display(task.label.as_deref(), task.branch.as_deref(), &task.title)
    }
}

pub fn status_task_text(task: &TaskView, long: bool) -> String {
    let mut text = format!("{}  {}  {}\n", task.id, status_name(task), phase_word(task));
    if task.dispatched_at.is_none()
        && task.starting_reason.is_none()
        && let Some(detail) = task.input_state.detail()
    {
        writeln!(text, "  {detail}").unwrap();
    }
    write_agents(&mut text, task, "  ");
    write_reply_needs(&mut text, task, "  ");
    write_context(&mut text, task, "  ");
    if long {
        writeln!(text, "  {}", task.title).unwrap();
    }
    text
}

pub fn task_text(task: &TaskView) -> String {
    let mut text = format!(
        "{}: {}\nStatus: {}\nDetail: {}\nModule: {}\n",
        task.id,
        task.title,
        phase_word(task),
        if task.dispatched_at.is_none() && task.starting_reason.is_none() {
            task.input_state
                .detail()
                .unwrap_or_else(|| task.workspace_status.detail.clone())
        } else {
            task.workspace_status.detail.clone()
        },
        task.module
    );
    write_agents(&mut text, task, "Agent: ");
    for context in &task.workspace_status.context {
        writeln!(text, "Context: {}", context.full).unwrap();
        for detail in context.detail.lines().skip(1) {
            writeln!(text, "  {detail}").unwrap();
        }
    }
    if let Some(scope) = &task.module_scope {
        writeln!(text, "{}", scope.summary).unwrap();
    }
    if let Some(spec) = task.spec.as_ref().or(task.spec_file.as_ref()) {
        writeln!(text, "Spec: {}", spec.display()).unwrap();
    }
    if let Some(profile) = &task.profile {
        writeln!(text, "Profile: {profile}").unwrap();
    }
    if let Some(lead) = &task.lead {
        writeln!(text, "Lead: {lead}").unwrap();
    }
    if let Some(branch) = &task.branch {
        writeln!(text, "Branch: {branch}").unwrap();
    }
    if let Some(worktree) = &task.worktree {
        writeln!(text, "Worktree: {}", worktree.display()).unwrap();
    }
    if !task.prompt.is_empty() {
        writeln!(text, "\n{}", task.prompt).unwrap();
    }
    text.push_str("\nSteps:\n");
    for step in &task.steps {
        let status = match step.status {
            StepStatus::Pending => "pending",
            StepStatus::InProgress => "in_progress",
            StepStatus::Done => "done",
        };
        writeln!(text, "{}. [{}] {}", step.id, status, step.title).unwrap();
        for (label, value) in [
            ("Summary", &step.summary),
            ("Verified", &step.verification),
            ("Note", &step.note),
        ] {
            if let Some(value) = value {
                writeln!(text, "   {label}: {value}").unwrap();
            }
        }
    }
    text.push_str("\nAcceptance:\n");
    for ac in &task.acceptance {
        let status =
            ac.ruling.as_ref().map_or(
                "unreviewed",
                |ruling| if ruling.pass { "pass" } else { "fail" },
            );
        writeln!(text, "{} [{}]: {}", ac.id, status, ac.text).unwrap();
        if let Some(note) = ac.ruling.as_ref().and_then(|ruling| ruling.note.as_ref()) {
            writeln!(text, "  {note}").unwrap();
        }
    }
    if let Some(review) = &task.review {
        if let Some(words) = review.pin_words() {
            writeln!(text, "\nreview: {words}").unwrap();
        }
        writeln!(text, "\nReview by {}:", review.reviewer).unwrap();
        if let Some(summary) = &review.summary {
            writeln!(text, "{summary}").unwrap();
        }
    }
    text
}

fn write_agents(text: &mut String, task: &TaskView, prefix: &str) {
    for agent in &task.workspace_status.agents {
        writeln!(text, "{prefix}{} · {}", agent.who, agent.now).unwrap();
    }
}

fn write_context(text: &mut String, task: &TaskView, prefix: &str) {
    for context in &task.workspace_status.context {
        writeln!(text, "{prefix}{}", context.summary).unwrap();
    }
}

fn write_reply_needs(text: &mut String, task: &TaskView, prefix: &str) {
    use crate::workspace_status::Need;
    let mut shown = HashSet::new();
    for need in task
        .workspace_status
        .agents
        .iter()
        .filter_map(|agent| agent.needs.as_ref())
        .chain(task.workspace_status.needs.as_ref())
    {
        if let Need::Reply { prompt } = need
            && shown.insert(prompt)
        {
            for line in prompt.lines() {
                writeln!(text, "{prefix}{line}").unwrap();
            }
        }
    }
}

fn state_text(state: &StateView, all: bool, long: bool) -> String {
    let mut text = String::new();
    for error in &state.config_errors {
        writeln!(text, "Config error: {error}").unwrap();
    }
    let root = &state.root;
    if root.has_terminal && root.exit_code.is_none() {
        let agent = root
            .agent
            .map(crate::agents::agent_name)
            .unwrap_or_default();
        writeln!(
            text,
            "{} Default  {agent} {}",
            phase_mark(root),
            phase_word(root)
        )
        .unwrap();
        write_reply_needs(&mut text, root, "  ");
        write_context(&mut text, root, "  ");
    }
    writeln!(text, "{}", state.name).unwrap();
    fn walk(
        text: &mut String,
        state: &StateView,
        parent: Option<&str>,
        depth: usize,
        all: bool,
        long: bool,
    ) {
        for m in state
            .modules
            .iter()
            .filter(|m| m.parent.as_deref() == parent)
        {
            let pad = "  ".repeat(depth + 1);
            writeln!(text, "{pad}{}", m.title).unwrap();
            for id in &m.task_ids {
                let Some(t) = state.tasks.iter().find(|t| &t.id == id) else {
                    continue;
                };
                if t.review_of.is_some() || (!all && t.settled) {
                    continue;
                }
                let mut agent = t.agent.map(crate::agents::agent_name).unwrap_or_default();
                if let Some(profile) = &t.profile {
                    agent = format!("{agent} [{profile}; {:?}]", t.approval);
                }
                let diff = t
                    .diff
                    .map(|d| format!("  +{} −{}", d.insertions, d.deletions))
                    .unwrap_or_default();
                writeln!(
                    text,
                    "{pad}  {} {} {}  {}/{}  {agent} {}{diff}",
                    phase_mark(t),
                    t.id,
                    status_name(t),
                    t.progress.done,
                    t.progress.total,
                    phase_word(t)
                )
                .unwrap();
                if long {
                    writeln!(text, "{pad}      {}", t.title).unwrap();
                }
                if let Some(reason) = &t.starting_reason {
                    writeln!(text, "{pad}      {reason}").unwrap();
                }
                for warning in &t.warnings {
                    writeln!(text, "{pad}      warning: {warning}").unwrap();
                }
                if let Some(error) = &t.setup_error {
                    writeln!(text, "{pad}      {error}").unwrap();
                }
                if let Some(step) = t.steps.iter().find(|s| s.status == StepStatus::InProgress) {
                    writeln!(text, "{pad}      → {}. {}", step.id, step.title).unwrap();
                }
                write_agents(text, t, &format!("{pad}      "));
                write_reply_needs(text, t, &format!("{pad}      "));
                write_context(text, t, &format!("{pad}      "));
            }
            walk(text, state, Some(&m.id), depth + 1, all, long);
        }
    }
    walk(&mut text, state, None, 0, all, long);
    text
}

// ---------- attach ----------

/// Raw passthrough to a task's PTY. Ctrl-] detaches.
pub async fn attach(client: &Client, task: &str) -> Result<()> {
    let stream = tokio::net::UnixStream::connect(&client.socket).await?;
    let (ws, response) = tokio_tungstenite::client_async(
        {
            use tokio_tungstenite::tungstenite::client::IntoClientRequest;
            let mut request = client
                .ws_url(&format!("/api/tasks/{task}/term"))
                .into_client_request()?;
            request.headers_mut().insert(
                "X-Treadle-Project",
                crate::transport::project_id(&crate::transport::project_repo(
                    &std::env::current_dir()?,
                )?)
                .parse()?,
            );
            request
        },
        stream,
    )
    .await
    .with_context(|| format!("attach to {task}"))?;
    warn_build(
        response
            .headers()
            .get("x-treadle-build")
            .and_then(|value| value.to_str().ok()),
    );
    let (mut sink, mut stream) = ws.split();
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 36));
    sink.send(Message::Text(
        serde_json::json!({"type":"resize","cols":cols,"rows":rows})
            .to_string()
            .into(),
    ))
    .await?;

    crossterm::terminal::enable_raw_mode()?;
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 4096];
        while let Ok(n) = std::io::Read::read(&mut stdin, &mut buf) {
            if n == 0 || in_tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let mut size = (cols, rows);
    let mut resize_tick = tokio::time::interval(std::time::Duration::from_millis(500));
    let result: Result<()> = async {
        loop {
            tokio::select! {
                msg = stream.next() => match msg {
                    Some(Ok(Message::Binary(bytes))) => {
                        let mut out = std::io::stdout();
                        out.write_all(&bytes)?;
                        out.flush()?;
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Err(e)) => return Err(e.into()),
                    Some(Ok(_)) => {}
                },
                Some(bytes) = in_rx.recv() => {
                    if bytes.contains(&0x1d) {
                        return Ok(());
                    }
                    let data = String::from_utf8_lossy(&bytes).into_owned();
                    sink.send(Message::Text(serde_json::json!({"type":"input","data":data}).to_string().into())).await?;
                }
                _ = resize_tick.tick() => {
                    let now = crossterm::terminal::size().unwrap_or(size);
                    if now != size {
                        size = now;
                        sink.send(Message::Text(serde_json::json!({"type":"resize","cols":now.0,"rows":now.1}).to_string().into())).await?;
                    }
                }
            }
        }
    }
    .await;
    crossterm::terminal::disable_raw_mode()?;
    println!("\r\n[treadle: detached from {task}]");
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn collision_status_uses_short_paths_and_show_keeps_full_repo_relative_paths() {
        use crate::workspace_status::{
            CollisionFact, CollisionPlace, CollisionRisk, Gate, MergeStatus, Overlays, WaitAction,
            Work,
        };
        let mut state = status_fixture();
        state.tasks[0].workspace_status = crate::workspace_status::display(
            Gate::Work,
            &Work {
                key: "working".into(),
                ..Default::default()
            },
            &Overlays {
                collisions: vec![CollisionFact {
                    peer: "t247".into(),
                    title: "Peer feature".into(),
                    locations: vec![CollisionPlace {
                        path: "src/daemon/views.rs".into(),
                        function: Some("live_status_at".into()),
                        line: 251,
                        summary: "Adds a pending-question check".into(),
                        risk: CollisionRisk::MergeTree,
                    }],
                    primary: None,
                    paths: vec!["src/daemon/views.rs".into()],
                    risk: CollisionRisk::MergeTree,
                    problem: None,
                    branch: "treadle/peer".into(),
                    head: "abcdef0".into(),
                    dirty: true,
                    wait: Some(WaitAction {
                        cancel: false,
                        task: "t1".into(),
                        after: "t247".into(),
                        enabled: true,
                        reason: None,
                    }),
                }],
                ..Default::default()
            },
            &MergeStatus::default(),
        );
        let compact = status_task_text(&state.tasks[0], false);
        assert!(
            compact.contains("Overlaps Peer feature in live_status_at (views.rs) · Will conflict")
        );
        assert!(!compact.contains("src/daemon/views.rs"));
        let board = state_text(&state, false, false);
        assert!(board.contains("live_status_at (views.rs)"));
        assert!(!board.contains("src/daemon/views.rs"));
        let show = task_text(&state.tasks[0]);
        assert!(show.contains("Status: Working"));
        assert!(show.contains(
            "Context: Overlaps Peer feature in live_status_at (src/daemon/views.rs) · Will conflict"
        ));
        assert!(!show.contains("Wait:"));
        assert_eq!(state.tasks[0].workspace_status.name, "Working");
    }

    #[test]
    fn status_output_uses_every_canonical_name_and_glyph_despite_finished_steps() {
        let mut state = status_fixture();
        for definition in crate::workspace_status::DEFINITIONS {
            state.tasks[0].workspace_status =
                crate::workspace_status::WorkspaceStatus::new(definition.key);
            assert_eq!(phase_word(&state.tasks[0]), definition.name);
            assert_eq!(phase_mark(&state.tasks[0]), definition.glyph);
            assert!(task_text(&state.tasks[0]).contains(definition.name));
            assert!(state_text(&state, true, false).contains(definition.name));
        }
    }

    #[test]
    fn show_prints_the_pinned_review_and_old_reviews_print_no_pin() {
        let mut state = status_fixture();
        let review = |extra: serde_json::Value| {
            let mut value = json!({"reviewer":"r1","state":"passed","summary":"Looks right","at_steps":2,"requested_at":10,"finished_at":20});
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<crate::review::Review>(value).unwrap()
        };
        state.tasks[0].review = Some(review(json!({})));
        let old = task_text(&state.tasks[0]);
        assert!(!old.contains("review: "));
        assert!(old.contains("Review by r1:\nLooks right"));
        state.tasks[0].review = Some(review(json!({"head":"3f2a91c"})));
        assert!(task_text(&state.tasks[0]).contains("\nreview: passed at 3f2a91c\n"));
        state.tasks[0].review = Some(review(
            json!({"head":"3f2a91c","moved_to":"fdd1441","stale":true}),
        ));
        assert!(
            task_text(&state.tasks[0])
                .contains("\nreview: passed at 3f2a91c, stale (branch is at fdd1441)\n")
        );
    }

    #[test]
    fn human_review_status_is_separate_from_the_completed_run() {
        let mut state = status_fixture();
        let task = &mut state.tasks[0];
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new("awaiting_you");
        task.phase = "awaiting_you".into();
        assert_eq!(task.status, TaskStatus::Done);
        assert_eq!(phase_word(task), "Awaiting your review");
        assert_eq!(phase_mark(task), "◐");
        assert!(!task_text(task).contains("Run status:"));
        assert!(state_text(&state, false, false).contains("Awaiting your review"));
    }

    fn status_fixture() -> StateView {
        let target: TaskView = serde_json::from_value(json!({
            "id": "t1", "title": "Feature", "module": "ui", "prompt": "",
            "agent": "codex", "steps": [], "status": "done",
            "progress": {"done": 2, "total": 2}, "created_at": 1,
            "last_lines": [], "has_terminal": false
        }))
        .unwrap();
        let mut reviewer = target.clone();
        reviewer.id = "r1".into();
        reviewer.title = "Review: Feature".into();
        reviewer.review_of = Some("t1".into());
        reviewer.agent = Some(Agent::Claude);
        let mut root = target.clone();
        root.id = "root".into();
        StateView {
            archive_bad_rows: 0,
            checks: Default::default(),
            agents: Vec::new(),
            memory: Vec::new(),
            run_command: None,
            open_files: vec![],
            config_errors: Vec::new(),
            permission_required_at: 0,
            cua_captures: vec![],
            cua_points: vec![],
            capture_backend: None,
            build_id: Some(crate::build_id::BUILD_ID.into()),
            server_busy_agents: None,
            git: true,
            has_commits: true,
            totals: Totals::default(),
            disk_free_bytes: None,
            repo: "/repo".into(),
            name: "Product".into(),
            progress: Progress { done: 2, total: 2 },
            modules: vec![ModuleView {
                id: "ui".into(),
                kind: None,
                title: "UI".into(),
                parent: None,
                path: None,
                status: None,
                progress: Progress { done: 2, total: 2 },
                task_ids: vec!["r1".into(), "t1".into()],
            }],
            tasks: vec![target, reviewer],
            root,
        }
    }

    #[test]
    fn status_uses_daemon_agent_lines_without_a_second_review_verdict() {
        let mut state = status_fixture();
        state.tasks[0].workspace_status.agents = vec![crate::workspace_status::AgentStatus {
            task: "t1".into(),
            who: "codex".into(),
            now: "Working · step 2".into(),
            needs: None,
            colour: crate::workspace_status::ColourRole::Accent,
            status: crate::workspace_status::WorkspaceStatus::new("working"),
        }];
        for verdict in [
            crate::review::ReviewState::Running,
            crate::review::ReviewState::Passed,
            crate::review::ReviewState::Changes,
            crate::review::ReviewState::Failed,
        ] {
            state.tasks[0].review = Some(crate::review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "r1".into(),
                state: verdict,
                summary: Some("Old summary".into()),
                at_steps: 2,
                requested_at: 10,
                finished_at: Some(20),
                pin: Default::default(),
            });
            let before = serde_json::to_value(&state).unwrap();
            let output = state_text(&state, false, false);
            assert!(output.contains("codex · Working · step 2"));
            assert!(!output.contains("↳ review"));
            assert!(!output.contains("Review: Feature"));
            assert_eq!(serde_json::to_value(&state).unwrap(), before);
        }
    }

    #[test]
    fn status_hides_only_settled_tasks_and_keeps_task_counts_and_empty_modules() {
        let mut state = status_fixture();
        state.tasks[0].settled = true;
        state.tasks[0].review = Some(crate::review::Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "r1".into(),
            state: crate::review::ReviewState::Passed,
            summary: Some("Passed".into()),
            at_steps: 2,
            requested_at: 10,
            finished_at: Some(20),
            pin: Default::default(),
        });
        let mut open = state.tasks[0].clone();
        open.id = "t2".into();
        open.title = "Complete but not settled".into();
        open.settled = false;
        open.review = None;
        state.tasks.push(open);
        state.modules[0].task_ids.push("t2".into());
        state.modules[0].progress = Progress { done: 4, total: 4 };
        state.progress = Progress { done: 4, total: 4 };
        let mut empty = state.modules[0].clone();
        empty.id = "empty".into();
        empty.title = "Empty module".into();
        empty.parent = Some("ui".into());
        empty.task_ids.clear();
        empty.progress = Progress::default();
        state.modules.push(empty);
        let snapshot = serde_json::to_value(&state).unwrap();
        let output = state_text(&state, false, false);
        assert!(!output.contains("t1 Feature"));
        assert!(!output.contains("↳ review"));
        assert!(output.contains("t2 Complete but not settled"));
        assert!(output.contains("Empty module"));
        assert!(!output.contains("4/4"));
        assert!(output.lines().any(|line| line == "Product"));
        assert!(output.lines().any(|line| line == "  UI"));
        assert!(output.lines().any(|line| line == "    Empty module"));
        assert!(
            output
                .lines()
                .any(|line| line.contains("t2 ") && line.contains("2/2"))
        );
        let all = state_text(&state, true, false);
        assert!(all.contains("t1 Feature"));
        assert!(all.contains("t2 Complete but not settled"));
        assert!(!all.contains("↳ review"));
        assert!(!all.contains("Review: Feature"));
        assert_eq!(serde_json::to_value(&state).unwrap(), snapshot);
    }

    #[test]
    fn only_a_real_prompt_counts_as_waiting() {
        let state = |v| notification_state(&v);
        assert_eq!(
            state(
                json!({"notification_type": "idle_prompt", "message": "Claude is waiting for your input"})
            ),
            Some(AgentState::Idle)
        );
        assert_eq!(
            state(
                json!({"notification_type": "permission_prompt", "message": "Claude needs your permission to use Bash"})
            ),
            Some(AgentState::Waiting)
        );
        // Older Claude versions send only the message.
        assert_eq!(
            state(json!({"message": "Claude is waiting for your input"})),
            Some(AgentState::Idle)
        );
        assert_eq!(
            state(json!({"message": "Claude needs your permission to use Bash"})),
            Some(AgentState::Waiting)
        );
    }
}
