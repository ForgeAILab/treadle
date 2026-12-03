use super::*;
use anyhow::{Context, ensure};
use std::ffi::{c_char, c_void};
use std::ptr;
type Ref = *const c_void;
mod pixels;
mod skylight;
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Size {
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
    static kCGWindowOwnerPID: Ref;
    static kCGWindowOwnerName: Ref;
    static kCGWindowNumber: Ref;
    static kCGWindowName: Ref;
    static kCGWindowLayer: Ref;
    static kCGWindowBounds: Ref;
    static kCGWindowIsOnscreen: Ref;
}
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Ref);
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: isize, value: *mut c_void) -> bool;
    fn CFStringGetCString(string: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> bool;
    fn CFStringCreateWithCString(allocator: Ref, string: *const c_char, encoding: u32) -> Ref;
}
struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}
fn string(value: Ref) -> String {
    if value.is_null() {
        return String::new();
    }
    let mut bytes = vec![0i8; 16384];
    if unsafe { CFStringGetCString(value, bytes.as_mut_ptr(), bytes.len() as isize, 0x08000100) } {
        unsafe { std::ffi::CStr::from_ptr(bytes.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    } else {
        String::new()
    }
}
fn cfstr(value: &str) -> Owned {
    let value = std::ffi::CString::new(value.replace('\0', "")).unwrap();
    Owned(unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), 0x08000100) })
}
fn number(dict: Ref, key: Ref) -> f64 {
    let value = unsafe { CFDictionaryGetValue(dict, key) };
    let mut result = 0.;
    if !value.is_null() {
        unsafe { CFNumberGetValue(value, 6, (&mut result as *mut f64).cast()) };
    }
    result
}
pub fn screen_recording_preflight() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}
pub fn accessibility() -> bool {
    unsafe { AXIsProcessTrusted() }
}
fn permissions() -> Permissions {
    Permissions::new(
        if screen_recording_preflight() {
            super::super::ScreenRecordingState::Granted
        } else {
            super::super::ScreenRecordingState::Denied
        },
        accessibility(),
    )
}
pub fn windows() -> Result<Vec<Window>> {
    let list = Owned(unsafe { CGWindowListCopyWindowInfo(16, 0) });
    ensure!(
        !list.0.is_null(),
        "cannot list windows in this macOS session"
    );
    let (x, y, width, height) = (cfstr("X"), cfstr("Y"), cfstr("Width"), cfstr("Height"));
    let mut out = vec![];
    for i in 0..unsafe { CFArrayGetCount(list.0) } {
        unsafe {
            let dict = CFArrayGetValueAtIndex(list.0, i);
            if number(dict, kCGWindowLayer) != 0. {
                continue;
            }
            let bounds = CFDictionaryGetValue(dict, kCGWindowBounds);
            if bounds.is_null() {
                continue;
            }
            let window = Window {
                id: number(dict, kCGWindowNumber) as u32,
                pid: number(dict, kCGWindowOwnerPID) as u32,
                app: string(CFDictionaryGetValue(dict, kCGWindowOwnerName)),
                title: string(CFDictionaryGetValue(dict, kCGWindowName)),
                x: number(bounds, x.0),
                y: number(bounds, y.0),
                width: number(bounds, width.0),
                height: number(bounds, height.0),
                frontmost: number(dict, kCGWindowOwnerPID) as u32 == front_pid(),
                onscreen: {
                    let value = CFDictionaryGetValue(dict, kCGWindowIsOnscreen);
                    !value.is_null() && CFBooleanGetValue(value)
                },
            };
            if window.width > 1. && window.height > 1. {
                out.push(window);
            }
        }
    }
    out.sort_by_key(|window| !window.onscreen);
    Ok(out)
}
pub fn capture(window: &Window, path: &Path) -> Result<()> {
    window.require_onscreen()?;
    permissions().capture()?;
    crate::cua::capture::capture(window.id, path).map_err(anyhow::Error::msg)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessSerialNumber {
    high: u32,
    low: u32,
}
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCopyAttributeValue(element: Ref, name: Ref, value: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(element: Ref, name: Ref, value: Ref) -> i32;
    fn AXUIElementPerformAction(element: Ref, action: Ref) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Ref, timeout: f32) -> i32;
    fn AXValueGetValue(value: Ref, kind: u32, out: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> usize;
    fn GetFrontProcess(psn: *mut ProcessSerialNumber) -> i32;
    fn GetProcessForPID(pid: i32, psn: *mut ProcessSerialNumber) -> i32;
    fn SetFrontProcessWithOptions(psn: *const ProcessSerialNumber, options: u32) -> i32;
    fn GetProcessPID(psn: *const ProcessSerialNumber, pid: *mut i32) -> i32;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateMouseEvent(source: Ref, kind: u32, point: Point, button: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, code: u16, down: bool) -> Ref;
    fn CGEventCreateScrollWheelEvent(source: Ref, units: u32, count: u32, dy: i32, dx: i32) -> Ref;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventSetIntegerValueField(event: Ref, field: u32, value: i64);
    fn CGEventSetLocation(event: Ref, point: Point);
    fn CGEventPostToPid(pid: i32, event: Ref);
    fn CGEventPost(tap: u32, event: Ref);
    fn CGEventCreate(source: Ref) -> Ref;
    fn CGEventGetLocation(event: Ref) -> Point;
    fn CGEventGetType(event: Ref) -> u32;
    fn CGWarpMouseCursorPosition(point: Point) -> i32;
    fn CGEventKeyboardSetUnicodeString(event: Ref, length: usize, text: *const u16);
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFEqual(a: Ref, b: Ref) -> bool;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> bool;
    fn CFArrayGetTypeID() -> usize;
    static kCFBooleanTrue: Ref;
}
fn attribute(element: Ref, name: &str) -> Option<Owned> {
    let mut value = ptr::null();
    let error = unsafe { AXUIElementCopyAttributeValue(element, cfstr(name).0, &mut value) };
    if error == 0 && !value.is_null() {
        Some(Owned(value))
    } else {
        None
    }
}
fn ax_point(element: Ref) -> Option<Point> {
    let value = attribute(element, "AXPosition")?;
    let mut out = Point::default();
    (unsafe {
        CFGetTypeID(value.0) == AXValueGetTypeID()
            && AXValueGetValue(value.0, 1, (&mut out as *mut Point).cast())
    })
    .then_some(out)
}
fn ax_size(element: Ref) -> Option<Size> {
    let value = attribute(element, "AXSize")?;
    let mut size = Size::default();
    (unsafe {
        CFGetTypeID(value.0) == AXValueGetTypeID()
            && AXValueGetValue(value.0, 2, (&mut size as *mut Size).cast())
    })
    .then_some(size)
}
fn ax_window(window: &Window) -> Result<Owned> {
    permissions().input()?;
    let app = Owned(unsafe { AXUIElementCreateApplication(window.pid as i32) });
    ensure!(!app.0.is_null(), "cannot create AX application");
    unsafe { AXUIElementSetMessagingTimeout(app.0, 0.2) };
    let windows = attribute(app.0, "AXWindows").context(
        "app has no accessibility windows (Accessibility permission may require reopening Treadle)",
    )?;
    ensure!(
        unsafe { CFGetTypeID(windows.0) == CFArrayGetTypeID() },
        "invalid AXWindows"
    );
    let mut matched = None;
    for i in 0..unsafe { CFArrayGetCount(windows.0) } {
        let candidate = unsafe { CFArrayGetValueAtIndex(windows.0, i) };
        let position = ax_point(candidate);
        let title = attribute(candidate, "AXTitle")
            .map(|s| string(s.0))
            .unwrap_or_default();
        if position.is_some_and(|p| (p.x - window.x).abs() < 2. && (p.y - window.y).abs() < 2.)
            && ax_size(candidate).is_some_and(|s| {
                (s.width - window.width).abs() < 2. && (s.height - window.height).abs() < 2.
            })
            && (window.title.is_empty() || title == window.title)
        {
            ensure!(
                matched.is_none(),
                "more than one AX window matches window {}; move one of the overlapping windows before input",
                window.id
            );
            unsafe { CFRetain(candidate) };
            matched = Some(Owned(candidate));
        }
    }
    matched.with_context(|| {
        format!(
            "cannot match window {} to its accessibility window",
            window.id
        )
    })
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRetain(value: Ref) -> Ref;
    fn CFHash(value: Ref) -> usize;
}
fn ax_scalar(value: Ref) -> serde_json::Value {
    use serde_json::json;
    unsafe {
        let kind = CFGetTypeID(value);
        if kind == CFStringGetTypeID() {
            json!(string(value))
        } else if kind == CFBooleanGetTypeID() {
            json!(CFBooleanGetValue(value))
        } else if kind == CFNumberGetTypeID() {
            let mut number = 0f64;
            CFNumberGetValue(value, 6, (&mut number as *mut f64).cast());
            json!(number)
        } else {
            serde_json::Value::Null
        }
    }
}
pub struct Snapshot {
    root: Owned,
    elements: Vec<Element>,
}
struct Element {
    reference: Owned,
    role: String,
    label: String,
}
fn identity(element: Ref) -> (String, String) {
    let read = |name| {
        attribute(element, name)
            .map(|value| string(value.0))
            .unwrap_or_default()
    };
    let label = read("AXTitle");
    (
        read("AXRole"),
        if label.is_empty() {
            read("AXDescription")
        } else {
            label
        },
    )
}
// AXUIElement references are immutable CF objects. Service serializes all input
// and snapshot replacement; only AX messaging crosses the process boundary.
unsafe impl Send for Snapshot {}

impl Snapshot {
    fn element(&self, window: &Window, index: usize) -> Result<Ref> {
        use crate::cua::error::Failure;
        let stale = || {
            Failure::safe(
                "stale_element",
                "AX element identity or window changed; run cua ax again",
            )
        };
        let current = ax_window(window).map_err(|_| stale())?;
        ensure!(unsafe { CFEqual(current.0, self.root.0) }, stale());
        let saved = self.elements.get(index).ok_or_else(|| {
            Failure::safe(
                "element_not_found",
                "element index not in last cua ax snapshot",
            )
        })?;
        let element = saved.reference.0;
        let (role, label) = identity(element);
        ensure!(
            !role.is_empty() && role == saved.role && label == saved.label,
            stale()
        );
        if index != 0 {
            let owner = attribute(element, "AXWindow").ok_or_else(stale)?;
            ensure!(unsafe { CFEqual(owner.0, self.root.0) }, stale());
        }
        Ok(element)
    }
}

pub fn ax(window: &Window) -> Result<serde_json::Value> {
    snapshot(window).map(|(tree, _)| tree)
}
pub fn snapshot(window: &Window) -> Result<(serde_json::Value, Snapshot)> {
    snapshot_with_timeout(window, Duration::from_secs(5))
}
fn snapshot_with_timeout(
    window: &Window,
    timeout: Duration,
) -> Result<(serde_json::Value, Snapshot)> {
    let root = ax_window(window)?;
    let mut elements = Vec::new();
    let deadline = std::time::Instant::now() + timeout;
    fn visit(
        element: Ref,
        window: &Window,
        depth: usize,
        remaining: &mut usize,
        deadline: std::time::Instant,
        elements: &mut Vec<Element>,
    ) -> serde_json::Value {
        use serde_json::json;
        if depth > 40 || *remaining == 0 || std::time::Instant::now() >= deadline {
            return json!({"truncated": true});
        }
        *remaining -= 1;
        let mut node = serde_json::Map::new();
        node.insert("index".into(), json!(elements.len()));
        for (name, attr) in [
            ("role", "AXRole"),
            ("label", "AXTitle"),
            ("description", "AXDescription"),
            ("help", "AXHelp"),
            ("value", "AXValue"),
            ("focused", "AXFocused"),
        ] {
            if let Some(value) = attribute(element, attr) {
                let value = ax_scalar(value.0);
                if !value.is_null() {
                    node.insert(name.into(), value);
                }
            }
        }
        unsafe { CFRetain(element) };
        elements.push(Element {
            reference: Owned(element),
            role: node
                .get("role")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into(),
            label: node
                .get("label")
                .and_then(serde_json::Value::as_str)
                .filter(|label| !label.is_empty())
                .or_else(|| node.get("description").and_then(serde_json::Value::as_str))
                .unwrap_or_default()
                .into(),
        });
        if let (Some(origin), Some(size)) = (ax_point(element), attribute(element, "AXSize")) {
            let mut dimensions = Size::default();
            if unsafe {
                CFGetTypeID(size.0) == AXValueGetTypeID()
                    && AXValueGetValue(size.0, 2, (&mut dimensions as *mut Size).cast())
            } {
                node.insert("frame".into(), json!({"x": origin.x-window.x, "y": origin.y-window.y, "width": dimensions.width, "height": dimensions.height}));
            }
        }
        if let Some(children) = attribute(element, "AXChildren")
            .filter(|a| unsafe { CFGetTypeID(a.0) == CFArrayGetTypeID() })
        {
            let mut nodes = vec![];
            for i in 0..unsafe { CFArrayGetCount(children.0) } {
                if *remaining == 0 || std::time::Instant::now() >= deadline {
                    node.insert("truncated".into(), json!(true));
                    break;
                }
                nodes.push(visit(
                    unsafe { CFArrayGetValueAtIndex(children.0, i) },
                    window,
                    depth + 1,
                    remaining,
                    deadline,
                    elements,
                ));
            }
            node.insert("children".into(), json!(nodes));
        }
        serde_json::Value::Object(node)
    }
    let tree = activated_tree(
        || {
            elements.clear();
            let mut remaining = 4000;
            Ok(visit(
                root.0,
                window,
                0,
                &mut remaining,
                deadline,
                &mut elements,
            ))
        },
        || deadline.saturating_duration_since(std::time::Instant::now()),
        std::thread::sleep,
    )?;
    Ok((tree, Snapshot { root, elements }))
}
fn front_pid() -> u32 {
    let mut psn = ProcessSerialNumber::default();
    let mut pid = 0;
    unsafe {
        GetFrontProcess(&mut psn);
        GetProcessPID(&psn, &mut pid);
    }
    pid as u32
}
#[derive(Clone, Copy)]
enum Transport {
    Public,
    Authenticated,
    Session,
}
struct Events<'a> {
    window: &'a Window,
    transport: Transport,
}
impl Events<'_> {
    fn post(&self, event: Owned) -> Result<()> {
        ensure!(!event.0.is_null(), "cannot create input event");
        // Bind process events to the selected window. Session events must let
        // WindowServer resolve the window from the global location itself.
        if !matches!(self.transport, Transport::Session) {
            unsafe {
                CGEventSetIntegerValueField(event.0, 51, self.window.id as i64);
                CGEventSetIntegerValueField(event.0, 58, self.window.id as i64);
            }
        }
        match self.transport {
            Transport::Public => unsafe { CGEventPostToPid(self.window.pid as i32, event.0) },
            Transport::Authenticated => {
                let kind = unsafe { CGEventGetType(event.0) };
                let location = matches!(kind, 1..=7 | 22).then(|| {
                    let point = unsafe { CGEventGetLocation(event.0) };
                    (point.x - self.window.x, point.y - self.window.y)
                });
                skylight::post(self.window.pid, event.0, location)?;
            }
            Transport::Session => unsafe { CGEventPost(1, event.0) },
        }
        Ok(())
    }
    fn mouse(&self, kind: u32, point: Point, button: u32, count: i64) -> Result<()> {
        let event = Owned(unsafe { CGEventCreateMouseEvent(ptr::null(), kind, point, button) });
        ensure!(!event.0.is_null(), "cannot create mouse event");
        unsafe {
            CGEventSetFlags(event.0, 0);
            CGEventSetIntegerValueField(event.0, 1, count)
        };
        self.post(event)
    }
    fn keystroke(&self, code: u16, flags: u64) -> Result<()> {
        for down in [true, false] {
            let event = Owned(unsafe { CGEventCreateKeyboardEvent(ptr::null(), code, down) });
            ensure!(!event.0.is_null(), "cannot create keyboard event");
            unsafe { CGEventSetFlags(event.0, flags) };
            self.post(event)?;
        }
        Ok(())
    }
    fn send(&self, action: &Action, element: Option<Ref>) -> Result<()> {
        use crate::cua::{key, point, text_key};
        let to_point = |x, y| point(self.window, x, y).map(|(x, y)| Point { x, y });
        let element_point = || -> Result<Point> {
            let element = element.context("missing element")?;
            let p = ax_point(element).context("element has no position")?;
            let size = ax_size(element).context("element has no size")?;
            to_point(
                p.x - self.window.x + size.width / 2.,
                p.y - self.window.y + size.height / 2.,
            )
        };
        match action {
            Action::Click {
                x,
                y,
                right,
                double,
                ..
            } => {
                let p = if element.is_some() {
                    element_point()?
                } else {
                    to_point(x.context("missing x")?, y.context("missing y")?)?
                };
                let (down, up, button) = if *right { (3, 4, 1) } else { (1, 2, 0) };
                for count in 1..=if *double { 2 } else { 1 } {
                    self.mouse(down, p, button, count)?;
                    self.mouse(up, p, button, count)?;
                    std::thread::sleep(Duration::from_millis(40));
                }
            }
            Action::Scroll { x, y, dx, dy, .. } => {
                let p = if element.is_some() {
                    element_point()?
                } else {
                    to_point(*x, *y)?
                };
                let event =
                    Owned(unsafe { CGEventCreateScrollWheelEvent(ptr::null(), 0, 2, *dy, *dx) });
                ensure!(!event.0.is_null(), "cannot create scroll event");
                unsafe { CGEventSetLocation(event.0, p) };
                unsafe { CGEventSetFlags(event.0, 0) };
                self.post(event)?;
            }
            Action::Drag { x1, y1, x2, y2, .. } => {
                let a = to_point(*x1, *y1)?;
                let b = to_point(*x2, *y2)?;
                self.mouse(1, a, 0, 1)?;
                let result = (|| {
                    for i in 1..=20 {
                        let t = i as f64 / 20.;
                        self.mouse(
                            6,
                            Point {
                                x: a.x + (b.x - a.x) * t,
                                y: a.y + (b.y - a.y) * t,
                            },
                            0,
                            1,
                        )?;
                        std::thread::sleep(Duration::from_millis(12));
                    }
                    Ok(())
                })();
                let release = self.mouse(2, b, 0, 1);
                result.and(release)?;
            }
            Action::Key { combo, .. } => {
                if let Some(element) = element {
                    focus_element(element)?;
                }
                let (code, flags) = key(combo)?;
                self.keystroke(code, flags)?;
            }
            Action::Type { text, .. } => {
                if let Some(element) = element {
                    focus_element(element)?;
                    self.keystroke(0, 1 << 20)?;
                }
                if text.len() <= 256 && text.chars().all(|c| text_key(c).is_ok()) {
                    for c in text.chars() {
                        let (code, flags) = text_key(c)?;
                        self.keystroke(code, flags)?;
                        std::thread::sleep(Duration::from_millis(5));
                    }
                } else {
                    // Unicode event payloads leave the user's clipboard untouched.
                    for c in text.chars() {
                        let mut buffer = [0u16; 2];
                        let utf16 = c.encode_utf16(&mut buffer);
                        for down in [true, false] {
                            let event =
                                Owned(unsafe { CGEventCreateKeyboardEvent(ptr::null(), 0, down) });
                            ensure!(!event.0.is_null(), "cannot create Unicode event");
                            unsafe {
                                CGEventSetFlags(event.0, 0);
                                CGEventKeyboardSetUnicodeString(
                                    event.0,
                                    utf16.len(),
                                    utf16.as_ptr(),
                                )
                            };
                            self.post(event)?;
                        }
                    }
                }
            }
            _ => anyhow::bail!("not an input action"),
        }
        Ok(())
    }
}
fn focus_element(element: Ref) -> Result<()> {
    let error =
        unsafe { AXUIElementSetAttributeValue(element, cfstr("AXFocused").0, kCFBooleanTrue) };
    ensure!(error == 0, "cannot focus AX element ({error})");
    Ok(())
}

fn verification_region(window: &Window, action: &Action, element: Option<Ref>) -> pixels::Rect {
    let frame = |element| {
        ax_point(element)
            .zip(ax_size(element))
            .map(|(p, size)| pixels::Rect {
                origin: Point {
                    x: p.x - window.x,
                    y: p.y - window.y,
                },
                size,
            })
    };
    if let Some(region) = element.and_then(frame) {
        return region;
    }
    if matches!(action, Action::Type { .. } | Action::Key { .. }) {
        let app = Owned(unsafe { AXUIElementCreateApplication(window.pid as i32) });
        if let Some(region) =
            attribute(app.0, "AXFocusedUIElement").and_then(|element| frame(element.0))
        {
            return region;
        }
    }
    if let Action::Drag { x1, y1, x2, y2, .. } = action {
        return pixels::Rect {
            origin: Point {
                x: x1.min(*x2) - 8.,
                y: y1.min(*y2) - 8.,
            },
            size: Size {
                width: (x1 - x2).abs() + 16.,
                height: (y1 - y2).abs() + 16.,
            },
        };
    }
    let p = action_point(window, action, element).unwrap_or(Point {
        x: window.x + window.width / 2.,
        y: window.y + window.height / 2.,
    });
    pixels::Rect {
        origin: Point {
            x: p.x - window.x - 32.,
            y: p.y - window.y - 32.,
        },
        size: Size {
            width: 64.,
            height: 64.,
        },
    }
}

struct Evidence {
    tree: Option<serde_json::Value>,
    snapshot: Option<Snapshot>,
    windows: Option<Vec<Window>>,
    image: Option<Vec<u8>>,
    focused_value: Option<serde_json::Value>,
    region: pixels::Rect,
}
impl Evidence {
    fn read(window: &Window, region: pixels::Rect) -> Self {
        let (tree, snapshot) = snapshot_with_timeout(window, Duration::from_millis(300))
            .map(|(tree, snapshot)| (Some(tree), Some(snapshot)))
            .unwrap_or_default();
        let windows = windows().ok().map(|windows| {
            windows
                .into_iter()
                .filter(|w| w.pid == window.pid)
                .collect()
        });
        let image = permissions()
            .screen_recording
            .then(|| pixels::read(window.id, region).ok())
            .flatten();
        let app = Owned(unsafe { AXUIElementCreateApplication(window.pid as i32) });
        let focused_value = attribute(app.0, "AXFocusedUIElement")
            .and_then(|focused| attribute(focused.0, "AXValue"))
            .map(|value| ax_scalar(value.0));
        Self {
            tree,
            snapshot,
            windows,
            image,
            focused_value,
            region,
        }
    }
    fn verify(&self, after: &Self, action: &Action, element: Option<Ref>) -> Option<&'static str> {
        if let (Action::Type { text, .. }, Some(element)) = (action, element) {
            return attribute(element, "AXValue")
                .is_some_and(|v| ax_scalar(v.0).as_str() == Some(text))
                .then_some("ax_value");
        }
        if let Action::Type { text, .. } = action {
            if let Some((before, after)) = self
                .focused_value
                .as_ref()
                .zip(after.focused_value.as_ref())
            {
                return (before != after
                    && after.as_str().is_some_and(|value| value.contains(text)))
                .then_some("ax_value");
            }
            return self
                .image
                .as_ref()
                .zip(after.image.as_ref())
                .is_some_and(|(before, after)| before != after)
                .then_some("screenshot_diff");
        }
        if self
            .tree
            .as_ref()
            .zip(after.tree.as_ref())
            .is_some_and(|(a, b)| a != b)
        {
            Some("ax_tree")
        } else if self
            .image
            .as_ref()
            .zip(after.image.as_ref())
            .is_some_and(|(a, b)| a != b)
        {
            Some("screenshot_diff")
        } else {
            None
        }
    }
    fn changes(&self, after: &Self) -> crate::cua::changes::Changes {
        let mut pairs = Vec::new();
        if let (Some(before), Some(after)) = (&self.snapshot, &after.snapshot) {
            let mut buckets = std::collections::HashMap::<usize, Vec<usize>>::new();
            for (index, element) in before.elements.iter().enumerate() {
                buckets
                    .entry(unsafe { CFHash(element.reference.0) })
                    .or_default()
                    .push(index);
            }
            for (index, element) in after.elements.iter().enumerate() {
                if let Some(bucket) = buckets.get_mut(&unsafe { CFHash(element.reference.0) }) {
                    if let Some(position) = bucket.iter().position(|old| unsafe {
                        CFEqual(before.elements[*old].reference.0, element.reference.0)
                    }) {
                        pairs.push((bucket.swap_remove(position), index));
                    }
                }
            }
        }
        crate::cua::changes::Changes::between(
            self.tree
                .as_ref()
                .zip(after.tree.as_ref())
                .map(|(before, after)| (before, after, pairs.as_slice())),
            self.windows.as_deref().zip(after.windows.as_deref()),
        )
    }
}

pub fn input(
    window: &Window,
    action: &Action,
    snapshot: Option<&Snapshot>,
    mut on_action: impl FnMut(f64, f64),
) -> Result<crate::cua::delivery::Report> {
    use crate::cua::delivery::{self, Rung};
    let element = action
        .element()
        .map(|index| {
            snapshot
                .ok_or_else(|| {
                    crate::cua::error::Failure::safe(
                        "snapshot_required",
                        "run cua ax for this task and window before --element",
                    )
                })?
                .element(window, index.index)
        })
        .transpose()?;
    // Reject out-of-window geometry before any rung can act.
    match action {
        Action::Click {
            x: Some(x),
            y: Some(y),
            ..
        }
        | Action::Scroll { x, y, .. } => {
            crate::cua::point(window, *x, *y).map_err(crate::cua::argument_error)?;
        }
        Action::Drag { x1, y1, x2, y2, .. } => {
            crate::cua::point(window, *x1, *y1).map_err(crate::cua::argument_error)?;
            crate::cua::point(window, *x2, *y2).map_err(crate::cua::argument_error)?;
        }
        _ => {}
    }
    let action_point = action_point(window, action, element).map_err(crate::cua::argument_error)?;
    let mut initial = None;
    let mut last = None;
    let mut report = delivery::run(action.mode(), element.is_some(), |rung| {
        // Capture after activation so activation alone cannot verify the action.
        let mut focus = if rung == Rung::Foreground {
            Some(Focus::raise(window)?)
        } else {
            None
        };
        let before = Evidence::read(window, verification_region(window, action, element));
        let result = (|| {
            on_action(action_point.x, action_point.y);
            match rung {
                Rung::Ax => ax_action(element.context("missing element")?, action)?,
                Rung::Process => (Events {
                    window,
                    transport: Transport::Public,
                })
                .send(action, element)?,
                Rung::Authenticated => (Events {
                    window,
                    transport: Transport::Authenticated,
                })
                .send(action, element)?,
                Rung::Foreground => (Events {
                    window,
                    transport: Transport::Session,
                })
                .send(action, element)?,
            }
            Ok(())
        })();
        std::thread::sleep(Duration::from_millis(250));
        let after = Evidence::read(window, before.region);
        let verification = before.verify(&after, action, element);
        if initial.is_none() {
            initial = Some(before);
        }
        last = Some(after);
        if let Some(focus) = focus.as_mut() {
            focus.restore()?;
        }
        result.map(|()| verification)
    });
    if let Some((before, after)) = initial.as_ref().zip(last.as_ref()) {
        report.changes = before.changes(after);
    }
    Ok(report)
}

fn action_point(window: &Window, action: &Action, element: Option<Ref>) -> Result<Point> {
    if let Some(element) = element {
        let origin = ax_point(element).context("element has no position")?;
        let size = ax_size(element).context("element has no size")?;
        return Ok(Point {
            x: origin.x + size.width / 2.,
            y: origin.y + size.height / 2.,
        });
    }
    let (x, y) = match action {
        Action::Click {
            x: Some(x),
            y: Some(y),
            ..
        }
        | Action::Scroll { x, y, .. } => (*x, *y),
        Action::Drag { x2, y2, .. } => (*x2, *y2),
        _ => {
            let app = Owned(unsafe { AXUIElementCreateApplication(window.pid as i32) });
            if let Some(focused) = attribute(app.0, "AXFocusedUIElement") {
                let owner = attribute(focused.0, "AXWindow");
                let root = ax_window(window)?;
                if owner.is_some_and(|owner| unsafe { CFEqual(owner.0, root.0) }) {
                    if let (Some(origin), Some(size)) = (ax_point(focused.0), ax_size(focused.0)) {
                        return Ok(Point {
                            x: origin.x + size.width / 2.,
                            y: origin.y + size.height / 2.,
                        });
                    }
                }
            }
            (window.width / 2., window.height / 2.)
        }
    };
    let (x, y) = crate::cua::point(window, x, y)?;
    Ok(Point { x, y })
}

fn pointer() -> Result<Point> {
    let event = Owned(unsafe { CGEventCreate(ptr::null()) });
    ensure!(!event.0.is_null(), "cannot read real pointer");
    Ok(unsafe { CGEventGetLocation(event.0) })
}
struct Focus {
    previous: ProcessSerialNumber,
    pointer: Point,
    restored: bool,
}
impl Focus {
    fn raise(window: &Window) -> Result<Self> {
        let mut previous = ProcessSerialNumber::default();
        ensure!(
            unsafe { GetFrontProcess(&mut previous) } == 0,
            "cannot read frontmost app"
        );
        let guard = Self {
            previous,
            pointer: pointer()?,
            restored: false,
        };
        let root = ax_window(window)?;
        let mut target = ProcessSerialNumber::default();
        ensure!(
            unsafe { GetProcessForPID(window.pid as i32, &mut target) } == 0,
            "target app exited"
        );
        ensure!(
            unsafe { SetFrontProcessWithOptions(&target, 1) } == 0,
            "cannot activate target app"
        );
        let error = unsafe { AXUIElementPerformAction(root.0, cfstr("AXRaise").0) };
        ensure!(error == 0, "cannot raise target window ({error})");
        unsafe { AXUIElementSetAttributeValue(root.0, cfstr("AXMain").0, kCFBooleanTrue) };
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while front_pid() != window.pid {
            ensure!(
                std::time::Instant::now() < deadline,
                "target did not become frontmost"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(80));
        Ok(guard)
    }
    fn restore(&mut self) -> Result<()> {
        if self.restored {
            return Ok(());
        }
        let mut previous_pid = 0;
        let mut app_restored = unsafe {
            GetProcessPID(&self.previous, &mut previous_pid) == 0
                && SetFrontProcessWithOptions(&self.previous, 1) == 0
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while app_restored && front_pid() != previous_pid as u32 {
            if std::time::Instant::now() >= deadline {
                app_restored = false;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let position = pointer()?;
        let pointer_restored = if position.x != self.pointer.x || position.y != self.pointer.y {
            unsafe { CGWarpMouseCursorPosition(self.pointer) == 0 }
        } else {
            true
        };
        ensure!(
            app_restored && pointer_restored,
            "could not restore frontmost app and pointer"
        );
        self.restored = true;
        Ok(())
    }
}
impl Drop for Focus {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn ax_action(element: Ref, action: &Action) -> Result<()> {
    let perform = |name: &str| unsafe { AXUIElementPerformAction(element, cfstr(name).0) };
    let error = match action {
        Action::Type { text, .. } => unsafe {
            AXUIElementSetAttributeValue(element, cfstr("AXValue").0, cfstr(text).0)
        },
        Action::Click { right: true, .. } => perform("AXShowMenu"),
        Action::Click { double: true, .. } => anyhow::bail!("AX has no double-click action"),
        Action::Click { .. } => perform("AXPress"),
        Action::Key { combo, .. } => match combo.to_ascii_lowercase().as_str() {
            "enter" | "return" => perform("AXConfirm"),
            "up" | "right" => perform("AXIncrement"),
            "down" | "left" => perform("AXDecrement"),
            _ => anyhow::bail!("shortcut has no AX action"),
        },
        Action::Scroll { dy, .. } => {
            let result = perform(if *dy >= 0 {
                "AXIncrement"
            } else {
                "AXDecrement"
            });
            if result == -25206 {
                perform("AXScrollToVisible")
            } else {
                result
            }
        }
        _ => anyhow::bail!("not an AX action"),
    };
    ensure!(error == 0, "AX action failed ({error})");
    Ok(())
}

#[cfg(test)]
mod tests;
