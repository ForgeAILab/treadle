use super::*;
use std::path::PathBuf;

impl Project {
    pub(super) fn showing_workspace_report(&self) -> bool {
        self.panes
            .active()
            .and_then(|tab| self.tabs.get(&tab.workspace)?.get(&tab.id))
            .is_some_and(|tab| tab.kind == TabKind::Report)
    }
    pub(super) fn open_workspace_file(
        &mut self,
        workspace: String,
        relative: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = std::path::Path::new(relative);
        if relative.is_empty()
            || !path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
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
        self.open_file(
            workspace,
            std::path::Path::new(root).join(path),
            1,
            1,
            window,
            cx,
        );
    }
    pub(super) fn open_images(
        &mut self,
        event: &crate::image_viewer::OpenImages,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(self.selected.clone(), event.path.clone(), 1, 1, window, cx);
        if let Some(tab) = self.panes.active()
            && let Some(viewer) = self.files.get(&tab.id)
            && let Some(image) = viewer.read(cx).image.clone()
        {
            image.update(cx, |image, cx| {
                image.set_group(event.path.clone(), event.group.clone(), cx)
            });
        }
    }
    pub(super) fn open_path(
        &mut self,
        workspace: String,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(state) = &self.state else {
            return false;
        };
        let root = state
            .workspace(&workspace)
            .and_then(|task| task.worktree.as_deref())
            .unwrap_or(&state.repo);
        let location = crate::file_location::parse(text);
        let Some(path) = crate::file_location::resolve(
            &location,
            std::path::Path::new(root),
            &[root.into(), state.repo.clone().into()],
        ) else {
            return false;
        };
        self.open_file(workspace, path, location.line, location.column, window, cx);
        true
    }

    pub(super) fn terminal_path_click(
        &mut self,
        id: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(text) = self
            .terminals
            .get(id)
            .and_then(|session| session.path_at(position, window, cx))
        else {
            return false;
        };
        let Some(workspace) = self
            .tabs
            .iter()
            .find_map(|(owner, tabs)| tabs.get(id).map(|_| owner.clone()))
        else {
            return false;
        };
        self.open_path(workspace, &text, window, cx)
    }

    pub(super) fn open_file(
        &mut self,
        workspace: String,
        path: PathBuf,
        line: u32,
        column: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .state
            .as_ref()
            .map(|state| {
                state
                    .workspace(&workspace)
                    .and_then(|task| task.worktree.as_deref())
                    .unwrap_or(&state.repo)
            })
            .unwrap_or("");
        let relative = path
            .strip_prefix(root)
            .or_else(|_| {
                path.strip_prefix(
                    self.state
                        .as_ref()
                        .map(|state| state.repo.as_str())
                        .unwrap_or(""),
                )
            })
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let archived = self.state.as_ref().and_then(|state| {
            let task = state.workspace(&workspace)?;
            (task.settled
                && task
                    .worktree
                    .as_ref()
                    .is_none_or(|path| !std::path::Path::new(path).is_dir())
                && !std::path::Path::new(&relative).is_absolute()
                && !std::path::Path::new(&relative).starts_with(".treadle"))
            .then(|| {
                (
                    state.repo.clone(),
                    task.branch.clone().unwrap_or_else(|| workspace.clone()),
                )
            })
        });
        let id = if archived.is_some() {
            format!("file:{workspace}:commit:{relative}")
        } else {
            self.files
                .iter()
                .find_map(|(id, viewer)| {
                    let viewer = viewer.read(cx);
                    viewer
                        .image
                        .as_ref()
                        .filter(|image| image.read(cx).group.contains(&path))
                        .map(|_| id.clone())
                })
                .unwrap_or_else(|| format!("file:{workspace}:{}", path.display()))
        };
        if !self.files.contains_key(&id) {
            let title = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let viewer = cx.new(|cx| {
                let mut viewer = crate::file_viewer::Viewer::new(
                    path.clone(),
                    relative.clone(),
                    String::new(),
                    window,
                    cx,
                );
                if let Some((repo, branch)) = &archived {
                    viewer.load_settled(
                        self.endpoint.clone(),
                        workspace.clone(),
                        repo.into(),
                        branch.clone(),
                        window,
                        cx,
                    );
                } else {
                    viewer.watch(window, cx);
                }
                viewer
            });
            cx.observe(&viewer, |_, _, cx| cx.notify()).detach();
            let file_workspace = workspace.clone();
            cx.subscribe_in(
                &viewer,
                window,
                move |view, _, event: &crate::file_viewer::RevealFile, window, cx| {
                    view.select(&file_workspace, window, cx);
                    view.inspector_tab = InspectorTab::Files;
                    view.set_dock(Dock::Specs, true, window, cx);
                    view.sync_files(window, cx);
                    view.files_tree
                        .update(cx, |tree, cx| tree.reveal(&event.0, window, cx));
                },
            )
            .detach();
            cx.subscribe_in(
                &viewer,
                window,
                |view, _, event: &crate::file_viewer::OpenMain, window, cx| {
                    view.open_file("root".into(), event.0.clone(), 1, 1, window, cx);
                },
            )
            .detach();
            self.files.insert(id.clone(), viewer);
            self.tabs
                .entry(workspace.clone())
                .or_default()
                .add_file(id.clone(), title, relative);
        }
        if !self.files[&id].read(cx).is_snapshot()
            && let Some(image) = self.files[&id].read(cx).image.clone()
        {
            let group = image.read(cx).group.clone();
            image.update(cx, |image, cx| image.set_group(path, group, cx));
        }
        self.files[&id].update(cx, |viewer, cx| viewer.go_to(line, column, window, cx));
        self.select_tab(&id, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{
        base::Root,
        test::{ClickOptions, TestWindowExt as _},
    };

    #[gpui_kit::test]
    fn report_images_open_and_focus_one_center_tab(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(super::super::test_support::state(vec![], vec![]));
                view
            });
            saved.replace(Some(project.clone()));
            Root::new(project, window, cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/fixtures/review-status/report-reviewing.png");
        for round in 0..3 {
            cx.update_window(window.into(), |_, _, cx| {
                let report = if round == 2 {
                    project.read(cx).merge_report.clone()
                } else {
                    project.read(cx).workspace_ui.report.clone()
                };
                report.update(cx, |_, cx| {
                    cx.emit(crate::image_viewer::OpenImages {
                        path: path.clone(),
                        group: vec![path.clone()],
                    })
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(project.read(cx).files.len(), 1);
                assert!(
                    project
                        .read(cx)
                        .files
                        .values()
                        .next()
                        .unwrap()
                        .read(cx)
                        .image
                        .is_some()
                );
                assert_eq!(
                    project.read(cx).panes.active().unwrap().id,
                    format!("file:root:{}", path.display())
                );
                assert!(window.try_find("image-viewer").is_some());
            })
            .unwrap();
        }
        cx.update_window(window.into(), |_, window, cx| {
            project.update(cx, |view, _| {
                view.state.as_mut().unwrap().repo = path.parent().unwrap().to_string_lossy().into_owned();
                view.diff = Some(serde_json::from_value(serde_json::json!({"stat":{"files":2,"insertions":0,"deletions":0},"files":[{"path":"report-reviewing.png","insertions":0,"deletions":0,"untracked":true},{"path":"missing.png","insertions":0,"deletions":0,"untracked":true}]})).unwrap());
            });
            window.render_frame(cx);
            window.click("diff-file-report-reviewing.png", cx);
            assert_eq!(project.read(cx).files.len(), 1);
            window.click("diff-file-missing.png", cx);
            assert_eq!(project.read(cx).files.len(), 2);
            assert!(project.read(cx).files[&format!("file:root:{}", path.parent().unwrap().join("missing.png").display())].read(cx).image.is_some());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn opening_gestures_keep_plain_changes_clicks_and_open_terminal_line_locations(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let root =
            std::env::temp_dir().join(format!("treadle-open-gestures-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "one\ntwo\nthree\n").unwrap();
        let slot = Rc::new(RefCell::new(None));
        let captured = slot.clone();
        let window=cx.open_window(size(px(1200.),px(800.)),|window,cx| {
            let endpoint=Endpoint::parse("http://127.0.0.1:9").unwrap();crate::workbench::init(endpoint.clone(),cx);
            let project=cx.new(|cx| {
                let mut view=Project::new(endpoint,None,None,window,cx);
                let mut state=super::super::test_support::state(vec![],vec![]);state.repo=root.to_string_lossy().into_owned();state.root.has_terminal=true;state.root.agent=Some("shell".into());state.root.status="working".into();
                view.tabs.entry("root".into()).or_default().sync_agents(&[&state.root]);view.state=Some(state);
                view.panes.show(crate::panes::Tab{workspace:"root".into(),id:"root".into()});
                let (source,input)=crate::terminal_input::with_input(gpui_cn::terminal::FixtureSource::new("src/main.rs:2:3"));
                let terminal=cx.new(|cx|TerminalState::new(source,Default::default(),window,cx));
                let stream=daemon::TerminalStream {resize:std::sync::mpsc::channel().0,output:std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),live_output:std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true))};
                view.terminals.insert("root".into(),Session::new(terminal,stream,false,input,cx,|_,_|{}));
                view.diff=Some(serde_json::from_value(serde_json::json!({"stat":{"files":1,"insertions":3,"deletions":0},"files":[{"path":"src/main.rs","insertions":3,"deletions":0,"untracked":true}]})).unwrap());
                view
            });captured.replace(Some(project.clone()));Root::new(project,window,cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("diff-file-src/main.rs", cx);
            assert!(project.read(cx).files.is_empty());
            window.click_with_modifiers(
                "diff-file-src/main.rs",
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
                cx,
            );
            assert_eq!(project.read(cx).files.len(), 1);
            project.update(cx, |view, cx| view.select_tab("root", window, cx));
            window.render_frame(cx);
            window.render_frame(cx);
            let position = window.find("terminal-root").bounds().origin + point(px(35.), px(12.));
            assert_eq!(
                project.read(cx).terminals["root"]
                    .path_at(position, window, cx)
                    .as_deref(),
                Some("src/main.rs:2:3")
            );
            window.click_with_options(
                "terminal-root",
                ClickOptions::new()
                    .with_offset(point(px(35.), px(12.)))
                    .with_modifiers(Modifiers {
                        platform: true,
                        ..Default::default()
                    }),
                cx,
            );
            assert!(
                project
                    .read(cx)
                    .panes
                    .active()
                    .unwrap()
                    .id
                    .starts_with("file:")
            );
            let viewer = project.read(cx).files.values().next().unwrap().clone();
            assert_eq!(viewer.read(cx).requested_position(cx), Some((2, 3)));
        })
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
