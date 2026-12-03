use super::*;
use gpui_cn::{ContextMenu, MenuEntry, MenuItem, MenuState};
use gpui_kit::IntoElement;

fn editor_command(
    path: &Path,
    visual: Option<String>,
    editor: Option<String>,
) -> Result<std::process::Command, String> {
    let editor = visual
        .filter(|value| !value.trim().is_empty())
        .or_else(|| editor.filter(|value| !value.trim().is_empty()));
    let mut command = if let Some(editor) = editor {
        let args = shell_words::split(&editor).map_err(|error| error.to_string())?;
        let (program, args) = args.split_first().ok_or("Empty editor command")?;
        let mut command = std::process::Command::new(program);
        command.args(args);
        command
    } else {
        std::process::Command::new("open")
    };
    command.arg(path);
    Ok(command)
}

pub fn open_editor(path: &Path) -> Result<(), String> {
    let status = editor_command(
        path,
        std::env::var("VISUAL").ok(),
        std::env::var("EDITOR").ok(),
    )?
    .status()
    .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("Editor exited with {status}"))
    }
}

pub fn open_in_editor(path: PathBuf, window: &mut Window, cx: &mut App) {
    let result = crate::settings::background(move || open_editor(&path));
    let window = window.window_handle();
    cx.spawn(async move |cx| {
        if let Ok(Err(error)) = result.recv().await {
            let _ = window.update(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Critical,
                    "Could not open in editor",
                    Some(&error),
                    &["OK"],
                    cx,
                )
            });
        }
    })
    .detach();
}

pub fn menu_items(copy: PathBuf, disk: PathBuf) -> Vec<MenuEntry> {
    let reveal = disk.clone();
    vec![
        MenuItem::new("tab-copy-path", "Copy path")
            .on_select(move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    copy.to_string_lossy().into_owned(),
                ));
            })
            .into(),
        MenuItem::new("tab-reveal-file", "Reveal in Finder")
            .on_select(move |_, cx| {
                cx.reveal_path(&reveal);
            })
            .into(),
        MenuItem::new("tab-file-editor", "Open in editor")
            .on_select(move |window, cx| {
                open_in_editor(disk.clone(), window, cx);
            })
            .into(),
    ]
}

pub fn header_actions(path: PathBuf) -> impl IntoElement {
    let copy = path.clone();
    let reveal = path.clone();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(SPACE_1))
        .child(
            Button::new("diff-copy-path")
                .ghost()
                .icon(Icon::from(IconName::Copy).size(px(ICON)))
                .accessibility_label("Copy path")
                .tooltip("Copy path")
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        copy.to_string_lossy().into_owned(),
                    ))
                }),
        )
        .child(
            Button::new("diff-reveal-file")
                .ghost()
                .icon(Icon::from(IconName::FolderOpen).size(px(ICON)))
                .accessibility_label("Reveal in Finder")
                .tooltip("Reveal in Finder")
                .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
        )
        .child(
            Button::new("diff-open-editor")
                .ghost()
                .icon(Icon::from(IconName::ExternalLink).size(px(ICON)))
                .accessibility_label("Open in editor")
                .tooltip("Open in editor")
                .on_click(move |_, window, cx| open_in_editor(path.clone(), window, cx)),
        )
}

#[derive(IntoElement)]
pub struct PathMenu {
    id: SharedString,
    copy: PathBuf,
    disk: PathBuf,
    child: AnyElement,
    extra: Vec<MenuEntry>,
}

pub fn context_menu(
    id: impl Into<SharedString>,
    copy: PathBuf,
    disk: PathBuf,
    child: impl IntoElement,
) -> PathMenu {
    PathMenu {
        id: id.into(),
        copy,
        disk,
        child: child.into_any_element(),
        extra: Vec::new(),
    }
}

impl PathMenu {
    pub fn item(mut self, item: impl Into<MenuEntry>) -> Self {
        self.extra.push(item.into());
        self
    }
}

impl RenderOnce for PathMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| MenuState::new(cx));
        ContextMenu::new(self.id, &state)
            .w_full()
            .items(move |_, _| {
                let mut items = self.extra.clone();
                items.extend(menu_items(self.copy.clone(), self.disk.clone()));
                items
            })
            .child(self.child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

    #[gpui_kit::test]
    fn path_menu_survives_render_and_copies_the_original_path(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        struct Host;
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                context_menu(
                    "path-menu",
                    "/repo/original.rs".into(),
                    "/cache/snapshot.rs".into(),
                    Button::new("path-row").label("original.rs"),
                )
            }
        }
        let window = cx.open_window(size(px(500.), px(300.)), |window, cx| {
            gpui_kit::base::Root::new(cx.new(|_| Host), window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click("path-row", cx);
            window.render_frame(cx);
            let labels = window
                .find_all_by_role(Role::MenuItem)
                .into_iter()
                .map(|item| item.label().unwrap().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(labels, ["Copy path", "Reveal in Finder", "Open in editor"]);
            window.render_frame(cx);
            window.press("down", cx);
            window.press("enter", cx);
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("/repo/original.rs")
            );
            window.render_frame(cx);
            assert!(window.find_all_by_role(Role::Menu).is_empty());
        })
        .unwrap();
    }

    #[test]
    fn editor_precedence_and_arguments_preserve_literal_paths() {
        let path = Path::new("/repo/a file;$(echo nope).rs");
        for (visual, editor, program, args) in [
            (Some("code --wait"), Some("vim"), "code", vec!["--wait"]),
            (
                Some("  "),
                Some("'my editor' --new"),
                "my editor",
                vec!["--new"],
            ),
            (None, Some(""), "open", vec![]),
        ] {
            let command =
                editor_command(path, visual.map(str::to_owned), editor.map(str::to_owned)).unwrap();
            assert_eq!(command.get_program(), program);
            let mut expected = args
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>();
            expected.push(path.as_os_str().into());
            assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
        }
        assert!(editor_command(path, Some("'broken".into()), Some("vim".into())).is_err());
    }
}
