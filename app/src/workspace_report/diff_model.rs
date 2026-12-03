//! Rows for one file's diff, built from its unified patch: side by side or
//! inline, with folded unchanged code and changed words. Pure; the view in
//! `diff_view.rs` renders it.

use std::{borrow::Cow, collections::BTreeSet, ops::Range};

/// VS Code's default: narrower panes show one inline column.
pub(crate) const SPLIT_MIN_WIDTH: f32 = 900.;
/// Longer lines keep their row color without changed words.
const WORD_LINE_LIMIT: usize = 1_000;
const TAB_COLUMNS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Split,
    Inline,
}

pub(crate) fn layout_for(width: f32) -> Layout {
    if width >= SPLIT_MIN_WIDTH {
        Layout::Split
    } else {
        Layout::Inline
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Context,
    Removed,
    Added,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hunk {
    pub(crate) old_start: u32,
    pub(crate) old_count: u32,
    pub(crate) new_start: u32,
    pub(crate) new_count: u32,
    pub(crate) lines: Vec<(Change, String)>,
}

impl Hunk {
    /// Lines before the hunk on each side. Git gives a side with no lines
    /// the number of the line before it, so the count is the start itself.
    fn before(&self) -> (u32, u32) {
        let before = |start: u32, count: u32| {
            if count == 0 {
                start
            } else {
                start.saturating_sub(1)
            }
        };
        (
            before(self.old_start, self.old_count),
            before(self.new_start, self.new_count),
        )
    }

    /// The first line number after the hunk on each side.
    fn after(&self) -> (u32, u32) {
        let (old, new) = self.before();
        (old + self.old_count + 1, new + self.new_count + 1)
    }
}

/// One file's section of a unified patch, without its header lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilePatch {
    pub(crate) hunks: Vec<Hunk>,
    /// Git's `Binary files … differ` line, for a patch without text hunks.
    pub(crate) binary: Option<String>,
}

fn hunk_header(line: &str) -> Option<Hunk> {
    let mut fields = line.strip_prefix("@@ ")?.split_whitespace();
    let range = |field: Option<&str>, sign: char| -> Option<(u32, u32)> {
        let field = field?.strip_prefix(sign)?;
        let (start, count) = field.split_once(',').unwrap_or((field, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    let (old_start, old_count) = range(fields.next(), '-')?;
    let (new_start, new_count) = range(fields.next(), '+')?;
    Some(Hunk {
        old_start,
        old_count,
        new_start,
        new_count,
        lines: Vec::new(),
    })
}

/// Reads hunks by their header counts, so lines Treadle appends after a
/// file's patch (`# path: note`) and `\ No newline` markers are not code.
pub(crate) fn parse(text: &str) -> FilePatch {
    let mut patch = FilePatch::default();
    let mut left = (0u32, 0u32);
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if left != (0, 0)
            && let Some(hunk) = patch.hunks.last_mut()
        {
            let (change, code) = match line.as_bytes().first() {
                Some(b' ') => (Change::Context, &line[1..]),
                Some(b'-') => (Change::Removed, &line[1..]),
                Some(b'+') => (Change::Added, &line[1..]),
                Some(b'\\') => continue,
                // Some tools strip the space from an empty context line.
                None => (Change::Context, ""),
                Some(_) => {
                    left = (0, 0);
                    continue;
                }
            };
            if change != Change::Added {
                left.0 = left.0.saturating_sub(1);
            }
            if change != Change::Removed {
                left.1 = left.1.saturating_sub(1);
            }
            hunk.lines.push((change, code.to_owned()));
        } else if let Some(hunk) = hunk_header(line) {
            left = (hunk.old_count, hunk.new_count);
            patch.hunks.push(hunk);
        } else if patch.hunks.is_empty() && line.starts_with("Binary files ") {
            patch.binary = Some(line.to_owned());
        }
    }
    patch
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) change: Change,
    pub(crate) old: Option<u32>,
    pub(crate) new: Option<u32>,
    pub(crate) text: String,
    /// Byte ranges of `text` that differ from the paired line.
    pub(crate) words: Vec<Range<usize>>,
}

/// Unchanged lines the patch leaves out, before hunk `gap` (or after the
/// last hunk when `gap` equals the hunk count).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fold {
    pub(crate) gap: usize,
    pub(crate) count: u32,
    pub(crate) expandable: bool,
}

pub(crate) fn fold_label(count: u32) -> String {
    if count == 1 {
        "1 unchanged line".into()
    } else {
        format!("{count} unchanged lines")
    }
}

/// One rendered row. Indices point into [`DiffModel::lines`] and
/// [`DiffModel::folds`]; `None` in a pair is a filler cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Fold(usize),
    Pair(Option<usize>, Option<usize>),
    Line(usize),
}

/// The code column a selection belongs to. Inline rows have one column, so
/// either side reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

impl Row {
    pub(crate) fn line(self, side: Side) -> Option<usize> {
        match (self, side) {
            (Row::Fold(_), _) => None,
            (Row::Pair(left, _), Side::Left) => left,
            (Row::Pair(_, right), Side::Right) => right,
            (Row::Line(line), _) => Some(line),
        }
    }

    fn shows(self, line: usize) -> bool {
        match self {
            Row::Fold(_) => false,
            Row::Pair(left, right) => left == Some(line) || right == Some(line),
            Row::Line(own) => own == line,
        }
    }
}

#[derive(Clone, Debug)]
enum Segment {
    Fold(usize),
    Context(usize),
    Change {
        removed: Range<usize>,
        added: Range<usize>,
    },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DiffModel {
    pub(crate) lines: Vec<Line>,
    pub(crate) folds: Vec<Fold>,
    segments: Vec<Segment>,
}

/// A file's lines without their endings; an empty file has none.
fn file_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Whether every hunk's new side is still at its lines in `disk`.
fn matches(patch: &FilePatch, disk: &[&str]) -> bool {
    patch.hunks.iter().all(|hunk| {
        let start = hunk.before().1 as usize;
        let new = hunk
            .lines
            .iter()
            .filter(|(change, _)| *change != Change::Removed)
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>();
        new.len() == hunk.new_count as usize
            && disk.get(start..start + new.len()) == Some(new.as_slice())
    })
}

impl DiffModel {
    /// `disk` is the new side's file as it is now; it enables the fold after
    /// the last hunk and expansion only when it still matches every hunk.
    pub(crate) fn new(patch: &FilePatch, disk: Option<&str>, expanded: &BTreeSet<usize>) -> Self {
        let disk = disk
            .map(file_lines)
            .filter(|lines| !patch.hunks.is_empty() && matches(patch, lines));
        let mut model = Self::default();
        let mut next = (1, 1);
        for (gap, hunk) in patch.hunks.iter().enumerate() {
            let (old, new) = hunk.before();
            let count = (old + 1)
                .saturating_sub(next.0)
                .min((new + 1).saturating_sub(next.1));
            model.gap(gap, count, next, disk.as_deref(), expanded);
            model.hunk(hunk);
            next = hunk.after();
        }
        if let Some(lines) = &disk {
            let count = (lines.len() as u32 + 1).saturating_sub(next.1);
            model.gap(patch.hunks.len(), count, next, Some(lines), expanded);
        }
        model
    }

    fn push(&mut self, change: Change, old: Option<u32>, new: Option<u32>, text: &str) -> usize {
        self.lines.push(Line {
            change,
            old,
            new,
            text: text.to_owned(),
            words: Vec::new(),
        });
        self.lines.len() - 1
    }

    fn gap(
        &mut self,
        gap: usize,
        count: u32,
        next: (u32, u32),
        disk: Option<&[&str]>,
        expanded: &BTreeSet<usize>,
    ) {
        if count == 0 {
            return;
        }
        match disk {
            Some(lines) if expanded.contains(&gap) => {
                for offset in 0..count {
                    let new = next.1 + offset;
                    let text = lines.get(new as usize - 1).copied().unwrap_or_default();
                    let line = self.push(Change::Context, Some(next.0 + offset), Some(new), text);
                    self.segments.push(Segment::Context(line));
                }
            }
            _ => {
                self.folds.push(Fold {
                    gap,
                    count,
                    expandable: disk.is_some(),
                });
                self.segments.push(Segment::Fold(self.folds.len() - 1));
            }
        }
    }

    fn hunk(&mut self, hunk: &Hunk) {
        let (before_old, before_new) = hunk.before();
        let (mut old, mut new) = (before_old + 1, before_new + 1);
        let mut lines = hunk.lines.iter().peekable();
        while let Some((change, text)) = lines.next() {
            if *change == Change::Context {
                let line = self.push(Change::Context, Some(old), Some(new), text);
                self.segments.push(Segment::Context(line));
                old += 1;
                new += 1;
                continue;
            }
            let mut block = vec![(change, text)];
            while let Some((change, text)) = lines.next_if(|(change, _)| *change != Change::Context)
            {
                block.push((change, text));
            }
            let removed_start = self.lines.len();
            for (_, text) in block
                .iter()
                .filter(|(change, _)| **change == Change::Removed)
            {
                self.push(Change::Removed, Some(old), None, text);
                old += 1;
            }
            let added_start = self.lines.len();
            for (_, text) in block.iter().filter(|(change, _)| **change == Change::Added) {
                self.push(Change::Added, None, Some(new), text);
                new += 1;
            }
            let removed = removed_start..added_start;
            let added = added_start..self.lines.len();
            for (old, new) in removed.clone().zip(added.clone()) {
                if let Some((old_words, new_words)) =
                    word_ranges(&self.lines[old].text, &self.lines[new].text)
                {
                    self.lines[old].words = old_words;
                    self.lines[new].words = new_words;
                }
            }
            self.segments.push(Segment::Change { removed, added });
        }
    }

    pub(crate) fn rows(&self, layout: Layout) -> Vec<Row> {
        let mut rows = Vec::with_capacity(self.lines.len() + self.folds.len());
        for segment in &self.segments {
            match (segment, layout) {
                (Segment::Fold(fold), _) => rows.push(Row::Fold(*fold)),
                (Segment::Context(line), Layout::Split) => {
                    rows.push(Row::Pair(Some(*line), Some(*line)))
                }
                (Segment::Context(line), Layout::Inline) => rows.push(Row::Line(*line)),
                (Segment::Change { removed, added }, Layout::Split) => {
                    let at = |range: &Range<usize>, offset: usize| {
                        (range.start + offset < range.end).then_some(range.start + offset)
                    };
                    for offset in 0..removed.len().max(added.len()) {
                        rows.push(Row::Pair(at(removed, offset), at(added, offset)));
                    }
                }
                (Segment::Change { removed, added }, Layout::Inline) => {
                    rows.extend(removed.clone().chain(added.clone()).map(Row::Line))
                }
            }
        }
        rows
    }

    /// The text between two (row, byte offset) points of one side's column.
    pub(crate) fn selected_text(
        &self,
        rows: &[Row],
        side: Side,
        from: (usize, usize),
        to: (usize, usize),
    ) -> String {
        let (from, to) = if from <= to { (from, to) } else { (to, from) };
        let Some(last) = rows.len().checked_sub(1) else {
            return String::new();
        };
        let mut parts = Vec::new();
        for ix in from.0..=to.0.min(last) {
            let Some(line) = rows[ix].line(side) else {
                continue;
            };
            let text = self.lines[line].text.as_str();
            let start = if ix == from.0 {
                floor_char(text, from.1)
            } else {
                0
            };
            let end = if ix == to.0 {
                floor_char(text, to.1)
            } else {
                text.len()
            };
            parts.push(&text[start..end.max(start)]);
        }
        parts.join("\n")
    }

    /// Characters in the widest line, after tab expansion.
    pub(crate) fn widest(&self) -> usize {
        self.lines
            .iter()
            .map(|line| display(&line.text).chars().count())
            .max()
            .unwrap_or(0)
    }
}

/// `offset` clamped into `text` and moved back to a character boundary.
pub(crate) fn floor_char(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// The line as drawn: tabs expand to the next multiple of four columns.
pub(crate) fn display(text: &str) -> Cow<'_, str> {
    if !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut column = 0;
    for ch in text.chars() {
        if ch == '\t' {
            let spaces = TAB_COLUMNS - column % TAB_COLUMNS;
            out.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            out.push(ch);
            column += 1;
        }
    }
    Cow::Owned(out)
}

/// A byte offset of `text` in its [`display`] form.
pub(crate) fn to_display(text: &str, offset: usize) -> usize {
    if !text.contains('\t') {
        return floor_char(text, offset);
    }
    let mut shown = 0;
    let mut column = 0;
    for (index, ch) in text.char_indices() {
        if index >= offset {
            break;
        }
        let width = if ch == '\t' {
            TAB_COLUMNS - column % TAB_COLUMNS
        } else {
            1
        };
        column += width;
        shown += if ch == '\t' { width } else { ch.len_utf8() };
    }
    shown
}

/// A byte offset of the [`display`] form back in `text`; inside an
/// expanded tab it snaps to the nearer edge.
pub(crate) fn from_display(text: &str, shown: usize) -> usize {
    if !text.contains('\t') {
        return floor_char(text, shown);
    }
    let mut at = 0;
    let mut column = 0;
    for (index, ch) in text.char_indices() {
        let width = if ch == '\t' {
            TAB_COLUMNS - column % TAB_COLUMNS
        } else {
            1
        };
        let size = if ch == '\t' { width } else { ch.len_utf8() };
        if shown < at + size {
            return if shown - at > size / 2 {
                index + ch.len_utf8()
            } else {
                index
            };
        }
        at += size;
        column += width;
    }
    text.len()
}

/// Identifier runs, whitespace runs and single other characters.
fn tokens(text: &str) -> Vec<Range<usize>> {
    let class = |ch: char| {
        if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' {
            1
        } else {
            2
        }
    };
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let kind = class(ch);
        let mut end = start + ch.len_utf8();
        if kind != 2 {
            while let Some((index, next)) = chars.next_if(|(_, next)| class(*next) == kind) {
                end = index + next.len_utf8();
            }
        }
        tokens.push(start..end);
    }
    tokens
}

/// Runs of tokens the other line does not share, merged into byte ranges.
fn unshared(tokens: &[Range<usize>], shared: &[bool]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (token, shared) in tokens.iter().zip(shared) {
        if *shared {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.end == token.start => last.end = token.end,
            _ => ranges.push(token.clone()),
        }
    }
    ranges
}

/// The changed byte ranges of a removed and an added line, or `None` when
/// they share fewer than half their words.
pub(crate) fn word_ranges(old: &str, new: &str) -> Option<(Vec<Range<usize>>, Vec<Range<usize>>)> {
    if old.len() > WORD_LINE_LIMIT || new.len() > WORD_LINE_LIMIT {
        return None;
    }
    let (a, b) = (tokens(old), tokens(new));
    let (n, m) = (a.len(), b.len());
    // Suffix longest-common-subsequence lengths.
    let width = m + 1;
    let mut table = vec![0u16; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i * width + j] = if old[a[i].clone()] == new[b[j].clone()] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    // Walk forward taking the earliest match, so `if (!token) ` stays shared
    // and the changed words form one run.
    let (mut kept_old, mut kept_new) = (vec![false; n], vec![false; m]);
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if old[a[i].clone()] == new[b[j].clone()] {
            kept_old[i] = true;
            kept_new[j] = true;
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let word = |text: &str, token: &Range<usize>| !text[token.clone()].trim().is_empty();
    let words = |text: &str, tokens: &[Range<usize>]| {
        tokens.iter().filter(|token| word(text, token)).count()
    };
    let shared = a
        .iter()
        .zip(&kept_old)
        .filter(|(token, kept)| **kept && word(old, token))
        .count();
    if shared * 2 < words(old, &a).max(words(new, &b)) {
        return None;
    }
    Some((unshared(&a, &kept_old), unshared(&b, &kept_new)))
}

/// The row in `to` showing what row `ix` of `from` shows, so a layout switch
/// keeps the top visible line.
pub(crate) fn same_row(from: &[Row], ix: usize, to: &[Row]) -> usize {
    let fallback = ix.min(to.len().saturating_sub(1));
    let found = match from.get(ix) {
        Some(Row::Fold(fold)) => to.iter().position(|row| *row == Row::Fold(*fold)),
        Some(Row::Pair(left, right)) => left
            .or(*right)
            .and_then(|line| to.iter().position(|row| row.shows(line))),
        Some(Row::Line(line)) => to.iter().position(|row| row.shows(*line)),
        None => None,
    };
    found.unwrap_or(fallback)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The approved mockup's `src/auth/session.ts`: three hunks, +7 −4.
    pub(crate) const SESSION: &str = "diff --git a/src/auth/session.ts b/src/auth/session.ts
index 3f2a1b0..9c8d7e6 100644
--- a/src/auth/session.ts
+++ b/src/auth/session.ts
@@ -38,5 +38,10 @@ import { Session } from './model';
 export async function restore(store: TokenStore) {
   const token = await store.read();
-  if (!token) return null;
+  if (!token) {
+    return signIn();
+  }
+  if (expired(token)) {
+    return refresh(store, token);
+  }
   return new Session(token);
 }
@@ -70,4 +75,4 @@ export async function restore(store: TokenStore) {
 async function save(key: string, value: string) {
-  keychain.write(key, value);
+  await keychain.write(key, value);
   cache.set(key, value);
 }
@@ -88,5 +93,3 @@ async function save(key: string, value: string) {
 }
-// TODO: tokens only live in memory for now.
-// See #142.

 export { restore, save };
";

    /// The workspace's file as the patch's new side describes it: 101 lines.
    pub(crate) fn session_on_disk() -> String {
        let mut lines: Vec<String> = (1..=37).map(|n| format!("// head {n}")).collect();
        let patch = parse(SESSION);
        let push_hunk = |lines: &mut Vec<String>, hunk: &Hunk| {
            lines.extend(
                hunk.lines
                    .iter()
                    .filter(|(change, _)| *change != Change::Removed)
                    .map(|(_, text)| text.clone()),
            );
        };
        push_hunk(&mut lines, &patch.hunks[0]);
        lines.extend((1..=27).map(|n| format!("// middle {n}")));
        push_hunk(&mut lines, &patch.hunks[1]);
        lines.extend((1..=14).map(|n| format!("// later {n}")));
        push_hunk(&mut lines, &patch.hunks[2]);
        lines.extend((1..=6).map(|n| format!("// tail {n}")));
        assert_eq!(lines.len(), 101);
        lines.join("\n") + "\n"
    }

    fn texts(model: &DiffModel, rows: &[Row], side: Side) -> Vec<Option<String>> {
        rows.iter()
            .map(|row| match row {
                Row::Fold(fold) => Some(format!("⇕{}", model.folds[*fold].count)),
                row => row.line(side).map(|line| model.lines[line].text.clone()),
            })
            .collect()
    }

    #[test]
    fn hunks_parse_without_patch_headers_and_number_both_sides() {
        let patch = parse(SESSION);
        assert_eq!(patch.binary, None);
        assert_eq!(patch.hunks.len(), 3);
        let hunk = &patch.hunks[0];
        assert_eq!(
            (
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count
            ),
            (38, 5, 38, 10)
        );
        assert_eq!(hunk.lines.len(), 11);
        assert_eq!(
            hunk.lines[2],
            (Change::Removed, "  if (!token) return null;".into())
        );
        let model = DiffModel::new(&patch, None, &BTreeSet::new());
        for line in &model.lines {
            for header in ["diff --git", "index ", "--- ", "+++ ", "@@"] {
                assert!(!line.text.starts_with(header), "{}", line.text);
            }
        }
        let numbered = |text: &str| {
            model
                .lines
                .iter()
                .find(|line| line.text == text)
                .map(|line| (line.change, line.old, line.new))
                .unwrap()
        };
        assert_eq!(
            numbered("export async function restore(store: TokenStore) {"),
            (Change::Context, Some(38), Some(38))
        );
        assert_eq!(
            numbered("  if (!token) return null;"),
            (Change::Removed, Some(40), None)
        );
        assert_eq!(
            numbered("    return refresh(store, token);"),
            (Change::Added, None, Some(44))
        );
        assert_eq!(
            numbered("  return new Session(token);"),
            (Change::Context, Some(41), Some(46))
        );
        assert_eq!(
            numbered("  await keychain.write(key, value);"),
            (Change::Added, None, Some(76))
        );
        assert_eq!(
            numbered("export { restore, save };"),
            (Change::Context, Some(92), Some(95))
        );
        assert_eq!(
            model
                .lines
                .iter()
                .filter(|l| l.change == Change::Added)
                .count(),
            7
        );
        assert_eq!(
            model
                .lines
                .iter()
                .filter(|l| l.change == Change::Removed)
                .count(),
            4
        );
    }

    #[test]
    fn a_missing_newline_marker_and_trailing_notes_are_not_code() {
        let patch = parse(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1,2 @@\n-old\n\\ No newline at end of file\n+new\n+more\n\\ No newline at end of file\n\n# notes.md: file exceeds 2 MB\n",
        );
        assert_eq!(patch.hunks.len(), 1);
        assert_eq!(
            patch.hunks[0].lines,
            [
                (Change::Removed, "old".into()),
                (Change::Added, "new".into()),
                (Change::Added, "more".into())
            ]
        );
        let crlf = parse("--- a/w.txt\n+++ b/w.txt\n@@ -1 +1 @@\n-one\r\n+two\r\n");
        assert_eq!(crlf.hunks[0].lines[1], (Change::Added, "two".into()));
    }

    #[test]
    fn binary_and_header_only_patches_have_no_rows() {
        let binary = parse(
            "diff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ\n",
        );
        assert!(binary.hunks.is_empty());
        assert_eq!(
            binary.binary.as_deref(),
            Some("Binary files a/logo.png and b/logo.png differ")
        );
        let mode = parse("diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n");
        assert!(mode.hunks.is_empty());
        assert_eq!(mode.binary, None);
        assert!(
            DiffModel::new(&mode, None, &BTreeSet::new())
                .rows(Layout::Split)
                .is_empty()
        );
    }

    #[test]
    fn similar_pairs_mark_only_their_changed_words() {
        let old = "  if (!token) return null;";
        let new = "  if (!token) {";
        let (removed, added) = word_ranges(old, new).unwrap();
        assert_eq!(
            removed.iter().map(|r| &old[r.clone()]).collect::<Vec<_>>(),
            ["return null;"]
        );
        assert_eq!(
            added.iter().map(|r| &new[r.clone()]).collect::<Vec<_>>(),
            ["{"]
        );
        let old = "  keychain.write(key, value);";
        let new = "  await keychain.write(key, value);";
        let (removed, added) = word_ranges(old, new).unwrap();
        assert!(removed.is_empty());
        assert_eq!(
            added.iter().map(|r| &new[r.clone()]).collect::<Vec<_>>(),
            ["await "]
        );
        assert_eq!(word_ranges("let total = count + 1;", "fn main() {}"), None);
        assert_eq!(word_ranges("}", ")"), None);
    }

    #[test]
    fn change_blocks_pair_in_order_and_surplus_lines_keep_row_color_only() {
        let model = DiffModel::new(&parse(SESSION), None, &BTreeSet::new());
        let words = |text: &str| {
            let line = model.lines.iter().find(|line| line.text == text).unwrap();
            line.words
                .iter()
                .map(|range| line.text[range.clone()].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(words("  if (!token) return null;"), ["return null;"]);
        assert_eq!(words("  if (!token) {"), ["{"]);
        assert!(words("    return signIn();").is_empty());
        assert!(words("  keychain.write(key, value);").is_empty());
        assert_eq!(words("  await keychain.write(key, value);"), ["await "]);
        assert!(words("// See #142.").is_empty());
        assert!(words("  return new Session(token);").is_empty());
    }

    #[test]
    fn side_by_side_aligns_rows_with_filler_cells() {
        let model = DiffModel::new(&parse(SESSION), None, &BTreeSet::new());
        let rows = model.rows(Layout::Split);
        let left = texts(&model, &rows, Side::Left);
        let right = texts(&model, &rows, Side::Right);
        assert_eq!(rows.len(), left.len());
        assert_eq!(left[0].as_deref(), Some("⇕37"));
        assert_eq!(right[0].as_deref(), Some("⇕37"));
        assert_eq!(left[3].as_deref(), Some("  if (!token) return null;"));
        assert_eq!(right[3].as_deref(), Some("  if (!token) {"));
        for row in 4..=8 {
            assert_eq!(left[row], None, "row {row} is filler on the left");
            assert!(right[row].is_some());
        }
        assert_eq!(left[9].as_deref(), Some("  return new Session(token);"));
        assert_eq!(right[9].as_deref(), Some("  return new Session(token);"));
        assert_eq!(left[11].as_deref(), Some("⇕27"));
        let todo = left
            .iter()
            .position(|text| {
                text.as_deref() == Some("// TODO: tokens only live in memory for now.")
            })
            .unwrap();
        assert_eq!(right[todo], None);
        assert_eq!(right[todo + 1], None);
        assert_eq!(right[todo + 2].as_deref(), Some(""));
        assert_eq!(rows.len(), 1 + 10 + 1 + 4 + 1 + 5);
    }

    #[test]
    fn inline_lists_removed_lines_above_added_lines_with_both_numbers() {
        let model = DiffModel::new(&parse(SESSION), None, &BTreeSet::new());
        let rows = model.rows(Layout::Inline);
        let numbers = rows
            .iter()
            .take(12)
            .map(|row| match row {
                Row::Fold(fold) => (None, None, format!("⇕{}", model.folds[*fold].count)),
                Row::Line(line) => {
                    let line = &model.lines[*line];
                    (line.old, line.new, line.text.clone())
                }
                Row::Pair(..) => panic!("inline rows are single lines"),
            })
            .collect::<Vec<_>>();
        assert_eq!(numbers[0], (None, None, "⇕37".into()));
        assert_eq!(numbers[1].0, Some(38));
        assert_eq!(numbers[1].1, Some(38));
        assert_eq!(
            numbers[3],
            (Some(40), None, "  if (!token) return null;".into())
        );
        assert_eq!(numbers[4], (None, Some(40), "  if (!token) {".into()));
        assert_eq!(numbers[9], (None, Some(45), "  }".into()));
        assert_eq!(
            numbers[10],
            (Some(41), Some(46), "  return new Session(token);".into())
        );
        assert_eq!(rows.len(), 1 + 11 + 1 + 5 + 1 + 5);
    }

    #[test]
    fn fold_counts_come_from_hunk_headers_and_the_last_needs_the_file() {
        let patch = parse(SESSION);
        let without = DiffModel::new(&patch, None, &BTreeSet::new());
        assert_eq!(
            without
                .folds
                .iter()
                .map(|fold| (fold.gap, fold.count))
                .collect::<Vec<_>>(),
            [(0, 37), (1, 27), (2, 14)]
        );
        assert!(without.folds.iter().all(|fold| !fold.expandable));
        let disk = session_on_disk();
        let with = DiffModel::new(&patch, Some(&disk), &BTreeSet::new());
        assert_eq!(
            with.folds
                .iter()
                .map(|fold| (fold.gap, fold.count))
                .collect::<Vec<_>>(),
            [(0, 37), (1, 27), (2, 14), (3, 6)]
        );
        assert!(with.folds.iter().all(|fold| fold.expandable));
        assert_eq!(with.rows(Layout::Split).last(), Some(&Row::Fold(3)));
        assert_eq!(fold_label(1), "1 unchanged line");
        assert_eq!(fold_label(37), "37 unchanged lines");
        let adjacent = parse("@@ -1,2 +1,2 @@\n-a\n+b\n c\n@@ -3,2 +3,2 @@\n d\n-e\n+f\n");
        assert!(
            DiffModel::new(&adjacent, None, &BTreeSet::new())
                .folds
                .is_empty()
        );
        let insertion = parse("@@ -5,0 +6,2 @@\n+x\n+y\n");
        assert_eq!(
            DiffModel::new(&insertion, None, &BTreeSet::new()).folds[0].count,
            5
        );
        let deletion = parse("@@ -6,2 +5,0 @@\n-x\n-y\n");
        assert_eq!(
            DiffModel::new(&deletion, None, &BTreeSet::new()).folds[0].count,
            5
        );
    }

    #[test]
    fn expanded_folds_show_disk_lines_with_both_numbers() {
        let patch = parse(SESSION);
        let disk = session_on_disk();
        let model = DiffModel::new(&patch, Some(&disk), &BTreeSet::from([1, 3]));
        assert_eq!(
            model.folds.iter().map(|fold| fold.gap).collect::<Vec<_>>(),
            [0, 2]
        );
        let line = |text: &str| {
            model
                .lines
                .iter()
                .find(|line| line.text == text)
                .map(|line| (line.change, line.old, line.new))
                .unwrap()
        };
        assert_eq!(line("// middle 1"), (Change::Context, Some(43), Some(48)));
        assert_eq!(line("// middle 27"), (Change::Context, Some(69), Some(74)));
        assert_eq!(line("// tail 6"), (Change::Context, Some(98), Some(101)));
        let rows = model.rows(Layout::Split);
        assert_eq!(rows.len(), 1 + 10 + 27 + 4 + 1 + 5 + 6);
        assert!(!rows.contains(&Row::Fold(2)));
    }

    #[test]
    fn a_changed_or_missing_file_keeps_counts_without_expanding() {
        let patch = parse(SESSION);
        let edited = session_on_disk().replace("    return signIn();", "    return login();");
        for disk in [Some(edited.as_str()), Some(""), None] {
            let model = DiffModel::new(&patch, disk, &BTreeSet::from([0, 1]));
            assert_eq!(
                model
                    .folds
                    .iter()
                    .map(|fold| (fold.gap, fold.count))
                    .collect::<Vec<_>>(),
                [(0, 37), (1, 27), (2, 14)]
            );
            assert!(model.folds.iter().all(|fold| !fold.expandable));
        }
    }

    #[test]
    fn new_files_are_all_added_and_deleted_files_all_removed() {
        let new = parse(
            "diff --git a/notes.md b/notes.md\nnew file mode 100644\nindex 0000000..1234567\n--- /dev/null\n+++ b/notes.md\n@@ -0,0 +1,3 @@\n+one\n+two\n+three\n",
        );
        let model = DiffModel::new(&new, None, &BTreeSet::new());
        assert!(model.folds.is_empty());
        assert!(model.lines.iter().all(|line| line.change == Change::Added));
        assert_eq!(
            model.rows(Layout::Split),
            [
                Row::Pair(None, Some(0)),
                Row::Pair(None, Some(1)),
                Row::Pair(None, Some(2))
            ]
        );
        assert_eq!(model.lines[2].new, Some(3));
        let deleted = parse(
            "diff --git a/old.md b/old.md\ndeleted file mode 100644\n--- a/old.md\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n",
        );
        let model = DiffModel::new(&deleted, None, &BTreeSet::new());
        assert!(model.folds.is_empty());
        assert!(
            model
                .lines
                .iter()
                .all(|line| line.change == Change::Removed)
        );
        assert_eq!(
            model.rows(Layout::Split),
            [Row::Pair(Some(0), None), Row::Pair(Some(1), None)]
        );
        assert_eq!(model.rows(Layout::Inline), [Row::Line(0), Row::Line(1)]);
    }

    #[test]
    fn panes_from_900_px_show_side_by_side() {
        assert_eq!(layout_for(899.), Layout::Inline);
        assert_eq!(layout_for(900.), Layout::Split);
        assert_eq!(layout_for(1440.), Layout::Split);
        assert_eq!(layout_for(0.), Layout::Inline);
    }

    #[test]
    fn switching_layout_keeps_the_same_line_on_top() {
        let model = DiffModel::new(&parse(SESSION), None, &BTreeSet::new());
        let split = model.rows(Layout::Split);
        let inline = model.rows(Layout::Inline);
        for ix in 0..split.len() {
            let back = same_row(&inline, same_row(&split, ix, &inline), &split);
            assert_eq!(back, ix, "split row {ix}");
        }
        // Split row 9 (`return new Session`) follows the six added lines inline.
        assert_eq!(same_row(&split, 9, &inline), 10);
        // A filler row keeps its added line's row.
        assert_eq!(same_row(&split, 5, &inline), 6);
        assert_eq!(same_row(&inline, 3, &split), 3);
        assert_eq!(same_row(&split, 0, &[]), 0);
    }

    #[test]
    fn a_selection_copies_one_side_only() {
        let model = DiffModel::new(&parse(SESSION), None, &BTreeSet::new());
        let rows = model.rows(Layout::Split);
        assert_eq!(
            model.selected_text(&rows, Side::Left, (3, 2), (9, 8)),
            "if (!token) return null;\n  return"
        );
        assert_eq!(
            model.selected_text(&rows, Side::Right, (9, 8), (3, 2)),
            "if (!token) {\n    return signIn();\n  }\n  if (expired(token)) {\n    return refresh(store, token);\n  }\n  return"
        );
        let inline = model.rows(Layout::Inline);
        assert_eq!(
            model.selected_text(&inline, Side::Left, (3, 0), (4, 15)),
            "  if (!token) return null;\n  if (!token) {"
        );
        assert_eq!(model.selected_text(&rows, Side::Left, (0, 0), (0, 4)), "");
    }

    #[test]
    fn tabs_draw_as_four_columns_and_map_back_to_the_source() {
        let text = "\tif\tx é";
        assert_eq!(display(text), "    if  x é");
        assert_eq!(display("plain"), "plain");
        assert_eq!(to_display(text, 1), 4);
        assert_eq!(to_display(text, 3), 6);
        assert_eq!(to_display(text, 4), 8);
        assert_eq!(from_display(text, 4), 1);
        assert_eq!(from_display(text, 1), 0);
        assert_eq!(from_display(text, 3), 1);
        assert_eq!(from_display(text, 8), 4);
        assert_eq!(from_display(text, 99), text.len());
        assert_eq!(floor_char("é", 1), 0);
        let model = DiffModel::new(
            &parse("@@ -1 +1 @@\n-\tlong line\n+short\n"),
            None,
            &BTreeSet::new(),
        );
        assert_eq!(model.widest(), 13);
    }
}
