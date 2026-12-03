//! Remove viewer replies for protocols owned (or denied) by the daemon.

use std::time::{Duration, Instant};

#[derive(Default)]
pub struct ViewerReplies {
    state: State,
    pending: Vec<u8>,
    since: Option<Instant>,
    paste: bool,
    paste_marker: usize,
}

#[derive(Default)]
enum State {
    #[default]
    Ground,
    Escape,
    Header,
    Csi,
    CsiDiscard,
    String {
        drop: bool,
        osc: bool,
        escape: bool,
    },
}

impl ViewerReplies {
    pub fn filter(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            let marker = if self.paste {
                b"\x1b[201~"
            } else {
                b"\x1b[200~"
            };
            self.paste_marker = if byte == marker[self.paste_marker] {
                self.paste_marker + 1
            } else {
                usize::from(byte == marker[0])
            };
            if self.paste {
                output.push(byte);
            } else {
                match self.state {
                    State::Ground => self.ground(byte, &mut output),
                    State::Escape => match byte {
                        b'[' => {
                            self.pending.push(byte);
                            self.since = None;
                            self.state = State::Csi;
                        }
                        b']' => {
                            self.pending.push(byte);
                            self.state = State::Header;
                        }
                        b'P' => {
                            self.pending.clear();
                            self.since = None;
                            self.state = State::String {
                                drop: true,
                                osc: false,
                                escape: false,
                            };
                        }
                        b'X' | b'^' | b'_' => {
                            output.extend(self.flush_pending());
                            output.push(byte);
                            self.state = State::String {
                                drop: false,
                                osc: false,
                                escape: false,
                            };
                        }
                        _ => {
                            output.extend(self.flush_pending());
                            self.ground(byte, &mut output);
                        }
                    },
                    State::Csi => {
                        self.pending.push(byte);
                        if (0x40..=0x7e).contains(&byte) {
                            let params = &self.pending[2..self.pending.len() - 1];
                            let reply = matches!(byte, b'c' | b'n' | b'R' | b't')
                                || (byte == b'y' && params.ends_with(b"$"))
                                || (byte == b'u' && params.starts_with(b"?"));
                            if !reply {
                                output.extend_from_slice(&self.pending);
                            }
                            self.pending.clear();
                            self.state = State::Ground;
                        } else if self.pending.len() >= 128 {
                            self.pending.clear();
                            self.state = State::CsiDiscard;
                        }
                    }
                    State::CsiDiscard => {
                        if (0x40..=0x7e).contains(&byte) {
                            self.state = State::Ground;
                        }
                    }
                    State::Header => {
                        if byte.is_ascii_digit() && self.pending.len() < 16 {
                            self.pending.push(byte);
                        } else if byte == b';' {
                            let drop = matches!(
                                self.pending.as_slice(),
                                b"\x1b]4"
                                    | b"\x1b]10"
                                    | b"\x1b]11"
                                    | b"\x1b]12"
                                    | b"\x1b]52"
                                    | b"\x1b]5522"
                            );
                            if !drop {
                                output.extend_from_slice(&self.pending);
                                output.push(byte);
                            }
                            self.pending.clear();
                            self.since = None;
                            self.state = State::String {
                                drop,
                                osc: true,
                                escape: false,
                            };
                        } else {
                            output.extend(self.flush_pending());
                            output.push(byte);
                            self.state = if matches!(byte, 7 | 0x18 | 0x1a) {
                                State::Ground
                            } else {
                                State::String {
                                    drop: false,
                                    osc: true,
                                    escape: byte == 0x1b,
                                }
                            };
                        }
                    }
                    State::String { drop, osc, escape } => {
                        if !drop {
                            output.push(byte);
                        }
                        self.state = if (osc && byte == 7)
                            || (escape && byte == b'\\')
                            || matches!(byte, 0x18 | 0x1a)
                        {
                            State::Ground
                        } else {
                            State::String {
                                drop,
                                osc,
                                escape: byte == 0x1b,
                            }
                        };
                    }
                }
            }
            if self.paste_marker == marker.len() {
                self.paste = !self.paste;
                self.paste_marker = 0;
            }
        }
        output
    }

    fn ground(&mut self, byte: u8, output: &mut Vec<u8>) {
        if byte == 0x1b {
            self.pending.push(byte);
            self.since = Some(Instant::now());
            self.state = State::Escape;
        } else {
            output.push(byte);
            self.state = State::Ground;
        }
    }

    // An Escape key must reach the live PTY even when no next frame follows.
    pub fn deadline(&self) -> Option<tokio::time::Instant> {
        self.since.map(|at| (at + Duration::from_millis(20)).into())
    }

    pub fn flush_pending(&mut self) -> Vec<u8> {
        self.since = None;
        self.state = State::Ground;
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_colors_and_clipboard_replies_are_dropped_across_frames() {
        let replies = b"\x1b]10;rgb:dcdc/e0e0/e5e5\x07\x1b]11;rgb:0c0c/0f0f/1414\x1b\\\x1b]12;rgb:dcdc/e0e0/e5e5\x07\x1b]4;0;rgb:1d1d/1f1f/2121\x1b\\\x1b]52;c;c2VjcmV0\x07\x1b[?62;22c\x1b[>1;1;0c\x1b[0n\x1b[2;3R\x1bP>|Treadle 0.1.0\x1b\\\x1b[4;0;0t\x1b[8;27;91t\x1b[?997;1n\x1b[?31u\x1b[?7;1$y";
        for split in 0..=replies.len() {
            let mut filter = ViewerReplies::default();
            assert!(filter.filter(&replies[..split]).is_empty());
            assert!(filter.filter(&replies[split..]).is_empty());
            assert!(filter.flush_pending().is_empty());
        }
        let mut filter = ViewerReplies::default();
        for byte in replies {
            assert!(filter.filter(&[*byte]).is_empty());
        }
        assert_eq!(filter.filter(b"a"), b"a");
    }

    #[test]
    fn typing_other_protocols_and_pasted_color_sequences_are_preserved() {
        let input = b"hello\r\x1b[A\x1bOB\x1b[13;2u\x1b[I\x1b[<0;10;20M\x1b]8;;url\x1b\\\x1b[200~\x1b]11;rgb:0000/0000/0000\x07\x1b[2;3R\x1b[201~";
        for split in 0..=input.len() {
            let mut filter = ViewerReplies::default();
            let mut actual = filter.filter(&input[..split]);
            actual.extend(filter.filter(&input[split..]));
            assert_eq!(actual, input, "split at {split}");
        }
        let mut filter = ViewerReplies::default();
        let actual: Vec<_> = input
            .iter()
            .flat_map(|byte| filter.filter(&[*byte]))
            .collect();
        assert_eq!(actual, input);
    }

    #[test]
    fn lone_escape_flushes_and_unterminated_replies_use_bounded_space() {
        let mut filter = ViewerReplies::default();
        assert!(filter.filter(b"\x1b").is_empty());
        assert!(filter.deadline().is_some());
        assert_eq!(filter.flush_pending(), b"\x1b");
        assert_eq!(filter.filter(b"a"), b"a");
        assert!(filter.filter(b"\x1b]11;").is_empty());
        assert!(filter.deadline().is_none());
        for _ in 0..10_000 {
            assert!(filter.filter(b"rgb:ffff/").is_empty());
        }
        assert!(filter.pending.is_empty());
        assert_eq!(filter.filter(b"\x07z"), b"z");
    }
}
