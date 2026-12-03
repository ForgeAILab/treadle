//! An agent's latest words for the hover card, computed only on request.
//!
//! The text comes from the agent's own record when one exists (a Codex
//! session log or a Claude transcript), otherwise from its screen with the
//! agent UI's chrome removed. Nothing here is added to `/api/state`.

use super::{ApiError, ApiResult, App, Shared};
use crate::model::Agent;
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// About three sentences.
const TEXT_LIMIT: usize = 240;
/// A cut shorter than this reads as a fragment; cut at a word instead.
const SENTENCE_MIN: usize = 40;
const SCREEN_LINES: usize = 3;
const CHUNK: u64 = 64 * 1024;
/// Logs are read backwards from their end, never in full.
const TAIL_LIMIT: u64 = 4 * 1024 * 1024;
const SEARCH_AGAIN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    CodexLog,
    ClaudeTranscript,
    Screen,
    /// A hibernated agent's saved screen.
    Snapshot,
    None,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(super) struct Glance {
    pub title: Option<String>,
    pub text: String,
    pub at_ms: Option<u64>,
    pub source: Source,
}

#[derive(Clone, PartialEq)]
struct Key {
    started_at: Option<u64>,
    session: Option<String>,
    hibernated: bool,
    output_at: Option<u64>,
    exited: bool,
    log: Option<(u64, Option<SystemTime>)>,
}

impl Key {
    /// Log words change only with their log; screen words with the output.
    fn for_source(&self, source: Source) -> Key {
        match source {
            Source::CodexLog | Source::ClaudeTranscript => Key {
                output_at: None,
                ..self.clone()
            },
            _ => self.clone(),
        }
    }
}

type Words = (String, Option<u64>, Source);

/// The work glances did per tenant and task, so tests count cost instead of
/// timing it.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Cost {
    computed: usize,
    log_reads: usize,
}

#[cfg(test)]
static COST: LazyLock<Mutex<HashMap<(PathBuf, String), Cost>>> = LazyLock::new(Default::default);

// Per tenant and task: one entry for the current run, replaced when it changes.
static WORDS: LazyLock<Mutex<HashMap<(PathBuf, String), (Key, Words)>>> =
    LazyLock::new(Default::default);
// Session record locations; a miss is searched again after a while.
static LOGS: LazyLock<Mutex<HashMap<String, (Option<PathBuf>, Instant)>>> =
    LazyLock::new(Default::default);

pub(super) async fn get(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Glance> {
    tokio::task::spawn_blocking(move || glance(&app, &id, dirs::home_dir().as_deref()).map(Json))
        .await
        .map_err(|error| ApiError::from(anyhow::anyhow!("glance failed: {error}")))?
}

pub(super) fn glance(app: &App, id: &str, home: Option<&Path>) -> Result<Glance, ApiError> {
    let run = app.run(id)?;
    let term = app.term(id);
    let title = term.as_ref().and_then(|term| term.chat_title_for(&run));
    let saved = run.hibernated && !run.paused;
    let session = run.session.clone().filter(|_| !saved);
    let log = session
        .as_ref()
        .and_then(|session| home.and_then(|home| log_path(home, session.agent, &session.id)))
        .map(|path| {
            let meta = std::fs::metadata(&path).ok();
            let stamp = meta.map(|meta| (meta.len(), meta.modified().ok()));
            (path, stamp)
        });
    let key = Key {
        started_at: run.started_at,
        session: run.session.as_ref().map(|session| session.id.clone()),
        hibernated: saved,
        output_at: term.as_ref().and_then(|term| term.last_output_at()),
        exited: term.as_ref().is_none_or(|term| term.exit_code().is_some()),
        log: log.as_ref().and_then(|(_, stamp)| *stamp),
    };
    let slot = (app.dot.clone(), id.to_owned());
    if let Some((cached, words)) = WORDS.lock().unwrap().get(&slot)
        && *cached == key.for_source(words.2)
    {
        return Ok(shaped(title, words.clone()));
    }
    #[cfg(test)]
    {
        COST.lock()
            .unwrap()
            .entry(slot.clone())
            .or_default()
            .computed += 1;
    }
    let from_log = log.and_then(|(path, _)| {
        #[cfg(test)]
        {
            COST.lock()
                .unwrap()
                .entry(slot.clone())
                .or_default()
                .log_reads += 1;
        }
        match session.as_ref()?.agent {
            Agent::Codex => {
                codex_last_message(&path).map(|(text, at)| (text, at, Source::CodexLog))
            }
            Agent::Claude => {
                claude_last_text(&path).map(|(text, at)| (text, at, Source::ClaudeTranscript))
            }
            _ => None,
        }
    });
    let words = from_log
        .or_else(|| {
            if saved {
                let snapshot = app.snapshots.lock().unwrap().get(id).cloned()?;
                let screen = snapshot.read_screen(usize::MAX, 0);
                let lines = screen_words(app.run_agent(id), &screen);
                return Some((lines.join("\n"), None, Source::Snapshot));
            }
            let term = term.as_ref()?;
            let screen = term.observed_screen();
            let lines = screen_words(app.run_agent(id), &screen);
            Some((lines.join("\n"), term.last_output_at(), Source::Screen))
        })
        .unwrap_or((String::new(), None, Source::None));
    WORDS
        .lock()
        .unwrap()
        .insert(slot, (key.for_source(words.2), words.clone()));
    Ok(shaped(title, words))
}

fn shaped(title: Option<String>, (text, at_ms, source): Words) -> Glance {
    let text = match source {
        Source::CodexLog | Source::ClaudeTranscript => excerpt(&text),
        _ => screen_excerpt(&text),
    };
    Glance {
        title,
        text,
        at_ms,
        source,
    }
}

fn log_path(home: &Path, agent: Agent, session: &str) -> Option<PathBuf> {
    if !matches!(agent, Agent::Codex | Agent::Claude) {
        return None;
    }
    let key = format!("{}:{}:{session}", home.display(), agent.as_str());
    let mut logs = LOGS.lock().unwrap();
    if let Some((path, searched)) = logs.get(&key)
        && (path.as_ref().is_some_and(|path| path.is_file())
            || (path.is_none() && searched.elapsed() < SEARCH_AGAIN))
    {
        return path.clone();
    }
    let path = match agent {
        Agent::Codex => crate::usage::codex_log(home, session),
        _ => std::fs::read_dir(home.join(".claude/projects"))
            .ok()?
            .flatten()
            .map(|dir| dir.path().join(format!("{session}.jsonl")))
            .find(|path| path.is_file()),
    };
    logs.insert(key, (path.clone(), Instant::now()));
    path
}

/// The last assistant message in a Codex session log, with its time.
pub(crate) fn codex_last_message(path: &Path) -> Option<(String, Option<u64>)> {
    last_record(
        path,
        |line| {
            line.contains("assistant")
                || line.contains("gent_message")
                || line.contains("AgentMessage")
        },
        |value| {
            let payload = &value["payload"];
            let text = match (value["type"].as_str()?, payload["type"].as_str()?) {
                ("response_item", "message") if payload["role"] == "assistant" => {
                    texts(&payload["content"])
                }
                ("event_msg", "agent_message") => payload["message"].as_str()?.to_owned(),
                ("event_msg", "item_completed") if payload["item"]["type"] == "AgentMessage" => {
                    texts(&payload["item"]["content"])
                }
                ("event_msg", "task_complete") => {
                    payload["last_agent_message"].as_str()?.to_owned()
                }
                _ => return None,
            };
            Some(text)
        },
    )
}

/// The last assistant text in a Claude Code transcript, with its time.
/// Thinking, tool calls and sub-agent (sidechain) turns are skipped.
pub(crate) fn claude_last_text(path: &Path) -> Option<(String, Option<u64>)> {
    last_record(
        path,
        |line| {
            line.contains("\"assistant\"")
                && (line.contains("\"text\"") || line.contains("\"content\":\""))
        },
        |value| {
            if value["type"] != "assistant" || value["isSidechain"] == true {
                return None;
            }
            let content = &value["message"]["content"];
            Some(match content.as_str() {
                Some(text) => text.to_owned(),
                None => texts(content),
            })
        },
    )
}

fn texts(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| matches!(part["type"].as_str(), Some("output_text" | "text" | "Text")))
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The newest JSON line that passes `quick` and yields non-empty text.
fn last_record(
    path: &Path,
    quick: impl Fn(&str) -> bool,
    pick: impl Fn(&Value) -> Option<String>,
) -> Option<(String, Option<u64>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut end = file.metadata().ok()?.len();
    let floor = end.saturating_sub(TAIL_LIMIT);
    // The start of the previously read chunk, up to its first newline.
    let mut carry = Vec::new();
    while end > floor {
        let start = end.saturating_sub(CHUNK).max(floor);
        let mut chunk = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut chunk).ok()?;
        chunk.append(&mut carry);
        let first = if start == 0 {
            0
        } else {
            chunk
                .iter()
                .position(|&b| b == b'\n')
                .map_or(chunk.len(), |i| i + 1)
        };
        for line in chunk[first..].rsplit(|&b| b == b'\n') {
            let Ok(line) = std::str::from_utf8(line) else {
                continue;
            };
            if !quick(line) {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(text) = pick(&value).filter(|text| !text.trim().is_empty()) {
                return Some((text, value["timestamp"].as_str().and_then(timestamp)));
            }
        }
        carry = chunk[..first].to_vec();
        end = start;
    }
    None
}

/// Milliseconds since the epoch for a UTC RFC 3339 time such as
/// `2026-11-06T23:24:01.123Z`.
fn timestamp(text: &str) -> Option<u64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.splitn(3, ':');
    let hour = time.next()?.parse::<u64>().ok()?;
    let minute = time.next()?.parse::<u64>().ok()?;
    let seconds = time.next()?;
    let (second, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let second = second.parse::<u64>().ok()?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let millis = format!("{:0<3}", &fraction[..fraction.len().min(3)])
        .parse::<u64>()
        .ok()?;
    // Days from the civil date (Howard Hinnant's algorithm).
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(
        (u64::try_from(days).ok()? * 86_400 + hour * 3_600 + minute * 60 + second) * 1_000 + millis,
    )
}

/// About three sentences of `text` as one line: markdown marks dropped, cut
/// at the last sentence end within the limit, or at a word with an ellipsis.
fn excerpt(text: &str) -> String {
    static LINK: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\[([^\]\n]+)\]\([^)\n]*\)").unwrap());
    let plain = LINK.replace_all(text, "$1");
    let plain = plain
        .lines()
        .map(|line| {
            let line = line.trim();
            let line = match line.trim_start_matches('#') {
                heading if heading.len() < line.len() && heading.starts_with(' ') => {
                    heading.trim_start()
                }
                _ => line,
            };
            line.strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join(" ")
        .replace("**", "")
        .replace('`', "");
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    clip(&plain, TEXT_LIMIT)
}

fn clip(text: &str, limit: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= limit {
        return text.to_owned();
    }
    let sentence_end = (SENTENCE_MIN..limit).rev().find(|&i| {
        matches!(chars[i - 1], '.' | '!' | '?' | '。' | '！' | '？') && chars[i].is_whitespace()
    });
    if let Some(end) = sentence_end {
        return chars[..end].iter().collect();
    }
    let word = (1..limit)
        .rev()
        .find(|&i| chars[i].is_whitespace())
        .unwrap_or(limit - 1);
    let mut short: String = chars[..word].iter().collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    short
}

/// Screen lines keep their own breaks; the earliest go first when over the
/// limit.
fn screen_excerpt(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.len() > 1
        && lines
            .iter()
            .map(|line| line.chars().count() + 1)
            .sum::<usize>()
            > TEXT_LIMIT + 1
    {
        lines.remove(0);
    }
    match lines.as_slice() {
        [line] => clip(line, TEXT_LIMIT),
        _ => lines.join("\n"),
    }
}

/// The last non-empty lines the agent wrote, without its composer box,
/// status footer, spinners, prompts or box drawing.
fn screen_words(agent: Option<Agent>, screen: &crate::terminal_screen::Screen) -> Vec<String> {
    let mut lines = screen.lines.as_slice();
    // Everything from the composer down is input and footer, not output.
    if let Some(composer) = agent
        .and_then(crate::agent_message::MessageAdapter::new)
        .and_then(|adapter| adapter.composer(screen))
    {
        lines = &lines[..composer.start];
    }
    let mut words: Vec<String> = lines.iter().filter_map(|line| words(line)).collect();
    let start = words.len().saturating_sub(SCREEN_LINES);
    words.split_off(start)
}

fn words(line: &str) -> Option<String> {
    let trimmed = line.trim();
    // Box sides: keep what is inside.
    let inner = trimmed
        .strip_prefix(['│', '┃', '║'])
        .map(|rest| rest.strip_suffix(['│', '┃', '║']).unwrap_or(rest).trim())
        .unwrap_or(trimmed);
    if inner.chars().all(|c| c.is_whitespace() || box_drawing(c)) {
        return None;
    }
    let first = inner.chars().next()?;
    // Prompts are the human's words or the composer.
    if matches!(first, '❯' | '›' | '>' | '»' | '❱') {
        return None;
    }
    let lower = inner.to_lowercase();
    if FOOTER.iter().any(|phrase| lower.contains(phrase)) {
        return None;
    }
    // Spinners: a glyph, then a word with an ellipsis ("Thinking…") or a
    // finished timer ("Worked for 3s").
    static TIMER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^\p{L}+ for \d+(\.\d+)?[smh]\b").unwrap());
    let rest = inner.trim_start_matches(spinner).trim_start();
    if rest.len() != inner.len() && (rest.contains('…') || TIMER.is_match(rest)) {
        return None;
    }
    let text = inner
        .trim_start_matches(['⏺', '•', '⎿', '●', '∙'])
        .trim_start();
    (!text.is_empty()).then(|| text.to_owned())
}

const FOOTER: &[&str] = &[
    "esc to interrupt",
    "? for shortcuts",
    "shift+tab",
    "accept edits",
    "bypass permissions",
    "manual mode on",
    "plan mode on",
    "context left",
    "auto-compact",
    "ctrl+b ctrl+b",
    "transcript writes are failing",
    "tip: ",
];

fn box_drawing(c: char) -> bool {
    matches!(u32::from(c), 0x2500..=0x259f)
}

fn spinner(c: char) -> bool {
    matches!(u32::from(c), 0x2800..=0x28ff | 0x2700..=0x27bf | 0x25d0..=0x25d3)
        || "·•∗*+".contains(c)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{app, task};
    use super::*;
    use crate::model::{Session, now_ms};
    use crate::pty::{Spawn, Terminal};
    use crate::terminal_screen::{Cursor, Screen, Size};
    use std::io::Write;
    use std::sync::Arc;

    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "treadle-glance-{}",
                crate::sessions::uuid().unwrap()
            ));
            crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    fn append(path: &Path, lines: &[Value]) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    fn tool_output(bytes: usize) -> Value {
        serde_json::json!({"type":"response_item","payload":{"type":"custom_tool_call_output","output":"x".repeat(bytes)}})
    }

    fn codex_message(text: &str) -> Value {
        serde_json::json!({"timestamp":"2026-11-06T23:01:02.345Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}})
    }

    fn claude_text(text: &str) -> Value {
        serde_json::json!({"type":"assistant","timestamp":"2026-11-06T23:01:02.345Z","message":{"role":"assistant","content":[{"type":"text","text":text}]}})
    }

    #[test]
    fn rfc3339_times_match_the_codex_question_clock() {
        assert_eq!(
            timestamp("2026-11-06T23:01:02.345Z"),
            Some(1_794_006_062_345)
        );
        assert_eq!(
            timestamp("2026-11-01T00:13:43.481123Z"),
            Some(1_793_492_023_481)
        );
        assert_eq!(timestamp("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
        assert_eq!(timestamp("1970-01-01T00:00:00Z"), Some(0));
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-11-06 23:01:02Z",
            "2026-11-06T23:01:02.1x",
            "now",
        ] {
            assert_eq!(timestamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn codex_reader_takes_the_newest_agent_message_from_the_log_tail() {
        let dir = Dir::new();
        let path = dir.0.join("rollout-fixture-session.jsonl");
        append(
            &path,
            &[
                serde_json::json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
                codex_message("Old words."),
                serde_json::json!({"timestamp":"2026-11-06T23:01:02.345Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","content":[{"type":"Text","text":"I'll check the lease expiry."}]}}}),
                // Longer than one read chunk, so the message spans chunks.
                tool_output(300_000),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"assistant, please continue"}]}}),
                serde_json::json!({"type":"event_msg","payload":{"type":"token_count","info":null}}),
            ],
        );
        assert_eq!(
            codex_last_message(&path),
            Some((
                "I'll check the lease expiry.".into(),
                Some(1_794_006_062_345)
            ))
        );
        append(
            &path,
            &[
                serde_json::json!({"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"The lease now expires on time."}}),
            ],
        );
        assert_eq!(
            codex_last_message(&path).unwrap().0,
            "The lease now expires on time."
        );
        append(
            &path,
            &[
                serde_json::json!({"type":"event_msg","payload":{"type":"agent_message","message":"Running the focused tests."}}),
                tool_output(10),
            ],
        );
        assert_eq!(
            codex_last_message(&path).unwrap().0,
            "Running the focused tests."
        );
        append(&path, &[codex_message("Two parts.")]);
        assert_eq!(codex_last_message(&path).unwrap().0, "Two parts.");

        // A message further back than the tail bound is not searched for.
        let far = dir.0.join("rollout-far-session.jsonl");
        append(&far, &[codex_message("Too far back.")]);
        for _ in 0..5 {
            append(&far, &[tool_output(1024 * 1024)]);
        }
        assert_eq!(codex_last_message(&far), None);
        assert_eq!(codex_last_message(&dir.0.join("missing.jsonl")), None);
    }

    #[test]
    fn claude_reader_skips_thinking_tools_users_and_sidechains() {
        let dir = Dir::new();
        let path = dir.0.join("session.jsonl");
        std::fs::write(
            &path,
            include_str!("../../tests/data/session_progress/claude.jsonl"),
        )
        .unwrap();
        assert_eq!(
            claude_last_text(&path),
            None,
            "thinking and a tool call only"
        );
        append(
            &path,
            &[
                claude_text("Now I'll run the focused tests."),
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"echo text"}}]}}),
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"text"}]}}),
                serde_json::json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"Sub-agent words."}]}}),
                serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","content":"assistant \"text\""}]}}),
            ],
        );
        assert_eq!(
            claude_last_text(&path),
            Some((
                "Now I'll run the focused tests.".into(),
                Some(1_794_006_062_345)
            ))
        );
        append(
            &path,
            &[
                serde_json::json!({"type":"assistant","message":{"content":"Plain string content."}}),
            ],
        );
        assert_eq!(claude_last_text(&path).unwrap().0, "Plain string content.");
    }

    #[test]
    fn excerpts_keep_about_three_sentences_and_drop_markdown() {
        assert_eq!(excerpt("Short and done."), "Short and done.");
        let text = "## Summary\n\n**Fixed** the [lease expiry](src/lease.rs:42) bug in `renew`. \
            The renewal now uses the server clock. Tests cover the skew case.\n\n\
            - Added a regression test for clock skew across two hosts and a restart.\n\
            - Ran the focused suite and the full check, which both passed on this branch today.";
        let short = excerpt(text);
        assert!(short.chars().count() <= TEXT_LIMIT, "{short}");
        assert!(
            short.starts_with("Summary Fixed the lease expiry bug in renew. The renewal"),
            "{short}"
        );
        assert!(short.ends_with('.'), "cut at a sentence end: {short}");
        assert!(!short.contains(['*', '`', '[', '#']), "{short}");
        let run_on = "word ".repeat(100);
        let clipped = excerpt(&run_on);
        assert!(clipped.ends_with("word…"), "{clipped}");
        assert!(clipped.chars().count() <= TEXT_LIMIT);
        let cjk = format!("{}。{}", "修".repeat(100), "复".repeat(200));
        assert!(excerpt(&cjk).chars().count() <= TEXT_LIMIT);
        assert_eq!(
            screen_excerpt(&format!("{}\nsecond\nthird", "a".repeat(300))),
            "second\nthird",
            "screen lines drop the earliest first"
        );
    }

    fn screen(text: &str, composer: Option<&str>) -> Screen {
        let lines: Vec<String> = text
            .lines()
            .map(|line| line.trim_end().to_owned())
            .collect();
        let row = composer
            .and_then(|marker| lines.iter().rposition(|line| line.starts_with(marker)))
            .unwrap_or(lines.len().saturating_sub(1)) as u16;
        Screen {
            lines,
            cursor: Cursor { row, col: 2 },
            cursor_suffix_faint: false,
            size: Size {
                rows: 40,
                cols: 100,
            },
            bracketed_paste: true,
            modes: Default::default(),
            images: Vec::new(),
        }
    }

    #[test]
    fn screen_words_drop_the_composer_footer_spinners_prompts_and_boxes() {
        let claude = screen(
            include_str!("../../tests/data/dialog_regions/claude-transcript-busy.txt"),
            Some("❯"),
        );
        assert_eq!(
            screen_words(Some(Agent::Claude), &claude),
            [
                "update available, update now or skip",
                "Waiting 20 seconds · 4s",
                "$ sleep 20 (4s)"
            ]
        );
        let codex = screen(
            "• Explored the lease code.\n\n• Edited src/lease.rs (+4 -1)\n\n\
             • Working (12s • esc to interrupt)\n\n› Ask Codex to do anything\n\n  ? for shortcuts",
            Some("› Ask Codex"),
        );
        assert_eq!(
            screen_words(Some(Agent::Codex), &codex),
            ["Explored the lease code.", "Edited src/lease.rs (+4 -1)"]
        );
        // Without an adapter the composer box and footer still go.
        let generic = screen(
            "Compiling treadle v0.1.0\n   Finished dev profile\n⠋ Building… 3s\n\
             ╭──────────────────────────╮\n│ > type here              │\n╰──────────────────────────╯\n\
             ✻ Worked for 3s · done 1:10 AM\n  ⏵⏵ accept edits on (shift+tab to cycle)",
            None,
        );
        assert_eq!(
            screen_words(None, &generic),
            ["Compiling treadle v0.1.0", "Finished dev profile"]
        );
        assert!(screen_words(None, &screen("╭─╮\n╰─╯\n\n", None)).is_empty());
    }

    fn session_task(id: &str, agent: Agent) -> crate::model::TaskRecord {
        let mut record = task();
        record.id = id.into();
        record.agent = Some(agent);
        record.dispatched_at = Some(1);
        record.run.started_at = Some(1);
        record.run.session = matches!(agent, Agent::Codex | Agent::Claude).then(|| Session {
            agent,
            id: format!("session-{id}"),
        });
        record
    }

    fn busy_terminal(id: &str) -> Arc<Terminal> {
        Terminal::spawn_hosted(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    format!(
                        "i=0; while :; do printf 'busy {id} line %s\\n' \"$i\"; i=$((i+1)); sleep 0.005; done"
                    ),
                ],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap()
    }

    #[tokio::test]
    async fn eight_running_agents_glance_from_the_run_cache_and_state_carries_no_words() {
        let app = app();
        let home = Dir::new();
        let codex_logs = home.0.join(".codex/sessions/2026/11/06");
        let claude_logs = home.0.join(".claude/projects/-fixture");
        crate::fixture_cleanup::create_fixture_dirs(&codex_logs).unwrap();
        crate::fixture_cleanup::create_fixture_dirs(&claude_logs).unwrap();
        for index in 0..30 {
            crate::fixture_cleanup::create_fixture_dirs(
                home.0.join(format!(".claude/projects/-other-{index}")),
            )
            .unwrap();
        }
        let mut words = HashMap::new();
        let mut terms = Vec::new();
        for (index, agent) in [
            Agent::Codex,
            Agent::Claude,
            Agent::Shell,
            Agent::Codex,
            Agent::Claude,
            Agent::Shell,
            Agent::Codex,
            Agent::Claude,
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("t{}", index + 1);
            let record = session_task(&id, agent);
            let said = format!("Latest words of {id}: the lease renews on time.");
            // Busy logs: a few MB, with the newest message behind tool output.
            let filler: Vec<Value> = (0..10).map(|_| tool_output(256 * 1024)).collect();
            match agent {
                Agent::Codex => {
                    let path =
                        codex_logs.join(format!("rollout-2026-11-06T00-00-00-session-{id}.jsonl"));
                    append(&path, &filler);
                    append(
                        &path,
                        &[
                            codex_message(&said),
                            tool_output(200_000),
                            tool_output(150_000),
                        ],
                    );
                    words.insert(id.clone(), (said, Source::CodexLog));
                }
                Agent::Claude => {
                    let path = claude_logs.join(format!("session-{id}.jsonl"));
                    append(&path, &filler);
                    append(&path, &[claude_text(&said), tool_output(200_000)]);
                    words.insert(id.clone(), (said, Source::ClaudeTranscript));
                }
                _ => {
                    words.insert(id.clone(), (format!("busy {id} line"), Source::Screen));
                }
            }
            app.store.lock().unwrap().tasks.push(record);
            let term = busy_terminal(&id);
            app.terms.lock().unwrap().insert(id.clone(), term.clone());
            terms.push(term);
        }
        crate::test_wait::timeout(async {
            while terms.iter().any(|term| term.tail(1).is_empty()) {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let cost = |id: &str| {
            COST.lock()
                .unwrap()
                .get(&(app.dot.clone(), id.to_owned()))
                .copied()
                .unwrap_or_default()
        };
        // Wall-clock time is only recorded; the counters carry pass or fail.
        let mut slowest = Duration::ZERO;
        for round in 0..2 {
            for (id, (said, source)) in &words {
                let started = Instant::now();
                let glance = glance(&app, id, Some(&home.0)).unwrap();
                slowest = slowest.max(started.elapsed());
                let log = *source != Source::Screen;
                let Cost {
                    computed,
                    log_reads,
                } = cost(id);
                if log {
                    // Output keeps arriving, but the log is unchanged: the
                    // second round is the run's cached words, with no recompute
                    // or log read.
                    assert_eq!((computed, log_reads), (1, 1), "{id} round {round}");
                } else {
                    // Screen words follow the output, at most once per call
                    // (only when new output arrived), and never read a file.
                    assert!((1..=round + 1).contains(&computed), "{id} round {round}");
                    assert_eq!(log_reads, 0, "{id} round {round}");
                }
                assert_eq!(glance.source, *source, "{id}");
                assert!(
                    glance.text.contains(said.as_str()),
                    "{id}: {:?}",
                    glance.text
                );
                assert!(glance.at_ms.is_some(), "{id}");
            }
        }
        eprintln!(
            "glance slowest: {:.2} ms (8 running agents)",
            slowest.as_secs_f64() * 1000.0
        );
        let state = serde_json::to_string(&app.state_view()).unwrap();
        for (id, (said, source)) in &words {
            if *source != Source::Screen {
                assert!(
                    !state.contains(said.as_str()),
                    "{id}'s latest words stay out of state"
                );
            }
        }
        assert!(!state.contains("\"glance\""));
        assert!(!state.contains("at_ms"));
        for term in terms {
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn glances_are_cached_until_the_terminal_or_log_changes_and_hibernated_agents_show_their_snapshot()
     {
        let app = app();
        let home = Dir::new();
        let logs = home.0.join(".codex/sessions/2026/11/06");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let log = logs.join("rollout-2026-11-06T00-00-00-session-t1.jsonl");
        append(&log, &[codex_message("First words.")]);
        app.store
            .lock()
            .unwrap()
            .tasks
            .push(session_task("t1", Agent::Codex));
        let term = super::super::test_support::test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        term.fixture_output("\x1b]0;\u{2733} Fix lease expiry\x07".as_bytes());
        let first = glance(&app, "t1", Some(&home.0)).unwrap();
        assert_eq!(first.title.as_deref(), Some("Fix lease expiry"));
        assert_eq!(
            (first.text.as_str(), first.source),
            ("First words.", Source::CodexLog)
        );
        assert_eq!(first.at_ms, Some(1_794_006_062_345));
        // Same terminal, same log size and time: the cached words answer
        // without reading the log again.
        let modified = std::fs::metadata(&log).unwrap().modified().unwrap();
        std::fs::write(&log, format!("{}\n", codex_message("Other words."))).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&log)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(
            glance(&app, "t1", Some(&home.0)).unwrap().text,
            "First words."
        );
        append(&log, &[codex_message("Second words.")]);
        assert_eq!(
            glance(&app, "t1", Some(&home.0)).unwrap().text,
            "Second words."
        );

        // No session record: the screen, cleaned, refreshed by new output.
        app.store.lock().unwrap().tasks[0].run.session = None;
        term.fixture_output(b"\r\nRenewed the lease\r\n");
        let screen = glance(&app, "t1", Some(&home.0)).unwrap();
        assert_eq!(screen.source, Source::Screen);
        assert!(
            screen.text.ends_with("Renewed the lease"),
            "{:?}",
            screen.text
        );
        assert!(screen.at_ms.is_some_and(|at| at <= now_ms()));

        // Hibernated: the saved screen, even though a session log exists.
        let saved = crate::snapshot::Snapshot::new(
            80,
            12,
            "\u{23fa} Saved the lease fix.\r\n\r\n\u{2733} Worked for 2m · done\r\n\u{2500}\u{2500}\u{2500}\r\n\u{276f} \r\n\u{2500}\u{2500}\u{2500}\r\n  ? for shortcuts".as_bytes(),
        );
        app.snapshots.lock().unwrap().insert("t1".into(), saved);
        {
            let mut store = app.store.lock().unwrap();
            let run = &mut store.tasks[0].run;
            run.session = Some(Session {
                agent: Agent::Codex,
                id: "session-t1".into(),
            });
            run.hibernated = true;
        }
        term.kill_and_wait().await;
        app.terms.lock().unwrap().remove("t1");
        let hibernated = glance(&app, "t1", Some(&home.0)).unwrap();
        assert_eq!(hibernated.source, Source::Snapshot);
        assert_eq!(hibernated.text, "Saved the lease fix.");
        assert_eq!(hibernated.title, None);
        assert!(glance(&app, "missing", Some(&home.0)).is_err());
    }
}
