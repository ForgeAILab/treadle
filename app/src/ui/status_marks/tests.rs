use super::{
    contract::{self, Dot, Image, Ink, Row, Rule},
    icon_facts,
};
use crate::{
    daemon::{self, Endpoint, Module, State, TaskInfo},
    theme::*,
    ui::{self, Project},
    workspace_status::{AgentStatus, MergeStatus, WorkspaceStatus},
    workspace_tabs::{Tab, WorkspaceTabs},
    workspaces,
};
use core::prelude::v1::test;
use gpui_cn::Icon;
use gpui_kit::{
    base::Root,
    test::{TestSupportExt as _, TestWindowExt as _},
    *,
};

#[test]
fn plan_tab_and_sidebar_share_the_documented_mark() {
    let mut icon = super::plan_icon();
    let facts = icon_facts(&mut icon);
    assert!(facts.contains("list-checks"));
}

#[gpui_kit::test]
fn check_wait_marks_open_details_and_yield_to_conflicts(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::unix("/tmp/treadle-check-wait-marks.sock");
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
    });
    let mut project = None;
    let window = cx.open_window(size(px(420.), px(240.)), |window, cx| {
        let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
        view.update(cx, |view, _| {
            let rule = *contract::MARKS
                .iter()
                .find(|rule| {
                    rule.rows.contains(&Row::Workspace) && rule.states.contains(&"check_waiting")
                })
                .unwrap();
            configure(
                view,
                rule,
                Row::Workspace,
                "check_waiting",
                "codex",
                "idle",
                None,
            );
            let mut guest = view
                .state
                .as_ref()
                .unwrap()
                .workspace("actor")
                .unwrap()
                .clone();
            guest.id = "guest".into();
            guest.workspace = Some("actor".into());
            view.state.as_mut().unwrap().tasks.push(guest);
            view.regroup_workspaces();
        });
        project = Some(view.clone());
        let host = cx.new(|cx| {
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            Harness {
                project: view,
                kind: Row::Project,
                owner: "actor".into(),
                tab: None,
                surface: Surface::Row,
            }
        });
        Root::new(host, window, cx)
    });
    let project = project.unwrap();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("project-check-wait").label(),
            Some("Waiting for check")
        );
        assert_eq!(
            window.find("workspace-check-wait-actor").label(),
            Some("Waiting for check")
        );
        assert!(
            window
                .within("workspace-agent-actor")
                .try_find("workspace-check-wait-actor")
                .is_none()
        );
        assert_eq!(
            ui::TooltipText::Status(project.downgrade(), "actor".into()).current(cx),
            "Idle"
        );
        assert_eq!(
            ui::TooltipText::Workspace(project.downgrade(), "actor".into()).current(cx),
            "contract (actor)"
        );
        assert!(
            !ui::TooltipText::Project(project.downgrade())
                .current(cx)
                .contains('\n')
        );
        window.click("workspace-check-wait-actor", cx);
        let view = project.read(cx);
        assert_eq!(view.selected, "actor");
        assert_eq!(view.tabs["actor"].selected.as_deref(), Some("report:actor"));
    })
    .unwrap();
    project.update(cx, |view, cx| {
        let task = view.state.as_mut().unwrap().workspace_mut("actor").unwrap();
        task.shells.push(daemon::ShellInfo {
            id: "actor.check".into(),
            task: "actor".into(),
            check: Some(daemon::CheckShell { passed: None }),
            ..Default::default()
        });
        view.tabs.get_mut("actor").unwrap().sync_agents(&[task]);
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("project-check-wait", cx);
        assert_eq!(
            project.read(cx).tabs["actor"].selected.as_deref(),
            Some("actor.check")
        );
    })
    .unwrap();
    project.update(cx, |view, cx| {
        view.state
            .as_mut()
            .unwrap()
            .workspace_mut("actor")
            .unwrap()
            .workspace_status
            .context = workspaces::collision_test_status().context;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("workspace-check-wait-actor").is_none());
        assert_eq!(
            window.find("workspace-overlap-actor").label(),
            Some("Merge conflict")
        );
        assert!(window.try_find("project-check-wait").is_some());
    })
    .unwrap();
    project.update(cx, |view, cx| {
        let task = view.state.as_mut().unwrap().workspace_mut("actor").unwrap();
        task.workspace_status = WorkspaceStatus::new("checking");
        task.label = Some("Renamed check workspace".into());
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("workspace-check-wait-actor").is_none());
        assert!(
            window.try_find("project-check-wait").is_none(),
            "a guest's duplicate slot fact must not keep the project clock"
        );
        assert_eq!(
            ui::TooltipText::Workspace(project.downgrade(), "actor".into()).current(cx),
            "Renamed check workspace (actor)"
        );
    })
    .unwrap();
    project.update(cx, |view, cx| {
        view.state
            .as_mut()
            .unwrap()
            .root
            .workspace_status
            .check_slot_wait = true;
        cx.notify();
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("workspace-check-wait-root").is_some());
        window.click("project-check-wait", cx);
        assert_eq!(project.read(cx).selected, "root");
        assert_eq!(
            project.read(cx).tabs["root"].selected.as_deref(),
            Some("report:root")
        );
    })
    .unwrap();
}

#[derive(Clone, Copy, Debug)]
enum Surface {
    Row,
    Home,
    Title,
    ActiveTab,
    InactiveTab,
    ReportChip,
}

struct Harness {
    project: Entity<Project>,
    kind: Row,
    owner: String,
    tab: Option<Tab>,
    surface: Surface,
}

impl Render for Harness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.project.update(cx, |view, cx| {
            let owner = view
                .state
                .as_ref()
                .unwrap()
                .workspace(&self.owner)
                .unwrap()
                .clone();
            let content = match self.surface {
                Surface::Home => ui::project_window::home::focused::workspace_line(
                    view.state.as_ref().unwrap(),
                    &owner,
                    workspaces::Activity::Quiet,
                    "Workspace".into(),
                    true,
                )
                .0
                .id("home-line")
                .test_support()
                .into_any_element(),
                Surface::Title => view.title_bar(cx).into_any_element(),
                Surface::ReportChip => {
                    let members = workspaces::agents(view.state.as_ref().unwrap(), &self.owner);
                    let chip = match self.kind {
                        Row::Agent | Row::Reviewer => {
                            let task = members
                                .iter()
                                .find(|task| task.id == self.tab.as_ref().unwrap().id)
                                .unwrap();
                            crate::workspace_report::status_chip::agent(task)
                        }
                        _ => crate::workspace_report::status_chip::workspace(
                            &owner,
                            &members,
                            &owner.workspace_status.name,
                        ),
                    };
                    chip.id("report-chip").test_support().into_any_element()
                }
                Surface::ActiveTab | Surface::InactiveTab => {
                    let tab = self.tab.clone().unwrap();
                    let selected =
                        matches!(self.surface, Surface::ActiveTab).then_some(tab.id.clone());
                    view.workspace_tab(0, 1, tab, selected.as_deref(), cx)
                }
                Surface::Row => match self.kind {
                    Row::Project => view.project_tree(window, cx).into_any_element(),
                    Row::Default | Row::Workspace | Row::Agent | Row::Reviewer => {
                        view.workspace_row(&owner, window, cx)
                    }
                    Row::Overlap => view.overlap_mark(&owner, window, cx).unwrap_or_else(|| {
                        div()
                            .id("workspace-overlap-mark-actor")
                            .test_support()
                            .size(px(ICON))
                            .into_any_element()
                    }),
                    Row::Shell | Row::Run | Row::Check => {
                        view.contract_shell_row(&owner, self.tab.as_ref().unwrap(), cx)
                    }
                    Row::SpecTask => view.contract_spec_row(false, true, window, cx),
                    Row::SpecModule | Row::SpecArchitecture | Row::SpecGoal => {
                        view.contract_spec_row(false, false, window, cx)
                    }
                    Row::SpecReview => view.contract_spec_row(true, false, window, cx),
                    Row::MergeTab => view.inspector_tabs(cx).into_any_element(),
                    Row::CenterTab | Row::ReportChip => unreachable!(),
                },
            };
            div()
                .id("contract-case")
                .test_support()
                .w(px(if matches!(self.surface, Surface::Title) {
                    1240.
                } else {
                    400.
                }))
                .h(px(160.))
                .bg(rgb(PANEL))
                .child(content)
        })
    }
}

fn own_entry(id: &str, agent: &str, state: &str) -> AgentStatus {
    let mut status = WorkspaceStatus::new(if state == "paused" {
        "hibernated"
    } else {
        state
    });
    if state == "paused" {
        status.name = "Paused".into();
    }
    AgentStatus {
        task: id.into(),
        who: agent.into(),
        now: status.name.clone(),
        needs: status.needs.clone(),
        colour: status.colour,
        status,
    }
}

fn configure(
    view: &mut Project,
    rule: Rule,
    kind: Row,
    state: &str,
    agent: &str,
    parent: &str,
    tag: Option<&str>,
) -> (String, Option<Tab>, String) {
    let id = if kind == Row::Default {
        "root"
    } else {
        "actor"
    };
    let raw = if matches!(kind, Row::Workspace | Row::Default) {
        "idle"
    } else if matches!(rule.dot, Dot::Badge(Ink::Green)) {
        "working"
    } else {
        "idle"
    };
    let key = match state {
        "settled_unmerged" | "settled_merged" => "settled",
        "quiet" | "reconnecting" | "disconnected" | "check_waiting" => "idle",
        "paused" => "hibernated",
        "conflicting_overlap"
        | "resolving_overlap"
        | "clean_overlap"
        | "pending_overlap"
        | "unavailable_overlap"
        | "ignored_overlap" => "working",
        other => other,
    };
    let mut actor = TaskInfo {
        id: id.into(),
        title: "Contract actor".into(),
        module: "m".into(),
        agent: Some(agent.into()),
        status: raw.into(),
        activity_status: Some(raw.into()),
        has_terminal: true,
        worktree: Some("/fixture".into()),
        branch: Some("treadle/contract".into()),
        workspace_status: WorkspaceStatus::new(key),
        progress: daemon::Progress { done: 0, total: 1 },
        steps: vec![daemon::Step {
            id: "1".into(),
            title: "Work".into(),
            status: "pending".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    actor.workspace_status.source_task = Some(id.into());
    actor.workspace_status.check_slot_wait = state == "check_waiting";
    if kind == Row::Overlap {
        actor.workspace_status.context = vec![serde_json::from_value(serde_json::json!({
            "text":"Overlaps t319 in views.rs:205", "summary":"", "full":"", "detail":"",
            "colour":"amber", "peer":"t319", "conflict":matches!(state, "conflicting_overlap" | "resolving_overlap" | "ignored_overlap"),
            "resolve_pending":state == "resolving_overlap",
            "ignored":state == "ignored_overlap", "paths":["views.rs"], "location":"views.rs:205"
        })).unwrap()];
    }
    actor.workspace_status.agents = vec![own_entry(id, agent, raw)];
    actor.settled = key == "settled";
    if state == "settled_merged" {
        actor.workspace_status.merge = MergeStatus::new("merged", None);
    }
    let mut root = TaskInfo {
        id: "root".into(),
        ..Default::default()
    };
    let mut members = Vec::new();
    let mut target = id.to_string();
    let mut tab = None;
    let scope;
    view.tree_activity = workspaces::ActivityHistory::default();
    view.connection = match state {
        "disconnected" => crate::workbench::Connection::Stopped,
        "reconnecting" => crate::workbench::Connection::Reconnecting,
        _ => crate::workbench::Connection::Connected,
    };
    match kind {
        Row::Agent | Row::Reviewer => {
            target = if kind == Row::Reviewer {
                "reviewer"
            } else {
                id
            }
            .into();
            let entry = own_entry(&target, agent, state);
            actor.workspace_status = WorkspaceStatus::new(parent);
            actor.workspace_status.check_slot_wait = parent == "check_waiting";
            actor.workspace_status.source_task = Some(id.into());
            actor.workspace_status.agents = vec![entry.clone()];
            actor.status = if state == "checking" { "working" } else { key }.into();
            actor.activity_status = Some(actor.status.clone());
            actor.paused = state == "paused";
            if kind == Row::Reviewer {
                actor.agent = None;
                actor.has_terminal = false;
                actor.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"reviewer","state":"passed","at_steps":1,"requested_at":1})).unwrap());
                let mut reviewer = actor.clone();
                reviewer.id = target.clone();
                reviewer.agent = Some(agent.into());
                reviewer.has_terminal = true;
                reviewer.workspace = Some(id.into());
                reviewer.review_of = Some(id.into());
                reviewer.review = None;
                reviewer.workspace_status.agents = vec![entry];
                members.push(reviewer);
            }
            scope = format!("workspace-agent-{target}");
        }
        Row::Shell | Row::Run | Row::Check => {
            actor.has_terminal = false;
            actor.workspace_status.check_slot_wait = state == "waiting";
            actor.shells.push(daemon::ShellInfo {
                id: "actor.1".into(),
                task: id.into(),
                title: "Contract terminal".into(),
                running: state == "working",
                is_run: kind == Row::Run,
                check: (kind == Row::Check).then(|| daemon::CheckShell {
                    passed: match state {
                        "passed" => Some(true),
                        "failed" => Some(false),
                        "waiting" => Some(true),
                        _ => None,
                    },
                }),
                ..Default::default()
            });
            scope = "workspace-shell-actor.1".into();
        }
        Row::SpecModule | Row::SpecArchitecture | Row::SpecGoal => {
            let activity = if state == "quiet" { "idle" } else { state };
            actor.workspace_status = WorkspaceStatus::new(activity);
            scope = "plan-spec-m".into();
        }
        Row::SpecTask => {
            scope = "plan-task-actor".into();
        }
        Row::SpecReview => {
            if state == "pending" {
                let reviewer = TaskInfo {
                    id: "reviewer".into(),
                    workspace: Some(id.into()),
                    review_of: Some(id.into()),
                    ..Default::default()
                };
                members.push(reviewer);
            } else {
                actor.review = Some(serde_json::from_value(serde_json::json!({"reviewer":"reviewer","state":state,"at_steps":1,"requested_at":1})).unwrap());
            }
            scope = "plan-review-actor".into();
        }
        Row::Project => {
            scope = "sidebar-project".into();
        }
        Row::Default | Row::Workspace => {
            scope = format!("workspace-{id}");
        }
        Row::Overlap => {
            scope = format!("workspace-overlap-mark-{id}");
        }
        Row::MergeTab => {
            actor.workspace_status = WorkspaceStatus::new("working");
            actor.workspace_status.merge = MergeStatus::new("conflicts", None);
            match state {
                "empty" => actor.workspace_status.merge = MergeStatus::new("none", None),
                "selected_unattended" | "aggregate_unattended" => {
                    actor.workspace_status = WorkspaceStatus::new("conflicts");
                }
                _ => {}
            }
            if matches!(
                state,
                "selected_repair_with_unattended" | "selected_guest_repair"
            ) {
                members.push(TaskInfo {
                    id: "unattended".into(),
                    status: "working".into(),
                    workspace_status: WorkspaceStatus::new("conflicts"),
                    progress: daemon::Progress { done: 0, total: 1 },
                    ..Default::default()
                });
            }
            if state == "selected_guest_repair" {
                members.push(TaskInfo {
                    id: "guest".into(),
                    workspace: Some(id.into()),
                    workspace_status: WorkspaceStatus::new("conflicts"),
                    ..Default::default()
                });
            }
            scope = "inspector-merge".into();
        }
        Row::CenterTab | Row::ReportChip => unreachable!(),
    }
    if kind == Row::Default {
        root = actor.clone();
    } else {
        members.insert(0, actor.clone());
    }
    let node = Module {
        id: "m".into(),
        title: "Module".into(),
        kind: Some(
            match kind {
                Row::SpecArchitecture => "architecture-design",
                Row::SpecGoal => "goal-and-requirements",
                _ => "module-design",
            }
            .into(),
        ),
        status: tag.map(str::to_owned),
        path: Some("specs/module.md".into()),
        ..Default::default()
    };
    let snapshot = ui::test_support::state(vec![node], members);
    view.state = Some(State { root, ..snapshot });
    view.selected = id.into();
    if kind == Row::MergeTab {
        if state.starts_with("aggregate_") {
            view.selected = "root".into();
        } else if state == "selected_guest_repair" {
            view.selected = "guest".into();
        }
    }
    view.project_open = true;
    view.contract_open_agents(id);
    let listed = workspaces::agents(view.state.as_ref().unwrap(), id);
    let mut tabs = WorkspaceTabs::default();
    tabs.sync_agents(&listed);
    if matches!(kind, Row::Shell | Row::Run) && state == "exited" {
        tabs.mark_exited("actor.1");
    }
    if matches!(kind, Row::Agent | Row::Reviewer) {
        tab = tabs.get(&target).cloned();
    }
    if matches!(kind, Row::Shell | Row::Run | Row::Check) {
        tab = tabs.get("actor.1").cloned();
    }
    view.tabs.clear();
    view.tabs.insert(id.into(), tabs);
    (id.into(), tab, scope)
}

#[gpui_kit::test]
fn status_marks_match_design_and_every_rendered_row_state(cx: &mut TestAppContext) {
    let expected_doc = contract::markdown();
    if let Ok(path) = std::env::var("TREADLE_STATUS_MARKS_OUTPUT") {
        std::fs::write(path, &expected_doc).unwrap();
    }
    let design = include_str!("../../../DESIGN.md");
    let documented = design
        .split_once("<!-- status-marks:start -->\n")
        .and_then(|(_, tail)| tail.split_once("<!-- status-marks:end -->"))
        .map(|(table, _)| table)
        .unwrap_or_default();
    assert_eq!(
        documented, expected_doc,
        "DESIGN.md must match the single status marks table"
    );
    for definition in crate::workspace_status::DEFINITIONS {
        for kind in [Row::Workspace, Row::SpecTask] {
            let state = if kind == Row::SpecTask && definition.key == "main_failing" {
                "held"
            } else if definition.key == "settled" {
                if kind == Row::Workspace {
                    "settled_unmerged"
                } else {
                    "settled"
                }
            } else {
                definition.key
            };
            assert!(
                contract::MARKS
                    .iter()
                    .any(|rule| rule.rows.contains(&kind) && rule.states.contains(&state)),
                "missing {kind:?}/{state}"
            );
        }
    }
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::unix("/private/tmp/t267-status-contract-not-running.sock");
    cx.update(|cx| {
        gpui_kit::init(cx);
        gpui_cn::init(cx);
        crate::theme::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
    });
    let mut harness = None;
    let window = cx.open_window(size(px(1280.), px(200.)), |window, cx| {
        let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
        project.update(cx, |view, _| {
            let rule = *contract::MARKS
                .iter()
                .find(|rule| rule.rows.contains(&Row::Workspace))
                .unwrap();
            configure(
                view,
                rule,
                Row::Workspace,
                "working",
                "codex",
                "working",
                None,
            );
        });
        let host = cx.new(|_| Harness {
            project,
            kind: Row::Workspace,
            owner: "actor".into(),
            tab: None,
            surface: Surface::Row,
        });
        harness = Some(host.clone());
        Root::new(host, window, cx)
    });
    let harness = harness.unwrap();
    let mut count = 0;
    for rule in contract::MARKS.iter().copied().filter(|rule| {
        !rule
            .rows
            .iter()
            .any(|row| matches!(row, Row::CenterTab | Row::ReportChip))
    }) {
        for &kind in rule.rows {
            for &state in rule.states {
                let agents: &[&str] = if matches!(kind, Row::Agent | Row::Reviewer) {
                    &["codex", "claude", "smith", "pi", "grok", "custom", "shell"]
                } else {
                    &["codex"]
                };
                let parents: &[&str] = if matches!(kind, Row::Agent | Row::Reviewer) {
                    &[
                        "working",
                        "check_waiting",
                        "merge_queued",
                        "review_queued",
                        "conflicts",
                        "merged",
                    ]
                } else {
                    &["working"]
                };
                let surfaces: &[Surface] = match kind {
                    Row::Agent | Row::Reviewer => &[
                        Surface::Row,
                        Surface::ActiveTab,
                        Surface::InactiveTab,
                        Surface::ReportChip,
                    ],
                    Row::Shell | Row::Run | Row::Check => {
                        &[Surface::Row, Surface::ActiveTab, Surface::InactiveTab]
                    }
                    Row::Default | Row::Workspace => &[
                        Surface::Row,
                        Surface::Home,
                        Surface::Title,
                        Surface::ReportChip,
                    ],
                    _ => &[Surface::Row],
                };
                let tags: &[Option<&str>] = if matches!(
                    kind,
                    Row::SpecModule | Row::SpecArchitecture | Row::SpecGoal
                ) {
                    &[None, Some("draft"), Some("stale"), Some("deprecated")]
                } else {
                    &[None]
                };
                for &agent in agents {
                    for &parent in parents {
                        for &surface in surfaces {
                            for &tag in tags {
                                let mut scope = String::new();
                                let mut exited = false;
                                harness.update(cx, |host, cx| {
                                    let (owner, tab, row_scope) =
                                        host.project.update(cx, |view, _| {
                                            configure(view, rule, kind, state, agent, parent, tag)
                                        });
                                    exited = tab.as_ref().is_some_and(|tab| tab.exited)
                                        && kind != Row::Check
                                        && !(matches!(surface, Surface::Row | Surface::ReportChip)
                                            && matches!(kind, Row::Agent | Row::Reviewer));
                                    scope = match surface {
                                        Surface::Row => row_scope,
                                        Surface::Home => "home-line".into(),
                                        Surface::Title => "title-status".into(),
                                        Surface::ReportChip => "report-chip".into(),
                                        _ => tab.as_ref().unwrap().id.clone(),
                                    };
                                    host.kind = kind;
                                    host.owner = owner;
                                    host.tab = tab;
                                    host.surface = surface;
                                    cx.notify();
                                });
                                cx.update_window(window.into(), |_, window, cx| {
                                    window.render_frame(cx);
                                    let context = format!(
                                        "{kind:?}/{state}/{agent}/{parent}/{surface:?}/{tag:?}"
                                    );
                                    let home_icons = matches!(surface, Surface::Home).then(|| {
                                        window.within("home-workspace-mark").find_all("status-icon")
                                    });
                                    let row = window.within(SharedString::from(scope.clone()));
                                    if kind == Row::Overlap
                                        && matches!(
                                            state,
                                            "conflicting_overlap" | "resolving_overlap"
                                        )
                                    {
                                        assert_eq!(
                                            row.find("workspace-overlap-actor").label(),
                                            Some("Merge conflict")
                                        );
                                    }
                                    match rule.image {
                                        Image::NoIcon => {
                                            assert!(row.try_find("status-icon").is_none())
                                        }
                                        Image::Glyph(mark) => {
                                            let glyph = row.find("status-glyph");
                                            assert_eq!(glyph.label(), Some(mark), "{context}");
                                            assert_eq!(
                                                glyph.description(),
                                                Some(
                                                    format!("{:06x}", rule.ink.color(agent))
                                                        .as_str()
                                                ),
                                                "{context}"
                                            );
                                        }
                                        image => {
                                            let icons = home_icons
                                                .unwrap_or_else(|| row.find_all("status-icon"));
                                            let icon = icons
                                                .into_iter()
                                                .min_by(|a, b| {
                                                    a.bounds()
                                                        .left()
                                                        .partial_cmp(&b.bounds().left())
                                                        .unwrap()
                                                })
                                                .expect("missing leading status icon");
                                            let mut expected =
                                                Icon::new(image.path(agent)).size(px(ICON));
                                            if !matches!(rule.ink, Ink::Inherit) {
                                                expected =
                                                    expected.text_color(rgb(rule.ink.color(agent)));
                                            }
                                            assert_eq!(
                                                icon.description(),
                                                Some(icon_facts(&mut expected).as_str()),
                                                "{context}"
                                            );
                                            assert_eq!(
                                                icon.bounds().size,
                                                size(px(ICON), px(ICON)),
                                                "{context}"
                                            );
                                        }
                                    }
                                    let badge = row.try_find("activity-badge");
                                    match rule.dot {
                                        Dot::Badge(ink) => {
                                            let badge = badge.unwrap_or_else(|| {
                                                panic!("missing dot: {context}")
                                            });
                                            let bounds = badge.bounds();
                                            let scale = window.scale_factor();
                                            assert_eq!(
                                                bounds.size,
                                                size(
                                                    px(BADGE_DOT + 2. * BADGE_RING),
                                                    px(BADGE_DOT + 2. * BADGE_RING)
                                                ),
                                                "{context}"
                                            );
                                            let expected: Hsla = rgb(ink.color(agent)).into();
                                            let alpha = if exited { 0.55 } else { 1. };
                                            assert!(
                                                window.painted_quads().iter().any(|quad| {
                                                    quad.bounds.origin.x.0
                                                        == f32::from(bounds.origin.x) * scale
                                                        && quad.bounds.origin.y.0
                                                            == f32::from(bounds.origin.y) * scale
                                                        && quad.bounds.size.width.0
                                                            == f32::from(bounds.size.width) * scale
                                                        && quad.background.as_solid().is_some_and(
                                                            |color| {
                                                                (color.h - expected.h).abs() < 0.001
                                                                    && (color.s - expected.s).abs()
                                                                        < 0.001
                                                                    && (color.l - expected.l).abs()
                                                                        < 0.001
                                                                    && (color.a - alpha).abs()
                                                                        < 0.001
                                                            },
                                                        )
                                                }),
                                                "wrong dot: {context}"
                                            );
                                        }
                                        _ => assert!(badge.is_none(), "unexpected dot: {context}"),
                                    }
                                    if kind == Row::MergeTab {
                                        let dot = window
                                            .within(SharedString::from(scope.clone()))
                                            .try_find("inspector-merge-dot");
                                        if let Dot::Indicator(ink) = rule.dot {
                                            let bounds =
                                                dot.expect("missing Merge indicator").bounds();
                                            assert_eq!(
                                                bounds.size,
                                                size(px(BADGE_DOT), px(BADGE_DOT))
                                            );
                                            let scale = window.scale_factor();
                                            let expected: Hsla = rgb(ink.color(agent)).into();
                                            assert!(
                                                window.painted_quads().iter().any(|quad| {
                                                    quad.bounds.origin.x.0
                                                        == f32::from(bounds.origin.x) * scale
                                                        && quad.bounds.origin.y.0
                                                            == f32::from(bounds.origin.y) * scale
                                                        && quad.bounds.size.width.0
                                                            == f32::from(bounds.size.width) * scale
                                                        && quad.bounds.size.height.0
                                                            == f32::from(bounds.size.height) * scale
                                                        && quad.background.as_solid()
                                                            == Some(expected)
                                                }),
                                                "wrong Merge indicator: {context}"
                                            );
                                        } else {
                                            assert!(
                                                dot.is_none(),
                                                "unexpected Merge indicator: {context}"
                                            );
                                        }
                                        let label = match rule.dot {
                                            Dot::Indicator(Ink::Amber) => "Merge needs you",
                                            Dot::Indicator(_) => "Merges waiting",
                                            _ => "Merge",
                                        };
                                        assert_eq!(
                                            window.find("inspector-merge").label(),
                                            Some(label),
                                            "{context}"
                                        );
                                    }
                                    if !matches!(rule.image, Image::Glyph(_)) {
                                        let expected =
                                            if matches!(surface, Surface::Row | Surface::Home)
                                                && state != "check_waiting"
                                            {
                                                rule.trailing
                                            } else {
                                                None
                                            };
                                        let actual = window
                                            .within(SharedString::from(scope.clone()))
                                            .try_find("status-glyph");
                                        assert_eq!(
                                            actual.as_ref().and_then(|glyph| glyph.label()),
                                            expected,
                                            "{context}"
                                        );
                                        if matches!(kind, Row::Workspace | Row::Default)
                                            && expected == Some("◐")
                                        {
                                            let Dot::Badge(ink) = rule.dot else {
                                                panic!("workspace trailing mark needs a dot")
                                            };
                                            assert_eq!(
                                                actual.as_ref().unwrap().description(),
                                                Some(format!("{:06x}", ink.color(agent)).as_str()),
                                                "{context}"
                                            );
                                        }
                                        if matches!(
                                            kind,
                                            Row::Project | Row::Workspace | Row::Default
                                        ) {
                                            let mark_id = if kind == Row::Project {
                                                "project-check-wait"
                                            } else if kind == Row::Default {
                                                "workspace-check-wait-root"
                                            } else {
                                                "workspace-check-wait-actor"
                                            };
                                            let mark = window
                                                .within(SharedString::from(scope.clone()))
                                                .try_find(mark_id);
                                            assert_eq!(
                                                mark.is_some(),
                                                matches!(surface, Surface::Row)
                                                    && state == "check_waiting",
                                                "{context}"
                                            );
                                            if let Some(mark) = mark {
                                                assert_eq!(mark.label(), Some("Waiting for check"));
                                                let clock =
                                                    window.within(mark_id).find("status-icon");
                                                let mut expected =
                                                    Icon::from(gpui_kit::assets::IconName::Clock)
                                                        .size(px(ICON))
                                                        .text_color(rgb(MUTED));
                                                assert_eq!(
                                                    clock.description(),
                                                    Some(icon_facts(&mut expected).as_str())
                                                );
                                                assert_eq!(
                                                    clock.bounds().size,
                                                    size(px(ICON), px(ICON))
                                                );
                                            }
                                        }
                                        if let Dot::Trailing(ink) = rule.dot {
                                            assert_eq!(
                                                actual.unwrap().description(),
                                                Some(format!("{:06x}", ink.color(agent)).as_str()),
                                                "{context}"
                                            );
                                        }
                                    }
                                    if matches!(kind, Row::Workspace | Row::Default) {
                                        let task_id = window
                                            .within(SharedString::from(scope.clone()))
                                            .try_find("workspace-task-id");
                                        assert!(task_id.is_none(), "{context}");
                                        let merged = window
                                            .within(SharedString::from(scope.clone()))
                                            .try_find("workspace-merged-mark");
                                        assert_eq!(
                                            merged.is_some(),
                                            matches!(surface, Surface::Row) && state == "merged",
                                            "{context}"
                                        );
                                    }
                                    if matches!(kind, Row::Agent | Row::Reviewer) {
                                        let own = own_entry("test", agent, state).status;
                                        assert_eq!(
                                            own.agent_row_mark(),
                                            rule.trailing.is_some(),
                                            "{context}"
                                        );
                                        assert_eq!(own.agent_dimmed(), rule.dim, "{context}");
                                    }
                                })
                                .unwrap();
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("Status marks contract: {count} real row/tab states rendered");
}
