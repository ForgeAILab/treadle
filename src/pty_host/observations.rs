//! OSC 7501 records and the OSC 0/2 window title, scoped to one live PTY.
//! The Rust Ghostty event API in 0.8.0 does not expose its underlying
//! program-status callback.

use base64::Engine;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_SEQUENCE: usize = 4096;
const MAX_RECORDS: usize = 256;
const MAX_TITLE: usize = 80;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    Clear,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Permission,
    Question,
    Auth,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub state: State,
    pub kind: Option<Kind>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    pub progress: Option<u8>,
    pub received_at: u64,
}

#[derive(Clone, Copy, Default)]
enum Scan {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    String {
        osc: bool,
        escape: bool,
    },
}

#[derive(Default)]
pub struct Reports {
    scan: Scan,
    sequence: Vec<u8>,
    oversized: bool,
    records: BTreeMap<String, Record>,
    // Receipt timestamps can tie within a PTY read; insertion order still matters.
    order: Vec<String>,
    run: Option<(Option<u64>, Option<String>)>,
    // The program's OSC 0/2 title, sanitized: a display label only.
    title: Option<String>,
}

impl Reports {
    pub fn bind_process(&mut self, started_at: Option<u64>, session: Option<String>) {
        let next = (started_at, session);
        if let Some(previous) = &self.run
            && (previous.0 != next.0 || (previous.1.is_some() && previous.1 != next.1))
        {
            self.reset();
        }
        self.run = Some(next);
    }

    pub fn reset(&mut self) {
        self.records.clear();
        self.order.clear();
        self.title = None;
        self.sequence.clear();
        self.scan = Scan::Ground;
        self.oversized = false;
    }

    pub fn records(&self) -> Vec<Record> {
        self.order
            .iter()
            .filter_map(|id| self.records.get(id))
            .cloned()
            .map(|mut record| {
                let mut id = record.id.as_str();
                while record.app.is_none() && !id.is_empty() {
                    id = id.rsplit_once('/').map_or("", |(parent, _)| parent);
                    record.app = self.records.get(id).and_then(|parent| parent.app.clone());
                }
                record
            })
            .collect()
    }

    pub fn title(&self) -> Option<String> {
        self.title.clone()
    }

    pub fn feed(&mut self, bytes: &[u8], now: u64) {
        for &byte in bytes {
            match self.scan {
                Scan::Ground => {
                    if byte == 0x1b {
                        self.scan = Scan::Escape;
                    }
                }
                Scan::Escape => {
                    self.scan = match byte {
                        b']' | b'P' | b'X' | b'^' | b'_' => {
                            self.sequence.clear();
                            self.oversized = false;
                            Scan::String {
                                osc: byte == b']',
                                escape: false,
                            }
                        }
                        b'[' => Scan::Csi,
                        b'c' => {
                            self.reset();
                            Scan::Ground
                        }
                        0x1b => Scan::Escape,
                        0x20..=0x2f => Scan::EscapeIntermediate,
                        _ => Scan::Ground,
                    };
                }
                Scan::EscapeIntermediate => {
                    self.scan = match byte {
                        0x1b => Scan::Escape,
                        0x20..=0x2f => Scan::EscapeIntermediate,
                        _ => Scan::Ground,
                    };
                }
                Scan::Csi => {
                    if byte == 0x1b {
                        self.scan = Scan::Escape;
                    } else if matches!(byte, 0x18 | 0x1a | 0x40..=0x7e) {
                        self.scan = Scan::Ground;
                    }
                }
                Scan::String { osc, escape } => {
                    if (osc && byte == 7) || (escape && byte == b'\\') {
                        if osc && !self.oversized {
                            let terminator_len = if byte == 7 { 1 } else { 2 };
                            let length = self.sequence.len() - usize::from(escape);
                            if length + 2 + terminator_len <= MAX_SEQUENCE {
                                let sequence = self.sequence[..length].to_vec();
                                self.report(&sequence, now);
                            }
                        }
                        self.sequence.clear();
                        self.scan = Scan::Ground;
                    } else if matches!(byte, 0x18 | 0x1a) {
                        self.sequence.clear();
                        self.scan = Scan::Ground;
                    } else {
                        if osc && !self.oversized {
                            if self.sequence.len() < MAX_SEQUENCE {
                                self.sequence.push(byte);
                            } else {
                                self.sequence.clear();
                                self.oversized = true;
                            }
                        }
                        self.scan = Scan::String {
                            osc,
                            escape: byte == 0x1b,
                        };
                    }
                }
            }
        }
    }

    fn report(&mut self, sequence: &[u8], now: u64) {
        if sequence == b"133;A" || sequence.starts_with(b"133;A;") {
            self.records
                .retain(|_, record| !matches!(record.state, State::Working | State::Blocked));
            self.order.retain(|id| self.records.contains_key(id));
            return;
        }
        if let Some(raw) = sequence
            .strip_prefix(b"0;")
            .or_else(|| sequence.strip_prefix(b"2;"))
        {
            // An embedded ESC means another sequence cut this one short.
            if !raw.contains(&0x1b) {
                self.title = sanitize_title(raw);
            }
            return;
        }
        let Some(body) = sequence.strip_prefix(b"7501;") else {
            return;
        };
        let Some(record) = parse(body, now) else {
            return;
        };
        if record.state == State::Clear {
            self.records.retain(|id, _| {
                !(record.id.is_empty()
                    || id == &record.id
                    || id
                        .strip_prefix(&record.id)
                        .is_some_and(|tail| tail.starts_with('/')))
            });
            self.order.retain(|id| self.records.contains_key(id));
        } else {
            self.order.retain(|id| id != &record.id);
            self.order.push(record.id.clone());
            self.records.insert(record.id.clone(), record);
            if self.records.len() > MAX_RECORDS {
                self.records.remove(&self.order.remove(0));
            }
        }
    }
}

/// A program title as a plain label: no control characters, no leading
/// spinner or status glyphs, whitespace collapsed, at most 80 characters.
pub fn sanitize_title(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let words = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let words = words
        .trim_start_matches(|c: char| c.is_whitespace() || status_glyph(c))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        return None;
    }
    if words.chars().count() <= MAX_TITLE {
        return Some(words);
    }
    let mut short: String = words.chars().take(MAX_TITLE - 1).collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    Some(short)
}

fn status_glyph(c: char) -> bool {
    matches!(
        u32::from(c),
        0x2190..=0x21ff // arrows
            | 0x2300..=0x23ff // technical symbols such as ⏺ and ⏵
            | 0x2500..=0x27bf // box drawing, blocks, shapes, symbols, dingbats (✳ ✻ ✶)
            | 0x2800..=0x28ff // braille spinners
            | 0x2b00..=0x2bff // more arrows and shapes
            | 0xfe00..=0xfe0f // variation selectors
            | 0x1f300..=0x1faff // emoji
    ) || "*·•∙◦‣⁃>|-–—".contains(c)
}

fn segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

fn text(value: &str, encoded: usize, decoded: usize) -> Option<String> {
    if value.len() > encoded {
        return None;
    }
    let engine = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(value).ok()?;
    if bytes.len() > decoded {
        return None;
    }
    let value = String::from_utf8(bytes).ok()?;
    if value.chars().any(char::is_control) {
        return None;
    }
    Some(value.chars().take(240).collect())
}

fn parse(body: &[u8], now: u64) -> Option<Record> {
    let body = std::str::from_utf8(body).ok()?;
    let mut fields = BTreeMap::new();
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.len() > 16 {
            return None;
        }
        if key == "id"
            && (value.len() > 128 || value.split('/').count() > 8 || !value.split('/').all(segment))
        {
            return None;
        }
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_lowercase())
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
        {
            continue;
        }
        let max = match key {
            "msg" => 2732,
            "title" => 256,
            "app" => 32,
            "id" => 128,
            _ => MAX_SEQUENCE,
        };
        if value.len() > max {
            return None;
        }
        // Validate every text pair, even one superseded by a duplicate key.
        if matches!(key, "msg" | "title") {
            text(value, max, if key == "msg" { 2048 } else { 192 })?;
        }
        fields.insert(key, value);
    }
    let state = match *fields.get("state")? {
        "idle" => State::Idle,
        "working" => State::Working,
        "done" => State::Done,
        "blocked" => State::Blocked,
        "error" => State::Error,
        "clear" => State::Clear,
        _ => return None,
    };
    let id = fields.get("id").copied().unwrap_or("");
    if fields.contains_key("id") && (id.split('/').count() > 8 || !id.split('/').all(segment)) {
        return None;
    }
    Some(Record {
        id: id.into(),
        state,
        kind: if state == State::Blocked {
            match fields.get("kind").copied() {
                Some("permission") => Some(Kind::Permission),
                Some("question") => Some(Kind::Question),
                Some("auth") => Some(Kind::Auth),
                _ => None,
            }
        } else {
            None
        },
        app: fields
            .get("app")
            .filter(|value| segment(value))
            .map(|value| (*value).into()),
        title: fields.get("title").and_then(|value| text(value, 256, 192)),
        msg: fields.get("msg").and_then(|value| text(value, 2732, 2048)),
        progress: if matches!(state, State::Working | State::Blocked) {
            fields
                .get("progress")
                .filter(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|value| value.parse::<u8>().ok())
                .filter(|&value| value <= 100)
        } else {
            None
        },
        received_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(reports: &mut Reports, body: &str, at: u64) {
        reports.feed(format!("\x1b]7501;{body}\x1b\\").as_bytes(), at);
    }

    #[test]
    fn fragments_and_both_terminators_leave_the_screen_untouched() {
        for terminator in ["\x07", "\x1b\\"] {
            let bytes = format!(
                "before\x1b]7501;state=blocked:kind=question:app=codex:msg=Q2hvb3NlPw=={terminator}after"
            );
            for split in 0..=bytes.len() {
                let mut reports = Reports::default();
                let mut terminal = crate::terminal_screen::new(5, 80, 0);
                for chunk in [&bytes.as_bytes()[..split], &bytes.as_bytes()[split..]] {
                    reports.feed(chunk, 42);
                    terminal.vt_write(chunk);
                }
                let records = reports.records();
                assert_eq!(records.len(), 1, "split {split}");
                assert_eq!(records[0].state, State::Blocked);
                assert_eq!(records[0].kind, Some(Kind::Question));
                assert_eq!(records[0].msg.as_deref(), Some("Choose?"));
                assert_eq!(records[0].received_at, 42);
                assert_eq!(crate::terminal_screen::text(&terminal), "beforeafter");
            }
        }
    }

    #[test]
    fn invalid_reports_do_not_replace_existing_records() {
        let mut reports = Reports::default();
        send(&mut reports, "state=idle", 1);
        for body in [
            "app=codex",
            "state=unknown",
            "state=working:id=",
            "state=working:id=a//b",
            "state=working:id=bad@id",
            "state=working:msg=invalid",
            "state=working:msg=/w==",
            "state=working:msg=Cg==",
            "state=working:msg=wog=",
            "state=working:title=CQ==",
            "state=working:msg=Cg==:msg=b2s=",
            "state=working:abcdefghijklmnopq=value",
        ] {
            send(&mut reports, body, 2);
            assert_eq!(reports.records()[0].state, State::Idle, "{body}");
        }
        for (key, value) in [
            ("id", "a".repeat(33)),
            ("app", "a".repeat(33)),
            ("msg", "a".repeat(2733)),
            ("title", "a".repeat(257)),
            ("id", "a/".repeat(8) + "a"),
        ] {
            send(&mut reports, &format!("state=working:{key}={value}"), 2);
            assert_eq!(reports.records()[0].state, State::Idle, "{key}");
        }
        send(
            &mut reports,
            &format!("state=working:unknown={}", "a".repeat(4096)),
            2,
        );
        assert_eq!(reports.records()[0].state, State::Idle);
        assert!(reports.sequence.len() <= MAX_SEQUENCE);
        send(&mut reports, "state=done", 3);
        assert_eq!(reports.records()[0].state, State::Done);
    }

    #[test]
    fn pairs_replace_whole_records_and_text_is_bounded_by_characters() {
        let mut reports = Reports::default();
        let message = "界".repeat(300);
        send(
            &mut reports,
            &format!(
                "state=working:kind=question:app=codex:progress=80:msg={}",
                base64::engine::general_purpose::STANDARD_NO_PAD.encode(message)
            ),
            1,
        );
        let record = &reports.records()[0];
        assert_eq!(record.msg.as_ref().unwrap().chars().count(), 240);
        assert_eq!(record.progress, Some(80));
        assert_eq!(record.kind, None);
        send(
            &mut reports,
            "garbage:state=idle:state=blocked:kind=auth:progress=101:app=bad/app:newkey=value:bad@key=x",
            2,
        );
        let record = &reports.records()[0];
        assert_eq!(record.state, State::Blocked);
        assert_eq!(record.kind, Some(Kind::Auth));
        assert_eq!(record.progress, None);
        assert_eq!(record.app, None);
        assert_eq!(record.msg, None);
    }

    #[test]
    fn hierarchy_clearing_inheritance_and_eviction_follow_the_spec() {
        let mut reports = Reports::default();
        send(&mut reports, "state=idle:app=codex", 1);
        send(&mut reports, "state=working:id=build:app=cargo", 1);
        send(&mut reports, "state=working:id=build/test", 1);
        send(&mut reports, "state=working:id=builder", 1);
        assert_eq!(reports.records()[2].app.as_deref(), Some("cargo"));
        assert_eq!(reports.records()[3].app.as_deref(), Some("codex"));
        send(&mut reports, "state=clear:id=build", 2);
        assert_eq!(
            reports
                .records()
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["", "builder"]
        );
        send(&mut reports, "state=clear", 3);
        assert!(reports.records().is_empty());
        for id in 0..MAX_RECORDS {
            send(&mut reports, &format!("state=idle:id=r{id}"), 4);
        }
        send(&mut reports, "state=working:id=r0", 4);
        send(&mut reports, "state=idle:id=extra", 4);
        assert_eq!(reports.records().len(), MAX_RECORDS);
        assert!(reports.records.contains_key("r0"));
        assert!(!reports.records.contains_key("r1"));
        assert_eq!(
            reports.records().iter().rev().nth(1).unwrap().id,
            "r0",
            "same-tick updates retain receipt order"
        );
    }

    #[test]
    fn strings_cancellation_prompts_resets_and_run_changes() {
        let mut reports = Reports::default();
        reports.feed(b"\x1bP\x1b]7501;state=error\x07\x1b\\", 1);
        reports.feed(b"\x1b]2;\x1b]7501;state=error\x07", 1);
        reports.feed(b"\x1b]7501;state=error\x18", 1);
        assert!(reports.records().is_empty());
        assert_eq!(reports.title(), None, "a cut-short title is not a title");
        send(&mut reports, "state=working", 2);
        send(&mut reports, "state=done:id=child", 2);
        reports.feed(b"\x1b]133;A\x07", 3);
        assert_eq!(reports.records().len(), 1);
        reports.feed(b"\x1b[!p", 3);
        assert_eq!(reports.records().len(), 1);
        reports.feed(b"\x1b(c\x1b#c", 3);
        assert_eq!(
            reports.records().len(),
            1,
            "only ESC c is RIS, not an intermediate escape ending in c"
        );
        reports.feed(b"\x1bc", 3);
        assert!(reports.records().is_empty());
        let mut run = crate::model::RunRecord {
            started_at: Some(1),
            ..Default::default()
        };
        reports.bind_run(&run);
        send(&mut reports, "state=idle", 4);
        run.session = Some(crate::model::Session {
            agent: crate::model::Agent::Codex,
            id: "a".into(),
        });
        reports.bind_run(&run);
        assert_eq!(
            reports.records().len(),
            1,
            "first session discovery belongs to this process"
        );
        run.session.as_mut().unwrap().id = "b".into();
        reports.bind_run(&run);
        assert!(reports.records().is_empty());
        send(&mut reports, "state=blocked", 4);
        run.started_at = Some(5);
        reports.bind_run(&run);
        assert!(reports.records().is_empty());
    }

    #[test]
    fn osc_0_and_2_titles_are_sanitized_capped_and_reset_with_the_run() {
        let mut reports = Reports::default();
        for (sequence, title) in [
            ("\x1b]0;\u{2733} Fix lease expiry\x07", "Fix lease expiry"),
            (
                "\x1b]2;\u{2802}  Fix   lease\texpiry \x1b\\",
                "Fix lease expiry",
            ),
            ("\x1b]0;\u{280b}\u{2733} * Fix \u{9b}lease\x07", "Fix lease"),
            (
                "\x1b]2;\u{1f916}\u{fe0f} Review the diff\x07",
                "Review the diff",
            ),
            ("\x1b]0;~/repo: zsh\x07", "~/repo: zsh"),
        ] {
            reports.feed(sequence.as_bytes(), 1);
            assert_eq!(reports.title().as_deref(), Some(title), "{sequence:?}");
        }
        // Split across reads, like any other OSC.
        let bytes = "before\x1b]2;\u{2733} Split title\x07after".as_bytes();
        for split in 0..=bytes.len() {
            let mut reports = Reports::default();
            reports.feed(&bytes[..split], 1);
            reports.feed(&bytes[split..], 1);
            assert_eq!(reports.title().as_deref(), Some("Split title"), "{split}");
        }
        // OSC 1 names the icon only; an empty title clears.
        reports.feed(b"\x1b]1;icon\x07", 1);
        assert_eq!(reports.title().as_deref(), Some("~/repo: zsh"));
        reports.feed("\x1b]0;\u{2733} \x07".as_bytes(), 1);
        assert_eq!(reports.title(), None);
        let long = "word ".repeat(40);
        reports.feed(format!("\x1b]2;{long}\x07").as_bytes(), 1);
        let title = reports.title().unwrap();
        assert_eq!(title.chars().count(), MAX_TITLE);
        assert!(title.ends_with("word…"), "{title}");
        assert_eq!(
            sanitize_title(b"\xff\xfeName"),
            Some("\u{fffd}\u{fffd}Name".into()),
            "invalid bytes stay visible as replacement characters, never as raw bytes"
        );
        let mut run = crate::model::RunRecord {
            started_at: Some(1),
            ..Default::default()
        };
        reports.bind_run(&run);
        reports.feed(b"\x1b]0;First run\x07", 2);
        reports.bind_run(&run);
        assert_eq!(reports.title().as_deref(), Some("First run"));
        run.started_at = Some(3);
        reports.bind_run(&run);
        assert_eq!(reports.title(), None, "a new run starts untitled");
        reports.feed(b"\x1b]0;Second run\x07", 4);
        reports.feed(b"\x1bc", 4);
        assert_eq!(reports.title(), None, "a full reset clears the title");
    }
}
