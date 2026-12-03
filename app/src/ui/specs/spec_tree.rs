//! Projection of the spec graph with direct tasks, independent of polling or selection.

use crate::daemon::{Module, ReviewState, State, Step, TaskInfo};

pub(super) fn selected_task<'a>(
    workspace: &'a str,
    tabs: Option<&'a crate::workspace_tabs::WorkspaceTabs>,
) -> Option<&'a str> {
    match tabs.and_then(|tabs| tabs.active()) {
        None => Some(workspace),
        Some(tab) if tab.kind == crate::workspace_tabs::Kind::Agent => Some(tab.id.as_str()),
        Some(tab) if tab.kind == crate::workspace_tabs::Kind::Spec => tab
            .id
            .strip_prefix("task-spec:")
            .or_else(|| tab.id.strip_prefix("draft-spec:")),
        Some(_) => None,
    }
}
use crate::plan_expansion::PlanExpansion;
use std::collections::{HashMap, HashSet};

pub(super) const UNASSIGNED: &str = "__client_unassigned__";
const SERVER_UNASSIGNED: &str = "__unassigned__";

pub(super) fn settled_group_id(parent: &str) -> String {
    format!("__client_settled__:{parent}")
}

fn task_module<'a>(state: &'a State, task: &TaskInfo) -> Option<&'a Module> {
    state
        .modules
        .iter()
        .filter(|node| node.id != SERVER_UNASSIGNED)
        .find(|node| node.id == task.module)
}

pub(super) fn spec_task(state: &State, task: &TaskInfo) -> bool {
    !task.manual
        && task.review_of.is_none()
        && !(task.workspace.as_deref() == Some("root") && task_module(state, task).is_none())
}

pub(super) fn spec_has_children(node: &Module, state: &State) -> bool {
    state
        .modules
        .iter()
        .any(|child| child.id != SERVER_UNASSIGNED && child.parent.as_deref() == Some(&node.id))
        || state.tasks.iter().any(|task| {
            spec_task(state, task)
                && task_module(state, task).is_some_and(|module| module.id == node.id)
        })
}

#[derive(Default)]
pub(super) struct SpecActivity {
    needs_you: bool,
}

impl SpecActivity {
    pub fn colour(&self) -> crate::workspace_status::ColourRole {
        use crate::workspace_status::ColourRole;
        if self.needs_you {
            ColourRole::Amber
        } else {
            ColourRole::Accent
        }
    }

    pub fn summary(&self) -> &'static str {
        if self.needs_you {
            "Needs you"
        } else {
            "In progress"
        }
    }
}

pub(super) fn spec_activities(state: &State) -> HashMap<&str, SpecActivity> {
    let mut activities = HashMap::<&str, SpecActivity>::new();
    for task in state
        .tasks
        .iter()
        .filter(|task| !task.settled && spec_task(state, task))
    {
        let status = &task.workspace_status;
        let needs_you = status.needs_you();
        if !needs_you && !status.glyph().is_empty() {
            continue;
        }
        let mut node = task_module(state, task);
        let mut seen = HashSet::new();
        while let Some(current) = node {
            if !seen.insert(current.id.as_str()) {
                break;
            }
            let activity = activities.entry(current.id.as_str()).or_default();
            activity.needs_you |= needs_you;
            node = current
                .parent
                .as_deref()
                .and_then(|parent| state.modules.iter().find(|node| node.id == parent));
        }
    }
    activities
}

pub(super) struct TaskReview<'a> {
    pub reviewer: Option<&'a TaskInfo>,
    pub state: &'static str,
    pub summary: Option<&'a str>,
}

impl TaskReview<'_> {
    pub fn label(&self) -> &str {
        self.reviewer
            .and_then(|reviewer| reviewer.agent.as_deref())
            .unwrap_or("")
    }

    pub fn hint(&self) -> String {
        match self.state {
            "passed" => "Review passed",
            "changes" => "Changes requested",
            "failed" => "Review failed",
            "running" | "reviewing" => "In review",
            _ => "Review not started",
        }
        .into()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReviewSelection<'a> {
    Agent(&'a str),
    Report(&'a str),
}

pub(super) fn review_selection<'a>(state: &'a State, target: &'a TaskInfo) -> ReviewSelection<'a> {
    task_review(state, target)
        .and_then(|review| review.reviewer)
        .filter(|reviewer| crate::workspaces::listed_agent(reviewer, &[target]))
        .map(|reviewer| ReviewSelection::Agent(reviewer.id.as_str()))
        .unwrap_or(ReviewSelection::Report(&target.id))
}

pub(super) fn task_review<'a>(state: &'a State, task: &'a TaskInfo) -> Option<TaskReview<'a>> {
    if task.review_of.is_some() {
        return None;
    }
    let review = task.review.as_ref();
    let reviewer = if let Some(review) = review {
        state
            .tasks
            .iter()
            .find(|candidate| candidate.id == review.reviewer)
    } else {
        state
            .tasks
            .iter()
            .filter(|candidate| candidate.review_of.as_deref() == Some(task.id.as_str()))
            .max_by_key(|candidate| candidate.dispatched_at)
    };
    if review.is_none() && reviewer.is_none() {
        return None;
    }
    Some(TaskReview {
        reviewer,
        state: match review.map(|review| &review.state) {
            Some(ReviewState::Running) => "running",
            Some(ReviewState::Passed) => "passed",
            Some(ReviewState::Changes) => "changes",
            Some(ReviewState::Failed) => "failed",
            None => "not started yet",
        },
        summary: review.and_then(|review| review.summary.as_deref()),
    })
}

pub(super) enum PlanRow<'a> {
    Module(&'a Module, usize),
    Task(&'a TaskInfo, usize),
    Unassigned(usize),
    Settled {
        parent: &'a str,
        count: usize,
        depth: usize,
    },
}
impl PlanRow<'_> {
    fn depth(&self) -> usize {
        match self {
            Self::Module(_, depth) | Self::Task(_, depth) | Self::Unassigned(depth) => *depth,
            Self::Settled { depth, .. } => *depth,
        }
    }
}

pub(super) fn plan_rows(state: &State) -> Vec<PlanRow<'_>> {
    fn task_rows<'a>(
        parent: &'a str,
        tasks: &[&'a TaskInfo],
        depth: usize,
        rows: &mut Vec<PlanRow<'a>>,
    ) {
        rows.extend(
            tasks
                .iter()
                .filter(|task| !task.settled)
                .map(|task| PlanRow::Task(task, depth)),
        );
        let settled: Vec<_> = tasks.iter().filter(|task| task.settled).collect();
        if !settled.is_empty() {
            rows.push(PlanRow::Settled {
                parent,
                count: settled.len(),
                depth,
            });
            rows.extend(
                settled
                    .into_iter()
                    .map(|task| PlanRow::Task(task, depth + 1)),
            );
        }
    }

    fn visit<'a>(
        node: &'a Module,
        depth: usize,
        state: &'a State,
        seen: &mut HashSet<&'a str>,
        rows: &mut Vec<PlanRow<'a>>,
    ) {
        if node.id == SERVER_UNASSIGNED || !seen.insert(&node.id) {
            return;
        }
        rows.push(PlanRow::Module(node, depth));
        for child in state
            .modules
            .iter()
            .filter(|child| child.parent.as_deref() == Some(&node.id))
        {
            visit(child, depth + 1, state, seen, rows);
        }
        let tasks: Vec<_> = state
            .tasks
            .iter()
            .filter(|task| spec_task(state, task))
            .filter(|task| task_module(state, task).is_some_and(|module| module.id == node.id))
            .collect();
        task_rows(&node.id, &tasks, depth + 1, rows);
    }
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    // The first goal row must not depend on the spec files' alphabetical order.
    for goal in state
        .modules
        .iter()
        .filter(|node| node.kind.as_deref() == Some("goal-and-requirements"))
    {
        visit(goal, 0, state, &mut seen, &mut rows);
    }
    for node in state.modules.iter().filter(|node| {
        node.parent
            .as_ref()
            .is_none_or(|parent| !state.modules.iter().any(|node| &node.id == parent))
    }) {
        visit(node, 0, state, &mut seen, &mut rows);
    }
    // Invalid parent links or cycles remain inspectable until validation fixes them.
    for node in &state.modules {
        visit(node, 0, state, &mut seen, &mut rows);
    }
    let unknown: Vec<_> = state
        .tasks
        .iter()
        .filter(|task| spec_task(state, task) && task_module(state, task).is_none())
        .collect();
    if !unknown.is_empty() {
        rows.push(PlanRow::Unassigned(0));
        task_rows(UNASSIGNED, &unknown, 1, &mut rows);
    }
    rows
}

pub(super) fn visible_plan_rows<'a>(
    state: &'a State,
    collapsed: &HashSet<String>,
) -> Vec<PlanRow<'a>> {
    let mut hidden_below = None;
    plan_rows(state)
        .into_iter()
        .filter(|row| {
            let depth = row.depth();
            if hidden_below.is_some_and(|parent| depth > parent) {
                return false;
            }
            hidden_below = None;
            let closed = match row {
                PlanRow::Module(node, _) => collapsed.contains(&node.id),
                PlanRow::Unassigned(_) => collapsed.contains(UNASSIGNED),
                PlanRow::Settled { parent, .. } => collapsed.contains(&settled_group_id(parent)),
                PlanRow::Task(..) => false,
            };
            if closed {
                hidden_below = Some(depth);
            }
            true
        })
        .collect()
}

fn active(task: &TaskInfo) -> bool {
    !task.settled
        && matches!(
            task.status.as_str(),
            "starting" | "working" | "waiting" | "stuck" | "idle"
        )
}

pub(super) fn default_spec_open(node: &Module, state: &State) -> bool {
    if matches!(
        node.kind.as_deref(),
        Some("goal-and-requirements" | "architecture-design")
    ) {
        return true;
    }
    state
        .tasks
        .iter()
        .filter(|task| spec_task(state, task) && active(task))
        .any(|task| {
            let mut next = task_module(state, task).map(|node| node.id.as_str());
            let mut seen = HashSet::new();
            while let Some(id) = next {
                if !seen.insert(id) {
                    break;
                }
                if id == node.id {
                    return true;
                }
                next = state
                    .modules
                    .iter()
                    .find(|node| node.id == id)
                    .and_then(|node| node.parent.as_deref());
            }
            false
        })
}

pub(super) fn sync_expansion(state: &State, expansion: &mut PlanExpansion) {
    for node in state
        .modules
        .iter()
        .filter(|node| default_spec_open(node, state))
    {
        expansion.select(&node.id);
    }
    if state
        .tasks
        .iter()
        .any(|task| spec_task(state, task) && active(task) && task_module(state, task).is_none())
    {
        expansion.select(UNASSIGNED);
    }
}

pub(super) fn open_ancestors(state: &State, id: &str, expansion: &mut PlanExpansion) {
    let mut next = Some(id);
    let mut seen = HashSet::new();
    while let Some(id) = next {
        if !seen.insert(id) {
            break;
        }
        expansion.select(id);
        next = state
            .modules
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.parent.as_deref());
    }
}

pub(super) fn open_task(state: &State, id: &str, expansion: &mut PlanExpansion) {
    if let Some(task) = state
        .tasks
        .iter()
        .find(|task| task.id == id && spec_task(state, task))
    {
        let parent = task_module(state, task)
            .map(|node| node.id.as_str())
            .unwrap_or(UNASSIGNED);
        if task.settled {
            expansion.select(&settled_group_id(parent));
        }
        open_ancestors(state, parent, expansion);
    }
}

pub(super) fn collapsed_specs(state: &State, expansion: &PlanExpansion) -> HashSet<String> {
    let mut collapsed: HashSet<_> = state
        .modules
        .iter()
        .filter(|node| !expansion.is_open(&node.id))
        .map(|node| node.id.clone())
        .collect();
    if !expansion.is_open(UNASSIGNED) {
        collapsed.insert(UNASSIGNED.into());
    }
    for parent in state
        .modules
        .iter()
        .map(|node| node.id.as_str())
        .chain([UNASSIGNED])
    {
        let id = settled_group_id(parent);
        if !expansion.is_open(&id) {
            collapsed.insert(id);
        }
    }
    collapsed
}

pub(super) fn spec_row_text(node: &Module) -> String {
    crate::short_text::clip(&node.title, crate::short_text::Limit::Row)
}

pub(super) fn spec_row_tooltip(node: &Module) -> String {
    crate::short_text::clip(&node.title, crate::short_text::Limit::Tooltip)
}

pub(super) fn spec_task_tooltip(task: &TaskInfo) -> String {
    use crate::short_text::{Limit, clip};
    let name = crate::workspaces::full_workspace_name(task);
    let identity = format!("{} ({})", clip(name, Limit::Tooltip), task.id);
    if name == task.title || task.title.trim().is_empty() {
        identity
    } else {
        format!("{identity}: {}", clip(&task.title, Limit::Tooltip))
    }
}

pub(super) fn kind_label(kind: Option<&str>) -> &str {
    match kind {
        Some("goal-and-requirements") => "Goal",
        Some("architecture-design") => "Architecture",
        Some("module-design") => "Module",
        Some("submodule-design") => "Submodule",
        Some(kind) => kind,
        None => "Group",
    }
}

pub(super) fn step_hint(step: &Step) -> String {
    crate::short_text::clip(&step.title, crate::short_text::Limit::Tooltip)
}

pub(super) fn spec_icon(kind: Option<&str>) -> gpui_kit::assets::IconName {
    use gpui_kit::assets::IconName;
    match kind {
        Some("goal-and-requirements") => IconName::BookOpen,
        Some("architecture-design") => IconName::Network,
        _ => IconName::Box,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn step_hints_use_only_the_title() {
        let mut step = Step {
            title: "Write tests".into(),
            status: "done".into(),
            summary: Some("All formatter cases pass".into()),
            ..Default::default()
        };
        assert_eq!(step_hint(&step), "Write tests");
        step.status = "in_progress".into();
        assert_eq!(step_hint(&step), "Write tests");
        step.status = "done".into();
        step.summary = Some("  ".into());
        assert_eq!(step_hint(&step), "Write tests");
    }

    fn node(id: &str, kind: &str, parent: Option<&str>, path: &str) -> Module {
        Module {
            id: id.into(),
            kind: Some(kind.into()),
            parent: parent.map(str::to_owned),
            path: Some(path.into()),
            title: id.into(),
            ..Default::default()
        }
    }
    fn task(id: &str, module: &str, status: &str) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            module: module.into(),
            status: status.into(),
            ..Default::default()
        }
    }

    #[test]
    fn activity_uses_daemon_status_through_ancestors() {
        use crate::workspace_status::{ColourRole, WorkspaceStatus};
        let mut state = graph();
        state.tasks.clear();
        for (id, module, key) in [
            ("busy", "sub", "working"),
            ("also-busy", "sub", "working"),
            ("review", "module", "reviewing"),
        ] {
            let mut task = task(id, module, "waiting");
            task.phase = "done".into();
            task.workspace_status = WorkspaceStatus::new(key);
            state.tasks.push(task);
        }
        let activities = spec_activities(&state);
        for id in ["goal", "arch", "module"] {
            assert_eq!(activities[id].summary(), "In progress");
            assert_eq!(activities[id].colour(), ColourRole::Accent);
        }
        assert_eq!(activities["sub"].summary(), "In progress");
        assert!(!activities.contains_key("empty"));
        // Invalid spec cycles must not loop forever.
        state
            .modules
            .iter_mut()
            .find(|node| node.id == "goal")
            .unwrap()
            .parent = Some("sub".into());
        assert_eq!(spec_activities(&state)["sub"].summary(), "In progress");
    }

    #[test]
    fn activity_prioritises_daemon_needs_over_busy_at_every_depth() {
        use crate::workspace_status::{ColourRole, WorkspaceStatus};
        let mut state = graph();
        let mut busy = task("busy", "module", "done");
        busy.workspace_status = WorkspaceStatus::new("working");
        let mut attention = task("attention", "sub", "done");
        for key in [
            "waiting",
            "plan_pending",
            "awaiting_you",
            "held",
            "conflicts",
            "check_failed",
            "stuck",
            "setup_failed",
            "no_plan",
            "changes",
            "review_blocked",
            "blocked",
        ] {
            attention.workspace_status = WorkspaceStatus::new(key);
            state.tasks = vec![busy.clone(), attention.clone()];
            let activities = spec_activities(&state);
            for id in ["goal", "arch", "module", "sub"] {
                assert_eq!(activities[id].colour(), ColourRole::Amber, "{key} in {id}");
                assert_eq!(activities[id].summary(), "Needs you", "{key} in {id}");
            }
        }
    }

    #[test]
    fn fixing_and_retrying_never_make_module_dots_amber() {
        use crate::workspace_status::{ColourRole, WorkspaceStatus};
        let mut state = graph();
        for key in ["fixing", "retrying"] {
            let mut task = task("busy", "sub", "working");
            task.workspace_status = WorkspaceStatus::new(key);
            state.tasks = vec![task];
            assert!(spec_activities(&state).values().all(|activity| activity.colour() != ColourRole::Amber));
        }
    }

    #[test]
    fn activity_tooltip_has_no_digits_or_status_details() {
        use crate::workspace_status::WorkspaceStatus;
        let mut state = graph();
        state.tasks = [
            ("working", "Working"),
            ("working", "Working"),
            ("checking", "Checking with #1 · cargo test (2 of 3) · 4m"),
            ("merge_queued", "Queued #1"),
            ("merge_queued", "Queued #2"),
            ("review_queued", "Review queued"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (key, name))| {
            let mut task = task(&index.to_string(), "sub", "working");
            task.workspace_status = WorkspaceStatus::new(key);
            task.workspace_status.name = name.into();
            task
        })
        .collect();
        for expected in ["In progress", "Needs you"] {
            if expected == "Needs you" {
                let mut attention = task("attention", "sub", "waiting");
                attention.workspace_status = WorkspaceStatus::new("waiting");
                state.tasks.push(attention);
            }
            let activities = spec_activities(&state);
            for id in ["goal", "arch", "module", "sub"] {
                let tooltip = activities[id].summary();
                assert!(!tooltip.chars().any(char::is_numeric), "{tooltip}");
                assert_eq!(tooltip, expected);
            }
        }
    }

    #[test]
    fn activity_ignores_settled_hidden_and_inactive_tasks() {
        use crate::workspace_status::WorkspaceStatus;
        let mut state = graph();
        state.tasks.clear();
        for key in [
            "draft",
            "idle",
            "done",
            "ready",
            "merge_queued",
            "merged",
            "settled",
            "exited",
            "hibernated",
            "staged",
        ] {
            let mut task = task(key, "sub", "working");
            task.workspace_status = WorkspaceStatus::new(key);
            state.tasks.push(task);
        }
        for (id, module) in [
            ("settled", "sub"),
            ("manual", "sub"),
            ("reviewer", "sub"),
            ("unknown", "missing"),
        ] {
            let mut task = task(id, module, "working");
            task.workspace_status = WorkspaceStatus::new("waiting");
            task.settled = id == "settled";
            task.manual = id == "manual";
            task.review_of = (id == "reviewer").then(|| "target".into());
            state.tasks.push(task);
        }
        assert!(spec_activities(&state).is_empty());
    }
    fn graph() -> State {
        State {
            archive_bad_rows: 0,
            board_write_error: None,
            update: None,
            checks: Default::default(),
            agents: Vec::new(),
            memory: Vec::new(),
            run_command: None,
            open_files: vec![],
            permission_required_at: 0,
            cua_captures: vec![],
            cua_points: vec![],
            build_id: Some(crate::build_id::BUILD_ID.into()),
            server_busy_agents: None,
            git: true,
            has_commits: true,
            disk_free_bytes: None,
            repo: "/repo".into(),
            name: "Product".into(),
            root: Default::default(),
            modules: vec![
                node(
                    "arch",
                    "architecture-design",
                    Some("goal"),
                    "architecture.md",
                ),
                node(
                    "sub",
                    "submodule-design",
                    Some("module"),
                    "src/agents/adapters/SPEC.md",
                ),
                node(
                    "goal",
                    "goal-and-requirements",
                    None,
                    "goal-and-requirements.md",
                ),
                node(
                    "module",
                    "module-design",
                    Some("arch"),
                    "src/agents/SPEC.md",
                ),
            ],
            tasks: vec![
                task("top", "goal", "draft"),
                task("direct", "module", "done"),
                task("nested", "sub", "working"),
            ],
        }
    }
    fn ids(rows: &[PlanRow<'_>]) -> Vec<(String, usize)> {
        rows.iter()
            .map(|row| match row {
                PlanRow::Module(node, depth) => (node.id.clone(), *depth),
                PlanRow::Task(task, depth) => (task.id.clone(), *depth),
                PlanRow::Unassigned(depth) => ("Unassigned".into(), *depth),
                PlanRow::Settled {
                    parent,
                    count,
                    depth,
                } => (format!("{parent}/Settled ({count})"), *depth),
            })
            .collect()
    }

    #[test]
    fn reviewers_are_hidden_even_when_unassigned_or_explicitly_linked_to_a_module() {
        let mut state = graph();
        let expected = ids(&plan_rows(&state));
        for (id, module, target) in [
            ("r1", "module", "direct"),
            ("r2", "missing", "direct"),
            ("r3", "missing", "deleted"),
        ] {
            let mut reviewer = task(id, module, "working");
            reviewer.review_of = Some(target.into());
            state.tasks.push(reviewer);
        }
        assert_eq!(ids(&plan_rows(&state)), expected);
        assert!(task_review(&state, state.tasks.last().unwrap()).is_none());
    }

    #[test]
    fn review_projection_covers_absent_pending_and_all_verdict_states_without_changing_steps() {
        let mut state = graph();
        state.tasks[1].steps.push(Step {
            title: "Feature work".into(),
            ..Default::default()
        });
        state.tasks[1].progress = crate::daemon::Progress { done: 1, total: 1 };
        assert!(task_review(&state, &state.tasks[1]).is_none());
        let mut reviewer = task("r1", "module", "draft");
        reviewer.review_of = Some("direct".into());
        reviewer.agent = Some("claude".into());
        state.tasks.push(reviewer);
        let pending = task_review(&state, &state.tasks[1]).unwrap();
        assert_eq!(pending.state, "not started yet");
        assert_eq!(pending.reviewer.unwrap().id, "r1");
        assert_eq!(pending.summary, None);
        for (verdict, label) in [
            (ReviewState::Running, "running"),
            (ReviewState::Passed, "passed"),
            (ReviewState::Changes, "changes"),
            (ReviewState::Failed, "failed"),
        ] {
            state.tasks[1].review = Some(crate::daemon::Review {
                visual: None,
                reviewer: "r1".into(),
                state: verdict,
                summary: Some("Review summary".into()),
                at_steps: 1,
                requested_at: 10,
                finished_at: None,
                pin: Default::default(),
            });
            let projected = task_review(&state, &state.tasks[1]).unwrap();
            assert_eq!(projected.state, label);
            assert_eq!(projected.summary, Some("Review summary"));
            assert_eq!(state.tasks[1].steps.len(), 1);
            assert_eq!(
                state.tasks[1].progress,
                crate::daemon::Progress { done: 1, total: 1 }
            );
        }
    }

    #[test]
    fn current_round_is_authoritative_even_when_older_reviewers_follow_it_or_are_missing() {
        let mut state = graph();
        state.tasks[1].review = Some(crate::daemon::Review {
            visual: None,
            reviewer: "new".into(),
            state: ReviewState::Changes,
            summary: Some("Fix this".into()),
            at_steps: 0,
            requested_at: 20,
            finished_at: Some(30),
            pin: Default::default(),
        });
        for id in ["new", "old"] {
            let mut reviewer = task(id, "module", "exited");
            reviewer.review_of = Some("direct".into());
            state.tasks.push(reviewer);
        }
        let review = task_review(&state, &state.tasks[1]).unwrap();
        assert_eq!(review.reviewer.unwrap().id, "new");
        assert_eq!(review.state, "changes");
        state.tasks.retain(|task| task.id != "new");
        let review = task_review(&state, &state.tasks[1]).unwrap();
        assert!(review.reviewer.is_none());
        assert_eq!(review.state, "changes");
        assert_eq!(review.summary, Some("Fix this"));
        assert_eq!(review.hint(), "Changes requested");
    }

    #[test]
    fn review_hint_omits_missing_agents_with_or_without_a_summary() {
        let mut reviewer = task("r1", "module", "exited");
        for summary in [None, Some(""), Some("  "), Some("Looks good")] {
            for present in [false, true] {
                let review = TaskReview {
                    reviewer: present.then_some(&reviewer),
                    state: "passed",
                    summary,
                };
                assert_eq!(review.hint(), "Review passed");
            }
        }
        reviewer.agent = Some("codex".into());
        assert_eq!(
            TaskReview {
                reviewer: Some(&reviewer),
                state: "passed",
                summary: Some("Looks good"),
            }
            .hint(),
            "Review passed"
        );
    }

    #[test]
    fn review_click_selects_a_listed_reviewer_including_saved_screens() {
        let mut state = graph();
        let mut reviewer = task("r1", "module", "working");
        reviewer.review_of = Some("direct".into());
        reviewer.workspace = Some("direct".into());
        reviewer.agent = Some("claude".into());
        reviewer.has_terminal = true;
        state.tasks.push(reviewer);
        state.tasks[1].review = Some(crate::daemon::Review {
            visual: None,
            reviewer: "r1".into(), state: ReviewState::Running,
            summary: Some("A long summary that must remain complete in the review tooltip, even beyond fifty characters.".into()),
            at_steps: 0, requested_at: 20, finished_at: None,
            pin: Default::default(),
        });
        assert_eq!(
            review_selection(&state, &state.tasks[1]),
            ReviewSelection::Agent("r1")
        );
        let projection = task_review(&state, &state.tasks[1]).unwrap();
        assert_eq!(projection.label(), "claude");
        assert_eq!(projection.hint(), "In review");
        for status in ["exited", "hibernated", "draft"] {
            state.tasks.last_mut().unwrap().status = status.into();
            assert_eq!(
                review_selection(&state, &state.tasks[1]),
                ReviewSelection::Agent("r1")
            );
        }
        state.tasks.last_mut().unwrap().status = "working".into();
        state.tasks.last_mut().unwrap().has_terminal = false;
        assert_eq!(
            review_selection(&state, &state.tasks[1]),
            ReviewSelection::Report("direct")
        );
        state.tasks.last_mut().unwrap().has_terminal = true;
        state.tasks[1].review.as_mut().unwrap().state = ReviewState::Passed;
        assert_eq!(
            review_selection(&state, &state.tasks[1]),
            ReviewSelection::Agent("r1")
        );
        state.tasks.pop();
        assert_eq!(
            review_selection(&state, &state.tasks[1]),
            ReviewSelection::Report("direct")
        );
    }

    #[test]
    fn full_structure_connects_goal_architecture_module_submodule_and_direct_tasks() {
        let state = graph();
        assert_eq!(
            ids(&plan_rows(&state)),
            [
                ("goal", 0),
                ("arch", 1),
                ("module", 2),
                ("sub", 3),
                ("nested", 4),
                ("direct", 3),
                ("top", 1)
            ]
            .map(|(id, depth)| (id.into(), depth))
        );
    }

    #[test]
    fn unknown_module_tasks_are_grouped_once_with_or_without_the_server_group() {
        let mut state = graph();
        state.tasks.push(task("orphan", "not-a-spec", "working"));
        assert_eq!(
            &ids(&plan_rows(&state))[7..],
            &[("Unassigned".into(), 0), ("orphan".into(), 1)]
        );
        state.modules.push(Module {
            id: "__unassigned__".into(),
            title: "Unassigned".into(),

            ..Default::default()
        });
        let rows = plan_rows(&state);
        assert_eq!(
            &ids(&rows)[7..],
            &[("Unassigned".into(), 0), ("orphan".into(), 1)]
        );
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(row, PlanRow::Task(task, _) if task.id == "orphan"))
                .count(),
            1
        );
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(row, PlanRow::Unassigned(_)))
                .count(),
            1
        );
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row, PlanRow::Module(node, _) if node.id == SERVER_UNASSIGNED))
        );
    }

    #[test]
    fn goal_and_architecture_default_open_and_active_descendants_open_their_modules() {
        let mut state = graph();
        assert!(
            state
                .modules
                .iter()
                .all(|node| default_spec_open(node, &state))
        );
        state.tasks[2].status = "hibernated".into();
        assert!(default_spec_open(&state.modules[0], &state));
        assert!(default_spec_open(&state.modules[2], &state));
        assert!(!default_spec_open(&state.modules[1], &state));
        assert!(!default_spec_open(&state.modules[3], &state));
        state.tasks[2].status = "waiting".into();
        let mut expansion = PlanExpansion::default();
        sync_expansion(&state, &mut expansion);
        expansion.toggle("arch");
        let collapsed = collapsed_specs(&state, &expansion);
        assert!(collapsed.contains("arch"));
        assert!(!collapsed.contains("module"));
        assert_eq!(
            ids(&visible_plan_rows(&state, &collapsed)),
            [("goal".into(), 0), ("arch".into(), 1), ("top".into(), 1)]
        );
        state.tasks[2].status = "done".into();
        sync_expansion(&state, &mut expansion);
        assert!(!collapsed_specs(&state, &expansion).contains("module"));
        assert!(!collapsed_specs(&state, &expansion).contains("sub"));
        assert!(collapsed_specs(&state, &expansion).contains("arch"));
    }

    #[test]
    fn settled_groups_follow_submodules_and_open_tasks_without_changing_progress() {
        let mut state = graph();
        state.tasks[1].settled = true;
        state.tasks[2].settled = true;
        state.tasks.push(task("open", "module", "done"));
        let mut old = task("old", "module", "exited");
        old.settled = true;
        state.tasks.push(old);
        state.tasks[0].progress = crate::daemon::Progress { done: 5, total: 6 };
        assert_eq!(
            ids(&plan_rows(&state)),
            [
                ("goal", 0),
                ("arch", 1),
                ("module", 2),
                ("sub", 3),
                ("sub/Settled (1)", 4),
                ("nested", 5),
                ("open", 3),
                ("module/Settled (2)", 3),
                ("direct", 4),
                ("old", 4),
                ("top", 1),
            ]
            .map(|(id, depth)| (id.into(), depth))
        );

        let mut expansion = PlanExpansion::default();
        open_ancestors(&state, "sub", &mut expansion);
        let collapsed = collapsed_specs(&state, &expansion);
        assert_eq!(
            ids(&visible_plan_rows(&state, &collapsed)),
            [
                ("goal", 0),
                ("arch", 1),
                ("module", 2),
                ("sub", 3),
                ("sub/Settled (1)", 4),
                ("open", 3),
                ("module/Settled (2)", 3),
                ("top", 1),
            ]
            .map(|(id, depth)| (id.into(), depth))
        );
        expansion.toggle(&settled_group_id("module"));
        let visible = ids(&visible_plan_rows(
            &state,
            &collapsed_specs(&state, &expansion),
        ));
        assert!(visible.contains(&("direct".into(), 4)));
        assert!(visible.contains(&("old".into(), 4)));
        assert!(!visible.iter().any(|(id, _)| id == "nested"));
        assert_eq!(
            state.tasks[0].progress,
            crate::daemon::Progress { done: 5, total: 6 }
        );
    }

    #[test]
    fn empty_modules_remain_and_manual_agents_never_project_or_open_modules() {
        let mut state = graph();
        state.tasks.clear();
        for (id, module) in [
            ("manual", "module"),
            ("manual-orphan", "missing"),
            ("manual-settled", "sub"),
        ] {
            let mut agent = task(id, module, "working");
            agent.manual = true;
            agent.settled = id == "manual-settled";
            state.tasks.push(agent);
        }
        let mut missing = task("missing-default", "", "working");
        missing.workspace = Some("root".into());
        state.tasks.push(missing);
        let mut reviewer = task("reviewer", "sub", "working");
        reviewer.review_of = Some("deleted".into());
        state.tasks.push(reviewer);
        let mut expansion = PlanExpansion::default();
        sync_expansion(&state, &mut expansion);
        for task in &state.tasks {
            open_task(&state, &task.id, &mut expansion);
        }
        assert_eq!(
            ids(&plan_rows(&state)),
            [("goal", 0), ("arch", 1), ("module", 2), ("sub", 3),]
                .map(|(id, depth)| (id.into(), depth))
        );
        assert_eq!(
            ids(&visible_plan_rows(
                &state,
                &collapsed_specs(&state, &expansion)
            )),
            [("goal", 0), ("arch", 1), ("module", 2),].map(|(id, depth)| (id.into(), depth))
        );
        assert!(!expansion.is_open("module"));
        assert!(!expansion.is_open(UNASSIGNED));
    }

    #[test]
    fn module_disclosures_follow_visible_children_including_empty_submodules_and_settled_work() {
        let mut state = graph();
        state.tasks.clear();
        assert!(spec_has_children(&state.modules[3], &state));
        assert!(!spec_has_children(&state.modules[1], &state));
        let mut manual = task("manual", "sub", "working");
        manual.manual = true;
        let mut reviewer = task("reviewer", "sub", "working");
        reviewer.review_of = Some("missing".into());
        state.tasks.extend([manual, reviewer]);
        assert!(!spec_has_children(&state.modules[1], &state));
        let mut settled = task("settled", "sub", "done");
        settled.settled = true;
        state.tasks.push(settled);
        assert!(spec_has_children(&state.modules[1], &state));
        state.tasks[2].module = "module".into();
        assert!(!spec_has_children(&state.modules[1], &state));
    }

    #[test]
    fn unassigned_is_last_and_has_its_own_settled_group_even_with_the_server_group() {
        let mut state = graph();
        let mut settled = task("old-orphan", "", "exited");
        settled.settled = true;
        state
            .tasks
            .extend([settled, task("orphan", "missing", "working")]);
        state.modules.insert(
            0,
            Module {
                id: SERVER_UNASSIGNED.into(),

                ..Default::default()
            },
        );
        assert_eq!(
            &ids(&plan_rows(&state))[7..],
            &[
                ("Unassigned".into(), 0),
                ("orphan".into(), 1),
                (format!("{UNASSIGNED}/Settled (1)"), 1),
                ("old-orphan".into(), 2),
            ]
        );
        let mut expansion = PlanExpansion::default();
        sync_expansion(&state, &mut expansion);
        assert!(expansion.is_open(UNASSIGNED));
        let visible = ids(&visible_plan_rows(
            &state,
            &collapsed_specs(&state, &expansion),
        ));
        assert!(!visible.iter().any(|(id, _)| id == "old-orphan"));
        open_task(&state, "old-orphan", &mut expansion);
        let visible = ids(&visible_plan_rows(
            &state,
            &collapsed_specs(&state, &expansion),
        ));
        assert!(visible.contains(&("old-orphan".into(), 2)));
    }

    #[test]
    fn group_choices_survive_settle_undo_and_polling_and_selection_only_opens() {
        let mut state = graph();
        let mut expansion = PlanExpansion::default();
        sync_expansion(&state, &mut expansion);
        state.tasks[2].settled = true;
        sync_expansion(&state, &mut expansion);
        assert!(expansion.is_open("sub"));
        let group = settled_group_id("sub");
        assert!(!expansion.is_open(&group));
        open_task(&state, "nested", &mut expansion);
        assert!(expansion.is_open(&group));
        expansion.toggle(&group);
        open_task(&state, "nested", &mut expansion);
        assert!(!expansion.is_open(&group));
        state.tasks[2].settled = false;
        sync_expansion(&state, &mut expansion);
        assert!(
            !plan_rows(&state)
                .iter()
                .any(|row| matches!(row, PlanRow::Settled { .. }))
        );
        state.tasks[2].settled = true;
        sync_expansion(&state, &mut expansion);
        assert!(expansion.is_open("sub"));
        assert!(!expansion.is_open(&group));
        expansion.toggle(&group);
        open_task(&state, "direct", &mut expansion);
        sync_expansion(&state, &mut expansion);
        assert!(expansion.is_open(&group));
    }

    #[test]
    fn tasks_are_assigned_only_to_their_explicit_module() {
        let mut state = graph();
        let mut missing = task("linked", "unknown", "working");
        missing.workspace = Some("root".into());
        state.tasks.push(missing);
        let rows = ids(&plan_rows(&state));
        assert_eq!(rows.iter().filter(|(id, _)| id == "nested").count(), 1);
        assert!(rows.contains(&("nested".into(), 4)));
        assert!(!rows.iter().any(|(id, _)| id == "linked"));
        assert!(!rows.iter().any(|(id, _)| id == "Unassigned"));
    }

    #[test]
    fn selecting_specs_and_tasks_accumulates_ancestors_without_overriding_manual_closes() {
        let state = graph();
        let mut expansion = PlanExpansion::default();
        open_task(&state, "nested", &mut expansion);
        open_ancestors(&state, "goal", &mut expansion);
        for id in ["sub", "module", "arch", "goal"] {
            assert!(expansion.is_open(id));
        }
        expansion.toggle("module");
        open_task(&state, &state.tasks[2].id, &mut expansion);
        assert!(!expansion.is_open("module"));
        assert!(expansion.is_open("sub"));
        assert!(expansion.is_open("arch"));
        let unknown = TaskInfo {
            id: "unknown".into(),
            module: "missing".into(),
            ..Default::default()
        };
        let mut state = state;
        state.tasks.push(unknown);
        open_task(&state, "unknown", &mut expansion);
        assert!(expansion.is_open(UNASSIGNED));
    }

    #[test]
    fn row_text_shows_names_only_and_all_type_icons_exist() {
        let mut state = graph();
        state.modules[3].title = "Agent launch".into();
        assert_eq!(spec_row_text(&state.modules[3]), "Agent launch");
        assert_eq!(spec_row_text(&state.modules[0]), "arch");
        assert_eq!(spec_row_text(&state.modules[2]), "goal");
        state.modules[3].path = Some("SPEC.md".into());
        assert_eq!(spec_row_text(&state.modules[3]), "Agent launch");
        assert_eq!(kind_label(Some("submodule-design")), "Submodule");
        use gpui_kit::AssetSource;
        for node in state.modules {
            assert!(
                gpui_kit::assets::AllAssets
                    .load(&spec_icon(node.kind.as_deref()).path())
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn spec_tooltips_name_the_spec_for_folder_flat_and_pathless_specs() {
        let mut module = node(
            "core-review",
            "submodule-design",
            Some("module-core"),
            "src/daemon/review/SPEC.md",
        );
        module.title = "Review".into();
        module.status = Some("draft".into());
        assert_eq!(spec_row_text(&module), "Review");
        assert_eq!(spec_row_tooltip(&module), "Review");
        module.path = Some("docs/modules/app-terminals.md".into());
        assert_eq!(spec_row_tooltip(&module), "Review");
        module.path = Some("SPEC.md".into());
        assert_eq!(spec_row_tooltip(&module), "Review");
        module.path = None;
        module.status = None;
        assert_eq!(spec_row_tooltip(&module), "Review");
    }
}
