use super::*;

fn task(id: &str, status: &str) -> TaskInfo {
    TaskInfo {
        id: id.into(),
        title: id.into(),
        status: status.into(),
        workspace_status: crate::workspace_status::WorkspaceStatus::new(status),
        ..Default::default()
    }
}

#[test]
fn visible_edges_advance_without_replaying_when_the_user_looks_away() {
    let config = Notify {
        done: true,
        ..Default::default()
    };
    for status in ["waiting", "stuck", "done", "awaiting_you"] {
        let mut notifications = Notifications::default();
        let mut task = task("t1", "working");
        notifications.observe_in_view([&task].into_iter(), &config, false, Some("t1"));
        task.status = status.into();
        task.phase = status.into();
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new(status);
        assert!(
            notifications
                .observe_in_view([&task].into_iter(), &config, false, Some("t1"))
                .is_empty(),
            "{status}"
        );
        assert!(
            notifications
                .observe_in_view([&task].into_iter(), &config, false, None)
                .is_empty(),
            "{status}"
        );
    }
}

#[test]
fn selected_workspace_suppresses_its_agents_but_not_other_workspaces() {
    let mut notifications = Notifications::default();
    let mut visible = task("t1", "working");
    visible.workspace = Some("root".into());
    let mut other = task("t2", "working");
    notifications.observe_in_view(
        [&visible, &other].into_iter(),
        &Notify::default(),
        false,
        Some("root"),
    );
    visible.status = "waiting".into();
    other.status = "waiting".into();
    visible.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
    other.workspace_status = crate::workspace_status::WorkspaceStatus::new("waiting");
    let messages = notifications.observe_in_view(
        [&visible, &other].into_iter(),
        &Notify::default(),
        false,
        Some("root"),
    );
    assert_eq!(
        messages
            .iter()
            .map(|message| message.task_id.as_str())
            .collect::<Vec<_>>(),
        ["t2"]
    );
}

#[test]
fn visible_merge_and_review_edges_are_consumed() {
    let mut notifications = Notifications::default();
    let mut task = task("t1", "working");
    let config = Notify {
        done: true,
        ..Default::default()
    };
    notifications.observe_in_view([&task].into_iter(), &config, true, None);
    task.status = "done".into();
    task.review = Some(crate::daemon::Review {
        reviewer: "reviewer".into(),
        state: crate::daemon::ReviewState::Passed,
        requested_at: 1,
        visual: None,
        summary: None,
        at_steps: 0,
        finished_at: Some(2),
        pin: Default::default(),
    });
    task.merge = Some(crate::daemon::MergeRecord {
        held: true,
        attempt: 1,
        ..Default::default()
    });
    task.workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
    assert!(
        notifications
            .observe_in_view([&task].into_iter(), &config, true, Some("t1"))
            .is_empty()
    );
    assert!(
        notifications
            .observe_in_view([&task].into_iter(), &config, true, None)
            .is_empty()
    );
}

#[test]
fn attention_is_the_immediate_tier_and_results_are_updates() {
    let mut task = task("t1", "working");
    for status in ["waiting", "stuck"] {
        task.activity_status = Some(status.into());
        task.workspace_status = crate::workspace_status::WorkspaceStatus::new(status);
        assert_eq!(decision(&task, false).unwrap().tier(), Tier::Blocked);
    }
    task.activity_status = None;
    task.phase = "awaiting_you".into();
    task.workspace_status = crate::workspace_status::WorkspaceStatus::new("awaiting_you");
    assert_eq!(decision(&task, false).unwrap().tier(), Tier::Blocked);
    task.phase.clear();
    task.status = "done".into();
    task.workspace_status = crate::workspace_status::WorkspaceStatus::new("done");
    assert_eq!(decision(&task, false).unwrap().tier(), Tier::Update);
}
