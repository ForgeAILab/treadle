use super::{Owned, Point, Ref, Size};
use crate::cua::capture::Rect as CaptureRect;
use anyhow::{Result, ensure};
use std::ffi::c_void;
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Rect {
    pub origin: Point,
    pub size: Size,
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static CGRectNull: CaptureRect;
    fn CGWindowListCreateImage(
        bounds: CaptureRect,
        options: u32,
        window: u32,
        image_options: u32,
    ) -> Ref;
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGImageCreateWithImageInRect(image: Ref, bounds: CaptureRect) -> Ref;
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: Ref,
        info: u32,
    ) -> Ref;
    fn CGContextDrawImage(context: Ref, rect: CaptureRect, image: Ref);
}
pub(super) fn read(window: u32, region: Rect) -> Result<Vec<u8>> {
    let image = Owned(unsafe { CGWindowListCreateImage(CGRectNull, 8, window, 1 | 16) });
    ensure!(!image.0.is_null(), "cannot capture verification pixels");
    let width = unsafe { CGImageGetWidth(image.0) } as f64;
    let height = unsafe { CGImageGetHeight(image.0) } as f64;
    let x = region.origin.x.floor().clamp(0., width);
    let y = region.origin.y.floor().clamp(0., height);
    let right = (region.origin.x + region.size.width).ceil().clamp(x, width);
    let bottom = (region.origin.y + region.size.height)
        .ceil()
        .clamp(y, height);
    let w = (right - x) as usize;
    let h = (bottom - y) as usize;
    ensure!(
        w > 0 && h > 0 && w <= 32768 && h <= 32768 && w * h <= 4_194_304,
        "invalid verification region"
    );
    let cropped = Owned(unsafe {
        CGImageCreateWithImageInRect(
            image.0,
            CaptureRect {
                x,
                y,
                width: w as f64,
                height: h as f64,
            },
        )
    });
    ensure!(!cropped.0.is_null(), "cannot crop verification region");
    let mut bytes = vec![0u8; w * h * 4];
    let space = Owned(unsafe { CGColorSpaceCreateDeviceRGB() });
    let context = Owned(unsafe {
        CGBitmapContextCreate(bytes.as_mut_ptr().cast(), w, h, 8, w * 4, space.0, 1)
    });
    ensure!(!context.0.is_null(), "cannot decode verification pixels");
    unsafe {
        CGContextDrawImage(
            context.0,
            CaptureRect {
                x: 0.,
                y: 0.,
                width: w as f64,
                height: h as f64,
            },
            cropped.0,
        )
    };
    Ok(bytes)
}
