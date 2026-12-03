//! Shared by the daemon and app-process capture fallback.
use std::path::Path;
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
#[cfg(target_os = "macos")]
pub fn capture(window: u32, path: &Path) -> Result<(), String> {
    capture_image(window, None, Some(path))
}
#[cfg(target_os = "macos")]
#[allow(
    dead_code,
    reason = "The app shares this module but reads the daemon's permission probe."
)]
pub fn probe(window: u32, x: f64, y: f64) -> Result<(), String> {
    capture_image(
        window,
        Some(Rect {
            x,
            y,
            width: 1.,
            height: 1.,
        }),
        None,
    )
}
#[cfg(target_os = "macos")]
fn capture_image(window: u32, bounds: Option<Rect>, path: Option<&Path>) -> Result<(), String> {
    use std::{ffi::c_void, os::unix::ffi::OsStrExt, ptr};
    type Ref = *const c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCreateImage(
            bounds: Rect,
            options: u32,
            window: u32,
            image_options: u32,
        ) -> Ref;
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
        static CGRectNull: Rect;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: Ref);
        fn CFStringCreateWithCString(allocator: Ref, string: *const i8, encoding: u32) -> Ref;
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: Ref,
            bytes: *const u8,
            len: isize,
            directory: bool,
        ) -> Ref;
    }
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageDestinationCreateWithURL(url: Ref, kind: Ref, count: usize, options: Ref) -> Ref;
        fn CGImageDestinationAddImage(dest: Ref, image: Ref, options: Ref);
        fn CGImageDestinationFinalize(dest: Ref) -> bool;
    }
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }
    let (list_options, window, image_options) = window_capture_args(window)?;
    let image = Owned(unsafe {
        CGWindowListCreateImage(
            bounds.unwrap_or(CGRectNull),
            list_options,
            window,
            image_options,
        )
    });
    if image.0.is_null() {
        return Err(format!("window {window} capture returned no image"));
    }
    if unsafe { CGImageGetWidth(image.0) == 0 || CGImageGetHeight(image.0) == 0 } {
        return Err(format!("window {window} capture returned an empty image"));
    }
    let Some(path) = path else {
        return Ok(());
    };
    let bytes = path.as_os_str().as_bytes();
    let url = Owned(unsafe {
        CFURLCreateFromFileSystemRepresentation(
            ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            false,
        )
    });
    let kind = Owned(unsafe {
        CFStringCreateWithCString(ptr::null(), c"public.png".as_ptr(), 0x08000100)
    });
    let dest = Owned(unsafe { CGImageDestinationCreateWithURL(url.0, kind.0, 1, ptr::null()) });
    if dest.0.is_null() {
        return Err("cannot create PNG destination".into());
    }
    unsafe { CGImageDestinationAddImage(dest.0, image.0, ptr::null()) };
    if !unsafe { CGImageDestinationFinalize(dest.0) } {
        let _ = std::fs::remove_file(path);
        return Err("cannot write screenshot PNG".into());
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
pub fn capture(_: u32, _: &Path) -> Result<(), String> {
    Err("computer use requires macOS".into())
}
#[cfg(not(target_os = "macos"))]
#[allow(
    dead_code,
    reason = "The app shares this module but reads the daemon's permission probe."
)]
pub fn probe(_: u32, _: f64, _: f64) -> Result<(), String> {
    Err("computer use requires macOS".into())
}

#[cfg(target_os = "macos")]
fn window_capture_args(window: u32) -> Result<(u32, u32, u32), String> {
    if window == 0 {
        return Err("window id must be nonzero".into());
    }
    // Values from the macOS SDK's CGWindow.h. IncludingWindow is bit 3;
    // bit 4 is ExcludeDesktopElements and would capture multiple windows.
    const ONLY_WINDOW: u32 = 1 << 3;
    const IGNORE_FRAMING: u32 = 1 << 0;
    const NOMINAL_RESOLUTION: u32 = 1 << 4;
    Ok((ONLY_WINDOW, window, IGNORE_FRAMING | NOMINAL_RESOLUTION))
}
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[test]
    fn capture_parameters_select_exactly_one_nonzero_window_at_nominal_resolution() {
        assert_eq!(window_capture_args(42).unwrap(), (8, 42, 17));
        assert!(window_capture_args(0).is_err());
    }
}
