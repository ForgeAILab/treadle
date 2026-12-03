use crate::{client::Client, git, model::now_ms};
use anyhow::{Context, Result, ensure};
use clap::Args;
use ignore::overrides::OverrideBuilder;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub auto: Auto,
    pub check: Option<Checks>,
    pub check_timeout: u64,
    pub resolve_timeout: u64,
    /// The top-level `agent_env` lists, copied in when the configuration loads, so a
    /// check builds its environment with them.
    #[serde(skip)]
    pub agent_env: crate::config::AgentEnv,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auto: Auto::Off,
            check: None,
            check_timeout: 1800,
            resolve_timeout: 600,
            agent_env: Default::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Auto {
    #[default]
    Off,
    Land,
    LandAndSettle,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Checks {
    Command(String),
    Scoped(Vec<Entry>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub paths: Vec<String>,
    pub run: String,
    /// The worker's fast loop for this entry; never a landing proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused: Option<String>,
}

impl Entry {
    /// Names the entry by its first path pattern, or its command when it has none.
    pub fn label(&self) -> &str {
        self.paths.first().unwrap_or(&self.run)
    }

    pub fn command(&self, focused: bool) -> &str {
        match &self.focused {
            Some(command) if focused => command,
            _ => &self.run,
        }
    }
}

/// The configured entries a change selects.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub total: usize,
    pub entries: Vec<Entry>,
}

impl Selection {
    pub fn commands(&self, focused: bool) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.command(focused).to_owned())
            .collect()
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.check_timeout > 0,
            "Check timeout must be at least one second"
        );
        match &self.check {
            Some(Checks::Command(command)) => {
                ensure!(!command.trim().is_empty(), "Check command is empty")
            }
            Some(Checks::Scoped(entries)) => {
                for (i, entry) in entries.iter().enumerate() {
                    ensure!(
                        !entry.run.trim().is_empty(),
                        "Check {}: command is empty",
                        i + 1
                    );
                    ensure!(
                        entry
                            .focused
                            .as_ref()
                            .is_none_or(|command| !command.trim().is_empty()),
                        "Check {}: focused command is empty",
                        i + 1
                    );
                    ensure!(
                        !entry.paths.is_empty()
                            && entry.paths.iter().all(|path| !path.trim().is_empty()),
                        "Check {}: add a path pattern",
                        i + 1
                    );
                    let mut builder = OverrideBuilder::new(".");
                    for pattern in &entry.paths {
                        builder.add(pattern)?;
                    }
                    builder.build()?;
                }
            }
            None => {}
        }
        Ok(())
    }
    pub fn select(&self, paths: &[&str], all: bool) -> Result<Vec<String>> {
        Ok(self.matched(paths, all)?.commands(false))
    }

    /// The entries whose path patterns match `paths`; a single command always applies.
    pub fn matched(&self, paths: &[&str], all: bool) -> Result<Selection> {
        let entries = match &self.check {
            None => return Ok(Selection::default()),
            Some(Checks::Command(command)) => {
                return Ok(Selection {
                    total: 1,
                    entries: vec![Entry {
                        paths: Vec::new(),
                        run: command.clone(),
                        focused: None,
                    }],
                });
            }
            Some(Checks::Scoped(entries)) => entries,
        };
        let mut selected = Vec::new();
        for entry in entries {
            let mut builder = OverrideBuilder::new(".");
            for glob in &entry.paths {
                builder.add(glob)?;
            }
            let matcher = builder.build()?;
            if all
                || paths
                    .iter()
                    .any(|path| matcher.matched(path, false).is_whitelist())
            {
                selected.push(entry.clone());
            }
        }
        Ok(Selection {
            total: entries.len(),
            entries: selected,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    #[serde(default)]
    pub stopped: bool,
    pub command: String,
    pub passed: bool,
    pub at: u64,
    pub tail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckReport {
    pub tree: String,
    pub reusable: bool,
    pub result: String,
    pub entries: Vec<CheckResult>,
    pub log: String,
}

impl CheckReport {
    pub fn passed(&self) -> bool {
        self.entries.iter().all(|entry| entry.passed)
    }
}

pub fn proof(reports: &[CheckReport], tree: &str, commands: &[String]) -> Option<CheckReport> {
    let mut proof: Option<CheckReport> = None;
    for command in commands {
        let (report, entry) = reports
            .iter()
            .rev()
            .filter(|report| report.reusable && report.tree == tree)
            .find_map(|report| {
                report
                    .entries
                    .iter()
                    .rev()
                    .find(|entry| &entry.command == command)
                    .map(|entry| (report, entry))
            })?;
        if !entry.passed {
            return None;
        }
        let proof = proof.get_or_insert_with(|| CheckReport {
            entries: Vec::new(),
            result: "passed".into(),
            ..report.clone()
        });
        proof.entries.push(entry.clone());
    }
    proof
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Queued,
    Running,
    Conflicts,
    CheckFailed,
    Merged,
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Conflicts => "conflicts",
            Self::CheckFailed => "check_failed",
            Self::Merged => "merged",
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_failure: Option<MainFailure>,
    /// What main's baseline check found for this item's failure: a stop at a
    /// failing main, a main that fails differently, or a check checkout whose
    /// preparation failed. It is the text of the need the item raises.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_note: Option<String>,
    pub automatic: bool,
    pub auto_stopped: bool,
    pub queued: bool,
    pub ready_at: Option<u64>,
    pub position: Option<usize>,
    pub blockers: Vec<String>,
    /// When the worker last changed `blockers` or `reason`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blockers_at: Option<u64>,
    /// The Default checkout's dirty file list last told to the Default agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_told: Option<String>,
    pub reason: Option<String>,
    pub cancel_requested: bool,
    pub held: bool,
    pub held_for_step: Option<String>,
    pub changed_files: Vec<String>,
    pub resolution_started_at: Option<u64>,
    pub fallback_used: bool,
    pub resolve_message: Option<String>,
    pub resolve_brief: Option<String>,
    pub resolver_retry_at: u64,
    pub state: State,
    pub stage: String,
    pub error: Option<String>,
    pub log: Option<String>,
    pub commit: Option<String>,
    pub at: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Round>,
    pub messages: Vec<String>,
    pub attempt: u64,
    pub resolve_step: Option<String>,
    pub resolve_bases: Vec<String>,
    pub resolve_at: Option<u64>,
    pub resolver: Option<String>,
    pub resolution_failures: u32,
    /// The queue place a repair step the queue added took this item out of;
    /// the item rejoins there when that step's checks pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requeue: Option<Requeue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Round {
    pub commit: String,
    pub at: Option<u64>,
    pub log: Option<String>,
    pub attempt: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Requeue {
    pub at: usize,
    pub when_ready: bool,
    pub settle: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MainFailure {
    pub commit: String,
    pub command: String,
    pub log: String,
    pub task_tree: String,
}

#[derive(Args)]
pub struct CheckArgs {
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub list: bool,
    /// Run each matched entry's `focused` command (or `run` without one); never a landing proof.
    #[arg(long)]
    pub focused: bool,
}

#[derive(Args)]
pub struct MergeArgs {
    pub tasks: Vec<String>,
    #[arg(long)]
    /// Keep the workspace after landing instead of settling it.
    pub keep: bool,
    #[arg(long)]
    pub status: bool,
    #[arg(long, requires = "status")]
    pub json: bool,
    #[arg(long)]
    pub when_ready: bool,
    #[arg(long, conflicts_with_all = ["tasks", "status", "keep", "when_ready"])]
    pub cancel: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
pub struct CheckRequest {
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub list: bool,
    #[serde(default)]
    pub focused: bool,
}

#[derive(Deserialize, Serialize)]
pub struct CheckResponse {
    pub commands: Vec<String>,
    pub report: Option<CheckReport>,
    /// False when the project has no `merge.check`.
    #[serde(default = "configured")]
    pub configured: bool,
    /// Configured entries, matched or not.
    #[serde(default)]
    pub total: usize,
    /// The matched entries, by their first path pattern or command.
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub first_changed: Option<String>,
    #[serde(default)]
    pub changed_count: usize,
    /// A listed full check whose committed tree already passed.
    #[serde(default)]
    pub reused: Option<Reused>,
    /// A listed full check repeats one from the last 10 minutes on another tree.
    #[serde(default)]
    pub repeat: bool,
    /// A newer request for the same task took this waiting request's place.
    #[serde(default)]
    pub replaced: bool,
}

fn configured() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Reused {
    pub at: u64,
    pub tree: String,
}

/// A full check within this long of the last one, on another tree, suggests `--focused`.
pub const REPEAT_WINDOW_MS: u64 = 10 * 60 * 1000;

pub const NO_CHECKS: &str = "No merge checks are configured for this project; nothing ran. Add merge.check to .treadle/config.json.";

pub const REPLACED: &str =
    "Replaced by a newer treadle check. This is not a failure; the newer check reports the result.";

/// The exit status of a check that a newer request for the same task replaced.
pub const REPLACED_EXIT: i32 = 3;

pub const FOCUSED_HINT: &str = "You ran the full check on another tree less than 10 minutes ago; use treadle check --focused for the inner loop and the full treadle check once, at the last step.";

pub fn dispatch_warning(task: &str) -> String {
    format!(
        "warning: No merge checks are configured for this project, but {task}'s spec mentions treadle check. Add merge.check to .treadle/config.json."
    )
}

/// `Running 1 of 3 checks: src/** (src/merge.rs and 2 more changed)`.
pub fn selection_line(response: &CheckResponse, all: bool, listing: bool) -> String {
    let mut line = format!(
        "{} {} of {} check{}",
        if listing { "Would run" } else { "Running" },
        response.labels.len(),
        response.total,
        if response.total == 1 { "" } else { "s" }
    );
    if !response.labels.is_empty() {
        line.push_str(": ");
        line.push_str(&response.labels.join(", "));
    }
    let reason = if all {
        "--all".to_owned()
    } else {
        match (&response.first_changed, response.changed_count) {
            (None, _) | (_, 0) => "nothing changed".to_owned(),
            (Some(first), 1) => format!("{first} changed"),
            (Some(first), count) => format!("{first} and {} more changed", count - 1),
        }
    };
    format!("{line} ({reason})")
}

fn age(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

pub fn reused_line(reused: &Reused, now: u64) -> String {
    format!(
        "reused pass from {} (tree {})",
        age(now.saturating_sub(reused.at)),
        &reused.tree[..reused.tree.len().min(7)]
    )
}

pub async fn check_cli(client: &Client, args: CheckArgs) -> Result<()> {
    let id = args
        .task
        .or_else(|| std::env::var("TREADLE_TASK").ok())
        .or_else(|| {
            crate::client::task_dir(&std::env::current_dir().ok()?)
                .and_then(|dot| crate::client::marker(&dot).ok())
                .map(|marker| marker.task_id)
        })
        .ok_or_else(|| anyhow::anyhow!("pass --task <id> or run inside a task worktree"))?;
    let path = format!("/api/tasks/{id}/check");
    let request = |list| {
        serde_json::to_value(CheckRequest {
            all: args.all,
            list,
            focused: args.focused,
        })
    };
    // Listing first says what will run, or that nothing needs to, before any wait.
    let listed = client.post::<CheckResponse>(&path, request(true)?).await?;
    if !listed.configured {
        println!("{NO_CHECKS}");
        return Ok(());
    }
    if args.list {
        println!("{}", selection_line(&listed, args.all, true));
        for command in listed.commands {
            println!("{command}");
        }
        return Ok(());
    }
    if let Some(reused) = &listed.reused {
        println!("{}", reused_line(reused, now_ms()));
        return Ok(());
    }
    println!("{}", selection_line(&listed, args.all, false));
    if listed.repeat {
        println!("{FOCUSED_HINT}");
    }
    let response = crate::check_slots::with_progress(
        &id,
        false,
        client.post::<CheckResponse>(&path, request(false)?),
    )
    .await?;
    if response.replaced {
        println!("{REPLACED}");
        use std::io::Write;
        let _ = std::io::stdout().flush();
        std::process::exit(REPLACED_EXIT);
    }
    // A pass recorded while this request waited for its slot.
    if let Some(reused) = &response.reused {
        println!("{}", reused_line(reused, now_ms()));
        return Ok(());
    }
    if let Some(report) = response.report {
        for entry in &report.entries {
            println!(
                "{}: {}",
                if entry.passed { "pass" } else { "fail" },
                entry.command
            );
            if !entry.passed {
                println!("{}", entry.tail);
            }
        }
        println!("{} (log: {})", report.result, report.log);
        if args.focused {
            println!("focused (not a landing proof)");
        } else if !report.reusable {
            println!(
                "working tree changed or is uncommitted; this result cannot be reused for landing"
            );
        }
        ensure!(report.passed(), "checks failed");
    }
    Ok(())
}

pub async fn tree(path: &Path) -> Result<String> {
    git::run_git(path, &["rev-parse", "HEAD^{tree}"]).await
}

pub async fn commands(path: &Path, base: &str, config: &Config, all: bool) -> Result<Vec<String>> {
    let paths = changed_files(path, base).await?;
    config.select(&paths.iter().map(String::as_str).collect::<Vec<_>>(), all)
}

/// Repo-relative paths changed in `base...HEAD`.
pub async fn changed_files(path: &Path, base: &str) -> Result<Vec<String>> {
    let paths = git::run_git(
        path,
        &["diff", "--name-only", "-z", &format!("{base}...HEAD")],
    )
    .await?;
    Ok(paths
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Who asked for a check, as `TREADLE_CHECK_KIND` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Worker,
    Merge,
    Main,
}

impl ChangeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Merge => "merge",
            Self::Main => "main",
        }
    }
}

impl From<crate::workspace_status::CheckKind> for ChangeKind {
    fn from(kind: crate::workspace_status::CheckKind) -> Self {
        match kind {
            crate::workspace_status::CheckKind::Worker => Self::Worker,
            crate::workspace_status::CheckKind::Train
            | crate::workspace_status::CheckKind::Landing => Self::Merge,
        }
    }
}

/// The change a check measures, passed to its commands through the environment.
#[derive(Clone, Debug)]
pub struct CheckContext {
    pub kind: ChangeKind,
    /// Merge-base sha the change is measured against.
    pub base: String,
    pub files: Vec<String>,
}

impl CheckContext {
    /// The change from `base`'s merge-base with HEAD to HEAD.
    pub async fn measure(path: &Path, base: &str, kind: ChangeKind) -> Result<Self> {
        let sha = git::run_git(path, &["merge-base", base, "HEAD"]).await?;
        Ok(Self {
            kind,
            files: changed_files(path, &sha).await?,
            base: sha,
        })
    }

    /// The change HEAD's own commit makes; a root commit has no changed files.
    async fn commit(path: &Path) -> Self {
        let parent = git::run_git(path, &["rev-parse", "--verify", "--quiet", "HEAD^"]).await;
        let base = match parent {
            Ok(parent) if !parent.is_empty() => parent,
            _ => git::head_sha(path).await.unwrap_or_default(),
        };
        Self {
            kind: ChangeKind::Worker,
            files: changed_files(path, &base).await.unwrap_or_default(),
            base,
        }
    }
}

/// The check environment: what a shell inherits ([`crate::agents::inherit`]) minus git
/// variables, `CI=true` unless already set, and the change information.
fn check_env(
    inherited: impl IntoIterator<Item = (String, String)>,
    exe: &Path,
    terminal: &crate::terminal_colors::TerminalSettings,
    lists: &crate::config::AgentEnv,
    lease: &Path,
    context: &CheckContext,
    files: &Path,
) -> Vec<(String, String)> {
    let mut env: Vec<_> = crate::agents::inherit(inherited, exe, terminal, lists, &[])
        .into_iter()
        .filter(|(key, _)| !key.starts_with("GIT_"))
        .collect();
    if !env.iter().any(|(key, _)| key == "CI") {
        env.push(("CI".into(), "true".into()));
    }
    env.extend([
        ("TREADLE_CHECK_LEASE".into(), lease.display().to_string()),
        ("TREADLE_CHECK_KIND".into(), context.kind.as_str().into()),
        ("TREADLE_CHECK_BASE".into(), context.base.clone()),
        ("TREADLE_CHANGED_FILES".into(), files.display().to_string()),
    ]);
    env
}

/// Prepares a detached check checkout as a new task worktree is prepared
/// ([`crate::worktree_setup::prepare`]), writing the output to `log`. The
/// setup command inherits what a check does, without git variables.
pub async fn prepare_checkout(
    repo: &Path,
    worktree: &Path,
    config: &crate::config::Config,
    terminal: &crate::terminal_colors::TerminalSettings,
    log: &std::fs::File,
) -> Result<()> {
    let exe = std::env::current_exe().unwrap_or_else(|_| "treadle".into());
    let env: Vec<_> = crate::agents::inherit(
        crate::agents::server_vars(),
        &exe,
        terminal,
        &config.agent_env,
        &[],
    )
    .into_iter()
    .filter(|(key, _)| !key.starts_with("GIT_"))
    .collect();
    crate::worktree_setup::prepare(
        repo,
        worktree,
        config.worktree_setup.as_deref(),
        Duration::from_secs(config.worktree_setup_timeout),
        log,
        &env,
    )
    .await
}

/// The changed-file list sits beside its log (`<task>-<n>.files`), so it is archived with it.
pub fn changed_files_path(log: &Path) -> std::path::PathBuf {
    log.with_extension("files")
}

fn flaky_names(tail: &str, command: &str) -> String {
    let mut names = std::collections::BTreeSet::new();
    for line in tail.lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" ... FAILED"))
        {
            names.insert(name);
        } else if line.contains("::") && !line.contains(' ') {
            names.insert(line);
        }
    }
    format!(
        "flaky: {}",
        if names.is_empty() {
            command.into()
        } else {
            names.into_iter().collect::<Vec<_>>().join(", ")
        }
    )
}

struct CheckProcess {
    term: std::sync::Arc<crate::pty::Terminal>,
    admission: std::sync::Arc<crate::check_slots::Runner>,
}

pub struct CheckRunner<'a> {
    pub size: (u16, u16),
    pub settings: std::sync::Arc<std::sync::RwLock<crate::terminal_colors::TerminalSettings>>,
    pub publish:
        &'a (dyn Fn(std::sync::Arc<crate::pty::Terminal>, crate::model::CheckShell) + Send + Sync),
}

pub(crate) fn plain_check_output(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let ansi =
        regex::Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[PX^_][^\x1b]*\x1b\\|[ -/]*[0-~])")
            .unwrap();
    ansi.replace_all(&text, "").into_owned()
}
impl Drop for CheckProcess {
    fn drop(&mut self) {
        if self.term.exit_code().is_some() {
            return;
        }
        self.term.kill();
        #[cfg(unix)]
        if let Some(pid) = self.term.pid() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        let term = self.term.clone();
        let admission = self.admission.clone();
        // The PTY wait thread seals exit only after joining the final reader.
        // Keep this independent of the cancelled future and its Tokio runtime.
        std::thread::spawn(move || {
            while term.exit_code().is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(admission);
        });
    }
}

/// Runs checks for HEAD's own commit; callers that know the change's base use [`run_checks_with`].
pub async fn run_checks(
    path: &Path,
    config: &Config,
    commands: &[String],
    log: &Path,
    lease: &Path,
    runner: CheckRunner<'_>,
) -> Result<CheckReport> {
    let context = CheckContext::commit(path).await;
    run_checks_with(path, config, commands, log, lease, runner, &context).await
}

pub async fn run_checks_with(
    path: &Path,
    config: &Config,
    commands: &[String],
    log: &Path,
    lease: &Path,
    runner: CheckRunner<'_>,
    context: &CheckContext,
) -> Result<CheckReport> {
    use crate::pty::{CheckIo, Spawn, Terminal};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    let admission = Arc::new(crate::check_slots::Runner::start(lease)?);
    let before = tree(path).await?;
    let clean = git::uncommitted_files(path).await? == 0;
    let mut entries = Vec::new();
    let stopped = Arc::new(AtomicBool::new(false));
    let mut previous: Option<Arc<Terminal>> = None;
    let files = changed_files_path(log);
    let exe = std::env::current_exe().unwrap_or_else(|_| "treadle".into());
    if !commands.is_empty() {
        std::fs::create_dir_all(log.parent().unwrap())?;
        let mut list = context.files.join("\n");
        if !list.is_empty() {
            list.push('\n');
        }
        std::fs::write(&files, list)?;
    }
    for (index, command) in commands.iter().enumerate() {
        let mut first_failure: Option<String> = None;
        let mut attempt = 0;
        let (passed, tail) = loop {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(config.check_timeout);
            std::fs::create_dir_all(log.parent().unwrap())?;
            let mut output = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log)?;
            let offset = output.metadata()?.len() as usize;
            let env = check_env(
                crate::agents::server_vars(),
                &exe,
                &runner.settings.read().unwrap(),
                &config.agent_env,
                lease,
                context,
                &files,
            );
            let io = Arc::new(CheckIo {
                log: Mutex::new(output.try_clone()?),
                stopped: stopped.clone(),
                error: Mutex::new(None),
            });
            let header = format!("$ {command}  ({} of {})", index + 1, commands.len());
            let args = [
                "-c".into(),
                "printf '%s\\n' \"$1\"; exec /bin/sh -c \"$2\" </dev/null".into(),
                "check".into(),
                header,
                command.clone(),
            ];
            let term = Terminal::spawn_check(
                Spawn {
                    program: "/bin/sh",
                    args: &args,
                    cwd: path,
                    env: &env,
                    cols: runner.size.0,
                    rows: runner.size.1,
                },
                previous.as_ref().map(|term| term.snapshot()),
                runner.settings.clone(),
                io.clone(),
            )?;
            let _process = CheckProcess {
                term: term.clone(),
                admission: admission.clone(),
            };
            (runner.publish)(
                term.clone(),
                crate::model::CheckShell {
                    kind: crate::workspace_status::CheckKind::Worker,
                    command: command.clone(),
                    index: index + 1,
                    total: commands.len(),
                    started_at: now_ms(),
                    passed: None,
                },
            );
            let result = tokio::time::timeout_at(deadline, async {
                loop {
                    if stopped.load(Ordering::Acquire) {
                        term.kill_and_wait().await;
                        return false;
                    }
                    if let Some(code) = term.exit_code() {
                        return code == 0;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            let timed_out = result.is_err();
            let passed = match result {
                Ok(passed) => passed && !stopped.load(Ordering::Acquire),
                Err(_) => {
                    #[cfg(unix)]
                    if let Some(id) = term.pid() {
                        unsafe {
                            libc::kill(-(id as i32), libc::SIGKILL);
                        }
                    }
                    term.kill_and_wait().await;
                    term.check_message(&format!(
                        "\r\ncheck timed out after {} seconds\r\n",
                        config.check_timeout
                    ))?;
                    false
                }
            };
            if let Some(error) = io.error.lock().unwrap().take() {
                anyhow::bail!("check log: {error}");
            }
            let was_stopped = stopped.load(Ordering::Acquire);
            if was_stopped {
                term.check_message("\r\nStopped by the user\r\n")?;
            }
            previous = Some(term.clone());
            output.flush()?;
            // Read only the failing tail; suite output remains in the log.
            let tail = if passed {
                String::new()
            } else {
                use std::io::{Read, Seek, SeekFrom};
                let mut input = std::fs::File::open(log)?;
                input.seek(SeekFrom::Start(
                    (input.metadata()?.len().saturating_sub(8192) as usize).max(offset) as u64,
                ))?;
                let mut bytes = Vec::new();
                input.read_to_end(&mut bytes)?;
                plain_check_output(&bytes)
                    .chars()
                    .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
                    .collect::<String>()
                    .lines()
                    .rev()
                    .take(40)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            if passed {
                if let Some(failure) = first_failure {
                    let flaky = flaky_names(&failure, command);
                    term.check_message(&format!("\r\n{flaky}\r\n"))?;
                    break (true, flaky);
                }
                break (true, tail);
            }
            if timed_out || was_stopped || attempt == 1 {
                break (false, tail);
            }
            term.check_message("\r\nretrying failed check once\r\n")?;
            first_failure = Some(tail);
            attempt += 1;
        };
        entries.push(CheckResult {
            stopped: stopped.load(Ordering::Acquire),
            command: command.clone(),
            passed,
            at: now_ms(),
            tail,
        });
        if !passed {
            break;
        }
    }
    let passed = entries.iter().all(|entry| entry.passed);
    Ok(CheckReport {
        reusable: clean && tree(path).await? == before && git::uncommitted_files(path).await? == 0,
        tree: before,
        result: if config.check.is_none() {
            "not verified"
        } else if commands.is_empty() {
            "no checks apply"
        } else if passed {
            "passed"
        } else {
            "failed"
        }
        .into(),
        entries,
        log: log.display().to_string(),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueueItem {
    #[serde(default)]
    pub waiting_resolution: bool,
    pub task: String,
    pub when_ready: bool,
    pub settle: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_child_blocks_update_until_final_output_is_drained() {
        use std::sync::{Arc, Mutex};
        let directory = std::env::temp_dir().join(format!(
            "treadle-check-drain-{}",
            crate::sessions::uuid().unwrap()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let pool = crate::check_slots::Pool::fixture(directory.join("slots"));
        let slot = pool.acquire("check".into(), 1, false).await.unwrap();
        let admission = Arc::new(crate::check_slots::Runner::start(slot.path()).unwrap());
        let io = Arc::new(crate::pty::CheckIo {
            log: Mutex::new(std::fs::File::create(directory.join("output")).unwrap()),
            stopped: Arc::default(),
            error: Mutex::default(),
        });
        // Hold the reader at its log write, independently of process exit.
        let log = io.log.lock().unwrap();
        let term = crate::pty::Terminal::spawn_check(
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "echo final-output; touch active; exec sleep 30".into(),
                ],
                cwd: &directory,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 80,
                rows: 24,
            },
            None,
            Arc::default(),
            io.clone(),
        )
        .unwrap();
        let process = CheckProcess {
            term: term.clone(),
            admission,
        };
        crate::test_wait::timeout(async {
            while !directory.join("active").exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let update = pool.close_admission().unwrap().unwrap();
        drop(process);
        drop(slot);
        assert!(
            term.exit_code().is_none(),
            "the reader still owns final output"
        );
        assert!(update.try_ready().unwrap().is_none());
        drop(log);
        crate::test_wait::timeout(async {
            while update.try_ready().unwrap().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(term.exit_code().is_some());
        assert!(
            std::fs::read_to_string(directory.join("output"))
                .unwrap()
                .contains("final-output")
        );
        drop(update);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn check_env_sets_ci_unless_set_and_replaces_stale_change_variables() {
        let context = CheckContext {
            kind: ChangeKind::Merge,
            base: "abc".into(),
            files: vec!["src/merge.rs".into()],
        };
        let lookup = |env: &[(String, String)], key: &str| {
            let values: Vec<_> = env
                .iter()
                .filter(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
                .collect();
            assert!(values.len() <= 1, "{key} is set once: {values:?}");
            values.first().map(|value| value.to_string())
        };
        let exe = Path::new("/app/treadle");
        let terminal = Default::default();
        let lists = Default::default();
        let env = check_env(
            [
                ("PATH".into(), "/bin".into()),
                ("GIT_DIR".into(), "/elsewhere".into()),
                ("TREADLE_CHECK_BASE".into(), "stale".into()),
                ("TREADLE_CHECK_KIND".into(), "stale".into()),
                ("TREADLE_CHANGED_FILES".into(), "stale".into()),
                ("TREADLE_CHECK_LEASE".into(), "stale".into()),
            ],
            exe,
            &terminal,
            &lists,
            Path::new("/lease"),
            &context,
            Path::new("/logs/t1-1.files"),
        );
        assert_eq!(lookup(&env, "CI").as_deref(), Some("true"));
        assert_eq!(lookup(&env, "PATH").as_deref(), Some("/app:/bin"));
        assert_eq!(lookup(&env, "GIT_DIR"), None);
        assert_eq!(lookup(&env, "TREADLE_CHECK_KIND").as_deref(), Some("merge"));
        assert_eq!(lookup(&env, "TREADLE_CHECK_BASE").as_deref(), Some("abc"));
        assert_eq!(
            lookup(&env, "TREADLE_CHANGED_FILES").as_deref(),
            Some("/logs/t1-1.files")
        );
        assert_eq!(
            lookup(&env, "TREADLE_CHECK_LEASE").as_deref(),
            Some("/lease")
        );
        let env = check_env(
            [("CI".into(), "0".into())],
            exe,
            &terminal,
            &lists,
            Path::new("/lease"),
            &context,
            Path::new("/logs/t1-1.files"),
        );
        assert_eq!(lookup(&env, "CI").as_deref(), Some("0"));
        assert_eq!(
            changed_files_path(Path::new("/dot/merges/t1-4.log")),
            Path::new("/dot/merges/t1-4.files")
        );
    }

    #[test]
    fn checks_inherit_what_a_shell_does_minus_git_plus_their_own_variables() {
        let context = CheckContext {
            kind: ChangeKind::Worker,
            base: "abc".into(),
            files: Vec::new(),
        };
        let vars = || {
            [
                "PATH",
                "SUPABASE_ANON_KEY",
                "TWENTYFIRST_API_KEY",
                "FOO_TOKEN",
                "CMUX_X",
                "CLAUDECODE",
                "CLAUDE_CODE_ENTRYPOINT",
                "TREADLE_HOME",
                "GIT_DIR",
                "SSH_AUTH_SOCK",
                "RUSTC_WRAPPER",
                "ZDOTDIR",
                "OPENAI_API_KEY",
            ]
            .map(|name| {
                (
                    name.to_string(),
                    "/home/.cmuxterm/cmux-cli-shims:/usr/bin".to_string(),
                )
            })
        };
        let exe = Path::new("/app/treadle");
        let terminal = Default::default();
        let lists = crate::config::AgentEnv {
            allow: vec!["FOO_TOKEN".into()],
            block: Vec::new(),
        };
        let names = |env: Vec<(String, String)>| -> std::collections::BTreeSet<String> {
            env.into_iter().map(|(name, _)| name).collect()
        };
        let shell = names(crate::agents::inherit(vars(), exe, &terminal, &lists, &[]));
        let check = check_env(
            vars(),
            exe,
            &terminal,
            &lists,
            Path::new("/lease"),
            &context,
            Path::new("/logs/t1-1.files"),
        );
        let path = check.iter().find(|(name, _)| name == "PATH").unwrap();
        assert_eq!(path.1, "/app:/usr/bin");
        let mut expected = shell.clone();
        expected.remove("GIT_DIR");
        expected.extend(
            [
                "CI",
                "TREADLE_CHECK_LEASE",
                "TREADLE_CHECK_KIND",
                "TREADLE_CHECK_BASE",
                "TREADLE_CHANGED_FILES",
            ]
            .map(str::to_owned),
        );
        assert_eq!(names(check), expected);
        for name in [
            "SUPABASE_ANON_KEY",
            "CMUX_X",
            "CLAUDECODE",
            "TREADLE_HOME",
            "OPENAI_API_KEY",
        ] {
            assert!(!expected.contains(name), "{name} reached the check");
        }
        for name in ["FOO_TOKEN", "SSH_AUTH_SOCK", "RUSTC_WRAPPER", "ZDOTDIR"] {
            assert!(expected.contains(name), "{name} missing from the check");
        }
    }

    #[test]
    fn selection_reuse_and_age_lines_name_entries_and_changes() {
        let response = |labels: &[&str], total, changed: &[&str]| CheckResponse {
            commands: Vec::new(),
            report: None,
            configured: true,
            total,
            labels: labels.iter().map(|label| label.to_string()).collect(),
            first_changed: changed.first().map(|path| path.to_string()),
            changed_count: changed.len(),
            reused: None,
            repeat: false,
            replaced: false,
        };
        let three = response(&["src/**"], 3, &["src/merge.rs", "a", "b"]);
        assert_eq!(
            selection_line(&three, false, false),
            "Running 1 of 3 checks: src/** (src/merge.rs and 2 more changed)"
        );
        assert_eq!(
            selection_line(&three, false, true),
            "Would run 1 of 3 checks: src/** (src/merge.rs and 2 more changed)"
        );
        assert_eq!(
            selection_line(&response(&["cargo test"], 1, &["x.rs"]), false, false),
            "Running 1 of 1 check: cargo test (x.rs changed)"
        );
        assert_eq!(
            selection_line(&response(&["src/**", "app/**"], 2, &[]), true, false),
            "Running 2 of 2 checks: src/**, app/** (--all)"
        );
        assert_eq!(
            selection_line(&response(&[], 2, &["docs/a.md"]), false, false),
            "Running 0 of 2 checks (docs/a.md changed)"
        );
        let reused = Reused {
            at: 1_000,
            tree: "0123456789abcdef".into(),
        };
        assert_eq!(
            reused_line(&reused, 1_000 + 4 * 60_000 + 5_000),
            "reused pass from 4m ago (tree 0123456)"
        );
        assert_eq!(age(59_999), "59s ago");
        assert_eq!(age(2 * 3_600_000), "2h ago");
        assert_eq!(age(3 * 86_400_000), "3d ago");
    }

    #[test]
    fn check_tails_strip_colour_titles_cursor_and_charset_controls() {
        assert_eq!(
            plain_check_output(
                b"\x1b[31mred\x1b[0m \x1b]0;title\x07\x1b7plain\x1b8\x1b(B\x1bPignored\x1b\\"
            ),
            "red plain"
        );
    }

    #[test]
    fn automatic_merge_inherits_and_can_be_disabled_per_project_and_checks_validate() {
        let config = crate::config::Config::from_layers(
            serde_json::json!({"merge":{"auto":"land_and_settle"}}),
            serde_json::json!({}),
        )
        .unwrap();
        assert_eq!(config.merge.auto, Auto::LandAndSettle);
        let config = crate::config::Config::from_layers(
            serde_json::json!({"merge":{"auto":"land"}}),
            serde_json::json!({"merge":{"auto":"off"}}),
        )
        .unwrap();
        assert_eq!(config.merge.auto, Auto::Off);
        for value in [
            serde_json::json!({"check":[{"paths":["["],"run":"true"}]}),
            serde_json::json!({"check":[{"paths":["**"],"run":" "}]}),
            serde_json::json!({"check":[{"paths":["**"],"run":"true","focused":" "}]}),
            serde_json::json!({"check_timeout":0}),
        ] {
            assert!(
                serde_json::from_value::<Config>(value)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
    }

    #[test]
    fn tree_proofs_combine_commands_and_latest_failure_invalidates_only_its_command() {
        let report = |entries: &[(&str, bool)]| CheckReport {
            tree: "tree".into(),
            reusable: true,
            result: "failed".into(),
            log: "checks.log".into(),
            entries: entries
                .iter()
                .map(|(command, passed)| CheckResult {
                    stopped: false,
                    command: (*command).into(),
                    passed: *passed,
                    at: 1,
                    tail: String::new(),
                })
                .collect(),
        };
        let mut reports = vec![report(&[("rust", true), ("app", false)])];
        let rust = proof(&reports, "tree", &["rust".into()]).unwrap();
        assert!(rust.passed());
        assert!(proof(&reports, "tree", &["rust".into(), "app".into()]).is_none());
        reports.push(report(&[("app", true)]));
        assert!(
            proof(&reports, "tree", &["rust".into(), "app".into()])
                .unwrap()
                .passed()
        );
        assert!(proof(&reports, "other-tree", &["rust".into()]).is_none());
        reports.push(report(&[("rust", false)]));
        assert!(proof(&reports, "tree", &["rust".into()]).is_none());
        assert!(proof(&reports, "tree", &["app".into()]).unwrap().passed());
    }
}
