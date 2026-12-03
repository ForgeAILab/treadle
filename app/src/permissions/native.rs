use super::{Grant, Grants};
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::{ffi::c_void, ptr};
    type Ref = *const c_void;
    #[repr(C)]
    #[derive(Default)]
    struct Psn {
        high: u32,
        low: u32,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: Ref) -> bool;
        static kAXTrustedCheckOptionPrompt: Ref;
        fn GetFrontProcess(psn: *mut Psn) -> i32;
        fn GetProcessPID(psn: *const Psn, pid: *mut i32) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDictionaryCreate(
            allocator: Ref,
            keys: *const Ref,
            values: *const Ref,
            count: isize,
            key_callbacks: Ref,
            value_callbacks: Ref,
        ) -> Ref;
        fn CFRelease(value: Ref);
        static kCFBooleanTrue: Ref;
    }
    pub fn state() -> Grants {
        Grants {
            screen_recording: false,
            screen_recording_state: if screen_recording_preflight() {
                super::super::ScreenRecordingState::NotWorking
            } else {
                super::super::ScreenRecordingState::Denied
            },
            accessibility: unsafe { AXIsProcessTrusted() },
        }
    }
    pub fn screen_recording_preflight() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }
    pub fn request(grant: Grant) {
        match grant {
            Grant::ScreenRecording => {
                unsafe { CGRequestScreenCaptureAccess() };
            }
            Grant::Accessibility => unsafe {
                let options = CFDictionaryCreate(
                    ptr::null(),
                    &raw const kAXTrustedCheckOptionPrompt,
                    &raw const kCFBooleanTrue,
                    1,
                    ptr::null(),
                    ptr::null(),
                );
                if !options.is_null() {
                    AXIsProcessTrustedWithOptions(options);
                    CFRelease(options);
                }
            },
        }
    }
    pub fn frontmost() -> bool {
        let mut psn = Psn::default();
        let mut pid = 0;
        unsafe {
            GetFrontProcess(&mut psn);
            GetProcessPID(&psn, &mut pid);
        }
        pid as u32 == std::process::id()
    }
}
#[cfg(target_os = "macos")]
pub use mac::{frontmost, request, screen_recording_preflight, state};
#[cfg(not(target_os = "macos"))]
pub fn screen_recording_preflight() -> bool {
    false
}
#[cfg(not(target_os = "macos"))]
pub fn state() -> Grants {
    Grants::default()
}
#[cfg(not(target_os = "macos"))]
pub fn request(_: Grant) {}
#[cfg(not(target_os = "macos"))]
pub fn frontmost() -> bool {
    true
}

pub fn reopen() -> Result<(), String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bundle = exe
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or(
            "Reopen is available in Treadle.app. Quit and reopen this development build manually.",
        )?;
    // The helper waits for this app, then reopens only the bundle. Daemons are detached.
    Command::new("/bin/sh")
        .args([
            "-c",
            "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; exec /usr/bin/open -n \"$2\"",
            "treadle-reopen",
        ])
        .arg(std::process::id().to_string())
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}
