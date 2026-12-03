//! Request and empty workspace creation.

use crate::theme::*;
use gpui_cn::{
    Button, Input, InputEvent, InputState, SelectItem, SelectState, Textarea, TextareaState,
};
use gpui_kit::{
    base::{Disableable as _, Selectable as _},
    prelude::FluentBuilder as _,
    *,
};

#[derive(Debug)]
pub enum FormEvent {
    Create {
        name: String,
        branch: Option<String>,
        prompt: String,
        profile: Option<String>,
        approve_plan: bool,
    },
    Cancel,
}

pub struct WorkspaceForm {
    folder_project: bool,
    name: Entity<InputState>,
    branch: Entity<InputState>,
    slug: BranchName,
    pending: bool,
    error: Option<String>,
    /// What the error's ⚠ follows.
    error_at: FormPart,
    request_mode: bool,
    request: Entity<TextareaState>,
    name_edited: bool,
    derived_name: String,
    profile: Entity<SelectState<String>>,
    review: String,
    loading: bool,
    plan_approval: Entity<SelectState<String>>,
    config: crate::settings::Config,
    /// The muted free-space line above Start, from the project's last state.
    space: Option<String>,
}
impl EventEmitter<FormEvent> for WorkspaceForm {}

#[derive(Default)]
struct BranchName {
    value: String,
    edited: bool,
}
impl BranchName {
    fn follow(&mut self, title: &str) {
        if !self.edited {
            self.value = if title.trim().is_empty() {
                String::new()
            } else {
                crate::task_name::request_slug(title)
            };
        }
    }
    fn edit(&mut self, value: &str) {
        if value != self.value {
            self.edited = true;
            self.value = value.into();
        }
    }
}

fn creation(name: &str, branch: &str) -> Result<FormEvent, String> {
    let name = name.trim();
    if name.is_empty() {
        Err("Enter a workspace name".into())
    } else {
        if !branch.is_empty() {
            crate::task_name::validate(branch)?;
        }
        Ok(FormEvent::Create {
            name: name.to_string(),
            branch: (!branch.is_empty()).then(|| branch.to_string()),
            prompt: String::new(),
            profile: None,
            approve_plan: false,
        })
    }
}

impl WorkspaceForm {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Workspace name"));
        let branch = cx.new(|cx| InputState::new(window, cx).placeholder("Use task number"));
        let request = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder("Describe what you want done")
        });
        let profile = cx.new(|cx| SelectState::new(Vec::<SelectItem<String>>::new(), cx));
        let plan_approval = cx.new(|cx| {
            let mut state = SelectState::new(
                vec![
                    SelectItem::new("inherit".to_string(), "Project default"),
                    SelectItem::new("on".to_string(), "Always"),
                    SelectItem::new("off".to_string(), "Never"),
                ],
                cx,
            );
            state.set_selected(Some("inherit".into()), cx);
            state
        });
        cx.subscribe_in(&request, window, |form, request, _, window, cx| {
            if !form.name_edited {
                let name = request_name(&request.read(cx).value());
                form.derived_name = name.clone();
                form.name
                    .update(cx, |input, cx| input.set_value(name, window, cx));
                form.slug.follow(&form.derived_name);
                let branch = form.slug.value.clone();
                form.branch
                    .update(cx, |input, cx| input.set_value(branch, window, cx));
            }
            form.error = None;
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&name, window, |form, name, event, window, cx| match event {
            InputEvent::PressEnter { .. } => form.submit(cx),
            InputEvent::Change => {
                if name.read(cx).value().as_ref() != form.derived_name {
                    form.name_edited = true;
                }
                form.slug.follow(&name.read(cx).value());
                let value = form.slug.value.clone();
                form.branch
                    .update(cx, |input, cx| input.set_value(value, window, cx));
                form.error = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&branch, |form, branch, event, cx| match event {
            InputEvent::PressEnter { .. } => form.submit(cx),
            InputEvent::Change => {
                form.slug.edit(&branch.read(cx).value());
                form.error = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        Self {
            folder_project: false,
            name,
            branch,
            slug: BranchName::default(),
            error_at: FormPart::Submit,
            pending: false,
            error: None,
            request_mode: true,
            request,
            name_edited: false,
            derived_name: String::new(),
            profile,
            review: "Loading settings…".into(),
            loading: true,
            plan_approval,
            config: Default::default(),
            space: None,
        }
    }
    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.slug = BranchName::default();
        self.name_edited = false;
        self.derived_name.clear();
        self.request_mode = true;
        self.loading = true;
        self.plan_approval.update(cx, |state, cx| {
            state.set_selected(Some("inherit".into()), cx)
        });
        self.request
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.name
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.branch
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.pending = false;
        self.error = None;
        cx.notify();
    }
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.request_mode {
            self.request.read(cx).focus_handle(cx)
        } else {
            self.name.read(cx).focus_handle(cx)
        }
    }
    pub fn set_folder_project(&mut self, folder: bool, cx: &mut Context<Self>) {
        self.folder_project = folder;
        cx.notify();
    }
    /// Reads free space and this project's measured worktrees from its state.
    pub fn set_space(&mut self, state: Option<&crate::daemon::State>, cx: &mut Context<Self>) {
        self.space = state.and_then(|state| {
            let measured: Vec<u64> = state
                .tasks
                .iter()
                .filter_map(|task| task.worktree_bytes)
                .collect();
            space_warning(state.disk_free_bytes, &measured)
        });
        cx.notify();
    }

    fn location_label(&self) -> &'static str {
        if self.folder_project {
            "Folder name (optional)"
        } else {
            "Branch (optional)"
        }
    }

    fn location_preview(&self) -> String {
        let name = if self.slug.value.is_empty() {
            "tN (assigned on create)"
        } else {
            &self.slug.value
        };
        if self.folder_project {
            format!(".treadle/worktrees/{name}")
        } else {
            format!("treadle/{name}")
        }
    }

    pub fn failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.pending = false;
        self.error = Some(error);
        self.error_at = FormPart::Submit;
        cx.notify();
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        if self.request_mode
            && (self.loading
                || self.request.read(cx).value().trim().is_empty()
                || self.profile.read(cx).selected_value().is_none())
        {
            self.error = Some("Enter a request and choose an agent or profile".into());
            self.error_at = FormPart::Submit;
            cx.notify();
            return;
        }
        match creation(&self.name.read(cx).value(), &self.branch.read(cx).value()) {
            Ok(FormEvent::Create { name, branch, .. }) => {
                self.pending = true;
                self.error = None;
                cx.emit(FormEvent::Create {
                    name,
                    branch,
                    prompt: if self.request_mode {
                        self.request.read(cx).value().to_string()
                    } else {
                        String::new()
                    },
                    profile: self
                        .request_mode
                        .then(|| self.profile.read(cx).selected_value().cloned())
                        .flatten(),
                    approve_plan: self.request_mode
                        && match self
                            .plan_approval
                            .read(cx)
                            .selected_value()
                            .map(String::as_str)
                        {
                            Some("on") => true,
                            Some("off") => false,
                            _ => crate::settings::plan_default(
                                &self.config,
                                self.profile
                                    .read(cx)
                                    .selected_value()
                                    .and_then(|value| value.strip_prefix("profile:")),
                            ),
                        },
                });
            }
            Ok(FormEvent::Cancel) => unreachable!(),
            Err(error) => {
                self.error = Some(error);
                self.error_at = if self.name.read(cx).value().trim().is_empty() {
                    FormPart::Name
                } else {
                    FormPart::Location
                };
            }
        }
        cx.notify();
    }

    pub fn configure(
        &mut self,
        profiles: Vec<crate::settings::NativeProfile>,
        agents: Vec<crate::daemon::AgentChoice>,
        config: crate::settings::Config,
        last: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let profiles: Vec<_> = profiles
            .into_iter()
            .filter(|p| {
                p.enabled
                    && p.agent != "shell"
                    && agents
                        .iter()
                        .any(|agent| agent.installed && agent.name == p.agent)
            })
            .collect();
        let installed: Vec<_> = agents
            .into_iter()
            .filter(|agent| agent.installed && agent.name != "shell")
            .collect();
        let selected = last
            .as_deref()
            .and_then(|value| value.strip_prefix("agent:"))
            .filter(|name| installed.iter().any(|agent| agent.name == *name))
            .map(|name| format!("agent:{name}"))
            .or_else(|| {
                preferred_profile(
                    &profiles,
                    last.as_deref()
                        .map(|value| value.strip_prefix("profile:").unwrap_or(value)),
                )
                .map(|name| format!("profile:{name}"))
            })
            .or_else(|| {
                installed
                    .first()
                    .map(|agent| format!("agent:{}", agent.name))
            });
        self.config = config.clone();
        self.profile.update(cx, |state, cx| {
            state.set_entries(
                installed
                    .into_iter()
                    .map(|agent| SelectItem::new(format!("agent:{}", agent.name), agent.label))
                    .chain(profiles.into_iter().map(|p| {
                        SelectItem::new(
                            format!("profile:{}", p.name),
                            format!("{} · {}", p.name, p.about),
                        )
                    }))
                    .collect::<Vec<_>>(),
                cx,
            );
            state.set_selected(selected, cx);
        });
        self.review = if config.review.enabled {
            format!(
                "Review: on ({}){}",
                config.review.profile.as_deref().unwrap_or("default"),
                if config.review.hibernate_on_pass {
                    " · hibernates after pass"
                } else {
                    ""
                }
            )
        } else {
            "Review: off".into()
        };
        self.loading = false;
        cx.notify();
    }
}

/// The muted line above Start: shown only when free space on the worktree
/// volume is below twice the median measured worktree of this project.
/// The size it names is that median: about what one more workspace will take.
pub fn space_warning(free: Option<u64>, measured: &[u64]) -> Option<String> {
    let free = free?;
    let mut sizes = measured.to_vec();
    sizes.sort_unstable();
    let middle = sizes.len() / 2;
    let median = match sizes.len() {
        0 => return None,
        count if count % 2 == 1 => sizes[middle],
        _ => sizes[middle - 1].midpoint(sizes[middle]),
    };
    let size = crate::workspace_report::disk_size;
    (u128::from(free) < 2 * u128::from(median)).then(|| {
        format!(
            "{} free · workspaces here use about {}",
            size(free),
            size(median)
        )
    })
}

fn request_name(request: &str) -> String {
    request
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(60)
        .collect()
}

fn preferred_profile(
    profiles: &[crate::settings::NativeProfile],
    last: Option<&str>,
) -> Option<String> {
    last.and_then(|last| profiles.iter().find(|p| p.name == last))
        .or_else(|| profiles.iter().find(|p| p.name == "codex"))
        .or_else(|| profiles.first())
        .map(|p| p.name.clone())
}

impl Render for WorkspaceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A typed branch that isn't valid shows by its label before submit.
        let error = self
            .error
            .clone()
            .map(|error| (error, self.error_at))
            .or_else(|| {
                (!self.slug.value.is_empty())
                    .then(|| crate::task_name::validate(&self.slug.value).err())
                    .flatten()
                    .map(|error| (error, FormPart::Location))
            });
        div()
            .id(SharedString::from(format!(
                "workspace-form-{:?}",
                cx.entity_id()
            )))
            .w(px(360.))
            .p(px(SPACE_2))
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .text_size(px(SMALL_TEXT))
            .capture_key_down(cx.listener(|form, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" if !form.request_mode => {
                        form.submit(cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        cx.emit(FormEvent::Cancel);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(div().child("New workspace"))
            .child(div().flex().gap(px(SPACE_1)).children(
                [(true, "Request"), (false, "Empty")].map(|(mode, label)| {
                    Button::new(SharedString::from(format!(
                        "workspace-mode-{:?}-{mode}",
                        cx.entity_id()
                    )))
                    .ghost()
                    .label(label)
                    .selected(self.request_mode == mode)
                    .disabled(self.pending)
                    .on_click(cx.listener(move |form, _, window, cx| {
                        form.request_mode = mode;
                        form.focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))
                }),
            ))
            .when(self.request_mode, |view| {
                view.child(
                    Textarea::new(&self.request)
                        .min_h(px(80.))
                        .accessibility_label("Request")
                        .disabled(self.pending),
                )
            })
            .child(self.label("Workspace name", FormPart::Name, &error))
            .child(
                div().key_context("WorkspaceName").child(
                    Input::new(&self.name)
                        .accessibility_label("Workspace name")
                        .disabled(self.pending),
                ),
            )
            .child(self.label(self.location_label(), FormPart::Location, &error))
            .child(
                div().key_context("WorkspaceName").child(
                    Input::new(&self.branch)
                        .accessibility_label(self.location_label())
                        .disabled(self.pending),
                ),
            )
            .child(
                div()
                    .font_family("JetBrains Mono")
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(MUTED))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.location_preview()),
            )
            .children(self.request_mode.then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2))
                    .child(crate::picker::Select::new(
                        "request-profile",
                        &self.profile,
                        "Choose agent or profile",
                        "Agent or profile",
                        self.pending || self.loading,
                    ))
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .whitespace_normal()
                            .child(self.review.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child("Plan approval:")
                            .child(crate::picker::Select::new(
                                SharedString::from(format!(
                                    "request-plan-approval-{:?}",
                                    cx.entity_id()
                                )),
                                &self.plan_approval,
                                "Project default",
                                "Plan approval",
                                self.pending || self.loading,
                            )),
                    )
            }))
            .children(self.space.clone().map(|space| {
                div()
                    .id("workspace-form-space")
                    .role(Role::Label)
                    .aria_label(space.clone())
                    .test_support()
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(space)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(SPACE_2))
                    .child(
                        Button::new(SharedString::from(format!(
                            "cancel-workspace-{:?}",
                            cx.entity_id()
                        )))
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "create-workspace-{:?}",
                            cx.entity_id()
                        )))
                        .when(self.request_mode, |button| button.primary())
                        .label(if self.pending {
                            if self.request_mode {
                                "Starting…"
                            } else {
                                "Creating…"
                            }
                        } else if self.request_mode {
                            "Start"
                        } else {
                            "Create"
                        })
                        .disabled(self.pending || (self.request_mode && self.loading))
                        .on_click(cx.listener(|form, _, _, cx| form.submit(cx))),
                    )
                    .children(Self::error_mark(FormPart::Submit, &error)),
            )
    }
}

/// The part of the form an error's ⚠ follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormPart {
    Name,
    Location,
    Submit,
}

impl WorkspaceForm {
    fn error_mark(
        part: FormPart,
        error: &Option<(String, FormPart)>,
    ) -> Option<crate::ui::kit::ErrorMark> {
        error
            .as_ref()
            .filter(|(_, at)| *at == part)
            .map(|(error, _)| crate::ui::kit::ErrorMark::new("workspace-form-error", error.clone()))
    }

    /// A field's muted label, with the ⚠ when the error belongs to it.
    fn label(
        &self,
        text: impl Into<SharedString>,
        part: FormPart,
        error: &Option<(String, FormPart)>,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .text_color(rgb(MUTED))
            .child(text.into())
            .children(Self::error_mark(part, error))
    }
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([name_space_binding()]);
}
fn name_space_binding() -> KeyBinding {
    KeyBinding::new("space", NoAction, Some("WorkspaceName"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::actions::{Cancel, Confirm};
    #[test]
    fn space_line_shows_only_below_twice_the_median_measured_worktree() {
        let gb = 1_000_000_000;
        let measured = [19 * gb, 25 * gb, 20 * gb];
        assert_eq!(
            space_warning(Some(30 * gb), &measured).as_deref(),
            Some("30 GB free · workspaces here use about 20 GB")
        );
        assert_eq!(space_warning(Some(40 * gb), &measured), None, "at twice");
        assert_eq!(space_warning(Some(120 * gb), &measured), None, "above");
        assert_eq!(space_warning(Some(gb), &[]), None, "nothing measured");
        assert_eq!(space_warning(None, &measured), None, "free unknown");
        assert_eq!(
            space_warning(Some(29 * gb), &[10 * gb, 20 * gb]).as_deref(),
            Some("29 GB free · workspaces here use about 15 GB")
        );
    }

    #[test]
    fn request_defaults_follow_first_line_and_enabled_profile_order() {
        assert_eq!(request_name("  Fix login\nKeep assertions"), "Fix login");
        assert_eq!(request_name(&"界".repeat(80)).chars().count(), 60);
        let profiles = ["claude", "codex"].map(|name| serde_json::from_value(serde_json::json!({"name":name,"source":"project","agent":name,"approval":"ask","about":""})).unwrap());
        assert_eq!(preferred_profile(&profiles, None).as_deref(), Some("codex"));
        assert_eq!(
            preferred_profile(&profiles, Some("claude")).as_deref(),
            Some("claude")
        );
        assert_eq!(
            preferred_profile(&profiles[..1], Some("missing")).as_deref(),
            Some("claude")
        );
    }
    #[test]
    fn space_in_name_is_text_while_enter_and_escape_keep_their_actions() {
        let mut keys = Keymap::default();
        keys.add_bindings([
            KeyBinding::new("space", Confirm { secondary: false }, Some("Popover")),
            KeyBinding::new("enter", Confirm { secondary: false }, Some("Popover")),
            KeyBinding::new("escape", Cancel, Some("Popover")),
            name_space_binding(),
        ]);
        let contexts = ["Popover", "WorkspaceName", "Input"]
            .map(|context| KeyContext::parse(context).unwrap());
        let (matches, pending) =
            keys.bindings_for_input(&[Keystroke::parse("space").unwrap()], &contexts);
        assert!(matches.is_empty());
        assert!(!pending);
        for key in ["enter", "escape"] {
            assert_eq!(
                keys.bindings_for_input(&[Keystroke::parse(key).unwrap()], &contexts)
                    .0
                    .len(),
                1
            );
        }
        assert_eq!(
            keys.bindings_for_input(&[Keystroke::parse("space").unwrap()], &contexts[..1])
                .0
                .len(),
            1
        );
    }

    #[test]
    fn creation_requires_only_a_nonblank_name_and_preserves_its_text() {
        assert!(creation(" \n\t", "").is_err());
        assert!(
            matches!(creation("  Render tests 日本語  ", ""), Ok(FormEvent::Create { name, branch: None, .. }) if name == "Render tests 日本語")
        );
    }

    #[test]
    fn branch_derives_follows_edits_clears_and_validates() {
        let mut branch = BranchName::default();
        branch.follow("Fix login bug");
        assert_eq!(branch.value, "fix-login-bug");
        branch.edit("fix-login-bug"); // Programmatic input notifications keep following.
        branch.follow("Fix settings bug");
        assert_eq!(branch.value, "fix-settings-bug");
        branch.edit("settings-zed");
        branch.follow("Another title");
        assert_eq!(branch.value, "settings-zed");
        assert!(
            matches!(creation("Settings", &branch.value), Ok(FormEvent::Create { branch: Some(name), .. }) if name == "settings-zed")
        );
        branch.edit("");
        branch.follow("Another title again");
        assert_eq!(branch.value, "");
        assert!(matches!(
            creation("Settings", ""),
            Ok(FormEvent::Create { branch: None, .. })
        ));
        for invalid in ["Bad Branch", "a--b", "1abc", "ab-"] {
            assert!(creation("Settings", invalid).unwrap_err().contains("try `"));
        }
    }

    #[gpui_kit::test]
    fn input_notifications_preserve_automatic_and_manual_branch_choices(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            cx.open_window(Default::default(), |window, cx| {
                cx.new(|cx| WorkspaceForm::new(window, cx))
            })
            .unwrap()
        });
        for (title, expected) in [
            ("Fix login bug", "fix-login-bug"),
            ("Fix settings bug", "fix-settings-bug"),
        ] {
            window
                .update(cx, |form, window, cx| {
                    form.name.update(cx, |input, cx| {
                        input.set_value(title, window, cx);
                        cx.emit(InputEvent::Change);
                    });
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |form, _, cx| {
                    assert_eq!(form.branch.read(cx).value(), expected)
                })
                .unwrap();
        }
        for choice in ["settings-zed", ""] {
            window
                .update(cx, |form, window, cx| {
                    form.branch.update(cx, |input, cx| {
                        input.set_value(choice, window, cx);
                        cx.emit(InputEvent::Change);
                    });
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |form, window, cx| {
                    form.name.update(cx, |input, cx| {
                        input.set_value("New title", window, cx);
                        cx.emit(InputEvent::Change);
                    });
                })
                .unwrap();
            cx.run_until_parked();
            window
                .update(cx, |form, _, cx| {
                    assert_eq!(form.branch.read(cx).value(), choice)
                })
                .unwrap();
        }
        window
            .update(cx, |form, window, cx| form.reset(window, cx))
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |form, window, cx| {
                form.name.update(cx, |input, cx| {
                    input.set_value("Another workspace", window, cx);
                    cx.emit(InputEvent::Change);
                });
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |form, _, cx| {
                assert_eq!(form.branch.read(cx).value(), "another-workspace")
            })
            .unwrap();
    }
    #[gpui_kit::test]
    fn the_space_line_sits_above_start_and_start_still_creates(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            cx.open_window(Default::default(), |window, cx| {
                cx.new(|cx| WorkspaceForm::new(window, cx))
            })
            .unwrap()
        });
        let gb = 1_000_000_000;
        let mut state: crate::daemon::State =
            serde_json::from_str(include_str!("../tests/data/state-multiagent.json")).unwrap();
        state.disk_free_bytes = Some(30 * gb);
        for (task, bytes) in state.tasks.iter_mut().zip([19 * gb, 25 * gb, 20 * gb]) {
            task.worktree_bytes = Some(bytes);
        }
        let created = std::rc::Rc::new(std::cell::Cell::new(false));
        let output = created.clone();
        window
            .update(cx, |form, window, cx| {
                let entity = cx.entity();
                cx.subscribe(&entity, move |_, _, event, _| {
                    if matches!(event, FormEvent::Create { .. }) {
                        output.set(true);
                    }
                })
                .detach();
                form.set_space(Some(&state), cx);
                form.request_mode = false;
                form.name
                    .update(cx, |input, cx| input.set_value("Login fix", window, cx));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("workspace-form-space").label(),
                Some("30 GB free · workspaces here use about 20 GB")
            );
        })
        .unwrap();
        window.update(cx, |form, _, cx| form.submit(cx)).unwrap();
        cx.run_until_parked();
        assert!(created.get(), "the line never blocks Start");
        state.disk_free_bytes = Some(120 * gb);
        window
            .update(cx, |form, _, cx| form.set_space(Some(&state), cx))
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("workspace-form-space").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn plan_approval_picker_submits_default_always_and_never(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_cn::init(cx);
            cx.open_window(Default::default(), |window, cx| {
                cx.new(|cx| WorkspaceForm::new(window, cx))
            })
            .unwrap()
        });
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let output = observed.clone();
        window.update(cx, |form, window, cx| {
            let entity = cx.entity();
            cx.subscribe(&entity, move |_, _, event, _| {
                if let FormEvent::Create { approve_plan, .. } = event { output.borrow_mut().push(*approve_plan); }
            }).detach();
            let config: crate::settings::Config = serde_json::from_value(serde_json::json!({
                "requests":{"approve_plan":true},
                "profiles":{"coding":{"agent":"codex","approve_plan":"off"}}
            })).unwrap();
            let profiles = vec![serde_json::from_value(serde_json::json!({"name":"coding","agent":"codex","source":"project","approval":"ask","about":"Coding"})).unwrap()];
            form.configure(profiles, crate::ui::test_support::agents(), config, Some("profile:coding".into()), cx);
            form.name.update(cx, |input, cx| input.set_value("Login fix", window, cx));
            form.request.update(cx, |input, cx| input.set_value("Fix login", window, cx));
        }).unwrap();
        for value in ["inherit", "on", "off"] {
            window
                .update(cx, |form, _, cx| {
                    form.pending = false;
                    form.plan_approval
                        .update(cx, |state, cx| state.set_selected(Some(value.into()), cx));
                    form.submit(cx);
                })
                .unwrap();
            cx.run_until_parked();
        }
        assert_eq!(*observed.borrow(), [false, true, false]);
    }

    #[gpui_kit::test]
    fn request_picker_offers_installed_agents_and_profiles_without_name_collisions(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.update(|cx| cx.open_window(Default::default(), |window, cx| cx.new(|cx| {
            let mut form = WorkspaceForm::new(window, cx);
            let mut agents = crate::ui::test_support::agents();
            agents.iter_mut().find(|agent| agent.name == "smith").unwrap().installed = false;
            let profiles = ["grok", "smith"].map(|name| serde_json::from_value(serde_json::json!({"name":name,"agent":name,"source":"project","approval":"ask","about":"profile"})).unwrap()).to_vec();
            form.configure(profiles, agents, crate::settings::Config::default(), Some("agent:pi".into()), cx);
            form
        })).unwrap());
        window
            .update(cx, |form, _, cx| {
                let picker = form.profile.read(cx);
                let values: Vec<_> = picker
                    .entries()
                    .iter()
                    .filter_map(|entry| match entry {
                        gpui_cn::SelectEntry::Item(item) => Some(item.value().as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(
                    values,
                    [
                        "agent:claude",
                        "agent:codex",
                        "agent:grok",
                        "agent:pi",
                        "agent:custom",
                        "profile:grok"
                    ]
                );
                assert_eq!(
                    picker.selected_value().map(String::as_str),
                    Some("agent:pi")
                );
            })
            .unwrap();
    }
}
