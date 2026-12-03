use std::{io, path::Path};

use gpui_cn::terminal::Viewport;
#[path = "../../src/snapshot_format.rs"]
mod format;

pub struct Replay {
    cols: u16,
    rows: u16,
    frame: Vec<u8>,
}

impl Replay {
    pub fn load(worktree: &Path, task: &str, shared: bool) -> io::Result<Self> {
        let dot = worktree.join(".treadle");
        let safe_id = !task.is_empty()
            && task
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if !safe_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid task id",
            ));
        }
        let path = if shared {
            dot.join(format!("snapshot-{task}.bin"))
        } else {
            dot.join("snapshot.bin")
        };
        let bytes = std::fs::read(path)?;
        Self::decode(&bytes)
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        let snapshot = format::Snapshot::decode(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Self {
            cols: snapshot.cols,
            rows: snapshot.rows,
            frame: snapshot.screen,
        })
    }

    pub fn fit(self, bytes: Vec<u8>, pane: Viewport) -> Vec<u8> {
        if (pane.columns(), pane.rows()) == (self.cols, self.rows)
            || !bytes.starts_with(&self.frame)
        {
            return bytes;
        }
        // CUP addresses past the pane bottom clamp to its final row. Parse at
        // the saved size first, then crop/resize the complete screen so those
        // rows cannot repeatedly overwrite the pane's last visible line.
        use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols: self.cols,
            rows: self.rows,
            max_scrollback: 0,
        })
        .expect("create saved-screen display");
        terminal.vt_write(&self.frame);
        terminal.events().for_each(drop);
        let cursor = (terminal.cursor_x().unwrap(), terminal.cursor_y().unwrap());
        let wrap = terminal
            .mode(ghostty_vt::terminal::Mode::WRAPAROUND)
            .unwrap();
        let origin = terminal.mode(ghostty_vt::terminal::Mode::ORIGIN).unwrap();
        terminal
            .set_mode(ghostty_vt::terminal::Mode::ORIGIN, false)
            .unwrap();
        terminal
            .set_mode(ghostty_vt::terminal::Mode::WRAPAROUND, false)
            .unwrap();
        if pane.rows() < self.rows {
            terminal.vt_write(format!("\x1b[{};1H\x1b[J", pane.rows() + 1).as_bytes());
        }
        // Anchor the crop at the top; resize otherwise keeps the cursor's bottom
        // rows and reflows primary-screen text into narrower panes.
        terminal.vt_write(b"\x18\x1b[H");
        terminal
            .resize(pane.columns(), pane.rows(), 0, 0)
            .expect("fit saved screen");
        terminal.vt_write(
            format!(
                "\x1b[{};{}H",
                cursor.1.min(pane.rows() - 1) + 1,
                cursor.0.min(pane.columns() - 1) + 1
            )
            .as_bytes(),
        );
        terminal
            .set_mode(ghostty_vt::terminal::Mode::WRAPAROUND, wrap)
            .unwrap();
        terminal
            .set_mode(ghostty_vt::terminal::Mode::ORIGIN, origin)
            .unwrap();
        terminal.events().for_each(drop);
        let mut fitted = b"\x18\x1b[0m\x1b[H\x1b[2J".to_vec();
        Formatter::new(
            &terminal,
            FormatterOptions::new()
                .with_format(Format::Vt)
                .with_unwrap(false)
                .with_modes(true)
                .with_scrolling_region(true)
                .with_tabstops(true)
                .with_cursor(true)
                .with_style(true)
                .with_hyperlink(true)
                .with_protection(true)
                .with_charsets(true),
        )
        .expect("saved-screen formatter")
        .format_to(&mut fitted)
        .expect("format fitted saved screen");
        let mut output = Vec::with_capacity(bytes.len() + fitted.len());
        // Retain replay/scrollback, replace only the final visible screen, and
        // leave any buffered live redraw after the snapshot in its original order.
        output.extend_from_slice(&self.frame);
        output.extend_from_slice(&fitted);
        output.extend_from_slice(&bytes[self.frame.len()..]);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_preview_scrolls_and_copies_text_in_the_real_terminal_engine() {
        use gpui_cn::terminal::{
            Engine, EngineOptions, FrameSink, FrameSource, StartOptions, StreamSource,
            TerminalInput,
        };
        use gpui_cn::terminal::{frame::CellSelection, input::ScrollRequest};
        let bytes = b"First answer\r\nSecond line\r\nLatest answer";
        let pane = Viewport::new(40, 2, 8, 16).unwrap();
        let fitted = saved(41, 2, bytes).fit(bytes.to_vec(), pane);
        let (source, peer) = StreamSource::new();
        let (sink, _) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default().with_viewport(pane))
            .unwrap();
        peer.output(&fitted);
        let wait = |text: &str| {
            crate::test_wait::until(text, || {
                handle.request_frame();
                sink.take()
                    .is_some_and(|snapshot| snapshot.frame.text().contains(text))
                    .then_some(())
            });
        };
        wait("Latest answer");
        handle
            .input(TerminalInput::Scroll(ScrollRequest::Top))
            .unwrap();
        wait("First answer");
        let copied = handle
            .copy(CellSelection::new((0, 0), (11, 0), false))
            .unwrap();
        let text = crate::test_wait::until("copy completes", || copied.try_recv().ok());
        assert_eq!(text.unwrap(), "First answer");
        handle.close();
    }

    #[test]
    fn guest_snapshot_metadata_does_not_use_the_main_worktrees_snapshot() {
        let path = std::env::temp_dir().join(format!(
            "treadle-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dot = path.join(".treadle");
        std::fs::create_dir_all(&dot).unwrap();
        let encoded = |text: &[u8]| encoded(91, 27, text);
        std::fs::write(dot.join("snapshot.bin"), encoded(b"root")).unwrap();
        std::fs::write(dot.join("snapshot-t1.bin"), encoded(b"guest")).unwrap();
        assert!(
            Replay::load(&path, "root", false)
                .unwrap()
                .frame
                .ends_with(b"root")
        );
        assert!(
            Replay::load(&path, "t1", true)
                .unwrap()
                .frame
                .ends_with(b"guest")
        );
        assert!(Replay::load(&path, "t2", true).is_err());
        std::fs::remove_dir_all(path).unwrap();
    }

    fn encoded(cols: u16, rows: u16, screen: &[u8]) -> Vec<u8> {
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols,
            rows,
            ..Default::default()
        })
        .unwrap();
        terminal.vt_write(screen);
        let mut model = Vec::new();
        ghostty_vt::snapshot::encode_to(&terminal, &mut model).unwrap();
        let mut bytes = b"TREADLE2".to_vec();
        bytes.extend(cols.to_le_bytes());
        bytes.extend(rows.to_le_bytes());
        bytes.extend((screen.len() as u32).to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(screen);
        bytes.extend((model.len() as u32).to_le_bytes());
        bytes.extend(model);
        bytes.extend(b"[]");
        bytes
    }

    fn saved(cols: u16, rows: u16, screen: &[u8]) -> Replay {
        Replay::decode(&encoded(cols, rows, screen)).unwrap()
    }

    fn visible(cols: u16, rows: u16, bytes: &[u8]) -> String {
        use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
        use ghostty_vt::selection::Selection;
        use ghostty_vt::terminal::{Point, PointCoordinate};
        let mut terminal = ghostty_vt::Terminal::new(ghostty_vt::TerminalOptions {
            cols,
            rows,
            ..Default::default()
        })
        .unwrap();
        terminal.vt_write(bytes);
        let selection = Selection::new(
            terminal
                .grid_ref(Point::Active(PointCoordinate { x: 0, y: 0 }))
                .unwrap(),
            terminal
                .grid_ref(Point::Active(PointCoordinate {
                    x: cols - 1,
                    y: rows as u32 - 1,
                }))
                .unwrap(),
            false,
        );
        let mut text = Vec::new();
        Formatter::new(
            &terminal,
            FormatterOptions::new()
                .with_format(Format::Plain)
                .with_trim(true)
                .with_selection(&selection),
        )
        .unwrap()
        .format_to(&mut text)
        .unwrap();
        String::from_utf8(text)
            .unwrap()
            .trim_end_matches('\n')
            .to_owned()
    }

    #[test]
    fn cold_preview_fits_with_an_unknown_or_corrupt_native_model() {
        let screen = b"\x1b[H\x1b[JTOP\x1b[2;1HLAST";
        for corrupt in [false, true] {
            let mut bytes = encoded(12, 2, screen);
            if corrupt {
                bytes[24 + screen.len()] ^= 0xff;
            } else {
                bytes[16..20].copy_from_slice(&37u32.to_le_bytes());
            }
            let replay = Replay::decode(&bytes).unwrap();
            let fitted = replay.fit(screen.to_vec(), Viewport::new(12, 4, 8, 16).unwrap());
            assert!(fitted.starts_with(screen));
            assert_eq!(visible(12, 4, &fitted), "TOP\nLAST");
        }
    }

    #[test]
    fn taller_saved_screen_cannot_overwrite_the_last_pane_row() {
        let bytes =
            b"\x1b[?1049h\x1b[H\x1b[JTOP\x1b[2;1HSECOND\x1b[3;1H123456789012\x1b[4;1HCROPPED";
        assert!(visible(12, 3, bytes).contains("CROPPED"));
        let pane = Viewport::new(12, 3, 8, 16).unwrap();
        let replay = saved(12, 4, bytes);
        let frame = replay.frame.clone();
        let fitted = replay.fit(frame, pane);
        assert_eq!(visible(12, 3, &fitted), "TOP\nSECOND\n123456789012");
        use gpui_cn::terminal::{FixtureSource, FrameSink, FrameSource, StartOptions};
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(FixtureSource::new(fitted))
            .start(sink.clone(), StartOptions::default().with_viewport(pane))
            .unwrap();
        assert_eq!(
            sink.take().unwrap().frame.text(),
            "TOP\nSECOND\n123456789012"
        );
        handle.close();
    }

    #[test]
    fn shorter_saved_screen_stays_above_blank_rows_and_live_output_follows_it() {
        let bytes = b"\x1b[H\x1b[JTOP\x1b[2;1HLAST";
        let replay = saved(12, 2, bytes);
        let mut buffered = replay.frame.clone();
        buffered.extend_from_slice(b"\x1b[4;1HLIVE");
        let fitted = replay.fit(buffered, Viewport::new(12, 4, 8, 16).unwrap());
        assert_eq!(visible(12, 4, &fitted), "TOP\nLAST\n\nLIVE");
    }

    #[test]
    fn primary_saved_screen_crops_rows_and_columns_without_reflow() {
        let bytes = b"\x1b[H\x1b[JTOPabcdefghi\x1b[2;1HSECONDabcdef\x1b[3;1HTHIRD\x1b[4;1HCROPPED";
        let fitted = saved(12, 4, bytes).fit(bytes.to_vec(), Viewport::new(6, 3, 8, 16).unwrap());
        assert_eq!(visible(6, 3, &fitted), "TOPabc\nSECOND\nTHIRD");
    }

    #[test]
    fn stale_metadata_does_not_change_a_different_replay() {
        let bytes = b"different snapshot".to_vec();
        assert_eq!(
            saved(12, 4, b"old").fit(bytes.clone(), Viewport::new(12, 3, 8, 16).unwrap()),
            bytes
        );
        for bytes in [b"".as_slice(), b"TREADLE1".as_slice()] {
            assert!(Replay::decode(bytes).is_err());
        }
    }
}
