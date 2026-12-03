use super::*;

pub(crate) fn merge_hint(main_failed: bool, retry: bool) -> &'static str {
    if main_failed {
        "Main is failing checks"
    } else if retry {
        "Retry merge"
    } else {
        "Merge when ready"
    }
}

fn request_reason(path: &str, error: &str) -> String {
    let reason = error.strip_prefix(&format!("{path}: ")).unwrap_or(error);
    if reason.starts_with("HTTP/") {
        reason
            .split_once(": ")
            .map_or(reason, |(_, message)| message)
            .to_owned()
    } else {
        reason.to_owned()
    }
}
use gpui_cn::{ContextMenu, DropdownMenu, MenuEntry, MenuItem, MenuState};
use gpui_kit::base::Selectable as _;
use std::collections::{HashMap, HashSet};

impl EventEmitter<crate::workspace_tabs::ShowCheck> for ReportView {}

pub(super) struct MergeQueue {
    endpoint: Endpoint,
    pending: HashSet<String>,
    errors: HashMap<String, String>,
    failed_actions: HashMap<String, MergeAction>,
    cancel_confirmation: Option<String>,
    menus: HashMap<String, Entity<MenuState>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MergeAction {
    Merge { settle: bool, when_ready: bool },
    Cancel,
}

impl MergeQueue {
    pub(super) fn new(endpoint: Endpoint, _: &mut Context<Self>) -> Self {
        Self {
            endpoint,
            pending: HashSet::new(),
            errors: HashMap::new(),
            failed_actions: HashMap::new(),
            cancel_confirmation: None,
            menus: HashMap::new(),
        }
    }

    fn send(&mut self, id: String, action: MergeAction, cx: &mut Context<Self>) {
        if !self.pending.insert(id.clone()) {
            return;
        }
        self.errors.remove(&id);
        let endpoint = self.endpoint.clone();
        let requested = id.clone();
        let updates = crate::settings::background(move || {
            let (method, body) = match action {
                MergeAction::Cancel => ("DELETE", None),
                MergeAction::Merge { settle, when_ready } => (
                    "POST",
                    Some(serde_json::json!({"settle":settle,"when_ready":when_ready})),
                ),
            };
            let path = format!("/api/tasks/{}/merge", daemon::path_segment(&requested));
            let _record =
                daemon::request_json::<daemon::MergeRecord>(&endpoint, method, &path, body)
                    .map_err(|error| request_reason(&path, &error))?;
            Ok::<_, String>(())
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.pending.remove(&id);
                    match result {
                        Ok(()) => {
                            view.failed_actions.remove(&id);
                        }
                        Err(error) => {
                            view.failed_actions.insert(id.clone(), action);
                            view.errors.insert(id, error);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn cancel(&mut self, id: String, key: String, busy: bool, cx: &mut Context<Self>) {
        if busy {
            self.cancel_confirmation = Some(key);
            cx.notify();
        } else {
            self.send(id, MergeAction::Cancel, cx);
        }
    }

    fn cancel_busy(task: &TaskInfo) -> bool {
        !task.workspace_status.check_slot_wait
            && (task.workspace_status.gate == crate::workspace_status::Gate::Merging
                || task.workspace_status.merge.key == "merging"
                || task.workspace_status.key == "checking" && Self::cancel_available(task))
    }

    fn cancel_available(task: &TaskInfo) -> bool {
        task.workspace_status.merge.position.is_some()
            || matches!(
                task.workspace_status.merge.key.as_str(),
                "armed"
                    | "queued"
                    | "merging"
                    | "held"
                    | "main_failing"
                    | "queue_stopped"
                    | "conflicts"
                    | "check_failed"
            )
    }

    fn decorate_control(
        &mut self,
        task: &TaskInfo,
        key: String,
        prefix: &str,
        control: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let dismiss = owner.clone();
        let confirm = owner.clone();
        let id = task.id.clone();
        let confirm_id = id.clone();
        let open = self.cancel_confirmation.as_deref() == Some(key.as_str());
        let control =
            gpui_kit::base::Popover::new(SharedString::from(format!("{key}-confirmation")))
                .open(open)
                .offset(px(SPACE_1))
                .trigger_with(move |_, _, _| control)
                .on_open_change(move |open, _, cx| {
                    if !open {
                        let _ = dismiss.update(cx, |view, cx| {
                            view.cancel_confirmation = None;
                            cx.notify();
                        });
                    }
                })
                .content(move |_, _, _| {
                    let cancel = owner.clone();
                    let confirm = confirm.clone();
                    let id = confirm_id.clone();
                    div()
                        .w(px(280.))
                        .p(px(SPACE_3))
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .rounded(px(ROW_RADIUS))
                        .text_color(rgb(TEXT))
                        .text_size(px(SMALL_TEXT))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_3))
                        .child("Cancel the running merge check or landing?")
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(SPACE_2))
                                .child(
                                    Button::new("dismiss-cancel-merge")
                                        .ghost()
                                        .label("Keep merging")
                                        .on_click(move |_, _, cx| {
                                            let _ = cancel.update(cx, |view, cx| {
                                                view.cancel_confirmation = None;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("confirm-cancel-merge")
                                        .label("Cancel merge")
                                        .on_click(move |_, _, cx| {
                                            let _ = confirm.update(cx, |view, cx| {
                                                view.cancel_confirmation = None;
                                                view.send(id.clone(), MergeAction::Cancel, cx);
                                            });
                                        }),
                                ),
                        )
                })
                .into_any_element();
        if prefix != "report-merge" || !Self::cancel_available(task) {
            return control;
        }
        let menu_key = format!("{key}-context");
        let menu = self
            .menus
            .entry(menu_key.clone())
            .or_insert_with(|| cx.new(MenuState::new))
            .clone();
        let owner = cx.weak_entity();
        let busy = Self::cancel_busy(task);
        ContextMenu::new(SharedString::from(menu_key), &menu)
            .items(move |_, _| {
                let owner = owner.clone();
                let id = id.clone();
                let key = key.clone();
                vec![
                    MenuItem::new("cancel", "Cancel merge")
                        .on_select(move |_, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.cancel(id.clone(), key.clone(), busy, cx)
                            });
                        })
                        .into(),
                ]
            })
            .child(control)
            .into_any_element()
    }

    fn control(
        &mut self,
        task: &TaskInfo,
        ready: bool,
        prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = task.id.clone();
        let status = &task.workspace_status.merge;
        let held = matches!(status.key.as_str(), "held" | "conflicts" | "check_failed");
        let position = status.position;
        let queued = matches!(status.key.as_str(), "queued" | "merging" | "armed");
        let pending = self.pending.contains(&id);
        let error = self.errors.get(&id);
        let main_failed = status.key == "main_failing";
        let stopped = status.key == "queue_stopped";
        let retry = held || error.is_some() || main_failed || stopped;
        let key = format!("{prefix}-{id}");
        let mut control = div().flex_none().flex().items_center();
        if queued && !retry {
            let armed = status.key == "armed" && position.is_none();
            let group = SharedString::from(format!("{key}-pill"));
            let number = position
                .map(|position| format!("#{position}"))
                .unwrap_or_else(|| {
                    if armed {
                        "Auto".into()
                    } else {
                        status.name.clone()
                    }
                });
            let hint = "Cancel merge";
            let cancel_key = key.clone();
            let busy = Self::cancel_busy(task);
            let control = control
                .group(group.clone())
                .child(
                    Button::new(SharedString::from(format!("{key}-cancel")))
                        .outline()
                        .h(px(CONTROL))
                        .min_w(px(ROW))
                        .px(px(SPACE_2))
                        .rounded_full()
                        .when(prefix == "merge" && !armed, |pill| {
                            pill.bg(transparent_black())
                        })
                        .when(armed, |pill| {
                            pill.selected(true)
                                .bg(rgb(SELECTED))
                                .border_color(rgb(ACCENT))
                                .text_color(rgb(ACCENT))
                        })
                        .disabled(pending)
                        .accessibility_label(hint)
                        .tooltip(hint)
                        .child(
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(armed, |content| {
                                    content.gap(px(SPACE_1)).child(
                                        div()
                                            .relative()
                                            .size(px(ICON))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "{key}-auto-icon"
                                                    )))
                                                    .test_support()
                                                    .group_hover(group.clone(), |style| {
                                                        style.invisible()
                                                    })
                                                    .child(
                                                        Icon::from(IconName::GitMerge)
                                                            .size(px(ICON)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "{key}-cancel-icon"
                                                    )))
                                                    .test_support()
                                                    .absolute()
                                                    .inset_0()
                                                    .invisible()
                                                    .group_hover(group.clone(), |style| {
                                                        style.visible()
                                                    })
                                                    .child(Icon::from(IconName::X).size(px(ICON))),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{key}-position")))
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_label(number.clone())
                                        .when(!armed, |label| {
                                            label.group_hover(group.clone(), |style| {
                                                style.invisible()
                                            })
                                        })
                                        .child(number),
                                )
                                .when(!armed, |content| {
                                    content.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .invisible()
                                            .group_hover(group, |style| style.visible())
                                            .child(Icon::from(IconName::X).size(px(ICON))),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.stop_propagation();
                            view.cancel(id.clone(), cancel_key.clone(), busy, cx);
                        })),
                )
                .into_any_element();
            return self.decorate_control(task, key, prefix, control, cx);
        }
        let label = if retry {
            "Retry"
        } else if ready {
            "Merge"
        } else {
            "Auto"
        };
        let action = match self.failed_actions.get(&id).copied() {
            Some(MergeAction::Cancel) => MergeAction::Cancel,
            Some(MergeAction::Merge { settle, .. }) => MergeAction::Merge {
                settle,
                when_ready: true,
            },
            None => MergeAction::Merge {
                settle: true,
                when_ready: !ready || retry,
            },
        };
        let hint = error
            .map(|reason| {
                format!(
                    "{} · click to retry",
                    crate::short_text::clip(reason, crate::short_text::Limit::Tooltip)
                )
            })
            .unwrap_or_else(|| {
                if stopped {
                    crate::workspace_status::definition("queue_stopped")
                        .name
                        .to_owned()
                } else {
                    merge_hint(main_failed, retry).to_owned()
                }
            });
        static FIXTURE_TOOLTIP_SHOWN: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        let capture_tooltip = prefix == "merge"
            && retry
            && std::env::var_os("TREADLE_FIXTURE_RUN").is_some()
            && std::env::var("TREADLE_FIXTURE_MERGE_TOOLTIP").as_deref() == Ok(id.as_str());
        let icon = if retry {
            IconName::TriangleAlert
        } else {
            IconName::GitMerge
        };
        let ink = if main_failed || stopped || error.is_some() || status.key == "check_failed" {
            RED
        } else {
            AMBER
        };
        let request_id = id.clone();
        let cancel_key = key.clone();
        let busy = Self::cancel_busy(task);
        control = control.child(
            Button::new(SharedString::from(format!("{key}-submit")))
                .outline()
                .h(px(CONTROL))
                .px(px(SPACE_2))
                .when(ready && !retry, |button| button.label(label))
                .when(!ready || retry, |button| {
                    button
                        .rounded_full()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_1))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "{key}-{}-icon",
                                            if retry { "error" } else { "auto" }
                                        )))
                                        .test_support()
                                        .size(px(ICON))
                                        .when(retry, |icon| icon.text_color(rgb(ink)))
                                        .child(Icon::from(icon).size(px(ICON))),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{key}-position")))
                                        .test_support()
                                        .role(Role::Label)
                                        .aria_label(label)
                                        .child(label),
                                ),
                        )
                        .accessibility_label(hint.clone())
                        .tooltip(hint.clone())
                })
                .when(prefix == "merge", |button| button.bg(transparent_black()))
                .disabled(pending)
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    if action == MergeAction::Cancel {
                        view.cancel(request_id.clone(), cancel_key.clone(), busy, cx);
                    } else {
                        view.send(request_id.clone(), action, cx);
                    }
                })),
        );
        if ready && !retry {
            let menu = self
                .menus
                .entry(key.clone())
                .or_insert_with(|| cx.new(MenuState::new))
                .clone();
            let owner = cx.weak_entity();
            control = control.child(
                DropdownMenu::new(SharedString::from(format!("{key}-menu")), &menu)
                    .trigger(
                        Button::new(SharedString::from(format!("{key}-options")))
                            .outline()
                            .h(px(CONTROL))
                            .w(px(CONTROL))
                            .px_0()
                            .when(prefix == "merge", |button| button.bg(transparent_black()))
                            .disabled(pending)
                            .icon(Icon::from(IconName::ChevronDown).size(px(ICON)))
                            .accessibility_label("Merge options"),
                    )
                    .items(move |_, _| {
                        let owner = owner.clone();
                        let id = id.clone();
                        vec![
                            MenuItem::new("keep", "Merge, keep workspace")
                                .on_select(move |_, cx| {
                                    let _ = owner.update(cx, |view, cx| {
                                        view.send(
                                            id.clone(),
                                            MergeAction::Merge {
                                                settle: false,
                                                when_ready: false,
                                            },
                                            cx,
                                        )
                                    });
                                })
                                .into(),
                        ]
                    }),
            );
        }
        let control = control
            .when(capture_tooltip, |control| {
                control.on_prepaint(move |bounds, window, cx| {
                    if FIXTURE_TOOLTIP_SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    let hint = hint.clone();
                    window.defer(cx, move |window, cx| {
                        if let Some(overlay) = gpui_cn::TooltipHost::overlay(window, cx) {
                            let request =
                                gpui_kit::base::TooltipRequest::new(bounds, move |_, cx| {
                                    gpui_cn::Tooltip::build(hint.clone(), cx)
                                })
                                .with_placement(gpui_kit::base::Placement::Bottom)
                                .with_show_delay(std::time::Duration::ZERO);
                            overlay.update(cx, |overlay, cx| {
                                overlay.request_show(request, window, cx)
                            });
                        }
                    });
                })
            })
            .into_any_element();
        self.decorate_control(task, key, prefix, control, cx)
    }
}

impl ReportView {
    pub(super) fn merge_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(task) = &self.task else {
            return div().into_any_element();
        };
        if !task.settled && task.worktree.is_some() && task.workspace_status.key != "merged" {
            let ready = task.workspace_status.merge_available();
            let control = self
                .merges
                .update(cx, |view, cx| view.control(task, ready, "report-merge", cx));
            return div()
                .flex()
                .flex_col()
                .items_end()
                .child(control)
                .into_any_element();
        }
        div().into_any_element()
    }

    pub fn merge_row(
        &self,
        task: &TaskInfo,
        ready: bool,
        selected: bool,
        row: AnyElement,
        cx: &mut App,
    ) -> AnyElement {
        self.merges.update(cx, |view, cx| {
            let control = view.control(task, ready, "merge", cx);
            let row = div()
                .id(SharedString::from(format!("merge-surface-{}", task.id)))
                .test_support()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .pr(px(SPACE_2))
                .when(selected, |row| row.bg(rgb(SELECTED)))
                .when(!selected, |row| row.hover(|style| style.bg(rgb(HOVER))))
                .child(row)
                .child(control);
            if MergeQueue::cancel_available(task) {
                let key = format!("merge-context-{}", task.id);
                let menu = view
                    .menus
                    .entry(key.clone())
                    .or_insert_with(|| cx.new(MenuState::new))
                    .clone();
                let id = task.id.clone();
                let owner = cx.weak_entity();
                let busy = MergeQueue::cancel_busy(task);
                let control_key = format!("merge-{}", task.id);
                ContextMenu::new(SharedString::from(key), &menu)
                    .items(move |_, _| {
                        let id = id.clone();
                        let owner = owner.clone();
                        let control_key = control_key.clone();
                        vec![MenuEntry::from(
                            MenuItem::new("cancel", "Cancel merge").on_select(move |_, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    view.cancel(id.clone(), control_key.clone(), busy, cx)
                                });
                            }),
                        )]
                    })
                    .child(row)
                    .into_any_element()
            } else {
                row.into_any_element()
            }
        })
    }

    pub(super) fn merge_status(
        &self,
        surface: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let task = self.task.as_ref()?;
        let status = &task.workspace_status;
        let label = match status.key.as_str() {
            "held" | "conflicts" | "check_failed" => status.detail.as_str(),
            "checking" | "merge_queued" | "merging" => status
                .name
                .strip_prefix(crate::workspace_status::definition(&status.key).name)
                .unwrap_or(&status.name)
                .trim_start_matches([' ', '·', ':']),
            _ => return None,
        };
        if label.is_empty() {
            return None;
        }
        let workspace = task.id.clone();
        let log = task.merge.as_ref().and_then(|record| record.log.clone());
        Some(
            div()
                .id(SharedString::from(format!("{surface}-merge-status")))
                .test_support()
                .role(Role::Label)
                .aria_label(label.to_owned())
                .text_size(px(UI_TEXT))
                .whitespace_normal()
                .child(
                    Button::new(SharedString::from(format!("{surface}-watch-check")))
                        .ghost()
                        .h_auto()
                        .px_0()
                        .text_color(rgb(status.color()))
                        .label(label.to_owned())
                        .tooltip(status.short_name())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(crate::workspace_tabs::ShowCheck {
                                workspace: workspace.clone(),
                                log: log.clone(),
                            });
                        })),
                ),
        )
    }

    pub(super) fn merge_log(
        &self,
        surface: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let task = self.task.as_ref()?;
        let path = task.merge.as_ref()?.log.clone()?;
        let workspace = task.id.clone();
        Some(
            Button::new(SharedString::from(format!("{surface}-merge-log")))
                .ghost()
                .h_auto()
                .px_0()
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .label("Open check log")
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(crate::workspace_tabs::ShowCheck {
                        workspace: workspace.clone(),
                        log: Some(path.clone()),
                    });
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
    };

    type Requests = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;
    struct FakeDaemon {
        endpoint: Endpoint,
        requests: Requests,
        fail: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        server: Option<thread::JoinHandle<()>>,
    }
    impl FakeDaemon {
        fn new() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let endpoint =
                Endpoint::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            listener.set_nonblocking(true).unwrap();
            let requests: Requests = Arc::default();
            let seen = requests.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let fail = Arc::new(AtomicBool::new(false));
            let failing = fail.clone();
            let server = thread::spawn(move || {
                let mut queue = vec!["q1".to_owned(), "q2".to_owned()];
                while !stopped.load(Ordering::SeqCst) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    // macOS inherits the listener's nonblocking mode on accepted sockets.
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(crate::test_wait::LIMIT))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let request = loop {
                        let mut buffer = [0; 2048];
                        let Ok(n) = stream.read(&mut buffer) else {
                            break None;
                        };
                        if n == 0 {
                            break None;
                        }
                        bytes.extend_from_slice(&buffer[..n]);
                        let Some(end) = bytes.windows(4).position(|value| value == b"\r\n\r\n")
                        else {
                            continue;
                        };
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|value| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() < end + 4 + length {
                            continue;
                        }
                        let mut words = headers.split_whitespace();
                        let method = words.next().unwrap().to_owned();
                        let path = words.next().unwrap().to_owned();
                        let body = if length == 0 {
                            serde_json::Value::Null
                        } else {
                            serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap()
                        };
                        break Some((method, path, body));
                    };
                    let Some((method, path, body)) = request else {
                        continue;
                    };
                    let mut code = "200 OK";
                    let reply = if method == "GET" && path == "/api/merges" {
                        serde_json::json!({"queue": queue.iter().map(|id| serde_json::json!({"task":id,"merge":{"state":"queued","queued":true}})).collect::<Vec<_>>()})
                    } else if method != "GET" {
                        seen.lock()
                            .unwrap()
                            .push((method.clone(), path.clone(), body));
                        if failing.swap(false, Ordering::SeqCst) {
                            code = "409 Conflict";
                            serde_json::json!({"error":"Checks changed; retry"})
                        } else {
                            let id = path
                                .trim_start_matches("/api/tasks/")
                                .trim_end_matches("/merge")
                                .to_owned();
                            if method == "DELETE" {
                                queue.retain(|other| other != &id);
                            } else if !queue.contains(&id) {
                                queue.push(id);
                            }
                            serde_json::json!({"state":"queued","stage":if method == "DELETE" {"cancelled"} else {"waiting"},"queued":method != "DELETE"})
                        }
                    } else {
                        serde_json::json!({})
                    };
                    let reply = reply.to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                }
            });
            Self {
                endpoint,
                requests,
                fail,
                stop,
                server: Some(server),
            }
        }
    }
    impl Drop for FakeDaemon {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            self.server.take().unwrap().join().unwrap();
        }
    }

    struct Harness {
        report: Entity<ReportView>,
        row: bool,
        selected: bool,
        tab_requests: usize,
    }
    impl Render for Harness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if !self.row {
                return self.report.clone().into_any_element();
            }
            let task = self.report.read(cx).task.clone().unwrap();
            let row = Button::new("select-workspace")
                .flex_1()
                .label(task.title.clone())
                .on_click(cx.listener(|view, _, _, cx| {
                    view.selected = true;
                    cx.notify();
                }))
                .into_any_element();
            self.report.update(cx, |view, cx| {
                view.merge_row(
                    &task,
                    task.workspace_status.merge_available(),
                    self.selected,
                    row,
                    cx,
                )
            })
        }
    }
    fn task(id: &str, phase: &str) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            title: id.into(),
            phase: phase.into(),
            workspace_status: crate::workspace_status::WorkspaceStatus::new(if phase == "done" {
                "ready"
            } else {
                phase
            }),
            worktree: Some("/fixture".into()),
            branch: Some(format!("treadle/{id}")),
            progress: daemon::Progress { done: 0, total: 1 },
            ..Default::default()
        }
    }

    #[gpui_kit::test]
    fn cancel_asks_only_for_running_checks_or_landing(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let daemon = FakeDaemon::new();
        let mut report = None;
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(daemon.endpoint.clone(), cx);
                view.task = Some(task("busy", "merging"));
                view
            });
            report = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Harness {
                    report: view,
                    row: true,
                    selected: false,
                    tab_requests: 0,
                }
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("merge-busy-cancel", cx);
            window.render_frame(cx);
            assert!(daemon.requests.lock().unwrap().is_empty());
            assert!(window.find("confirm-cancel-merge").visible());
            window.click("dismiss-cancel-merge", cx);
            window.render_frame(cx);
            assert!(
                report
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .merges
                    .read(cx)
                    .cancel_confirmation
                    .is_none()
            );
        })
        .unwrap();
        assert!(!MergeQueue::cancel_busy(&task("queued", "merge_queued")));
        assert!(!MergeQueue::cancel_busy(&task("held", "held")));
        let mut checking = task("check", "checking");
        checking.workspace_status.merge.position = Some(1);
        assert!(MergeQueue::cancel_busy(&checking));
    }

    #[gpui_kit::test]
    fn context_menu_held_merge_row_has_one_cancel_panel(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let report = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(task("held", "held"));
                view
            });
            let host = cx.new(|cx| {
                cx.observe(&report, |_, _, cx| cx.notify()).detach();
                Harness {
                    report,
                    row: true,
                    selected: false,
                    tab_requests: 0,
                }
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click("merge-surface-held", cx);
            window.render_frame(cx);
            assert_eq!(window.find_all_by_role(gpui_kit::Role::Menu).len(), 1);
            assert_eq!(
                window.find_all_by_role(gpui_kit::Role::MenuItem)[0].label(),
                Some("Cancel merge")
            );
            window.press("escape", cx);
            window.render_frame(cx);
            assert!(window.find_all_by_role(gpui_kit::Role::Menu).is_empty());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn broken_main_uses_the_existing_error_capsule_with_retry_and_cancel(cx: &mut TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let daemon = FakeDaemon::new();
        let mut report = None;
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(daemon.endpoint.clone(), cx);
                let mut task = task("broken-main", "main_failing");
                task.merge = Some(daemon::MergeRecord {
                    stage: "main-failing".into(),
                    held: true,
                    ..Default::default()
                });
                view.task = Some(task);
                view
            });
            report = Some(view.clone());
            let host = cx.new(|_| Harness {
                report: view,
                row: true,
                selected: false,
                tab_requests: 0,
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        let report = report.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let capsule = window.find("merge-broken-main-submit");
            assert_eq!(capsule.label(), Some("Main is failing checks"));
            assert_eq!(capsule.bounds().size.height, px(CONTROL));
            assert_eq!(
                window.find("merge-broken-main-position").label(),
                Some("Retry")
            );
            assert!(window.find("merge-broken-main-error-icon").visible());
            assert!(window.try_find("merge-broken-main-auto-icon").is_none());
            window.right_click("merge-surface-broken-main", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find_all_by_role(gpui_kit::Role::MenuItem)[0].label(),
                Some("Cancel merge")
            );
            window.press("escape", cx);
            window.render_frame(cx);
            window.click("merge-broken-main-submit", cx);
        })
        .unwrap();
        let deadline = crate::test_wait::deadline();
        loop {
            cx.run_until_parked();
            if daemon.requests.lock().unwrap().len() == 1
                && cx.read(|cx| report.read(cx).merges.read(cx).pending.is_empty())
            {
                break;
            }
            assert!(Instant::now() < deadline, "Retry sent no request");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            daemon.requests.lock().unwrap()[0],
            (
                "POST".into(),
                "/api/tasks/broken-main/merge".into(),
                serde_json::json!({"settle":true,"when_ready":true})
            )
        );
    }

    #[gpui_kit::test]
    fn stopped_queue_uses_the_existing_error_capsule_with_retry_and_cancel(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::test::TestQueryExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let daemon = FakeDaemon::new();
        let mut report = None;
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(daemon.endpoint.clone(), cx);
                let mut task = task("stopped", "queue_stopped");
                task.merge = Some(daemon::MergeRecord {
                    state: "queued".into(),
                    queued: true,
                    reason: Some("Merge queue stopped".into()),
                    ..Default::default()
                });
                view.task = Some(task);
                view
            });
            report = Some(view.clone());
            let host = cx.new(|_| Harness {
                report: view,
                row: true,
                selected: false,
                tab_requests: 0,
            });
            gpui_kit::base::Root::new(host, window, cx)
        });
        let report = report.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let capsule = window.find("merge-stopped-submit");
            assert_eq!(capsule.label(), Some("Merge queue stopped"));
            assert_eq!(capsule.bounds().size.height, px(CONTROL));
            assert_eq!(window.find("merge-stopped-position").label(), Some("Retry"));
            assert!(window.find("merge-stopped-error-icon").visible());
            assert!(window.try_find("merge-stopped-auto-icon").is_none());
            assert!(window.try_find("merge-stopped-cancel").is_none());
            window.right_click("merge-surface-stopped", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find_all_by_role(gpui_kit::Role::MenuItem)[0].label(),
                Some("Cancel merge")
            );
            window.press("escape", cx);
            window.render_frame(cx);
            window.click("merge-stopped-submit", cx);
        })
        .unwrap();
        let deadline = crate::test_wait::deadline();
        loop {
            cx.run_until_parked();
            if daemon.requests.lock().unwrap().len() == 1
                && cx.read(|cx| report.read(cx).merges.read(cx).pending.is_empty())
            {
                break;
            }
            assert!(Instant::now() < deadline, "Retry sent no request");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            daemon.requests.lock().unwrap()[0],
            (
                "POST".into(),
                "/api/tasks/stopped/merge".into(),
                serde_json::json!({"settle":true,"when_ready":true})
            )
        );
    }

    #[gpui_kit::test]
    fn report_status_and_log_open_the_same_workspace_check(cx: &mut TestAppContext) {
        struct CheckHarness {
            report: Entity<ReportView>,
            requests: Vec<(String, Option<String>)>,
        }
        impl Render for CheckHarness {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.report.update(cx, |report, cx| {
                    div()
                        .children(report.merge_status("check-test", cx))
                        .children(report.merge_log("check-test", cx))
                        .into_any_element()
                })
            }
        }
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut harness = None;
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let report =
                cx.new(|cx| ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            report.update(cx, |report, _| {
                let mut task = task("checking", "checking");
                task.workspace_status.name = "Checking · cargo test --offline (1 of 2) · 3m".into();
                task.merge = Some(daemon::MergeRecord {
                    log: Some("/fixture/check.log".into()),
                    ..Default::default()
                });
                report.task = Some(task);
            });
            let host = cx.new(|cx| {
                cx.subscribe(
                    &report,
                    |host: &mut CheckHarness, _, event: &crate::workspace_tabs::ShowCheck, _| {
                        host.requests
                            .push((event.workspace.clone(), event.log.clone()));
                    },
                )
                .detach();
                CheckHarness {
                    report,
                    requests: Vec::new(),
                }
            });
            harness = Some(host.clone());
            gpui_kit::base::Root::new(host, window, cx)
        });
        let harness = harness.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("check-test-watch-check").label(),
                Some("cargo test --offline (1 of 2) · 3m")
            );
            window.click("check-test-watch-check", cx);
            window.click("check-test-merge-log", cx);
        })
        .unwrap();
        cx.update(|cx| {
            assert_eq!(
                harness.read(cx).requests,
                vec![("checking".into(), Some("/fixture/check.log".into())); 2]
            );
        });
    }

    #[gpui_kit::test]
    fn retry_capsules_replace_auto_for_each_error_on_rows_and_reports(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report = None;
        let mut harness = None;
        let window = cx.open_window(size(px(800.), px(920.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(task("retry", "working"));
                view.report = Some(
                    serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap(),
                );
                view
            });
            report = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Harness {
                    report: view,
                    row: true,
                    selected: false,
                    tab_requests: 0,
                }
            });
            harness = Some(host.clone());
            gpui_kit::base::Root::new(host, window, cx)
        });
        let report = report.unwrap();
        let harness = harness.unwrap();
        for row in [true, false] {
            let prefix = if row { "merge" } else { "report-merge" };
            for (phase, reason, error) in [
                ("held", "Waiting for review", None),
                ("conflicts", "Conflicts with main", None),
                ("check_failed", "Checks failed", None),
                ("working", "Working", Some("Cannot reach daemon")),
                ("ready", "Ready to merge", Some("Checks changed; retry")),
                ("merge_queued", "Queued #2", Some("Cannot cancel merge")),
                ("held", "Waiting for review", Some("Retry request failed")),
            ] {
                let submit = format!("{prefix}-retry-submit");
                cx.update_window(window.into(), |_, window, cx| {
                    harness.update(cx, |host, cx| {
                        host.row = row;
                        cx.notify();
                    });
                    report.update(cx, |view, cx| {
                        let mut task = task("retry", phase);
                        task.workspace_status.name = reason.into();
                        view.task = Some(task);
                        view.merges.update(cx, |queue, _| {
                            queue.errors.clear();
                            if let Some(error) = error {
                                queue.errors.insert("retry".into(), error.into());
                            }
                        });
                        cx.notify();
                    });
                    window.render_frame(cx);
                    let hint = error
                        .map(|reason| format!("{reason} · click to retry"))
                        .unwrap_or_else(|| "Retry merge".into());
                    assert_eq!(window.find(submit.clone()).label(), Some(hint.as_str()));
                    assert_eq!(
                        window.find(submit.clone()).bounds().size.height,
                        px(CONTROL)
                    );
                    assert_eq!(
                        window.find(format!("{prefix}-retry-position")).label(),
                        Some("Retry")
                    );
                    assert!(window.find(format!("{prefix}-retry-error-icon")).visible());
                    assert!(
                        window
                            .try_find(format!("{prefix}-retry-auto-icon"))
                            .is_none()
                    );
                    assert!(window.try_find(format!("{prefix}-retry-options")).is_none());
                    window.hover(submit.clone(), cx);
                })
                .unwrap();
                cx.run_until_parked();
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
                cx.update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    assert!(window.find("gpui-cn-tooltip").visible());
                })
                .unwrap();
            }
        }
    }

    #[gpui_kit::test]
    fn row_and_report_controls_send_merge_auto_keep_retry_and_cancel_without_navigation(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let daemon = FakeDaemon::new();
        let mut report = None;
        let mut harness = None;
        let window = cx.open_window(size(px(800.), px(920.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(daemon.endpoint.clone(), cx);
                view.task = Some(task("ready", "done"));
                view.report = Some(
                    serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap(),
                );
                view
            });
            report = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                cx.subscribe(&view, |view: &mut Harness, _, _: &ShowMerge, _| {
                    view.tab_requests += 1
                })
                .detach();
                Harness {
                    report: view,
                    row: true,
                    selected: false,
                    tab_requests: 0,
                }
            });
            harness = Some(host.clone());
            gpui_kit::base::Root::new(host, window, cx)
        });
        let report = report.unwrap();
        let harness = harness.unwrap();
        let wait = |cx: &mut TestAppContext, count| {
            let deadline = crate::test_wait::deadline();
            loop {
                cx.run_until_parked();
                if daemon.requests.lock().unwrap().len() == count
                    && cx.read(|cx| report.read(cx).merges.read(cx).pending.is_empty())
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "request {count} did not complete; recorded: {:?}; pending/errors: {:?}",
                    daemon.requests.lock().unwrap(),
                    cx.read(|cx| {
                        let queue = report.read(cx).merges.read(cx);
                        (queue.pending.clone(), queue.errors.clone())
                    })
                );
                thread::sleep(Duration::from_millis(5));
            }
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("merge-ready-submit", cx);
            assert!(!harness.read(cx).selected);
        })
        .unwrap();
        wait(cx, 1);
        report.update(cx, |view, cx| {
            let task = view.task.as_mut().unwrap();
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new("merge_queued");
            task.workspace_status.merge.position = Some(3);
            task.workspace_status.name = "Queued #3".into();
            cx.notify();
        });
        let mut auto_size = None;
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("merge-ready-position").label(), Some("#3"));
            harness.update(cx, |view, cx| {
                view.row = false;
                cx.notify();
            });
            report.update(cx, |view, cx| {
                view.task = Some(task("auto", "working"));
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("report-merge-auto-submit").label(),
                Some("Merge when ready")
            );
            assert_eq!(
                window.find("report-merge-auto-position").label(),
                Some("Auto")
            );
            assert!(window.find("report-merge-auto-auto-icon").visible());
            let bounds = window.find("report-merge-auto-submit").bounds();
            assert_eq!(bounds.size.height, px(CONTROL));
            auto_size = Some(bounds.size);
            window.click("report-merge-auto-submit", cx);
        })
        .unwrap();
        wait(cx, 2);
        report.update(cx, |view, cx| {
            let task = view.task.as_mut().unwrap();
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new("merge_queued");
            task.workspace_status.merge.position = Some(4);
            task.workspace_status.name = "Queued #4".into();
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("report-merge-auto-position").label(),
                Some("#4")
            );
            assert_eq!(
                window.find("report-merge-auto-cancel").label(),
                Some("Cancel merge")
            );
            assert!(window.try_find("report-merge-auto-auto-icon").is_none());
            report.update(cx, |view, cx| {
                let task = view.task.as_mut().unwrap();
                task.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
                task.workspace_status.merge =
                    crate::workspace_status::MergeStatus::new("armed", None);
                cx.notify();
            });
            window.render_frame(cx);
            window.hover("report-short-name", cx);
            window.render_frame(cx);
            let bounds = window.find("report-merge-auto-cancel").bounds();
            assert_eq!(Some(bounds.size), auto_size);
            let scale = window.scale_factor();
            assert!(window.painted_quads().iter().any(|quad| {
                quad.background.as_solid() == Some(rgb(SELECTED).into())
                    && quad.bounds.left().0 == f32::from(bounds.left()) * scale
                    && quad.bounds.top().0 == f32::from(bounds.top()) * scale
                    && quad.bounds.size.width.0 == f32::from(bounds.size.width) * scale
                    && quad.bounds.size.height.0 == f32::from(bounds.size.height) * scale
            }));
            assert_eq!(
                window.find("report-merge-auto-cancel").label(),
                Some("Cancel merge")
            );
            assert!(window.find("report-merge-auto-auto-icon").visible());
            assert!(!window.find("report-merge-auto-cancel-icon").visible());
            for target in ["report-merge-auto-position", "report-merge-auto-cancel"] {
                window.hover(target, cx);
                window.render_frame(cx);
                assert_eq!(window.find("report-merge-auto-cancel").bounds(), bounds);
                assert!(window.find("report-merge-auto-position").visible());
                assert!(!window.find("report-merge-auto-auto-icon").visible());
                assert!(window.find("report-merge-auto-cancel-icon").visible());
            }
            window.click("report-merge-auto-cancel", cx);
        })
        .unwrap();
        wait(cx, 3);
        cx.update_window(window.into(), |_, window, cx| {
            report.update(cx, |view, cx| {
                view.task = Some(task("keep", "done"));
                cx.notify();
            });
            window.render_frame(cx);
            window.click("report-merge-keep-options", cx);
            window.click(
                ElementId::NamedChild(
                    ElementId::from("report-merge-keep-menu").into(),
                    "keep".into(),
                ),
                cx,
            );
        })
        .unwrap();
        wait(cx, 4);
        cx.update_window(window.into(), |_, window, cx| {
            harness.update(cx, |view, cx| {
                view.row = true;
                cx.notify();
            });
            report.update(cx, |view, cx| {
                let mut held = task("held", "done");
                held.workspace_status = crate::workspace_status::WorkspaceStatus::new("held");
                held.merge = Some(daemon::MergeRecord {
                    held: true,
                    ..Default::default()
                });
                view.task = Some(held);
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("merge-held-submit").label(),
                Some("Retry merge")
            );
            window.click("merge-held-submit", cx);
            assert!(!harness.read(cx).selected);
        })
        .unwrap();
        wait(cx, 5);
        cx.update_window(window.into(), |_, window, cx| {
            report.update(cx, |view, cx| {
                let mut conflict = task("conflict", "done");
                conflict.workspace_status =
                    crate::workspace_status::WorkspaceStatus::new("conflicts");
                conflict.merge = Some(daemon::MergeRecord {
                    state: "conflicts".into(),
                    ..Default::default()
                });
                view.task = Some(conflict);
                cx.notify();
            });
            window.render_frame(cx);
            let point = window.find("select-workspace").bounds().center();
            window.pointer_down(point, MouseButton::Right, cx);
            window.pointer_up(point, MouseButton::Right, cx);
            window.render_frame(cx);
            window.click(
                ElementId::NamedChild(
                    ElementId::from("merge-context-conflict").into(),
                    "cancel".into(),
                ),
                cx,
            );
        })
        .unwrap();
        wait(cx, 6);
        daemon.fail.store(true, Ordering::SeqCst);
        cx.update_window(window.into(), |_, window, cx| {
            report.update(cx, |view, cx| {
                view.task = Some(task("failed", "merge_queued"));
                cx.notify();
            });
            window.render_frame(cx);
            window.click("merge-failed-cancel", cx);
        })
        .unwrap();
        wait(cx, 7);
        cx.update_window(window.into(), |_, window, cx| {
            let error = report.read(cx).merges.read(cx).errors["failed"].clone();
            assert_eq!(error, "Checks changed; retry");
            window.render_frame(cx);
            let hint = format!(
                "{} · click to retry",
                crate::short_text::clip(&error, crate::short_text::Limit::Tooltip)
            );
            assert_eq!(
                window.find("merge-failed-submit").label(),
                Some(hint.as_str())
            );
            assert!(window.find("merge-failed-error-icon").visible());
            report.update(cx, |view, cx| {
                view.task = Some(task("unaffected", "working"));
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.find("merge-unaffected-auto-icon").visible());
            assert!(window.try_find("merge-unaffected-error-icon").is_none());
            report.update(cx, |view, cx| {
                view.task = Some(task("failed", "working"));
                cx.notify();
            });
            harness.update(cx, |view, cx| {
                view.row = false;
                cx.notify();
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("report-merge-failed-submit").label(),
                Some(hint.as_str())
            );
            harness.update(cx, |view, cx| {
                view.row = true;
                cx.notify();
            });
            window.render_frame(cx);
            window.click("merge-failed-submit", cx);
        })
        .unwrap();
        wait(cx, 8);
        cx.update_window(window.into(), |_, window, cx| {
            assert!(report.read(cx).merges.read(cx).errors.is_empty());
            assert_eq!(harness.read(cx).tab_requests, 0);
            window.render_frame(cx);
            assert!(window.find("merge-failed-auto-icon").visible());
            assert!(window.try_find("merge-failed-error-icon").is_none());
            window.click("select-workspace", cx);
            assert!(harness.read(cx).selected);
        })
        .unwrap();
        let requests = daemon.requests.lock().unwrap();
        assert_eq!(
            requests[0],
            (
                "POST".into(),
                "/api/tasks/ready/merge".into(),
                serde_json::json!({"settle":true,"when_ready":false})
            )
        );
        assert_eq!(
            requests[1].2,
            serde_json::json!({"settle":true,"when_ready":true})
        );
        assert_eq!(
            requests[2],
            (
                "DELETE".into(),
                "/api/tasks/auto/merge".into(),
                serde_json::Value::Null
            )
        );
        assert_eq!(
            requests[3].2,
            serde_json::json!({"settle":false,"when_ready":false})
        );
        assert_eq!(
            requests[4].2,
            serde_json::json!({"settle":true,"when_ready":true})
        );
        assert_eq!(requests[5].0, "DELETE");
        assert_eq!(requests[6].0, "DELETE");
        assert_eq!(requests[7].0, "DELETE");
    }
}
