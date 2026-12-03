use super::{Endpoint, Project};
use crate::{daemon::TaskInfo, workspace_tabs::WorkspaceTabs};
use gpui_cn::MenuEntry;
use gpui_kit::{AppContext, Context, Entity, IntoElement, Render, TestAppContext, Window, div};

struct Host(Entity<Project>);
impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn labels(entries: &[MenuEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| match entry {
            MenuEntry::Item(item) => item.label().to_string(),
            MenuEntry::Separator => "|".into(),
            _ => "label".into(),
        })
        .collect()
}

fn disabled(entries: &[MenuEntry], key: &str) -> bool {
    entries
        .iter()
        .find_map(|entry| match entry {
            MenuEntry::Item(item) if item.key().as_ref() == key => Some(item.is_disabled()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {key}"))
}

#[gpui_kit::test]
fn move_left_and_right_step_one_place_and_stop_at_the_strip_ends(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
    let window = cx.update(|cx| {
        gpui_kit::base::init(cx);
        gpui_cn::init(cx);
        crate::workbench::init(endpoint.clone(), cx);
        cx.open_window(Default::default(), |window, cx| {
            let project = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            cx.new(|_| Host(project))
        })
        .unwrap()
    });
    window
        .update(cx, |host, window, cx| {
            host.0.update(cx, |view, cx| {
                let mut state = super::super::test_support::state(vec![], vec![]);
                state.root = TaskInfo {
                    id: "root".into(),
                    agent: Some("claude".into()),
                    has_terminal: true,
                    status: "idle".into(),
                    shells: (1..=2)
                        .map(|n| crate::daemon::ShellInfo {
                            id: format!("root.{n}"),
                            task: "root".into(),
                            title: format!("Shell {n}"),
                            ..Default::default()
                        })
                        .collect(),
                    ..Default::default()
                };
                view.state = Some(state);
                view.managed = true;
                view.presented = false;
                view.select("root", window, cx);
                let pane = view.panes.focused;
                let strip = |view: &Project| {
                    view.panes
                        .pane(pane)
                        .unwrap()
                        .tabs
                        .iter()
                        .map(|tab| tab.id.clone())
                        .collect::<Vec<_>>()
                };
                let overview = WorkspaceTabs::OVERVIEW;
                assert_eq!(strip(view), [overview, "root", "root.1", "root.2"]);
                let menu = |view: &Project, id: &str, cx: &mut Context<Project>| {
                    view.tab_context_items(id, cx.weak_entity(), cx)
                };
                let middle = menu(view, "root.1", cx);
                let labels = labels(&middle);
                let group = labels
                    .iter()
                    .position(|label| label == "Move Left")
                    .unwrap();
                assert_eq!(labels[group - 1], "|");
                assert_eq!(
                    labels[group..group + 5],
                    [
                        "Move Left",
                        "Move Right",
                        "Move to New Pane Right",
                        "Move to New Pane Down",
                        "|"
                    ]
                );
                assert!(!disabled(&middle, "tab-move-left"));
                assert!(!disabled(&middle, "tab-move-right"));
                // Nothing goes before the Overview, and the Overview itself stays put.
                assert!(disabled(&menu(view, "root", cx), "tab-move-left"));
                assert!(!disabled(&menu(view, "root", cx), "tab-move-right"));
                assert!(disabled(&menu(view, overview, cx), "tab-move-left"));
                assert!(disabled(&menu(view, overview, cx), "tab-move-right"));
                assert!(disabled(&menu(view, "root.2", cx), "tab-move-right"));
                assert!(!disabled(&menu(view, "root.2", cx), "tab-move-left"));

                view.move_tab_along("root.1", -1, window, cx);
                assert_eq!(strip(view), [overview, "root.1", "root", "root.2"]);
                assert_eq!(view.tabs["root"].order(), strip(view));
                assert!(disabled(&menu(view, "root.1", cx), "tab-move-left"));
                view.move_tab_along("root.1", 1, window, cx);
                view.move_tab_along("root.1", 1, window, cx);
                assert_eq!(strip(view), [overview, "root", "root.2", "root.1"]);
                assert!(disabled(&menu(view, "root.1", cx), "tab-move-right"));
                view.move_tab_along("root.1", 1, window, cx);
                view.move_tab_along("root", -1, window, cx);
                assert_eq!(strip(view), [overview, "root", "root.2", "root.1"]);
                assert_eq!(view.tabs["root"].order(), strip(view));
            });
        })
        .unwrap();
}
