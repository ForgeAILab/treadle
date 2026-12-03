//! Retained alternate-screen paints, captured from the owning Ghostty model.

use std::collections::{HashSet, VecDeque};

#[derive(Default)]
pub struct History {
    lines: VecDeque<String>,
    seen: HashSet<String>,
    bytes: usize,
}

impl History {
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }
    pub fn remember(&mut self, text: &str, limit: usize) {
        for line in text.lines().map(str::trim_end) {
            if line.trim().is_empty()
                || line.to_ascii_lowercase().contains("esc to interrupt")
                || self.seen.contains(line)
            {
                continue;
            }
            if self
                .lines
                .back()
                .is_some_and(|last| line.starts_with(last.as_str()))
            {
                let last = self.lines.pop_back().unwrap();
                self.bytes -= last.len() + 2;
                self.seen.remove(&last);
            }
            self.bytes += line.len() + 2;
            self.lines.push_back(line.into());
            self.seen.insert(line.into());
        }
        while self.bytes > 3 * 1024 * 1024 || self.lines.len() > limit {
            let first = self.lines.pop_front().unwrap();
            self.bytes -= first.len() + 2;
            self.seen.remove(&first);
        }
    }

    pub fn before(&self, visible: &[String], count: usize) -> Vec<String> {
        let visible: HashSet<_> = visible.iter().map(String::as_str).collect();
        let lines: Vec<_> = self
            .lines
            .iter()
            .filter(|line| !visible.contains(line.as_str()))
            .cloned()
            .collect();
        lines[lines.len().saturating_sub(count)..].to_vec()
    }
}
