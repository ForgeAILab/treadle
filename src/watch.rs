//! `treadle watch`: one line per board change, from diffing successive state
//! views. Status is derived and never stored, so the served view is the only
//! place a change to waiting, stuck or done can be seen.

use crate::client::Client;
use crate::model::{StateView, StepStatus, TaskStatus};
use crate::review::{Review, ReviewState};
use anyhow::Result;
use serde::Serialize;
use std::io::Write;
use std::time::Duration;

/// Text lines carry a review summary's first line up to this length; `--json`
/// carries it whole.
const SUMMARY_CHARS: usize = 120;

/// What `watch` compares of one task.
#[derive(Clone)]
pub struct Snap {
    pub detail: bool,
    pub id: String,
    pub title: String,
    pub status: TaskStatus,
    pub workspace_status: crate::workspace_status::WorkspaceStatus,
    pub steps: Vec<(String, String, StepStatus)>,
    pub review: Option<Review>,
    pub review_history: Vec<Review>,
    pub fix_round: u8,
    pub fix_limit: u8,
    pub fix_sent_for: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepChange {
    Added,
    Started,
    Done,
    Reopened,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Phase {
        task: String,
        from: String,
        phase: String,
        name: String,
    },
    Merge {
        task: String,
        merge: crate::workspace_status::MergeStatus,
    },
    ReviewFix {
        task: String,
        round: u8,
        limit: u8,
    },
    Created {
        task: String,
        title: String,
    },
    Status {
        task: String,
        from: TaskStatus,
        status: TaskStatus,
    },
    Step {
        task: String,
        step: String,
        change: StepChange,
        title: String,
    },
    Review {
        task: String,
        state: ReviewState,
        reviewer: String,
        summary: Option<String>,
    },
}

impl Event {
    pub fn task(&self) -> &str {
        match self {
            Event::Phase { task, .. }
            | Event::Merge { task, .. }
            | Event::ReviewFix { task, .. }
            | Event::Created { task, .. }
            | Event::Status { task, .. }
            | Event::Step { task, .. }
            | Event::Review { task, .. } => task,
        }
    }

    pub fn line(&self) -> String {
        match self {
            Event::Phase { task, name, .. } => format!("{task} {name}"),
            Event::Merge { task, merge } => format!("{task} {}", merge.line()),
            Event::ReviewFix { task, round, limit } => {
                format!("{task} review findings sent to worker (round {round} of {limit})")
            }
            Event::Created { task, title } => format!("{task} created  {title}"),
            Event::Status {
                task,
                status: TaskStatus::SettingUp,
                ..
            } => format!("{task} Setting up…"),
            Event::Status {
                task,
                status: TaskStatus::SetupFailed,
                ..
            } => format!("{task} Setup failed"),
            Event::Status { task, status, .. } => format!("{task} {}", name(status)),
            Event::Step {
                task,
                step,
                change,
                title,
            } => format!("{task} step {step} {}  {title}", name(change)),
            Event::Review {
                task,
                state,
                reviewer,
                summary,
            } => {
                let first = summary.as_deref().and_then(|s| s.lines().next());
                let detail = match (state, first) {
                    (ReviewState::Running, _) | (_, None) => reviewer.clone(),
                    (_, Some(first)) if first.chars().count() > SUMMARY_CHARS => {
                        let cut: String = first.chars().take(SUMMARY_CHARS).collect();
                        format!("{}…", cut.trim_end())
                    }
                    (_, Some(first)) => first.to_string(),
                };
                format!("{task} review {}  {detail}", name(state))
            }
        }
    }
}

/// A unit variant's serde name, so text lines and `--json` spell it the same.
fn name(value: impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

pub fn snapshot(state: &StateView) -> Vec<Snap> {
    state
        .tasks
        .iter()
        .chain(std::iter::once(&state.root))
        .map(|t| Snap {
            detail: t.detail,
            id: t.id.clone(),
            title: t.title.clone(),
            status: t.activity_status,
            workspace_status: t.workspace_status.clone(),
            steps: t
                .steps
                .iter()
                .map(|s| (s.id.clone(), s.title.clone(), s.status))
                .collect(),
            review: t.review.clone(),
            review_history: t.review_history.clone(),
            fix_round: t.review_fix.rounds,
            fix_limit: t.review_fix.limit,
            fix_sent_for: t.review_fix.sent_for.clone(),
        })
        .collect()
}

/// Changes from `before` to `after`. A task new in `after` reports only its
/// creation; a status change into starting or working only with `all`.
pub(crate) fn previous<'a, T>(
    before: &'a [T],
    next: &T,
    same: impl Fn(&T, &T) -> bool,
) -> Option<&'a T> {
    before.iter().find(|old| same(old, next))
}

pub fn changes(before: &[Snap], after: &[Snap], all: bool) -> Vec<Event> {
    let mut events = Vec::new();
    for next in after {
        let Some(prev) = previous(before, next, |old, next| old.id == next.id) else {
            events.push(Event::Created {
                task: next.id.clone(),
                title: next.title.clone(),
            });
            continue;
        };
        let task = || next.id.clone();
        if next.fix_round > 0 && next.fix_sent_for != prev.fix_sent_for {
            events.push(Event::ReviewFix {
                task: task(),
                round: next.fix_round,
                limit: next.fix_limit,
            });
        }
        for (id, title, status) in next.steps.iter().filter(|_| prev.detail && next.detail) {
            let old = prev.steps.iter().find(|(old, ..)| old == id).map(|s| s.2);
            if old.is_none() {
                events.push(Event::Step {
                    task: task(),
                    step: id.clone(),
                    change: StepChange::Added,
                    title: title.clone(),
                });
            }
            if old == Some(*status) || (old.is_none() && *status == StepStatus::Pending) {
                continue;
            }
            events.push(Event::Step {
                task: task(),
                step: id.clone(),
                change: match status {
                    StepStatus::Pending => StepChange::Reopened,
                    StepStatus::InProgress => StepChange::Started,
                    StepStatus::Done => StepChange::Done,
                },
                title: title.clone(),
            });
        }
        let mut seen = Vec::new();
        for review in next.review_history.iter().chain(next.review.iter()) {
            let key = (&review.reviewer, review.requested_at, review.state);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let verdict = review.state != ReviewState::Running;
            let known = prev
                .review_history
                .iter()
                .chain(prev.review.iter())
                .any(|old| {
                    old.reviewer == review.reviewer
                        && old.requested_at == review.requested_at
                        && old.state == review.state
                });
            if !known && (verdict && (prev.detail || !next.detail) || prev.detail && next.detail) {
                events.push(Event::Review {
                    task: task(),
                    state: review.state,
                    reviewer: review.reviewer.clone(),
                    summary: review.summary.clone(),
                });
            }
        }
        let status = &next.workspace_status;
        let previous = &prev.workspace_status;
        // A merge blocker appearing or changing is one merge line with its detail;
        // clearing it is too unless the phase moved on, which then says where.
        let waiting = status.merge.detail != previous.merge.detail
            && (!status.merge.detail.is_empty() || status.key == previous.key);
        if !waiting
            && (status.key != previous.key || status.name != previous.name)
            && (all || !matches!(status.key.as_str(), "starting" | "working"))
        {
            events.push(Event::Phase {
                task: task(),
                from: previous.key.clone(),
                phase: status.key.clone(),
                name: status.name.clone(),
            });
        } else if status.merge != previous.merge {
            events.push(Event::Merge {
                task: task(),
                merge: status.merge.clone(),
            });
        }
        if all && prev.status != next.status {
            events.push(Event::Status {
                task: task(),
                from: prev.status,
                status: next.status,
            });
        }
    }
    events
}

/// Polls until interrupted. An unreachable daemon is reported once and retried,
/// rediscovering it in case it restarted on another port; the next good poll
/// is diffed against the last good one.
pub async fn run(task: Option<String>, json: bool, all: bool, every: Duration) -> Result<()> {
    let mut last: Option<Vec<Snap>> = None;
    let mut client = None;
    let mut down = false;
    loop {
        let polled = match client.take().map_or_else(Client::discover, Ok) {
            Ok(c) => {
                let state = c.get::<StateView>("/api/state").await;
                client = state.is_ok().then_some(c);
                state
            }
            Err(e) => Err(e),
        };
        match polled {
            Ok(state) => {
                down = false;
                let now = snapshot(&state);
                if let Some(before) = &last {
                    let mut out = std::io::stdout().lock();
                    for event in changes(before, &now, all) {
                        if task.as_deref().is_some_and(|t| t != event.task()) {
                            continue;
                        }
                        let line = if json {
                            serde_json::to_string(&event)?
                        } else {
                            event.line()
                        };
                        // The reader went away (`| head`, a stopped monitor).
                        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                            return Ok(());
                        }
                    }
                }
                last = Some(now);
            }
            Err(e) if !down => {
                down = true;
                eprintln!("treadle: {e:#}; retrying");
            }
            Err(_) => {}
        }
        tokio::time::sleep(every).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_detail_transitions_do_not_invent_step_or_review_events() {
        let mut full = snap("t1", TaskStatus::Done);
        full.steps
            .push(("1".into(), "Saved work".into(), StepStatus::Done));
        full.review = Some(review(ReviewState::Passed, Some("Passed")));
        let mut summary = full.clone();
        summary.detail = false;
        summary.steps.clear();
        summary.review = None;
        assert!(changes(&[full.clone()], &[summary.clone()], false).is_empty());
        assert!(changes(&[summary], &[full], false).is_empty());
    }

    #[test]
    fn setup_transitions_are_reported_without_all() {
        for (status, label) in [
            (TaskStatus::SettingUp, "Setting up"),
            (TaskStatus::SetupFailed, "Setup failed"),
        ] {
            let changes = changes(
                &[snap("t1", TaskStatus::Draft)],
                &[snap("t1", status)],
                false,
            );
            assert_eq!(changes.len(), 1);
            assert_eq!(changes[0].line(), format!("t1 {label}"));
            assert_eq!(
                serde_json::to_value(&changes[0]).unwrap()["phase"],
                serde_json::to_value(status).unwrap()
            );
        }
    }

    fn snap(id: &str, status: TaskStatus) -> Snap {
        Snap {
            detail: true,
            id: id.into(),
            title: format!("Task {id}"),
            status,
            workspace_status: crate::workspace_status::WorkspaceStatus::new(status.as_str()),
            steps: vec![],
            review: None,
            review_history: Vec::new(),
            fix_round: 0,
            fix_limit: 0,
            fix_sent_for: None,
        }
    }

    #[test]
    fn watch_reports_human_review_phases_without_announcing_premature_completion() {
        let before = snap("t1", TaskStatus::Working);
        let mut waiting = snap("t1", TaskStatus::Done);
        waiting.workspace_status = crate::workspace_status::WorkspaceStatus::new("awaiting_you");
        let events = changes(&[before], &[waiting.clone()], false);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].line(), "t1 Awaiting your review");
        assert_eq!(
            serde_json::to_value(&events[0]).unwrap()["phase"],
            "awaiting_you"
        );
        let mut passed = waiting.clone();
        passed.workspace_status = crate::workspace_status::WorkspaceStatus::new("done");
        let events = changes(&[waiting], &[passed], false);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].line(), "t1 Done");
    }

    fn review(state: ReviewState, summary: Option<&str>) -> Review {
        Review {
            criteria: Vec::new(),
            visual: None,
            reviewer: "t9".into(),
            state,
            summary: summary.map(Into::into),
            at_steps: 1,
            requested_at: 10,
            finished_at: None,
            pin: Default::default(),
        }
    }

    #[test]
    fn a_new_task_reports_only_its_creation() {
        let mut task = snap("t1", TaskStatus::Working);
        task.steps = vec![("1".into(), "Work".into(), StepStatus::InProgress)];
        assert_eq!(
            changes(&[], &[task], false),
            vec![Event::Created {
                task: "t1".into(),
                title: "Task t1".into()
            }]
        );
    }

    #[test]
    fn becoming_busy_is_reported_only_with_all() {
        let before = [snap("t1", TaskStatus::Idle)];
        let after = [snap("t1", TaskStatus::Working)];
        assert!(changes(&before, &after, false).is_empty());
        assert_eq!(changes(&before, &after, true).len(), 2);
        let after = [snap("t1", TaskStatus::Waiting)];
        let events = changes(&before, &after, false);
        assert_eq!(events[0].line(), "t1 Needs you");
    }

    #[test]
    fn steps_report_added_started_done_and_reopened() {
        let mut before = snap("t1", TaskStatus::Working);
        before.steps = vec![
            ("1".into(), "One".into(), StepStatus::InProgress),
            ("2".into(), "Two".into(), StepStatus::Done),
        ];
        let mut after = before.clone();
        after.steps = vec![
            ("1".into(), "One".into(), StepStatus::Done),
            ("2".into(), "Two".into(), StepStatus::Pending),
            ("3".into(), "Three".into(), StepStatus::Pending),
            ("4".into(), "Four".into(), StepStatus::InProgress),
        ];
        let lines: Vec<_> = changes(&[before], &[after], false)
            .iter()
            .map(Event::line)
            .collect();
        assert_eq!(
            lines,
            [
                "t1 step 1 done  One",
                "t1 step 2 reopened  Two",
                "t1 step 3 added  Three",
                "t1 step 4 added  Four",
                "t1 step 4 started  Four",
            ]
        );
    }

    #[test]
    fn reviews_report_start_and_verdict_once() {
        let before = snap("t1", TaskStatus::Done);
        let mut running = before.clone();
        running.review = Some(review(ReviewState::Running, None));
        let mut verdict = before.clone();
        verdict.review = Some(review(ReviewState::Changes, Some("AC2 fails\nmore detail")));
        let started = changes(
            std::slice::from_ref(&before),
            std::slice::from_ref(&running),
            false,
        );
        assert_eq!(started[0].line(), "t1 review running  t9");
        let finished = changes(&[running], std::slice::from_ref(&verdict), false);
        assert_eq!(finished[0].line(), "t1 review changes  AC2 fails");
        assert!(changes(std::slice::from_ref(&verdict), &[verdict.clone()], false).is_empty());
    }

    #[test]
    fn verdicts_survive_compact_settlement_and_are_emitted_before_settled_once() {
        for state in [
            ReviewState::Passed,
            ReviewState::Changes,
            ReviewState::Failed,
        ] {
            let mut before = snap("t1", TaskStatus::Idle);
            before.workspace_status = crate::workspace_status::WorkspaceStatus::new("reviewing");
            before.review = Some(review(ReviewState::Running, None));
            let mut settled = before.clone();
            settled.detail = false;
            settled.status = TaskStatus::Done;
            settled.workspace_status = crate::workspace_status::WorkspaceStatus::new("settled");
            settled.review = None;
            settled.review_history = vec![review(state, Some("Final verdict"))];
            let events = changes(&[before], std::slice::from_ref(&settled), false);
            assert!(
                matches!(&events[..], [Event::Review { state: actual, .. }, Event::Phase { phase, .. }] if *actual == state && phase == "settled")
            );
            assert!(changes(std::slice::from_ref(&settled), &[settled.clone()], false).is_empty());
        }
    }

    #[test]
    fn every_round_between_polls_is_reported_once_before_landing() {
        let before = snap("t1", TaskStatus::Idle);
        let mut after = before.clone();
        after.workspace_status = crate::workspace_status::WorkspaceStatus::new("done");
        let mut changes_round = review(ReviewState::Changes, Some("Fix AC1"));
        changes_round.requested_at = 11;
        let mut pass_round = review(ReviewState::Passed, Some("All pass"));
        pass_round.requested_at = 12;
        after.review_history = vec![changes_round, pass_round.clone()];
        after.review = Some(pass_round);
        let events = changes(&[before], std::slice::from_ref(&after), false);
        assert!(matches!(
            &events[..],
            [
                Event::Review {
                    state: ReviewState::Changes,
                    ..
                },
                Event::Review {
                    state: ReviewState::Passed,
                    ..
                },
                Event::Phase { .. }
            ]
        ));
        assert!(changes(std::slice::from_ref(&after), &[after.clone()], false).is_empty());
    }

    #[test]
    fn json_lines_carry_task_kind_and_fields() {
        let event = Event::Status {
            task: "t1".into(),
            from: TaskStatus::Working,
            status: TaskStatus::Stuck,
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({"kind": "status", "task": "t1", "from": "working", "status": "stuck"})
        );
    }

    #[test]
    fn a_status_follows_the_step_that_caused_it() {
        let mut before = snap("t1", TaskStatus::Working);
        before.steps = vec![("1".into(), "Last".into(), StepStatus::InProgress)];
        let mut after = snap("t1", TaskStatus::Done);
        after.steps = vec![("1".into(), "Last".into(), StepStatus::Done)];
        let lines: Vec<_> = changes(&[before], &[after], false)
            .iter()
            .map(Event::line)
            .collect();
        assert_eq!(lines, ["t1 step 1 done  Last", "t1 Done"]);
    }

    #[test]
    fn long_review_summaries_are_cut_in_text_only() {
        let long = "word ".repeat(40);
        let event = Event::Review {
            task: "t1".into(),
            state: ReviewState::Passed,
            reviewer: "t9".into(),
            summary: Some(long.clone()),
        };
        let line = event.line();
        assert!(line.ends_with('…'));
        assert!(line.chars().count() < "t1 review passed  ".len() + SUMMARY_CHARS + 2);
        assert_eq!(serde_json::to_value(&event).unwrap()["summary"], long);
    }

    #[test]
    fn findings_events_are_once_per_reviewer_even_after_a_budget_reset() {
        let before = snap("t1", TaskStatus::Idle);
        let mut after = before.clone();
        after.fix_round = 1;
        after.fix_limit = 2;
        after.fix_sent_for = Some("r1".into());
        let events = changes(&[before], &[after.clone()], false);
        assert_eq!(
            events[0].line(),
            "t1 review findings sent to worker (round 1 of 2)"
        );
        assert_eq!(
            serde_json::to_value(&events[0]).unwrap()["kind"],
            "review_fix"
        );
        assert!(changes(&[after.clone()], &[after.clone()], false).is_empty());
        let mut reset = after.clone();
        reset.fix_sent_for = Some("r2".into());
        assert_eq!(changes(&[after], &[reset], false).len(), 1);
    }

    #[test]
    fn watch_uses_daemon_check_names_and_merge_intent_while_polling() {
        use crate::workspace_status::{MergeStatus, WorkspaceStatus};
        let before = snap("t1", TaskStatus::Working);
        let mut after = before.clone();
        after.workspace_status = WorkspaceStatus::new("checking");
        after.workspace_status.name = "Checking · cargo test (1 of 2) · 0m".into();
        let events = changes(&[before], &[after.clone()], false);
        assert_eq!(events[0].line(), "t1 Checking · cargo test (1 of 2) · 0m");
        let mut armed = after.clone();
        armed.workspace_status.merge = MergeStatus::new("armed", None);
        let events = changes(&[after], &[armed.clone()], false);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].line(), "t1 Merges when ready");
        assert!(changes(&[armed.clone()], &[armed], false).is_empty());
    }

    #[test]
    fn a_merge_blocker_prints_one_line_when_it_appears_changes_and_clears() {
        use crate::workspace_status::{
            Gate, MergeStatus, Overlays, WAITING, Work, WorkspaceStatus, display,
        };
        let queued = |blocker: Option<&str>| {
            let mut merge = MergeStatus::new("queued", Some(1));
            if let Some(blocker) = blocker {
                merge = merge.waiting(blocker);
            }
            let mut after = snap("t1", TaskStatus::Idle);
            after.workspace_status =
                display(Gate::Queued, &Work::default(), &Overlays::default(), &merge);
            after
        };
        let clear = queued(None);
        let dirty = queued(Some("Default has uncommitted changes: a.txt"));
        let more = queued(Some("Default has uncommitted changes: a.txt, b.txt"));
        assert_eq!(dirty.workspace_status.name, WAITING);
        assert_eq!(
            dirty.workspace_status.primary_description(),
            "Waiting: Default has uncommitted changes: a.txt"
        );
        assert_eq!(dirty.workspace_status.short_name(), WAITING);
        assert_eq!(clear.workspace_status.short_name(), "Queued");
        let lines = |from: &Snap, to: &Snap| -> Vec<String> {
            changes(std::slice::from_ref(from), std::slice::from_ref(to), false)
                .iter()
                .map(Event::line)
                .collect()
        };
        assert_eq!(
            lines(&clear, &dirty),
            ["t1 Waiting: Default has uncommitted changes: a.txt"]
        );
        assert!(lines(&dirty, &dirty).is_empty());
        assert_eq!(
            lines(&dirty, &more),
            ["t1 Waiting: Default has uncommitted changes: a.txt, b.txt"]
        );
        assert_eq!(lines(&more, &clear), ["t1 Queued #1"]);
        let mut settled = snap("t1", TaskStatus::Idle);
        settled.workspace_status = WorkspaceStatus::new("settled");
        settled.workspace_status.merge = MergeStatus::default();
        assert_eq!(lines(&more, &settled), ["t1 Settled"]);
        let mut idle = snap("t1", TaskStatus::Idle);
        idle.workspace_status = WorkspaceStatus::new("ready");
        assert_eq!(
            lines(&idle, &dirty),
            ["t1 Waiting: Default has uncommitted changes: a.txt"]
        );
    }
}
