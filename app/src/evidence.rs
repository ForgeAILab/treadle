use crate::{
    evidence_types::{Content, Evidence},
    relative_time::relative,
    theme::*,
};
use gpui_cn::{
    Button,
    terminal::{
        self, FixtureSource, FrameHandle, FrameSink, FrameSource, StartOptions, TerminalConfig,
        TerminalState, Viewport,
    },
};
use gpui_kit::*;
use std::io;

struct FixedSource {
    bytes: Vec<u8>,
    viewport: Viewport,
}
struct FixedHandle(Box<dyn FrameHandle>);
impl FrameSource for FixedSource {
    fn start(
        self: Box<Self>,
        sink: FrameSink,
        options: StartOptions,
    ) -> io::Result<Box<dyn FrameHandle>> {
        let handle = Box::new(FixtureSource::new(self.bytes))
            .start(sink, options.with_viewport(self.viewport))?;
        Ok(Box::new(FixedHandle(handle)))
    }
}
impl FrameHandle for FixedHandle {
    fn input(&self, _: terminal::TerminalInput) -> Result<(), terminal::InputRejected> {
        Ok(())
    }
    fn resize(&self, _: Viewport) {}
    fn set_visible(&self, visible: bool) {
        self.0.set_visible(visible);
    }
    fn request_frame(&self) {
        self.0.request_frame();
    }
    fn close(&self) {
        self.0.close();
    }
}

pub struct EvidenceView {
    evidence: Evidence,
    pub group: Vec<std::path::PathBuf>,
    terminal: Option<Entity<TerminalState>>,
    expanded: bool,
    copied: bool,
}
impl EventEmitter<crate::image_viewer::OpenImages> for EvidenceView {}
impl EvidenceView {
    pub fn new(evidence: Evidence, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let terminal = if let Content::Terminal { vt, rows, cols, .. } = &evidence.content {
            let viewport = Viewport::new((*cols).clamp(1, 400), (*rows).clamp(1, 300), 8, 16)
                .expect("bounded evidence grid");
            let source = FixedSource {
                bytes: format!("{vt}\x1b[?25l").into_bytes(),
                viewport,
            };
            let config = TerminalConfig::default()
                .with_colors(terminal_colors(
                    &crate::terminal_colors::TerminalSettings::default(),
                ))
                .with_appearance(
                    terminal::TerminalAppearance::default()
                        .with_font_family("JetBrains Mono")
                        .with_font_size(px(SMALL_TEXT))
                        .with_padding(px(SPACE_2)),
                );
            let state = cx.new(|cx| TerminalState::new(source, config, window, cx));
            cx.observe(&state, |_, _, cx| cx.notify()).detach();
            Some(state)
        } else {
            None
        };
        Self {
            group: match &evidence.content {
                Content::Image { path } => vec![path.clone()],
                _ => vec![],
            },
            evidence,
            terminal,
            expanded: false,
            copied: false,
        }
    }
    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.expanded = !self.expanded;
        cx.notify();
    }
    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Content::Terminal { plain, .. } = &self.evidence.content {
            cx.write_to_clipboard(ClipboardItem::new_string(plain.clone()));
            self.copied = true;
            cx.notify();
        }
    }
}
impl Render for EvidenceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(SPACE_2))
            .child(
                div()
                    .text_size(px(SMALL_TEXT))
                    .child(self.evidence.label.clone().unwrap_or_else(|| {
                        match &self.evidence.content {
                            Content::Terminal { terminal, .. } => format!("Terminal · {terminal}"),
                            Content::Image { .. } => "Fixture screenshot".into(),
                        }
                    })),
            )
            .child(
                div()
                    .text_size(px(DETAIL_TEXT))
                    .text_color(rgb(MUTED))
                    .child(relative(
                        Some(self.evidence.at),
                        crate::workspace_report::now_ms(),
                    )),
            );
        let mut block = div()
            .id(SharedString::from(format!("evidence-{}", self.evidence.id)))
            .test_support()
            .min_w_0()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(SPACE_2));
        match &self.evidence.content {
            Content::Terminal { rows, cols, .. } => {
                if *rows > 12 {
                    header = header.child(
                        Button::new("expand-evidence")
                            .ghost()
                            .label(if self.expanded { "Collapse" } else { "Expand" })
                            .accessibility_label("Expand or collapse terminal evidence")
                            .on_click(cx.listener(|view, _, _, cx| view.toggle(cx))),
                    );
                }
                header = header.child(
                    Button::new("copy-evidence")
                        .ghost()
                        .label(if self.copied { "Copied" } else { "Copy" })
                        .accessibility_label("Copy complete terminal evidence as plain text")
                        .on_click(cx.listener(|view, _, _, cx| view.copy(cx))),
                );
                let state = self.terminal.as_ref().expect("terminal evidence state");
                let (cell, padding) = state.read(cx).appearance().measure(window, cx);
                let height = cell.height
                    * f32::from(if self.expanded {
                        *rows
                    } else {
                        (*rows).min(12)
                    })
                    + padding * 2.;
                block = block.child(header).child(
                    div()
                        .id("evidence-scroll")
                        .test_support()
                        .w_full()
                        .h(height)
                        .border_1()
                        .border_color(rgb(BORDER))
                        .overflow_x_scroll()
                        .overflow_y_hidden()
                        .child(
                            div()
                                .flex_none()
                                .w(cell.width * f32::from(*cols) + padding * 2.)
                                .h(cell.height * f32::from(*rows) + padding * 2.)
                                .child(terminal::Terminal::new("evidence-grid", state)),
                        ),
                );
            }
            Content::Image { path } => {
                let path = path.clone();
                block = block.child(header).child(
                    Button::new("evidence-image")
                        .outline()
                        .accessibility_label("Open fixture screenshot at full size")
                        .w(px(REPORT_SCREENSHOT_WIDTH))
                        .max_w_full()
                        .h_auto()
                        .p_0()
                        .overflow_hidden()
                        .child(
                            img(path.clone())
                                .w_full()
                                .h(px(REPORT_SCREENSHOT_HEIGHT))
                                .object_fit(ObjectFit::Contain),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.emit(crate::image_viewer::OpenImages {
                                path: path.clone(),
                                group: view.group.clone(),
                            });
                        })),
                );
            }
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::{base::Root, test::TestWindowExt as _};
    use std::{cell::RefCell, rc::Rc};

    #[gpui_kit::test]
    fn image_evidence_renders_a_thumbnail(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/fixtures/review-status/report-reviewing.png");
        assert!(path.is_file());
        let expected = path.clone();
        let events = Rc::new(RefCell::new(Vec::new()));
        let saved = events.clone();
        let window = cx.open_window(size(px(420.), px(300.)), move |window, cx| {
            let view = cx.new(|cx| {
                EvidenceView::new(
                    Evidence {
                        id: "thumbnail-fixture".into(),
                        task: "t1".into(),
                        step: Some("1".into()),
                        label: Some("Fixture image".into()),
                        at: 1,
                        content: Content::Image { path },
                    },
                    window,
                    cx,
                )
            });
            let observer = cx.new(|cx| {
                cx.subscribe(
                    &view,
                    move |_: &mut (), _, event: &crate::image_viewer::OpenImages, _| {
                        saved.borrow_mut().push(event.clone())
                    },
                )
                .detach();
            });
            // Keep the subscriber alive for the window's lifetime.
            view.update(cx, |_, cx| {
                cx.on_release(move |_, _| drop(observer)).detach();
            });
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("evidence-image").is_some());
            assert!(window.find("evidence-image").bounds().size.height > px(0.));
            assert_eq!(
                window.find("evidence-image").label(),
                Some("Open fixture screenshot at full size")
            );
            window.click("evidence-image", cx);
        })
        .unwrap();
        assert_eq!(events.borrow()[0].path, expected);
    }

    #[gpui_kit::test]
    fn evidence_keeps_its_coloured_cell_grid_and_expand_copy_work(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let vt = (0..16)
            .map(|n| format!("\x1b[1;31mred {n}\x1b[0m \x1b[7minverse\x1b[0m \x1b[38;2;12;34;56;48;2;65;43;21m界e\u{301}\x1b[0m"))
            .collect::<Vec<_>>()
            .join("\r\n");
        let mut model = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            rows: 16,
            cols: 80,
            max_scrollback: 0,
        })
        .unwrap();
        model.vt_write(vt.as_bytes());
        let content = crate::evidence_terminal::terminal(&model, "t1".into(), None).unwrap();
        let mut colors = terminal::TerminalColors::default();
        for (i, c) in model.color_palette().unwrap().0.iter().enumerate() {
            colors = colors.with_palette_entry(i as u8, terminal::frame::Rgb(c.r, c.g, c.b));
        }
        let (sink, _) = FrameSink::new();
        let reference = Box::new(FixtureSource::new(vt.into_bytes()))
            .start(
                sink.clone(),
                StartOptions::default()
                    .with_colors(colors)
                    .with_viewport(Viewport::new(80, 16, 8, 16).unwrap()),
            )
            .unwrap();
        let reference_frame = sink.take().unwrap().frame.clone();
        let plain = (0..16)
            .map(|n| format!("red {n} inverse 界e\u{301}"))
            .collect::<Vec<_>>()
            .join("\n");
        let expected = plain.clone();
        let window = cx.open_window(size(px(420.), px(600.)), move |window, cx| {
            let view = cx.new(|cx| {
                EvidenceView::new(
                    Evidence {
                        id: "test".into(),
                        task: "t1".into(),
                        step: Some("1".into()),
                        label: Some("Styled capture".into()),
                        at: 1,
                        content,
                    },
                    window,
                    cx,
                )
            });
            saved.replace(Some(view.clone()));
            Root::new(view, window, cx)
        });
        let view = slot.borrow_mut().take().unwrap();
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        view.read_with(cx, |view, cx| {
            let frame = view.terminal.as_ref().unwrap().read(cx).frame();
            assert_eq!(frame.viewport.columns(), 80);
            assert_eq!(frame.viewport.rows(), 16);
            assert_eq!(frame.text(), expected);
            assert_eq!(frame.colors.palette(), reference_frame.colors.palette());
            for (actual, expected) in frame.rows.iter().zip(reference_frame.rows.iter()) {
                assert_eq!(actual.text, expected.text);
                assert_eq!(actual.cells, expected.cells);
                assert_eq!(actual.runs, expected.runs);
            }
            assert!(
                frame.rows[0].runs.iter().any(|run| run.style.bold
                    && run.style.foreground == terminal::frame::Color::Indexed(1))
            );
            assert!(frame.rows[0].runs.iter().any(|run| run.style.inverse));
        });
        let collapsed = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.find("evidence-scroll").bounds().size.height
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.click("expand-evidence", cx)
        })
        .unwrap();
        assert!(view.read_with(cx, |view, _| view.expanded));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("evidence-scroll").bounds().size.height > collapsed);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.click("copy-evidence", cx)
        })
        .unwrap();
        cx.update(|cx| {
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some(expected.clone())
            )
        });
        assert!(view.read_with(cx, |view, _| view.copied));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("copy-evidence").label(),
                Some("Copy complete terminal evidence as plain text")
            );
            window.click("expand-evidence", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find("evidence-scroll").bounds().size.height,
                collapsed
            );
        })
        .unwrap();
        reference.close();
    }
}
