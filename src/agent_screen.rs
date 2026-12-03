//! Blocking dialogs in the live bottom pane, excluding the agent's transcript.

use crate::adapters::{Adapter, Registry, ScreenKind};
use crate::model::Agent;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlockedKind {
    Update,
    Trust,
    Approval,
    Selection,
    Prompt,
}

impl std::fmt::Display for BlockedKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Update => "update",
            Self::Trust => "trust",
            Self::Approval => "approval",
            Self::Selection => "selection",
            Self::Prompt => "prompt",
        })
    }
}

#[cfg(test)]
pub fn blocking(agent: Option<Agent>, lines: &[String]) -> Option<BlockedKind> {
    let adapter = agent.and_then(|agent| Registry::default().get(agent).ok());
    blocking_adapter(adapter.as_ref(), lines)
}

pub fn asks_human(adapter: Option<&Adapter>, lines: &[String]) -> bool {
    blocking_adapter(adapter, lines).is_some()
}

fn numbered(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && matches!(line.as_bytes().get(digits), Some(b'.' | b')'))
}

fn selected_number(line: &str) -> bool {
    line.trim_start()
        .strip_prefix(['›', '❯', '>', '●'])
        .is_some_and(|line| numbered(line.trim_start()))
}

fn pane_divider(line: &str) -> bool {
    let line = line
        .trim()
        .trim_start_matches(['╭', '┌'])
        .trim_end_matches(['╮', '┐']);
    // The dashed separators (╌) in Claude's file previews are inside the dialog.
    line.chars().count() >= 3 && line.chars().all(|c| matches!(c, '─' | '━' | '▔'))
}

fn dialog_footer(line: &str) -> bool {
    let line = line.trim().to_lowercase();
    (line.starts_with("enter ") || line.starts_with("press enter ")) && line.contains("esc")
        || line.starts_with("esc to cancel")
        || line.starts_with("tab to ") && line.contains("enter")
        || [
            "enter to confirm",
            "enter continue",
            "press enter to continue",
            "use arrow keys",
            "↑/↓",
            "tab:next option",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

pub(crate) fn dialog_region<'a>(adapter: &Adapter, lines: &'a [String]) -> &'a [String] {
    // Pi boxes its dialogs: a closing rule with only blank rows after it ends the dialog.
    let end = lines
        .iter()
        .rposition(|line| !line.trim().is_empty() && !pane_divider(line))
        .map_or(0, |end| end + 1);
    let lines = &lines[..end];
    // A Codex question's navigation footer also says "esc to interrupt".
    let start = lines.iter().rposition(|line| {
        pane_divider(line)
            || !dialog_footer(line) && adapter.screens.matches(ScreenKind::Busy, line)
    });
    let lines = &lines[start.map_or(0, |start| start + 1)..];
    let selected = lines.iter().rposition(|line| selected_number(line));
    let composer = lines.iter().rposition(|line| {
        let line = line
            .trim_start()
            .trim_start_matches(['│', '┃'])
            .trim_start();
        line.starts_with(['›', '❯', '>']) && !selected_number(line)
    });
    if let Some(composer) = composer
        && selected.is_none_or(|selected| composer > selected)
        && !lines[composer + 1..].iter().any(|line| dialog_footer(line))
    {
        return &[];
    }
    // Codex's unboxed bottom pane is separated from history by blank rows.
    if start.is_none()
        && let Some(selected) = selected
        && let Some(gap) = lines[..selected]
            .windows(2)
            .rposition(|pair| pair.iter().all(|line| line.trim().is_empty()))
    {
        return &lines[gap + 2..];
    }
    lines
}

pub fn blocking_adapter(adapter: Option<&Adapter>, lines: &[String]) -> Option<BlockedKind> {
    let fallback;
    let adapter = match adapter {
        Some(adapter) if adapter.name.is_none() => return None,
        Some(adapter) => adapter,
        None => {
            fallback = Registry::default().get(Agent::Claude).unwrap();
            &fallback
        }
    };
    let lines = dialog_region(adapter, lines);
    let text = lines.join("\n");
    for (screen, kind) in [
        (ScreenKind::Update, BlockedKind::Update),
        (ScreenKind::Trust, BlockedKind::Trust),
        (ScreenKind::Approval, BlockedKind::Approval),
    ] {
        if adapter.screens.matches(screen, &text) {
            return Some(kind);
        }
    }
    let numbered = lines
        .iter()
        .filter(|line| {
            let line = line.trim_start_matches([' ', '›', '❯', '>', '●']);
            numbered(line)
        })
        .count();
    let selected_number = lines.iter().any(|line| selected_number(line));
    if (numbered >= 2 && selected_number) || adapter.screens.matches(ScreenKind::Selection, &text) {
        return Some(BlockedKind::Selection);
    }
    if adapter.screens.matches(ScreenKind::Auth, &text) {
        return Some(BlockedKind::Prompt);
    }
    None
}

/// A dialog's choices in display order, without their numbers.
#[derive(Debug, PartialEq, Eq)]
pub struct Menu {
    pub options: Vec<String>,
    pub selected: usize,
}

impl Menu {
    /// Arrow keys that move the highlight from the selected option to `choice`.
    pub fn arrows(&self, choice: usize) -> Vec<u8> {
        let key: &[u8] = if choice > self.selected {
            b"\x1b[B"
        } else {
            b"\x1b[A"
        };
        key.repeat(choice.abs_diff(self.selected))
    }
}

fn unboxed(line: &str) -> &str {
    line.strip_prefix(['│', '┃'])
        .unwrap_or(line)
        .trim_end()
        .trim_end_matches(['│', '┃'])
        .trim_end()
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

/// The highlighted line's text and the column where that text starts.
fn highlighted(line: &str) -> Option<(usize, &str)> {
    let spaces = indent(line);
    let rest = &line[spaces..];
    let marker = rest
        .chars()
        .next()
        .filter(|c| ['›', '❯', '>', '●', '→'].contains(c))?;
    let rest = &rest[marker.len_utf8()..];
    let gap = indent(rest);
    (gap > 0 && rest.len() > gap).then(|| (spaces + 1 + gap, &rest[gap..]))
}

fn without_number(text: &str) -> &str {
    if numbered(text) {
        text.trim_start_matches(|c: char| c.is_ascii_digit())[1..].trim_start()
    } else {
        text
    }
}

/// Reads the highlighted menu of the bottom dialog. Options start at the
/// highlighted option's text column; less or more indented rows continue the
/// option above them, and rows before the first option are its heading.
pub fn menu(adapter: &Adapter, lines: &[String]) -> Option<Menu> {
    let lines: Vec<_> = dialog_region(adapter, lines)
        .iter()
        .map(|line| unboxed(line))
        .collect();
    let at = lines.iter().rposition(|line| highlighted(line).is_some())?;
    let (column, text) = highlighted(lines[at])?;
    let numbers = numbered(text);
    let edge = |line: &&str| line.trim().is_empty() || pane_divider(line) || dialog_footer(line);
    let first = lines[..at]
        .iter()
        .rposition(edge)
        .map_or(0, |edge| edge + 1);
    let last = lines[at..]
        .iter()
        .position(edge)
        .map_or(lines.len(), |edge| at + edge);
    let mut menu = Menu {
        options: Vec::new(),
        selected: 0,
    };
    for (index, line) in lines.iter().enumerate().take(last).skip(first) {
        let text = if index == at { text } else { line.trim() };
        let option = index == at
            || indent(line) == column
                && numbered(text) == numbers
                && !text.ends_with(['?', ':'])
                && highlighted(line).is_none();
        if option {
            if index == at {
                menu.selected = menu.options.len();
            }
            menu.options.push(without_number(text).to_owned());
        } else if let Some(option) = menu.options.last_mut() {
            option.push(' ');
            option.push_str(text);
        }
    }
    (menu.options.len() >= 2).then_some(menu)
}

/// True for an option that says yes to trusting the folder itself. Options that
/// refuse, quit, go back, open restricted or widen trust to a parent are not.
pub fn affirms_trust(option: &str) -> bool {
    let text = option.to_lowercase();
    let words: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|word| !word.is_empty())
        .collect();
    let refuses = words.iter().any(|word| {
        [
            "no",
            "not",
            "don't",
            "don’t",
            "never",
            "quit",
            "exit",
            "cancel",
            "back",
            "deny",
            "reject",
            "decline",
            "skip",
            "restricted",
            "untrusted",
            "parent",
        ]
        .contains(word)
    });
    !refuses && (matches!(words.first(), Some(&("yes" | "trust"))) || text.contains("i trust"))
}

/// A trust dialog's menu and its first option that affirms trust.
pub fn trust_choice(adapter: &Adapter, lines: &[String]) -> Option<(Menu, usize)> {
    if blocking_adapter(Some(adapter), lines) != Some(BlockedKind::Trust) {
        return None;
    }
    let menu = menu(adapter, lines)?;
    let choice = menu
        .options
        .iter()
        .position(|option| affirms_trust(option))?;
    Some((menu, choice))
}

pub fn agent_name(agent: Option<Agent>) -> String {
    match agent {
        Some(Agent::Codex) => "Codex".to_string(),
        Some(Agent::Claude) => "Claude Code".to_string(),
        Some(Agent::Smith) => "Smith".to_string(),
        Some(agent) => agent.to_string(),
        None => "the agent".to_string(),
    }
}

pub fn refusal(id: &str, agent: Option<Agent>, kind: BlockedKind) -> String {
    let name = agent_name(agent);
    format!("{id} is showing {name}'s {kind} prompt; answer it with --key or use --force")
}

pub fn restart_requested(agent: Agent, lines: &[String]) -> bool {
    let text = lines.join("\n").to_lowercase();
    let markers: &[&str] = match agent {
        Agent::Codex => &[
            "please restart codex",
            "codex has been updated",
            "successfully updated codex",
        ],
        Agent::Claude => &[
            "please restart claude",
            "claude code has been updated",
            "restart claude code to use",
        ],
        _ => &[],
    };
    markers.iter().any(|marker| text.contains(marker))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Deserialize)]
    pub(crate) struct Fixture {
        pub file: String,
        pub agent: Agent,
        pub blocked: Option<BlockedKind>,
        pub busy: bool,
    }

    impl Fixture {
        pub fn lines(&self) -> Vec<String> {
            std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/data/dialog_regions")
                    .join(&self.file),
            )
            .unwrap()
            .lines()
            .map(|line| line.trim_end().to_owned())
            .collect()
        }
    }

    pub(crate) fn fixtures() -> Vec<Fixture> {
        serde_json::from_str(include_str!("../tests/data/dialog_regions/cases.json")).unwrap()
    }

    #[test]
    fn dialog_region_fixtures() {
        for fixture in fixtures() {
            let lines = fixture.lines();
            assert_eq!(
                blocking(Some(fixture.agent), &lines),
                fixture.blocked,
                "{}",
                fixture.file
            );
            if fixture.blocked.is_some() {
                let mut history = vec![
                    "• Earlier output quoted: update available; update now; do you trust this folder; allow once; (y/n)".into(),
                    String::new(),
                    String::new(),
                ];
                history.extend(lines);
                assert_eq!(
                    blocking(Some(fixture.agent), &history),
                    fixture.blocked,
                    "{} below transcript",
                    fixture.file
                );
            }
        }
    }

    pub(crate) fn screen(file: &str) -> Vec<String> {
        let fixture = fixtures().into_iter().find(|fixture| fixture.file == file);
        fixture.unwrap_or_else(|| panic!("{file}")).lines()
    }

    #[test]
    fn trust_fixtures_pick_the_option_that_affirms_trust() {
        let registry = Registry::default();
        let pi_parent = "Trust parent folder (/private/tmp/claude-501/-Volumes-Data-codes-ai-treadle--treadle-worktrees-worktree-trust/dc346060 -c8fd-48af-9b61-ab6ec734e85c/scratchpad)";
        for (file, agent, options, selected, choice, keys) in [
            (
                "claude-trust.txt",
                "claude",
                vec!["No, exit", "Yes, I trust this folder"],
                0,
                1,
                &b"\x1b[B"[..],
            ),
            (
                "codex-trust.txt",
                "codex",
                vec!["Trust and continue", "Quit"],
                0,
                0,
                b"",
            ),
            (
                "codex-trust-local.txt",
                "codex",
                vec!["Trust and continue", "Back to Agent Command Center"],
                0,
                0,
                b"",
            ),
            (
                "pi-trust.txt",
                "pi",
                vec![
                    "Trust",
                    pi_parent,
                    "Trust (this session only)",
                    "Do not trust",
                    "Do not trust (this session only)",
                ],
                0,
                0,
                b"",
            ),
            (
                "smith-trust.txt",
                "smith",
                vec!["Yes, I trust", "No"],
                0,
                0,
                b"",
            ),
        ] {
            let adapter = registry.get(agent.parse().unwrap()).unwrap();
            let lines = screen(file);
            let (menu, picked) = trust_choice(&adapter, &lines).unwrap_or_else(|| panic!("{file}"));
            assert_eq!(menu.options, options, "{file}");
            assert_eq!(menu.selected, selected, "{file}");
            assert_eq!(picked, choice, "{file}");
            assert_eq!(menu.arrows(picked), keys, "{file}");
        }
        let grok = registry.get("grok".parse().unwrap()).unwrap();
        assert_eq!(
            blocking_adapter(Some(&grok), &screen("grok-trust.txt")),
            Some(BlockedKind::Trust)
        );
        assert!(
            trust_choice(&grok, &screen("grok-trust.txt")).is_none(),
            "Grok marks no highlighted option to move from"
        );
    }

    #[test]
    fn moved_highlights_and_unclear_trust_menus() {
        let claude = Registry::default().get(Agent::Claude).unwrap();
        let moved: Vec<_> = screen("claude-trust.txt")
            .into_iter()
            .map(|line| match line.as_str() {
                " ❯ No, exit" => "   No, exit".into(),
                "   Yes, I trust this folder" => " ❯ Yes, I trust this folder".into(),
                _ => line,
            })
            .collect();
        let (menu, choice) = trust_choice(&claude, &moved).unwrap();
        assert_eq!((menu.selected, choice), (1, 1));
        assert!(menu.arrows(choice).is_empty());
        assert_eq!(menu.arrows(0), b"\x1b[A");
        for screen in [
            "Do you trust the files in this folder?\n❯ 1. Open restricted\n  2. Quit\nEnter to confirm · Esc to cancel",
            "Do you trust the files in this folder?\n❯ Continue\n  Exit\nEnter to confirm · Esc to cancel",
            "Do you trust the files in this folder?\nEnter to confirm · Esc to cancel",
            "Allow once\n❯ 1. Yes\n  2. No",
        ] {
            let lines: Vec<_> = screen.lines().map(str::to_owned).collect();
            assert!(trust_choice(&claude, &lines).is_none(), "{screen}");
        }
        for option in [
            "Yes, I trust this folder",
            "Trust and continue",
            "Trust",
            "Yes, continue",
            "Trust (this session only)",
        ] {
            assert!(affirms_trust(option), "{option}");
        }
        for option in [
            "No, exit",
            "Quit",
            "Back to Agent Command Center",
            "Open restricted",
            "Open existing task",
            "Do not trust",
            "Don't trust",
            "Do not trust (this session only)",
            "Trust parent folder (/repo/.treadle/worktrees)",
            "Continue",
            "Yes, and don't ask again",
        ] {
            assert!(!affirms_trust(option), "{option}");
        }
    }

    #[test]
    fn pi_and_configured_adapters_use_their_own_screen_patterns() {
        let registry = Registry::default();
        let pi = registry.get("pi".parse().unwrap()).unwrap();
        assert_eq!(
            blocking_adapter(Some(&pi), &["Trust project folder?".into()]),
            Some(BlockedKind::Trust)
        );
        for line in [
            "── ⠴ Working ─────────────────",
            "Working (escape to interrupt)",
        ] {
            assert!(crate::monitor::busy_with(Some(&pi), &[line.into()]));
        }
        let registry = Registry::from_overrides(&std::collections::BTreeMap::from([("custom".into(), serde_json::json!({
            "command":"tool", "screens":{"trust":["local trust"], "approval":["local approval"], "selection":["local choice"], "auth":["local login"], "update":["local update"], "busy":["local busy"]}
        }))])).unwrap();
        let custom = registry.get("custom".parse().unwrap()).unwrap();
        assert!(crate::monitor::busy_with(
            Some(&custom),
            &["LOCAL BUSY".into()]
        ));
        for (text, kind) in [
            ("local trust", BlockedKind::Trust),
            ("local approval", BlockedKind::Approval),
            ("local choice", BlockedKind::Selection),
            ("local login", BlockedKind::Prompt),
            ("local update", BlockedKind::Update),
        ] {
            assert_eq!(blocking_adapter(Some(&custom), &[text.into()]), Some(kind));
            assert!(asks_human(Some(&custom), &[text.into()]));
        }
        assert_eq!(
            blocking_adapter(
                Some(&custom),
                &["Do you trust the files in this folder?".into()]
            ),
            None
        );
    }

    #[test]
    fn adapters_recognise_blocking_screens_and_ignore_passive_notices() {
        for agent in [Agent::Codex, Agent::Claude, Agent::Smith] {
            for (screen, expected) in [
                (
                    "Update available\n› 1. Update now\n  2. Skip",
                    BlockedKind::Update,
                ),
                ("Do you trust the files in this folder?", BlockedKind::Trust),
                ("Allow this folder?", BlockedKind::Trust),
                ("Allow once\nDeny", BlockedKind::Approval),
                (
                    "› 1. First choice\n  2. Second choice",
                    BlockedKind::Selection,
                ),
                ("Press Enter to continue", BlockedKind::Prompt),
            ] {
                let lines: Vec<_> = screen.lines().map(str::to_owned).collect();
                assert_eq!(
                    blocking(Some(agent), &lines),
                    Some(expected),
                    "{agent:?}: {screen}"
                );
                assert_eq!(blocking(Some(Agent::Shell), &lines), None);
            }
            for screen in [
                "❯",
                "› Explain this code",
                "Update available: run the updater when convenient",
                "Working… (esc to interrupt)",
                "1. First finding\n2. Second finding\n› Ask a follow-up",
            ] {
                let lines: Vec<_> = screen.lines().map(str::to_owned).collect();
                assert_eq!(blocking(Some(agent), &lines), None);
            }
        }
        assert_eq!(
            blocking(
                Some(Agent::Codex),
                &["Would you like to run the following command?".into()]
            ),
            Some(BlockedKind::Approval)
        );
        assert_eq!(
            blocking(
                Some(Agent::Claude),
                &["Do you want to make this edit?".into()]
            ),
            Some(BlockedKind::Approval)
        );
        assert_eq!(
            blocking(Some(Agent::Smith), &["Approval required".into()]),
            Some(BlockedKind::Approval)
        );
    }
}
