use crate::{
    daemon::{self, Endpoint, TaskInfo},
    theme::*,
};
use gpui_cn::{Button, Textarea, TextareaState};
use gpui_kit::{base::Disableable as _, *};

pub(super) enum Event {
    Submitted(TaskInfo),
    Cancel,
}

struct Comment {
    step: Option<String>,
    evidence: Option<String>,
    label: String,
    note: Entity<TextareaState>,
}

pub(super) struct HumanReview {
    endpoint: Endpoint,
    task: String,
    note: Entity<TextareaState>,
    comments: Vec<Comment>,
    pending: bool,
    error: Option<String>,
}

impl EventEmitter<Event> for HumanReview {}

impl HumanReview {
    pub fn pending(&self) -> bool {
        self.pending
    }
    pub fn new(
        endpoint: Endpoint,
        task: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder("Describe the changes you want")
        });
        Self {
            endpoint,
            task,
            note,
            comments: Vec::new(),
            pending: false,
            error: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.note.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub fn comment(
        &mut self,
        step: Option<String>,
        evidence: Option<String>,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        if let Some(comment) = self
            .comments
            .iter()
            .find(|comment| comment.step == step && comment.evidence == evidence)
        {
            comment.note.read(cx).focus_handle(cx).focus(window, cx);
            return;
        }
        let note = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .placeholder("Comment on this evidence")
        });
        note.read(cx).focus_handle(cx).focus(window, cx);
        self.comments.push(Comment {
            step,
            evidence,
            label,
            note,
        });
        self.error = None;
        cx.notify();
    }

    pub fn submit(&mut self, approve: bool, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let note = self.note.read(cx).value().to_string();
        let comments: Vec<_> = self.comments.iter().map(|comment| serde_json::json!({
            "step":comment.step, "evidence":comment.evidence, "note":comment.note.read(cx).value().to_string()
        })).collect();
        if self
            .comments
            .iter()
            .any(|comment| comment.note.read(cx).value().trim().is_empty())
            || (!approve && note.trim().is_empty() && comments.is_empty())
        {
            self.error = Some(
                if comments.is_empty() {
                    "Describe the changes you want before sending"
                } else {
                    "Write a note for each comment, or remove it before sending"
                }
                .into(),
            );
            cx.notify();
            return;
        }
        self.pending = true;
        self.error = None;
        let endpoint = self.endpoint.clone();
        let path = format!("/api/tasks/{}/review", daemon::path_segment(&self.task));
        let body = serde_json::json!({"verdict":if approve { "pass" } else { "changes" }, "note":note, "comments":comments});
        let (sender, receiver) = gpui_kit::base::async_util::unbounded();
        std::thread::spawn(move || {
            let _ = sender.try_send(daemon::request_json::<TaskInfo>(
                &endpoint,
                "POST",
                &path,
                Some(body),
            ));
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = receiver.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.pending = false;
                    match result {
                        Ok(task) => cx.emit(Event::Submitted(task)),
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for HumanReview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .id("human-review-draft")
            .test_support()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .p(px(SPACE_3))
            .border_1()
            .border_color(rgb(BORDER))
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" && event.keystroke.modifiers.platform {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.submit(false, cx);
                } else if event.keystroke.key == "escape" && !view.pending {
                    cx.emit(Event::Cancel);
                    cx.stop_propagation();
                }
            }))
            .child(section_heading("Request changes"));
        for (index, comment) in self.comments.iter().enumerate() {
            let quote = match &comment.step {
                Some(step) => format!("On '{}' (step {step})", comment.label),
                None => format!("On '{}'", comment.label),
            };
            body = body.child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_1))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .child(
                                div()
                                    .id(SharedString::from(format!("review-comment-chip-{index}")))
                                    .test_support()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .text_size(px(SMALL_TEXT))
                                    .child(quote),
                            )
                            .child(
                                Button::new(SharedString::from(format!("remove-comment-{index}")))
                                    .ghost()
                                    .label("Remove")
                                    .disabled(self.pending)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        if !view.pending {
                                            view.comments.remove(index);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(
                        Textarea::new(&comment.note)
                            .min_h(px(ROW * 2.))
                            .accessibility_label("Evidence comment")
                            .disabled(self.pending),
                    ),
            );
        }
        body.child(
            Textarea::new(&self.note)
                .min_h(px(ROW * 3.))
                .accessibility_label("Review note")
                .disabled(self.pending),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_2))
                .child(
                    Button::new("send-human-review")
                        .primary()
                        .label(if self.pending {
                            "Sending…"
                        } else {
                            "Request changes"
                        })
                        .disabled(self.pending)
                        .on_click(cx.listener(|view, _, _, cx| view.submit(false, cx))),
                )
                .children(
                    self.error
                        .clone()
                        .map(|error| crate::ui::kit::ErrorMark::new("human-review-error", error)),
                )
                .child(
                    Button::new("cancel-human-review")
                        .ghost()
                        .label("Cancel")
                        .disabled(self.pending)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Cancel))),
                )
                .child(
                    div()
                        .text_size(px(DETAIL_TEXT))
                        .text_color(rgb(MUTED))
                        .child("⌘↩ to send"),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;

    #[gpui_kit::test]
    fn comments_quote_evidence_deduplicate_and_validate_without_losing_drafts(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let captured = std::rc::Rc::new(std::cell::RefCell::new(None));
        let result = captured.clone();
        let window = cx.open_window(size(px(700.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                HumanReview::new(
                    Endpoint::parse("http://127.0.0.1:9").unwrap(),
                    "t1".into(),
                    window,
                    cx,
                )
            });
            view.update(cx, |view, cx| {
                for _ in 0..2 {
                    view.comment(
                        Some("2".into()),
                        Some("capture-1".into()),
                        "pi idle".into(),
                        window,
                        cx,
                    );
                }
                assert_eq!(view.comments.len(), 1);
                view.submit(false, cx);
                assert!(view.error.is_some());
                assert!(!view.pending);
                view.comments[0].note.update(cx, |note, cx| {
                    note.set_value("Keep the prompt visible", window, cx)
                });
            });
            captured.replace(Some(view.clone()));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = result.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("review-comment-chip-0").is_some());
            assert!(window.try_find("send-human-review").is_some());
        })
        .unwrap();
        view.read_with(cx, |view, cx| {
            assert_eq!(view.comments[0].label, "pi idle");
            assert_eq!(view.comments[0].step.as_deref(), Some("2"));
            assert_eq!(
                view.comments[0].note.read(cx).value().as_ref(),
                "Keep the prompt visible"
            );
            assert!(view.error.is_some());
        });
    }
}
