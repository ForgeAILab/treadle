use super::*;
use std::os::unix::ffi::OsStrExt;
#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    origin: Point,
    size: Size,
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCreateImageFromArray(bounds: Rect, windows: Ref, options: u32) -> Ref;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayCreate(allocator: Ref, values: *const Ref, count: isize, callbacks: Ref) -> Ref;
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: Ref,
        bytes: *const u8,
        length: isize,
        directory: bool,
    ) -> Ref;
}
#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageDestinationCreateWithURL(url: Ref, kind: Ref, count: usize, options: Ref) -> Ref;
    fn CGImageDestinationAddImage(destination: Ref, image: Ref, options: Ref);
    fn CGImageDestinationFinalize(destination: Ref) -> bool;
}
pub fn save(target: &Window, cover: &Window, overlay_pid: Option<u32>, path: &Path) -> Result<()> {
    let list = Owned(unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) });
    ensure!(!list.0.is_null(), "cannot list fixture windows for capture");
    let mut ids = vec![];
    for i in 0..unsafe { CFArrayGetCount(list.0) } {
        let info = unsafe { CFArrayGetValueAtIndex(list.0, i) };
        let id = unsafe { number(info, kCGWindowNumber) } as u32;
        let pid = unsafe { number(info, kCGWindowOwnerPID) } as u32;
        let layer = unsafe { number(info, kCGWindowLayer) } as i32;
        if id == target.id || id == cover.id || (Some(pid) == overlay_pid && layer == 1000) {
            ids.push(id as usize as Ref);
        }
    }
    let windows =
        Owned(unsafe { CFArrayCreate(ptr::null(), ids.as_ptr(), ids.len() as isize, ptr::null()) });
    let image = Owned(unsafe {
        CGWindowListCreateImageFromArray(
            Rect {
                origin: Point {
                    x: target.x,
                    y: target.y,
                },
                size: Size {
                    width: target.width,
                    height: target.height,
                },
            },
            windows.0,
            1 | 16,
        )
    });
    ensure!(
        !image.0.is_null(),
        "fixture capture requires Screen Recording"
    );
    let bytes = path.as_os_str().as_bytes();
    let url = Owned(unsafe {
        CFURLCreateFromFileSystemRepresentation(
            ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            false,
        )
    });
    let destination = Owned(unsafe {
        CGImageDestinationCreateWithURL(url.0, cfstr("public.png").0, 1, ptr::null())
    });
    ensure!(!destination.0.is_null(), "cannot create fixture PNG");
    unsafe { CGImageDestinationAddImage(destination.0, image.0, ptr::null()) };
    ensure!(
        unsafe { CGImageDestinationFinalize(destination.0) },
        "cannot write fixture PNG"
    );
    Ok(())
}
