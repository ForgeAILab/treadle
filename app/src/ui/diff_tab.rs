use super::*;
use crate::workspace_report::changes::{Patch, file_patch};
use crate::workspace_report::diff_view::{DiffSlot, DiffSource, Shown};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedFileDiff {
    unavailable: bool,
    present: bool,
    counts: Option<(usize, usize)>,
    notes: Vec<String>,
    file_note: Option<String>,
    patch_text: String,
}

impl CachedFileDiff {
    fn from_patch(patch: Patch, path: &str) -> Self {
        if patch.unavailable {
            return Self {
                unavailable: true,
                present: false,
                counts: None,
                notes: Vec::new(),
                file_note: None,
                patch_text: String::new(),
            };
        }
        if let Some(file) = patch.files.iter().find(|file| file.path == path) {
            Self {
                unavailable: false,
                present: true,
                counts: Some((file.insertions, file.deletions)),
                notes: patch.notes,
                file_note: file.note.clone(),
                patch_text: file_patch(&patch.patch, path),
            }
        } else {
            Self {
                unavailable: false,
                present: false,
                counts: None,
                notes: Vec::new(),
                file_note: None,
                patch_text: String::new(),
            }
        }
    }
}

pub(super) struct DiffTab {
    workspace: String,
    path: String,
    disk: PathBuf,
    cached: Option<CachedFileDiff>,
    error: Option<String>,
    diff: DiffSlot,
    /// The base branch and workspace name for the side-by-side labels.
    names: (String, String),
    poll: Option<Task<()>>,
}

pub(super) struct OpenFile {
    workspace: String,
    path: String,
}
impl EventEmitter<OpenFile> for DiffTab {}

impl DiffTab {
    pub(super) fn disk_path(&self) -> &Path {
        &self.disk
    }

    fn new(workspace: String, path: String, disk: PathBuf) -> Self {
        Self {
            names: ("main".into(), workspace.clone()),
            workspace,
            path,
            disk,
            cached: None,
            error: None,
            diff: DiffSlot::default(),
            poll: None,
        }
    }

    fn set_names(&mut self, base: String, workspace: String, cx: &mut Context<Self>) {
        if self.names != (base.clone(), workspace.clone()) {
            self.names = (base, workspace);
            cx.notify();
        }
    }

    fn watch(&mut self, endpoint: Endpoint, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        self.poll = Some(cx.spawn(async move |view, cx| {
            let mut etag: Option<String> = None;
            loop {
                let endpoint = endpoint.clone();
                let workspace = workspace.clone();
                let request_tag = etag.clone();
                let result = crate::settings::background(move || {
                    daemon::fetch_json_conditional::<Patch>(
                        &endpoint,
                        &format!(
                            "/api/tasks/{}/diff?all=true",
                            daemon::path_segment(&workspace)
                        ),
                        request_tag.as_deref(),
                    )
                });
                let Ok(result) = result.recv().await else {
                    break;
                };
                let poll_result = match result {
                    Ok((patch, next_etag)) => {
                        etag = next_etag;
                        Ok(patch)
                    }
                    Err(error) => Err(error),
                };
                if view
                    .update(cx, |view, cx| {
                        let changed = match poll_result {
                            Ok(Some(patch)) => view.accept(Ok(patch)),
                            Ok(None) => view.clear_error(),
                            Err(error) => view.accept(Err(error)),
                        };
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
    }

    fn clear_error(&mut self) -> bool {
        self.error.take().is_some()
    }

    fn accept(&mut self, result: Result<Patch, String>) -> bool {
        match result {
            Ok(patch) => {
                let next = CachedFileDiff::from_patch(patch, &self.path);
                let changed = self.cached.as_ref() != Some(&next) || self.error.is_some();
                self.cached = Some(next);
                self.error = None;
                changed
            }
            Err(error) => {
                let changed = self.error.as_deref() != Some(error.as_str());
                self.error = Some(error);
                changed
            }
        }
    }
}

impl Render for DiffTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let counts = self.cached.as_ref().and_then(|cached| cached.counts);
        let mut body = div()
            .id("diff-tab")
            .test_support()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .text_size(px(UI_TEXT))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .id("diff-tab-header")
                    .test_support()
                    .h(px(ROW))
                    .flex_none()
                    .min_w_0()
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex_shrink_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(MUTED))
                                    .child(self.path.clone()),
                            )
                            .children(self.error.clone().map(|error| {
                                crate::ui::kit::ErrorMark::new("diff-tab-error", error)
                            })),
                    )
                    .when_some(counts, |header, (insertions, deletions)| {
                        header.child(
                            div()
                                .id("diff-tab-counts")
                                .test_support()
                                .role(Role::Label)
                                .aria_label(format!("+{insertions} −{deletions}"))
                                .flex_shrink_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .gap(px(SPACE_1))
                                .text_size(px(SMALL_TEXT))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(rgb(GREEN))
                                        .child(format!("+{insertions}")),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(rgb(RED))
                                        .child(format!("−{deletions}")),
                                ),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("diff-open-file")
                            .ghost()
                            .icon(icon(IconName::File))
                            .accessibility_label("Open file")
                            .tooltip("Open file")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.emit(OpenFile {
                                    workspace: view.workspace.clone(),
                                    path: view.path.clone(),
                                })
                            })),
                    )
                    .child(crate::file_viewer::path_actions::header_actions(
                        self.disk.clone(),
                    )),
            );
        if let Some(cached) = &self.cached {
            if cached.unavailable {
                self.diff.clear();
                body = body.child(message(
                    "diff-tab-unavailable",
                    "Not retained for this workspace",
                ));
            } else if cached.present {
                for (index, note) in cached.notes.iter().enumerate() {
                    body = body.child(message(
                        SharedString::from(format!("diff-tab-note-{index}")),
                        note.clone(),
                    ));
                }
                let note = cached
                    .file_note
                    .clone()
                    .unwrap_or_else(|| "No text diff retained for this file".into());
                let shown = if cached.patch_text.is_empty() {
                    self.diff.clear();
                    Shown::Empty(None)
                } else {
                    let (base, workspace) = &self.names;
                    self.diff.show(
                        DiffSource {
                            path: &self.path,
                            text: &cached.patch_text,
                            disk: Some(self.disk.clone()),
                            labels: [format!("Base · {base}"), format!("Workspace · {workspace}")],
                        },
                        cx,
                    )
                };
                body = match shown {
                    Shown::View(view) => body.child(view),
                    Shown::Empty(binary) => {
                        body.child(message("diff-tab-no-text", binary.unwrap_or(note)))
                    }
                };
            } else {
                self.diff.clear();
                body = body.child(message("diff-tab-clean", "No changes"));
            }
        } else if self.error.is_none() {
            body = body.child(message("diff-tab-loading", "Loading diff…"));
        }
        body
    }
}

fn message(id: impl Into<ElementId>, text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text.clone())
        .p(px(SPACE_3))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(text)
}

impl Project {
    pub(super) fn open_workspace_diff(
        &mut self,
        workspace: String,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_empty()
            || !Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return;
        }
        let Some(state) = &self.state else {
            return;
        };
        let root = state
            .workspace(&workspace)
            .and_then(|task| task.worktree.as_deref())
            .unwrap_or(&state.repo);
        let disk = Path::new(root).join(path);
        // Workspaces branch from the main checkout; daemons default to main.
        let base = state.root.branch.clone().unwrap_or_else(|| "main".into());
        let name = state
            .workspace(&workspace)
            .map(|task| crate::workspaces::full_workspace_name(task).to_owned())
            .unwrap_or_else(|| workspace.clone());
        let id = self
            .tabs
            .entry(workspace.clone())
            .or_default()
            .open_diff(&workspace, path);
        if !self.diff_tabs.contains_key(&id) {
            let diff = cx.new(|cx| {
                let mut diff = DiffTab::new(workspace, path.into(), disk);
                diff.watch(self.endpoint.clone(), cx);
                diff
            });
            cx.observe(&diff, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(&diff, window, |view, _, event: &OpenFile, window, cx| {
                view.open_workspace_file(event.workspace.clone(), &event.path, window, cx);
            })
            .detach();
            self.diff_tabs.insert(id.clone(), diff);
        }
        self.diff_tabs[&id].update(cx, |diff, cx| diff.set_names(base, name, cx));
        self.select_tab(&id, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

    #[gpui_kit::test]
    fn closing_a_diff_releases_its_view_and_uses_file_path_menu_actions(cx: &mut TestAppContext) {
        struct Host(Entity<Project>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(900.), px(500.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
            project = Some(view.clone());
            Host(view)
        });
        let project = project.unwrap();
        let weak = cx
            .update_window(window.into(), |_, window, cx| {
                project.update(cx, |view, cx| {
                    view.state = Some(crate::ui::test_support::state(vec![], vec![]));
                    view.open_workspace_diff("root".into(), "src/main.rs", window, cx);
                    let id = view.panes.active().unwrap().id.clone();
                    let weak = view.diff_tabs[&id].downgrade();
                    let menu = view.tab_context_items(&id, cx.weak_entity(), cx);
                    let labels = menu
                        .iter()
                        .filter_map(|entry| match entry {
                            MenuEntry::Item(item) => Some(item.label().to_string()),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    assert!(labels.ends_with(&[
                        "Copy path".into(),
                        "Reveal in Finder".into(),
                        "Open in editor".into()
                    ]));
                    assert!(!labels.iter().any(|label| label == "Copy Working Directory"));
                    view.close_tab(&id, window, cx);
                    assert!(view.tabs["root"].get(&id).is_none());
                    assert!(!view.diff_tabs.contains_key(&id));
                    weak
                })
            })
            .unwrap();
        cx.run_until_parked();
        assert!(weak.upgrade().is_none());
    }

    fn patch(line: &str) -> Patch {
        serde_json::from_value(serde_json::json!({
            "files": [{"path": "src/main.rs", "untracked": false, "insertions": 1, "deletions": 1}],
            "patch": format!("diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+{line}\n")
        })).unwrap()
    }

    #[gpui_kit::test]
    fn diff_header_keeps_actions_reachable_in_a_narrow_pane(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        for width in [160., 240., 768., 1200.] {
            let opened = Rc::new(RefCell::new(None));
            let received = opened.clone();
            let window = cx.open_window(size(px(width), px(500.)), |window, cx| {
                let diff = cx.new(|_| {
                    DiffTab::new(
                        "work".into(),
                        "very/long/directory/name/src/main.rs".into(),
                        "/repo/very/long/directory/name/src/main.rs".into(),
                    )
                });
                cx.subscribe(&diff, move |_, _, event: &OpenFile, _| {
                    received.replace(Some((event.workspace.clone(), event.path.clone())));
                })
                .detach();
                gpui_kit::base::Root::new(diff, window, cx)
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.find("diff-tab-header").bounds().size.height, px(ROW));
                assert!(window.find("diff-open-editor").bounds().right() <= px(width));
                assert!(window.find("diff-open-file").visible());
                assert_eq!(
                    window.find("diff-tab-loading").label(),
                    Some("Loading diff…")
                );
                window.click("diff-open-file", cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(
                opened.borrow().as_ref(),
                Some(&("work".into(), "very/long/directory/name/src/main.rs".into()))
            );
        }
    }

    #[gpui_kit::test]
    fn diff_refresh_keeps_one_view_across_errors_and_polls_then_shows_clean(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(900.), px(500.)), |window, cx| {
            let view = cx.new(|_| {
                let mut view = DiffTab::new(
                    "work".into(),
                    "src/main.rs".into(),
                    "/repo/src/main.rs".into(),
                );
                view.accept(Ok(patch("first")));
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.find("diff-open-file").label(), Some("Open file"));
            for (id, name) in [
                ("diff-copy-path", "Copy path"),
                ("diff-reveal-file", "Reveal in Finder"),
                ("diff-open-editor", "Open in editor"),
            ] {
                assert_eq!(window.find(id).label(), Some(name));
            }
            assert_eq!(window.find("diff-tab-counts").label(), Some("+1 −1"));
            assert!(
                window.find("diff-tab-counts").bounds().right()
                    <= window.find("diff-open-file").bounds().left()
            );
            // A 900 px pane shows the base on the left and the workspace on the right.
            assert_eq!(window.find("diff-label-base").label(), Some("Base · main"));
            assert_eq!(
                window.find("diff-label-workspace").label(),
                Some("Workspace · work")
            );
            assert_eq!(window.find("diff-left-0").label(), Some("old"));
            assert_eq!(window.find("diff-right-0").label(), Some("first"));
            window.click("diff-copy-path", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("/repo/src/main.rs")
            );
        })
        .unwrap();
        let view = entity.read_with(cx, |view, _| view.diff.view().unwrap().entity_id());
        entity.update(cx, |view, _| view.accept(Err("Reconnecting…".into())));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("diff-tab-error").label(),
                Some("Error: Reconnecting…")
            );
            assert_eq!(window.find("diff-right-0").label(), Some("first"));
        })
        .unwrap();
        entity.read_with(cx, |diff, _| {
            assert_eq!(diff.diff.view().unwrap().entity_id(), view)
        });
        entity.update(cx, |view, _| view.accept(Ok(patch("second"))));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("diff-right-0").label(), Some("second"));
        })
        .unwrap();
        entity.read_with(cx, |diff, _| {
            assert_eq!(diff.diff.view().unwrap().entity_id(), view)
        });
        entity.update(cx, |view, _| view.accept(Ok(Patch::default())));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("diff-tab-clean").label(), Some("No changes"));
            assert!(window.try_find("diff-tab-error").is_none());
            assert!(window.try_find("diff-tab-counts").is_none());
        })
        .unwrap();
        entity.read_with(cx, |view, _| assert!(view.diff.view().is_none()));
    }

    #[test]
    fn accept_and_304_only_report_changes_for_this_file() {
        let mut tab = DiffTab::new(
            "work".into(),
            "src/main.rs".into(),
            "/repo/src/main.rs".into(),
        );
        assert!(tab.accept(Ok(patch("first"))));
        assert!(!tab.accept(Ok(patch("first"))));

        let with_other_file: Patch = serde_json::from_value(serde_json::json!({
            "files": [
                {"path": "src/main.rs", "untracked": false, "insertions": 1, "deletions": 1},
                {"path": "src/other.rs", "untracked": false, "insertions": 5, "deletions": 0}
            ],
            "patch": "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+first\ndiff --git a/src/other.rs b/src/other.rs\n--- a/src/other.rs\n+++ b/src/other.rs\n@@ -0,0 +1 @@\n+unrelated\n"
        }))
        .unwrap();
        assert!(!tab.accept(Ok(with_other_file)));

        assert!(tab.accept(Err("Reconnecting…".into())));
        assert!(!tab.accept(Err("Reconnecting…".into())));
        assert!(tab.clear_error());
        assert!(!tab.clear_error());

        assert!(tab.accept(Ok(patch("second"))));
        assert!(!tab.accept(Ok(patch("second"))));
    }
}
