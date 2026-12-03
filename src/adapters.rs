//! Data records choose the terminal strategies; ids stay strings on disk and on the wire.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::str::FromStr;

// Inline storage keeps ids Copy, as the persisted model's built-in enum was.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AgentId([u8; 64]);

#[allow(non_upper_case_globals)]
impl AgentId {
    const fn literal(name: &str) -> Self {
        let mut bytes = [0; 64];
        let mut i = 0;
        while i < name.len() {
            bytes[i] = name.as_bytes()[i];
            i += 1;
        }
        Self(bytes)
    }
    pub const Shell: Self = Self::literal("shell");
    pub const Claude: Self = Self::literal("claude");
    pub const Codex: Self = Self::literal("codex");
    pub const Smith: Self = Self::literal("smith");

    pub fn as_str(&self) -> &str {
        let len = self.0.iter().position(|b| *b == 0).unwrap_or(64);
        std::str::from_utf8(&self.0[..len]).expect("validated ASCII agent id")
    }
}
impl FromStr for AgentId {
    type Err = anyhow::Error;
    fn from_str(name: &str) -> Result<Self> {
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "agent name must be 1–64 ASCII letters, digits, hyphens or underscores"
        );
        Ok(Self::literal(name))
    }
}
impl std::fmt::Display for AgentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl std::fmt::Debug for AgentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl Serialize for AgentId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> Deserialize<'de> for AgentId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Adapter {
    #[serde(skip)]
    pub name: Option<AgentId>,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub env_drop: Vec<String>,
    /// Credential names this agent authenticates with; they pass the secret blocklist for it alone.
    pub pass_env: Vec<String>,
    pub update: Update,
    pub approval: Approvals,
    pub sandbox_grants: Option<SandboxGrants>,
    pub model: Vec<String>,
    pub brief: Option<Brief>,
    pub kickoff: Kickoff,
    pub session: SessionStrategy,
    pub screens: Screens,
    pub errors: ErrorPatterns,
    pub remote_prompts: Vec<RemotePromptRule>,
    pub state: State,
    pub exit: Exit,
    pub context_files: Vec<String>,
}

#[path = "adapters/remote.rs"]
mod remote;
pub use remote::RemotePromptRule;
pub(crate) use remote::{RemoteOption, RemotePrompt};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AgentChoice {
    pub name: AgentId,
    pub label: String,
    pub command: String,
    pub installed: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Update {
    pub env: BTreeMap<String, String>,
    pub args: Vec<String>,
    pub version: Vec<String>,
    pub run: Vec<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Rule {
    Args(Vec<String>),
    Unsupported(String),
}
impl Default for Rule {
    fn default() -> Self {
        Self::Unsupported("unsupported".into())
    }
}
impl Rule {
    pub fn args(&self) -> Option<&[String]> {
        match self {
            Self::Args(args) => Some(args),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Approvals {
    pub ask: Rule,
    pub auto: Rule,
    pub yolo: Rule,
    pub read_only: Rule,
    pub strip: Vec<String>,
    pub dangerous: Vec<String>,
    pub strip_values: Vec<String>,
    pub refusal: Option<String>,
}
impl Approvals {
    pub fn rule(&self, tier: crate::config::Approval) -> &Rule {
        use crate::config::Approval;
        match tier {
            Approval::Ask => &self.ask,
            Approval::Auto => &self.auto,
            Approval::Yolo => &self.yolo,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxGrants {
    pub flag: String,
    pub git_metadata: bool,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Brief {
    pub flag: Option<String>,
    pub strategy: Option<BriefStrategy>,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BriefStrategy {
    CodexConfig,
    SmithOverlay,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kickoff {
    Arg,
    Type,
    #[default]
    None,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    ClaudeHooks,
    #[default]
    Screen,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    Assigned,
    Created,
    Discovered,
    #[default]
    None,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionStrategy {
    pub strategy: Strategy,
    pub id: Option<String>,
    pub launch: Vec<String>,
    pub resume: Vec<String>,
    pub scanner: Option<String>,
    pub command: Vec<String>,
    pub pattern: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Screens {
    #[serde(skip)]
    compiled: std::sync::Arc<[Vec<regex::Regex>; 6]>,
    pub busy: Vec<String>,
    pub trust: Vec<String>,
    pub approval: Vec<String>,
    pub selection: Vec<String>,
    pub update: Vec<String>,
    pub auth: Vec<String>,
}
#[derive(Clone, Copy)]
pub enum ScreenKind {
    Busy,
    Trust,
    Approval,
    Selection,
    Update,
    Auth,
}
impl Screens {
    fn compile(&mut self) -> Result<()> {
        let mut compiled: [Vec<regex::Regex>; 6] = Default::default();
        for (index, patterns) in [
            &self.busy,
            &self.trust,
            &self.approval,
            &self.selection,
            &self.update,
            &self.auth,
        ]
        .into_iter()
        .enumerate()
        {
            compiled[index] = patterns
                .iter()
                .map(|pattern| {
                    regex::RegexBuilder::new(pattern)
                        .case_insensitive(true)
                        .multi_line(true)
                        .build()
                        .with_context(|| format!("bad regex `{pattern}`"))
                })
                .collect::<Result<_>>()?;
        }
        self.compiled = std::sync::Arc::new(compiled);
        Ok(())
    }
    pub fn matches(&self, kind: ScreenKind, text: &str) -> bool {
        self.compiled[kind as usize]
            .iter()
            .any(|pattern| pattern.is_match(text))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Busy,
    Network,
    UsageLimit,
    Crash,
    NotRetryable,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentError {
    pub kind: ErrorKind,
    pub line: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ErrorPatterns {
    pub ending: Vec<String>,
    pub busy: Vec<String>,
    pub network: Vec<String>,
    pub usage_limit: Vec<String>,
    pub not_retryable: Vec<String>,
    pub ignore: Vec<String>,
    #[serde(skip)]
    compiled: std::sync::Arc<Vec<Vec<regex::Regex>>>,
}

impl ErrorPatterns {
    pub fn classify(&self, line: String) -> AgentError {
        let kind = [
            ErrorKind::NotRetryable,
            ErrorKind::UsageLimit,
            ErrorKind::Network,
            ErrorKind::Busy,
        ]
        .into_iter()
        .enumerate()
        .find_map(|(index, kind)| {
            self.compiled
                .get(index + 1)
                .is_some_and(|patterns| patterns.iter().any(|p| p.is_match(&line)))
                .then_some(kind)
        })
        .unwrap_or(ErrorKind::Unknown);
        AgentError { kind, line }
    }
    fn compile(&mut self) -> Result<()> {
        self.compiled = std::sync::Arc::new(
            [
                &self.ending,
                &self.not_retryable,
                &self.usage_limit,
                &self.network,
                &self.busy,
                &self.ignore,
            ]
            .into_iter()
            .map(|patterns| {
                patterns
                    .iter()
                    .map(|pattern| {
                        regex::RegexBuilder::new(pattern)
                            .case_insensitive(true)
                            .build()
                            .with_context(|| format!("bad error regex `{pattern}`"))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<_>>()?,
        );
        Ok(())
    }

    /// Only the last output block can be an error ending; earlier transcript is history.
    pub fn detect(&self, lines: &[String]) -> Option<AgentError> {
        let matches = |index: usize, text: &str| {
            self.compiled
                .get(index)
                .is_some_and(|patterns| patterns.iter().any(|p| p.is_match(text)))
        };
        let end = lines
            .iter()
            .rposition(|line| {
                let line = line.trim();
                line.starts_with(['❯', '›', '>'])
            })
            .unwrap_or(lines.len());
        let output = &lines[..end];
        let last = output.iter().rposition(|line| {
            let line = line.trim();
            !line.is_empty() && !line.chars().all(|c| matches!(c, '─' | '━' | ' '))
        })?;
        // Error messages may wrap, but never search above the final output block.
        let start = output[..=last]
            .iter()
            .rposition(|line| line.trim().is_empty())
            .map_or(0, |index| index + 1)
            .max(last.saturating_sub(5));
        let first = (start..=last).find(|index| matches(0, output[*index].trim()))?;
        let line = output[first..=last]
            .iter()
            .map(|line| line.trim())
            .collect::<Vec<_>>()
            .join(" ");
        if matches(5, &line) {
            return None;
        }
        Some(self.classify(line))
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn agent_error_ending_fixtures() {
        #[derive(Deserialize)]
        struct Fixture {
            agent: AgentId,
            kind: Option<ErrorKind>,
            screen: String,
        }
        let fixtures: Vec<Fixture> =
            serde_json::from_str(include_str!("../tests/data/agent_errors/cases.json")).unwrap();
        let registry = Registry::default();
        for fixture in fixtures {
            let adapter = registry.get(fixture.agent).unwrap();
            let lines: Vec<_> = fixture.screen.lines().map(str::to_owned).collect();
            assert_eq!(
                adapter.errors.detect(&lines).map(|error| error.kind),
                fixture.kind,
                "{}: {}",
                fixture.agent,
                fixture.screen
            );
            for other in ["smith", "grok", "pi"] {
                assert!(
                    registry
                        .get(other.parse().unwrap())
                        .unwrap()
                        .errors
                        .detect(&lines)
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn agent_error_patterns_validate_and_allow_overrides() {
        let overrides = BTreeMap::from([(
            "claude".into(),
            serde_json::json!({"errors":{"busy":["custom capacity"]}}),
        )]);
        let adapter = Registry::from_overrides(&overrides)
            .unwrap()
            .get(AgentId::Claude)
            .unwrap();
        assert_eq!(
            adapter
                .errors
                .detect(&["API Error: custom capacity".into()])
                .unwrap()
                .kind,
            ErrorKind::Busy
        );
        assert!(
            Registry::from_overrides(&BTreeMap::from([(
                "codex".into(),
                serde_json::json!({"errors":{"ending":["["]}})
            )]))
            .is_err()
        );
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Exit {
    pub resume_hint: Option<String>,
}

pub fn expand(args: &[String], values: &[(&str, &str)]) -> Vec<String> {
    static PLACEHOLDERS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = PLACEHOLDERS
        .get_or_init(|| regex::Regex::new(r"\{(model|id|brief|kickoff|worktree)\}").unwrap());
    args.iter()
        .map(|arg| {
            pattern
                .replace_all(arg, |capture: &regex::Captures<'_>| {
                    values
                        .iter()
                        .find(|(key, _)| *key == &capture[1])
                        .map_or(capture[0].to_string(), |(_, value)| (*value).to_string())
                })
                .into_owned()
        })
        .collect()
}

type RegistryRecords = BTreeMap<String, serde_json::Value>;
type LiveRegistries = Vec<(RegistryRecords, std::sync::Weak<BTreeMap<AgentId, Adapter>>)>;

#[derive(Debug, Default)]
pub struct RegistryCache(std::sync::Mutex<Option<(RegistryRecords, Registry)>>);
impl Clone for RegistryCache {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(self.0.lock().unwrap().clone()))
    }
}
impl RegistryCache {
    fn live() -> &'static std::sync::Mutex<LiveRegistries> {
        static LIVE: std::sync::OnceLock<std::sync::Mutex<LiveRegistries>> =
            std::sync::OnceLock::new();
        LIVE.get_or_init(Default::default)
    }

    pub fn load(&self, records: &RegistryRecords) -> Result<Registry> {
        self.load_with(records, || Registry::from_overrides(records))
    }

    fn load_with(
        &self,
        records: &RegistryRecords,
        build: impl FnOnce() -> Result<Registry>,
    ) -> Result<Registry> {
        if let Some(registry) = self
            .0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(previous, _)| previous == records)
            .map(|(_, registry)| registry.clone())
        {
            return Ok(registry);
        }
        let shared = {
            let mut live = Self::live().lock().unwrap();
            live.retain(|(_, registry)| registry.strong_count() > 0);
            live.iter()
                .find(|(previous, _)| previous == records)
                .and_then(|(_, registry)| registry.upgrade())
                .map(Registry)
        };
        let registry = if let Some(registry) = shared {
            registry
        } else {
            // A registry build validates every adapter and compiles its patterns.
            // It must not hold the process-wide index lock against other projects.
            let built = build()?;
            let mut live = Self::live().lock().unwrap();
            live.retain(|(_, registry)| registry.strong_count() > 0);
            if let Some(registry) = live
                .iter()
                .find(|(previous, _)| previous == records)
                .and_then(|(_, registry)| registry.upgrade())
            {
                Registry(registry)
            } else {
                live.push((records.clone(), std::sync::Arc::downgrade(&built.0)));
                built.clone()
            }
        };
        *self.0.lock().unwrap() = Some((records.clone(), registry.clone()));
        Ok(registry)
    }
}

#[derive(Clone, Debug)]
pub struct Registry(std::sync::Arc<BTreeMap<AgentId, Adapter>>);
impl Default for Registry {
    fn default() -> Self {
        static BUILTINS: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
        BUILTINS
            .get_or_init(|| {
                Self::from_overrides(&BTreeMap::new()).expect("embedded adapters are valid")
            })
            .clone()
    }
}
impl Registry {
    pub fn from_overrides(overrides: &BTreeMap<String, serde_json::Value>) -> Result<Self> {
        let mut records: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(include_str!("adapters.json"))?;
        fn merge(base: &mut serde_json::Value, patch: &serde_json::Value) {
            if let (Some(base), Some(patch)) = (base.as_object_mut(), patch.as_object()) {
                for (key, value) in patch {
                    merge(base.entry(key).or_insert(serde_json::Value::Null), value);
                }
            } else {
                *base = patch.clone();
            }
        }
        for (name, record) in overrides {
            merge(
                records.entry(name.clone()).or_insert(serde_json::json!({})),
                record,
            );
        }
        let mut adapters = BTreeMap::new();
        for (name, record) in records {
            let id = name.parse()?;
            ensure!(
                id != AgentId::Shell,
                "shell is reserved and cannot be an adapter"
            );
            let mut adapter: Adapter = serde_json::from_value(record)
                .map_err(|error| anyhow::anyhow!("agents.{name}: {error}"))?;
            adapter.name = Some(id);
            adapter
                .validate()
                .map_err(|error| anyhow::anyhow!("agents.{name}: {error:#}"))?;
            adapter
                .screens
                .compile()
                .map_err(|error| anyhow::anyhow!("agents.{name}: {error:#}"))?;
            adapter
                .errors
                .compile()
                .map_err(|error| anyhow::anyhow!("agents.{name}: {error:#}"))?;
            adapters.insert(id, adapter);
        }
        Ok(Self(std::sync::Arc::new(adapters)))
    }
    pub fn iter(&self) -> impl Iterator<Item = (&AgentId, &Adapter)> {
        self.0.iter()
    }

    pub fn choices(&self, path: &str) -> Vec<AgentChoice> {
        let mut choices: Vec<_> = self
            .iter()
            .map(|(name, adapter)| AgentChoice {
                name: *name,
                label: match *name {
                    AgentId::Claude => "Claude",
                    AgentId::Codex => "Codex",
                    AgentId::Smith => "Smith",
                    _ if name.as_str() == "grok" => "Grok",
                    _ => name.as_str(),
                }
                .to_string(),
                command: adapter.command.clone(),
                installed: crate::agents::which(&adapter.command, path).is_some(),
            })
            .collect();
        choices.sort_by_key(|choice| {
            (
                match choice.name {
                    AgentId::Claude => 0,
                    AgentId::Codex => 1,
                    AgentId::Smith => 2,
                    _ => 3,
                },
                choice.name.as_str().to_ascii_lowercase(),
                choice.name,
            )
        });
        choices.push(AgentChoice {
            name: AgentId::Shell,
            label: "Shell".into(),
            command: std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()),
            installed: true,
        });
        choices
    }

    pub fn get(&self, id: AgentId) -> Result<Adapter> {
        if id == AgentId::Shell {
            return Ok(Adapter::default());
        }
        self.0
            .get(&id)
            .cloned()
            .with_context(|| format!("unknown agent `{id}`"))
    }
}
impl From<AgentId> for Adapter {
    fn from(id: AgentId) -> Self {
        Registry::default().get(id).expect("built-in agent")
    }
}
impl From<&Adapter> for Adapter {
    fn from(adapter: &Adapter) -> Self {
        adapter.clone()
    }
}
impl Adapter {
    fn validate(&self) -> Result<()> {
        ensure!(!self.command.trim().is_empty(), "missing command");
        let placeholder = regex::Regex::new(r"\{([^{}]+)\}")?;
        for text in self
            .args
            .iter()
            .chain(&self.model)
            .chain(std::iter::once(&self.command))
            .chain(self.brief.iter().filter_map(|brief| brief.flag.as_ref()))
            .chain(self.sandbox_grants.iter().map(|grant| &grant.flag))
            .chain(
                [
                    &self.approval.ask,
                    &self.approval.auto,
                    &self.approval.yolo,
                    &self.approval.read_only,
                ]
                .into_iter()
                .filter_map(|rule| rule.args())
                .flatten(),
            )
            .chain(&self.update.version)
            .chain(&self.update.run)
            .chain(&self.session.launch)
            .chain(&self.session.resume)
            .chain(&self.session.command)
            .chain(self.env.values())
            .chain(&self.update.args)
            .chain(self.update.env.values())
        {
            ensure!(!text.contains('\0'), "NUL byte in adapter");
            for capture in placeholder.captures_iter(text) {
                ensure!(
                    ["model", "id", "brief", "kickoff", "worktree"].contains(&&capture[1]),
                    "unknown placeholder {{{}}}",
                    &capture[1]
                );
            }
        }
        for rule in [
            &self.approval.ask,
            &self.approval.auto,
            &self.approval.yolo,
            &self.approval.read_only,
        ] {
            if let Rule::Unsupported(value) = rule {
                ensure!(
                    value == "unsupported",
                    "approval rule must be an argument list or unsupported"
                );
            }
        }
        for pattern in self
            .session
            .pattern
            .iter()
            .chain(self.exit.resume_hint.iter())
        {
            regex::Regex::new(pattern).with_context(|| format!("bad regex `{pattern}`"))?;
        }
        for key in self
            .env
            .keys()
            .chain(self.update.env.keys())
            .chain(self.env_drop.iter())
        {
            ensure!(
                !key.is_empty() && !key.contains(['=', '\0']),
                "invalid environment variable name"
            );
        }
        for name in &self.pass_env {
            ensure!(
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "pass_env entries are variable names: letters, digits and underscores"
            );
        }
        if let Some(pattern) = &self.session.pattern {
            ensure!(
                regex::Regex::new(pattern)?.captures_len() > 1,
                "session pattern needs an id capture group"
            );
        }
        match self.session.strategy {
            Strategy::Assigned => ensure!(
                self.session.id.as_deref() == Some("uuid")
                    && !self.session.launch.is_empty()
                    && !self.session.resume.is_empty(),
                "assigned sessions need uuid, launch and resume templates"
            ),
            Strategy::Created => ensure!(
                !self.session.command.is_empty()
                    && self.session.pattern.is_some()
                    && !self.session.resume.is_empty(),
                "created sessions need command, pattern and resume templates"
            ),
            Strategy::Discovered => ensure!(
                self.session
                    .scanner
                    .as_deref()
                    .is_some_and(|s| ["codex", "smith"].contains(&s))
                    || (!self.session.command.is_empty() && self.session.pattern.is_some()),
                "discovered sessions need a known scanner or command and pattern"
            ),
            Strategy::None => {}
        }
        if self.session.strategy != Strategy::None {
            ensure!(
                self.session.resume.iter().any(|arg| arg.contains("{id}")),
                "resumable sessions need an {{id}} in the resume template"
            );
        }
        if self.session.strategy == Strategy::Assigned {
            ensure!(
                self.session.launch.iter().any(|arg| arg.contains("{id}")),
                "assigned sessions need an {{id}} in the launch template"
            );
        }
        if let Some(brief) = &self.brief {
            ensure!(
                brief.flag.is_some() != brief.strategy.is_some(),
                "brief needs exactly one flag or strategy"
            );
        }
        if self.command.contains('\0') {
            bail!("NUL byte in command");
        }
        for rule in &self.remote_prompts {
            regex::Regex::new(&rule.pattern)?;
            ensure!(
                matches!(rule.kind.as_str(), "permission" | "selection"),
                "invalid remote prompt kind"
            );
            ensure!(
                !rule.options.is_empty(),
                "remote prompt needs exact options"
            );
            for option in &rule.options {
                ensure!(
                    !option.label.trim().is_empty()
                        && !option.keys.is_empty()
                        && option.keys.len() <= 256,
                    "invalid remote prompt option"
                );
                ensure!(
                    matches!(
                        option.semantic.as_str(),
                        "approve_once" | "approve_session" | "deny" | "select"
                    ),
                    "invalid remote option semantic"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn choices_order_the_registry_and_only_executable_commands_are_installed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "treadle-agent-list-{}",
            crate::sessions::uuid().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let registry = Registry::from_overrides(&BTreeMap::from([
            (
                "alpha".into(),
                serde_json::json!({"command":dir.join("custom-cli")}),
            ),
            ("zeta".into(), serde_json::json!({"command":"absent-cli"})),
        ]))
        .unwrap();
        for command in ["claude", "codex", "smith", "pi", "grok", "custom-cli"] {
            let file = dir.join(command);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let choices = registry.choices(dir.to_str().unwrap());
        assert_eq!(
            choices
                .iter()
                .map(|choice| choice.name.as_str())
                .collect::<Vec<_>>(),
            [
                "claude", "codex", "smith", "alpha", "grok", "pi", "zeta", "shell"
            ]
        );
        assert!(
            choices
                .iter()
                .filter(|choice| choice.name.as_str() != "zeta")
                .all(|choice| choice.installed)
        );
        assert!(
            !choices
                .iter()
                .find(|choice| choice.name.as_str() == "zeta")
                .unwrap()
                .installed
        );
        std::fs::set_permissions(dir.join("grok"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::remove_file(dir.join("pi")).unwrap();
        let installed: Vec<_> = registry
            .choices(dir.to_str().unwrap())
            .into_iter()
            .filter(|choice| choice.installed)
            .map(|choice| choice.name.to_string())
            .collect();
        assert_eq!(installed, ["claude", "codex", "smith", "alpha", "shell"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ids_round_trip_as_strings_and_builtins_select_the_existing_strategies() {
        for name in ["shell", "claude", "codex", "smith", "my-agent"] {
            let id: AgentId = name.parse().unwrap();
            assert_eq!(serde_json::to_value(id).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<AgentId>(serde_json::json!(name)).unwrap(),
                id
            );
        }
        let registry = Registry::default();
        assert_eq!(
            registry.get(AgentId::Claude).unwrap().state,
            State::ClaudeHooks
        );
        assert_eq!(
            registry
                .get(AgentId::Codex)
                .unwrap()
                .session
                .scanner
                .as_deref(),
            Some("codex")
        );
        assert!(registry.get("missing".parse().unwrap()).is_err());
        assert!("bad/name".parse::<AgentId>().is_err());
        assert!("a".repeat(65).parse::<AgentId>().is_err());
    }
}

#[cfg(test)]
mod registry_cache_tests {
    use super::*;

    #[test]
    fn more_than_sixteen_live_configurations_keep_their_registry_across_reloads() {
        let configurations: Vec<_> = (0..24)
            .map(|index| {
                let records = [(
                    "claude".into(),
                    serde_json::json!({"command":format!("/fixture/claude-{index}")}),
                )]
                .into();
                let cache = RegistryCache::default();
                let registry = cache.load(&records).unwrap();
                (cache, records, registry)
            })
            .collect();
        for (cache, records, previous) in &configurations {
            let current = cache.load(records).unwrap();
            let reloaded = RegistryCache::default().load(records).unwrap();
            assert!(std::sync::Arc::ptr_eq(&previous.0, &current.0));
            assert!(std::sync::Arc::ptr_eq(&previous.0, &reloaded.0));
        }
        let changed = configurations[0].0.clone();
        let other = [(
            "claude".into(),
            serde_json::json!({"command":"/fixture/changed"}),
        )]
        .into();
        assert!(!std::sync::Arc::ptr_eq(
            &changed.load(&other).unwrap().0,
            &configurations[0].2.0
        ));
        assert!(std::sync::Arc::ptr_eq(
            &configurations[0].0.load(&configurations[0].1).unwrap().0,
            &configurations[0].2.0
        ));
    }

    #[test]
    fn building_one_key_does_not_hold_the_shared_index_against_an_unrelated_key() {
        let (entered, ready) = std::sync::mpsc::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let slow = std::thread::spawn(move || {
            let records = [(
                "claude".into(),
                serde_json::json!({"command":"/fixture/slow-cache-build"}),
            )]
            .into();
            RegistryCache::default()
                .load_with(&records, || {
                    entered.send(()).unwrap();
                    proceed.recv().unwrap();
                    Ok(Registry::default())
                })
                .unwrap()
        });
        ready.recv_timeout(crate::test_wait::LIMIT).unwrap();
        let (finished, result) = std::sync::mpsc::channel();
        let fast = std::thread::spawn(move || {
            let records = [(
                "claude".into(),
                serde_json::json!({"command":"/fixture/unrelated-cache-build"}),
            )]
            .into();
            finished
                .send(RegistryCache::default().load_with(&records, || Ok(Registry::default())))
                .unwrap();
        });
        let completed = result.recv_timeout(crate::test_wait::LIMIT);
        release.send(()).unwrap();
        slow.join().unwrap();
        fast.join().unwrap();
        completed
            .expect("unrelated registry was blocked by another key's build")
            .unwrap();
    }
}

#[cfg(test)]
mod compiled_pattern_sharing_tests {
    use super::*;

    fn adapter() -> Adapter {
        let overrides = [(
            "claude".into(),
            serde_json::json!({
                "screens": {"trust": ["trust-fixture"]},
                "errors": {"network": ["network-fixture"]}
            }),
        )]
        .into();
        Registry::from_overrides(&overrides)
            .unwrap()
            .get(AgentId::Claude)
            .unwrap()
    }

    #[test]
    fn clones_share_compiled_patterns_but_recompiling_one_preserves_the_other() {
        let original = adapter();
        let mut changed = original.clone();
        assert!(std::sync::Arc::ptr_eq(
            &original.screens.compiled,
            &changed.screens.compiled
        ));
        assert!(std::sync::Arc::ptr_eq(
            &original.errors.compiled,
            &changed.errors.compiled
        ));
        changed.screens.trust = vec!["changed-fixture".into()];
        changed.screens.compile().unwrap();
        changed.errors.network = vec!["changed-fixture".into()];
        changed.errors.compile().unwrap();
        assert!(original.screens.matches(ScreenKind::Trust, "TRUST-FIXTURE"));
        assert!(
            !original
                .screens
                .matches(ScreenKind::Trust, "changed-fixture")
        );
        assert!(
            changed
                .screens
                .matches(ScreenKind::Trust, "changed-fixture")
        );
        assert_eq!(
            original.errors.classify("network-fixture".into()).kind,
            ErrorKind::Network
        );
        assert_eq!(
            changed.errors.classify("changed-fixture".into()).kind,
            ErrorKind::Network
        );
        assert_ne!(
            changed.errors.classify("network-fixture".into()).kind,
            ErrorKind::Network
        );
    }

    #[test]
    fn concurrent_clones_keep_screen_and_error_matching_results() {
        let original = adapter();
        let gate = std::sync::Arc::new(std::sync::Barrier::new(24));
        let threads: Vec<_> = (0..24)
            .map(|_| {
                let adapter = original.clone();
                assert!(std::sync::Arc::ptr_eq(
                    &original.screens.compiled,
                    &adapter.screens.compiled
                ));
                assert!(std::sync::Arc::ptr_eq(
                    &original.errors.compiled,
                    &adapter.errors.compiled
                ));
                let gate = gate.clone();
                std::thread::spawn(move || {
                    gate.wait();
                    for _ in 0..100 {
                        assert!(adapter.screens.matches(ScreenKind::Trust, "TRUST-FIXTURE"));
                        assert!(!adapter.screens.matches(ScreenKind::Trust, "other fixture"));
                        assert_eq!(
                            adapter.errors.classify("NETWORK-FIXTURE".into()).kind,
                            ErrorKind::Network
                        );
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    }
}
