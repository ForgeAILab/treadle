//! Settle merged: one confirmed step that settles a project's merged workspaces.
//! The project menus and Monitor share the plan, the prompt and the run.

use super::{agent_close_warning, agents, merged_workspace, workspace_name};
use crate::daemon::{self, Endpoint, Mutation, MutationResult, State, TaskInfo};
use gpui_kit::{AsyncWindowContext, Context, PromptLevel, WeakEntity, Window};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// How the prompt and the results name a workspace that keeps its agent.
pub const SKIPPED: &str = "Skipped: agent working";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub name: String,
    /// The daemon's estimate of its worktree, when measured.
    pub bytes: Option<u64>,
}

/// Merged unsettled workspaces in daemon order, split by the close-confirmation rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub targets: Vec<Target>,
    pub skipped: Vec<String>,
}

fn candidate(task: &TaskInfo) -> bool {
    merged_workspace(task) && task.can_settle()
}

/// An agent that would need a close confirmation keeps its workspace open.
fn busy(state: &State, id: &str) -> bool {
    agents(state, id)
        .iter()
        .any(|task| agent_close_warning(task).is_some())
}

impl Plan {
    pub fn new(state: &State) -> Self {
        let mut plan = Self::default();
        for task in state.tasks.iter().filter(|task| candidate(task)) {
            let name = workspace_name(task);
            if busy(state, &task.id) {
                plan.skipped.push(name);
            } else {
                plan.targets.push(Target {
                    id: task.id.clone(),
                    name,
                    bytes: task.worktree_bytes,
                });
            }
        }
        plan
    }

    pub fn len(&self) -> usize {
        self.targets.len() + self.skipped.len()
    }

    pub fn menu_label(&self) -> Option<String> {
        (self.len() > 0).then(|| format!("Settle merged ({})…", self.len()))
    }

    pub fn title(&self) -> String {
        match self.targets.len() {
            1 => "Settle 1 merged workspace".into(),
            count => format!("Settle {count} merged workspaces"),
        }
    }

    pub fn detail(&self, keep: bool) -> String {
        let size = crate::workspace_report::disk_size;
        let mut lines: Vec<String> = self
            .targets
            .iter()
            .map(|t| match t.bytes {
                Some(bytes) => format!("{} · about {}", t.name, size(bytes)),
                None => t.name.clone(),
            })
            .collect();
        lines.extend(
            self.skipped
                .iter()
                .map(|name| format!("{name} · {SKIPPED}")),
        );
        lines.push(String::new());
        let measured: Vec<u64> = self.targets.iter().filter_map(|t| t.bytes).collect();
        if !measured.is_empty() {
            let total = measured.iter().sum();
            lines.push(format!("About {} in these worktrees", size(total)));
        }
        lines.push(
            if keep {
                "Settling stops their agents and shells. Worktrees and branches are kept."
            } else {
                "Settling stops their agents and shells and removes clean worktrees."
            }
            .into(),
        );
        lines.join("\n")
    }

    /// Only Cancel when every merged workspace is skipped.
    pub fn buttons(&self) -> &'static [&'static str] {
        if self.targets.is_empty() {
            &["Cancel"]
        } else {
            &["Cancel", "Settle"]
        }
    }
}

/// Fresh state decides each settle again just before it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recheck {
    Settle,
    Busy,
    Gone,
}

pub fn recheck(state: &State, id: &str) -> Recheck {
    match state.workspace(id) {
        Some(task) if candidate(task) && busy(state, id) => Recheck::Busy,
        Some(task) if candidate(task) => Recheck::Settle,
        _ => Recheck::Gone,
    }
}

/// The command-error line for one workspace, or None when it settled.
pub fn failure(name: &str, result: &Result<MutationResult, String>) -> Option<String> {
    match result {
        Ok(MutationResult::Uncommitted { count, .. }) => Some(format!(
            "{name}: kept: {count} uncommitted {}",
            if *count == 1 { "file" } else { "files" }
        )),
        Err(error) => Some(format!("{name}: {error}")),
        Ok(_) => None,
    }
}

/// A view that runs Settle merged: the project sidebar and Monitor.
pub trait Host: Sized + 'static {
    fn settle_endpoint(&self) -> Endpoint;
    fn settle_state(&self) -> Option<&State>;
    /// The daemon's record of a workspace that just settled.
    fn settled(&mut self, task: TaskInfo, window: &mut Window, cx: &mut Context<Self>);
    /// The failures so far, one line per workspace; `running` turns false after the last.
    fn settle_report(&mut self, failures: Option<String>, running: bool, cx: &mut Context<Self>);
}

/// Projects with a run in progress; a second confirmation waits for the first to end.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

struct Running(String);
impl Running {
    fn begin(endpoint: &Endpoint) -> Option<Self> {
        let key = endpoint.url();
        RUNNING
            .lock()
            .unwrap()
            .insert(key.clone())
            .then_some(Self(key))
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.lock().unwrap().remove(&self.0);
    }
}

/// Reads the project's cleanup mode, asks, then settles the confirmed workspaces in turn.
pub fn request<V: Host>(view: &V, window: &mut Window, cx: &mut Context<V>) {
    let endpoint = view.settle_endpoint();
    let config = {
        let endpoint = endpoint.clone();
        crate::settings::background(move || {
            daemon::request_json::<serde_json::Value>(&endpoint, "GET", "/api/config", None)
        })
    };
    cx.spawn_in(window, async move |view, cx| {
        let keep = match config.recv().await {
            Ok(Ok(config)) => config["settle_cleanup"] == "keep",
            Ok(Err(error)) => {
                let _ = view.update(cx, |view, cx| view.settle_report(Some(error), false, cx));
                return;
            }
            Err(_) => return,
        };
        let Ok(Some((plan, answer))) = view.update_in(cx, |view, window, cx| {
            let plan = Plan::new(view.settle_state()?);
            let answer = (plan.len() > 0).then(|| {
                window.prompt(
                    PromptLevel::Warning,
                    &plan.title(),
                    Some(&plan.detail(keep)),
                    plan.buttons(),
                    cx,
                )
            })?;
            Some((plan, answer))
        }) else {
            return;
        };
        if answer.await != Ok(1) || plan.targets.is_empty() {
            return;
        }
        let Some(_running) = Running::begin(&endpoint) else {
            return;
        };
        settle(view, cx, endpoint, plan.targets).await;
    })
    .detach();
}

async fn settle<V: Host>(
    view: WeakEntity<V>,
    cx: &mut AsyncWindowContext,
    endpoint: Endpoint,
    targets: Vec<Target>,
) {
    let mut failures: Vec<String> = Vec::new();
    let joined = |failures: &[String]| (!failures.is_empty()).then(|| failures.join("\n"));
    if view
        .update(cx, |view, cx| view.settle_report(None, true, cx))
        .is_err()
    {
        return;
    }
    for target in targets {
        let Ok(recheck) = view.update(cx, |view, _| {
            view.settle_state()
                .map_or(Recheck::Gone, |state| recheck(state, &target.id))
        }) else {
            return;
        };
        match recheck {
            Recheck::Settle => {}
            Recheck::Busy => {
                failures.push(format!("{}: {SKIPPED}", target.name));
                continue;
            }
            Recheck::Gone => continue,
        }
        let mutation = Mutation::Settle {
            task: target.id.clone(),
            settled: true,
            force: false,
        };
        let Ok(result) = daemon::mutate(endpoint.clone(), mutation).recv().await else {
            return;
        };
        failures.extend(failure(&target.name, &result));
        let report = joined(&failures);
        let updated = view.update_in(cx, |view, window, cx| {
            if let Ok(MutationResult::Task(task)) = result {
                view.settled(task, window, cx);
            }
            view.settle_report(report, true, cx);
        });
        if updated.is_err() {
            return;
        }
    }
    let _ = view.update(cx, |view, cx| {
        view.settle_report(joined(&failures), false, cx)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::socket_test_support::Listener;
    use crate::workspace_status::{Gate, WorkspaceStatus};
    use core::prelude::v1::test;
    use gpui_kit::{AppContext as _, IntoElement, Render, TestAppContext, div, px, size};
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Read, Write};

    fn merged(id: &str, title: &str) -> TaskInfo {
        let mut status = WorkspaceStatus::new("merged");
        status.gate = Gate::Merged;
        TaskInfo {
            id: id.into(),
            title: title.into(),
            status: "done".into(),
            has_terminal: true,
            workspace_status: status,
            ..Default::default()
        }
    }

    fn state(tasks: Vec<TaskInfo>) -> State {
        let mut state: State =
            serde_json::from_str(include_str!("../../tests/data/state-multiagent.json")).unwrap();
        state.tasks = tasks;
        state
    }

    #[test]
    fn plan_skips_workspaces_whose_agents_need_a_close_confirmation() {
        let mut tasks = Vec::new();
        for status in ["done", "idle", "hibernated", "exited"] {
            let mut task = merged(&format!("quiet-{status}"), &format!("Quiet {status}"));
            task.status = status.into();
            tasks.push(task);
        }
        for status in ["working", "starting", "waiting", "stuck"] {
            let mut task = merged(&format!("busy-{status}"), &format!("Busy {status}"));
            task.status = status.into();
            tasks.push(task);
        }
        let mut compacting = merged("compacting", "Compacting");
        compacting.compacting = true;
        tasks.push(compacting);
        tasks.push(merged("guest-owner", "Guest working"));
        tasks.push(TaskInfo {
            id: "guest".into(),
            workspace: Some("guest-owner".into()),
            status: "working".into(),
            has_terminal: true,
            ..Default::default()
        });
        let mut keyed = merged("keyed", "Merge key only");
        keyed.workspace_status = WorkspaceStatus::new("idle");
        keyed.workspace_status.merge.key = "merged".into();
        tasks.push(keyed);
        let mut settled = merged("settled", "Already settled");
        settled.settled = true;
        tasks.push(settled);
        let mut setup = merged("setup", "Setting up");
        setup.status = "setting_up".into();
        tasks.push(setup);
        tasks.push(TaskInfo {
            id: "live".into(),
            title: "Live".into(),
            status: "working".into(),
            ..Default::default()
        });
        let plan = Plan::new(&state(tasks));
        assert_eq!(
            plan.targets
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            [
                "quiet-done",
                "quiet-idle",
                "quiet-hibernated",
                "quiet-exited",
                "keyed"
            ]
        );
        assert_eq!(plan.targets[4].name, "Merge key only");
        assert_eq!(
            plan.skipped,
            [
                "Busy working",
                "Busy starting",
                "Busy waiting",
                "Busy stuck",
                "Compacting",
                "Guest working"
            ]
        );
        assert_eq!(plan.len(), 11);
        assert_eq!(plan.menu_label().as_deref(), Some("Settle merged (11)…"));
        assert_eq!(Plan::new(&state(vec![])).menu_label(), None);
    }

    #[test]
    fn prompt_lists_every_name_and_states_the_cleanup_mode() {
        let mut long = merged("long", &"Rename the merge queue settings ".repeat(4));
        long.label = None;
        let mut busy = merged("busy", "Tooltips");
        busy.status = "working".into();
        let plan = Plan::new(&state(vec![
            merged("m1", "Format names"),
            long.clone(),
            busy,
        ]));
        assert_eq!(plan.title(), "Settle 2 merged workspaces");
        let name = crate::workspaces::workspace_name(&long);
        assert!(name.ends_with('…'));
        assert_eq!(
            plan.detail(false),
            format!(
                "Format names\n{name}\nTooltips · Skipped: agent working\n\nSettling stops their agents and shells and removes clean worktrees."
            )
        );
        assert!(plan.detail(true).ends_with(
            "\n\nSettling stops their agents and shells. Worktrees and branches are kept."
        ));
        assert_eq!(plan.buttons(), ["Cancel", "Settle"]);
        let one = Plan::new(&state(vec![merged("m1", "Format names")]));
        assert_eq!(one.title(), "Settle 1 merged workspace");
        let mut busy = merged("busy", "Tooltips");
        busy.status = "waiting".into();
        let none = Plan::new(&state(vec![busy]));
        assert_eq!(none.title(), "Settle 0 merged workspaces");
        assert_eq!(none.buttons(), ["Cancel"]);
    }

    #[test]
    fn prompt_lists_each_size_and_the_total() {
        let gb = 1_000_000_000;
        let mut format = merged("m1", "Format names");
        format.worktree_bytes = Some(19 * gb);
        let mut retry = merged("m2", "Retry login");
        retry.worktree_bytes = Some(4_200_000_000);
        let mut busy = merged("busy", "Tooltips");
        busy.status = "working".into();
        busy.worktree_bytes = Some(30 * gb);
        let plan = Plan::new(&state(vec![
            format,
            retry,
            merged("m3", "Lease expiry"),
            busy,
        ]));
        assert_eq!(
            plan.detail(false),
            "Format names · about 19 GB\nRetry login · about 4.2 GB\nLease expiry\nTooltips · Skipped: agent working\n\nAbout 23 GB in these worktrees\nSettling stops their agents and shells and removes clean worktrees."
        );
        assert!(plan.detail(true).ends_with(
            "\n\nAbout 23 GB in these worktrees\nSettling stops their agents and shells. Worktrees and branches are kept."
        ));
    }

    #[test]
    fn recheck_and_failures_report_each_workspace() {
        let mut busy = merged("busy", "Tooltips");
        busy.status = "working".into();
        let state = state(vec![merged("m1", "Format names"), busy]);
        assert_eq!(recheck(&state, "m1"), Recheck::Settle);
        assert_eq!(recheck(&state, "busy"), Recheck::Busy);
        assert_eq!(recheck(&state, "missing"), Recheck::Gone);
        assert_eq!(
            failure(
                "Format names",
                &Ok(MutationResult::Uncommitted {
                    task: "m1".into(),
                    count: 1
                })
            )
            .as_deref(),
            Some("Format names: kept: 1 uncommitted file")
        );
        assert_eq!(
            failure("Tooltips", &Err("dirty worktree".into())).as_deref(),
            Some("Tooltips: dirty worktree")
        );
        assert_eq!(failure("Tooltips", &Ok(MutationResult::Deleted)), None);
    }

    struct TestHost {
        endpoint: Endpoint,
        state: State,
        settled: Vec<String>,
        report: Option<String>,
        running: bool,
    }
    impl Render for TestHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
    impl Host for TestHost {
        fn settle_endpoint(&self) -> Endpoint {
            self.endpoint.clone()
        }
        fn settle_state(&self) -> Option<&State> {
            Some(&self.state)
        }
        fn settled(&mut self, task: TaskInfo, _: &mut Window, _: &mut Context<Self>) {
            self.settled.push(task.id);
        }
        fn settle_report(
            &mut self,
            failures: Option<String>,
            running: bool,
            _: &mut Context<Self>,
        ) {
            self.report = failures;
            self.running = running;
        }
    }

    fn respond(
        listener: &Listener,
        line: &str,
        body: Option<Value>,
        status: &str,
        response: Value,
    ) {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(crate::test_wait::LIMIT))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        assert_eq!(first, format!("{line} HTTP/1.0\r\n"));
        let mut length = 0;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            if header == "\r\n" {
                break;
            }
            if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse::<usize>().unwrap();
            }
        }
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(
            body,
            (!bytes.is_empty()).then(|| serde_json::from_slice(&bytes).unwrap())
        );
        let response = response.to_string();
        write!(
            socket,
            "HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{response}",
            response.len()
        )
        .unwrap();
    }

    fn wire(id: &str) -> Value {
        json!({"id":id, "title":id, "role":null, "agent":null, "status":"done",
            "has_terminal":false, "settled":true})
    }

    #[gpui_kit::test]
    fn confirmed_settle_runs_one_workspace_at_a_time_without_force(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let mut busy = merged("busy", "Tooltips");
        busy.status = "working".into();
        let tasks = vec![
            merged("m1", "Format names"),
            busy,
            merged("m3", "Retry login"),
            TaskInfo {
                id: "live".into(),
                ..Default::default()
            },
        ];
        let server = std::thread::spawn(move || {
            respond(
                &listener,
                "GET /api/config",
                None,
                "200 OK",
                json!({"settle_cleanup":"keep"}),
            );
            let settle = Some(json!({"settled":true}));
            respond(
                &listener,
                "POST /api/tasks/m1/settle",
                settle.clone(),
                "200 OK",
                wire("m1"),
            );
            respond(
                &listener,
                "POST /api/tasks/m3/settle",
                settle,
                "409 Conflict",
                json!({"error":"uncommitted code", "code":"uncommitted_changes", "uncommitted":2}),
            );
        });
        let window = cx.open_window(size(px(400.), px(300.)), |_, _| TestHost {
            endpoint,
            state: state(tasks),
            settled: vec![],
            report: Some("old error".into()),
            running: false,
        });
        let host = window.root(cx).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            host.update(cx, |view, cx| request(view, window, cx));
        })
        .unwrap();
        crate::test_wait::until("the settle prompt", || {
            cx.run_until_parked();
            cx.has_pending_prompt().then_some(())
        });
        let (title, detail) = cx.pending_prompt().unwrap();
        assert_eq!(title, "Settle 2 merged workspaces");
        assert_eq!(
            detail,
            "Format names\nRetry login\nTooltips · Skipped: agent working\n\nSettling stops their agents and shells. Worktrees and branches are kept."
        );
        cx.simulate_prompt_answer("Settle");
        crate::test_wait::until("both settles", || {
            cx.run_until_parked();
            host.read_with(cx, |view, _| {
                view.report.as_deref() != Some("old error") && !view.running
            })
            .then_some(())
        });
        server.join().unwrap();
        host.read_with(cx, |view, _| {
            assert_eq!(view.settled, ["m1"]);
            assert_eq!(
                view.report.as_deref(),
                Some("Retry login: kept: 2 uncommitted files")
            );
        });
    }
}
