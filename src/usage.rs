//! Token usage of an agent's sessions, read from the agent's own session log.
//! Only the usage counters are read; message content is never kept.

use crate::model::{Agent, Usage};
use serde_json::Value;
use std::collections::HashSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// Usage summed over `sessions` (the current one and any earlier ones), or None
/// when the agent keeps no log treadle can read.
pub fn usage(agent: Agent, sessions: &[String]) -> Option<Usage> {
    let home = dirs::home_dir()?;
    let mut total: Option<Usage> = None;
    for id in sessions {
        let found = match agent {
            Agent::Claude => claude_log(&home, id).and_then(|p| claude(&p)),
            Agent::Codex => codex_log(&home, id).and_then(|p| codex(&p)),
            _ => None,
        };
        if let Some(found) = found {
            total.get_or_insert_with(Usage::default).merge(&found);
        }
    }
    total
}

fn claude_log(home: &Path, id: &str) -> Option<PathBuf> {
    let name = format!("{id}.jsonl");
    std::fs::read_dir(home.join(".claude/projects"))
        .ok()?
        .flatten()
        .map(|dir| dir.path().join(&name))
        .find(|p| p.is_file())
}

pub(crate) fn codex_log(home: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    find_file(&home.join(".codex/sessions"), &suffix, 4)
}

fn find_file(dir: &Path, suffix: &str, depth: usize) -> Option<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
    // Newest dates first: sessions treadle started are recent.
    entries.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    for entry in entries {
        let path = entry.path();
        if path.is_dir() && depth > 0 {
            if let Some(found) = find_file(&path, suffix, depth - 1) {
                return Some(found);
            }
        } else if path.to_string_lossy().ends_with(suffix) {
            return Some(path);
        }
    }
    None
}

fn lines(path: &Path) -> impl Iterator<Item = Value> {
    std::fs::File::open(path)
        .ok()
        .into_iter()
        .flat_map(|f| std::io::BufReader::new(f).lines())
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str(&l).ok())
}

/// Claude writes one line per content block, each repeating its message's usage.
fn claude(path: &Path) -> Option<Usage> {
    let mut seen = HashSet::new();
    let mut usage = Usage::default();
    for line in lines(path) {
        if line["type"] != "assistant" {
            continue;
        }
        let message = &line["message"];
        let Some(id) = message["id"].as_str() else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            continue;
        }
        let u = &message["usage"];
        usage.input += u["input_tokens"].as_u64().unwrap_or(0);
        usage.cache_write += u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
        usage.cache_read += u["cache_read_input_tokens"].as_u64().unwrap_or(0);
        usage.output += u["output_tokens"].as_u64().unwrap_or(0);
        usage.turns += 1;
        if let Some(model) = message["model"].as_str() {
            usage.model = Some(model.to_string());
        }
    }
    (usage.turns > 0).then_some(usage)
}

/// Codex logs running totals; the last one is the session's.
fn codex(path: &Path) -> Option<Usage> {
    let mut usage: Option<Usage> = None;
    let mut model = None;
    let mut turns = 0;
    for line in lines(path) {
        let payload = &line["payload"];
        match (line["type"].as_str(), payload["type"].as_str()) {
            (Some("turn_context"), _) => {
                turns += 1;
                if let Some(m) = payload["model"].as_str() {
                    model = Some(m.to_string());
                }
            }
            (Some("event_msg"), Some("token_count")) => {
                let t = &payload["info"]["total_token_usage"];
                if t.is_object() {
                    let cached = t["cached_input_tokens"].as_u64().unwrap_or(0);
                    usage = Some(Usage {
                        // Codex counts cached tokens inside input_tokens.
                        input: t["input_tokens"]
                            .as_u64()
                            .unwrap_or(0)
                            .saturating_sub(cached),
                        cache_read: cached,
                        cache_write: t["cache_write_input_tokens"].as_u64().unwrap_or(0),
                        output: t["output_tokens"].as_u64().unwrap_or(0),
                        turns: 0,
                        model: None,
                    });
                }
            }
            _ => {}
        }
    }
    let mut usage = usage?;
    usage.turns = turns;
    usage.model = model;
    Some(usage)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Log(PathBuf);

    impl Log {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn write(lines: &[&str]) -> Log {
        let path = std::env::temp_dir().join(format!(
            "treadle-usage-{}.jsonl",
            crate::sessions::uuid().unwrap()
        ));
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        Log(path)
    }

    #[test]
    fn claude_counts_each_message_once() {
        let f = write(&[
            r#"{"type":"user","message":{"content":"hi"}}"#,
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","usage":{"input_tokens":10,"cache_creation_input_tokens":100,"cache_read_input_tokens":0,"output_tokens":5}}}"#,
            r#"{"type":"assistant","message":{"id":"m1","model":"claude-x","usage":{"input_tokens":10,"cache_creation_input_tokens":100,"cache_read_input_tokens":0,"output_tokens":5}}}"#,
            r#"{"type":"assistant","message":{"id":"m2","model":"claude-x","usage":{"input_tokens":2,"cache_creation_input_tokens":0,"cache_read_input_tokens":100,"output_tokens":7}}}"#,
        ]);
        let u = claude(f.path()).unwrap();
        assert_eq!(
            (u.input, u.cache_write, u.cache_read, u.output, u.turns),
            (12, 100, 100, 12, 2)
        );
        assert_eq!(u.model.as_deref(), Some("claude-x"));
    }

    #[test]
    fn codex_takes_the_last_running_total() {
        let f = write(&[
            r#"{"type":"turn_context","payload":{"model":"gpt-x"}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":10}}}}"#,
            r#"{"type":"turn_context","payload":{"model":"gpt-x"}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count","info":null}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":300,"cached_input_tokens":200,"output_tokens":40}}}}"#,
        ]);
        let u = codex(f.path()).unwrap();
        assert_eq!(
            (u.input, u.cache_read, u.output, u.turns),
            (100, 200, 40, 2)
        );
    }
}
