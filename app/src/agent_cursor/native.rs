use super::model::{Frame, visibility};
use ::objc2::{
    Encode, Encoding, class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
};

#[path = "text.rs"]
mod text;
#[path = "windows.rs"]
mod windows;

#[repr(C)]
struct Path {
    _opaque: [u8; 0],
}
unsafe impl ::objc2::RefEncode for Path {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGPath", &[]));
}
#[repr(C)]
struct Color {
    _opaque: [u8; 0],
}
unsafe impl ::objc2::RefEncode for Color {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: f64,
    y: f64,
}
unsafe impl Encode for Point {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[Encoding::Double, Encoding::Double]);
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Size {
    width: f64,
    height: f64,
}
unsafe impl Encode for Size {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[Encoding::Double, Encoding::Double]);
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    origin: Point,
    size: Size,
}
unsafe impl Encode for Rect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
}
fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        origin: Point { x, y },
        size: Size { width, height },
    }
}
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPathCreateMutable() -> *const Path;
    fn CGPathAddLines(
        path: *const Path,
        transform: *const c_void,
        points: *const Point,
        count: usize,
    );
    fn CGPathCloseSubpath(path: *const Path);
    fn CGPathAddEllipseInRect(path: *const Path, transform: *const c_void, rect: Rect);
    fn CGPathRelease(path: *const Path);
    fn CGColorCreateGenericRGB(r: f64, g: f64, b: f64, a: f64) -> *const Color;
    fn CGColorRelease(color: *const Color);
}

pub struct Overlay {
    panels: RefCell<HashMap<(u32, u32), Panel>>,
}
impl Overlay {
    pub fn new() -> Option<Self> {
        Some(Self {
            panels: RefCell::new(HashMap::new()),
        })
    }
    pub fn draw(&self, frames: &[Frame]) {
        let mut panels = self.panels.borrow_mut();
        panels
            .retain(|&(window, pid), _| frames.iter().any(|f| (f.window, f.pid) == (window, pid)));
        let own: Vec<_> = panels.values().map(Panel::id).collect();
        let windows = windows::list().map(|windows| {
            windows
                .into_iter()
                .filter(|w| !own.contains(&w.id))
                .collect::<Vec<_>>()
        });
        let mut groups: HashMap<(u32, u32), Vec<&Frame>> = HashMap::new();
        for frame in frames {
            if windows.as_ref().is_some_and(|windows| {
                visibility::visible(windows, frame.window, frame.pid, frame.action_point)
                    && visibility::visible(windows, frame.window, frame.pid, (frame.x, frame.y))
            }) {
                groups
                    .entry((frame.window, frame.pid))
                    .or_default()
                    .push(frame);
            }
        }
        for (key, panel) in panels.iter() {
            if !groups.contains_key(key) {
                panel.hide();
            }
        }
        for ((window, pid), frames) in groups {
            if let std::collections::hash_map::Entry::Vacant(entry) = panels.entry((window, pid))
                && let Some(panel) = Panel::new()
            {
                entry.insert(panel);
            }
            if let Some(panel) = panels.get(&(window, pid)) {
                panel.draw(&frames, window);
            }
        }
    }
}

struct Panel {
    panel: Retained<AnyObject>,
    layer: Retained<AnyObject>,
    fallback: Cell<bool>,
    checked_order: Cell<bool>,
    font: text::Font,
}
impl Panel {
    fn new() -> Option<Self> {
        let font = text::Font::new()?;
        unsafe {
            let allocated: ::objc2::rc::Allocated<AnyObject> = msg_send![class!(NSPanel), alloc];
            let panel: Option<Retained<AnyObject>> = msg_send![allocated,
                initWithContentRect: rect(0., 0., 1., 1.), styleMask: 128usize, backing: 2usize, defer: Bool::NO];
            let panel = panel?;
            let clear: Retained<AnyObject> = msg_send![class!(NSColor), clearColor];
            let _: () = msg_send![&panel, setOpaque: Bool::NO];
            let _: () = msg_send![&panel, setBackgroundColor: &*clear];
            let _: () = msg_send![&panel, setHasShadow: Bool::NO];
            let _: () = msg_send![&panel, setIgnoresMouseEvents: Bool::YES];
            let _: () = msg_send![&panel, setHidesOnDeactivate: Bool::NO];
            let _: () = msg_send![&panel, setReleasedWhenClosed: Bool::NO];
            let _: () = msg_send![&panel, setLevel: 0isize];
            let _: () = msg_send![&panel, setCollectionBehavior: (1usize | 64 | 256)];
            let content: Retained<AnyObject> = msg_send![&panel, contentView];
            let _: () = msg_send![&content, setWantsLayer: Bool::YES];
            let _: () = msg_send![&content, setAccessibilityElement: Bool::NO];
            let layer: Retained<AnyObject> = msg_send![&content, layer];
            Some(Self {
                panel,
                layer,
                fallback: Cell::new(false),
                checked_order: Cell::new(false),
                font,
            })
        }
    }
    fn id(&self) -> u32 {
        let id: isize = unsafe { msg_send![&self.panel, windowNumber] };
        id as u32
    }
    fn hide(&self) {
        unsafe {
            let _: () = msg_send![&self.panel, orderOut: std::ptr::null::<AnyObject>()];
        }
    }
    fn draw(&self, frames: &[&Frame], target: u32) {
        unsafe {
            if frames.is_empty() {
                self.hide();
                return;
            }
            let screens: Retained<AnyObject> = msg_send![class!(NSScreen), screens];
            let count: usize = msg_send![&screens, count];
            if count == 0 {
                self.hide();
                return;
            }
            let primary: Retained<AnyObject> = msg_send![&screens, objectAtIndex: 0usize];
            let primary_frame: Rect = msg_send![&primary, frame];
            let primary_top = primary_frame.origin.y + primary_frame.size.height;
            let left = frames
                .iter()
                .map(|f| f.x - 32.)
                .fold(f64::INFINITY, f64::min);
            let right = frames
                .iter()
                .map(|f| f.x + 220.)
                .fold(f64::NEG_INFINITY, f64::max);
            let top = frames
                .iter()
                .map(|f| f.y - 32.)
                .fold(f64::INFINITY, f64::min);
            let bottom = frames
                .iter()
                .map(|f| f.y + 40.)
                .fold(f64::NEG_INFINITY, f64::max);
            let bounds = rect(left, primary_top - bottom, right - left, bottom - top);
            let _: () = msg_send![&self.panel, setFrame: bounds, display: Bool::NO];
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: Bool::YES];
            let layers: Retained<AnyObject> = msg_send![class!(NSMutableArray), array];
            for frame in frames {
                let group: Retained<AnyObject> = msg_send![class!(CALayer), layer];
                let _: () = msg_send![&group, setPosition: Point { x: frame.x-bounds.origin.x, y: primary_top-frame.y-bounds.origin.y }];
                let _: () = msg_send![&group, setOpacity: frame.opacity as f32];
                let color = task_color(&frame.task);
                let fill = CGColorCreateGenericRGB(color.0, color.1, color.2, 1.);
                let ink = CGColorCreateGenericRGB(0.08, 0.08, 0.09, 1.);
                let cursor: Retained<AnyObject> = msg_send![class!(CAShapeLayer), layer];
                let path = CGPathCreateMutable();
                let points = [
                    (0., 0.),
                    (0., -23.),
                    (6., -17.),
                    (10., -26.),
                    (14., -24.),
                    (10., -15.),
                    (18., -15.),
                ]
                .map(|(x, y)| Point { x, y });
                CGPathAddLines(path, std::ptr::null(), points.as_ptr(), points.len());
                CGPathCloseSubpath(path);
                let _: () = msg_send![&cursor, setPath: path];
                let _: () = msg_send![&cursor, setFillColor: fill];
                let _: () = msg_send![&cursor, setStrokeColor: ink];
                let _: () = msg_send![&cursor, setLineWidth: 1.5f64];
                CGPathRelease(path);
                let _: () = msg_send![&group, addSublayer: &*cursor];
                if frame.pulse < 1. {
                    let ring: Retained<AnyObject> = msg_send![class!(CAShapeLayer), layer];
                    let path = CGPathCreateMutable();
                    let radius = 8. + frame.pulse * 22.;
                    CGPathAddEllipseInRect(
                        path,
                        std::ptr::null(),
                        rect(-radius, -radius, radius * 2., radius * 2.),
                    );
                    let _: () = msg_send![&ring, setPath: path];
                    let _: () = msg_send![&ring, setFillColor: std::ptr::null::<Color>()];
                    let _: () = msg_send![&ring, setStrokeColor: fill];
                    let _: () = msg_send![&ring, setLineWidth: 2f64];
                    let _: () = msg_send![&ring, setOpacity: (1.-frame.pulse) as f32];
                    let _: () = msg_send![&group, addSublayer: &*ring];
                    CGPathRelease(path);
                }
                let label: Retained<AnyObject> = msg_send![class!(CATextLayer), layer];
                let (text, width) = self.font.layout(&frame.label);
                let text = ::objc2_foundation::NSString::from_str(&text);
                let _: () = msg_send![&label, setString: &*text];
                let _: () = msg_send![&label, setFont: self.font.raw()];
                let _: () = msg_send![&label, setFontSize: text::FONT_SIZE];
                let _: () = msg_send![&label, setWrapped: Bool::NO];
                let mode = ::objc2_foundation::NSString::from_str("middle");
                let _: () = msg_send![&label, setTruncationMode: &*mode];
                let _: () = msg_send![&label, setForegroundColor: ink];
                let _: () = msg_send![&label, setBackgroundColor: fill];
                let _: () = msg_send![&label, setContentsScale: 2f64];
                let _: () = msg_send![&label, setCornerRadius: 4f64];
                let _: () = msg_send![&label, setFrame: rect(19., -34., width, 18.)];
                let _: () = msg_send![&group, addSublayer: &*label];
                let _: () = msg_send![&layers, addObject: &*group];
                CGColorRelease(fill);
                CGColorRelease(ink);
            }
            let _: () = msg_send![&self.layer, setSublayers: &*layers];
            let _: () = msg_send![class!(CATransaction), commit];
            if !self.fallback.get() {
                let _: () =
                    msg_send![&self.panel, orderWindow: 1isize, relativeTo: target as isize];
                if !self.checked_order.replace(true) {
                    let above = windows::list().is_some_and(|windows| {
                        windows
                            .windows(2)
                            .any(|pair| pair[0].id == self.id() && pair[1].id == target)
                    });
                    if !above {
                        self.fallback.set(true);
                        let _: () = msg_send![&self.panel, setLevel: 3isize];
                        eprintln!(
                            "treadle: cursor relative ordering unavailable; using visibility-guarded floating panel"
                        );
                    }
                }
            }
            if self.fallback.get() {
                let _: () = msg_send![&self.panel, orderFrontRegardless];
            }
        }
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![&self.panel, close];
        }
    }
}
fn task_color(task: &str) -> (f64, f64, f64) {
    let palette = [
        crate::theme::ACCENT,
        crate::theme::GREEN,
        crate::theme::AMBER,
    ];
    let index = task.bytes().fold(0usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte as usize)
    });
    let color = palette[index % palette.len()];
    (
        ((color >> 16) & 255) as f64 / 255.,
        ((color >> 8) & 255) as f64 / 255.,
        (color & 255) as f64 / 255.,
    )
}
