//! A bounded input queue shared by HTTP and all viewers during one wake.

use std::collections::VecDeque;

pub const INPUT_LIMIT: usize = 4096;

#[derive(Default)]
pub struct Input {
    pub guard: Option<std::sync::Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    pub data: Vec<u8>,
    pub enter: bool,
    pub keys: Vec<u8>,
    pub paste: bool,
    pub typed: bool,
    pub force: bool,
}

impl Input {
    pub fn check(&self) -> Result<(), String> {
        self.guard.as_ref().map_or(Ok(()), |check| check())
    }
    fn len(&self) -> usize {
        self.data.len()
            + self.keys.len()
            + usize::from(self.enter)
            + if self.paste { 12 } else { 0 }
    }
}

#[derive(Default)]
pub struct InputQueue {
    generation: u64,
    active: bool,
    bytes: usize,
    pending: VecDeque<Input>,
}

impl InputQueue {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn active(&self) -> bool {
        self.active
    }
    /// True only for the caller responsible for the single delivery worker.
    pub fn push(&mut self, input: Input) -> Result<bool, ()> {
        if input.len() == 0 {
            return Ok(false);
        }
        if input.len() > INPUT_LIMIT.saturating_sub(self.bytes) {
            return Err(());
        }
        self.bytes += input.len();
        self.pending.push_back(input);
        let start = !self.active;
        if start {
            self.generation = self.generation.wrapping_add(1);
        }
        self.active = true;
        Ok(start)
    }
    pub fn next(&mut self) -> Option<Input> {
        let next = self.pending.pop_front();
        if let Some(input) = &next {
            self.bytes -= input.len();
        } else {
            self.active = false;
        }
        next
    }
    pub fn clear(&mut self) {
        self.active = false;
        self.bytes = 0;
        self.pending.clear();
        self.generation = self.generation.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_worker_preserves_order_and_enter_and_enforces_a_byte_cap() {
        let mut queue = InputQueue::default();
        assert!(
            queue
                .push(Input {
                    data: b"one".to_vec(),
                    enter: true,
                    ..Default::default()
                })
                .unwrap()
        );
        assert!(
            !queue
                .push(Input {
                    data: b"two".to_vec(),
                    enter: false,
                    ..Default::default()
                })
                .unwrap()
        );
        assert!(
            queue
                .push(Input {
                    data: vec![0; INPUT_LIMIT],
                    enter: false,
                    ..Default::default()
                })
                .is_err()
        );
        let first = queue.next().unwrap();
        assert_eq!(first.data, b"one");
        assert!(first.enter);
        assert!(queue.active());
        assert_eq!(queue.next().unwrap().data, b"two");
        assert!(queue.next().is_none());
        assert!(!queue.active());
        assert!(
            queue
                .push(Input {
                    data: b"again".to_vec(),
                    enter: false,
                    ..Default::default()
                })
                .unwrap()
        );
        let generation = queue.generation();
        queue.clear();
        assert_ne!(queue.generation(), generation);
        assert!(!queue.active());
        assert!(queue.next().is_none());
    }
    #[test]
    fn concurrent_keys_claim_only_one_worker() {
        let queue = std::sync::Arc::new(std::sync::Mutex::new(InputQueue::default()));
        let handles: Vec<_> = (0..32)
            .map(|_| {
                let queue = queue.clone();
                std::thread::spawn(move || {
                    queue
                        .lock()
                        .unwrap()
                        .push(Input {
                            data: vec![b'x'],
                            enter: false,
                            ..Default::default()
                        })
                        .unwrap()
                })
            })
            .collect();
        assert_eq!(
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .filter(|started| *started)
                .count(),
            1
        );
    }
}

/// Decode viewer input without mistaking terminal protocol replies for typing.
/// State survives WebSocket frame boundaries; discarded replies never accumulate.
#[derive(Default)]
pub struct ViewerInput {
    pub replies: crate::terminal_replies::ViewerReplies,
    mode: InputMode,
    paste: bool,
    paste_end: usize,
}
#[derive(Default)]
enum InputMode {
    #[default]
    Text,
    Escape,
    Csi(Vec<u8>),
    CsiDiscard,
    Osc(bool),
    Mouse(u8),
    Ss3,
}
impl ViewerInput {
    pub fn typed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut typed = Vec::new();
        for &byte in bytes {
            if self.paste {
                typed.push(byte);
                let end = b"\x1b[201~";
                self.paste_end = if byte == end[self.paste_end] {
                    self.paste_end + 1
                } else {
                    usize::from(byte == end[0])
                };
                if self.paste_end == end.len() {
                    self.paste = false;
                    self.paste_end = 0;
                }
                continue;
            }
            self.mode = match std::mem::take(&mut self.mode) {
                InputMode::Text => match byte {
                    0x1b => InputMode::Escape,
                    0..=26 | 28..=255 => {
                        typed.push(byte);
                        InputMode::Text
                    }
                },
                InputMode::Escape => match byte {
                    b'[' => InputMode::Csi(Vec::new()),
                    b']' | b'P' | b'^' | b'_' => InputMode::Osc(false),
                    b'O' => InputMode::Ss3,
                    0x1b => InputMode::Escape,
                    _ => InputMode::Text,
                },
                InputMode::Csi(mut params) => {
                    if (0x40..=0x7e).contains(&byte) {
                        if byte == b'M' && params.is_empty() {
                            InputMode::Mouse(3)
                        } else {
                            let keyboard = params
                                .iter()
                                .all(|b| b.is_ascii_digit() || b";:".contains(b))
                                && matches!(byte, b'A'..=b'D' | b'F' | b'H' | b'Z' | b'~' | b'u');
                            if keyboard {
                                typed.extend_from_slice(b"\x1b[");
                                typed.extend_from_slice(&params);
                                typed.push(byte);
                                if byte == b'~' && params == b"200" {
                                    self.paste = true;
                                }
                            }
                            InputMode::Text
                        }
                    } else if params.len() < 64 {
                        params.push(byte);
                        InputMode::Csi(params)
                    } else {
                        InputMode::CsiDiscard
                    }
                }
                InputMode::CsiDiscard => {
                    if (0x40..=0x7e).contains(&byte) {
                        InputMode::Text
                    } else {
                        InputMode::CsiDiscard
                    }
                }
                InputMode::Osc(escape) => {
                    if byte == 7 || (escape && byte == b'\\') {
                        InputMode::Text
                    } else {
                        InputMode::Osc(byte == 0x1b)
                    }
                }
                InputMode::Mouse(left) => {
                    if left == 1 {
                        InputMode::Text
                    } else {
                        InputMode::Mouse(left - 1)
                    }
                }
                InputMode::Ss3 => {
                    if matches!(byte, b'A'..=b'D' | b'F' | b'H') {
                        typed.extend_from_slice(&[0x1b, b'O', byte]);
                    }
                    InputMode::Text
                }
            };
        }
        typed
    }
}

#[cfg(test)]
mod viewer_tests {
    use super::*;
    #[test]
    fn focus_and_engine_replies_are_not_typing_even_across_frames() {
        let replies = b"\x1b[I\x1b[O\x1b[12;4R\x1b[0n\x1b[?1;2c\x1b[>1;2;3c\x1b[?31u\x1b]10;rgb:ffff/0000/0000\x07\x1b]11;rgb:0000/0000/0000\x1b\\\x1b[<0;10;20M\x1b[<0;10;20m\x1b[Mabc";
        assert!(ViewerInput::default().typed(replies).is_empty());
        let mut filter = ViewerInput::default();
        for byte in replies {
            assert!(filter.typed(&[*byte]).is_empty());
        }
        assert_eq!(filter.typed(b"a"), b"a");
        assert_eq!(ViewerInput::default().typed(b"\x1b[I\x1b[?1;2ca"), b"a");
    }
    #[test]
    fn text_controls_arrows_and_paste_are_preserved_once() {
        let input = "日本語\r\n\t\x08\x7f\x1b[A\x1b[1;5D\x1bOB\x1b[200~pasted \x1b[I text\x1b[201~"
            .as_bytes();
        assert_eq!(ViewerInput::default().typed(input), input);
        let mut filter = ViewerInput::default();
        let actual: Vec<_> = input
            .iter()
            .flat_map(|byte| filter.typed(&[*byte]))
            .collect();
        assert_eq!(actual, input);
        assert!(filter.typed(b"\x1b[I").is_empty());
    }
}
