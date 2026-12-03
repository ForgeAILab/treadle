//! How each CLI agent is started inside its worktree, and what it is told.

use crate::adapters::{Adapter, BriefStrategy, Kickoff, State, expand};
use crate::config::{AgentEnv, Approval};
use crate::model::{Agent, Session, TaskRecord};
use crate::terminal_colors::TerminalSettings;
use anyhow::{Result, anyhow};
use std::path::{Path, PathBuf};

pub fn kickoff(brief: &str) -> String {
    format!(
        "Read .treadle/{brief} and do the task it describes. Report each step with the treadle CLI exactly as it explains."
    )
}

pub fn review_kickoff(brief: &str) -> String {
    format!(
        "Read .treadle/{brief} and perform only its read-only review. Finish with the exact review verdict command it specifies."
    )
}

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    /// Typed into the TUI once it settles. Preferred over a prompt argument
    /// because claude and codex drop that argument behind their folder-trust dialog.
    pub type_after_start: Option<String>,
}

/// PATH without cmux's per-surface shims (they assume a cmux pane), with the
/// treadle binary's directory first so agents can call `treadle`.
pub fn agent_path(exe: &Path) -> String {
    let inherited = crate::daemon::shell_path::hydrated_path();
    clean_agent_path(exe, &inherited)
}

fn clean_agent_path(exe: &Path, inherited: &str) -> String {
    let mut dirs: Vec<String> = Vec::new();
    if let Some(dir) = exe.parent() {
        dirs.push(dir.to_string_lossy().into_owned());
    }
    dirs.extend(
        inherited
            .split(':')
            .filter(|d| {
                let path = d.to_ascii_lowercase();
                !path.is_empty()
                    && !path.contains("cmux-cli-shims")
                    && !path
                        .trim_end_matches('/')
                        .ends_with("/cmux.app/contents/resources/bin")
            })
            .map(str::to_owned),
    );
    dirs.join(":")
}

pub(crate) fn which(program: &str, path: &str) -> Option<PathBuf> {
    path.split(':')
        .map(|dir| Path::new(dir).join(program))
        .find(|p| {
            if !p.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                p.metadata()
                    .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                true
            }
        })
}

/// Markers a parent agent session (or cmux pane) leaves in the environment.
/// Inheriting them makes a child agent think it is nested, e.g. Claude Code
/// turns transcript saving off when it sees `CLAUDE_CODE_CHILD_SESSION`.
const DROP_PREFIXES: &[&str] = &[
    "CMUX",
    "CODEX_SANDBOX",
    "CODEX_COMPANION_",
    "CLAUDE_PLUGIN_",
    "TREADLE_",
];
const DROP_NAMES: &[&str] = &[
    "AI_AGENT",
    "PI_CODING_AGENT",
    "PI_SESSION_ID",
    "PI_SESSION_FILE",
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SSE_PORT",
    "PATH",
    "TERM",
    "COLORTERM",
    "COLORFGBG",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
];

/// Names that look like credentials, matched case-insensitively; `*` matches any run.
const SECRET_PATTERNS: &[&str] = &[
    "*_API_KEY",
    "*_APIKEY",
    "*_SECRET",
    "*_SECRET_*",
    "*_TOKEN",
    "*_PASSWORD",
    "*_ACCESS_KEY*",
    "*_PRIVATE_KEY*",
    "*_ANON_KEY",
];

fn glob(pattern: &str, name: &str) -> bool {
    let pattern = pattern.to_ascii_uppercase();
    let name = name.to_ascii_uppercase();
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// Parent-session markers always go; a secret-looking name stays only when
/// `agent_env.allow` or the adapter's `pass_env` names it.
fn inherits(name: &str, lists: &AgentEnv, pass: &[String]) -> bool {
    if DROP_PREFIXES.iter().any(|p| name.starts_with(p)) || DROP_NAMES.contains(&name) {
        return false;
    }
    let blocked = SECRET_PATTERNS
        .iter()
        .copied()
        .chain(lists.block.iter().map(String::as_str))
        .any(|pattern| glob(pattern, name));
    !blocked
        || lists
            .allow
            .iter()
            .chain(pass)
            .any(|pattern| glob(pattern, name))
}

/// The server's own environment, the only input every child environment is built from.
pub fn server_vars() -> std::env::Vars {
    std::env::vars()
}

/// What every child of the server starts from: `vars` minus parent-session markers,
/// cmux PATH shims and secret-looking names, plus PATH and the terminal's variables.
/// `pass` is the launching adapter's own credential names.
pub fn inherit(
    vars: impl IntoIterator<Item = (String, String)>,
    exe: &Path,
    terminal: &TerminalSettings,
    lists: &AgentEnv,
    pass: &[String],
) -> Vec<(String, String)> {
    let mut path = String::new();
    let mut env = Vec::new();
    for (key, value) in vars {
        if key == "PATH" {
            path = value;
        } else if inherits(&key, lists, pass) {
            env.push((key, value));
        }
    }
    env.push(("PATH".into(), clean_agent_path(exe, &path)));
    env.push(("TERM".into(), terminal.term.to_string()));
    if !terminal.colorterm.is_empty() {
        env.push(("COLORTERM".into(), terminal.colorterm.to_string()));
    }
    if let Some(value) = terminal.colorfgbg_value() {
        env.push(("COLORFGBG".into(), value.into()));
    }
    env
}

/// A shell or other non-agent child in a workspace: [`inherit`] plus the task markers.
pub fn env(
    task_id: &str,
    worktree: &Path,
    exe: &Path,
    terminal: &TerminalSettings,
    lists: &AgentEnv,
) -> Vec<(String, String)> {
    task_env(task_id, worktree, exe, terminal, lists, &[])
}

fn task_env(
    task_id: &str,
    worktree: &Path,
    exe: &Path,
    terminal: &TerminalSettings,
    lists: &AgentEnv,
    pass: &[String],
) -> Vec<(String, String)> {
    let mut env = inherit(server_vars(), exe, terminal, lists, pass);
    env.push(("TREADLE_TASK".into(), task_id.to_string()));
    if let Some(socket) = crate::transport::socket_for_worktree(worktree) {
        env.push((
            "TREADLE_SOCKET".into(),
            socket.to_string_lossy().into_owned(),
        ));
    }
    env.push((
        "TREADLE_WORKTREE".into(),
        worktree.to_string_lossy().into_owned(),
    ));
    env
}

/// An agent's environment: [`env`] plus the adapter's own credentials and settings.
pub fn session_env(
    agent: impl Into<Adapter>,
    task_id: &str,
    worktree: &Path,
    exe: &Path,
    terminal: &TerminalSettings,
    lists: &AgentEnv,
) -> Vec<(String, String)> {
    let adapter = agent.into();
    let mut env = task_env(task_id, worktree, exe, terminal, lists, &adapter.pass_env);
    env.retain(|(key, _)| !adapter.env_drop.contains(key));
    for (key, value) in adapter.env.iter().chain(&adapter.update.env) {
        env.retain(|(name, _)| name != key);
        env.push((key.clone(), value.clone()));
    }
    env
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Claude Code reports its own turn state through hooks, which beats guessing from output.
fn claude_settings(exe: &Path) -> String {
    let cmd = format!("{} hook claude", shell_quote(&exe.to_string_lossy()));
    let hook = serde_json::json!([{ "hooks": [{ "type": "command", "command": cmd }] }]);
    let tool_hook =
        serde_json::json!([{ "matcher": "*", "hooks": [{ "type": "command", "command": cmd }] }]);
    serde_json::json!({
        "hooks": {
            "UserPromptSubmit": hook,
            "PostToolUse": tool_hook,
            "Notification": hook,
            "Stop": hook,
            "PreCompact": hook,
            "SessionStart": [{ "matcher": "compact", "hooks": [{ "type": "command", "command": cmd }] }],
        }
    })
    .to_string()
}

pub fn approval_flags(agent: impl Into<Adapter>, approval: Approval) -> Vec<String> {
    agent
        .into()
        .approval
        .rule(approval)
        .args()
        .unwrap_or_default()
        .to_vec()
}

pub fn approval_args(
    agent: impl Into<Adapter>,
    extra: &[String],
    requested: Approval,
    allow_yolo: bool,
) -> (Vec<String>, Approval) {
    let adapter = agent.into();
    let dangerous =
        extra.iter().any(|arg| {
            adapter.approval.dangerous.iter().any(|flag| {
                arg == flag || arg.split_once('=').is_some_and(|(_, value)| value == flag)
            })
        });
    let mut approval = if dangerous && requested == Approval::Ask {
        Approval::Yolo
    } else {
        requested
    };
    if approval == Approval::Yolo && !allow_yolo {
        approval = Approval::Auto;
    }
    let mut args = Vec::new();
    let mut iter = extra.iter();
    while let Some(arg) = iter.next() {
        let key = arg.split('=').next().unwrap_or(arg);
        if approval != Approval::Ask && adapter.approval.strip.contains(&key.to_string()) {
            let takes_value = adapter.approval.strip_values.contains(&key.to_string())
                || [
                    &adapter.approval.ask,
                    &adapter.approval.auto,
                    &adapter.approval.yolo,
                    &adapter.approval.read_only,
                ]
                .iter()
                .filter_map(|rule| rule.args())
                .any(|args| {
                    args.windows(2)
                        .any(|pair| pair[0] == key && !pair[1].starts_with('-'))
                });
            if takes_value && !arg.contains('=') {
                iter.next();
            }
            continue;
        }
        if approval != Approval::Ask && adapter.approval.strip_values.contains(&key.to_string()) {
            if !arg.contains('=') {
                iter.next();
            }
            continue;
        }
        args.push(arg.clone());
    }
    args.extend(approval_flags(&adapter, approval));
    (args, approval)
}

pub fn checked_approval_args(
    adapter: &Adapter,
    extra: &[String],
    requested: Approval,
    allow_yolo: bool,
    reviewing: bool,
) -> Result<(Vec<String>, Approval)> {
    if adapter.name.is_none() {
        return Ok((extra.to_vec(), requested));
    }
    let name = adapter.name.unwrap();
    if reviewing {
        let flags = adapter
            .approval
            .read_only
            .args()
            .ok_or_else(|| anyhow!("{name} does not support read_only reviewers"))?;
        let mut reviewer = adapter.clone();
        reviewer.approval.auto = crate::adapters::Rule::Args(flags.to_vec());
        return Ok(approval_args(&reviewer, extra, Approval::Auto, false));
    }
    let (_, mut approval) = approval_args(adapter, extra, requested, allow_yolo);
    if adapter.approval.rule(approval).args().is_none() {
        if allow_yolo && adapter.approval.yolo.args().is_some() {
            approval = Approval::Yolo;
        } else {
            anyhow::bail!("{}", adapter.approval.refusal.clone().unwrap_or_else(|| format!("{name} does not support {approval:?} approval; enable allow_yolo only if its yolo tier is supported")));
        }
    }
    Ok(approval_args(adapter, extra, approval, allow_yolo))
}

pub async fn sandbox_args(
    agent: impl Into<Adapter>,
    approval: Approval,
    cwd: &Path,
    args: &mut Vec<String>,
) -> Result<()> {
    let adapter = agent.into();
    let Some(grants) = adapter
        .sandbox_grants
        .filter(|g| g.git_metadata && approval == Approval::Auto)
    else {
        return Ok(());
    };
    let git_dir =
        PathBuf::from(crate::git::run_git(cwd, &["rev-parse", "--absolute-git-dir"]).await?);
    let common = crate::git::common_dir(cwd).await?;
    // The main checkout's git dir would grant every branch and repository setting.
    if git_dir.canonicalize()? == common.canonicalize()? {
        return Ok(());
    }
    let paths = [
        git_dir,
        common.join("objects"),
        common.join("refs/heads/treadle"),
        common.join("logs/refs/heads/treadle"),
    ];
    for path in paths {
        tokio::fs::create_dir_all(&path).await?;
        args.extend([grants.flag.clone(), path.to_string_lossy().into_owned()]);
    }
    Ok(())
}

pub fn brief_text(exe: &Path, id: &str, cwd: &Path, brief_file: &str, reviewing: bool) -> String {
    let mut brief = format!(
        "You are treadle task {id}, working in {}. Read .treadle/{brief_file}. Use the absolute CLI {} to report progress: step start <n>; step done <n> --summary <what changed> --verify <check and result>; step add <title>. Keep this protocol after compaction.",
        cwd.display(),
        shell_quote(&exe.to_string_lossy())
    );
    if reviewing {
        brief = format!(
            "You are a read-only treadle reviewer {id} in {}. Read .treadle/{brief_file}. Do not modify files or commit. Finish with exactly one verdict using {} review pass --summary <one paragraph> or review changes --summary <issues, most severe first>. Keep these instructions after compaction.",
            cwd.display(),
            shell_quote(&exe.to_string_lossy())
        );
    }
    brief
}

/// No brief is injected for manual sessions. `shared` means another task owns the worktree.
pub async fn persistent_args(
    agent: impl Into<Adapter>,
    exe: &Path,
    id: &str,
    cwd: &Path,
    brief_file: Option<&str>,
    shared: bool,
    reviewing: bool,
    args: &mut Vec<String>,
) -> Result<()> {
    let Some(brief_file) = brief_file else {
        return Ok(());
    };
    let brief = brief_text(exe, id, cwd, brief_file, reviewing);
    let adapter = agent.into();
    match adapter.brief {
        Some(spec) if spec.flag.is_some() => args.extend([spec.flag.unwrap(), brief]),
        Some(spec) if matches!(spec.strategy, Some(BriefStrategy::CodexConfig)) => args.extend([
            "-c".into(),
            format!("developer_instructions={}", serde_json::to_string(&brief)?),
        ]),
        Some(spec) if matches!(spec.strategy, Some(BriefStrategy::SmithOverlay)) => {
            // A repo that commits its own Smith config would carry the brief into
            // its history; there the agent gets the brief from TASK.md only. The
            // project config is per worktree, so a Smith sharing one would replace
            // the owner's brief: it also relies on its brief file.
            if shared
                || crate::git::run_git(cwd, &["ls-files", "--error-unmatch", ".smith/config.toml"])
                    .await
                    .is_ok()
            {
                return Ok(());
            }
            let profile = args.iter().enumerate().rev().find_map(|(i, arg)| {
                if arg == "--profile" {
                    args.get(i + 1).cloned()
                } else {
                    arg.strip_prefix("--profile=").map(str::to_string)
                }
            });
            let profile = match profile {
                Some(p) => p,
                None => crate::profiles::smith_value_at("profile", None, Some(cwd))
                    .await
                    .ok_or_else(|| anyhow!("could not resolve Smith's selected profile"))?,
            };
            let previous =
                crate::profiles::smith_value_at("instructions", Some(&profile), Some(cwd))
                    .await
                    .ok_or_else(|| anyhow!("could not read Smith profile instructions"))?;
            let directory = cwd.join(".smith");
            std::fs::create_dir_all(&directory)?;
            anyhow::ensure!(
                directory.canonicalize()?.starts_with(cwd.canonicalize()?),
                "Smith project config must stay inside the worktree"
            );
            anyhow::ensure!(
                dirs::home_dir()
                    .is_none_or(|home| directory.canonicalize().ok()
                        != home.join(".smith").canonicalize().ok()),
                "refusing to modify Smith's home config"
            );
            let path = directory.join("config.toml");
            anyhow::ensure!(
                !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()),
                "refusing to replace a linked Smith config"
            );
            let existing = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(e.into()),
            };
            let merged = smith_instructions(&existing, &profile, &previous, &brief)?;
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let temp = directory.join(format!("treadle-{}.tmp", crate::sessions::uuid()?));
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)?;
            let result = (|| -> Result<()> {
                file.write_all(merged.as_bytes())?;
                if let Ok(metadata) = std::fs::metadata(&path) {
                    std::fs::set_permissions(&temp, metadata.permissions())?;
                }
                std::fs::rename(&temp, &path)?;
                Ok(())
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(&temp);
            }
            result?;
        }
        _ => {}
    }
    Ok(())
}

fn smith_instructions(config: &str, profile: &str, previous: &str, brief: &str) -> Result<String> {
    let marker = "<!-- treadle:brief -->";
    let previous = previous.split(marker).next().unwrap_or(previous).trim_end();
    let value = serde_json::to_string(&format!(
        "{previous}\n\n{marker}\n{brief}\n<!-- /treadle:brief -->"
    ))?;
    let headers = [
        format!("[profiles.{profile}]"),
        format!("[profiles.{}]", serde_json::to_string(profile)?),
        format!("[profiles.'{profile}']"),
    ];
    let mut out = String::new();
    let mut target = false;
    let mut inserted = false;
    let mut lines = config.lines();
    while let Some(line) = lines.next() {
        let text = line.trim();
        anyhow::ensure!(
            !text.starts_with(&format!("profiles.{profile}.")) && !text.starts_with("profiles ="),
            "inline or dotted Smith profile definitions cannot be safely overlaid; project config was left unchanged"
        );
        if text.starts_with('[') {
            if target && !inserted {
                out.push_str(&format!("instructions = {value}\n"));
                inserted = true;
            }
            target = headers.iter().any(|h| {
                text.strip_prefix(h).is_some_and(|rest| {
                    rest.trim().is_empty() || rest.trim_start().starts_with('#')
                })
            });
        }
        if target
            && text.split_once('=').is_some_and(|(key, _)| {
                matches!(
                    key.trim(),
                    "instructions" | "\"instructions\"" | "'instructions'"
                )
            })
        {
            let old = text.split_once('=').unwrap().1.trim();
            if old.starts_with("\"\"\"") || old.starts_with("'''") {
                let delimiter = &old[..3];
                if !old[3..].contains(delimiter) {
                    let mut closed = false;
                    for continuation in lines.by_ref() {
                        if continuation.contains(delimiter) {
                            closed = true;
                            break;
                        }
                    }
                    anyhow::ensure!(
                        closed,
                        "unterminated Smith instructions; project config was left unchanged"
                    );
                }
            } else {
                anyhow::ensure!(
                    old.starts_with('"') || old.starts_with('\''),
                    "unsupported Smith instructions value; project config was left unchanged"
                );
            }
            out.push_str(&format!("instructions = {value}\n"));
            inserted = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !inserted {
        if !target {
            out.push_str(&format!("\n{}\n", headers[1]));
        }
        out.push_str(&format!("instructions = {value}\n"));
    }
    Ok(out)
}

fn launch_arguments(
    agent: impl Into<Adapter>,
    exe: &Path,
    extra: &[String],
    kickoff: Option<&str>,
) -> (Vec<String>, Option<String>) {
    let adapter = agent.into();
    let mut args = adapter.args.clone();
    if adapter.name.is_none() {
        args.push("-l".into());
    }
    if adapter.state == State::ClaudeHooks {
        args.extend(["--settings".into(), claude_settings(exe)]);
    }
    args.extend_from_slice(extra);
    args.extend(adapter.update.args);
    match adapter.kickoff {
        Kickoff::Arg => {
            args.extend(kickoff.map(str::to_string));
            (args, None)
        }
        Kickoff::Type => (args, kickoff.map(str::to_string)),
        Kickoff::None => (args, None),
    }
}

pub fn launch(
    agent: impl Into<Adapter>,
    exe: &Path,
    extra: &[String],
    kickoff: Option<&str>,
) -> Result<Launch> {
    let adapter = agent.into();
    let path = agent_path(exe);
    let (args, type_after_start) = launch_arguments(&adapter, exe, extra, kickoff);
    let program = if adapter.name.is_none() {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/zsh".into())
    } else {
        which(&adapter.command, &path)
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| anyhow!("`{}` not found on PATH", adapter.command))?
    };
    Ok(Launch {
        program,
        args,
        type_after_start,
    })
}

pub fn session_launch(
    agent: impl Into<Adapter>,
    exe: &Path,
    args: &[String],
    kickoff: Option<&str>,
    session: Option<&Session>,
    resume: bool,
) -> Result<Launch> {
    let adapter = agent.into();
    let extra = session_args(&adapter, args, session, resume)?;
    launch(&adapter, exe, &extra, if resume { None } else { kickoff })
}

fn session_args(
    agent: impl Into<Adapter>,
    args: &[String],
    session: Option<&Session>,
    resume: bool,
) -> Result<Vec<String>> {
    anyhow::ensure!(
        !resume || session.is_some(),
        "cannot resume without a session id"
    );
    let adapter = agent.into();
    let mut extra = args.to_vec();
    if let Some(session) = session {
        anyhow::ensure!(
            Some(session.agent) == adapter.name,
            "session belongs to another agent"
        );
        extra.extend(expand(
            if resume {
                &adapter.session.resume
            } else {
                &adapter.session.launch
            },
            &[("id", &session.id)],
        ));
    }
    Ok(extra)
}

/// Agents run commands in login shells that rebuild PATH, so TASK.md names the
/// binary by absolute path instead of relying on the PATH we hand the PTY.
pub fn task_md(task: &TaskRecord, exe: &Path, about: Option<&str>) -> String {
    let treadle = shell_quote(&exe.to_string_lossy());
    let mut out = format!(
        "# Task {}: {}\n\nModule: `{}`\n",
        task.id, task.title, task.module
    );
    if let Some(profile) = &task.profile {
        out.push_str(&format!("Profile: `{profile}`\n"));
        if let Some(about) = about.filter(|s| !s.is_empty()) {
            out.push_str(&format!("{about}\n"));
        }
    }
    if task
        .worktree
        .as_ref()
        .is_some_and(|worktree| worktree.join(".codegraph").is_dir())
    {
        out.push_str("\nA code index is available: run `codegraph explore \"<symbols or question>\"` before opening whole files.\n");
    }
    // Memory is a separate brief block so other task guidance can evolve independently.
    let memory = task
        .worktree
        .as_ref()
        .and_then(|path| std::fs::read(path.join(".treadle/memory/index.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<crate::memory::model::Index>(&bytes).ok())
        .unwrap_or_default();
    out.push_str(&crate::memory::recall::block(
        &memory,
        &task.module,
        &task.prompt,
        exe,
    ));
    out.push_str(&paths_md(task, &[]));
    if let Some(target) = &task.review_of {
        out.push_str(&format!(
            "\nReview of: `{target}`\nBranch: `{}`\n\n{}\n",
            task.branch.as_deref().unwrap_or("HEAD"),
            task.prompt.trim()
        ));
        return out;
    }
    match (&task.branch, &task.workspace) {
        (Some(branch), None) => out.push_str(&format!(
            "Branch: `{branch}` (this task owns the workspace; see Paths for other agents)\n"
        )),
        (Some(branch), Some(owner)) => out.push_str(&format!(
            "Branch: `{branch}`, shared with task {owner} and any other agents in this workspace. \
             Commit only your own changes, and don't rewrite or revert theirs.\n"
        )),
        _ => {}
    }
    out.push_str("\nEdit only your module's paths (including its sub-modules) and the files your spec's Scope names. For anything else, stop and ask the lead first. Record a lead allowance with a tell from root or the workspace lead, or an added step naming the file. Review rules on every cross-module edit.\n");
    if !task.prompt.trim().is_empty() {
        out.push('\n');
        out.push_str(&task.prompt);
        out.push('\n');
    }
    out.push_str(&crate::specs::acceptance_md(&task.acceptance));
    out.push_str("\n## Steps\n\n");
    if let Some(owner) = &task.merge_of {
        out.push_str(&format!("Resolve the existing merge step on task {owner}. Report its progress with --task {owner}. Do not add guest work steps.\n"));
    } else if task.steps.is_empty() {
        out.push_str(
            "This request has no plan yet. Before editing files, add 2–6 commit-sized steps with `treadle step add`. Take the smallest reasonable reading, record assumptions in step 1's summary, and ask the human only when blocked. If \"Notes from the user\" below changes the request, re-plan.\n",
        );
    }
    for step in &task.steps {
        out.push_str(&format!("{}. {}\n", step.id, step.title));
    }
    if task.plan.required && task.plan.state != crate::model::PlanState::Approved {
        out.push_str(&format!("\nAsk me before starting is on. Set a 2–4 word display label with `{treadle} label \"Short label\"`. Add or revise your proposed steps, then run `{treadle} plan ready` and stop. Wait for the human to approve before editing files or starting steps.\n"));
    }
    if !task.plan.notes.is_empty() {
        out.push_str("\n## Notes from the user\n\n");
        for note in &task.plan.notes {
            out.push_str(&format!("- {note}\n"));
        }
    }
    out.push_str(&format!(
        r#"
## Reporting progress (required)

A human follows this task on a progress board, not in your transcript. Keep
the board true with the treadle CLI. Run it by this exact path from anywhere
inside this worktree (it writes to `.treadle/`, no network needed):

    {treadle}

- `{treadle} step start <n>` when you begin step n.
- `{treadle} step done <n> --summary "<what changed and why>" --verify "<check> → <result>"`
  when it is finished. Write `--verify "not verified"` if you did not run a check;
  never claim a check you did not run.
- `{treadle} step add "<title>" [--after <n>]` when you discover a step the plan is missing.

Work the steps in order. Commit each finished step on this branch with a
message in the repository's existing style. Stay inside this worktree.

For research, diagnosis or planning, finish with "Plan the next work": propose implementation steps for this branch, submit with `{treadle} plan ready`, then stop for approval; never leave follow-up only in a doc.

Before your last step, commit your changes and run `{treadle} check`; it runs the
applicable project checks and records a reusable result for that committed tree.
Use it instead of raw suite commands. `check --list` prints what applies and
`check --all` runs every configured entry. A failing check must be fixed before
finishing. Treadle merges the base for you and only asks you to resolve real
conflicts. Do not merge the base just because main moved. When told the base
moved as part of a conflict repair, merge it, resolve keeping both sides, check
with `{treadle} check`, commit, and finish the named merge step. A dirty-tree
check is reported but cannot be reused until a committed-tree check passes.
Merge repairs use `step add "<repair>" --kind merge` when a step must be added.
"#
    ));
    out
}

pub fn paths_md(task: &TaskRecord, peers: &[TaskRecord]) -> String {
    let mut out = String::from("\n<!-- treadle:paths -->\n## Paths\n\n");
    for (label, paths) in [("Owns", &task.owns), ("Shares", &task.shares)] {
        out.push_str(&format!(
            "{label}: {}\n",
            if paths.is_empty() {
                "(none declared)".into()
            } else {
                paths
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
    }
    for peer in peers.iter().filter(|peer| {
        peer.id != task.id
            && !peer.settled
            && peer.worktree.is_some()
            && peer.worktree == task.worktree
    }) {
        out.push_str(&format!(
            "- {} ({}) owns: {}; shares: {}\n",
            peer.id,
            peer.title,
            peer.owns.join(", "),
            peer.shares.join(", ")
        ));
    }
    out.push_str("\nDon't edit other agents' paths. Commit with `git add <paths>`, never `git add -A` or `git add .`. If another agent's half-finished edit breaks your build, wait and retry rather than fix it.\n<!-- /treadle:paths -->\n");
    out
}

pub fn task_md_with_peers(
    task: &TaskRecord,
    exe: &Path,
    about: Option<&str>,
    peers: &[TaskRecord],
) -> String {
    task_md(task, exe, about).replace(&paths_md(task, &[]), &paths_md(task, peers))
}

pub fn agent_name(agent: Agent) -> String {
    agent.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn kickoffs_briefs_and_launch_arguments_have_only_printable_text_and_newlines() {
        let exe = Path::new("/Applications/Treadle.app/Contents/MacOS/treadle");
        for reviewing in [false, true] {
            let file = if reviewing { "TASK-t537.md" } else { "TASK.md" };
            let prompt = if reviewing {
                review_kickoff(file)
            } else {
                kickoff(file)
            };
            let brief = brief_text(exe, "t537", Path::new("/worktree"), file, reviewing);
            for agent in [Agent::Claude, Agent::Codex] {
                let mut extra = Vec::new();
                persistent_args(
                    agent,
                    exe,
                    "t537",
                    Path::new("/worktree"),
                    Some(file),
                    false,
                    reviewing,
                    &mut extra,
                )
                .await
                .unwrap();
                let (args, typed) = launch_arguments(agent, exe, &extra, Some(&prompt));
                for text in args.iter().chain(typed.iter()).chain([&prompt, &brief]) {
                    assert!(
                        text.chars()
                            .all(|ch| ch == '\n' || ch == ' ' || ch.is_ascii_graphic()),
                        "nonprintable launch text: {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_claude_sessions_disable_the_autoupdater_in_the_child_environment() {
        for agent in [Agent::Claude, Agent::Codex, Agent::Smith, Agent::Shell] {
            let env = session_env(
                agent,
                "t1",
                Path::new("/"),
                Path::new("/bin/treadle"),
                &Default::default(),
                &Default::default(),
            );
            if agent == Agent::Claude {
                let values: Vec<_> = env
                    .iter()
                    .filter(|(key, _)| key == "DISABLE_AUTOUPDATER")
                    .collect();
                assert_eq!(values.len(), 1);
                assert_eq!(values[0].1, "1");
            } else {
                assert_eq!(
                    env.iter()
                        .find(|(key, _)| key == "DISABLE_AUTOUPDATER")
                        .map(|(_, value)| value.clone()),
                    std::env::var("DISABLE_AUTOUPDATER").ok()
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn fake_codex_never_prompts_for_updates_on_launch_or_resume() {
        for resume in [false, true] {
            let session = Session {
                agent: Agent::Codex,
                id: "saved".into(),
            };
            let extra = session_args(Agent::Codex, &[], Some(&session), resume).unwrap();
            let (args, _) = launch_arguments(
                Agent::Codex,
                Path::new("/bin/treadle"),
                &extra,
                (!resume).then_some("kickoff"),
            );
            let output = std::process::Command::new("/bin/sh").args([
                "-c", "for arg do if [ \"$arg\" = check_for_update_on_startup=false ]; then printf ready; exit 0; fi; done; printf 'Update available'; exit 1", "fake-codex"
            ]).args(args).output().unwrap();
            assert!(output.status.success());
            assert_eq!(output.stdout, b"ready");
        }
    }

    #[test]
    fn unsupported_approval_tiers_never_run_under_their_label() {
        let pi = crate::adapters::Registry::default()
            .get("pi".parse().unwrap())
            .unwrap();
        for tier in [Approval::Ask, Approval::Auto, Approval::Yolo] {
            assert!(
                checked_approval_args(&pi, &[], tier, false, false)
                    .unwrap_err()
                    .to_string()
                    .contains("pi has no approval layer; enable allow_yolo")
            );
            assert_eq!(
                checked_approval_args(&pi, &[], tier, true, false)
                    .unwrap()
                    .1,
                Approval::Yolo
            );
        }
        assert!(
            checked_approval_args(&pi, &[], Approval::Yolo, true, true)
                .unwrap_err()
                .to_string()
                .contains("read_only reviewers")
        );
    }

    #[test]
    fn grok_approval_modes_strip_overrides_and_refuse_read_only() {
        let grok = crate::adapters::Registry::default()
            .get("grok".parse().unwrap())
            .unwrap();
        for (tier, expected) in [
            (Approval::Ask, vec!["--permission-mode", "default"]),
            (Approval::Auto, vec!["--permission-mode", "auto"]),
            (Approval::Yolo, vec!["--always-approve"]),
        ] {
            let extra = [
                "--always-approve",
                "--permission-mode=bypassPermissions",
                "--allow",
                "Bash(*)",
                "--sandbox",
                "off",
            ]
            .map(str::to_owned);
            let extra = if tier == Approval::Ask {
                &[][..]
            } else {
                &extra[..]
            };
            let (args, actual) = checked_approval_args(&grok, extra, tier, true, false).unwrap();
            assert_eq!(args, expected);
            assert_eq!(actual, tier);
        }
        for deny in ["--deny", "--disallowedTools"] {
            let extra = [deny.to_string(), "Bash(rm *)".into()];
            assert_eq!(
                checked_approval_args(&grok, &extra, Approval::Auto, false, false)
                    .unwrap()
                    .0,
                [deny, "Bash(rm *)", "--permission-mode", "auto"]
            );
        }
        assert!(checked_approval_args(&grok, &[], Approval::Auto, false, true).is_err());
    }

    #[test]
    fn child_path_skips_both_cmux_wrapper_directories() {
        assert_eq!(
            clean_agent_path(
                Path::new("/app/treadle"),
                "/home/.cmuxterm/cmux-cli-shims:/Applications/cmux.app/Contents/Resources/bin/:/node/bin:/usr/bin"
            ),
            "/app:/node/bin:/usr/bin"
        );
    }

    /// Builds a child environment from fixture names and returns only the names it kept.
    fn kept(vars: &[&str], lists: &AgentEnv, pass: &[&str]) -> Vec<String> {
        let vars = vars
            .iter()
            .map(|name| (name.to_string(), "fixture".to_string()));
        let pass: Vec<String> = pass.iter().map(|name| name.to_string()).collect();
        inherit(
            vars,
            Path::new("/bin/treadle"),
            &Default::default(),
            lists,
            &pass,
        )
        .into_iter()
        .map(|(name, _)| name)
        .collect()
    }

    fn lists(allow: &[&str], block: &[&str]) -> AgentEnv {
        AgentEnv {
            allow: allow.iter().map(|name| name.to_string()).collect(),
            block: block.iter().map(|name| name.to_string()).collect(),
        }
    }

    #[test]
    fn children_keep_shell_settings_but_not_secrets_or_parent_markers() {
        let blocked = [
            "SUPABASE_ANON_KEY",
            "TWENTYFIRST_API_KEY",
            "FOO_TOKEN",
            "CMUX_X",
            "CLAUDECODE",
            "stripe_secret",
            "AWS_SECRET_ACCESS_KEY",
            "DEPLOY_PRIVATE_KEY_PEM",
            "DB_PASSWORD",
            "SERVICE_APIKEY",
        ];
        let passed = [
            "SSH_AUTH_SOCK",
            "RUSTC_WRAPPER",
            "ZDOTDIR",
            "ENV",
            "XDG_DATA_DIRS",
            "FORGE_SERVER",
            "HOME",
            "TOKENIZERS_PARALLELISM",
        ];
        let names = kept(
            &[&blocked[..], &passed[..]].concat(),
            &AgentEnv::default(),
            &[],
        );
        for name in blocked {
            assert!(!names.iter().any(|kept| kept == name), "{name} passed");
        }
        for name in passed {
            assert!(names.iter().any(|kept| kept == name), "{name} dropped");
        }
    }

    #[test]
    fn allow_beats_block_but_never_rescues_parent_markers() {
        let vars = [
            "FOO_TOKEN",
            "FOO_SETTING",
            "FORGE_SERVER",
            "CLAUDECODE",
            "CMUX_X",
        ];
        let names = kept(
            &vars,
            &lists(
                &["foo_token", "CLAUDECODE", "CMUX_*"],
                &["FOO_*", "FORGE_*"],
            ),
            &[],
        );
        let inherited: Vec<_> = vars
            .into_iter()
            .filter(|name| names.iter().any(|kept| kept == name))
            .collect();
        assert_eq!(inherited, ["FOO_TOKEN"]);
    }

    #[test]
    fn an_adapter_alone_receives_its_declared_credentials() {
        let codex = crate::adapters::Registry::default()
            .get(Agent::Codex)
            .unwrap();
        assert!(codex.pass_env.iter().any(|name| name == "OPENAI_API_KEY"));
        let pass: Vec<&str> = codex.pass_env.iter().map(String::as_str).collect();
        let vars = ["OPENAI_API_KEY", "ANTHROPIC_API_KEY"];
        assert!(kept(&vars, &AgentEnv::default(), &pass).contains(&"OPENAI_API_KEY".into()));
        assert!(!kept(&vars, &AgentEnv::default(), &pass).contains(&"ANTHROPIC_API_KEY".into()));
        let shell = crate::adapters::Registry::default()
            .get(Agent::Shell)
            .unwrap();
        assert!(shell.pass_env.is_empty());
        assert!(!kept(&vars, &AgentEnv::default(), &[]).contains(&"OPENAI_API_KEY".into()));
        assert!(
            kept(&vars, &lists(&["OPENAI_API_KEY"], &[]), &[]).contains(&"OPENAI_API_KEY".into())
        );
    }

    #[test]
    fn child_path_comes_from_the_supplied_environment() {
        let env = inherit(
            [(
                "PATH".to_string(),
                "/home/.cmuxterm/cmux-cli-shims:/usr/bin".to_string(),
            )],
            Path::new("/app/treadle"),
            &Default::default(),
            &AgentEnv::default(),
            &[],
        );
        let paths: Vec<_> = env.iter().filter(|(name, _)| name == "PATH").collect();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].1, "/app:/usr/bin");
    }

    #[test]
    fn name_globs_match_case_insensitively_with_star_runs() {
        for (pattern, name, matches) in [
            ("*_TOKEN", "github_token", true),
            ("*_TOKEN", "TOKEN", false),
            ("*_SECRET_*", "AWS_SECRET_ACCESS_KEY", true),
            ("*_SECRET_*", "AWS_SECRET", false),
            ("*_ACCESS_KEY*", "AWS_ACCESS_KEY_ID", true),
            ("FORGE_*", "FORGE_SERVER", true),
            ("FORGE_*", "XFORGE_SERVER", false),
            ("FOO_TOKEN", "FOO_TOKEN", true),
            ("FOO_TOKEN", "FOO_TOKENS", false),
            ("A*B*A", "ABA", true),
            ("A*A", "A", false),
        ] {
            assert_eq!(glob(pattern, name), matches, "{pattern} {name}");
        }
    }

    #[test]
    fn claude_reviewers_run_in_auto_mode_not_plan_mode() {
        // Plan mode stops at "ready to execute?" and blocks unattended reviews.
        let claude = crate::adapters::Registry::default()
            .get("claude".parse().unwrap())
            .unwrap();
        let (args, _) = checked_approval_args(&claude, &[], Approval::Ask, false, true).unwrap();
        assert_eq!(args, ["--permission-mode", "auto"]);
    }

    #[test]
    fn terminal_environment_has_one_dark_hint_and_no_terminal_program() {
        let env = env(
            "t1",
            Path::new("/worktree"),
            Path::new("/bin/treadle"),
            &Default::default(),
            &Default::default(),
        );
        for (key, value) in [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("COLORFGBG", "15;0"),
        ] {
            let values: Vec<_> = env
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
                .collect();
            assert_eq!(values, [value]);
        }
        assert!(
            !env.iter()
                .any(|(k, _)| k == "TERM_PROGRAM" || k == "TERM_PROGRAM_VERSION")
        );
    }

    #[test]
    fn terminal_environment_uses_the_supplied_settings() {
        let terminal = crate::terminal_colors::TerminalSettings {
            term: "vt100".into(),
            colorterm: "24bit".into(),
            colorfgbg: "7;0".into(),
            ..Default::default()
        };
        let env = env(
            "t1",
            Path::new("/worktree"),
            Path::new("/bin/treadle"),
            &terminal,
            &Default::default(),
        );
        for (key, expected) in [
            ("TERM", "vt100"),
            ("COLORTERM", "24bit"),
            ("COLORFGBG", "7;0"),
        ] {
            assert_eq!(
                env.iter()
                    .filter(|(k, _)| k == key)
                    .map(|(_, v)| v.as_str())
                    .collect::<Vec<_>>(),
                [expected]
            );
        }
    }

    #[tokio::test]
    async fn manual_launches_have_no_brief_or_kickoff_but_keep_claude_hooks() {
        let exe = Path::new("/treadle-fixture/bin/treadle");
        for agent in [Agent::Claude, Agent::Codex, Agent::Smith] {
            let mut extra = vec!["--profile".into(), "chosen".into()];
            persistent_args(
                agent,
                exe,
                "t1",
                Path::new("/unused-manual-worktree"),
                None,
                false,
                false,
                &mut extra,
            )
            .await
            .unwrap();
            assert_eq!(extra, ["--profile", "chosen"]);
            let (args, typed) = launch_arguments(agent, exe, &extra, None);
            assert!(typed.is_none());
            assert!(!args.iter().any(|arg| arg.contains("append-system-prompt")
                || arg.contains("developer_instructions")
                || arg.contains("TASK.md")));
            if agent == Agent::Claude {
                assert_eq!(args[0], "--settings");
                let settings: serde_json::Value = serde_json::from_str(&args[1]).unwrap();
                assert!(settings["hooks"]["UserPromptSubmit"].is_array());
                assert!(settings["hooks"]["PreCompact"].is_array());
                assert_eq!(&args[2..], extra);
            } else if agent == Agent::Codex {
                assert_eq!(&args[..extra.len()], extra);
                assert_eq!(
                    &args[extra.len()..],
                    ["-c", "check_for_update_on_startup=false"]
                );
            } else {
                assert_eq!(args, extra);
            }
            let session = Session {
                agent,
                id: "saved".into(),
            };
            let extra = session_args(agent, &extra, Some(&session), true).unwrap();
            let (args, typed) = launch_arguments(agent, exe, &extra, None);
            assert!(typed.is_none());
            assert!(args.iter().any(|arg| arg == "saved"));
        }
    }

    #[tokio::test]
    async fn automatic_launches_keep_their_persistent_brief_and_kickoff() {
        let exe = Path::new("/treadle-fixture/bin/treadle");
        for agent in [Agent::Claude, Agent::Codex] {
            let mut extra = Vec::new();
            persistent_args(
                agent,
                exe,
                "t1",
                Path::new("/worktree"),
                Some("TASK.md"),
                false,
                false,
                &mut extra,
            )
            .await
            .unwrap();
            assert!(
                extra
                    .iter()
                    .any(|arg| arg.contains("Read .treadle/TASK.md"))
            );
            let (args, typed) = launch_arguments(agent, exe, &extra, Some("kickoff"));
            if agent == Agent::Codex {
                assert_eq!(args.last().map(String::as_str), Some("kickoff"));
                assert!(typed.is_none());
            } else {
                assert!(args.iter().any(|arg| arg == "--append-system-prompt"));
                assert_eq!(typed.as_deref(), Some("kickoff"));
            }
        }
        let (_, typed) = launch_arguments(Agent::Smith, exe, &[], Some("kickoff"));
        assert_eq!(typed.as_deref(), Some("kickoff"));
    }

    #[test]
    fn worker_brief_contains_board_prose_acceptance_and_added_steps_without_frontmatter() {
        let mut task = TaskRecord {
            id: "t1".into(),
            title: "Fix".into(),
            module: "core".into(),
            spec: Some(".treadle/tasks/fix.md".into()),
            prompt: "## Request\nPreserve *this* prose.\n\n## Deferred\nLater.\n".into(),
            acceptance: vec![crate::specs::Acceptance {
                id: "AC1".into(),
                text: "Works.\nAcross restarts.".into(),
            }],
            ..Default::default()
        };
        task.add_step("Planned".into(), None);
        task.add_step("Discovered by worker".into(), None);
        let brief = task_md(&task, Path::new("/bin/treadle"), None);
        assert!(brief.contains(&task.prompt));
        assert_eq!(
            crate::specs::parse_acceptance(&brief).unwrap(),
            task.acceptance
        );
        assert!(brief.contains("1. Planned\n2. Discovered by worker"));
        assert!(brief.contains("## Reporting progress (required)"));
        assert!(brief.contains("Edit only your module's paths"));
        assert!(brief.contains("stop and ask the lead first"));
        assert!(
            brief.contains(
                "For research, diagnosis or planning, finish with \"Plan the next work\""
            )
        );
        assert!(brief.contains("propose implementation steps for this branch"));
        assert!(brief.contains("submit with `'/bin/treadle' plan ready`, then stop for approval"));
        assert!(brief.contains("never leave follow-up only in a doc"));
        assert!(!brief.contains("type: task-spec"));
        assert!(!brief.contains("status: active"));
        assert!(brief.find("## Request").unwrap() < brief.find("## Acceptance").unwrap());
        assert!(brief.find("## Acceptance").unwrap() < brief.find("## Steps").unwrap());
    }

    #[test]
    fn reviewer_briefs_do_not_ask_for_commits() {
        let task = TaskRecord {
            id: "t2".into(),
            title: "Review".into(),
            profile: Some("codex".into()),

            review_of: Some("t1".into()),
            prompt: "Do not modify files or commit.".into(),
            ..Default::default()
        };
        let brief = task_md(&task, Path::new("/bin/treadle"), Some("A review profile"));
        assert!(brief.contains("Profile: `codex`\nA review profile"));
        assert!(!brief.contains("Role:"));
        assert!(!brief.contains("Commit only your own"));
        assert!(!brief.contains("Commit each finished step"));
        assert!(!brief.contains("## Reporting progress"));
    }

    #[test]
    fn unplanned_request_brief_requires_a_small_plan_before_edits() {
        let brief = task_md(&TaskRecord::default(), Path::new("/bin/treadle"), None);
        assert!(brief.contains("Before editing files, add 2–6 commit-sized steps"));
        assert!(brief.contains("record assumptions in step 1's summary"));
        assert!(brief.contains("ask the human only when blocked"));
    }

    #[test]
    fn resume_flags_preserve_the_session_and_have_no_prompt_argument() {
        for (agent, expected) in [
            (Agent::Claude, vec!["--resume", "saved"]),
            (Agent::Codex, vec!["resume", "saved"]),
            (Agent::Smith, vec!["--resume", "saved"]),
        ] {
            let session = Session {
                agent,
                id: "saved".into(),
            };
            assert_eq!(
                session_args(agent, &[], Some(&session), true).unwrap(),
                expected
            );
        }
        let session = Session {
            agent: Agent::Claude,
            id: "uuid".into(),
        };
        assert_eq!(
            session_args(Agent::Claude, &[], Some(&session), false).unwrap(),
            ["--session-id", "uuid"]
        );
        assert!(session_args(Agent::Smith, &[], Some(&session), true).is_err());
        assert!(session_args(Agent::Codex, &[], None, true).is_err());
    }

    #[test]
    fn confirmed_approval_flags_and_yolo_downgrade() {
        assert_eq!(
            approval_flags(Agent::Claude, Approval::Auto),
            ["--permission-mode", "auto"]
        );
        assert_eq!(
            approval_flags(Agent::Codex, Approval::Auto),
            ["-a", "never", "-s", "workspace-write"]
        );
        assert_eq!(
            approval_flags(Agent::Smith, Approval::Auto),
            ["--approval", "ask"]
        );
        assert_eq!(
            approval_flags(Agent::Claude, Approval::Yolo),
            ["--dangerously-skip-permissions"]
        );
        assert_eq!(
            approval_flags(Agent::Codex, Approval::Yolo),
            ["--dangerously-bypass-approvals-and-sandbox"]
        );
        assert_eq!(approval_flags(Agent::Smith, Approval::Yolo), ["--yolo"]);
        let (args, mode) = approval_args(
            Agent::Codex,
            &[
                "--dangerously-bypass-approvals-and-sandbox".into(),
                "-m".into(),
                "test".into(),
            ],
            Approval::Yolo,
            false,
        );
        assert_eq!(mode, Approval::Auto);
        assert_eq!(args, ["-m", "test", "-a", "never", "-s", "workspace-write"]);
        let (args, mode) = approval_args(
            Agent::Claude,
            &["--dangerously-skip-permissions".into()],
            Approval::Auto,
            true,
        );
        assert_eq!(mode, Approval::Auto);
        assert_eq!(args, ["--permission-mode", "auto"]);
    }

    #[test]
    fn smith_instruction_overlay_preserves_other_settings_and_does_not_duplicate() {
        let config = "[profiles.code]\nmodel = 'existing'\ninstructions = '''old\ninstructions'''\n[other]\nkeep = true\n";
        let changed =
            smith_instructions(config, "code", "old instructions", "treadle brief").unwrap();
        assert!(changed.contains("model = 'existing'"));
        assert!(changed.contains("[other]\nkeep = true"));
        assert!(changed.contains("old instructions"));
        assert_eq!(changed.matches("instructions =").count(), 1);
        let again = smith_instructions(
            &changed,
            "code",
            "old instructions\n<!-- treadle:brief -->\nold brief",
            "new brief",
        )
        .unwrap();
        assert_eq!(again.matches("<!-- treadle:brief -->").count(), 1);
        assert!(again.contains("new brief"));
    }
}

pub fn computer_use_args(
    agent: Agent,
    enabled: bool,
    exe: &Path,
    task: &str,
    args: &mut Vec<String>,
) -> Result<()> {
    if !enabled {
        return Ok(());
    }
    let mcp_args = vec!["mcp", "--task", task];
    match agent {
        Agent::Claude => args.extend([
            "--mcp-config".into(),
            serde_json::json!({"mcpServers":{"treadle":{"command":exe,"args":mcp_args}}})
                .to_string(),
        ]),
        Agent::Codex => args.extend([
            "-c".into(),
            format!(
                "mcp_servers.treadle.command={}",
                serde_json::to_string(exe)?
            ),
            "-c".into(),
            format!(
                "mcp_servers.treadle.args={}",
                serde_json::to_string(&mcp_args)?
            ),
            "-c".into(),
            "mcp_servers.treadle.enabled=true".into(),
        ]),
        _ => {}
    }
    Ok(())
}
#[cfg(test)]
mod computer_use_tests {
    use super::*;
    #[test]
    fn mcp_is_opt_in_and_uses_explicit_task_for_shared_worktrees() {
        for agent in [Agent::Claude, Agent::Codex, Agent::Smith, Agent::Shell] {
            let mut args = vec![];
            computer_use_args(agent, false, Path::new("/a b/treadle"), "t7", &mut args).unwrap();
            assert!(args.is_empty());
            computer_use_args(agent, true, Path::new("/a b/treadle"), "t7", &mut args).unwrap();
            if matches!(agent, Agent::Claude | Agent::Codex) {
                assert!(args.join(" ").contains("--task"));
                assert!(args.join(" ").contains("t7"));
            } else {
                assert!(args.is_empty());
            }
        }
    }
}

#[cfg(test)]
mod wait_brief_tests {
    use super::*;

    #[test]
    fn resume_results_do_not_claim_files_are_already_in_the_worktree() {
        let task = TaskRecord {
            stage: Some(crate::model::WorkspaceStage {
                results: vec![crate::model::StageResult {
                    commit: Some("abc123".into()),
                    id: "peer".into(),
                    title: "Peer work".into(),
                    agent: "shell".into(),
                    summaries: vec!["Finished peer work".into()],
                    files: vec!["peer.rs".into()],
                    review: None,
                }],
                ..Default::default()
            }),
            ..Default::default()
        };
        let brief = task_md_with_peers(&task, Path::new("/bin/treadle"), None, &[]);
        assert!(!brief.contains("## Before you"));
        assert!(!brief.contains("peer.rs"));
        assert!(!kickoff("TASK.md").contains("Before you"));
    }
}
