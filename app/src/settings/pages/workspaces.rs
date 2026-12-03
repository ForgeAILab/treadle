use super::*;

impl Settings {
    fn worktree_folder_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let folder = self.worktree_folder();
        let path = folder
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        let write_error = self.row_error("worktree-folder");
        let error = self
            .folder_error
            .as_deref()
            .or(write_error.as_deref())
            .or_else(|| folder.as_ref().err().map(String::as_str));
        let warning = self.project_root.as_deref().and_then(|repo| {
            folder
                .as_ref()
                .ok()
                .and_then(|folder| worktree_folder_warning(repo, folder))
        });
        let busy = self.busy() || self.picking_folder || self.revealing_folder;
        div()
            .id("worktree-folder")
            .anchor_scroll(
                self.row_anchors
                    .get(&format!("{:?}/worktree-folder", self.page))
                    .cloned(),
            )
            .when(!self.row_matches("worktree-folder"), |row| row.hidden())
            .role(AccessibleRole::Group)
            .aria_label("Worktree folder")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(SPACE_1))
            .py(px(SETTINGS_ROW_PADDING))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .child(
                        row_text()
                            .id("worktree-folder-label")
                            .role(AccessibleRole::Label)
                            .aria_label("Worktree folder")
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_1))
                            .child("Worktree folder")
                            .children(self.label_extra(
                                "worktree-folder",
                                "Worktree folder",
                                error.map(str::to_owned),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(SPACE_1))
                            .child(
                                Button::new("change-worktree-folder")
                                    .outline()
                                    .label("Change…")
                                    .accessibility_label("Change worktree folder")
                                    .h(px(ROW))
                                    .disabled(busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.pick_worktree_folder(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("reset-worktree-folder")
                                    .outline()
                                    .label("Reset to default")
                                    .accessibility_label("Reset worktree folder to default")
                                    .h(px(ROW))
                                    .disabled(busy || self.draft.worktree_dir.is_none())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        let presented = view.presented.clone();
                                        let mut config = view.draft.clone();
                                        config.worktree_dir = None;
                                        view.install(config, window, cx);
                                        view.presented = presented;
                                        view.commit("worktree-folder", cx);
                                    })),
                            )
                            .child(
                                Button::new("reveal-worktree-folder")
                                    .outline()
                                    .label("Reveal in Finder")
                                    .accessibility_label("Reveal worktree folder in Finder")
                                    .h(px(ROW))
                                    .disabled(busy || folder.is_err())
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.reveal_worktree_folder(cx)
                                    })),
                            ),
                    ),
            )
            .child(
                row_text()
                    .id("worktree-folder-relative")
                    .role(AccessibleRole::Label)
                    .aria_label(
                        self.draft
                            .worktree_dir
                            .clone()
                            .unwrap_or_else(|| ".treadle/worktrees".into()),
                    )
                    .font_family("JetBrains Mono")
                    .child(
                        self.draft
                            .worktree_dir
                            .clone()
                            .unwrap_or_else(|| ".treadle/worktrees".into()),
                    ),
            )
            .child(
                div()
                    .id("worktree-folder-path")
                    .role(AccessibleRole::Label)
                    .aria_label(path.clone())
                    .font_family("JetBrains Mono")
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(MUTED))
                    .w_full()
                    .min_w_0()
                    .text_ellipsis()
                    .child(path),
            )
            .child(metadata("Existing tasks keep their folders."))
            .children(warning.map(|warning| {
                metadata(warning)
                    .id("worktree-folder-warning")
                    .text_color(rgb(AMBER))
            }))
    }

    /// One read-only line under Worktree folder; it shares that row's search entry.
    fn worktree_storage_row(&self) -> Option<impl IntoElement> {
        self.project_root.as_ref()?;
        let text = storage_text(&self.storage);
        Some(
            div()
                .id("worktree-storage")
                .when(!self.row_matches("worktree-folder"), |row| row.hidden())
                .role(AccessibleRole::Label)
                .aria_label(format!("Disk use: {text}"))
                .test_support()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(SPACE_2))
                .py(px(SETTINGS_ROW_PADDING))
                .child(row_text().child("Disk use"))
                .child(metadata(text)),
        )
    }

    pub(super) fn workspaces_page(&self, cx: &mut Context<Self>) -> Div {
        let command_error = self.row_error("worktree-setup");
        let requests = div()
            .child(self.section("REQUESTS"))
            .child(
                self.setting_row(
                    "requests-approve-plan",
                    "Approve coding plans before work starts",
                    "Applies to new work. Plans already pending still need a decision.",
                    gpui_cn::Switch::new(SharedString::from(format!(
                        "settings-plan-approval-{:?}-{}",
                        cx.entity_id(),
                        self.draft.global
                    )))
                    .checked(self.draft.requests.approve_plan)
                    .disabled(self.busy())
                    .accessibility_label("Approve coding plans before work starts")
                    .on_change(cx.listener(|view, checked, _, cx| {
                        view.draft.requests.approve_plan = *checked;
                        view.commit("requests-approve-plan", cx);
                        cx.notify();
                    })),
                ),
            )
            .child(metadata(plan_profile_overrides(&self.draft)))
            .child(self.section("COLLISIONS"))
            .child(self.setting_row(
                "collisions-mode",
                "Collision radar",
                "Show a trailing icon when changes cannot merge cleanly. Tell agent is available on the Overlap tab; detection never messages agents.",
                settings_select(
                    "collisions-mode",
                    &self.collision_mode,
                    "Show",
                    "Collision radar",
                    self.busy(),
                ),
            ))
            .child(
                self.setting_row(
                    "collisions-ignore",
                    "Ignored paths",
                    "One path pattern per line. Project patterns replace the all-projects list.",
                    div().w(px(SETTINGS_SELECT_WIDTH)).child(error_frame(
                        Textarea::new(&self.collision_ignore)
                            .id("collisions-ignore-input")
                            .text_size(px(UI_TEXT))
                            .accessibility_label("Ignored paths, one path pattern per line")
                            .disabled(self.busy()),
                        self.row_error("collisions-ignore").is_some(),
                    )),
                ),
            );
        if self.app_scope {
            return requests;
        }
        requests
            .child(self.section("STORAGE"))
            .child(self.worktree_folder_row(cx))
            .children(self.worktree_storage_row())
            .child(self.setting_row_labelled(
                "archive-limit",
                "Storage limit",
                "Oldest files are removed first; task records are kept.",
                number::field(
                    "archive-limit",
                    &self.archive_limit,
                    "Storage limit in MB",
                    self.busy(),
                ),
                Some(&self.archive_limit),
            ))
            .child(self.section("SETUP"))
            .child(self.setting_row_labelled(
                "workspace-run",
                "Run command",
                "Leave empty to hide Run.",
                div().w(px(SETTINGS_SELECT_WIDTH)).child(validated_input(
                    &self.run_command,
                    "Workspace run command",
                    self.row_error("workspace-run").as_deref(),
                    self.busy(),
                )),
                Some(&self.run_command),
            ))
            .child(self.setting_row_labelled(
                "worktree-setup",
                "Setup command",
                "Runs once in each new workspace.",
                div().w(px(SETTINGS_SELECT_WIDTH)).child(validated_input(
                    &self.setup_command,
                    "Workspace setup command",
                    command_error.as_deref(),
                    self.busy(),
                )),
                Some(&self.setup_command),
            ))
            .child(self.setting_row_labelled(
                "worktree-setup-timeout",
                "Setup timeout",
                "",
                number::field(
                    "worktree-setup-timeout",
                    &self.setup_timeout,
                    "Workspace setup timeout in seconds",
                    self.busy(),
                ),
                Some(&self.setup_timeout),
            ))
    }
}

fn plan_profile_overrides(config: &Config) -> String {
    let overrides: Vec<_> = config
        .profiles
        .iter()
        .filter_map(|(name, profile)| {
            if config.disabled_profiles.contains(name) {
                return None;
            }
            match profile
                .extra
                .get("approve_plan")
                .and_then(|value| value.as_str())
            {
                Some("on") => Some(format!("{name}: Always")),
                Some("off") => Some(format!("{name}: Never")),
                _ => None,
            }
        })
        .collect();
    if overrides.is_empty() {
        "All enabled profiles inherit this setting.".into()
    } else {
        format!("Profile overrides: {}", overrides.join(", "))
    }
}

impl Settings {
    pub(crate) fn commit_run(&mut self, cx: &mut Context<Self>) {
        let value = self.run_command.read(cx).value().to_string();
        if value.contains('\0') {
            self.row_errors.insert(
                "workspace-run".into(),
                "Remove null characters from the run command.".into(),
            );
        } else {
            self.draft.workspaces.run = (!value.trim().is_empty()).then_some(value);
            self.commit("workspace-run", cx);
        }
        cx.notify();
    }

    pub(crate) fn commit_setup(&mut self, cx: &mut Context<Self>) {
        let value = self.setup_command.read(cx).value().to_string();
        if value.contains('\0') {
            self.row_errors.insert(
                "worktree-setup".into(),
                "Remove null characters from the setup command.".into(),
            );
        } else {
            self.draft.worktree_setup = (!value.trim().is_empty()).then_some(value);
            self.commit("worktree-setup", cx);
        }
        cx.notify();
    }

    fn worktree_folder(&self) -> Result<PathBuf, String> {
        let repo = self
            .project_root
            .as_deref()
            .ok_or("Project folder unavailable")?;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        worktrees::root(repo, self.draft.worktree_dir.as_deref(), home.as_deref())
    }

    fn pick_worktree_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.picking_folder {
            return;
        }
        self.picking_folder = true;
        self.folder_error = None;
        let generation = self.load_generation;
        let global = self.draft.global;
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Worktree folder".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |view, cx| {
                view.picking_folder = false;
                if view.load_generation == generation && view.draft.global == global {
                    match result {
                        Ok(Ok(Some(paths))) => {
                            if let Some(path) = paths.into_iter().next() {
                                view.draft.worktree_dir = Some(path.to_string_lossy().into_owned());
                                view.commit("worktree-folder", cx);
                            }
                        }
                        Ok(Err(error)) => view.folder_error = Some(error.to_string()),
                        Err(error) => view.folder_error = Some(error.to_string()),
                        Ok(Ok(None)) => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reveal_worktree_folder(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.revealing_folder {
            return;
        }
        let path = match self.worktree_folder() {
            Ok(path) => path,
            Err(error) => {
                self.folder_error = Some(error);
                cx.notify();
                return;
            }
        };
        self.revealing_folder = true;
        self.folder_error = None;
        let generation = self.load_generation;
        let result = background(move || reveal_folder_target(&path).map(Path::to_path_buf));
        cx.spawn(async move |view, cx| {
            if let Ok(result) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.revealing_folder = false;
                    if view.load_generation == generation {
                        match result {
                            Ok(target) => cx.reveal_path(&target),
                            Err(error) => view.folder_error = Some(error),
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}

fn reveal_folder_target(path: &Path) -> Result<&Path, String> {
    path.ancestors()
        .find(|ancestor| ancestor.is_dir())
        .ok_or_else(|| "Worktree folder unavailable".into())
}

fn worktree_folder_warning(repo: &Path, folder: &Path) -> Option<&'static str> {
    fn normalized(path: &Path) -> PathBuf {
        let mut path_buf = PathBuf::new();
        for component in path.components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    path_buf.pop();
                }
                _ => path_buf.push(component),
            }
        }
        path_buf
    }
    let repo = normalized(repo);
    let folder = normalized(folder);
    (folder.starts_with(&repo) && !folder.starts_with(repo.join(".treadle"))).then_some(
        "Worktrees here can appear in Git changes and spec scans. Use .treadle/ to keep them hidden.",
    )
}

/// Settings › Workspaces › Storage: the measured worktrees and the free space
/// on their volume, read with the project folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Storage {
    pub worktrees: usize,
    pub bytes: u64,
    pub free: Option<u64>,
}

impl Storage {
    pub(crate) fn measure(free: Option<u64>, sizes: impl IntoIterator<Item = Option<u64>>) -> Self {
        let mut storage = Self {
            free,
            ..Default::default()
        };
        for bytes in sizes.into_iter().flatten() {
            storage.worktrees += 1;
            storage.bytes += bytes;
        }
        storage
    }
}

/// "N worktrees · about X GB · Y GB free"; sizes are estimates.
fn storage_text(storage: &Storage) -> String {
    let size = crate::workspace_report::disk_size;
    let mut parts = vec![match storage.worktrees {
        0 => "No measured worktrees".to_owned(),
        1 => format!("1 worktree · about {}", size(storage.bytes)),
        count => format!("{count} worktrees · about {}", size(storage.bytes)),
    }];
    parts.extend(storage.free.map(|free| format!("{} free", size(free))));
    parts.join(" · ")
}

pub(crate) fn parse_setup_timeout(text: &str) -> Result<u64, &'static str> {
    text.trim()
        .parse::<u64>()
        .ok()
        .filter(|value| *value > 0)
        .ok_or("Enter a whole number of seconds, 1 or more.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn archive_limit_reset_restores_the_default_and_has_a_scoped_path() {
        let mut config = super::Config::default();
        config.archive.limit_mb = 64;
        assert!(config.modified("archive-limit"));
        assert!(config.reset("archive-limit"));
        assert_eq!(config.archive.limit_mb, 1024);
        assert_eq!(
            super::Config::row_path("archive-limit").unwrap(),
            ["archive", "limit_mb"]
        );
        assert_eq!(
            super::number::commit("0", super::number::spec("archive-limit")).0,
            1
        );
    }
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn storage_row_counts_measured_worktrees_with_their_total_and_free_space() {
        let gb = 1_000_000_000;
        let storage = super::Storage::measure(
            Some(120 * gb),
            [Some(19 * gb), None, Some(20 * gb), Some(18 * gb)],
        );
        assert_eq!(
            storage,
            super::Storage {
                worktrees: 3,
                bytes: 57 * gb,
                free: Some(120 * gb)
            }
        );
        for (storage, text) in [
            (storage, "3 worktrees · about 57 GB · 120 GB free"),
            (
                super::Storage::measure(Some(120 * gb), [Some(19 * gb)]),
                "1 worktree · about 19 GB · 120 GB free",
            ),
            (
                super::Storage::measure(Some(120 * gb), [None]),
                "No measured worktrees · 120 GB free",
            ),
            (
                super::Storage::measure(None, [Some(2 * gb), Some(2_200_000_000)]),
                "2 worktrees · about 4.2 GB",
            ),
        ] {
            assert_eq!(super::storage_text(&storage), text);
        }
    }

    #[test]
    fn plan_approval_names_only_enabled_profile_overrides() {
        let config: Config = serde_json::from_value(serde_json::json!({
            "profiles": {
                "codex": {"agent":"codex", "approve_plan":"on"},
                "claude": {"agent":"claude", "approve_plan":"off"},
                "inherit": {"agent":"codex", "approve_plan":"inherit"},
                "disabled": {"agent":"codex", "approve_plan":"on"}
            }, "disabled_profiles":["disabled"]
        }))
        .unwrap();
        assert_eq!(
            super::plan_profile_overrides(&config),
            "Profile overrides: claude: Never, codex: Always"
        );
        assert_eq!(
            super::plan_profile_overrides(&Config::default()),
            "All enabled profiles inherit this setting."
        );
    }

    #[test]
    fn project_workspace_defaults_and_setup_resets_match_the_daemon() {
        let mut config: super::Config = serde_json::from_value(serde_json::json!({
            "worktree_setup": "npm ci", "worktree_setup_timeout": 120, "future": "retained"
        }))
        .unwrap();
        assert!(config.worktree_dir.is_none());
        assert!(config.modified("worktree-setup"));
        config.reset("worktree-setup");
        assert!(config.worktree_setup.is_none());
        assert_eq!(config.worktree_setup_timeout, 120);
        config.reset("worktree-setup-timeout");
        assert_eq!(config.worktree_setup_timeout, 600);
        assert_eq!(config.extra["future"], "retained");
        for invalid in ["0", "-1", "1.5", "", "18446744073709551616"] {
            assert!(super::parse_setup_timeout(invalid).is_err());
        }
        assert_eq!(super::parse_setup_timeout(" 30 ").unwrap(), 30);
    }

    #[test]
    fn worktree_folder_edits_and_reset_preserve_unrelated_config() {
        let original = serde_json::json!({
            "future_setting": {"enabled": true}
        });
        let mut config: Config = serde_json::from_value(original.clone()).unwrap();
        let repo = std::path::Path::new("/fixture/repo");
        let home = Some(std::path::Path::new("/fixture/home"));
        assert!(config.worktree_dir.is_none());
        for (folder, expected) in [
            (Some("/other/tasks"), "/other/tasks"),
            (Some("~/tasks"), "/fixture/home/tasks"),
            (Some(".treadle/custom"), "/fixture/repo/.treadle/custom"),
            (None, "/fixture/repo/.treadle/worktrees"),
        ] {
            config.worktree_dir = folder.map(str::to_owned);
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["future_setting"], original["future_setting"]);
            if folder.is_none() {
                assert!(saved.get("worktree_dir").is_none());
            }
            config = serde_json::from_value(saved).unwrap();
            assert_eq!(
                super::worktrees::root(repo, config.worktree_dir.as_deref(), home).unwrap(),
                std::path::Path::new(expected)
            );
        }
    }

    #[test]
    fn reveal_uses_the_folder_or_its_existing_parent_without_creating_it() {
        let dir = std::env::temp_dir().join(format!(
            "treadle-folder-reveal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let missing = dir.join(".treadle/worktrees");
        assert_eq!(super::reveal_folder_target(&dir).unwrap(), dir);
        assert_eq!(super::reveal_folder_target(&missing).unwrap(), dir);
        assert!(!missing.exists());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn worktree_folder_warning_covers_visible_nested_paths_and_normalizes_parent_segments() {
        let repo = std::path::Path::new("/fixture/repo");
        for (folder, warn) in [
            ("/fixture/repo/tasks", true),
            ("/fixture/repo", true),
            ("/fixture/repo/.treadle-other/tasks", true),
            ("/fixture/repo/.treadle/../tasks", true),
            ("/fixture/repo/.treadle", false),
            ("/fixture/repo/.treadle/worktrees", false),
            ("/fixture/repo/tasks/../.treadle/worktrees", false),
            ("/fixture/repo/../other/tasks", false),
            ("/fixture/repo-other/tasks", false),
        ] {
            let warning = super::worktree_folder_warning(repo, std::path::Path::new(folder));
            assert_eq!(warning.is_some(), warn, "{folder}");
            if let Some(warning) = warning {
                assert!(warning.contains("Git changes") && warning.contains("spec scans"));
            }
        }
    }
}
