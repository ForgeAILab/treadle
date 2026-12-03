//! Presentation contract shared by the daemon, CLI and native app.
use serde::{Deserialize, Serialize};

#[path = "workspace_status/context.rs"]
mod context;
pub type CollisionFact = context::CollisionFact;
pub type CollisionPlace = context::CollisionPlace;
pub type CollisionRisk = context::CollisionRisk;
pub type RadarIssue = context::RadarIssue;
pub type WaitAction = context::WaitAction;
pub type WorkspaceContext = context::WorkspaceContext;
pub type SharedPart = context::SharedPart;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColourRole {
    Accent,
    Amber,
    Green,
    Red,
    #[default]
    Muted,
}

pub struct Definition {
    pub key: &'static str,
    pub glyph: &'static str,
    pub name: &'static str,
    pub meaning: &'static str,
    pub colour: ColourRole,
}

macro_rules! definitions {
    ($(($key:literal, $glyph:literal, $name:literal, $meaning:literal, $colour:ident)),* $(,)?) => {
        pub const DEFINITIONS: &[Definition] = &[$(Definition {
            key: $key, glyph: $glyph, name: $name, meaning: $meaning, colour: ColourRole::$colour,
        }),*];
    };
}

definitions! {
    ("draft", "·", "Draft", "This work has not started.", Muted),
    ("starting", "", "Starting", "The agent is starting.", Accent),
    ("setting_up", "", "Setting up", "The workspace is being prepared.", Accent),
    ("setup_failed", "!", "Setup failed", "Workspace setup needs attention.", Amber),
    ("working", "", "Working", "The agent is working.", Accent),
    ("idle", "○", "Idle", "The agent is waiting for work.", Muted),
    ("waiting", "◐", "Needs you", "The agent is waiting for your response.", Amber),
    ("retrying", "◐", "Retrying after error", "Retrying after error", Amber),
    ("agent_error", "◐", "Agent error", "Agent error", Amber),
    ("stuck", "!", "Stuck", "The agent has stopped making progress.", Amber),
    ("hibernated", "◇", "Hibernated", "The agent's session is saved.", Muted),
    ("exited", "✕", "Exited", "The agent has stopped.", Red),
    ("no_plan", "◐", "No plan yet", "The agent has not recorded any steps.", Amber),
    ("plan_pending", "◐", "Plan ready · approve", "Waiting for you to approve the plan.", Amber),
    ("reviewing", "", "In review", "A reviewer is checking this work.", Accent),
    ("review_queued", "◷", "Review queued", "Waiting for a reviewer to start.", Muted),
    ("awaiting_you", "◐", "Awaiting your review", "Waiting for you to review this work.", Accent),
    ("changes", "◐", "Changes requested", "The last review asked for fixes; the findings went back to the agent.", Amber),
    ("fixing", "◐", "Fixing", "The agent is addressing the review findings.", Amber),
    ("review_blocked", "◐", "Review blocked", "The review needs attention before it can start.", Amber),
    ("done", "✓", "Done", "All steps are finished and the review passed.", Green),
    ("workspace_wait", "◷", "Waiting", "Waiting for another workspace to finish.", Muted),
    ("checking", "", "Checking", "The worker is checking its work.", Accent),
    ("blocked", "!", "Blocked", "Waiting for a dependency.", Amber),
    ("ready", "✓", "Ready to merge", "All steps are finished and the review passed.", Green),
    ("merge_queued", "◷", "Queued", "Waiting for its turn to merge.", Green),
    ("held", "◐", "Held", "The merge needs attention before it can continue.", Amber),
    ("main_failing", "◐", "Main is failing checks", "The base branch checks must pass before merging.", Amber),
    ("queue_stopped", "◐", "Merge queue stopped", "The merge queue fails on every pass; queued merges wait until it runs again.", Amber),
    ("conflicts", "!", "Conflicts", "Resolve the merge conflicts before continuing.", Amber),
    ("check_failed", "!", "Checks failed", "The merge checks failed.", Amber),
    ("merging", "", "Merging", "The workspace is being merged.", Green),
    ("merged", "✓", "Merged", "The workspace has been merged.", Muted),
    ("settled", "✓", "Settled", "The workspace has been closed.", Muted),
}

pub fn definition(key: &str) -> &'static Definition {
    DEFINITIONS
        .iter()
        .find(|item| item.key == key)
        .unwrap_or(&DEFINITIONS[0])
}

/// Computed from existing work, review, merge and settlement records on each read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    #[default]
    Work,
    Review,
    Ready,
    Queued,
    Merging,
    Merged,
    Settled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    #[default]
    Worker,
    Train,
    Landing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Need {
    Reply { prompt: String },
    ApprovePlan,
    NoPlan,
    Stuck,
    SetupFailed,
    Review,
    Blocked { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub task: String,
    pub who: String,
    pub now: String,
    pub needs: Option<Need>,
    pub colour: ColourRole,
    #[serde(default)]
    pub status: WorkspaceStatus,
}

#[derive(Clone, Debug, Default)]
pub struct Work {
    pub key: String,
    pub detail: String,
    pub source_task: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub kind: CheckKind,
    pub command: String,
    pub index: usize,
    pub total: usize,
    pub minutes: u64,
    pub ahead: usize,
    pub slot_wait: bool,
}

#[derive(Clone, Debug)]
pub struct Interruption {
    pub key: String,
    pub name: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct Overlays {
    pub needs: Option<Need>,
    pub check: Option<Check>,
    pub interruption: Option<Interruption>,
    pub armed: bool,
    pub collisions: Vec<CollisionFact>,
    pub radar_issue: Option<RadarIssue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeStatus {
    pub key: String,
    pub name: String,
    pub position: Option<usize>,
    /// The first stored blocker of a queued merge that cannot proceed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

impl Default for MergeStatus {
    fn default() -> Self {
        Self::new("none", None)
    }
}

impl MergeStatus {
    pub fn new(key: &str, position: Option<usize>) -> Self {
        let name = match key {
            "armed" => "Merges when ready",
            "queued" => "Queued",
            "merging" => "Merging",
            "held" => "Held",
            "main_failing" => "Main is failing checks",
            "queue_stopped" => "Merge queue stopped",
            "conflicts" => "Conflicts",
            "check_failed" => "Checks failed",
            "merged" => "Merged",
            "cancelled" => "Cancelled",
            _ => "",
        };
        let position = position.filter(|n| *n > 0 && matches!(key, "queued" | "merging"));
        Self {
            key: key.into(),
            name: position.map_or_else(|| name.into(), |n| format!("{name} #{n}")),
            position,
            detail: String::new(),
        }
    }

    /// A queued merge held up by `blocker` reads `Waiting` with it as detail.
    pub fn waiting(mut self, blocker: &str) -> Self {
        if matches!(self.key.as_str(), "queued" | "armed") {
            self.name = WAITING.into();
            self.detail = blocker.into();
        }
        self
    }

    /// `Waiting: <first blocker>`, or the name alone.
    pub fn line(&self) -> String {
        if self.detail.is_empty() {
            self.name.clone()
        } else {
            format!("{}: {}", self.name, self.detail)
        }
    }
}

pub const WAITING: &str = "Waiting";

/// Presentation precedence lives here; callers collect observations, not labels.
pub fn display(
    gate: Gate,
    work: &Work,
    overlays: &Overlays,
    merge: &MergeStatus,
) -> WorkspaceStatus {
    let key = match gate {
        Gate::Settled => "settled",
        Gate::Merged => "merged",
        _ if overlays.interruption.is_some() => &overlays.interruption.as_ref().unwrap().key,
        Gate::Merging => "merging",
        Gate::Queued => "merge_queued",
        Gate::Ready => "ready",
        _ if overlays.check.is_some() => {
            if overlays.check.as_ref().unwrap().kind == CheckKind::Worker {
                "checking"
            } else {
                "merging"
            }
        }
        _ => &work.key,
    };
    let mut status = WorkspaceStatus::new(key);
    status.check_slot_wait = overlays.check.as_ref().is_some_and(|check| check.slot_wait);
    status.gate = gate;
    status.merge = merge.clone();
    status.source_task = work.source_task.clone();
    status.needs = overlays.needs.clone();
    if !work.detail.is_empty() {
        status.detail = work.detail.clone();
    }
    if matches!(gate, Gate::Settled | Gate::Merged) {
        status.needs = None;
        return status;
    }
    if let Some(interruption) = &overlays.interruption {
        status.name = interruption.name.clone().unwrap_or(status.name);
        status.detail = interruption.reason.clone();
    } else if let Some(check) = &overlays.check {
        status.name = if check.slot_wait {
            "Waiting for a check slot".into()
        } else {
            let context = if check.kind == CheckKind::Train && check.ahead > 0 {
                format!(
                    " with {} ahead",
                    (1..=check.ahead)
                        .map(|n| format!("#{n}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else {
                String::new()
            };
            format!(
                "Checking{context} · {} ({} of {})",
                check.command, check.index, check.total
            )
        };
        status.detail = "Watch the Check tab. Ctrl-C stops this check.".into();
    } else if gate == Gate::Queued && !merge.detail.is_empty() {
        status.name = merge.name.clone();
        status.detail = merge.detail.clone();
    } else if gate == Gate::Queued {
        status.name = merge
            .position
            .map_or_else(|| "Queued".into(), |n| format!("Queued #{n}"));
    }
    if overlays.armed {
        // Details such as blocker lists carry no closing period.
        if !status.detail.is_empty() && !status.detail.ends_with(['.', '!', '?']) {
            status.detail.push('.');
        }
        if !status.detail.is_empty() {
            status.detail.push(' ');
        }
        status.detail.push_str("Merges automatically when ready.");
    }
    status.context = context::format(&overlays.collisions, overlays.radar_issue.as_ref());
    status
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceStatus {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check_slot_wait: bool,
    #[serde(default)]
    pub context: Vec<WorkspaceContext>,
    #[serde(default)]
    pub agents: Vec<AgentStatus>,
    #[serde(default)]
    pub gate: Gate,
    #[serde(default)]
    pub merge: MergeStatus,
    #[serde(default)]
    pub needs: Option<Need>,
    #[serde(default)]
    pub source_task: Option<String>,
    pub key: String,
    pub name: String,
    pub detail: String,
    pub colour: ColourRole,
}

impl Default for WorkspaceStatus {
    fn default() -> Self {
        Self::new("draft")
    }
}

impl WorkspaceStatus {
    /// Work that prevents an unattended server from becoming idle.
    pub fn server_busy_reason(&self) -> Option<&'static str> {
        match self.key.as_str() {
            "hibernated" | "exited" | "merged" | "settled" => None,
            "checking" => Some("checking"),
            "merging" => Some("merging"),
            "reviewing" => Some("reviewing"),
            "working" => Some("working"),
            "starting" | "retrying" => Some("starting"),
            "setting_up" => Some("setting_up"),
            _ if self.needs.is_some() => Some("waiting"),
            _ => None,
        }
    }

    pub fn new(key: &str) -> Self {
        let definition = definition(key);
        Self {
            context: Vec::new(),
            check_slot_wait: false,
            agents: Vec::new(),
            gate: match key {
                "settled" => Gate::Settled,
                "merged" => Gate::Merged,
                "merging" => Gate::Merging,
                "merge_queued" => Gate::Queued,
                "ready" => Gate::Ready,
                "reviewing" | "review_queued" | "changes" | "review_blocked" | "awaiting_you" => {
                    Gate::Review
                }
                _ => Gate::Work,
            },
            merge: MergeStatus::new(
                match key {
                    "merge_queued" => "queued",
                    "merging" | "held" | "main_failing" | "queue_stopped" | "conflicts"
                    | "check_failed" | "merged" => key,
                    _ => "none",
                },
                None,
            ),
            needs: match key {
                "plan_pending" => Some(Need::ApprovePlan),
                "no_plan" => Some(Need::NoPlan),
                "stuck" => Some(Need::Stuck),
                "agent_error" => Some(Need::Blocked {
                    reason: "Agent error".into(),
                }),
                "waiting" => Some(Need::Reply {
                    prompt: definition.meaning.into(),
                }),
                "setup_failed" => Some(Need::SetupFailed),
                "awaiting_you" | "changes" | "review_blocked" => Some(Need::Review),
                "main_failing" => Some(Need::Blocked {
                    reason: definition.meaning.into(),
                }),
                _ => None,
            },
            source_task: None,
            key: definition.key.into(),
            name: definition.name.into(),
            detail: definition.meaning.into(),
            colour: definition.colour,
        }
    }

    pub fn glyph(&self) -> &'static str {
        definition(&self.key).glyph
    }

    pub fn short_name(&self) -> &'static str {
        if self.check_slot_wait
            && matches!(
                self.key.as_str(),
                "checking" | "merging" | "merge_queued" | "ready"
            )
        {
            "Waiting for check"
        } else if self.key == "merge_queued" && !self.merge.detail.is_empty() {
            WAITING
        } else if self.key == "plan_pending" {
            "Plan ready"
        } else if self.key == "retrying" {
            match self.name.as_str() {
                "Model busy" => "Model busy",
                "Usage limit" => "Usage limit",
                _ => definition(&self.key).name,
            }
        } else {
            definition(&self.key).name
        }
    }

    pub fn agent(&self, task: &str) -> Self {
        self.agents
            .iter()
            .find(|agent| agent.task == task)
            .map(|agent| agent.status.clone())
            .unwrap_or_default()
    }

    pub fn agent_row_mark(&self) -> bool {
        matches!(self.key.as_str(), "retrying" | "agent_error")
            || matches!(self.needs, Some(Need::Reply { .. } | Need::Stuck))
    }

    pub fn agent_dimmed(&self) -> bool {
        self.key == "hibernated"
    }

    pub fn description(&self) -> String {
        if matches!(
            self.detail.as_str(),
            "Retrying message" | "Message not delivered"
        ) {
            return self.detail.clone();
        }
        let mut description = self.primary_description();
        if matches!(self.key.as_str(), "retrying" | "agent_error") {
            return description;
        }
        for context in &self.context {
            description.push_str("\n\n");
            description.push_str(context.tooltip_text());
        }
        description
    }

    /// `Waiting: <first blocker>` for a queued merge that cannot proceed.
    pub fn waiting_line(&self) -> Option<String> {
        (self.key == "merge_queued" && !self.merge.detail.is_empty()).then(|| self.merge.line())
    }

    pub fn primary_description(&self) -> String {
        if matches!(
            self.detail.as_str(),
            "Retrying message" | "Message not delivered"
        ) {
            return self.detail.clone();
        }
        if matches!(self.key.as_str(), "retrying" | "agent_error") {
            return self.name.clone();
        }
        format!("{}: {}", self.name, self.detail)
    }

    pub fn context_reason(&self) -> Option<String> {
        self.context
            .first()
            .map(|context| format!("{}{}", context.text, self.extra_context()))
    }

    pub fn context_line(&self) -> Option<String> {
        self.context
            .first()
            .map(|context| format!("{}{}", context.summary, self.extra_context()))
    }

    fn extra_context(&self) -> String {
        if self.context.len() > 1 {
            let count = self.context.len() - 1;
            format!(" · +{count} overlap{}", if count == 1 { "" } else { "s" })
        } else {
            String::new()
        }
    }

    pub fn merge_available(&self) -> bool {
        matches!(
            self.key.as_str(),
            "ready" | "held" | "main_failing" | "queue_stopped" | "conflicts" | "check_failed"
        )
    }

    pub fn merge_pending(&self) -> bool {
        self.gate != Gate::Settled
            && (self.gate == Gate::Ready
                || matches!(
                    self.merge.key.as_str(),
                    "queued"
                        | "merging"
                        | "held"
                        | "main_failing"
                        | "queue_stopped"
                        | "conflicts"
                        | "check_failed"
                ))
    }

    pub fn plan_pending(&self) -> bool {
        self.needs == Some(Need::ApprovePlan)
    }

    pub fn merge_icon(&self) -> bool {
        self.merge.key == "merged"
    }

    pub fn branch_colour(&self) -> ColourRole {
        if self.needs_you() {
            ColourRole::Amber
        } else {
            ColourRole::Muted
        }
    }

    pub fn is_source(&self, task: &str) -> bool {
        self.source_task
            .as_deref()
            .is_none_or(|source| source == task)
    }

    pub fn needs_you(&self) -> bool {
        // A usage-limit retry carries its own need; other retries wait quietly.
        (self.key == "retrying" && self.needs.is_some())
            || matches!(
                self.key.as_str(),
                "changes"
                    | "agent_error"
                    | "review_blocked"
                    | "no_plan"
                    | "plan_pending"
                    | "awaiting_you"
                    | "setup_failed"
                    | "waiting"
                    | "stuck"
                    | "blocked"
                    | "held"
                    | "main_failing"
                    | "queue_stopped"
                    | "conflicts"
                    | "check_failed"
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_ignore_dynamic_names_and_details() {
        for definition in DEFINITIONS {
            let mut status = WorkspaceStatus::new(definition.key);
            status.name = "Checking with #1, #2 ahead · cargo test · 4m".into();
            status.detail = "Daemon detail with paths and peers".into();
            let expected = if definition.key == "plan_pending" {
                "Plan ready"
            } else {
                definition.name
            };
            assert_eq!(status.short_name(), expected);
            assert!(status.short_name().split_whitespace().count() <= 4);
            assert!(!status.short_name().contains(['·', '\n']));
            status.check_slot_wait = true;
            assert_eq!(
                status.short_name(),
                match definition.key {
                    "checking" | "merging" | "merge_queued" | "ready" => "Waiting for check",
                    _ => expected,
                }
            );
        }
    }

    #[test]
    fn retry_tooltips_keep_only_recognized_short_reasons() {
        let mut status = WorkspaceStatus::new("retrying");
        status.detail = "Provider error at /repo/log · retry #3\nMore detail".into();
        for (name, expected) in [
            ("Model busy", "Model busy"),
            ("Usage limit", "Usage limit"),
            ("Provider error · retry #3", "Retrying after error"),
        ] {
            status.name = name.into();
            assert_eq!(status.short_name(), expected);
        }
    }

    #[test]
    fn all_status_keys_preserve_name_and_colour_on_the_wire() {
        let mut keys = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for definition in DEFINITIONS {
            assert!(keys.insert(definition.key));
            assert!(
                names.insert(definition.name),
                "Duplicate name: {}",
                definition.name
            );
            let status = WorkspaceStatus::new(definition.key);
            let decoded: WorkspaceStatus =
                serde_json::from_value(serde_json::to_value(&status).unwrap()).unwrap();
            assert_eq!(decoded.name, definition.name);
            assert_eq!(decoded.colour, definition.colour);
            assert_eq!(decoded.glyph(), definition.glyph);
            assert!(!decoded.detail.is_empty());
        }
    }

    #[test]
    fn a_stop_at_a_failing_main_is_a_need() {
        let status = WorkspaceStatus::new("main_failing");
        assert!(status.needs_you());
        assert_eq!(
            status.needs,
            Some(Need::Blocked {
                reason: definition("main_failing").meaning.into()
            })
        );
    }

    #[test]
    fn agent_rows_only_mark_questions_and_stuck_and_dim_saved_sessions() {
        for definition in DEFINITIONS {
            let status = WorkspaceStatus::new(definition.key);
            assert_eq!(
                status.agent_row_mark(),
                matches!(
                    definition.key,
                    "waiting" | "stuck" | "retrying" | "agent_error"
                ),
                "{}",
                definition.key
            );
            assert_eq!(
                status.agent_dimmed(),
                definition.key == "hibernated",
                "{}",
                definition.key
            );
        }
    }

    #[test]
    fn mobile_merge_attention_fixtures_keep_merge_state_off_agents() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../docs/mobile/status/merge-attention.json"))
                .unwrap();
        for case in fixtures["cases"].as_array().unwrap() {
            let status: WorkspaceStatus =
                serde_json::from_value(case["workspace_status"].clone()).unwrap();
            assert_eq!(status.needs_you(), case["needs_you"].as_bool().unwrap());
            assert_eq!(status.merge_icon(), case["merge_icon"].as_bool().unwrap());
            let agent = status.agent("t42");
            assert!(matches!(
                agent.key.as_str(),
                "working" | "checking" | "idle"
            ));
            assert_eq!(agent.merge.key, "none");
            assert!(!agent.needs_you());
        }
    }

    #[test]
    fn terminal_gates_win_over_every_overlay() {
        for gate in [
            Gate::Work,
            Gate::Review,
            Gate::Ready,
            Gate::Queued,
            Gate::Merging,
            Gate::Merged,
            Gate::Settled,
        ] {
            for kind in [CheckKind::Worker, CheckKind::Train, CheckKind::Landing] {
                for interrupted in [false, true] {
                    let overlays = Overlays {
                        check: Some(Check {
                            kind,
                            command: "cargo test".into(),
                            index: 1,
                            total: 2,
                            minutes: 3,
                            ahead: 1,
                            slot_wait: false,
                        }),
                        interruption: interrupted.then(|| Interruption {
                            key: "held".into(),
                            name: None,
                            reason: "Choose a profile".into(),
                        }),
                        needs: Some(Need::ApprovePlan),
                        armed: false,
                        ..Default::default()
                    };
                    let work = Work {
                        key: "working".into(),
                        detail: "Merged abc1234 · settled 4h ago".into(),
                        source_task: Some("t1".into()),
                    };
                    let status = display(gate, &work, &overlays, &MergeStatus::default());
                    let expected = match gate {
                        Gate::Settled => "settled",
                        Gate::Merged => "merged",
                        _ if interrupted => "held",
                        Gate::Merging => "merging",
                        Gate::Queued => "merge_queued",
                        Gate::Ready => "ready",
                        _ if kind == CheckKind::Worker => "checking",
                        _ => "merging",
                    };
                    assert_eq!(status.key, expected);
                    assert_eq!(status.gate, gate);
                    if matches!(gate, Gate::Settled | Gate::Merged) {
                        assert_eq!(status.detail, work.detail);
                        assert_eq!(status.needs, None);
                    }
                }
            }
        }
    }

    #[test]
    fn armed_merge_note_follows_the_detail_as_its_own_sentence() {
        let overlays = Overlays {
            armed: true,
            ..Default::default()
        };
        for (detail, expected) in [
            (
                "Default has uncommitted changes: .gitignore",
                "Default has uncommitted changes: .gitignore. Merges automatically when ready.",
            ),
            (
                "The agent is working.",
                "The agent is working. Merges automatically when ready.",
            ),
        ] {
            let work = Work {
                key: "review_blocked".into(),
                detail: detail.into(),
                source_task: None,
            };
            let status = display(Gate::Work, &work, &overlays, &MergeStatus::default());
            assert_eq!(status.detail, expected);
        }
    }

    #[test]
    fn check_kinds_and_positions_have_distinct_presentations() {
        let work = Work {
            key: "working".into(),
            ..Default::default()
        };
        for (kind, key, colour) in [
            (CheckKind::Worker, "checking", ColourRole::Accent),
            (CheckKind::Train, "merging", ColourRole::Green),
            (CheckKind::Landing, "merging", ColourRole::Green),
        ] {
            for slot_wait in [false, true] {
                let overlays = Overlays {
                    check: Some(Check {
                        kind,
                        command: "cargo test".into(),
                        index: 1,
                        total: 2,
                        minutes: 0,
                        ahead: 1,
                        slot_wait,
                    }),
                    ..Default::default()
                };
                let status = display(Gate::Work, &work, &overlays, &MergeStatus::default());
                assert_eq!(status.check_slot_wait, slot_wait);
                assert_eq!(status.key, key);
                assert_eq!(status.colour, colour);
                assert!(!status.merge_icon());
                assert_eq!(
                    status.name.contains("with #1 ahead"),
                    kind == CheckKind::Train && !slot_wait
                );
            }
        }
        assert_eq!(MergeStatus::new("armed", Some(0)).position, None);
        assert_eq!(MergeStatus::new("held", Some(2)).position, None);
        assert_eq!(MergeStatus::new("queued", Some(2)).name, "Queued #2");
    }

    #[test]
    fn surfaces_cannot_restore_removed_status_derivations() {
        for source in [
            include_str!("../app/src/daemon.rs"),
            include_str!("../app/src/workspaces.rs"),
            include_str!("../app/src/ui/sidebar.rs"),
            include_str!("../app/src/ui/workspace_ui.rs"),
            include_str!("../app/src/ui/specs/specs_panel.rs"),
            include_str!("../app/src/ui/title_bar.rs"),
            include_str!("../app/src/workspace_report/merge_ui.rs"),
        ] {
            for removed in ["ready_to_merge(", "display_phase(", "merge_ready_for("] {
                assert!(
                    !source.contains(removed),
                    "Removed derivation returned: {removed}"
                );
            }
        }
        for (file, source) in [
            ("sidebar", include_str!("../app/src/ui/sidebar.rs")),
            (
                "workspace UI",
                include_str!("../app/src/ui/workspace_ui.rs"),
            ),
            ("specs", include_str!("../app/src/ui/specs/specs_panel.rs")),
            ("merge", include_str!("../app/src/ui/merge_panel.rs")),
            (
                "merge controls",
                include_str!("../app/src/workspace_report/merge_ui.rs"),
            ),
            ("report", include_str!("../app/src/workspace_report.rs")),
            ("setup", include_str!("../app/src/ui/empty_workspace.rs")),
            ("notifications", include_str!("../app/src/notifications.rs")),
        ] {
            let test_start = [
                "\n#[cfg(test)]\nmod ",
                "\n#[cfg(test)]\n#[gpui_kit::test]",
                "\n#[cfg(test)]\nfn ",
            ]
            .iter()
            .filter_map(|marker| source.find(marker))
            .min()
            .unwrap_or(source.len());
            let production = if file == "notifications" {
                let start = source.find("impl Notifications {").unwrap();
                let end = source.find("\nfn script(").unwrap();
                source[start..end].to_owned()
            } else {
                source[..test_start].to_owned()
            };
            for removed in [
                ".phase",
                "queue_position",
                "merge.state",
                "merge.stage",
                "record.stage",
                "merge.held",
                "merge.queued",
                "status_label(&task.status)",
                "&agent.status",
            ] {
                assert!(
                    !production.contains(removed),
                    "{file} derives display state from {removed}"
                );
            }
        }
        let controls = include_str!("../app/src/workspace_report/merge_ui.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert!(
            !controls.contains("/api/merges"),
            "Merge controls must share /api/state"
        );
        assert!(!include_str!("../app/src/workspace_report.rs").contains("\"Settled {}\""));
    }
}
