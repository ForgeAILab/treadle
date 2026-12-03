//! Native metadata and narrowly scoped model suggestions; no credential discovery.

#[path = "profile_cache.rs"]
pub mod cache;

use crate::config::{Approval, Profile};
use crate::model::Agent;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;

pub fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")))
}

/// Where native profiles are read from. Tests point it at fixtures instead of
/// changing the process environment.
#[derive(Clone)]
pub struct Sources {
    pub smith: OsString,
    pub codex_home: Option<PathBuf>,
    pub smith_home: Option<PathBuf>,
    /// Caps concurrent `smith` processes across every import sharing these sources.
    pub limit: Arc<tokio::sync::Semaphore>,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            smith: "smith".into(),
            codex_home: codex_home(),
            smith_home: dirs::home_dir().map(|h| h.join(".smith")),
            limit: Arc::new(tokio::sync::Semaphore::new(8)),
        }
    }
}

pub async fn smith_value_at(
    key: &str,
    profile: Option<&str>,
    project: Option<&std::path::Path>,
) -> Option<String> {
    tokio::time::timeout(
        Duration::from_secs(5),
        smith_explain(std::ffi::OsStr::new("smith"), key, profile, project),
    )
    .await
    .ok()
    .flatten()
    .map(|explain| explain.value)
}

struct Explained {
    value: String,
    config_path: Option<PathBuf>,
}

/// A `smith` child in its own process group. Dropping it before the child
/// exits kills the whole group, so a cancelled import leaves nothing behind.
struct SmithChild(tokio::process::Child);

impl Drop for SmithChild {
    fn drop(&mut self) {
        // `id()` is None once the child was reaped, so the group id is still ours.
        #[cfg(unix)]
        if let Some(pid) = self.0.id() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

async fn smith_explain(
    smith: &std::ffi::OsStr,
    key: &str,
    profile: Option<&str>,
    project: Option<&Path>,
) -> Option<Explained> {
    let mut cmd = tokio::process::Command::new(smith);
    cmd.args(["config", "explain", key]);
    if let Some(profile) = profile {
        cmd.args(["--profile", profile]);
    }
    if let Some(project) = project {
        cmd.arg("--project").arg(project);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = SmithChild(cmd.spawn().ok()?);
    let mut stdout = child.0.stdout.take()?;
    let mut bytes = Vec::new();
    let (read, status) = tokio::join!(stdout.read_to_end(&mut bytes), child.0.wait());
    if read.is_err() || !status.ok()?.success() {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    Some(Explained {
        value: explain_value(&text, key)?,
        config_path: explain_config_path(&text),
    })
}

fn explain_config_path(text: &str) -> Option<PathBuf> {
    let path = text.lines().find_map(|line| {
        line.strip_prefix("source: `")?
            .split_once('`')
            .map(|(path, _)| path)
    })?;
    // Only config provenance is retained; auth/account files are never inspected.
    if Path::new(path).extension()?.to_str()? != "toml" || path.chars().any(char::is_control) {
        return None;
    }
    Some(PathBuf::from(path))
}

fn display_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(relative) = path.strip_prefix(home)
    {
        return format!("~/{}", relative.display());
    }
    path.to_string_lossy().into_owned()
}

#[derive(Clone, Default)]
pub struct Imported {
    pub profiles: BTreeMap<String, Profile>,
    pub config_paths: BTreeMap<String, String>,
    /// Every config file the import read values from, for change detection.
    pub config_files: BTreeSet<PathBuf>,
}

pub fn fixture() -> Imported {
    Imported {
        profiles: BTreeMap::from([(
            "codex:fixture".into(),
            Profile {
                approve_plan: Default::default(),
                review: None,
                computer_use: false,
                agent: Agent::Codex,
                model: Some("native-model".into()),
                args: vec!["-p".into(), "fixture".into()],
                approval: Approval::Ask,
                about: "Sample native Codex profile".into(),
            },
        )]),
        config_paths: BTreeMap::from([(
            "codex:fixture".into(),
            "~/.codex/fixture.config.toml".into(),
        )]),
        config_files: BTreeSet::new(),
    }
}

pub fn explain_value(text: &str, key: &str) -> Option<String> {
    Some(
        text.strip_prefix(&format!("{key} = "))?
            .split("\nsource:")
            .next()?
            .trim()
            .to_string(),
    )
}

/// Codex profile files in `home`, named `<profile>.config.toml`.
pub fn codex_profile_files(home: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(home) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_file() || kind.is_symlink())
        })
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let name = name.strip_suffix(".config.toml")?;
            (!name.is_empty()).then(|| (name.to_string(), entry.path()))
        })
        .collect()
}

async fn explain_in(
    sources: &Sources,
    key: &str,
    profile: Option<&str>,
    project: &Path,
) -> Option<Explained> {
    let _permit = sources.limit.acquire().await.ok()?;
    smith_explain(&sources.smith, key, profile, Some(project)).await
}

/// Reads Codex profile files and asks `smith` for its profiles. The `smith`
/// calls run concurrently, capped by `sources.limit`; the caller bounds the
/// whole import, and dropping it kills any `smith` still running.
pub(crate) async fn import(project: &Path, sources: &Sources) -> Imported {
    let mut imported = Imported::default();
    if let Some(home) = &sources.codex_home {
        for (name, path) in codex_profile_files(home) {
            imported
                .config_paths
                .insert(format!("codex:{name}"), display_path(&path));
            imported.profiles.insert(
                format!("codex:{name}"),
                Profile {
                    approve_plan: Default::default(),
                    review: None,
                    computer_use: false,
                    agent: Agent::Codex,
                    model: models_in_file(&path, false).into_iter().next(),
                    args: vec!["-p".into(), name.clone()],
                    approval: Approval::Ask,
                    about: format!("Codex native profile {name}"),
                },
            );
            imported.config_files.insert(path);
        }
    }
    let (order, selected) = tokio::join!(
        explain_in(sources, "profile_order", None, project),
        explain_in(sources, "profile", None, project),
    );
    let mut names: Vec<String> = order
        .as_ref()
        .map(|e| e.value.as_str())
        .unwrap_or_default()
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    if let Some(selected) = &selected {
        names.push(selected.value.clone());
    }
    names.sort();
    names.dedup();
    let details = futures_util::future::join_all(names.iter().map(|name| async move {
        tokio::join!(
            explain_in(sources, "description", Some(name), project),
            explain_in(sources, "posture", Some(name), project),
            explain_in(sources, "model", Some(name), project),
        )
    }))
    .await;
    let mut files: Vec<PathBuf> = [&order, &selected]
        .into_iter()
        .flatten()
        .filter_map(|e| e.config_path.clone())
        .collect();
    for (name, (description, posture, model)) in names.into_iter().zip(details) {
        files.extend(
            [&description, &posture, &model]
                .into_iter()
                .flatten()
                .filter_map(|e| e.config_path.clone()),
        );
        let config_path = description
            .as_ref()
            .and_then(|e| e.config_path.clone())
            .or_else(|| model.as_ref().and_then(|e| e.config_path.clone()))
            .or_else(|| order.as_ref().and_then(|e| e.config_path.clone()))
            .or_else(|| selected.as_ref().and_then(|e| e.config_path.clone()));
        if let Some(path) = config_path {
            imported
                .config_paths
                .insert(format!("smith:{name}"), display_path(&path));
        }
        let posture = posture.map(|e| e.value).unwrap_or_default();
        let model = model.map(|e| e.value).unwrap_or_default();
        let description = description.map(|e| e.value).unwrap_or_default();
        imported.profiles.insert(
            format!("smith:{name}"),
            Profile {
                approve_plan: Default::default(),
                review: None,
                computer_use: false,
                agent: Agent::Smith,
                model: crate::config::valid_model(&model).then_some(model.clone()),
                args: vec!["--profile".into(), name],
                approval: Approval::Ask,
                about: format!("{description} ({posture}; {model})"),
            },
        );
    }
    imported.config_files.extend(files);
    imported
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Models {
    pub claude: Vec<String>,
    pub codex: Vec<String>,
    pub smith: Vec<String>,
}

impl Default for Models {
    fn default() -> Self {
        Self {
            claude: [
                "claude-opus-5-5",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-fable-5-1",
                "opus",
                "sonnet",
                "haiku",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            codex: vec!["gpt-6.1-sol".into(), "gpt-6-astra".into()],
            smith: Vec::new(),
        }
    }
}

pub fn model_suggestions(native: &BTreeMap<String, Profile>) -> Models {
    let mut models = Models::default();
    if let Some(home) = codex_home() {
        models
            .codex
            .extend(models_in_file(&home.join("config.toml"), true));
        if let Ok(entries) = std::fs::read_dir(home) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".config.toml")
                {
                    models.codex.extend(models_in_file(&entry.path(), true));
                }
            }
        }
    }
    models.smith.extend(
        native
            .values()
            .filter(|p| p.agent == Agent::Smith)
            .filter_map(|p| p.model.clone()),
    );
    models.codex.sort();
    models.codex.dedup();
    models.smith.sort();
    models.smith.dedup();
    models
}

fn models_in_file(path: &Path, nested: bool) -> Vec<String> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    model_keys(std::io::BufReader::new(file.take(64 * 1024)), nested)
}

fn model_keys(mut reader: impl BufRead, nested: bool) -> Vec<String> {
    let mut models = Vec::new();
    let mut allowed = true;
    loop {
        let mut byte = [0];
        if reader.read_exact(&mut byte).is_err() {
            break;
        }
        if byte[0].is_ascii_whitespace() {
            continue;
        }
        if byte[0] == b'[' {
            let mut header = vec![b'['];
            if reader.read_until(b'\n', &mut header).is_err() {
                break;
            }
            if !nested {
                break;
            }
            let header = String::from_utf8_lossy(&header);
            allowed = direct_profile_header(&header) || header.starts_with("[models.new_thread]");
            continue;
        }
        // Skip whole non-model declarations and all provider/credential sections.
        // Their values are never collected, parsed, logged, or returned.
        if !allowed || !matches!(byte[0], b'm' | b'\'' | b'"') {
            let _ = reader.skip_until(b'\n');
            continue;
        }
        let mut key = vec![byte[0]];
        while key.len() < 128 && !matches!(key.last(), Some(b'=' | b'\n')) {
            if reader.read_exact(&mut byte).is_err() {
                break;
            }
            key.push(byte[0]);
        }
        if key.last() != Some(&b'=')
            || !matches!(
                String::from_utf8_lossy(&key[..key.len() - 1]).trim(),
                "model" | "\"model\"" | "'model'"
            )
        {
            if key.last() != Some(&b'\n') {
                let _ = reader.skip_until(b'\n');
            }
            continue;
        }
        let mut value = String::new();
        if reader.read_line(&mut value).is_err() {
            break;
        }
        let value = value.trim();
        let parsed = if let Some(literal) = value.strip_prefix('\'') {
            literal
                .split_once('\'')
                .filter(|(_, rest)| rest.trim().is_empty() || rest.trim_start().starts_with('#'))
                .map(|(value, _)| value.to_string())
        } else {
            let mut stream = serde_json::Deserializer::from_str(value).into_iter::<String>();
            stream.next().and_then(Result::ok).filter(|_| {
                let rest = value[stream.byte_offset()..].trim();
                rest.is_empty() || rest.starts_with('#')
            })
        };
        if let Some(model) = parsed.filter(|m| crate::config::valid_model(m)) {
            models.push(model);
        }
    }
    models
}

fn direct_profile_header(header: &str) -> bool {
    let Some(name) = header.strip_prefix("[profiles.") else {
        return false;
    };
    let mut quote = None;
    let mut escaped = false;
    for ch in name.chars() {
        if let Some(q) = quote {
            if q == '"' && ch == '\\' && !escaped {
                escaped = true;
                continue;
            }
            if ch == q && !escaped {
                quote = None;
            }
            escaped = false;
        } else {
            match ch {
                '\'' | '"' => quote = Some(ch),
                '.' => return false,
                ']' => return true,
                _ => {}
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provenance_keeps_only_the_explained_config_path() {
        let output = "model = example\nsource: `/tmp/project/.smith/config.toml` key `profiles.code.model` (selected profile)\n";
        assert_eq!(explain_value(output, "model").as_deref(), Some("example"));
        assert_eq!(
            explain_config_path(output).as_deref(),
            Some(Path::new("/tmp/project/.smith/config.toml"))
        );
        assert!(explain_config_path("model = example\nsource: default").is_none());
        for name in ["auth.json", "accounts.json"] {
            assert!(
                explain_config_path(&format!(
                    "model = example\nsource: `/tmp/.smith/{name}` key `model`"
                ))
                .is_none()
            );
        }
        if let Some(home) = dirs::home_dir() {
            assert_eq!(
                display_path(&home.join(".codex/fast.config.toml")),
                "~/.codex/fast.config.toml"
            );
        }
    }

    #[test]
    fn suggestions_parse_only_allowed_model_keys() {
        let input = b"# model = 'fake'\napi_key = 'not a model'\nmodel = \"gpt-custom\" # selected\n[providers.private]\nmodel = 'never expose this'\n[profiles.custom]\nmodel = 'custom-model'\n";
        assert_eq!(model_keys(&input[..], true), ["gpt-custom", "custom-model"]);
        assert_eq!(model_keys(&input[..], false), ["gpt-custom"]);
        assert_eq!(model_keys(&b"'model' = 'other'\n"[..], true), ["other"]);
        assert!(model_keys(&b"model = 'has whitespace'\n"[..], true).is_empty());
        assert!(model_keys(&b"[providers.private]\nmodel = 'secret'\n"[..], true).is_empty());
        assert!(
            model_keys(
                &b"[profiles.dev.providers.private]\nmodel = 'sk-not-a-model'\n"[..],
                true
            )
            .is_empty()
        );
        assert_eq!(
            model_keys(
                &b"[profiles.\"dev.name\"]\nmodel = 'quoted-profile-model'\n"[..],
                true
            ),
            ["quoted-profile-model"]
        );
    }
}
