use crate::file_data::{self, Content, Stamp};
use crate::theme::*;
use gpui_cn::Button;
use gpui_cn::Icon;
use gpui_kit::assets::IconName;
use gpui_kit::base::{TextView, TextViewStyle};
use gpui_kit::{
    component::input::{Editor, EditorState, Input, InputEvent, InputState, Position},
    prelude::*,
    *,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
mod header;
pub(crate) mod path_actions;
mod snapshot;
pub use snapshot::OpenMain;
pub struct RevealFile(pub String);

pub fn language(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "markdown",
        "py" => "python",
        "go" => "go",
        "sh" | "bash" | "zsh" => "bash",
        "css" => "css",
        "html" | "htm" => "html",
        "swift" => "swift",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        _ => "text",
    }
}

pub struct Viewer {
    pub path: PathBuf,
    pub relative: String,
    editor: Entity<EditorState>,
    focus: FocusHandle,
    line: Entity<InputState>,
    goto: bool,
    wrap: bool,
    content: Option<Content>,
    size: u64,
    preview: bool,
    scroll: ScrollHandle,
    reloaded: Option<Instant>,
    error: Option<String>,
    pending_position: Option<(u32, u32)>,
    watch: Option<Task<()>>,
    pub image: Option<Entity<crate::image_viewer::Viewer>>,
    settled: Option<snapshot::Settled>,
    workspace_root: Option<PathBuf>,
    breadcrumb_width: Pixels,
}
impl EventEmitter<OpenMain> for Viewer {}
impl EventEmitter<RevealFile> for Viewer {}

impl Viewer {
    #[cfg(test)]
    pub fn requested_position(&self, cx: &App) -> Option<(u32, u32)> {
        self.pending_position.or_else(|| {
            let pos = self.editor.read(cx).cursor_position();
            Some((pos.line + 1, pos.character + 1))
        })
    }
    pub fn new(
        path: PathBuf,
        relative: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if cx.try_global::<gpui_kit::component::Theme>().is_none() {
            crate::theme::init(cx);
        }
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(language(&path))
                .line_number(true)
                .soft_wrap(false)
                .default_value(text.clone());
            state.set_readonly(true, cx);
            state
        });
        let line = cx.new(|cx| InputState::new(window, cx).placeholder("Line number"));
        cx.subscribe_in(&line, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                if let Ok(line) = view.line.read(cx).value().parse::<u32>() {
                    view.go_to(line, 1, window, cx);
                    view.goto = false;
                    cx.notify();
                }
            }
        })
        .detach();
        let relative_path = Path::new(&relative);
        let workspace_root = (!relative_path.is_absolute() && path.ends_with(relative_path))
            .then(|| {
                path.ancestors()
                    .nth(relative_path.components().count())
                    .map(Path::to_path_buf)
            })
            .flatten();
        Self {
            path,
            relative,
            editor,
            focus: cx.focus_handle(),
            line,
            goto: false,
            wrap: false,
            content: Some(Content::Text(text)),
            size: 0,
            preview: false,
            scroll: ScrollHandle::new(),
            reloaded: None,
            error: None,
            pending_position: None,
            watch: None,
            image: None,
            settled: None,
            workspace_root,
            breadcrumb_width: px(0.),
        }
    }

    pub fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.content = None;
        if crate::image_viewer::format(&self.path).is_some() {
            let image = cx.new(|cx| crate::image_viewer::Viewer::new(self.path.clone(), cx));
            cx.observe(&image, |view, image, cx| {
                let path = image.read(cx).path.clone();
                if view.path != path {
                    view.path = path;
                    view.relative = view
                        .workspace_root
                        .as_ref()
                        .and_then(|root| view.path.strip_prefix(root).ok())
                        .unwrap_or(&view.path)
                        .to_string_lossy()
                        .into_owned();
                }
                cx.notify();
            })
            .detach();
            self.image = Some(image);
            self.content = Some(Content::Image);
            return;
        }
        let path = self.path.clone();
        self.watch = Some(cx.spawn_in(window, async move |view, cx| {
            let mut previous: Option<Stamp> = None;
            loop {
                let path = path.clone();
                let updates = crate::settings::background(move || match file_data::stamp(&path) {
                    Ok(current) if Some(current) == previous => Ok(None),
                    _ => file_data::load(&path).map(Some).map_err(|error| {
                        if error.kind() == std::io::ErrorKind::NotFound {
                            "File not found"
                        } else {
                            "Couldn't read this file"
                        }
                        .to_string()
                    }),
                });
                let Ok(update) = updates.recv().await else {
                    break;
                };
                let update = match update {
                    Ok(Some(value)) => Some(Ok(value)),
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                };
                if let Some(Ok((stamp, _))) = &update {
                    previous = Some(*stamp);
                }
                if view
                    .update_in(cx, |viewer, window, cx| {
                        if let Some(result) = update {
                            match result {
                                Ok((stamp, content)) => {
                                    let reloaded = viewer.content.is_some();
                                    viewer.size = stamp.size;
                                    viewer.error = None;
                                    if let Content::Text(text) = &content {
                                        viewer.editor.update(cx, |editor, cx| {
                                            let selection = editor.selected_range();
                                            let offset = editor.scroll_offset();
                                            editor.set_value(text.clone(), window, cx);
                                            editor.set_selected_range(selection, cx);
                                            editor.set_scroll_offset(offset, cx);
                                        });
                                    } else {
                                        ImageSource::from(std::sync::Arc::<Path>::from(
                                            viewer.path.as_path(),
                                        ))
                                        .remove_asset(cx);
                                    }
                                    viewer.content = Some(content);
                                    if reloaded {
                                        viewer.reloaded = Some(Instant::now());
                                    }
                                    if let Some((line, col)) = viewer.pending_position.take() {
                                        let focused = window.focused(cx);
                                        let inside = viewer.focus.is_focused(window)
                                            || viewer
                                                .editor
                                                .read(cx)
                                                .focus_handle(cx)
                                                .is_focused(window);
                                        viewer.go_to(line, col, window, cx);
                                        if !inside && let Some(focused) = focused {
                                            focused.focus(window, cx);
                                        }
                                    }
                                }
                                Err(error) => {
                                    previous = None;
                                    viewer.content =
                                        Some(Content::Missing(if error == "File not found" {
                                            "File not found"
                                        } else {
                                            "Couldn't read this file"
                                        }));
                                    viewer.error = None;
                                }
                            }
                            cx.notify();
                        }
                        if viewer
                            .reloaded
                            .is_some_and(|at| at.elapsed() > Duration::from_secs(2))
                        {
                            viewer.reloaded = None;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(750))
                    .await;
            }
        }));
    }

    pub fn open_editor(&mut self, cx: &mut Context<Self>) {
        let path = self.disk_path().to_path_buf();
        let result = crate::settings::background(move || path_actions::open_editor(&path));
        cx.spawn(async move |view, cx| {
            if let Ok(Err(error)) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    view.error = Some(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        if let Some(image) = &self.image {
            return image.read(cx).focus_handle();
        }
        if matches!(&self.content, Some(Content::Text(_))) && !self.preview {
            self.editor.read(cx).focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }

    pub fn go_to(&mut self, line: u32, column: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.content.is_none() {
            self.pending_position = Some((line, column));
            return;
        }
        if !matches!(&self.content, Some(Content::Text(_))) {
            self.focus.focus(window, cx);
            return;
        }
        self.preview = false;
        self.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(
                Position::new(line.saturating_sub(1), column.saturating_sub(1)),
                window,
                cx,
            );
        });
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("file-viewer")
            .test_support()
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(UI_TEXT))
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if matches!(&view.content, Some(Content::Text(_)))
                    && ((key.modifiers.control && key.key == "g")
                        || (key.modifiers.platform && key.key == "l"))
                {
                    view.goto = true;
                    view.line.update(cx, |line, cx| line.focus(window, cx));
                    cx.stop_propagation();
                    window.prevent_default();
                    cx.notify();
                } else if key.modifiers.platform
                    && key.key == "f"
                    && matches!(&view.content, Some(Content::Text(_)))
                {
                    view.preview = false;
                    view.editor
                        .update(cx, |editor, cx| editor.open_search(false, cx));
                    view.editor.read(cx).focus_handle(cx).focus(window, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                    cx.notify();
                } else if key.key == "escape" && view.goto {
                    view.goto = false;
                    view.focus_handle(cx).focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(self.header(window, cx))
            .when(self.goto, |body| {
                body.child(
                    div()
                        .h(px(ROW))
                        .flex_none()
                        .child(Input::new(&self.line).w(px(180.))),
                )
            })
            .child(self.body(cx))
    }
}

impl Viewer {
    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = div().flex_1().min_h_0().min_w_0();
        match &self.content {
            Some(Content::Text(text)) if self.preview => body
                .id("file-markdown-preview")
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .p(px(SPACE_3))
                .child(
                    TextView::markdown("file-markdown", text.clone())
                        .style(markdown_style())
                        .selectable(true),
                )
                .into_any_element(),
            Some(Content::Text(_)) => body
                .child(
                    Editor::new(&self.editor)
                        .readonly(true)
                        .appearance(false)
                        .aria_label("Read-only file source")
                        .size_full(),
                )
                .into_any_element(),
            Some(Content::Image) => body.children(self.image.clone()).into_any_element(),
            Some(Content::Unavailable(reason)) => body
                .p(px(SPACE_3))
                .flex()
                .flex_col()
                .gap(px(SPACE_2))
                .child(format!("{reason} · {} bytes", self.size))
                .when(self.settled.is_none(), |body| {
                    body.child(
                        Button::new("file-fallback-editor")
                            .ghost()
                            .label("Open in editor")
                            .on_click(cx.listener(|view, _, _, cx| view.open_editor(cx))),
                    )
                })
                .into_any_element(),
            Some(Content::Missing(reason)) => body
                .id("file-missing")
                .test_support()
                .aria_label(*reason)
                .p(px(SPACE_3))
                .text_color(rgb(MUTED))
                .child(*reason)
                .child(div().text_size(px(SMALL_TEXT)).child(self.relative.clone()))
                .into_any_element(),
            None => body
                .p(px(SPACE_3))
                .child("Loading file…")
                .into_any_element(),
        }
    }
}

pub fn markdown_style() -> TextViewStyle {
    TextViewStyle::default()
        .with_dark(true)
        .with_foreground(rgb(TEXT).into())
        .with_muted_foreground(rgb(MUTED).into())
        .with_link(rgb(ACCENT).into())
        .with_selection(rgb(SELECTED).into())
        .with_code_background(rgb(TAB_BAR).into())
        .with_border(rgb(BORDER).into())
        .with_inline_code(HighlightStyle {
            background_color: Some(rgb(TAB_BAR).into()),
            ..Default::default()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
    use gpui_kit::test::TestWindowExt as _;

    #[gpui_kit::test]
    fn disk_changes_reload_the_tab_without_replacing_its_selection(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let path = std::env::temp_dir().join(format!("treadle-reload-{}.rs", std::process::id()));
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = slot.clone();
        struct Host(Entity<Viewer>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let _ = &self.0;
                div()
            }
        }
        let window = cx.open_window(size(px(800.), px(400.)), |window, cx| {
            let viewer = cx.new(|cx| {
                let mut view =
                    Viewer::new(path.clone(), "reload.rs".into(), String::new(), window, cx);
                view.watch(window, cx);
                view
            });
            captured.replace(Some(viewer.clone()));
            let host = cx.new(|_| Host(viewer));
            gpui_kit::base::Root::new(host, window, cx)
        });
        let viewer = slot.borrow_mut().take().unwrap();
        let wait = |cx: &mut TestAppContext, expected: &str| {
            let deadline = crate::test_wait::deadline();
            loop {
                cx.run_until_parked();
                if cx.read(|cx|matches!(&viewer.read(cx).content,Some(Content::Text(text)) if text==expected)){break;}
                assert!(Instant::now() < deadline, "file never reloaded");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(cx, "one\ntwo\n");
        cx.update_window(window.into(), |_, window, cx| {
            viewer.update(cx, |view, cx| view.go_to(2, 2, window, cx))
        })
        .unwrap();
        let selection = cx.read(|cx| viewer.read(cx).editor.read(cx).selected_range());
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        cx.executor().advance_clock(Duration::from_secs(1));
        wait(cx, "one\ntwo\nthree\n");
        cx.read(|cx| {
            assert!(viewer.read(cx).reloaded.is_some());
            assert_eq!(viewer.read(cx).editor.read(cx).selected_range(), selection);
        });
        std::fs::remove_file(path).unwrap();
    }

    #[gpui_kit::test]
    fn fifty_thousand_lines_lay_out_only_visible_rows_and_record_open_time(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let path = std::env::temp_dir().join(format!("treadle-50000-{}.rs", std::process::id()));
        std::fs::write(
            &path,
            "fn sample() {\n    let value = 42;\n    println!(\"{value}\");\n}\n\n".repeat(10_000),
        )
        .unwrap();
        struct Host(Option<Entity<Viewer>>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .font_family("JetBrains Mono")
                    .text_size(px(UI_TEXT))
                    .when_some(self.0.clone(), |body, viewer| body.child(viewer))
            }
        }
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = slot.clone();
        let window = cx.open_window(size(px(800.), px(600.)), move |window, cx| {
            let host = cx.new(|_| Host(None));
            captured.replace(Some(host.clone()));
            gpui_kit::base::Root::new(host, window, cx)
        });
        let host = slot.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
        // Open time is only recorded: under machine load it measures the
        // scheduler, not the viewer. The laid-out row count is the check.
        // Best of three keeps the recorded number comparable across runs.
        let mut opened = None;
        for _ in 0..3 {
            let started = Instant::now();
            let (_, Content::Text(text)) = file_data::load(&path).unwrap() else {
                panic!("text fixture")
            };
            let loaded = started.elapsed();
            let viewer = cx
                .update_window(window.into(), |_, window, cx| {
                    let viewer =
                        cx.new(|cx| Viewer::new(path.clone(), "large.rs".into(), text, window, cx));
                    host.update(cx, |host, cx| {
                        host.0 = Some(viewer.clone());
                        cx.notify();
                    });
                    window.render_frame(cx);
                    viewer
                })
                .unwrap();
            let elapsed = started.elapsed();
            let best = opened
                .as_ref()
                .is_none_or(|(_, best, _): &(_, Duration, _)| elapsed < *best);
            if best {
                opened = Some((viewer, elapsed, loaded));
            }
        }
        let (viewer, elapsed, loaded) = opened.unwrap();
        let rows = cx.read(|cx| viewer.read(cx).editor.read(cx).visible_row_range().unwrap());
        eprintln!("file_viewer open: {:.2} ms", elapsed.as_secs_f64() * 1000.);
        eprintln!(
            "50,000 lines: load + editor + first viewport = {:.2} ms (read {:.2} ms); visible rows = {}",
            elapsed.as_secs_f64() * 1000.,
            loaded.as_secs_f64() * 1000.,
            rows.len()
        );
        assert!(rows.len() < 100, "viewer laid out all rows");
        let mut frames = Vec::new();
        for line in (1000..50_000).step_by(2500) {
            let started = Instant::now();
            cx.update_window(window.into(), |_, window, cx| {
                viewer.update(cx, |view, cx| view.go_to(line, 1, window, cx));
                window.render_frame(cx);
            })
            .unwrap();
            frames.push(started.elapsed().as_secs_f64() * 1000.);
        }
        frames.sort_by(f64::total_cmp);
        eprintln!(
            "50,000 lines: {} scroll frames, median {:.2} ms, max {:.2} ms",
            frames.len(),
            frames[frames.len() / 2],
            frames.last().unwrap()
        );
        let _ = std::fs::remove_file(
            std::env::temp_dir().join(format!("treadle-50000-{}.rs", std::process::id())),
        );
    }

    #[gpui_kit::test]
    fn readonly_source_rejects_typing_and_supports_selection_copy_and_search(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let captured = slot.clone();
        let window = cx.open_window(size(px(800.), px(400.)), move |window, cx| {
            let viewer = cx.new(|cx| {
                Viewer::new(
                    "readonly.rs".into(),
                    "readonly.rs".into(),
                    "fn main() {}\n".into(),
                    window,
                    cx,
                )
            });
            captured.replace(Some(viewer.clone()));
            gpui_kit::base::Root::new(viewer, window, cx)
        });
        let viewer = slot.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            viewer.read(cx).focus_handle(cx).focus(window, cx);
            window.render_frame(cx);
            window.input("changed", cx);
            window.press("cmd-a", cx);
            window.press("cmd-c", cx);
            assert_eq!(viewer.read(cx).editor.read(cx).value(), "fn main() {}\n");
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("fn main() {}\n")
            );
            window.press("cmd-f", cx);
            assert!(viewer.read(cx).editor.read(cx).search_session().open);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn viewer_is_readonly_and_go_to_uses_one_based_lines(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            let window = cx
                .open_window(Default::default(), |window, cx| {
                    cx.new(|cx| {
                        Viewer::new(
                            "test.rs".into(),
                            "test.rs".into(),
                            "one\ntwo\nthree".into(),
                            window,
                            cx,
                        )
                    })
                })
                .unwrap();
            window
                .update(cx, |viewer, window, cx| {
                    assert_eq!(viewer.editor.read(cx).language_name(), "rust");
                    viewer.go_to(2, 2, window, cx);
                    assert_eq!(
                        viewer.editor.read(cx).cursor_position(),
                        Position::new(1, 1)
                    );
                    viewer
                        .editor
                        .update(cx, |state, cx| state.open_search(false, cx));
                    assert!(viewer.editor.read(cx).search_session().open);
                })
                .unwrap();
        });
    }

    #[test]
    fn every_requested_language_has_a_tree_sitter_highlighter() {
        let theme = HighlightTheme::default_dark();
        for (ext, source) in [
            ("rs", "fn main() { let x = 1; }"),
            ("ts", "const x: number = 1;"),
            ("tsx", "const x = <div>hello</div>;"),
            ("js", "const x = 1;"),
            ("json", "{\"x\": 1}"),
            ("toml", "x = 1"),
            ("yaml", "x: true"),
            ("md", "# Heading\n**hello**"),
            ("py", "def f():\n  return True"),
            ("go", "package main\nfunc main() {}"),
            ("sh", "echo \"hello\""),
            ("css", "body { color: red; }"),
            ("html", "<div>hello</div>"),
            ("swift", "let x: Int = 1"),
            ("c", "int main() { return 0; }"),
            ("cpp", "class Thing { public: int x; };"),
        ] {
            let mut highlighter =
                SyntaxHighlighter::new(language(Path::new(&format!("test.{ext}"))));
            highlighter.update(
                None,
                &gpui_kit::component::input::Rope::from_str(source),
                None,
            );
            assert!(
                !highlighter.styles(&(0..source.len()), &*theme).is_empty(),
                "{ext}"
            );
        }
        assert_eq!(language(Path::new("test.unknown")), "text");
    }
}
