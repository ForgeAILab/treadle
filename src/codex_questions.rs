//! Session-log activity and unanswered async questions from Codex's session record.
use crate::agent_message::CodexQuestion;
use crate::model::Agent;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// Bound catch-up work on a large log; publish questions only when caught up.
const READ_LIMIT: u64 = 256 * 1024;

pub(crate) struct Cache {
    home: Option<PathBuf>,
    sessions: HashMap<String, Entry>,
    claude_sessions: HashMap<String, Entry>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            home: dirs::home_dir(),
            sessions: HashMap::new(),
            claude_sessions: HashMap::new(),
        }
    }
}

#[derive(Default)]
struct Entry {
    path: Option<PathBuf>,
    searched: Option<Instant>,
    log: Log,
    last_progress_at: Option<u64>,
    /// A Claude transcript's closing question, read once per change.
    closing: Option<Option<String>>,
    /// Whether a Claude transcript has background work still due to report,
    /// for the process started at the given time, read once per change.
    background: Option<(Option<u64>, bool)>,
}

impl Cache {
    pub(crate) fn queued_question(
        &self,
        session: &str,
        count: usize,
    ) -> Option<(&CodexQuestion, Value)> {
        let log = &self.sessions.get(session)?.log;
        if !log.caught_up || log.state.ended || log.state.queued.len() != count {
            return None;
        }
        let question = log.state.queued.first()?;
        Some((
            &question.question,
            serde_json::json!([question.id, question.at]),
        ))
    }

    pub(crate) fn poll(&mut self, agent: Agent, session: &str, now: u64) -> Option<u64> {
        let home = self.home.as_ref()?;
        let sessions = match agent {
            Agent::Codex => &mut self.sessions,
            Agent::Claude => &mut self.claude_sessions,
            _ => return None,
        };
        let entry = sessions.entry(session.into()).or_default();
        if entry.path.is_none()
            && entry
                .searched
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            entry.searched = Some(Instant::now());
            entry.path = match agent {
                Agent::Codex => crate::usage::codex_log(home, session),
                // Match usage::claude_log without reading transcript contents.
                Agent::Claude => std::fs::read_dir(home.join(".claude/projects"))
                    .ok()?
                    .flatten()
                    .map(|dir| dir.path().join(format!("{session}.jsonl")))
                    .find(|path| path.is_file()),
                _ => None,
            };
        }
        let path = entry.path.as_ref()?;
        let grew = if agent == Agent::Codex {
            entry.log.read(path).ok()?
        } else {
            let metadata = std::fs::metadata(path);
            if metadata.is_err() {
                entry.closing = None;
                entry.background = None;
            }
            entry.log.observe(&metadata.ok()?)
        };
        if grew {
            entry.last_progress_at = Some(now);
            entry.closing = None;
            entry.background = None;
        }
        entry.last_progress_at
    }

    /// The closing question of a polled Claude session's last turn; `read`
    /// derives it from the transcript again only after the transcript changes.
    pub(crate) fn claude_question(
        &mut self,
        session: &str,
        read: impl FnOnce(&Path) -> Option<String>,
    ) -> Option<String> {
        let entry = self.claude_sessions.get_mut(session)?;
        let path = entry.path.as_ref()?;
        entry.closing.get_or_insert_with(|| read(path)).clone()
    }

    /// When a polled session's record last grew, as observed by `poll`.
    pub(crate) fn last_progress(&self, agent: Agent, session: &str) -> Option<u64> {
        match agent {
            Agent::Codex => &self.sessions,
            Agent::Claude => &self.claude_sessions,
            _ => return None,
        }
        .get(session)?
        .last_progress_at
    }

    /// Moves a polled session's last observed record growth back by `ms`.
    #[cfg(test)]
    pub(crate) fn age(&mut self, agent: Agent, session: &str, ms: u64) {
        let sessions = match agent {
            Agent::Codex => &mut self.sessions,
            _ => &mut self.claude_sessions,
        };
        if let Some(at) = sessions
            .get_mut(session)
            .and_then(|entry| entry.last_progress_at.as_mut())
        {
            *at = at.saturating_sub(ms);
        }
    }

    /// Whether a polled Claude session still waits for background work that
    /// its process, started at `since`, began. The transcript is scanned again
    /// only after it changes or the process restarts.
    pub(crate) fn claude_background(&mut self, session: &str, since: Option<u64>) -> bool {
        let Some(entry) = self.claude_sessions.get_mut(session) else {
            return false;
        };
        let Some(path) = entry.path.as_ref() else {
            return false;
        };
        if let Some((at, pending)) = entry.background
            && at == since
        {
            return pending;
        }
        let pending = background_pending(path, since);
        entry.background = Some((since, pending));
        pending
    }

    /// The async questions a finished Codex turn left without an answer,
    /// including ones the agent worked past.
    pub(crate) fn unanswered(&self, session: &str) -> Option<String> {
        let log = &self.sessions.get(session)?.log;
        if !log.caught_up || !log.state.ended || log.state.queued.is_empty() {
            return None;
        }
        Some(
            log.state
                .queued
                .iter()
                .map(|question| question.question.prompt.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }

    #[cfg(test)]
    fn question(&mut self, session: &str) -> Option<String> {
        let _ = self.poll(Agent::Codex, session, crate::model::now_ms());
        self.cached_question(session)
    }

    pub(crate) fn cached_question(&self, session: &str) -> Option<String> {
        self.sessions
            .get(session)?
            .log
            .question()
            .map(str::to_owned)
    }

    pub(crate) fn cached_question_at(&self, session: &str) -> Option<u64> {
        let log = &self.sessions.get(session)?.log;
        log.question()?;
        log.state.prompt_at
    }

    pub(crate) fn cached_notes(&self, session: &str) -> Vec<String> {
        self.sessions
            .get(session)
            .filter(|entry| entry.log.caught_up)
            .map(|entry| entry.log.state.notes.clone())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn with_home(home: PathBuf) -> Self {
        Self {
            home: Some(home),
            sessions: HashMap::new(),
            claude_sessions: HashMap::new(),
        }
    }
}

#[derive(Default)]
struct Log {
    identity: Option<(u64, u64)>,
    offset: u64,
    length: u64,
    partial: Vec<u8>,
    caught_up: bool,
    state: Turn,
}

impl Log {
    fn observe(&mut self, metadata: &std::fs::Metadata) -> bool {
        let length = metadata.len();
        let identity = (metadata.dev(), metadata.ino());
        if self.identity != Some(identity) || length < self.length {
            *self = Self::default();
            self.identity = Some(identity);
        }
        // Reading another catch-up chunk is not new session output.
        let grew = length > self.length;
        self.length = length;
        grew
    }

    fn read(&mut self, path: &Path) -> std::io::Result<bool> {
        self.caught_up = false;
        let mut file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        let length = metadata.len();
        let grew = self.observe(&metadata);
        file.seek(SeekFrom::Start(self.offset))?;
        let scan_from = self.partial.len();
        let count = file.take(READ_LIMIT).read_to_end(&mut self.partial)?;
        self.offset += count as u64;
        let mut start = 0;
        for (i, byte) in self.partial.iter().enumerate().skip(scan_from) {
            if *byte == b'\n' {
                self.state.line(&self.partial[start..i]);
                start = i + 1;
            }
        }
        self.partial.drain(..start);
        self.caught_up = self.offset == length && self.partial.is_empty();
        Ok(grew)
    }

    fn question(&self) -> Option<&str> {
        (self.caught_up && self.state.ended)
            .then_some(self.state.prompt.as_deref())
            .flatten()
    }
}

#[derive(Default)]
struct Turn {
    id: Option<String>,
    ended: bool,
    prompt: Option<String>,
    prompt_at: Option<u64>,
    last_call: Option<String>,
    continued: Vec<String>,
    notes: Vec<String>,
    queued: Vec<QueuedQuestion>,
}

struct QueuedQuestion {
    id: String,
    question: CodexQuestion,
    at: Option<u64>,
}

impl Turn {
    fn line(&mut self, line: &[u8]) {
        // Most log bytes are tool output, reasoning or token counts.
        let text = String::from_utf8_lossy(line);
        if ![
            "task_started",
            "task_complete",
            "user_message",
            "\"user\"",
            "request_user_input_async",
            "\"async\"",
            "\"function_call\"",
            "\"custom_tool_call\"",
            "\"local_shell_call\"",
        ]
        .iter()
        .any(|needle| text.contains(needle))
        {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let p = &value["payload"];
        match (value["type"].as_str(), p["type"].as_str()) {
            (Some("event_msg"), Some("task_started")) => {
                *self = Self {
                    id: p["turn_id"].as_str().map(str::to_owned),
                    notes: std::mem::take(&mut self.notes),
                    ..Default::default()
                };
            }
            (Some("event_msg"), Some("user_message")) => self.answer(p),
            (Some("response_item"), Some("message")) if p["role"] == "user" => self.answer(p),
            (Some("event_msg"), Some("task_complete")) if self.same_turn(p) => {
                // A duplicate completion cannot revive a closing question.
                if !self.ended
                    && self.prompt.is_none()
                    && let Some(question) = p["last_agent_message"]
                        .as_str()
                        .and_then(crate::question_text::question)
                {
                    self.prompt = Some(question);
                    self.prompt_at = timestamp(&value);
                }
                self.ended = true;
                self.notes.extend(self.continued.drain(..).map(|prompt| {
                    let text = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
                    let mut short: String = text.chars().take(240).collect();
                    if short.len() < text.len() {
                        short.push('…');
                    }
                    format!("Asked earlier: {short} (continued without an answer)")
                }));
            }
            (Some("response_item"), Some("function_call"))
                if p["name"] == "request_user_input_async" =>
            {
                if let Some(args) = p["arguments"]
                    .as_str()
                    .and_then(|args| serde_json::from_str::<Value>(args).ok())
                {
                    self.ask(&args["questions"], p["call_id"].as_str(), timestamp(&value));
                }
            }
            (Some("event_msg"), Some("item_completed"))
                if self.same_turn(p)
                    && p["item"]["type"] == "AgentMessage"
                    && p["item"]["delivery"] == "async" =>
            {
                self.ask(
                    &p["item"]["questions"],
                    p["item"]["id"].as_str(),
                    timestamp(&value),
                );
            }
            (
                Some("response_item"),
                Some("function_call" | "custom_tool_call" | "local_shell_call"),
            ) if !self.ended && self.same_turn(p) && work_call(p) => {
                if let Some(prompt) = self.prompt.take() {
                    self.continued.push(prompt);
                }
            }
            _ => {}
        }
    }

    fn answer(&mut self, payload: &Value) {
        self.prompt = None;
        self.continued.clear();
        let text = payload["content"]
            .as_array()
            .and_then(|parts| parts.iter().find_map(|part| part["text"].as_str()))
            .or_else(|| payload["message"].as_str())
            .unwrap_or_default();
        let replies = text
            .trim()
            .strip_prefix("<send_user_message_question_reply>")
            .and_then(|text| {
                text.trim()
                    .strip_suffix("</send_user_message_question_reply>")
            })
            .and_then(|text| serde_json::from_str::<Vec<Value>>(text).ok());
        if let Some(replies) = replies {
            self.queued.retain(|question| {
                !replies
                    .iter()
                    .any(|reply| reply["questionItemId"].as_str() == Some(question.id.as_str()))
            });
        } else {
            self.queued.clear();
        }
    }

    fn same_turn(&self, payload: &Value) -> bool {
        payload["turn_id"]
            .as_str()
            .is_none_or(|id| self.id.as_deref().is_none_or(|current| id == current))
    }

    fn ask(&mut self, questions: &Value, call: Option<&str>, at: Option<u64>) {
        if call.is_some() && call == self.last_call.as_deref() {
            return;
        }
        let Some(questions) = questions.as_array() else {
            return;
        };
        let prompts: Vec<_> = questions
            .iter()
            .enumerate()
            .filter_map(|(index, question)| {
                let title = question["title"].as_str()?.trim();
                if title.is_empty() {
                    return None;
                }
                let mut prompt = title.to_owned();
                if let Some(options) = question["options"].as_array() {
                    for option in options.iter().filter_map(Value::as_str) {
                        prompt.push_str("\n- ");
                        prompt.push_str(option);
                    }
                }
                let options = question["options"]
                    .as_array()
                    .map(|options| {
                        options
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                self.queued.push(QueuedQuestion {
                    id: serde_json::json!(["request_user_input_async", call, index]).to_string(),
                    question: CodexQuestion {
                        prompt: prompt.clone(),
                        options,
                    },
                    at,
                });
                Some(prompt)
            })
            .collect();
        if !prompts.is_empty() {
            self.prompt = Some(prompts.join("\n\n"));
            self.prompt_at = at;
            self.last_call = call.map(str::to_owned);
        }
    }
}

/// Whether a Claude transcript holds background work (`run_in_background`),
/// launched at or after `since`, that is still due to report. A report names
/// the launch's tool use (`<tool-use-id>`) or its background task
/// (`<task-id>`), whether it arrives as a message or a queued command.
/// `TaskStop` and `KillShell` end a task without a report; a process restart
/// before `since` loses the tasks of the process before it.
fn background_pending(path: &Path, since: Option<u64>) -> bool {
    use std::io::BufRead;
    const LAUNCH: &str = "\"run_in_background\":true";
    const STARTED: &str = "running in background with ID: ";
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut reader = std::io::BufReader::new(file);
    // Launch tool-use ids, with their background task ids once reported.
    let mut pending: HashMap<String, Option<String>> = HashMap::new();
    let mut line = Vec::new();
    while reader
        .read_until(b'\n', &mut line)
        .is_ok_and(|read| read > 0)
    {
        let text = String::from_utf8_lossy(&line);
        let stop = text.contains("\"TaskStop\"") || text.contains("\"KillShell\"");
        if (text.contains(LAUNCH) || stop)
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && value["type"] == "assistant"
            && value["isSidechain"] != true
        {
            let current = since.is_none_or(|since| timestamp(&value).is_some_and(|at| at >= since));
            for part in value["message"]["content"].as_array().into_iter().flatten() {
                if part["type"] != "tool_use" {
                    continue;
                }
                let input = &part["input"];
                if input["run_in_background"] == true
                    && current
                    && let Some(id) = part["id"].as_str()
                {
                    pending.insert(id.to_owned(), None);
                }
                if matches!(part["name"].as_str(), Some("TaskStop" | "KillShell"))
                    && let Some(task) = input["task_id"].as_str().or(input["shell_id"].as_str())
                {
                    pending.retain(|_, launched| launched.as_deref() != Some(task));
                }
            }
        }
        if text.contains(STARTED)
            && !pending.is_empty()
            && let Ok(value) = serde_json::from_str::<Value>(&text)
            && value["type"] == "user"
        {
            for part in value["message"]["content"].as_array().into_iter().flatten() {
                let Some(launched) = part["tool_use_id"]
                    .as_str()
                    .and_then(|id| pending.get_mut(id))
                else {
                    continue;
                };
                let content = part["content"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| texts(&part["content"]));
                *launched = content.split_once(STARTED).map(|(_, rest)| {
                    rest.chars()
                        .take_while(char::is_ascii_alphanumeric)
                        .collect()
                });
            }
        }
        for (tag, launch) in [("<tool-use-id>", true), ("<task-id>", false)] {
            for (at, _) in text.match_indices(tag) {
                let rest = &text[at + tag.len()..];
                let Some(id) = rest.split_once('<').map(|(id, _)| id) else {
                    continue;
                };
                if launch {
                    pending.remove(id);
                } else {
                    pending.retain(|_, launched| launched.as_deref() != Some(id));
                }
            }
        }
        line.clear();
    }
    !pending.is_empty()
}

fn texts(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

// Codex session records use UTC RFC3339 timestamps, with optional fractions.
fn timestamp(value: &Value) -> Option<u64> {
    let text = value["timestamp"].as_str()?;
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let mut time = time.split(':');
    let (hour, minute) = (
        time.next()?.parse::<u64>().ok()?,
        time.next()?.parse::<u64>().ok()?,
    );
    let seconds = time.next()?;
    let (second, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let second = second.parse::<u64>().ok()?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let y = year - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let days = era * 146097 + y * 365 + y / 4 - y / 100 + (153 * m + 2) / 5 + day - 1 - 719468;
    let millis = fraction
        .chars()
        .take(3)
        .chain(std::iter::repeat('0'))
        .take(3)
        .collect::<String>()
        .parse::<u64>()
        .ok()?;
    Some((u64::try_from(days).ok()? * 86400 + hour * 3600 + minute * 60 + second) * 1000 + millis)
}

fn work_call(payload: &Value) -> bool {
    if payload["type"] == "local_shell_call" {
        return true;
    }
    let Some(name) = payload["name"]
        .as_str()
        .and_then(|name| name.rsplit('.').next())
    else {
        return false;
    };
    !name.is_empty()
        && !matches!(
            name,
            "request_user_input" | "request_user_input_async" | "wait" | "sleep" | "wait_agent"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    const TYPED: &str = include_str!("../tests/data/codex_0166_questions/typed.jsonl");
    const SELECTED: &str = include_str!("../tests/data/codex_0166_questions/selected.jsonl");
    const T239: &str = include_str!("../tests/data/codex_0166_questions/t239.jsonl");
    const T276: &str = include_str!("../tests/data/codex_0166_questions/t276.jsonl");
    const END_OF_TURN: &str = include_str!("../tests/data/codex_0166_questions/end_of_turn.jsonl");
    const PROMPT: &str = "Which verification should I run?\n- Run focused tests\n- Run full checks";

    #[test]
    fn queued_question_survives_work_and_duplicate_delivery_until_its_reply() {
        let mut turn = Turn::default();
        for line in include_str!("../tests/data/codex_0166_queued_question/question.jsonl").lines()
        {
            turn.line(line.as_bytes());
        }
        assert!(!turn.ended);
        assert_eq!(turn.queued.len(), 1);
        assert_eq!(
            turn.queued[0].question.options,
            ["Amber (Recommended)", "Blue", "Green"]
        );
        turn.line(br#"{"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{}"}}"#);
        assert!(turn.prompt.is_none());
        assert_eq!(turn.queued.len(), 1);
        let id = turn.queued[0].id.clone();
        let reply = serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":format!("<send_user_message_question_reply>\n{}\n</send_user_message_question_reply>", serde_json::json!([{"questionItemId": id,"answer":"Blue"}]))}]}});
        turn.line(reply.to_string().as_bytes());
        assert!(turn.queued.is_empty());
    }

    #[test]
    fn identical_queued_questions_have_separate_identities_and_replies() {
        let mut turn = Turn::default();
        let questions = serde_json::json!([
            {"title":"Which color?","options":["Amber","Blue"]},
            {"title":"Which color?","options":["Amber","Blue"]}
        ]);
        turn.ask(&questions, Some("call"), Some(1234));
        let first_id = turn.queued[0].id.clone();
        let second_id = turn.queued[1].id.clone();
        assert_ne!(first_id, second_id);
        let reply = serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":format!("<send_user_message_question_reply>\n{}\n</send_user_message_question_reply>", serde_json::json!([{"questionItemId":first_id,"answer":"Blue"}]))}]}});
        turn.line(reply.to_string().as_bytes());
        assert_eq!(turn.queued.len(), 1);
        assert_eq!(turn.queued[0].id, second_id);
    }

    #[test]
    fn question_time_uses_the_original_call_and_not_its_duplicate_delivery() {
        let mut turn = Turn::default();
        for line in TYPED.lines().take(6) {
            turn.line(line.as_bytes());
        }
        assert_eq!(turn.prompt_at, Some(1793492023481));
        assert_eq!(
            timestamp(&serde_json::json!({"timestamp":"1970-01-01T00:00:00Z"})),
            Some(0)
        );
        assert_eq!(
            timestamp(&serde_json::json!({"timestamp":"2026-11-01T00:13:43.481123Z"})),
            turn.prompt_at
        );
        assert_eq!(timestamp(&serde_json::json!({"timestamp":"invalid"})), None);
    }

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "treadle-questions-{}",
                crate::sessions::uuid().unwrap()
            ));
            crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    #[test]
    fn real_turn_waits_only_after_completion_and_clears_on_typed_reply() {
        let mut turn = Turn::default();
        for line in TYPED.lines() {
            turn.line(line.as_bytes());
            if line.contains("task_complete") {
                assert!(turn.ended);
                assert_eq!(turn.prompt.as_deref(), Some(PROMPT));
            } else if !line.contains("task_started") {
                assert!(!turn.ended);
            }
        }
        assert!(turn.prompt.is_none());
    }

    #[test]
    fn selected_option_answers_during_the_turn() {
        let mut turn = Turn::default();
        for line in SELECTED.lines() {
            turn.line(line.as_bytes());
        }
        assert!(turn.ended);
        assert!(turn.prompt.is_none());
    }

    #[test]
    fn t239_replay_preserves_the_question_and_options() {
        let mut turn = Turn::default();
        for line in T239.lines() {
            turn.line(line.as_bytes());
        }
        assert!(turn.ended);
        let prompt = turn.prompt.unwrap();
        assert!(prompt.starts_with("The committed fix passes the functional tests"));
        assert!(prompt.ends_with("\n- Host is quieter now\n- Leave verification pending"));
    }

    #[test]
    fn async_delivery_and_a_closing_plain_question_ask_but_a_summary_does_not() {
        let mut turn = Turn::default();
        for line in TYPED
            .lines()
            .take(6)
            .filter(|line| !line.contains("function_call"))
        {
            turn.line(line.as_bytes());
        }
        assert_eq!(turn.prompt.as_deref(), Some(PROMPT));
        let complete = |message: &str| {
            serde_json::json!({"timestamp":"2026-11-06T23:24:01.123Z","type":"event_msg","payload":{"type":"task_complete","turn_id":"turn","last_agent_message":message}}).to_string()
        };
        let mut turn = Turn::default();
        turn.line(complete("Ran the focused tests.\n\nChoose tests?").as_bytes());
        assert!(turn.ended);
        assert_eq!(turn.prompt.as_deref(), Some("Choose tests?"));
        assert_eq!(turn.prompt_at, Some(1_794_007_441_123));
        turn.line(br#"{"type":"event_msg","payload":{"type":"user_message","message":"Focused"}}"#);
        assert!(turn.prompt.is_none(), "a reply clears it");
        turn.line(complete("Choose tests?").as_bytes());
        assert!(
            turn.prompt.is_none(),
            "a duplicate completion cannot revive it"
        );

        let mut turn = Turn::default();
        turn.line(complete("Fixed `a?.b` parsing. All tests pass.").as_bytes());
        assert!(turn.ended);
        assert!(turn.prompt.is_none());

        let mut done: Value = serde_json::from_str(TYPED.lines().nth(5).unwrap()).unwrap();
        done["payload"]["last_agent_message"] = "Should I push?".into();
        let mut turn = Turn::default();
        for line in TYPED.lines().take(5) {
            turn.line(line.as_bytes());
        }
        turn.line(done.to_string().as_bytes());
        assert_eq!(
            turn.prompt.as_deref(),
            Some(PROMPT),
            "the async question wins"
        );
    }

    #[test]
    fn t276_worked_past_question_becomes_a_note_after_completion() {
        let mut turn = Turn::default();
        for line in T276.lines() {
            turn.line(line.as_bytes());
            if !turn.ended {
                assert!(turn.notes.is_empty());
            }
        }
        assert!(turn.ended);
        assert!(turn.prompt.is_none());
        assert_eq!(
            turn.notes,
            [
                "Asked earlier: When should I apply the antislop skill? - During the work - After the work (continued without an answer)"
            ]
        );

        let delivery = T276.lines().find(|l| l.contains("item_completed")).unwrap();
        turn.line(delivery.as_bytes());
        turn.line(T276.lines().last().unwrap().as_bytes());
        assert!(turn.prompt.is_none(), "duplicate delivery cannot revive it");
        assert_eq!(turn.notes.len(), 1, "duplicate completion cannot repeat it");
        turn.line(br#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"next"}}"#);
        assert_eq!(turn.notes.len(), 1, "completed notes survive later turns");
        assert!(!turn.ended);
        assert!(turn.prompt.is_none());
    }

    #[test]
    fn end_of_turn_question_stays_pending_after_prose_reasoning_and_outputs() {
        let mut turn = Turn::default();
        for line in END_OF_TURN.lines() {
            turn.line(line.as_bytes());
        }
        assert!(turn.ended);
        assert_eq!(turn.prompt.as_deref(), Some(PROMPT));
        assert!(turn.notes.is_empty());
    }

    #[test]
    fn work_calls_include_commands_edits_and_wrappers_but_not_waits_or_input() {
        for (kind, name, continued) in [
            ("function_call", "exec_command", true),
            ("function_call", "functions.exec", true),
            ("custom_tool_call", "apply_patch", true),
            ("local_shell_call", "", true),
            ("function_call", "wait", false),
            ("function_call", "clock.sleep", false),
            ("function_call", "wait_agent", false),
            ("function_call", "request_user_input", false),
            ("function_call", "request_user_input_async", false),
            ("function_call_output", "exec_command", false),
            ("custom_tool_call_output", "apply_patch", false),
        ] {
            let mut turn = Turn::default();
            for line in TYPED.lines().take(5) {
                turn.line(line.as_bytes());
            }
            let call = serde_json::json!({"type":"response_item", "payload":{
                "type":kind, "name":name, "call_id":"work"
            }});
            turn.line(call.to_string().as_bytes());
            turn.line(TYPED.lines().nth(5).unwrap().as_bytes());
            assert_eq!(turn.prompt.is_none(), continued, "{kind} {name}");
            assert_eq!(turn.notes.len(), usize::from(continued), "{kind} {name}");
        }
    }

    #[test]
    fn replies_clear_a_worked_past_question_before_completion() {
        for reply in [
            serde_json::json!({"type":"event_msg", "payload":{"type":"user_message", "message":"During the work"}}),
            serde_json::json!({"type":"response_item", "payload":{"type":"message", "role":"user", "content":[{"type":"input_text", "text":"<send_user_message_question_reply>During the work</send_user_message_question_reply>"}]}}),
        ] {
            let mut turn = Turn::default();
            for line in T276.lines().take(4) {
                turn.line(line.as_bytes());
            }
            turn.line(reply.to_string().as_bytes());
            for line in T276.lines().skip(4) {
                turn.line(line.as_bytes());
            }
            assert!(turn.ended);
            assert!(turn.prompt.is_none());
            assert!(turn.notes.is_empty(), "answered questions are not notes");
        }
    }

    #[test]
    fn only_later_work_in_the_same_active_turn_retires_a_question() {
        let mut turn = Turn::default();
        for line in END_OF_TURN.lines() {
            turn.line(line.as_bytes());
        }
        turn.line(
            br#"{"type":"response_item","payload":{"type":"function_call","name":"exec_command"}}"#,
        );
        assert_eq!(turn.prompt.as_deref(), Some(PROMPT));

        let mut turn = Turn::default();
        for line in TYPED.lines().take(5) {
            turn.line(line.as_bytes());
        }
        turn.line(br#"{"type":"response_item","payload":{"type":"function_call","name":"exec_command","turn_id":"old"}}"#);
        turn.line(TYPED.lines().nth(5).unwrap().as_bytes());
        assert_eq!(turn.prompt.as_deref(), Some(PROMPT));
        assert!(turn.notes.is_empty());

        let mut turn = Turn::default();
        for line in T276.lines().take(4) {
            turn.line(line.as_bytes());
        }
        turn.line(br#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"next"}}"#);
        turn.line(T276.lines().last().unwrap().as_bytes());
        assert!(!turn.ended, "an old completion cannot finalize a new turn");
        assert!(turn.prompt.is_none());
        assert!(
            turn.notes.is_empty(),
            "unfinished turns do not produce notes"
        );
    }

    #[test]
    fn new_question_after_work_remains_pending_and_notes_are_short() {
        let mut turn = Turn::default();
        let title = "界 ".repeat(200);
        turn.ask(&serde_json::json!([{"title": title}]), Some("first"), None);
        turn.line(br#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch"}}"#);
        turn.ask(
            &serde_json::json!([{"title": "Choose the next step?"}]),
            Some("next"),
            None,
        );
        turn.line(br#"{"type":"event_msg","payload":{"type":"task_complete"}}"#);
        assert_eq!(turn.prompt.as_deref(), Some("Choose the next step?"));
        assert_eq!(turn.notes.len(), 1);
        assert_eq!(
            turn.notes[0].chars().count(),
            "Asked earlier: ".len() + 241 + " (continued without an answer)".len()
        );
        assert!(turn.notes[0].ends_with("… (continued without an answer)"));
        assert!(!turn.notes[0].contains('\n'));
    }

    #[test]
    fn notes_replay_incrementally_and_reset_with_replaced_or_truncated_logs() {
        use std::io::Write;
        let dir = Directory::new();
        let logs = dir.0.join(".codex/sessions/2026/11/01");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let path = logs.join("rollout-fixture-session.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        for (i, line) in T276.lines().enumerate() {
            writeln!(file, "{line}").unwrap();
            cache.poll(Agent::Codex, "session", i as u64);
            assert!(cache.cached_question("session").is_none());
            assert_eq!(
                cache.cached_notes("session").len(),
                usize::from(line.contains("task_complete"))
            );
        }
        let notes = cache.cached_notes("session");
        let mut restarted = Cache::with_home(dir.0.clone());
        restarted.poll(Agent::Codex, "session", 100);
        assert_eq!(restarted.cached_notes("session"), notes);
        file.write_all(b"{").unwrap();
        cache.poll(Agent::Codex, "session", 101);
        assert!(
            cache.cached_notes("session").is_empty(),
            "hide incomplete reads"
        );
        file.write_all(b"}\n").unwrap();
        cache.poll(Agent::Codex, "session", 102);
        assert_eq!(cache.cached_notes("session"), notes);
        let replacement = dir.0.join("replacement");
        std::fs::write(&replacement, END_OF_TURN).unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        cache.poll(Agent::Codex, "session", 103);
        assert!(cache.cached_notes("session").is_empty());
        assert_eq!(cache.cached_question("session").as_deref(), Some(PROMPT));
        std::fs::write(&replacement, T276).unwrap();
        std::fs::rename(&replacement, &path).unwrap();
        cache.poll(Agent::Codex, "session", 104);
        assert_eq!(cache.cached_notes("session"), notes);
        std::fs::write(&path, "{}\n").unwrap();
        cache.poll(Agent::Codex, "session", 105);
        assert!(cache.cached_notes("session").is_empty());
    }

    #[test]
    fn appends_partial_lines_truncation_and_restart() {
        use std::io::Write;
        let dir = Directory::new();
        let path = dir.0.join("log.jsonl");
        let question: String = TYPED.lines().take(6).map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, &question).unwrap();
        let mut log = Log::default();
        log.read(&path).unwrap();
        assert_eq!(log.question(), Some(PROMPT));
        let offset = log.offset;
        log.read(&path).unwrap();
        assert_eq!(log.offset, offset);
        let mut restarted = Log::default();
        restarted.read(&path).unwrap();
        assert_eq!(restarted.question(), Some(PROMPT));
        let answer = br#"{"type":"event_msg","payload":{"type":"user_message","message":"yes"}}"#;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(&answer[..20]).unwrap();
        log.read(&path).unwrap();
        assert!(
            log.question().is_none(),
            "no stale question while a reply is partially written"
        );
        file.write_all(&answer[20..]).unwrap();
        file.write_all(b"\n").unwrap();
        log.read(&path).unwrap();
        assert!(log.question().is_none());
        std::fs::write(&path, b"{}\n").unwrap();
        log.read(&path).unwrap();
        assert!(log.question().is_none());
    }

    #[test]
    fn replaced_file_resets_even_at_the_same_or_a_greater_length() {
        let dir = Directory::new();
        let path = dir.0.join("log.jsonl");
        let question: String = TYPED.lines().take(6).map(|l| format!("{l}\n")).collect();
        for extra in [0, 20] {
            std::fs::write(&path, &question).unwrap();
            let mut log = Log::default();
            log.read(&path).unwrap();
            assert_eq!(log.question(), Some(PROMPT));
            let replacement = dir.0.join("replacement.jsonl");
            let mut bytes = vec![b' '; question.len() + extra - 1];
            bytes.push(b'\n');
            std::fs::write(&replacement, bytes).unwrap();
            std::fs::rename(&replacement, &path).unwrap();
            log.read(&path).unwrap();
            assert!(log.question().is_none(), "replacement clears the old state");
            assert_eq!(log.offset, (question.len() + extra) as u64);

            std::fs::write(&replacement, &question).unwrap();
            std::fs::rename(&replacement, &path).unwrap();
            log.read(&path).unwrap();
            assert_eq!(
                log.question(),
                Some(PROMPT),
                "replacement is read from the start"
            );
        }
    }

    #[test]
    fn catch_up_is_bounded_and_never_publishes_an_old_question() {
        let dir = Directory::new();
        let path = dir.0.join("large.jsonl");
        let mut bytes: Vec<u8> = TYPED
            .lines()
            .take(6)
            .flat_map(|l| format!("{l}\n").into_bytes())
            .collect();
        bytes.extend(std::iter::repeat_n(b' ', READ_LIMIT as usize * 2));
        bytes.extend_from_slice(
            b"\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\"}}\n",
        );
        std::fs::write(&path, &bytes).unwrap();
        let mut log = Log::default();
        log.read(&path).unwrap();
        assert_eq!(log.offset, READ_LIMIT);
        assert!(log.question().is_none());
        while log.offset < bytes.len() as u64 {
            log.read(&path).unwrap();
        }
        assert!(log.question().is_none());
    }

    #[test]
    fn codex_rollout_growth_counts_reasoning_calls_and_messages_without_questions() {
        use std::io::Write;
        let dir = Directory::new();
        let logs = dir.0.join(".codex/sessions/2026/11/01");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let path = logs.join("rollout-fixture-session.jsonl");
        let mut file = std::fs::File::create(path).unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        for (i, line) in include_str!("../tests/data/session_progress/codex.jsonl")
            .lines()
            .enumerate()
        {
            let at = 100 + i as u64 * 20_000;
            writeln!(file, "{line}").unwrap();
            assert_eq!(cache.poll(Agent::Codex, "session", at), Some(at));
            assert!(cache.cached_question("session").is_none());
            assert_eq!(cache.poll(Agent::Codex, "session", at + 10_000), Some(at));
        }
    }

    #[test]
    fn growth_is_file_output_not_catch_up_reads_or_complete_json_lines() {
        use std::io::Write;
        let dir = Directory::new();
        let logs = dir.0.join(".codex/sessions/2026/11/01");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let path = logs.join("rollout-fixture-session.jsonl");
        std::fs::write(&path, vec![b' '; READ_LIMIT as usize * 3]).unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        assert_eq!(cache.poll(Agent::Codex, "session", 100), Some(100));
        for at in [200, 300, 400] {
            assert_eq!(cache.poll(Agent::Codex, "session", at), Some(100));
        }
        assert_eq!(cache.sessions["session"].log.offset, READ_LIMIT * 3);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(b"\n{\"type\":\"response_item\"").unwrap();
        assert_eq!(cache.poll(Agent::Codex, "session", 500), Some(500));
        assert_eq!(cache.poll(Agent::Codex, "session", 600), Some(500));
        assert_eq!(cache.poll(Agent::Codex, "missing", 700), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cache.poll(Agent::Codex, "session", 800), None);
        assert!(cache.cached_question("session").is_none());
    }

    #[test]
    fn a_worked_past_question_stays_unanswered_after_its_turn_until_a_reply() {
        use std::io::Write;
        let dir = Directory::new();
        let logs = dir.0.join(".codex/sessions/2026/11/01");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let mut file = std::fs::File::create(logs.join("rollout-fixture-session.jsonl")).unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        for (i, line) in T276.lines().enumerate() {
            writeln!(file, "{line}").unwrap();
            cache.poll(Agent::Codex, "session", i as u64);
            if !line.contains("task_complete") {
                assert_eq!(
                    cache.unanswered("session"),
                    None,
                    "the turn is still running"
                );
            }
        }
        assert_eq!(cache.cached_question("session"), None);
        assert_eq!(
            cache.unanswered("session").as_deref(),
            Some("When should I apply the antislop skill?\n- During the work\n- After the work")
        );
        writeln!(
            file,
            r#"{{"type":"event_msg","payload":{{"type":"user_message","message":"After the work"}}}}"#
        )
        .unwrap();
        cache.poll(Agent::Codex, "session", 100);
        assert_eq!(cache.unanswered("session"), None);
    }

    #[test]
    fn claude_background_work_is_pending_until_reported_stopped_or_restarted() {
        use std::io::Write;
        let dir = Directory::new();
        let logs = dir.0.join(".claude/projects/-fixture-project");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let path = logs.join("session.jsonl");
        // Launches at 2026-11-06T23:24:01Z (1_794_007_441_000 ms).
        let launch = |id: &str, background: bool, sidechain: bool| {
            serde_json::json!({"type":"assistant","isSidechain":sidechain,"timestamp":"2026-11-06T23:24:01.000Z","message":{"content":[
                {"type":"tool_use","id":id,"name":"Bash","input":{"command":"tools/verify_all.sh","run_in_background":background}}
            ]}})
            .to_string()
        };
        let started = |id: &str, task: &str| {
            serde_json::json!({"type":"user","message":{"role":"user","content":[
                {"tool_use_id":id,"type":"tool_result","content":format!("Command running in background with ID: {task}. Output is being written to: /tmp/{task}.output.")}
            ]}})
            .to_string()
        };
        let report = |tag: &str, id: &str| {
            format!(
                "<task-notification>\n<{tag}>{id}</{tag}>\n<status>completed</status>\n</task-notification>"
            )
        };
        let stop = |task: &str| {
            serde_json::json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"toolu_stop","name":"TaskStop","input":{"task_id":task}}
            ]}})
            .to_string()
        };
        let user = |text: String| {
            serde_json::json!({"type":"user","message":{"role":"user","content":text}}).to_string()
        };
        std::fs::write(
            &path,
            [
                launch("toolu_fore", false, false),
                launch("toolu_side", true, true),
                launch("toolu_verify", true, false),
                started("toolu_verify", "bverify"),
                launch("toolu_golden", true, false),
                started("toolu_golden", "bgolden"),
                // A report that arrives while the agent works is a queued command.
                serde_json::json!({"type":"attachment","attachment":{"type":"queued_command","prompt":report("tool-use-id", "toolu_golden")}}).to_string(),
                launch("toolu_capture", true, false),
                started("toolu_capture", "bcapture"),
                stop("bcapture"),
                String::new(),
            ]
            .join("\n"),
        )
        .unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        assert!(!cache.claude_background("session", None), "not polled yet");
        cache.poll(Agent::Claude, "session", 1);
        assert!(
            cache.claude_background("session", None),
            "verify_all has not reported"
        );
        assert!(
            !cache.claude_background("session", Some(1_794_007_442_000)),
            "a restarted process lost its predecessor's tasks"
        );
        assert!(cache.claude_background("session", None));
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "{}", user(report("task-id", "bverify"))).unwrap();
        assert!(
            cache.claude_background("session", None),
            "read again only after a poll sees the change"
        );
        cache.poll(Agent::Claude, "session", 2);
        assert!(!cache.claude_background("session", None));
    }

    #[test]
    fn claude_transcript_growth_uses_metadata_and_separate_session_keys() {
        use std::io::Write;
        let dir = Directory::new();
        let logs = dir.0.join(".claude/projects/-fixture-project");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let path = logs.join("session.jsonl");
        std::fs::write(&path, "").unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        assert_eq!(cache.poll(Agent::Claude, "session", 100), None);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        for (i, line) in include_str!("../tests/data/session_progress/claude.jsonl")
            .lines()
            .enumerate()
        {
            let at = 200 + i as u64 * 20_000;
            writeln!(file, "{line}").unwrap();
            assert_eq!(cache.poll(Agent::Claude, "session", at), Some(at));
            assert_eq!(cache.poll(Agent::Claude, "session", at + 10_000), Some(at));
        }
        assert_eq!(cache.claude_sessions["session"].log.offset, 0);
        assert_eq!(cache.poll(Agent::Codex, "session", 100_000), None);
        assert_eq!(cache.poll(Agent::Shell, "session", 100_000), None);
    }

    #[test]
    fn new_turn_old_completion_and_duplicate_delivery_cannot_revive_a_question() {
        let mut turn = Turn::default();
        for line in SELECTED.lines() {
            turn.line(line.as_bytes());
        }
        let delivery = SELECTED
            .lines()
            .find(|l| l.contains("item_completed"))
            .unwrap();
        turn.line(delivery.as_bytes());
        assert!(turn.prompt.is_none());
        turn.line(br#"{"type":"event_msg","payload":{"type":"task_started","turn_id":"next"}}"#);
        turn.line(SELECTED.lines().last().unwrap().as_bytes());
        assert!(!turn.ended);
    }

    #[test]
    fn cache_keeps_the_discovered_path_and_does_not_reread_old_bytes() {
        let dir = Directory::new();
        let logs = dir.0.join(".codex/sessions/2026/10/31");
        crate::fixture_cleanup::create_fixture_dirs(&logs).unwrap();
        let path = logs.join("rollout-one-session.jsonl");
        let question = TYPED
            .lines()
            .take(6)
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        std::fs::write(&path, &question).unwrap();
        let mut cache = Cache::with_home(dir.0.clone());
        assert_eq!(cache.question("session").as_deref(), Some(PROMPT));
        std::fs::write(logs.join("rollout-two-session.jsonl"), "{}\n").unwrap();
        let searched = cache.sessions["session"].searched;
        assert_eq!(cache.question("session").as_deref(), Some(PROMPT));
        assert_eq!(cache.sessions["session"].path.as_ref(), Some(&path));
        assert_eq!(cache.sessions["session"].searched, searched);
        assert_eq!(cache.sessions["session"].log.offset, question.len() as u64);
        assert!(cache.question("missing").is_none());
        let searched = cache.sessions["missing"].searched;
        assert!(cache.question("missing").is_none());
        assert_eq!(
            cache.sessions["missing"].searched, searched,
            "missing logs are retried with backoff"
        );
    }
}
