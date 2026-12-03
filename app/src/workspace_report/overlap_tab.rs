use super::*;
use crate::ui::kit::ErrorMark;

pub(super) struct Target {
    pub peer: String,
    pub name: String,
}

pub(crate) struct ShowConflictFile {
    pub workspace: String,
    pub path: String,
}
impl EventEmitter<ShowConflictFile> for ReportView {}

pub(crate) struct ShowOverlap {
    pub workspace: String,
    pub peer: String,
}
impl EventEmitter<ShowOverlap> for ReportView {}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    #[gpui_kit::test]
    fn overlap_view_tracks_live_context_without_report_pages(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut handle = None;
        let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::unix("/tmp/t439-overlap-test.sock"), cx);
                view.set_overlap_target("t247".into(), "report-pages".into());
                view.task = Some(TaskInfo {
                    id: "owner".into(),
                    workspace_status: crate::workspaces::collision_test_status(),
                    ..Default::default()
                });
                view
            });
            handle = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = handle.unwrap();
        let opened = Rc::new(Cell::new(false));
        let seen = opened.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, event: &ShowConflictFile, _| {
                assert_eq!(event.workspace, "owner");
                assert_eq!(event.path, "src/daemon/views.rs");
                seen.set(true);
            })
            .detach();
        });
        view.update(cx, |view, cx| {
            let mut report: WorkspaceReport =
                serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
            report.files = vec![DiffFile {
                path: "src/daemon/views.rs".into(),
                insertions: 12,
                deletions: 3,
                untracked: false,
                note: None,
            }];
            view.report = Some(report);
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("overlap-heading").label(),
                Some("Conflict with report-pages")
            );
            assert!(window.try_find("report-page-Summary").is_none());
            assert_eq!(
                window.find("overlap-file-src/daemon/views.rs").label(),
                Some("src/daemon/views.rs · +12 −3")
            );
            window.click("overlap-file-src/daemon/views.rs", cx);
        })
        .unwrap();
        assert!(opened.get());
        for (fingerprint, told, at, disabled) in [
            ("first", None, None, false),
            ("first", Some("first"), Some(now_ms() - 60_000), true),
            ("changed", Some("first"), Some(now_ms() - 60_000), false),
        ] {
            view.update(cx, |view, cx| {
                let context = &mut view.task.as_mut().unwrap().workspace_status.context[0];
                context.fingerprint = Some(fingerprint.into());
                context.told_fingerprint = told.map(str::to_owned);
                context.told_at = at;
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.find("overlap-tell-agent").disabled() == Some(true),
                    disabled
                );
            })
            .unwrap();
        }
        view.update(cx, |view, cx| {
            assert!(view.live_overlap("t247").is_some());
            assert!(view.live_overlap("another-peer").is_none());
            let context = &mut view.task.as_mut().unwrap().workspace_status.context[0];
            context.conflict = false;
            context.summary = "Same file; merges cleanly".into();
            assert!(!view.has_overlap_conflict());
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("overlap-heading").label(),
                Some("Overlap with report-pages")
            );
            assert!(window.try_find("overlap-ignore").is_none());
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.task.as_mut().unwrap().workspace_status.context.clear();
            // A retained report must not resurrect a cleared live conflict.
            view.report =
                Some(serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap());
            assert!(view.live_overlap("t247").is_none());
            assert!(view.pages.is_empty());
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("overlap-heading").label(),
                Some("No conflict with report-pages now")
            );
            assert!(window.try_find("overlap-ignore").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn overlap_actions_keep_pending_failures_and_existing_mutations(cx: &mut TestAppContext) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (sent, requests) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(&mut socket);
                reader.read_line(&mut request).unwrap();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header == "\r\n" || header.is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:")
                    {
                        length = value.trim().parse::<usize>().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let body = r#"{"error":"Rejected by overlap fixture"}"#;
                write!(socket, "HTTP/1.1 409 Conflict\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                sent.send(request).unwrap();
            }
        });
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut handle = None;
        let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(endpoint, cx);
                view.set_overlap_target("t247".into(), "report-pages".into());
                view.task = Some(TaskInfo {
                    id: "owner".into(),
                    workspace_status: crate::workspaces::collision_test_status(),
                    ..Default::default()
                });
                view
            });
            handle = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = handle.unwrap();
        for (button, path) in [
            ("overlap-tell-agent", "/api/tasks/owner/overlaps/t247/tell"),
            (
                "report-resolve-t247",
                "/api/tasks/owner/overlaps/t247/resolve",
            ),
            ("overlap-ignore", "/api/tasks/owner/overlaps/t247/ignore"),
            (
                "report-cancel-shared-t247",
                "/api/tasks/owner/shared-part/cancel",
            ),
        ] {
            view.update(cx, |view, cx| {
                view.overlap_actions.errors.clear();
                view.error = None;
                view.task.as_mut().unwrap().workspace_status.context[0].fingerprint =
                    Some("current".into());
                if button.contains("cancel") {
                    let context = &mut view.task.as_mut().unwrap().workspace_status.context[0];
                    context.resolve_pending = true;
                    context.shared_part = Some(crate::workspace_status::SharedPart {
                        branch: "shared/a".into(),
                        commit: "abc".into(),
                        base_task: "owner".into(),
                        state: "checking".into(),
                        summary: String::new(),
                        log: String::new(),
                    });
                }
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.click(button, cx);
                window.render_frame(cx);
                assert_eq!(window.find(button).disabled(), Some(true));
            })
            .unwrap();
            assert_eq!(
                requests.recv_timeout(crate::test_wait::LIMIT).unwrap(),
                format!("POST {path} HTTP/1.0\r\n")
            );
            let deadline = crate::test_wait::deadline();
            while view.read_with(cx, |view, _| {
                !view.overlap_actions.pending.is_empty() || view.shared_cancelling.is_some()
            }) && Instant::now() < deadline
            {
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(10));
            }
            view.read_with(cx, |view, _| {
                assert!(view.overlap_actions.pending.is_empty());
                assert!(view.shared_cancelling.is_none());
                let error = view
                    .error
                    .as_ref()
                    .or_else(|| view.overlap_actions.errors.get("t247"))
                    .unwrap();
                assert!(
                    error.contains("Rejected by overlap fixture"),
                    "{button}: {error}"
                );
                assert_eq!(view.workspace_id(), Some("owner"));
            });
        }
        server.join().unwrap();
    }

    #[gpui_kit::test]
    fn report_polls_refresh_overlap_paths_and_counts_without_selecting_report_files(
        cx: &mut TestAppContext,
    ) {
        use std::io::{BufRead, BufReader, Write};
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            for (path, insertions) in [("first.rs", 1), ("second.rs", 8)] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut request = String::new();
                BufReader::new(&mut socket).read_line(&mut request).unwrap();
                assert_eq!(request, "GET /api/tasks/owner/diff?all=true HTTP/1.0\r\n");
                let body = serde_json::json!({
                    "files":[{"path":path,"insertions":insertions,"deletions":2,"untracked":false}],
                    "conflicts":[{"path":path,"with":"t247","hunks":[]}],"patch":""
                })
                .to_string();
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut handle = None;
        let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(endpoint, cx);
                view.set_overlap_target("t247".into(), "report-pages".into());
                view.task = Some(TaskInfo {
                    id: "owner".into(),
                    workspace_status: crate::workspaces::collision_test_status(),
                    ..Default::default()
                });
                view
            });
            handle = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = handle.unwrap();
        for (path, insertions) in [("first.rs", 1), ("second.rs", 8)] {
            view.update(cx, |view, cx| {
                view.task.as_mut().unwrap().workspace_status.context[0].paths = vec![path.into()];
                let mut report: WorkspaceReport =
                    serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
                report.id = "owner".into();
                view.report = Some(view.accept_loaded(LoadedReport {
                    report,
                    details: vec![],
                    activity: None,
                }));
                assert_eq!(view.page(), Page::Summary);
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
            let deadline = crate::test_wait::deadline();
            while view.read_with(cx, |view, _| {
                view.overlap_conflict_paths("t247")
                    .is_none_or(|paths| !paths.contains(path))
            }) && Instant::now() < deadline
            {
                cx.run_until_parked();
                std::thread::sleep(Duration::from_millis(10));
            }
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window
                        .find(SharedString::from(format!("overlap-file-{path}")))
                        .label(),
                    Some(format!("{path} · +{insertions} −2").as_str())
                );
                if path == "second.rs" {
                    assert!(window.try_find("overlap-file-first.rs").is_none());
                }
            })
            .unwrap();
        }
        server.join().unwrap();
    }
}

impl ReportView {
    pub(crate) fn has_overlap_conflict(&self) -> bool {
        self.overlap_target.as_ref().is_some_and(|target| {
            self.live_overlap(&target.peer)
                .is_some_and(|item| item.conflict)
        })
    }

    pub(crate) fn set_overlap_target(&mut self, peer: String, name: String) {
        self.overlap_target = Some(Target { peer, name });
    }

    pub(super) fn overlap_tab(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let files = self.overlap_diff_files(cx);
        let target = self.overlap_target.as_ref().unwrap();
        let name = self.overlap_names.get(&target.peer).unwrap_or(&target.name);
        let item = self.live_overlap(&target.peer);
        let heading = if item.as_ref().is_some_and(|item| item.conflict) {
            format!("Conflict with {name}")
        } else if item.is_some() {
            format!("Overlap with {name}")
        } else {
            format!("No conflict with {name} now")
        };
        let mut body = div()
            .id("overlap-tab")
            .test_support()
            .w_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .p(px(SPACE_3))
            .gap(px(SPACE_2));
        if self.task.is_none() {
            return body.child(muted("Loading overlap…")).into_any_element();
        }
        let mut header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(
                        section_heading(heading.clone())
                            .min_w_0()
                            .id("overlap-heading")
                            .role(Role::Label)
                            .aria_label(heading)
                            .test_support(),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| ErrorMark::new("overlap-error", error)),
                    ),
            );
        if let Some(item) = &item {
            let requested = item.clone();
            header = header
                .child(
                    Button::new("overlap-tell-agent")
                        .outline()
                        .label("Tell agent")
                        .accessibility_label("Tell agent")
                        .disabled(
                            !item.can_tell || self.overlap_actions.pending.contains(&item.peer),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.tell_overlap(requested.clone(), cx)
                        })),
                )
                // With no Resolve or Ignore showing, a failed action follows
                // Tell agent.
                .children(
                    (!(item.conflict || item.pending))
                        .then(|| self.overlap_actions.errors.get(&item.peer).cloned())
                        .flatten()
                        .map(|error| ErrorMark::new("overlap-peer-error", error)),
                );
        }
        body = body.child(header);
        if let Some(item) = item {
            body = body.child(muted(if item.conflict {
                "Will conflict"
            } else {
                item.state.as_str()
            }));
            let workspace = self.task.as_ref().unwrap().id.clone();
            let paths = self
                .overlap_conflict_paths(&item.peer)
                .unwrap_or_else(|| item.paths.clone());
            for path in &paths {
                let counts = files.iter().find(|file| file.path == *path);
                let label = counts
                    .map(|file| format!("{path} · +{} −{}", file.insertions, file.deletions))
                    .unwrap_or_else(|| path.clone());
                let mut row = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .text_size(px(UI_TEXT))
                    .text_color(rgb(TEXT))
                    .gap(px(SPACE_2))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(path.clone()),
                    );
                if let Some(file) = counts {
                    row = row
                        .child(
                            div()
                                .flex_none()
                                .text_color(row_ink(GREEN))
                                .child(format!("+{}", file.insertions)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(row_ink(RED))
                                .child(format!("−{}", file.deletions)),
                        );
                }
                let workspace = workspace.clone();
                let path = path.clone();
                body = body.child(
                    Button::new(SharedString::from(format!("overlap-file-{path}")))
                        .ghost()
                        .w_full()
                        .flex_col()
                        .items_stretch()
                        .h_auto()
                        .justify_start()
                        .rounded_none()
                        .px(px(SPACE_2))
                        .py(px(SPACE_2))
                        .accessibility_label(label)
                        .child(row)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ShowConflictFile {
                                workspace: workspace.clone(),
                                path: path.clone(),
                            });
                        })),
                );
            }
            let pending = item.pending || self.overlap_actions.pending.contains(&item.peer);
            let ignore = item.clone();
            let peer_error = || {
                self.overlap_actions
                    .errors
                    .get(&item.peer)
                    .cloned()
                    .map(|error| ErrorMark::new("overlap-peer-error", error))
            };
            if item.conflict && item.state != "Fixed at merge" {
                body = body.child(muted(item.state.clone()));
            }
            if item.conflict || item.pending {
                body = body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(SPACE_2))
                        .child(self.overlap_controls(&item, cx))
                        .children(item.conflict.then(|| {
                            Button::new("overlap-ignore")
                                .ghost()
                                .label("Ignore")
                                .disabled(pending || self.shared_cancelling.is_some())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.ignore_overlap(ignore.clone(), cx)
                                }))
                        }))
                        .children(peer_error()),
                );
            }
            body = body.child(muted(
                item.told_at
                    .map(|at| format!("Told {}", relative(Some(at), now_ms())))
                    .unwrap_or_else(|| {
                        if item.tell_requested {
                            "Waiting for delivery"
                        } else {
                            "Agent not told yet"
                        }
                        .into()
                    }),
            ));
        }
        div()
            .id("overlap-tab-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(body)
            .into_any_element()
    }
}
