use super::*;
use crate::daemon::{DiffStat, TaskInfo};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct History {
    pub tasks: Vec<TaskInfo>,
    pub reports: BTreeMap<String, Facts>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    generation: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Facts {
    pub merged: bool,
    pub diff: DiffStat,
}

#[derive(Deserialize)]
struct Snapshot {
    tasks: Vec<TaskInfo>,
}

impl History {
    pub fn filtered(&self, query: &str) -> Vec<&TaskInfo> {
        let query = search::words(query);
        self.tasks
            .iter()
            .filter(|task| {
                let fields = [
                    &task.title,
                    &task.id,
                    task.branch.as_deref().unwrap_or_default(),
                    &task.module,
                ];
                let words: Vec<_> = fields.into_iter().flat_map(search::words).collect();
                query
                    .iter()
                    .all(|prefix| words.iter().any(|word| word.starts_with(prefix)))
            })
            .collect()
    }

    pub fn reset(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Default::default()
        };
    }

    pub fn facts(&self, task: &TaskInfo) -> Option<&Facts> {
        self.reports.get(report_id(task))
    }
}

fn report_id(task: &TaskInfo) -> &str {
    task.workspace.as_deref().unwrap_or(&task.id)
}

fn ordered(tasks: Vec<TaskInfo>) -> Vec<TaskInfo> {
    let mut tasks: Vec<_> = tasks.into_iter().filter(|task| task.settled).collect();
    tasks.sort_by_key(|task| std::cmp::Reverse(task.settled_at));
    tasks
}

fn read(endpoint: &Endpoint) -> Result<History, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let snapshot: Snapshot = loading::request(
        endpoint,
        "/api/state",
        "settled tasks",
        Duration::from_secs(10),
    )?;
    let tasks = ordered(snapshot.tasks);
    let mut reports = BTreeMap::new();
    let mut error = None;
    let owners: BTreeSet<_> = tasks.iter().map(report_id).collect();
    for id in owners {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let result = if timeout.is_zero() {
            Err("Settled report details timed out. Try again.".into())
        } else {
            loading::request(
                endpoint,
                &format!("/api/tasks/{}/report", daemon::path_segment(id)),
                "settled report details",
                timeout,
            )
        };
        match result {
            Ok(facts) => {
                reports.insert(id.to_owned(), facts);
            }
            Err(message) => error = Some(message),
        }
    }
    Ok(History {
        tasks,
        reports,
        loaded: true,
        error,
        ..Default::default()
    })
}

fn merge_label(facts: Option<&Facts>) -> &'static str {
    match facts {
        Some(facts) if facts.merged => "merged",
        Some(_) => "not merged",
        None => "merge state unavailable",
    }
}

impl Settings {
    pub(super) fn open_settled_report(&self, id: &str, cx: &mut Context<Self>) {
        if self
            .settled
            .tasks
            .iter()
            .any(|task| task.id == id && task.settled)
        {
            let target = crate::workbench::RevealSettledTask {
                endpoint: self.endpoint.url(),
                task: id.into(),
            };
            // App dispatch updates the active window, after its click handler releases it.
            cx.defer(move |cx| cx.dispatch_action(&target));
        }
    }

    pub(super) fn settled_toolbar(&self) -> Div {
        let count = format!(
            "{} of {}",
            self.settled.filtered(&self.settled_query).len(),
            self.settled.tasks.len()
        );
        div()
            .flex_none()
            .min_w_0()
            .px(px(SETTINGS_CONTENT_PADDING))
            .pb(px(SPACE_3))
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.settled_search)
                        .accessibility_label("Search settled tasks by title, id, branch or module")
                        .prefix(
                            gpui_cn::Icon::from(gpui_kit::assets::IconName::Search).size(px(ICON)),
                        )
                        .cleanable(true)
                        .h(px(ROW))
                        .text_size(px(UI_TEXT)),
                ),
            )
            .child(
                metadata(count.clone())
                    .id("settled-count")
                    .flex_none()
                    .aria_label(format!("{count} settled tasks")),
            )
    }

    pub(super) fn load_settled(&mut self, cx: &mut Context<Self>) {
        if self.settled.loading || !self.project_available {
            return;
        }
        self.settled.loading = true;
        self.settled.error = None;
        self.settled.generation = self.settled.generation.wrapping_add(1);
        let generation = self.settled.generation;
        let endpoint = self.endpoint.clone();
        let updates = background(move || read(&endpoint));
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.settled.generation != generation {
                        return;
                    }
                    match result {
                        Ok(history) => {
                            view.settled = History {
                                generation,
                                ..history
                            }
                        }
                        Err(error) => {
                            view.settled.loading = false;
                            view.settled.loaded = true;
                            view.settled.error = Some(error);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn settled_page(&self, cx: &mut Context<Self>) -> Div {
        let mut page = div().min_w_0().flex().flex_col();
        if self.settled.loading {
            page = page.child(metadata("Loading settled tasks…").id("settled-loading"));
        }
        let matches = self.settled.filtered(&self.settled_query);
        if self.settled.loaded && matches.is_empty() && self.settled.error.is_none() {
            let message = if self.settled.tasks.is_empty() {
                "No settled tasks yet.".into()
            } else {
                format!("No settled tasks match “{}”.", self.settled_query)
            };
            page = page.child(metadata(message).id("settled-empty"));
        }
        let now = crate::workspace_report::now_ms();
        for task in matches {
            let id = task.id.clone();
            let facts = self.settled.facts(task);
            let relative = crate::relative_time::relative(task.settled_at, now);
            let branch = task.branch.as_deref().unwrap_or("Branch unavailable");
            let merge = merge_label(facts);
            let progress = format!("{}/{} steps", task.progress.done, task.progress.total);
            let label = format!(
                "{}, settled {relative}, {merge}, {branch}, {progress}",
                crate::workspaces::workspace_name(task)
            );
            page = page.child(
                gpui_kit::base::Button::new(SharedString::from(format!(
                    "settled-task-{}",
                    task.id
                )))
                .accessibility_label(label)
                .w_full()
                .min_w_0()
                .h(px(SETTINGS_SETTLED_ROW_HEIGHT))
                .text_size(px(UI_TEXT))
                .line_height(px(SETTINGS_ROW_LINE_HEIGHT))
                .text_color(rgb(TEXT))
                .justify_start()
                .rounded(px(ROW_RADIUS))
                .hover(|style| style.bg(rgb(HOVER)))
                .focus_visible(|style| style.border_1().border_color(rgb(ACCENT)))
                .on_click(cx.listener(move |view, _, _, cx| view.open_settled_report(&id, cx)))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .px(px(SPACE_1))
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(crate::workspaces::workspace_name(task).to_owned()),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(DETAIL_TEXT))
                                .text_color(rgb(MUTED))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .id(SharedString::from(format!("settled-time-{}", task.id)))
                                .child(format!("{relative} · {merge} · {progress} · {branch}")),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .gap(px(SPACE_1))
                        .text_size(px(SMALL_TEXT))
                        .when_some(facts, |stat, facts| {
                            stat.child(
                                div()
                                    .text_color(rgb(GREEN))
                                    .child(format!("+{}", facts.diff.insertions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(RED))
                                    .child(format!("−{}", facts.diff.deletions)),
                            )
                        }),
                ),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn task(id: &str, settled: bool, at: Option<u64>) -> TaskInfo {
        TaskInfo {
            id: id.into(),
            settled,
            settled_at: at,
            ..Default::default()
        }
    }

    #[test]
    fn every_settled_task_is_ordered_newest_first_with_stable_ties_and_missing_last() {
        let tasks = ordered(vec![
            task("missing", true, None),
            task("old", true, Some(1)),
            task("new", true, Some(3)),
            task("active", false, Some(4)),
            task("tie", true, Some(3)),
        ]);
        assert_eq!(
            tasks
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["new", "tie", "old", "missing"]
        );
        let mut guest = task("guest", true, Some(3));
        guest.workspace = Some("new".into());
        assert_eq!(ordered(vec![guest]).len(), 1);
        let many = ordered(
            (0..48)
                .map(|id| task(&format!("t{id}"), true, Some(id)))
                .collect(),
        );
        assert_eq!(many.len(), 48);
        assert_eq!(many[0].id, "t47");
    }

    #[test]
    fn history_search_matches_word_prefixes_across_every_field_and_clear_restores_order() {
        let mut first = task("t47", true, Some(3));
        first.title = "Settings opened at launch".into();
        first.branch = Some("treadle/settings-startup".into());
        first.module = "app-settings".into();
        let mut second = task("t12", true, Some(1));
        second.title = "Terminal sizing".into();
        second.module = "terminal".into();
        let history = History {
            tasks: ordered(vec![second, first]),
            ..Default::default()
        };
        for query in ["SET op", "t4", "treadle start", "APP SET", " launch   t47 "] {
            let rows = history.filtered(query);
            assert_eq!(rows.len(), 1, "{query}");
            assert_eq!(rows[0].id, "t47");
        }
        for query in ["missing", "ettings", "settings terminal"] {
            assert!(history.filtered(query).is_empty(), "{query}");
        }
        assert_eq!(history.filtered("terminal").len(), 1);
        assert_eq!(
            history
                .filtered("")
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["t47", "t12"]
        );
        assert_eq!(history.filtered(" \t !!!").len(), 2);
        assert!(History::default().filtered("").is_empty());
    }
}
