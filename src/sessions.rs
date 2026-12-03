//! Session discovery reads metadata only, and never controls a shared agent daemon.

use crate::adapters::{Adapter, Strategy};
#[cfg(test)]
use crate::model::Agent;
use crate::model::Session;
use anyhow::Result;
use std::io::{BufRead, Read};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

#[cfg(test)]
pub fn claude_session() -> Result<Session> {
    Ok(Session {
        agent: Agent::Claude,
        id: uuid()?,
    })
}

pub fn uuid() -> Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

pub async fn candidates(agent: impl Into<Adapter>, cwd: &Path) -> Vec<(String, u64)> {
    let adapter = agent.into();
    match adapter.session.scanner.as_deref() {
        Some("codex") => {
            let env = command_env(&adapter, cwd);
            let home = env
                .iter()
                .find(|(key, _)| key == "CODEX_HOME")
                .map(|(_, value)| std::path::PathBuf::from(value))
                .or_else(|| {
                    env.iter()
                        .find(|(key, _)| key == "HOME")
                        .map(|(_, value)| std::path::PathBuf::from(value).join(".codex"))
                });
            let cwd = cwd.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                if let Some(home) = home {
                    scan(&home.join("sessions"), &cwd, &mut out);
                }
                out.sort_by_key(|s| std::cmp::Reverse(s.1));
                out
            })
            .await
            .unwrap_or_default()
        }
        Some("smith") => {
            let mut cmd = tokio::process::Command::new(&adapter.command);
            cmd.env_clear().envs(command_env(&adapter, cwd));
            cmd.args(["sessions", "list", "--project"])
                .arg(cwd)
                .kill_on_drop(true);
            let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await
            else {
                return Vec::new();
            };
            if !output.status.success() {
                return Vec::new();
            }
            smith_sessions(&String::from_utf8_lossy(&output.stdout))
        }
        _ if adapter.session.strategy == Strategy::Discovered => {
            command_candidates(&adapter, cwd).await
        }
        _ => Vec::new(),
    }
}

fn command_env(adapter: &Adapter, cwd: &Path) -> Vec<(String, String)> {
    let exe = std::env::current_exe().unwrap_or_else(|_| "treadle".into());
    let mut env = crate::agents::session_env(
        adapter,
        "",
        cwd,
        &exe,
        &Default::default(),
        &Default::default(),
    );
    env.retain(|(key, _)| key != "TREADLE_TASK");
    for (_, value) in &mut env {
        *value = crate::adapters::expand(
            std::slice::from_ref(value),
            &[("worktree", &cwd.to_string_lossy())],
        )
        .remove(0);
    }
    env
}

async fn command_candidates(adapter: &Adapter, cwd: &Path) -> Vec<(String, u64)> {
    let args = crate::adapters::expand(
        &adapter.session.command,
        &[("worktree", &cwd.to_string_lossy())],
    );
    let Some((program, args)) = args.split_first() else {
        return Vec::new();
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.env_clear().envs(command_env(adapter, cwd));
    cmd.args(args).current_dir(cwd).kill_on_drop(true);
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let Some(pattern) = adapter
        .session
        .pattern
        .as_ref()
        .and_then(|s| regex::Regex::new(s).ok())
    else {
        return Vec::new();
    };
    pattern
        .captures_iter(&String::from_utf8_lossy(&output.stdout))
        .filter_map(|c| {
            c.get(1)
                .filter(|id| !id.as_str().is_empty())
                .map(|id| (id.as_str().to_string(), 0))
        })
        .collect()
}

pub async fn prepare(adapter: &Adapter, cwd: &Path) -> Result<Option<Session>> {
    let id = match adapter.session.strategy {
        Strategy::Assigned => Some(uuid()?),
        Strategy::Created => {
            let ids = command_candidates(adapter, cwd).await;
            anyhow::ensure!(
                ids.len() == 1,
                "session create command must return exactly one id"
            );
            ids.into_iter().next().map(|s| s.0)
        }
        _ => None,
    };
    Ok(id.map(|id| Session {
        agent: adapter.name.expect("session adapter"),
        id,
    }))
}

fn scan(directory: &Path, cwd: &Path, out: &mut Vec<(String, u64)>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            scan(&path, cwd, out);
            continue;
        }
        if path.extension().is_none_or(|e| e != "jsonl") {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let mut first = String::new();
        if std::io::BufReader::new(file)
            .take(256 * 1024)
            .read_line(&mut first)
            .is_err()
        {
            continue;
        }
        if let Some(id) = codex_metadata(&first, cwd) {
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            out.push((id, modified));
        }
    }
}

fn codex_metadata(line: &str, cwd: &Path) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value["type"] != "session_meta" {
        return None;
    }
    let meta = &value["payload"];
    if meta["thread_source"].as_str().is_some_and(|s| s != "user") {
        return None;
    }
    if meta["source"].is_object()
        || meta["source"]
            .as_str()
            .is_some_and(|s| s != "cli" && s != "vscode")
    {
        return None;
    }
    if meta["source"] == "vscode"
        && meta["originator"]
            .as_str()
            .is_some_and(|s| s != "codex-tui" && s != "codex_cli_rs")
    {
        return None;
    }
    let path = Path::new(meta["cwd"].as_str()?);
    if path != cwd && std::fs::canonicalize(path).ok()? != std::fs::canonicalize(cwd).ok()? {
        return None;
    }
    Some(
        meta["id"]
            .as_str()
            .or_else(|| meta["session_id"].as_str())?
            .to_string(),
    )
}

pub fn new_session(candidates: Vec<(String, u64)>, previous: &[String]) -> Option<String> {
    let mut ids: std::collections::HashSet<_> = candidates
        .into_iter()
        .map(|s| s.0)
        .filter(|id| !previous.contains(id))
        .collect();
    if ids.len() == 1 {
        ids.drain().next()
    } else {
        None
    }
}

fn smith_sessions(text: &str) -> Vec<(String, u64)> {
    let mut sessions: Vec<_> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let id = fields.next()?;
            if !id.starts_with("session-") || id.len() != 44 {
                return None;
            }
            let updated = fields.next()?.trim_end_matches("ms").parse().ok()?;
            Some((id.to_string(), updated))
        })
        .collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s.1));
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn created_and_command_discovered_sessions_use_only_captured_ids() {
        let mut adapter = crate::adapters::Registry::from_overrides(&std::collections::BTreeMap::from([("custom".into(), serde_json::json!({
            "command":"unused", "env":{"SESSION_RESULT":"new-id"},
            "session":{"strategy":"created", "command":["/bin/sh","-c",r#"printf 'session:%s' "$SESSION_RESULT""#], "pattern":"session:([a-z-]+)", "resume":["--resume","{id}"]}
        }))])).unwrap().get("custom".parse().unwrap()).unwrap();
        assert_eq!(
            prepare(&adapter, Path::new("/")).await.unwrap().unwrap().id,
            "new-id"
        );
        adapter.session.strategy = Strategy::Discovered;
        assert_eq!(
            candidates(&adapter, Path::new("/")).await,
            [("new-id".into(), 0)]
        );
        adapter.session.command[2] = "printf 'session:first session:second'".into();
        assert!(new_session(candidates(&adapter, Path::new("/")).await, &[]).is_none());
        adapter.session.strategy = Strategy::Created;
        assert!(prepare(&adapter, Path::new("/")).await.is_err());
    }

    #[test]
    fn metadata_is_scoped_to_the_worktree() {
        let line = r#"{"type":"session_meta","payload":{"id":"uuid","cwd":"/worktree"}}"#;
        assert_eq!(
            codex_metadata(line, Path::new("/worktree")).as_deref(),
            Some("uuid")
        );
        assert!(codex_metadata(line, Path::new("/another")).is_none());
        let subagent = r#"{"type":"session_meta","payload":{"id":"child","cwd":"/worktree","thread_source":"subagent","source":{"subagent":{}}}}"#;
        assert!(codex_metadata(subagent, Path::new("/worktree")).is_none());
        assert_eq!(
            new_session(vec![("old".into(), 1), ("new".into(), 2)], &["old".into()]).as_deref(),
            Some("new")
        );
        assert!(new_session(vec![("one".into(), 1), ("two".into(), 2)], &[]).is_none());
        let list = "session-bc83b064-91d7-4ab3-9e29-29c034e14fce\t1792954630233ms\t3\tmodel\tprivate title\n";
        assert_eq!(
            smith_sessions(list)[0].0,
            "session-bc83b064-91d7-4ab3-9e29-29c034e14fce"
        );
        assert!(smith_sessions("header\tdate").is_empty());
        let first = claude_session().unwrap();
        let second = claude_session().unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(first.id.len(), 36);
        assert_eq!(&first.id[14..15], "4");
    }
}
