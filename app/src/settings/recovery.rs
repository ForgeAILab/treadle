use super::*;

/// The banner's own failures, so each ⚠ follows the button that failed.
/// Other config.json failures stay under `config-file`, after the page title.
const OPEN_FAILED: &str = "config-file-open";
const RESTORE_FAILED: &str = "config-file-restore";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Issue {
    scope: String,
    path: PathBuf,
    line: usize,
    message: String,
    can_restore: bool,
}

impl Settings {
    pub(super) fn config_banner(&self, cx: &mut Context<Self>) -> Div {
        let Some(layers) = &self.draft.layers else {
            return div();
        };
        let issue = layers.issues.first();
        let message = issue
            .map(|issue| {
                format!(
                    "config.json has an error on line {}: {}",
                    issue.line, issue.message
                )
            })
            .or_else(|| (!layers.errors.is_empty()).then(|| layers.errors.join("; ")));
        let (text, scope, path, action, label, available) = if let Some(message) = message {
            (
                message,
                issue
                    .map(|i| i.scope.clone())
                    .unwrap_or_else(|| "project".into()),
                issue
                    .map(|i| i.path.clone())
                    .unwrap_or_else(|| layers.project_path.clone()),
                "restore",
                "Restore working settings",
                issue.is_some_and(|i| i.can_restore),
            )
        } else {
            return div();
        };
        div().child(
            pages::page_status()
                .id("config-recovery-banner")
                .role(AccessibleRole::Group)
                .aria_label(text.clone())
                .child(
                    metadata(text)
                        .whitespace_normal()
                        .text_color(rgb(if action == "restore" { AMBER } else { MUTED })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(SPACE_2))
                        .child(
                            Button::new("open-broken-config")
                                .outline()
                                .label("Open config.json")
                                .h(px(ROW))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.row_errors.remove(OPEN_FAILED);
                                    if let Err(error) =
                                        std::process::Command::new("open").arg(&path).spawn()
                                    {
                                        view.row_errors
                                            .insert(OPEN_FAILED.into(), error.to_string());
                                    }
                                    cx.notify();
                                })),
                        )
                        .children(self.banner_error(OPEN_FAILED))
                        .child(
                            Button::new("recover-config")
                                .outline()
                                .label(label)
                                .h(px(ROW))
                                .disabled(!available || self.recovery_busy)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.recover_config(&scope, action, window, cx)
                                })),
                        )
                        .children(self.banner_error(RESTORE_FAILED)),
                ),
        )
    }

    /// The ⚠ after the banner button whose action failed.
    fn banner_error(&self, key: &str) -> Option<crate::ui::kit::ErrorMark> {
        self.row_errors
            .get(key)
            .map(|error| error_mark(format!("{key}-error"), error.clone()))
    }

    pub(super) fn recover_config(
        &mut self,
        scope: &str,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recovery_busy {
            return;
        }
        self.recovery_busy = true;
        self.row_errors.remove(RESTORE_FAILED);
        let endpoint = self.endpoint.clone();
        let generation = self.load_generation;
        let body = serde_json::json!({"scope":scope,"action":action});
        let result = background(move || {
            daemon::request_json::<Config>(&endpoint, "POST", "/api/config/recover", Some(body))
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = result.recv().await;
            let _ = cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    if generation != view.load_generation {
                        return;
                    }
                    view.recovery_busy = false;
                    match result {
                        Ok(Ok(config)) => {
                            view.writer.seed(&view.endpoint, config.global_config());
                            view.writer.seed(&view.endpoint, config.scoped(false));
                            view.baseline = Some(config.clone());
                            view.row_errors.remove(RESTORE_FAILED);
                            view.row_errors.remove(OPEN_FAILED);
                            view.sync_committed(
                                config.scoped(view.page.config_global(view.app_scope)),
                                "profile-external",
                                window,
                                cx,
                            );
                            view.row_notes.insert(
                                "config-file".into(),
                                "Backed up the broken file and restored the last good settings."
                                    .into(),
                            );
                        }
                        Ok(Err(error)) => {
                            view.row_errors.insert(RESTORE_FAILED.into(), error);
                        }
                        Err(_) => {
                            view.row_errors.insert(
                                RESTORE_FAILED.into(),
                                "Couldn't restore settings. Try again.".into(),
                            );
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn watch_config(
        &mut self,
        config: &Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.watch_generation == Some(self.load_generation) {
            return;
        }
        let Some(layers) = &config.layers else {
            return;
        };
        self.watch_generation = Some(self.load_generation);
        let paths = [layers.global_path.clone(), layers.project_path.clone()];
        let endpoint = self.endpoint.clone();
        let generation = self.load_generation;
        let (sender, receiver) = gpui_kit::base::async_util::unbounded();
        std::thread::spawn(move || {
            let read = || {
                paths
                    .iter()
                    .map(std::fs::read)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(Result::ok)
                    .collect::<Vec<_>>()
            };
            let mut previous = read();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let next = read();
                let result = (next != previous)
                    .then(|| {
                        daemon::request_json::<Config>(&endpoint, "GET", "/api/config/scopes", None)
                            .ok()
                    })
                    .flatten();
                previous = next;
                if sender.try_send(result).is_err() {
                    break;
                }
            }
        });
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(config) = receiver.recv().await {
                let active = cx
                    .update(|window, cx| {
                        view.update(cx, |view, cx| {
                            if generation != view.load_generation {
                                return false;
                            }
                            if let Some(config) = config {
                                view.writer.seed(&view.endpoint, config.global_config());
                                view.writer.seed(&view.endpoint, config.scoped(false));
                                let mut desired = view
                                    .writer
                                    .desired_scoped(
                                        &view.endpoint,
                                        view.page.config_global(view.app_scope),
                                    )
                                    .unwrap_or_else(|| {
                                        config.scoped(view.page.config_global(view.app_scope))
                                    });
                                desired.layers = config.layers;
                                view.baseline = Some(desired.clone());
                                view.sync_committed(desired, "profile-external", window, cx);
                            }
                            true
                        })
                    })
                    .and_then(std::convert::identity);
                if !matches!(active, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}
