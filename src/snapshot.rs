//! Versioned terminal snapshots, kept in the worktree rather than the board JSON.

#[path = "snapshot_format.rs"]
mod format;
pub use format::Snapshot;

impl Snapshot {
    pub fn encode(&self) -> Vec<u8> {
        let Some(model) = &self.model else {
            return self.sanitized().encode();
        };
        let mut bytes = b"TREADLE2".to_vec();
        bytes.extend(self.cols.to_le_bytes());
        bytes.extend(self.rows.to_le_bytes());
        bytes.extend((self.screen.len() as u32).to_le_bytes());
        bytes.extend(format::MODEL_FORMAT.to_le_bytes());
        bytes.extend(&self.screen);
        bytes.extend((model.len() as u32).to_le_bytes());
        bytes.extend(model);
        bytes.extend(serde_json::to_vec(&self.history).expect("history JSON"));
        bytes
    }

    pub fn new(cols: u16, rows: u16, screen: &[u8]) -> Self {
        let mut terminal = crate::terminal_screen::new(rows, cols, 100_000);
        terminal.vt_write(screen);
        Self::capture(&terminal).sanitized()
    }

    pub fn capture(terminal: &ghostty_vt::Terminal) -> Self {
        let mut model = Vec::new();
        ghostty_vt::snapshot::encode_to(terminal, &mut model).expect("encode Ghostty snapshot");
        Self {
            cols: terminal.cols().expect("terminal columns"),
            rows: terminal.rows().expect("terminal rows"),
            screen: crate::terminal_screen::frame(terminal),
            model: Some(model),
            model_error: None,
            history: Vec::new(),
        }
    }

    pub fn frame(&self) -> Vec<u8> {
        let mut frame = self.screen.clone();
        frame.extend_from_slice(crate::terminal_modes::INPUT_RESET);
        frame
    }

    pub fn lines(&self, count: usize) -> Vec<String> {
        self.read_screen(count, 0).lines
    }

    pub fn read_screen(&self, count: usize, history: usize) -> crate::terminal_screen::Screen {
        self.read_from(&self.terminal(), count, history.min(100_000))
    }

    pub fn read_from(
        &self,
        terminal: &ghostty_vt::Terminal,
        count: usize,
        history: usize,
    ) -> crate::terminal_screen::Screen {
        let mut result = crate::terminal_screen::read(terminal, count, history);
        if history == 0 {
            return result;
        }
        let mut paints = crate::terminal_history::History::default();
        for line in &self.history {
            paints.remember(line, 100_000);
        }
        let visible = crate::terminal_screen::read(terminal, usize::MAX, 0)
            .lines
            .len()
            .min(count);
        let remaining = history.saturating_sub(result.lines.len().saturating_sub(visible));
        let mut previous = paints.before(&result.lines, remaining);
        previous.append(&mut result.lines);
        result.lines = previous;
        result
    }

    pub fn terminal(&self) -> ghostty_vt::Terminal {
        let mut terminal = if let Some(model) = &self.model {
            let mut decoder = ghostty_vt::snapshot::Decoder::from_slice(model);
            decoder
                .set_retain_continuation(true)
                .expect("retain continuation");
            decoder.decode().expect("validated Ghostty snapshot")
        } else {
            eprintln!(
                "treadle: terminal snapshot: rebuilding {}x{} from VT bytes: {}",
                self.cols,
                self.rows,
                self.model_error.as_deref().unwrap_or("native model absent")
            );
            let mut terminal = crate::terminal_screen::new(self.rows, self.cols, 100_000);
            terminal.vt_write(&self.screen);
            terminal
        };
        terminal
            .set_kitty_image_storage_limit(0)
            .expect("discard saved images");
        crate::terminal_screen::configure_images(&mut terminal);
        crate::terminal_modes::sanitize(&mut terminal);
        terminal
    }

    pub fn sanitized(&self) -> Self {
        let terminal = self.terminal();
        let mut model = Vec::new();
        ghostty_vt::snapshot::encode_to(&terminal, &mut model).expect("sanitized snapshot");
        Self {
            rows: self.rows,
            cols: self.cols,
            screen: crate::terminal_screen::frame(&terminal),
            model: Some(model),
            model_error: None,
            history: self.history.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitized_snapshots_preserve_both_screens_and_visual_state_with_no_input_modes() {
        use ghostty_vt::terminal::Mode;
        for alternate in [false, true] {
            let mut terminal = crate::terminal_screen::new(5, 30, 100);
            terminal.vt_write(b"primary\x1b[>31u\x1b[?47hsecondary\x1b[>31u\x1b[?47l");
            if alternate {
                terminal.vt_write(b"\x1b[?47h");
            }
            terminal.vt_write(b"\x1b[?1003h\x1b[?1006h\x1b[?1007h\x1b[?1004h\x1b[?2004h\x1b[?25l\x1b[?7l\x1b]11;#112233\x07\x1b[1m\x1b[2;3Hstyled");
            let before = crate::terminal_screen::read(&terminal, 100, 100);
            let mut model = Vec::new();
            ghostty_vt::snapshot::encode_to(&terminal, &mut model).unwrap();
            let saved = Snapshot {
                rows: 5,
                cols: 30,
                screen: crate::terminal_screen::frame(&terminal),
                model: Some(model),
                model_error: None,
                history: Vec::new(),
            }
            .sanitized();
            let mut native =
                ghostty_vt::snapshot::Decoder::from_slice(saved.model.as_deref().unwrap())
                    .decode()
                    .unwrap();
            let mut viewer = crate::terminal_screen::new(5, 30, 100);
            viewer.vt_write(&saved.frame());
            for restored in [&mut native, &mut viewer] {
                assert_eq!(
                    crate::terminal_screen::read(restored, 100, 100).lines,
                    before.lines
                );
                assert_eq!(restored.cursor_x().unwrap(), before.cursor.col);
                assert_eq!(restored.cursor_y().unwrap(), before.cursor.row);
                assert_eq!(
                    restored.active_screen().unwrap(),
                    terminal.active_screen().unwrap()
                );
                assert_eq!(restored.bg_color().unwrap(), terminal.bg_color().unwrap());
                for mode in [Mode::CURSOR_VISIBLE, Mode::WRAPAROUND] {
                    assert_eq!(restored.mode(mode).unwrap(), terminal.mode(mode).unwrap());
                }
                assert_eq!(
                    crate::terminal_modes::read(restored),
                    crate::terminal_modes::Modes {
                        alternate_screen: alternate,
                        ..Default::default()
                    }
                );
                assert!(restored.kitty_keyboard_flags().unwrap().is_empty());
            }
            native.vt_write(if alternate {
                b"\x1b[?47l"
            } else {
                b"\x1b[?47h"
            });
            native.vt_write(b"\x1b[<u");
            assert!(
                native.kitty_keyboard_flags().unwrap().is_empty(),
                "inactive Kitty stack cleared"
            );
            assert!(
                crate::terminal_screen::text(&native).contains(if alternate {
                    "primary"
                } else {
                    "secondary"
                })
            );
        }
    }

    #[test]
    fn native_snapshot_retains_scrollback_and_colors_but_drops_input_and_continuation() {
        let mut terminal = crate::terminal_screen::new(3, 30, 100);
        terminal.vt_write(b"old\r\nsame\r\nsame\r\ncurrent\x1b[?2004h\x1b]11;#112233\x07\x1b[2;");
        let before = crate::terminal_screen::read(&terminal, usize::MAX, 100);
        let mut model = Vec::new();
        ghostty_vt::snapshot::encode_to(&terminal, &mut model).unwrap();
        let saved = Snapshot {
            rows: 3,
            cols: 30,
            screen: crate::terminal_screen::frame(&terminal),
            model: Some(model),
            model_error: None,
            history: Vec::new(),
        };
        let encoded = saved.encode();
        assert_eq!(Snapshot::decode(&encoded).unwrap(), saved);
        let mut restored = saved.terminal();
        assert_eq!(
            crate::terminal_screen::read(&restored, usize::MAX, 100).lines,
            before.lines
        );
        assert!(
            !restored
                .mode(ghostty_vt::terminal::Mode::BRACKETED_PASTE)
                .unwrap()
        );
        assert_eq!(
            restored.bg_color().unwrap(),
            Some(ghostty_vt::style::RgbColor {
                r: 0x11,
                g: 0x22,
                b: 0x33
            })
        );
        restored.vt_write(b"3HX");
        assert!(restored.is_vt_ground().unwrap());
        assert!(crate::terminal_screen::text(&restored).contains("current3HX"));
        for end in [0, 19, 20, encoded.len() - 2, encoded.len() - 1] {
            assert!(Snapshot::decode(&encoded[..end]).is_err());
        }
        let mut corrupt = encoded;
        let model_start = 20 + saved.screen.len() + 4;
        corrupt[model_start] ^= 0xff;
        let decoded = Snapshot::decode(&corrupt).unwrap();
        assert!(decoded.model.is_none());
        assert!(
            decoded
                .model_error
                .as_deref()
                .unwrap()
                .contains("native model decode failed")
        );
        assert_eq!(decoded.screen, saved.screen);
    }

    #[test]
    fn mismatched_model_tag_keeps_portable_screen_and_history() {
        let mut saved = Snapshot::new(30, 4, b"portable\x1b[3;8Hsaved grid");
        saved.history = vec!["earlier paint".into()];
        let mut bytes = saved.encode();
        bytes[16..20].copy_from_slice(&37u32.to_le_bytes());
        let decoded = Snapshot::decode(&bytes).unwrap();
        assert!(decoded.model.is_none());
        assert_eq!(
            decoded.model_error.as_deref(),
            Some("native model format 37 differs from supported format 0")
        );
        assert_eq!(decoded.screen, saved.screen);
        assert_eq!(decoded.history, saved.history);
        assert_eq!((decoded.cols, decoded.rows), (30, 4));
    }

    #[test]
    fn fallback_restores_visible_screen_at_saved_grid() {
        let mut saved = Snapshot::new(30, 4, b"\x1b[?1049h\x1b[31mportable\x1b[3;8Hsaved grid");
        saved.history = vec!["earlier paint".into()];
        let mut expected = crate::terminal_screen::new(saved.rows, saved.cols, 100_000);
        expected.vt_write(&saved.screen);
        let expected = crate::terminal_screen::read(&expected, usize::MAX, 0);
        for corrupt in [false, true] {
            let mut bytes = saved.encode();
            if corrupt {
                bytes[24 + saved.screen.len()] ^= 0xff;
            } else {
                bytes[16..20].copy_from_slice(&37u32.to_le_bytes());
            }
            let decoded = Snapshot::decode(&bytes).unwrap();
            let restored = decoded.terminal();
            assert_eq!(restored.cols().unwrap(), saved.cols);
            assert_eq!(restored.rows().unwrap(), saved.rows);
            let actual = crate::terminal_screen::read(&restored, usize::MAX, 0);
            assert_eq!(actual.lines, expected.lines);
            assert_eq!(
                (actual.cursor.col, actual.cursor.row),
                (expected.cursor.col, expected.cursor.row)
            );
            assert_eq!(actual.modes, expected.modes);
            assert_eq!(
                decoded.read_from(&restored, usize::MAX, 10).lines[0],
                "earlier paint"
            );
            let encoded = decoded.encode();
            assert_eq!(&encoded[16..20], &[0; 4]);
            let recaptured = Snapshot::decode(&encoded).unwrap();
            assert!(recaptured.model.is_some());
            assert!(recaptured.model_error.is_none());
            assert_eq!(recaptured.lines(10), saved.lines(10));
        }
    }

    #[test]
    fn fallback_logs_one_line_with_the_reason_per_restore() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "snapshot::tests::fallback_restore_log_fixture",
                "--nocapture",
            ])
            .env("TREADLE_SNAPSHOT_LOG_FIXTURE", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let stderr = String::from_utf8(output.stderr).unwrap();
        let lines: Vec<_> = stderr.lines().collect();
        assert_eq!(lines.len(), 2, "{stderr}");
        assert!(lines[0].contains("rebuilding 30x4 from VT bytes: native model format 37"));
        assert!(lines[1].contains("rebuilding 30x4 from VT bytes: native model decode failed:"));
    }

    #[test]
    fn fallback_restore_log_fixture() {
        if std::env::var_os("TREADLE_SNAPSHOT_LOG_FIXTURE").is_none() {
            return;
        }
        let saved = Snapshot::new(30, 4, b"portable");
        for corrupt in [false, true] {
            let mut bytes = saved.encode();
            if corrupt {
                bytes[24 + saved.screen.len()] ^= 0xff;
            } else {
                bytes[16..20].copy_from_slice(&37u32.to_le_bytes());
            }
            Snapshot::decode(&bytes).unwrap().terminal();
        }
    }
    #[test]
    fn snapshot_round_trip_and_corruption_checks() {
        let snapshot = Snapshot::new(91, 27, b"old scrollback\r\nsaved screen");
        let bytes = snapshot.encode();
        assert_eq!(&bytes[16..20], &[0; 4]);
        assert!(snapshot.model.is_some());
        assert_eq!(Snapshot::decode(&bytes).unwrap(), snapshot);
        assert!(String::from_utf8_lossy(&snapshot.frame()).contains("old scrollback"));
        assert!(snapshot.lines(3).iter().any(|s| s == "saved screen"));
        let mut rejected = bytes.clone();
        rejected[..8].copy_from_slice(b"TREADLE1");
        assert!(Snapshot::decode(&rejected).is_err());
        for n in 0..bytes.len() {
            assert!(Snapshot::decode(&bytes[..n]).is_err());
        }
        let mut invalid = bytes;
        invalid[8] = 0;
        invalid[9] = 0;
        assert!(Snapshot::decode(&invalid).is_err());
    }

    #[test]
    fn legacy_zero_reserved_bytes_decode_with_the_native_model() {
        let saved = Snapshot::new(30, 4, b"before the format tag");
        let model = saved.model.as_deref().unwrap();
        let mut legacy = b"TREADLE2".to_vec();
        legacy.extend(saved.cols.to_le_bytes());
        legacy.extend(saved.rows.to_le_bytes());
        legacy.extend((saved.screen.len() as u32).to_le_bytes());
        legacy.extend([0; 4]);
        legacy.extend(&saved.screen);
        legacy.extend((model.len() as u32).to_le_bytes());
        legacy.extend(model);
        legacy.extend(b"[]");
        assert_eq!(Snapshot::decode(&legacy).unwrap(), saved);
    }
}
