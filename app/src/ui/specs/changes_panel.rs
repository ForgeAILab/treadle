use super::*;

use gpui_kit::base::Scrollbar;
use std::collections::BTreeMap;

pub(in crate::ui) enum ChangesRow {
    Directory {
        name: String,
        path: String,
        depth: usize,
    },
    File {
        index: usize,
        name: String,
        depth: usize,
        conflict: bool,
    },
}

struct DiffFileFingerprint {
    path: String,
    insertions: usize,
    deletions: usize,
    untracked: bool,
    note: Option<String>,
}

impl DiffFileFingerprint {
    fn from_file(file: &DiffFile) -> Self {
        Self {
            path: file.path.clone(),
            insertions: file.insertions,
            deletions: file.deletions,
            untracked: file.untracked,
            note: file.note.clone(),
        }
    }

    fn matches(&self, file: &DiffFile) -> bool {
        self.path == file.path
            && self.insertions == file.insertions
            && self.deletions == file.deletions
            && self.untracked == file.untracked
            && self.note == file.note
    }
}

struct DiffKey {
    generation: u64,
    files_ptr: usize,
    files_len: usize,
    first_file: Option<DiffFileFingerprint>,
    last_file: Option<DiffFileFingerprint>,
    stat: (usize, usize, usize),
    unavailable: bool,
    conflicts: Vec<(String, Option<String>)>,
}

impl DiffKey {
    fn from_diff(diff: &Diff, generation: u64) -> Self {
        Self {
            generation,
            files_ptr: diff.files.as_ptr() as usize,
            files_len: diff.files.len(),
            first_file: diff.files.first().map(DiffFileFingerprint::from_file),
            last_file: diff.files.last().map(DiffFileFingerprint::from_file),
            stat: (diff.stat.files, diff.stat.insertions, diff.stat.deletions),
            unavailable: diff.unavailable,
            conflicts: diff
                .conflicts
                .iter()
                .map(|conflict| (conflict.path.clone(), conflict.with.clone()))
                .collect(),
        }
    }

    fn matches(&self, diff: &Diff, generation: u64) -> bool {
        self.generation == generation
            && self.files_ptr == diff.files.as_ptr() as usize
            && self.files_len == diff.files.len()
            && self.stat == (diff.stat.files, diff.stat.insertions, diff.stat.deletions)
            && self.unavailable == diff.unavailable
            && self.conflicts.len() == diff.conflicts.len()
            && match (&self.first_file, diff.files.first()) {
                (Some(cached), Some(live)) => cached.matches(live),
                (None, None) => true,
                _ => false,
            }
            && match (&self.last_file, diff.files.last()) {
                (Some(cached), Some(live)) => cached.matches(live),
                (None, None) => true,
                _ => false,
            }
            && self
                .conflicts
                .iter()
                .zip(&diff.conflicts)
                .all(|((path, with), conflict)| *path == conflict.path && *with == conflict.with)
    }
}

#[derive(Default)]
pub(in crate::ui) struct ChangesCache {
    workspace: String,
    diff_key: Option<DiffKey>,
    files: Rc<Vec<DiffFile>>,
    conflicting: HashSet<String>,
    diff_tree: bool,
    conflicts_only: bool,
    collapsed_directories: HashSet<String>,
    revealed: Option<String>,
}

impl Project {
    pub(in crate::ui) fn reveal_changes_file(&mut self, path: String) {
        self.diff_tree = false;
        self.changes_reveal = Some(path);
        self.changes_cache.revealed = None;
        self.sync_changes_rows();
    }

    fn sync_changes_rows(&mut self) {
        let workspace_changed = self.changes_cache.workspace != self.selected;
        if workspace_changed {
            self.changes_cache.workspace = self.selected.clone();
        }
        let diff_matches = match (&self.changes_cache.diff_key, self.diff.as_ref()) {
            (Some(key), Some(diff)) => key.matches(diff, self.diff_generation),
            (None, None) => true,
            _ => false,
        };
        if !diff_matches {
            self.changes_cache.diff_key = self
                .diff
                .as_ref()
                .map(|diff| DiffKey::from_diff(diff, self.diff_generation));
            if let Some(diff) = self.diff.as_ref().filter(|diff| !diff.unavailable) {
                self.changes_cache.files = Rc::new(diff.files.clone());
                self.changes_cache.conflicting = if diff.conflicts.is_empty() {
                    HashSet::new()
                } else {
                    let conflict_paths: HashSet<&str> = diff
                        .conflicts
                        .iter()
                        .map(|conflict| conflict.path.as_str())
                        .collect();
                    diff.files
                        .iter()
                        .filter(|file| conflict_paths.contains(file.path.as_str()))
                        .map(|file| file.path.clone())
                        .collect()
                };
            } else {
                self.changes_cache.files = Rc::default();
                self.changes_cache.conflicting.clear();
                self.changes_cache.revealed = None;
            }
        }
        self.changes_conflicts_only &= !self.changes_cache.conflicting.is_empty();
        let conflicts_only = self.changes_conflicts_only;
        let rebuild = workspace_changed
            || !diff_matches
            || self.changes_cache.diff_tree != self.diff_tree
            || self.changes_cache.conflicts_only != conflicts_only
            || (self.diff_tree
                && self.changes_cache.collapsed_directories != self.collapsed_directories);
        if rebuild {
            let preserve_scroll = !workspace_changed && !self.changes_rows.is_empty();
            let top = self.changes_list.logical_scroll_top();
            self.changes_cache.diff_tree = self.diff_tree;
            self.changes_cache.conflicts_only = conflicts_only;
            if self.diff_tree {
                self.changes_cache
                    .collapsed_directories
                    .clone_from(&self.collapsed_directories);
            }
            let rows = if self.changes_cache.files.is_empty() {
                Vec::new()
            } else {
                visible_changes_rows(
                    &self.changes_cache.files,
                    &self.changes_cache.conflicting,
                    conflicts_only,
                    self.diff_tree,
                    &self.collapsed_directories,
                )
            };
            self.changes_rows = Rc::new(rows);
            self.changes_list
                .reset_with_uniform_height(self.changes_rows.len(), px(ROW));
            if preserve_scroll && !self.changes_rows.is_empty() {
                let top = if top.item_ix < self.changes_rows.len() {
                    top
                } else {
                    ListOffset {
                        item_ix: self.changes_rows.len() - 1,
                        offset_in_item: px(0.),
                    }
                };
                self.changes_list.scroll_to(top);
            }
        }
        if self.diff.as_ref().is_some_and(|diff| !diff.unavailable)
            && self.changes_cache.revealed != self.changes_reveal
        {
            self.changes_cache.revealed = self.changes_reveal.clone();
            if let Some(target) = self.changes_reveal.as_deref()
                && let Some(ix) = self.changes_rows.iter().position(|row| match row {
                    ChangesRow::File { index, .. } => self
                        .changes_cache
                        .files
                        .get(*index)
                        .is_some_and(|file| file.path == target),
                    ChangesRow::Directory { .. } => false,
                })
            {
                self.changes_list.scroll_to(ListOffset {
                    item_ix: ix,
                    offset_in_item: px(0.),
                });
            }
        }
    }

    fn render_changes_row(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.changes_rows.get(ix) else {
            return div().into_any_element();
        };
        let is_last = ix + 1 == self.changes_rows.len();
        let element = match row {
            ChangesRow::Directory { name, path, depth } => {
                let name = name.clone();
                let path = path.clone();
                let depth = *depth;
                let open = !self.collapsed_directories.contains(&path);
                div()
                    .w_full()
                    .child(
                        tree_container(depth, false).child(
                            row_button(format!("directory-{path}"), false)
                                .h(px(ROW))
                                .py_0()
                                .accessibility_label(format!(
                                    "Directory {path}, {}",
                                    expanded(open)
                                ))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if !view.collapsed_directories.remove(&path) {
                                        view.collapsed_directories.insert(path.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(chevron(open))
                                .child(icon(IconName::Folder))
                                .child(truncated(name)),
                        ),
                    )
                    .into_any_element()
            }
            ChangesRow::File {
                index,
                name,
                depth,
                conflict,
            } => {
                let Some(file) = self.changes_cache.files.get(*index) else {
                    return div().into_any_element();
                };
                let file_path = file.path.clone();
                let untracked = file.untracked;
                let insertions = file.insertions;
                let deletions = file.deletions;
                let file_note = file.note.clone();
                let name = name.clone();
                let depth = *depth;
                let conflict = *conflict;
                let conflict_note = conflict
                    .then_some(self.diff.as_ref())
                    .flatten()
                    .and_then(|diff| conflict_note(diff, &file_path, self.state.as_ref()));
                let path = self
                    .state
                    .as_ref()
                    .map(|state| {
                        let root = state
                            .workspace(&self.selected)
                            .and_then(|task| task.worktree.as_deref())
                            .unwrap_or(&state.repo);
                        std::path::Path::new(root).join(&file_path)
                    })
                    .unwrap_or_else(|| file_path.clone().into());
                let row = tree_container(depth, false)
                    .h_auto()
                    .when(!self.diff_tree, |row| row.mx_0())
                    .child(
                        row_button(format!("diff-row-{file_path}"), false)
                            .h_auto()
                            .py_0()
                            .px_0()
                            .flex_col()
                            .items_stretch()
                            .tab_stop(true)
                            .accessibility_label(format!(
                                "{file_path}{}",
                                conflict_note
                                    .as_ref()
                                    .map(|note| format!(". {note}"))
                                    .unwrap_or_default()
                            ))
                            .on_click({
                                let path = file_path.clone();
                                cx.listener(move |view, event: &ClickEvent, window, cx| {
                                    if event.modifiers().shift
                                        || crate::image_viewer::format(std::path::Path::new(&path))
                                            .is_some()
                                    {
                                        view.open_workspace_file(
                                            view.selected.clone(),
                                            &path,
                                            window,
                                            cx,
                                        );
                                    } else if conflict {
                                        view.open_changes_conflict(path.clone(), window, cx);
                                    } else {
                                        view.open_workspace_diff(
                                            view.selected.clone(),
                                            &path,
                                            window,
                                            cx,
                                        );
                                    }
                                })
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .h(px(ROW))
                                            .px(px(SPACE_2))
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .when(self.diff_tree, |row| {
                                                row.border_1().border_color(transparent_black())
                                            })
                                            .text_size(px(SMALL_TEXT))
                                            .when(
                                                self.changes_reveal.as_deref()
                                                    == Some(file_path.as_str()),
                                                |row| row.bg(rgb(SELECTED)),
                                            )
                                            .when(self.diff_tree, |row| {
                                                row.child(div().w(px(ICON)).flex_none())
                                            })
                                            .child(if conflict_note.is_some() {
                                                status_marks::observed_icon(
                                                    Icon::from(IconName::TriangleAlert)
                                                        .size(px(ICON))
                                                        .text_color(rgb(AMBER)),
                                                )
                                            } else {
                                                icon(IconName::File)
                                                    .text_color(rgb(MUTED))
                                                    .into_any_element()
                                            })
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "diff-file-{file_path}"
                                                    )))
                                                    .test_support()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .tooltip({
                                                        let path = file_path.clone();
                                                        let owner = cx.weak_entity();
                                                        move |_, cx| {
                                                            LiveTooltip::build(
                                                                TooltipText::File(
                                                                    owner.clone(),
                                                                    path.clone(),
                                                                ),
                                                                cx,
                                                            )
                                                        }
                                                    })
                                                    .child(name),
                                            )
                                            .when(untracked, |row| {
                                                row.child(div().text_color(rgb(MUTED)).child("U"))
                                            })
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(DETAIL_TEXT))
                                                    .text_color(rgb(GREEN))
                                                    .child(format!("+{insertions}")),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(DETAIL_TEXT))
                                                    .text_color(rgb(RED))
                                                    .child(format!("−{deletions}")),
                                            ),
                                    )
                                    .children(
                                        conflict_note.as_ref().or(file_note.as_ref()).iter().map(
                                            |note| {
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "diff-file-note-{file_path}"
                                                    )))
                                                    .test_support()
                                                    .role(Role::Label)
                                                    .aria_label(crate::short_text::clip(
                                                        &format!("{file_path}: {note}"),
                                                        crate::short_text::Limit::Row,
                                                    ))
                                                    .px(px(SPACE_2))
                                                    .pb(px(SPACE_1))
                                                    .text_size(px(DETAIL_TEXT))
                                                    .text_color(rgb(MUTED))
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .child(crate::short_text::clip(
                                                        note,
                                                        crate::short_text::Limit::Row,
                                                    ))
                                            },
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element();
                crate::file_viewer::path_actions::context_menu(
                    format!("changes-path-menu-{file_path}"),
                    path.clone(),
                    path,
                    row,
                )
                .into_any_element()
            }
        };
        if is_last {
            div()
                .w_full()
                .pb(px(SPACE_1))
                .child(element)
                .into_any_element()
        } else {
            element
        }
    }

    pub(in crate::ui) fn open_changes_conflict(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.selected.clone();
        let names = self
            .state
            .as_ref()
            .map(|state| {
                state
                    .workspaces()
                    .map(|task| {
                        (
                            task.id.clone(),
                            crate::workspaces::workspace_name(task).to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.open_workspace_report(&workspace, window, cx);
        self.workspace_ui.report.update(cx, |report, cx| {
            report.open_conflict_file(&workspace, path, names, cx);
        });
    }

    pub(super) fn changes(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_changes_rows();
        let conflicts_only = self.changes_conflicts_only;
        let conflicting_count = self.changes_cache.conflicting.len();
        if self.state.as_ref().is_some_and(|state| !state.git) && self.selected == "root" {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(header("Changes"))
                .child(empty("Create a workspace to compare folder changes."));
        }
        if self
            .state
            .as_ref()
            .is_some_and(|state| state.git && !state.has_commits)
        {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(header("Changes"))
                .child(empty("Make a first commit to compare changes."));
        }
        let has_rows = self.state.is_some()
            && self
                .diff
                .as_ref()
                .is_some_and(|diff| !diff.unavailable && !diff.files.is_empty());
        let mut above = div()
            .flex_none()
            .pt(px(SPACE_1))
            .when(!has_rows, |above| above.pb(px(SPACE_1)));
        // Before the board, even a fetched diff cannot tell "No changes"
        // from a folder or a repo without commits, so nothing is shown yet.
        if self.state.is_none() {
            if self.awaiting_server() {
                above = above.child(super::skeleton::tree_rows("changes-loading", 0, cx));
            }
        } else if self.diff.as_ref().is_some_and(|diff| diff.unavailable) {
            above = above.child(empty(
                "Changes are no longer available for this settled task",
            ));
        } else if let Some(diff) = &self.diff {
            above = above.child(
                div()
                    .id("diff-summary")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(if conflicts_only {
                        conflict_summary(conflicting_count)
                    } else {
                        diff_summary(&diff.stat)
                    })
                    .h(px(ROW))
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .text_size(px(SMALL_TEXT))
                    .when(conflicts_only, |summary| {
                        summary.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child(conflict_summary(conflicting_count)),
                        )
                    })
                    .when(!conflicts_only, |summary| {
                        summary
                            .child(
                                div()
                                    .text_color(rgb(GREEN))
                                    .child(format!("+{}", diff.stat.insertions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(RED))
                                    .child(format!("−{},", diff.stat.deletions)),
                            )
                            .child(div().text_color(rgb(MUTED)).child(format!(
                                "{} {}",
                                diff.stat.files,
                                plural(diff.stat.files, "file", "files")
                            )))
                    }),
            );
            for (index, note) in diff.notes.iter().enumerate() {
                above = above.child(
                    div()
                        .id(SharedString::from(format!("diff-limit-note-{index}")))
                        .role(Role::Label)
                        .aria_label(note.clone())
                        .px(px(SPACE_2))
                        .py(px(SPACE_1))
                        .text_size(px(DETAIL_TEXT))
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child(note.clone()),
                );
            }
            if diff.files.is_empty() {
                above = above.child(empty("No changes"));
            }
        } else if self.diff_error.is_none() {
            above = above.child(empty("Loading changes…"));
        }
        div()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                header("Changes")
                    .gap_0()
                    .children(self.diff_error.clone().map(|error| {
                        div()
                            .pl(px(SPACE_1))
                            .child(crate::ui::kit::ErrorMark::new("diff-refresh-error", error))
                    }))
                    .child(div().flex_1())
                    .child(
                        Button::new("diff-list")
                            .ghost()
                            .label("List")
                            .h(px(CONTROL))
                            .px(px(SPACE_1))
                            .text_size(px(DETAIL_TEXT))
                            .selected(!self.diff_tree)
                            .accessibility_label("Show changes as a list")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.diff_tree = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("diff-tree")
                            .ghost()
                            .label("Tree")
                            .h(px(CONTROL))
                            .px(px(SPACE_1))
                            .text_size(px(DETAIL_TEXT))
                            .selected(self.diff_tree)
                            .accessibility_label("Show changes as a directory tree")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.diff_tree = true;
                                cx.notify();
                            })),
                    )
                    .when(conflicting_count > 0, |header| {
                        header.child(
                            Button::new("diff-conflicts")
                                .ghost()
                                .label("Conflicts")
                                .h(px(CONTROL))
                                .px(px(SPACE_1))
                                .text_size(px(DETAIL_TEXT))
                                .selected(conflicts_only)
                                .accessibility_label("Show conflicting files only")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.changes_conflicts_only = !view.changes_conflicts_only;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(icon_button(
                        "hide-changes",
                        IconName::X,
                        "Hide Changes",
                        &self.icon_tooltips,
                        cx.listener(|view, _, window, cx| {
                            view.set_dock(Dock::Changes, false, window, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .h(px(CONTROL))
                    .flex_none()
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rgb(GUIDE))
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "All changes · {}",
                        self.state
                            .as_ref()
                            .and_then(|state| state.workspace(&self.selected))
                            .map(|task| crate::workspaces::workspace_name(task).to_owned())
                            .unwrap_or_else(|| "workspace".into())
                    )),
            )
            .child(above)
            .when(has_rows, |pane| {
                pane.child(
                    div()
                        .id("changes-scroll")
                        .test_support()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .child(
                            list(
                                self.changes_list.clone(),
                                cx.processor(|view, ix, window, cx| {
                                    view.render_changes_row(ix, window, cx)
                                }),
                            )
                            .size_full(),
                        )
                        .child(Scrollbar::vertical(&self.changes_list)),
                )
            })
    }
}

fn conflict_summary(count: usize) -> String {
    format!("{count} conflicting {}", plural(count, "file", "files"))
}

fn conflict_note(diff: &Diff, path: &str, state: Option<&State>) -> Option<String> {
    let mut names = Vec::new();
    for conflict in diff
        .conflicts
        .iter()
        .filter(|conflict| conflict.path == path)
    {
        let name = match conflict.with.as_deref() {
            None => "main".to_owned(),
            Some(peer) => state
                .and_then(|state| state.workspace(peer))
                .map(|task| crate::workspaces::workspace_name(task).to_owned())
                .unwrap_or_else(|| "another workspace".into()),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match names.len() {
        0 => None,
        1 => Some(format!("Conflicts with {}", names[0])),
        _ => {
            let last = names.pop().unwrap();
            Some(format!("Conflicts with {} and {last}", names.join(", ")))
        }
    }
}

fn plural(count: usize, singular: &'static str, plural: &'static str) -> &'static str {
    if count == 1 { singular } else { plural }
}
pub(super) fn diff_summary(stat: &daemon::DiffStat) -> String {
    format!(
        "+{} −{}, {} {}",
        stat.insertions,
        stat.deletions,
        stat.files,
        plural(stat.files, "file", "files")
    )
}
fn changes_rows(
    files: &[DiffFile],
    conflicting: &HashSet<String>,
    conflicts_only: bool,
    tree: bool,
) -> Vec<ChangesRow> {
    #[derive(Default)]
    struct Directory<'a> {
        children: BTreeMap<&'a str, Directory<'a>>,
        files: Vec<(usize, &'a DiffFile)>,
    }
    fn flatten<'a>(
        dir: &Directory<'a>,
        parent: &str,
        depth: usize,
        conflicting: &HashSet<String>,
        rows: &mut Vec<ChangesRow>,
    ) {
        for (name, child) in &dir.children {
            let path = if parent.is_empty() {
                (*name).to_owned()
            } else {
                format!("{parent}/{name}")
            };
            rows.push(ChangesRow::Directory {
                name: (*name).into(),
                path: path.clone(),
                depth,
            });
            flatten(child, &path, depth + 1, conflicting, rows);
        }
        for (index, file) in &dir.files {
            rows.push(ChangesRow::File {
                index: *index,
                name: file.path.rsplit('/').next().unwrap_or(&file.path).into(),
                depth,
                conflict: conflicting.contains(&file.path),
            });
        }
    }
    let mut sorted = files
        .iter()
        .enumerate()
        .filter(|(_, file)| !conflicts_only || conflicting.contains(&file.path))
        .collect::<Vec<_>>();
    sorted.sort_by(|(_, a), (_, b)| a.path.cmp(&b.path));
    if !tree {
        return sorted
            .into_iter()
            .map(|(index, file)| ChangesRow::File {
                index,
                name: file.path.clone(),
                depth: 0,
                conflict: conflicting.contains(&file.path),
            })
            .collect();
    }
    let mut root = Directory::default();
    for (index, file) in sorted {
        let mut dir = &mut root;
        let parts = file.path.split('/').collect::<Vec<_>>();
        for part in &parts[..parts.len().saturating_sub(1)] {
            dir = dir.children.entry(part).or_default();
        }
        dir.files.push((index, file));
    }
    let mut rows = Vec::new();
    flatten(&root, "", 0, conflicting, &mut rows);
    rows
}

fn visible_changes_rows(
    files: &[DiffFile],
    conflicting: &HashSet<String>,
    conflicts_only: bool,
    tree: bool,
    collapsed: &HashSet<String>,
) -> Vec<ChangesRow> {
    let mut hidden_below = None;
    changes_rows(files, conflicting, conflicts_only, tree)
        .into_iter()
        .filter(|row| {
            let depth = match row {
                ChangesRow::Directory { depth, .. } | ChangesRow::File { depth, .. } => *depth,
            };
            if hidden_below.is_some_and(|parent| depth > parent) {
                return false;
            }
            hidden_below = None;
            if let ChangesRow::Directory { path, .. } = row
                && collapsed.contains(path)
            {
                hidden_below = Some(depth);
            }
            true
        })
        .collect()
}

#[cfg(test)]
enum DiffRow<'a> {
    Directory(String, usize),
    File(&'a DiffFile, String, usize),
}

#[cfg(test)]
fn diff_rows(files: &[DiffFile], tree: bool) -> Vec<DiffRow<'_>> {
    changes_rows(files, &HashSet::new(), false, tree)
        .into_iter()
        .map(|row| match row {
            ChangesRow::Directory { name, depth, .. } => DiffRow::Directory(name, depth),
            ChangesRow::File {
                index, name, depth, ..
            } => DiffRow::File(&files[index], name, depth),
        })
        .collect()
}

#[cfg(test)]
fn visible_diff_rows<'a>(
    files: &'a [DiffFile],
    tree: bool,
    collapsed: &HashSet<String>,
) -> Vec<DiffRow<'a>> {
    visible_changes_rows(files, &HashSet::new(), false, tree, collapsed)
        .into_iter()
        .map(|row| match row {
            ChangesRow::Directory { name, depth, .. } => DiffRow::Directory(name, depth),
            ChangesRow::File {
                index, name, depth, ..
            } => DiffRow::File(&files[index], name, depth),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[gpui_kit::test]
    fn changes_click_and_enter_reuse_one_diff_tab_and_shift_click_opens_the_file(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{
            base::Root,
            test::{TestQueryExt as _, TestWindowExt as _},
        };
        struct ChangesView(Entity<Project>);
        impl Render for ChangesView {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let focus = self.0.read(cx).tab_focus.clone();
                div().size_full().track_focus(&focus).child(
                    self.0
                        .update(cx, |view, cx| view.changes(cx).into_any_element()),
                )
            }
        }
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(crate::ui::test_support::state(vec![], vec![]));
                view.diff = Some(serde_json::from_value(serde_json::json!({
                    "stat": {"files": 1, "insertions": 1, "deletions": 1},
                    "files": [{"path": "src/main.rs", "untracked": false, "insertions": 1, "deletions": 1}]
                })).unwrap());
                view
            });
            project = Some(view.clone());
            Root::new(cx.new(|_| ChangesView(view)), window, cx)
        });
        let project = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for _ in 0..2 {
                window.click("diff-file-src/main.rs", cx);
                window.render_frame(cx);
                assert_eq!(
                    project.read(cx).panes.active().unwrap().id,
                    "diff:root:src/main.rs"
                );
                assert_eq!(project.read(cx).diff_tabs.len(), 1);
                assert!(project.read(cx).files.is_empty());
            }
            for _ in 0..12 {
                if window.find("diff-row-src/main.rs").focused() == Some(true) {
                    break;
                }
                window.press("tab", cx);
                window.render_frame(cx);
            }
            assert_eq!(window.find("diff-row-src/main.rs").focused(), Some(true));
            window.press("enter", cx);
            assert_eq!(
                project.read(cx).panes.active().unwrap().id,
                "diff:root:src/main.rs"
            );
            assert_eq!(project.read(cx).diff_tabs.len(), 1);
            window.click_with_modifiers(
                "diff-file-src/main.rs",
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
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
            assert_eq!(project.read(cx).files.len(), 1);
            assert_eq!(project.read(cx).diff_tabs.len(), 1);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn conflicts_mark_names_filter_both_views_and_clear_automatically(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{
            base::Root,
            test::{TestQueryExt as _, TestWindowExt as _},
        };
        struct ChangesView(Entity<Project>);
        impl Render for ChangesView {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .update(cx, |view, cx| view.changes(cx).into_any_element())
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(240.), px(600.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.selected = "t1".into();
                view.state = Some(crate::ui::test_support::state(vec![], vec![
                    TaskInfo { id: "t1".into(), title: "Selected".into(), ..Default::default() },
                    TaskInfo { id: "t2".into(), branch: Some("treadle/report-pages".into()), title: "Long task title".into(), ..Default::default() },
                ]));
                view.diff = Some(serde_json::from_value(serde_json::json!({
                    "stat":{"files":2,"insertions":2,"deletions":1},
                    "files":[{"path":"src/conflict.rs","insertions":1,"deletions":1,"untracked":false},{"path":"docs/clean.md","insertions":1,"deletions":0,"untracked":false}],
                    "conflicts":[{"path":"src/conflict.rs","with":null,"hunks":[]},{"path":"src/conflict.rs","with":"t2","hunks":[]}]
                })).unwrap());
                view
            });
            project = Some(entity.clone());
            Root::new(cx.new(|_| ChangesView(entity)), window, cx)
        });
        let project = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                window.find("hide-changes").bounds().right() <= px(240.),
                "close={:?}, list={:?}, filter={:?}, viewport={:?}",
                window.find("hide-changes").bounds(),
                window.find("diff-list").bounds(),
                window.find("diff-conflicts").bounds(),
                window.viewport_size()
            );
            assert!(window.find("diff-conflicts").visible());
            assert_eq!(
                window.find("diff-file-note-src/conflict.rs").label(),
                Some("src/conflict.rs: Conflicts with main and report-pages")
            );
            assert!(
                window.find("diff-file-note-src/conflict.rs").bounds().top()
                    >= window.find("diff-file-src/conflict.rs").bounds().bottom(),
                "the note belongs below the filename row"
            );
            assert!(window.try_find("diff-file-note-docs/clean.md").is_none());
            let mark = window.find("status-icon");
            let description = mark.description().unwrap();
            assert!(description.contains("triangle-alert"));
            assert!(description.contains(&format!("{:?}", gpui_kit::Hsla::from(rgb(AMBER)))));
            window.click("diff-conflicts", cx);
            window.render_frame(cx);
            assert!(window.try_find("diff-file-docs/clean.md").is_none());
            assert_eq!(
                window.find("diff-summary").label(),
                Some("1 conflicting file")
            );
            for _ in 0..8 {
                if window.find("diff-conflicts").focused() == Some(true) {
                    break;
                }
                window.press("tab", cx);
                window.render_frame(cx);
            }
            assert_eq!(window.find("diff-conflicts").focused(), Some(true));
            window.press("enter", cx);
            window.render_frame(cx);
            assert!(window.find("diff-file-docs/clean.md").visible());
            window.press("enter", cx);
            window.render_frame(cx);
            assert!(window.try_find("diff-file-docs/clean.md").is_none());
            window.click("diff-tree", cx);
            window.render_frame(cx);
            assert!(window.find("diff-file-src/conflict.rs").visible());
            assert!(window.try_find("directory-docs").is_none());
            window.click("diff-conflicts", cx);
            window.render_frame(cx);
            assert!(window.find("directory-docs").visible());
            for _ in 0..16 {
                window.press("tab", cx);
                window.render_frame(cx);
                if window.find("diff-row-docs/clean.md").focused() == Some(true) {
                    break;
                }
            }
            assert_eq!(window.find("diff-row-docs/clean.md").focused(), Some(true));
            window.press("enter", cx);
            window.render_frame(cx);
            window.right_click("diff-row-docs/clean.md", cx);
            window.render_frame(cx);
            let labels = window
                .find_all_by_role(Role::MenuItem)
                .into_iter()
                .map(|item| item.label().unwrap().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(labels, ["Copy path", "Reveal in Finder", "Open in editor"]);
            window.press("escape", cx);
            window.render_frame(cx);
            window.click("diff-conflicts", cx);
        })
        .unwrap();
        project.update(cx, |view, _| {
            assert_eq!(view.panes.active().unwrap().id, "diff:t1:docs/clean.md");
        });
        project.update(cx, |view, _| {
            assert!(view.changes_conflicts_only);
            view.diff.as_mut().unwrap().conflicts.clear();
            view.diff
                .as_mut()
                .unwrap()
                .conflicts
                .push(daemon::FileConflict {
                    path: "outside-this-list.rs".into(),
                    with: None,
                    hunks: vec![],
                });
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("diff-conflicts").is_none());
            assert!(window.find("diff-file-docs/clean.md").visible());
            assert!(window.try_find("status-icon").is_none());
        })
        .unwrap();
        project.update(cx, |view, _| assert!(!view.changes_conflicts_only));
    }

    #[gpui_kit::test]
    fn folder_workspace_creation_and_changed_files_render(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{base::Root, test::TestWindowExt as _};
        struct FolderView {
            project: Entity<Project>,
            changes: bool,
        }
        impl Render for FolderView {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.project.update(cx, |view, cx| {
                    if self.changes {
                        view.changes(cx).into_any_element()
                    } else {
                        view.empty_workspace("root", px(700.), cx)
                    }
                })
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = saved.clone();
        let window = cx.open_window(size(px(700.), px(700.)), |window, cx| {
            let project = cx.new(|cx| {
                let mut project = Project::new(endpoint, None, None, window, cx);
                let task = TaskInfo {
                    id: "t1".into(),
                    title: "Folder draft".into(),
                    worktree: Some("/fixture/.treadle/worktrees/t1".into()),
                    ..Default::default()
                };
                let mut state = crate::ui::test_support::state(vec![], vec![task]);
                state.git = false;
                state.has_commits = false;
                project.state = Some(state);
                project
            });
            let host = cx.new(|_| FolderView {
                project: project.clone(),
                changes: false,
            });
            captured.replace(Some((project, host.clone())));
            Root::new(host, window, cx)
        });
        let (project, host) = saved.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("empty-new-workspace").visible());
            window.click("empty-new-workspace", cx);
            assert_eq!(project.read(cx).form_anchor, Some("project-workspace-form"));
        })
        .unwrap();
        project.update(cx, |view, cx| {
            view.selected = "t1".into();
            view.diff = Some(serde_json::from_value(serde_json::json!({
                "stat":{"files":3,"insertions":2,"deletions":2},"patch":"",
                "files":[{"path":"added.txt","insertions":1,"deletions":0,"untracked":true},{"path":"changed.txt","insertions":1,"deletions":1,"untracked":false},{"path":"removed.txt","insertions":0,"deletions":1,"untracked":false}]
            })).unwrap());
            cx.notify();
        });
        host.update(cx, |host, cx| {
            host.changes = true;
            cx.notify();
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for path in ["added.txt", "changed.txt", "removed.txt"] {
                assert!(
                    window
                        .find(SharedString::from(format!("diff-file-{path}")))
                        .visible()
                );
            }
        })
        .unwrap();
    }

    #[test]
    fn diff_tree_groups_each_directory_once_and_preserves_file_counts() {
        let files = [
            "src/terminal/state.rs",
            "Cargo.toml",
            "src/main.rs",
            "src/terminal/input.rs",
        ]
        .map(|path| DiffFile {
            path: path.into(),
            insertions: 3,
            deletions: 1,
            untracked: false,
            note: None,
        });
        let tree = diff_rows(&files, true);
        let dirs = tree
            .iter()
            .filter_map(|row| match row {
                DiffRow::Directory(name, depth) => Some((name.as_str(), *depth)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(dirs, [("src", 0), ("terminal", 1)]);
        let tree_files = tree
            .iter()
            .filter_map(|row| match row {
                DiffRow::File(file, name, depth) => Some((file, name, depth)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(tree_files.len(), files.len());
        assert_eq!(
            tree_files
                .iter()
                .map(|(file, _, _)| file.insertions)
                .sum::<usize>(),
            12
        );
        assert!(
            tree_files
                .iter()
                .any(|(_, name, depth)| *name == "state.rs" && **depth == 2)
        );
        assert!(
            diff_rows(&files, false)
                .iter()
                .all(|row| matches!(row, DiffRow::File(file, name, 0) if name == &file.path))
        );
    }

    #[test]
    fn changes_folders_collapse_by_full_path_and_survive_refreshed_file_data() {
        let files = ["src/a/one.rs", "src/b/two.rs", "docs/a/readme.md"].map(|path| DiffFile {
            path: path.into(),
            insertions: 1,
            deletions: 0,
            untracked: false,
            note: None,
        });
        let collapsed = HashSet::from(["src/a".into()]);
        let paths = |files: &[DiffFile]| {
            visible_diff_rows(files, true, &collapsed)
                .into_iter()
                .filter_map(|row| match row {
                    DiffRow::File(file, _, _) => Some(file.path.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(paths(&files), ["docs/a/readme.md", "src/b/two.rs"]);
        assert_eq!(paths(&files.clone()), paths(&files));
        assert_eq!(
            visible_diff_rows(&files, false, &collapsed).len(),
            files.len()
        );
    }

    #[gpui_kit::test]
    fn changes_with_30000_files_render_only_visible_rows(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{
            base::Root,
            test::{TestQueryExt as _, TestWindowExt as _},
        };
        struct ChangesView(Entity<Project>);
        impl Render for ChangesView {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0
                    .update(cx, |view, cx| view.changes(cx).into_any_element())
            }
        }
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let window = cx.open_window(size(px(380.), px(800.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(crate::ui::test_support::state(vec![], vec![]));
                let files = (0..30_000)
                    .map(|index| DiffFile {
                        path: format!("cache/file-{index:05}.o"),
                        insertions: 0,
                        deletions: 0,
                        untracked: true,
                        note: (index % 3 == 1).then(|| "binary file, not shown".into()),
                    })
                    .collect();
                view.diff = Some(Diff {
                    stat: daemon::DiffStat {
                        files: 30_000,
                        insertions: 0,
                        deletions: 0,
                    },
                    files,
                    conflicts: Vec::new(),
                    notes: Vec::new(),
                    read_only: false,
                    unavailable: false,
                });
                view
            });
            project = Some(entity.clone());
            Root::new(cx.new(|_| ChangesView(entity)), window, cx)
        });
        let project = project.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("diff-row-cache/file-00000.o").visible());
            let plain = window.find("diff-row-cache/file-00000.o").bounds();
            let noted = window.find("diff-row-cache/file-00001.o").bounds();
            let next = window.find("diff-row-cache/file-00002.o").bounds();
            assert!(
                noted.size.height > plain.size.height,
                "a row with a note line is taller: {noted:?} vs {plain:?}"
            );
            assert!(next.top() >= noted.bottom(), "{next:?} overlaps {noted:?}");
            assert!(window.try_find("diff-row-cache/file-29999.o").is_none());
            let rendered = window
                .elements()
                .iter()
                .filter(|element| {
                    element
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("diff-row-"))
                })
                .count();
            assert!(rendered > 0 && rendered < 200, "{rendered} rows rendered");
        })
        .unwrap();
        cx.update(|cx| {
            project.update(cx, |view, cx| {
                view.reveal_changes_file("cache/file-29999.o".into());
                cx.notify();
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("diff-row-cache/file-29999.o").visible());
            assert!(window.try_find("diff-row-cache/file-00000.o").is_none());
        })
        .unwrap();
    }
}
