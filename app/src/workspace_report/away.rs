use super::*;
use crate::ui::kit::ErrorMark;
use gpui_cn::{Input, InputEvent, InputState};

#[derive(Clone)]
pub(super) struct ReportAnchor {
    scroll: ScrollHandle,
    y: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
}

impl ReportAnchor {
    pub fn measure(&self, bounds: Bounds<Pixels>) {
        self.y.set(Some(
            bounds.origin.y - self.scroll.bounds().origin.y - self.scroll.offset().y,
        ));
    }
    fn scroll_to(&self, _: &mut Window, _: &mut App) {
        if let Some(y) = self.y.get() {
            self.scroll.set_offset(point(px(0.), -y));
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Entry {
    pub at: u64,
    pub task: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub target: Target,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(super) struct Target {
    pub peer: Option<String>,
    pub sha: Option<String>,
    pub step: Option<String>,
    pub requested_at: Option<u64>,
    pub log: Option<String>,
}

fn overlap_notice_peer(text: &str) -> Option<String> {
    let heading = text.lines().next()?;
    let peer = if let Some(heading) = heading.strip_prefix("Overlap with ") {
        heading.rsplit_once(" (")?.1.strip_suffix(')')?
    } else {
        heading
            .strip_prefix("Live overlap with ")?
            .split_once(':')?
            .0
    };
    (!peer.is_empty()
        && peer
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')))
    .then(|| peer.to_owned())
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Need {
    pub task_id: String,
    pub need_id: String,
    pub since: u64,
    pub prompt: String,
    #[serde(default)]
    pub text_reply: bool,
    #[serde(default)]
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Choice {
    pub option_id: String,
    pub label: String,
    pub action: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Tell {
    pub task: String,
    pub at: u64,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Feed {
    pub task: String,
    pub since: u64,
    pub events: Vec<Entry>,
    #[serde(default)]
    pub needs: Vec<Need>,
    #[serde(default)]
    pub tells: Vec<Tell>,
}

/// Rows kept for needs and instructions while the recap is collapsed.
const CONTEXT_ROWS: usize = 8;

/// One clickable part of the recap's summary line: a label for one kind of
/// change and the latest event of that kind, which the click opens.
#[derive(Clone, Debug)]
pub(super) struct Part {
    pub label: String,
    pub ink: Option<u32>,
    pub entry: Entry,
}

impl Feed {
    /// Needs, then the latest instructions, at most eight unless expanded.
    /// Context alone never creates a recap.
    fn context(&self, expanded: bool) -> (Vec<Entry>, Vec<Entry>) {
        if self.events.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let mut needs: Vec<_> = self
            .needs
            .iter()
            .map(|need| Entry {
                at: need.since,
                task: need.task_id.clone(),
                kind: "need".into(),
                title: "Needs you".into(),
                detail: need.prompt.clone(),
                target: Target::default(),
            })
            .collect();
        let mut tells: Vec<_> = self
            .tells
            .iter()
            .map(|tell| Entry {
                at: tell.at,
                task: tell.task.clone(),
                kind: "tell".into(),
                title: "You said".into(),
                detail: tell.text.clone(),
                target: Target::default(),
            })
            .collect();
        needs.sort_by_key(|row| row.at);
        tells.sort_by_key(|row| row.at);
        if !expanded {
            needs.drain(..needs.len().saturating_sub(CONTEXT_ROWS));
            let keep = CONTEXT_ROWS - needs.len();
            tells.drain(..tells.len().saturating_sub(keep));
        }
        (needs, tells)
    }

    fn collapses(&self) -> bool {
        let (needs, tells) = self.context(true);
        needs.len() + tells.len() > CONTEXT_ROWS
    }

    /// One part per kind of change: work, then its review, check and merge.
    fn summary(&self) -> Vec<Part> {
        let changes: Vec<_> = self
            .events
            .iter()
            .filter(|row| !matches!(row.kind.as_str(), "need" | "tell"))
            .collect();
        let latest = |kind: &str| {
            changes
                .iter()
                .rev()
                .find(|row| row.kind == kind)
                .map(|row| (*row).clone())
        };
        let count = |kind: &str| changes.iter().filter(|row| row.kind == kind).count();
        let mut parts = Vec::new();
        if let Some(entry) = latest("step") {
            let label = match count("step") {
                1 => "1 step done".into(),
                n => format!("{n} steps done"),
            };
            parts.push(Part {
                label,
                ink: None,
                entry,
            });
        }
        if let Some(entry) = latest("commit") {
            let label = match count("commit") {
                1 => "1 commit".into(),
                n => format!("{n} commits"),
            };
            parts.push(Part {
                label,
                ink: None,
                entry,
            });
        }
        if let Some(entry) = latest("diff") {
            let label = entry
                .detail
                .split(" · ")
                .find(|part| part.starts_with('+'))
                .map_or_else(|| entry.title.clone(), str::to_owned);
            parts.push(Part {
                label,
                ink: None,
                entry,
            });
        }
        for kind in ["review", "check"] {
            if let Some(entry) = latest(kind) {
                let ink = match entry.title.as_str() {
                    "Review passed" | "Check passed" => GREEN,
                    "Review requested changes" => AMBER,
                    "Check stopped" => MUTED,
                    _ => RED,
                };
                parts.push(Part {
                    label: entry.title.clone(),
                    ink: Some(ink),
                    entry,
                });
            }
        }
        // The merge state, not the queue's log lines.
        if let Some(entry) = changes
            .iter()
            .rev()
            .find(|row| row.kind == "merge" && row.title.starts_with("Merge "))
            .map(|row| (*row).clone())
        {
            parts.push(Part {
                label: entry.title.clone(),
                ink: None,
                entry,
            });
        }
        let mut other: Vec<&str> = Vec::new();
        for row in changes.iter().rev() {
            if !matches!(
                row.kind.as_str(),
                "step" | "commit" | "diff" | "review" | "check" | "merge"
            ) && !other.contains(&row.kind.as_str())
            {
                other.push(&row.kind);
                parts.push(Part {
                    label: row.title.clone(),
                    ink: None,
                    entry: (*row).clone(),
                });
            }
        }
        parts
    }
}

#[derive(Default)]
pub(super) struct Visit {
    workspace: Option<String>,
    pub since: Option<u64>,
    pub feed: Option<Feed>,
    pub error: Option<String>,
    expanded: bool,
    pub(super) pending: Option<String>,
    drafts: std::collections::HashMap<String, Entity<InputState>>,
    feedback: Option<String>,
    /// The need whose answer (`false`) or reply (`true`) failed, so its ⚠
    /// follows that button. `None` puts the ⚠ after the section heading.
    pub(super) failed: Option<(String, bool)>,
}

impl Visit {
    fn enter(&mut self, workspace: &str, since: Option<u64>) {
        if self.workspace.as_deref() != Some(workspace) {
            *self = Self {
                workspace: Some(workspace.into()),
                since,
                ..Default::default()
            };
        }
    }
}

impl ReportView {
    #[cfg(test)]
    pub(crate) fn visit_cutoff(&self) -> Option<u64> {
        self.away.since
    }

    pub fn leave_workspace(&mut self) {
        self.away = Visit::default();
        self.anchors.clear();
    }

    pub fn visit_workspace(&mut self, task: &TaskInfo) {
        let since = std::iter::once(task)
            .chain(
                self.agents
                    .iter()
                    .filter(|agent| agent.workspace.as_deref().unwrap_or(&agent.id) == task.id),
            )
            .filter(|task| task.unseen)
            .map(|task| task.last_seen_at.unwrap_or(0))
            .min();
        self.away.enter(&task.id, since);
    }

    pub(super) fn report_anchor(&mut self, key: String) -> ReportAnchor {
        self.anchors
            .entry(key)
            .or_insert_with(|| ReportAnchor {
                scroll: self.scroll.clone(),
                y: Default::default(),
            })
            .clone()
    }

    fn open_away_row(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if entry.kind == "tell"
            && let Some(peer) = overlap_notice_peer(&entry.detail)
        {
            cx.emit(ShowOverlap {
                workspace: self
                    .away
                    .workspace
                    .clone()
                    .unwrap_or_else(|| entry.task.clone()),
                peer,
            });
            return;
        }
        match entry.kind.as_str() {
            "step" | "review" => {
                let key = if entry.kind == "step" {
                    format!(
                        "step:{}:{}",
                        entry.task,
                        entry.target.step.as_deref().unwrap_or_default()
                    )
                } else {
                    format!(
                        "review:{}:{}",
                        entry.task,
                        entry.target.requested_at.unwrap_or_default()
                    )
                };
                if let Some(anchor) = self.anchors.get(&key) {
                    anchor.scroll_to(window, cx);
                }
            }
            "commit" | "diff" => {
                let workspace = self
                    .away
                    .workspace
                    .clone()
                    .unwrap_or_else(|| entry.task.clone());
                let page = if entry.kind == "commit" {
                    Page::Commits
                } else {
                    Page::Files
                };
                self.pages.insert(workspace.clone(), page);
                if let Some(sha) = entry.target.sha.as_ref().filter(|_| page == Page::Commits) {
                    self.select_commit(workspace, sha.clone(), cx);
                }
                cx.notify();
            }
            "overlap" => {
                let peer = entry.target.peer.clone().or_else(|| {
                    self.task.as_ref().and_then(|task| {
                        task.workspace_status
                            .context
                            .iter()
                            .find_map(|context| context.peer.clone())
                    })
                });
                if let Some(peer) = peer {
                    cx.emit(ShowOverlap {
                        workspace: self
                            .away
                            .workspace
                            .clone()
                            .unwrap_or_else(|| entry.task.clone()),
                        peer,
                    });
                }
            }
            "merge" => cx.emit(ShowMerge(
                self.away
                    .workspace
                    .clone()
                    .unwrap_or_else(|| entry.task.clone()),
            )),
            "check" => cx.emit(crate::workspace_tabs::ShowCheck {
                workspace: self
                    .away
                    .workspace
                    .clone()
                    .unwrap_or_else(|| entry.task.clone()),
                log: entry.target.log.clone(),
            }),
            _ => cx.emit(ShowAgent(entry.task.clone())),
        }
    }

    fn answer_away(&mut self, need: Need, choice: Choice, cx: &mut Context<Self>) {
        if self.away.pending.is_some() {
            return;
        }
        self.away.pending = Some(need.need_id.clone());
        self.away.error = None;
        let endpoint = self.endpoint.clone();
        let generation = self.generation;
        cx.spawn(async move |view, cx| {
            let task = need.task_id.clone();
            let need_id = need.need_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    daemon::request_json::<serde_json::Value>(
                        &endpoint,
                        "POST",
                        &format!("/api/tasks/{}/events/answer", daemon::path_segment(&task)),
                        Some(serde_json::json!({"need_id":need_id,"option_id":choice.option_id})),
                    )
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.away.pending = None;
                match result {
                    Ok(_) => {
                        if let Some(feed) = &mut view.away.feed {
                            feed.needs.retain(|item| item.need_id != need.need_id);
                        }
                    }
                    Err(error) => {
                        view.away.error = Some(format!("Could not send answer: {error}"));
                        view.away.failed = Some((need.need_id.clone(), false));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reply_away(&mut self, need: Need, cx: &mut Context<Self>) {
        if self.away.pending.is_some() || !need.text_reply {
            return;
        }
        if self.away.feed.as_ref().is_none_or(|feed| {
            !feed.needs.iter().any(|current| {
                current.need_id == need.need_id
                    && current.task_id == need.task_id
                    && current.text_reply
            })
        }) {
            self.away.error =
                Some("This request changed. Refresh and read it again before answering.".into());
            self.away.failed = Some((need.need_id.clone(), true));
            cx.notify();
            return;
        }
        let Some(input) = self.away.drafts.get(&need.need_id).cloned() else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.away.error = Some("Write a reply first.".into());
            self.away.failed = Some((need.need_id.clone(), true));
            cx.notify();
            return;
        }
        self.away.pending = Some(need.need_id.clone());
        self.away.error = None;
        self.away.feedback = None;
        let endpoint = self.endpoint.clone();
        let generation = self.generation;
        cx.spawn(async move |view, cx| {
            let task = need.task_id.clone();
            let sent = text.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    daemon::request_json::<serde_json::Value>(
                        &endpoint,
                        "POST",
                        &format!("/api/tasks/{}/tell", daemon::path_segment(&task)),
                        Some(serde_json::json!({"text":sent})),
                    )
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.away.pending = None;
                match result {
                    Ok(result) => match result["state"].as_str() {
                        Some("delivered" | "steered") => {
                            view.away.drafts.remove(&need.need_id);
                            if let Some(feed) = &mut view.away.feed {
                                feed.needs.retain(|item| item.need_id != need.need_id);
                            }
                            view.away.feedback = Some("Reply sent.".into());
                        }
                        Some("queued") => {
                            view.away.feedback = Some(
                                "Reply queued. Your draft is kept until delivery is confirmed."
                                    .into(),
                            )
                        }
                        _ => {
                            view.away.error = Some(
                                result["reason"]
                                    .as_str()
                                    .unwrap_or("Reply was not delivered. Your draft is kept.")
                                    .into(),
                            );
                            view.away.failed = Some((need.need_id.clone(), true));
                        }
                    },
                    Err(error) => {
                        view.away.error = Some(format!("Could not send reply: {error}"));
                        view.away.failed = Some((need.need_id.clone(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn recap_has_need(&self, task: &str) -> bool {
        self.away.since.is_some()
            && self.away.feed.as_ref().is_some_and(|feed| {
                feed.context(self.away.expanded)
                    .0
                    .iter()
                    .any(|entry| entry.task == task)
            })
    }

    pub(super) fn current_reply_controls(
        &mut self,
        task: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut controls = div().flex().flex_col().gap(px(SPACE_1));
        let need = self
            .away
            .feed
            .as_ref()
            .and_then(|feed| feed.needs.iter().find(|need| need.task_id == task))
            .cloned();
        if let Some(need) = need.filter(|need| need.text_reply) {
            controls =
                controls.child(self.reply_control(&need, &format!("current-{task}"), window, cx));
        }
        let task = task.to_owned();
        controls = controls.child(
            Button::new(SharedString::from(format!("report-terminal-{task}")))
                .ghost()
                .label("Open terminal")
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowAgent(task.clone())))),
        );
        controls.children(
            self.away
                .error
                .clone()
                .or(self.away.feedback.clone())
                .map(report_prose),
        )
    }

    fn reply_control(
        &mut self,
        need: &Need,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let input = if let Some(input) = self.away.drafts.get(&need.need_id) {
            input.clone()
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Write a reply"));
            let target = need.clone();
            cx.subscribe(&input, move |view, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.reply_away(target.clone(), cx);
                }
                cx.notify();
            })
            .detach();
            self.away.drafts.insert(need.need_id.clone(), input.clone());
            input
        };
        let target = need.clone();
        div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(SPACE_1))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&input)
                        .accessibility_label("Reply")
                        .disabled(self.away.pending.is_some()),
                ),
            )
            .child(
                Button::new(SharedString::from(format!("report-away-reply-{id}")))
                    .primary()
                    .label("Reply")
                    .disabled(
                        self.away.pending.is_some() || input.read(cx).value().trim().is_empty(),
                    )
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.reply_away(target.clone(), cx)),
                    ),
            )
            .children(self.away_error_mark(&need.need_id, true))
    }

    /// The ⚠ for a failed answer (`reply == false`) or reply to `need`.
    fn away_error_mark(&self, need: &str, reply: bool) -> Option<ErrorMark> {
        (self.away.failed.as_ref() == Some(&(need.to_owned(), reply)))
            .then(|| self.away.error.clone())
            .flatten()
            .map(|error| {
                ErrorMark::new(
                    SharedString::from(format!("report-away-error-{need}")),
                    error,
                )
            })
    }

    pub(super) fn away_section(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.away.since?;
        if self.away.feed.is_none() && self.away.error.is_none() {
            return None;
        }
        // A send error follows its button while that need's row shows;
        // anything else follows the heading.
        let shown_need = self.away.failed.as_ref().is_some_and(|(need, _)| {
            self.away.feed.as_ref().is_some_and(|feed| {
                feed.context(self.away.expanded).0.iter().any(|entry| {
                    feed.needs
                        .iter()
                        .find(|item| item.task_id == entry.task)
                        .is_some_and(|item| &item.need_id == need)
                })
            })
        });
        let heading_error = self
            .away
            .error
            .clone()
            .filter(|_| !shown_need)
            .map(|error| ErrorMark::new("report-away-error", error));
        let mut section = div()
            .id("report-away")
            .test_support()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(SPACE_1))
            .pb(px(SPACE_2))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                section_heading("Since you last looked")
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(heading_error),
            );
        if let Some(feedback) = &self.away.feedback {
            section = section.child(report_prose(feedback.clone()));
        }
        let Some(feed) = self.away.feed.clone() else {
            return Some(section.into_any_element());
        };
        if feed.events.is_empty() && self.away.error.is_none() {
            return None;
        }
        let (needs, tells) = feed.context(self.away.expanded);
        let mut index = 0;
        for entry in needs {
            section = section.child(self.away_row(index, entry, &feed, window, cx));
            index += 1;
        }
        let parts = feed.summary();
        if !parts.is_empty() {
            section = section.child(self.away_summary(parts, cx));
        }
        for entry in tells {
            section = section.child(self.away_row(index, entry, &feed, window, cx));
            index += 1;
        }
        if feed.collapses() {
            section = section.child(
                Button::new("report-away-show-all")
                    .ghost()
                    .label(if self.away.expanded {
                        "Show less"
                    } else {
                        "Show all"
                    })
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.away.expanded = !view.away.expanded;
                        cx.notify();
                    })),
            );
        }
        Some(section.into_any_element())
    }

    /// The changes as one line of parts; each opens where that change lives.
    fn away_summary(&mut self, parts: Vec<Part>, cx: &mut Context<Self>) -> AnyElement {
        let mut line = div()
            .id("report-away-summary")
            .test_support()
            .min_w_0()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_1))
            .pl(px(SPACE_3));
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 {
                line = line.child(muted("·"));
            }
            let label =
                match part.label.split_once(' ') {
                    Some((added, deletions))
                        if part.entry.kind == "diff"
                            && added.starts_with('+')
                            && deletions.starts_with('−') =>
                    {
                        div()
                            .flex()
                            .gap(px(SPACE_1))
                            .child(div().text_color(rgb(GREEN)).child(added.to_owned()))
                            .child(div().text_color(rgb(RED)).child(deletions.to_owned()))
                    }
                    _ => div().text_color(rgb(part.ink.unwrap_or(TEXT))).child(
                        crate::short_text::clip(&part.label, crate::short_text::Limit::Row),
                    ),
                };
            let entry = part.entry;
            line = line.child(
                Button::new(SharedString::from(format!("report-away-part-{index}")))
                    .ghost()
                    .h_auto()
                    .px(px(SPACE_1))
                    .py(px(SPACE_1))
                    .accessibility_label(crate::short_text::clip(
                        &part.label,
                        crate::short_text::Limit::Row,
                    ))
                    .child(label)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.open_away_row(&entry, window, cx)
                    })),
            );
        }
        line.into_any_element()
    }

    fn away_row(
        &mut self,
        index: usize,
        entry: Entry,
        feed: &Feed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (mark, ink) = match entry.kind.as_str() {
            "need" => ("◐", AMBER),
            _ => ("·", MUTED),
        };
        let detail = if entry.kind == "tell" {
            format!("“{}”", entry.detail)
        } else {
            entry.detail.clone()
        };
        let summary = if detail.is_empty() {
            entry.title.clone()
        } else {
            format!("{} · {}", entry.title, detail)
        };
        let age = relative(Some(entry.at), now_ms());
        let action_entry = entry.clone();
        let mut row = div()
            .id(SharedString::from(format!("report-away-row-{index}")))
            .test_support()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(ROW_RADIUS))
            .hover(|style| style.bg(rgb(HOVER)))
            .child(
                // The button shrinks to its content, so the age sits beside it
                // to reach the row's right edge.
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .child(
                        Button::new(SharedString::from(format!("report-away-open-{index}")))
                            .ghost()
                            .h_auto()
                            .flex_1()
                            .min_w_0()
                            .justify_start()
                            .px(px(SPACE_1))
                            .py(px(SPACE_1))
                            .accessibility_label(format!(
                                "{} · {age}",
                                crate::short_text::clip(&summary, crate::short_text::Limit::Row)
                            ))
                            .tooltip(crate::short_text::clip(
                                &entry.title,
                                crate::short_text::Limit::Tooltip,
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_start()
                                    .gap(px(SPACE_2))
                                    .child(div().flex_none().text_color(rgb(ink)).child(mark))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .when(entry.kind == "need", |body| {
                                                body.whitespace_normal()
                                            })
                                            .when(entry.kind != "need", |body| body.truncate())
                                            .child(crate::short_text::clip(
                                                &summary,
                                                crate::short_text::Limit::Row,
                                            )),
                                    ),
                            )
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.open_away_row(&action_entry, window, cx)
                            })),
                    )
                    .child(
                        muted(age)
                            .text_size(px(DETAIL_TEXT))
                            .flex_none()
                            .px(px(SPACE_1))
                            .py(px(SPACE_1)),
                    ),
            );
        if entry.kind == "need"
            && let Some(need) = feed.needs.iter().find(|need| need.task_id == entry.task)
        {
            let mut controls = div()
                .flex()
                .flex_wrap()
                .gap(px(SPACE_1))
                .px(px(SPACE_3))
                .pb(px(SPACE_1));
            for (choice_index, choice) in need.options.iter().enumerate() {
                let choice = choice.clone();
                let need = need.clone();
                controls = controls.child(
                    Button::new(SharedString::from(format!(
                        "report-away-option-{index}-{choice_index}"
                    )))
                    .outline()
                    .label(if choice.action.is_none() {
                        "Open terminal".into()
                    } else {
                        choice.label.clone()
                    })
                    .disabled(self.away.pending.is_some())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if choice.action.as_deref() == Some("answer_need") {
                            view.answer_away(need.clone(), choice.clone(), cx);
                        } else {
                            cx.emit(ShowAgent(need.task_id.clone()));
                        }
                    })),
                );
            }
            controls = controls.children(self.away_error_mark(&need.need_id, false));
            if need.options.is_empty() {
                let task = need.task_id.clone();
                controls = controls.child(
                    Button::new(SharedString::from(format!("report-away-agent-{index}")))
                        .ghost()
                        .label("Open terminal")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowAgent(task.clone())))),
                );
            }
            if need.text_reply {
                controls = controls.child(self.reply_control(need, &index.to_string(), window, cx));
            }
            row = row.child(controls);
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn recap_overlap_notices_keep_the_peer_after_live_context_clears() {
        for text in [
            "Overlap with Live status (t247)\nRisk: Will conflict",
            "Live overlap with t247: Live status\nRisk in this snapshot: Will conflict",
        ] {
            assert_eq!(overlap_notice_peer(text).as_deref(), Some("t247"));
        }
        assert_eq!(overlap_notice_peer("Please review the overlap"), None);
        assert_eq!(
            overlap_notice_peer("Overlap with Example (not a task)"),
            None
        );
    }

    fn feed() -> Feed {
        let now = now_ms();
        Feed {
            task: "t1".into(),
            since: 1,
            events: (0..10)
                .map(|index| Entry {
                    at: now - (20 - index) * 60_000,
                    task: "t1".into(),
                    kind: "step".into(),
                    title: format!("Completed step {}", index + 1),
                    detail: String::new(),
                    target: Target {
                        peer: None,
                        step: Some("1".into()),
                        requested_at: None,
                        log: None,
                        sha: None,
                    },
                })
                .collect(),
            needs: vec![Need {
                task_id: "t1".into(),
                need_id: "question".into(),
                since: now - 120_000,
                prompt: "Run the focused checks or the full suite?".into(),
                text_reply: true,
                options: vec![Choice {
                    option_id: "focused".into(),
                    label: "Focused checks".into(),
                    action: Some("answer_need".into()),
                }],
            }],
            tells: vec![Tell {
                task: "t1".into(),
                at: now - 30 * 60_000,
                text: "Keep the existing assertions.".into(),
            }],
        }
    }

    #[::core::prelude::v1::test]
    fn context_keeps_needs_first_and_caps_at_eight() {
        let mut feed = feed();
        let (needs, tells) = feed.context(false);
        assert_eq!((needs.len(), tells.len()), (1, 1));
        assert!(!feed.collapses());
        feed.tells = (0..10)
            .map(|at| Tell {
                task: "t1".into(),
                at,
                text: format!("note {at}"),
            })
            .collect();
        let (needs, tells) = feed.context(false);
        assert_eq!(needs.len() + tells.len(), 8);
        assert_eq!(needs[0].kind, "need");
        assert!(tells.windows(2).all(|rows| rows[0].at <= rows[1].at));
        assert_eq!(tells.last().unwrap().detail, "note 9");
        assert!(feed.collapses());
        assert_eq!(feed.context(true).1.len(), 10);
        feed.events.clear();
        let (needs, tells) = feed.context(false);
        assert!(
            needs.is_empty() && tells.is_empty() && feed.summary().is_empty(),
            "old context alone never creates a recap"
        );
    }

    #[::core::prelude::v1::test]
    fn summary_folds_each_kind_of_change_into_one_part() {
        let row = |at, kind: &str, title: &str, detail: &str| Entry {
            at,
            task: "t185".into(),
            kind: kind.into(),
            title: title.into(),
            detail: detail.into(),
            target: Target::default(),
        };
        // t185's recap: every change appears once, the queue's log line drops.
        let feed = Feed {
            task: "t185".into(),
            since: 1,
            events: vec![
                row(1, "step", "Move the submodules", "git mv"),
                row(2, "tell", "You said", "Cargo.lock is outside your scope"),
                row(3, "commit", "refactor(kernel): move", "29f53305"),
                row(4, "commit", "refactor(kernel): split", "faacf5a4"),
                row(5, "diff", "Branch changes", "12 files · +4271 −4243"),
                row(6, "step", "Split kernel.rs", "Split"),
                row(7, "check", "Check passed", "cargo test"),
                row(8, "need", "Needs you", "Review blocked"),
                row(9, "merge", "blockers: review has not passed", ""),
                row(10, "merge", "Merge queued", "Waiting for review"),
            ],
            needs: Vec::new(),
            tells: Vec::new(),
        };
        let parts = feed.summary();
        assert_eq!(
            parts
                .iter()
                .map(|part| part.label.as_str())
                .collect::<Vec<_>>(),
            [
                "2 steps done",
                "2 commits",
                "+4271 −4243",
                "Check passed",
                "Merge queued"
            ]
        );
        let opened: Vec<_> = parts.iter().map(|part| part.entry.at).collect();
        assert_eq!(opened, [6, 4, 5, 7, 10], "each part opens its latest event");
        assert_eq!(parts[3].ink, Some(GREEN));
        let log_only = Feed {
            events: vec![row(1, "merge", "checking: Run tests", "")],
            ..feed
        };
        assert!(log_only.summary().is_empty());
    }

    #[::core::prelude::v1::test]
    fn acknowledgement_keeps_the_cutoff_until_another_workspace_is_selected() {
        let mut visit = Visit::default();
        visit.enter("t1", Some(20));
        visit.feed = Some(feed());
        visit.enter("t1", None);
        assert_eq!(visit.since, Some(20));
        assert!(visit.feed.is_some());
        visit.enter("t2", None);
        visit.enter("t1", None);
        assert!(visit.since.is_none());
        assert!(visit.feed.is_none());
    }

    #[gpui_kit::test]
    fn native_recap_expands_routes_rows_and_hides_empty_or_seen_visits(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let captured = Rc::new(RefCell::new(None));
        let saved = captured.clone();
        let actions = Rc::new(RefCell::new(Vec::<String>::new()));
        let action_events = actions.clone();
        let window = cx.open_window(size(px(1100.), px(1400.)), |window, cx| {
            let view = cx.new(|cx| {
                let entity = cx.entity();
                let events = action_events.clone();
                cx.subscribe(&entity, move |_, _, event: &ShowOverlap, _| {
                    events.borrow_mut().push(format!("overlap:{}:{}", event.workspace, event.peer))
                }).detach();
                let events = action_events.clone();
                cx.subscribe(&entity, move |_, _, event: &ShowAgent, _| {
                    events.borrow_mut().push(format!("agent:{}", event.0))
                })
                .detach();
                let events = action_events.clone();
                cx.subscribe(&entity, move |_, _, event: &ShowChanges, _| {
                    events
                        .borrow_mut()
                        .push(format!("diff:{}", event.workspace))
                })
                .detach();
                let events = action_events.clone();
                cx.subscribe(&entity, move |_, _, event: &ShowMerge, _| {
                    events.borrow_mut().push(format!("merge:{}", event.0))
                })
                .detach();
                let events = action_events.clone();
                cx.subscribe(
                    &entity,
                    move |_, _, event: &crate::workspace_tabs::ShowCheck, _| {
                        events
                            .borrow_mut()
                            .push(format!("check:{}", event.workspace))
                    },
                )
                .detach();
                let mut view = ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: "t1".into(),
                    unseen: true,
                    last_seen_at: Some(1),
                    ..Default::default()
                });
                view.report = Some(
                    serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap(),
                );
                let mut member = view.task.clone().unwrap();
                member.review_history.push(serde_json::from_value(serde_json::json!({"reviewer":"you","state":"passed","summary":"Reviewed","at_steps":2,"requested_at":30,"finished_at":40})).unwrap());
                view.agents = vec![member];
                view.away.enter("t1", Some(1));
                view.away.feed = Some(feed());
                view
            });
            saved.replace(Some(view.clone()));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = captured.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-away").is_some());
            assert!(window.try_find("report-away-row-0").is_some());
            assert!(window.try_find("report-away-row-1").is_some());
            assert!(window.try_find("report-away-row-2").is_none());
            assert!(window.try_find("report-away-summary").is_some());
            assert!(window.try_find("report-away-show-all").is_none());
            assert!(
                window.find("report-away-row-0").bounds().top()
                    < window.find("report-away-summary").bounds().top()
                    && window.find("report-away-summary").bounds().top()
                        < window.find("report-away-row-1").bounds().top(),
                "needs lead, then the changes, then what you said"
            );
            assert!(
                window.find("report-away").bounds().top()
                    < window.find("report-full-title").bounds().top()
            );
            window.click("report-away-open-0", cx);
            window.click("report-away-part-0", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(actions.borrow().as_slice(), ["agent:t1"]);
        view.update(cx, |view, _| {
            assert!(
                view.scroll.offset().y < px(0.),
                "the steps part scrolls to the latest step"
            );
            view.scroll.set_offset(point(px(0.), px(0.)));
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-away-option-0-0").is_some());
            assert!(window.try_find("report-away-reply-0").is_some());
            view.update(cx, |view, cx| {
                assert!(view.away.drafts.contains_key("question"));
                view.reply_away(feed().needs[0].clone(), cx);
                assert_eq!(view.away.error.as_deref(), Some("Write a reply first."));
                assert!(view.away.pending.is_none());
                view.away.error = None;
            });
            view.update(cx, |view, cx| {
                for kind in [
                    "commit", "diff", "merge", "check", "need", "tell", "overlap",
                ] {
                    view.open_away_row(
                        &Entry {
                            at: 1,
                            task: "t1".into(),
                            kind: kind.into(),
                            title: String::new(),
                            detail: String::new(),
                            target: Target {
                                peer: Some("t247".into()),
                                sha: Some("1234567890abcdef".into()),
                                ..Default::default()
                            },
                        },
                        window,
                        cx,
                    );
                    if kind == "commit" {
                        assert_eq!(view.page(), Page::Commits);
                        assert_eq!(
                            view.changes.selected_commit.as_deref(),
                            Some("1234567890abcdef")
                        );
                    } else if kind == "diff" {
                        assert_eq!(view.page(), Page::Files);
                    }
                }
                let anchor = view.anchors.get("step:t1:1").unwrap();
                assert!(anchor.y.get().is_some());
                view.open_away_row(
                    &Entry {
                        at: 1,
                        task: "t1".into(),
                        kind: "tell".into(),
                        title: "You said".into(),
                        detail: "Overlap with Live status (t247)\nRisk: Will conflict".into(),
                        target: Target::default(),
                    },
                    window,
                    cx,
                );
                view.open_away_row(
                    &Entry {
                        at: 1,
                        task: "t1".into(),
                        kind: "step".into(),
                        title: String::new(),
                        detail: String::new(),
                        target: Target {
                            peer: None,
                            step: Some("1".into()),
                            requested_at: None,
                            log: None,
                            sha: None,
                        },
                    },
                    window,
                    cx,
                );
                assert!(view.scroll.offset().y < px(0.));
                view.pages.insert("t1".into(), Page::Summary);
                assert!(view.anchors.get("review:t1:30").unwrap().y.get().is_some());
                view.scroll.set_offset(point(px(0.), px(0.)));
                view.open_away_row(
                    &Entry {
                        at: 40,
                        task: "t1".into(),
                        kind: "review".into(),
                        title: "Review passed".into(),
                        detail: "Reviewed".into(),
                        target: Target {
                            requested_at: Some(30),
                            ..Default::default()
                        },
                    },
                    window,
                    cx,
                );
                assert!(view.scroll.offset().y < px(0.));
            });
        })
        .unwrap();
        assert_eq!(
            &actions.borrow()[1..],
            [
                "merge:t1",
                "check:t1",
                "agent:t1",
                "agent:t1",
                "overlap:t1:t247",
                "overlap:t1:t247"
            ]
        );
        view.update(cx, |view, cx| {
            view.away.feed.as_mut().unwrap().events.clear();
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-away").is_none());
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.away.feed = None;
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find("report-away").is_none(),
                "loading never introduces a recap heading"
            );
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.away.error = Some("Could not load recent changes".into());
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find("report-away").is_some(),
                "failed reads remain visible without a loading placeholder"
            );
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.away.feed = Some(feed());
            view.away.feed.as_mut().unwrap().events.clear();
            view.away.error = Some("Could not send answer: The question changed".into());
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.try_find("report-away").is_some(),
                "failed submissions remain visible"
            );
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.away.feed = Some(feed());
            view.away.enter("t2", None);
            view.away.enter("t1", None);
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-away").is_none());
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.away.feed = Some(feed());
            view.away.since = None;
            view.agents[0].workspace_status =
                crate::workspace_status::WorkspaceStatus::new("waiting");
            view.agents[0].workspace_status.needs = Some(crate::workspace_status::Need::Reply {
                prompt: "Which checks?".into(),
            });
            view.report.as_mut().unwrap().agents[0].task = "t1".into();
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-away").is_none());
            assert!(window.try_find("report-away-reply-current-t1").is_some());
        })
        .unwrap();
    }
}
