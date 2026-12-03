use ghostty_vt::alloc::{Allocator, Bytes};
use ghostty_vt::kitty::graphics::{DecodePng, DecodedImage, RustPngDecoder};

#[derive(Default)]
pub(crate) struct PngDecoder(RustPngDecoder);

impl DecodePng for PngDecoder {
    fn decode_png(&mut self, alloc: &Allocator, data: &[u8]) -> Option<DecodedImage> {
        let decoded = self.0.decode_png(alloc, data)?;
        let count = (decoded.width as usize).checked_mul(decoded.height as usize)?;
        let length = count.checked_mul(4)?;
        if count == 0 || length > 32 * 1024 * 1024 {
            return None;
        }
        if decoded.data.len() == length {
            return Some(decoded);
        }
        // png's ALPHA transformation keeps grayscale pixels in gray/alpha
        // form, while Ghostty's decode callback requires RGBA for every PNG.
        let channels = decoded.data.len().checked_div(count)?;
        if channels != 2 || decoded.data.len() != count * 2 {
            return None;
        }
        let mut rgba = Bytes::new_with_alloc(alloc, length).ok()?;
        for (pixel, output) in decoded.data.chunks_exact(2).zip(rgba.chunks_exact_mut(4)) {
            output.copy_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]);
        }
        Some(DecodedImage {
            width: decoded.width,
            height: decoded.height,
            data: rgba,
        })
    }
}
