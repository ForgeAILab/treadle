use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::selection::Selection;
use ghostty_vt::terminal::{Point, PointCoordinate};
use ghostty_vt::{Terminal, TerminalOptions, terminal::Mode};
use serde::{Deserialize, Serialize};

pub fn configure(terminal: &mut Terminal, settings: &crate::terminal_colors::TerminalSettings) {
    use ghostty_vt::style::RgbColor;
    use ghostty_vt::terminal::{ColorScheme, DeviceAttributes};
    let rgb = |value: u32| RgbColor {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    };
    terminal
        .set_default_fg_color(Some(rgb(settings.foreground)))
        .expect("foreground");
    terminal
        .set_default_bg_color(Some(rgb(settings.background)))
        .expect("background");
    terminal
        .set_default_cursor_color(Some(rgb(settings.cursor)))
        .expect("cursor color");
    let mut palette = terminal.default_color_palette().expect("palette");
    for (entry, color) in palette.0.iter_mut().zip(settings.ansi) {
        *entry = rgb(color);
    }
    terminal
        .set_default_color_palette(Some(palette))
        .expect("palette");
    let bg = rgb(settings.background);
    terminal.set_color_scheme(Some(
        if 299 * u32::from(bg.r) + 587 * u32::from(bg.g) + 114 * u32::from(bg.b) >= 128_000 {
            ColorScheme::Light
        } else {
            ColorScheme::Dark
        },
    ));
    let mut attributes = DeviceAttributes::default();
    attributes.secondary.firmware_version = 1;
    terminal.set_device_attributes(Some(attributes));
    terminal.set_xtversion(Some(format!("Treadle {}", env!("CARGO_PKG_VERSION"))));
    terminal.set_enquiry_response(Some(b"Treadle".to_vec()));
    terminal
        .set_scrollback_max_bytes(Some(if settings.scrollback_lines == 0 {
            0
        } else {
            3 * 1024 * 1024
        }))
        .expect("history bytes");
    terminal
        .set_scrollback_max_lines(Some(settings.scrollback_lines))
        .expect("history lines");
}

pub fn replies(terminal: &mut Terminal) -> Vec<u8> {
    let mut replies = Vec::new();
    for event in terminal.events() {
        if let ghostty_vt::Event::PtyWrite(bytes) = event {
            replies.extend(bytes);
        }
    }
    replies
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cursor {
    pub row: u16,
    pub col: u16,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Screen {
    pub lines: Vec<String>,
    pub cursor: Cursor,
    /// All nonblank text at or after the cursor on its row is faint.
    #[serde(default)]
    pub cursor_suffix_faint: bool,
    pub size: Size,
    pub bracketed_paste: bool,
    #[serde(default)]
    pub modes: crate::terminal_modes::Modes,
    #[serde(default)]
    pub images: Vec<crate::terminal_images::Placement>,
}

pub fn new(rows: u16, cols: u16, history: usize) -> Terminal {
    let mut terminal = Terminal::new(TerminalOptions {
        rows,
        cols,
        max_scrollback: if history == 0 { 0 } else { 3 * 1024 * 1024 },
    })
    .expect("create Ghostty terminal");
    configure_images(&mut terminal);
    terminal
        .set_scrollback_max_lines(Some(history))
        .expect("set history limit");
    terminal
        .set_continuation_max_bytes(1024 * 1024)
        .expect("track VT continuation");
    terminal
}

pub fn configure_images(terminal: &mut Terminal) {
    use ghostty_vt::kitty::graphics::set_png_decoder;
    set_png_decoder(Some(Box::new(crate::terminal_png::PngDecoder::default())))
        .expect("PNG decoder");
    terminal
        .set_kitty_image_storage_limit(32 * 1024 * 1024)
        .expect("image storage limit")
        .set_kitty_image_from_file_allowed(false)
        .expect("disable file images")
        .set_kitty_image_from_shared_mem_allowed(false)
        .expect("disable shared memory images");
}

fn format(terminal: &Terminal, options: FormatterOptions<'_, '_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    Formatter::new(terminal, options)
        .expect("create formatter")
        .format_to(&mut bytes)
        .expect("format terminal");
    bytes
}

pub fn text(terminal: &Terminal) -> String {
    range(
        terminal,
        Point::Active(PointCoordinate { x: 0, y: 0 }),
        Point::Active(PointCoordinate {
            x: terminal.cols().expect("cols") - 1,
            y: u32::from(terminal.rows().expect("rows") - 1),
        }),
    )
}

fn range(terminal: &Terminal, start: Point, end: Point) -> String {
    let selection = Selection::new(
        terminal.grid_ref(start).expect("range start"),
        terminal.grid_ref(end).expect("range end"),
        false,
    );
    String::from_utf8(format(
        terminal,
        FormatterOptions::new()
            .with_format(Format::Plain)
            .with_trim(true)
            .with_unwrap(false)
            .with_selection(&selection),
    ))
    .expect("terminal UTF-8")
}

pub fn vt(terminal: &Terminal) -> Vec<u8> {
    format(terminal, vt_options())
}

fn vt_options<'t, 's>() -> FormatterOptions<'t, 's> {
    FormatterOptions::new()
        .with_format(Format::Vt)
        .with_palette(true)
        .with_modes(true)
        .with_scrolling_region(true)
        .with_tabstops(true)
        .with_pwd(true)
        .with_cursor(true)
        .with_style(true)
        .with_hyperlink(true)
        .with_protection(true)
        .with_keyboard(true)
        .with_kitty_keyboard(true)
        .with_charsets(true)
}

pub fn frame(terminal: &Terminal) -> Vec<u8> {
    frame_inner(terminal, false)
}

pub fn live_frame(terminal: &Terminal) -> Vec<u8> {
    frame_inner(terminal, true)
}

fn frame_inner(terminal: &Terminal, images: bool) -> Vec<u8> {
    let mut bytes = b"\x1bc".to_vec();
    // The VT formatter exports the palette and cell styles, but its default
    // colors are embedder state. Carry their effective values to new viewers.
    for (command, color) in [
        (10, terminal.fg_color()),
        (11, terminal.bg_color()),
        (12, terminal.cursor_color()),
    ] {
        if let Some(rgb) = color.expect("effective color") {
            bytes.extend(
                format!(
                    "\x1b]{command};#{:02x}{:02x}{:02x}\x1b\\",
                    rgb.r, rgb.g, rgb.b
                )
                .as_bytes(),
            );
        }
    }
    // Export the hidden buffer too: a viewer attached in a TUI must still see
    // the original primary screen when that TUI later leaves the alternate one.
    let alternate = terminal.active_screen().ok() == Some(ghostty_vt::screen::Screen::Alternate);
    let mut encoded = Vec::new();
    ghostty_vt::snapshot::encode_to(terminal, &mut encoded).expect("clone presentation buffers");
    let mut copy = ghostty_vt::snapshot::Decoder::from_slice(&encoded)
        .decode()
        .expect("same-version display copy");
    copy.vt_write(if alternate {
        b"\x18\x1b[?1049l"
    } else {
        b"\x18\x1b[?47h"
    });
    copy.events().for_each(drop);
    let paint = |screen: &Terminal, bytes: &mut Vec<u8>, hidden: bool| {
        bytes.extend(format(screen, vt_options().with_modes(!hidden)));
        if hidden {
            bytes.extend(
                format!("\x1b[={}u", screen.kitty_keyboard_flags().unwrap().bits()).as_bytes(),
            );
        }
        if images {
            crate::terminal_images::replay(screen, bytes).expect("replay live images");
        }
    };
    if alternate {
        paint(&copy, &mut bytes, true);
        bytes.extend_from_slice(b"\x1b[?1049h");
        paint(terminal, &mut bytes, false);
    } else {
        bytes.extend_from_slice(b"\x1b[?47h");
        paint(&copy, &mut bytes, true);
        bytes.extend_from_slice(b"\x1b[?47l");
        paint(terminal, &mut bytes, false);
    }
    if !terminal.is_vt_ground().expect("VT state") {
        bytes.extend(terminal.continuation().expect("tracked continuation"));
    }
    bytes
}

pub fn fit_presentation(bytes: &[u8], saved: Size, view: Size) -> Vec<u8> {
    let mut display = new(saved.rows, saved.cols, 100_000);
    display
        .set_scrollback_max_bytes(Some(128 * 1024 * 1024))
        .expect("bounded presentation scratch");
    display.vt_write(bytes);
    display.events().for_each(drop);
    display
        .resize(view.cols, view.rows, 0, 0)
        .expect("fit display grid");
    display.events().for_each(drop);
    let mut model = Vec::new();
    ghostty_vt::snapshot::encode_to(&display, &mut model).expect("clone fitted history");
    let mut primary = ghostty_vt::snapshot::Decoder::from_slice(&model)
        .decode()
        .expect("same-version history copy");
    primary.vt_write(b"\x18\x1b[?47l");
    primary.events().for_each(drop);
    let history = primary.scrollback_rows().unwrap();
    let mut bytes = b"\x1bc".to_vec();
    if history > 0 {
        let selection = Selection::new(
            primary
                .grid_ref(Point::History(PointCoordinate { x: 0, y: 0 }))
                .unwrap(),
            primary
                .grid_ref(Point::History(PointCoordinate {
                    x: view.cols - 1,
                    y: history as u32 - 1,
                }))
                .unwrap(),
            false,
        );
        bytes.extend(format(
            &primary,
            FormatterOptions::new()
                .with_format(Format::Vt)
                .with_trim(true)
                .with_unwrap(false)
                .with_selection(&selection),
        ));
        bytes.extend_from_slice(b"\x1b[0m\r\n");
        bytes.extend_from_slice("\r\n".repeat(usize::from(view.rows)).as_bytes());
    }
    let frame = live_frame(&display);
    bytes.extend_from_slice(frame.strip_prefix(b"\x1bc").unwrap_or(&frame));
    bytes
}

#[cfg(test)]
mod presentation_tests {
    use super::*;

    #[test]
    fn live_checkpoint_keeps_hidden_primary_and_active_unicode_styles_modes_without_effects() {
        let mut terminal = new(6, 50, 100);
        terminal.vt_write(
            "\x1b[31mPRIMARY 界👩‍💻\x1b[?1049h\x1b[?2004h\x1b[2;4HALTERNATE\x07\x1b]52;c;aGk=\x07"
                .as_bytes(),
        );
        let frame = live_frame(&terminal);
        assert!(!frame.contains(&7));
        assert!(!frame.windows(4).any(|w| w == b"\x1b]52"));
        let mut viewer = new(6, 50, 100);
        viewer.vt_write(&frame);
        assert!(text(&viewer).contains("ALTERNATE"));
        assert!(viewer.mode(Mode::BRACKETED_PASTE).unwrap());
        viewer.vt_write(b"\x1b[?1049l");
        terminal.vt_write(b"\x1b[?1049l");
        assert_eq!(
            (viewer.cursor_y().unwrap(), viewer.cursor_x().unwrap()),
            (terminal.cursor_y().unwrap(), terminal.cursor_x().unwrap())
        );
        assert!(text(&viewer).contains("PRIMARY 界👩‍💻"), "{}", text(&viewer));
        assert!(vt(&viewer).windows(2).any(|w| w == b"31"));
    }

    #[test]
    fn fitting_presentation_preserves_history_without_resizing_the_original_model() {
        let mut terminal = new(4, 40, 100);
        terminal.vt_write(b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nLIVE");
        let history = b"\x1bcone\r\ntwo\r\nthree\r\nfour\r\nfive\r\nLIVE";
        let fitted = fit_presentation(
            history,
            Size { cols: 40, rows: 4 },
            Size { cols: 25, rows: 7 },
        );
        let mut viewer = new(7, 25, 100);
        viewer.vt_write(&fitted);
        assert!(read(&viewer, 100, 100).lines.join("\n").contains("one"));
        assert!(text(&viewer).contains("LIVE"));
        assert_eq!(
            (terminal.cols().unwrap(), terminal.rows().unwrap()),
            (40, 4)
        );
    }

    #[test]
    fn fitting_an_alternate_screen_preserves_primary_scrollback_including_its_newest_rows() {
        let mut checkpoint = b"\x1bc".to_vec();
        for n in 0..100 {
            checkpoint.extend(format!("old-{n:03}\r\n").as_bytes());
        }
        checkpoint.extend_from_slice(b"PRIMARY\x1b[?1049hALTERNATE");
        let fitted = fit_presentation(
            &checkpoint,
            Size { rows: 4, cols: 40 },
            Size { rows: 7, cols: 25 },
        );
        let mut viewer = new(7, 25, 1000);
        viewer.vt_write(&fitted);
        assert!(text(&viewer).contains("ALTERNATE"));
        viewer.vt_write(b"\x1b[?1049l");
        let restored = read(&viewer, 100, 1000).lines.join("\n");
        for n in 0..100 {
            assert!(
                restored.contains(&format!("old-{n:03}")),
                "missing old-{n:03}: {restored}"
            );
        }
        assert!(restored.contains("PRIMARY"));
    }
}

pub fn read(terminal: &Terminal, count: usize, history: usize) -> Screen {
    let rows = terminal.rows().expect("rows");
    let cols = terminal.cols().expect("cols");
    let mut visible: Vec<String> = text(terminal)
        .split('\n')
        .map(|s| s.trim_end().to_owned())
        .collect();
    while visible.last().is_some_and(String::is_empty) {
        visible.pop();
    }
    let visible = visible.split_off(visible.len().saturating_sub(count));
    let retained = terminal.scrollback_rows().expect("scrollback rows");
    let take = retained.min(history);
    let mut lines = if take > 0 {
        range(
            terminal,
            Point::History(PointCoordinate {
                x: 0,
                y: (retained - take) as u32,
            }),
            Point::History(PointCoordinate {
                x: cols - 1,
                y: (retained - 1) as u32,
            }),
        )
        .split('\n')
        .map(|s| s.trim_end().to_owned())
        .collect()
    } else {
        Vec::new()
    };
    lines.extend(visible);
    Screen {
        lines,
        cursor: Cursor {
            row: terminal.cursor_y().expect("cursor row"),
            col: terminal.cursor_x().expect("cursor col"),
        },
        cursor_suffix_faint: cursor_suffix_faint(terminal).unwrap_or(false),
        size: Size { rows, cols },
        bracketed_paste: terminal.mode(Mode::BRACKETED_PASTE).expect("paste mode"),
        modes: crate::terminal_modes::read(terminal),
        images: crate::terminal_images::placements(terminal).expect("image placements"),
    }
}

fn cursor_suffix_faint(terminal: &Terminal) -> Result<bool, ghostty_vt::Error> {
    let y = u32::from(terminal.cursor_y()?);
    let mut found = false;
    for x in terminal.cursor_x()?..terminal.cols()? {
        let cell = terminal.grid_ref(Point::Active(PointCoordinate { x, y }))?;
        let codepoint = cell.cell()?.codepoint()?;
        if codepoint == 0 || char::from_u32(codepoint).is_some_and(char::is_whitespace) {
            continue;
        }
        if !cell.style()?.faint {
            return Ok(false);
        }
        found = true;
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn cursor_suffix_faint_requires_visible_text_and_faint_cells_throughout() {
        let mut terminal = new(3, 40, 0);
        for (text, faint) in [
            ("❯ \x1b[2mcontinue\x1b[0m", true),
            ("❯ continue", false),
            ("❯ \x1b[2mcontinue\x1b[0m typing", false),
            ("❯ \x1b[2m  \x1b[0m", false),
            ("❯ \x1b[2m继续\x1b[0m", true),
        ] {
            terminal.vt_write(format!("\x1b[2J\x1b[H{text}\x1b[1;3H").as_bytes());
            assert_eq!(read(&terminal, usize::MAX, 0).cursor_suffix_faint, faint);
        }
    }

    #[test]
    fn captured_claude_suggestion_is_faint_but_identical_typed_drafts_are_not() {
        let mut terminal = new(48, 120, 0);
        for (frame, col, faint) in [
            (
                include_bytes!("../tests/data/claude_21317_suggestion/suggestion.ansi").as_slice(),
                2,
                true,
            ),
            (
                include_bytes!("../tests/data/claude_21317_suggestion/draft.ansi").as_slice(),
                27,
                false,
            ),
            (
                include_bytes!("../tests/data/claude_21317_suggestion/draft-at-start.ansi")
                    .as_slice(),
                2,
                false,
            ),
        ] {
            terminal.vt_write(frame);
            let screen = read(&terminal, usize::MAX, 0);
            assert_eq!(screen.cursor.row, 44);
            assert_eq!(screen.cursor.col, col);
            assert_eq!(screen.lines[44], "❯\u{a0}go ahead and implement it");
            assert_eq!(screen.cursor_suffix_faint, faint);
        }
    }

    #[test]
    fn kitty_budget_is_bounded_and_external_media_are_disabled_on_both_screens() {
        let mut terminal = new(10, 20, 100);
        for switch in [b"".as_slice(), b"\x1b[?1049h", b"\x1b[?1049l"] {
            terminal.vt_write(switch);
            assert_eq!(
                terminal.kitty_image_storage_limit().unwrap(),
                32 * 1024 * 1024
            );
            assert!(!terminal.is_kitty_image_from_file_allowed().unwrap());
            assert!(!terminal.is_kitty_image_from_shared_mem_allowed().unwrap());
        }
        terminal.set_kitty_image_storage_limit(4).unwrap();
        terminal.vt_write(b"\x1b_Ga=T,f=32,s=2,v=1,i=1;/wAA/wD/AP8=\x1b\\");
        assert!(terminal.kitty_graphics().unwrap().image(1).is_none());
        terminal.vt_write(b"\x1b_Ga=T,f=32,s=1,v=1,i=2;/wAA/w==\x1b\\");
        assert!(terminal.kitty_graphics().unwrap().image(2).is_some());
    }

    #[test]
    fn file_and_temp_file_transfers_are_refused_without_reading_or_unlinking_the_file() {
        use base64::Engine as _;
        let path = std::env::temp_dir().join(format!(
            "treadle-kitty-{}",
            crate::sessions::uuid().unwrap()
        ));
        std::fs::write(&path, [255, 0, 0, 255]).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(path.to_str().unwrap());
        let mut terminal = new(10, 20, 0);
        for medium in ['f', 't', 's'] {
            terminal.vt_write(
                format!("\x1b_Ga=T,f=32,s=1,v=1,i=1,t={medium};{encoded}\x1b\\").as_bytes(),
            );
            assert!(terminal.kitty_graphics().unwrap().image(1).is_none());
            assert_eq!(std::fs::read(&path).unwrap(), [255, 0, 0, 255]);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn new_viewer_receives_effective_colors_palette_and_parser_continuation() {
        let mut terminal = new(3, 30, 100);
        configure(&mut terminal, &Default::default());
        terminal.vt_write(b"\x1b]10;#112233\x07\x1b]11;#445566\x07\x1b]12;#778899\x07\x1b]4;3;#aabbcc\x07\x1b[?2004hhello\x1b[2;");
        let mut viewer = new(3, 30, 100);
        viewer.vt_write(&frame(&terminal));
        assert_eq!(viewer.fg_color().unwrap(), terminal.fg_color().unwrap());
        assert_eq!(viewer.bg_color().unwrap(), terminal.bg_color().unwrap());
        assert_eq!(
            viewer.cursor_color().unwrap(),
            terminal.cursor_color().unwrap()
        );
        assert_eq!(
            viewer.color_palette().unwrap().0,
            terminal.color_palette().unwrap().0
        );
        viewer.vt_write(b"3HX");
        terminal.vt_write(b"3HX");
        assert_eq!(text(&viewer), text(&terminal));
        assert_eq!(viewer.cursor_x().unwrap(), terminal.cursor_x().unwrap());
        assert!(viewer.mode(Mode::BRACKETED_PASTE).unwrap());
    }

    pub const QUERIES: &[(&[u8], &[u8])] = &[
        (b"\x1b[c", b"\x1b[?62;22c"),
        (b"\x1b[>c", b"\x1b[>1;1;0c"),
        (b"\x1b[5n", b"\x1b[0n"),
        (b"\x1b[2;3H\x1b[6n", b"\x1b[2;3R"),
        (b"\x1b]10;?\x07", b"\x1b]10;rgb:dcdc/e0e0/e5e5\x07"),
        (b"\x1b]11;?\x07", b"\x1b]11;rgb:0c0c/0f0f/1414\x07"),
        (b"\x1b]12;?\x07", b"\x1b]12;rgb:dcdc/e0e0/e5e5\x07"),
        (b"\x1b]4;3;?\x07", b"\x1b]4;3;rgb:f0f0/c6c6/7474\x07"),
        (b"\x1b[>q", b"\x1bP>|Treadle 0.1.0\x1b\\"),
        (b"\x1b[14t", b"\x1b[4;0;0t"),
        (b"\x1b[18t", b"\x1b[8;27;91t"),
        (b"\x05", b"Treadle"),
        (b"\x1b[?996n", b"\x1b[?997;1n"),
    ];

    #[test]
    fn queries_have_exact_answers_at_every_write_boundary() {
        for &(query, expected) in QUERIES {
            for split in 0..=query.len() {
                let mut terminal = new(27, 91, 0);
                configure(&mut terminal, &Default::default());
                terminal.resize(91, 27, 0, 0).unwrap();
                terminal.vt_write(&query[..split]);
                let mut actual = replies(&mut terminal);
                terminal.vt_write(&query[split..]);
                actual.extend(replies(&mut terminal));
                assert_eq!(actual, expected, "query {query:?}, split {split}");
            }
        }
    }

    #[test]
    fn color_settings_overrides_resets_and_geometry_use_the_model() {
        let mut terminal = new(27, 91, 0);
        let mut settings = crate::terminal_colors::TerminalSettings {
            foreground: 0x112233,
            background: 0xffffff,
            cursor: 0x778899,
            ..Default::default()
        };
        settings.ansi[3] = 0xaabbcc;
        configure(&mut terminal, &settings);
        terminal.resize(40, 12, 8, 16).unwrap();
        terminal.vt_write(b"\x1b]10;?;?;?\x1b\\\x1b]4;3;?\x07\x1b[14t\x1b[18t\x1b[?996n");
        assert_eq!(replies(&mut terminal), b"\x1b]10;rgb:1111/2222/3333\x1b\\\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b]12;rgb:7777/8888/9999\x1b\\\x1b]4;3;rgb:aaaa/bbbb/cccc\x07\x1b[4;192;320t\x1b[8;12;40t\x1b[?997;2n");
        terminal.vt_write(b"\x1b]11;#445566\x07\x1b]11;?\x07\x1b]111\x07\x1b]11;?\x07");
        assert_eq!(
            replies(&mut terminal),
            b"\x1b]11;rgb:4444/5555/6666\x07\x1b]11;rgb:ffff/ffff/ffff\x07"
        );
    }
    #[test]
    fn history_pages_preserve_order_duplicates_and_screen_tail() {
        let mut terminal = new(3, 30, 10_000);
        for i in 0..210 {
            terminal.vt_write(format!("line {i}\r\n").as_bytes());
        }
        terminal.vt_write(b"last\x1b[?2004h");
        let screen = read(&terminal, 1, 200);
        assert_eq!(screen.lines.len(), 201);
        assert_eq!(screen.lines[0], "line 8");
        assert_eq!(screen.lines[199], "line 207");
        assert_eq!(screen.lines[200], "last");
        assert_eq!(screen.cursor.row, 2);
        assert_eq!(screen.cursor.col, 4);
        assert!(screen.bracketed_paste);
        assert!(terminal.is_viewport_active().unwrap());
        let mut terminal = new(2, 20, 10_000);
        terminal.vt_write(b"same\r\nsame\r\nsame\r\nlast");
        assert_eq!(
            read(&terminal, usize::MAX, usize::MAX).lines,
            ["same", "same", "same", "last"]
        );
    }
}
