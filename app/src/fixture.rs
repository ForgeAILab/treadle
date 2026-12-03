//! Disposable review projects. Re-exec before GPUI or daemon discovery sees HOME.

use crate::daemon::{self, Endpoint, State};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
mod rows;

#[allow(dead_code)]
#[path = "../../tests/support/mod.rs"]
mod owned_roots;

mod collisions;

// The sweep half of this file is the machine server's.
#[allow(dead_code)]
#[path = "../../src/cua/reap.rs"]
mod reap;

/// How long the fixture's groups get after SIGTERM at teardown. A `cua close`
/// of the app allows three seconds, so this leaves time to remove the run.
const TEARDOWN_GRACE: Duration = Duration::from_secs(1);

/// The run a completed launch removes at exit. AppKit ends the process with
/// `exit()` on quit, so `Launch` is not dropped then; an `atexit` hook is.
static TEARDOWN: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

extern "C" fn tear_down_at_exit() {
    let _ = std::panic::catch_unwind(tear_down);
}

/// Ends the process groups under the fixture `HOME`, then removes the run.
fn tear_down() {
    let run = TEARDOWN.lock().ok().and_then(|mut run| run.take());
    if let Some(run) = run {
        reap::tear_down(&[run], TEARDOWN_GRACE);
    }
}

pub(crate) fn open_report_when_ready<V: 'static>(
    task: String,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::Context<V>,
    target: impl Fn(&V, &str, &gpui_kit::App) -> Option<Endpoint> + 'static,
) {
    if !crate::workspace_report::fixture::enabled() {
        return;
    }
    cx.spawn_in(window, async move |view, cx| {
        for _ in 0..100 {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let ready = view
                .update_in(cx, |view, _, cx| {
                    let Some(endpoint) = target(view, &task, cx) else {
                        return false;
                    };
                    let action = crate::workbench::RevealSettledTask {
                        endpoint: endpoint.url(),
                        task: task.clone(),
                    };
                    cx.defer(move |cx| cx.dispatch_action(&action));
                    true
                })
                .unwrap_or(true);
            if ready {
                return;
            }
        }
        eprintln!("fixture: report selection did not become ready");
    })
    .detach();
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub dir: PathBuf,
    pub select: String,
    pub screen: String,
    pub page: String,
    pub note: Option<String>,
    pub open_hibernation: bool,
    pub projects: usize,
    pub remote_state: Option<String>,
    /// Stop the fixture server after launch; `starting` holds a running start.
    pub server: Option<String>,
}
impl Options {
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut result = Self {
            dir: PathBuf::new(),
            select: "workspace".into(),
            screen: "workspace".into(),
            page: "profiles".into(),
            note: None,
            open_hibernation: false,
            projects: 2,
            remote_state: None,
            server: None,
        };
        let mut scope = None;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let value = args
                .next()
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("{arg} requires a value"))?;
            match arg.as_str() {
                "--fixture" => result.dir = value.into(),
                "--select" => result.select = value.clone(),
                "--screen" => result.screen = value.clone(),
                "--page" => result.page = value.clone(),
                "--remote-state"
                    if [
                        "off",
                        "unverified",
                        "verified",
                        "pairing",
                        "confirm",
                        "devices",
                        "error",
                    ]
                    .contains(&value.as_str()) =>
                {
                    result.remote_state = Some(value.clone())
                }
                "--remote-state" => return Err("unknown remote fixture state".into()),
                "--server"
                    if ["stopped", "unknown", "restarted", "starting"]
                        .contains(&value.as_str()) =>
                {
                    result.server = Some(value.clone())
                }
                "--server" => {
                    return Err("--server must be stopped, unknown, restarted or starting".into());
                }
                "--scope" => {
                    scope = Some(match value.as_str() {
                        "project" => false,
                        "all-projects" | "user" => true,
                        _ => return Err("--scope must be project or all-projects (user)".into()),
                    })
                }
                "--note" => result.note = Some(value.clone()),
                "--dropdown" if value == "hibernate-mode" => result.open_hibernation = true,
                "--dropdown" => return Err("fixture --dropdown must be hibernate-mode".into()),
                "--projects" => {
                    result.projects = value
                        .parse()
                        .ok()
                        .filter(|count| (1..=6).contains(count))
                        .ok_or("--projects must be between 1 and 6")?
                }
                _ => return Err(format!("unknown fixture option: {arg}")),
            }
        }
        if result.dir.as_os_str().is_empty() {
            return Err("--fixture requires a temporary directory".into());
        }
        if ![
            "workspace",
            "report",
            "settings",
            "specs",
            "permissions",
            "quit",
            "memory",
            "components",
        ]
        .contains(&result.screen.as_str())
        {
            return Err(
                "--screen must be workspace, report, settings, specs, memory, permissions or components"
                    .into(),
            );
        }
        if result.screen == "memory" {
            result.page = "memory".into();
        }
        if scope.is_some() || result.note.is_some() || result.open_hibernation {
            if !matches!(result.screen.as_str(), "settings" | "memory") {
                return Err(
                    "--scope, --note and --dropdown require --screen settings or memory".into(),
                );
            }
        }
        if let Some(global) = scope {
            let page = result
                .page
                .strip_prefix("all-projects/")
                .unwrap_or(&result.page);
            let page = if page == "global-profiles" {
                "profiles"
            } else {
                page
            };
            result.page = if global {
                format!("all-projects/{page}")
            } else {
                page.into()
            };
        }
        let page = result
            .page
            .strip_prefix("all-projects/")
            .unwrap_or(&result.page);
        if result.remote_state.is_some()
            && (result.screen != "settings" || !["remote", "remote-access"].contains(&page))
        {
            return Err("--remote-state requires --screen settings --page remote".into());
        }
        if ![
            "profiles",
            "memory",
            "global-profiles",
            "terminal",
            "terminal-palette",
            "review",
            "merge",
            "monitor",
            "workspaces",
            "settled",
            "safety",
            "notifications",
            "delivery",
            "permissions",
            "projects",
            "remote",
            "remote-access",
            "skills",
        ]
        .contains(&page)
            && !page.strip_prefix("profiles/").is_some_and(|name| {
                !name.is_empty() && !name.contains('/') && !name.chars().any(char::is_control)
            })
            && !page
                .strip_prefix("search/")
                .is_some_and(|query| !query.is_empty() && !query.chars().any(char::is_control))
        {
            return Err("unknown Settings --page".into());
        }
        if let Some(note) = &result.note {
            if page != "memory"
                || note.is_empty()
                || note.contains('/')
                || note.chars().any(char::is_control)
            {
                return Err("--note requires --page memory and a note id".into());
            }
        }
        if result.open_hibernation && page != "monitor" {
            return Err("--dropdown hibernate-mode requires --page monitor".into());
        }
        if !["root", "workspace", "report", "done", "held", "request"]
            .contains(&result.select.as_str())
        {
            return Err(
                "fixture --select must be root, workspace, report, done, held or request".into(),
            );
        }
        if result.screen == "report" {
            result.select = "report".into();
        }
        Ok(result)
    }
}

pub struct Launch {
    pub endpoint: Endpoint,
    pub extra_endpoints: Vec<Endpoint>,
    pub options: Options,
    children: Vec<Child>,
    run: PathBuf,
}
impl Drop for Launch {
    fn drop(&mut self) {
        daemon::release_server_leases();
        for child in &mut self.children {
            let deadline = Instant::now() + Duration::from_secs(10);
            while child.try_wait().ok() == Some(None) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if child.try_wait().ok() == Some(None) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        if TEARDOWN.lock().is_ok_and(|run| run.is_some()) {
            tear_down();
        } else {
            // A failed launch keeps the run: its error names a log inside.
            let groups = reap::groups_under(&[self.run.join("home")]);
            reap::terminate(&groups, TEARDOWN_GRACE);
        }
    }
}

fn temporary_root(dir: &Path) -> Result<PathBuf, String> {
    let dir = fs::canonicalize(dir).map_err(|error| format!("--fixture directory: {error}"))?;
    let temporary = [std::env::temp_dir(), PathBuf::from("/tmp")]
        .into_iter()
        .filter_map(|path| fs::canonicalize(path).ok())
        .any(|root| dir != root && dir.starts_with(root));
    if !dir.is_dir() || !temporary {
        return Err("--fixture must name a directory inside the system temporary directory (create it with mktemp -d)".into());
    }
    Ok(dir)
}

fn isolated_run(options: &Options) -> Result<PathBuf, String> {
    let root = temporary_root(&options.dir)?;
    if let Some(run) = std::env::var_os("TREADLE_FIXTURE_RUN") {
        let run = fs::canonicalize(run).map_err(|error| error.to_string())?;
        let home = fs::canonicalize(run.join("home")).map_err(|error| error.to_string())?;
        if run.parent() != Some(root.as_path())
            || home != run.join("home")
            || std::env::var_os("HOME").map(PathBuf::from) != Some(home)
        {
            return Err("fixture HOME isolation check failed".into());
        }
        owned_roots::require_owned_root(&run).map_err(|error| error.to_string())?;
        return Ok(run);
    }
    let run = root.join(format!(
        "treadle-fixture-{}-{}",
        std::process::id(),
        crate::workspace_report::now_ms()
    ));
    owned_roots::create_fixture_dir(&run).map_err(|error| error.to_string())?;
    owned_roots::create_fixture_dir(run.join("home")).map_err(|error| error.to_string())?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    command
        .args(std::env::args_os().skip(1))
        .env("HOME", run.join("home"))
        .env("CFFIXED_USER_HOME", run.join("home"))
        .env("XDG_CONFIG_HOME", run.join("home/.config"))
        .env("XDG_DATA_HOME", run.join("home/.local/share"))
        .env("CODEX_HOME", run.join("home/.codex"))
        .env("TREADLE_FIXTURE_RUN", &run)
        .env_remove("TREADLE_HOME")
        .env_remove("TREADLE_URL")
        .env_remove("TREADLE_SOCKET");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec().to_string())
    }
    #[cfg(not(unix))]
    {
        let _ = command;
        Err("fixture launch requires macOS".into())
    }
}

fn git(project: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(project)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args([
            "-c",
            "user.name=Treadle Fixture",
            "-c",
            "user.email=fixture@localhost",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

/// `TREADLE_FIXTURE_INLINE_ERRORS=1` seeds failures for the inline error
/// captures: Home's folder is blocked, and the unsettled and settled
/// workspaces name a task spec that doesn't exist. The settled report becomes
/// the newest settled row, so it loads with the board, and the request gets a
/// long name, so its row shows a cut name before its age, mark and count.
fn inline_errors() -> bool {
    std::env::var_os("TREADLE_FIXTURE_INLINE_ERRORS").is_some()
}

fn seed_inline_errors(project: &Path) -> Result<(), String> {
    let path = project.join(".treadle/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    for task in state["tasks"].as_array_mut().into_iter().flatten() {
        if matches!(task["id"].as_str(), Some("workspace" | "report")) {
            task["spec_file"] = "docs/tasks/missing-spec.md".into();
        }
        if task["id"] == "report" {
            task["settled_at"] = crate::workspace_report::now_ms().into();
        }
        if task["id"] == "request" {
            task["label"] = "fix-flaky-login-test-with-delayed-session".into();
        }
    }
    fs::write(path, serde_json::to_vec_pretty(&state).unwrap()).map_err(|e| e.to_string())
}

fn seed(project: &Path) -> Result<(), String> {
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir(project)?;
        fs::create_dir(project.join("specs"))?;
        fs::write(
            project.join("specs/goal.md"),
            "---\nid: fixture-goal\ntype: goal-and-requirements\ntitle: Review fixture\n---\n# Review fixture\nDisposable sample project for visual review.\n",
        )?;
        fs::write(
            project.join("specs/app.md"),
            "---\nid: fixture-app\ntype: module-design\ntitle: App\nparent: fixture-goal\n---\n# App\nReview workspace, report, Settings and Specs layouts.\n",
        )?;
        Ok(())
    };
    write().map_err(|error| error.to_string())?;
    git(project, &["init", "-b", "main"])?;
    fs::write(project.join("merge-preview.txt"), "Base fixture text\n")
        .map_err(|error| error.to_string())?;
    // The workspace edits this file in three hunks for the diff view captures.
    fs::create_dir_all(project.join("src/auth")).map_err(|error| error.to_string())?;
    fs::write(
        project.join("src/auth/session.ts"),
        include_str!("fixture/session-base.ts"),
    )
    .map_err(|error| error.to_string())?;
    if collisions::enabled() {
        collisions::base(project)?;
    }
    git(project, &["add", "specs", "merge-preview.txt", "src"])?;
    git(project, &["commit", "-m", "Add review fixture specs"])?;
    let base = git(project, &["rev-parse", "HEAD"])?;
    fs::create_dir(project.join(".treadle")).map_err(|error| error.to_string())?;
    seed_memory(&project.join(".treadle/memory"), false)?;
    let mut tasks: Vec<_> = [("workspace", "Fixture workspace", false), ("report", "Fixture settled report", true)].into_iter().map(|(id, title, settled)| {
        let slug = format!("fixture-{id}");
        let branch = format!("treadle/{slug}");
        let worktree = project.join(".treadle/worktrees").join(&slug);
        git(project, &["worktree", "add", "-b", &branch, worktree.to_str().ok_or("fixture path is not UTF-8")?])?;
        Ok(json!({"id":id,"title":title,"module":"fixture-app","prompt":"Disposable visual review fixture", "steps":[{"id":"1","title":"Check the app layout","status":if settled {"done"} else {"pending"},"summary":if settled {Some("Fixture work completed for report inspection.")} else {None},"verification":null,"note":null}],"settled":settled,"settled_at":if settled {Some(1700000060000u64)} else {None},"worktree":worktree,"branch":branch,"base_sha":base,"created_at":1700000000000u64,"dispatched_at":if settled {Some(1700000001000u64)} else {None},"exit_code":if settled {Some(0)} else {None},"time":if settled {json!({"working_ms":42000,"waiting_ms":2000,"idle_ms":1000,"stuck_ms":1000,"hibernated_ms":10000})} else {json!({})}}))
    }).collect::<Result<_, String>>()?;
    fs::write(
        project.join(".treadle/worktrees/fixture-workspace/src/auth/session.ts"),
        include_str!("fixture/session-workspace.ts"),
    )
    .map_err(|error| error.to_string())?;
    if collisions::enabled() {
        collisions::tasks(project, &base, &mut tasks)?;
    }
    let now = crate::workspace_report::now_ms();
    let request_worktree = project.join(".treadle/worktrees/fixture-request");
    git(
        project,
        &[
            "worktree",
            "add",
            "-b",
            "treadle/fixture-request",
            request_worktree
                .to_str()
                .ok_or("fixture path is not UTF-8")?,
        ],
    )?;
    fs::create_dir_all(request_worktree.join("docs/research"))
        .map_err(|error| error.to_string())?;
    fs::write(request_worktree.join("docs/research/login-plan.md"), "# Fix the flaky login test\n\nThe login test sometimes checks the page before the session request finishes. Keep the existing assertions and wait for the session response before checking the signed-in view.\n\n## Approach\n\n- Reproduce the failure with delayed session responses.\n- Wait on the response instead of a fixed timeout.\n- Run the login suite with retries disabled.\n\n## Approval scope\n\nChange only the test's synchronization. The product's login behavior stays the same.\n").map_err(|error| error.to_string())?;
    fs::write(request_worktree.join("docs/research/login-checks.md"), "# Login verification\n\n## Checks\n\n1. Run the login test repeatedly with a delayed response.\n2. Confirm failed credentials still show the existing error.\n3. Run the complete login suite without retries.\n\nKeep the assertions for the user name, redirect and session cookie.\n").map_err(|error| error.to_string())?;
    git(
        &request_worktree,
        &[
            "add",
            "docs/research/login-plan.md",
            "docs/research/login-checks.md",
        ],
    )?;
    git(
        &request_worktree,
        &["commit", "-m", "Document the proposed login fix"],
    )?;
    tasks.push(json!({
        "id":"request", "title":"Fix flaky login test", "module":"fixture-app",
        "prompt":"Find and fix the flaky login test. Keep the existing assertions.",
        "manual":false, "agent":"codex", "profile":"codex", "created_at":now,
        "worktree":request_worktree, "branch":"treadle/fixture-request", "base_sha":base,
        "plan":{"required":true,"state":"pending","documents":["docs/research/login-plan.md","docs/research/login-checks.md"]},
        "steps":[
            {"id":"1","title":"Reproduce the intermittent login failure","status":"pending"},
            {"id":"2","title":"Fix the race and verify the login suite","status":"pending"}
        ]
    }));
    for index in 1..=32 {
        let area = ["Settings", "Terminal", "Workspace", "Review"][index % 4];
        tasks.push(json!({
            "id": format!("t{}", 100 + index),
            "title": format!("{area} fixture history task {index}"),
            "module": if index % 2 == 0 { "fixture-app" } else { "fixture-goal" },
            "prompt": "Disposable settled history fixture",
            "steps": [{"id":"1","title":"Check history","status":"done"}],
            "settled": true,
            "settled_at": now.saturating_sub(index as u64 * 3_600_000),
            "branch": format!("treadle/fixture-{}-{index}", area.to_lowercase()),
            "created_at": now.saturating_sub((index as u64 + 1) * 3_600_000),
            "exit_code": 0,
            "report_git": {
                "merged": index % 3 != 0,
                "diff": {"files": index, "insertions": index * 7, "deletions": index * 2},
                "files": [], "commits": [], "tip_sha": base,
            },
        }));
    }
    for (id, title, verdict) in [
        ("reviewing", "Reviewing fixture task", "running"),
        ("changes", "Changes requested fixture task", "changes"),
        ("done", "Done fixture task", "passed"),
        ("blocked", "Review blocked fixture task", "blocked"),
        ("held", "Held merge fixture task", "passed"),
    ] {
        let branch = format!("treadle/fixture-{id}");
        let worktree = project
            .join(".treadle/worktrees")
            .join(format!("fixture-{id}"));
        git(
            project,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                worktree.to_str().ok_or("fixture path is not UTF-8")?,
            ],
        )?;
        if matches!(id, "done" | "held") {
            fs::write(
                worktree.join("merge-preview.txt"),
                "Workspace fixture change\n",
            )
            .map_err(|error| error.to_string())?;
            git(&worktree, &["commit", "-am", "Update fixture text"])?;
        }
        let reviewer = format!("review-{id}");
        tasks.push(json!({
            "id": id, "title": title, "module": "fixture-app", "prompt": "Disposable review-phase fixture",
            "agent": "codex", "profile": "codex", "worktree": worktree, "branch": branch, "base_sha": base,
            "steps": [{"id":"1","title":"Check the review phase","status":"done","summary":"Updated fixture text and checked the workspace report."}],
            "merge": if id == "held" { json!({"state":"check_failed","stage":"held","held":true,"automatic":true,"auto_stopped":true,"attempt":1,"error":"Checks failed after one repair"}) } else { serde_json::Value::Null },
            "created_at": now, "review_enabled": true,
            "dispatched_at": if verdict == "blocked" { Some(now) } else { None },
            "review": if matches!(verdict, "running" | "blocked") { serde_json::Value::Null } else { json!({"reviewer":reviewer, "state":verdict, "summary":"Disposable fixture verdict", "at_steps":1, "requested_at":now,
                "finished_at":now}) }
        }));
        tasks.push(json!({
            "id": reviewer, "title": format!("Review: {title}"), "module": "fixture-app", "prompt": "Disposable reviewer identity",
            "agent": "codex", "profile": "codex", "worktree": worktree, "branch": branch, "base_sha": base,
            "workspace": id, "review_of": id, "steps": [], "created_at": now
        }));
    }
    fs::write(
        project.join("merge-preview.txt"),
        "Current base fixture change\n",
    )
    .map_err(|error| error.to_string())?;
    git(
        project,
        &["commit", "-am", "Move fixture base for conflict preview"],
    )?;
    fs::write(
        project.join(".treadle/state.json"),
        serde_json::to_vec_pretty(&json!({"next_task":1,"tasks":tasks})).unwrap(),
    )
    .map_err(|error| error.to_string())?;
    fs::write(project.join(".treadle/config.json"), r#"{"profiles":{"codex":{"agent":"codex","approval":"ask","about":"Fixture profile for settings review"},"shared":{"model":"project-model"}},"review":{"enabled":false},"merge":{"auto":"off","check":[{"paths":["*.txt"],"run":"test -s merge-preview.txt"}]},"hibernate":"off","notify":{"waiting":false,"stuck":false,"done":false}}"#).map_err(|error| error.to_string())?;
    if collisions::enabled() {
        let path = project.join(".treadle/config.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        config["collisions"] = json!({"mode":"show"});
        fs::write(path, serde_json::to_vec_pretty(&config).unwrap()).map_err(|e| e.to_string())?;
    }
    seed_evidence(project)?;
    if crate::workspace_report::fixture::enabled() {
        crate::workspace_report::fixture::seed(project)?;
    }
    Ok(())
}

fn seed_evidence(project: &Path) -> Result<(), String> {
    use crate::evidence_types::{Content, Evidence};
    let write = || -> anyhow::Result<()> {
        let directory = project.join(".treadle/evidence/report");
        fs::create_dir_all(&directory)?;
        let path = directory.join("fixture-report.png");
        fs::write(
            &path,
            include_bytes!("../docs/fixtures/review-status/report-reviewing.png"),
        )?;
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            rows: 16,
            cols: 72,
            max_scrollback: 0,
        })?;
        terminal.vt_write(b"Fixture terminal sample\r\n\x1b[1;32mPASS\x1b[0m  Colours and styles survive capture\r\n\x1b[31mRed\x1b[0m  \x1b[34mBlue\x1b[0m  \x1b[7mInverse\x1b[0m\r\nPlain text is searchable and copied in full.");
        let content =
            crate::evidence_terminal::terminal(&terminal, "fixture-terminal".into(), None)?;
        let at = crate::workspace_report::now_ms();
        let captures = vec![
            Evidence {
                id: "fixture-terminal".into(),
                task: "report".into(),
                step: Some("1".into()),
                label: Some("Fixture terminal sample".into()),
                at,
                content,
            },
            Evidence {
                id: "fixture-image".into(),
                task: "report".into(),
                step: Some("1".into()),
                label: Some("Fixture report screenshot".into()),
                at,
                content: Content::Image { path },
            },
        ];
        fs::write(
            directory.join("index.json"),
            serde_json::to_vec_pretty(&captures)?,
        )?;
        Ok(())
    };
    write().map_err(|error| error.to_string())
}

pub fn launch(options: &Options) -> Result<Launch, String> {
    let run = isolated_run(options)?;
    if options.screen == "components" {
        // The primitive sheet needs no daemon or project.
        crate::ui::kit::sheet::run();
    }
    let codex = run.join("home/.codex");
    fs::create_dir_all(&codex).map_err(|error| error.to_string())?;
    fs::write(
        codex.join("fixture.config.toml"),
        "model = \"native-model\"\n",
    )
    .map_err(|error| error.to_string())?;
    let global = run.join("home/.treadle");
    fs::create_dir_all(&global).map_err(|error| error.to_string())?;
    seed_memory(&global.join("memory"), true)?;
    if inline_errors() {
        // A file where Home's folder goes, so Home can't attach.
        fs::write(global.join("scratch"), "").map_err(|error| error.to_string())?;
    }
    fs::write(global.join("config.json"), r#"{"profiles":{"shared":{"agent":"codex","model":"global-model","approval":"auto","about":"Shared implementation recipe","args":["--search"],"computer_use":true},"portable":{"agent":"claude","about":"Reusable planning recipe"}}}"#).map_err(|error| error.to_string())?;
    if collisions::enabled() {
        let path = global.join("config.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        config["collisions"] = json!({"mode":"off"});
        fs::write(path, serde_json::to_vec_pretty(&config).unwrap()).map_err(|e| e.to_string())?;
    }
    let binary = match std::env::var_os("TREADLE_BIN") {
        Some(binary) => fs::canonicalize(binary).map_err(|error| error.to_string())?,
        None => crate::project_store::binary()?,
    };
    let mut launch = Launch {
        endpoint: Endpoint::unix("/unavailable"),
        extra_endpoints: vec![],
        options: options.clone(),
        children: vec![],
        run: run.clone(),
    };
    for index in 0..options.projects {
        let name = match index {
            0 => "treadle".into(),
            1 => "sample-app".into(),
            _ => format!("project-{}", index + 1),
        };
        let project = run.join(&name);
        seed(&project)?;
        if index == 0 && inline_errors() {
            seed_inline_errors(&project)?;
        }
        if std::env::var_os("TREADLE_FIXTURE_ROWS").is_some() {
            rows::seed(&project)?;
        }
        if std::env::var_os("TREADLE_FIXTURE_CONFLICTS").is_some() {
            seed_conflicts(&project)?;
        }
        let log_path = run.join(format!("{name}-daemon.log"));
        let log = fs::File::create(&log_path).map_err(|e| e.to_string())?;
        if index == 0 {
            let mut command = Command::new(&binary);
            command
                .args(["server", "--no-root", "--no-restore", "--repo"])
                .arg(&project)
                .env("TREADLE_HOME", &global)
                .stdin(Stdio::null())
                .stdout(log.try_clone().map_err(|e| e.to_string())?)
                .stderr(log);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                unsafe {
                    command.pre_exec(|| {
                        if libc::setsid() < 0 {
                            Err(std::io::Error::last_os_error())
                        } else {
                            Ok(())
                        }
                    });
                }
            }
            launch
                .children
                .push(command.spawn().map_err(|e| e.to_string())?);
        } else {
            daemon::request_json::<serde_json::Value>(
                &launch.endpoint.machine(),
                "POST",
                "/api/projects",
                Some(json!({"repo":project,"resume_working":false})),
            )?;
        }
        let mut endpoint = None;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            if launch
                .children
                .last_mut()
                .unwrap()
                .try_wait()
                .map_err(|e| e.to_string())?
                .is_some()
            {
                return Err(format!("fixture daemon exited; see {}", log_path.display()));
            }
            if let Ok(bytes) = fs::read(project.join(".treadle/daemon.json"))
                && let Ok(marker) = serde_json::from_slice::<serde_json::Value>(&bytes)
                && let Some(path) = marker["socket"].as_str()
            {
                let candidate = Endpoint::unix(path).project(
                    marker["project"]
                        .as_str()
                        .ok_or("fixture project has no id")?,
                );
                if daemon::request_json::<State>(&candidate, "GET", "/api/state", None).is_ok() {
                    endpoint = Some(candidate);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if start.elapsed() >= Duration::from_secs(20) {
            return Err(format!(
                "fixture daemon did not become ready; see {}",
                log_path.display()
            ));
        }
        let endpoint = endpoint.ok_or("fixture daemon has no socket")?;
        if index == 0 {
            daemon::hold_server_lease(&endpoint);
            launch.endpoint = endpoint;
        } else {
            launch.extra_endpoints.push(endpoint);
        }
    }
    if let Some(mode) = &options.server {
        stop_server(mode, &launch, &global);
    }
    if std::env::var_os("TREADLE_FIXTURE_ROWS").is_some() {
        rows::start(&launch.endpoint)?;
    }
    if crate::workspace_report::fixture::enabled() {
        crate::workspace_report::fixture::start(&launch.endpoint)?;
    }
    if options.screen == "quit" || std::env::var_os("TREADLE_FIXTURE_CONFLICTS").is_some() {
        use std::os::unix::fs::PermissionsExt;
        let bin = run.join("bin");
        fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
        let stub = bin.join("codex");
        fs::write(&stub,"#!/bin/sh\ntrap 'exit 0' TERM INT\nprintf 'Working (esc to interrupt)\\n'\nwhile :; do sleep 1; printf '\\rWorking (esc to interrupt)'; done\n").map_err(|e|e.to_string())?;
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        let config = run.join("treadle/.treadle/config.json");
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&config).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        value["agents"]["codex"]["command"] = stub.to_string_lossy().to_string().into();
        value["agents"]["codex"]["session"] = json!({"strategy":"assigned","id":"uuid","launch":["--fixture-session","{id}"],"resume":["--fixture-resume","{id}"],"scanner":null,"command":[],"pattern":null});
        fs::write(config, serde_json::to_vec_pretty(&value).unwrap()).map_err(|e| e.to_string())?;
        let ids = if options.screen == "quit" {
            ["root", "workspace"]
        } else {
            ["workspace", "held"]
        };
        for id in ids {
            daemon::request_json::<serde_json::Value>(
                &launch.endpoint,
                "POST",
                &format!("/api/tasks/{id}/dispatch"),
                Some(json!({"agent":"codex"})),
            )?;
        }
    }
    if collisions::enabled() {
        collisions::start(&run, &launch.endpoint)?;
    }
    *TEARDOWN.lock().map_err(|error| error.to_string())? = Some(run);
    unsafe { libc::atexit(tear_down_at_exit) };
    Ok(launch)
}

/// Kills the fixture server four seconds after launch, once the app shows
/// its projects. `stopped` first leaves a lease-expired exit record for that
/// pid; `unknown` leaves none, like a hard kill. Both use up the automatic
/// start so the app stays Stopped; `restarted` lets it run.
fn stop_server(mode: &str, launch: &Launch, global: &Path) {
    let Some(child) = launch.children.first().map(Child::id) else {
        return;
    };
    if mode != "restarted" {
        daemon::spend_server_auto_start(&launch.endpoint);
    }
    let run = global.join("run");
    let record = mode != "unknown";
    let starting = mode == "starting";
    let endpoint = launch.endpoint.clone();
    // `TREADLE_FIXTURE_STOP_SERVER` names a file: the kill waits until it
    // exists instead of four seconds, so a capture can set the scene first.
    let trigger = std::env::var_os("TREADLE_FIXTURE_STOP_SERVER").map(PathBuf::from);
    std::thread::spawn(move || {
        match trigger {
            Some(trigger) => {
                while !trigger.exists() {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            None => std::thread::sleep(Duration::from_secs(4)),
        }
        // Kill the server running now: an update restart may have replaced
        // the one this fixture spawned.
        let pid = fs::read(run.join("server.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|marker| marker["pid"].as_u64())
            .map_or(child, |pid| pid as u32);
        if record {
            let exit = json!({"pid":pid,"build_id":crate::build_id::BUILD_ID,
                "reason":"lease expired after 60s","at_ms":crate::workspace_report::now_ms()});
            if let Err(error) = fs::write(run.join("last-exit.json"), exit.to_string()) {
                eprintln!("fixture: last-exit.json: {error}");
            }
        }
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
            if pid == child {
                libc::waitpid(pid as i32, std::ptr::null_mut(), 0);
            }
        }
        eprintln!("fixture: killed server {pid}");
        if starting {
            daemon::begin_server_start(&endpoint);
        }
    });
}

fn seed_conflicts(project: &Path) -> Result<(), String> {
    let path = project.join(".treadle/state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    let now = crate::workspace_report::now_ms();
    let tasks = state["tasks"].as_array_mut().unwrap();
    tasks.retain(|task| matches!(task["id"].as_str(), Some("workspace" | "held")));
    for task in tasks {
        let active = task["id"] == "workspace";
        task["label"] = json!(if active {
            "Active repair"
        } else {
            "Unattended conflict"
        });
        task["agent"] = json!("codex");
        task["profile"] = json!("codex");
        task["review_enabled"] = json!(false);
        task["review"] = serde_json::Value::Null;
        task["steps"] = json!([
            {"id":"1", "title":"Implement the change", "status":"done"},
            {"id":"2", "title":if active { "Resolve merge with main" } else { "Continue the next change" }, "kind":if active { "merge" } else { "work" }, "status":"in_progress"}
        ]);
        task["merge"] = json!({
            "state":"conflicts", "changed_files":["app/src/ui/specs/specs_panel.rs"],
            "error":"app/src/ui/specs/specs_panel.rs", "resolve_step":if active {Some("2")} else {None},
            "resolve_at":now, "resolver_retry_at":now + 86_400_000,
            "stage":"resolve"
        });
    }
    fs::write(path, serde_json::to_vec_pretty(&state).unwrap()).map_err(|error| error.to_string())
}

fn seed_memory(folder: &Path, user: bool) -> Result<(), String> {
    use crate::memory_model::Note;
    fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let now = crate::workspace_report::now_ms();
    for (id, kind, title, body) in if user {
        vec![
            (
                "ufixture-style",
                "preference",
                "Prefer compact tabs",
                "Fixture preference: use compact two-line rows and keep note details in Settings.",
            ),
            (
                "ufixture-env",
                "environment",
                "Fixture tools directory",
                "Fixture environment: sample tools are under /fixture/bin.",
            ),
        ]
    } else {
        vec![
            (
                "mfixture-writer",
                "fact",
                "Keep one writer for project notes",
                "Fixture fact: agent events reach the daemon through each agent's own events file.",
            ),
            (
                "mfixture-review",
                "decision",
                "Promote notes through review",
                "Fixture decision: turn durable notes into a request workspace before folding them into a spec.",
            ),
        ]
    } {
        let note = Note {
            id: id.into(),
            kind: kind.into(),
            area: if user { "general" } else { "fixture-app" }.into(),
            title: title.into(),
            body: body.into(),
            author: if user { "user" } else { "workspace" }.into(),
            created: now - 3_600_000,
            updated: now - 3_600_000,
            status: "active".into(),
            scope: if user { "user" } else { "project" }.into(),
        };
        fs::write(folder.join(format!("{id}.md")), note.markdown())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }
    #[test]
    fn server_stop_modes_are_explicit() {
        for mode in ["stopped", "unknown", "restarted", "starting"] {
            assert_eq!(
                parse(&["--fixture", "/tmp/review", "--server", mode])
                    .unwrap()
                    .server
                    .as_deref(),
                Some(mode)
            );
        }
        assert_eq!(parse(&["--fixture", "/tmp/review"]).unwrap().server, None);
        assert!(parse(&["--fixture", "/tmp/review", "--server", "crashed"]).is_err());
    }

    #[test]
    fn parses_screens_selection_and_all_settings_pages() {
        for screen in [
            "workspace",
            "report",
            "settings",
            "specs",
            "permissions",
            "quit",
            "memory",
            "components",
        ] {
            let options = parse(&["--fixture", "/tmp/review", "--screen", screen]).unwrap();
            assert_eq!(options.screen, screen);
            assert_eq!(options.projects, 2);
            assert_eq!(
                options.select,
                if screen == "report" {
                    "report"
                } else {
                    "workspace"
                }
            );
        }
        for page in [
            "profiles",
            "memory",
            "all-projects/memory",
            "global-profiles",
            "review",
            "monitor",
            "workspaces",
            "settled",
            "safety",
            "notifications",
            "delivery",
            "permissions",
            "projects",
            "skills",
            "profiles/codex",
            "search/review",
            "all-projects/review",
        ] {
            assert_eq!(
                parse(&[
                    "--fixture",
                    "/tmp/review",
                    "--screen",
                    "settings",
                    "--page",
                    page
                ])
                .unwrap()
                .page,
                page
            );
        }
        assert_eq!(
            parse(&["--fixture", "/tmp/review", "--select", "root"])
                .unwrap()
                .select,
            "root"
        );
        for count in ["1", "2", "6"] {
            assert_eq!(
                parse(&["--fixture", "/tmp/review", "--projects", count])
                    .unwrap()
                    .projects
                    .to_string(),
                count
            );
        }
    }
    #[test]
    fn memory_scope_note_and_dropdown_targets_are_explicit() {
        for (scope, page) in [
            ("project", "memory"),
            ("all-projects", "all-projects/memory"),
            ("user", "all-projects/memory"),
        ] {
            let note = if scope == "project" {
                "mfixture-writer"
            } else {
                "ufixture-style"
            };
            let options = parse(&[
                "--fixture",
                "/tmp/review",
                "--screen",
                "settings",
                "--page",
                "memory",
                "--scope",
                scope,
                "--note",
                note,
            ])
            .unwrap();
            assert_eq!(options.page, page);
            assert_eq!(options.note.as_deref(), Some(note));
        }
        let legacy = parse(&[
            "--fixture",
            "/tmp/review",
            "--screen",
            "memory",
            "--scope",
            "user",
            "--note",
            "ufixture-style",
        ])
        .unwrap();
        assert_eq!(legacy.page, "all-projects/memory");
        assert_eq!(legacy.note.as_deref(), Some("ufixture-style"));
        assert!(
            parse(&[
                "--fixture",
                "/tmp/review",
                "--screen",
                "settings",
                "--page",
                "monitor",
                "--dropdown",
                "hibernate-mode"
            ])
            .unwrap()
            .open_hibernation
        );
        for extra in [
            vec!["--scope", "unknown"],
            vec!["--page", "review", "--note", "mfixture-writer"],
            vec!["--page", "memory", "--note", "../note"],
            vec!["--page", "memory", "--dropdown", "hibernate-mode"],
            vec!["--page", "monitor", "--dropdown", "unknown"],
        ] {
            let mut args = vec!["--fixture", "/tmp/review", "--screen", "settings"];
            args.extend(extra);
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
    #[test]
    fn rejects_missing_unknown_and_unsafe_options() {
        for args in [
            vec!["--fixture"],
            vec!["--fixture", "--select", "root"],
            vec!["--fixture", "/tmp/review", "--screen", "unknown"],
            vec!["--fixture", "/tmp/review", "--page", "unknown"],
            vec!["--fixture", "/tmp/review", "--page", "connection"],
            vec!["--fixture", "/tmp/review", "--projects", "0"],
            vec!["--fixture", "/tmp/review", "--projects", "7"],
            vec!["--fixture", "/tmp/review", "--select", "real-task"],
            vec!["--fixture", "/tmp/review", "--url", "http://localhost:7420"],
        ] {
            assert!(parse(&args).is_err());
        }
        assert!(temporary_root(Path::new(env!("CARGO_MANIFEST_DIR"))).is_err());
        assert!(temporary_root(&std::env::temp_dir()).is_err());
    }
    #[test]
    fn seed_is_a_disposable_git_project_with_a_workspace_report_and_specs() {
        let root = std::env::temp_dir().join(format!(
            "treadle-seed-{}-{}",
            std::process::id(),
            crate::workspace_report::now_ms()
        ));
        fs::create_dir(&root).unwrap();
        assert_eq!(
            temporary_root(&root).unwrap(),
            fs::canonicalize(&root).unwrap()
        );
        let project = root.join("project");
        seed(&project).unwrap();
        let evidence: Vec<crate::evidence_types::Evidence> = serde_json::from_slice(
            &fs::read(project.join(".treadle/evidence/report/index.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(evidence.len(), 2);
        assert!(
            matches!(&evidence[0].content, crate::evidence_types::Content::Terminal { plain, .. } if plain.contains("Fixture terminal sample"))
        );
        assert!(
            matches!(&evidence[1].content, crate::evidence_types::Content::Image { path } if path.is_file())
        );
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(project.join(".treadle/state.json")).unwrap())
                .unwrap();
        assert_eq!(state["tasks"][0]["id"], "workspace");
        for (index, name) in [(0, "fixture-workspace"), (1, "fixture-report")] {
            let branch = format!("treadle/{name}");
            assert_eq!(state["tasks"][index]["branch"], branch);
            let worktree = project.join(".treadle/worktrees").join(name);
            assert_eq!(
                state["tasks"][index]["worktree"],
                worktree.to_str().unwrap()
            );
            assert_eq!(
                git(&worktree, &["branch", "--show-current"]).unwrap(),
                branch
            );
        }
        assert_eq!(
            git(
                &project.join(".treadle/worktrees/fixture-workspace"),
                &["diff", "--numstat"]
            )
            .unwrap(),
            "7\t4\tsrc/auth/session.ts"
        );
        assert!(state["tasks"][0]["dispatched_at"].is_null());
        assert!(state["tasks"][0]["exit_code"].is_null());
        assert_eq!(state["tasks"][0]["steps"][0]["status"], "pending");
        assert_eq!(state["tasks"][1]["settled"], true);
        assert_eq!(state["tasks"][1]["exit_code"], 0);
        assert_eq!(state["tasks"][1]["steps"][0]["status"], "done");
        assert_eq!(state["tasks"].as_array().unwrap().len(), 45);
        let request = state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == "request")
            .unwrap();
        assert_eq!(request["plan"]["state"], "pending");
        assert_eq!(request["steps"].as_array().unwrap().len(), 2);
        for (id, verdict) in [
            ("reviewing", "running"),
            ("changes", "changes"),
            ("done", "passed"),
            ("blocked", "blocked"),
        ] {
            let task = state["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|task| task["id"] == id)
                .unwrap();
            assert_eq!(task["review_enabled"], true);
            if matches!(verdict, "running" | "blocked") {
                assert!(task["review"].is_null());
            } else {
                assert_eq!(task["review"]["state"], verdict);
                assert_eq!(task["review"]["at_steps"], 1);
            }
            assert_eq!(task["dispatched_at"].is_null(), verdict != "blocked");
        }
        assert_eq!(state["tasks"][3]["report_git"]["diff"]["insertions"], 7);
        assert_eq!(state["tasks"][1]["time"]["hibernated_ms"], 10_000);
        assert!(project.join("specs/app.md").is_file());
        assert!(seed(&project).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
