use super::diff_view::{DiffSlot, DiffSource, Shown};
use super::*;
use gpui_kit::{
    base::{Scrollbar, Selectable as _},
    component::input::{Editor, EditorState},
};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

#[derive(Clone, Default, Deserialize)]
pub(crate) struct Patch {
    #[serde(default)]
    pub(crate) files: Vec<DiffFile>,
    #[serde(default)]
    conflicts: Vec<daemon::FileConflict>,
    #[serde(default)]
    pub(crate) patch: String,
    #[serde(default)]
    pub(crate) notes: Vec<String>,
    #[serde(default)]
    pub(crate) unavailable: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct CommitDetail {
    sha: String,
    subject: String,
    at: u64,
    message: Option<String>,
    agent: Option<String>,
    author: Option<String>,
    stat: Option<DiffStat>,
    #[serde(flatten)]
    diff: Patch,
}

#[derive(Clone)]
enum PatchOwner {
    Files(Arc<Patch>),
    Commit(Arc<CommitDetail>),
}

impl PatchOwner {
    fn patch(&self) -> &Patch {
        match self {
            Self::Files(patch) => patch,
            Self::Commit(detail) => &detail.diff,
        }
    }

    fn same_owner(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Files(a), Self::Files(b)) => Arc::ptr_eq(a, b),
            (Self::Commit(a), Self::Commit(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FileRowFingerprint {
    path: String,
    insertions: usize,
    deletions: usize,
}

impl FileRowFingerprint {
    fn from_file(file: &DiffFile) -> Self {
        Self {
            path: file.path.clone(),
            insertions: file.insertions,
            deletions: file.deletions,
        }
    }
}

#[derive(PartialEq, Eq)]
struct FileListKey {
    workspace: String,
    worktree: Option<String>,
    files_ptr: usize,
    files_len: usize,
    first: Option<FileRowFingerprint>,
    last: Option<FileRowFingerprint>,
}

struct FileListRow {
    path: String,
    folder: String,
    name: String,
    insertions: usize,
    deletions: usize,
}

struct FileListState {
    list: ListState,
    rows: Rc<Vec<FileListRow>>,
    key: Option<FileListKey>,
    workspace: String,
    worktree: Option<String>,
}

impl Default for FileListState {
    fn default() -> Self {
        Self {
            list: ListState::new(0, ListAlignment::Top, px(ROW * 10.)),
            rows: Rc::default(),
            key: None,
            workspace: String::new(),
            worktree: None,
        }
    }
}

impl FileListState {
    fn sync(&mut self, workspace: &str, worktree: Option<&str>, files: &[DiffFile]) {
        let key = FileListKey {
            workspace: workspace.to_owned(),
            worktree: worktree.map(str::to_owned),
            files_ptr: files.as_ptr() as usize,
            files_len: files.len(),
            first: files.first().map(FileRowFingerprint::from_file),
            last: files.last().map(FileRowFingerprint::from_file),
        };
        if self.key.as_ref() == Some(&key) {
            return;
        }
        let workspace_changed = self.workspace != workspace;
        let preserve_scroll = !workspace_changed && !self.rows.is_empty();
        let top = self.list.logical_scroll_top();
        self.workspace = workspace.to_owned();
        self.worktree = worktree.map(str::to_owned);
        self.rows = Rc::new(
            files
                .iter()
                .map(|file| {
                    let (folder, name) = file
                        .path
                        .rsplit_once('/')
                        .map(|(folder, name)| (format!("{folder}/"), name.to_owned()))
                        .unwrap_or_else(|| (String::new(), file.path.clone()));
                    FileListRow {
                        path: file.path.clone(),
                        folder,
                        name,
                        insertions: file.insertions,
                        deletions: file.deletions,
                    }
                })
                .collect(),
        );
        self.list
            .reset_with_uniform_height(self.rows.len(), px(ROW));
        if preserve_scroll && !self.rows.is_empty() {
            let top = if top.item_ix < self.rows.len() {
                top
            } else {
                ListOffset {
                    item_ix: self.rows.len() - 1,
                    offset_in_item: px(0.),
                }
            };
            self.list.scroll_to(top);
        }
        self.key = Some(key);
    }
}

#[derive(Default)]
pub(super) struct Changes {
    conflict_target: Option<String>,
    conflict_names: std::collections::HashMap<String, String>,
    hunk_scroll: ScrollHandle,
    hunk_key: Option<(String, u64)>,
    hunk_editors: Vec<Entity<EditorState>>,
    diff: Option<Result<Arc<Patch>, String>>,
    diff_loading: bool,
    diff_refresh: bool,
    diff_error: Option<String>,
    commits: Option<Result<Arc<Vec<CommitDetail>>, String>>,
    commits_loading: bool,
    pub(super) selected_commit: Option<String>,
    detail: Option<Result<Arc<CommitDetail>, String>>,
    detail_loading: bool,
    commit_file: Option<String>,
    files_list: FileListState,
    commit_list: FileListState,
    file_patch_cache: Option<(PatchOwner, String, Arc<str>)>,
    files_diff: DiffSlot,
    commit_diff: DiffSlot,
}

#[derive(Deserialize)]
struct CommitList {
    commits: Vec<CommitDetail>,
}

impl Changes {
    fn accept_patch(&mut self, result: Result<Patch, String>) {
        self.diff_loading = false;
        match result {
            Ok(patch) => {
                self.diff = Some(Ok(Arc::new(patch)));
                self.diff_error = None;
            }
            Err(error) if self.diff.as_ref().is_some_and(Result::is_ok) => {
                self.diff_error = Some(error)
            }
            Err(error) => self.diff = Some(Err(error)),
        }
    }

    fn cached_file_patch(&mut self, owner: &PatchOwner, path: &str) -> Arc<str> {
        if let Some((cached_owner, cached_path, cached_text)) = &self.file_patch_cache
            && cached_owner.same_owner(owner)
            && cached_path == path
        {
            return cached_text.clone();
        }
        let text: Arc<str> = file_patch(&owner.patch().patch, path).into();
        self.file_patch_cache = Some((owner.clone(), path.to_owned(), text.clone()));
        text
    }
}

fn decoded_path(path: &str) -> String {
    if !path.starts_with('"') {
        return path.into();
    }
    let mut out = Vec::new();
    let mut bytes = path.as_bytes()[1..].iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b'"' => break,
            b'\\' => match bytes.next() {
                Some(b'n') => out.push(b'\n'),
                Some(b't') => out.push(b'\t'),
                Some(b'r') => out.push(b'\r'),
                Some(first @ b'0'..=b'7') => {
                    let mut value = u16::from(first - b'0');
                    for _ in 0..2 {
                        if let Some(next @ b'0'..=b'7') = bytes.peek().copied() {
                            bytes.next();
                            value = value * 8 + u16::from(next - b'0');
                        } else {
                            break;
                        }
                    }
                    out.push(value as u8);
                }
                Some(other) => out.push(other),
                None => break,
            },
            other => out.push(other),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileChange {
    Added,
    Deleted,
    Renamed,
    Modified,
}

pub(crate) fn file_changes<'a>(
    lines: impl Iterator<Item = &'a str>,
) -> std::collections::HashMap<String, FileChange> {
    let mut changes = std::collections::HashMap::new();
    let mut paths = Vec::new();
    let mut flags = (false, false, false);
    let mut header = false;
    let mut finish = |paths: &mut Vec<String>, (added, deleted, renamed)| {
        let change = if added {
            FileChange::Added
        } else if deleted {
            FileChange::Deleted
        } else if renamed {
            FileChange::Renamed
        } else {
            FileChange::Modified
        };
        for path in paths.drain(..) {
            changes.entry(path).or_insert(change);
        }
    };
    for line in lines {
        if let Some(raw) = line.strip_prefix("diff --git ") {
            finish(&mut paths, flags);
            flags = (false, false, false);
            header = true;
            let raw = raw.trim_end();
            if raw.starts_with('"') {
                if let Some(path) = decoded_path(raw).strip_prefix("a/") {
                    paths.push(path.to_owned());
                }
            } else if let Some(raw) = raw.strip_prefix("a/") {
                // Equal paths also identify binary sections without ---/+++ headers.
                let middle = raw.len().saturating_sub(3) / 2;
                if let Some(path) = raw.get(..middle)
                    && raw.get(middle..) == Some(format!(" b/{path}").as_str())
                {
                    paths.push(path.to_owned());
                }
            }
        }
        if line.starts_with("@@") {
            header = false;
        }
        if !header {
            continue;
        }
        flags.0 |= line.starts_with("new file mode ");
        flags.1 |= line.starts_with("deleted file mode ");
        if let Some(raw) = line.strip_prefix("rename to ") {
            flags.2 = true;
            paths.push(decoded_path(raw));
        }
        if let Some(raw) = line
            .strip_prefix("+++ ")
            .or_else(|| line.strip_prefix("--- "))
        {
            let decoded = decoded_path(raw);
            if let Some(path) = decoded
                .strip_prefix("a/")
                .or_else(|| decoded.strip_prefix("b/"))
            {
                paths.push(path.to_owned());
            }
        }
    }
    finish(&mut paths, flags);
    changes
}

pub(crate) fn file_patch(patch: &str, path: &str) -> String {
    let mut current = String::new();
    let mut matches = false;
    let mut header = true;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if matches {
                return current;
            }
            current.clear();
            header = true;
            matches = line.trim_end() == format!("diff --git a/{path} b/{path}")
                || line
                    .strip_prefix("diff --git ")
                    .filter(|header| header.starts_with('"'))
                    .is_some_and(|header| decoded_path(header).strip_prefix("a/") == Some(path));
        }
        if line.starts_with("@@") {
            header = false;
        }
        if header && let Some(raw) = line.strip_prefix("rename to ") {
            matches |= decoded_path(raw.trim_end_matches('\n')) == path;
        }
        if let Some(raw) = line
            .strip_prefix("+++ ")
            .or_else(|| line.strip_prefix("--- "))
        {
            let decoded = decoded_path(raw.trim_end_matches('\n'));
            matches |= header
                && decoded
                    .strip_prefix("a/")
                    .or_else(|| decoded.strip_prefix("b/"))
                    == Some(path);
        }
        current.push_str(line);
    }
    if matches { current } else { String::new() }
}

struct PatchSection {
    text: String,
    range: Option<(u32, u32)>,
}

fn patch_sections(text: &str) -> Vec<PatchSection> {
    let mut sections: Vec<PatchSection> = Vec::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with("@@ ") || sections.is_empty() {
            let range = line
                .starts_with("@@ ")
                .then(|| {
                    let new = line.split_whitespace().nth(2)?.strip_prefix('+')?;
                    let (start, count) = new.split_once(',').unwrap_or((new, "1"));
                    let start = start.parse::<u32>().ok()?.max(1);
                    Some((
                        start,
                        start.saturating_add(count.parse::<u32>().ok()?.max(1) - 1),
                    ))
                })
                .flatten();
            sections.push(PatchSection {
                text: String::new(),
                range,
            });
        }
        sections.last_mut().unwrap().text.push_str(line);
    }
    sections
}

fn section_hunks<'a>(
    section: &PatchSection,
    conflict: &'a daemon::FileConflict,
) -> Vec<&'a daemon::ConflictHunk> {
    conflict
        .hunks
        .iter()
        .filter(|hunk| {
            section
                .range
                .is_some_and(|(start, end)| hunk.line <= end && hunk.end_line >= start)
        })
        .collect()
}

impl ReportView {
    pub(super) fn overlap_diff_files(&mut self, cx: &mut Context<Self>) -> Vec<DiffFile> {
        if let Some(report) = self.report.clone() {
            self.load_workspace_patch(&report, cx);
        }
        self.changes
            .diff
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(|patch| patch.files.clone())
            .or_else(|| self.report.as_ref().map(|report| report.files.clone()))
            .unwrap_or_default()
    }

    pub(super) fn overlap_conflict_paths(
        &self,
        peer: &str,
    ) -> Option<std::collections::BTreeSet<String>> {
        let patch = self.changes.diff.as_ref()?.as_ref().ok()?;
        if patch.conflicts.is_empty() {
            return None;
        }
        Some(
            patch
                .conflicts
                .iter()
                .filter(|conflict| conflict.with.as_deref().unwrap_or("main") == peer)
                .map(|conflict| conflict.path.clone())
                .collect(),
        )
    }

    pub(crate) fn open_conflict_file(
        &mut self,
        workspace: &str,
        path: String,
        names: std::collections::HashMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        self.pages.insert(workspace.into(), Page::Files);
        self.selected_file = Some(path.clone());
        self.changes.conflict_target = Some(path);
        self.changes.conflict_names = names;
        self.changes.diff_refresh = true;
        cx.notify();
    }

    fn conflict_patch(
        &mut self,
        path: &str,
        text: &str,
        conflicts: &[&daemon::FileConflict],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sections = patch_sections(text);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let key = (path.to_owned(), hasher.finish());
        if self.changes.hunk_key.as_ref() != Some(&key) {
            self.changes.hunk_key = Some(key);
            self.changes.hunk_scroll.set_offset(point(px(0.), px(0.)));
            self.changes.hunk_editors = sections
                .iter()
                .map(|section| {
                    cx.new(|cx| {
                        let mut editor = EditorState::new(window, cx)
                            .language("text")
                            .line_number(false)
                            .soft_wrap(false)
                            .default_value(section.text.clone());
                        editor.set_readonly(true, cx);
                        editor
                    })
                })
                .collect();
        }
        let first = sections.iter().position(|section| {
            conflicts
                .iter()
                .any(|conflict| !section_hunks(section, conflict).is_empty())
        });
        if self.changes.conflict_target.as_deref() == Some(path) {
            self.changes
                .hunk_scroll
                .scroll_to_top_of_item(first.unwrap_or(0));
            self.changes.conflict_target = None;
        }
        let mut content = div()
            .id("report-conflict-diff")
            .test_support()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.changes.hunk_scroll);
        for (index, section) in sections.iter().enumerate() {
            let mut block = div()
                .id(SharedString::from(format!("report-hunk-{index}")))
                .test_support()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(
                            (section.text.lines().count().max(1) as f32 + 1.) * BODY_LINE_HEIGHT
                        ))
                        .flex_none()
                        .child(
                            Editor::new(&self.changes.hunk_editors[index])
                                .readonly(true)
                                .appearance(false)
                                .aria_label("Read-only selected file diff hunk")
                                .size_full(),
                        ),
                );
            for (side, conflict) in conflicts.iter().enumerate() {
                let hunks = section_hunks(section, conflict);
                if hunks.is_empty() {
                    continue;
                }
                let name = conflict
                    .with
                    .as_ref()
                    .map(|peer| {
                        self.changes
                            .conflict_names
                            .get(peer)
                            .cloned()
                            .unwrap_or_else(|| "another workspace".into())
                    })
                    .unwrap_or_else(|| "main".into());
                let patch = hunks
                    .into_iter()
                    .map(|hunk| hunk.patch.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                block = block.child(
                    div()
                        .id(SharedString::from(format!(
                            "report-other-side-{index}-{side}"
                        )))
                        .test_support()
                        .role(Role::Group)
                        .aria_label(format!("{name}: read-only change to these lines"))
                        .mx(px(SPACE_3))
                        .mb(px(SPACE_2))
                        .p(px(SPACE_2))
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(GUIDE))
                        .child(muted(name).mb(px(SPACE_1)))
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "report-other-patch-{index}-{side}"
                                )))
                                .test_support()
                                .role(Role::Label)
                                .aria_label(patch.clone())
                                .overflow_x_scroll()
                                .font_family("JetBrains Mono")
                                .text_size(px(SMALL_TEXT))
                                .line_height(px(BODY_LINE_HEIGHT))
                                .text_color(rgb(MUTED))
                                .whitespace_nowrap()
                                .child(patch),
                        ),
                );
            }
            content = content.child(block);
        }
        if first.is_none() {
            content =
                content.child(muted("No text hunk available for this conflict").p(px(SPACE_3)));
        }
        content.into_any_element()
    }

    fn load_workspace_patch(&mut self, report: &WorkspaceReport, cx: &mut Context<Self>) {
        if self.changes.diff_loading || self.changes.diff.is_some() && !self.changes.diff_refresh {
            return;
        }
        self.changes.diff_loading = true;
        self.changes.diff_refresh = false;
        let endpoint = self.endpoint.clone();
        let id = report.id.clone();
        let generation = self.generation;
        let request = move || {
            daemon::request_json::<Patch>(
                &endpoint,
                "GET",
                &format!("/api/tasks/{}/diff?all=true", daemon::path_segment(&id)),
                None,
            )
        };
        #[cfg(not(test))]
        let updates = crate::settings::background(request);
        // Tests run the request on the GPUI executor: a reply sent from an OS
        // thread trips the test scheduler's determinism check.
        #[cfg(test)]
        let updates = {
            let (sender, updates) = gpui_kit::base::async_util::unbounded();
            cx.background_executor()
                .spawn(async move {
                    let _ = sender.try_send(request());
                })
                .detach();
            updates
        };
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation {
                        return;
                    }
                    view.changes.accept_patch(result);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    #[cfg(test)]
    pub(super) fn patch_settled(&self) -> bool {
        !self.changes.diff_loading && self.changes.diff.is_some()
    }

    fn load_commits(&mut self, report: &WorkspaceReport, cx: &mut Context<Self>) {
        if self.changes.commits_loading || self.changes.commits.is_some() {
            return;
        }
        self.changes.commits_loading = true;
        let endpoint = self.endpoint.clone();
        let id = report.id.clone();
        let generation = self.generation;
        let updates = crate::settings::background(move || {
            daemon::request_json::<CommitList>(
                &endpoint,
                "GET",
                &format!(
                    "/api/tasks/{}/report?commits=true",
                    daemon::path_segment(&id)
                ),
                None,
            )
            .map(|list| list.commits)
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation {
                        return;
                    }
                    view.changes.commits_loading = false;
                    view.changes.commits = Some(result.map(Arc::new));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn select_commit(&mut self, workspace: String, sha: String, cx: &mut Context<Self>) {
        self.changes.selected_commit = Some(sha.clone());
        self.changes.detail = None;
        self.changes.detail_loading = true;
        self.changes.commit_file = None;
        self.changes.commit_list = FileListState::default();
        if matches!(
            self.changes.file_patch_cache,
            Some((PatchOwner::Commit(_), _, _))
        ) {
            self.changes.file_patch_cache = None;
        }
        let endpoint = self.endpoint.clone();
        let requested = sha.clone();
        let generation = self.generation;
        let updates = crate::settings::background(move || {
            daemon::request_json::<CommitDetail>(
                &endpoint,
                "GET",
                &format!(
                    "/api/tasks/{}/report?commit={}",
                    daemon::path_segment(&workspace),
                    daemon::path_segment(&requested)
                ),
                None,
            )
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation
                        || view.changes.selected_commit.as_deref() != Some(&sha)
                    {
                        return;
                    }
                    view.changes.detail_loading = false;
                    view.changes.detail = Some(result.map(Arc::new));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn refresh_changes(&mut self) {
        if (self.page() == Page::Files || self.overlap_target.is_some())
            && !self.changes.diff_loading
        {
            self.changes.diff_refresh = true;
        }
    }

    /// The ⚠ after the page control for a Commits or Files page that failed
    /// to load. A selected file's error follows its path instead.
    pub(super) fn changes_load_mark(&self, page: Page) -> Option<crate::ui::kit::ErrorMark> {
        let (id, error) = match page {
            Page::Commits => match (&self.changes.commits, &self.changes.detail) {
                (Some(Err(error)), _) => ("report-commits-error", error.clone()),
                (_, Some(Err(error))) => ("report-commit-error", error.clone()),
                _ => return None,
            },
            Page::Files if self.selected_file.is_none() => (
                "report-files-error",
                self.changes
                    .diff
                    .as_ref()
                    .and_then(|result| result.as_ref().err())
                    .cloned()
                    .or_else(|| self.changes.diff_error.clone())?,
            ),
            _ => return None,
        };
        Some(crate::ui::kit::ErrorMark::new(id, error))
    }

    pub(super) fn files_page(
        &mut self,
        report: &WorkspaceReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.load_workspace_patch(report, cx);
        let result = self.changes.diff.clone();
        let patch = result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .cloned();
        let error = result
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .cloned()
            .or_else(|| self.changes.diff_error.clone());
        let files = patch
            .as_deref()
            .filter(|patch| !patch.files.is_empty())
            .map(|patch| patch.files.as_slice())
            .unwrap_or(&report.files);
        let base = self.base_branch.as_deref().unwrap_or("main");
        let workspace = self
            .task
            .as_ref()
            .map(crate::workspaces::full_workspace_name)
            .unwrap_or(&report.id);
        let labels = [format!("Base · {base}"), format!("Workspace · {workspace}")];
        self.file_split(
            &report.id,
            files,
            patch.clone().map(PatchOwner::Files),
            error,
            self.changes.diff_loading,
            false,
            labels,
            window,
            cx,
        )
    }

    pub(super) fn commits_page(
        &mut self,
        report: &WorkspaceReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.load_commits(report, cx);
        let mut page = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden();
        let mut list = div()
            .id("report-commit-list")
            .h(px(180.))
            .min_h(px(ROW))
            .flex_none()
            .overflow_y_scroll()
            .border_b_1()
            .border_color(rgb(BORDER));
        let result = self.changes.commits.clone();
        if let Some(Ok(commits)) = result {
            if self.changes.selected_commit.is_none()
                && let Some(commit) = commits.first()
            {
                self.select_commit(report.id.clone(), commit.sha.clone(), cx);
            }
            if commits.is_empty() {
                list = list.child(muted("No commits").p(px(SPACE_3)));
            }
            for commit in commits.iter() {
                let workspace = report.id.clone();
                let sha = commit.sha.clone();
                let selected = self.changes.selected_commit.as_deref() == Some(&sha);
                let counts = commit
                    .stat
                    .as_ref()
                    .map(|stat| format!("+{} −{}", stat.insertions, stat.deletions))
                    .unwrap_or_else(|| "Not retained".into());
                list = list.child(
                    Button::new(SharedString::from(format!("report-commit-{sha}")))
                        .ghost()
                        .w_full()
                        .flex_col()
                        .items_stretch()
                        .h_auto()
                        .rounded_none()
                        .justify_start()
                        .selected(selected)
                        .accessibility_label(format!(
                            "{} · {} · {counts}",
                            &sha[..sha.len().min(7)],
                            commit.subject
                        ))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.select_commit(workspace.clone(), sha.clone(), cx)
                        }))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_color(rgb(MUTED))
                                        .child(commit.sha.chars().take(7).collect::<String>()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            report_prose(commit.subject.clone())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis(),
                                        )
                                        .child(muted(format!(
                                            "{} · {}",
                                            commit
                                                .agent
                                                .as_deref()
                                                .unwrap_or("Agent not retained"),
                                            relative(Some(commit.at), now_ms())
                                        ))),
                                )
                                .child(muted(counts)),
                        ),
                );
            }
        } else if let Some(Err(_)) = result {
            // The page control shows the ⚠.
        } else {
            list = list.child(muted("Loading commits…").p(px(SPACE_3)));
        }
        page = page.child(list);
        if let Some(Ok(commit)) = self.changes.detail.clone() {
            if commit.diff.unavailable {
                return page
                    .child(muted("Not retained for this workspace").p(px(SPACE_3)))
                    .into_any_element();
            }
            page = page.child(
                div()
                    .id("report-commit-message")
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .p(px(SPACE_3))
                    .child(report_prose(
                        commit
                            .message
                            .as_deref()
                            .unwrap_or(&commit.subject)
                            .to_owned(),
                    ))
                    .children(
                        commit
                            .author
                            .as_deref()
                            .map(|author| muted(format!("Author · {author}"))),
                    ),
            );
            // The detail names no parent, so the parent is the commit's `^`.
            let short = &commit.sha[..commit.sha.len().min(7)];
            let labels = [format!("Parent · {short}^"), format!("Commit · {short}")];
            page = page.child(self.file_split(
                &report.id,
                &commit.diff.files,
                Some(PatchOwner::Commit(commit.clone())),
                None,
                false,
                true,
                labels,
                window,
                cx,
            ));
        } else if let Some(Err(_)) = &self.changes.detail {
            // The page control shows the ⚠.
        } else if self.changes.detail_loading {
            page = page.child(muted("Loading commit details…").p(px(SPACE_3)));
        }
        page.into_any_element()
    }

    fn render_file_row(
        &mut self,
        commit: bool,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list_state = if commit {
            &self.changes.commit_list
        } else {
            &self.changes.files_list
        };
        let Some(row) = list_state.rows.get(ix) else {
            return div().into_any_element();
        };
        let path = row.path.clone();
        let folder = row.folder.clone();
        let name = row.name.clone();
        let insertions = row.insertions;
        let deletions = row.deletions;
        let workspace = list_state.workspace.clone();
        let disk_path = list_state
            .worktree
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_default()
            .join(&path);
        let selected = if commit {
            self.changes.commit_file.as_deref() == Some(path.as_str())
        } else {
            self.selected_file.as_deref() == Some(path.as_str())
        };
        crate::file_viewer::path_actions::context_menu(
            format!("report-path-menu-{path}"),
            disk_path.clone(),
            disk_path,
            Button::new(SharedString::from(format!("report-file-{path}")))
                .ghost()
                .w_full()
                .flex_col()
                .items_stretch()
                .h_auto()
                .justify_start()
                .rounded_none()
                .px(px(SPACE_2))
                .py(px(SPACE_2))
                .selected(selected)
                .accessibility_label(format!("{path} · +{insertions} −{deletions}"))
                .on_click({
                    let path = path.clone();
                    cx.listener(move |view, event: &ClickEvent, _, cx| {
                        if event.modifiers().shift {
                            cx.emit(ShowFile {
                                workspace: workspace.clone(),
                                path: path.clone(),
                            });
                        } else if commit {
                            view.changes.commit_file = Some(path.clone());
                        } else {
                            view.selected_file = Some(path.clone());
                        }
                        cx.notify();
                    })
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_start()
                                .child(
                                    div()
                                        .w_full()
                                        .text_color(rgb(TEXT))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(name),
                                )
                                .when(!folder.is_empty(), |row| {
                                    row.child(
                                        muted(folder)
                                            .w_full()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap(),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(GREEN))
                                .child(format!("+{insertions}")),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "report-file-deletions-{path}"
                                )))
                                .test_support()
                                .flex_none()
                                .text_color(row_ink(RED))
                                .child(format!("−{deletions}")),
                        ),
                ),
        )
        .into_any_element()
    }

    fn file_split(
        &mut self,
        workspace: &str,
        files: &[DiffFile],
        patch_owner: Option<PatchOwner>,
        error: Option<String>,
        loading: bool,
        commit: bool,
        labels: [String; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let patch = patch_owner.as_ref().map(PatchOwner::patch);
        let awaiting_conflict =
            loading && patch.is_none() && self.changes.conflict_target.is_some();
        let selected = if commit {
            &mut self.changes.commit_file
        } else {
            &mut self.selected_file
        };
        if !awaiting_conflict
            && !files
                .iter()
                .any(|file| Some(&file.path) == selected.as_ref())
        {
            *selected = files.first().map(|file| file.path.clone());
        }
        let selected = selected.clone();
        let worktree = self
            .task
            .as_ref()
            .and_then(|task| task.worktree.as_deref());
        let file_list = if commit {
            &mut self.changes.commit_list
        } else {
            &mut self.changes.files_list
        };
        file_list.sync(workspace, worktree, files);
        let list_handle = file_list.list.clone();
        let mut list_panel = div()
            .id("report-file-list")
            .test_support()
            .relative()
            .w(px(320.))
            .max_w(gpui_kit::relative(0.45))
            .h_full()
            .min_w_0()
            .flex_none()
            .border_r_1()
            .border_color(rgb(BORDER));
        if files.is_empty() {
            list_panel = list_panel.child(muted("No changed files").p(px(SPACE_3)));
        } else {
            list_panel = list_panel
                .child(
                    list(
                        list_handle.clone(),
                        cx.processor(move |view, ix, window, cx| {
                            view.render_file_row(commit, ix, window, cx)
                        }),
                    )
                    .size_full(),
                )
                .child(Scrollbar::vertical(&list_handle));
        }
        let mut detail = div()
            .id("report-file-diff")
            .test_support()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden();
        // The page control shows a load error's ⚠.
        if selected.is_none() && error.is_none() {
            if loading {
                detail = detail.child(muted("Loading diff…").p(px(SPACE_3)));
            } else if patch.is_some_and(|patch| patch.unavailable) {
                detail = detail.child(muted("Not retained for this workspace").p(px(SPACE_3)));
            }
        }
        if let Some(path) = selected {
            let open_path = path.clone();
            let workspace = workspace.to_owned();
            detail = detail.child(
                div()
                    .px(px(SPACE_3))
                    .py(px(SPACE_2))
                    .flex()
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
                                muted(path.clone())
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap(),
                            )
                            .children(error.clone().map(|error| {
                                crate::ui::kit::ErrorMark::new("report-file-error", error)
                            })),
                    )
                    .when(loading && patch.is_some(), |header| {
                        header.child(muted("Refreshing…"))
                    })
                    .child(
                        Button::new("report-open-selected-file")
                            .ghost()
                            .label("Open workspace file")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ShowFile {
                                    workspace: workspace.clone(),
                                    path: open_path.clone(),
                                })
                            })),
                    ),
            );
            if loading && patch.is_none() {
                detail = detail.child(muted("Loading diff…").p(px(SPACE_3)));
            } else if patch.is_some_and(|patch| patch.unavailable) {
                detail = detail.child(muted("Not retained for this workspace").p(px(SPACE_3)));
            } else if let Some(owner) = patch_owner.as_ref() {
                let patch = owner.patch();
                detail = detail.children(
                    patch
                        .notes
                        .iter()
                        .map(|note| muted(note.clone()).px(px(SPACE_3)).whitespace_normal()),
                );
                let text = self.changes.cached_file_patch(owner, &path);
                let note = files
                    .iter()
                    .find(|file| file.path == path)
                    .and_then(|file| file.note.clone())
                    .unwrap_or_else(|| "No text diff retained for this file".into());
                if text.is_empty() {
                    detail = detail.child(muted(note).p(px(SPACE_3)));
                } else if !commit && patch.conflicts.iter().any(|conflict| conflict.path == path) {
                    let conflicts = patch
                        .conflicts
                        .iter()
                        .filter(|conflict| conflict.path == path)
                        .collect::<Vec<_>>();
                    detail =
                        detail.child(self.conflict_patch(&path, &text, &conflicts, window, cx));
                } else {
                    // Commits show history; only the live worktree can expand folds.
                    let disk = (!commit)
                        .then(|| self.task.as_ref()?.worktree.as_deref())
                        .flatten()
                        .map(|root| std::path::Path::new(root).join(&path));
                    let slot = if commit {
                        &mut self.changes.commit_diff
                    } else {
                        &mut self.changes.files_diff
                    };
                    let source = DiffSource {
                        path: &path,
                        text: &text,
                        disk,
                        labels,
                    };
                    detail = match slot.show(source, cx) {
                        Shown::View(view) => detail.child(view),
                        Shown::Empty(binary) => {
                            detail.child(muted(binary.unwrap_or(note)).p(px(SPACE_3)))
                        }
                    };
                }
            }
        }
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .overflow_hidden()
            .child(list_panel)
            .child(detail)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_cn::ActiveTheme as _;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

    #[test]
    fn conflict_sections_match_only_the_same_current_lines() {
        let sections = patch_sections(
            "diff --git a/a b/a\n@@ -1 +1 @@\n-first\n+early\n@@ -90,2 +100,0 @@\n-deleted\n-lines\n",
        );
        let conflict = daemon::FileConflict {
            path: "a".into(),
            with: None,
            hunks: vec![daemon::ConflictHunk {
                line: 100,
                end_line: 100,
                patch: "@@ -90 +90 @@\n-other\n+main\n".into(),
            }],
        };
        assert_eq!(sections.len(), 3);
        assert!(section_hunks(&sections[0], &conflict).is_empty());
        assert!(section_hunks(&sections[1], &conflict).is_empty());
        assert_eq!(section_hunks(&sections[2], &conflict).len(), 1);
    }

    #[gpui_kit::test]
    fn conflict_diff_scrolls_to_the_first_hunk_and_places_named_sides_below(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        report.files = vec![DiffFile {
            path: "conflict.rs".into(),
            insertions: 2,
            deletions: 2,
            untracked: false,
            note: None,
        }];
        let text = format!(
            "diff --git a/conflict.rs b/conflict.rs\n--- a/conflict.rs\n+++ b/conflict.rs\n@@ -1,40 +1,40 @@\n{}@@ -200 +200 @@\n-old\n+ours\n",
            " context\n".repeat(40)
        );
        let mut entity = None;
        let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    ..Default::default()
                });
                view.open_conflict_file(
                    &report.id,
                    "conflict.rs".into(),
                    std::collections::HashMap::from([("t2".into(), "report-pages".into())]),
                    cx,
                );
                view.changes.diff_refresh = false;
                view.changes.diff = Some(Ok(Arc::new(Patch {
                    files: report.files.clone(),
                    patch: text,
                    conflicts: vec![
                        daemon::FileConflict {
                            path: "conflict.rs".into(),
                            with: None,
                            hunks: vec![daemon::ConflictHunk {
                                line: 200,
                                end_line: 200,
                                patch: "@@ -200 +200 @@\n-old\n+main side\n".into(),
                            }],
                        },
                        daemon::FileConflict {
                            path: "conflict.rs".into(),
                            with: Some("t2".into()),
                            hunks: vec![daemon::ConflictHunk {
                                line: 200,
                                end_line: 200,
                                patch: "@@ -200 +200 @@\n-old\n+peer side\n".into(),
                            }],
                        },
                    ],
                    ..Default::default()
                })));
                view.report = Some(report);
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("report-other-side-1-0").is_none());
            let own = window.find("report-hunk-2").bounds();
            let main = window.find("report-other-side-2-0");
            assert!(main.visible());
            assert_eq!(main.label(), Some("main: read-only change to these lines"));
            assert!(main.bounds().top() > own.top());
            assert_eq!(
                window.find("report-other-side-2-1").label(),
                Some("report-pages: read-only change to these lines")
            );
            assert!(
                window
                    .find("report-other-patch-2-1")
                    .label()
                    .unwrap()
                    .contains("+peer side")
            );
        })
        .unwrap();
        entity.update(cx, |view, _| {
            assert!(view.changes.hunk_scroll.offset().y < px(0.));
            assert!(view.changes.conflict_target.is_none());
            view.changes.hunk_scroll.set_offset(point(px(0.), px(-40.)));
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
        })
        .unwrap();
        entity.update(cx, |view, _| {
            assert_eq!(view.changes.hunk_scroll.offset().y, px(-40.))
        });
    }

    #[gpui_kit::test]
    fn conflict_navigation_selects_files_and_keeps_sidebar_names(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let view = cx.new(|cx| ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx));
        view.update(cx, |view, cx| {
            view.task = Some(TaskInfo {
                id: "workspace".into(),
                ..Default::default()
            });
            view.open_conflict_file(
                "workspace",
                "src/change.rs".into(),
                std::collections::HashMap::from([("t2".into(), "report-pages".into())]),
                cx,
            );
            assert_eq!(view.page(), Page::Files);
            assert_eq!(view.selected_file.as_deref(), Some("src/change.rs"));
            assert_eq!(
                view.changes.conflict_target.as_deref(),
                Some("src/change.rs")
            );
            assert_eq!(view.changes.conflict_names["t2"], "report-pages");
            assert!(view.changes.diff_refresh);
            view.changes.diff = Some(Ok(Arc::new(Patch {
                conflicts: vec![
                    daemon::FileConflict {
                        path: "src/peer.rs".into(),
                        with: Some("t2".into()),
                        hunks: vec![],
                    },
                    daemon::FileConflict {
                        path: "src/main.rs".into(),
                        with: None,
                        hunks: vec![],
                    },
                ],
                ..Default::default()
            })));
            assert_eq!(
                view.overlap_conflict_paths("t2").unwrap(),
                ["src/peer.rs".to_owned()].into()
            );
            assert_eq!(
                view.overlap_conflict_paths("main").unwrap(),
                ["src/main.rs".to_owned()].into()
            );
            assert!(view.overlap_conflict_paths("another").unwrap().is_empty());
        });
    }

    #[gpui_kit::test]
    fn small_row_counts_keep_aa_contrast_in_selected_and_pointer_states(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            let theme = cx.theme();
            let mix = gpui_cn::theme::mix;
            let surfaces = [
                theme.selected,
                mix(theme.selected, theme.foreground(), 0.03),
                mix(theme.selected, theme.foreground(), 0.06),
                theme.secondary(),
                mix(theme.secondary(), theme.foreground(), 0.05),
            ];
            for surface in surfaces {
                assert!(gpui_cn::theme::contrast_ratio(row_ink(RED), surface) >= 4.5);
                assert!(gpui_cn::theme::contrast_ratio(row_ink(GREEN), surface) >= 4.5);
            }
        });
    }

    #[test]
    fn a_failed_refresh_keeps_the_last_readable_patch() {
        let mut changes = Changes::default();
        changes.accept_patch(Ok(Patch {
            patch: "last good diff".into(),
            ..Default::default()
        }));
        changes.accept_patch(Err("Reconnecting…".into()));
        assert_eq!(
            changes.diff.as_ref().unwrap().as_ref().unwrap().patch,
            "last good diff"
        );
        assert_eq!(changes.diff_error.as_deref(), Some("Reconnecting…"));
        changes.accept_patch(Ok(Patch {
            patch: "new diff".into(),
            ..Default::default()
        }));
        assert!(changes.diff_error.is_none());
    }

    #[gpui_kit::test]
    fn commit_diffs_label_parent_and_commit_and_never_expand_folds(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        let sha = "0123456789abcdef0123456789abcdef01234567".to_owned();
        let files = vec![DiffFile {
            path: "src/auth/session.ts".into(),
            insertions: 7,
            deletions: 4,
            untracked: false,
            note: None,
        }];
        let commit = CommitDetail {
            sha: sha.clone(),
            subject: "Refresh expired sessions".into(),
            at: 1,
            message: None,
            agent: None,
            author: None,
            stat: None,
            diff: Patch {
                files: files.clone(),
                patch: crate::workspace_report::diff_model::tests::SESSION.into(),
                ..Default::default()
            },
        };
        let mut entity = None;
        let window = cx.open_window(size(px(1440.), px(900.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    worktree: Some("/repo".into()),
                    ..Default::default()
                });
                view.pages.insert(report.id.clone(), Page::Commits);
                view.changes.commits = Some(Ok(Arc::new(vec![commit.clone()])));
                view.changes.selected_commit = Some(sha.clone());
                view.changes.detail = Some(Ok(Arc::new(commit)));
                view.report = Some(report);
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("diff-label-base").label(),
                Some("Parent · 0123456^")
            );
            assert_eq!(
                window.find("diff-label-workspace").label(),
                Some("Commit · 0123456")
            );
            assert_eq!(
                window.find("diff-fold-0").label(),
                Some("37 unchanged lines")
            );
            window.click("diff-fold-0", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("diff-fold-0").label(),
                Some("37 unchanged lines")
            );
        })
        .unwrap();
        entity.read_with(cx, |view, cx| {
            let diff = view.changes.commit_diff.view().unwrap().read(cx);
            assert_eq!(diff.row_count(), 22);
            assert!(view.changes.files_diff.view().is_none());
        });
    }

    #[gpui_kit::test]
    fn files_select_the_first_path_and_clicks_replace_only_the_right_diff(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        report.files = ["one.rs", "two.rs"]
            .map(|path| DiffFile {
                path: path.into(),
                insertions: 1,
                deletions: 0,
                untracked: false,
                note: None,
            })
            .to_vec();
        let patch = "diff --git a/one.rs b/one.rs\n--- a/one.rs\n+++ b/one.rs\n@@ -0,0 +1 @@\n+one\ndiff --git a/two.rs b/two.rs\n--- a/two.rs\n+++ b/two.rs\n@@ -0,0 +1 @@\n+two\n";
        let mut entity = None;
        let window = cx.open_window(size(px(900.), px(700.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    ..Default::default()
                });
                view.pages.insert(report.id.clone(), Page::Files);
                view.changes.diff = Some(Ok(Arc::new(Patch {
                    files: report.files.clone(),
                    patch: patch.into(),
                    ..Default::default()
                })));
                view.report = Some(report);
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(
                window.find("report-file-list").bounds().right()
                    <= window.find("report-file-diff").bounds().left()
            );
            // The diff beside the 320 px list is narrower than 900 px: inline.
            assert_eq!(window.find("diff-row-0").label(), Some("one"));
            assert!(window.try_find("diff-row-1").is_none());
            assert!(window.try_find("diff-label-base").is_none());
            let row = window.find("report-file-one.rs").bounds();
            let count = window.find("report-file-deletions-one.rs").bounds();
            assert!(
                row.right() - count.right() <= px(12.),
                "counts must end at the row's right padding"
            );
        })
        .unwrap();
        entity.update(cx, |view, _| {
            assert_eq!(view.selected_file.as_deref(), Some("one.rs"));
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.right_click("report-file-two.rs", cx);
            window.render_frame(cx);
            let labels = window
                .find_all_by_role(Role::MenuItem)
                .into_iter()
                .map(|item| item.label().unwrap().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(labels, ["Copy path", "Reveal in Finder", "Open in editor"]);
            window.press("escape", cx);
            window.click("report-file-two.rs", cx);
            window.render_frame(cx);
            assert_eq!(window.find("diff-row-0").label(), Some("two"));
        })
        .unwrap();
        entity.update(cx, |view, _| {
            assert_eq!(view.selected_file.as_deref(), Some("two.rs"));
        });
    }

    #[test]
    fn file_selection_extracts_only_its_patch_and_handles_deleted_and_quoted_paths() {
        let patch = "diff --git a/one.rs b/one.rs\n--- a/one.rs\n+++ b/one.rs\n@@ -1 +1 @@\n-old\n+new\ndiff --git a/two.rs b/two.rs\n--- a/two.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-deleted\n";
        assert!(file_patch(patch, "one.rs").contains("+new"));
        assert!(!file_patch(patch, "one.rs").contains("deleted"));
        assert!(file_patch(patch, "two.rs").contains("-deleted"));
        assert!(file_patch(patch, "missing").is_empty());
        assert!(file_patch("diff --git a/wrong b/wrong\n--- a/wrong\n+++ b/wrong\n@@ -1 +1 @@\n--- a/one.rs\n+line\n", "one.rs").is_empty());
        assert_eq!(decoded_path(r#""b/caf\303\251.txt""#), "b/café.txt");
        assert_eq!(decoded_path(r#""b/a\tb.txt""#), "b/a\tb.txt");
        let binary = "diff --git \"a/caf\\303\\251.png\" \"b/caf\\303\\251.png\"\nnew file mode 100644\nindex 0000000..1234567\nBinary files /dev/null and \"b/caf\\303\\251.png\" differ\n";
        assert!(file_patch(binary, "café.png").contains("new file mode"));
        assert!(file_patch(binary, "other.png").is_empty());
    }

    #[gpui_kit::test]
    fn report_file_list_with_1500_files_renders_only_visible_rows(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut report: WorkspaceReport =
            serde_json::from_str(include_str!("../../tests/data/report.json")).unwrap();
        report.files = (0..1_500)
            .map(|index| DiffFile {
                path: format!("src/mod_{:02}/file_{index:04}.rs", index % 20),
                insertions: index + 1,
                deletions: index % 5,
                untracked: false,
                note: None,
            })
            .collect();
        let patch = "diff --git a/src/mod_00/file_0000.rs b/src/mod_00/file_0000.rs\n--- a/src/mod_00/file_0000.rs\n+++ b/src/mod_00/file_0000.rs\n@@ -0,0 +1 @@\n+first\n";
        let mut entity = None;
        let window = cx.open_window(size(px(900.), px(600.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = ReportView::new(Endpoint::parse("http://127.0.0.1:9").unwrap(), cx);
                view.task = Some(TaskInfo {
                    id: report.id.clone(),
                    ..Default::default()
                });
                view.pages.insert(report.id.clone(), Page::Files);
                view.changes.diff = Some(Ok(Arc::new(Patch {
                    files: report.files.clone(),
                    patch: patch.into(),
                    ..Default::default()
                })));
                view.report = Some(report);
                view
            });
            entity = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let entity = entity.unwrap();
        let rendered_rows = |window: &Window| {
            window
                .elements()
                .iter()
                .filter(|element| {
                    element.path().last().is_some_and(|id| {
                        let id = id.to_string();
                        id.starts_with("report-file-src/")
                    })
                })
                .count()
        };
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.find("report-file-src/mod_00/file_0000.rs").visible());
            assert!(window.try_find("report-file-src/mod_19/file_1499.rs").is_none());
            let count = rendered_rows(window);
            assert!(count > 0 && count < 100, "{count} rows rendered");
        })
        .unwrap();
        entity.update(cx, |view, _| view.changes.files_list.list.scroll_to_end());
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("report-file-src/mod_19/file_1499.rs").visible());
            assert!(window.try_find("report-file-src/mod_00/file_0000.rs").is_none());
            assert!(rendered_rows(window) < 100);
        })
        .unwrap();
    }
}
