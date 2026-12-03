//! Hide stopped agents immediately while ordered state polls catch up with the request.

use crate::daemon::{State, TaskInfo};
use std::collections::HashMap;

struct Stop {
    latest: TaskInfo,
    dispatched_at: Option<u64>,
    accepted: bool,
}

#[derive(Default)]
pub struct AgentStops {
    pending: HashMap<String, Stop>,
}

fn hide(task: &mut TaskInfo) {
    task.has_terminal = false;
    task.status = "exited".into();
    task.activity_status = Some("exited".into());
    task.exit_code = Some(0);
}

impl AgentStops {
    pub fn begin(&mut self, state: &mut State, id: &str) -> bool {
        if self.pending.contains_key(id) {
            return false;
        }
        let Some(task) = state.workspace_mut(id) else {
            return false;
        };
        self.pending.insert(
            id.into(),
            Stop {
                latest: task.clone(),
                dispatched_at: task.dispatched_at,
                accepted: false,
            },
        );
        hide(task);
        true
    }

    pub fn accept(&mut self, id: &str) {
        if let Some(stop) = self.pending.get_mut(id) {
            stop.accepted = true;
        }
    }

    pub fn see_new_run(&mut self, task: &TaskInfo) {
        if self
            .pending
            .get(&task.id)
            .is_some_and(|stop| stop.accepted && task.dispatched_at != stop.dispatched_at)
        {
            self.pending.remove(&task.id);
        }
    }

    pub fn rollback(&mut self, state: &mut State, id: &str) {
        if let Some(stop) = self.pending.remove(id)
            && let Some(task) = state.workspace_mut(id)
        {
            *task = stop.latest;
        }
    }

    pub fn observe(&mut self, state: &mut State) {
        self.pending.retain(|id, stop| {
            let Some(task) = state.workspace_mut(id) else {
                return false;
            };
            if stop.accepted
                && (!task.has_agent_terminal() || task.dispatched_at != stop.dispatched_at)
            {
                return false;
            }
            stop.latest = task.clone();
            hide(task);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> State {
        serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap()
    }

    #[test]
    fn stop_is_immediate_resists_stale_polls_and_restores_the_latest_state_on_failure() {
        let mut state = fixture();
        let mut stops = AgentStops::default();
        assert!(stops.begin(&mut state, "t2"));
        assert!(!state.workspace("t2").unwrap().has_agent_terminal());
        assert!(!stops.begin(&mut state, "t2"));
        let mut poll = fixture();
        poll.workspace_mut("t2").unwrap().title = "Latest title".into();
        stops.observe(&mut poll);
        assert!(!poll.workspace("t2").unwrap().has_agent_terminal());
        stops.rollback(&mut poll, "t2");
        assert!(poll.workspace("t2").unwrap().has_agent_terminal());
        assert_eq!(poll.workspace("t2").unwrap().title, "Latest title");
    }

    #[test]
    fn accepted_stop_waits_for_poll_acknowledgement_but_does_not_hide_a_new_dispatch() {
        let mut initial = fixture();
        let mut stops = AgentStops::default();
        stops.begin(&mut initial, "t2");
        stops.accept("t2");
        let mut stale = fixture();
        stops.observe(&mut stale);
        assert!(!stale.workspace("t2").unwrap().has_agent_terminal());
        let mut fresh = fixture();
        fresh.workspace_mut("t2").unwrap().dispatched_at = Some(u64::MAX);
        stops.observe(&mut fresh);
        assert!(fresh.workspace("t2").unwrap().has_agent_terminal());
        assert!(stops.pending.is_empty());
    }

    #[test]
    fn removing_an_active_agent_selects_its_neighbour_and_failure_restores_only_that_agent() {
        let mut state = fixture();
        let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
        tabs.sync_agents(&crate::workspaces::agents(&state, "t1"));
        tabs.select("t2");
        let mut stops = AgentStops::default();
        stops.begin(&mut state, "t2");
        tabs.remove_agent("t2");
        assert_eq!(tabs.selected.as_deref(), Some("t3"));
        stops.begin(&mut state, "t3");
        stops.rollback(&mut state, "t2");
        tabs.sync_agents(&crate::workspaces::agents(&state, "t1"));
        assert!(tabs.get("t2").is_some());
        assert!(tabs.get("t3").is_none());
    }
}
