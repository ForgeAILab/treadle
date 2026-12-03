use ghostty_vt::Terminal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Modes {
    pub mouse_tracking: bool,
    pub alternate_screen: bool,
    pub alternate_scroll: bool,
    pub focus_reporting: bool,
    pub bracketed_paste: bool,
}

pub fn read(terminal: &Terminal) -> Modes {
    use ghostty_vt::terminal::Mode;
    Modes {
        mouse_tracking: terminal.is_mouse_tracking().expect("mouse tracking"),
        alternate_screen: terminal.active_screen().expect("active screen")
            == ghostty_vt::screen::Screen::Alternate,
        alternate_scroll: terminal.mode(Mode::ALT_SCROLL).expect("alternate scroll"),
        focus_reporting: terminal.mode(Mode::FOCUS_EVENT).expect("focus reporting"),
        bracketed_paste: terminal
            .mode(Mode::BRACKETED_PASTE)
            .expect("bracketed paste"),
    }
}

pub fn sanitize(terminal: &mut Terminal) {
    let alternate = read(terminal).alternate_screen;
    reset(terminal, false);
    terminal.vt_write(if alternate {
        b"\x1b[?47l"
    } else {
        b"\x1b[?47h"
    });
    reset(terminal, false);
    terminal.vt_write(if alternate {
        b"\x1b[?47h"
    } else {
        b"\x1b[?47l"
    });
    terminal.events().for_each(drop);
}

// CAN cancels a dead program's unfinished escape sequence before the reset.
pub const INPUT_RESET: &[u8] =
    b"\x18\x1b[?9;1000;1002;1003;1004;1005;1006;1007;1015;1016;2004;5522l\x1b[<65535u\x1b[=0u";

pub fn reset(terminal: &mut Terminal, exit: bool) -> Vec<u8> {
    let mut bytes = INPUT_RESET.to_vec();
    if exit
        && terminal.active_screen().expect("active screen") == ghostty_vt::screen::Screen::Alternate
    {
        bytes.extend_from_slice(b"\x1b[?1049l\x1b[?1047l\x1b[?47l");
        bytes.extend_from_slice(INPUT_RESET);
    }
    terminal.vt_write(&bytes);
    bytes
}

#[derive(Default)]
pub struct Output {
    sequence: Vec<u8>,
}

impl Output {
    pub fn write(&mut self, terminal: &mut Terminal, mut bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(bytes.len());
        while !bytes.is_empty() {
            if terminal.is_vt_ground().expect("VT parser state") {
                self.sequence.clear();
                let plain = bytes.iter().position(|&b| b == 0x1b).unwrap_or(bytes.len());
                if plain > 0 {
                    terminal.vt_write(&bytes[..plain]);
                    output.extend_from_slice(&bytes[..plain]);
                    bytes = &bytes[plain..];
                    continue;
                }
                terminal.vt_write(&bytes[..1]);
                self.sequence.push(bytes[0]);
                output.push(bytes[0]);
                bytes = &bytes[1..];
                continue;
            }
            let consumed = terminal.vt_write_until_ground(bytes).expect("VT boundary");
            let count = consumed.unwrap_or(bytes.len());
            if self.sequence.len() + count <= 4096 {
                self.sequence.extend_from_slice(&bytes[..count]);
            } else {
                self.sequence.clear();
            }
            output.extend_from_slice(&bytes[..count]);
            bytes = &bytes[count..];
            if consumed.is_some() && prompt_mark(&self.sequence) {
                output.extend(reset(terminal, true));
            }
        }
        output
    }
}

fn prompt_mark(sequence: &[u8]) -> bool {
    sequence
        .strip_prefix(b"\x1b]133;A")
        .is_some_and(|tail| matches!(tail.first(), Some(b';' | 0x07 | 0x1b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghostty_vt::terminal::Mode;

    #[test]
    fn prompt_reset_is_ordered_at_every_output_boundary() {
        let bytes = b"\x1b[?1049h\x1b[?1003h\x1b[?1006h\x1b[?1007h\x1b[?1004h\x1b[?2004h\x1b[>31uapp\x1b]133;A;cl=line\x1b\\prompt\x1b[?2004h";
        for split in 0..=bytes.len() {
            let mut terminal = crate::terminal_screen::new(5, 30, 100);
            let mut output = Output::default();
            let mut stream = output.write(&mut terminal, &bytes[..split]);
            stream.extend(output.write(&mut terminal, &bytes[split..]));
            let mut viewer = crate::terminal_screen::new(5, 30, 100);
            viewer.vt_write(&stream);
            for model in [&terminal, &viewer] {
                assert!(!model.is_mouse_tracking().unwrap(), "split {split}");
                assert!(!model.mode(Mode::ALT_SCROLL).unwrap());
                assert!(!model.mode(Mode::FOCUS_EVENT).unwrap());
                assert!(
                    model.mode(Mode::BRACKETED_PASTE).unwrap(),
                    "shell can enable its own paste mode"
                );
                assert!(model.kitty_keyboard_flags().unwrap().is_empty());
                assert_eq!(
                    model.active_screen().unwrap(),
                    ghostty_vt::screen::Screen::Primary
                );
                assert!(crate::terminal_screen::text(model).contains("prompt"));
            }
        }
    }

    #[test]
    fn reset_cancels_incomplete_sequences_and_clears_the_kitty_stack() {
        for unfinished in [
            b"\x1b]2;unfinished".as_slice(),
            b"\x1b[?1003",
            b"\x1bPunfinished",
        ] {
            let mut terminal = crate::terminal_screen::new(5, 30, 100);
            terminal.vt_write(b"\x1b[>1u\x1b[>31u\x1b[?1003h");
            terminal.vt_write(unfinished);
            reset(&mut terminal, true);
            terminal.vt_write(b"\x1b[<u");
            assert!(!terminal.is_mouse_tracking().unwrap());
            assert!(terminal.kitty_keyboard_flags().unwrap().is_empty());
        }
    }
}
