use super::*;
use gpui_kit::base::Selectable as _;
use gpui_kit::component::input::{Editor, EditorState};

#[derive(Default)]
pub(super) struct LastScreen {
    request: u64,
    show_steps: bool,
    task: Option<String>,
    loading: bool,
    error: Option<String>,
    text: String,
    editor: Option<Entity<EditorState>>,
}

#[derive(Deserialize)]
struct Screen {
    id: String,
    lines: Vec<String>,
}

fn read_screen(endpoint: &Endpoint, task: &str) -> Result<String, daemon::RequestError> {
    let screen: Screen = daemon::request_json_coded(
        endpoint,
        "GET",
        &format!(
            "/api/terminals/{}/screen?lines=10000&scrollback=10000",
            daemon::path_segment(task)
        ),
        None,
    )?;
    if screen.id != task {
        return Err(daemon::RequestError::new(
            "The daemon returned another agent's screen",
        ));
    }
    Ok(screen.lines.join("\n"))
}

fn screen_error(error: daemon::RequestError) -> String {
    match error.code.as_deref() {
        Some("not_found") => "Not retained for this workspace".into(),
        _ => error.to_string(),
    }
}

impl ReportView {
    fn select_screen(&mut self, task: String, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.screen.request.wrapping_add(1);
        self.screen = LastScreen {
            request,
            task: Some(task.clone()),
            loading: true,
            ..Default::default()
        };
        let endpoint = self.endpoint.clone();
        let generation = self.generation;
        let requested = task.clone();
        let updates = crate::settings::background(move || {
            read_screen(&endpoint, &requested).map_err(screen_error)
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    if view.generation != generation
                        || view.screen.request != request
                        || view.screen.task.as_deref() != Some(&task)
                    {
                        return;
                    }
                    view.screen.loading = false;
                    match result {
                        Ok(text) if !text.trim().is_empty() => {
                            view.screen.text = text.clone();
                            view.screen.editor = Some(cx.new(|cx| {
                                let mut editor = EditorState::new(window, cx)
                                    .language("text")
                                    .line_number(false)
                                    .soft_wrap(false)
                                    .default_value(text);
                                editor.set_readonly(true, cx);
                                editor
                            }));
                        }
                        Ok(_) => view.screen.error = Some("Not retained for this workspace".into()),
                        Err(error) => {
                            view.screen.error = Some(error);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn agents_page(
        &mut self,
        report: &WorkspaceReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runs = &report.agents;
        if self.screen.task.is_none()
            && let Some(agent) = runs.first()
        {
            self.select_screen(agent.task.clone(), window, cx);
        }
        let mut list = div()
            .id("report-agent-list")
            .w(px(320.))
            .max_w(gpui_kit::relative(0.45))
            .min_w_0()
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(BORDER));
        let members: Vec<_> = self.agents.iter().collect();
        for agent in runs {
            let task = members.iter().copied().find(|task| task.id == agent.task);
            let label = task
                .map(|task| crate::workspaces::numbered_agent_label(task, &members))
                .unwrap_or_else(|| {
                    agent
                        .profile
                        .clone()
                        .or(agent.agent.clone())
                        .unwrap_or_else(|| "Agent".into())
                });
            let role = if task.is_some_and(|task| task.review_of.is_some()) {
                "Review"
            } else if task.is_some_and(|task| task.stage.is_some()) {
                "Stage"
            } else {
                "Agent"
            };
            let own = task
                .map(crate::workspaces::agent_presentation)
                .unwrap_or_else(|| agent.workspace_status.agent(&agent.task));
            let fallback = TaskInfo {
                id: agent.task.clone(),
                agent: agent.agent.clone(),
                status: own.key.clone(),
                workspace_status: agent.workspace_status.clone(),
                ..Default::default()
            };
            let id = agent.task.clone();
            let selected = self.screen.task.as_deref() == Some(&agent.task);
            let description = format!(
                "{} · {label} · {} · {} · {} tokens · {}",
                crate::short_text::clip(&agent.title, crate::short_text::Limit::Row),
                duration(agent.time.total()),
                role,
                tokens(agent.usage.as_ref()),
                own.short_name()
            );
            list = list.child(
                Button::new(SharedString::from(format!("report-agent-{}", agent.task)))
                    .ghost()
                    .w_full()
                    .flex_col()
                    .items_stretch()
                    .h_auto()
                    .justify_start()
                    .rounded_none()
                    .p(px(SPACE_2))
                    .selected(selected)
                    .accessibility_label(description.clone())
                    .tooltip(crate::short_text::clip(
                        &agent.title,
                        crate::short_text::Limit::Tooltip,
                    ))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.select_screen(id.clone(), window, cx)
                    }))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_1))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .child(
                                        report_prose(format!("{label} · {role}"))
                                            .flex_1()
                                            .min_w_0(),
                                    )
                                    .child(status_chip::agent(task.unwrap_or(&fallback))),
                            )
                            .child(muted(format!(
                                "{} · {} tokens",
                                duration(agent.time.total()),
                                tokens(agent.usage.as_ref())
                            )))
                            .child(
                                muted(crate::short_text::clip(
                                    &agent.title,
                                    crate::short_text::Limit::Row,
                                ))
                                .text_ellipsis()
                                .overflow_hidden()
                                .whitespace_nowrap(),
                            ),
                    ),
            );
        }
        if runs.is_empty() {
            list = list.child(muted("No agent runs").p(px(SPACE_3)));
        }
        let text = self.screen.text.clone();
        let mut detail = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(SPACE_3))
                    .py(px(SPACE_2))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("report-agent-details")
                            .ghost()
                            .label(if self.screen.show_steps {
                                "Last screen"
                            } else {
                                "Steps and evidence"
                            })
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.screen.show_steps = !view.screen.show_steps;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("report-copy-screen")
                            .ghost()
                            .label("Copy screen")
                            .disabled(self.screen.editor.is_none())
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                            }),
                    ),
            );
        if self.screen.show_steps {
            let mut selected = report.clone();
            selected
                .agents
                .retain(|agent| self.screen.task.as_deref() == Some(&agent.task));
            let mut details = div()
                .id("report-agent-details-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(SPACE_3));
            if let Some(agent) = selected.agents.first() {
                details = details.child(time_tile(&agent.time));
            }
            detail = detail.child(details.child(self.agent_steps(&selected, window, cx)));
            return div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .overflow_hidden()
                .child(list)
                .child(detail)
                .into_any_element();
        }
        detail = detail.child(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_1))
                .px(px(SPACE_3))
                .pb(px(SPACE_2))
                .child(muted("Last screen · read-only"))
                .children(
                    self.screen
                        .error
                        .clone()
                        .map(|error| crate::ui::kit::ErrorMark::new("report-screen-error", error)),
                ),
        );
        if self.screen.loading {
            detail = detail.child(muted("Loading last screen…").p(px(SPACE_3)));
        }
        if let Some(editor) = &self.screen.editor {
            detail = detail.child(
                div().flex_1().min_h_0().min_w_0().child(
                    Editor::new(editor)
                        .readonly(true)
                        .appearance(false)
                        .aria_label("Read-only last agent screen")
                        .size_full(),
                ),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .overflow_hidden()
            .child(list)
            .child(detail)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use std::io::{BufRead, BufReader, Write};

    #[gpui_kit::test]
    fn agents_page_lists_the_owner_and_its_guest_agents(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        let mut records = Vec::new();
        let template = report.agents[0].clone();
        report.agents = ["merge", "t1", "settle", "spec"]
            .into_iter()
            .map(|id| {
                let mut agent = template.clone();
                agent.task = id.into();
                agent.title = format!("{id} flow");
                records.push(TaskInfo {
                    id: id.into(),
                    title: agent.title.clone(),
                    agent: Some("codex".into()),
                    workspace: (id != "t1").then(|| "t1".into()),
                    ..Default::default()
                });
                agent
            })
            .collect();
        let mut entity = None;
        let window = cx.open_window(size(px(900.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view =
                    ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(records[1].clone());
                view.agents = records;
                view.pages.insert(report.id.clone(), Page::Agents);
                view.report = Some(report);
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-agent-t1").is_some());
            for id in ["merge", "settle", "spec"] {
                assert!(
                    window
                        .try_find(SharedString::from(format!("report-agent-{id}")))
                        .is_some(),
                    "{id} is missing"
                );
            }
            assert_eq!(view.read(cx).screen.task.as_deref(), Some("merge"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn copy_screen_uses_the_text_that_arrived_after_the_loading_frame(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        let mut entity = None;
        let window = cx.open_window(size(px(900.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    status: "hibernated".into(),
                    ..Default::default()
                });
                view.pages.insert(report.id.clone(), Page::Agents);
                view.screen.task = Some(report.agents[0].task.clone());
                view.screen.loading = true;
                view.report = Some(report);
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            view.update(cx, |view, cx| {
                view.screen.text = "Saved screen from the completed read".into();
                view.screen.loading = false;
                view.screen.editor = Some(cx.new(|cx| {
                    let mut editor =
                        EditorState::new(window, cx).default_value(view.screen.text.clone());
                    editor.set_readonly(true, cx);
                    editor
                }));
                cx.notify();
            });
            window.render_frame(cx);
            window.click("report-copy-screen", cx);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("Saved screen from the completed read")
            );
        })
        .unwrap();
        view.update(cx, |view, _| {
            assert_eq!(view.task.as_ref().unwrap().status, "hibernated")
        });
    }

    #[test]
    fn last_screen_uses_only_the_read_endpoint() {
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            assert!(
                request.starts_with("GET /api/terminals/t1/screen?lines=10000&scrollback=10000 ")
            );
            let body = r#"{"id":"t1","lines":["Saved agent output","Still asleep"]}"#;
            write!(
                socket,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        assert_eq!(
            read_screen(&endpoint, "t1").unwrap(),
            "Saved agent output\nStill asleep"
        );
        server.join().unwrap();
    }

    #[test]
    fn not_retained_screen_uses_the_code_instead_of_status_or_wording() {
        for (status, code, message, show_message) in [
            (
                "404 Not Found",
                Some("not_found"),
                "The preview expired",
                false,
            ),
            (
                "409 Conflict",
                Some("conflict"),
                "A resource was not found",
                true,
            ),
            ("404 Not Found", None, "not found", true),
        ] {
            let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
            let endpoint = Endpoint::unix(listener.path());
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                }
                let body = serde_json::json!({"error":message,"code":code}).to_string();
                write!(
                    socket,
                    "HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            let error = screen_error(read_screen(&endpoint, "t1").unwrap_err());
            if show_message {
                assert!(error.contains(message), "{error}");
                assert_ne!(error, "Not retained for this workspace");
            } else {
                assert_eq!(error, "Not retained for this workspace");
            }
            server.join().unwrap();
        }
    }
}
