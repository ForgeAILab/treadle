//! Screen progress excludes clocks and counters; session-log growth counts as output.

use crate::adapters::{Adapter, ScreenKind};
#[cfg(test)]
use crate::model::Agent;
use crate::model::{AgentState, Progress, TaskStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HookState {
    pub state: AgentState,
    pub at: u64,
    pub idle_since: Option<u64>,
    pub is_hook: bool,
}

impl HookState {
    pub fn new(state: AgentState, at: u64) -> Self {
        Self {
            state,
            at,
            idle_since: None,
            is_hook: false,
        }
    }

    pub fn from_hook(state: AgentState, at: u64) -> Self {
        Self {
            is_hook: true,
            ..Self::new(state, at)
        }
    }

    #[cfg(test)]
    pub fn reconcile(
        &mut self,
        agent: Option<Agent>,
        lines: &[String],
        now: u64,
        quiet_ms: u64,
    ) -> AgentState {
        let adapter = agent.and_then(|agent| crate::adapters::Registry::default().get(agent).ok());
        self.reconcile_with(adapter.as_ref(), lines, None, now, quiet_ms)
    }

    pub fn reconcile_with(
        &mut self,
        adapter: Option<&Adapter>,
        lines: &[String],
        last_output: Option<u64>,
        now: u64,
        quiet_ms: u64,
    ) -> AgentState {
        if self.state == AgentState::Working
            && adapter.is_some_and(|adapter| adapter.name.is_some())
            && !busy_with(adapter, lines)
        {
            let since = if self.is_hook {
                *self.idle_since.get_or_insert(now.max(self.at))
            } else {
                last_output.unwrap_or(self.at).max(self.at)
            };
            if now.saturating_sub(since) >= quiet_ms {
                self.state = AgentState::Idle;
                self.at = now;
                self.idle_since = None;
            }
        } else {
            self.idle_since = None;
        }
        self.state
    }
}

#[cfg(test)]
pub fn busy_indicator(agent: Option<Agent>, lines: &[String]) -> bool {
    let adapter = agent.and_then(|agent| crate::adapters::Registry::default().get(agent).ok());
    busy_with(adapter.as_ref(), lines)
}

pub fn busy_with(adapter: Option<&Adapter>, lines: &[String]) -> bool {
    adapter.is_some_and(|adapter| adapter.screens.matches(ScreenKind::Busy, &lines.join("\n")))
}

#[derive(Default)]
pub struct Activity {
    pub last_progress_at: Option<u64>,
    screen: Option<u64>,
}

impl Activity {
    pub fn progress(&mut self, now: u64) {
        self.last_progress_at = Some(now);
    }
    pub fn log_progress(&mut self, at: Option<u64>) -> bool {
        if let Some(at) = at
            && self.last_progress_at.is_none_or(|last| at > last)
        {
            self.progress(at);
            return true;
        }
        false
    }
    pub fn observe(&mut self, screen: &str, now: u64) -> bool {
        let hash = screen_hash(screen);
        if self.screen == Some(hash) {
            return false;
        }
        self.screen = Some(hash);
        self.progress(now);
        true
    }
}

pub fn screen_hash(screen: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    let mut digit = false;
    for ch in screen.chars() {
        if ch.is_ascii_digit() {
            if digit {
                continue;
            }
            digit = true;
            hash = (hash ^ b'#' as u64).wrapping_mul(0x100000001b3);
        } else {
            digit = false;
            for b in ch.to_string().bytes() {
                hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
    }
    hash
}

pub fn stuck(
    status: TaskStatus,
    compacting: bool,
    progress: Option<u64>,
    now: u64,
    minutes: u64,
) -> bool {
    status == TaskStatus::Working && !compacting && elapsed(progress, now, minutes)
}

fn elapsed(progress: Option<u64>, now: u64, minutes: u64) -> bool {
    minutes > 0 && progress.is_some_and(|p| now.saturating_sub(p) >= minutes.saturating_mul(60_000))
}

pub fn auto_hibernate(
    progress: Progress,
    status: TaskStatus,
    compacting: bool,
    last_progress: Option<u64>,
    now: u64,
    minutes: u64,
) -> bool {
    progress.total > 0
        && progress.done == progress.total
        && status == TaskStatus::Idle
        && !compacting
        && elapsed(last_progress, now, minutes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_working_hooks_require_a_continuous_idle_observation() {
        let idle = vec!["❯ ".into()];
        for agent in [Agent::Claude, Agent::Codex, Agent::Smith] {
            let mut hook = HookState::from_hook(AgentState::Working, 100);
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 100, 3_000),
                AgentState::Working
            );
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 3_099, 3_000),
                AgentState::Working
            );
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 3_100, 3_000),
                AgentState::Idle
            );
            let mut hook = HookState::from_hook(AgentState::Working, 100);
            // Hook age alone cannot prove the screen has been idle.
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 50_000, 3_000),
                AgentState::Working
            );
            let busy = vec![
                match agent {
                    Agent::Claude => "✻ Thinking… (esc to interrupt)",
                    Agent::Codex => "• Working (19s • esc to interrupt)",
                    _ => "● Working… (0s · esc)",
                }
                .into(),
            ];
            assert_eq!(
                hook.reconcile(Some(agent), &busy, 52_000, 3_000),
                AgentState::Working
            );
            assert!(hook.idle_since.is_none());
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 53_000, 3_000),
                AgentState::Working
            );
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 55_999, 3_000),
                AgentState::Working
            );
            assert_eq!(
                hook.reconcile(Some(agent), &idle, 56_000, 3_000),
                AgentState::Idle
            );
        }
    }

    #[test]
    fn busy_indicators_keep_hooks_working_but_do_not_override_idle_or_waiting() {
        for (agent, line) in [
            (Agent::Claude, "✻ Thinking… (esc to interrupt)"),
            (Agent::Codex, "• Working (19s • Esc To Interrupt)"),
            (Agent::Smith, "✻ Working… (0s · esc to interrupt)"),
            (Agent::Smith, "● Working… (0s · ↓ ~1.2k · esc)"),
            (Agent::Smith, "● Interrupting… (0s·esc)"),
            (Agent::Smith, "● Retrying 2/3… (1s·esc)"),
            (Agent::Smith, "enter steer · tab queue · esc interrupt"),
        ] {
            let lines = vec![line.into()];
            for state in [AgentState::Working, AgentState::Waiting, AgentState::Idle] {
                let mut hook = HookState::new(state, 1);
                assert_eq!(
                    hook.reconcile(Some(agent), &lines, 60_001, 3_000),
                    state,
                    "{line}"
                );
            }
        }
        assert!(!busy_indicator(
            Some(Agent::Smith),
            &["❯ ssss · esc clears input".into()]
        ));
        for agent in [None, Some(Agent::Shell)] {
            let mut hook = HookState::new(AgentState::Working, 1);
            assert_eq!(
                hook.reconcile(agent, &[], 60_001, 3_000),
                AgentState::Working
            );
        }
    }

    #[test]
    fn timers_are_not_progress_but_text_changes_are() {
        assert_eq!(
            screen_hash("Working (9s) 1/4"),
            screen_hash("Working (135s) 2/40")
        );
        assert_ne!(
            screen_hash("Reading files 1"),
            screen_hash("Writing files 1")
        );
        let mut activity = Activity::default();
        assert!(activity.observe("Working 9s", 1));
        assert!(!activity.observe("Working 100s", 500));
        assert_eq!(activity.last_progress_at, Some(1));
        assert!(activity.observe("Finished", 900));
    }
    #[test]
    fn stuck_uses_elapsed_progress_only_while_working() {
        assert!(stuck(TaskStatus::Working, false, Some(100), 600_100, 10));
        assert!(!stuck(TaskStatus::Working, false, Some(101), 600_100, 10));
        assert!(!stuck(TaskStatus::Working, true, Some(100), 600_100, 10));
        assert!(!stuck(TaskStatus::Waiting, false, Some(100), 600_100, 10));
        assert!(!stuck(TaskStatus::Working, false, None, 600_100, 10));
        assert!(!stuck(TaskStatus::Working, false, Some(100), 50, 10));
        assert!(!stuck(TaskStatus::Working, false, Some(100), 600_100, 0));
    }
    #[test]
    fn session_progress_uses_the_latest_screen_or_log_output() {
        let mut activity = Activity::default();
        assert!(activity.observe("Working (1m 00s)", 100));
        assert!(!activity.observe("Working (16m 43s)", 1_000_000));
        assert!(activity.log_progress(Some(1_000_000)));
        assert!(!stuck(
            TaskStatus::Working,
            false,
            activity.last_progress_at,
            1_599_999,
            10
        ));
        assert!(stuck(
            TaskStatus::Working,
            false,
            activity.last_progress_at,
            1_600_000,
            10
        ));
        assert!(activity.observe("Reading files", 1_600_001));
        assert!(!activity.log_progress(Some(1_000_000)));
        assert!(!activity.log_progress(None));
        assert_eq!(activity.last_progress_at, Some(1_600_001));
    }
    #[test]
    fn auto_hibernate_requires_finished_idle_and_a_timeout() {
        let done = Progress { done: 2, total: 2 };
        assert!(auto_hibernate(
            done,
            TaskStatus::Idle,
            false,
            Some(1),
            1_800_001,
            30
        ));
        for status in [TaskStatus::Working, TaskStatus::Waiting, TaskStatus::Stuck] {
            assert!(!auto_hibernate(done, status, false, Some(1), 1_800_001, 30));
        }
        assert!(!auto_hibernate(
            Progress::default(),
            TaskStatus::Idle,
            false,
            Some(1),
            1_800_001,
            30
        ));
    }
}
