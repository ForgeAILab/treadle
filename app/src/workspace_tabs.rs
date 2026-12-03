//! Per-workspace tab memory, independent of terminal connections and GPUI.

use crate::daemon::{ShellInfo, TaskInfo};
use std::collections::{HashMap, HashSet};

pub struct ShowCheck {
    pub workspace: String,
    pub log: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Shell,
    File,
    Diff,
    Plan,
    Spec,
    Report,
    Overlap,
    Overview,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub is_check: bool,
    pub run_generation: u64,
    pub ports: Vec<u16>,
    pub is_run: bool,
    pub id: String,
    pub title: String,
    pub status: String,
    pub kind: Kind,
    pub overlap_peer: Option<String>,
    pub cwd: String,
    pub exited: bool,
    pub closing: bool,
    awaiting_state: bool,
    stale_titles: HashSet<String>,
}

#[derive(Default)]
pub struct WorkspaceTabs {
    pub tabs: Vec<Tab>,
    pub selected: Option<String>,
    dismissed: HashMap<String, u64>,
    /// Set by the first reorder: refreshes then keep `tabs` in place and append new ones.
    reordered: bool,
}

impl WorkspaceTabs {
    pub fn open_diff(&mut self, workspace: &str, path: &str) -> String {
        let id = format!("diff:{workspace}:{path}");
        let title = std::path::Path::new(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.add_file(id.clone(), title, path.into());
        self.get_mut(&id).unwrap().kind = Kind::Diff;
        id
    }

    pub fn task_spec_id(task: &str) -> String {
        format!("task-spec:{task}")
    }

    /// Default's copy of an unstarted task's Spec tab, opened from the To
    /// approve list on its Overview. It closes like any spec tab.
    pub fn draft_spec_id(task: &str) -> String {
        format!("draft-spec:{task}")
    }

    pub fn open_draft_spec(&mut self, task: &TaskInfo) -> String {
        let id = Self::draft_spec_id(&task.id);
        self.add_file(
            id.clone(),
            crate::short_text::clip(&task.title, crate::short_text::Limit::Row),
            String::new(),
        );
        self.get_mut(&id).unwrap().kind = Kind::Spec;
        id
    }

    pub fn spec_pending(task: &TaskInfo) -> bool {
        task.spec_file.is_some()
            && task.dispatched_at.is_none()
            && !task.settled
            && task.status != "starting"
            && !task.has_agent_terminal()
    }

    pub fn sync_spec(&mut self, task: &TaskInfo) {
        let id = Self::task_spec_id(&task.id);
        let pending = Self::spec_pending(task);
        if pending && self.get(&id).is_none() {
            let selected = self.selected.clone();
            self.add_file(id.clone(), task.title.clone(), String::new());
            if selected.is_some() {
                self.selected = selected;
            }
        }
        if let Some(tab) = self.get_mut(&id) {
            tab.kind = Kind::Spec;
            tab.status = if pending { "pending" } else { "live" }.into();
            tab.title = crate::short_text::clip(&task.title, crate::short_text::Limit::Row);
        }
        if pending
            && !self.reordered
            && let Some(index) = self.tabs.iter().position(|tab| tab.id == id)
        {
            let tab = self.tabs.remove(index);
            let first = usize::from(
                self.tabs
                    .first()
                    .is_some_and(|tab| tab.kind == Kind::Overview),
            );
            self.tabs.insert(first, tab);
        }
        self.fix_selection();
    }

    pub fn spec_id(workspace: &str, spec: &str) -> String {
        format!("spec:{workspace}:{spec}")
    }

    pub fn open_spec(&mut self, workspace: &str, spec: &str, title: &str) -> String {
        let id = Self::spec_id(workspace, spec);
        self.add_file(
            id.clone(),
            crate::short_text::clip(title, crate::short_text::Limit::Row),
            String::new(),
        );
        self.get_mut(&id).unwrap().kind = Kind::Spec;
        id
    }

    pub fn open_overlap(&mut self, workspace: &str, peer: &str, name: &str) -> String {
        let id = format!("overlap:{workspace}:{peer}");
        self.add_file(id.clone(), format!("Overlap: {name}"), String::new());
        let tab = self.get_mut(&id).unwrap();
        tab.kind = Kind::Overlap;
        tab.overlap_peer = Some(peer.into());
        tab.title = format!("Overlap: {name}");
        id
    }

    pub fn open_plan(&mut self, task: &str) -> String {
        let id = format!("plan:{task}");
        self.add_file(id.clone(), "Plan".into(), "Plan".into());
        self.get_mut(&id).unwrap().kind = Kind::Plan;
        id
    }
    pub const OVERVIEW: &str = "overview:root";

    /// Default's pinned Overview leads its tabs; no other workspace keeps one.
    pub fn sync_overview(&mut self, default: bool) {
        let present = self.get(Self::OVERVIEW).is_some();
        if !default {
            if present {
                self.tabs.retain(|tab| tab.kind != Kind::Overview);
                self.fix_selection();
            }
            return;
        }
        if !present {
            self.tabs.insert(
                0,
                Tab {
                    is_check: false,
                    run_generation: 0,
                    ports: Vec::new(),
                    is_run: false,
                    id: Self::OVERVIEW.into(),
                    title: "Overview".into(),
                    status: String::new(),
                    kind: Kind::Overview,
                    overlap_peer: None,
                    cwd: String::new(),
                    exited: false,
                    closing: false,
                    awaiting_state: false,
                    stale_titles: HashSet::new(),
                },
            );
        }
        self.fix_selection();
    }

    pub fn report_id(workspace: &str) -> String {
        format!("report:{workspace}")
    }

    pub fn open_report(&mut self, workspace: &str, settled: bool) -> String {
        let id = Self::report_id(workspace);
        self.add_file(id.clone(), "Report".into(), String::new());
        let tab = self.get_mut(&id).unwrap();
        tab.kind = Kind::Report;
        tab.status = if settled { "settled" } else { "live" }.into();
        id
    }

    pub fn sync_report(&mut self, workspace: &str, settled: bool) {
        let id = Self::report_id(workspace);
        if settled && self.get(&id).is_none() {
            self.open_report(workspace, true);
        }
        if let Some(tab) = self.get_mut(&id) {
            tab.status = if settled { "settled" } else { "live" }.into();
        }
    }
    #[cfg(test)]
    fn sync(&mut self, task: &TaskInfo) {
        self.sync_agents(&[task]);
    }

    pub fn sync_agents(&mut self, tasks: &[&TaskInfo]) {
        let previous: std::collections::HashMap<_, _> = self
            .tabs
            .iter()
            .filter(|tab| tab.kind == Kind::Agent)
            .map(|tab| (tab.id.clone(), (tab.status.clone(), tab.exited)))
            .collect();
        let mut agent_tabs: Vec<_> = tasks
            .iter()
            .filter(|t| crate::workspaces::listed_agent(t, tasks))
            .map(|task| Tab {
                is_check: false,
                run_generation: 0,
                ports: Vec::new(),
                is_run: false,
                id: task.id.clone(),
                title: agent_tab_title(task, tasks),
                status: crate::workspaces::agent_presentation(task).key,
                kind: Kind::Agent,
                overlap_peer: None,
                cwd: task.worktree.clone().unwrap_or_default(),
                exited: task.status != "hibernated"
                    && task.status != "starting"
                    && (task.status == "exited"
                        || task.exit_code.is_some()
                        || previous.get(&task.id).is_some_and(|(status, exited)| {
                            *exited && status == crate::workspaces::agent_status(task)
                        })),
                closing: false,
                awaiting_state: false,
                stale_titles: HashSet::new(),
            })
            .collect();
        if self.reordered {
            // Agents still listed refresh in place; new ones join at the end.
            let tabs = std::mem::take(&mut self.tabs);
            self.tabs = tabs
                .into_iter()
                .filter_map(|tab| {
                    if tab.kind != Kind::Agent {
                        return Some(tab);
                    }
                    let index = agent_tabs.iter().position(|agent| agent.id == tab.id)?;
                    Some(agent_tabs.remove(index))
                })
                .collect();
            self.tabs.append(&mut agent_tabs);
        } else {
            self.tabs.retain(|tab| tab.kind != Kind::Agent);
            agent_tabs.append(&mut self.tabs);
            self.tabs = agent_tabs;
        }
        for (shell, waiting) in tasks.iter().flat_map(|task| {
            task.shells.iter().map(move |shell| {
                (
                    shell,
                    shell.check.is_some() && task.workspace_status.check_slot_wait,
                )
            })
        }) {
            if self
                .dismissed
                .get(&shell.id)
                .is_some_and(|generation| shell.run_generation <= *generation)
            {
                continue;
            }
            self.dismissed.remove(&shell.id);
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == shell.id) {
                if (shell.is_run || shell.check.is_some())
                    && shell.run_generation < tab.run_generation
                {
                    continue;
                }
                tab.awaiting_state = false;
                tab.exited = false;
                tab.status = "idle".into();
                if tab.title == shell.title || !tab.stale_titles.contains(&shell.title) {
                    tab.title = shell_title(shell);
                    tab.stale_titles.clear();
                }
                tab.status = if waiting {
                    "waiting"
                } else {
                    shell_status(shell)
                }
                .into();
                tab.is_check = shell.check.is_some();
                tab.is_run = shell.is_run;
                tab.run_generation = shell.run_generation;
                tab.ports = shell.ports.clone();
                if shell.is_run || shell.check.is_some() {
                    tab.exited = !shell.running;
                }
            } else {
                let mut tab = shell_tab(shell, false);
                if waiting {
                    tab.status = "waiting".into();
                }
                self.tabs.push(tab);
            }
        }
        let missing: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| {
                tab.kind == Kind::Shell
                    && !tab.awaiting_state
                    && !tasks
                        .iter()
                        .flat_map(|t| &t.shells)
                        .any(|shell| shell.id == tab.id)
            })
            .map(|tab| tab.id.clone())
            .collect();
        for id in missing {
            if self.get(&id).is_some_and(|tab| tab.is_check) {
                self.tabs.retain(|tab| tab.id != id);
            } else {
                self.mark_exited(&id);
            }
        }
        if !self.reordered {
            self.tabs.sort_by_key(|tab| {
                let task = if tab.kind == Kind::Agent {
                    tab.id.as_str()
                } else {
                    tab.id.rsplit_once('.').map(|p| p.0).unwrap_or(&tab.id)
                };
                let index = tasks
                    .iter()
                    .position(|t| t.id == task)
                    .unwrap_or(usize::MAX);
                (
                    match tab.kind {
                        Kind::Overview => 0,
                        Kind::Agent => 1,
                        _ => 2,
                    },
                    index,
                    tab.id
                        .rsplit_once('.')
                        .and_then(|p| p.1.parse::<u64>().ok())
                        .unwrap_or(0),
                )
            });
        }
        self.fix_selection();
    }

    pub fn add_shell(&mut self, shell: &ShellInfo) {
        self.dismissed.remove(&shell.id);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == shell.id) {
            if tab.kind == Kind::Shell && tab.exited {
                *tab = shell_tab(shell, true);
            }
        } else {
            self.tabs.push(shell_tab(shell, true));
        }
        self.selected = Some(shell.id.clone());
    }

    pub fn add_file(&mut self, id: String, title: String, path: String) {
        if self.get(&id).is_none() {
            self.tabs.push(Tab {
                is_check: false,
                run_generation: 0,
                ports: Vec::new(),
                is_run: false,
                id: id.clone(),
                title,
                status: String::new(),
                kind: Kind::File,
                overlap_peer: None,
                cwd: path,
                exited: false,
                closing: false,
                awaiting_state: false,
                stale_titles: HashSet::new(),
            });
        }
        self.selected = Some(id);
    }

    pub fn reordered(&self) -> bool {
        self.reordered
    }

    pub fn order(&self) -> Vec<String> {
        self.tabs.iter().map(|tab| tab.id.clone()).collect()
    }

    /// Puts tab `id` at `to_index` and keeps this order from then on, even when
    /// `id` is already there. Nothing moves the Overview or goes before it.
    pub fn move_tab(&mut self, id: &str, to_index: usize) -> bool {
        let Some(from) = self.tabs.iter().position(|tab| tab.id == id) else {
            return false;
        };
        if self.tabs[from].kind == Kind::Overview {
            return false;
        }
        self.reordered = true;
        let first = usize::from(self.tabs[0].kind == Kind::Overview);
        let to = to_index.clamp(first, self.tabs.len() - 1);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        to != from
    }

    /// Applies an order remembered from an earlier run; tabs it doesn't name
    /// follow in their current order.
    pub fn restore_order(&mut self, ids: &[String]) {
        self.reordered = true;
        self.tabs.sort_by_key(|tab| {
            (
                tab.kind != Kind::Overview,
                ids.iter()
                    .position(|id| *id == tab.id)
                    .unwrap_or(usize::MAX),
            )
        });
    }

    pub fn select(&mut self, id: &str) {
        if self.tabs.iter().any(|tab| tab.id == id) {
            self.selected = Some(id.into());
        }
    }

    pub fn select_leading(&mut self, workspace: &str, task: &str) {
        let report = Self::report_id(workspace);
        let spec = Self::task_spec_id(task);
        if self.get(&report).is_some_and(Tab::pinned) {
            self.select(&report);
        } else if task == "root" && workspace == "root" && self.get(task).is_none() {
            self.select(Self::OVERVIEW);
        } else if self.get(&spec).is_some_and(Tab::pinned) {
            self.select(&spec);
        } else {
            self.select(task);
        }
    }

    pub fn rename_shell(&mut self, id: &str, title: &str) {
        if let Some(tab) = self.get_mut(id).filter(|tab| tab.kind == Kind::Shell)
            && tab.title != title
        {
            // State polls started before the PATCH may still carry an earlier title.
            tab.stale_titles
                .insert(std::mem::replace(&mut tab.title, title.into()));
        }
    }

    pub fn remove(&mut self, id: &str) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if self.tabs[index].kind == Kind::Agent || self.tabs[index].pinned() {
            return;
        }
        let tab = self.tabs.remove(index);
        self.dismissed.insert(tab.id, tab.run_generation);
        if self.selected.as_deref() == Some(id) {
            self.selected = self
                .tabs
                .get(index.min(self.tabs.len().saturating_sub(1)))
                .map(|tab| tab.id.clone());
        }
        self.fix_selection();
    }

    pub fn remove_agent(&mut self, id: &str) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.id == id && tab.kind == Kind::Agent)
        else {
            return;
        };
        self.tabs.remove(index);
        if self.selected.as_deref() == Some(id) {
            self.selected = self
                .tabs
                .get(index.min(self.tabs.len().saturating_sub(1)))
                .map(|tab| tab.id.clone());
        }
        self.fix_selection();
    }

    pub fn mark_exited(&mut self, id: &str) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.exited = true;
            tab.awaiting_state = false;
            if tab.kind == Kind::Shell && !tab.is_check {
                tab.status = "exited".into();
            }
        }
    }

    pub fn active(&self) -> Option<&Tab> {
        self.selected.as_deref().and_then(|id| self.get(id))
    }
    pub fn get(&self, id: &str) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    fn fix_selection(&mut self) {
        if !self
            .selected
            .as_deref()
            .is_some_and(|id| self.get(id).is_some())
        {
            self.selected = self
                .tabs
                .iter()
                .find(|tab| !tab.is_check)
                .map(|tab| tab.id.clone());
        }
    }
}

#[cfg(test)]
mod diff_tests {
    use super::*;

    #[test]
    fn diff_tabs_reuse_the_workspace_path_and_keep_files_separate() {
        let mut tabs = WorkspaceTabs::default();
        let id = tabs.open_diff("work", "src/main.rs");
        assert_eq!(tabs.open_diff("work", "src/main.rs"), id);
        assert_eq!(tabs.tabs.len(), 1);
        let tab = tabs.active().unwrap();
        assert_eq!(tab.kind, Kind::Diff);
        assert_eq!(tab.title, "main.rs");
        assert_eq!(tab.cwd, "src/main.rs");
        assert_ne!(tabs.open_diff("other", "src/main.rs"), id);
        tabs.add_file(
            "file:work:src/main.rs".into(),
            "main.rs".into(),
            "src/main.rs".into(),
        );
        assert_eq!(tabs.tabs.len(), 3);
    }
}

impl Tab {
    pub fn pinned(&self) -> bool {
        self.kind == Kind::Overview
            || self.kind == Kind::Report && self.status == "settled"
            || self.kind == Kind::Spec && self.status == "pending"
    }
}

#[cfg(test)]
mod overlap_tests {
    use super::*;

    #[test]
    fn overlap_tabs_are_unique_per_workspace_and_peer_and_close_locally() {
        let mut tabs = WorkspaceTabs::default();
        let report = tabs.open_report("owner", true);
        let overlap = tabs.open_overlap("owner", "peer", "feature");
        assert_eq!(tabs.active().unwrap().title, "Overlap: feature");
        assert_eq!(tabs.active().unwrap().kind, Kind::Overlap);
        assert!(!tabs.active().unwrap().pinned());
        assert_eq!(tabs.open_overlap("owner", "peer", "renamed"), overlap);
        assert_eq!(tabs.tabs.len(), 2);
        assert_eq!(tabs.active().unwrap().title, "Overlap: renamed");
        let main = tabs.open_overlap("owner", "main", "main");
        let other = tabs.open_overlap("other", "peer", "feature");
        assert_ne!(overlap, main);
        assert_ne!(overlap, other);
        tabs.remove(&overlap);
        assert!(tabs.get(&overlap).is_none());
        assert!(tabs.get(&report).unwrap().pinned());
        tabs.open_overlap("owner", "peer", "feature");
        tabs.sync_agents(&[]);
        assert_eq!(tabs.active().unwrap().id, overlap);
    }
}

/// `<agent> · <chat title>` once the agent titles its chat; until then the
/// row's agent label. The title only renames the tab; order stays.
fn agent_tab_title(task: &TaskInfo, tasks: &[&TaskInfo]) -> String {
    match task
        .chat_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
    {
        Some(title) => crate::short_text::clip(
            &format!("{} · {title}", crate::workspaces::agent_name(task)),
            crate::short_text::Limit::Row,
        ),
        None => crate::workspaces::numbered_agent_label(task, tasks),
    }
}

fn shell_tab(shell: &ShellInfo, awaiting_state: bool) -> Tab {
    Tab {
        is_check: shell.check.is_some(),
        run_generation: shell.run_generation,
        ports: shell.ports.clone(),
        is_run: shell.is_run,
        id: shell.id.clone(),
        title: shell_title(shell),
        status: shell_status(shell).into(),
        kind: Kind::Shell,
        overlap_peer: None,
        cwd: shell.cwd.clone(),
        exited: (shell.is_run || shell.check.is_some()) && !shell.running,
        closing: false,
        awaiting_state,
        stale_titles: HashSet::new(),
    }
}

fn shell_status(shell: &ShellInfo) -> &'static str {
    match shell.check.as_ref().and_then(|check| check.passed) {
        Some(true) => "passed",
        Some(false) => "failed",
        None if shell.running => "working",
        None => "idle",
    }
}

fn shell_title(shell: &ShellInfo) -> String {
    if shell.title.is_empty() {
        shell.foreground.clone().unwrap_or_else(|| "Shell".into())
    } else {
        shell.title.clone()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn explicit_workspace_selection_follows_the_leading_tab_for_each_state() {
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_overview(true);
        tabs.open_spec("root", "goal", "Goal");
        tabs.select_leading("root", "root");
        assert_eq!(tabs.selected.as_deref(), Some(WorkspaceTabs::OVERVIEW));

        let mut task = TaskInfo {
            id: "proposal".into(),
            title: "Proposal".into(),
            spec_file: Some("proposal.md".into()),
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_spec(&task);
        tabs.open_spec("proposal", "goal", "Goal");
        tabs.select_leading("proposal", "proposal");
        assert_eq!(tabs.selected.as_deref(), Some("task-spec:proposal"));

        task.dispatched_at = Some(1);
        task.has_terminal = true;
        tabs.sync_agents(&[&task]);
        tabs.sync_spec(&task);
        tabs.select_leading("proposal", "proposal");
        assert_eq!(tabs.selected.as_deref(), Some("proposal"));
        tabs.sync_report("proposal", true);
        tabs.select_leading("proposal", "proposal");
        assert_eq!(tabs.selected.as_deref(), Some("report:proposal"));
    }

    #[test]
    fn task_spec_is_pinned_until_dispatch_and_then_becomes_an_ordinary_tab() {
        let mut task = TaskInfo {
            id: "proposal".into(),
            title: "Proposed task".into(),
            spec_file: Some(".treadle/tasks/proposal.md".into()),
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_spec(&task);
        let id = WorkspaceTabs::task_spec_id(&task.id);
        assert_eq!(tabs.tabs[0].id, id);
        assert!(tabs.get(&id).unwrap().pinned());
        tabs.remove(&id);
        assert!(tabs.get(&id).is_some());
        task.status = "starting".into();
        task.agent = Some("codex".into());
        tabs.sync_agents(&[&task]);
        tabs.sync_spec(&task);
        assert!(!tabs.get(&id).unwrap().pinned());
        assert_eq!(tabs.tabs[0].kind, Kind::Agent);
        tabs.remove(&id);
        tabs.sync_spec(&task);
        assert!(tabs.get(&id).is_none());
        task.dispatched_at = Some(1);
        task.status = "idle".into();
        tabs.sync_spec(&task);
        assert!(tabs.get(&id).is_none());
    }

    #[test]
    fn tasks_without_specs_keep_the_empty_workspace() {
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_spec(&TaskInfo::default());
        assert!(tabs.tabs.is_empty());
    }

    #[test]
    fn structural_specs_reuse_tabs_and_remain_closable_after_settlement() {
        let mut tabs = super::WorkspaceTabs::default();
        let title = "Long spec title ".repeat(20);
        let spec = tabs.open_spec("t1", "core", &title);
        tabs.open_spec("t1", "other", "Other spec");
        assert_eq!(tabs.open_spec("t1", "core", &title), spec);
        assert_eq!(tabs.tabs.len(), 2);
        assert_eq!(tabs.selected.as_deref(), Some(spec.as_str()));
        assert!(tabs.get(&spec).unwrap().title.chars().count() <= 80);
        tabs.sync_report("t1", true);
        tabs.select(&spec);
        tabs.remove(&spec);
        assert!(tabs.get(&spec).is_none());
        assert!(tabs.get("report:t1").unwrap().pinned());
    }

    use super::*;

    #[test]
    fn default_overview_leads_its_tabs_stays_pinned_and_is_selected_until_another_is_remembered() {
        let mut root = TaskInfo {
            id: "root".into(),
            agent: Some("claude".into()),
            has_terminal: true,
            status: "idle".into(),
            ..Default::default()
        };
        root.shells.push(ShellInfo {
            id: "root.1".into(),
            task: "root".into(),
            title: "Shell 1".into(),
            ..Default::default()
        });
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_overview(true);
        tabs.sync_agents(&[&root]);
        let ids = |tabs: &WorkspaceTabs| tabs.tabs.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&tabs), [WorkspaceTabs::OVERVIEW, "root", "root.1"]);
        let overview = tabs.get(WorkspaceTabs::OVERVIEW).unwrap();
        assert_eq!(overview.kind, Kind::Overview);
        assert_eq!(overview.title, "Overview");
        assert!(overview.pinned());
        assert_eq!(tabs.selected.as_deref(), Some(WorkspaceTabs::OVERVIEW));
        tabs.remove(WorkspaceTabs::OVERVIEW);
        assert_eq!(ids(&tabs)[0], WorkspaceTabs::OVERVIEW);
        let second = ShellInfo {
            id: "root.2".into(),
            task: "root".into(),
            ..Default::default()
        };
        tabs.add_shell(&second);
        root.shells.push(second);
        tabs.select("root.1");
        for _ in 0..2 {
            tabs.sync_overview(true);
            tabs.sync_agents(&[&root]);
        }
        assert_eq!(
            ids(&tabs),
            [WorkspaceTabs::OVERVIEW, "root", "root.1", "root.2"]
        );
        assert_eq!(tabs.selected.as_deref(), Some("root.1"));
        tabs.remove("root.1");
        tabs.remove("root.2");
        tabs.sync_agents(&[]);
        assert_eq!(ids(&tabs), [WorkspaceTabs::OVERVIEW]);
        assert_eq!(tabs.selected.as_deref(), Some(WorkspaceTabs::OVERVIEW));
    }

    fn ids(tabs: &WorkspaceTabs) -> Vec<&str> {
        tabs.tabs.iter().map(|tab| tab.id.as_str()).collect()
    }

    #[test]
    fn after_a_reorder_refreshes_keep_the_order_and_new_tabs_append() {
        let mut owner = task();
        owner.shells = vec![shell(1), shell(2)];
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&owner);
        assert_eq!(ids(&tabs), ["t3", "t3.1", "t3.2"]);
        assert!(!tabs.reordered());
        assert!(tabs.move_tab("t3.2", 0));
        assert!(tabs.reordered());
        assert_eq!(ids(&tabs), ["t3.2", "t3", "t3.1"]);
        tabs.sync(&owner);
        assert_eq!(ids(&tabs), ["t3.2", "t3", "t3.1"]);
        let reviewer = TaskInfo {
            id: "r1".into(),
            agent: Some("claude".into()),
            review_of: Some("t3".into()),
            workspace: Some("t3".into()),
            has_terminal: true,
            status: "working".into(),
            ..Default::default()
        };
        tabs.sync_agents(&[&reviewer, &owner]);
        assert_eq!(ids(&tabs), ["t3.2", "t3", "t3.1", "r1"]);
        tabs.add_shell(&shell(3));
        owner.shells.push(shell(3));
        tabs.add_file("file:t3:a.rs".into(), "a.rs".into(), "a.rs".into());
        tabs.sync_report("t3", true);
        tabs.sync_agents(&[&owner, &reviewer]);
        assert_eq!(
            ids(&tabs),
            [
                "t3.2",
                "t3",
                "t3.1",
                "r1",
                "t3.3",
                "file:t3:a.rs",
                "report:t3"
            ]
        );
        assert!(tabs.move_tab("t3", 6));
        assert_eq!(
            ids(&tabs),
            [
                "t3.2",
                "t3.1",
                "r1",
                "t3.3",
                "file:t3:a.rs",
                "report:t3",
                "t3"
            ]
        );
        assert!(!tabs.move_tab("t3", 6));
        assert!(!tabs.move_tab("missing", 0));
    }

    #[test]
    fn closed_tabs_leave_a_reordered_workspace_without_moving_others() {
        let mut owner = task();
        owner.shells = vec![shell(1), shell(2), shell(3)];
        let guest = TaskInfo {
            id: "t4".into(),
            agent: Some("claude".into()),
            workspace: Some("t3".into()),
            has_terminal: true,
            status: "idle".into(),
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_agents(&[&owner, &guest]);
        assert!(tabs.move_tab("t3.3", 0));
        assert!(tabs.move_tab("t4", 4));
        assert_eq!(ids(&tabs), ["t3.3", "t3", "t3.1", "t3.2", "t4"]);
        tabs.remove("t3.1");
        owner.shells.remove(0);
        tabs.sync_agents(&[&owner]);
        assert_eq!(ids(&tabs), ["t3.3", "t3", "t3.2"]);
    }

    #[test]
    fn the_overview_stays_first_through_reorders_and_refreshes() {
        let mut root = TaskInfo {
            id: "root".into(),
            agent: Some("claude".into()),
            has_terminal: true,
            status: "idle".into(),
            ..Default::default()
        };
        root.shells = (1..=2)
            .map(|n| ShellInfo {
                id: format!("root.{n}"),
                task: "root".into(),
                ..Default::default()
            })
            .collect();
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_overview(true);
        tabs.sync_agents(&[&root]);
        assert!(tabs.move_tab("root.2", 0));
        assert_eq!(
            ids(&tabs),
            [WorkspaceTabs::OVERVIEW, "root.2", "root", "root.1"]
        );
        assert!(!tabs.move_tab(WorkspaceTabs::OVERVIEW, 2));
        tabs.sync_overview(true);
        tabs.sync_agents(&[&root]);
        assert_eq!(
            ids(&tabs),
            [WorkspaceTabs::OVERVIEW, "root.2", "root", "root.1"]
        );
    }

    #[test]
    fn a_remembered_order_applies_and_tabs_it_does_not_name_follow() {
        let mut owner = task();
        owner.shells = vec![shell(1), shell(2), shell(3)];
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&owner);
        tabs.restore_order(&["t3.2".into(), "gone".into(), "t3".into()]);
        assert!(tabs.reordered());
        assert_eq!(ids(&tabs), ["t3.2", "t3", "t3.1", "t3.3"]);
        tabs.sync(&owner);
        assert_eq!(ids(&tabs), ["t3.2", "t3", "t3.1", "t3.3"]);
    }

    #[test]
    fn only_default_keeps_an_overview() {
        let mut other = WorkspaceTabs::default();
        other.sync_overview(false);
        other.sync(&task());
        assert!(other.get(WorkspaceTabs::OVERVIEW).is_none());
        assert_eq!(other.selected.as_deref(), Some("t3"));
        other.sync_overview(true);
        other.sync_overview(false);
        assert!(other.get(WorkspaceTabs::OVERVIEW).is_none());
        assert_eq!(other.selected.as_deref(), Some("t3"));
    }

    #[test]
    fn plan_is_a_single_nonterminal_tab_that_survives_agent_polls() {
        let mut tabs = WorkspaceTabs::default();
        let id = tabs.open_plan("t1");
        tabs.open_plan("t1");
        tabs.sync_agents(&[]);
        assert_eq!(tabs.tabs.len(), 1);
        assert_eq!(tabs.get(&id).unwrap().kind, Kind::Plan);
        assert_eq!(tabs.get(&id).unwrap().title, "Plan");
        tabs.remove(&id);
        assert!(tabs.tabs.is_empty());
    }

    #[test]
    fn report_is_reopenable_when_live_and_cannot_be_removed_after_settlement() {
        let mut tabs = WorkspaceTabs::default();
        let id = tabs.open_report("t1", false);
        assert_eq!(tabs.active().unwrap().kind, Kind::Report);
        tabs.remove(&id);
        assert!(tabs.get(&id).is_none());
        tabs.sync_report("t1", true);
        assert!(tabs.get(&id).unwrap().pinned());
        tabs.remove(&id);
        assert!(tabs.get(&id).is_some());
        tabs.sync_agents(&[]);
        assert_eq!(tabs.selected.as_deref(), Some(id.as_str()));
        tabs.sync_report("t1", false);
        tabs.remove(&id);
        assert!(tabs.get(&id).is_none());
    }

    #[test]
    fn check_tabs_do_not_take_focus_retain_results_and_reappear_for_a_new_generation() {
        let mut task = TaskInfo {
            id: "t1".into(),
            has_terminal: true,
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        let selected = tabs.selected.clone();
        task.shells.push(ShellInfo {
            id: "t1.1".into(),
            title: "Check".into(),
            task: "t1".into(),
            check: Some(crate::daemon::CheckShell { passed: None }),
            running: true,
            run_generation: 1,
            ..Default::default()
        });
        tabs.sync(&task);
        assert_eq!(tabs.selected, selected);
        assert_eq!(tabs.get("t1.1").unwrap().status, "working");
        task.shells[0].check.as_mut().unwrap().passed = Some(true);
        task.shells[0].running = false;
        tabs.sync(&task);
        assert_eq!(tabs.get("t1.1").unwrap().status, "passed");
        task.workspace_status.check_slot_wait = true;
        tabs.sync(&task);
        assert_eq!(tabs.get("t1.1").unwrap().status, "waiting");
        task.workspace_status.check_slot_wait = false;
        tabs.sync(&task);
        assert_eq!(tabs.get("t1.1").unwrap().status, "passed");
        tabs.mark_exited("t1.1");
        assert_eq!(tabs.get("t1.1").unwrap().status, "passed");
        tabs.remove("t1.1");
        tabs.sync(&task);
        assert!(tabs.get("t1.1").is_none());
        task.shells[0].run_generation = 2;
        task.shells[0].running = true;
        task.shells[0].check.as_mut().unwrap().passed = None;
        tabs.sync(&task);
        assert!(tabs.get("t1.1").is_some());
        assert_eq!(tabs.selected, selected);
        task.shells[0].check.as_mut().unwrap().passed = Some(false);
        task.shells[0].running = false;
        tabs.sync(&task);
        assert_eq!(tabs.get("t1.1").unwrap().status, "failed");
    }

    #[test]
    fn a_chat_title_renames_the_agent_tab_without_moving_it() {
        let codex = TaskInfo {
            id: "codex".into(),
            agent: Some("codex".into()),
            profile: Some("codex-fast".into()),
            has_terminal: true,
            ..Default::default()
        };
        let claude = TaskInfo {
            id: "claude".into(),
            agent: Some("claude".into()),
            has_terminal: true,
            created_at: 1,
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_agents(&[&codex, &claude]);
        assert_eq!(tabs.get("codex").unwrap().title, "codex-fast");
        let titled = TaskInfo {
            chat_title: Some("Fix lease expiry".into()),
            ..codex.clone()
        };
        tabs.select("claude");
        tabs.sync_agents(&[&titled, &claude]);
        assert_eq!(tabs.get("codex").unwrap().title, "Codex · Fix lease expiry");
        assert_eq!(tabs.get("claude").unwrap().title, "Claude");
        assert_eq!(
            tabs.tabs
                .iter()
                .map(|tab| tab.id.as_str())
                .collect::<Vec<_>>(),
            ["codex", "claude"]
        );
        assert_eq!(tabs.selected.as_deref(), Some("claude"));
        let long = TaskInfo {
            chat_title: Some("word ".repeat(40)),
            ..codex.clone()
        };
        tabs.sync_agents(&[&long, &claude]);
        let title = &tabs.get("codex").unwrap().title;
        assert!(title.starts_with("Codex · word"), "{title}");
        assert!(title.chars().count() <= crate::short_text::Limit::Row.chars());
        let blank = TaskInfo {
            chat_title: Some("  ".into()),
            ..codex
        };
        tabs.sync_agents(&[&blank, &claude]);
        assert_eq!(tabs.get("codex").unwrap().title, "codex-fast");
    }

    #[test]
    fn profiles_and_creation_order_name_agent_tabs_without_changing_shells() {
        let first = TaskInfo {
            id: "first".into(),
            profile: Some("smith-visual".into()),
            agent: Some("smith".into()),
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
            created_at: 30,
            ..first.clone()
        };
        let reviewer = TaskInfo {
            id: "reviewer".into(),
            profile: Some("claude-review".into()),
            agent: Some("claude".into()),
            review_of: Some("first".into()),
            has_terminal: true,
            ..Default::default()
        };
        let manual = TaskInfo {
            id: "manual".into(),
            agent: Some("pi".into()),
            has_terminal: true,
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_agents(&[&third, &second, &first, &reviewer, &manual]);
        assert_eq!(tabs.get("first").unwrap().title, "smith-visual");
        assert_eq!(tabs.get("second").unwrap().title, "smith-visual 2");
        assert_eq!(tabs.get("third").unwrap().title, "smith-visual 3");
        assert_eq!(tabs.get("reviewer").unwrap().title, "Review");
        assert_eq!(tabs.get("manual").unwrap().title, "pi");
        assert_eq!(crate::workspaces::agent_hint(&reviewer), "Draft");
    }

    #[test]
    fn shell_process_title_and_running_state_follow_polls() {
        let mut task = task();
        let mut shell = shell(1);
        shell.title.clear();
        shell.foreground = Some("zsh".into());
        task.shells.push(shell);
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        assert_eq!(tabs.get("t3.1").unwrap().title, "zsh");
        task.shells[0].foreground = Some("npm".into());
        task.shells[0].running = true;
        tabs.sync(&task);
        assert_eq!(tabs.get("t3.1").unwrap().title, "npm");
        assert_eq!(tabs.get("t3.1").unwrap().status, "working");
        task.shells[0].running = false;
        tabs.sync(&task);
        assert_eq!(tabs.get("t3.1").unwrap().status, "idle");
    }

    #[test]
    fn files_survive_agent_polls_and_close_without_a_daemon_shell() {
        let mut tabs = WorkspaceTabs::default();
        tabs.add_file("file:one".into(), "main.rs".into(), "src/main.rs".into());
        tabs.sync_agents(&[]);
        assert_eq!(tabs.get("file:one").unwrap().kind, Kind::File);
        assert_eq!(tabs.selected.as_deref(), Some("file:one"));
        tabs.remove("file:one");
        assert!(tabs.tabs.is_empty());
    }

    #[test]
    fn successful_rename_survives_old_polls_and_accepts_later_authoritative_titles() {
        let mut task = task();
        task.shells.push(shell(1));
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        tabs.rename_shell("t3.1", "Build logs");
        tabs.sync(&task);
        assert_eq!(tabs.get("t3.1").unwrap().title, "Build logs");
        tabs.rename_shell("t3.1", "Build output");
        tabs.sync(&task);
        task.shells[0].title = "Build logs".into();
        tabs.sync(&task);
        assert_eq!(tabs.get("t3.1").unwrap().title, "Build output");
        task.shells[0].title = "Build output".into();
        tabs.sync(&task);
        assert!(tabs.get("t3.1").unwrap().stale_titles.is_empty());
        task.shells[0].title = "Renamed in another window".into();
        tabs.sync(&task);
        assert_eq!(tabs.get("t3.1").unwrap().title, "Renamed in another window");
    }

    #[test]
    fn rows_and_tabs_share_owner_member_and_reviewer_names() {
        let owner = TaskInfo {
            label: Some("settled-spec-read".into()),
            profile: Some("codex".into()),
            ..task()
        };
        let member = TaskInfo {
            id: "member".into(),
            workspace: Some(owner.id.clone()),
            spec_file: Some("docs/tasks/report-spec-page.md".into()),
            ..owner.clone()
        };
        let reviewer = TaskInfo {
            id: "r1".into(),
            title: "Review: feature".into(),
            review_of: Some(owner.id.clone()),
            workspace: Some(owner.id.clone()),
            profile: Some("claude review".into()),
            agent: Some("claude".into()),
            has_terminal: true,
            status: "working".into(),
            ..Default::default()
        };
        let member_reviewer = TaskInfo {
            id: "r2".into(),
            review_of: Some(member.id.clone()),
            ..reviewer.clone()
        };
        let duplicate_reviewer = TaskInfo {
            id: "r3".into(),
            created_at: 10,
            ..member_reviewer.clone()
        };
        let mut member = member;
        member.label = None;
        let members = [
            &owner,
            &member,
            &reviewer,
            &member_reviewer,
            &duplicate_reviewer,
        ];
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_agents(&members);
        for (task, name) in members.into_iter().zip([
            "codex",
            "report-spec-page",
            "Review",
            "Review · report-spec-page",
            "Review · report-spec-page 2",
        ]) {
            assert_eq!(
                crate::workspaces::numbered_agent_label(task, &members),
                name
            );
            assert_eq!(tabs.get(&task.id).unwrap().title, name);
        }
        assert_eq!(tabs.get("r1").unwrap().kind, Kind::Agent);
        tabs.select("r1");
        assert_eq!(tabs.selected.as_deref(), Some("r1"));
    }
    #[test]
    fn fixture_creates_one_persistent_tab_per_agent() {
        let state: crate::daemon::State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_agents(&crate::workspaces::agents(&state, "t1"));
        assert_eq!(
            tabs.tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t1", "t2", "t3", "t4"]
        );
        assert_eq!(tabs.tabs[1].title, "Claude helper");
        tabs.select("t2");
        tabs.remove("t2");
        tabs.sync_agents(&crate::workspaces::agents(&state, "t1"));
        assert_eq!(tabs.selected.as_deref(), Some("t2"));
    }

    #[test]
    fn agent_exit_is_retained_until_a_real_restart_and_shells_follow_agents() {
        let mut owner = task();
        let mut guest = TaskInfo {
            id: "t4".into(),
            title: "Guest".into(),
            agent: Some("claude".into()),
            has_terminal: true,
            status: "idle".into(),
            workspace: Some("t3".into()),
            ..Default::default()
        };
        owner.shells.push(shell(1));
        guest.shells.push(ShellInfo {
            id: "t4.1".into(),
            task: "t4".into(),
            title: "Guest shell".into(),
            ..Default::default()
        });
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_agents(&[&owner, &guest]);
        assert_eq!(
            tabs.tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t3", "t4", "t3.1", "t4.1"]
        );
        tabs.mark_exited("t4");
        tabs.sync_agents(&[&owner, &guest]);
        assert!(tabs.get("t4").unwrap().exited);
        guest.status = "starting".into();
        tabs.sync_agents(&[&owner, &guest]);
        assert!(!tabs.get("t4").unwrap().exited);
        tabs.select("t4.1");
        tabs.sync_agents(&[&owner, &guest]);
        assert_eq!(tabs.selected.as_deref(), Some("t4.1"));
    }
    fn task() -> TaskInfo {
        TaskInfo {
            id: "t3".into(),
            agent: Some("codex".into()),
            has_terminal: true,
            status: "idle".into(),
            ..Default::default()
        }
    }
    fn shell(n: usize) -> ShellInfo {
        ShellInfo {
            process: None,
            id: format!("t3.{n}"),
            task: "t3".into(),
            title: format!("Shell {n}"),
            cwd: "/worktree".into(),
            ..Default::default()
        }
    }

    #[test]
    fn startup_and_selection_memory_are_per_workspace() {
        let mut task = task();
        task.shells = vec![shell(1), shell(2)];
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        assert_eq!(
            tabs.tabs
                .iter()
                .map(|tab| tab.title.as_str())
                .collect::<Vec<_>>(),
            ["Codex", "Shell 1", "Shell 2"]
        );
        tabs.select("t3.2");
        tabs.sync(&task);
        assert_eq!(tabs.selected.as_deref(), Some("t3.2"));
        let mut other = WorkspaceTabs::default();
        other.sync(&TaskInfo {
            id: "root".into(),
            ..Default::default()
        });
        assert!(other.tabs.is_empty());
        assert!(other.selected.is_none());
        assert_eq!(tabs.selected.as_deref(), Some("t3.2"));
    }

    #[test]
    fn queued_agents_and_earlier_reviewers_keep_their_rows_and_tabs() {
        let owner = TaskInfo {
            id: "owner".into(),
            review: Some(
                serde_json::from_value(serde_json::json!({
                    "reviewer":"t3", "state":"running", "at_steps":1, "requested_at":2
                }))
                .unwrap(),
            ),
            ..Default::default()
        };
        let current = task();
        let mut earlier = TaskInfo {
            id: "t2".into(),
            agent: Some("claude".into()),
            review_of: Some("owner".into()),
            status: "hibernated".into(),
            ..Default::default()
        };
        let queued = TaskInfo {
            id: "queued".into(),
            agent: Some("claude".into()),
            status: "starting".into(),
            exit_code: Some(0),
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        for waking in [false, true] {
            earlier.status = if waking { "idle" } else { "hibernated" }.into();
            earlier.has_terminal = waking;
            let members = [&owner, &earlier, &current, &queued];
            assert!(crate::workspaces::listed_agent(&earlier, &members));
            assert!(crate::workspaces::listed_agent(&queued, &members));
            tabs.sync_agents(&members);
            assert!(tabs.get("t2").is_some());
            assert!(tabs.get("t3").is_some());
            assert!(!tabs.get("queued").unwrap().exited);
        }
        earlier.status = "exited".into();
        earlier.has_terminal = false;
        let members = [&owner, &earlier, &current, &queued];
        assert!(!crate::workspaces::listed_agent(&earlier, &members));
        tabs.sync_agents(&members);
        assert!(tabs.get("t2").is_none());
    }

    #[test]
    fn stopped_agents_leave_tabs_and_rows_while_hibernated_agents_stay_listed() {
        let mut task = task();
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        tabs.remove("t3");
        tabs.sync(&task);
        assert!(tabs.get("t3").is_some());
        task.status = "waiting".into();
        tabs.sync(&task);
        assert!(tabs.get("t3").is_some());
        task.status = "hibernated".into();
        task.has_terminal = false;
        tabs.sync(&task);
        assert!(tabs.get("t3").is_some());
        task.status = "exited".into();
        tabs.sync(&task);
        assert!(tabs.tabs.is_empty());
        assert!(!crate::workspaces::listed_agent(&task, &[&task]));
        tabs.remove("t3");
        tabs.sync(&task);
        assert!(tabs.tabs.is_empty());
        task.has_terminal = true;
        task.status = "working".into();
        tabs.sync(&task);
        task.status = "waiting".into();
        tabs.sync(&task);
        assert!(tabs.get("t3").is_some());
    }

    #[test]
    fn snapshot_and_wake_keep_the_agent_tab_identity_and_selection() {
        let mut task = task();
        task.status = "hibernated".into();
        task.has_terminal = false;
        task.exit_code = Some(0);
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        assert_eq!(tabs.selected.as_deref(), Some("t3"));
        assert!(!tabs.active().unwrap().exited);
        task.status = "starting".into();
        task.has_terminal = true;
        task.exit_code = None;
        tabs.sync(&task);
        task.status = "working".into();
        tabs.sync(&task);
        assert_eq!(tabs.tabs.len(), 1);
        assert_eq!(tabs.active().unwrap().id, "t3");
        assert_eq!(tabs.active().unwrap().title, "Codex");
        assert!(!tabs.active().unwrap().exited);
    }

    #[test]
    fn shells_survive_response_poll_races_and_reconnect_when_the_daemon_lists_them() {
        let mut task = task();
        let mut tabs = WorkspaceTabs::default();
        tabs.sync(&task);
        tabs.add_shell(&shell(1));
        tabs.sync(&task);
        assert!(!tabs.get("t3.1").unwrap().exited);
        task.shells.push(shell(1));
        tabs.sync(&task);
        task.shells.clear();
        tabs.sync(&task);
        assert!(tabs.get("t3.1").unwrap().exited);
        tabs.remove("t3.1");
        task.shells.push(shell(1));
        tabs.sync(&task);
        assert!(tabs.get("t3.1").is_none());
        tabs.add_shell(&shell(2));
        tabs.mark_exited("t3.2");
        task.shells.push(shell(2));
        tabs.sync(&task);
        assert!(!tabs.get("t3.2").unwrap().exited);
        tabs.mark_exited("t3.2");
        tabs.add_shell(&shell(2));
        assert!(
            !tabs.get("t3.2").unwrap().exited,
            "a reopened shell can reuse its id"
        );
    }
}
