use ghostty_vt::Terminal;
use ghostty_vt::kitty::graphics::PlacementIterator;
use serde::{Deserialize, Serialize};

pub fn replay(terminal: &Terminal, bytes: &mut Vec<u8>) -> Result<(), ghostty_vt::Error> {
    use base64::Engine as _;
    use ghostty_vt::kitty::graphics::ImageFormat;
    let graphics = terminal.kitty_graphics()?;
    let mut iterator = PlacementIterator::new()?;
    let mut placements = iterator.update(&graphics)?;
    let mut sent = std::collections::HashSet::new();
    let mut started = false;
    while let Some(p) = placements.next() {
        let id = p.image_id()?;
        let Some(image) = graphics.image(id) else {
            continue;
        };
        let Some(position) = p.viewport_pos(&image, terminal)? else {
            continue;
        };
        // A newly connected viewer starts with the active screen. Placements
        // pinned wholly in scrollback are not part of that text-only replay.
        if position.row < 0 || position.col < 0 {
            continue;
        }
        if !started {
            bytes.extend_from_slice(b"\x1b[?6l");
            started = true;
        }
        if sent.insert(id) {
            let format = match image.format()? {
                ImageFormat::Rgb => 24,
                ImageFormat::Rgba => 32,
                _ => continue,
            };
            let encoded = base64::engine::general_purpose::STANDARD.encode(image.data()?);
            let chunks = encoded.as_bytes().chunks(4096);
            let count = chunks.len();
            for (index, chunk) in chunks.enumerate() {
                let more = u8::from(index + 1 < count);
                if index == 0 {
                    bytes.extend_from_slice(
                        format!(
                            "\x1b_Ga=t,f={format},s={},v={},i={id},q=2,m={more};",
                            image.width()?,
                            image.height()?
                        )
                        .as_bytes(),
                    );
                } else {
                    bytes.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
                }
                bytes.extend_from_slice(chunk);
                bytes.extend_from_slice(b"\x1b\\");
            }
        }
        bytes.extend_from_slice(format!("\x1b[{};{}H\x1b_Ga=p,i={id},p={},c={},r={},x={},y={},w={},h={},X={},Y={},z={},C=1,q=2\x1b\\", position.row + 1, position.col + 1, p.placement_id()?, p.columns()?, p.rows()?, p.source_x()?, p.source_y()?, p.source_width()?, p.source_height()?, p.x_offset()?, p.y_offset()?, p.z()?).as_bytes());
    }
    if started {
        restore_cursor(terminal, bytes)?;
    }
    Ok(())
}

fn restore_cursor(terminal: &Terminal, bytes: &mut Vec<u8>) -> Result<(), ghostty_vt::Error> {
    use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
    use ghostty_vt::selection::Selection;
    use ghostty_vt::terminal::{Mode, Point, PointCoordinate};
    let row = terminal.cursor_y()?;
    let col = terminal.cursor_x()?;
    let origin = terminal.mode(Mode::ORIGIN)?;
    let (top, left) = if origin {
        let mut model = Vec::new();
        ghostty_vt::snapshot::encode_to(terminal, &mut model)?;
        let mut copy = ghostty_vt::snapshot::Decoder::from_slice(&model).decode()?;
        copy.vt_write(b"\x18\x1b[?6h\x1b[H");
        copy.events().for_each(drop);
        (copy.cursor_y()?, copy.cursor_x()?)
    } else {
        (0, 0)
    };
    let cursor_row = row.saturating_sub(top) + 1;
    let cursor_col = col.saturating_sub(left) + 1;
    if origin {
        bytes.extend_from_slice(b"\x1b[?6h");
    }
    if terminal.is_cursor_pending_wrap()? {
        // Repaint the row to restore pending wrap, including a wide final glyph.
        // DECSC/DECRC would overwrite the child's saved cursor.
        bytes.extend(format!("\x1b[{cursor_row};1H").as_bytes());
        let point = |x| {
            Point::Active(PointCoordinate {
                x,
                y: u32::from(row),
            })
        };
        let selection = Selection::new(
            terminal.grid_ref(point(left))?,
            terminal.grid_ref(point(col))?,
            false,
        );
        Formatter::new(
            terminal,
            FormatterOptions::new()
                .with_format(Format::Vt)
                .with_selection(&selection)
                .with_style(true)
                .with_hyperlink(true)
                .with_protection(true)
                .with_charsets(true),
        )?
        .format_to(bytes)?;
    } else {
        bytes.extend(format!("\x1b[{cursor_row};{cursor_col}H").as_bytes());
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    pub width: u32,
    pub height: u32,
    pub columns: u32,
    pub rows: u32,
    pub z: i32,
    pub virtual_placement: bool,
    pub column: Option<i32>,
    pub row: Option<i32>,
    pub source: [u32; 4],
}

pub fn placements(terminal: &Terminal) -> Result<Vec<Placement>, ghostty_vt::Error> {
    let graphics = terminal.kitty_graphics()?;
    let mut iterator = PlacementIterator::new()?;
    let mut placements = iterator.update(&graphics)?;
    let mut result = Vec::new();
    while let Some(p) = placements.next() {
        let image_id = p.image_id()?;
        let Some(image) = graphics.image(image_id) else {
            continue;
        };
        let position = p.viewport_pos(&image, terminal)?;
        let crop = p.source_rect(&image)?;
        result.push(Placement {
            image_id,
            placement_id: p.placement_id()?,
            width: image.width()?,
            height: image.height()?,
            columns: p.columns()?,
            rows: p.rows()?,
            z: p.z()?,
            virtual_placement: p.is_virtual()?,
            column: position.map(|pos| pos.col),
            row: position.map(|pos| pos.row),
            source: [crop.x, crop.y, crop.width, crop.height],
        });
    }
    result.sort_by_key(|p| (p.z, p.image_id, p.placement_id));
    Ok(result)
}

#[cfg(test)]
mod tests {
    #[test]
    fn replay_preserves_origin_pending_wrap_and_the_childs_saved_cursor() {
        let preludes: [&[u8]; 2] = [
            b"\x1b[3;8r\x1b[?6h\x1b[H\x1b_Ga=T,f=32,s=1,v=1,i=7,p=2,c=3,r=2,C=1,q=2;/wAA/w==\x1b\\\x1b[1;1H\x1b7\x1b[2;1Habcdefghijklmnopqrst",
            "\x1b[?69h\x1b[4;18s\x1b[3;8r\x1b[?6h\x1b[H\x1b_Ga=T,f=32,s=1,v=1,i=7,p=2,c=3,r=2,C=1,q=2;/wAA/w==\x1b\\\x1b[1;1H\x1b7\x1b[2;1Habcdefghijklm界".as_bytes(),
        ];
        for prelude in preludes {
            let mut original = crate::terminal_screen::new(10, 20, 100);
            let mut viewer = crate::terminal_screen::new(10, 20, 100);
            for terminal in [&mut original, &mut viewer] {
                terminal.resize(20, 10, 8, 16).unwrap();
                terminal.vt_write(prelude);
            }
            assert!(original.is_cursor_pending_wrap().unwrap());
            let mut replay = Vec::new();
            super::replay(&original, &mut replay).unwrap();
            assert!(!replay.windows(2).any(|s| s == b"\x1b7" || s == b"\x1b8"));
            viewer.vt_write(&replay);
            assert!(viewer.is_cursor_pending_wrap().unwrap());
            for tail in [b"X".as_slice(), b"\x1b8Z".as_slice()] {
                original.vt_write(tail);
                viewer.vt_write(tail);
                assert_eq!(
                    crate::terminal_screen::text(&viewer),
                    crate::terminal_screen::text(&original)
                );
                assert_eq!(
                    (viewer.cursor_y().unwrap(), viewer.cursor_x().unwrap()),
                    (original.cursor_y().unwrap(), original.cursor_x().unwrap())
                );
                assert_eq!(
                    viewer.mode(ghostty_vt::terminal::Mode::ORIGIN).unwrap(),
                    original.mode(ghostty_vt::terminal::Mode::ORIGIN).unwrap()
                );
            }
        }
    }

    #[test]
    fn peek_lists_live_images_but_hibernate_snapshots_restore_only_text() {
        let mut terminal = crate::terminal_screen::new(10, 20, 100);
        terminal.resize(20, 10, 8, 16).unwrap();
        terminal
            .vt_write(b"hello\x1b[3;4H\x1b_Ga=T,f=32,s=1,v=1,i=7,p=2,c=3,r=2,z=-1;/wAA/w==\x1b\\");
        let screen = crate::terminal_screen::read(&terminal, 20, 0);
        let json = serde_json::to_value(screen).unwrap();
        assert_eq!(json["images"][0]["image_id"], 7);
        assert_eq!(json["images"][0]["column"], 3);
        assert_eq!(json["images"][0]["row"], 2);
        let mut viewer = crate::terminal_screen::new(10, 20, 100);
        viewer.resize(20, 10, 8, 16).unwrap();
        viewer.vt_write(&crate::terminal_screen::live_frame(&terminal));
        let live = super::placements(&viewer).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].column, Some(3));
        assert_eq!(live[0].row, Some(2));
        let restored = crate::snapshot::Snapshot::capture(&terminal).terminal();
        assert!(super::placements(&restored).unwrap().is_empty());
        assert!(crate::terminal_screen::text(&restored).contains("hello"));
        terminal.vt_write(b"\x1b_Ga=d,d=I,i=7\x1b\\");
        assert!(super::placements(&terminal).unwrap().is_empty());
    }
}
