use super::Ref;
use anyhow::{Result, bail};
use std::ffi::CStr;

unsafe extern "C" {
    fn treadle_cua_skylight_post(
        pid: i32,
        event: Ref,
        x: f64,
        y: f64,
        position: bool,
        error: *mut i8,
        capacity: usize,
    ) -> bool;
}

pub(super) fn post(pid: u32, event: Ref, location: Option<(f64, f64)>) -> Result<()> {
    let mut error = [0i8; 1024];
    let (x, y) = location.unwrap_or_default();
    if unsafe {
        treadle_cua_skylight_post(
            pid as i32,
            event,
            x,
            y,
            location.is_some(),
            error.as_mut_ptr(),
            error.len(),
        )
    } {
        Ok(())
    } else {
        bail!(
            "{}",
            unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy()
        )
    }
}
