use super::*;
use crate::short_text::{Limit, clip};
use crate::ui::kit::ErrorMark;
use gpui_kit::base::TextView;
use std::path::Path;

#[derive(Default)]
pub(super) struct Specs {
    loaded: Option<Result<Documents, String>>,
    loading: bool,
    request: u64,
    pub(super) refresh: bool,
}

struct Entry {
    task: String,
    title: String,
    document: Result<daemon::SpecDocument, String>,
}

struct Documents {
    repo: String,
    entries: Vec<Entry>,
}

fn read_specs(endpoint: &Endpoint, report: &WorkspaceReport) -> Result<Documents, String> {
    #[derive(Deserialize)]
    struct Project {
        repo: String,
    }
    let project: Project = daemon::request_json(endpoint, "GET", "/api/state", None)?;
    let mut tasks = report
        .agents
        .iter()
        .map(|agent| {
            let task: Result<TaskInfo, String> = daemon::request_json(
                endpoint,
                "GET",
                &format!("/api/tasks/{}", daemon::path_segment(&agent.task)),
                None,
            );
            let task = task.and_then(|task| {
                if task.id == agent.task {
                    Ok(task)
                } else {
                    Err("The daemon returned another task's details".into())
                }
            });
            (agent, task)
        })
        .collect::<Vec<_>>();
    tasks.sort_by_key(|(agent, task)| {
        (
            agent.task != report.id,
            task.as_ref()
                .map(|task| task.dispatched_at.unwrap_or(task.created_at))
                .unwrap_or(u64::MAX),
        )
    });
    let entries = tasks
        .into_iter()
        .filter_map(|(agent, task)| {
            let (title, document) = match task {
                Ok(task) => {
                    task.spec_file.as_ref()?;
                    (task.title, daemon::task_spec(endpoint, &task.id))
                }
                Err(error) => (agent.title.clone(), Err(error)),
            };
            Some(Entry {
                task: agent.task.clone(),
                title,
                document,
            })
        })
        .collect();
    Ok(Documents {
        repo: project.repo,
        entries,
    })
}

impl ReportView {
    fn fetch_specs(&mut self, report: &WorkspaceReport, cx: &mut Context<Self>) {
        self.specs.loading = true;
        self.specs.refresh = false;
        self.specs.request = self.specs.request.wrapping_add(1);
        let request = self.specs.request;
        let generation = self.generation;
        let endpoint = self.endpoint.clone();
        let report = report.clone();
        let workspace = report.id.clone();
        let updates = crate::settings::background(move || read_specs(&endpoint, &report));
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation
                        || view.workspace_id() != Some(workspace.as_str())
                        || view.specs.request != request
                    {
                        return;
                    }
                    view.specs.loading = false;
                    view.specs.loaded = Some(result);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn specs_page(
        &mut self,
        report: &WorkspaceReport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if !self.specs.loading && (self.specs.loaded.is_none() || self.specs.refresh) {
            self.fetch_specs(report, cx);
        }
        div()
            .id("report-spec-scroll")
            .test_support()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(SPACE_3))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_3 * 2.))
                    .when(self.specs.loading, |body| {
                        body.child(spec_status("report-spec-loading", "Loading specs…"))
                    })
                    .when_some(self.specs.loaded.as_ref(), |body, loaded| match loaded {
                        Ok(documents) if documents.entries.is_empty() => {
                            body.child(spec_status("report-spec-empty", "No task spec"))
                        }
                        Ok(documents) => body.children(documents.entries.iter().map(|entry| {
                            spec_section(
                                entry,
                                &documents.repo,
                                cx.listener(|view, _, _, cx| {
                                    view.specs.refresh = true;
                                    cx.notify();
                                }),
                            )
                        })),
                        // The page control shows the ⚠ and ↻.
                        Err(_) => body,
                    }),
            )
    }
}

fn spec_status(id: &'static str, text: &'static str) -> impl IntoElement {
    muted(text)
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(text)
}

impl ReportView {
    /// The ⚠ and ↻ for specs that failed to load, after the page control.
    pub(super) fn spec_load_mark(&self, cx: &mut Context<Self>) -> Option<ErrorMark> {
        let Some(Err(error)) = &self.specs.loaded else {
            return None;
        };
        Some(ErrorMark::new("report-spec-error", error.clone()).retry(
            "report-spec-retry",
            "Retry loading specs",
            cx.listener(|view, _, _, cx| {
                view.specs.refresh = true;
                cx.notify();
            }),
        ))
    }
}

/// One task's spec. A spec that failed to load shows its ⚠ and the page's ↻
/// after its title.
fn spec_section(
    entry: &Entry,
    repo: &str,
    retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let title = clip(&entry.title, Limit::Row);
    let header = div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_2))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "report-spec-title-{}",
                            entry.task
                        )))
                        .test_support()
                        .role(Role::Heading)
                        .aria_level(1)
                        .aria_label(title.clone())
                        .min_w_0()
                        .text_ellipsis()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .children(entry.document.as_ref().err().map(|error| {
                    ErrorMark::new(
                        SharedString::from(format!("report-spec-error-{}", entry.task)),
                        error.clone(),
                    )
                    .retry(
                        SharedString::from(format!("report-spec-retry-{}", entry.task)),
                        "Retry loading specs",
                        retry,
                    )
                })),
        );
    let section = div()
        .id(SharedString::from(format!("report-spec-{}", entry.task)))
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(SPACE_2));
    let Ok(document) = &entry.document else {
        return section.child(header);
    };
    let path = Path::new(repo).join(&document.path);
    let editor = path.clone();
    let copy = path.clone();
    let reveal = path.clone();
    let header = header
        .child(
            Button::new(SharedString::from(format!(
                "report-spec-editor-{}",
                entry.task
            )))
            .ghost()
            .label("Open in editor")
            .icon(Icon::from(IconName::ExternalLink).size(px(ICON)))
            .accessibility_label("Open in editor")
            .h(px(CONTROL))
            .px(px(SPACE_2))
            .on_click(move |_, window, cx| {
                crate::file_viewer::path_actions::open_in_editor(editor.clone(), window, cx)
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "report-spec-copy-{}",
                entry.task
            )))
            .ghost()
            .w(px(CONTROL))
            .h(px(CONTROL))
            .icon(Icon::from(IconName::Copy).size(px(ICON)))
            .accessibility_label("Copy path")
            .tooltip("Copy path")
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    copy.to_string_lossy().into_owned(),
                ));
            }),
        )
        .child(
            Button::new(SharedString::from(format!(
                "report-spec-reveal-{}",
                entry.task
            )))
            .ghost()
            .w(px(CONTROL))
            .h(px(CONTROL))
            .icon(Icon::from(IconName::FolderOpen).size(px(ICON)))
            .accessibility_label("Reveal in Finder")
            .tooltip("Reveal in Finder")
            .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
        );
    section
        .child(crate::file_viewer::path_actions::context_menu(
            format!("report-spec-path-{}", entry.task),
            path.clone(),
            path,
            header,
        ))
        .child(
            div()
                .id(SharedString::from(format!(
                    "report-spec-body-{}",
                    entry.task
                )))
                .test_support()
                .role(Role::Document)
                .aria_label(document.body.clone())
                .min_w_0()
                .child(
                    TextView::markdown(
                        SharedString::from(format!("report-spec-markdown-{}", entry.task)),
                        document.body.clone(),
                    )
                    .style(crate::file_viewer::markdown_style())
                    .selectable(true),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use serde_json::json;

    fn report() -> WorkspaceReport {
        serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap()
    }

    fn serve(
        responses: Vec<(String, &'static str, serde_json::Value)>,
    ) -> (Endpoint, std::thread::JoinHandle<()>) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint =
            Endpoint::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            for (path, status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 2048];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                assert!(String::from_utf8_lossy(&request).starts_with(&format!("GET {path} ")));
                let body = body.to_string();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (endpoint, server)
    }

    fn document(task: &str) -> daemon::SpecDocument {
        daemon::SpecDocument {
            id: format!("spec-{task}"),
            title: "Spec metadata title".into(),
            status: Some("active".into()),
            path: format!(".treadle/tasks/settled/{task}-2.md"),
            body: format!("## Request\n\nRead **{task}** after settling."),
        }
    }

    #[test]
    fn specs_follow_run_order_and_keep_the_endpoint_settled_path() {
        let mut report = report();
        report.id = "owner".into();
        let template = report.agents[0].clone();
        report.agents = ["later", "owner", "earlier"]
            .map(|task| AgentReport {
                task: task.into(),
                ..template.clone()
            })
            .into();
        let mut responses = vec![("/api/state".into(), "200 OK", json!({"repo":"/repo"}))];
        for (id, created, dispatched) in [("later", 1, 30), ("owner", 2, 50), ("earlier", 3, 10)] {
            responses.push((
                format!("/api/tasks/{id}"),
                "200 OK",
                json!({"id":id,"title":format!("Task {id}"),"status":"done","has_terminal":false,
                    "created_at":created,"dispatched_at":dispatched,"settled":true,
                    "spec_file":format!(".treadle/tasks/{id}.md")}),
            ));
        }
        for id in ["owner", "earlier", "later"] {
            let document = document(id);
            responses.push((
                format!("/api/tasks/{id}/spec"),
                "200 OK",
                json!({"id":document.id,"title":document.title,"status":document.status,
                    "path":document.path,"body":document.body}),
            ));
        }
        let (endpoint, server) = serve(responses);
        let documents = read_specs(&endpoint, &report).unwrap();
        server.join().unwrap();
        assert_eq!(documents.repo, "/repo");
        assert_eq!(
            documents
                .entries
                .iter()
                .map(|entry| entry.task.as_str())
                .collect::<Vec<_>>(),
            ["owner", "earlier", "later"]
        );
        let owner = &documents.entries[0];
        assert_eq!(owner.title, "Task owner");
        assert_eq!(
            owner.document.as_ref().unwrap().path,
            ".treadle/tasks/settled/owner-2.md"
        );
    }

    #[test]
    fn tasks_without_specs_are_omitted_and_fetch_errors_stay_with_their_task() {
        let mut report = report();
        report.id = "owner".into();
        let template = report.agents[0].clone();
        report.agents = ["owner", "broken", "readable"]
            .map(|task| AgentReport {
                task: task.into(),
                ..template.clone()
            })
            .into();
        let mut responses = vec![("/api/state".into(), "200 OK", json!({"repo":"/repo"}))];
        for (id, spec, dispatched) in [
            ("owner", None, 1),
            ("broken", Some("broken.md"), 2),
            ("readable", Some("readable.md"), 3),
        ] {
            responses.push((
                format!("/api/tasks/{id}"),
                "200 OK",
                json!({
                    "id":id,"title":format!("Task {id}"),"status":"done","has_terminal":false,
                    "dispatched_at":dispatched,"spec_file":spec
                }),
            ));
        }
        let document = document("readable");
        responses.extend([
            (
                "/api/tasks/broken/spec".into(),
                "400 Bad Request",
                json!({"error":"line 6: invalid task status"}),
            ),
            (
                "/api/tasks/readable/spec".into(),
                "200 OK",
                json!({"id":document.id,"title":document.title,
                "status":document.status,"path":document.path,"body":document.body}),
            ),
        ]);
        let (endpoint, server) = serve(responses);
        let documents = read_specs(&endpoint, &report).unwrap();
        server.join().unwrap();
        assert_eq!(
            documents
                .entries
                .iter()
                .map(|entry| entry.task.as_str())
                .collect::<Vec<_>>(),
            ["broken", "readable"]
        );
        assert!(
            documents.entries[0]
                .document
                .as_ref()
                .err()
                .unwrap()
                .contains("line 6: invalid task status")
        );
        assert_eq!(
            documents.entries[1].document.as_ref().unwrap().body,
            document.body
        );

        report.agents.truncate(1);
        let (endpoint, server) = serve(vec![
            ("/api/state".into(), "200 OK", json!({"repo":"/repo"})),
            (
                "/api/tasks/owner".into(),
                "200 OK",
                json!({"id":"owner","title":"No spec","status":"done","has_terminal":false}),
            ),
        ]);
        assert!(read_specs(&endpoint, &report).unwrap().entries.is_empty());
        server.join().unwrap();
    }

    #[gpui_kit::test]
    fn specs_render_an_empty_line_or_each_tasks_readable_error(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report = report();
        let mut entity = None;
        let window = cx.open_window(size(px(780.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view =
                    ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    ..Default::default()
                });
                view.pages.insert(report.id.clone(), Page::Spec);
                view.report = Some(report);
                view.specs.loaded = Some(Ok(Documents {
                    repo: "/repo".into(),
                    entries: vec![],
                }));
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("report-spec-empty").label(),
                Some("No task spec")
            );
            assert!(window.find_all_by_role(Role::Heading).is_empty());
            assert!(window.try_find("report-spec-retry").is_none());
            view.update(cx, |view, cx| {
                view.specs.loaded = Some(Ok(Documents {
                    repo: "/repo".into(),
                    entries: vec![
                        Entry {
                            task: "broken".into(),
                            title: "Failed task".into(),
                            document: Err("line 6: invalid task status".into()),
                        },
                        Entry {
                            task: "readable".into(),
                            title: "Readable task".into(),
                            document: Ok(document("readable")),
                        },
                    ],
                }));
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("report-spec-empty").is_none());
            assert_eq!(
                window.find("report-spec-error-broken").label(),
                Some("Error: line 6: invalid task status")
            );
            assert_eq!(
                window.find("report-spec-body-readable").label(),
                Some(document("readable").body.as_str())
            );
            assert!(
                window.find("report-spec-title-broken").bounds().top()
                    < window.find("report-spec-title-readable").bounds().top()
            );
            assert!(window.try_find("report-spec-copy-broken").is_none());
            assert_eq!(
                window.find("report-spec-retry-broken").label(),
                Some("Retry loading specs")
            );
            assert!(
                window.find("report-spec-error-broken").bounds().left()
                    >= window.find("report-spec-title-broken").bounds().right(),
                "the ⚠ follows the spec title"
            );
            view.update(cx, |view, cx| {
                view.specs.loaded = Some(Err("Connection refused".into()));
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("report-spec-error").label(),
                Some("Error: Connection refused")
            );
            assert!(
                window.find("report-spec-error").bounds().left()
                    >= window.find("report-page-Files").bounds().right(),
                "the ⚠ follows the page control"
            );
            window.click("report-spec-retry", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("report-spec-loading").label(),
                Some("Loading specs…")
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn live_and_settled_reports_offer_specs_with_markdown_and_real_path_actions(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        for settled in [false, true] {
            let mut report = report();
            report.id = "owner".into();
            let long_title = "Task title ".repeat(20);
            let mut entity = None;
            let window = cx.open_window(size(px(780.), px(700.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut view =
                        ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                    view.task = Some(TaskInfo {
                        id: report.id.clone(),
                        settled,
                        ..Default::default()
                    });
                    view.report = Some(report.clone());
                    view.specs.loaded = Some(Ok(Documents {
                        repo: "/repo".into(),
                        entries: vec![Entry {
                            task: "owner".into(),
                            title: long_title.clone(),
                            document: Ok(document("owner")),
                        }],
                    }));
                    view
                });
                entity = Some(view.clone());
                gpui_kit::base::Root::new(view, window, cx)
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    Page::ALL.map(Page::label),
                    ["Summary", "Spec", "Agents", "Commits", "Files"]
                );
                window.click("report-page-Spec", cx);
                window.render_frame(cx);
                assert_eq!(entity.as_ref().unwrap().read(cx).page(), Page::Spec);
                assert_eq!(
                    window.find("report-spec-title-owner").label(),
                    Some(clip(&long_title, Limit::Row).as_str())
                );
                assert_eq!(
                    window.find("report-spec-body-owner").label(),
                    Some(document("owner").body.as_str())
                );
                assert!(window.try_find("dispatch-spec").is_none());
                assert_eq!(
                    window.find("report-spec-editor-owner").label(),
                    Some("Open in editor")
                );
                assert_eq!(
                    window.find("report-spec-reveal-owner").label(),
                    Some("Reveal in Finder")
                );
                window.click("report-spec-copy-owner", cx);
                assert_eq!(
                    cx.read_from_clipboard().unwrap().text().as_deref(),
                    Some("/repo/.treadle/tasks/settled/owner-2.md")
                );
                window.right_click("report-spec-title-owner", cx);
                window.render_frame(cx);
                assert_eq!(
                    window
                        .find_all_by_role(Role::MenuItem)
                        .into_iter()
                        .map(|item| item.label().unwrap().to_owned())
                        .collect::<Vec<_>>(),
                    ["Copy path", "Reveal in Finder", "Open in editor"]
                );
                window.press("escape", cx);
            })
            .unwrap();
        }
    }
}
