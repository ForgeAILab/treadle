use super::super::model::label::shorten;
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::NSString;
use std::ffi::c_void;

type Ref = *const c_void;
pub const MAX_WIDTH: f64 = 180.;
pub const FONT_SIZE: f64 = 11.;
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontCreateUIFontForLanguage(kind: u32, size: f64, language: Ref) -> Ref;
    static kCTFontAttributeName: Ref;
    fn CTLineCreateWithAttributedString(string: Ref) -> Ref;
    fn CTLineGetTypographicBounds(line: Ref, ascent: Ref, descent: Ref, leading: Ref) -> f64;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFAttributedStringCreate(allocator: Ref, string: Ref, attributes: Ref) -> Ref;
    fn CFRelease(value: Ref);
}
struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}
pub struct Font {
    font: Owned,
    attributes: Retained<AnyObject>,
}
impl Font {
    pub fn new() -> Option<Self> {
        unsafe {
            let font = Owned(CTFontCreateUIFontForLanguage(
                2,
                FONT_SIZE,
                std::ptr::null(),
            ));
            if font.0.is_null() {
                return None;
            }
            let attributes = msg_send![class!(NSDictionary), dictionaryWithObject: &*font.0.cast::<AnyObject>(), forKey: &*kCTFontAttributeName.cast::<AnyObject>()];
            Some(Self { font, attributes })
        }
    }
    pub fn raw(&self) -> Ref {
        self.font.0
    }
    pub fn measure(&self, text: &str) -> f64 {
        let text = NSString::from_str(text);
        unsafe {
            let string = Owned(CFAttributedStringCreate(
                std::ptr::null(),
                Retained::as_ptr(&text).cast(),
                Retained::as_ptr(&self.attributes).cast(),
            ));
            if string.0.is_null() {
                return f64::INFINITY;
            }
            let line = Owned(CTLineCreateWithAttributedString(string.0));
            if line.0.is_null() {
                return f64::INFINITY;
            }
            CTLineGetTypographicBounds(line.0, std::ptr::null(), std::ptr::null(), std::ptr::null())
        }
    }
    pub fn layout(&self, label: &str) -> (String, f64) {
        let label = shorten(label, MAX_WIDTH, |s| self.measure(&format!(" {s} ")));
        let text = format!(" {label} ");
        let width = self.measure(&text).ceil();
        (text, width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_font_widths_fit_one_line_and_distinguish_wide_glyphs() {
        let font = Font::new().unwrap();
        assert!(font.measure("WWWWWW") > font.measure("iiiiii") * 2.);
        for label in [
            "cursor-overlay-2",
            "treadle/some/very/long/path/request-workspaces",
            "a-very-long-workspace-component-that-does-not-fit-in-the-label",
            "修复登录问题的特别长的工作空间标签保持首尾",
            "a\nsecond line",
        ] {
            let (text, width) = font.layout(label);
            assert!(!text.contains(['\n', '\r', '\u{2028}']));
            assert!(width <= MAX_WIDTH, "{text}: {width}");
            assert!(font.measure(&text) <= width);
            assert!(width - font.measure(&text) < 1.);
        }
        let (text, width) = font.layout("cursor-overlay-2");
        assert_eq!(text, " cursor-overlay-2 ");
        assert_eq!(width, font.measure(&text).ceil());
    }
}
