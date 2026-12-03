//! Workspace report and its visibility-scoped background poller.

use crate::{
    daemon::{self, DiffFile, DiffStat, Endpoint, Progress, Step, TaskInfo},
    relative_time::relative,
    theme::*,
};
use gpui_cn::{Button, Icon};
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, ElementExt as _},
    prelude::FluentBuilder as _,
    *,
};
use serde::Deserialize;
use std::{
    cell::Cell,
    rc::Rc,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod agents;
mod away;
pub(crate) mod changes;
pub(crate) mod diff_model;
pub(crate) mod diff_view;
pub(crate) mod fixture;
mod human_review;
#[path = "workspace_report/copy_back.rs"]
mod main_folder;
mod merge_ui;
mod overlap_tab;
pub(crate) use overlap_tab::{ShowConflictFile, ShowOverlap};

#[cfg(test)]
pub(crate) fn tooltip_examples() -> [&'static str; 4] {
    [
        merge_ui::merge_hint(false, true),
        merge_ui::merge_hint(false, false),
        merge_ui::merge_hint(true, false),
        "Cancel merge",
    ]
}
mod overlaps;
mod review_summary;
mod spec_page;
pub(crate) mod status_chip;
mod summary;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Summary,
    Spec,
    Agents,
    Commits,
    Files,
}
impl Page {
    const ALL: [Self; 5] = [
        Self::Summary,
        Self::Spec,
        Self::Agents,
        Self::Commits,
        Self::Files,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::Spec => "Spec",
            Self::Agents => "Agents",
            Self::Commits => "Commits",
            Self::Files => "Files",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StatusTime {
    pub working_ms: u64,
    pub waiting_ms: u64,
    pub idle_ms: u64,
    pub stuck_ms: u64,
    #[serde(default)]
    pub hibernated_ms: u64,
}
impl StatusTime {
    pub fn total(&self) -> u64 {
        self.working_ms
            .saturating_add(self.waiting_ms)
            .saturating_add(self.idle_ms)
            .saturating_add(self.stuck_ms)
            .saturating_add(self.hibernated_ms)
    }
    fn parts(&self) -> [(&'static str, u64, u32); 5] {
        [
            ("Working", self.working_ms, ACCENT),
            ("Waiting", self.waiting_ms, AMBER),
            ("Idle", self.idle_ms, MUTED),
            ("Stuck", self.stuck_ms, RED),
            ("Hibernated", self.hibernated_ms, BORDER),
        ]
    }
}
#[derive(Clone, Debug, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub turns: u64,
    pub model: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct AgentReport {
    #[serde(default)]
    pub workspace_status: crate::workspace_status::WorkspaceStatus,
    #[serde(default)]
    pub evidence: Vec<crate::evidence_types::Evidence>,
    #[serde(default)]
    pub review_rounds: usize,
    pub task: String,
    pub title: String,
    pub agent: Option<String>,
    pub profile: Option<String>,
    pub approval: String,
    pub progress: Progress,
    pub steps: Vec<Step>,
    pub sessions: Vec<String>,
    pub time: StatusTime,
    pub peak_rss_mb: f64,
    pub wakes: u64,
    pub usage: Option<Usage>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub at: u64,
}
#[derive(Clone, Debug, Deserialize)]
pub struct WorkspaceReport {
    #[serde(default)]
    pub archive_files_removed: bool,
    #[serde(default)]
    check: Option<summary::Check>,
    #[serde(default)]
    merged_commit: Option<String>,
    #[serde(skip)]
    overlaps: Vec<overlaps::Overlap>,
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(default)]
    pub review_rounds: usize,
    #[serde(default)]
    pub cleanup: Option<String>,
    pub id: String,
    pub title: String,
    pub module: String,
    pub branch: Option<String>,
    pub created_at: u64,
    pub dispatched_at: Option<u64>,
    #[serde(default)]
    pub settled_at: Option<u64>,
    #[serde(default)]
    pub merged: bool,
    pub elapsed_ms: u64,
    pub time: StatusTime,
    pub progress: Progress,
    pub agents: Vec<AgentReport>,
    pub usage: Option<Usage>,
    pub diff: DiffStat,
    pub files: Vec<DiffFile>,
    pub commits: Vec<Commit>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else {
        let h = s / 3600;
        let m = (s / 60) % 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    }
}
/// Disk sizes in decimal units, as Finder shows them: 640 MB, 4.2 GB, 19 GB.
pub fn disk_size(bytes: u64) -> String {
    const KB: f64 = 1e3;
    const MB: f64 = 1e6;
    const GB: f64 = 1e9;
    const TB: f64 = 1e12;
    let value = bytes as f64;
    if value >= TB {
        format!("{:.1} TB", value / TB)
    } else if value >= 9.95 * GB {
        format!("{:.0} GB", value / GB)
    } else if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else {
        format!("{:.0} KB", value / KB)
    }
}

pub fn compact(n: u64) -> String {
    let (value, suffix) = if n >= 999_950 {
        (n as f64 / 1_000_000., "M")
    } else if n >= 1000 {
        (n as f64 / 1000., "k")
    } else {
        return n.to_string();
    };
    format!(
        "{}{suffix}",
        format!("{value:.1}")
            .trim_end_matches('0')
            .trim_end_matches('.')
    )
}
fn count_label(n: u64, noun: &str) -> String {
    match n {
        0 => format!("No {noun}s"),
        1 => format!("1 {noun}"),
        _ => format!("{} {noun}s", compact(n)),
    }
}
pub fn cache_hit(usage: Option<&Usage>) -> Option<f64> {
    let usage = usage?;
    let total = usage.input as u128 + usage.cache_read as u128 + usage.cache_write as u128;
    (total > 0).then(|| usage.cache_read as f64 / total as f64)
}
fn cache_label(usage: Option<&Usage>) -> String {
    cache_hit(usage)
        .map(|v| format!("{:.0}%", v * 100.))
        .unwrap_or_else(|| "—".into())
}
fn tokens(usage: Option<&Usage>) -> String {
    usage
        .map(|u| compact(u.input.saturating_add(u.output)))
        .unwrap_or_else(|| "—".into())
}
fn meta(agent: &AgentReport) -> String {
    [
        agent.agent.as_deref(),
        agent.profile.as_deref(),
        Some(agent.approval.as_str()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

fn row_ink(color: u32) -> Hsla {
    if color == RED {
        gpui_cn::theme::mix(rgb(RED).into(), rgb(TEXT).into(), 0.3)
    } else {
        rgb(color).into()
    }
}

pub struct Unsettle(pub String);
pub struct ShowPlan(pub String);
impl EventEmitter<ShowPlan> for ReportView {}
pub struct PlanDecision {
    pub task: String,
    pub send_back: bool,
    pub add_agent: bool,
}
impl EventEmitter<PlanDecision> for ReportView {}
impl EventEmitter<Unsettle> for ReportView {}
pub struct ShowChanges {
    pub workspace: String,
    pub path: String,
}
impl EventEmitter<ShowChanges> for ReportView {}
pub struct ShowFile {
    pub workspace: String,
    pub path: String,
}
impl EventEmitter<ShowFile> for ReportView {}

pub struct ShowMerge(pub String);
pub struct ShowAgent(pub String);
impl EventEmitter<ShowAgent> for ReportView {}
impl EventEmitter<ShowMerge> for ReportView {}
impl EventEmitter<crate::image_viewer::OpenImages> for ReportView {}

struct Update {
    id: String,
    generation: u64,
    result: Result<LoadedReport, String>,
    reconnecting: bool,
}
type Selection = Option<(String, u64, bool, Option<u64>)>;

struct LoadedReport {
    report: WorkspaceReport,
    details: Vec<TaskInfo>,
    activity: Option<Result<away::Feed, String>>,
}

pub struct ReportView {
    overlap_target: Option<overlap_tab::Target>,
    changes: changes::Changes,
    selected_file: Option<String>,
    screen: agents::LastScreen,
    specs: spec_page::Specs,
    overlap_actions: overlaps::Actions,
    pages: std::collections::HashMap<String, Page>,
    away: away::Visit,
    anchors: std::collections::HashMap<String, away::ReportAnchor>,
    endpoint: Endpoint,
    composers: std::collections::HashMap<String, Entity<human_review::HumanReview>>,
    folder_actions: Entity<main_folder::FolderActions>,
    active_review: Option<String>,
    draft_workspace: Option<String>,
    merges: Entity<merge_ui::MergeQueue>,
    evidence: std::collections::HashMap<String, Entity<crate::evidence::EvidenceView>>,
    task: Option<TaskInfo>,
    agents: Vec<TaskInfo>,
    details: std::collections::HashMap<String, TaskInfo>,
    report: Option<WorkspaceReport>,
    error: Option<String>,
    loading: bool,
    /// Whether the last poll failed because the server is unreachable.
    reconnecting: bool,
    generation: u64,
    requests: Sender<Selection>,
    scroll: ScrollHandle,
    viewport_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    shared_cancelling: Option<String>,
    overlap_names: std::collections::HashMap<String, String>,
    /// The main checkout's branch, which workspaces diff against.
    base_branch: Option<String>,
    _poll: Task<()>,
}

impl ReportView {
    fn composer(
        &mut self,
        task: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<human_review::HumanReview> {
        if let Some(composer) = self.composers.get(task) {
            return composer.clone();
        }
        let composer = cx.new(|cx| {
            human_review::HumanReview::new(self.endpoint.clone(), task.into(), window, cx)
        });
        cx.observe(&composer, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&composer, |view, _, event, cx| {
            match event {
                human_review::Event::Cancel => view.active_review = None,
                human_review::Event::Submitted(task) => {
                    view.details.insert(task.id.clone(), task.clone());
                    for agent in &mut view.agents {
                        if agent.id == task.id {
                            *agent = task.clone();
                        }
                    }
                    if view
                        .task
                        .as_ref()
                        .is_some_and(|selected| selected.id == task.id)
                    {
                        view.task = Some(task.clone());
                    }
                    view.composers.remove(&task.id);
                    view.active_review = None;
                }
            }
            cx.notify();
        })
        .detach();
        self.composers.insert(task.into(), composer.clone());
        composer
    }

    fn review_controls(&self, task: &TaskInfo, cx: &mut Context<Self>) -> Div {
        let approve = task.id.clone();
        let changes = task.id.clone();
        let pending = self
            .composers
            .get(&task.id)
            .is_some_and(|composer| composer.read(cx).pending());
        div()
            .flex()
            .flex_wrap()
            .gap(px(SPACE_1))
            .child(
                Button::new(SharedString::from(format!(
                    "report-review-approve-{}",
                    task.id
                )))
                .primary()
                .label("Approve")
                .disabled(pending)
                .accessibility_label(format!("Approve {}", task.title))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.active_review = Some(approve.clone());
                    view.composer(&approve, window, cx)
                        .update(cx, |composer, cx| composer.submit(true, cx));
                    cx.notify();
                })),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "report-request-changes-{}",
                    task.id
                )))
                .ghost()
                .label("Request changes…")
                .disabled(pending)
                .accessibility_label(format!("Request changes for {}", task.title))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.active_review = Some(changes.clone());
                    view.composer(&changes, window, cx)
                        .update(cx, |composer, cx| composer.focus(window, cx));
                    cx.notify();
                })),
            )
    }

    fn comment_action(
        &self,
        task: String,
        step: Option<String>,
        evidence: Option<String>,
        label: String,
        cx: &mut Context<Self>,
    ) -> Button {
        let pending = self
            .composers
            .get(&task)
            .is_some_and(|composer| composer.read(cx).pending());
        Button::new(SharedString::from(format!(
            "comment-{}-{}",
            task,
            evidence.as_deref().or(step.as_deref()).unwrap_or("task")
        )))
        .ghost()
        .label("Comment")
        .disabled(pending)
        .accessibility_label(format!("Comment on {label}"))
        .on_click(cx.listener(move |view, _, window, cx| {
            view.active_review = Some(task.clone());
            view.composer(&task, window, cx).update(cx, |composer, cx| {
                composer.comment(step.clone(), evidence.clone(), label.clone(), window, cx)
            });
            view.scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }))
    }

    fn evidence_block(
        &mut self,
        capture: &crate::evidence_types::Evidence,
        group: &[std::path::PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let evidence = self
            .evidence
            .entry(capture.id.clone())
            .or_insert_with(|| {
                let evidence =
                    cx.new(|cx| crate::evidence::EvidenceView::new(capture.clone(), window, cx));
                cx.subscribe(
                    &evidence,
                    |_, _, event: &crate::image_viewer::OpenImages, cx| cx.emit(event.clone()),
                )
                .detach();
                evidence
            })
            .clone();
        evidence.update(cx, |view, _| view.group = group.to_vec());
        let owner = self.agents.iter().find(|task| task.id == capture.task);
        let target = owner
            .and_then(|task| task.review_of.clone())
            .unwrap_or_else(|| capture.task.clone());
        let step = if target == capture.task {
            capture.step.clone()
        } else {
            None
        };
        let label = capture.label.clone().unwrap_or_else(|| capture.id.clone());
        div()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SPACE_1))
            .child(evidence)
            .child(div().flex().justify_end().child(self.comment_action(
                target,
                step,
                Some(capture.id.clone()),
                label,
                cx,
            )))
    }
    pub fn new(endpoint: Endpoint, cx: &mut Context<Self>) -> Self {
        let (requests, updates) = poll(endpoint.clone());
        Self::with_updates(endpoint, requests, updates, cx)
    }

    #[cfg(test)]
    fn fixture(endpoint: Endpoint, cx: &mut Context<Self>) -> Self {
        // OS-thread channel wakes violate GPUI's deterministic test scheduler.
        let (requests, _) = mpsc::channel();
        let (_, updates) = gpui_kit::base::async_util::unbounded();
        Self::with_updates(endpoint, requests, updates, cx)
    }

    fn with_updates(
        endpoint: Endpoint,
        requests: Sender<Selection>,
        updates: gpui_kit::base::async_util::Receiver<Update>,
        cx: &mut Context<Self>,
    ) -> Self {
        let merges = cx.new(|cx| merge_ui::MergeQueue::new(endpoint.clone(), cx));
        cx.observe(&merges, |_, _, cx| cx.notify()).detach();
        let folder_actions = cx.new(|_| main_folder::FolderActions::new(endpoint.clone()));
        let poll = cx.spawn(async move |view, cx| {
            while let Ok(update) = updates.recv().await {
                if view
                    .update(cx, |view, cx| {
                        if view.generation != update.generation
                            || view.task.as_ref().is_none_or(|t| t.id != update.id)
                        {
                            return;
                        }
                        view.loading = false;
                        view.reconnecting = update.reconnecting;
                        let result = update.result.map(|loaded| view.accept_loaded(loaded));
                        daemon::PollUpdate {
                            result,
                            reconnecting: update.reconnecting,
                        }
                        .apply(&mut view.report, &mut view.error);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            overlap_target: None,
            selected_file: None,
            changes: Default::default(),
            pages: Default::default(),
            screen: Default::default(),
            specs: Default::default(),
            overlap_actions: Default::default(),
            away: Default::default(),
            anchors: Default::default(),
            endpoint,
            composers: Default::default(),
            folder_actions,
            active_review: None,
            draft_workspace: None,
            merges,
            evidence: Default::default(),
            task: None,
            agents: Vec::new(),
            details: std::collections::HashMap::new(),
            report: None,
            error: None,
            loading: false,
            reconnecting: false,
            generation: 0,
            requests,
            scroll: ScrollHandle::new(),
            viewport_bounds: Rc::new(Cell::new(None)),
            shared_cancelling: None,
            overlap_names: Default::default(),
            base_branch: None,
            _poll: poll,
        }
    }
    pub fn set_agents(&mut self, agents: Vec<TaskInfo>) {
        self.agents = agents;
    }
    pub(crate) fn set_overlap_names<'a>(
        &mut self,
        tasks: impl Iterator<Item = &'a TaskInfo>,
        cx: &mut Context<Self>,
    ) {
        let mut base_branch = None;
        let names = tasks
            .inspect(|task| {
                if task.id == "root" {
                    base_branch = task.branch.clone();
                }
            })
            .map(|task| {
                (
                    task.id.clone(),
                    crate::workspaces::workspace_name(task).to_owned(),
                )
            })
            .collect();
        if self.overlap_names != names || self.base_branch != base_branch {
            self.overlap_names = names;
            self.base_branch = base_branch;
            cx.notify();
        }
    }
    pub(crate) fn workspace_id(&self) -> Option<&str> {
        self.task.as_ref().map(|task| task.id.as_str())
    }
    fn page(&self) -> Page {
        self.workspace_id()
            .and_then(|id| self.pages.get(id))
            .copied()
            .unwrap_or_default()
    }
    fn page_control(&self, cx: &mut Context<Self>) -> Div {
        // A report or its specs that failed to load show their ⚠ after the
        // page control, whose segments are buttons.
        let report_error = self
            .error
            .clone()
            .filter(|_| self.unavailable().is_none())
            .map(|error| crate::ui::kit::ErrorMark::new("report-error", error));
        let spec_error = (self.page() == Page::Spec)
            .then(|| self.spec_load_mark(cx))
            .flatten();
        let changes_error = self.changes_load_mark(self.page());
        div()
            .p(px(SPACE_2))
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .max_w_full()
                    .p(px(SETTINGS_SCOPE_PADDING))
                    .rounded(px(SETTINGS_SCOPE_RADIUS))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .children(Page::ALL.map(|page| {
                        div().w(px(84.)).child(
                            crate::picker::scope_button(
                                match page {
                                    Page::Summary => "report-page-Summary",
                                    Page::Spec => "report-page-Spec",
                                    Page::Agents => "report-page-Agents",
                                    Page::Commits => "report-page-Commits",
                                    Page::Files => "report-page-Files",
                                },
                                page.label(),
                                self.page() == page,
                                false,
                            )
                            .accessibility_label(format!("Report {}", page.label()))
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    if let Some(task) = &view.task {
                                        view.pages.insert(task.id.clone(), page);
                                    }
                                    view.scroll.set_offset(point(px(0.), px(0.)));
                                    cx.notify();
                                },
                            )),
                        )
                    })),
            )
            .children(report_error)
            .children(spec_error)
            .children(changes_error)
    }
    fn accept_loaded(&mut self, loaded: LoadedReport) -> WorkspaceReport {
        self.refresh_changes();
        self.specs.refresh = true;
        if let Some(activity) = loaded.activity {
            match activity {
                Ok(feed) => {
                    self.away.feed = Some(feed);
                    self.away.error = None;
                }
                Err(error) => {
                    self.away.error = Some(format!("Could not load recent changes: {error}"));
                    self.away.failed = None;
                }
            }
        }
        for task in loaded.details {
            self.details.insert(task.id.clone(), task);
        }
        loaded.report
    }
    pub fn select(&mut self, task: Option<TaskInfo>, cx: &mut Context<Self>) {
        let status_changed = self.task.as_ref().map(|task| &task.workspace_status)
            != task.as_ref().map(|task| &task.workspace_status);
        if let Some(task) = &task {
            self.visit_workspace(task);
        }
        let workspace_changed =
            self.task.as_ref().map(|task| &task.id) != task.as_ref().map(|task| &task.id);
        if workspace_changed {
            self.evidence.clear();
            self.screen = Default::default();
            self.overlap_actions = Default::default();
            self.changes = Default::default();
            self.selected_file = None;
            self.anchors.clear();
        }
        if let Some(task) = &task {
            if self.draft_workspace.as_deref() != Some(task.id.as_str()) {
                self.composers.clear();
                self.active_review = None;
            }
            self.draft_workspace = Some(task.id.clone());
        }
        let changed = self.task.as_ref().map(|t| (&t.id, t.settled_at, t.settled))
            != task.as_ref().map(|t| (&t.id, t.settled_at, t.settled));
        self.task = task;
        if !changed {
            if status_changed {
                cx.notify();
            }
            return;
        }
        self.specs = Default::default();
        self.away.pending = None;
        self.report = None;
        self.details.clear();
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.request_report(cx);
    }
    /// Asks the poller for the selected workspace's report again, dropping
    /// any answer to an earlier request.
    fn request_report(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.error = None;
        self.reconnecting = false;
        self.loading = self.task.is_some();
        let _ = self.requests.send(self.task.as_ref().map(|t| {
            (
                t.id.clone(),
                self.generation,
                t.detail == Some(false)
                    || self.agents.iter().any(|agent| agent.detail == Some(false)),
                self.away.since,
            )
        }));
        cx.notify();
    }
    /// A report that failed to load with nothing earlier to show gets its
    /// own page instead of a blank one. Reconnecting is shown elsewhere.
    fn unavailable(&self) -> Option<&str> {
        self.error
            .as_deref()
            .filter(|_| self.report.is_none() && !self.loading && !self.reconnecting)
    }
    fn unavailable_page(&self, error: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("report-unavailable")
            .test_support()
            .p(px(SPACE_3))
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(
                        section_heading("Report unavailable")
                            .id("report-unavailable-title")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label("Report unavailable")
                            .test_support(),
                    )
                    .child(
                        crate::ui::kit::ErrorMark::new(
                            "report-unavailable-error",
                            error.to_owned(),
                        )
                        .retry(
                            "report-unavailable-retry",
                            "Retry loading report",
                            cx.listener(|view, _, _, cx| view.request_report(cx)),
                        ),
                    ),
            )
            .child(muted("Treadle couldn't read this workspace's report."))
    }
    fn content(
        &mut self,
        report: &WorkspaceReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let now = now_ms();
        let status = self
            .task
            .as_ref()
            .map(|task| task.workspace_status.clone())
            .unwrap_or_default();
        let phase_label = if matches!(status.key.as_str(), "checking" | "merge_queued" | "merging")
        {
            crate::workspace_status::definition(&status.key).name
        } else {
            &status.name
        };
        let branch = report.branch.clone();
        let owner = report.id.clone();
        let review_rounds = count_label(report.review_rounds as u64, "review round");
        let reviewable: Vec<_> = self
            .agents
            .iter()
            .filter(|task| task.can_review)
            .cloned()
            .collect();
        let actions =
            header_actions()
                .children(reviewable.iter().map(|task| self.review_controls(task, cx)))
                .children(
                    self.agents
                        .iter()
                        .filter(|task| task.workspace_status.plan_pending())
                        .map(|task| {
                            let review = task.id.clone();
                            let send_back = task.id.clone();
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(SPACE_1))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "report-review-plan-{review}"
                                    )))
                                    .outline()
                                    .label("Review plan")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(ShowPlan(review.clone()))
                                    })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "report-send-back-{send_back}"
                                    )))
                                    .ghost()
                                    .label("Send back…")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PlanDecision {
                                            task: send_back.clone(),
                                            send_back: true,
                                            add_agent: false,
                                        })
                                    })),
                                )
                        }),
                )
                .child(self.merge_controls(cx))
                .when(
                    self.task.as_ref().is_some_and(|task| task.settled),
                    |actions| {
                        actions.child(
                            Button::new("report-unsettle")
                                .outline()
                                .label("Unsettle")
                                .h(px(ROW))
                                .on_click(
                                    cx.listener(move |_, _, _, cx| {
                                        cx.emit(Unsettle(owner.clone()))
                                    }),
                                ),
                        )
                    },
                )
                .child(
                    Button::new("report-copy-branch")
                        .ghost()
                        .label("Copy branch")
                        .icon(Icon::from(IconName::Copy).size(px(ICON)))
                        .h(px(ROW))
                        .disabled(branch.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(branch) = &branch {
                                cx.write_to_clipboard(ClipboardItem::new_string(branch.clone()));
                            }
                        }),
                );
        let mut content = div()
            .p(px(SPACE_3))
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .children(self.away_section(window, cx))
            .child(
                div()
                    .id("report-heading")
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(SPACE_1))
                            .child(
                                muted(
                                    self.task
                                        .as_ref()
                                        .map(|task| {
                                            crate::workspaces::workspace_name(task).to_owned()
                                        })
                                        .unwrap_or_else(|| report.title.clone()),
                                )
                                .id("report-short-name")
                                .role(Role::Label)
                                .aria_label(report.title.clone())
                                .tooltip({
                                    let title = crate::short_text::clip(
                                        &report.title,
                                        crate::short_text::Limit::Tooltip,
                                    );
                                    move |_, cx| gpui_cn::Tooltip::build(title.clone(), cx)
                                })
                                .test_support(),
                            )
                            .when(report.id != "root", |row| {
                                row.child(report_task_id(&report.id))
                            }),
                    )
                    .child(
                        page_title(report.title.clone())
                            .id("report-full-title")
                            .when_some(
                                self.agents
                                    .iter()
                                    .find(|task| task.workspace_status.plan_pending())
                                    .map(|task| task.id.clone()),
                                |heading, task| {
                                    heading.cursor_pointer().on_click(cx.listener(
                                        move |_, _, _, cx| cx.emit(ShowPlan(task.clone())),
                                    ))
                                },
                            )
                            .test_support(),
                    )
                    .children(report.chains.iter().map(|chain| {
                        div()
                            .text_size(px(SMALL_TEXT))
                            .text_color(rgb(MUTED))
                            .whitespace_normal()
                            .child(chain.clone())
                    }))
                    .child(header_metadata(
                        div()
                            .flex()
                            .min_w_0()
                            .max_w_full()
                            .flex_none()
                            .items_center()
                            .flex_wrap()
                            .gap(px(SPACE_2))
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .children(
                                self.task
                                    .as_ref()
                                    .filter(|_| {
                                        matches!(
                                            status.key.as_str(),
                                            "starting"
                                                | "setting_up"
                                                | "working"
                                                | "checking"
                                                | "reviewing"
                                                | "merging"
                                        )
                                    })
                                    .map(|task| {
                                        crate::workspaces::icon_with_badge_hint(
                                            crate::workspaces::agent_icon(task.agent.as_deref()),
                                            crate::workspaces::badge_color(
                                                crate::workspaces::BadgeRow::Agent,
                                                crate::workspaces::Activity::Working,
                                            ),
                                            BACKGROUND,
                                            status.short_name().into(),
                                        )
                                        .id("report-active-agent")
                                        .test_support()
                                    }),
                            )
                            .child(
                                status_chip::workspace(
                                    self.task.as_ref().unwrap_or(&TaskInfo {
                                        id: report.id.clone(),
                                        workspace_status: status.clone(),
                                        ..Default::default()
                                    }),
                                    &self.agents.iter().collect::<Vec<_>>(),
                                    phase_label,
                                )
                                .id("report-workspace-status")
                                .test_support()
                                .role(Role::Label)
                                .aria_label(phase_label.to_owned()),
                            )
                            .children(self.merge_log("report", cx))
                            .children(
                                self.task
                                    .as_ref()
                                    .filter(|task| task.review_enabled == Some(false))
                                    .map(|_| muted("Agent review off")),
                            ),
                        actions,
                    ))
                    .children(
                        report
                            .branch
                            .as_ref()
                            .filter(|branch| {
                                report.id != "root"
                                    && !matches!(branch.as_str(), "" | "main" | "master")
                            })
                            .map(|branch| {
                                let insertions =
                                    format!("+{}", compact(report.diff.insertions as u64));
                                let deletions =
                                    format!("−{}", compact(report.diff.deletions as u64));
                                let files = count_label(report.diff.files as u64, "file");
                                Button::new("report-branch")
                                    .ghost()
                                    .h_auto()
                                    .min_w_0()
                                    .max_w_full()
                                    .justify_start()
                                    .px_0()
                                    .accessibility_label(format!(
                                        "{branch}  {insertions} {deletions} · {files}"
                                    ))
                                    .on_click({
                                        let workspace = report.id.clone();
                                        cx.listener(move |view, _, _, cx| {
                                            view.pages.insert(workspace.clone(), Page::Files);
                                            cx.notify();
                                        })
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .min_w_0()
                                            .font_family("JetBrains Mono")
                                            .text_size(px(SMALL_TEXT))
                                            .child(div().whitespace_normal().child(branch.clone()))
                                            .child(div().text_color(rgb(GREEN)).child(insertions))
                                            .child(div().text_color(row_ink(RED)).child(deletions))
                                            .child(muted(format!("· {files}"))),
                                    )
                            }),
                    )
                    .children(
                        report
                            .cleanup
                            .as_ref()
                            .filter(|cleanup| cleanup.contains("warning:"))
                            .map(|cleanup| {
                                muted(cleanup.clone())
                                    .id("report-cleanup-warning")
                                    .role(Role::Label)
                                    .aria_label(cleanup.clone())
                                    .test_support()
                            }),
                    )
                    .when(report.archive_files_removed, |heading| {
                        heading.child(
                            muted("Files removed by the archive limit")
                                .id("report-archive-files-removed")
                                .role(Role::Label)
                                .aria_label("Files removed by the archive limit")
                                .test_support(),
                        )
                    })
                    .child(
                        muted(review_rounds.clone())
                            .id("report-review-rounds")
                            .role(Role::Label)
                            .aria_label(review_rounds)
                            .test_support(),
                    )
                    .children(self.merge_status("report", cx))
                    .children(
                        status
                            .context_line()
                            .filter(|_| self.overlap_count(report) == 0)
                            .map(|line| {
                                let peer = status
                                    .context
                                    .iter()
                                    .find_map(|context| context.peer.clone());
                                let workspace = report.id.clone();
                                Button::new("report-collision-context")
                                    .ghost()
                                    .justify_start()
                                    .h_auto()
                                    .px_0()
                                    .disabled(peer.is_none())
                                    .accessibility_label(line.clone())
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(rgb(status
                                        .context
                                        .first()
                                        .map(|context| crate::workspaces::colour(context.colour))
                                        .unwrap_or(MUTED)))
                                    .whitespace_normal()
                                    .child(line)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        if let Some(peer) = &peer {
                                            cx.emit(ShowOverlap {
                                                workspace: workspace.clone(),
                                                peer: peer.clone(),
                                            });
                                        }
                                    }))
                            }),
                    )
                    .aria_label(format!(
                        "Module {} · created {} · first dispatch {}",
                        report.module,
                        relative(Some(report.created_at), now),
                        relative(report.dispatched_at, now)
                    )),
            );
        content = content.children(self.settlement_line(report));
        if let Some(tile) = worktree_tile(self.task.as_ref()) {
            let columns = self.viewport_bounds.get().map_or(3, |bounds| {
                tile_columns(f32::from(bounds.size.width) - 2. * SPACE_3)
            });
            content = content.child(tile_grid(vec![tile], columns));
        }
        for agent in &report.agents {
            let presentation = self
                .agents
                .iter()
                .find(|task| task.id == agent.task)
                .map(|task| &task.workspace_status)
                .unwrap_or(&agent.workspace_status);
            if let Some(prompt) = reply_prompt(presentation, &agent.task).map(str::to_owned)
                && !self.recap_has_need(&agent.task)
            {
                let controls = self.current_reply_controls(&agent.task, window, cx);
                content = content.child(
                    div()
                        .id(SharedString::from(format!("report-reply-{}", agent.task)))
                        .role(Role::Group)
                        .aria_label(prompt.to_owned())
                        .test_support()
                        .children(prompt.lines().map(|line| report_prose(line.to_owned())))
                        .child(controls),
                );
            }
        }
        content = content.child(self.checks_block(report, cx));

        if let Some(composer) = self
            .active_review
            .as_ref()
            .and_then(|task| self.composers.get(task))
        {
            content = content.child(composer.clone());
        }
        content = content.children(self.overlaps_block(report, cx));
        content = content.child(self.summary_steps(report, cx));
        content = content.child(self.worth_a_look(report, cx));
        let recent_reviews: std::collections::HashSet<_> = self
            .away
            .feed
            .as_ref()
            .into_iter()
            .flat_map(|feed| &feed.events)
            .filter(|entry| entry.kind == "review")
            .filter_map(|entry| entry.target.requested_at.map(|at| (entry.task.clone(), at)))
            .collect();
        let reviews: Vec<_> = self
            .agents
            .iter()
            .map(|task| self.details.get(&task.id).unwrap_or(task))
            .flat_map(|task| {
                let latest = task
                    .review
                    .as_ref()
                    .or(task.review_history.last())
                    .map(|review| review.requested_at);
                let recent = &recent_reviews;
                task.review_history
                    .iter()
                    .chain(task.review.iter())
                    .filter(move |review| {
                        Some(review.requested_at) == latest
                            || recent.contains(&(task.id.clone(), review.requested_at))
                    })
                    .map(|review| (task.clone(), review.clone()))
            })
            .collect();
        if self.page() == Page::Summary && !reviews.is_empty() {
            let mut section = section("Review").id("report-review").test_support();
            for (task, review) in reviews {
                let anchor =
                    self.report_anchor(format!("review:{}:{}", task.id, review.requested_at));
                let reviewer = report.agents.iter().find(|a| a.task == review.reviewer);
                let reviewer_label = reviewer
                    .and_then(|a| a.agent.as_deref().or(a.profile.as_deref()))
                    .unwrap_or(if review.reviewer == "you" {
                        "you"
                    } else {
                        "Reviewer"
                    });
                let (verdict, color) = crate::workspaces::review_label(&review.state);
                section = section.child(
                    div()
                        .on_prepaint(move |bounds, _, _| anchor.measure(bounds))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2))
                        .py(px(SPACE_2))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(SPACE_2))
                                .child(report_prose(
                                    crate::workspaces::workspace_name(&task).to_owned(),
                                ))
                                .child(
                                    div()
                                        .px(px(SPACE_2))
                                        .py(px(2.))
                                        .rounded_full()
                                        .bg(rgb(color).opacity(0.12))
                                        .text_size(px(DETAIL_TEXT))
                                        .text_color(rgb(color))
                                        .child(verdict),
                                )
                                .child(muted(format!(
                                    "Reviewer · {reviewer_label} · {}",
                                    duration(
                                        review
                                            .finished_at
                                            .unwrap_or(now)
                                            .saturating_sub(review.requested_at)
                                    )
                                )))
                                .when_some(review_summary::pin_words(&review), |row, words| {
                                    row.child(muted(words))
                                }),
                        )
                        .child(
                            match review.summary.as_deref().filter(|s| !s.trim().is_empty()) {
                                Some(summary) => review_summary(summary),
                                None => report_prose("Waiting for the reviewer's verdict")
                                    .text_color(rgb(MUTED)),
                            },
                        )
                        .when_some(review.visual.as_ref(), |section, visual| {
                            let mut section =
                                section.child(review_screenshots(visual, cx, |index, path, cx| {
                                    self.comment_action(
                                        task.id.clone(),
                                        None,
                                        Some(format!(
                                            "review-image-{}-{index}",
                                            review.requested_at
                                        )),
                                        path.file_name()
                                            .unwrap_or_default()
                                            .to_string_lossy()
                                            .into_owned(),
                                        cx,
                                    )
                                }));
                            for capture in &visual.captures {
                                section = section.child(self.evidence_block(
                                    capture,
                                    &review_images(visual),
                                    window,
                                    cx,
                                ));
                            }
                            section
                        }),
                );
            }
            content = content.child(section);
        }
        content
    }

    fn agent_steps(
        &mut self,
        report: &WorkspaceReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut steps = section("Steps and evidence");
        for agent in &report.agents {
            let reviewer = self
                .agents
                .iter()
                .any(|t| t.id == agent.task && t.review_of.is_some());
            let mut group = div().flex().flex_col().gap(px(SPACE_2)).child(
                muted(format!(
                    "{}{}",
                    agent.title,
                    if reviewer { " · Reviewer" } else { "" }
                ))
                .pt(px(SPACE_2)),
            );
            if agent.steps.is_empty() {
                group = group.child(muted("No steps"));
            }
            for step in &agent.steps {
                let anchor = self.report_anchor(format!("step:{}:{}", agent.task, step.id));
                let mut captures = Vec::new();
                let images = evidence_images(
                    agent
                        .evidence
                        .iter()
                        .filter(|e| e.step.as_deref() == Some(&step.id)),
                );
                for capture in agent
                    .evidence
                    .iter()
                    .filter(|e| e.step.as_deref() == Some(&step.id))
                {
                    captures.push(self.evidence_block(capture, &images, window, cx));
                }
                let comment = self.comment_action(
                    agent.task.clone(),
                    Some(step.id.clone()),
                    None,
                    step.title.clone(),
                    cx,
                );
                group = group.child(
                    report_step(step, &agent.workspace_status.key, captures, comment)
                        .on_prepaint(move |bounds, _, _| anchor.measure(bounds)),
                );
            }
            for capture in agent
                .evidence
                .iter()
                .filter(|e| e.step.is_none() && !reviewer)
            {
                let images = evidence_images(agent.evidence.iter().filter(|e| e.step.is_none()));
                group = group.child(self.evidence_block(capture, &images, window, cx));
            }
            steps = steps.child(group);
        }
        steps
    }
}

impl Render for ReportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.overlap_target.is_some() {
            return self.overlap_tab(window, cx);
        }
        let mut body = div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT));
        body = body.child(self.page_control(cx));
        if self.loading {
            body = body.child(
                muted(if self.report.is_some() {
                    "Refreshing report…"
                } else {
                    "Loading workspace report…"
                })
                .p(px(SPACE_3)),
            );
        }
        if let Some(error) = self.unavailable().map(str::to_owned) {
            body = body.child(self.unavailable_page(&error, cx));
        }
        if let Some(report) = self.report.clone() {
            let viewport = self.viewport_bounds.clone();
            body = match self.page() {
                Page::Summary => body.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .on_prepaint(move |bounds, _, _| viewport.set(Some(bounds)))
                        .child(
                            div()
                                .id("workspace-report-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .child(self.content(&report, window, cx)),
                        ),
                ),
                Page::Spec => body.child(self.specs_page(&report, cx)),
                Page::Agents => body.child(self.agents_page(&report, window, cx)),
                Page::Commits => body.child(self.commits_page(&report, window, cx)),
                Page::Files => body.child(self.files_page(&report, window, cx)),
            };
        }
        body = body.child(self.folder_controls(cx));
        let _ = window;
        body.into_any_element()
    }
}
fn tile_columns(content_width: f32) -> u16 {
    if content_width >= 560. { 3 } else { 2 }
}

fn header_metadata(badges: Div, actions: Div) -> Div {
    div()
        .min_w_0()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(SPACE_2))
        .child(badges)
        .child(actions)
}

fn report_task_id(id: &str) -> AnyElement {
    div()
        .id("report-task-id")
        .role(Role::Label)
        .aria_label(id.to_owned())
        .test_support()
        .text_color(rgb(MUTED))
        .text_size(px(SMALL_TEXT))
        .child(
            gpui_kit::base::TextView::markdown("report-task-id-text", format!("· {id}"))
                .selectable(true),
        )
        .into_any_element()
}

fn header_actions() -> Div {
    div()
        .ml_auto()
        .max_w_full()
        .flex_none()
        .flex()
        .justify_end()
        .flex_wrap()
        .gap(px(SPACE_2))
}

fn report_step(step: &Step, agent_status: &str, evidence: Vec<Div>, comment: Button) -> Div {
    let status = if step.status == "done" {
        "✓"
    } else if step.status == "in_progress" && agent_status == "working" {
        "●"
    } else {
        "○"
    };
    div()
        .flex()
        .gap(px(SPACE_1))
        .py(px(SPACE_1))
        .child(report_prose(format!("{status} {} ·", step.id)).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(SPACE_2))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .child(report_prose(step.title.clone()).flex_1().min_w_0())
                        .child(comment),
                )
                .children(
                    step.summary
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .map(|text| report_prose(text).text_size(px(SMALL_TEXT))),
                )
                .children(
                    step.note
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .map(|text| {
                            report_prose(format!("Note: {text}"))
                                .text_size(px(SMALL_TEXT))
                                .text_color(rgb(MUTED))
                        }),
                )
                .children(
                    step.verification
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .map(|text| {
                            report_prose(text)
                                .font_family("JetBrains Mono")
                                .text_size(px(SMALL_TEXT))
                                .text_color(rgb(MUTED))
                        }),
                )
                .children(evidence),
        )
}

fn tile_grid(tiles: Vec<Div>, columns: u16) -> Div {
    div()
        .w_full()
        .min_w_0()
        .grid()
        .grid_cols(columns)
        .gap(px(SPACE_2))
        .children(tiles)
}

fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(SMALL_TEXT))
        .text_color(rgb(MUTED))
        .child(text.into())
}
fn report_prose(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .max_w(px(BODY_MAX_WIDTH))
        .text_size(px(UI_TEXT))
        .text_color(rgb(TEXT))
        .line_height(px(BODY_LINE_HEIGHT))
        .whitespace_normal()
        .child(text.into())
}

fn reply_prompt<'a>(
    status: &'a crate::workspace_status::WorkspaceStatus,
    task: &str,
) -> Option<&'a str> {
    let need = status
        .agents
        .iter()
        .find(|agent| agent.task == task)
        .and_then(|agent| agent.needs.as_ref())
        .or_else(|| {
            status
                .is_source(task)
                .then_some(status.needs.as_ref())
                .flatten()
        });
    match need {
        Some(crate::workspace_status::Need::Reply { prompt }) => Some(prompt),
        _ => None,
    }
}

fn evidence_images<'a>(
    captures: impl IntoIterator<Item = &'a crate::evidence_types::Evidence>,
) -> Vec<std::path::PathBuf> {
    captures
        .into_iter()
        .filter_map(|capture| match &capture.content {
            crate::evidence_types::Content::Image { path } => Some(path.clone()),
            _ => None,
        })
        .collect()
}
fn review_images(visual: &crate::daemon::VisualCheck) -> Vec<std::path::PathBuf> {
    let mut images = visual.screenshots.clone();
    for path in evidence_images(&visual.captures) {
        if !images.contains(&path) {
            images.push(path);
        }
    }
    images
}
fn review_screenshots(
    visual: &crate::daemon::VisualCheck,
    cx: &mut Context<ReportView>,
    mut comment: impl FnMut(usize, &std::path::Path, &mut Context<ReportView>) -> Button,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(SPACE_3))
        .children(visual.screenshots.iter().enumerate().filter(|(_, path)| !visual.captures.iter().any(|capture| matches!(&capture.content, crate::evidence_types::Content::Image { path: captured } if captured == *path))).map(|(index, path)| {
            let action = comment(index, path, cx);
            let path = path.clone();
            let group = review_images(visual);
            let filename = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let preview = Button::new(SharedString::from(format!(
                "review-screenshot-{}",
                path.display()
            )))
            .outline()
            .accessibility_label(format!("Open screenshot {filename} at full size"))
            .w(px(REPORT_SCREENSHOT_WIDTH))
            .max_w_full()
            .h_auto()
            .p_0()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .w_full()
                    .child(
                        img(path.clone())
                            .w_full()
                            .h(px(REPORT_SCREENSHOT_HEIGHT))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .px(px(SPACE_2))
                            .py(px(SPACE_2))
                            .text_size(px(SMALL_TEXT))
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(filename),
                    ),
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(crate::image_viewer::OpenImages { path: path.clone(), group: group.clone() })));
            div().min_w_0().w(px(REPORT_SCREENSHOT_WIDTH)).max_w_full().flex().flex_col().gap(px(SPACE_1)).child(preview).child(action)
        }))
}

fn review_summary(summary: &str) -> Div {
    use review_summary::Block;
    div()
        .min_w_0()
        .w_full()
        .max_w(px(BODY_MAX_WIDTH))
        .text_size(px(UI_TEXT))
        .text_color(rgb(TEXT))
        .line_height(px(BODY_LINE_HEIGHT))
        .whitespace_normal()
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .children(review_summary::format(summary).into_iter().map(|block| {
            let (marker, text, verification) = match block {
                Block::Paragraph(text) => (None, text, false),
                Block::Numbered(number, text) => (Some(format!("{number}.")), text, false),
                Block::Bullet(text) => (Some("•".into()), text, false),
                Block::Verification(text) => (None, text, true),
            };
            let text = StyledText::new(text.text).with_font_family_overrides(
                text.code
                    .into_iter()
                    .map(|range| (range, "JetBrains Mono".into())),
            );
            let mut row = div()
                .min_w_0()
                .when(verification, |row| row.text_color(rgb(MUTED)));
            if let Some(marker) = marker {
                row = row
                    .flex()
                    .items_start()
                    .gap(px(SPACE_2))
                    .child(
                        div()
                            .min_w(px(SPACE_3 * 2.))
                            .flex_none()
                            .text_right()
                            .child(marker),
                    )
                    .child(div().flex_1().min_w_0().child(text));
            } else {
                row = row.child(text);
            }
            row
        }))
}

fn section(title: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .mt(px(SECTION_SPACE - SPACE_2))
        .pt(px(SPACE_2))
        .border_t_1()
        .border_color(rgb(BORDER))
        .child(section_heading(title.to_string()))
}
#[cfg(test)]
fn report_phase(phase: &str) -> (&str, u32) {
    (
        crate::workspaces::status_label(phase),
        crate::workspace_status::WorkspaceStatus::new(phase).color(),
    )
}
/// Report › Summary: an unsettled workspace's measured worktree, in the
/// Agent time tile's style. The size is an estimate (docs/contract.md).
fn worktree_tile(task: Option<&TaskInfo>) -> Option<Div> {
    let bytes = task.filter(|task| !task.settled)?.worktree_bytes?;
    let value = format!("about {}", disk_size(bytes));
    let detail = "estimate, includes build output";
    Some(
        div().child(
            div()
                .id("report-worktree-tile")
                .role(Role::Label)
                .aria_label(format!("Worktree · {value} · {detail}"))
                .test_support()
                .p(px(SPACE_2))
                .border_1()
                .border_color(rgb(BORDER))
                .flex()
                .flex_col()
                .gap(px(SPACE_2))
                .child(muted("Worktree").text_size(px(DETAIL_TEXT)))
                .child(stat_value(value))
                .child(muted(detail).text_size(px(DETAIL_TEXT))),
        ),
    )
}

fn time_tile(time: &StatusTime) -> Div {
    let total = time.total();
    div()
        .p(px(SPACE_2))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .child(muted("Agent time").text_size(px(DETAIL_TEXT)))
        .child(stat_value(duration(total)))
        .child(
            div().h(px(4.)).w_full().flex().bg(rgb(GUIDE)).children(
                time.parts()
                    .into_iter()
                    .filter(|(_, ms, _)| *ms > 0)
                    .map(|(_, ms, color)| {
                        div()
                            .h_full()
                            .flex_basis(px(0.))
                            .flex_grow(if total == 0 {
                                0.
                            } else {
                                ms as f32 / total as f32
                            })
                            .bg(rgb(color))
                    }),
            ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(SPACE_2))
                .children(time.parts().into_iter().map(|(label, ms, color)| {
                    div()
                        .text_size(px(DETAIL_TEXT))
                        .text_color(rgb(if label == "Hibernated" { MUTED } else { color }))
                        .child(format!("{label} {}", duration(ms)))
                })),
        )
}

/// Why a report read failed. Only `Unreachable` counts toward reconnecting:
/// a server that answers with an error is up.
#[derive(Debug)]
enum ReadFailure {
    Unreachable(String),
    Answered(String),
}
impl From<String> for ReadFailure {
    fn from(error: String) -> Self {
        Self::Answered(error)
    }
}

fn read_json<T: serde::de::DeserializeOwned>(
    endpoint: &Endpoint,
    path: &str,
) -> Result<T, ReadFailure> {
    daemon::request_json_coded(endpoint, "GET", path, None).map_err(|error| {
        if error.answered() {
            ReadFailure::Answered(error.to_string())
        } else {
            ReadFailure::Unreachable(error.to_string())
        }
    })
}

fn read_report(
    endpoint: &Endpoint,
    task: &str,
    detail: bool,
    since: Option<u64>,
) -> Result<LoadedReport, ReadFailure> {
    let raw: serde_json::Value = read_json(
        endpoint,
        &format!("/api/tasks/{}/report", daemon::path_segment(task)),
    )?;
    let mut report: WorkspaceReport =
        serde_json::from_value(raw.clone()).map_err(|error| error.to_string())?;
    report.overlaps = overlaps::from_report(&raw);
    if report.id != task {
        return Err(String::from("The daemon returned another workspace's report").into());
    }
    let mut details = Vec::new();
    if detail {
        for agent in &report.agents {
            let entry: TaskInfo = read_json(
                endpoint,
                &format!("/api/tasks/{}", daemon::path_segment(&agent.task)),
            )?;
            if entry.id != agent.task {
                return Err(String::from("The daemon returned another agent's details").into());
            }
            details.push(entry);
        }
    }
    let activity = Some((|| {
        let since = since.unwrap_or(u64::MAX);
        let feed: away::Feed = daemon::request_json(
            endpoint,
            "GET",
            &format!(
                "/api/tasks/{}/events?since={since}",
                daemon::path_segment(task)
            ),
            None,
        )?;
        if feed.task != task || feed.since != since {
            return Err("The daemon returned another workspace's events".into());
        }
        Ok(feed)
    })());
    Ok(LoadedReport {
        report,
        details,
        activity,
    })
}

fn poll(
    endpoint: Endpoint,
) -> (
    Sender<Selection>,
    gpui_kit::base::async_util::Receiver<Update>,
) {
    let (requests, selection) = mpsc::channel::<Selection>();
    let (sender, updates) = gpui_kit::base::async_util::unbounded();
    std::thread::spawn(move || {
        let mut selected = None;
        let mut next = Instant::now();
        let mut health = daemon::PollHealth::default();
        while !sender.is_closed() {
            match selection.recv_timeout(if selected.is_some() {
                next.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(1)
            }) {
                Ok(request) => {
                    let request = selection.try_iter().last().unwrap_or(request);
                    if request != selected {
                        selected = request;
                        health = daemon::PollHealth::default();
                        next = Instant::now();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if Instant::now() < next {
                continue;
            }
            if let Some((id, generation, detail, since)) = &selected {
                let endpoint = endpoint.clone();
                let task = id.clone();
                let detail = *detail;
                let since = *since;
                let update = daemon::poll_request(
                    &mut health,
                    // An answered error counts as a reachable server.
                    move || match read_report(&endpoint, &task, detail, since) {
                        Ok(loaded) => Ok(Ok(loaded)),
                        Err(ReadFailure::Answered(error)) => Ok(Err(error)),
                        Err(ReadFailure::Unreachable(error)) => Err(error),
                    },
                    || {
                        sender
                            .try_send(Update {
                                id: id.clone(),
                                generation: *generation,
                                result: Err("Reconnecting…".into()),
                                reconnecting: true,
                            })
                            .is_ok()
                    },
                );
                next = health.next_poll(Instant::now(), Duration::from_secs(10));
                if sender
                    .try_send(Update {
                        id: id.clone(),
                        generation: *generation,
                        result: update.result.and_then(|answer| answer),
                        reconnecting: update.reconnecting,
                    })
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    (requests, updates)
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;

    #[gpui_kit::test]
    fn report_header_id_can_be_selected_and_copied(cx: &mut TestAppContext) {
        struct HeaderId;
        impl Render for HeaderId {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().flex().child(report_task_id("t342"))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.open_window(size(px(300.), px(80.)), |window, cx| {
            gpui_kit::base::Root::new(cx.new(|_| HeaderId), window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.double_click("report-task-id", cx);
            window.press("cmd-c", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("t342")
        );
    }

    #[gpui_kit::test]
    fn a_report_that_fails_to_load_shows_its_own_page_with_retry(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report_view = None;
        let window = cx.open_window(size(px(600.), px(400.)), |window, cx| {
            let report = cx.new(|cx| {
                let mut view =
                    ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: "t1".into(),
                    ..Default::default()
                });
                view.error = Some("cannot compute module scope".into());
                view
            });
            report_view = Some(report.clone());
            gpui_kit::base::Root::new(report, window, cx)
        });
        let report = report_view.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("report-unavailable").visible());
            assert_eq!(
                window.find("report-unavailable-title").label(),
                Some("Report unavailable")
            );
            assert!(window.find("report-unavailable-error").visible());
            assert!(window.try_find("report-error").is_none());
            window.click("report-unavailable-retry", cx);
        })
        .unwrap();
        cx.update(|cx| {
            report.update(cx, |view, _| {
                assert!(view.loading && view.error.is_none());
                view.loading = false;
                view.reconnecting = true;
                view.error = Some("Reconnecting…".into());
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-unavailable").is_none());
            assert!(window.find("report-error").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn report_page_choice_survives_hiding_and_workspace_switches(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let view =
                cx.new(|cx| ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            view.update(cx, |view, cx| {
                let task = |id: &str| TaskInfo {
                    id: id.into(),
                    ..Default::default()
                };
                view.select(Some(task("one")), cx);
                view.pages.insert("one".into(), Page::Spec);
                view.select(None, cx);
                view.select(Some(task("two")), cx);
                assert_eq!(view.page(), Page::Summary);
                view.pages.insert("two".into(), Page::Agents);
                view.select(Some(task("one")), cx);
                assert_eq!(view.page(), Page::Spec);
            });
        });
    }

    #[gpui_kit::test]
    fn collision_report_context_uses_short_paths_and_keeps_its_primary_working_status(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report_view = None;
        let window = cx.open_window(size(px(760.), px(760.)), |window, cx| {
            let report = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.report =
                    Some(serde_json::from_str(include_str!("../tests/data/report.json")).unwrap());
                view.task = Some(TaskInfo {
                    id: "t1".into(),
                    title: "Fixture report".into(),
                    workspace_status: crate::workspaces::collision_test_status(),
                    ..Default::default()
                });
                view
            });
            report_view = Some(report.clone());
            gpui_kit::base::Root::new(report, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("report-workspace-status").label(),
                Some("Working")
            );
            assert!(window.find("report-overlaps").visible());
            assert!(window.find("report-resolve-t247").visible());
        })
        .unwrap();
        let report = report_view.unwrap();
        let opened = Rc::new(Cell::new(false));
        let seen = opened.clone();
        cx.update(|cx| {
            cx.subscribe(&report, move |_, event: &ShowOverlap, _| {
                assert_eq!(event.peer, "t247");
                seen.set(true);
            })
            .detach()
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("report-open-overlap-t247", cx);
        })
        .unwrap();
        assert!(opened.get());
    }

    #[gpui_kit::test]
    fn report_header_shows_status_once_and_keeps_context_and_log_links(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut view = None;
        let window = cx.open_window(size(px(1100.), px(1100.)), |window, cx| {
            let report = cx.new(|cx| {
                let mut report =
                    ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                report.report =
                    Some(serde_json::from_str(include_str!("../tests/data/report.json")).unwrap());
                report
            });
            view = Some(report.clone());
            gpui_kit::base::Root::new(report, window, cx)
        });
        let view = view.unwrap();
        for (key, name, detail, badge, context) in [
            (
                "waiting",
                "Needs you",
                "Which verification should I run?",
                "Needs you",
                None,
            ),
            ("settled", "Settled", "Settled 2m ago", "Settled", None),
            (
                "working",
                "Working",
                "The agent is working.",
                "Working",
                None,
            ),
            (
                "reviewing",
                "In review",
                "A reviewer is checking this work.",
                "In review",
                None,
            ),
            (
                "checking",
                "Checking · cargo test --offline (1 of 2) · 3m",
                "Watch the Check tab.",
                "Checking",
                Some("cargo test --offline (1 of 2) · 3m"),
            ),
            (
                "merging",
                "Checking with #1 ahead · cargo test (2 of 2) · 4m",
                "Watch the Check tab.",
                "Merging",
                Some("Checking with #1 ahead · cargo test (2 of 2) · 4m"),
            ),
            (
                "merge_queued",
                "Queued #2",
                "Waiting to merge",
                "Queued",
                Some("#2"),
            ),
            (
                "held",
                "Held",
                "Waiting for dependent workspace",
                "Held",
                Some("Waiting for dependent workspace"),
            ),
            (
                "conflicts",
                "Conflicts",
                "Resolve src/main.rs",
                "Conflicts",
                Some("Resolve src/main.rs"),
            ),
            (
                "check_failed",
                "Checks failed",
                "cargo test exited with code 1",
                "Checks failed",
                Some("cargo test exited with code 1"),
            ),
            (
                "merging",
                "Merging",
                "The workspace is being merged.",
                "Merging",
                None,
            ),
        ] {
            for has_log in [false, true] {
                view.update(cx, |view, cx| {
                    let mut status = crate::workspace_status::WorkspaceStatus::new(key);
                    status.name = name.into();
                    status.detail = detail.into();
                    view.task = Some(TaskInfo {
                        id: "t1".into(),
                        title: "Fixture report".into(),
                        workspace_status: status,
                        merge: has_log.then(|| daemon::MergeRecord {
                            log: Some("/fixture/check.log".into()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    });
                    cx.notify();
                });
                cx.update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    assert_eq!(window.find("report-workspace-status").label(), Some(badge));
                    let chip = window.within("report-workspace-status");
                    assert!(chip.try_find("status-icon").is_some(), "{key}");
                    assert!(chip.try_find("status-glyph").is_none(), "{key}");
                    assert_eq!(
                        window.try_find("report-active-agent").is_some(),
                        matches!(key, "working" | "checking" | "reviewing" | "merging"),
                        "{key}"
                    );
                    assert_eq!(
                        window
                            .try_find("report-merge-status")
                            .map(|element| element.label().unwrap().to_owned())
                            .as_deref(),
                        context,
                        "{key}"
                    );
                    assert_eq!(
                        window.try_find("report-merge-log").is_some(),
                        has_log,
                        "{key}"
                    );
                    if has_log {
                        assert!(
                            window.find("report-merge-log").bounds().top()
                                < window.find("report-branch").bounds().top(),
                            "log link shares header metadata, not its own row"
                        );
                    }
                })
                .unwrap();
            }
        }
    }

    #[gpui_kit::test]
    fn report_displays_reply_need_from_agent_report_without_a_live_task(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let prompt = "Which verification should I run?\n- Run focused tests\n- Run full checks";
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        report.agents.truncate(1);
        let id = report.agents[0].task.clone();
        let status = &mut report.agents[0].workspace_status;
        *status = crate::workspace_status::WorkspaceStatus::new("waiting");
        status.detail = prompt.into();
        status.needs = Some(crate::workspace_status::Need::Reply {
            prompt: prompt.into(),
        });
        let window = cx.open_window(size(px(1100.), px(1100.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.report = Some(report);
                view
            });
            gpui_kit::base::Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find(format!("report-reply-{id}")).label(),
                Some(prompt)
            );
        })
        .unwrap();
    }

    #[test]
    fn report_counts_handle_zero_one_and_many() {
        for noun in ["review round", "session", "wake", "file", "turn"] {
            assert_eq!(count_label(0, noun), format!("No {noun}s"));
            assert_eq!(count_label(1, noun), format!("1 {noun}"));
            assert_eq!(count_label(2, noun), format!("2 {noun}s"));
        }
        assert_eq!(count_label(1200, "file"), "1.2k files");
    }

    #[gpui_kit::test]
    fn pending_plan_report_offers_review_and_send_back_without_duplicate_approval(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        let task = TaskInfo {
            id: "proposal".into(),
            title: "Review proposal".into(),
            workspace_status: crate::workspace_status::WorkspaceStatus::new("plan_pending"),
            ..Default::default()
        };
        let window = cx.open_window(size(px(1100.), px(900.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(task.clone());
                view.agents = vec![task];
                view.report = Some(report);
                view
            });
            gpui_kit::base::Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for id in ["report-review-plan-proposal", "report-send-back-proposal"] {
                assert!(window.try_find(id).is_some(), "{id}");
            }
            assert!(window.try_find("report-approve-proposal").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn report_displays_the_archive_limit_note_only_after_files_were_removed(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        let mut view = None;
        let window = cx.open_window(size(px(1100.), px(1100.)), |window, cx| {
            let report_view = cx
                .new(|cx| ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            view = Some(report_view.clone());
            gpui_kit::base::Root::new(report_view, window, cx)
        });
        let view = view.unwrap();
        for removed in [false, true] {
            report.archive_files_removed = removed;
            view.update(cx, |view, cx| {
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    settled: true,
                    ..Default::default()
                });
                view.report = Some(report.clone());
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let note = window.try_find("report-archive-files-removed");
                assert_eq!(note.is_some(), removed);
                if let Some(note) = note {
                    assert_eq!(note.label(), Some("Files removed by the archive limit"));
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn report_header_hides_housekeeping_and_default_branches_and_opens_branch_changes(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        report.diff = DiffStat {
            files: 1,
            insertions: 145,
            deletions: 67,
        };
        let mut view = None;
        let window = cx.open_window(size(px(1100.), px(1100.)), |window, cx| {
            let report_view = cx
                .new(|cx| ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            view = Some(report_view.clone());
            gpui_kit::base::Root::new(report_view, window, cx)
        });
        let view = view.unwrap();
        let clean = "worktree removed; merged branch deleted; moved task.md to settled/task.md";
        let warning = "worktree removed; warning: settled; couldn't remove the branch: locked";
        for (id, branch, cleanup, settled, shows_branch, shows_warning) in [
            ("t1", Some("treadle/header"), Some(clean), true, true, false),
            (
                "t1",
                Some("treadle/header"),
                Some(warning),
                true,
                true,
                true,
            ),
            ("root", Some("main"), None, false, false, false),
            ("t1", Some("treadle/header"), None, false, true, false),
            ("t1", Some("main"), None, false, false, false),
            ("t1", Some("master"), None, false, false, false),
            ("t1", None, None, false, false, false),
            ("root", Some("treadle/header"), None, false, false, false),
        ] {
            report.id = id.into();
            report.branch = branch.map(str::to_owned);
            report.cleanup = cleanup.map(str::to_owned);
            view.update(cx, |view, cx| {
                view.task = Some(TaskInfo {
                    id: id.into(),
                    branch: report.branch.clone(),
                    settled,
                    ..Default::default()
                });
                view.report = Some(report.clone());
                view.pages.insert(id.into(), Page::Summary);
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(window.try_find("report-branch").is_some(), shows_branch);
                let task_id = window.try_find("report-task-id");
                assert_eq!(task_id.is_some(), id != "root");
                if let Some(task_id) = task_id {
                    assert_eq!(task_id.label(), Some(id));
                }
                assert_eq!(
                    window.try_find("report-cleanup-warning").is_some(),
                    shows_warning
                );
                if shows_warning {
                    assert_eq!(window.find("report-cleanup-warning").label(), Some(warning));
                }
                if shows_branch {
                    assert_eq!(
                        window.find("report-branch").label(),
                        Some("treadle/header  +145 −67 · 1 file")
                    );
                    window.click("report-branch", cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            if shows_branch {
                view.update(cx, |view, _| assert_eq!(view.page(), Page::Files));
                // Drawing Files starts the patch load; the test executor runs it.
                cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                    .unwrap();
                cx.run_until_parked();
                view.update(cx, |view, _| assert!(view.patch_settled()));
            }
        }
    }

    #[test]
    fn disk_sizes_use_decimal_units() {
        for (bytes, text) in [
            (0, "0 KB"),
            (12_000, "12 KB"),
            (640_000_000, "640 MB"),
            (4_200_000_000, "4.2 GB"),
            (9_940_000_000, "9.9 GB"),
            (19_000_000_000, "19 GB"),
            (2_200_000_000_000, "2.2 TB"),
        ] {
            assert_eq!(disk_size(bytes), text);
        }
    }

    #[gpui_kit::test]
    fn summary_shows_a_worktree_tile_only_for_a_measured_unsettled_workspace(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        let mut view = None;
        let window = cx.open_window(size(px(1100.), px(1100.)), |window, cx| {
            let report_view = cx
                .new(|cx| ReportView::fixture(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            view = Some(report_view.clone());
            gpui_kit::base::Root::new(report_view, window, cx)
        });
        let view = view.unwrap();
        for (bytes, settled, shows) in [
            (Some(19_000_000_000), false, true),
            (None, false, false),
            (Some(19_000_000_000), true, false),
        ] {
            view.update(cx, |view, cx| {
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    worktree_bytes: bytes,
                    settled,
                    ..Default::default()
                });
                view.report = Some(report.clone());
                view.pages.insert(report.id.clone(), Page::Summary);
                cx.notify();
            });
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(
                    window.try_find("report-worktree-tile").is_some(),
                    shows,
                    "{bytes:?}, settled {settled}"
                );
                if shows {
                    assert_eq!(
                        window.find("report-worktree-tile").label(),
                        Some("Worktree · about 19 GB · estimate, includes build output")
                    );
                }
            })
            .unwrap();
        }
    }

    #[gpui_kit::test]
    fn agents_page_lists_profiles_outcomes_and_usage_without_summary_files(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        let mut view = None;
        let window = cx.open_window(size(px(1100.), px(800.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    ..Default::default()
                });
                view.report = Some(report.clone());
                view
            });
            view = Some(entity.clone());
            gpui_kit::base::Root::new(entity, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-agent-list").is_none());
            window.click("report-page-Agents", cx);
            window.render_frame(cx);
            for agent in &report.agents {
                let row = window.within(SharedString::from(format!("report-agent-{}", agent.task)));
                assert!(row.try_find("status-icon").is_some());
                assert!(row.try_find("status-glyph").is_none());
                let label = window
                    .find(format!("report-agent-{}", agent.task))
                    .label()
                    .unwrap()
                    .to_string();
                assert!(label.contains(&agent.title));
                assert!(label.contains("tokens"));
            }
        })
        .unwrap();
        view.update(cx, |view, _| assert_eq!(view.page(), Page::Agents));
    }

    #[gpui_kit::test]
    fn review_drafts_survive_image_tab_navigation_in_the_same_workspace(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        cx.open_window(size(px(700.), px(700.)), |window, cx| {
            let view =
                cx.new(|cx| ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            view.update(cx, |view, cx| {
                let workspace = TaskInfo {
                    id: "workspace-a".into(),
                    ..Default::default()
                };
                view.select(Some(workspace.clone()), cx);
                let composer = view.composer("worker-a", window, cx);
                composer.update(cx, |composer, cx| {
                    composer.comment(
                        Some("1".into()),
                        Some("image-a".into()),
                        "Screenshot".into(),
                        window,
                        cx,
                    )
                });
                view.active_review = Some("worker-a".into());
                view.select(None, cx);
                view.select(Some(workspace), cx);
                assert_eq!(view.composers["worker-a"].entity_id(), composer.entity_id());
                assert_eq!(view.active_review.as_deref(), Some("worker-a"));
                view.select(
                    Some(TaskInfo {
                        id: "workspace-b".into(),
                        ..Default::default()
                    }),
                    cx,
                );
                assert!(view.composers.is_empty());
                assert!(view.active_review.is_none());
            });
            gpui_kit::base::Root::new(view, window, cx)
        });
    }
    #[gpui_kit::test]
    fn review_thumbnail_requests_an_internal_image_tab(cx: &mut TestAppContext) {
        struct Thumbnails {
            report: Entity<ReportView>,
            visual: crate::daemon::VisualCheck,
        }
        impl Render for Thumbnails {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.report.update(cx, |view, cx| {
                    review_screenshots(&self.visual, cx, |index, path, cx| {
                        view.comment_action(
                            "report".into(),
                            None,
                            Some(format!("review-image-0-{index}")),
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned(),
                            cx,
                        )
                    })
                })
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/fixtures/review-status/report-reviewing.png");
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let saved = events.clone();
        let screenshot = path.clone();
        let window = cx.open_window(size(px(500.), px(400.)), move |window, cx| {
            let report =
                cx.new(|cx| ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
            let thumbnails = cx.new(|cx| {
                cx.subscribe(
                    &report,
                    move |_: &mut Thumbnails, _, event: &crate::image_viewer::OpenImages, _| {
                        saved.borrow_mut().push(event.clone())
                    },
                )
                .detach();
                Thumbnails {
                    report,
                    visual: crate::daemon::VisualCheck {
                        screenshots: vec![screenshot],
                        captures: vec![],
                        directory: Default::default(),
                        skipped: false,
                    },
                }
            });
            gpui_kit::base::Root::new(thumbnails, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("comment-report-review-image-0-0").is_some());
            window.click(format!("review-screenshot-{}", path.display()), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(events.borrow()[0].path, path);
    }
    fn detail_json(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id":id, "title":"Fetched task", "status":"done", "has_terminal":false,
            "detail":true, "settled":true, "progress":{"done":1,"total":1},
            "steps":[{"id":"1","title":"Fetched step","status":"done","summary":"Fetched summary"}],
            "review":{"reviewer":"reviewer","state":"passed","summary":"Fetched review",
                "at_steps":1,"requested_at":1,"finished_at":2}
        })
    }

    #[test]
    fn summary_reports_fetch_full_agent_details_only_when_requested() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let document = include_str!("../tests/data/report.json");
        let report: super::WorkspaceReport = serde_json::from_str(document).unwrap();
        let expected: Vec<_> = std::iter::once((
            format!("/api/tasks/{}/report", report.id),
            document.to_string(),
        ))
        .chain(report.agents.iter().map(|agent| {
            (
                format!("/api/tasks/{}", agent.task),
                detail_json(&agent.task).to_string(),
            )
        }))
        .chain(std::iter::once((format!("/api/tasks/{}/events?since={}", report.id, u64::MAX),
            serde_json::json!({"task":report.id,"since":u64::MAX,"events":[],"needs":[],"tells":[]}).to_string())))
        .collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint =
            super::Endpoint::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            for (path, body) in expected {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 2048];
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let count = stream.read(&mut buffer).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                assert!(String::from_utf8_lossy(&request).starts_with(&format!("GET {path} ")));
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let loaded = super::read_report(&endpoint, &report.id, true, None).unwrap();
        assert_eq!(loaded.details.len(), report.agents.len());
        assert!(loaded.details.iter().all(|task| task.detail == Some(true)
            && task.steps[0].summary.as_deref() == Some("Fetched summary")
            && task.review.as_ref().unwrap().summary.as_deref() == Some("Fetched review")));
        server.join().unwrap();
    }

    #[test]
    fn a_server_error_is_answered_and_a_closed_port_is_unreachable() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint =
            super::Endpoint::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 2048];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let body = r#"{"code":"internal","error":"cannot compute module scope"}"#;
            write!(stream, "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let answered = super::read_report(&endpoint, "t1", true, None)
            .err()
            .unwrap();
        server.join().unwrap();
        assert!(
            matches!(&answered, super::ReadFailure::Answered(error) if error.contains("cannot compute module scope")),
            "{answered:?}"
        );
        let closed = super::read_report(&endpoint, "t1", true, None)
            .err()
            .unwrap();
        assert!(
            matches!(closed, super::ReadFailure::Unreachable(_)),
            "{closed:?}"
        );
    }

    #[gpui_kit::test]
    fn a_summary_report_renders_the_review_after_details_arrive(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        let full: TaskInfo = serde_json::from_value(detail_json(&report.id)).unwrap();
        let mut summary = full.clone();
        summary.label = Some("Report label".into());
        summary.workspace_status = crate::workspace_status::WorkspaceStatus::new("working");
        summary.settled = false;
        summary.status = "working".into();
        summary.has_terminal = true;
        summary.detail = Some(false);
        summary.review = None;
        summary.steps.clear();
        let captured = std::rc::Rc::new(std::cell::RefCell::new(None));
        let result = captured.clone();
        let first_report = report.clone();
        let window = cx.open_window(size(px(1000.), px(1000.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(summary.clone());
                view.agents = vec![summary];
                view.report = Some(first_report);
                view
            });
            captured.replace(Some(view.clone()));
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = result.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.find("report-short-name").bounds().bottom()
                    <= window.find("report-full-title").bounds().top()
            );
            assert_eq!(
                window.find("report-short-name").label(),
                Some(report.title.as_str())
            );
            assert_eq!(
                window
                    .within("report-active-agent")
                    .find("activity-badge")
                    .label(),
                Some("Working")
            );
            assert!(window.try_find("report-review").is_none());
        })
        .unwrap();
        view.update(cx, |view, cx| {
            view.report = Some(view.accept_loaded(LoadedReport {
                report,
                details: vec![full],
                activity: None,
            }));
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("report-review").is_some());
        })
        .unwrap();
        view.update(cx, |view, cx| {
            let task = view.task.as_mut().unwrap();
            task.settled = true;
            task.workspace_status = crate::workspace_status::WorkspaceStatus::new("settled");
            task.merge = Some(crate::daemon::MergeRecord {
                state: "merged".into(),
                ..Default::default()
            });
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("report-workspace-status").label(),
                Some("Settled")
            );
            assert!(window.try_find("activity-badge").is_none());
        })
        .unwrap();
    }

    #[test]
    fn report_header_uses_the_review_phase_instead_of_step_completion() {
        for (phase, label, color) in [
            ("reviewing", "In review", super::ACCENT),
            ("changes", "Changes requested", super::AMBER),
            ("done", "Done", super::GREEN),
        ] {
            assert_eq!(super::report_phase(phase), (label, color));
        }
    }
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn report_cards_switch_columns_at_the_content_breakpoint() {
        assert_eq!(tile_columns(560.), 3);
        assert_eq!(tile_columns(1024.), 3);
        assert_eq!(tile_columns(559.), 2);
        assert_eq!(tile_columns(320.), 2);
    }

    #[test]
    fn incomplete_rows_keep_the_same_grid_columns() {
        for width in [400., 680.] {
            let columns = tile_columns(width);
            for count in [1, 3, 4, 5, 6, 7] {
                let mut grid = tile_grid((0..count).map(|_| div()).collect(), columns);
                let template = grid.style().grid_cols.as_ref().unwrap();
                assert_eq!(template.repeat, columns);
                assert_eq!(template.min_size, GridTemplateMinSize::Zero);
            }
        }
    }

    #[test]
    fn hibernated_time_is_a_separate_muted_segment_and_missing_reports_default_to_zero() {
        let mut document: serde_json::Value =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        let missing: WorkspaceReport = serde_json::from_value(document.clone()).unwrap();
        assert_eq!(missing.time.hibernated_ms, 0);
        document["time"]["hibernated_ms"] = 120_000.into();
        let report: WorkspaceReport = serde_json::from_value(document).unwrap();
        assert_eq!(report.time.total(), missing.time.total() + 120_000);
        assert_eq!(report.time.idle_ms, missing.time.idle_ms);
        let parts = report.time.parts();
        assert_eq!(
            parts.map(|(label, _, _)| label),
            ["Working", "Waiting", "Idle", "Stuck", "Hibernated"]
        );
        assert_eq!(parts[4], ("Hibernated", 120_000, BORDER));
    }

    #[test]
    fn fixture_parses_usage_and_agent_time_without_wall_time_confusion() {
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../tests/data/report.json")).unwrap();
        assert_eq!(report.agents.len(), 4);
        assert_eq!(report.progress.done, 2);
        assert_eq!(report.progress.total, 4);
        assert_eq!(report.elapsed_ms, 184266);
        assert_eq!(report.time.total(), 355000);
        assert!(report.agents[0].usage.is_none());
        assert_eq!(tokens(report.usage.as_ref()), "714");
        let usage = report.usage.as_ref().unwrap();
        assert!(
            (cache_hit(Some(usage)).unwrap() - 154634. / (8. + 154634. + 52272.)).abs() < 0.00001
        );
        assert_eq!(
            report.commits[0].sha.chars().take(7).collect::<String>(),
            "f0c31cd"
        );
        assert_eq!(report.agents[1].peak_rss_mb, 1054.375);
    }
    #[test]
    fn compact_numbers_durations_and_missing_usage() {
        assert_eq!(compact(1200), "1.2k");
        assert_eq!(compact(3_400_000), "3.4M");
        assert_eq!(duration(4_320_000), "1h 12m");
        assert_eq!(duration(60_000), "1m");
        assert_eq!(duration(0), "0s");
        assert!(cache_hit(None).is_none());
        assert_eq!(tokens(None), "—");
        let usage = Usage {
            input: 20,
            output: 1000,
            cache_read: 60,
            cache_write: 20,
            turns: 1,
            model: None,
        };
        assert_eq!(cache_hit(Some(&usage)), Some(0.6));
        assert_eq!(cache_label(Some(&usage)), "60%");
        let empty = Usage {
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
            turns: 0,
            model: None,
        };
        assert!(cache_hit(Some(&empty)).is_none());
    }
}
