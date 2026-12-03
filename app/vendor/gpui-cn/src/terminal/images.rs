//! Kitty pixels are copied on the engine thread; frames share the resulting texture.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ghostty_vt::kitty::graphics::{ImageFormat, PlacementIterator};
use gpui_kit::RenderImage;

/// A visible placement. Coordinates and sizes are in device pixels, except
/// `column` and `row`, which are relative to the current viewport.
#[derive(Clone, PartialEq, Eq)]
pub struct TerminalImage {
    /// Kitty image identifier.
    pub image_id: u32,
    /// Kitty placement identifier within the image.
    pub placement_id: u32,
    /// Viewport-relative cell column.
    pub column: i32,
    /// Viewport-relative cell row; negative for a partially scrolled image.
    pub row: i32,
    /// Horizontal and vertical offset within the anchor cell, in device pixels.
    pub offset: (u32, u32),
    /// Rendered width and height, in device pixels.
    pub size: (u32, u32),
    /// Resolved source crop as x, y, width and height, in image pixels.
    pub source: (u32, u32, u32, u32),
    /// Kitty z-index, ordered around cell backgrounds and text.
    pub z: i32,
    /// Shared GPUI texture with BGRA pixels.
    pub pixels: Arc<RenderImage>,
}

impl std::fmt::Debug for TerminalImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalImage")
            .field("image_id", &self.image_id)
            .field("placement_id", &self.placement_id)
            .field("cell", &(self.column, self.row))
            .field("size", &self.size)
            .field("source", &self.source)
            .field("z", &self.z)
            .finish()
    }
}

#[derive(Default)]
pub(crate) struct ImageCache(HashMap<u32, (u64, Arc<RenderImage>)>);

impl ImageCache {
    pub(crate) fn collect(
        &mut self,
        terminal: &ghostty_vt::Terminal,
    ) -> Result<Arc<[TerminalImage]>, ghostty_vt::Error> {
        let graphics = terminal.kitty_graphics()?;
        let mut iterator = PlacementIterator::new()?;
        let mut placements = iterator.update(&graphics)?;
        let mut visible = Vec::new();
        let mut used = HashSet::new();
        while let Some(placement) = placements.next() {
            let id = placement.image_id()?;
            let Some(image) = graphics.image(id) else {
                continue;
            };
            let info = placement.placement_render_info(&image, terminal)?;
            if !info.viewport_visible || info.source_width == 0 || info.source_height == 0 {
                continue;
            }
            let generation = image.generation()?;
            if self
                .0
                .get(&id)
                .is_none_or(|(stamp, _)| *stamp != generation)
            {
                let channels = match image.format()? {
                    ImageFormat::Rgb => 3,
                    ImageFormat::Rgba => 4,
                    ImageFormat::Gray => 1,
                    ImageFormat::GrayAlpha => 2,
                    _ => continue,
                };
                // Ghostty has already decompressed inline data and decoded PNGs.
                let data = image.data()?;
                let (width, height) = (image.width()?, image.height()?);
                if data.len() != width as usize * height as usize * channels {
                    continue;
                }
                let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
                for p in data.chunks_exact(channels) {
                    let (r, g, b, a) = match channels {
                        1 => (p[0], p[0], p[0], 255),
                        2 => (p[0], p[0], p[0], p[1]),
                        3 => (p[0], p[1], p[2], 255),
                        _ => (p[0], p[1], p[2], p[3]),
                    };
                    bgra.extend_from_slice(&[b, g, r, a]);
                }
                let Some(buffer) = image::RgbaImage::from_raw(width, height, bgra) else {
                    continue;
                };
                self.0.insert(
                    id,
                    (
                        generation,
                        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
                    ),
                );
            }
            used.insert(id);
            visible.push(TerminalImage {
                image_id: id,
                placement_id: placement.placement_id()?,
                column: info.viewport_col,
                row: info.viewport_row,
                offset: (placement.x_offset()?, placement.y_offset()?),
                size: (info.pixel_width, info.pixel_height),
                source: (
                    info.source_x,
                    info.source_y,
                    info.source_width,
                    info.source_height,
                ),
                z: placement.z()?,
                pixels: self.0[&id].1.clone(),
            });
        }
        self.0.retain(|id, _| used.contains(id));
        visible.sort_by_key(|p| (p.z, p.image_id, p.placement_id));
        Ok(visible.into())
    }
}
