use crate::{
    daemon::TaskInfo,
    panes::{Pane, Tab},
    workspace_tabs::{Kind, Tab as WorkspaceTab},
};

#[derive(Clone, Copy, Debug)]
pub enum CloseScope {
    Others,
    Right,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseState {
    Allowed,
    ActiveAgent,
    Closing,
}

pub fn close_state(tab: &WorkspaceTab, task: Option<&TaskInfo>) -> CloseState {
    if tab.closing || tab.pinned() {
        return CloseState::Closing;
    }
    if tab.kind != Kind::Agent {
        return CloseState::Allowed;
    }
    let Some(task) = task else {
        return CloseState::ActiveAgent;
    };
    let busy = |status: &str| {
        matches!(
            status,
            "working" | "waiting" | "starting" | "stuck" | "compacting"
        )
    };
    if task.compacting || busy(&task.status) || busy(crate::workspaces::agent_status(task)) {
        return CloseState::ActiveAgent;
    }
    if task.status == "hibernated"
        || task.exit_code.is_some()
        || matches!(task.status.as_str(), "done" | "exited" | "failed")
    {
        CloseState::Allowed
    } else {
        CloseState::ActiveAgent
    }
}

#[derive(Clone, Default, Debug)]
pub struct ClosePlan {
    pub close: Vec<Tab>,
    pub active: Vec<Tab>,
}

pub fn plan(
    pane: &Pane,
    clicked: &str,
    scope: CloseScope,
    state: impl Fn(&Tab) -> CloseState,
) -> ClosePlan {
    let Some(index) = pane.tabs.iter().position(|tab| tab.id == clicked) else {
        return ClosePlan::default();
    };
    let mut result = ClosePlan::default();
    for (i, tab) in pane.tabs.iter().enumerate() {
        let target = match scope {
            CloseScope::Others => i != index,
            CloseScope::Right => i > index,
            CloseScope::All => true,
        };
        if target {
            match state(tab) {
                CloseState::Allowed => result.close.push(tab.clone()),
                CloseState::ActiveAgent => result.active.push(tab.clone()),
                CloseState::Closing => {}
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{daemon::ShellInfo, panes::Layout, workspace_tabs::WorkspaceTabs};

    #[test]
    fn bulk_close_keeps_the_settled_report() {
        let mut tabs = WorkspaceTabs::default();
        let id = tabs.open_report("t1", true);
        assert_eq!(close_state(tabs.get(&id).unwrap(), None), CloseState::Closing);
        tabs.sync_report("t1", false);
        assert_eq!(close_state(tabs.get(&id).unwrap(), None), CloseState::Allowed);
    }

    #[test]
    fn bulk_close_keeps_defaults_overview() {
        let mut tabs = WorkspaceTabs::default();
        tabs.sync_overview(true);
        tabs.add_file("file:one".into(), "main.rs".into(), "src/main.rs".into());
        let overview = tabs.get(WorkspaceTabs::OVERVIEW).unwrap();
        assert_eq!(close_state(overview, None), CloseState::Closing);
        let mut layout = Layout::default();
        for tab in &tabs.tabs {
            layout.show(Tab {
                workspace: "root".into(),
                id: tab.id.clone(),
            });
        }
        let plan = plan(
            layout.pane(1).unwrap(),
            "file:one",
            CloseScope::All,
            |tab| close_state(tabs.get(&tab.id).unwrap(), None),
        );
        assert_eq!(
            plan.close.iter().map(|tab| tab.id.as_str()).collect::<Vec<_>>(),
            ["file:one"]
        );
        assert!(plan.active.is_empty());
    }

    #[test]
    fn close_state_distinguishes_active_agents_from_immediate_targets() {
        let mut task = TaskInfo {
            id: "agent".into(),
            agent: Some("codex".into()),
            has_terminal: true,
            ..Default::default()
        };
        let mut tabs = WorkspaceTabs::default();
        task.status = "idle".into();
        tabs.sync_agents(&[&task]);
        let tab = tabs.get("agent").unwrap();
        for status in [
            "idle",
            "working",
            "waiting",
            "starting",
            "stuck",
            "compacting",
            "unknown",
        ] {
            task.status = status.into();
            task.activity_status = None;
            task.exit_code = None;
            assert_eq!(
                close_state(tab, Some(&task)),
                CloseState::ActiveAgent,
                "{status}"
            );
        }
        for status in ["done", "exited", "failed", "hibernated"] {
            task.status = status.into();
            assert_eq!(
                close_state(tab, Some(&task)),
                CloseState::Allowed,
                "{status}"
            );
            task.compacting = true;
            assert_eq!(close_state(tab, Some(&task)), CloseState::ActiveAgent);
            task.compacting = false;
        }
        task.status = "done".into();
        task.activity_status = Some("waiting".into());
        task.exit_code = Some(0);
        assert_eq!(close_state(tab, Some(&task)), CloseState::ActiveAgent);
        assert_eq!(close_state(tab, None), CloseState::ActiveAgent);
        tabs.add_shell(&ShellInfo {
            id: "shell.1".into(),
            ..Default::default()
        });
        assert_eq!(
            close_state(tabs.get("shell.1").unwrap(), None),
            CloseState::Allowed
        );
        tabs.get_mut("shell.1").unwrap().closing = true;
        assert_eq!(
            close_state(tabs.get("shell.1").unwrap(), None),
            CloseState::Closing
        );
    }

    #[test]
    fn bulk_scopes_are_pane_local_and_retain_the_active_targets() {
        let mut layout = Layout::default();
        for id in ["left", "middle", "busy", "right", "other-pane"] {
            layout.show(Tab {
                workspace: id.into(),
                id: id.into(),
            });
        }
        layout.move_tab(
            &Tab {
                workspace: "other-pane".into(),
                id: "other-pane".into(),
            },
            1,
            crate::panes::Zone::Right,
        );
        let pane = layout.pane(1).unwrap();
        let state = |tab: &Tab| {
            if tab.id == "busy" {
                CloseState::ActiveAgent
            } else {
                CloseState::Allowed
            }
        };
        for (scope, expected) in [
            (CloseScope::Others, vec!["left", "right"]),
            (CloseScope::Right, vec!["right"]),
            (CloseScope::All, vec!["left", "middle", "right"]),
        ] {
            let plan = plan(pane, "middle", scope, state);
            assert_eq!(
                plan.close
                    .iter()
                    .map(|tab| tab.id.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(
                plan.active,
                [Tab {
                    workspace: "busy".into(),
                    id: "busy".into()
                }]
            );
        }
        assert!(
            plan(pane, "right", CloseScope::Right, state)
                .close
                .is_empty()
        );
        assert!(
            plan(pane, "missing", CloseScope::All, state)
                .close
                .is_empty()
        );
        let busy_only = plan(pane, "middle", CloseScope::All, |_| CloseState::ActiveAgent);
        assert!(busy_only.close.is_empty());
        assert_eq!(busy_only.active, pane.tabs);
    }
}
