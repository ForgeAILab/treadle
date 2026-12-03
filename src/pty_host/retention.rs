use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::selection::Selection;
use ghostty_vt::terminal::{Point, PointCoordinate};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;

struct Chunk {
    vt: Box<[u8]>,
    text: Box<str>,
    lines: usize,
}

pub struct History {
    chunks: VecDeque<Chunk>,
    payload: usize,
    lines: usize,
    limit: usize,
    last_alternate: Option<[u8; 32]>,
    disk: Option<super::disk_history::Disk>,
    error: std::cell::RefCell<Option<String>>,
    next_line: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            chunks: VecDeque::new(),
            payload: 0,
            lines: 0,
            limit,
            last_alternate: None,
            disk: None,
            error: Default::default(),
            next_line: 0,
        }
    }

    pub fn with_disk(mut self, path: Option<std::path::PathBuf>) -> Self {
        self.disk = path.map(super::disk_history::Disk::new);
        self
    }
    pub fn disk_bytes(&self) -> u64 {
        self.disk.as_ref().map_or(0, |disk| disk.bytes())
    }
    pub fn disk_lines(&self) -> usize {
        self.disk.as_ref().map_or(0, |disk| disk.lines())
    }
    pub fn error(&self) -> Option<String> {
        self.error.borrow().clone()
    }
    pub fn position(&self) -> usize {
        self.next_line
    }

    fn spill(&mut self, chunk: &Chunk) {
        if let Some(disk) = &mut self.disk {
            if let Err(error) = disk.append(&chunk.vt, &chunk.text, chunk.lines) {
                *self.error.borrow_mut() = Some(error.to_string());
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.payload + self.chunks.capacity() * std::mem::size_of::<Chunk>()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }
    pub fn lines(&self) -> usize {
        self.lines
    }

    pub fn set_limit(&mut self, bytes: usize) {
        self.limit = bytes;
        self.trim(usize::MAX);
    }

    fn trim(&mut self, lines: usize) {
        while self.bytes() > self.limit || self.lines > lines {
            if let Some(chunk) = self.chunks.pop_front() {
                self.spill(&chunk);
                self.payload -= chunk.vt.len() + chunk.text.len();
                self.lines -= chunk.lines;
            }
            // Deque capacity is part of the history allocation, even after eviction.
            self.chunks.shrink_to_fit();
            if self.chunks.is_empty() {
                break;
            }
        }
    }

    fn remember(&mut self, vt: Vec<u8>, text: String, max_lines: usize) {
        let lines = text.lines().count();
        if lines == 0 {
            return;
        }
        self.next_line = self.next_line.saturating_add(lines);
        let chunk = Chunk {
            vt: vt.into_boxed_slice(),
            text: text.into_boxed_str(),
            lines,
        };
        if chunk.vt.len() + chunk.text.len() + std::mem::size_of::<Chunk>() > self.limit {
            // Oversized reads still follow chronology: move every older memory
            // chunk first, then the new one. Agent overflow is simply discarded.
            while let Some(old) = self.chunks.pop_front() {
                self.payload -= old.vt.len() + old.text.len();
                self.lines -= old.lines;
                self.spill(&old);
            }
            self.chunks.shrink_to_fit();
            self.spill(&chunk);
            return;
        }
        self.payload += chunk.vt.len() + chunk.text.len();
        self.lines += lines;
        self.chunks.push_back(chunk);
        self.trim(max_lines);
    }

    pub fn text(&self, count: usize) -> Vec<String> {
        match self.page(0, count) {
            Ok(page) => page.lines,
            Err(error) => {
                *self.error.borrow_mut() = Some(error.to_string());
                self.memory_text(count)
            }
        }
    }

    fn memory_text(&self, count: usize) -> Vec<String> {
        let mut remaining = count;
        let mut reversed = Vec::new();
        for chunk in self.chunks.iter().rev() {
            for line in chunk.text.lines().rev() {
                if remaining == 0 {
                    break;
                }
                reversed.push(line.trim_end().to_owned());
                remaining -= 1;
            }
            if remaining == 0 {
                break;
            }
        }
        reversed.reverse();
        reversed
    }

    pub fn page(&self, before: usize, count: usize) -> anyhow::Result<Page> {
        let oldest = self
            .next_line
            .saturating_sub(self.lines + self.disk_lines());
        let end = if before == 0 {
            self.next_line
        } else {
            before.min(self.next_line)
        }
        .max(oldest);
        let before = self.next_line - end;
        let count = count.min(end - oldest);
        let memory_before = before.min(self.lines);
        let memory_count = count.min(self.lines.saturating_sub(before));
        let mut memory = if memory_count > 0 {
            self.memory_text(memory_before + memory_count)
        } else {
            Vec::new()
        };
        memory.truncate(memory.len().saturating_sub(memory_before));
        let mut lines = if let Some(disk) = &self.disk {
            disk.text(before.saturating_sub(self.lines), count - memory_count)?
        } else {
            Vec::new()
        };
        lines.extend(memory);
        Ok(Page {
            before: end.saturating_sub(lines.len()),
            has_more: end.saturating_sub(lines.len()) > oldest,
            lines,
        })
    }

    pub fn write_vt(&self, bytes: &mut Vec<u8>) {
        for chunk in &self.chunks {
            bytes.extend_from_slice(&chunk.vt);
            bytes.extend_from_slice(b"\x1b[0m\r\n");
        }
    }

    pub fn capture(&mut self, terminal: &mut ghostty_vt::Terminal, max_lines: usize) {
        let alternate =
            terminal.active_screen().ok() == Some(ghostty_vt::screen::Screen::Alternate);
        if alternate {
            let text = crate::terminal_screen::text(terminal);
            let fingerprint: [u8; 32] = Sha256::digest(text.as_bytes()).into();
            // Primary history may have scrolled before an alternate-screen switch
            // in this same read. Inspect a same-version copy, never the live parser.
            let mut encoded = Vec::new();
            ghostty_vt::snapshot::encode_to(terminal, &mut encoded).expect("clone hidden history");
            let mut copy = ghostty_vt::snapshot::Decoder::from_slice(&encoded)
                .decode()
                .expect("same-version clone");
            copy.vt_write(b"\x18\x1b[?47l");
            assert_eq!(
                copy.active_screen().unwrap(),
                ghostty_vt::screen::Screen::Primary
            );
            self.capture_primary(&copy, max_lines);
            if self.last_alternate != Some(fingerprint) && !text.trim().is_empty() {
                let vt = selection(terminal, false, Format::Vt);
                self.remember(vt, text, max_lines);
                self.last_alternate = Some(fingerprint);
            }
        } else {
            self.last_alternate = None;
            self.capture_primary(terminal, max_lines);
        }
        // Native scrollback is a per-read formatting scratch space, not retained
        // storage. Clearing it leaves both live screens and parser state untouched.
        terminal
            .set_scrollback_max_bytes(Some(0))
            .expect("release history scratch");
    }

    fn capture_primary(&mut self, terminal: &ghostty_vt::Terminal, max_lines: usize) {
        if terminal.scrollback_rows().unwrap_or(0) == 0 {
            return;
        }
        let vt = selection(terminal, true, Format::Vt);
        let text =
            String::from_utf8(selection(terminal, true, Format::Plain)).expect("terminal UTF-8");
        self.remember(vt, text, max_lines);
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Page {
    pub lines: Vec<String>,
    pub before: usize,
    pub has_more: bool,
}

fn selection(terminal: &ghostty_vt::Terminal, history: bool, format: Format) -> Vec<u8> {
    let rows = if history {
        terminal.scrollback_rows().unwrap()
    } else {
        usize::from(terminal.rows().unwrap())
    };
    if rows == 0 {
        return Vec::new();
    }
    let point = |x, y| {
        if history {
            Point::History(PointCoordinate { x, y })
        } else {
            Point::Active(PointCoordinate { x, y })
        }
    };
    let selection = Selection::new(
        terminal.grid_ref(point(0, 0)).expect("history start"),
        terminal
            .grid_ref(point(terminal.cols().unwrap() - 1, (rows - 1) as u32))
            .expect("history end"),
        false,
    );
    let mut bytes = Vec::new();
    Formatter::new(
        terminal,
        FormatterOptions::new()
            .with_format(format)
            .with_trim(true)
            .with_unwrap(false)
            .with_selection(&selection),
    )
    .expect("history formatter")
    .format_to(&mut bytes)
    .expect("format history");
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(terminal: &mut ghostty_vt::Terminal, history: &mut History, text: &[u8]) {
        terminal
            .set_scrollback_max_bytes(Some(1024 * 1024))
            .unwrap();
        terminal.vt_write(text);
        history.capture(terminal, 100_000);
        terminal.events().for_each(drop);
    }

    #[test]
    fn budget_trims_oldest_history_and_keeps_the_live_screens_cursor_and_modes() {
        let mut terminal = crate::terminal_screen::new(3, 40, 100_000);
        let mut history = History::new(16 * 1024);
        for batch in 0..16 {
            output(
                &mut terminal,
                &mut history,
                format!("old-{batch}-a\r\nold-{batch}-b\r\n").as_bytes(),
            );
        }
        assert!(history.text(100).iter().any(|s| s.contains("old-0-a")));
        output(
            &mut terminal,
            &mut history,
            b"\x1b[?1049h\x1b[?2004h\x1b[2;3H\x1b[31mLIVE",
        );
        let before = crate::terminal_screen::read(&terminal, 100, 0);
        history.set_limit(256);
        assert!(history.bytes() <= 256);
        assert!(!history.text(100).iter().any(|s| s.contains("old-0-a")));
        let after = crate::terminal_screen::read(&terminal, 100, 0);
        assert_eq!(before.lines, after.lines);
        assert_eq!(
            (before.cursor.row, before.cursor.col),
            (after.cursor.row, after.cursor.col)
        );
        assert_eq!(before.modes, after.modes);
        history.set_limit(0);
        assert_eq!(history.bytes(), 0);
        assert!(crate::terminal_screen::text(&terminal).contains("LIVE"));
        terminal.vt_write(b"\x1b[?1049l");
        assert!(crate::terminal_screen::text(&terminal).contains("old-15"));
    }

    #[test]
    fn retained_primary_scrolls_export_styles_and_duplicates_in_order() {
        let mut terminal = crate::terminal_screen::new(2, 40, 100_000);
        let mut history = History::new(16 * 1024);
        output(
            &mut terminal,
            &mut history,
            b"\x1b[31mred\r\nred\r\nthree\r\nLIVE",
        );
        assert_eq!(terminal.scrollback_rows().unwrap(), 0);
        assert_eq!(history.text(10), ["red", "red"]);
        let mut replay = Vec::new();
        history.write_vt(&mut replay);
        let mut viewer = crate::terminal_screen::new(2, 40, 1000);
        viewer.vt_write(&replay);
        assert!(
            crate::terminal_screen::vt(&viewer)
                .windows(2)
                .any(|s| s == b"31")
        );
        let before = history.bytes();
        history.set_limit(before / 2);
        assert!(history.bytes() <= before / 2);
    }

    #[test]
    fn a_screen_switch_in_one_output_read_keeps_primary_history_before_alternate_paints() {
        let mut terminal = crate::terminal_screen::new(2, 40, 100_000);
        let mut history = History::new(16 * 1024);
        output(
            &mut terminal,
            &mut history,
            b"old1\r\nold2\r\nold3\r\nPRIMARY\x1b[?1049hALT",
        );
        let rows = history.text(100);
        assert!(rows.iter().any(|s| s == "old1"), "{rows:?}");
        assert!(
            rows.iter().position(|s| s == "old1").unwrap()
                < rows.iter().position(|s| s.trim() == "ALT").unwrap()
        );
        assert!(crate::terminal_screen::text(&terminal).contains("ALT"));
        terminal.vt_write(b"\x1b[?1049l");
        assert_eq!(terminal.scrollback_rows().unwrap(), 0);
        assert!(crate::terminal_screen::text(&terminal).contains("PRIMARY"));
    }

    #[test]
    fn shell_overflow_is_readable_from_disk_and_absolute_pages_survive_new_output() {
        let directory = std::path::PathBuf::from("/tmp").join(format!(
            "thr-{}",
            super::super::runtime::new_id().unwrap().as_str()
        ));
        super::super::runtime::private_directory(&directory).unwrap();
        let mut terminal = crate::terminal_screen::new(3, 40, 100_000);
        let mut history = History::new(2048).with_disk(Some(directory.join("shell.history.zst")));
        let mut agent = History::new(2048);
        let mut agent_terminal = crate::terminal_screen::new(3, 40, 100_000);
        for n in 0..300 {
            let row = format!("row-{n:04}-{}\r\n", "x".repeat(20));
            output(&mut terminal, &mut history, row.as_bytes());
            output(&mut agent_terminal, &mut agent, row.as_bytes());
        }
        assert!(history.bytes() <= 2048);
        assert!(history.disk_bytes() > 0);
        assert_eq!(agent.disk_bytes(), 0);
        assert!(history.text(1000).iter().any(|s| s.contains("row-0000")));
        assert!(!agent.text(1000).iter().any(|s| s.contains("row-0000")));
        let page = history.page(0, 5).unwrap();
        output(&mut terminal, &mut history, b"newer-1\r\nnewer-2\r\n");
        let older = history.page(page.before, 5).unwrap();
        assert!(older.before < page.before);
        assert!(older.lines.iter().all(|s| !page.lines.contains(s)));
        assert!(older.lines.iter().all(|s| !s.contains("newer")));
        let live = crate::terminal_screen::text(&terminal);
        history.set_limit(0);
        assert_eq!(history.bytes(), 0);
        assert_eq!(crate::terminal_screen::text(&terminal), live);
        assert!(history.text(1000).iter().any(|s| s.contains("row-0000")));
        assert!(history.error().is_none());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
