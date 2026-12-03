use super::*;
use crate::short_text::{Limit, clip};
use crate::workspace_status::{DEFINITIONS, WorkspaceStatus};
use core::prelude::v1::test;

fn assert_short(text: &str) {
    assert!(text.split_whitespace().count() <= 4, "{text}");
    assert!(!text.contains(['·', '\n', '\r']), "{text}");
    assert!(text.chars().count() <= Limit::Tooltip.chars(), "{text}");
}

#[test]
fn agent_rows_and_tabs_describe_their_task_name_profile_and_own_status() {
    let owner = crate::daemon::TaskInfo {
        id: "owner".into(),
        label: Some("settled-spec-read".into()),
        profile: Some("codex".into()),
        agent: Some("codex".into()),
        status: "working".into(),
        has_terminal: true,
        ..Default::default()
    };
    let member = crate::daemon::TaskInfo {
        id: "member".into(),
        workspace: Some(owner.id.clone()),
        label: None,
        spec_file: Some("docs/tasks/report-spec-page.md".into()),
        ..owner.clone()
    };
    let reviewer = crate::daemon::TaskInfo {
        id: "reviewer".into(),
        workspace: Some(owner.id.clone()),
        review_of: Some(owner.id.clone()),
        profile: Some("claude-review".into()),
        agent: Some("claude".into()),
        ..owner.clone()
    };
    let state = test_support::state(vec![], vec![owner, member, reviewer]);
    let members = crate::workspaces::agents(&state, "owner");
    let mut tabs = crate::workspace_tabs::WorkspaceTabs::default();
    tabs.sync_agents(&members);
    for (task, name, description) in members
        .iter()
        .zip([
            ("codex", "codex · codex · Working"),
            ("report-spec-page", "report-spec-page · codex · Working"),
            ("Review", "Review · claude-review · Working"),
        ])
        .map(|(task, (name, description))| (*task, name, description))
    {
        let label = crate::workspaces::numbered_agent_label(task, &members);
        assert_eq!(label, name);
        assert_eq!(tabs.get(&task.id).unwrap().title, name);
        assert_eq!(crate::workspaces::phase_hint(&state, task), description);
        assert_eq!(
            crate::workspaces::agent_description_as(task, &label),
            description
        );
        assert!(!description.contains(['\n', '\r']));
        assert!(description.chars().count() <= Limit::Tooltip.chars());
    }
}

#[test]
fn tooltips_say_one_short_thing() {
    let mut task = test_support::task("t438", "");
    for definition in DEFINITIONS {
        let mut status = WorkspaceStatus::new(definition.key);
        status.name = "Queued #3 · cargo test · 4m".into();
        status.detail = "Raw daemon detail /repo/file.rs".into();
        assert_short(status.short_name());
        status.check_slot_wait = true;
        assert_short(status.short_name());
        task.workspace_status = status;
        assert_short(&crate::workspaces::agent_hint(&task));
    }
    for state in ["running", "passed", "changes", "failed", "not started yet"] {
        assert_short(
            &spec_tree::TaskReview {
                reviewer: None,
                state,
                summary: Some("Long daemon review detail · /repo/file.rs"),
            }
            .hint(),
        );
    }
    let history = crate::workspaces::ActivityHistory::default();
    for status in ["working", "waiting", "idle"] {
        task.status = status.into();
        task.workspace_status = WorkspaceStatus::new(status);
        let state = test_support::state(vec![], vec![task.clone()]);
        assert_short(&history.project_hint(&state, 0));
    }
    for status in ["working", "waiting", "passed", "idle", "failed"] {
        assert_short(workspace_ui::check_hint(status));
    }
    for enabled in [false, true] {
        assert_short(window_chrome::settings_control(enabled).1);
    }
    for label in crate::settings::tooltip_examples() {
        assert_short(&label);
    }
    for label in crate::workspace_report::tooltip_examples() {
        assert_short(label);
    }
    for label in ["Settings", "New workspace", "Open project…"] {
        assert_short(action_hint(label));
    }
    for count in [0, 1, 99] {
        for needs in [false, true] {
            assert_short(files_panel::merge_tab_hint(count, needs));
        }
    }
    assert_short(&port_chips::open_label(3000));
    task.workspace_status.context = vec![serde_json::from_value(serde_json::json!({
        "peer": "t2", "conflict": true, "text": "Peer", "summary": "Summary", "full": "Full", "detail": "Detail", "colour": "amber", "wait": null
    })).unwrap()];
    assert_short(&commands::overlap_tooltip(&task).unwrap());
    for path in ["/repo/src/sidebar.rs", "docs/plan.md", "a/b/文件.rs"] {
        let name = file_tooltip(path);
        assert!(!name.contains('/'));
        assert_short(&name);
    }
    task.label = None;
    task.branch = None;
    task.title = "The task title\nwith detail".into();
    assert_eq!(spec_tree::spec_task_tooltip(&task), "The task title (t438)");
    task.label = Some("Tooltips".into());
    task.title = "Long title ".repeat(20);
    assert_eq!(workspace_tooltip(&task, Activity::Quiet), "Tooltips (t438)");
    let tooltip = spec_tree::spec_task_tooltip(&task);
    assert_eq!(
        tooltip,
        format!("Tooltips (t438): {}", clip(&task.title, Limit::Tooltip))
    );
    assert!(!tooltip.contains('\n'));

    fn scan(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path)
                    .unwrap()
                    .split_whitespace()
                    .collect::<String>();
                for prefix in [".tooltip(", "managed_tooltip("] {
                    assert!(
                        !source.contains(&format!("{prefix}{}", "format!(")),
                        "Build dynamic tooltip text in a tested helper: {}",
                        path.display()
                    );
                }
            }
        }
    }
    scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}
