//! Window-only capture. Permission is checked without prompting or opening Settings.

use anyhow::{Context, Result, bail, ensure};
use std::{path::PathBuf, process::Command};

pub const PERMISSION_HELP: &str = "visual check skipped: no Screen Recording permission. One-time grant: System Settings > Privacy & Security > Screen & System Audio Recording (Screen Recording on older macOS); enable the app running treadle, then quit and reopen it. Treadle does not change Settings.";

#[derive(clap::Args, Debug)]
pub struct Args {
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=i32::MAX as i64))]
    pub pid: u32,
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Case-sensitive substring of the window title.
    #[arg(long)]
    pub title: Option<String>,
}

#[derive(Debug)]
struct Window {
    id: u32,
    pid: u32,
    title: String,
    layer: i64,
    width: f64,
    height: f64,
}

fn select(windows: &[Window], pid: u32, title: Option<&str>) -> Result<u32> {
    windows
        .iter()
        .filter(|w| {
            w.pid == pid
                && w.layer == 0
                && w.width > 1.
                && w.height > 1.
                && title.is_none_or(|title| w.title.contains(title))
        })
        // Largest normal window, with front-to-back list order breaking ties.
        .enumerate()
        .max_by(|(ai, a), (bi, b)| {
            (a.width * a.height)
                .total_cmp(&(b.width * b.height))
                .then_with(|| bi.cmp(ai))
        })
        .map(|(_, w)| w.id)
        .with_context(|| format!("no visible app window for pid {pid} matching title {title:?}"))
}

fn capture_args(id: u32, out: &std::path::Path) -> Vec<std::ffi::OsString> {
    ["-x", "-o", "-t", "png", "-l", &id.to_string()]
        .into_iter()
        .map(Into::into)
        .chain([out.as_os_str().to_owned()])
        .collect()
}

pub fn run(args: Args) -> Result<PathBuf> {
    capture(args, &Native)
}

trait Backend {
    fn permitted(&self) -> bool;
    fn windows(&self) -> Result<Vec<Window>>;
    fn capture(&self, id: u32, out: &std::path::Path) -> Result<()>;
    fn valid_image(&self, out: &std::path::Path) -> bool;
}

fn capture(args: Args, backend: &impl Backend) -> Result<PathBuf> {
    ensure!(backend.permitted(), "{PERMISSION_HELP}");
    let id = select(&backend.windows()?, args.pid, args.title.as_deref())?;
    let out = args.out.unwrap_or_else(|| {
        std::env::temp_dir().join(format!(
            "treadle-{}-{}.png",
            args.pid,
            crate::model::now_ms()
        ))
    });
    // Refuse to clobber an existing screenshot or a symlink.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&out)
        .with_context(|| format!("create screenshot {}", out.display()))?;
    drop(file);
    let result = backend.capture(id, &out).and_then(|()| {
        ensure!(backend.permitted(), "{PERMISSION_HELP}");
        ensure!(
            backend.valid_image(&out),
            "window capture was blank or invalid; check Screen Recording permission in System Settings > Privacy & Security > Screen & System Audio Recording, and confirm the app window is visible"
        );
        Ok(())
    });
    if let Err(error) = result {
        let _ = std::fs::remove_file(&out);
        if !backend.permitted() {
            bail!("{PERMISSION_HELP}");
        }
        return Err(error);
    }
    Ok(out)
}

struct Native;
impl Backend for Native {
    fn permitted(&self) -> bool {
        #[cfg(target_os = "macos")]
        return unsafe { mac::CGPreflightScreenCaptureAccess() };
        #[cfg(not(target_os = "macos"))]
        true
    }

    fn windows(&self) -> Result<Vec<Window>> {
        #[cfg(target_os = "macos")]
        return mac::windows();
        #[cfg(not(target_os = "macos"))]
        bail!("treadle snap is available only on macOS")
    }

    fn capture(&self, id: u32, out: &std::path::Path) -> Result<()> {
        let result = Command::new("/usr/sbin/screencapture")
            .args(capture_args(id, out))
            .output()
            .context("run window capture")?;
        ensure!(
            result.status.success(),
            "window capture failed: {}. Check Screen Recording permission in System Settings > Privacy & Security > Screen & System Audio Recording",
            String::from_utf8_lossy(&result.stderr).trim()
        );
        Ok(())
    }

    fn valid_image(&self, out: &std::path::Path) -> bool {
        #[cfg(target_os = "macos")]
        return mac::valid_image(out);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = out;
            false
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::{
        ffi::{c_char, c_void},
        ptr,
    };
    type Ref = *const c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        pub fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
        static kCGWindowOwnerPID: Ref;
        static kCGWindowNumber: Ref;
        static kCGWindowName: Ref;
        static kCGWindowLayer: Ref;
        static kCGWindowBounds: Ref;
        fn CGImageGetDataProvider(image: Ref) -> Ref;
        fn CGDataProviderCopyData(provider: Ref) -> Ref;
        fn CGImageGetBitsPerPixel(image: Ref) -> usize;
        fn CGImageGetWidth(image: Ref) -> usize;
        fn CGImageGetHeight(image: Ref) -> usize;
        fn CGImageGetBytesPerRow(image: Ref) -> usize;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: Ref);
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
        fn CFNumberGetValue(number: Ref, kind: isize, value: *mut c_void) -> bool;
        fn CFStringGetCString(string: Ref, buffer: *mut c_char, size: isize, encoding: u32)
        -> bool;
        fn CFStringCreateWithCString(allocator: Ref, string: *const c_char, encoding: u32) -> Ref;
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: Ref,
            bytes: *const u8,
            len: isize,
            directory: bool,
        ) -> Ref;
        fn CFDataGetLength(data: Ref) -> isize;
        fn CFDataGetBytePtr(data: Ref) -> *const u8;
    }
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithURL(url: Ref, options: Ref) -> Ref;
        fn CGImageSourceCreateImageAtIndex(source: Ref, index: usize, options: Ref) -> Ref;
    }
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) }
            }
        }
    }
    unsafe fn number(dict: Ref, key: Ref) -> f64 {
        let value = unsafe { CFDictionaryGetValue(dict, key) };
        let mut result = 0.;
        if !value.is_null() {
            unsafe { CFNumberGetValue(value, 6, (&mut result as *mut f64).cast()) };
        }
        result
    }
    pub fn windows() -> Result<Vec<Window>> {
        // On-screen windows only, excluding desktop elements.
        let list = Owned(unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) });
        ensure!(!list.0.is_null(), "could not list app windows");
        let width =
            Owned(unsafe { CFStringCreateWithCString(ptr::null(), c"Width".as_ptr(), 0x08000100) });
        let height = Owned(unsafe {
            CFStringCreateWithCString(ptr::null(), c"Height".as_ptr(), 0x08000100)
        });
        let mut windows = Vec::new();
        for index in 0..unsafe { CFArrayGetCount(list.0) } {
            unsafe {
                let dict = CFArrayGetValueAtIndex(list.0, index);
                let bounds = CFDictionaryGetValue(dict, kCGWindowBounds);
                if bounds.is_null() {
                    continue;
                }
                let title = CFDictionaryGetValue(dict, kCGWindowName);
                let mut bytes = [0i8; 4096];
                let title = if !title.is_null()
                    && CFStringGetCString(
                        title,
                        bytes.as_mut_ptr(),
                        bytes.len() as isize,
                        0x08000100,
                    ) {
                    std::ffi::CStr::from_ptr(bytes.as_ptr())
                        .to_string_lossy()
                        .into_owned()
                } else {
                    String::new()
                };
                windows.push(Window {
                    id: number(dict, kCGWindowNumber) as u32,
                    pid: number(dict, kCGWindowOwnerPID) as u32,
                    layer: number(dict, kCGWindowLayer) as i64,
                    width: number(bounds, width.0),
                    height: number(bounds, height.0),
                    title,
                });
            }
        }
        Ok(windows)
    }
    pub fn valid_image(path: &std::path::Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return false;
        }
        let path = path.as_os_str().as_bytes();
        unsafe {
            let url = Owned(CFURLCreateFromFileSystemRepresentation(
                ptr::null(),
                path.as_ptr(),
                path.len() as isize,
                false,
            ));
            if url.0.is_null() {
                return false;
            }
            let source = Owned(CGImageSourceCreateWithURL(url.0, ptr::null()));
            if source.0.is_null() {
                return false;
            }
            let image = Owned(CGImageSourceCreateImageAtIndex(source.0, 0, ptr::null()));
            if image.0.is_null() {
                return false;
            }
            let provider = CGImageGetDataProvider(image.0);
            if provider.is_null() {
                return false;
            }
            let data = Owned(CGDataProviderCopyData(provider));
            if data.0.is_null() {
                return false;
            }
            let len = CFDataGetLength(data.0);
            let stride = CGImageGetBitsPerPixel(image.0).div_ceil(8);
            let width = CGImageGetWidth(image.0);
            let height = CGImageGetHeight(image.0);
            let row_bytes = CGImageGetBytesPerRow(image.0);
            let Some(pixel_bytes) = width.checked_mul(stride) else {
                return false;
            };
            let Some(total_bytes) = height.checked_mul(row_bytes) else {
                return false;
            };
            if len <= 0
                || stride == 0
                || pixel_bytes == 0
                || row_bytes < pixel_bytes
                || total_bytes > len as usize
            {
                return false;
            }
            let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(data.0), len as usize);
            // Permission failures can yield a uniform blank image despite a successful exit.
            let mut pixels = bytes[..total_bytes]
                .chunks_exact(row_bytes)
                .flat_map(|row| row[..pixel_bytes].chunks_exact(stride));
            let first = pixels.next().unwrap_or_default();
            pixels.any(|pixel| pixel != first)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn native_png_validation_decodes_a_real_image_and_rejects_invalid_output() {
        let path = std::env::temp_dir().join(format!(
            "treadle-png-{}-{}.png",
            std::process::id(),
            crate::model::now_ms()
        ));
        std::fs::write(&path, include_bytes!("../app/assets/icon/treadle-256.png")).unwrap();
        assert!(mac::valid_image(&path));
        std::fs::write(&path, b"\x89PNG\r\n\x1a\ninvalid").unwrap();
        assert!(!mac::valid_image(&path));
        std::fs::remove_file(path).unwrap();
    }
    fn window(id: u32, pid: u32, title: &str, layer: i64, width: f64) -> Window {
        Window {
            id,
            pid,
            title: title.into(),
            layer,
            width,
            height: 100.,
        }
    }
    #[test]
    fn selection_uses_pid_title_layer_size_and_front_order() {
        let windows = vec![
            window(1, 9, "Other", 0, 999.),
            window(2, 8, "Menu", 1, 999.),
            window(3, 8, "Main", 0, 400.),
            window(4, 8, "Settings", 0, 300.),
            window(5, 8, "Main", 0, 400.),
            window(6, 8, "Tiny", 0, 1.),
        ];
        assert_eq!(select(&windows, 8, None).unwrap(), 3);
        assert_eq!(select(&windows, 8, Some("Setting")).unwrap(), 4);
        assert!(select(&windows, 7, None).is_err());
        assert!(select(&windows, 8, Some("missing")).is_err());
    }
    #[test]
    fn capture_always_targets_one_window_and_png() {
        assert_eq!(
            capture_args(42, std::path::Path::new("a b.png")),
            ["-x", "-o", "-t", "png", "-l", "42", "a b.png"].map(std::ffi::OsString::from)
        );
    }
    struct Fake {
        permitted: bool,
        valid: bool,
        fail: bool,
    }
    impl Backend for Fake {
        fn permitted(&self) -> bool {
            self.permitted
        }
        fn windows(&self) -> Result<Vec<Window>> {
            Ok(vec![window(42, 8, "Main", 0, 400.)])
        }
        fn capture(&self, _: u32, out: &std::path::Path) -> Result<()> {
            if self.fail {
                bail!("capture failed");
            }
            std::fs::write(out, b"fixture PNG")?;
            Ok(())
        }
        fn valid_image(&self, _: &std::path::Path) -> bool {
            self.valid
        }
    }
    #[test]
    fn permission_and_capture_failures_are_clear_and_remove_partial_files() {
        let out = std::env::temp_dir().join(format!("snap-test-{}.png", crate::model::now_ms()));
        let args = || Args {
            pid: 8,
            out: Some(out.clone()),
            title: None,
        };
        let error = capture(
            args(),
            &Fake {
                permitted: false,
                valid: true,
                fail: false,
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("visual check skipped: no Screen Recording permission")
        );
        assert!(!out.exists());
        for (valid, fail) in [(false, false), (true, true)] {
            assert!(
                capture(
                    args(),
                    &Fake {
                        permitted: true,
                        valid,
                        fail
                    }
                )
                .is_err()
            );
            assert!(!out.exists());
        }
        capture(
            args(),
            &Fake {
                permitted: true,
                valid: true,
                fail: false,
            },
        )
        .unwrap();
        assert!(
            capture(
                args(),
                &Fake {
                    permitted: true,
                    valid: true,
                    fail: false
                }
            )
            .is_err()
        );
        std::fs::remove_file(out).unwrap();
    }
}
