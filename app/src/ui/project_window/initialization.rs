//! Shared initialization dialog for opening folders and upgrading attached folder projects.

use super::*;
use crate::folder_project::{self, Scan};
use gpui_cn::Dialog;
use gpui_kit::base::{Checkbox, CheckboxState};

pub(super) struct InitDialog {
    path: PathBuf,
    project: Option<u64>,
    scan: Option<Scan>,
    commit: bool,
    busy: bool,
    initialized: bool,
    error: Option<String>,
}
impl InitDialog {
    fn new(path: PathBuf, project: Option<u64>) -> Self {
        Self {
            path,
            project,
            scan: None,
            commit: true,
            busy: false,
            initialized: false,
            error: None,
        }
    }
    fn scanned(&mut self, scan: Scan) {
        self.commit = scan.commit_default();
        self.scan = Some(scan);
    }
    fn secondary(&self) -> Option<&'static str> {
        self.project.is_none().then_some(if self.initialized {
            "Open project"
        } else {
            "Open without git"
        })
    }
}

impl Attach {
    pub(super) fn begin_project_init(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self
            .projects
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.path.clone())
        {
            self.begin_init(path, Some(id), window, cx);
        }
    }

    pub(super) fn begin_init(
        &mut self,
        path: PathBuf,
        project: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.init_generation = self.init_generation.wrapping_add(1);
        let generation = self.init_generation;
        self.init_dialog = Some(InitDialog::new(path.clone(), project));
        let updates = crate::settings::background(move || folder_project::inspect(&path));
        cx.spawn(async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update(cx, |view, cx| {
                    if view.init_generation != generation {
                        return;
                    }
                    if let Some(dialog) = &mut view.init_dialog {
                        match result {
                            Ok(scan) => dialog.scanned(scan),
                            Err(error) => dialog.error = Some(error),
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        let _ = window;
        cx.notify();
    }

    fn cancel_init(&mut self, cx: &mut Context<Self>) {
        self.init_dialog = None;
        self.init_generation = self.init_generation.wrapping_add(1);
        cx.notify();
    }

    fn open_init_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.init_dialog.take() else {
            return;
        };
        self.init_generation = self.init_generation.wrapping_add(1);
        if let Some(id) = dialog.project {
            self.refresh_initialized(id, window, cx);
        } else {
            self.add_path(dialog.path, true, true, None, window, cx);
        }
        cx.notify();
    }

    fn initialize_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.init_dialog.as_mut() else {
            return;
        };
        if dialog.busy || dialog.scan.is_none() {
            return;
        }
        dialog.busy = true;
        dialog.error = None;
        let path = dialog.path.clone();
        let commit = dialog.commit;
        let generation = self.init_generation;
        let updates =
            crate::settings::background(move || Ok(folder_project::initialize(&path, commit)));
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(Ok(result)) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    if view.init_generation != generation {
                        return;
                    }
                    match result {
                        Ok(()) => view.open_init_folder(window, cx),
                        Err(error) => {
                            if let Some(dialog) = &mut view.init_dialog {
                                dialog.busy = false;
                                dialog.initialized |= error.initialized;
                                dialog.error = Some(error.message);
                            }
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn refresh_initialized(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(endpoint) = self
            .projects
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.view.read(cx).endpoint.clone())
        else {
            return;
        };
        let updates = crate::settings::background(move || {
            daemon::request_json::<State>(&endpoint, "GET", "/api/state", None)
        });
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = updates.recv().await {
                let _ = view.update_in(cx, |view, window, cx| {
                    if let Some(entry) = view.projects.iter().find(|entry| entry.id == id) {
                        match result {
                            Ok(state) => entry.view.update(cx, |project, cx| {
                                project.state = Some(state);
                                project.diff = None;
                                project.diff_generation = project.diff_generation.wrapping_add(1);
                                project.diff_error = None;
                                if let Some(selection) = &project.diff_selection {
                                    let _ = selection.send(project.selected.clone());
                                }
                                project.refresh(window, cx);
                                cx.notify();
                            }),
                            Err(error) => {
                                view.error = Some(error);
                                cx.notify();
                            }
                        }
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn init_popup(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = &self.init_dialog else {
            return div().into_any_element();
        };
        let checkbox_owner = cx.weak_entity();
        let owner = cx.weak_entity();
        let folder = dialog
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let title = if dialog.initialized {
            format!("{folder} was initialized")
        } else {
            format!("{folder} isn't a git repository")
        };
        let mut content = div().flex().flex_col().gap(px(SPACE_2)).min_w_0();
        if let Some(scan) = &dialog.scan {
            content = content
                .child(
                    Checkbox::new("initial-commit")
                        .checked(dialog.commit)
                        .disabled(dialog.busy)
                        .accessibility_label("Make a first commit with the current files")
                        .child("Make a first commit with the current files")
                        .on_change(move |state, _, _, cx| {
                            let _ = checkbox_owner.update(cx, |view, cx| {
                                if let Some(dialog) = &mut view.init_dialog {
                                    dialog.commit = state == CheckboxState::Checked;
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(
                    div()
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Up to {} files would be added. .treadle/ is excluded.",
                            scan.files
                        )),
                );
            if scan.large() {
                content=content.child(div().text_size(px(SMALL_TEXT)).text_color(rgb(AMBER)).child("This folder contains more than 1,000 files. Check what belongs in the first commit."));
            }
            if !scan.secrets.is_empty() {
                content = content.child(
                    div()
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(AMBER))
                        .whitespace_normal()
                        .child(format!(
                            "Possible secrets: {}. Review them before committing.",
                            scan.secrets.join(", ")
                        )),
                );
            }
        } else {
            content = content.child(div().text_color(rgb(MUTED)).child("Counting files…"));
        }
        let mut footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                Button::new("initialize-git")
                    .primary()
                    .label(if dialog.busy {
                        "Initializing…"
                    } else {
                        "Initialize git"
                    })
                    .accessibility_label("Initialize git repository")
                    .disabled(dialog.busy || dialog.scan.is_none())
                    .on_click(
                        cx.listener(|view, _, window, cx| view.initialize_folder(window, cx)),
                    ),
            );
        // Git's output is often longer than the tooltip, so it can be copied.
        footer = footer.children(dialog.error.clone().map(|error| {
            crate::ui::kit::ErrorMark::new("git-init-error", error).copy("copy-git-init-error")
        }));
        if let Some(label) = dialog.secondary() {
            footer = footer.child(
                Button::new("open-without-git")
                    .outline()
                    .label(label)
                    .accessibility_label(label)
                    .disabled(dialog.busy)
                    .on_click(cx.listener(|view, _, window, cx| view.open_init_folder(window, cx))),
            );
        }
        footer = footer.child(
            Button::new("cancel-initialize")
                .ghost()
                .label("Cancel")
                .accessibility_label("Cancel git initialization")
                .on_click(cx.listener(|view, _, _, cx| view.cancel_init(cx))),
        );
        Dialog::new("initialize-project")
            .open(true)
            .title(title)
            .description(
                "Workspaces need git. Agents can still work directly in this folder without it.",
            )
            .w(px(520.))
            .max_w_full()
            .child(content)
            .footer(footer)
            .on_open_change(move |open, _, cx| {
                if !open {
                    let _ = owner.update(cx, |view, cx| view.cancel_init(cx));
                }
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn opening_dialog_offers_folder_mode_and_secret_scan_unchecks_the_commit() {
        let mut open = InitDialog::new("/tmp/folder".into(), None);
        assert_eq!(open.secondary(), Some("Open without git"));
        open.scanned(Scan {
            files: 2,
            total: 2,
            secrets: vec![".env".into()],
        });
        assert!(!open.commit);
        open.initialized = true;
        open.error = Some("identity required".into());
        assert_eq!(open.secondary(), Some("Open project"));
        assert_eq!(open.error.as_deref(), Some("identity required"));
        let mut existing = InitDialog::new("/tmp/folder".into(), Some(1));
        existing.scanned(Scan::default());
        assert!(existing.commit);
        assert!(existing.secondary().is_none());
    }
}
