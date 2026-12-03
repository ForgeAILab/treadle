#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod fixture_cleanup;
#[cfg(test)]
mod test_wait {
    include!("test_wait.rs");

    pub async fn timeout<F: std::future::Future>(
        future: F,
    ) -> Result<F::Output, tokio::time::error::Elapsed> {
        tokio::time::timeout(LIMIT, future).await
    }
    mod tests {
        use super::*;
        include!("test_wait_tests.rs");
    }
}
mod adapters;
mod agent_message;
mod agent_screen;
mod agents;
mod build_id;
mod check_slots;
mod client;
mod codex_questions;
mod collisions;
mod commit_guard;
mod config;
mod cua;
mod daemon;
mod evidence;
mod evidence_types;
mod file_location;
mod git;
mod guide;
mod interaction;
mod mcp;
mod memory;
mod merge;
mod model;
mod monitor;
mod path_ownership;
mod process_metrics;
mod profile_fallback;
mod profiles;
mod pty;
pub mod pty_host;
mod question_text;
mod review;
mod sessions;
mod shell_ports;
mod skills;
mod snap;
mod snapshot;
mod specs;
mod task_name;
mod task_specs;
mod terminal_colors;
mod terminal_history;
mod terminal_images;
mod terminal_modes;
#[path = "../app/vendor/gpui-cn/src/terminal/png.rs"]
mod terminal_png;
mod terminal_replies;
mod terminal_screen;
mod transport;
mod usage;
mod watch;
#[allow(dead_code)] // The shared contract also provides native-app presentation helpers.
mod workspace_status;
mod worktree_setup;
mod worktrees;

use anyhow::{Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use client::Client;
use daemon::terminals;
use model::*;
use serde_json::json;
use std::path::PathBuf;

/// Plan tree of tasks; each task is a CLI agent in its own git worktree.
#[derive(Parser)]
#[command(name = "treadle", version = build_id::BUILD_ID, disable_help_subcommand = true)]
struct Cli {
    /// Connect to this daemon socket before consulting the environment or project marker.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct Paths {
    /// Paths this agent owns (repeatable, relative to the workspace).
    #[arg(long)]
    owns: Vec<String>,
    /// Paths this agent may edit with other agents (repeatable).
    #[arg(long)]
    shares: Vec<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set a short display label for a workspace (up to 32 characters).
    Label {
        text: String,
        #[arg(long)]
        task: Option<String>,
    },
    /// Record and recall durable project and user knowledge.
    #[command(subcommand)]
    Memory(memory::Command),
    /// Attach terminal text or a fixture PNG to the current step.
    Capture(evidence::Args),
    /// Open a read-only file tab in the app.
    Open {
        path: String,
        #[arg(long)]
        task: Option<String>,
    },
    /// Run the checks applicable to this branch and record its tree.
    Check(merge::CheckArgs),
    /// Preview moving settled tasks into compressed storage; --apply keeps a backup and moves them.
    Archive {
        #[arg(long)]
        apply: bool,
    },
    /// Check and merge workspaces into the base, one at a time.
    Merge(merge::MergeArgs),
    /// Replace a shared overlap part with one self-contained commit, then check it.
    LandPart {
        sha: String,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        branch: Option<String>,
    },
    /// Drive app windows through the project daemon.
    #[command(subcommand)]
    Cua(cua::Action),
    /// Serve computer-use MCP tools over stdio.
    Mcp {
        #[arg(long)]
        task: Option<String>,
    },
    /// Capture exactly one app window to a PNG (requires Screen Recording).
    Snap(snap::Args),
    /// List agent and shell terminals in this project.
    Terminals(terminals::ListArgs),
    /// Open or close a workspace shell tab.
    #[command(subcommand)]
    Shell(terminals::ShellCmd),
    /// Start, stop or restart the workspace's configured app command.
    Run(terminals::RunArgs),
    /// Wait for screen text, its disappearance, or an idle terminal.
    Wait(terminals::WaitArgs),
    /// Install or remove skills that read the built-in agent guide.
    #[command(subcommand)]
    Skills(SkillsCmd),
    /// Print command help or the built-in agent guide (help agent [topic]).
    Help { command: Vec<String> },
    /// Inspect, validate or archive local specs without a running daemon.
    #[command(subcommand)]
    Spec(SpecCmd),
    /// Submit the verdict for the task this reviewer is inspecting.
    #[command(subcommand)]
    Review(ReviewCmd),
    /// Save the terminal and put a resumable agent to sleep.
    Hibernate { task: String },
    /// Resume a hibernated conversation without a new kickoff.
    Wake { task: String },
    /// List cached Treadle and native agent profiles.
    Profiles,
    /// Inspect agent CLI versions or explicitly update an idle CLI.
    #[command(subcommand)]
    Agents(daemon::agent_updates::Command),
    /// Run the daemon on a private Unix socket.
    #[command(name = "server", alias = "serve")]
    Serve {
        /// Run independently of the app lease.
        #[arg(long)]
        no_lease: bool,
        /// Seconds to stay idle without the app before stopping.
        #[arg(long)]
        lease_grace: Option<u64>,
        /// Also expose authenticated HTTP at this host:port.
        #[arg(long)]
        tcp: Option<String>,
        #[arg(long)]
        repo: Option<PathBuf>,
        /// Accepted for compatibility; opening a project never starts an agent.
        #[arg(long)]
        no_root: bool,
        /// Leave saved agents hibernated instead of restoring their processes.
        #[arg(long)]
        no_restore: bool,
    },
    /// Show the plan, hiding settled tasks by default.
    Status {
        #[arg(long)]
        task: Option<String>,
        #[arg(long, conflicts_with = "json")]
        evidence: bool,
        /// Print the full daemon state as JSON.
        #[arg(long)]
        json: bool,
        /// Include settled tasks in the text plan.
        #[arg(long)]
        all: bool,
        /// Print each task's full title below its short name.
        #[arg(long)]
        long: bool,
    },
    /// Show a task's steps, acceptance rulings and review in one call.
    Show {
        task: String,
        #[arg(long)]
        json: bool,
    },
    /// Print one line per board change until interrupted: tasks created, status
    /// changes, steps and reviews. Starting and working are shown only with --all.
    Watch {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        all: bool,
        /// Seconds between polls of the daemon.
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..))]
        interval: u64,
    },
    #[command(subcommand)]
    Task(TaskCmd),
    #[command(subcommand)]
    Workspace(WorkspaceCmd),
    /// Start an agent for a task in its own worktree. Extra args after `--` go to the agent.
    /// `root` starts an agent in Default. Profiles choose the launch recipe.
    Dispatch {
        #[command(flatten)]
        paths: Paths,
        #[arg(long)]
        force: bool,
        task: String,
        #[arg(long)]
        agent: Option<Agent>,
        #[arg(long)]
        profile: Option<String>,
        /// Run in this task's worktree, alongside its agent, instead of a new one.
        #[arg(long)]
        workspace: Option<String>,
        /// Start without copying local files or running the worktree setup command.
        #[arg(long)]
        skip_setup: bool,
        /// Start a new conversation instead of resuming the recorded session.
        #[arg(long)]
        fresh: bool,
        #[arg(last = true)]
        args: Vec<String>,
    },
    #[command(subcommand)]
    Step(StepCmd),
    /// Resume a workspace immediately, overriding its explicit wait.
    Start { task: String },
    /// Submit, approve or send back a workspace plan.
    #[command(subcommand)]
    Plan(PlanCmd),
    /// Print an agent or shell terminal screen.
    Peek(terminals::PeekArgs),
    /// Type text or special keys into an agent or shell terminal.
    Send(terminals::SendArgs),
    /// Deliver and verify a message using the agent's submission keys.
    Tell(daemon::tell::TellArgs),
    /// Tell an agent about a workspace overlap, once per files and risk.
    #[command(subcommand)]
    Overlap(OverlapCmd),
    /// Show what the task changed against its base commit.
    Diff {
        task: String,
        /// Include all changes in the shared worktree.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        stat: bool,
    },
    /// Attach this terminal to the task's agent. Ctrl-] detaches.
    Attach { task: String },
    /// Stop the task's agent process.
    Kill { task: String },
    /// Settle a task and stop its agent and shells, or clear the flag with --undo.
    Settle {
        task: String,
        #[arg(long)]
        undo: bool,
        /// Settle even when the worktree has uncommitted files.
        #[arg(long)]
        force: bool,
        /// Copy folder workspace changes to the main folder before settling.
        #[arg(long, conflicts_with = "undo")]
        copy_back: bool,
    },
    /// Free settled worktrees and delete their merged branches.
    Prune {
        /// List removals and estimated bytes without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Hook entry points for agents (internal).
    #[command(subcommand, hide = true)]
    Hook(HookCmd),
}

#[derive(clap::Args)]
struct SkillsOptions {
    /// Select Claude Code; no agent flags selects every confirmed location.
    #[arg(long)]
    claude: bool,
    /// Select Codex, if its bundled documentation confirms skills support.
    #[arg(long)]
    codex: bool,
    /// Override the home root; useful for an isolated installation or tests.
    #[arg(long)]
    dir: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum SkillsCmd {
    /// Install or refresh the three owned Treadle skills.
    Install(SkillsOptions),
    /// Remove only skill files marked as owned by Treadle.
    Uninstall(SkillsOptions),
    /// Inspect per-agent installation state without changing files.
    Status(SkillsOptions),
}

fn run_skills(cmd: SkillsCmd) -> Result<()> {
    let (action, options) = match cmd {
        SkillsCmd::Install(options) => (skills::Action::Install, options),
        SkillsCmd::Uninstall(options) => (skills::Action::Uninstall, options),
        SkillsCmd::Status(options) => (skills::Action::Status, options),
    };
    let outcome = skills::run(
        action,
        &skills::Locations::discover(options.dir)?,
        &std::env::current_exe()?,
        skills::Selection {
            claude: options.claude,
            codex: options.codex,
        },
    );
    if options.json {
        println!("{}", serde_json::to_string(&outcome.states)?);
    } else {
        for state in &outcome.states {
            println!(
                "{}: {}{}",
                state.agent,
                state.state.replace('_', " "),
                state
                    .reason
                    .as_ref()
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default()
            );
        }
    }
    outcome.check()
}

#[derive(Subcommand)]
enum SpecCmd {
    /// Move an unassigned task spec and its assets out of the active tasks folder.
    Archive {
        name: String,
        #[arg(long)]
        superseded: bool,
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },
    /// Report duplicate ids, dangling parent/dependency links and parent cycles.
    Validate {
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },
    /// List spec ids, types, statuses and repo-relative paths.
    List {
        #[arg(long, default_value = ".")]
        repo: PathBuf,
    },
}

async fn run_spec(cmd: SpecCmd) -> Result<()> {
    let (SpecCmd::Validate { repo } | SpecCmd::List { repo } | SpecCmd::Archive { repo, .. }) =
        &cmd;
    let root = git::repo_root(repo)
        .await
        .or_else(|_| std::fs::canonicalize(repo))?;
    if let SpecCmd::Archive {
        name, superseded, ..
    } = cmd
    {
        for entry in task_specs::archive_unassigned(&root, &name, superseded)? {
            println!("{}", entry.summary());
        }
        return Ok(());
    }
    let specs = specs::scan(&root);
    match cmd {
        SpecCmd::Validate { .. } => {
            let mut errors = specs::validate(&specs);
            errors.extend(task_specs::validate_inbox(&root, &specs)?);
            anyhow::ensure!(errors.is_empty(), "{}", errors.join("\n"));
            println!(
                "{} specs validated",
                specs.len() + task_specs::inbox(&root)?.len()
            );
        }
        SpecCmd::List { .. } => {
            for spec in specs {
                println!(
                    "{}\t{}\t{}\t{}",
                    spec.id,
                    spec.kind,
                    spec.status.as_deref().unwrap_or("—"),
                    spec.path
                );
            }
        }
        SpecCmd::Archive { .. } => unreachable!(),
    }
    Ok(())
}

#[derive(Subcommand)]
enum TaskCmd {
    /// Create a draft task.
    Create {
        #[arg(required_unless_present = "spec")]
        title: Option<String>,
        #[command(flatten)]
        paths: Paths,
        /// Optional branch and worktree slug, for example settings-zed.
        #[arg(long)]
        name: Option<String>,
        /// Repo-relative path to the task spec (defaults to .treadle/tasks/<name>.md).
        #[arg(long)]
        spec: Option<PathBuf>,
        #[arg(long, required_unless_present = "spec")]
        module: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long = "step")]
        steps: Vec<String>,
        #[arg(long, value_enum)]
        review: Option<ReviewMode>,
        /// Require approval of the task's plan before work starts.
        #[arg(long, value_enum)]
        approve_plan: Option<ReviewMode>,
        #[arg(long, default_value = "")]
        prompt: String,
    },
    /// Override automatic review for this task, including while it runs.
    Review {
        task: String,
        #[arg(value_enum)]
        enabled: ReviewMode,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ReviewMode {
    On,
    Off,
}

impl ReviewMode {
    fn enabled(self) -> bool {
        matches!(self, Self::On)
    }
}

#[derive(Subcommand)]
enum WorkspaceCmd {
    /// Create and dispatch a workspace with no planned steps (defaults to a shell).
    New {
        name: String,
        /// Request text, or - to read it from stdin. Blank starts an empty workspace.
        #[arg(long)]
        request: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        module: Option<String>,
        /// Allow a separate workspace when running inside a task.
        #[arg(long)]
        separate: bool,
        #[arg(long)]
        agent: Option<Agent>,
    },
    /// Start another agent alongside the agents in an existing workspace's worktree.
    Add {
        workspace: String,
        #[command(flatten)]
        paths: Paths,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        agent: Option<Agent>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = "")]
        prompt: String,
    },
    /// Print what a workspace did: time, steps, changes, tokens.
    Report { workspace: String },
    /// Pause idle coding agents until another workspace finishes, or cancel that wait.
    Wait {
        task: String,
        #[arg(long, required_unless_present = "cancel", conflicts_with = "cancel")]
        after: Option<String>,
        #[arg(long)]
        cancel: bool,
    },
}

#[derive(Subcommand)]
enum StepCmd {
    /// Mark a step in progress.
    Start {
        id: String,
        #[arg(long)]
        task: Option<String>,
    },
    /// Mark a step done.
    Done {
        id: String,
        #[arg(long)]
        capture: Vec<String>,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        verify: Option<String>,
        #[arg(long)]
        task: Option<String>,
    },
    /// Add a step to the plan.
    Add {
        #[arg(long, value_enum, default_value = "work")]
        kind: StepKind,
        title: String,
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        task: Option<String>,
    },
}

#[derive(Subcommand)]
enum OverlapCmd {
    Tell {
        task: String,
        #[arg(long)]
        peer: String,
    },
}

#[derive(Subcommand)]
enum PlanCmd {
    /// Submit your proposed steps and stop for approval.
    Ready {
        #[arg(long)]
        task: Option<String>,
        /// Committed plan document, relative to the task worktree. Repeat for several files.
        #[arg(long = "doc")]
        documents: Vec<String>,
    },
    Approve {
        task: String,
    },
    SendBack {
        task: String,
        #[arg(long)]
        note: String,
    },
}

#[derive(Subcommand)]
enum HookCmd {
    Claude,
    Guard {
        #[arg(long)]
        policy: PathBuf,
    },
}

#[derive(Subcommand)]
enum ReviewCmd {
    Pass {
        #[command(flatten)]
        message: ReviewMessage,
        #[command(flatten)]
        criteria: ReviewCriteria,
        #[command(flatten)]
        evidence: ReviewEvidence,
    },
    #[command(alias = "fail")]
    Changes {
        #[command(flatten)]
        message: ReviewMessage,
        #[command(flatten)]
        criteria: ReviewCriteria,
        #[command(flatten)]
        evidence: ReviewEvidence,
    },
}

#[derive(clap::Args)]
struct ReviewMessage {
    #[arg(long, required_unless_present = "task")]
    summary: Option<String>,
    #[arg(long, conflicts_with = "summary", requires = "task")]
    note: Option<String>,
    #[arg(long)]
    task: Option<String>,
}

#[derive(clap::Args)]
struct ReviewCriteria {
    #[arg(long = "pass")]
    passes: Vec<String>,
    #[arg(long = "fail")]
    failures: Vec<String>,
}

#[derive(clap::Args)]
struct ReviewEvidence {
    #[arg(long)]
    capture: Vec<String>,
    #[arg(long)]
    image: Vec<PathBuf>,
}

async fn run_review(cmd: ReviewCmd) -> Result<()> {
    let (verdict, message, criteria, evidence) = match cmd {
        ReviewCmd::Pass {
            message,
            criteria,
            evidence,
        } => (review::Verdict::Pass, message, criteria, evidence),
        ReviewCmd::Changes {
            message,
            criteria,
            evidence,
        } => (review::Verdict::Changes, message, criteria, evidence),
    };
    if let Some(task) = message.task {
        anyhow::ensure!(
            std::env::var_os("TREADLE_TASK").is_none(),
            "human review rounds cannot be submitted inside an agent (TREADLE_TASK is set)"
        );
        anyhow::ensure!(
            criteria.passes.is_empty()
                && criteria.failures.is_empty()
                && evidence.capture.is_empty()
                && evidence.image.is_empty(),
            "human reviews use --note; agent criteria and captures belong to agent reviews"
        );
        let client = Client::discover()?;
        anyhow::ensure!(
            task.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
                && !task.is_empty(),
            "invalid task id"
        );
        let _: TaskView = client.post(&format!("/api/tasks/{task}/review"), json!({"verdict":verdict,"note":message.note.or(message.summary).unwrap_or_default()})).await?;
        return Ok(());
    }
    let summary = message.summary.unwrap_or_default();
    if summary.trim().is_empty() {
        bail!("review summary must not be blank");
    }
    let task = std::env::var("TREADLE_TASK")
        .ok()
        .filter(|id| id != daemon::ROOT)
        .ok_or_else(|| anyhow::anyhow!("review verdicts must be sent from a reviewer task"))?;
    let dot = client::task_dir(&std::env::current_dir()?)
        .ok_or_else(|| anyhow::anyhow!("not inside a task worktree"))?;
    let file = client::events_file(&dot, Some(&task))
        .ok_or_else(|| anyhow::anyhow!("this worktree does not belong to the reviewer"))?;
    let brief = dot.join(model::brief_name(
        &task,
        client::marker(&dot)?.task_id != task,
    ));
    let text = match std::fs::read_to_string(&brief) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let criteria = review::parse_criteria(criteria.passes, criteria.failures)?;
    review::validate_criteria(&specs::parse_acceptance(&text)?, verdict, &criteria)?;
    if !evidence.capture.is_empty() || !evidence.image.is_empty() {
        let client = Client::discover()?;
        let mut requests: Vec<_> = evidence
            .capture
            .iter()
            .map(|s| evidence::terminal_request(s, None))
            .collect();
        for path in evidence.image {
            requests.push(evidence::image_request(&path)?);
        }
        for request in requests {
            let _: evidence::Evidence = client
                .post(
                    &format!("/api/tasks/{task}/evidence"),
                    serde_json::to_value(request)?,
                )
                .await?;
        }
    }
    client::submit_review(&dot, &file, &task, verdict, summary, criteria).await
}

#[tokio::main]
async fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    let cli = Cli::try_parse_from(&args).unwrap_or_else(|error| {
        if error.use_stderr() && args.get(1).is_some_and(|arg| arg == "wait") {
            let _ = error.print();
            std::process::exit(3);
        }
        error.exit()
    });
    if let Some(socket) = &cli.socket {
        let _ = transport::SOCKET_OVERRIDE.set(socket.clone());
    }
    let is_tell = matches!(&cli.cmd, Cmd::Tell(_));
    let error_code = if matches!(&cli.cmd, Cmd::Wait(_)) {
        3
    } else {
        1
    };
    if let Err(e) = run(cli).await {
        if is_tell {
            if daemon::tell::unverified(&e) {
                std::process::exit(5);
            }
            if !daemon::tell::failed(&e) {
                println!("failed: {e:#}");
            }
            std::process::exit(4);
        }
        eprintln!("treadle: {e:#}");
        // A server's last lines (its exit record or this error) reach server.log.
        daemon::log_file::flush();
        std::process::exit(terminals::exit_code(&e).unwrap_or(error_code));
    }
    daemon::log_file::flush();
}

async fn run(cli: Cli) -> Result<()> {
    if matches!(
        &cli.cmd,
        Cmd::Workspace(WorkspaceCmd::New {
            separate: false,
            ..
        })
    ) && let Some(task) = std::env::var_os("TREADLE_TASK")
    {
        bail!(
            "side work belongs in your task's workspace; use treadle shell new {} --title <what>, then send and peek, and shell close when finished. Use workspace new --separate only when the brief asks for a separate workspace.",
            task.to_string_lossy()
        );
    }
    match cli.cmd {
        Cmd::Capture(args) => evidence::run(args).await,
        Cmd::Cua(action) => cua::run(action).await,
        Cmd::Mcp { task } => mcp::serve(task).await,
        Cmd::Snap(args) => {
            println!("{}", snap::run(args)?.display());
            Ok(())
        }
        Cmd::Skills(cmd) => run_skills(cmd),
        Cmd::Help { command } => {
            if command.first().is_some_and(|s| s == "agent") {
                anyhow::ensure!(command.len() <= 2, "usage: treadle help agent [topic]");
                print!(
                    "{}",
                    guide::render(
                        &std::env::current_exe()?,
                        command.get(1).map(String::as_str)
                    )?
                );
            } else {
                let mut help = Cli::command();
                for name in command {
                    help = help
                        .find_subcommand(&name)
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("unknown command {name:?}"))?;
                }
                help.print_help()?;
                println!();
            }
            Ok(())
        }
        Cmd::Spec(cmd) => run_spec(cmd).await,
        Cmd::Review(cmd) => run_review(cmd).await,
        Cmd::Serve {
            no_lease,
            lease_grace,
            tcp,
            repo,
            no_root,
            no_restore,
        } => {
            // Timestamps and rotates server.log before the first line.
            daemon::log_file::install();
            daemon::serve(
                repo.as_deref(),
                tcp.as_deref(),
                !no_root,
                !no_restore,
                no_lease,
                lease_grace,
            )
            .await
        }
        Cmd::Hook(HookCmd::Guard { policy }) => commit_guard::check(&policy).await,
        Cmd::Hook(HookCmd::Claude) => {
            // A hook must never break the agent's turn.
            let _ = client::claude_hook();
            Ok(())
        }
        Cmd::Memory(command) => memory::run(command).await,
        Cmd::Step(step) => run_step(step).await,
        Cmd::Plan(plan) => run_plan(plan).await,
        Cmd::Label { text, task } => run_label(text, task).await,
        // Waits for a daemon that is not up yet instead of failing discovery.
        Cmd::Watch {
            task,
            json,
            all,
            interval,
        } => watch::run(task, json, all, std::time::Duration::from_secs(interval)).await,
        cmd => {
            let c = Client::discover()?;
            match cmd {
                Cmd::Open { path, task } => {
                    let location = file_location::parse(&path);
                    let path = std::env::current_dir()?.join(&location.path);
                    let task = task.or_else(|| std::env::var("TREADLE_TASK").ok());
                    let result: serde_json::Value = c.post("/api/open", json!({"path": path, "task": task, "line": location.line, "column": location.column})).await?;
                    println!(
                        "Opened {}:{}",
                        result["path"].as_str().unwrap_or("file"),
                        location.line
                    );
                }
                Cmd::Check(args) => merge::check_cli(&c, args).await?,
                Cmd::Merge(args) => daemon::merges::run_cli(&c, args).await?,
                Cmd::LandPart { sha, task, branch } => {
                    c.land_part(&evidence::task(task)?, &sha, branch.as_deref())
                        .await?
                }
                Cmd::Terminals(args) => terminals::list(&c, args).await?,
                Cmd::Shell(cmd) => terminals::shell(&c, cmd).await?,
                Cmd::Run(args) => terminals::run(&c, args).await?,
                Cmd::Wait(args) => terminals::wait(&c, args).await?,
                Cmd::Hibernate { task } => {
                    let t: TaskView = c
                        .post(&format!("/api/tasks/{task}/hibernate"), json!({}))
                        .await?;
                    println!("{} {:?}", t.id, t.status);
                }
                Cmd::Wake { task } => {
                    let t: TaskView = c
                        .post(&format!("/api/tasks/{task}/wake"), json!({}))
                        .await?;
                    println!("{} {:?}", t.id, t.status);
                }
                Cmd::Profiles => {
                    let profiles: Vec<config::ProfileView> = c.get("/api/profiles").await?;
                    for p in profiles {
                        println!(
                            "{}  {}  {}  {}  {:?}  {}  {}",
                            p.name,
                            p.source,
                            agents::agent_name(p.agent),
                            p.model.as_deref().unwrap_or("—"),
                            p.approval,
                            if p.enabled { "enabled" } else { "disabled" },
                            p.about
                        );
                    }
                }
                Cmd::Status {
                    json,
                    all,
                    long,
                    task,
                    evidence,
                } => {
                    let state: StateView = c.get("/api/state").await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&state)?);
                    } else {
                        if let Some(id) = &task {
                            let selected = state
                                .tasks
                                .iter()
                                .chain(std::iter::once(&state.root))
                                .find(|t| &t.id == id)
                                .ok_or_else(|| anyhow::anyhow!("unknown task {id}"))?;
                            print!("{}", client::status_task_text(selected, long));
                        } else {
                            client::print_state(&state, all, long);
                        }
                        if evidence {
                            evidence::print(&c, &evidence::task(task)?).await?;
                        }
                    }
                }
                Cmd::Show { task, json } => {
                    let task: TaskView = c.get(&format!("/api/tasks/{task}")).await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&task)?);
                    } else {
                        print!("{}", client::task_text(&task));
                    }
                }
                Cmd::Task(TaskCmd::Create {
                    paths,
                    title,
                    name,
                    spec,
                    module,
                    profile,
                    steps,
                    review,
                    approve_plan,
                    prompt,
                }) => {
                    let t: TaskView = c.post("/api/tasks", json!({"owns": paths.owns, "shares": paths.shares, "title": title.unwrap_or_default(), "name": name, "spec_file": spec, "module": module.unwrap_or_default(), "profile": profile, "steps": steps, "prompt": prompt, "review": review.map(ReviewMode::enabled), "approve_plan": approve_plan.map(ReviewMode::enabled)})).await?;
                    println!("{}", t.id);
                }
                Cmd::Task(TaskCmd::Review { task, enabled }) => {
                    let _: TaskView = c
                        .post(
                            &format!("/api/tasks/{task}/review"),
                            json!({"enabled":enabled.enabled()}),
                        )
                        .await?;
                    println!(
                        "{task}: review {}",
                        if enabled.enabled() { "on" } else { "off" }
                    );
                }
                Cmd::Tell(args) => daemon::tell::run(&c, args).await?,
                Cmd::Overlap(OverlapCmd::Tell { task, peer }) => {
                    let sender = std::env::var("TREADLE_TASK").ok();
                    anyhow::ensure!(
                        sender.as_deref().is_none_or(|sender| sender == "root"),
                        "Only the lead or the user can message other agents. Write your question in your own terminal."
                    );
                    let _: TaskView = c
                        .post(
                            &format!("/api/tasks/{task}/overlaps/{peer}/tell"),
                            json!({"sender":sender}),
                        )
                        .await?;
                    println!("Overlap notice requested for {task} about {peer}.");
                }
                Cmd::Agents(command) => daemon::agent_updates::run(&c, command).await?,
                Cmd::Dispatch {
                    paths,
                    force,
                    task,
                    agent,
                    profile,
                    workspace,
                    skip_setup,
                    fresh,
                    args,
                } => {
                    let t: TaskView = c
                        .post(
                            &format!("/api/tasks/{task}/dispatch"),
                            json!({"force": force, "owns": (!paths.owns.is_empty()).then_some(paths.owns), "shares": (!paths.shares.is_empty()).then_some(paths.shares), "agent": agent, "profile": profile, "args": args, "workspace": workspace, "skip_setup": skip_setup, "fresh": fresh, "sender": std::env::var("TREADLE_TASK").ok()}),
                        )
                        .await?;
                    print_dispatched(&t);
                    if t.prompt.contains("treadle check")
                        && c.get::<serde_json::Value>("/api/config")
                            .await
                            .is_ok_and(|config| config["merge"]["check"].is_null())
                    {
                        eprintln!("{}", merge::dispatch_warning(&t.id));
                    }
                }
                Cmd::Workspace(WorkspaceCmd::Add {
                    paths,
                    force,
                    workspace,
                    agent,
                    profile,
                    title,
                    prompt,
                }) => {
                    let t: TaskView = c
                        .post(
                            &format!("/api/tasks/{workspace}/agents"),
                            json!({"force": force, "owns": paths.owns, "shares": paths.shares, "agent": agent, "profile": profile, "title": title, "prompt": prompt}),
                        )
                        .await?;
                    print_dispatched(&t);
                }
                Cmd::Workspace(WorkspaceCmd::Report { workspace }) => {
                    let r: serde_json::Value =
                        c.get(&format!("/api/tasks/{workspace}/report")).await?;
                    println!("{}", serde_json::to_string_pretty(&r)?);
                }
                Cmd::Start { task } => {
                    let task: TaskView = c
                        .post(&format!("/api/tasks/{task}/start"), json!({}))
                        .await?;
                    print_dispatched(&task);
                }
                Cmd::Workspace(WorkspaceCmd::Wait {
                    task,
                    after,
                    cancel,
                }) => {
                    let task: TaskView = c
                        .post(
                            &format!("/api/tasks/{task}/wait"),
                            json!({"after":after,"cancel":cancel}),
                        )
                        .await?;
                    print!("{}", client::status_task_text(&task, false));
                }
                Cmd::Workspace(WorkspaceCmd::New {
                    name,
                    agent,
                    request,
                    profile,
                    branch,
                    module,
                    ..
                }) => {
                    let prompt = request_text(request, &mut std::io::stdin())?;
                    let t: TaskView = c
                        .post("/api/workspaces", json!({"name": name, "agent": agent, "prompt": prompt, "profile": profile, "branch": branch, "module": module}))
                        .await?;
                    print_dispatched(&t);
                }
                Cmd::Peek(args) => terminals::peek(&c, args).await?,
                Cmd::Send(args) => terminals::send(&c, args).await?,
                Cmd::Diff { task, stat, all } => {
                    let d: DiffView = c
                        .get(&if all {
                            format!("/api/tasks/{task}/diff?all=true")
                        } else {
                            format!("/api/tasks/{task}/diff")
                        })
                        .await?;
                    if stat {
                        for f in &d.files {
                            let tag = if f.untracked { " (new)" } else { "" };
                            println!(
                                "{:>5} {:>5}  {}{tag}",
                                format!("+{}", f.insertions),
                                format!("−{}", f.deletions),
                                f.path
                            );
                        }
                        println!(
                            "{} files, +{} −{}",
                            d.stat.files, d.stat.insertions, d.stat.deletions
                        );
                    } else {
                        print!("{}", d.patch);
                    }
                }
                Cmd::Attach { task } => client::attach(&c, &task).await?,
                Cmd::Kill { task } => {
                    let t: TaskView = c
                        .post(&format!("/api/tasks/{task}/kill"), json!({}))
                        .await?;
                    println!("{} {:?}", t.id, t.status);
                }
                Cmd::Settle {
                    task,
                    undo,
                    force,
                    copy_back,
                } => {
                    let t: TaskView = c
                        .post(
                            &format!("/api/tasks/{task}/settle"),
                            json!({"settled": !undo, "force": force, "copy_back": copy_back}),
                        )
                        .await?;
                    println!("{} {:?}", t.id, t.status);
                    if let Some(cleanup) = t.cleanup {
                        println!("{cleanup}");
                    }
                }
                Cmd::Prune { dry_run } => {
                    let report: PruneReport =
                        c.post("/api/prune", json!({"dry_run": dry_run})).await?;
                    print_prune(&report);
                }
                Cmd::Archive { apply } => c.archive(apply).await?,
                Cmd::Serve { .. }
                | Cmd::Cua(_)
                | Cmd::Mcp { .. }
                | Cmd::Snap(_)
                | Cmd::Capture(_)
                | Cmd::Skills(_)
                | Cmd::Help { .. }
                | Cmd::Hook(_)
                | Cmd::Memory(_)
                | Cmd::Step(_)
                | Cmd::Plan(_)
                | Cmd::Label { .. }
                | Cmd::Review(_)
                | Cmd::Spec(_)
                | Cmd::Watch { .. } => {
                    unreachable!()
                }
            }
            Ok(())
        }
    }
}

fn print_prune(report: &PruneReport) {
    let mut worktrees = 0;
    let mut branches = 0;
    let mut bytes = 0;
    for task in &report.tasks {
        println!("{}:", task.task);
        if task.remove_worktree {
            worktrees += 1;
            bytes += task.bytes;
            println!(
                "  {} worktree {} ({} bytes)",
                if report.dry_run {
                    "would remove"
                } else {
                    "removed"
                },
                task.worktree
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
                task.bytes
            );
        }
        if task.remove_branch {
            branches += 1;
            println!(
                "  {} branch {}",
                if report.dry_run {
                    "would delete"
                } else {
                    "deleted"
                },
                task.branch.as_deref().unwrap_or_default()
            );
        }
        if !task.reason.is_empty() {
            println!("  {}", task.reason);
        }
    }
    println!(
        "{}: {worktrees} worktrees, {branches} merged branches, {bytes} bytes ({:.2} GiB estimated)",
        if report.dry_run {
            "Would free"
        } else {
            "Freed"
        },
        bytes as f64 / 1_073_741_824.0
    );
}

fn request_text(request: Option<String>, input: &mut impl std::io::Read) -> anyhow::Result<String> {
    match request.as_deref() {
        Some("-") => {
            let mut text = String::new();
            input.read_to_string(&mut text)?;
            Ok(text)
        }
        _ => Ok(request.unwrap_or_default()),
    }
}

fn print_dispatched(task: &TaskView) {
    for warning in &task.warnings {
        eprintln!("warning: {warning}");
    }
    if let Some(reason) = &task.starting_reason {
        if reason == "Waiting for a slot" {
            println!("{} Queued: {reason}", task.id);
        } else {
            println!("{} Starting: {reason}", task.id);
        }
        return;
    }
    if task.status == model::TaskStatus::SettingUp {
        println!(
            "{} Setting up… (see treadle status or treadle watch --task {})",
            task.id, task.id
        );
        return;
    }
    println!(
        "{} dispatched to {} in {}",
        task.id,
        task.agent
            .map(agents::agent_name)
            .unwrap_or_else(|| "?".into()),
        task.worktree
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    );
}

/// Inside a task worktree, steps go through the file channel (works in any sandbox);
/// elsewhere `--task` is required and the daemon is called directly.
async fn run_label(text: String, task: Option<String>) -> Result<()> {
    task_name::validate_label(&text).map_err(anyhow::Error::msg)?;
    let wanted = task.or_else(|| std::env::var("TREADLE_TASK").ok());
    if let Some(dot) = client::task_dir(&std::env::current_dir()?) {
        if let Some(file) = client::events_file(&dot, wanted.as_deref()) {
            client::append_event(&dot, &file, &AgentEvent::Label { text })?;
            return Ok(());
        }
    }
    let task =
        wanted.ok_or_else(|| anyhow::anyhow!("not inside a task worktree; pass --task <id>"))?;
    let _: TaskView = Client::discover()?
        .patch(&format!("/api/tasks/{task}"), json!({"label":text}))
        .await?;
    Ok(())
}

async fn run_plan(cmd: PlanCmd) -> Result<()> {
    let (task, action, body) = match cmd {
        PlanCmd::Ready { task, documents } => {
            let dot = client::task_dir(&std::env::current_dir()?);
            let wanted = task
                .or_else(|| std::env::var("TREADLE_TASK").ok())
                .or_else(|| {
                    dot.as_ref()
                        .and_then(|dot| client::marker(dot).ok())
                        .map(|marker| marker.task_id)
                });
            let offset = dot.as_ref().and_then(|dot| {
                client::events_file(dot, wanted.as_deref())
                    .and_then(|file| std::fs::metadata(dot.join(file)).ok())
                    .map(|meta| meta.len())
            });
            (
                wanted
                    .ok_or_else(|| anyhow::anyhow!("pass --task or run inside a task worktree"))?,
                "ready",
                json!({"events_through":offset,"documents":documents}),
            )
        }
        PlanCmd::Approve { task } => (task, "approve", json!({})),
        PlanCmd::SendBack { task, note } => (task, "send-back", json!({"note":note})),
    };
    let _: TaskView = Client::discover()?
        .post(&format!("/api/tasks/{task}/plan/{action}"), body)
        .await?;
    println!("Plan {action}: {task}");
    Ok(())
}

async fn run_step(cmd: StepCmd) -> Result<()> {
    if let StepCmd::Done {
        id, capture, task, ..
    } = &cmd
    {
        if !capture.is_empty() {
            let task = evidence::task(task.clone())?;
            let client = Client::discover()?;
            for value in capture {
                let _: evidence::Evidence = client
                    .post(
                        &format!("/api/tasks/{task}/evidence"),
                        serde_json::to_value(evidence::terminal_request(value, Some(id.clone())))?,
                    )
                    .await?;
            }
        }
    }
    let task_flag = match &cmd {
        StepCmd::Start { task, .. } | StepCmd::Done { task, .. } | StepCmd::Add { task, .. } => {
            task.clone()
        }
    };
    // Root has no steps; its guests report locally through their own events files.
    let wanted = task_flag
        .clone()
        .or_else(|| std::env::var("TREADLE_TASK").ok());
    let local = client::task_dir(&std::env::current_dir()?).and_then(|dot| {
        if client::marker(&dot).is_ok_and(|m| m.task_id == daemon::ROOT)
            && wanted.as_deref().is_none_or(|task| task == daemon::ROOT)
        {
            return None;
        }
        let file = client::events_file(&dot, wanted.as_deref())?;
        Some((dot, file))
    });
    if let Some((dot, file)) = local {
        let event = match cmd {
            StepCmd::Start { id, .. } => AgentEvent::Step {
                id,
                status: Some(StepStatus::InProgress),
                summary: None,
                verification: None,
                note: None,
            },
            StepCmd::Done {
                id,
                summary,
                verify,
                ..
            } => AgentEvent::Step {
                id,
                status: Some(StepStatus::Done),
                summary,
                verification: verify,
                note: None,
            },
            StepCmd::Add {
                kind, title, after, ..
            } => AgentEvent::StepAdd { kind, title, after },
        };
        client::append_event(&dot, &file, &event)?;
        return Ok(());
    }
    let Some(task) = task_flag else {
        bail!("not inside a task worktree; pass --task <id>");
    };
    let c = Client::discover()?;
    match cmd {
        StepCmd::Start { id, .. } => {
            let _: Step = c
                .patch(
                    &format!("/api/tasks/{task}/steps/{id}"),
                    json!({"status": "in_progress"}),
                )
                .await?;
        }
        StepCmd::Done {
            id,
            summary,
            verify,
            ..
        } => {
            let _: Step = c
                .patch(
                    &format!("/api/tasks/{task}/steps/{id}"),
                    json!({"status": "done", "summary": summary, "verification": verify}),
                )
                .await?;
        }
        StepCmd::Add {
            kind, title, after, ..
        } => {
            let s: Step = c
                .post(
                    &format!("/api/tasks/{task}/steps"),
                    json!({"title": title, "after": after, "kind": kind, "sender": std::env::var("TREADLE_TASK").ok()}),
                )
                .await?;
            println!("{task}.{}", s.id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn archive_is_a_dry_run_until_apply_is_explicit() {
        use clap::Parser;
        for (args, expected) in [
            (vec!["treadle", "archive"], false),
            (vec!["treadle", "archive", "--apply"], true),
        ] {
            let cli = super::Cli::try_parse_from(args).unwrap();
            assert!(matches!(cli.cmd,super::Cmd::Archive {apply} if apply == expected));
        }
    }

    #[test]
    fn review_accepts_rulings_with_repeatable_terminal_captures_and_images() {
        use clap::Parser;
        for verdict in ["pass", "changes"] {
            let mut args = vec![
                "treadle",
                "review",
                verdict,
                "--summary",
                "Verified",
                "--pass",
                "AC1",
                "--capture",
                "root.1=Tests",
                "--capture",
                "root.2",
                "--image",
                "fixture.png",
            ];
            if verdict == "changes" {
                args.extend(["--fail", "AC2: needs repair"]);
            }
            let cli = super::Cli::try_parse_from(args).unwrap();
            let (criteria, evidence) = match cli.cmd {
                super::Cmd::Review(
                    super::ReviewCmd::Pass {
                        criteria, evidence, ..
                    }
                    | super::ReviewCmd::Changes {
                        criteria, evidence, ..
                    },
                ) => (criteria, evidence),
                _ => panic!(),
            };
            assert_eq!(criteria.passes, ["AC1"]);
            assert_eq!(
                criteria.failures,
                if verdict == "changes" {
                    vec!["AC2: needs repair"]
                } else {
                    vec![]
                }
            );
            assert_eq!(evidence.capture, ["root.1=Tests", "root.2"]);
            assert_eq!(evidence.image, [std::path::PathBuf::from("fixture.png")]);
        }
    }
    #[test]
    fn dispatch_accepts_explicit_setup_bypass_before_agent_arguments() {
        use clap::Parser;
        let cli = super::Cli::try_parse_from([
            "treadle",
            "dispatch",
            "t1",
            "--skip-setup",
            "--",
            "-m",
            "chosen",
        ])
        .unwrap();
        assert!(
            matches!(cli.cmd, super::Cmd::Dispatch { task, skip_setup: true, args, .. } if task == "t1" && args == ["-m", "chosen"])
        );
    }
    use super::*;

    #[test]
    fn snap_requires_a_positive_pid_and_accepts_output_and_title() {
        for args in [
            vec!["snap"],
            vec!["snap", "--pid", "0"],
            vec!["snap", "--pid", "-1"],
            vec!["snap", "--pid", "2147483648"],
            vec!["snap", "--pid", "text"],
            vec!["snap", "--pid", "1", "--out"],
            vec!["snap", "--pid", "1", "--title"],
        ] {
            assert!(Cli::try_parse_from(std::iter::once("treadle").chain(args)).is_err());
        }
        let Cmd::Snap(args) = Cli::try_parse_from([
            "treadle",
            "snap",
            "--pid",
            "42",
            "--out",
            "screen.png",
            "--title",
            "Settings",
        ])
        .unwrap()
        .cmd
        else {
            panic!("expected snap")
        };
        assert_eq!(args.pid, 42);
        assert_eq!(args.out, Some(PathBuf::from("screen.png")));
        assert_eq!(args.title.as_deref(), Some("Settings"));
    }

    #[test]
    fn task_create_accepts_an_optional_branch_name() {
        for (flags, expected) in [
            (vec![], None),
            (vec!["--name", "settings-zed"], Some("settings-zed")),
        ] {
            let args = [
                "treadle", "task", "create", "Settings", "--module", "manual",
            ]
            .into_iter()
            .chain(flags);
            assert!(matches!(Cli::try_parse_from(args).unwrap().cmd,
                Cmd::Task(TaskCmd::Create { name, .. }) if name.as_deref() == expected));
        }
    }

    #[test]
    fn status_defaults_to_open_tasks_and_accepts_all_and_json_independently() {
        for (flags, expected_all, expected_json) in [
            (vec![], false, false),
            (vec!["--all"], true, false),
            (vec!["--json"], false, true),
            (vec!["--all", "--json"], true, true),
        ] {
            let args = ["treadle", "status"].into_iter().chain(flags);
            assert!(matches!(
                Cli::try_parse_from(args).unwrap().cmd,
                Cmd::Status { json, all, .. } if json == expected_json && all == expected_all
            ));
        }
    }

    #[test]
    fn review_commands_require_a_summary() {
        for verdict in ["pass", "changes"] {
            assert!(matches!(
                Cli::try_parse_from(["treadle", "review", verdict, "--summary", "Result"])
                    .unwrap()
                    .cmd,
                Cmd::Review(_)
            ));
            assert!(Cli::try_parse_from(["treadle", "review", verdict]).is_err());
        }
    }

    #[test]
    fn task_create_accepts_a_spec_path() {
        assert!(
            Cli::try_parse_from([
                "treadle",
                "task",
                "create",
                "--spec",
                ".treadle/tasks/fix.md"
            ])
            .is_ok()
        );
        assert!(Cli::try_parse_from(["treadle", "task", "create", "Fix"]).is_err());
        assert!(matches!(
            Cli::try_parse_from([
                "treadle", "task", "create", "Fix", "--module", "manual",
                "--spec", ".treadle/tasks/fix.md"
            ]).unwrap().cmd,
            Cmd::Task(TaskCmd::Create { spec: Some(path), .. })
                if path == PathBuf::from(".treadle/tasks/fix.md")
        ));
    }

    #[test]
    fn spec_commands_parse_without_a_daemon_and_accept_a_repo_path() {
        assert!(matches!(
            Cli::try_parse_from(["treadle", "spec", "validate"])
                .unwrap()
                .cmd,
            Cmd::Spec(SpecCmd::Validate { .. })
        ));
        assert!(
            matches!(Cli::try_parse_from(["treadle", "spec", "list", "--repo", "/repo"]).unwrap().cmd,
            Cmd::Spec(SpecCmd::List { repo }) if repo == PathBuf::from("/repo"))
        );
    }

    #[test]
    fn settle_accepts_an_optional_undo_flag() {
        for (args, expected_undo) in [
            (vec!["treadle", "settle", "t2"], false),
            (vec!["treadle", "settle", "t2", "--undo"], true),
        ] {
            let cli = Cli::try_parse_from(args).expect("parse settle command");
            assert!(matches!(
                cli.cmd,
                Cmd::Settle { task, undo, force: false, copy_back: false } if task == "t2" && undo == expected_undo
            ));
        }
        assert!(Cli::try_parse_from(["treadle", "settle"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["treadle", "settle", "t2", "--copy-back"])
                .unwrap()
                .cmd,
            Cmd::Settle {
                copy_back: true,
                ..
            }
        ));
        assert!(Cli::try_parse_from(["treadle", "settle", "t2", "--undo", "--copy-back"]).is_err());
        assert!(
            matches!(Cli::try_parse_from(["treadle", "settle", "t2", "--force"]).unwrap().cmd,
            Cmd::Settle { task, undo: false, force: true, copy_back: false } if task == "t2")
        );
    }

    #[test]
    fn workspace_new_accepts_an_optional_agent() {
        let cli = Cli::try_parse_from(["treadle", "workspace", "new", "Try an idea"])
            .expect("parse workspace command");
        assert!(matches!(
            cli.cmd,
            Cmd::Workspace(WorkspaceCmd::New { name, agent: None, separate: false, .. }) if name == "Try an idea"
        ));
        for (name, expected) in [
            ("shell", Agent::Shell),
            ("claude", Agent::Claude),
            ("codex", Agent::Codex),
            ("smith", Agent::Smith),
        ] {
            let cli = Cli::try_parse_from([
                "treadle",
                "workspace",
                "new",
                "Investigate",
                "--agent",
                name,
            ])
            .expect("parse workspace agent");
            assert!(matches!(
                cli.cmd,
                Cmd::Workspace(WorkspaceCmd::New { agent: Some(agent), .. }) if agent == expected
            ));
        }
        assert!(
            Cli::try_parse_from([
                "treadle",
                "workspace",
                "new",
                "Investigate",
                "--agent",
                "bad/name",
            ])
            .is_err()
        );
    }

    #[test]
    fn workspace_request_flags_and_stdin() {
        let cli = Cli::try_parse_from([
            "treadle",
            "workspace",
            "new",
            "Fix login",
            "--request",
            "-",
            "--profile",
            "codex",
            "--branch",
            "fix-login",
            "--module",
            "auth",
        ])
        .unwrap();
        assert!(matches!(cli.cmd, Cmd::Workspace(WorkspaceCmd::New {
            request: Some(request), profile: Some(profile), branch: Some(branch), module: Some(module), ..
        }) if request == "-" && profile == "codex" && branch == "fix-login" && module == "auth"));
        assert_eq!(
            request_text(
                Some("-".into()),
                &mut "Fix login\nKeep assertions".as_bytes()
            )
            .unwrap(),
            "Fix login\nKeep assertions"
        );
        assert_eq!(
            request_text(Some("inline".into()), &mut &b"ignored"[..]).unwrap(),
            "inline"
        );
        assert_eq!(request_text(None, &mut &b"ignored"[..]).unwrap(), "");
    }
}

#[cfg(test)]
mod cua_cli_tests {
    use super::*;
    #[test]
    fn computer_use_arguments_parse_without_changing_text_or_launch_args() {
        let cli = Cli::try_parse_from([
            "treadle",
            "cua",
            "launch",
            "a b.app",
            "--env",
            "X=x=y",
            "--",
            "--fixture",
            "/tmp/x",
        ])
        .unwrap();
        assert!(
            matches!(cli.cmd,Cmd::Cua(cua::Action::Launch { path,env,args,build:None }) if path == PathBuf::from("a b.app") && env == ["X=x=y"] && args == ["--fixture","/tmp/x"])
        );
        for args in [
            vec!["cua", "click", "10", "20", "--double", "--pid", "42"],
            vec!["cua", "scroll", "10", "20", "0", "-200"],
            vec!["cua", "key", "cmd+,"],
            vec!["cua", "type", "日本語"],
            vec![
                "cua",
                "wait",
                "--pid",
                "42",
                "--text",
                "Settings",
                "--timeout",
                "2",
            ],
            vec!["mcp", "--task", "t50"],
        ] {
            Cli::try_parse_from(std::iter::once("treadle").chain(args)).unwrap();
        }
        for args in [
            vec!["cua", "screenshot", "--pid", "42", "--window", "3"],
            vec!["cua", "screenshot", "--pid", "0"],
            vec![
                "cua",
                "wait",
                "--pid",
                "42",
                "--text",
                "x",
                "--timeout",
                "0",
            ],
        ] {
            assert!(Cli::try_parse_from(std::iter::once("treadle").chain(args)).is_err());
        }
    }
    #[test]
    fn path_flags_repeat_on_create_add_and_dispatch() {
        for prefix in [
            vec!["task", "create", "Owner", "--module", "core"],
            vec!["workspace", "add", "t1", "--agent", "shell"],
            vec!["dispatch", "t2", "--workspace", "t1"],
        ] {
            let cli = Cli::try_parse_from(std::iter::once("treadle").chain(prefix).chain([
                "--owns",
                "src/**",
                "--owns",
                "tests/**",
                "--shares",
                "docs/contract.md",
            ]))
            .unwrap();
            let paths = match cli.cmd {
                Cmd::Task(TaskCmd::Create { paths, .. })
                | Cmd::Workspace(WorkspaceCmd::Add { paths, .. })
                | Cmd::Dispatch { paths, .. } => paths,
                _ => panic!("unexpected command"),
            };
            assert_eq!(paths.owns, ["src/**", "tests/**"]);
            assert_eq!(paths.shares, ["docs/contract.md"]);
        }
    }
}

#[cfg(test)]
mod stage_cli_tests {
    use super::*;
    use clap::Parser;
    #[test]
    fn removed_sub_command_is_rejected() {
        for args in [vec!["treadle", "sub"], vec!["treadle", "sub", "--help"]] {
            let error = Cli::try_parse_from(args).err().unwrap();
            assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
        }
    }

    #[test]
    fn workspace_members_run_alongside_and_reject_after() {
        let cli = Cli::try_parse_from(["treadle", "dispatch", "t2", "--workspace", "t1"]).unwrap();
        assert!(matches!(cli.cmd, Cmd::Dispatch { workspace: Some(owner), .. } if owner == "t1"));
        let cli = Cli::try_parse_from(["treadle", "workspace", "add", "t1", "--profile", "codex"])
            .unwrap();
        assert!(
            matches!(cli.cmd, Cmd::Workspace(WorkspaceCmd::Add { workspace, .. }) if workspace == "t1")
        );
        for args in [
            vec![
                "treadle",
                "dispatch",
                "t2",
                "--workspace",
                "t1",
                "--after",
                "t1",
            ],
            vec!["treadle", "dispatch", "t2", "--after", "t1"],
            vec!["treadle", "workspace", "add", "t1", "--after", "t2"],
        ] {
            let error = Cli::try_parse_from(args).err().unwrap();
            assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument);
        }
        assert!(Cli::try_parse_from(["treadle", "workspace", "remove-stage", "t2"]).is_err());
    }

    #[test]
    fn workspace_wait_cli_requires_after_or_cancel_and_keeps_start_as_an_override() {
        assert!(matches!(
            Cli::try_parse_from(["treadle", "start", "t1"]).unwrap().cmd,
            Cmd::Start { .. }
        ));
        assert!(Cli::try_parse_from(["treadle", "workspace", "wait", "t1"]).is_err());
        assert!(
            Cli::try_parse_from([
                "treadle",
                "workspace",
                "wait",
                "t1",
                "--after",
                "t2",
                "--cancel"
            ])
            .is_err()
        );
        assert!(
            matches!(Cli::try_parse_from(["treadle","workspace","wait","t1","--after","t2"]).unwrap().cmd,Cmd::Workspace(WorkspaceCmd::Wait{task,after:Some(after),cancel:false}) if task=="t1" && after=="t2")
        );
        assert!(matches!(
            Cli::try_parse_from(["treadle", "workspace", "wait", "t1", "--cancel"])
                .unwrap()
                .cmd,
            Cmd::Workspace(WorkspaceCmd::Wait {
                cancel: true,
                after: None,
                ..
            })
        ));
    }
}
