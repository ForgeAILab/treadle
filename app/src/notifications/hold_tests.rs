use super::*;
use activity::Activity;

struct Harness {
    notifications: Notifications,
    tasks: Vec<TaskInfo>,
    activity: Activity,
    now: Instant,
    config: Notify,
    review: bool,
}

impl Harness {
    fn new(count: usize) -> Self {
        let now = Instant::now();
        let mut harness = Self {
            notifications: Notifications::default(),
            tasks: (0..count)
                .map(|index| TaskInfo {
                    id: format!("t{index}"),
                    title: format!("Build {index}"),
                    status: "working".into(),
                    workspace_status: crate::workspace_status::WorkspaceStatus::new("working"),
                    ..Default::default()
                })
                .collect(),
            activity: Activity {
                foreground: true,
                selected: Some((
                    crate::daemon::Endpoint::parse("http://127.0.0.1:9").unwrap(),
                    "root".into(),
                )),
                last_typed: Some(now),
                ..Default::default()
            },
            now,
            config: Notify {
                done: true,
                ..Default::default()
            },
            review: false,
        };
        assert!(harness.observe().is_empty());
        harness
    }

    fn observe(&mut self) -> Vec<Notification> {
        self.notifications.observe_at(
            self.tasks.iter(),
            &self.config,
            self.review,
            &self.activity,
            self.now,
        )
    }

    fn advance(&mut self, seconds: u64) {
        self.now += Duration::from_secs(seconds);
    }
    fn type_now(&mut self) {
        self.activity.last_typed = Some(self.now);
    }
    fn finish(&mut self) {
        for task in &mut self.tasks {
            task.status = "done".into();
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new("ready");
        }
        assert!(self.observe().is_empty());
    }
}

#[test]
fn quiet_releases_at_ten_seconds_after_the_last_terminal_input() {
    let mut h = Harness::new(1);
    h.finish();
    h.advance(9);
    h.type_now();
    assert!(h.observe().is_empty());
    h.advance(9);
    assert!(h.observe().is_empty());
    assert_eq!(
        h.notifications.deadline(&h.activity),
        Some(h.now + Duration::from_secs(1))
    );
    h.advance(1);
    assert_eq!(h.observe().len(), 1);
    assert!(h.observe().is_empty());
    assert!(h.notifications.deadline(&h.activity).is_none());
}

#[test]
fn workspace_and_project_switches_release_while_typing() {
    for project_switch in [false, true] {
        let mut h = Harness::new(1);
        h.finish();
        h.advance(1);
        if project_switch {
            h.activity.selected.as_mut().unwrap().0 =
                crate::daemon::Endpoint::parse("http://127.0.0.1:10").unwrap();
        } else {
            h.activity.selected.as_mut().unwrap().1 = "another".into();
        }
        assert_eq!(h.observe().len(), 1);
        assert!(h.observe().is_empty());
    }
}

#[test]
fn backgrounding_releases_without_another_task_edge() {
    let mut h = Harness::new(1);
    h.finish();
    h.activity.foreground = false;
    assert_eq!(h.observe().len(), 1);
    assert!(h.observe().is_empty());
}

#[test]
fn continuous_typing_cannot_move_the_first_held_items_ninety_second_cap() {
    let mut h = Harness::new(2);
    h.tasks[1].status = "working".into();
    h.tasks[0].status = "done".into();
    assert!(h.observe().is_empty());
    for seconds in [9, 9, 9, 9, 9, 9, 9, 9, 9, 8] {
        h.advance(seconds);
        h.type_now();
        assert!(h.observe().is_empty());
    }
    h.tasks[1].status = "done".into();
    assert!(h.observe().is_empty());
    assert_eq!(
        h.notifications.deadline(&h.activity),
        Some(h.now + Duration::from_secs(1))
    );
    h.advance(1);
    h.type_now();
    assert_eq!(h.observe().len(), 2);
    assert!(h.observe().is_empty());
}

#[test]
fn attention_and_new_reply_prompts_are_immediate_while_updates_remain_held() {
    for status in ["waiting", "stuck", "awaiting_you"] {
        let mut h = Harness::new(2);
        h.tasks[0].status = "done".into();
        assert!(h.observe().is_empty());
        h.tasks[1].status = status.into();
        h.tasks[1].phase = status.into();
        h.tasks[1].workspace_status = crate::workspace_status::WorkspaceStatus::new(status);
        assert_eq!(h.observe()[0].task_id, "t1");
        assert_eq!(h.notifications.held.len(), 1);
    }
    let mut h = Harness::new(1);
    h.tasks[0].status = "waiting".into();
    h.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
    for prompt in ["Which branch?", "Which profile?"] {
        h.tasks[0].workspace_status.needs = Some(crate::workspace_status::Need::Reply {
            prompt: prompt.into(),
        });
        assert_eq!(h.observe().len(), 1);
        assert!(h.observe().is_empty());
    }
}

#[test]
fn selecting_a_held_tasks_workspace_drops_it_before_releasing_the_others() {
    let mut h = Harness::new(2);
    h.tasks[0].workspace = Some("workspace".into());
    h.finish();
    h.activity.in_view = Some("workspace".into());
    h.activity.selected.as_mut().unwrap().1 = "workspace".into();
    let messages = h.observe();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].task_id, "t1");
    h.activity.in_view = None;
    h.advance(10);
    assert!(h.observe().is_empty());
}

#[test]
fn changed_and_removed_edges_are_dropped_and_only_the_latest_update_is_sent() {
    let mut h = Harness::new(3);
    h.finish();
    h.tasks[0].status = "working".into();
    h.tasks.pop();
    h.tasks[1].merge = Some(crate::daemon::MergeRecord {
        held: true,
        attempt: 1,
        ..Default::default()
    });
    h.tasks[1].workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
    assert!(h.observe().is_empty());
    h.advance(10);
    let messages = h.observe();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].task_id, "t1");
    assert_eq!(messages[0].body, super::notification_body(&h.tasks[1]));
}

#[test]
fn one_or_two_held_updates_are_individual_and_three_or_more_collapse_to_the_first_target() {
    for count in 1..=4 {
        let mut h = Harness::new(count);
        h.finish();
        h.advance(10);
        let messages = h.observe();
        assert_eq!(messages.len(), if count < 3 { count } else { 1 });
        assert_eq!(messages[0].task_id, "t0");
        if count >= 3 {
            assert_eq!(messages[0].task_title, format!("{count} updates"));
            let full = h
                .tasks
                .iter()
                .map(|task| format!("{} {}", task.title, super::notification_body(task)))
                .collect::<Vec<_>>()
                .join(" · ");
            assert_eq!(
                messages[0].body,
                crate::short_text::clip(&full, crate::short_text::Limit::Notification)
            );
            assert!(messages[0].body.chars().count() <= 120);
            let qualified = qualify("Project", "/repo", messages);
            assert_eq!(
                target(&qualified[0].task_id),
                Some(("/repo".into(), "t0".into()))
            );
        }
        assert!(h.observe().is_empty());
    }
}

#[test]
fn disabling_holds_flushes_existing_items_and_sends_new_updates_individually() {
    let mut h = Harness::new(3);
    h.finish();
    h.config.hold = false;
    assert_eq!(h.observe().len(), 1);
    let mut h = Harness::new(3);
    h.config.hold = false;
    for task in &mut h.tasks {
        task.status = "done".into();
    }
    assert_eq!(h.observe().len(), 3);
}

#[test]
fn without_foreground_terminal_typing_updates_are_immediate() {
    for last_typed in [None, Some(Instant::now() - QUIET)] {
        let mut h = Harness::new(1);
        h.activity.last_typed = last_typed;
        h.tasks[0].status = "done".into();
        assert_eq!(h.observe().len(), 1);
    }
}

#[test]
fn review_results_and_failed_merges_are_updates_even_with_finished_notifications_off() {
    for state in [
        crate::daemon::ReviewState::Passed,
        crate::daemon::ReviewState::Changes,
        crate::daemon::ReviewState::Failed,
    ] {
        let mut h = Harness::new(1);
        h.review = true;
        h.tasks[0].review = Some(crate::daemon::Review {
            visual: None,
            reviewer: "reviewer".into(),
            state,
            summary: None,
            at_steps: 0,
            requested_at: 1,
            finished_at: Some(2),
            pin: Default::default(),
        });
        assert!(h.observe().is_empty());
        h.advance(10);
        assert_eq!(h.observe().len(), 1);
    }
    let mut h = Harness::new(1);
    h.config.done = false;
    h.tasks[0].merge = Some(crate::daemon::MergeRecord {
        automatic: true,
        auto_stopped: true,
        error: Some("Checks failed".into()),
        attempt: 1,
        ..Default::default()
    });
    assert!(h.observe().is_empty());
    h.advance(10);
    assert_eq!(h.observe().len(), 1);
}

#[test]
fn replacing_a_held_edge_preserves_the_original_cap() {
    let mut h = Harness::new(1);
    h.finish();
    let first = h.now;
    h.advance(80);
    h.type_now();
    h.tasks[0].merge = Some(crate::daemon::MergeRecord {
        held: true,
        attempt: 1,
        ..Default::default()
    });
    h.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
    assert!(h.observe().is_empty());
    assert_eq!(h.notifications.held_since, Some(first));
    h.advance(9);
    h.type_now();
    assert!(h.observe().is_empty());
    h.advance(1);
    assert_eq!(h.observe().len(), 1);
}

#[test]
fn stale_merge_attempts_and_review_rounds_are_dropped_before_release() {
    let mut h = Harness::new(1);
    h.config.done = false;
    h.tasks[0].merge = Some(crate::daemon::MergeRecord {
        held: true,
        attempt: 1,
        ..Default::default()
    });
    h.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
    assert!(h.observe().is_empty());
    h.tasks[0].merge = None;
    h.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
    h.advance(10);
    assert!(h.observe().is_empty());

    let mut h = Harness::new(1);
    h.review = true;
    h.tasks[0].review = Some(crate::daemon::Review {
        visual: None,
        reviewer: "reviewer".into(),
        state: crate::daemon::ReviewState::Passed,
        summary: None,
        at_steps: 0,
        requested_at: 1,
        finished_at: Some(2),
        pin: Default::default(),
    });
    assert!(h.observe().is_empty());
    h.tasks[0].review.as_mut().unwrap().state = crate::daemon::ReviewState::Running;
    h.advance(10);
    assert!(h.observe().is_empty());
}

#[test]
fn an_urgent_edge_replaces_the_tasks_held_completion_immediately() {
    let mut h = Harness::new(1);
    h.finish();
    h.tasks[0].status = "waiting".into();
    h.tasks[0].workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
    let messages = h.observe();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].body, super::notification_body(&h.tasks[0]));
    assert!(h.notifications.held.is_empty());
    h.advance(10);
    assert!(h.observe().is_empty());
}

#[test]
fn disabling_holds_keeps_in_view_suppression_and_consumes_the_edge() {
    let mut h = Harness::new(1);
    h.config.hold = false;
    h.activity.in_view = Some("t0".into());
    h.finish();
    h.activity.in_view = None;
    assert!(h.observe().is_empty());
}
