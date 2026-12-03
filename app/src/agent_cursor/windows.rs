use super::{Rect, visibility::Window};
use objc2::rc::Retained;
use objc2_foundation::NSString;
use std::ffi::c_void;

type Ref = *const c_void;
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
    fn CGRectMakeWithDictionaryRepresentation(dict: Ref, rect: *mut Rect) -> bool;
    static kCGWindowNumber: Ref;
    static kCGWindowOwnerPID: Ref;
    static kCGWindowBounds: Ref;
    static kCGWindowOwnerName: Ref;
    static kCGWindowLayer: Ref;
    static kCGWindowAlpha: Ref;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Ref);
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: isize, value: *mut i64) -> bool;
    fn CFEqual(left: Ref, right: Ref) -> bool;
}

fn number(dict: Ref, key: Ref) -> Option<u32> {
    let value = unsafe { CFDictionaryGetValue(dict, key) };
    let mut result = 0i64;
    if !value.is_null() && unsafe { CFNumberGetValue(value, 4, &mut result) } {
        u32::try_from(result).ok()
    } else {
        None
    }
}

pub fn list() -> Option<Vec<Window>> {
    // On-screen-only excludes minimized windows and windows on other Spaces.
    let list = unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) };
    if list.is_null() {
        return None;
    }
    let mut windows = Vec::new();
    let dock = NSString::from_str("Dock");
    for index in 0..unsafe { CFArrayGetCount(list) } {
        unsafe {
            let dict = CFArrayGetValueAtIndex(list, index);
            let Some(id) = number(dict, kCGWindowNumber) else {
                continue;
            };
            let Some(pid) = number(dict, kCGWindowOwnerPID) else {
                continue;
            };
            let bounds = CFDictionaryGetValue(dict, kCGWindowBounds);
            let mut rect = Rect::default();
            if !bounds.is_null() && CGRectMakeWithDictionaryRepresentation(bounds, &mut rect) {
                let owner = CFDictionaryGetValue(dict, kCGWindowOwnerName);
                let is_dock = !owner.is_null() && CFEqual(owner, Retained::as_ptr(&dock).cast());
                let alpha = CFDictionaryGetValue(dict, kCGWindowAlpha);
                let mut opacity = 1f64;
                if !alpha.is_null() {
                    CFNumberGetValue(alpha, 6, (&mut opacity as *mut f64).cast());
                }
                windows.push(Window {
                    id,
                    pid,
                    bounds: (
                        rect.origin.x,
                        rect.origin.y,
                        rect.size.width,
                        rect.size.height,
                    ),
                    occluding: super::visibility::occluding(
                        number(dict, kCGWindowLayer),
                        is_dock,
                        opacity,
                    ),
                });
            }
        }
    }
    unsafe { CFRelease(list) };
    Some(windows)
}
