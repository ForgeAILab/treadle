use crate::theme::*;
use gpui_kit::*;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug)]
pub struct OpenImages {
    pub path: PathBuf,
    pub group: Vec<PathBuf>,
}

pub struct Viewer {
    pub path: PathBuf,
    pub group: Vec<PathBuf>,
    focus: FocusHandle,
    zoom: Zoom,
    drag: Option<Point<Pixels>>,
    image: Option<Arc<RenderImage>>,
    original: Option<Image>,
    error: Option<String>,
    bounds: Bounds<Pixels>,
    load: Option<Task<()>>,
    watcher: Option<Task<()>>,
}

#[derive(Default)]
struct Zoom {
    scale: Option<f32>,
    pan: Point<Pixels>,
}
impl Zoom {
    fn scale(&self, natural: Size<Pixels>, pane: Size<Pixels>) -> f32 {
        self.scale.unwrap_or_else(|| fit(natural, pane))
    }
    fn clamp_pan(&mut self, natural: Size<Pixels>, pane: Size<Pixels>) {
        let scale = self.scale(natural, pane);
        let x = ((natural.width * scale - pane.width) / 2.).max(px(0.));
        let y = ((natural.height * scale - pane.height) / 2.).max(px(0.));
        self.pan.x = self.pan.x.clamp(-x, x);
        self.pan.y = self.pan.y.clamp(-y, y);
    }
    fn around(
        &mut self,
        factor: f32,
        pointer: Point<Pixels>,
        natural: Size<Pixels>,
        pane: Size<Pixels>,
    ) {
        let old = self.scale(natural, pane).max(0.001);
        let next = (old * factor).clamp(0.01, 32.);
        let anchor = point(pointer.x - pane.width / 2., pointer.y - pane.height / 2.);
        self.pan = point(
            anchor.x - (anchor.x - self.pan.x) * (next / old),
            anchor.y - (anchor.y - self.pan.y) * (next / old),
        );
        self.scale = Some(next);
        self.clamp_pan(natural, pane);
    }
    fn toggle(&mut self) {
        self.scale = if self.scale.is_none() { Some(1.) } else { None };
        self.pan = Point::default();
    }
    fn label(&self) -> String {
        self.scale
            .map(|scale| format!("{:.0}%", scale * 100.))
            .unwrap_or_else(|| "Fit".into())
    }
}

pub fn format(path: &std::path::Path) -> Option<ImageFormat> {
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "gif" => ImageFormat::Gif,
            "svg" => ImageFormat::Svg,
            "webp" => ImageFormat::Webp,
            _ => return None,
        },
    )
}

pub fn fit(image: Size<Pixels>, pane: Size<Pixels>) -> f32 {
    (f32::from(pane.width) / f32::from(image.width).max(1.))
        .min(f32::from(pane.height) / f32::from(image.height).max(1.))
        .clamp(0., 1.)
}

impl Viewer {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            group: vec![path.clone()],
            path,
            focus: cx.focus_handle(),
            zoom: Zoom::default(),
            drag: None,
            image: None,
            original: None,
            error: None,
            bounds: Bounds::default(),
            load: None,
            watcher: None,
        };
        view.reload(cx);
        view.watcher = Some(cx.spawn(async move |view, cx| {
            let mut previous = None;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(750))
                    .await;
                let Ok(path) = view.update(cx, |view, _| view.path.clone()) else {
                    break;
                };
                let checked = path.clone();
                let updates =
                    crate::settings::background(move || Ok(crate::file_data::stamp(&checked).ok()));
                let Ok(Ok(stamp)) = updates.recv().await else {
                    break;
                };
                if previous.as_ref() != Some(&(path.clone(), stamp)) {
                    previous = Some((path.clone(), stamp));
                    if view
                        .update(cx, |view, cx| {
                            if view.path == path {
                                view.reload(cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }));
        view
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }
    pub fn set_group(&mut self, path: PathBuf, group: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.group = group.into_iter().fold(Vec::new(), |mut paths, path| {
            if !paths.contains(&path) {
                paths.push(path);
            }
            paths
        });
        if !self.group.contains(&path) {
            self.group.push(path.clone());
        }
        if self.path != path {
            self.path = path;
            self.zoom = Zoom::default();
            self.reload(cx);
        }
        cx.notify();
    }
    fn page(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.group.len() < 2 {
            return;
        }
        let index = self
            .group
            .iter()
            .position(|path| path == &self.path)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % self.group.len()
        } else {
            (index + self.group.len() - 1) % self.group.len()
        };
        self.path = self.group[next].clone();
        self.zoom = Zoom::default();
        self.reload(cx);
        cx.notify();
    }
    fn natural(&self) -> Size<Pixels> {
        self.image
            .as_ref()
            .map(|image| image.size(0).map(|v| px(v.0 as f32)))
            .unwrap_or_default()
    }
    fn zoom_at(&mut self, factor: f32, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.image.is_none() {
            return;
        }
        self.zoom.around(
            factor,
            position - self.bounds.origin,
            self.natural(),
            self.bounds.size,
        );
        cx.notify();
    }
    pub fn copy_image(&self, cx: &mut App) {
        if let Some(image) = &self.original {
            cx.write_to_clipboard(ClipboardItem::new_image(image));
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let path = self.path.clone();
        let svg = cx.svg_renderer();
        let result = crate::settings::background(move || {
            let bytes = std::fs::read(&path).map_err(|_| "Image not found")?;
            let image = Image::from_bytes(format(&path).ok_or("Cannot preview this image")?, bytes);
            let decoded = image
                .to_image_data(svg)
                .map_err(|_| "Cannot preview this image")?;
            Ok((image, decoded))
        });
        self.load = Some(cx.spawn(async move |view, cx| {
            if let Ok(result) = result.recv().await {
                let _ = view.update(cx, |view, cx| {
                    match result {
                        Ok((original, image)) => {
                            view.original = Some(original);
                            view.image = Some(image);
                        }
                        Err(error) => {
                            view.image = None;
                            view.original = None;
                            view.error = Some(error);
                        }
                    }
                    cx.notify();
                });
            }
        }));
    }
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .id("image-viewer")
            .test_support()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BACKGROUND))
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let handled = if key.modifiers.platform {
                    match key.key.as_str() {
                        "+" | "=" => {
                            view.zoom_at(1.25, view.bounds.center(), cx);
                            true
                        }
                        "-" => {
                            view.zoom_at(0.8, view.bounds.center(), cx);
                            true
                        }
                        "0" => {
                            view.zoom.toggle();
                            cx.notify();
                            true
                        }
                        _ => false,
                    }
                } else if key.modifiers == Modifiers::default()
                    && matches!(key.key.as_str(), "left" | "right")
                    && view.group.len() > 1
                {
                    view.page(key.key == "right", cx);
                    true
                } else {
                    false
                };
                if handled {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_pinch(cx.listener(|view, event: &PinchEvent, _, cx| {
                view.zoom_at((1. + event.delta).max(0.01), event.position, cx);
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(ROW));
                if event.modifiers.platform {
                    view.zoom_at((f32::from(delta.y) * 0.01).exp(), event.position, cx);
                } else {
                    view.zoom.pan += delta;
                    view.zoom.clamp_pan(view.natural(), view.bounds.size);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    view.focus.focus(window, cx);
                    view.drag = Some(event.position);
                }),
            )
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                if event.dragging()
                    && let Some(previous) = view.drag.replace(event.position)
                {
                    view.zoom.pan += event.position - previous;
                    view.zoom.clamp_pan(view.natural(), view.bounds.size);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.drag = None),
            );
        if let Some(image) = &self.image {
            let natural = image.size(0).map(|v| px(v.0 as f32));
            self.zoom.clamp_pan(natural, self.bounds.size);
            let scale = self.zoom.scale(natural, self.bounds.size);
            let displayed = natural.map(|v| v * scale);
            body = body.child(
                img(image.clone())
                    .absolute()
                    .left((self.bounds.size.width - displayed.width) / 2. + self.zoom.pan.x)
                    .top((self.bounds.size.height - displayed.height) / 2. + self.zoom.pan.y)
                    .w(displayed.width)
                    .h(displayed.height),
            );
        } else if let Some(error) = self.error.clone() {
            let path = self.path.to_string_lossy().into_owned();
            body = body.child(
                div()
                    .id("image-status")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(path.clone())
                    .p(px(SPACE_3))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(MUTED))
                    .child(div().min_w_0().truncate().child(path))
                    .child(crate::ui::kit::ErrorMark::new("image-error", error)),
            );
        } else {
            body = body.child(
                div()
                    .id("image-status")
                    .test_support()
                    .role(Role::Label)
                    .aria_label("Loading image…")
                    .p(px(SPACE_3))
                    .text_color(rgb(MUTED))
                    .child("Loading image…"),
            );
        }
        let view = cx.weak_entity();
        body = body.child(
            canvas(
                move |bounds, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if view.bounds != bounds {
                            view.bounds = bounds;
                            cx.notify();
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let paging = (self.group.len() > 1).then(|| {
            format!(
                "{} / {}",
                self.group
                    .iter()
                    .position(|path| path == &self.path)
                    .unwrap_or(0)
                    + 1,
                self.group.len()
            )
        });
        body.child(
            div()
                .absolute()
                .bottom(px(SPACE_2))
                .right(px(SPACE_2))
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .bg(rgb(BACKGROUND))
                .text_size(px(SMALL_TEXT))
                .text_color(rgb(MUTED))
                .children(paging.map(|label| {
                    div()
                        .id("image-page")
                        .test_support()
                        .aria_label(label.clone())
                        .child(label)
                }))
                .child(
                    gpui_cn::Button::new("image-zoom")
                        .ghost()
                        .text_size(px(SMALL_TEXT))
                        .text_color(rgb(MUTED))
                        .label(self.zoom.label())
                        .accessibility_label("Toggle Fit and Actual size (⌘0)")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.zoom.toggle();
                            view.focus.focus(window, cx);
                            cx.notify();
                        })),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn fit_contains_and_never_upscales() {
        assert_eq!(fit(size(px(200.), px(100.)), size(px(800.), px(600.))), 1.);
        assert_eq!(
            fit(size(px(2000.), px(1000.)), size(px(800.), px(600.))),
            0.4
        );
        assert_eq!(
            fit(size(px(100.), px(1000.)), size(px(800.), px(600.))),
            0.6
        );
    }

    #[test]
    fn zoom_anchors_the_pointer_and_pan_stays_in_bounds() {
        let natural = size(px(2000.), px(1000.));
        let pane = size(px(800.), px(400.));
        let mut zoom = Zoom::default();
        zoom.toggle();
        assert_eq!(zoom.scale, Some(1.));
        let pointer = point(px(500.), px(250.));
        zoom.around(1.5, pointer, natural, pane);
        assert_eq!(zoom.label(), "150%");
        assert_eq!(zoom.pan, point(px(-50.), px(-25.)));
        zoom.pan = point(px(10000.), px(-10000.));
        zoom.clamp_pan(natural, pane);
        assert_eq!(zoom.pan, point(px(1100.), px(-550.)));
        zoom.toggle();
        assert_eq!(zoom.label(), "Fit");
        assert_eq!(zoom.pan, Point::default());
        assert_eq!(zoom.scale(natural, pane), 0.4);
    }

    #[gpui_kit::test]
    fn paging_keeps_the_current_image_until_the_next_decode_finishes(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/fixtures/review-status/report-reviewing.png");
        let second = path.with_file_name("report-review-off.png");
        let first_bytes = std::fs::read(&path).unwrap();
        let next_bytes = std::fs::read(&second).unwrap();
        assert_ne!(first_bytes, next_bytes);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(800.), px(500.)), |window, cx| {
            let viewer = cx.new(|cx| {
                let mut viewer = Viewer::new(path.clone(), cx);
                viewer.set_group(path.clone(), vec![path.clone(), second.clone()], cx);
                viewer
            });
            saved.replace(Some(viewer.clone()));
            gpui_kit::base::Root::new(viewer, window, cx)
        });
        let viewer = slot.borrow_mut().take().unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("image-status").label(), Some("Loading image…"));
        })
        .unwrap();
        for _ in 0..200 {
            cx.run_until_parked();
            if viewer.read_with(cx, |view, _| view.image.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let first = viewer.read_with(cx, |view, _| view.image.clone().unwrap());
        cx.update_window(window.into(), |_, window, cx| {
            viewer.read(cx).focus_handle().focus(window, cx);
            window.render_frame(cx);
            window.press("right", cx);
            assert_eq!(viewer.read(cx).path, second);
            assert!(Arc::ptr_eq(viewer.read(cx).image.as_ref().unwrap(), &first));
            assert_eq!(
                viewer.read(cx).original.as_ref().unwrap().bytes(),
                first_bytes
            );
            window.render_frame(cx);
            assert!(window.try_find("image-status").is_none());
        })
        .unwrap();
        for _ in 0..200 {
            cx.run_until_parked();
            if viewer.read_with(cx, |view, _| {
                view.original
                    .as_ref()
                    .is_some_and(|image| image.bytes() == next_bytes)
            }) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        viewer.read_with(cx, |view, _| {
            assert!(!Arc::ptr_eq(view.image.as_ref().unwrap(), &first));
            assert_eq!(view.original.as_ref().unwrap().bytes(), next_bytes);
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("image-status").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn image_shortcuts_page_the_group_and_toggle_zoom(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        cx.background_executor.allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs/fixtures/review-status/report-reviewing.png");
        let second = path.with_file_name("report-review-off.png");
        assert!(second.is_file());
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(800.), px(500.)), |window, cx| {
            let viewer = cx.new(|cx| {
                let mut view = Viewer::new(path.clone(), cx);
                view.set_group(path.clone(), vec![path.clone(), second.clone()], cx);
                view
            });
            saved.replace(Some(viewer.clone()));
            gpui_kit::base::Root::new(viewer, window, cx)
        });
        let viewer = slot.borrow_mut().take().unwrap();
        for _ in 0..200 {
            cx.run_until_parked();
            if viewer.read_with(cx, |view, _| view.image.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(viewer.read_with(cx, |view, _| view.image.is_some()));
        cx.update_window(window.into(), |_, window, cx| {
            viewer.read(cx).focus_handle().focus(window, cx);
            window.render_frame(cx);
            window.render_frame(cx);
            assert_eq!(window.find("image-page").label(), Some("1 / 2"));
            window.press("cmd-0", cx);
            assert_eq!(viewer.read(cx).zoom.scale, Some(1.));
            window.press("cmd-=", cx);
            assert_eq!(viewer.read(cx).zoom.label(), "125%");
            window.press("cmd--", cx);
            assert_eq!(viewer.read(cx).zoom.label(), "100%");
            window.press("cmd-0", cx);
            assert_eq!(viewer.read(cx).zoom.label(), "Fit");
            viewer.update(cx,|view,cx| view.copy_image(cx));
            let clipboard=cx.read_from_clipboard().unwrap();
            assert!(matches!(clipboard.entries(),[ClipboardEntry::Image(image)] if image.bytes() == std::fs::read(&path).unwrap()));
            window.press("right", cx);
            assert_eq!(viewer.read(cx).path, second);
            window.render_frame(cx);
            assert_eq!(window.find("image-page").label(), Some("2 / 2"));
            window.press("left", cx);
            assert_eq!(viewer.read(cx).path, path);
            viewer.update(cx, |view, cx| {
                view.set_group(path.clone(), vec![path.clone()], cx)
            });
            window.render_frame(cx);
            assert!(window.try_find("image-page").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn missing_image_has_a_visible_path(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
        });
        cx.background_executor.allow_parking();
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let saved = slot.clone();
        let window = cx.open_window(size(px(500.), px(400.)), |window, cx| {
            let viewer = cx.new(|cx| Viewer::new("/missing/t167-image.png".into(), cx));
            saved.replace(Some(viewer.clone()));
            gpui_kit::base::Root::new(viewer, window, cx)
        });
        let viewer = slot.borrow_mut().take().unwrap();
        for _ in 0..100 {
            cx.run_until_parked();
            if viewer.read_with(cx, |view, _| view.error.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(
            viewer
                .read_with(cx, |view, _| view.error.clone())
                .as_deref(),
            Some("Image not found")
        );
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("image-viewer").is_some());
        })
        .unwrap();
    }
}
