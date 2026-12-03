use super::*;

impl Viewer {
    pub fn toggle_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wrap = !self.wrap;
        self.editor
            .update(cx, |editor, cx| editor.set_soft_wrap(self.wrap, window, cx));
        cx.notify();
    }
    pub fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview = !self.preview;
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
    pub(super) fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let parts: Vec<_> = self
            .relative
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let filename = parts.last().copied().unwrap_or(&self.relative);
        let width = |text: &str| {
            let text = text.replace(['\n', '\r'], " ");
            window
                .text_system()
                .shape_line(
                    text.clone().into(),
                    px(UI_TEXT),
                    &[TextRun {
                        len: text.len(),
                        font: window.text_style().font(),
                        color: rgb(TEXT).into(),
                        ..Default::default()
                    }],
                    None,
                )
                .width
        };
        let separator = width("›") + px(SPACE_1 * 2.);
        let last = parts.len().saturating_sub(1);
        let start = (0..=last)
            .find(|start| {
                let total = parts[*start..]
                    .iter()
                    .map(|part| width(part))
                    .fold(px(0.), |a, b| a + b)
                    + separator * (last - start) as f32
                    + if *start > 0 {
                        width("…") + separator
                    } else {
                        px(0.)
                    };
                total <= self.breadcrumb_width || *start == last
            })
            .unwrap_or(last);
        let mut crumbs = div()
            .id("file-breadcrumbs")
            .test_support()
            .role(Role::Group)
            .aria_label(self.relative.clone())
            .relative()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .whitespace_nowrap();
        let arrow = || div().flex_none().text_color(rgb(MUTED)).child("›");
        if start > 0 {
            crumbs = crumbs
                .child(
                    div()
                        .id("file-breadcrumb-ellipsis")
                        .test_support()
                        .role(Role::Label)
                        .aria_label("…")
                        .flex_none()
                        .text_color(rgb(MUTED))
                        .child("…"),
                )
                .child(arrow());
        }
        for (index, part) in parts.iter().enumerate().take(last).skip(start) {
            crumbs = crumbs
                .child(
                    div()
                        .id(SharedString::from(format!("file-breadcrumb-{index}")))
                        .test_support()
                        .role(Role::Label)
                        .aria_label((*part).to_string())
                        .flex_none()
                        .text_color(rgb(MUTED))
                        .child((*part).to_string()),
                )
                .child(arrow());
        }
        crumbs = crumbs.child(
            div()
                .id("file-breadcrumb-filename")
                .test_support()
                .role(Role::Label)
                .aria_label(filename.to_string())
                .min_w_0()
                .truncate()
                .text_color(rgb(TEXT))
                .child(filename.to_string()),
        );
        let owner = cx.weak_entity();
        crumbs = crumbs.child(
            canvas(
                move |bounds, _, cx| {
                    let _ = owner.update(cx, |view, cx| {
                        if view.breadcrumb_width != bounds.size.width {
                            view.breadcrumb_width = bounds.size.width;
                            cx.notify();
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        div()
            .id("file-header")
            .test_support()
            .h(px(ROW))
            .flex_none()
            .min_w_0()
            .px(px(SPACE_2))
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .whitespace_nowrap()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(crumbs)
            .child(
                div()
                    .id("file-header-actions")
                    .test_support()
                    .flex_none()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(self.settled.as_ref().map(|settled| {
                        div()
                            .id("file-snapshot-source")
                            .test_support()
                            .role(Role::Label)
                            .aria_label(settled.source.clone())
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child(settled.source.clone())
                    }))
                    .children(self.reloaded.map(|_| {
                        div()
                            .id("file-reloaded")
                            .test_support()
                            .role(Role::Label)
                            .aria_label("Reloaded")
                            .text_size(px(DETAIL_TEXT))
                            .text_color(rgb(MUTED))
                            .child("Reloaded")
                    }))
                    .children(self.settled_action(cx))
                    .child(
                        Button::new("file-reveal")
                            .ghost()
                            .icon(Icon::from(IconName::FolderOpen).size(px(ICON)))
                            .accessibility_label("Reveal in Files")
                            .tooltip("Reveal in Files")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.emit(RevealFile(view.relative.clone()))
                            })),
                    )
                    .child(
                        Button::new("file-reveal-finder")
                            .ghost()
                            .icon(Icon::from(IconName::FolderOpen).size(px(ICON)))
                            .accessibility_label("Reveal in Finder")
                            .tooltip("Reveal in Finder")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.reveal_path(view.disk_path());
                            })),
                    )
                    .child(
                        Button::new("file-open-editor")
                            .ghost()
                            .icon(Icon::from(IconName::ExternalLink).size(px(ICON)))
                            .accessibility_label("Open in editor")
                            .tooltip("Open in editor")
                            .on_click(cx.listener(|view, _, _, cx| view.open_editor(cx))),
                    )
                    .children(
                        self.error.clone().map(|error| {
                            crate::ui::kit::ErrorMark::new("file-viewer-error", error)
                        }),
                    )
                    .child(
                        Button::new("file-copy-path")
                            .ghost()
                            .icon(Icon::from(IconName::Copy).size(px(ICON)))
                            .accessibility_label("Copy path")
                            .tooltip("Copy path")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    view.path.to_string_lossy().into_owned(),
                                ))
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    use std::{cell::RefCell, rc::Rc};

    struct Host {
        view: Entity<Viewer>,
        width: Pixels,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).h(px(350.)).child(self.view.clone())
        }
    }

    #[gpui_kit::test]
    fn text_and_image_headers_use_one_row_and_collapse_leading_directories(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        for extension in ["rs", "png"] {
            let name = format!("files_panel.{extension}");
            let relative = format!("app/src/ui/{name}");
            let slot = Rc::new(RefCell::new(None));
            let saved = slot.clone();
            let window = cx.open_window(size(px(900.), px(400.)), |window, cx| {
                let view = cx.new(|cx| {
                    let mut view = Viewer::new(
                        PathBuf::from("/repo").join(&relative),
                        relative.clone(),
                        "source".into(),
                        window,
                        cx,
                    );
                    if extension == "png" {
                        view.watch(window, cx);
                    }
                    view
                });
                let host = cx.new(|_| Host {
                    view,
                    width: px(850.),
                });
                saved.replace(Some(host.clone()));
                gpui_kit::base::Root::new(host, window, cx)
            });
            let host = slot.borrow_mut().take().unwrap();
            for width in [850., 240., 850.] {
                host.update(cx, |host, cx| {
                    host.width = px(width);
                    cx.notify();
                });
                for _ in 0..3 {
                    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                        .unwrap();
                }
                cx.update_window(window.into(), |_, window, cx| {
                    let header = window.find("file-header").bounds();
                    assert_eq!(header.size.height, px(ROW));
                    assert_eq!(
                        window.find("file-header-actions").bounds().size.height,
                        window.find("file-reveal").bounds().size.height
                    );
                    assert_eq!(
                        window.find("file-breadcrumb-filename").label(),
                        Some(name.as_str())
                    );
                    assert!(
                        window.find("file-breadcrumb-filename").bounds().right()
                            <= window.find("file-header-actions").bounds().left()
                    );
                    assert!(
                        window.find("file-breadcrumb-filename").bounds().size.height <= px(ROW)
                    );
                    assert_eq!(
                        window.find("file-reveal").bounds().origin.y,
                        window.find("file-copy-path").bounds().origin.y
                    );
                    assert_eq!(
                        window.try_find("file-breadcrumb-ellipsis").is_some(),
                        width == 240.
                    );
                    assert_eq!(
                        window.try_find("file-breadcrumb-0").is_some(),
                        width != 240.
                    );
                    assert!(window.try_find("settled-file-banner").is_none());
                    assert!(window.try_find("file-open-main").is_none());
                    window.click("file-copy-path", cx);
                    assert_eq!(
                        cx.read_from_clipboard().unwrap().text().as_deref(),
                        Some(format!("/repo/{relative}").as_str())
                    );
                })
                .unwrap();
            }
        }
    }
}
