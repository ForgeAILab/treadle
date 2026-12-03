//! Adapter keys and visible composer/transcript evidence for message delivery.

use crate::model::Agent;
use crate::terminal_screen::Screen;

pub struct MessageAdapter {
    agent: Agent,
}

pub struct Composer {
    pub start: usize,
    pub text: String,
    pub empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CodexQuestion {
    pub prompt: String,
    pub options: Vec<String>,
}

impl CodexQuestion {
    pub(crate) fn catalog(&self) -> crate::adapters::RemotePrompt {
        crate::adapters::RemotePrompt {
            kind: "reply".into(),
            prompt: self.prompt.clone(),
            options: self
                .options
                .iter()
                .enumerate()
                .map(|(index, label)| crate::adapters::RemoteOption {
                    label: label.clone(),
                    semantic: "select".into(),
                    keys: format!("{}\r", "\x1b[B".repeat(index)),
                })
                .collect(),
        }
    }
}

pub(crate) const CODEX_OPEN_QUESTION: &[u8] = b"\x1b[1;2D";
pub(crate) const CODEX_CLOSE_QUESTION: &[u8] = b"\x1b[1;2C";

impl MessageAdapter {
    pub fn new(agent: Agent) -> Option<Self> {
        (agent != Agent::Shell).then_some(Self { agent })
    }

    pub fn interrupt_before_now(&self) -> bool {
        matches!(self.agent, Agent::Codex | Agent::Claude)
    }

    pub fn submit_key(&self) -> &'static [u8] {
        b"\r"
    }

    pub(crate) fn queued_question_count(&self, screen: &Screen) -> Option<usize> {
        if self.agent != Agent::Codex {
            return None;
        }
        let composer = self.composer(screen)?;
        let lines = &screen.lines[..composer.start];
        let start = lines
            .iter()
            .rposition(|line| line.trim() == "• Queued follow-up inputs")?;
        let footer = &lines[start + 1..];
        if !footer.iter().any(|line| line.trim() == "⇧← to answer") {
            return None;
        }
        footer.iter().find_map(|line| {
            let line = line.trim().strip_prefix('?')?.trim();
            let mut words = line.split_whitespace();
            let count: usize = words.next()?.parse().ok()?;
            (count > 0 && matches!(words.next()?, "question" | "questions")).then_some(count)
        })
    }

    pub(crate) fn question_panel(&self, screen: &Screen) -> Option<(CodexQuestion, usize)> {
        let (question, selected, draft) = self.question_panel_draft(screen)?;
        draft.is_empty().then_some((question, selected))
    }

    pub(crate) fn question_panel_draft(
        &self,
        screen: &Screen,
    ) -> Option<(CodexQuestion, usize, String)> {
        self.parse_question_panel(screen, None)
    }

    pub(crate) fn question_panel_answer_draft(
        &self,
        screen: &Screen,
        expected: &CodexQuestion,
    ) -> Option<(CodexQuestion, usize, String)> {
        self.parse_question_panel(screen, Some(expected))
    }

    fn parse_question_panel(
        &self,
        screen: &Screen,
        expected: Option<&CodexQuestion>,
    ) -> Option<(CodexQuestion, usize, String)> {
        if self.agent != Agent::Codex {
            return None;
        }
        let end = screen
            .lines
            .iter()
            .rposition(|line| !line.trim().is_empty())?;
        if screen.lines[end].trim() != "enter submit   ⌃] skip   ⇧→ main prompt" {
            return None;
        }
        let start = screen.lines[..end]
            .iter()
            .rposition(|line| line.trim() == "• Queued follow-up inputs")?;
        let body = &screen.lines[start + 1..end];
        let rows: Vec<_> = body
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect();
        let first = rows
            .iter()
            .rposition(|line| line.trim_start_matches('›').trim().starts_with("1. "));
        if rows.last() == Some(&"Type your answer")
            || expected.is_some_and(|question| question.options.is_empty())
            || !rows.iter().any(|line| line.starts_with('›'))
        {
            let input_end = body.iter().rposition(|line| !line.trim().is_empty())?;
            // A known prompt locates the input even when the pasted answer has blank lines.
            let known_separator = expected
                .filter(|question| question.options.is_empty())
                .and_then(|question| {
                    body[..input_end]
                        .iter()
                        .enumerate()
                        .find_map(|(index, line)| {
                            (line.trim().is_empty()
                                && canonical(&body[..index].join("\n"))
                                    == canonical(&question.prompt))
                            .then_some(index)
                        })
                });
            let separator = known_separator.or_else(|| {
                body[..input_end]
                    .iter()
                    .rposition(|line| line.trim().is_empty())
            })?;
            let prompt = body[..separator]
                .iter()
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_owned();
            if prompt.is_empty() {
                return None;
            }
            let draft = body[separator + 1..=input_end]
                .iter()
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join("\n");
            let draft = if expected.is_none() && draft == "Type your answer" {
                String::new()
            } else {
                draft
            };
            return Some((
                CodexQuestion {
                    prompt,
                    options: Vec::new(),
                },
                0,
                draft,
            ));
        }
        let first = first?;
        if first == 0 {
            return None;
        }
        let mut options = Vec::new();
        let mut selected = None;
        for row in &rows[first..] {
            let next = format!("{}. ", options.len() + 1);
            if let Some(label) = row.trim_start_matches('›').trim().strip_prefix(&next) {
                if row.starts_with('›') {
                    selected = Some(options.len());
                }
                options.push(label.to_owned());
            } else {
                options.last_mut()?.push_str(&format!(" {row}"));
            }
        }
        let other = options.pop()?;
        let draft = if other == "Other" {
            String::new()
        } else {
            other
        };
        let mut prompt = rows[..first].join(" ");
        for option in &options {
            prompt.push_str(&format!("\n- {option}"));
        }
        Some((CodexQuestion { prompt, options }, selected?, draft))
    }

    pub fn transcript_steers(&self) -> bool {
        matches!(self.agent, Agent::Codex | Agent::Smith | Agent::Claude)
    }

    pub fn transcript_navigation(&self, screen: &Screen) -> bool {
        self.agent == Agent::Codex
            && screen
                .lines
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, line)| !line.trim().is_empty())
                .take(3)
                .any(|(row, line)| {
                    if row <= usize::from(screen.cursor.row) {
                        return false;
                    }
                    let line = line.trim();
                    line == "↑ previous · ↓ next · enter details · esc back"
                        || line == "New activity · ↓ Back to bottom"
                        || line == "New activity · ↓ Back to bottom · esc"
                        || line == "New activity · enter/esc latest"
                        || line == "↓ Back to bottom"
                })
    }

    pub fn composer(&self, screen: &Screen) -> Option<Composer> {
        let cursor = usize::from(screen.cursor.row);
        let (start, prefix, first) = screen
            .lines
            .iter()
            .enumerate()
            .take(cursor.saturating_add(1))
            .rev()
            .find_map(|(row, line)| {
                let trimmed = line.trim_start();
                let marker = trimmed.chars().next()?;
                let known = match self.agent {
                    Agent::Claude => matches!(marker, '❯' | '>'),
                    _ => matches!(marker, '›' | '❯' | '>' | '»' | '❱'),
                };
                if !known {
                    return None;
                }
                let first = trimmed[marker.len_utf8()..].trim_start();
                let prefix = line.chars().count() - first.chars().count();
                Some((row, prefix, first))
            })?;
        let mut end = cursor.min(screen.lines.len().saturating_sub(1));
        // Wrapped draft rows can follow the cursor when it is at the start of the input.
        for line in &screen.lines[end + 1..] {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || line.chars().take_while(|ch| ch.is_whitespace()).count() < prefix
                || trimmed.starts_with(['⏵', '─', '━'])
                || trimmed.starts_with("? for shortcuts")
            {
                break;
            }
            end += 1;
        }
        let mut rows = vec![first.to_string()];
        rows.extend(
            screen.lines[start + 1..=end]
                .iter()
                .map(|line| line.trim().to_owned()),
        );
        let text = rows.join("\n").trim().to_string();
        let placeholder =
            start == end && usize::from(screen.cursor.col) <= prefix && self.empty_hint(&text);
        let suggestion = self.agent == Agent::Claude
            && start == end
            && usize::from(screen.cursor.col) == prefix
            && screen.cursor_suffix_faint;
        Some(Composer {
            start,
            empty: text.is_empty() || placeholder || suggestion,
            text,
        })
    }

    fn empty_hint(&self, text: &str) -> bool {
        match self.agent {
            Agent::Codex => [
                "Explain this codebase",
                "Summarize recent commits",
                "Implement {feature}",
                "Find and fix a bug in @filename",
                "Write tests for @filename",
                "Improve documentation in @filename",
                "Run /review on my current changes",
                "Use /skills to list available skills",
                "Ask Codex to do anything",
                "Check recently modified functions for compatibility",
                "How many files have been modified?",
                "Will this algorithm scale well?",
            ]
            .contains(&text),
            Agent::Claude => {
                text.starts_with("Try \"")
                    || matches!(
                        text,
                        "Try asking about your code"
                            | "Type a message..."
                            | "Ask anything"
                            | "Press up to edit queued messages"
                    )
            }
            Agent::Smith => text == "Ask Smith to do anything",
            _ => false,
        }
    }

    pub fn holds_message(&self, composer: &Composer, text: &str) -> bool {
        if composer.empty {
            return false;
        }
        let lower = composer.text.to_lowercase();
        let draft = canonical(&composer.text);
        let message = canonical(text);
        draft == message
            || (draft.chars().count() >= 64 && message.ends_with(&draft))
            || lower.contains("[pasted content ")
            || lower.contains("[pasted text #")
    }

    pub fn startup_hold(&self, screen: &Screen) -> bool {
        self.agent == Agent::Codex
            && self
                .composer(screen)
                .is_some_and(|composer| !composer.empty)
            && screen
                .lines
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, line)| !line.trim().is_empty())
                .take(3)
                .any(|(row, line)| {
                    row > usize::from(screen.cursor.row)
                        && canonical(line) == "Waitingforstartup·esccancel"
                })
    }

    pub fn pending(&self, screen: &Screen) -> Vec<PendingPreview> {
        let Some(composer) = self.composer(screen) else {
            return Vec::new();
        };
        let lines = &screen.lines[..composer.start];
        let mut pending = Vec::new();
        let mut kind = None;
        let mut current: Option<PendingPreview> = None;
        let mut claude: Option<String> = None;
        for (index, line) in lines.iter().enumerate() {
            let line = line.trim();
            let bare = line.trim_start_matches(['•', ' ']);
            let heading = canonical(bare).to_lowercase();
            if [
                "queuedfollow-up",
                "queuedmessages",
                "queuedturns",
                "messagestobesubmitted",
                "pendingforthisturn",
                "firstfollow-up",
            ]
            .iter()
            .any(|prefix| heading.starts_with(prefix))
            {
                if let Some(item) = current.take() {
                    pending.push(item);
                }
                let end = lines[index..]
                    .iter()
                    .position(|line| line.trim().starts_with('↳'))
                    .map_or((index + 4).min(lines.len()), |offset| index + offset);
                kind = queue_kind(&lines[index..end].join("\n"));
                claude = None;
            } else if let Some(text) = line.strip_prefix('↳') {
                if let Some(item) = current.take() {
                    pending.push(item);
                }
                if let Some(kind) = kind {
                    current = Some(PendingPreview {
                        kind,
                        text: text.trim().into(),
                    });
                }
            } else if self.agent == Agent::Claude && line.starts_with(['❯', '>']) {
                if let Some(item) = current.take() {
                    pending.push(item);
                }
                claude = Some(line.chars().skip(1).collect::<String>().trim().into());
                kind = None;
            } else if canonical(line)
                .to_lowercase()
                .starts_with("ctrl+entertosendnow")
            {
                if let Some(text) = claude.take() {
                    pending.push(PendingPreview {
                        kind: PendingKind::Steer,
                        text,
                    });
                }
            } else if line.starts_with("Working (")
                || line.contains("edit last queued message")
                || line.is_empty()
            {
                if let Some(item) = current.take() {
                    pending.push(item);
                }
                claude = None;
                kind = None;
            } else if let Some(text) = &mut claude {
                text.push('\n');
                text.push_str(line);
            } else if let Some(item) = &mut current {
                item.text.push('\n');
                item.text.push_str(line);
            }
        }
        if let Some(item) = current {
            pending.push(item);
        }
        pending
    }
}

/// Ignore wrapping and the prefixes used on user/queued message rows.
pub fn canonical(text: &str) -> String {
    text.lines()
        .flat_map(|line| {
            let line = line.trim_start();
            let line = line.strip_prefix(['›', '❯', '>', '↳', '│']).unwrap_or(line);
            line.chars().filter(|ch| !ch.is_whitespace())
        })
        .collect()
}

/// Previews may show only the first few wrapped rows of a long message.
pub fn probes(text: &str) -> Vec<String> {
    let chars: Vec<_> = canonical(text).chars().collect();
    let first: String = chars.iter().take(64).collect();
    let last: String = chars.iter().skip(chars.len().saturating_sub(64)).collect();
    if first == last {
        vec![first]
    } else {
        vec![first, last]
    }
}

pub fn occurrences(text: &str, probe: &str) -> usize {
    canonical(text).matches(probe).count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    Steer,
    Queued,
    Held,
}

pub struct PendingPreview {
    pub kind: PendingKind,
    pub text: String,
}

pub fn queue_kind(text: &str) -> Option<PendingKind> {
    if text.contains("⇧← to answer") && !text.contains('↳') {
        return None;
    }
    let text = canonical(text).to_lowercase();
    if text.contains("afternexttoolcall") || text.contains("ctrl+entertosendnow") {
        return Some(PendingKind::Steer);
    }
    [
        "queued follow-up",
        "queued messages",
        "queued turns",
        "pending for this turn",
        "messages to be submitted",
        "first follow-up",
    ]
    .iter()
    .any(|marker| text.contains(&canonical(marker)))
    .then_some(PendingKind::Queued)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal_screen::{Cursor, Size};

    fn captured(text: &str) -> Screen {
        let lines: Vec<_> = text.lines().collect();
        let row = lines
            .iter()
            .rposition(|line| line.starts_with("› Ask Codex"))
            .unwrap_or(lines.len() - 1) as u16;
        screen(&lines, row, 2)
    }

    #[test]
    fn real_queued_question_is_distinct_from_messages_and_other_adapters() {
        let text = include_str!("../tests/data/codex_0166_queued_question/footer.txt");
        let s = captured(text);
        let adapter = MessageAdapter::new(Agent::Codex).unwrap();
        assert_eq!(adapter.queued_question_count(&s), Some(1));
        assert_eq!(queue_kind(text), None);
        assert!(adapter.pending(&s).is_empty());
        assert_eq!(
            adapter.queued_question_count(&captured(&text.replace("1 question", "3 questions"))),
            Some(3)
        );
        for agent in [Agent::Claude, Agent::Smith] {
            assert_eq!(
                MessageAdapter::new(agent)
                    .unwrap()
                    .queued_question_count(&s),
                None
            );
        }
        let quoted = screen(
            &[
                "› A draft quotes",
                "• Queued follow-up inputs",
                "? 1 question",
                "⇧← to answer",
            ],
            3,
            20,
        );
        assert_eq!(adapter.queued_question_count(&quoted), None);
        assert_eq!(
            adapter.queued_question_count(&captured(
                &text.replace("⇧← to answer", "⇧← edit last queued message")
            )),
            None
        );
    }

    #[test]
    fn real_question_panel_has_options_selection_and_safe_return_key() {
        let adapter = MessageAdapter::new(Agent::Codex).unwrap();
        let panel = captured(include_str!(
            "../tests/data/codex_0166_queued_question/panel.txt"
        ));
        let (question, selected) = adapter.question_panel(&panel).unwrap();
        assert_eq!(selected, 0);
        assert_eq!(question.options, ["Amber (Recommended)", "Blue", "Green"]);
        let numbered = captured(
            &include_str!("../tests/data/codex_0166_queued_question/panel.txt").replace(
                "Which fixture color should we use?",
                "1. Which fixture color should we use?",
            ),
        );
        assert!(
            adapter
                .question_panel(&numbered)
                .unwrap()
                .0
                .prompt
                .starts_with("1. Which fixture color")
        );
        assert_eq!(
            question.prompt,
            "Which fixture color should we use?\n- Amber (Recommended)\n- Blue\n- Green"
        );
        assert_eq!(
            adapter
                .question_panel(&captured(include_str!(
                    "../tests/data/codex_0166_queued_question/other.txt"
                )))
                .unwrap()
                .1,
            3
        );
        assert!(
            adapter
                .question_panel(&captured(include_str!(
                    "../tests/data/codex_0166_queued_question/freeform.txt"
                )))
                .is_none()
        );
        let closed = captured(include_str!(
            "../tests/data/codex_0166_queued_question/closed.txt"
        ));
        assert!(adapter.composer(&closed).unwrap().empty);
        assert_eq!(adapter.queued_question_count(&closed), Some(1));
        assert!(adapter.question_panel(&closed).is_none());
        assert_eq!(CODEX_CLOSE_QUESTION, b"\x1b[1;2C");
        assert_eq!(CODEX_OPEN_QUESTION, b"\x1b[1;2D");
    }

    #[test]
    fn real_free_text_question_panel_preserves_prompt_and_draft() {
        let adapter = MessageAdapter::new(Agent::Codex).unwrap();
        let footer = captured(include_str!(
            "../tests/data/codex_0166_free_text_question/footer.txt"
        ));
        assert_eq!(adapter.queued_question_count(&footer), Some(1));
        assert!(adapter.question_panel(&footer).is_none());
        let text = include_str!("../tests/data/codex_0166_free_text_question/panel.txt");
        let panel = captured(text);
        let (question, selected) = adapter.question_panel(&panel).unwrap();
        assert!(question.options.is_empty());
        assert_eq!(selected, 0);
        let record: serde_json::Value = serde_json::from_str(
            include_str!("../tests/data/codex_0166_free_text_question/question.jsonl")
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            canonical(&question.prompt),
            canonical(
                record["payload"]["item"]["questions"][0]["title"]
                    .as_str()
                    .unwrap()
            )
        );
        let draft = captured(include_str!(
            "../tests/data/codex_0166_free_text_question/draft.txt"
        ));
        assert!(adapter.question_panel(&draft).is_none());
        let (typed, selected, draft) = adapter
            .question_panel_answer_draft(&draft, &question)
            .unwrap();
        assert_eq!(typed, question);
        assert_eq!(selected, 0);
        assert_eq!(draft, "Run treadle check after fetching chrono-tz.");
        for answer in [
            "First line\n\nSecond paragraph",
            "Type your answer",
            "1. A numbered answer",
        ] {
            let draft = captured(&text.replace("  Type your answer", answer));
            let (typed, _, draft) = adapter
                .question_panel_answer_draft(&draft, &question)
                .unwrap();
            assert_eq!(typed, question);
            assert_eq!(draft, answer);
        }
        let numbered = captured(&text.replace("  The final check’s", "  1. The final check’s"));
        assert!(
            adapter
                .question_panel(&numbered)
                .unwrap()
                .0
                .prompt
                .starts_with("1. The final")
        );
        assert!(
            adapter
                .question_panel(&captured(&text.replace("enter submit", "unknown submit")))
                .is_none()
        );
        for agent in [Agent::Claude, Agent::Smith] {
            assert!(
                MessageAdapter::new(agent)
                    .unwrap()
                    .question_panel(&panel)
                    .is_none()
            );
        }
        let answered = captured(include_str!(
            "../tests/data/codex_0166_free_text_question/answered.txt"
        ));
        assert!(adapter.composer(&answered).unwrap().empty);
        assert!(adapter.queued_question_count(&answered).is_none());
        assert!(adapter.question_panel(&answered).is_none());
    }

    fn screen(lines: &[&str], row: u16, col: u16) -> Screen {
        Screen {
            lines: lines.iter().map(|line| line.to_string()).collect(),
            cursor: Cursor { row, col },
            cursor_suffix_faint: false,
            size: Size { rows: 24, cols: 80 },
            bracketed_paste: true,
            modes: Default::default(),
            images: Vec::new(),
        }
    }

    #[test]
    fn composer_is_the_cursor_prompt_and_transcript_is_not_a_draft() {
        for (agent, marker) in [
            (Agent::Codex, "›"),
            (Agent::Claude, "❯"),
            (Agent::Smith, "›"),
        ] {
            let adapter = MessageAdapter::new(agent).unwrap();
            let s = screen(
                &[
                    &format!("{marker} earlier message"),
                    "answer",
                    marker,
                    "footer",
                ],
                2,
                2,
            );
            let composer = adapter.composer(&s).unwrap();
            assert!(composer.empty);
            assert_eq!(composer.start, 2);
            let s = screen(&[&format!("{marker} part one"), "  part two"], 1, 10);
            assert!(adapter.holds_message(&adapter.composer(&s).unwrap(), "part one\npart two"));
            let s = screen(
                &[
                    &format!("{marker} part one"),
                    "  part two",
                    "? for shortcuts",
                ],
                0,
                2,
            );
            assert!(adapter.holds_message(&adapter.composer(&s).unwrap(), "part one\npart two"));
        }
    }

    #[test]
    fn codex_navigation_footers_are_distinct_from_drafts_and_quoted_messages() {
        let adapter = MessageAdapter::new(Agent::Codex).unwrap();
        for footer in [
            "↑ previous · ↓ next · enter details · esc back",
            "New activity · ↓ Back to bottom",
            "New activity · ↓ Back to bottom · esc",
            "New activity · enter/esc latest",
        ] {
            let captured = screen(&["› earlier message", "answer", "›", footer], 0, 2);
            assert!(adapter.transcript_navigation(&captured));
            let draft = screen(&[&format!("› {footer}"), "? for shortcuts"], 0, 30);
            assert!(!adapter.transcript_navigation(&draft));
            assert!(!adapter.composer(&draft).unwrap().empty);
            let multiline = screen(&["› A real draft", footer, "? for shortcuts"], 1, 20);
            assert!(!adapter.transcript_navigation(&multiline));
            assert!(!adapter.composer(&multiline).unwrap().empty);
        }
    }

    #[test]
    fn hints_paste_placeholders_and_adapter_keys_are_explicit() {
        let codex = MessageAdapter::new(Agent::Codex).unwrap();
        assert!(
            codex
                .composer(&screen(&["› Explain this codebase"], 0, 2))
                .unwrap()
                .empty
        );
        assert!(
            !codex
                .composer(&screen(&["› Explain this codebase"], 0, 24))
                .unwrap()
                .empty
        );
        let pasted = codex
            .composer(&screen(&["› [Pasted Content 1200 chars]"], 0, 28))
            .unwrap();
        assert!(codex.holds_message(&pasted, "long message"));
        assert_eq!(codex.submit_key(), b"\r");
        assert!(codex.interrupt_before_now());
        let claude = MessageAdapter::new(Agent::Claude).unwrap();
        assert_eq!(claude.submit_key(), b"\r");
        let smith = MessageAdapter::new(Agent::Smith).unwrap();
        assert_eq!(smith.submit_key(), b"\r");
        assert!(!smith.interrupt_before_now());
    }

    #[test]
    fn captured_claude_suggestions_are_empty_and_identical_real_drafts_are_preserved() {
        let adapter = MessageAdapter::new(Agent::Claude).unwrap();
        for (frame, empty) in [
            (
                include_bytes!("../tests/data/claude_21317_suggestion/suggestion.ansi").as_slice(),
                true,
            ),
            (
                include_bytes!("../tests/data/claude_21317_suggestion/draft.ansi").as_slice(),
                false,
            ),
            (
                include_bytes!("../tests/data/claude_21317_suggestion/draft-at-start.ansi")
                    .as_slice(),
                false,
            ),
        ] {
            let mut terminal = crate::terminal_screen::new(48, 120, 0);
            terminal.vt_write(frame);
            let screen = crate::terminal_screen::read(&terminal, usize::MAX, 0);
            let composer = adapter.composer(&screen).unwrap();
            assert_eq!(composer.text, "go ahead and implement it");
            assert_eq!(composer.empty, empty);
            assert_eq!(adapter.holds_message(&composer, &composer.text), !empty);
        }
    }

    #[test]
    fn captured_kickoff_return_is_unsent_until_enter_and_bracketed_paste_submits() {
        let adapter = MessageAdapter::new(Agent::Claude).unwrap();
        for (frame, empty) in [
            (
                include_bytes!("../tests/data/claude_21317_kickoff/unsent.ansi").as_slice(),
                false,
            ),
            (
                include_bytes!("../tests/data/claude_21317_kickoff/submitted.ansi").as_slice(),
                true,
            ),
            (
                include_bytes!("../tests/data/claude_21317_kickoff/bracketed.ansi").as_slice(),
                true,
            ),
        ] {
            let mut terminal = crate::terminal_screen::new(48, 120, 0);
            terminal.vt_write(frame);
            let screen = crate::terminal_screen::read(&terminal, usize::MAX, 0);
            assert!(screen.bracketed_paste);
            let composer = adapter.composer(&screen).unwrap();
            assert_eq!(composer.empty, empty, "{}", composer.text);
            assert_eq!(
                adapter.holds_message(&composer, &crate::agents::review_kickoff("TASK-t537.md")),
                !empty
            );
        }
    }

    #[test]
    fn claude_suggestions_require_faint_text_at_the_prompt_and_do_not_change_other_adapters() {
        for agent in [Agent::Claude, Agent::Codex, Agent::Smith] {
            let adapter = MessageAdapter::new(agent).unwrap();
            for (lines, row, col, faint, empty) in [
                (vec!["❯ continue"], 0, 2, true, agent == Agent::Claude),
                (vec!["❯ continue"], 0, 2, false, false),
                (vec!["❯ continue"], 0, 5, true, false),
                (vec!["❯ continue"], 0, 1, true, false),
                (vec!["❯ typed draft", "  continue"], 1, 2, true, false),
            ] {
                let mut screen = screen(&lines, row, col);
                screen.cursor_suffix_faint = faint;
                assert_eq!(adapter.composer(&screen).unwrap().empty, empty);
            }
        }
    }

    #[test]
    fn recorded_codex_startup_hold_is_a_confirmed_draft_not_mcp_readiness() {
        let adapter = MessageAdapter::new(Agent::Codex).unwrap();
        for capture in [
            include_str!("../tests/data/codex_0166_held/held.json"),
            include_str!("../tests/data/codex_0166_held/tab.json"),
        ] {
            let captured: Screen = serde_json::from_str(capture).unwrap();
            assert!(adapter.startup_hold(&captured));
            assert_eq!(
                adapter.composer(&captured).unwrap().text,
                "Startup delivery probe: reply RECEIVED. Do not run commands or change files."
            );
            assert!(
                !MessageAdapter::new(Agent::Claude)
                    .unwrap()
                    .startup_hold(&captured)
            );
        }
        for capture in [
            include_str!("../tests/data/codex_0166_held/cancelled.json"),
            include_str!("../tests/data/codex_0166_held/after.json"),
        ] {
            let captured: Screen = serde_json::from_str(capture).unwrap();
            assert!(!adapter.startup_hold(&captured));
        }
        let quoted = screen(
            &["› This draft quotes", "Waiting for startup  · esc cancel"],
            1,
            46,
        );
        assert!(!adapter.startup_hold(&quoted));
        let transcript = screen(
            &["Waiting for startup  · esc cancel", "› a draft", "footer"],
            1,
            9,
        );
        assert!(!adapter.startup_hold(&transcript));
        let empty = screen(&["›", "Waiting for startup  · esc cancel"], 0, 2);
        assert!(!adapter.startup_hold(&empty));
    }
}
