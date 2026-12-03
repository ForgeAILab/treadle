//! Workspace projection. Keep guests in daemon state; group only workspace UI.

use crate::daemon::{Progress, State, TaskInfo};
use crate::theme::{
    ACCENT, AMBER, BADGE_DOT, BADGE_OVERHANG, BADGE_RING, CLAUDE_ORANGE, GREEN, ICON, MUTED, RED,
    TEXT,
};
use gpui_cn::Icon;
use gpui_kit::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement as _, Styled, assets::IconName, div, px, rgb,
};
use std::time::{Duration, Instant};

pub mod settle_merged;

#[derive(Default)]
pub struct SeenDwell {
    selected: Option<(String, Instant)>,
}
impl SeenDwell {
    pub fn reset(&mut self) {
        self.selected = None;
    }
    pub fn observe(&mut self, key: Option<String>, now: Instant) -> bool {
        let Some(key) = key else {
            self.reset();
            return false;
        };
        if self.selected.as_ref().is_none_or(|(old, _)| old != &key) {
            self.selected = Some((key, now));
            return false;
        }
        now.duration_since(self.selected.as_ref().unwrap().1) >= Duration::from_secs(1)
    }
}

pub fn attention_colour(task: &TaskInfo, full: u32) -> u32 {
    if task.attention_id.is_some() && !task.unseen {
        MUTED
    } else {
        full
    }
}

pub fn attention_presentation(
    task: &TaskInfo,
    status: &crate::workspace_status::WorkspaceStatus,
) -> crate::workspace_status::WorkspaceStatus {
    let mut status = status_at(task, status, crate::workspace_report::now_ms());
    if task.attention_id.is_some() && !task.unseen {
        status.colour = crate::workspace_status::ColourRole::Muted;
    }
    status
}

fn status_at(
    task: &TaskInfo,
    status: &crate::workspace_status::WorkspaceStatus,
    now: u64,
) -> crate::workspace_status::WorkspaceStatus {
    let mut status = status.clone();
    if task.settled && task.settled_at.is_some() {
        status.detail.push_str(&format!(
            " · settled {}",
            crate::relative_time::relative(task.settled_at, now)
        ));
    } else if status.key == "stuck"
        && status
            .source_task
            .as_deref()
            .is_none_or(|source| source == task.id)
        && let Some(at) = task.last_progress_at
    {
        status.detail = format!("No output for {}m", now.saturating_sub(at) / 60_000);
    }
    status
}

#[cfg(test)]
#[test]
fn relative_status_text_uses_timestamps_without_changing_the_loaded_row() {
    let mut task = TaskInfo {
        settled: true,
        settled_at: Some(1_000),
        workspace_status: crate::workspace_status::WorkspaceStatus::new("settled"),
        ..Default::default()
    };
    let original = task.workspace_status.detail.clone();
    assert!(
        status_at(&task, &task.workspace_status, 61_000)
            .detail
            .ends_with("settled 1m ago")
    );
    assert!(
        status_at(&task, &task.workspace_status, 121_000)
            .detail
            .ends_with("settled 2m ago")
    );
    assert_eq!(task.workspace_status.detail, original);
    task.settled = false;
    task.last_progress_at = Some(1_000);
    task.workspace_status = crate::workspace_status::WorkspaceStatus::new("stuck");
    assert_eq!(
        status_at(&task, &task.workspace_status, 121_000).detail,
        "No output for 2m"
    );
}

pub fn workspace_presentation(task: &TaskInfo, members: &[&TaskInfo]) -> TaskInfo {
    let mut projected = task.clone();
    projected.unseen = std::iter::once(task)
        .chain(members.iter().copied())
        .any(|member| member.unseen);
    projected.attention_id = task.attention_id.clone().or_else(|| {
        members
            .iter()
            .find_map(|member| member.attention_id.clone())
    });
    projected
}

pub fn workspace_activity(task: &TaskInfo) -> Activity {
    let status = &task.workspace_status;
    if task.settled {
        Activity::Quiet
    } else if status.needs_you() {
        Activity::NeedsYou
    } else if status.check_slot_wait {
        Activity::Quiet
    } else if matches!(
        status.key.as_str(),
        "starting" | "setting_up" | "working" | "reviewing" | "fixing" | "checking" | "merging"
    ) {
        Activity::Working
    } else {
        Activity::Quiet
    }
}

pub fn workspace_dot(task: &TaskInfo) -> Option<u32> {
    badge_color(
        if task.settled {
            BadgeRow::Settled
        } else {
            BadgeRow::Worktree
        },
        workspace_activity(task),
    )
    .map(|ink| attention_colour(task, ink))
}

pub fn workspace_mark(task: &TaskInfo, background: u32) -> Div {
    let icon = if task.workspace_status.plan_pending() {
        crate::ui::status_marks::plan_icon().text_color(rgb(attention_colour(task, AMBER)))
    } else {
        workspace_icon(task)
    };
    icon_with_badge_hint(
        icon,
        workspace_dot(task),
        background,
        task.workspace_status.short_name().into(),
    )
}

pub fn workspace_trailing_mark(task: &TaskInfo) -> Option<Div> {
    let status = &task.workspace_status;
    if status.needs_you() || status.key == "retrying" {
        Some(crate::ui::status_marks::observed_glyph(
            status.glyph(),
            workspace_dot(task).unwrap_or(MUTED),
        ))
    } else if status.check_slot_wait {
        Some(
            div()
                .size(px(ICON))
                .flex_none()
                .child(crate::ui::status_marks::observed_icon(
                    Icon::from(IconName::Clock)
                        .size(px(ICON))
                        .text_color(rgb(MUTED)),
                )),
        )
    } else {
        None
    }
}

pub fn waiting_age(since: Option<u64>, now: u64) -> Option<(String, String)> {
    let minutes = now.saturating_sub(since?) / 60_000;
    let short = if minutes >= 1440 {
        format!("{}d", minutes / 1440)
    } else if minutes >= 60 {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    };
    Some((short, format!("Waiting {minutes} min")))
}

pub fn need_age(since: Option<u64>, now: u64) -> Option<AnyElement> {
    waiting_age(since, now).map(|(label, hint)| {
        div()
            .id("need-age")
            .flex_none()
            .text_size(px(crate::theme::DETAIL_TEXT))
            .text_color(rgb(MUTED))
            .role(Role::Label)
            .aria_label(hint.clone())
            .tooltip(move |_, cx| gpui_cn::Tooltip::build("Waiting for you", cx))
            .child(label)
            .into_any_element()
    })
}

pub fn oldest_need(members: &[&TaskInfo]) -> Option<u64> {
    members.iter().filter_map(|t| t.need_since).min()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttentionTarget {
    pub project: String,
    pub workspace: String,
    pub source: String,
    pub group: u8,
    pub since: u64,
}

pub fn attention_targets(project: &str, state: &State) -> Vec<AttentionTarget> {
    state
        .workspaces()
        .filter(|task| !task.settled)
        .filter_map(|task| {
            let status = &task.workspace_status;
            let needs = task.need_id.is_some() || status.is_source(&task.id) && status.needs_you();
            if !needs && !task.unseen {
                return None;
            }
            let merge = matches!(
                status.merge.key.as_str(),
                "held" | "conflicts" | "check_failed"
            );
            let own_need = if status.is_source(&task.id) {
                status.needs.as_ref()
            } else {
                status
                    .agents
                    .iter()
                    .find(|a| a.task == task.id)
                    .and_then(|a| a.needs.as_ref())
            };
            let review = task
                .attention_id
                .as_deref()
                .is_some_and(|id| id.starts_with("review:"))
                || matches!(own_need, Some(crate::workspace_status::Need::Review));
            let blocked =
                own_need.is_some_and(|n| !matches!(n, crate::workspace_status::Need::Review));
            let group = if blocked || needs && !merge && !review {
                0
            } else if merge {
                1
            } else if review {
                2
            } else {
                3
            };
            Some(AttentionTarget {
                project: project.into(),
                workspace: task.workspace.as_deref().unwrap_or(&task.id).into(),
                source: task.id.clone(),
                group,
                since: (if group == 0 {
                    task.need_since.or(task.attention_since)
                } else {
                    task.attention_since.or(task.need_since)
                })
                .unwrap_or(task.created_at),
            })
        })
        .collect()
}

pub fn next_attention(
    mut targets: Vec<AttentionTarget>,
    current: Option<(&str, &str)>,
) -> Option<AttentionTarget> {
    targets.sort_by(|a, b| {
        (a.group, a.since, &a.project, &a.source).cmp(&(b.group, b.since, &b.project, &b.source))
    });
    let mut seen = std::collections::HashSet::new();
    targets.retain(|t| seen.insert((t.project.clone(), t.workspace.clone())));
    if targets.is_empty() {
        return None;
    }
    let index = current
        .and_then(|(project, workspace)| {
            targets
                .iter()
                .position(|t| t.project == project && t.workspace == workspace)
        })
        .map_or(0, |i| (i + 1) % targets.len());
    Some(targets.remove(index))
}

pub struct AgentIdentity {
    pub name: &'static str,
    pub icon: SharedString,
    pub tint: u32,
}

pub fn identity(agent: Option<&str>) -> AgentIdentity {
    let (name, icon, tint) = match agent {
        Some("claude") => ("Claude", crate::assets::CLAUDE.into(), CLAUDE_ORANGE),
        Some("codex") => ("Codex", crate::assets::OPENAI.into(), TEXT),
        Some("smith") => ("Smith", IconName::Hammer.path(), GREEN),
        Some("pi") => ("pi", crate::assets::PI.into(), TEXT),
        Some("grok") => ("Grok", crate::assets::GROK.into(), TEXT),
        Some("shell") => ("Shell", IconName::Terminal.path(), MUTED),
        _ => ("Agent", IconName::Terminal.path(), MUTED),
    };
    AgentIdentity { name, icon, tint }
}

pub fn agent_icon(agent: Option<&str>) -> Icon {
    let identity = identity(agent);
    Icon::from(identity.icon)
        .size(px(ICON))
        .text_color(rgb(identity.tint))
}

pub fn workspace_name(task: &TaskInfo) -> String {
    crate::short_text::clip(full_workspace_name(task), crate::short_text::Limit::Row)
}

pub fn full_workspace_name(task: &TaskInfo) -> &str {
    if task.id == "root" {
        "Default"
    } else {
        crate::task_name::display(task.label.as_deref(), task.branch.as_deref(), &task.title)
    }
}

pub fn workspace_icon(task: &TaskInfo) -> Icon {
    let status = &task.workspace_status;
    let name = if task.id == "root" {
        IconName::House
    } else if status.merge_icon() {
        IconName::GitMerge
    } else {
        IconName::GitBranch
    };
    Icon::from(name)
        .size(px(ICON))
        .text_color(rgb(attention_colour(
            task,
            if task.attention_id.is_some() {
                status.color()
            } else {
                status.branch_colour().color()
            },
        )))
}

pub fn agent_label(task: &TaskInfo) -> &str {
    task.profile
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| identity(task.agent.as_deref()).name)
}

fn agent_task_name(task: &TaskInfo) -> String {
    let spec = task
        .spec_file
        .as_deref()
        .and_then(|path| std::path::Path::new(path).file_stem())
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty());
    crate::short_text::clip(
        crate::task_name::display(task.label.as_deref(), spec, &task.title),
        crate::short_text::Limit::Row,
    )
}

fn task_agent_label(task: &TaskInfo, members: &[&TaskInfo]) -> String {
    match (task.review_of.as_deref(), task.workspace.as_deref()) {
        (Some(reviewed), _) => members
            .iter()
            .find(|member| member.id == reviewed && member.workspace.is_some() && !member.manual)
            .map(|member| format!("Review · {}", agent_task_name(member)))
            .unwrap_or_else(|| "Review".into()),
        (None, Some(_)) if !task.manual => {
            let name = agent_task_name(task);
            if name.is_empty()
                || members
                    .iter()
                    .find(|member| member.workspace.is_none())
                    .is_some_and(|owner| workspace_name(owner) == name)
            {
                agent_label(task).to_owned()
            } else {
                name
            }
        }
        _ => agent_label(task).to_owned(),
    }
}

pub fn numbered_agent_label(task: &TaskInfo, members: &[&TaskInfo]) -> String {
    let label = task_agent_label(task, members);
    let own_index = members
        .iter()
        .position(|member| member.id == task.id)
        .unwrap_or(0);
    let position = members
        .iter()
        .enumerate()
        .filter(|(_, member)| listed_agent(member, members))
        .filter(|(_, member)| task_agent_label(member, members) == label)
        .filter(|(index, member)| (member.created_at, *index) < (task.created_at, own_index))
        .count()
        + 1;
    if position == 1 {
        label
    } else {
        format!("{label} {position}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeRow {
    Project,
    Worktree,
    Settled,
    Agent,
    AgentTab,
}

pub fn badge_color(row: BadgeRow, activity: Activity) -> Option<u32> {
    if row == BadgeRow::Settled {
        return None;
    }
    Some(match activity {
        Activity::NeedsYou => AMBER,
        Activity::Working => GREEN,
        Activity::Quiet => MUTED,
    })
}

pub fn icon_with_badge(icon: impl Into<Icon>, color: Option<u32>, background: u32) -> Div {
    let hint = match color {
        Some(GREEN) => "Working",
        Some(AMBER) => "Needs you",
        Some(RED) => "Disconnected",
        _ => "Idle",
    };
    icon_with_badge_hint(icon, color, background, hint.to_owned())
}

pub fn icon_with_badge_hint(
    icon: impl Into<Icon>,
    color: Option<u32>,
    background: u32,
    hint: String,
) -> Div {
    div()
        .relative()
        .size(px(ICON))
        .flex_none()
        .child(crate::ui::status_marks::observed_icon(icon.into()))
        .children(color.map(|color| {
            let badge = div()
                .id("activity-badge")
                .role(Role::Label)
                // The parent row or tab owns the live, wrapping tooltip.
                .aria_label(hint)
                .absolute()
                .right(px(-BADGE_OVERHANG))
                .bottom(px(-BADGE_OVERHANG))
                .size(px(BADGE_DOT + 2. * BADGE_RING))
                .rounded_full()
                .border(px(BADGE_RING))
                .border_color(rgb(background))
                .bg(rgb(color));
            #[cfg(test)]
            let badge = gpui_kit::test::TestSupportExt::test_support(badge);
            badge
        }))
}

pub fn agent_activity(task: &TaskInfo) -> Activity {
    let status = agent_presentation(task);
    if status.glyph().is_empty() {
        Activity::Working
    } else {
        Activity::from_status(&status.key)
    }
}

pub fn badged_agent_icon(task: &TaskInfo, row: BadgeRow, background: u32) -> Div {
    icon_with_badge_hint(
        agent_icon(task.agent.as_deref()),
        badge_color(row, agent_activity(task)).map(|color| attention_colour(task, color)),
        background,
        activity_hint(task),
    )
}

pub fn activity_hint(task: &TaskInfo) -> String {
    agent_presentation(task).short_name().into()
}

pub fn review_label(state: &crate::daemon::ReviewState) -> (&'static str, u32) {
    use crate::daemon::ReviewState::*;
    match state {
        Running => (
            crate::workspace_status::definition("reviewing").name,
            ACCENT,
        ),
        Passed => ("Review passed", GREEN),
        Changes => (crate::workspace_status::definition("changes").name, AMBER),
        Failed => ("Review failed", RED),
    }
}

pub fn terminal_choices(
    agents: &[crate::daemon::AgentChoice],
) -> impl Iterator<Item = &crate::daemon::AgentChoice> {
    agents.iter().filter(|agent| agent.installed)
}

pub fn default_guest(task: &TaskInfo) -> bool {
    task.workspace.as_deref() == Some("root")
}

pub fn can_add_agent(task: &TaskInfo) -> bool {
    !task.settled
        && !matches!(
            task.workspace_status.key.as_str(),
            "setting_up" | "setup_failed"
        )
        && (task.id == "root" || (task.worktree.is_some() && task.status != "draft"))
}

/// None permits an immediate close; a message requires the user's confirmation.
pub fn agent_close_warning(task: &TaskInfo) -> Option<String> {
    let name = agent_label(task);
    if task.compacting {
        return Some(format!("{name} is compacting. Stop it?"));
    }
    let state = agent_status(task);
    match state {
        "working" | "starting" | "waiting" | "stuck" | "compacting" => {
            Some(format!("{name} is {state}. Stop it?"))
        }
        _ => None,
    }
}

pub fn project_close_warning(name: &str, busy_agents: usize) -> Option<String> {
    (busy_agents > 0)
        .then(|| format!("{busy_agents} agents are working in {name}. Closing pauses them."))
}

pub fn settle_warning(title: &str, count: usize) -> String {
    format!(
        "{title} has {count} uncommitted {}. Settling stops its agents and keeps the files in the worktree.",
        if count == 1 { "file" } else { "files" }
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddTerminalAction {
    Shell,
    Agent(String),
}

pub fn add_terminal_action(agent: &str) -> Option<AddTerminalAction> {
    match agent {
        "shell" => Some(AddTerminalAction::Shell),
        "" => None,
        _ => Some(AddTerminalAction::Agent(agent.to_string())),
    }
}

pub fn owner<'a>(state: &'a State, id: &str) -> Option<&'a TaskInfo> {
    let task = state.workspace(id)?;
    state.workspace(task.workspace.as_deref().unwrap_or(&task.id))
}

pub fn agents<'a>(state: &'a State, id: &str) -> Vec<&'a TaskInfo> {
    let Some(owner) = owner(state, id) else {
        return Vec::new();
    };
    std::iter::once(owner)
        .chain(
            state
                .tasks
                .iter()
                .filter(|t| t.workspace.as_deref() == Some(&owner.id)),
        )
        .collect()
}

pub fn progress(agents: &[&TaskInfo]) -> Progress {
    agents.iter().fold(Progress::default(), |mut p, t| {
        if t.id == "root" {
            p.done += t.steps.iter().filter(|s| s.status == "done").count();
            p.total += t.steps.len();
        } else {
            p.done += t.progress.done;
            p.total += t.progress.total;
        }
        p
    })
}

pub fn activity_status(task: &TaskInfo) -> &str {
    task.activity_status.as_deref().unwrap_or(&task.status)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Activity {
    NeedsYou,
    Working,
    #[default]
    Quiet,
}

impl Activity {
    pub fn from_status(status: &str) -> Self {
        match status {
            "waiting" | "retrying" | "agent_error" | "stuck" | "setup_failed" | "changes"
            | "review_blocked" | "no_plan" | "plan_pending" | "awaiting_you" => Self::NeedsYou,
            "working" | "starting" | "setting_up" | "reviewing" | "fixing" => Self::Working,
            _ => Self::Quiet,
        }
    }
    fn from_counts(
        needs_you: usize,
        working: usize,
        last_working_at: Option<u64>,
        now: u64,
    ) -> Self {
        if needs_you > 0 {
            Self::NeedsYou
        } else if working > 0 || last_working_at.is_some_and(|at| now.saturating_sub(at) < 2_000) {
            Self::Working
        } else {
            Self::Quiet
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::Quiet => "Idle",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarSelection<'a> {
    #[default]
    None,
    Worktree,
    Agent(&'a str),
}

pub fn sidebar_selection<'a>(
    workspace: &str,
    selected_workspace: &str,
    expanded: bool,
    active_tab: Option<&'a str>,
    listed: &[&TaskInfo],
) -> SidebarSelection<'a> {
    if workspace != selected_workspace {
        SidebarSelection::None
    } else if expanded
        && let Some(id) = active_tab.filter(|id| listed.iter().any(|task| task.id == *id))
    {
        SidebarSelection::Agent(id)
    } else {
        SidebarSelection::Worktree
    }
}

/// The caller supplies the listed agents and the time of their last working poll.
pub fn aggregate_activity(
    agents: &[&TaskInfo],
    last_working_at: Option<u64>,
    now: u64,
) -> Activity {
    let counts = activity_counts(agents.iter().copied());
    counts.activity(last_working_at, now)
}

#[derive(Default)]
pub struct ActivityHistory {
    project: Option<u64>,
}

impl ActivityHistory {
    pub fn poll(&mut self, state: &State, now: u64) {
        for workspace in state
            .workspaces()
            .filter(|t| t.workspace.is_none() && !t.settled)
        {
            if sidebar_agents(state, &workspace.id).iter().any(|task| {
                matches!(
                    agent_presentation(task).key.as_str(),
                    "working" | "starting" | "checking"
                )
            }) {
                self.project = Some(now);
            }
        }
    }

    pub fn project(&self, state: &State, now: u64) -> Activity {
        project_activity(state).activity(self.project, now)
    }

    pub fn project_hint(&self, state: &State, now: u64) -> String {
        match self.project(state, now) {
            Activity::NeedsYou => "Needs you",
            Activity::Working => "In progress",
            Activity::Quiet => "Idle",
        }
        .into()
    }

    pub fn workspace(&self, state: &State, id: &str, _now: u64) -> Activity {
        state
            .workspace(id)
            .map(workspace_activity)
            .unwrap_or_default()
    }
}

pub fn check_waiting_workspace(state: &State) -> Option<&TaskInfo> {
    state
        .workspaces()
        .find(|task| task.workspace.is_none() && task.workspace_status.check_slot_wait)
}

pub fn settled_group(owner: &TaskInfo) -> bool {
    owner.is_settled()
}

/// A task never dispatched and without a worktree has no workspace yet.
/// Default's Overview lists it under To approve instead of the workspace
/// lists. A new empty workspace has its worktree and stays listed.
pub fn unstarted(task: &TaskInfo) -> bool {
    task.id != "root"
        && task.workspace.is_none()
        && task.worktree.is_none()
        && !task.settled
        && task.status == "draft"
        && task.dispatched_at.is_none()
}

/// An owner workspace the daemon reports as merged. It never needs the user.
pub fn merged_workspace(task: &TaskInfo) -> bool {
    let status = &task.workspace_status;
    task.workspace.is_none()
        && (status.gate == crate::workspace_status::Gate::Merged || status.merge.key == "merged")
}

/// The open Settled group lists this many, newest first.
const SETTLED_LIMIT: usize = 3;

#[derive(Default)]
pub struct WorkspaceGroups {
    pub active: Vec<String>,
    pub settled: Vec<String>,
    settled_open: bool,
}

impl WorkspaceGroups {
    /// Polls under the pointer keep listed rows where they are; only `regroup` reorders.
    pub fn sync(&mut self, tasks: &[TaskInfo]) {
        let listed = std::mem::take(&mut self.active);
        self.regroup(tasks);
        let rank: std::collections::HashMap<&str, usize> = self
            .active
            .iter()
            .enumerate()
            .map(|(rank, id)| (id.as_str(), rank))
            .collect();
        let mut active: Vec<String> = listed
            .into_iter()
            .filter(|id| rank.contains_key(id.as_str()))
            .collect();
        // A new row goes after the last listed row that regroup would put before it.
        for (index, id) in self.active.iter().enumerate() {
            if active.contains(id) {
                continue;
            }
            let at = active
                .iter()
                .rposition(|other| rank[other.as_str()] < index)
                .map_or(0, |at| at + 1);
            active.insert(at, id.clone());
        }
        self.active = active;
    }

    pub fn regroup(&mut self, tasks: &[TaskInfo]) {
        self.active.clear();
        let mut settled = Vec::new();
        let mut merged = Vec::new();
        for task in tasks
            .iter()
            .filter(|task| task.workspace.is_none() && !unstarted(task))
        {
            if settled_group(task) {
                settled.push(task);
            } else if merged_workspace(task) {
                merged.push(task.id.clone());
            } else {
                self.active.push(task.id.clone());
            }
        }
        // Merged rows never need the user, so they follow live work in daemon order.
        self.active.extend(merged);
        // Stable ties retain daemon order; missing records without a time go last.
        settled.sort_by_key(|task| std::cmp::Reverse(task.settled_at));
        self.settled = settled.into_iter().map(|task| task.id.clone()).collect();
    }

    pub fn settled_open(&self) -> bool {
        self.settled_open
    }

    pub fn open_settled(&mut self) {
        self.settled_open = true;
    }

    pub fn toggle_settled(&mut self) {
        self.settled_open = !self.settled_open;
    }

    /// The newest settled workspaces, then the selected one while it is older.
    pub fn visible_settled<'a>(&'a self, selected: &str) -> Vec<&'a str> {
        if !self.settled_open {
            return Vec::new();
        }
        let mut visible: Vec<&str> = self
            .settled
            .iter()
            .take(SETTLED_LIMIT)
            .map(String::as_str)
            .collect();
        visible.extend(
            self.settled
                .iter()
                .skip(SETTLED_LIMIT)
                .find(|id| *id == selected)
                .map(String::as_str),
        );
        visible
    }

    /// Explicit selection opens the Settled group; polling and settling never do.
    pub fn reveal(&mut self, id: &str) -> bool {
        let settled = self.settled.iter().any(|settled| settled == id);
        if settled {
            self.open_settled();
        }
        settled
    }
}

/// Shared by sidebar rows, tabs and activity aggregates; progress keeps all members.
pub fn listed_agent(task: &TaskInfo, _members: &[&TaskInfo]) -> bool {
    task.has_agent_terminal() || task.status == "starting"
}

pub fn sidebar_agents<'a>(state: &'a State, id: &str) -> Vec<&'a TaskInfo> {
    let members = agents(state, id);
    members
        .iter()
        .copied()
        .filter(|task| listed_agent(task, &members))
        .collect()
}

pub fn agent_status(task: &TaskInfo) -> &str {
    if task.status == "hibernated" {
        "hibernated"
    } else {
        activity_status(task)
    }
}

pub fn agent_presentation(task: &TaskInfo) -> crate::workspace_status::WorkspaceStatus {
    task.workspace_status
        .agents
        .iter()
        .find(|agent| agent.task == task.id)
        .map(|agent| agent.status.clone())
        .unwrap_or_else(|| crate::workspace_status::WorkspaceStatus::new(agent_status(task)))
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct ProjectActivity {
    pub needs_you: usize,
    pub working: usize,
}
impl ProjectActivity {
    pub fn activity(&self, last_working_at: Option<u64>, now: u64) -> Activity {
        Activity::from_counts(self.needs_you, self.working, last_working_at, now)
    }
    pub fn hint(&self, repo: &str) -> String {
        let mut parts = Vec::new();
        if self.needs_you > 0 {
            parts.push(format!("{} needs you", self.needs_you));
        }
        if self.working > 0 {
            parts.push(format!("{} working", self.working));
        }
        format!(
            "{} · {}",
            single_line(repo),
            if parts.is_empty() {
                "idle".into()
            } else {
                parts.join(", ")
            }
        )
    }
}
pub fn project_activity(state: &State) -> ProjectActivity {
    activity_counts(
        state
            .workspaces()
            .filter(|t| t.workspace.is_none() && !t.settled)
            .flat_map(|workspace| {
                let mut agents = sidebar_agents(state, &workspace.id);
                if matches!(workspace.status.as_str(), "setting_up" | "setup_failed")
                    && !agents.iter().any(|agent| agent.id == workspace.id)
                {
                    agents.push(workspace);
                }
                for task in self::agents(state, &workspace.id) {
                    if task.workspace_status.needs_you()
                        && task.workspace_status.is_source(&task.id)
                        && !agents.iter().any(|agent| agent.id == task.id)
                    {
                        agents.push(task);
                    }
                }
                agents
            }),
    )
}

fn activity_counts<'a>(agents: impl Iterator<Item = &'a TaskInfo>) -> ProjectActivity {
    let mut counts = ProjectActivity::default();
    for task in agents {
        if agent_presentation(task).key == "retrying" {
            continue;
        }
        if task.workspace_status.needs_you() && task.workspace_status.is_source(&task.id) {
            counts.needs_you += 1;
            continue;
        }
        match agent_presentation(task).key.as_str() {
            "waiting" | "stuck" | "setup_failed" => counts.needs_you += 1,
            "working" | "starting" | "setting_up" | "checking" | "merging" => counts.working += 1,
            _ => {}
        }
    }
    counts
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn agent_hint(task: &TaskInfo) -> String {
    agent_presentation(task).short_name().into()
}

pub fn agent_hint_as(task: &TaskInfo, label: &str) -> String {
    agent_description_as(task, label)
}

pub fn phase_hint(state: &State, task: &TaskInfo) -> String {
    let members = agents(state, &task.id);
    agent_hint_as(task, &numbered_agent_label(task, &members))
}

pub fn agent_description_as(task: &TaskInfo, label: &str) -> String {
    crate::short_text::clip(
        &format!("{} · {} · {}", label, agent_label(task), agent_hint(task)),
        crate::short_text::Limit::Tooltip,
    )
}

pub fn agent_name(task: &TaskInfo) -> &'static str {
    identity(task.agent.as_deref()).name
}

pub fn status_label(status: &str) -> &str {
    crate::workspace_status::definition(status).name
}

impl crate::workspace_status::WorkspaceStatus {
    pub fn color(&self) -> u32 {
        self.colour.color()
    }
}

impl crate::workspace_status::ColourRole {
    pub fn color(self) -> u32 {
        use crate::workspace_status::ColourRole;
        match self {
            ColourRole::Accent => ACCENT,
            ColourRole::Amber => AMBER,
            ColourRole::Green => GREEN,
            ColourRole::Red => RED,
            ColourRole::Muted => MUTED,
        }
    }
}

pub fn colour(role: crate::workspace_status::ColourRole) -> u32 {
    role.color()
}

pub fn session_title(state: &State, task: &TaskInfo) -> String {
    let mut title = workspace_name(task).to_owned();
    if let Some(id) = &task.workspace {
        let title_owner = if id == "root" {
            "Default".to_owned()
        } else {
            state
                .workspace(id)
                .map(workspace_name)
                .unwrap_or_else(|| "the workspace".into())
        };
        title.push_str(&format!(" · in {title_owner}"));
    }
    title
}

#[cfg(test)]
pub(crate) fn collision_test_status() -> crate::workspace_status::WorkspaceStatus {
    use crate::workspace_status::*;
    display(
        Gate::Work,
        &Work {
            key: "working".into(),
            ..Default::default()
        },
        &Overlays {
            collisions: vec![CollisionFact {
                peer: "t247".into(),
                title: "report-pages".into(),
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
                branch: "treadle/report-pages".into(),
                head: "abcdef0".into(),
                dirty: true,
                wait: Some(WaitAction {
                    task: "t1".into(),
                    after: "t247".into(),
                    enabled: true,
                    reason: None,
                    cancel: false,
                }),
            }],
            ..Default::default()
        },
        &MergeStatus::default(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn next_attention_orders_groups_then_age_deduplicates_workspaces_and_wraps() {
        let target = |project: &str, workspace: &str, source: &str, group, since| AttentionTarget {
            project: project.into(),
            workspace: workspace.into(),
            source: source.into(),
            group,
            since,
        };
        let targets = vec![
            target("b", "ready", "worker", 3, 1),
            target("a", "review", "reviewer", 2, 1),
            target("a", "merge", "merge-agent", 1, 1),
            target("b", "blocked", "guest", 0, 20),
            target("a", "oldest", "owner", 0, 10),
            target("a", "oldest", "less-urgent", 2, 0),
        ];
        let first = next_attention(targets.clone(), None).unwrap();
        assert_eq!(
            (&first.project, &first.workspace, &first.source),
            (&"a".into(), &"oldest".into(), &"owner".into())
        );
        let mut current = first;
        for (project, workspace, source) in [
            ("b", "blocked", "guest"),
            ("a", "merge", "merge-agent"),
            ("a", "review", "reviewer"),
            ("b", "ready", "worker"),
            ("a", "oldest", "owner"),
        ] {
            current = next_attention(
                targets.clone(),
                Some((&current.project, &current.workspace)),
            )
            .unwrap();
            assert_eq!(
                (
                    current.project.as_str(),
                    current.workspace.as_str(),
                    current.source.as_str()
                ),
                (project, workspace, source)
            );
        }
        assert!(next_attention(vec![], None).is_none());
    }

    #[test]
    fn seen_finished_work_leaves_navigation_but_seen_unresolved_needs_remain() {
        let mut state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        state.tasks.clear();
        state.root = TaskInfo {
            id: "root".into(),
            ..Default::default()
        };
        state.tasks.push(TaskInfo {
            id: "worker".into(),
            workspace: Some("root".into()),
            need_id: Some("question".into()),
            need_since: Some(10),
            attention_id: Some("need:question".into()),
            unseen: false,
            ..Default::default()
        });
        state.tasks.push(TaskInfo {
            id: "finished".into(),
            attention_id: Some("finished:one".into()),
            unseen: true,
            attention_since: Some(1),
            ..Default::default()
        });
        let targets = attention_targets("project", &state);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].source, "worker");
        assert_eq!(targets[0].workspace, "root");
        state.tasks[1].unseen = false;
        let targets = attention_targets("project", &state);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].group, 0);
    }
    #[test]
    fn seen_dwell_requires_a_continuous_foreground_second_for_the_same_attention() {
        let now = Instant::now();
        let mut dwell = SeenDwell::default();
        assert!(!dwell.observe(Some("workspace:question-1".into()), now));
        assert!(!dwell.observe(
            Some("workspace:question-1".into()),
            now + Duration::from_millis(999)
        ));
        assert!(dwell.observe(
            Some("workspace:question-1".into()),
            now + Duration::from_secs(1)
        ));
        assert!(!dwell.observe(
            Some("workspace:question-2".into()),
            now + Duration::from_secs(1)
        ));
        assert!(!dwell.observe(None, now + Duration::from_millis(1500)));
        assert!(!dwell.observe(
            Some("workspace:question-2".into()),
            now + Duration::from_secs(2)
        ));
        dwell.reset();
        assert!(!dwell.observe(
            Some("workspace:question-2".into()),
            now + Duration::from_secs(3)
        ));
        assert!(dwell.observe(
            Some("workspace:question-2".into()),
            now + Duration::from_secs(4)
        ));
    }

    #[test]
    fn acknowledged_marks_keep_their_glyph_and_use_the_shared_muted_ink() {
        let mut task = TaskInfo {
            attention_id: Some("need:one".into()),
            unseen: true,
            ..Default::default()
        };
        for key in [
            "waiting",
            "stuck",
            "plan_pending",
            "held",
            "changes",
            "ready",
        ] {
            let status = crate::workspace_status::WorkspaceStatus::new(key);
            task.unseen = true;
            assert_eq!(attention_presentation(&task, &status).colour, status.colour);
            task.unseen = false;
            let seen = attention_presentation(&task, &status);
            assert_eq!(seen.glyph(), status.glyph());
            assert_eq!(seen.color(), MUTED);
            assert_eq!(attention_colour(&task, status.color()), MUTED);
        }
        task.attention_id = None;
        assert_eq!(attention_colour(&task, AMBER), AMBER);
    }
    #[test]
    fn attention_ages_are_compact_saturate_future_clocks_and_roll_up_oldest() {
        use super::*;
        assert_eq!(waiting_age(None, 0), None);
        for (minutes, label) in [
            (0, "0m"),
            (4, "4m"),
            (59, "59m"),
            (60, "1h"),
            (120, "2h"),
            (1440, "1d"),
        ] {
            assert_eq!(
                waiting_age(Some(0), minutes * 60_000),
                Some((label.into(), format!("Waiting {minutes} min")))
            );
        }
        assert_eq!(waiting_age(Some(100), 0).unwrap().0, "0m");
        let a = TaskInfo {
            need_since: Some(20),
            ..Default::default()
        };
        let b = TaskInfo {
            need_since: Some(10),
            ..Default::default()
        };
        assert_eq!(oldest_need(&[&a, &b]), Some(10));
    }
    use super::*;

    #[test]
    fn collision_workspace_hints_keep_full_paths_without_changing_the_agent_state() {
        for key in ["working", "idle"] {
            let mut status = crate::workspace_status::WorkspaceStatus::new(key);
            status.context = collision_test_status().context;
            let own = crate::workspace_status::WorkspaceStatus::new(key);
            status.agents = vec![crate::workspace_status::AgentStatus {
                task: "t1".into(),
                who: "codex".into(),
                now: own.name.clone(),
                needs: own.needs.clone(),
                colour: own.colour,
                status: own.clone(),
            }];
            let task = TaskInfo {
                id: "t1".into(),
                workspace_status: status,
                ..Default::default()
            };
            let hint = task.workspace_status.description();
            assert!(hint.contains("src/daemon/views.rs"));
            assert!(hint.contains("Will conflict: Git reports a conflict."));
            assert!(!hint.contains("live_status_at (views.rs)"));
            assert_eq!(agent_presentation(&task), own);
            assert!(!activity_hint(&task).contains("src/daemon/views.rs"));
        }
    }

    #[test]
    fn agent_rows_tabs_and_hints_use_only_the_daemons_agent_entry() {
        let state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        for merge_key in [
            "conflicts",
            "held",
            "check_failed",
            "merge_queued",
            "merged",
        ] {
            for own_key in [
                "working",
                "checking",
                "waiting",
                "stuck",
                "exited",
                "hibernated",
            ] {
                let own = crate::workspace_status::WorkspaceStatus::new(own_key);
                let mut task = TaskInfo {
                    id: "t1".into(),
                    agent: Some("codex".into()),
                    has_terminal: true,
                    status: "idle".into(),
                    workspace_status: crate::workspace_status::WorkspaceStatus::new(merge_key),
                    ..Default::default()
                };
                task.workspace_status.agents = vec![crate::workspace_status::AgentStatus {
                    task: task.id.clone(),
                    who: "codex".into(),
                    now: own.name.clone(),
                    needs: own.needs.clone(),
                    colour: own.colour,
                    status: own.clone(),
                }];
                assert_eq!(agent_presentation(&task), own);
                assert!(agent_hint(&task).ends_with(&own.name));
                assert!(
                    !agent_description_as(&task, "codex").contains(&task.workspace_status.name)
                );
                let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
                tabs.sync_agents(&[&task]);
                assert_eq!(tabs.get("t1").unwrap().status, own_key);
                assert_eq!(
                    agent_activity(&task),
                    if own.glyph().is_empty() {
                        Activity::Working
                    } else {
                        Activity::from_status(own_key)
                    }
                );
            }
        }
    }

    #[test]
    fn branch_merge_needs_count_once_with_multiple_agents() {
        for key in ["conflicts", "held", "check_failed"] {
            let mut owner = TaskInfo {
                id: "t1".into(),
                agent: Some("codex".into()),
                status: "working".into(),
                has_terminal: true,
                workspace_status: crate::workspace_status::WorkspaceStatus::new(key),
                ..Default::default()
            };
            owner.workspace_status.source_task = Some(owner.id.clone());
            let guest = TaskInfo {
                id: "t2".into(),
                agent: Some("codex".into()),
                workspace: Some(owner.id.clone()),
                status: "working".into(),
                has_terminal: true,
                workspace_status: crate::workspace_status::WorkspaceStatus::new("working"),
                ..Default::default()
            };
            let mut state: State =
                serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
            state.root.has_terminal = false;
            state.tasks = vec![owner, guest];
            assert_eq!(project_activity(&state).needs_you, 1);
        }
    }

    #[test]
    fn workspace_names_prefer_labels_then_branch_slugs_then_titles() {
        let mut task = TaskInfo {
            id: "t1".into(),
            label: Some("Login fix".into()),
            branch: Some("treadle/login-retry".into()),
            title: "Retry login after a temporary server failure".into(),
            ..Default::default()
        };
        assert_eq!(workspace_name(&task), "Login fix");
        task.label = None;
        assert_eq!(workspace_name(&task), "login-retry");
        task.branch = None;
        assert_eq!(workspace_name(&task), task.title);
        task.id = "root".into();
        assert_eq!(workspace_name(&task), "Default");
    }

    #[test]
    fn leading_workspace_icon_uses_canonical_merge_state_even_with_a_passed_review() {
        for (key, icon, color) in [
            ("working", IconName::GitBranch, MUTED),
            ("ready", IconName::GitBranch, MUTED),
            ("merge_queued", IconName::GitBranch, MUTED),
            ("merging", IconName::GitBranch, MUTED),
            ("held", IconName::GitBranch, AMBER),
            ("conflicts", IconName::GitBranch, AMBER),
            ("check_failed", IconName::GitBranch, AMBER),
            ("merged", IconName::GitMerge, MUTED),
        ] {
            let task = TaskInfo {
                id: "t1".into(),
                phase: "done".into(),
                workspace_status: crate::workspace_status::WorkspaceStatus::new(key),
                ..Default::default()
            };
            assert!(
                matches!(workspace_icon(&task).source(), gpui_cn::IconSource::Path(path) if path == &icon.path())
            );
            assert_eq!(task.workspace_status.branch_colour().color(), color);
        }
    }

    #[test]
    fn inherited_status_does_not_count_the_same_request_for_attention_twice() {
        let mut state = fixture_state_for_attention();
        assert_eq!(project_activity(&state).needs_you, 1);
        state.tasks[0].activity_status = Some("waiting".into());
        state.tasks[0].has_terminal = true;
        assert_eq!(project_activity(&state).needs_you, 2);
    }

    fn fixture_state_for_attention() -> State {
        let mut status = crate::workspace_status::WorkspaceStatus::new("plan_pending");
        status.source_task = Some("guest".into());
        let owner = TaskInfo {
            id: "owner".into(),
            workspace_status: status.clone(),
            ..Default::default()
        };
        let guest = TaskInfo {
            id: "guest".into(),
            workspace: Some("owner".into()),
            workspace_status: status,
            ..Default::default()
        };
        let mut state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        state.root.has_terminal = false;
        state.tasks = vec![owner, guest];
        state
    }

    fn settled_tasks(count: usize) -> Vec<TaskInfo> {
        (1..=count)
            .map(|index| TaskInfo {
                id: format!("t{index}"),
                settled: true,
                settled_at: Some(index as u64),
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn settled_workspaces_sort_by_settle_time_with_missing_records_last() {
        let mut tasks = settled_tasks(4);
        tasks[0].settled_at = Some(300);
        tasks[1].settled_at = None;
        tasks[2].settled_at = Some(500);
        tasks[3].settled_at = Some(300);
        tasks.push(TaskInfo {
            id: "active".into(),
            ..Default::default()
        });
        tasks.push(TaskInfo {
            id: "guest".into(),
            workspace: Some("t3".into()),
            settled: true,
            settled_at: Some(900),
            ..Default::default()
        });
        let mut groups = WorkspaceGroups::default();
        groups.sync(&tasks);
        assert_eq!(groups.active, ["active"]);
        assert_eq!(groups.settled, ["t3", "t1", "t4", "t2"]);
        tasks[1].settled_at = Some(1_000);
        groups.regroup(&tasks);
        assert_eq!(groups.settled, ["t2", "t3", "t1", "t4"]);
    }

    fn owner_row(id: &str, merged: bool) -> TaskInfo {
        let mut task = TaskInfo {
            id: id.into(),
            ..Default::default()
        };
        if merged {
            task.workspace_status.gate = crate::workspace_status::Gate::Merged;
        }
        task
    }

    #[test]
    fn regroup_sorts_merged_owners_after_live_work_in_daemon_order() {
        let mut tasks = vec![
            owner_row("m1", true),
            owner_row("a", false),
            owner_row("m2", false),
            owner_row("b", false),
        ];
        tasks[2].workspace_status.merge.key = "merged".into();
        tasks.push(TaskInfo {
            workspace: Some("m1".into()),
            ..owner_row("guest", true)
        });
        let mut settled = settled_tasks(2);
        settled[0].workspace_status.gate = crate::workspace_status::Gate::Merged;
        tasks.extend(settled);
        let mut groups = WorkspaceGroups::default();
        groups.regroup(&tasks);
        assert_eq!(groups.active, ["a", "b", "m1", "m2"]);
        assert_eq!(groups.settled, ["t2", "t1"]);
        assert!(merged_workspace(&tasks[0]) && merged_workspace(&tasks[2]));
        assert!(!merged_workspace(&tasks[1]) && !merged_workspace(&tasks[4]));
    }

    #[test]
    fn unstarted_drafts_are_not_workspaces_until_dispatched() {
        let mut draft = owner_row("draft", false);
        draft.status = "draft".into();
        let mut empty = draft.clone();
        empty.id = "empty".into();
        empty.worktree = Some("/fixture/empty".into());
        let mut tasks = vec![owner_row("a", false), draft, empty];
        let mut groups = WorkspaceGroups::default();
        groups.regroup(&tasks);
        assert_eq!(
            groups.active,
            ["a", "empty"],
            "an empty workspace has its worktree"
        );
        assert!(unstarted(&tasks[1]));
        tasks.pop();
        tasks[1].status = "starting".into();
        tasks[1].dispatched_at = Some(1);
        groups.sync(&tasks);
        assert_eq!(groups.active, ["a", "draft"]);
        assert!(!unstarted(&tasks[1]));
    }

    #[test]
    fn sync_keeps_listed_rows_still_and_regroup_moves_merged_rows_last() {
        let mut tasks = vec![
            owner_row("a", false),
            owner_row("b", false),
            owner_row("c", false),
        ];
        let mut groups = WorkspaceGroups::default();
        groups.regroup(&tasks);
        tasks[0].workspace_status.gate = crate::workspace_status::Gate::Merged;
        groups.sync(&tasks);
        assert_eq!(groups.active, ["a", "b", "c"]);
        tasks.push(owner_row("d", false));
        tasks.push(owner_row("m", true));
        groups.sync(&tasks);
        assert_eq!(groups.active, ["a", "b", "c", "d", "m"]);
        tasks[1].settled = true;
        groups.sync(&tasks);
        assert_eq!(groups.active, ["a", "c", "d", "m"]);
        assert_eq!(groups.settled, ["b"]);
        groups.regroup(&tasks);
        assert_eq!(groups.active, ["c", "d", "a", "m"]);
        tasks[1].settled = false;
        groups.sync(&tasks);
        assert_eq!(groups.active, ["b", "c", "d", "a", "m"]);
        assert!(groups.settled.is_empty());
    }

    #[test]
    fn settled_starts_closed_and_remembers_each_projects_choice_across_updates() {
        let mut tasks = settled_tasks(2);
        let mut first = WorkspaceGroups::default();
        let mut second = WorkspaceGroups::default();
        first.sync(&tasks);
        second.sync(&tasks);
        assert!(!first.settled_open());
        assert!(first.visible_settled("").is_empty());
        first.toggle_settled();
        tasks.extend(settled_tasks(3).into_iter().skip(2));
        for _ in 0..3 {
            first.sync(&tasks);
            second.regroup(&tasks);
            assert!(first.settled_open());
            assert!(!second.settled_open());
        }
        first.toggle_settled();
        tasks[0].settled = false;
        first.regroup(&tasks);
        tasks[0].settled = true;
        first.sync(&tasks);
        assert!(!first.settled_open());
        first.regroup(&[]);
        first.sync(&tasks);
        assert!(!first.settled_open());
    }

    #[test]
    fn open_settled_lists_the_newest_three_and_a_selected_older_one_fourth() {
        for count in [0, 1, 3, 4, 8] {
            let mut groups = WorkspaceGroups::default();
            groups.sync(&settled_tasks(count));
            assert!(groups.visible_settled("").is_empty());
            groups.open_settled();
            let newest: Vec<String> = groups.settled.iter().take(SETTLED_LIMIT).cloned().collect();
            assert_eq!(groups.visible_settled(""), newest);
            assert_eq!(groups.visible_settled("active"), newest);
            if let Some(oldest) = groups.settled.last().filter(|_| count > SETTLED_LIMIT) {
                let mut expected = newest.clone();
                expected.push(oldest.clone());
                assert_eq!(groups.visible_settled(oldest), expected);
            }
            if let Some(newest_id) = newest.first() {
                assert_eq!(groups.visible_settled(newest_id), newest);
            }
            groups.sync(&settled_tasks(count));
            assert_eq!(groups.visible_settled(""), newest);
            groups.toggle_settled();
            assert!(groups.visible_settled("t1").is_empty());
        }
    }

    #[test]
    fn explicit_selection_opens_settled_without_polling_reopening_it() {
        let tasks = settled_tasks(12);
        let mut groups = WorkspaceGroups::default();
        groups.sync(&tasks);
        assert!(!groups.reveal("missing"));
        assert!(!groups.settled_open());
        assert!(groups.reveal("t4"));
        assert!(groups.settled_open());
        assert_eq!(groups.visible_settled("t4"), ["t12", "t11", "t10", "t4"]);
        assert_eq!(
            sidebar_selection("t4", "t4", false, None, &[]),
            SidebarSelection::Worktree
        );
        groups.toggle_settled();
        groups.sync(&tasks);
        assert!(!groups.settled_open());
        assert!(groups.visible_settled("t4").is_empty());
        assert!(groups.reveal("t1"));
        assert_eq!(groups.visible_settled("t1"), ["t12", "t11", "t10", "t1"]);
    }

    #[test]
    fn worktree_counts_still_include_all_members_without_default_board_totals() {
        let mut state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        state.root.progress = Progress {
            done: 100,
            total: 100,
        };
        state.tasks.push(TaskInfo {
            id: "t6".into(),
            settled: true,
            progress: Progress { done: 3, total: 3 },
            ..Default::default()
        });
        state.tasks.push(TaskInfo {
            id: "t7".into(),
            workspace: Some("t6".into()),
            progress: Progress { done: 1, total: 1 },
            ..Default::default()
        });
        assert_eq!(progress(&agents(&state, "root")), Progress::default());
        assert_eq!(
            progress(&agents(&state, "t1")),
            Progress { done: 2, total: 4 }
        );
        assert_eq!(
            progress(&agents(&state, "t6")),
            Progress { done: 4, total: 4 }
        );
        state.tasks[4].settled = false;
        assert_eq!(
            progress(&agents(&state, "t6")),
            Progress { done: 4, total: 4 }
        );
    }
    #[test]
    fn fixture_projects_guests_under_their_owner() {
        let state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        assert_eq!(
            state.workspaces().filter(|t| t.workspace.is_none()).count(),
            2
        );
        let members = agents(&state, "t3");
        assert_eq!(
            members.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t1", "t2", "t3", "t4"]
        );
        assert_eq!(progress(&members), Progress { done: 2, total: 4 });
        assert_eq!(owner(&state, "t4").unwrap().id, "t1");
        assert_eq!(progress(&agents(&state, "root")).total, 0);
        assert!(session_title(&state, state.workspace("t2").unwrap()).contains("in t1"));
    }
    #[test]
    fn attention_priority_and_activity_text() {
        let owner = TaskInfo {
            status: "idle".into(),
            ..Default::default()
        };
        let mut guest = TaskInfo {
            status: "working".into(),
            ..Default::default()
        };
        assert_eq!(
            aggregate_activity(&[&owner, &guest], None, 0),
            Activity::Working
        );
        guest.status = "stuck".into();
        guest.last_progress_at = Some(0);
        assert_eq!(
            aggregate_activity(&[&owner, &guest], None, 0),
            Activity::NeedsYou
        );
        guest.workspace_status = crate::workspace_status::WorkspaceStatus::new("stuck");
        assert_eq!(activity_hint(&guest), "Stuck");
        let waiting = TaskInfo {
            status: "waiting".into(),
            ..Default::default()
        };
        assert_eq!(
            aggregate_activity(&[&guest, &waiting], None, 0),
            Activity::NeedsYou
        );
        assert_eq!(activity_hint(&waiting), "Needs you");
        assert_eq!(aggregate_activity(&[&owner], None, 0), Activity::Quiet);
        let finished = TaskInfo {
            id: "owner".into(),
            status: "done".into(),
            ..Default::default()
        };
        assert!(!settled_group(&finished));
        let settled = TaskInfo {
            settled: true,
            ..finished
        };
        assert!(settled_group(&settled));
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use crate::assets::{AppAssets, CLAUDE, OPENAI};
    use gpui_kit::AssetSource;
    #[test]
    fn owner_and_manual_agents_keep_profile_names_and_cli_icons() {
        for (kind, name, icon) in [
            ("claude", "Claude", SharedString::from(CLAUDE)),
            ("codex", "Codex", SharedString::from(OPENAI)),
            ("smith", "Smith", IconName::Hammer.path()),
            ("shell", "Shell", IconName::Terminal.path()),
        ] {
            let mut task = TaskInfo {
                agent: Some(kind.into()),
                title: "Product task title".into(),
                ..Default::default()
            };
            assert_eq!(numbered_agent_label(&task, &[&task]), name);
            assert_eq!(identity(task.agent.as_deref()).icon, icon);
            assert!(AppAssets.load(&icon).unwrap().is_some());
            assert!(
                matches!(agent_icon(Some(kind)).source(), gpui_cn::IconSource::Path(path) if path == &icon)
            );
            task.profile = Some("custom recipe".into());
            assert_eq!(numbered_agent_label(&task, &[&task]), "custom recipe");
            assert_eq!(identity(task.agent.as_deref()).icon, icon);
        }
        assert_eq!(identity(Some("claude")).tint, 0xd97757);
        assert_eq!(identity(Some("codex")).tint, TEXT);
    }

    #[test]
    fn reviewers_use_review_labels_with_their_original_agent_icons_and_badges() {
        for agent in ["claude", "codex", "smith"] {
            let task = TaskInfo {
                agent: Some(agent.into()),
                profile: Some("custom reviewer".into()),
                review_of: Some("t1".into()),
                status: "working".into(),
                ..Default::default()
            };
            assert_eq!(numbered_agent_label(&task, &[&task]), "Review");
            assert_eq!(
                identity(task.agent.as_deref()).icon,
                identity(Some(agent)).icon
            );
            assert_eq!(
                badge_color(BadgeRow::Agent, Activity::from_status(agent_status(&task))),
                Some(GREEN)
            );
            assert_eq!(
                badge_color(
                    BadgeRow::AgentTab,
                    Activity::from_status(agent_status(&task))
                ),
                Some(GREEN)
            );
        }
    }

    #[test]
    fn member_names_prefer_labels_then_spec_stems_then_clipped_titles() {
        let owner = TaskInfo {
            id: "owner".into(),
            label: Some("settled-spec-read".into()),
            profile: Some("codex".into()),
            has_terminal: true,
            ..Default::default()
        };
        let mut member = TaskInfo {
            id: "member".into(),
            workspace: Some(owner.id.clone()),
            label: Some("  Report page  ".into()),
            spec_file: Some("docs/tasks/report-spec-page.md".into()),
            branch: Some("treadle/owner-branch".into()),
            title: "Long task title with details ".repeat(10),
            profile: Some("codex".into()),
            has_terminal: true,
            ..Default::default()
        };
        assert_eq!(
            numbered_agent_label(&member, &[&owner, &member]),
            "Report page"
        );
        member.label = Some("  ".into());
        assert_eq!(
            numbered_agent_label(&member, &[&owner, &member]),
            "report-spec-page"
        );
        member.spec_file = None;
        assert_eq!(
            numbered_agent_label(&member, &[&owner, &member]),
            crate::short_text::clip(&member.title, crate::short_text::Limit::Row)
        );
        member.label = owner.label.clone();
        assert_eq!(numbered_agent_label(&member, &[&owner, &member]), "codex 2");
        member.manual = true;
        member.label = Some("Manual session title".into());
        assert_eq!(numbered_agent_label(&member, &[&owner, &member]), "codex 2");
        member.manual = false;
        member.label = None;
        member.title.clear();
        assert_eq!(numbered_agent_label(&member, &[&owner, &member]), "codex 2");
    }

    #[test]
    fn duplicate_task_names_follow_creation_order_and_ignore_unlisted_agents() {
        let first = TaskInfo {
            id: "first".into(),
            workspace: Some("owner".into()),
            label: Some("report-spec-page".into()),
            created_at: 10,
            has_terminal: true,
            ..Default::default()
        };
        let second = TaskInfo {
            id: "second".into(),
            created_at: 20,
            ..first.clone()
        };
        let third = TaskInfo {
            id: "third".into(),
            ..second.clone()
        };
        let hidden = TaskInfo {
            id: "hidden".into(),
            created_at: 1,
            has_terminal: false,
            ..first.clone()
        };
        let members = [&hidden, &second, &third, &first];
        assert_eq!(numbered_agent_label(&first, &members), "report-spec-page");
        assert_eq!(
            numbered_agent_label(&second, &members),
            "report-spec-page 2"
        );
        assert_eq!(numbered_agent_label(&third, &members), "report-spec-page 3");
    }

    #[test]
    fn guest_agents_follow_creation_order_with_other_named_agents() {
        let owner = TaskInfo {
            id: "owner".into(),
            profile: Some("codex".into()),
            has_terminal: true,
            created_at: 10,
            ..Default::default()
        };
        let manual = TaskInfo {
            id: "manual".into(),
            workspace: Some(owner.id.clone()),
            manual: true,
            created_at: 20,
            ..owner.clone()
        };
        let member = TaskInfo {
            id: "member".into(),
            workspace: Some(owner.id.clone()),
            label: Some("report-spec-page".into()),
            created_at: 30,
            ..owner.clone()
        };
        let child = TaskInfo {
            id: "child".into(),
            workspace: Some(owner.id.clone()),
            label: Some("codex".into()),
            manual: true,
            created_at: 1,
            ..owner.clone()
        };
        let members = [&child, &owner, &manual, &member];
        assert_eq!(numbered_agent_label(&child, &members), "codex");
        assert_eq!(numbered_agent_label(&owner, &members), "codex 2");
        assert_eq!(numbered_agent_label(&manual, &members), "codex 3");
        assert_eq!(numbered_agent_label(&member, &members), "report-spec-page");
    }

    #[test]
    fn guest_agents_are_listed_and_given_tabs() {
        let owner = TaskInfo {
            id: "owner".into(),
            has_terminal: true,
            ..Default::default()
        };
        let child = TaskInfo {
            id: "child".into(),
            workspace: Some(owner.id.clone()),
            status: "working".into(),
            ..owner.clone()
        };
        let starting = TaskInfo {
            id: "starting".into(),
            has_terminal: false,
            status: "starting".into(),
            ..child.clone()
        };
        let members = [&owner, &child, &starting];
        assert!(listed_agent(&owner, &members));
        assert!(listed_agent(&child, &members));
        assert!(listed_agent(&starting, &members));
        let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
        tabs.sync_agents(&members);
        assert_eq!(
            tabs.tabs
                .iter()
                .map(|tab| tab.id.as_str())
                .collect::<Vec<_>>(),
            ["owner", "child", "starting"]
        );
    }

    #[test]
    fn add_menu_uses_the_daemon_catalog_and_hides_missing_commands() {
        let mut agents = crate::ui::test_support::agents();
        agents
            .iter_mut()
            .find(|agent| agent.name == "smith")
            .unwrap()
            .installed = false;
        let labels: Vec<_> = terminal_choices(&agents)
            .map(|agent| agent.label.as_str())
            .collect();
        assert_eq!(labels, ["Claude", "Codex", "Grok", "pi", "custom", "Shell"]);
        assert_eq!(identity(Some("pi")).icon, crate::assets::PI);
        assert_eq!(identity(Some("grok")).icon, crate::assets::GROK);
        assert_eq!(identity(Some("custom")).icon, IconName::Terminal.path());
    }
}

#[cfg(test)]
mod presentation_tests {
    use super::*;

    #[test]
    fn project_close_only_warns_when_agents_would_be_interrupted() {
        assert!(project_close_warning("Fixture", 0).is_none());
        assert_eq!(
            project_close_warning("Fixture", 2).as_deref(),
            Some("2 agents are working in Fixture. Closing pauses them.")
        );
    }

    #[test]
    fn agent_close_confirmation_depends_only_on_activity() {
        for (id, review_of) in [("t1", None), ("root", None), ("t2", Some("t1"))] {
            for status in [
                "idle",
                "hibernated",
                "exited",
                "working",
                "waiting",
                "starting",
                "stuck",
            ] {
                let task = TaskInfo {
                    id: id.into(),
                    review_of: review_of.map(str::to_string),
                    agent: Some("claude".into()),
                    status: status.into(),
                    has_terminal: true,
                    ..Default::default()
                };
                let warning = agent_close_warning(&task);
                assert_eq!(
                    warning.is_none(),
                    matches!(status, "idle" | "hibernated" | "exited"),
                    "{id} {status}"
                );
                if let Some(warning) = warning {
                    assert!(warning.contains(status));
                }
            }
        }
        let mut task = TaskInfo {
            id: "t2".into(),
            agent: Some("claude".into()),
            status: "idle".into(),
            has_terminal: true,
            review_of: Some("t1".into()),
            ..Default::default()
        };
        assert!(agent_close_warning(&task).is_none());
        task.status = "hibernated".into();
        assert!(agent_close_warning(&task).is_none());
        task.review_of = None;
        task.status = "done".into();
        task.activity_status = Some("working".into());
        assert!(agent_close_warning(&task).unwrap().contains("working"));
        task.activity_status = Some("idle".into());
        assert!(agent_close_warning(&task).is_none());
        task.id = "root".into();
        assert!(agent_close_warning(&task).is_none());
        task.compacting = true;
        assert!(agent_close_warning(&task).unwrap().contains("compacting"));
    }

    #[test]
    fn default_accepts_agents_before_orchestrator_dispatch_and_groups_them_under_it() {
        let mut state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        state.root.status = "draft".into();
        state.root.has_terminal = false;
        state.root.worktree = None;
        assert!(can_add_agent(&state.root));
        let mut guest = TaskInfo {
            id: "t99".into(),
            workspace: Some("root".into()),
            status: "idle".into(),
            has_terminal: true,
            worktree: Some(state.repo.clone()),
            agent: Some("claude".into()),
            ..Default::default()
        };
        assert!(default_guest(&guest));
        state.tasks.push(guest.clone());
        assert_eq!(owner(&state, "t99").unwrap().id, "root");
        assert!(session_title(&state, &guest).ends_with("in Default"));
        assert_eq!(
            sidebar_agents(&state, "root")
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["t99"]
        );
        let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
        tabs.sync_agents(&agents(&state, "root"));
        assert!(tabs.get("t99").is_some());
        guest.workspace = None;
        assert!(can_add_agent(&guest));
        guest.status = "draft".into();
        assert!(!can_add_agent(&guest));
        guest.status = "idle".into();
        guest.worktree = None;
        assert!(!can_add_agent(&guest));
        guest.worktree = Some("/repo".into());
        guest.settled = true;
        assert!(!can_add_agent(&guest));
    }

    #[test]
    fn badges_are_static_activity_colours_on_every_active_row_and_never_settled() {
        for (status, expected) in [
            ("working", GREEN),
            ("starting", GREEN),
            ("waiting", AMBER),
            ("stuck", AMBER),
            ("idle", MUTED),
            ("hibernated", MUTED),
            ("done", MUTED),
            ("exited", MUTED),
        ] {
            let activity = Activity::from_status(status);
            for row in [
                BadgeRow::Project,
                BadgeRow::Worktree,
                BadgeRow::Agent,
                BadgeRow::AgentTab,
            ] {
                assert_eq!(badge_color(row, activity), Some(expected));
            }
            assert_eq!(badge_color(BadgeRow::Settled, activity), None);
        }
        let mut icon =
            icon_with_badge(agent_icon(Some("claude")), Some(GREEN), crate::theme::PANEL);
        assert_eq!(icon.style().size.width, Some(px(ICON).into()));
        assert_eq!(icon.style().size.height, Some(px(ICON).into()));
    }

    #[test]
    fn workspace_dots_ignore_raw_agents_and_share_member_acknowledgement() {
        let mut owner = TaskInfo {
            id: "owner".into(),
            ..Default::default()
        };
        for (key, ink) in [
            ("merging", GREEN),
            ("checking", GREEN),
            ("ready", MUTED),
            ("retrying", MUTED),
            ("held", AMBER),
            ("main_failing", AMBER),
        ] {
            owner.workspace_status = crate::workspace_status::WorkspaceStatus::new(key);
            for raw in ["working", "idle", "waiting", "stuck"] {
                owner.status = raw.into();
                owner.activity_status = Some(raw.into());
                assert_eq!(workspace_dot(&owner), Some(ink), "{key}/{raw}");
            }
        }
        owner.workspace_status = crate::workspace_status::WorkspaceStatus::new("checking");
        owner.workspace_status.check_slot_wait = true;
        assert_eq!(workspace_dot(&owner), Some(MUTED));
        owner.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        let mut member = TaskInfo {
            id: "member".into(),
            attention_id: Some("need:question".into()),
            unseen: true,
            ..Default::default()
        };
        assert_eq!(
            workspace_dot(&workspace_presentation(&owner, &[&member])),
            Some(AMBER)
        );
        member.unseen = false;
        let seen = workspace_presentation(&owner, &[&member]);
        assert_eq!(workspace_dot(&seen), Some(MUTED));
        assert_eq!(
            attention_presentation(&seen, &seen.workspace_status).colour,
            crate::workspace_status::ColourRole::Muted
        );
    }

    #[test]
    fn agent_errors_keep_waiting_marks_without_counting_automatic_retries_as_human_needs() {
        let mut state: State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        let mut actor = state.tasks[0].clone();
        actor.workspace = None;
        actor.review_of = None;
        actor.review = None;
        actor.settled = false;
        actor.agent = Some("codex".into());
        actor.has_terminal = true;
        actor.status = "waiting".into();
        actor.activity_status = Some("waiting".into());
        state.root = TaskInfo {
            id: "root".into(),
            ..Default::default()
        };
        for (key, label, needs) in [
            ("retrying", "Model busy", 0),
            ("agent_error", "Agent error", 1),
        ] {
            let mut status = crate::workspace_status::WorkspaceStatus::new(key);
            status.name = label.into();
            status.detail = "Provider detail at /repo/log · retry #3\nMore detail".into();
            status.source_task = Some(actor.id.clone());
            actor.workspace_status = status.clone();
            actor.workspace_status.agents = vec![crate::workspace_status::AgentStatus {
                task: actor.id.clone(),
                who: "codex".into(),
                now: label.into(),
                colour: status.colour,
                needs: status.needs.clone(),
                status,
            }];
            state.tasks = vec![actor.clone()];
            assert_eq!(project_activity(&state).needs_you, needs, "{key}");
            assert_eq!(agent_activity(&actor), Activity::NeedsYou);
            assert_eq!(activity_hint(&actor), label);
            assert_eq!(agent_hint(&actor), label);
            assert!(agent_presentation(&actor).agent_row_mark());
        }
    }

    #[test]
    fn only_the_most_specific_visible_selection_gets_an_outline() {
        let owner = TaskInfo {
            id: "t1".into(),
            ..Default::default()
        };
        let guest = TaskInfo {
            id: "t2".into(),
            ..Default::default()
        };
        let listed = [&owner, &guest];
        assert_eq!(
            sidebar_selection("t1", "t1", true, Some("t1"), &listed),
            SidebarSelection::Agent("t1")
        );
        assert_eq!(
            sidebar_selection("t1", "t1", true, Some("t2"), &listed),
            SidebarSelection::Agent("t2")
        );
        for tab in [None, Some("t1.1"), Some("hidden-reviewer")] {
            assert_eq!(
                sidebar_selection("t1", "t1", true, tab, &listed),
                SidebarSelection::Worktree
            );
        }
        assert_eq!(
            sidebar_selection("t1", "t1", false, Some("t2"), &listed),
            SidebarSelection::Worktree
        );
        assert_eq!(
            sidebar_selection("t1", "t1", true, Some("t2"), &[]),
            SidebarSelection::Worktree
        );
        assert_eq!(
            sidebar_selection("t1", "other", true, Some("t2"), &listed),
            SidebarSelection::None
        );
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::*;
    use crate::daemon::{Review, ReviewState};
    fn fixture() -> State {
        serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap()
    }
    #[test]
    fn pending_plans_and_missing_plans_count_once_without_replacing_identity() {
        for phase in ["plan_pending", "no_plan", "awaiting_you"] {
            let mut state = fixture();
            state.tasks.retain(|task| task.workspace.is_none());
            state.tasks.truncate(1);
            state.root.has_terminal = false;
            state.root.status = "idle".into();
            state.tasks[0].phase = phase.into();
            state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new(phase);
            state.tasks[0].status = "idle".into();
            state.tasks[0].settled = false;
            assert_eq!(project_activity(&state).needs_you, 1);
            assert_eq!(
                ActivityHistory::default().workspace(&state, &state.tasks[0].id, 0),
                Activity::NeedsYou
            );
            assert_eq!(identity(Some("codex")).name, "Codex");
        }
    }
    fn live_repro() -> State {
        let mut state = fixture();
        for task in &mut state.tasks {
            task.has_terminal = false;
        }
        state.tasks[1].review = Some(Review {
            visual: None,
            reviewer: "t5".into(),
            state: ReviewState::Passed,
            summary: Some("Ready for review".into()),
            at_steps: 2,
            requested_at: 10,
            finished_at: Some(20),
            pin: Default::default(),
        });
        state.tasks.push(TaskInfo {
            id: "t5".into(),
            title: "Review: Claude helper".into(),
            workspace: Some("t1".into()),
            review_of: Some("t2".into()),
            status: "idle".into(),
            activity_status: Some("idle".into()),
            has_terminal: true,
            agent: Some("claude".into()),
            profile: Some("claude-yolo".into()),
            ..Default::default()
        });
        state
    }

    #[test]
    fn task_tooltips_use_the_task_name_profile_and_agent_entry() {
        let mut state = live_repro();
        for definition in crate::workspace_status::DEFINITIONS {
            let task = &mut state.tasks[1];
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new(definition.key);
            task.workspace_status.agents = vec![crate::workspace_status::AgentStatus {
                task: task.id.clone(),
                who: "claude-yolo".into(),
                now: "Working · step 2".into(),
                needs: None,
                colour: crate::workspace_status::ColourRole::Accent,
                status: crate::workspace_status::WorkspaceStatus::new("working"),
            }];
            let task = &state.tasks[1];
            assert_eq!(
                phase_hint(&state, task),
                "Claude helper · claude-yolo · Working"
            );
            assert!(agent_description_as(task, agent_label(task)).contains("Working"));
        }
    }

    #[test]
    fn lifecycle_only_workspaces_are_quiet_even_with_listed_terminals() {
        let mut state = fixture();
        for (task, status) in state
            .tasks
            .iter_mut()
            .zip(["exited", "done", "hibernated", "idle"])
        {
            task.status = status.into();
            task.activity_status = None;
            task.has_terminal = true;
        }
        let listed = sidebar_agents(&state, "t1");
        assert_eq!(listed.len(), 4);
        assert_eq!(aggregate_activity(&listed, None, 0), Activity::Quiet);
        assert_eq!(aggregate_activity(&[], None, 0), Activity::Quiet);
        let mut history = ActivityHistory::default();
        history.poll(&state, 0);
        assert_eq!(history.workspace(&state, "t1", 0), Activity::Quiet);
    }

    #[test]
    fn waiting_and_stuck_share_needs_you_and_beat_working() {
        let working = TaskInfo {
            status: "working".into(),
            ..Default::default()
        };
        for status in ["waiting", "stuck"] {
            let attention = TaskInfo {
                status: status.into(),
                ..Default::default()
            };
            assert_eq!(
                aggregate_activity(&[&working, &attention], None, 0),
                Activity::NeedsYou
            );
            assert_eq!(
                aggregate_activity(&[&attention], Some(0), 1_000),
                Activity::NeedsYou
            );
        }
        let starting = TaskInfo {
            status: "starting".into(),
            ..Default::default()
        };
        assert_eq!(aggregate_activity(&[&starting], None, 0), Activity::Working);
    }

    #[test]
    fn projects_hold_activity_while_workspace_marks_follow_each_canonical_poll() {
        let mut state = live_repro();
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        state.tasks[1].review.as_mut().unwrap().state = ReviewState::Running;
        state.tasks[4].activity_status = Some("working".into());
        let mut history = ActivityHistory::default();
        history.poll(&state, 10_000);
        assert_eq!(history.workspace(&state, "t1", 10_000), Activity::Working);
        state.tasks[4].activity_status = Some("idle".into());
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("idle");
        history.poll(&state, 11_000);
        for now in [11_000, 11_999] {
            assert_eq!(history.workspace(&state, "t1", now), Activity::Quiet);
            assert_eq!(history.project(&state, now), Activity::Working);
        }
        assert_eq!(history.workspace(&state, "t1", 12_000), Activity::Quiet);
        assert_eq!(history.project(&state, 12_000), Activity::Quiet);
        state.tasks[4].activity_status = Some("starting".into());
        history.poll(&state, 12_500);
        history.poll(&state, 12_750);
        state.tasks[4].activity_status = Some("waiting".into());
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
        assert_eq!(history.workspace(&state, "t1", 13_000), Activity::NeedsYou);
        assert_eq!(history.project(&state, 13_000), Activity::NeedsYou);
        state.tasks[4].activity_status = Some("idle".into());
        state.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("idle");
        assert_eq!(history.workspace(&state, "t1", 14_749), Activity::Quiet);
        assert_eq!(history.workspace(&state, "t1", 14_750), Activity::Quiet);
        // Settling bypasses a held mark immediately.
        state.tasks[0].settled = true;
        assert_eq!(history.workspace(&state, "t1", 13_000), Activity::Quiet);
    }

    #[test]
    fn project_activity_aggregates_worktrees_and_default_using_the_listed_agents() {
        let mut state = live_repro();
        state.root.status = "starting".into();
        state.root.workspace_status = crate::workspace_status::WorkspaceStatus::new("starting");
        state.root.activity_status = None;
        state.root.has_terminal = true;
        state.tasks.push(TaskInfo {
            id: "t6".into(),
            status: "working".into(),
            workspace_status: crate::workspace_status::WorkspaceStatus::new("working"),
            has_terminal: true,
            ..Default::default()
        });
        let mut history = ActivityHistory::default();
        history.poll(&state, 0);
        assert_eq!(history.workspace(&state, "root", 0), Activity::Working);
        assert_eq!(history.workspace(&state, "t1", 0), Activity::Quiet);
        assert_eq!(history.workspace(&state, "t6", 0), Activity::Working);
        assert_eq!(history.project(&state, 0), Activity::Working);
        state.tasks[4].activity_status = Some("waiting".into());
        state.tasks[4].has_terminal = false;
        // A closed reviewer must not affect the project.
        assert_eq!(history.project(&state, 0), Activity::Working);
        state.tasks.last_mut().unwrap().status = "stuck".into();
        assert_eq!(history.project(&state, 0), Activity::NeedsYou);
        state.tasks.last_mut().unwrap().settled = true;
        assert_eq!(history.project(&state, 0), Activity::Working);
        state.root.status = "hibernated".into();
        history.poll(&state, 2_000);
        assert_eq!(history.project(&state, 2_000), Activity::Quiet);
        assert_eq!(history.workspace(&state, "t6", 2_000), Activity::Quiet);
    }

    #[test]
    fn finished_reviewers_keep_tabs_until_closed_and_paused_ones_are_quiet() {
        let mut state = live_repro();
        state.tasks[4].status = "hibernated".into();
        state.tasks[4].activity_status = Some("hibernated".into());
        let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
        let members = agents(&state, "t1");
        tabs.sync_agents(&members);
        assert_eq!(tabs.get("t5").unwrap().title, "Review · Claude helper");
        assert_eq!(
            aggregate_activity(&sidebar_agents(&state, "t1"), None, 0),
            Activity::Quiet
        );
        assert_eq!(project_activity(&state).working, 0);
        assert_eq!(progress(&members), Progress { done: 2, total: 4 });
        state.tasks[4].status = "working".into();
        state.tasks[4].activity_status = Some("working".into());
        tabs.sync_agents(&agents(&state, "t1"));
        assert!(tabs.get("t5").is_some());
        assert_eq!(
            aggregate_activity(&sidebar_agents(&state, "t1"), None, 0),
            Activity::Working
        );
        state.tasks[4].activity_status = Some("idle".into());
        assert_eq!(
            aggregate_activity(&sidebar_agents(&state, "t1"), None, 0),
            Activity::Quiet
        );
        state.tasks[1].review.as_mut().unwrap().state = ReviewState::Passed;
        state.tasks[4].has_terminal = false;
        state.tasks[4].status = "exited".into();
        tabs.sync_agents(&agents(&state, "t1"));
        assert!(tabs.get("t5").is_none());
    }
    #[test]
    fn sidebar_lists_finished_and_earlier_reviewers_until_explicit_close() {
        let original = fixture();
        assert_eq!(
            sidebar_agents(&original, "t1")
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["t1", "t2", "t3", "t4"]
        );
        let mut state = live_repro();
        assert_eq!(sidebar_agents(&state, "t1")[0].id, "t5");
        assert_eq!(
            progress(&agents(&state, "t1")),
            Progress { done: 2, total: 4 }
        );
        state.tasks[1].review.as_mut().unwrap().state = ReviewState::Running;
        assert_eq!(
            sidebar_agents(&state, "t1")
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["t5"]
        );
        assert_eq!(agent_status(&state.tasks[4]), "idle");
        state.tasks[1].review.as_mut().unwrap().state = ReviewState::Changes;
        state.tasks[1].status = "hibernated".into();
        state.tasks[4].status = "hibernated".into();
        let listed = sidebar_agents(&state, "t1");
        assert_eq!(
            listed.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t2", "t5"]
        );
        assert!(listed.iter().all(|t| t.has_agent_terminal()));
        assert_eq!(agent_status(listed[0]), "hibernated");
        state.tasks[1].review.as_mut().unwrap().reviewer = "next-round".into();
        state.tasks[4].has_terminal = false;
        assert_eq!(
            sidebar_agents(&state, "t1")
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["t2", "t5"]
        );
        state.tasks[4].status = "idle".into();
        state.tasks[4].has_terminal = true;
        assert_eq!(sidebar_agents(&state, "t1").len(), 2);
        state.tasks[4].status = "exited".into();
        state.tasks[4].has_terminal = false;
        assert_eq!(
            sidebar_agents(&state, "t1")
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["t2"]
        );
    }
    #[test]
    fn project_attention_includes_default_and_ignores_settled_workspaces() {
        let mut state = live_repro();
        assert_eq!(
            project_activity(&state).hint("agents-lab"),
            "agents-lab · idle"
        );
        state.root.status = "starting".into();
        state.root.activity_status = Some("starting".into());
        state.root.has_terminal = true;
        state.tasks[1].review.as_mut().unwrap().state = ReviewState::Running;
        state.tasks[4].activity_status = Some("working".into());
        state.tasks[2].has_terminal = true;
        state.tasks[2].activity_status = Some("waiting".into());
        let counts = project_activity(&state);
        assert_eq!(
            counts.hint("agents-lab"),
            "agents-lab · 1 needs you, 2 working"
        );
        assert_eq!(counts.activity(None, 0), Activity::NeedsYou);
        state.tasks[4].activity_status = Some("waiting".into());
        assert_eq!(agent_status(&state.tasks[4]), "waiting");
        assert_eq!(
            project_activity(&state),
            ProjectActivity {
                needs_you: 2,
                working: 1
            }
        );
        state.tasks[0].settled = true;
        assert_eq!(
            project_activity(&state),
            ProjectActivity {
                needs_you: 0,
                working: 1
            }
        );
    }
    #[test]
    fn agent_descriptions_include_task_names_profiles_and_own_status() {
        let mut task = TaskInfo {
            id: "reviewer".into(),
            workspace: Some("owner".into()),
            title: "Review the billing changes".into(),
            profile: Some("claude-review".into()),
            agent: Some("claude".into()),
            workspace_status: crate::workspace_status::WorkspaceStatus::new("reviewing"),
            ..Default::default()
        };
        task.workspace_status.agents = vec![crate::workspace_status::AgentStatus {
            task: task.id.clone(),
            who: "claude-review".into(),
            now: "Working".into(),
            needs: None,
            colour: crate::workspace_status::ColourRole::Accent,
            status: crate::workspace_status::WorkspaceStatus::new("working"),
        }];
        assert_eq!(agent_hint(&task), "Working");
        let label = numbered_agent_label(&task, &[&task]);
        assert_eq!(label, task.title);
        assert_eq!(
            agent_description_as(&task, &label),
            "Review the billing changes · claude-review · Working"
        );
        assert_eq!(
            agent_hint_as(&task, &label),
            agent_description_as(&task, &label)
        );
        let long = agent_description_as(&task, &"界".repeat(100));
        assert_eq!(
            long.chars().count(),
            crate::short_text::Limit::Tooltip.chars()
        );
        assert!(long.ends_with('…'));
    }
}

#[cfg(test)]
mod parallel_agent_tests {
    use super::*;
    #[test]
    fn unstarted_tasks_never_get_rows_or_tabs_even_with_an_old_start_stage() {
        let owner = TaskInfo {
            id: "t1".into(),
            has_terminal: true,
            agent: Some("claude".into()),
            ..Default::default()
        };
        let draft = TaskInfo {
            id: "draft".into(),
            status: "draft".into(),
            workspace: Some("t1".into()),
            spec_file: Some(".treadle/tasks/draft.md".into()),
            agent: Some("codex".into()),
            stage: Some(crate::daemon::WorkspaceStage {
                kind: Some("start".into()),
                after: "t1".into(),
                queued: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let guest = TaskInfo {
            id: "guest".into(),
            workspace: Some("t1".into()),
            has_terminal: true,
            agent: Some("codex".into()),
            ..Default::default()
        };
        let state = State {
            archive_bad_rows: 0,
            board_write_error: None,
            update: None,
            checks: Default::default(),
            agents: vec![],
            memory: vec![],
            run_command: None,
            open_files: vec![],
            permission_required_at: 0,
            cua_captures: vec![],
            cua_points: vec![],
            build_id: None,
            server_busy_agents: None,
            git: true,
            has_commits: true,
            disk_free_bytes: None,
            repo: "/fixture".into(),
            name: "Parallel agents".into(),
            modules: vec![],
            root: TaskInfo::default(),
            tasks: vec![owner, draft, guest],
        };
        assert_eq!(
            sidebar_agents(&state, "t1")
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["t1", "guest"]
        );
        let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
        tabs.sync_agents(&agents(&state, "t1"));
        assert!(tabs.get("draft").is_none());
        assert!(tabs.get("guest").is_some());
        assert!(crate::workspace_tabs::WorkspaceTabs::spec_pending(
            &state.tasks[1]
        ));
    }
}
