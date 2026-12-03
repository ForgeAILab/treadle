use super::*;

pub(super) fn merge_tab_hint(count: usize, needs_you: bool) -> &'static str {
    if count == 0 {
        "Merge"
    } else if needs_you {
        "Merge needs you"
    } else {
        "Merges waiting"
    }
}
use crate::file_tree::{self, Entry, Memory, Status};
use gpui_kit::component::{
    input::{Input, InputEvent, InputState},
    list::ListItem,
    tree::{Tree, TreeEvent, TreeItem, TreeState},
};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub(super) struct Opened {
    workspace: String,
    path: PathBuf,
}
pub(super) struct Browser {
    reveal: Option<PathBuf>,
    showing_main: bool,
    root: PathBuf,
    workspace: String,
    worktree_probe: Option<(PathBuf, bool, Instant)>,
    memory: Memory,
    tree: Entity<TreeState>,
    scroll: UniformListScrollHandle,
    restore_scroll: Option<usize>,
    loading: HashSet<PathBuf>,
    filter: Entity<InputState>,
    query: String,
    cache: HashMap<PathBuf, Vec<Entry>>,
    status: BTreeMap<PathBuf, Status>,
    status_revision: u64,
    generation: u64,
    error: Option<String>,
    busy: bool,
    search: Option<Task<()>>,
}
impl EventEmitter<Opened> for Browser {}

pub(super) struct OpenChanges {
    workspace: String,
    path: String,
}

struct RefreshChanges(String);
impl EventEmitter<RefreshChanges> for Browser {}
struct ChangesFailed(String);
impl EventEmitter<ChangesFailed> for Browser {}

#[derive(PartialEq, Eq)]
struct DiffActivity {
    id: String,
    progress: Option<u64>,
    output: Option<u64>,
    dispatched: Option<u64>,
    status: String,
    steps: Vec<(String, String)>,
    merge: Option<(String, String, u64)>,
}

fn diff_activity(state: &State, workspace: &str) -> Vec<DiffActivity> {
    std::iter::once(&state.root)
        .chain(&state.tasks)
        .filter(|task| task.id == workspace || task.workspace.as_deref() == Some(workspace))
        .map(|task| DiffActivity {
            id: task.id.clone(),
            progress: task.last_progress_at,
            output: task.last_output_at,
            dispatched: task.dispatched_at,
            status: task.status.clone(),
            steps: task
                .steps
                .iter()
                .map(|step| (step.id.clone(), step.status.clone()))
                .collect(),
            merge: task
                .merge
                .as_ref()
                .map(|merge| (merge.state.clone(), merge.stage.clone(), merge.attempt)),
        })
        .collect()
}
impl EventEmitter<OpenChanges> for Browser {}

impl Drop for Browser {
    fn drop(&mut self) {
        if !self.root.as_os_str().is_empty() {
            if self.query.is_empty() {
                self.memory.scroll = self.top_row();
            }
            self.memory.save(&self.root);
        }
    }
}

impl Browser {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        if cx.try_global::<gpui_kit::component::Theme>().is_none() {
            crate::theme::init(cx);
        }
        let tree = cx.new(|cx| TreeState::new(cx));
        let scroll = tree.read(cx).scroll_handle().clone();
        cx.subscribe(&tree, |view, _, event, cx| {
            match event {
                TreeEvent::Expanded(id) => {
                    let path = PathBuf::from(id.as_str());
                    view.memory.expanded.insert(path.clone());
                    if !view.cache.contains_key(&path) {
                        view.load_folder(path, cx);
                    }
                }
                TreeEvent::Collapsed(id) => {
                    view.memory.expanded.remove(&PathBuf::from(id.as_str()));
                }
            }
            view.remember();
        })
        .detach();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
        cx.subscribe(&filter, |view, filter, event, cx| {
            if matches!(event, InputEvent::Change) {
                view.query = filter.read(cx).value().to_string();
                view.filter(cx);
            }
        })
        .detach();
        Self {
            reveal: None,
            showing_main: false,
            root: PathBuf::new(),
            workspace: String::new(),
            worktree_probe: None,
            memory: Memory::default(),
            tree,
            scroll,
            restore_scroll: None,
            loading: HashSet::new(),
            filter,
            query: String::new(),
            cache: HashMap::new(),
            status: BTreeMap::new(),
            status_revision: 0,
            generation: 0,
            error: None,
            busy: false,
            search: None,
        }
    }

    fn top_row(&self) -> usize {
        let scroll = self.scroll.0.borrow();
        scroll
            .deferred_scroll_to_item
            .as_ref()
            .map(|request| request.item_index)
            // Uniform lists do not populate the base handle's child bounds.
            .unwrap_or_else(|| {
                (-f32::from(scroll.base_handle.offset().y) / ROW)
                    .floor()
                    .max(0.) as usize
            })
    }

    fn remember(&mut self) {
        if self.root.as_os_str().is_empty() {
            return;
        }
        if self.query.is_empty() {
            self.memory.scroll = self.top_row();
        }
        self.memory.save(&self.root);
    }

    pub fn workspace(
        &mut self,
        workspace: String,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.root == root {
            self.workspace = workspace;
            return;
        }
        self.remember();
        self.root = root;
        self.reveal = None;
        self.workspace = workspace;
        self.memory = Memory::load(&self.root);
        self.restore_scroll = Some(self.memory.scroll);
        self.loading.clear();
        self.cache.clear();
        self.status.clear();
        self.query.clear();
        self.error = None;
        self.filter
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.generation += 1;
        self.tree
            .update(cx, |tree, cx| tree.set_items(Vec::new(), cx));
        self.load_folder(self.root.clone(), cx);
    }

    fn changes(&mut self, endpoint: Endpoint, diff: Option<Diff>, cx: &mut Context<Self>) {
        self.status_revision += 1;
        let revision = self.status_revision;
        // Until `sync_files` names the tree's workspace there is no diff to ask for.
        let Some(diff) = diff.filter(|_| !self.workspace.is_empty()) else {
            self.status.clear();
            cx.notify();
            return;
        };
        let status: BTreeMap<_, _> = diff
            .files
            .iter()
            .map(|file| {
                let path = self.root.join(&file.path);
                let status = if diff
                    .conflicts
                    .iter()
                    .any(|conflict| conflict.path == file.path)
                {
                    Status::Conflict
                } else if file.untracked {
                    Status::Untracked
                } else {
                    self.status.get(&path).copied().unwrap_or(Status::Modified)
                };
                (path, status)
            })
            .collect();
        self.set_status(status, cx);
        let root = self.root.clone();
        let workspace = self.workspace.clone();
        let status_root = root.clone();
        let status_workspace = workspace.clone();
        let result = crate::settings::background(move || {
            let patch: crate::workspace_report::changes::Patch = daemon::request_json(
                &endpoint,
                "GET",
                &format!(
                    "/api/tasks/{}/diff?all=true",
                    daemon::path_segment(&workspace)
                ),
                None,
            )?;
            Ok(file_tree::change_status(&root, &diff, &patch.patch))
        });
        cx.spawn(async move |view, cx| {
            if let Ok(result) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.root == status_root
                        && view.workspace == status_workspace
                        && view.status_revision == revision
                    {
                        match result {
                            Ok(status) => view.set_status(status, cx),
                            Err(_) => cx.emit(ChangesFailed(view.workspace.clone())),
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn set_status(&mut self, status: BTreeMap<PathBuf, Status>, cx: &mut Context<Self>) {
        let entries_changed = !self.status.keys().eq(status.keys())
            || status.iter().any(|(path, status)| {
                (*status == Status::Deleted) != (self.status.get(path) == Some(&Status::Deleted))
            });
        self.status = status;
        if entries_changed {
            if self.query.is_empty() {
                for path in self
                    .cache
                    .keys()
                    .cloned()
                    .chain(std::iter::once(self.root.clone()))
                    .collect::<HashSet<_>>()
                {
                    self.load_folder(path, cx);
                }
            } else {
                self.filter(cx);
            }
        }
    }

    fn load_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.loading.insert(path.clone()) {
            return;
        }
        let ignored = self.memory.ignored;
        let generation = self.generation;
        let directory = path.clone();
        self.busy = true;
        let result = crate::settings::background(move || file_tree::children(&directory, ignored));
        cx.spawn(async move |view, cx| {
            if let Ok(result) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation {
                        return;
                    }
                    view.busy = false;
                    view.loading.remove(&path);
                    match result {
                        Ok(entries) => {
                            let restore: Vec<_> = entries
                                .iter()
                                .filter(|entry| {
                                    entry.directory
                                        && view.memory.expanded.contains(&entry.path)
                                        && !view.cache.contains_key(&entry.path)
                                })
                                .map(|e| e.path.clone())
                                .collect();
                            view.cache.insert(path, entries);
                            for path in restore {
                                view.load_folder(path, cx);
                            }
                            view.rebuild(cx);
                        }
                        Err(_) if path != view.root && !path.is_dir() => {
                            view.cache.remove(&path);
                            view.rebuild(cx);
                        }
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn items(&self, path: &PathBuf) -> Vec<TreeItem> {
        self.cache
            .get(path)
            .into_iter()
            .flatten()
            .map(|entry| {
                let mut item = TreeItem::new(
                    entry.path.to_string_lossy().into_owned(),
                    entry
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                );
                if entry.directory {
                    let children = self.items(&entry.path);
                    item = item
                        .children(if children.is_empty() {
                            vec![
                                TreeItem::new(
                                    format!("{}@empty", entry.path.display()),
                                    if self.cache.contains_key(&entry.path) {
                                        "Empty folder"
                                    } else {
                                        "Loading…"
                                    },
                                )
                                .disabled(true),
                            ]
                        } else {
                            children
                        })
                        .expanded(self.memory.expanded.contains(&entry.path));
                }
                item
            })
            .collect()
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            return;
        }
        let items = self.items(&self.root);
        let scroll = if self.loading.is_empty() {
            self.restore_scroll.take().unwrap_or_else(|| self.top_row())
        } else {
            self.top_row()
        };
        let selected = self.tree.read(cx).selected_item().cloned();
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            tree.set_selected_item(selected.as_ref(), cx);
        });
        self.scroll
            .scroll_to_item_strict(scroll, ScrollStrategy::Top);
        if let Some(path) = self.reveal.clone() {
            let index = (0..)
                .take_while(|index| self.tree.read(cx).entry(*index).is_some())
                .find(|index| {
                    self.tree
                        .read(cx)
                        .entry(*index)
                        .is_some_and(|entry| entry.item().id.as_str() == path.to_string_lossy())
                });
            if let Some(index) = index {
                self.tree.update(cx, |tree, cx| {
                    tree.set_selected_index(Some(index), cx);
                    tree.scroll_to_item(index, ScrollStrategy::Top);
                });
                self.reveal = None;
            } else if self.loading.is_empty() {
                if !self.memory.ignored && path.is_file() {
                    self.memory.ignored = true;
                    self.cache.clear();
                    self.load_folder(self.root.clone(), cx);
                } else {
                    self.reveal = None;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn reveal(&mut self, relative: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        let relative = std::path::Path::new(relative);
        if !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return;
        }
        let path = self.root.join(relative);
        self.query.clear();
        self.filter
            .update(cx, |input, cx| input.set_value("", window, cx));
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|parent| parent.starts_with(&self.root))
        {
            self.memory.expanded.insert(parent.to_path_buf());
        }
        self.reveal = Some(path);
        if !self.cache.contains_key(&self.root) {
            self.load_folder(self.root.clone(), cx);
        } else {
            for parent in self.memory.expanded.clone() {
                if !self.cache.contains_key(&parent) {
                    self.load_folder(parent, cx);
                }
            }
        }
        self.rebuild(cx);
        self.tree.update(cx, |tree, cx| tree.focus(window, cx));
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        if self.query.is_empty() {
            self.rebuild(cx);
            return;
        }
        let root = self.root.clone();
        let query = self.query.clone();
        let ignored = self.memory.ignored;
        let generation = self.generation;
        self.busy = true;
        self.search = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let search_root = root.clone();
            let result = crate::settings::background(move || {
                file_tree::search(&search_root, ignored, &query)
            });
            if let Ok(result) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.generation != generation {
                        return;
                    }
                    view.busy = false;
                    match result {
                        Ok(entries) => {
                            let items: Vec<_> = entries
                                .iter()
                                .map(|entry| {
                                    TreeItem::new(
                                        entry.path.to_string_lossy().into_owned(),
                                        entry
                                            .path
                                            .strip_prefix(&root)
                                            .unwrap_or(&entry.path)
                                            .to_string_lossy()
                                            .into_owned(),
                                    )
                                })
                                .collect();
                            view.tree.update(cx, |tree, cx| tree.set_items(items, cx));
                        }
                        Err(error) => view.error = Some(error),
                    }
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }
}

impl Render for Browser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        let status = self.status.clone();
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .text_size(px(UI_TEXT))
            .text_color(rgb(TEXT))
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter"
                    && let Some(entry) = view.tree.read(cx).selected_entry()
                    && !entry.is_folder()
                {
                    let path = PathBuf::from(entry.item().id.as_str());
                    cx.emit(Opened {
                        workspace: view.workspace.clone(),
                        path,
                    });
                    cx.stop_propagation();
                } else if event.keystroke.key == "down"
                    && view.filter.focus_handle(cx).is_focused(window)
                {
                    view.tree.update(cx, |tree, cx| tree.focus(window, cx));
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .p(px(SPACE_1))
                    .gap(px(SPACE_1))
                    .child(
                        Input::new(&self.filter)
                            .flex_1()
                            .min_w_0()
                            .aria_label("Filter files"),
                    )
                    .child(
                        Button::new("files-ignored")
                            .ghost()
                            .label(if self.memory.ignored {
                                "Hide ignored"
                            } else {
                                "Show ignored"
                            })
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.memory.ignored = !view.memory.ignored;
                                view.cache.clear();
                                view.loading.clear();
                                view.generation += 1;
                                view.remember();
                                if view.query.is_empty() {
                                    view.load_folder(view.root.clone(), cx);
                                } else {
                                    view.filter(cx);
                                }
                                cx.notify();
                            })),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| crate::ui::kit::ErrorMark::new("files-error", error)),
                    )
                    .child(
                        Button::new("files-refresh")
                            .ghost()
                            .accessibility_label("Refresh files")
                            .child(icon(IconName::RotateCcw))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.error = None;
                                cx.emit(RefreshChanges(view.workspace.clone()));
                                if view.query.is_empty() {
                                    for path in view
                                        .cache
                                        .keys()
                                        .cloned()
                                        .chain(std::iter::once(view.root.clone()))
                                        .collect::<HashSet<_>>()
                                    {
                                        view.load_folder(path, cx);
                                    }
                                } else {
                                    view.filter(cx);
                                }
                            })),
                    ),
            )
            .when(self.showing_main, |body| {
                body.child(
                    div()
                        .id("settled-files-main")
                        .test_support()
                        .px(px(SPACE_2))
                        .py(px(SPACE_1))
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child("Worktree removed when settled · showing main"),
                )
            })
            .when(self.busy, |body| {
                body.child(
                    div()
                        .px(px(SPACE_2))
                        .text_color(rgb(MUTED))
                        .child("Loading files…"),
                )
            })
            .when(
                !self.busy && self.tree.read(cx).entry(0).is_none(),
                |body| {
                    body.child(div().p(px(SPACE_2)).text_color(rgb(MUTED)).child(
                        if self.query.is_empty() {
                            "No files"
                        } else {
                            "No matching files"
                        },
                    ))
                },
            )
            .child(div().flex_1().min_h_0().child(Tree::new(
                &self.tree,
                move |ix, entry, selected, _, _| {
                    let path = PathBuf::from(entry.item().id.as_str());
                    let directory = entry.is_folder();
                    let owner = owner.clone();
                    let change = if directory {
                        file_tree::folder_status(&status, &path)
                    } else {
                        status.get(&path).copied()
                    };
                    let color = if directory {
                        TEXT
                    } else {
                        change.map_or(TEXT, Status::color)
                    };
                    let content = div()
                        .w_full()
                        .h(px(ROW))
                        .px(px(SPACE_2))
                        .pl(px(SPACE_2 + entry.depth() as f32 * TREE_INDENT))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_1))
                        .child(div().w(px(ICON)).flex_none().child(if directory {
                            icon(if entry.is_expanded() {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .into_any_element()
                        } else {
                            div().w(px(ICON)).into_any_element()
                        }))
                        .child(
                            icon(if directory {
                                IconName::Folder
                            } else {
                                IconName::File
                            })
                            .text_color(rgb(color)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_color(rgb(color))
                                .child(entry.item().label.clone()),
                        )
                        .when_some(change, |row, change| {
                            row.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "files-status-{}",
                                        path.display()
                                    )))
                                    .test_support()
                                    .role(Role::Label)
                                    .aria_label(change.name())
                                    .flex_none()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(rgb(change.color()))
                                    .tooltip(move |_, cx| {
                                        LiveTooltip::build(TooltipText::Label(change.name()), cx)
                                    })
                                    .child(if directory { "●" } else { change.letter() }),
                            )
                        });
                    let content = if directory {
                        content.into_any_element()
                    } else {
                        let menu = crate::file_viewer::path_actions::context_menu(
                            format!("files-path-menu-{}", path.display()),
                            path.clone(),
                            path.clone(),
                            content,
                        );
                        if change.is_some() {
                            let owner = owner.clone();
                            let path = path.clone();
                            menu.item(
                                gpui_cn::MenuItem::new("files-open-changes", "Open changes")
                                    .on_select(move |_, cx| {
                                        let _ = owner.update(cx, |view, cx| {
                                            if let Ok(relative) = path.strip_prefix(&view.root) {
                                                cx.emit(OpenChanges {
                                                    workspace: view.workspace.clone(),
                                                    path: relative.to_string_lossy().into_owned(),
                                                });
                                            }
                                        });
                                    }),
                            )
                            .into_any_element()
                        } else {
                            menu.into_any_element()
                        }
                    };
                    ListItem::new(ix)
                        .h(px(ROW))
                        .px_0()
                        .rounded(px(ROW_RADIUS))
                        .selected(selected)
                        .child(content)
                        .on_click(move |_, _, cx| {
                            if !directory {
                                let _ = owner.update(cx, |view, cx| {
                                    cx.emit(Opened {
                                        workspace: view.workspace.clone(),
                                        path: path.clone(),
                                    })
                                });
                            }
                        })
                },
            )))
    }
}

impl Project {
    pub(super) fn sync_file_changes(&mut self, cx: &mut Context<Self>) {
        let endpoint = self.endpoint.clone();
        let diff = self.diff.clone();
        self.files_tree.update(cx, |tree, cx| {
            tree.changes(endpoint, diff, cx);
        });
    }
    pub(super) fn inspector_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.merge_count(cx);
        let needs_you = self.state.as_ref().map_or(0, |state| {
            state
                .tasks
                .iter()
                .filter(|task| {
                    task.workspace.is_none()
                        && task.review_of.is_none()
                        && !task.settled
                        && task.workspace_status.merge_pending()
                        && task.workspace_status.needs_you()
                })
                .count()
        });
        let merge_needs_you = self
            .state
            .as_ref()
            .and_then(|state| crate::workspaces::owner(state, &self.selected))
            .filter(|task| !task.settled && task.workspace_status.merge_pending())
            .map_or(needs_you > 0, |task| task.workspace_status.needs_you());
        let merge_label = merge_tab_hint(count, merge_needs_you).to_owned();
        div()
            .id("inspector-tabs")
            .test_support()
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let tabs = [
                    InspectorTab::Specs,
                    InspectorTab::Files,
                    InspectorTab::Merge,
                ];
                let index = tabs
                    .iter()
                    .position(|tab| *tab == view.inspector_tab)
                    .unwrap();
                let next = match event.keystroke.key.as_str() {
                    "right" => (index + 1) % 3,
                    "left" => (index + 2) % 3,
                    "home" => 0,
                    "end" => 2,
                    _ => return,
                };
                view.inspector_tab = tabs[next];
                if view.inspector_tab == InspectorTab::Merge {
                    view.sync_merge_panel(window, cx);
                    view.inspector_focus.focus(window, cx);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .h(px(TAB_HEIGHT))
            .flex_none()
            .flex()
            .bg(rgb(TAB_BAR))
            .child(
                gpui_kit::base::Tabs::new("inspector-tab-list")
                    .flex()
                    .h_full()
                    .flex_initial()
                    .min_w_0()
                    .children(
                        [
                            (InspectorTab::Specs, "inspector-specs", "Specs"),
                            (InspectorTab::Files, "inspector-files", "Files"),
                            (InspectorTab::Merge, "inspector-merge", "Merge"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(index, (tab, id, title))| {
                            let active = self.inspector_tab == tab;
                            let label = if tab == InspectorTab::Merge {
                                merge_label.clone()
                            } else {
                                title.to_string()
                            };
                            gpui_kit::base::Tab::new(id)
                                .selected(active)
                                .set_position(index + 1, 3)
                                .accessibility_label(label.clone())
                                .tooltip(move |_, cx| {
                                    LiveTooltip::build(TooltipText::Name(label.clone()), cx)
                                })
                                .h_full()
                                .flex_initial()
                                .min_w_0()
                                .px(px(SPACE_2))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_none()
                                .bg(rgb(if active { BACKGROUND } else { TAB_BAR }))
                                .border_b_1()
                                .border_color(rgb(BORDER))
                                .when(active, |tab| tab.border_color(rgb(BACKGROUND)))
                                .relative()
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right_0()
                                        .id(SharedString::from(format!("{id}-divider")))
                                        .test_support()
                                        .w(px(1.))
                                        .bg(rgb(BORDER)),
                                )
                                .when(active, |tab| tab.track_focus(&self.inspector_focus))
                                .focus_visible(|style| style.border_color(rgb(ACCENT)))
                                .text_color(rgb(if active { TEXT } else { MUTED }))
                                .when(!active, |tab| tab.hover(|style| style.bg(rgb(HOVER))))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{id}-label")))
                                        .test_support()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(title),
                                )
                                .when(tab == InspectorTab::Merge && count > 0, |tab| {
                                    tab.child(
                                        div()
                                            .id("inspector-merge-dot")
                                            .test_support()
                                            .absolute()
                                            .right(px((SPACE_2 - BADGE_DOT) / 2.))
                                            .top(px(SPACE_1))
                                            .size(px(BADGE_DOT))
                                            .rounded_full()
                                            .bg(rgb(if merge_needs_you { AMBER } else { ACCENT })),
                                    )
                                })
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.inspector_focus.focus(window, cx);
                                    view.inspector_tab = tab;
                                    if tab == InspectorTab::Merge {
                                        view.sync_merge_panel(window, cx);
                                        view.inspector_focus.focus(window, cx);
                                    }
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(
                div()
                    .id("inspector-tabs-remainder")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .border_b_1()
                    .border_color(rgb(BORDER)),
            )
            .child(
                tab_bar_trigger(
                    "hide-specs",
                    IconName::X,
                    "Hide inspector",
                    &self.icon_tooltips,
                )
                .border_b_1()
                .on_click(
                    cx.listener(|view, _, window, cx| {
                        view.set_dock(Dock::Specs, false, window, cx)
                    }),
                ),
            )
    }
    pub(super) fn sync_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const WORKTREE_PROBE_TTL: Duration = Duration::from_secs(2);
        let Some(state) = &self.state else {
            return;
        };
        let task = state.workspace(&self.selected);
        let (showing_main, refreshed_probe) = match task {
            Some(task) if task.settled => match task.worktree.as_deref() {
                None => (true, None),
                Some(path) => {
                    let cached = self
                        .files_tree
                        .read(cx)
                        .worktree_probe
                        .as_ref()
                        .filter(|(cached_path, _, checked_at)| {
                            cached_path == std::path::Path::new(path)
                                && checked_at.elapsed() < WORKTREE_PROBE_TTL
                        })
                        .map(|(_, exists, _)| *exists);
                    match cached {
                        Some(exists) => (!exists, None),
                        None => {
                            let exists = std::path::Path::new(path).is_dir();
                            (!exists, Some((PathBuf::from(path), exists, Instant::now())))
                        }
                    }
                }
            },
            _ => (false, None),
        };
        let root = task
            .filter(|_| !showing_main)
            .and_then(|task| task.worktree.as_deref())
            .unwrap_or(&state.repo);
        let needs_update = {
            let tree = self.files_tree.read(cx);
            refreshed_probe.is_some()
                || tree.showing_main != showing_main
                || tree.root != std::path::Path::new(root)
                || tree.workspace != self.selected
        };
        if !needs_update {
            return;
        }
        self.files_tree.update(cx, |tree, cx| {
            if let Some(probe) = refreshed_probe {
                tree.worktree_probe = Some(probe);
            }
            tree.showing_main = showing_main;
            let root = PathBuf::from(root);
            let changed = tree.root != root || tree.workspace != self.selected;
            tree.workspace(self.selected.clone(), root, window, cx);
            if changed {
                tree.changes(self.endpoint.clone(), self.diff.clone(), cx);
            }
        });
    }
    pub(super) fn file_browser(window: &mut Window, cx: &mut Context<Self>) -> Entity<Browser> {
        let browser = cx.new(|cx| Browser::new(window, cx));
        cx.subscribe(&browser, |view, _, event: &RefreshChanges, _| {
            if event.0 == view.selected
                && let Some(selection) = &view.diff_selection
            {
                let _ = selection.send(event.0.clone());
            }
        })
        .detach();
        cx.subscribe(&browser, |view, _, event: &ChangesFailed, _| {
            if event.0 == view.selected
                && let Some(selection) = &view.diff_selection
            {
                let _ = selection.send(format!("!{}", event.0));
            }
        })
        .detach();
        let project = cx.entity();
        let mut observed = None;
        let mut visible = None;
        cx.observe_window_visibility(window, |_, _, _, cx| cx.notify())
            .detach();
        cx.observe_in(&project, window, move |view, _, window, _| {
            let showing = window.is_visible() && (!view.managed || view.presented);
            if visible.replace(showing) != Some(showing)
                && let Some(selection) = &view.diff_selection
            {
                let _ = selection.send(if showing {
                    format!("@visible:{}", view.selected)
                } else {
                    "@hidden".into()
                });
            }
            let Some(state) = &view.state else {
                return;
            };
            let current = (
                view.selected.clone(),
                view.specs_open && view.inspector_tab == InspectorTab::Files,
                view.changes_open,
                diff_activity(state, &view.selected),
            );
            if let Some((workspace, files, changes, activity)) = observed.replace(current)
                && workspace == view.selected
                && let Some(selection) = &view.diff_selection
            {
                let current = observed.as_ref().unwrap();
                if (!files && current.1) || (!changes && current.2) {
                    let _ = selection.send(view.selected.clone());
                } else if activity != current.3 {
                    let _ = selection.send(format!("?{}", view.selected));
                }
            }
        })
        .detach();
        cx.subscribe_in(&browser, window, |view, _, event: &Opened, window, cx| {
            view.open_file(
                event.workspace.clone(),
                event.path.clone(),
                1,
                1,
                window,
                cx,
            )
        })
        .detach();
        cx.subscribe_in(
            &browser,
            window,
            |view, _, event: &OpenChanges, window, cx| {
                view.open_workspace_diff(event.workspace.clone(), &event.path, window, cx);
            },
        )
        .detach();
        browser
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::{
        TestAppContextExt as _, TestEventExt as _, TestQueryExt as _, TestWindowExt as _,
    };

    #[gpui_kit::test]
    fn unchanged_diff_polls_fetch_the_full_patch_once(cx: &mut TestAppContext) {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let stopped = Arc::new(AtomicBool::new(false));
        let patches = Arc::new(AtomicUsize::new(0));
        let comparisons = Arc::new(AtomicUsize::new(0));
        let version = Arc::new(AtomicUsize::new(0));
        let server = {
            let stopped = stopped.clone();
            let patches = patches.clone();
            let comparisons = comparisons.clone();
            let version = version.clone();
            std::thread::spawn(move || {
                let files: Vec<_> = (0..100)
                    .map(|i| {
                        serde_json::json!({
                            "path": format!("file-{i:03}.rs"), "insertions": 140,
                            "deletions": 0, "untracked": false,
                        })
                    })
                    .collect();
                let patch = (0..100).map(|i| format!(
                    "diff --git a/file-{i:03}.rs b/file-{i:03}.rs\nnew file mode 100644\n--- /dev/null\n+++ b/file-{i:03}.rs\n@@ -0,0 +1,140 @@\n{}",
                    "+fixture changed line\n".repeat(140)
                )).collect::<String>();
                let body = serde_json::json!({"stat": {"files": 100, "insertions": 14000, "deletions": 0}, "files": files, "patch": patch}).to_string();
                while !stopped.load(Ordering::SeqCst) {
                    let (mut socket, _) = match listener.accept() {
                        Ok(socket) => socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(error) => panic!("{error}"),
                    };
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(crate::test_wait::LIMIT))
                        .unwrap();
                    let mut reader = BufReader::new(&mut socket);
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let full = line.contains("?all=true");
                    let tag = format!("\"fixture-{}\"", version.load(Ordering::SeqCst));
                    let mut conditional = false;
                    loop {
                        line.clear();
                        assert!(reader.read_line(&mut line).unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        conditional |= line
                            .strip_prefix("If-None-Match: ")
                            .is_some_and(|value| value.trim() == tag);
                    }
                    if full {
                        patches.fetch_add(1, Ordering::SeqCst);
                    } else {
                        comparisons.fetch_add(1, Ordering::SeqCst);
                    }
                    let (status, response) = if conditional && !full {
                        ("304 Not Modified", "")
                    } else {
                        ("200 OK", body.as_str())
                    };
                    write!(
                        socket,
                        "HTTP/1.0 {status}\r\nETag: {tag}\r\nContent-Length: {}\r\n\r\n{response}",
                        response.len()
                    )
                    .unwrap();
                }
            })
        };
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let mut browser = None;
        cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let view = cx.new(|cx| Browser::new(window, cx));
            browser = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let browser = browser.unwrap();
        browser.update(cx, |view, _| {
            view.root = std::env::temp_dir().join("treadle-diff-polls-missing");
            view.workspace = "root".into();
        });
        let (selection, updates) = daemon::poll_diff(endpoint.clone());
        selection.send("root".into()).unwrap();
        let start = Instant::now();
        // Cover the initial fetch and two real ten-second safety-net compares.
        while start.elapsed() < Duration::from_millis(20500) {
            while let Ok(update) = updates.try_recv() {
                if let Ok(diff) = update.result {
                    browser.update(cx, |view, cx| {
                        view.changes(endpoint.clone(), Some(diff), cx)
                    });
                }
            }
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(comparisons.load(Ordering::SeqCst) >= 3);
        assert_eq!(
            patches.load(Ordering::SeqCst),
            1,
            "unchanged polls must reuse file statuses"
        );
        let revision = browser.read_with(cx, |view, _| view.status_revision);
        for (changed, expected) in [(true, 2), (false, 3), (false, 4)] {
            if changed {
                version.store(1, Ordering::SeqCst);
            }
            if expected == 4 {
                selection.send("!root".into()).unwrap();
            }
            selection
                .send(
                    if changed || expected == 4 {
                        "?root"
                    } else {
                        "root"
                    }
                    .into(),
                )
                .unwrap();
            let deadline = crate::test_wait::deadline();
            loop {
                while let Ok(update) = updates.try_recv() {
                    if let Ok(diff) = update.result {
                        browser.update(cx, |view, cx| {
                            view.changes(endpoint.clone(), Some(diff), cx)
                        });
                    }
                }
                cx.run_until_parked();
                if patches.load(Ordering::SeqCst) == expected {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "refresh {expected} did not fetch a patch"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert_eq!(
            browser.read_with(cx, |view, _| view.status_revision),
            revision + 3
        );
        stopped.store(true, Ordering::SeqCst);
        drop(selection);
        drop(updates);
        server.join().unwrap();
        assert_eq!(patches.load(Ordering::SeqCst), 4);
    }

    #[gpui_kit::test]
    fn user_actions_refresh_once_and_agent_reports_only_compare(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let (selection, requests) = std::sync::mpsc::channel();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, Some(1), None, window, cx);
                view.state = Some(super::super::test_support::state(vec![], vec![]));
                view.diff_selection = Some(selection);
                view.changes_open = false;
                view
            });
            project = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let project = project.unwrap();
        project.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let initial = requests.try_iter().collect::<Vec<_>>();
        assert!(
            initial
                .iter()
                .all(|request| request == "@hidden" || request == "@visible:root")
        );
        for action in 0..6 {
            project.update(cx, |view, cx| {
                match action {
                    0 => view.inspector_tab = InspectorTab::Files,
                    1 => view.changes_open = true,
                    2 => view
                        .files_tree
                        .update(cx, |_, cx| cx.emit(RefreshChanges("root".into()))),
                    3 => view.state.as_mut().unwrap().root.last_progress_at = Some(1),
                    4 => view.set_selection("other".into()),
                    5 => view
                        .files_tree
                        .update(cx, |_, cx| cx.emit(ChangesFailed("other".into()))),
                    _ => unreachable!(),
                }
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(
                requests.try_iter().collect::<Vec<_>>(),
                [match action {
                    3 => "?root",
                    4 => "other",
                    5 => "!other",
                    _ => "root",
                }]
            );
            project.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
            assert!(
                requests.try_recv().is_err(),
                "ordinary redraws do not refresh"
            );
        }
    }

    #[test]
    fn hidden_diff_polls_ignore_agent_reports_until_the_window_is_visible() {
        use std::io::{BufRead, BufReader, Write};
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (checked, quiet) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let reply = |conditional: bool| {
                let (mut socket, _) = crate::test_wait::until("visible diff comparison", || {
                    match listener.accept() {
                        Ok(socket) => Some(socket),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
                        Err(error) => panic!("{error}"),
                    }
                });
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(crate::test_wait::LIMIT))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, "GET /api/tasks/root/diff HTTP/1.0\r\n");
                let mut cached = false;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    cached |= line.starts_with("If-None-Match:");
                }
                assert_eq!(cached, conditional);
                let body = if conditional {
                    ""
                } else {
                    r#"{"stat":{"files":0,"insertions":0,"deletions":0},"files":[]}"#
                };
                let status = if conditional {
                    "304 Not Modified"
                } else {
                    "200 OK"
                };
                write!(
                    socket,
                    "HTTP/1.0 {status}\r\nETag: \"root\"\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            };
            reply(false);
            // Stay hidden longer than a full ten-second compare interval.
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(11) {
                assert_eq!(
                    listener.accept().map(|_| ()).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            checked.send(()).unwrap();
            reply(true);
        });
        let (selection, updates) = daemon::poll_diff(endpoint);
        selection.send("root".into()).unwrap();
        assert!(
            crate::test_wait::until("initial diff", || updates.try_recv().ok())
                .result
                .is_ok()
        );
        selection.send("@hidden".into()).unwrap();
        selection.send("?root".into()).unwrap();
        quiet.recv_timeout(crate::test_wait::LIMIT).unwrap();
        selection.send("@visible:root".into()).unwrap();
        server.join().unwrap();
        drop(selection);
        assert!(
            updates.try_recv().is_err(),
            "an unchanged resume sends no window update"
        );
    }

    #[gpui_kit::test]
    fn changes_before_the_tree_has_a_workspace_request_no_diff(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let listener = crate::daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let diff: Diff = serde_json::from_value(serde_json::json!({
            "stat": {"files": 1, "insertions": 1, "deletions": 0},
            "files": [{"path": "src/main.rs", "insertions": 1, "deletions": 0, "untracked": false}],
        }))
        .unwrap();
        let mut browser = None;
        cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let view = cx.new(|cx| Browser::new(window, cx));
            browser = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let browser = browser.unwrap();
        browser.update(cx, |view, cx| {
            assert!(view.workspace.is_empty());
            view.changes(endpoint, Some(diff), cx);
        });
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(300));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().map(|_| ()).map_err(|error| error.kind()),
            Err(std::io::ErrorKind::WouldBlock),
            "an unsynced tree requests no /api/tasks//diff"
        );
    }

    #[gpui_kit::test]
    fn a_failed_patch_requests_a_compare_retry(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let failed = Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut browser = None;
        cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let view = cx.new(|cx| Browser::new(window, cx));
            browser = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let browser = browser.unwrap();
        let received = failed.clone();
        browser.update(cx, |view, cx| {
            let owner = cx.entity();
            cx.subscribe(&owner, move |_, _, event: &ChangesFailed, _| {
                received.borrow_mut().push(event.0.clone())
            })
            .detach();
            view.workspace = "root".into();
            view.root = std::env::temp_dir().join("treadle-diff-polls-missing");
            let diff: Diff = serde_json::from_value(serde_json::json!({
                "stat": {"files": 1, "insertions": 1, "deletions": 0},
                "files": [{"path":"new.rs", "insertions":1, "deletions":0, "untracked":false}]
            }))
            .unwrap();
            view.changes(
                Endpoint::parse("http://127.0.0.1:9").unwrap(),
                Some(diff),
                cx,
            );
        });
        let deadline = crate::test_wait::deadline();
        while failed.borrow().is_empty() {
            cx.run_until_parked();
            assert!(
                Instant::now() < deadline,
                "failed patch did not request a retry"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*failed.borrow(), ["root"]);
    }

    #[gpui_kit::test]
    fn a_deleted_expanded_folder_is_removed_without_a_refresh_error(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let root =
            std::env::temp_dir().join(format!("treadle-deleted-folder-{}", std::process::id()));
        let folder = root.join("src");
        let path = folder.join("changed.rs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&path, "source\n").unwrap();
        let mut browser = None;
        cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Browser::new(window, cx);
                view.root = root.clone();
                view.memory.expanded.insert(folder.clone());
                view.status.insert(path.clone(), Status::Modified);
                view.cache.insert(
                    root.clone(),
                    vec![Entry {
                        path: folder.clone(),
                        directory: true,
                    }],
                );
                view.cache.insert(
                    folder.clone(),
                    vec![Entry {
                        path: path.clone(),
                        directory: false,
                    }],
                );
                view.rebuild(cx);
                view
            });
            browser = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let browser = browser.unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        browser.update(cx, |view, cx| {
            view.set_status(BTreeMap::from([(path, Status::Deleted)]), cx)
        });
        for _ in 0..200 {
            cx.run_until_parked();
            if browser.read_with(cx, |view, _| view.loading.is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        browser.read_with(cx, |view, _| {
            assert!(view.loading.is_empty());
            assert!(view.error.is_none());
            assert!(!view.cache.contains_key(&folder));
            assert!(!view.cache[&root].iter().any(|entry| entry.path == folder));
        });
        std::fs::remove_dir_all(root).unwrap();
    }

    #[gpui_kit::test]
    fn deleting_and_restoring_an_already_changed_path_refreshes_disk_entries(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let root =
            std::env::temp_dir().join(format!("treadle-changed-delete-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("changed.rs");
        std::fs::write(&path, "source\n").unwrap();
        let mut browser = None;
        cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Browser::new(window, cx);
                view.root = root.clone();
                view.status.insert(path.clone(), Status::Modified);
                view.cache.insert(
                    root.clone(),
                    vec![Entry {
                        path: path.clone(),
                        directory: false,
                    }],
                );
                view.rebuild(cx);
                view
            });
            browser = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let browser = browser.unwrap();
        for (status, exists) in [(Status::Deleted, false), (Status::Modified, true)] {
            if exists {
                std::fs::write(&path, "restored\n").unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
            browser.update(cx, |view, cx| {
                view.set_status(BTreeMap::from([(path.clone(), status)]), cx)
            });
            for _ in 0..200 {
                cx.run_until_parked();
                if browser.read_with(cx, |view, _| view.loading.is_empty()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            browser.read_with(cx, |view, _| {
                assert!(view.loading.is_empty());
                assert_eq!(
                    view.cache[&root].iter().any(|entry| entry.path == path),
                    exists
                );
                assert_eq!(view.status[&path], status);
            });
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[gpui_kit::test]
    fn changed_file_menu_opens_changes_while_a_plain_click_opens_the_file(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let root = PathBuf::from("/fixture");
        let opened = Rc::new(RefCell::new(Vec::new()));
        let events = opened.clone();
        let window = cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let browser = cx.new(|cx| {
                let mut browser = Browser::new(window, cx);
                browser.root = root.clone();
                browser.workspace = "work".into();
                browser.cache.insert(
                    root.clone(),
                    vec![
                        Entry {
                            path: root.join("changed.rs"),
                            directory: false,
                        },
                        Entry {
                            path: root.join("clean.rs"),
                            directory: false,
                        },
                    ],
                );
                browser
                    .status
                    .insert(root.join("changed.rs"), Status::Modified);
                browser.rebuild(cx);
                browser
            });
            let events = events.clone();
            cx.subscribe(&browser, move |_, _, event: &Opened, _| {
                events
                    .borrow_mut()
                    .push((false, event.workspace.clone(), event.path.clone()))
            })
            .detach();
            let events = opened.clone();
            cx.subscribe(&browser, move |_, _, event: &OpenChanges, _| {
                events
                    .borrow_mut()
                    .push((true, event.workspace.clone(), root.join(&event.path)))
            })
            .detach();
            gpui_kit::base::Root::new(browser, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("files-status-/fixture/changed.rs").label(),
                Some("Modified")
            );
            assert!(window.try_find("files-status-/fixture/clean.rs").is_none());
            window.click("files-path-menu-/fixture/changed.rs", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!opened.borrow().last().unwrap().0);
        cx.update_window(window.into(), |_, window, cx| {
            window.right_click("files-path-menu-/fixture/changed.rs", cx);
            window.render_frame(cx);
            assert_eq!(
                window
                    .find_all_by_role(Role::MenuItem)
                    .into_iter()
                    .map(|item| item.label().unwrap().to_owned())
                    .collect::<Vec<_>>(),
                [
                    "Open changes",
                    "Copy path",
                    "Reveal in Finder",
                    "Open in editor"
                ]
            );
            window.press("down", cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            opened.borrow().last(),
            Some(&(true, "work".into(), PathBuf::from("/fixture/changed.rs")))
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click("files-path-menu-/fixture/clean.rs", cx);
            window.render_frame(cx);
            assert_eq!(window.find_all_by_role(Role::MenuItem).len(), 3);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn reveal_selects_a_nested_file_and_expands_its_ancestors(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let root = std::env::temp_dir().join(format!("treadle-reveal-{}", std::process::id()));
        std::fs::create_dir_all(root.join("app/src/ui")).unwrap();
        std::fs::write(root.join("app/src/ui/file.rs"), "source").unwrap();
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(400.), px(500.)), |window, cx| {
            let browser = cx.new(|cx| {
                let mut browser = Browser::new(window, cx);
                browser.workspace("root".into(), root.clone(), window, cx);
                browser.reveal("app/src/ui/file.rs", window, cx);
                browser
            });
            saved.replace(Some(browser.clone()));
            gpui_kit::base::Root::new(browser, window, cx)
        });
        let browser = slot.borrow_mut().take().unwrap();
        for _ in 0..200 {
            cx.run_until_parked();
            if browser.read_with(cx, |view, cx| view.tree.read(cx).selected_entry().is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        browser.read_with(cx, |view, cx| {
            assert_eq!(
                view.tree
                    .read(cx)
                    .selected_entry()
                    .unwrap()
                    .item()
                    .id
                    .as_str(),
                root.join("app/src/ui/file.rs").to_string_lossy()
            );
            for path in ["app", "app/src", "app/src/ui"] {
                assert!(view.memory.expanded.contains(&root.join(path)));
            }
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(
                SharedString::from(format!(
                    "files-path-menu-{}",
                    root.join("app/src/ui/file.rs").display()
                )),
                cx,
            );
            window.render_frame(cx);
            let labels = window
                .find_all_by_role(Role::MenuItem)
                .into_iter()
                .map(|item| item.label().unwrap().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(labels, ["Copy path", "Reveal in Finder", "Open in editor"]);
            window.press("down", cx);
            window.press("enter", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                root.join("app/src/ui/file.rs").to_str()
            );
        })
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[gpui_kit::test]
    fn files_image_selection_opens_the_shared_viewer(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/fixtures/review-status/report-reviewing.png");
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let project = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(super::super::test_support::state(vec![], vec![]));
                view
            });
            saved.replace(Some(project.clone()));
            gpui_kit::base::Root::new(project, window, cx)
        });
        let project = slot.borrow_mut().take().unwrap();
        for _ in 0..2 {
            cx.update_window(window.into(), |_, _, cx| {
                project.read(cx).files_tree.clone().update(cx, |_, cx| {
                    cx.emit(Opened {
                        workspace: "root".into(),
                        path: path.clone(),
                    })
                });
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                assert_eq!(project.read(cx).files.len(), 1);
                assert!(window.try_find("image-viewer").is_some());
            })
            .unwrap();
        }
        cx.update_window(window.into(), |_, window, cx| {
            project.update(cx, |view, cx| {
                let state = view.state.as_mut().unwrap();
                state.repo = path.parent().unwrap().to_string_lossy().into_owned();
                state.tasks.push(TaskInfo {
                    id: "settled".into(),
                    settled: true,
                    worktree: Some("/removed-t167-worktree".into()),
                    branch: Some("treadle/settled".into()),
                    ..Default::default()
                });
                view.selected = "settled".into();
                view.inspector_tab = InspectorTab::Files;
                view.sync_files(window, cx);
            });
            let browser = project.read(cx).files_tree.clone();
            assert_eq!(browser.read(cx).root, path.parent().unwrap());
            assert!(browser.read(cx).showing_main);
            browser.update(cx, |_, cx| {
                cx.emit(Opened {
                    workspace: "settled".into(),
                    path: path.clone(),
                })
            });
        })
        .unwrap();
        cx.run_until_parked();
        let snapshot = project.read_with(cx, |view, cx| {
            let tab = view.panes.active().unwrap();
            let file = view.files[&tab.id].clone();
            assert!(file.read(cx).is_snapshot());
            file
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("settled-files-main").is_some());
            assert!(window.try_find("settled-file-banner").is_none());
            assert!(window.try_find("file-viewer").is_some());
            snapshot.update(cx, |_, cx| {
                cx.emit(crate::file_viewer::OpenMain(path.clone()))
            });
        })
        .unwrap();
        cx.run_until_parked();
        project.read_with(cx, |view, cx| {
            let tab = view.panes.active().unwrap();
            assert_eq!(tab.workspace, "root");
            assert!(!view.files[&tab.id].read(cx).is_snapshot());
            assert_eq!(view.files.len(), 2);
        });
    }

    struct TabHarness(Entity<Project>, Pixels);
    impl Render for TabHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |view, cx| {
                div()
                    .w(self.1)
                    .text_size(px(UI_TEXT))
                    .child(view.inspector_tabs(cx))
            })
        }
    }

    #[gpui_kit::test]
    async fn inspector_tabs_keep_their_geometry_across_selection_and_counts(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
            crate::workbench::init(endpoint.clone(), cx);
        });
        let mut project = None;
        let mut harness = None;
        let window = cx.open_window(size(px(640.), px(300.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut view = Project::new(endpoint, None, None, window, cx);
                view.state = Some(super::super::test_support::state(vec![], vec![]));
                view
            });
            project = Some(view.clone());
            let host = cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                TabHarness(view, px(240.))
            });
            harness = Some(host.clone());
            gpui_kit::base::Root::new(host, window, cx)
        });
        let project = project.unwrap();
        let harness = harness.unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let ids = ["inspector-specs", "inspector-files", "inspector-merge"];
            let original = ids.map(|id| window.find(id).bounds());
            for (index, id) in ids.iter().enumerate() {
                let label = window
                    .find(SharedString::from(format!("{id}-label")))
                    .bounds();
                assert_eq!(
                    original[index].size.width,
                    label.size.width + px(SPACE_2 * 2.)
                );
            }
            assert!(window.try_find("inspector-merge-count").is_none());
            assert!(window.try_find("inspector-merge-dot").is_none());
            assert_eq!(window.find("inspector-merge").label(), Some("Merge"));
            window.hover("inspector-files", cx);
            window.render_frame(cx);
            assert_eq!(ids.map(|id| window.find(id).bounds()), original);
            for width in [INSPECTOR_WIDTH, 640., 240.] {
                harness.update(cx, |host, cx| {
                    host.1 = px(width);
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(ids.map(|id| window.find(id).bounds()), original);
                let bar = window.find("inspector-tabs").bounds();
                let remainder = window.find("inspector-tabs-remainder").bounds();
                let hide = window.find("hide-specs").bounds();
                assert_eq!(bar.size.width, px(width));
                assert_eq!(original[0].left(), bar.left());
                assert_eq!(original[0].right(), original[1].left());
                assert_eq!(original[1].right(), original[2].left());
                assert_eq!(remainder.left(), original[2].right());
                assert_eq!(remainder.right(), hide.left());
                assert_eq!(hide.right(), bar.right());
                assert!(remainder.size.width > px(0.));
                let scale = window.scale_factor();
                for bounds in [remainder, hide] {
                    assert!(
                        window.painted_quads().iter().any(|quad| {
                            quad.bounds.left().0 == f32::from(bounds.left()) * scale
                                && quad.bounds.top().0 == f32::from(bounds.top()) * scale
                                && quad.bounds.size.width.0 == f32::from(bounds.size.width) * scale
                                && quad.bounds.size.height.0
                                    == f32::from(bounds.size.height) * scale
                                && quad.border_widths.bottom.0 == scale
                                && quad.border_color == rgb(BORDER).into()
                        }),
                        "the bottom border must continue across the rest of the bar"
                    );
                }
            }
            for (index, id) in ids.iter().enumerate() {
                window.click(*id, cx);
                window.render_frame(cx);
                assert_eq!(ids.map(|id| window.find(id).bounds()), original);
                let tab = window.find(*id).bounds();
                let divider = window
                    .find(SharedString::from(format!("{id}-divider")))
                    .bounds();
                assert_eq!(divider.size.width, px(1.));
                assert_eq!(
                    tab.right(),
                    divider.right(),
                    "selected fill must end at its single divider"
                );
                assert_eq!(
                    project.read(cx).inspector_tab,
                    [
                        InspectorTab::Specs,
                        InspectorTab::Files,
                        InspectorTab::Merge,
                    ][index]
                );
            }
            window.click("inspector-specs", cx);
            for (key, expected) in [
                ("left", InspectorTab::Merge),
                ("right", InspectorTab::Specs),
                ("right", InspectorTab::Files),
                ("end", InspectorTab::Merge),
                ("right", InspectorTab::Specs),
                ("home", InspectorTab::Specs),
            ] {
                window.key_down(key, false, cx);
                window.render_frame(cx);
                assert_eq!(project.read(cx).inspector_tab, expected);
            }
            for (count, status, color, needs_you) in [
                (1, "merge_queued", ACCENT, 0),
                (12, "ready", ACCENT, 0),
                (125, "merge_queued", ACCENT, 0),
                (1, "held", AMBER, 1),
                (1, "conflicts", AMBER, 1),
                (1, "check_failed", AMBER, 1),
                (3, "held", AMBER, 1),
            ] {
                project.update(cx, |view, cx| {
                    let mut tasks = (0..count)
                        .map(|index| TaskInfo {
                            id: format!("queued-{index}"),
                            workspace_status: crate::workspace_status::WorkspaceStatus::new(
                                if index + 1 == count {
                                    status
                                } else {
                                    "merge_queued"
                                },
                            ),
                            progress: daemon::Progress { done: 0, total: 1 },
                            merge: Some(daemon::MergeRecord {
                                queued: false,
                                held: color != AMBER,
                                ..Default::default()
                            }),
                            ..Default::default()
                        })
                        .collect::<Vec<_>>();
                    tasks.extend([
                        TaskInfo {
                            id: "working".into(),
                            progress: daemon::Progress { done: 0, total: 1 },
                            ..Default::default()
                        },
                        TaskInfo {
                            id: "empty".into(),
                            phase: "done".into(),
                            worktree: Some("/fixture".into()),
                            branch: Some("branch".into()),
                            ..Default::default()
                        },
                        TaskInfo {
                            id: "settled".into(),
                            settled: true,
                            workspace_status: crate::workspace_status::WorkspaceStatus::new("held"),
                            ..Default::default()
                        },
                        TaskInfo {
                            id: "guest".into(),
                            workspace: Some("queued-0".into()),
                            workspace_status: crate::workspace_status::WorkspaceStatus::new("held"),
                            ..Default::default()
                        },
                    ]);
                    view.state.as_mut().unwrap().tasks = tasks;
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(ids.map(|id| window.find(id).bounds()), original);
                let description = merge_tab_hint(count, needs_you > 0).to_owned();
                assert_eq!(
                    window.find("inspector-merge").label(),
                    Some(description.as_str())
                );
                assert!(window.try_find("inspector-merge-count").is_none());
                let dot = window.find("inspector-merge-dot").bounds();
                assert_eq!(dot.size, size(px(6.), px(6.)));
                assert!(dot.origin.x >= original[2].origin.x);
                assert!(dot.right() <= original[2].right());
                assert_eq!(dot.top(), original[2].top() + px(SPACE_1));
                let label = window.find("inspector-merge-label").bounds();
                assert!(label.right() <= dot.left());
                let scale = window.scale_factor();
                assert!(window.painted_quads().iter().any(|quad| {
                    quad.bounds.left().0 == f32::from(dot.left()) * scale
                        && quad.bounds.top().0 == f32::from(dot.top()) * scale
                        && quad.bounds.size.width.0 == 6. * scale
                        && quad.bounds.size.height.0 == 6. * scale
                        && quad.background.as_solid() == Some(rgb(color).into())
                }));
                harness.update(cx, |host, cx| {
                    host.1 = px(160.);
                    cx.notify();
                });
                window.render_frame(cx);
                let narrow = ids.map(|id| window.find(id).bounds());
                for (index, id) in ids.iter().enumerate() {
                    let label = window
                        .find(SharedString::from(format!("{id}-label")))
                        .bounds();
                    assert!(narrow[index].size.width <= original[index].size.width);
                    assert_eq!(narrow[index].size.height, original[index].size.height);
                    assert!(label.left() >= narrow[index].left());
                    assert!(label.right() <= narrow[index].right());
                    assert!(label.top() >= narrow[index].top());
                    assert!(label.bottom() <= narrow[index].bottom());
                }
                let narrow_dot = window.find("inspector-merge-dot").bounds();
                assert_eq!(narrow_dot.size, dot.size);
                assert!(narrow_dot.left() >= narrow[2].left());
                assert!(narrow_dot.right() <= narrow[2].right());
                assert_eq!(narrow[2].right(), window.find("hide-specs").bounds().left());
                assert!(window.find("inspector-merge-dot").visible());
                assert!(window.find("inspector-merge-label").bounds().right() <= narrow_dot.left());
                harness.update(cx, |host, cx| {
                    host.1 = px(240.);
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(ids.map(|id| window.find(id).bounds()), original);
            }
            project.update(cx, |view, cx| {
                view.state.as_mut().unwrap().tasks.clear();
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.try_find("inspector-merge-count").is_none());
            assert!(window.try_find("inspector-merge-dot").is_none());
            assert_eq!(window.find("inspector-merge").label(), Some("Merge"));
            assert_eq!(ids.map(|id| window.find(id).bounds()), original);
            for bounds in original {
                assert_eq!(bounds.size.height, px(TAB_HEIGHT));
            }
        })
        .unwrap();
        for (statuses, description) in [
            (vec![], "Merge"),
            (vec!["merge_queued"], "Merges waiting"),
            (vec!["merge_queued", "ready", "held"], "Merge needs you"),
            (vec![], "Merge"),
        ] {
            cx.update_window(window.into(), |_, window, cx| {
                window.hover("inspector-tabs-remainder", cx);
                project.update(cx, |view, cx| {
                    view.state.as_mut().unwrap().tasks = statuses
                        .into_iter()
                        .enumerate()
                        .map(|(index, status)| TaskInfo {
                            id: format!("tooltip-{index}"),
                            workspace_status: crate::workspace_status::WorkspaceStatus::new(status),
                            progress: daemon::Progress { done: 0, total: 1 },
                            ..Default::default()
                        })
                        .collect();
                    cx.notify();
                });
                window.render_frame(cx);
                assert_eq!(window.find("inspector-merge").label(), Some(description));
                window.hover("inspector-merge", cx);
            })
            .unwrap();
            cx.wait_for(window.into(), Duration::from_secs(2), |window, _| {
                window
                    .try_find("workbench-tooltip")
                    .is_some_and(|tooltip| tooltip.label() == Some(description))
            })
            .await;
        }
    }

    #[gpui_kit::test]
    fn scroll_memory_uses_pending_requests_and_the_rendered_top_row(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let root =
            std::env::temp_dir().join(format!("treadle-files-scroll-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let slot = Rc::new(RefCell::new(None));
        let captured = slot.clone();
        let window = cx.open_window(size(px(380.), px(300.)), |window, cx| {
            let browser = cx.new(|cx| Browser::new(window, cx));
            browser.update(cx, |browser, cx| {
                browser.root = root.clone();
                browser.cache.insert(
                    root.clone(),
                    (0..100)
                        .map(|index| Entry {
                            path: root.join(format!("file-{index:03}.rs")),
                            directory: false,
                        })
                        .collect(),
                );
                browser.rebuild(cx);
            });
            captured.replace(Some(browser.clone()));
            gpui_kit::base::Root::new(browser, window, cx)
        });
        let browser = slot.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            browser.update(cx, |browser, cx| {
                browser
                    .tree
                    .update(cx, |tree, _| tree.scroll_to_item(37, ScrollStrategy::Top));
                assert_eq!(browser.top_row(), 37);
                browser.remember();
            });
            assert_eq!(Memory::load(&root).scroll, 37);
            window.render_frame(cx);
            browser.update(cx, |browser, _| {
                assert!(browser.scroll.0.borrow().deferred_scroll_to_item.is_none());
                assert_eq!(browser.top_row(), 37);
                browser
                    .scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), px(-14. * ROW - 3.)));
            });
            window.render_frame(cx);
            browser.update(cx, |browser, _| {
                assert_eq!(browser.top_row(), 14);
                browser.remember();
            });
            assert_eq!(Memory::load(&root).scroll, 14);
            browser.update(cx, |browser, cx| {
                browser.restore_scroll = Some(17);
                browser.rebuild(cx);
            });
            window.render_frame(cx);
            assert_eq!(browser.read(cx).top_row(), 17);
        })
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    struct Host(Entity<Project>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn files_follow_focused_panes_and_restore_each_workspaces_expansion(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let root = std::env::temp_dir().join(format!("treadle-files-focus-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/src")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let window = cx
                .open_window(Default::default(), |window, cx| {
                    let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
                    cx.new(|_| Host(view))
                })
                .unwrap();
            window
                .update(cx, |host, window, cx| {
                    host.0.update(cx, |view, cx| {
                        let tasks: Vec<_> = ["a", "b"]
                            .into_iter()
                            .map(|id| TaskInfo {
                                id: id.into(),
                                worktree: Some(root.join(id).to_string_lossy().into_owned()),
                                ..Default::default()
                            })
                            .collect();
                        view.state = Some(super::super::test_support::state(vec![], tasks));
                        for id in ["a", "b"] {
                            view.tabs.entry(id.into()).or_default().add_file(
                                format!("file:{id}"),
                                "file".into(),
                                "file".into(),
                            );
                            view.panes.show(crate::panes::Tab {
                                workspace: id.into(),
                                id: format!("file:{id}"),
                            });
                        }
                        let tab = crate::panes::Tab {
                            workspace: "b".into(),
                            id: "file:b".into(),
                        };
                        view.panes.move_tab(&tab, 1, crate::panes::Zone::Right);
                        let right = view.panes.focused;
                        view.focus_pane(1, window, cx);
                        view.sync_files(window, cx);
                        assert_eq!(view.files_tree.read(cx).root, root.join("a"));
                        view.files_tree.update(cx, |tree, _| {
                            tree.memory.expanded.insert(root.join("a/src"));
                            tree.remember();
                        });
                        view.focus_pane(right, window, cx);
                        view.sync_files(window, cx);
                        assert_eq!(view.files_tree.read(cx).root, root.join("b"));
                        view.focus_pane(1, window, cx);
                        view.sync_files(window, cx);
                        assert!(
                            view.files_tree
                                .read(cx)
                                .memory
                                .expanded
                                .contains(&root.join("a/src"))
                        );
                    })
                })
                .unwrap();
        });
        std::fs::remove_dir_all(root).unwrap();
    }

    #[gpui_kit::test]
    fn sync_files_caches_settled_worktree_probe_across_frames(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        let root = std::env::temp_dir().join(format!(
            "treadle-files-probe-{}-{}",
            std::process::id(),
            crate::workspace_report::now_ms()
        ));
        let worktree = root.join("wt-settled");
        std::fs::create_dir_all(&worktree).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            let endpoint = Endpoint::parse("http://127.0.0.1:9").unwrap();
            crate::workbench::init(endpoint.clone(), cx);
            let window = cx
                .open_window(Default::default(), |window, cx| {
                    let view = cx.new(|cx| Project::new(endpoint, None, None, window, cx));
                    cx.new(|_| Host(view))
                })
                .unwrap();
            window
                .update(cx, |host, window, cx| {
                    host.0.update(cx, |view, cx| {
                        let mut state = super::super::test_support::state(
                            vec![],
                            vec![TaskInfo {
                                id: "settled".into(),
                                settled: true,
                                worktree: Some(worktree.to_string_lossy().into_owned()),
                                ..Default::default()
                            }],
                        );
                        state.repo = root.to_string_lossy().into_owned();
                        view.state = Some(state);
                        view.selected = "settled".into();

                        view.sync_files(window, cx);
                        assert!(!view.files_tree.read(cx).showing_main);
                        assert_eq!(view.files_tree.read(cx).root, worktree);

                        // Removing the directory within the probe TTL does not trigger a per-frame stat.
                        std::fs::remove_dir_all(&worktree).unwrap();
                        view.sync_files(window, cx);
                        assert!(!view.files_tree.read(cx).showing_main);

                        // Expiring the probe timestamp re-probes and switches to main.
                        view.files_tree.update(cx, |tree, _| {
                            tree.worktree_probe = Some((
                                worktree.clone(),
                                true,
                                Instant::now() - Duration::from_secs(5),
                            ));
                        });
                        view.sync_files(window, cx);
                        assert!(view.files_tree.read(cx).showing_main);
                        assert_eq!(view.files_tree.read(cx).root, root);
                    });
                })
                .unwrap();
        });
        let _ = std::fs::remove_dir_all(root);
    }
}
