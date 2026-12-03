//! `.treadle/config.json` in the main worktree: which agent does which kind of work.

use crate::model::Agent;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod document;
mod recovery;
mod review_instructions;
pub use recovery::ConfigIssue;

pub fn global_config_path() -> Result<PathBuf> {
    Ok(match std::env::var_os("TREADLE_HOME") {
        Some(home) => PathBuf::from(home),
        None => dirs::home_dir()
            .context("no home directory")?
            .join(".treadle"),
    }
    .join("config.json"))
}

fn auto_restart_after_update() -> bool {
    true
}

fn validate_global(folder: &str) -> Result<(), String> {
    let invalid = || {
        "global worktree_dir must be a relative folder inside each project; use project scope for absolute or home-relative folders".to_owned()
    };
    if folder.starts_with('~') {
        return Err(invalid());
    }
    let mut depth = 0;
    for component in Path::new(folder).components() {
        match component {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir if depth > 0 => depth -= 1,
            _ => return Err(invalid()),
        }
    }
    crate::worktrees::root(Path::new("/"), Some(folder), None).map(|_| ())
}

#[derive(Clone, Debug)]
pub struct ConfigLayers {
    pub global: serde_json::Value,
    pub project: serde_json::Value,
    pub errors: Vec<String>,
    pub issues: Vec<ConfigIssue>,
    pub global_text: Option<String>,
    pub project_text: Option<String>,
}

impl Default for ConfigLayers {
    fn default() -> Self {
        Self {
            global: serde_json::json!({}),
            project: serde_json::json!({}),
            errors: Vec::new(),
            issues: Vec::new(),
            global_text: None,
            project_text: None,
        }
    }
}

fn merge(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    if let (Some(base), Some(overlay)) = (base.as_object_mut(), overlay.as_object()) {
        for (key, value) in overlay {
            merge(base.entry(key).or_insert(serde_json::Value::Null), value);
        }
    } else {
        *base = overlay.clone();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub archive: Archive,
    #[serde(default)]
    pub memory: crate::memory::model::Settings,
    #[serde(default)]
    pub requests: Requests,
    #[serde(default)]
    pub workspaces: WorkspaceCommands,
    #[serde(default)]
    pub merge: crate::merge::Config,
    #[serde(default)]
    pub checks: crate::check_slots::Settings,
    #[serde(default)]
    pub recovery: AutoRecovery,
    #[serde(default)]
    pub collisions: crate::collisions::Config,
    #[serde(default, skip_serializing_if = "AgentEnv::is_empty")]
    pub agent_env: AgentEnv,
    #[serde(skip)]
    pub layers: ConfigLayers,
    #[serde(default)]
    pub agents: Agents,
    #[serde(skip)]
    pub(crate) registry_cache: crate::adapters::RegistryCache,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_dir: Option<String>,
    #[serde(default)]
    pub settle_cleanup: SettleCleanup,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_setup: Option<String>,
    /// Seconds allowed for the shell command in a fresh worktree.
    #[serde(default = "worktree_setup_timeout")]
    pub worktree_setup_timeout: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub review: ReviewConfig,
    #[serde(default)]
    pub disabled_profiles: Vec<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub allow_yolo: bool,
    #[serde(default = "max_workers", deserialize_with = "deserialize_max_workers")]
    pub max_workers: usize,
    #[serde(default = "stuck_minutes")]
    pub stuck_after_min: u64,
    #[serde(default = "hibernate_minutes")]
    pub hibernate_after_min: u64,
    #[serde(default)]
    pub hibernate: Hibernate,
    #[serde(default = "restore_limit")]
    pub restore_limit: usize,
    #[serde(default)]
    pub hibernate_root: bool,
    #[serde(default = "auto_restart_after_update")]
    pub auto_restart_after_update: bool,
    #[serde(default)]
    pub notify: Notify,
    #[serde(
        default,
        deserialize_with = "crate::terminal_colors::deserialize_or_default"
    )]
    pub terminal: crate::terminal_colors::TerminalSettings,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Archive {
    pub limit_mb: u32,
}

impl Default for Archive {
    fn default() -> Self {
        Self { limit_mb: 1024 }
    }
}

impl Archive {
    fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.limit_mb > 0,
            "archive.limit_mb must be a positive integer in MB"
        );
        Ok(())
    }
}

/// `agent_env`: name patterns that change what agents, shells and checks inherit from the
/// server. `block` removes more names; `allow` keeps names a block pattern would remove.
/// The global and project lists combine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentEnv {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub block: Vec<String>,
}

impl AgentEnv {
    fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.block.is_empty()
    }

    fn validate(&self) -> Result<()> {
        for pattern in self.allow.iter().chain(&self.block) {
            anyhow::ensure!(
                !pattern.is_empty()
                    && pattern
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'*'),
                "agent_env entries are variable names or `*` globs, never values"
            );
        }
        Ok(())
    }
}

/// `agents`: adapter records by name, plus how Treadle treats every agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Agents {
    /// `false` leaves the folder-trust prompt in task worktrees to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_worktrees: Option<bool>,
    #[serde(flatten)]
    pub adapters: BTreeMap<String, serde_json::Value>,
}

impl std::ops::Deref for Agents {
    type Target = BTreeMap<String, serde_json::Value>;
    fn deref(&self) -> &Self::Target {
        &self.adapters
    }
}

impl std::ops::DerefMut for Agents {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.adapters
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceCommands {
    pub run: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Requests {
    pub approve_plan: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanApproval {
    #[default]
    Inherit,
    On,
    Off,
}

impl PlanApproval {
    pub fn resolve(self, project: bool) -> bool {
        match self {
            Self::Inherit => project,
            Self::On => true,
            Self::Off => false,
        }
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;
    #[test]
    fn approval_resolves_workspace_then_profile_then_project() {
        for project in [false, true] {
            for (profile, expected) in [
                (PlanApproval::Inherit, project),
                (PlanApproval::On, true),
                (PlanApproval::Off, false),
            ] {
                assert_eq!(profile.resolve(project), expected);
            }
        }
        assert!(
            !serde_json::from_str::<Config>("{}")
                .unwrap()
                .requests
                .approve_plan
        );
        let config = Config::from_layers(
            serde_json::json!({"requests":{"approve_plan":true}}),
            serde_json::json!({"requests":{"approve_plan":false}}),
        );
        assert!(!config.unwrap().requests.approve_plan);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewConfig {
    pub human: crate::review::Human,
    pub auto_fix: bool,
    #[serde(deserialize_with = "deserialize_fix_rounds")]
    pub auto_fix_rounds: u8,
    pub enabled: bool,
    pub profile: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "review_instructions::deserialize"
    )]
    pub instructions: Option<String>,
    pub close_after_verdict: bool,
    pub hibernate_on_pass: bool,
    #[serde(deserialize_with = "deserialize_previous_reviewers")]
    pub previous_reviewers: PreviousReviewers,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            human: crate::review::Human::Off,
            auto_fix: true,
            auto_fix_rounds: 2,
            enabled: false,
            profile: None,
            instructions: None,
            close_after_verdict: false,
            hibernate_on_pass: true,
            previous_reviewers: PreviousReviewers::Hibernate,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum PreviousReviewers {
    #[default]
    Hibernate,
    Close,
}

impl TryFrom<String> for PreviousReviewers {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "hibernate" => Ok(Self::Hibernate),
            "close" => Ok(Self::Close),
            _ => Err("review.previous_reviewers must be `hibernate` or `close`"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoRecovery {
    #[serde(deserialize_with = "deserialize_delivery_retries")]
    pub delivery_retries: u64,
    #[serde(deserialize_with = "deserialize_delivery_retry_after")]
    pub delivery_retry_after_s: u64,
    pub rereview_on_idle: bool,
    #[serde(deserialize_with = "deserialize_stale_working_after")]
    pub stale_working_after_s: u64,
    #[serde(deserialize_with = "deserialize_agent_error_wait")]
    pub agent_error_wait_s: Vec<u64>,
    #[serde(deserialize_with = "deserialize_agent_error_retries")]
    pub agent_error_retries: Option<u64>,
    pub check_main_on_failure: bool,
}

impl Default for AutoRecovery {
    fn default() -> Self {
        Self {
            delivery_retries: 3,
            delivery_retry_after_s: 60,
            rereview_on_idle: true,
            stale_working_after_s: 60,
            agent_error_wait_s: vec![60, 120, 300, 600, 900],
            agent_error_retries: Some(12),
            check_main_on_failure: true,
        }
    }
}

impl AutoRecovery {
    fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.delivery_retries <= 20,
            "recovery.delivery_retries must be an integer between 0 and 20"
        );
        anyhow::ensure!(
            self.delivery_retry_after_s >= 5,
            "recovery.delivery_retry_after_s must be an integer of at least 5 seconds"
        );
        anyhow::ensure!(
            self.stale_working_after_s >= 10,
            "recovery.stale_working_after_s must be an integer of at least 10 seconds"
        );
        anyhow::ensure!(
            !self.agent_error_wait_s.is_empty()
                && self.agent_error_wait_s.iter().all(|wait| *wait > 0),
            "recovery.agent_error_wait_s must be a non-empty list of positive integers"
        );
        Ok(())
    }
}

fn deserialize_setting<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
    message: &str,
) -> Result<T, D::Error> {
    T::deserialize(deserializer).map_err(|_| serde::de::Error::custom(message))
}

fn deserialize_delivery_retries<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    deserialize_setting(
        deserializer,
        "recovery.delivery_retries must be an integer between 0 and 20",
    )
}

fn deserialize_delivery_retry_after<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    deserialize_setting(
        deserializer,
        "recovery.delivery_retry_after_s must be an integer of at least 5 seconds",
    )
}

fn deserialize_stale_working_after<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u64, D::Error> {
    deserialize_setting(
        deserializer,
        "recovery.stale_working_after_s must be an integer of at least 10 seconds",
    )
}

fn deserialize_agent_error_wait<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<u64>, D::Error> {
    deserialize_setting(
        deserializer,
        "recovery.agent_error_wait_s must be a non-empty list of positive integers",
    )
}

fn deserialize_agent_error_retries<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    deserialize_setting(
        deserializer,
        "recovery.agent_error_retries must be null (no limit) or an integer of 0 or more",
    )
}

fn deserialize_previous_reviewers<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PreviousReviewers, D::Error> {
    deserialize_setting(
        deserializer,
        "review.previous_reviewers must be `hibernate` or `close`",
    )
}

fn deserialize_fix_rounds<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u8, D::Error> {
    let rounds = u8::deserialize(deserializer)?;
    if rounds > 5 {
        return Err(serde::de::Error::custom(
            "review.auto_fix_rounds must be between 0 and 5",
        ));
    }
    Ok(rounds)
}

pub fn valid_model(model: &str) -> bool {
    !model.is_empty() && !model.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Notify {
    pub waiting: bool,
    pub stuck: bool,
    pub done: bool,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            waiting: true,
            stuck: true,
            done: false,
        }
    }
}

fn stuck_minutes() -> u64 {
    10
}

fn max_workers() -> usize {
    6
}

fn worktree_setup_timeout() -> u64 {
    600
}

fn deserialize_max_workers<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<usize, D::Error> {
    let limit = usize::deserialize(deserializer)?;
    if limit == 0 {
        return Err(serde::de::Error::custom("max_workers must be at least 1"));
    }
    Ok(limit)
}
/// At least the longest common prompt-cache TTL, so hibernating costs no cache.
fn hibernate_minutes() -> u64 {
    60
}

fn restore_limit() -> usize {
    8
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Hibernate {
    #[default]
    Pause,
    Close,
    Off,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettleCleanup {
    #[default]
    Worktree,
    Keep,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    #[default]
    Ask,
    Auto,
    Yolo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub approve_plan: PlanApproval,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::review::ProfileReview>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub computer_use: bool,
    pub agent: Agent,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub approval: Approval,
    #[serde(default)]
    pub about: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfileView {
    pub approve_plan: PlanApproval,
    pub computer_use: bool,
    pub name: String,
    pub source: String,
    pub overrides: Vec<String>,
    pub native_source: Option<String>,
    pub agent: Agent,
    pub approval: Approval,
    pub about: String,
    pub model: Option<String>,
    pub enabled: bool,
    pub config_path: Option<String>,
}

pub struct Resolved {
    pub agent: Agent,
    pub args: Vec<String>,
    pub profile: Option<String>,
    pub approval: Approval,
}

impl Default for Config {
    fn default() -> Self {
        let profile = |agent, about: &str| Profile {
            approve_plan: PlanApproval::Inherit,
            review: None,
            computer_use: false,
            agent,
            model: None,
            args: Vec::new(),
            approval: Approval::Ask,
            about: about.into(),
        };
        let profiles = BTreeMap::from([
            (
                "claude".into(),
                profile(
                    Agent::Claude,
                    "Plans, designs and writes specs and docs; no product code",
                ),
            ),
            (
                "codex".into(),
                profile(Agent::Codex, "Implements and tests product code"),
            ),
        ]);
        Self {
            archive: Archive::default(),
            requests: Requests::default(),
            memory: Default::default(),
            worktree_dir: None,
            workspaces: WorkspaceCommands::default(),
            layers: ConfigLayers::default(),
            merge: crate::merge::Config::default(),
            checks: Default::default(),
            recovery: Default::default(),
            collisions: Default::default(),
            agent_env: AgentEnv::default(),
            agents: Agents::default(),
            registry_cache: Default::default(),
            settle_cleanup: SettleCleanup::Worktree,
            worktree_setup: None,
            worktree_setup_timeout: worktree_setup_timeout(),
            extra: BTreeMap::new(),
            review: ReviewConfig::default(),
            disabled_profiles: Vec::new(),
            profiles,
            allow_yolo: false,
            max_workers: max_workers(),
            stuck_after_min: stuck_minutes(),
            hibernate_after_min: hibernate_minutes(),
            hibernate: Hibernate::Pause,
            restore_limit: restore_limit(),
            hibernate_root: false,
            auto_restart_after_update: true,
            notify: Notify::default(),
            terminal: Default::default(),
        }
    }
}

impl Config {
    pub fn registry(&self) -> Result<crate::adapters::Registry> {
        self.registry_cache.load(&self.agents)
    }

    /// Whether the daemon answers the folder-trust prompt in task worktrees.
    pub fn trust_worktrees(&self) -> bool {
        self.agents.trust_worktrees != Some(false)
    }

    pub fn repair_review(&mut self, native: &BTreeMap<String, Profile>) -> bool {
        let valid = |name: &String| {
            !self.disabled_profiles.contains(name)
                && (self.profiles.contains_key(name) || native.contains_key(name))
        };
        if ((!self.review.enabled || self.review.human == crate::review::Human::InsteadOfAgent)
            && self.review.profile.is_none())
            || self.review.profile.as_ref().is_some_and(valid)
        {
            return false;
        }
        let mut profiles = native.clone();
        profiles.extend(self.profiles.clone());
        self.review.profile =
            crate::profile_fallback::best(profiles.iter().map(|(name, profile)| {
                (
                    name.as_str(),
                    profile.agent == Agent::Claude,
                    !self.disabled_profiles.contains(name),
                )
            }));
        if self.review.profile.is_none() {
            self.review.enabled = false;
        }
        true
    }

    pub fn validate(&self, native: &BTreeMap<String, Profile>) -> Result<()> {
        review_instructions::normalize(self.review.instructions.clone())?;
        anyhow::ensure!(
            self.review.auto_fix_rounds <= 5,
            "review.auto_fix_rounds must be between 0 and 5"
        );
        self.validate_keys()?;
        let registry = self.registry()?;
        for profile in self.profiles.values() {
            registry.get(profile.agent)?;
        }
        anyhow::ensure!(
            self.worktree_setup_timeout > 0,
            "worktree_setup_timeout must be at least 1 second"
        );
        anyhow::ensure!(self.max_workers >= 1, "max_workers must be at least 1");
        anyhow::ensure!(
            self.checks.max_parallel >= 1,
            "checks.max_parallel must be at least 1"
        );
        crate::worktrees::root(
            Path::new("/"),
            self.worktree_dir.as_deref(),
            Some(Path::new("/")),
        )
        .map_err(anyhow::Error::msg)?;
        fn name(value: &str, kind: &str) -> Result<()> {
            anyhow::ensure!(
                !value.trim().is_empty()
                    && value == value.trim()
                    && !value.chars().any(char::is_control),
                "{kind} name must be nonempty, without surrounding whitespace or control characters"
            );
            Ok(())
        }
        for disabled in &self.disabled_profiles {
            name(disabled, "disabled profile")?;
        }
        if self.review.enabled && self.review.human != crate::review::Human::InsteadOfAgent {
            anyhow::ensure!(self.review.profile.is_some(), "review requires a profile");
        }
        if let Some(profile) = &self.review.profile {
            self.resolve(native, None, Some(profile), None)?;
        }
        for (key, profile) in &self.profiles {
            name(key, "profile")?;
            anyhow::ensure!(
                profile.model.as_deref().is_none_or(valid_model),
                "profile `{key}` has an invalid model: use a nonempty id without whitespace or control characters"
            );
            anyhow::ensure!(
                !key.starts_with("smith:")
                    && !key.starts_with("codex:")
                    && !native.contains_key(key),
                "native profile `{key}` is read-only"
            );
            anyhow::ensure!(
                !profile.args.iter().any(|arg| arg.contains('\0')),
                "profile `{key}` args contain a NUL byte"
            );
        }
        anyhow::ensure!(
            self.stuck_after_min <= u64::MAX / 60_000
                && self.hibernate_after_min <= u64::MAX / 60_000,
            "session timer is too large"
        );
        Ok(())
    }

    /// The caller serializes config writers; rename keeps readers on a complete file.
    pub fn write_atomic(&self, path: &Path) -> Result<()> {
        Self::write_document_atomic(&serde_json::to_value(self)?, path)
    }

    pub fn write_document_atomic(value: &serde_json::Value, path: &Path) -> Result<()> {
        let mut value = value.clone();
        review_instructions::normalize_layer(&mut value)?;
        let text = match std::fs::read_to_string(path) {
            Ok(text) => document::update(&text, &value)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                serde_json::to_string_pretty(&value)?
            }
            Err(error) => return Err(error.into()),
        };
        document::write(&text, path)
    }

    /// Reads both scopes without rewriting either configuration file.
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_layers(&global_config_path()?, path)
    }

    pub fn from_layers(
        mut global: serde_json::Value,
        mut project: serde_json::Value,
    ) -> Result<Self> {
        for layer in [&mut global, &mut project] {
            review_instructions::normalize_layer(layer)?;
        }
        for layer in [&global, &project] {
            if let Some(value) = layer.get("archive") {
                serde_json::from_value::<Archive>(value.clone())?.validate()?;
            }
            if let Some(value) = layer.get("collisions") {
                serde_json::from_value::<crate::collisions::Config>(value.clone())?.validate()?;
            }
            if let Some(value) = layer.get("agent_env") {
                serde_json::from_value::<AgentEnv>(value.clone())?.validate()?;
            }
        }
        if let Some(folder) = global
            .get("worktree_dir")
            .and_then(serde_json::Value::as_str)
        {
            validate_global(folder).map_err(anyhow::Error::msg)?;
        }
        let mut value = serde_json::to_value(Self::default())?;
        merge(&mut value, &global);
        merge(&mut value, &project);
        // A project's agent_env lists add to the global ones instead of replacing them.
        for list in ["allow", "block"] {
            let mut combined: Vec<serde_json::Value> = Vec::new();
            for layer in [&global, &project] {
                let items = layer
                    .get("agent_env")
                    .and_then(|env| env.get(list))
                    .and_then(serde_json::Value::as_array);
                for item in items.into_iter().flatten() {
                    if !combined.contains(item) {
                        combined.push(item.clone());
                    }
                }
            }
            if !combined.is_empty() {
                value["agent_env"][list] = combined.into();
            }
        }
        // Terminal preferences belong to the app, never to a project override.
        value["terminal"] = global
            .get("terminal")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let mut config: Self = serde_json::from_value(value)?;
        config.merge.agent_env = config.agent_env.clone();
        config.validate_keys()?;
        config.registry()?;
        config.layers = ConfigLayers {
            global,
            project,
            ..Default::default()
        };
        Ok(config)
    }

    pub fn load_layers(global: &Path, project: &Path) -> Result<Self> {
        Ok(Self::default().reload_layers(global, project))
    }

    pub fn reload_layers(&self, global: &Path, project: &Path) -> Self {
        recovery::reload(self, global, project)
    }

    pub fn recover(&self, path: &Path, global: bool, action: &str) -> Result<Option<PathBuf>> {
        recovery::recover(self, path, global, action)
    }

    fn validate_keys(&self) -> Result<()> {
        self.archive.validate()?;
        self.merge.validate()?;
        self.agent_env.validate()?;
        self.collisions.validate()?;
        self.recovery.validate()?;
        let unknown: Vec<_> = self
            .extra
            .keys()
            .filter(|key| !matches!(key.as_str(), "orchestrator" | "root_role"))
            .cloned()
            .collect();
        anyhow::ensure!(
            unknown.is_empty(),
            "unknown configuration key(s): {}",
            unknown.join(", ")
        );
        Ok(())
    }

    /// An explicit agent wins, then an explicit or stored profile, then Claude.
    pub fn resolve(
        &self,
        native: &BTreeMap<String, Profile>,
        explicit: Option<Agent>,
        explicit_profile: Option<&str>,
        task_profile: Option<&str>,
    ) -> Result<Resolved> {
        if let Some(agent) = explicit {
            self.registry()?.get(agent)?;
            return Ok(Resolved {
                agent,
                args: Vec::new(),
                profile: None,
                approval: Approval::Ask,
            });
        }
        let selected = explicit_profile.or(task_profile);
        if let Some(name) = selected {
            anyhow::ensure!(
                !self.disabled_profiles.iter().any(|p| p == name),
                "profile {name} is disabled; enable it in Settings"
            );
            let p = self
                .profiles
                .get(name)
                .or_else(|| native.get(name))
                .with_context(|| format!("unknown profile `{name}`"))?;
            return Ok(Resolved {
                agent: p.agent,
                args: profile_args_with(p, &self.registry()?)?,
                profile: Some(name.into()),
                approval: self.effective(p.approval),
            });
        }
        let agent = Agent::Claude;
        self.registry()?.get(agent)?;
        Ok(Resolved {
            agent,
            args: Vec::new(),
            profile: None,
            approval: Approval::Ask,
        })
    }

    pub fn effective(&self, approval: Approval) -> Approval {
        if approval == Approval::Yolo && !self.allow_yolo {
            Approval::Auto
        } else {
            approval
        }
    }

    pub fn task_review_enabled(
        &self,
        task: &crate::model::TaskRecord,
        native: &BTreeMap<String, Profile>,
    ) -> bool {
        if task.review_of.is_some() || task.merge_of.is_some() {
            return false;
        }
        task.review_enabled
            .or_else(|| {
                let name = task.profile.as_deref()?;
                self.profiles
                    .get(name)
                    .or_else(|| native.get(name))
                    .and_then(|profile| profile.review.as_ref()?.enabled())
            })
            .unwrap_or(self.review.enabled)
    }

    pub fn task_human_review(
        &self,
        task: &crate::model::TaskRecord,
        native: &BTreeMap<String, Profile>,
    ) -> crate::review::Human {
        if task.review_of.is_some() || task.merge_of.is_some() {
            return crate::review::Human::Off;
        }
        task.profile
            .as_ref()
            .and_then(|name| self.profiles.get(name).or_else(|| native.get(name)))
            .and_then(|profile| profile.review.as_ref()?.human())
            .unwrap_or(self.review.human)
    }

    pub fn profile_views(&self, native: &BTreeMap<String, Profile>) -> Vec<ProfileView> {
        let mut profiles = native.clone();
        profiles.extend(self.profiles.clone());
        profiles
            .into_iter()
            .map(|(name, p)| ProfileView {
                approve_plan: p.approve_plan,
                computer_use: p.computer_use,
                source: self.profile_source(&name, native).into(),
                overrides: if self.profile_source(&name, native) == "override" {
                    self.layers.project["profiles"][&name]
                        .as_object()
                        .into_iter()
                        .flat_map(|profile| profile.keys().cloned())
                        .collect()
                } else {
                    Vec::new()
                },
                native_source: native.contains_key(&name).then(|| p.agent.to_string()),
                name: name.clone(),
                agent: p.agent,
                approval: p.approval,
                about: p.about,
                enabled: !self.disabled_profiles.contains(&name),
                model: p.model,
                config_path: None,
            })
            .collect()
    }

    fn profile_source(&self, name: &str, native: &BTreeMap<String, Profile>) -> &'static str {
        if !self.profiles.contains_key(name) && native.contains_key(name) {
            "native"
        } else if self.layers.project["profiles"].get(name).is_some() {
            if self.layers.global["profiles"].get(name).is_some() {
                "override"
            } else {
                "project"
            }
        } else {
            "global"
        }
    }
}

#[cfg(test)]
fn profile_args(profile: &Profile) -> Result<Vec<String>> {
    profile_args_with(profile, &crate::adapters::Registry::default())
}

fn profile_args_with(
    profile: &Profile,
    registry: &crate::adapters::Registry,
) -> Result<Vec<String>> {
    let adapter = registry.get(profile.agent)?;
    let mut args = Vec::new();
    if let Some(model) = &profile.model {
        anyhow::ensure!(valid_model(model), "invalid model id");
        args.extend(crate::adapters::expand(&adapter.model, &[("model", model)]));
    }
    args.extend(profile.args.clone());
    Ok(args)
}

#[cfg(test)]
mod tests {
    #[test]
    fn archive_limit_defaults_to_a_gigabyte_and_validates_each_layer() {
        use super::Config;
        use serde_json::json;
        assert_eq!(Config::default().archive.limit_mb, 1024);
        let config = Config::from_layers(json!({}), json!({"archive":{"limit_mb":64}})).unwrap();
        assert_eq!(config.archive.limit_mb, 64);
        for value in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!("64"),
            json!(4294967296u64),
        ] {
            assert!(Config::from_layers(json!({}), json!({"archive":{"limit_mb":value}})).is_err());
        }
        assert!(
            Config::from_layers(
                json!({"archive":{"limit_mb":0}}),
                json!({"archive":{"limit_mb":64}})
            )
            .is_err()
        );
    }
    #[test]
    fn review_policy_resolves_task_then_profile_then_project() {
        let mut config = super::Config::default();
        let native = std::collections::BTreeMap::new();
        let mut task = crate::model::TaskRecord::default();
        for project in [false, true] {
            config.review.enabled = project;
            for profile in [None, Some(false), Some(true)] {
                config.profiles.get_mut("codex").unwrap().review =
                    profile.map(crate::review::ProfileReview::Enabled);
                task.profile = Some("codex".into());
                for override_ in [None, Some(false), Some(true)] {
                    task.review_enabled = override_;
                    assert_eq!(
                        config.task_review_enabled(&task, &native),
                        override_.or(profile).unwrap_or(project)
                    );
                }
            }
        }
        task.review_of = Some("t0".into());
        assert!(!config.task_review_enabled(&task, &native));
        task.review_of = None;
        task.merge_of = Some("owner".into());
        task.review_enabled = Some(true);
        assert!(!config.task_review_enabled(&task, &native));
        let persisted: super::Profile =
            serde_json::from_value(serde_json::json!({"agent":"codex","review":false})).unwrap();
        assert_eq!(
            persisted
                .review
                .as_ref()
                .and_then(crate::review::ProfileReview::enabled),
            Some(false)
        );
        assert_eq!(serde_json::to_value(persisted).unwrap()["review"], false);
    }

    #[test]
    fn human_review_layers_and_profile_modes_round_trip() {
        use crate::review::Human;
        let mut config = Config::from_layers(
            serde_json::json!({"review":{"human":"after_agent"}}),
            serde_json::json!({"review":{"human":"instead_of_agent"}}),
        )
        .unwrap();
        let mut task = crate::model::TaskRecord::default();
        let native = BTreeMap::new();
        assert_eq!(
            config.task_human_review(&task, &native),
            Human::InsteadOfAgent
        );
        config.profiles.insert(
            "human".into(),
            serde_json::from_value(
                serde_json::json!({"agent":"codex","review":{"human":"off","enabled":true}}),
            )
            .unwrap(),
        );
        task.profile = Some("human".into());
        assert_eq!(config.task_human_review(&task, &native), Human::Off);
        assert!(config.task_review_enabled(&task, &native));
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["profiles"]["human"]["review"]["human"], "off");
        let restored: Config = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.task_human_review(&task, &native), Human::Off);
        assert!(
            serde_json::from_value::<Config>(serde_json::json!({"review":{"human":"sometimes"}}))
                .is_err()
        );
    }
    #[test]
    fn configured_adapters_merge_fields_across_scopes_and_resolve_profiles() {
        let mut config = Config::from_layers(serde_json::json!({
            "agents": {"custom": {"command":"custom-cli","model":["-m","{model}"],"env":{"FIRST":"global","SECOND":"global"},"approval":{"ask":[]}}, "codex":{"command":"/opt/codex"}},
            "profiles":{"custom-profile":{"agent":"custom","model":"provider/model"}}
        }), serde_json::json!({"agents":{"custom":{"env":{"SECOND":"project"}},"codex":{"screens":{"trust":["my trust dialog"]}}}})).unwrap();
        let custom = config
            .registry()
            .unwrap()
            .get("custom".parse().unwrap())
            .unwrap();
        assert_eq!(custom.command, "custom-cli");
        assert_eq!(custom.env["FIRST"], "global");
        assert_eq!(custom.env["SECOND"], "project");
        let codex = config.registry().unwrap().get(Agent::Codex).unwrap();
        assert_eq!(codex.command, "/opt/codex");
        assert_eq!(codex.model, ["-m", "{model}"]);
        assert_eq!(codex.screens.trust, ["my trust dialog"]);
        assert_eq!(
            config
                .resolve(&BTreeMap::new(), None, Some("custom-profile"), None)
                .unwrap()
                .args,
            ["-m", "provider/model"]
        );
        assert!(
            config
                .resolve(
                    &BTreeMap::new(),
                    Some("missing".parse().unwrap()),
                    None,
                    None
                )
                .is_err()
        );
        config.agents.insert(
            "custom".into(),
            serde_json::json!({"command":"replacement","approval":{"ask":[]}}),
        );
        assert_eq!(
            config
                .registry()
                .unwrap()
                .get("custom".parse().unwrap())
                .unwrap()
                .command,
            "replacement"
        );
    }

    #[test]
    fn trust_worktrees_layers_by_scope_beside_adapters() {
        use serde_json::json;
        for (global, project, expected) in [
            (json!({}), json!({}), true),
            (
                json!({"agents":{"trust_worktrees":false}}),
                json!({}),
                false,
            ),
            (
                json!({"agents":{"trust_worktrees":false}}),
                json!({"agents":{"trust_worktrees":true}}),
                true,
            ),
            (
                json!({"agents":{"codex":{"command":"/opt/codex"}}}),
                json!({"agents":{"trust_worktrees":false}}),
                false,
            ),
            (json!({"agents":{"trust_worktrees":null}}), json!({}), true),
        ] {
            let config = Config::from_layers(global.clone(), project.clone()).unwrap();
            assert_eq!(config.trust_worktrees(), expected, "{global} {project}");
            let registry = config.registry().unwrap();
            assert!(
                registry
                    .iter()
                    .all(|(name, _)| name.as_str() != "trust_worktrees")
            );
            let saved: Config =
                serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
            assert_eq!(saved.trust_worktrees(), expected, "{global} {project}");
        }
        let config = Config::from_layers(
            json!({}),
            json!({"agents":{"trust_worktrees":false,"codex":{"command":"/opt/codex"}}}),
        )
        .unwrap();
        assert_eq!(
            config
                .registry()
                .unwrap()
                .get(Agent::Codex)
                .unwrap()
                .command,
            "/opt/codex"
        );
        assert_eq!(
            serde_json::to_value(&config).unwrap()["agents"],
            json!({"trust_worktrees":false,"codex":{"command":"/opt/codex"}})
        );
        let error = Config::from_layers(json!({}), json!({"agents":{"trust_worktrees":"no"}}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("expected a boolean"), "{error}");
    }

    #[test]
    fn invalid_adapter_fields_report_the_record_and_reason() {
        for (adapter, reason) in [
            (serde_json::json!({}), "missing command"),
            (
                serde_json::json!({"command":"tool","model":["{unknown}"]}),
                "unknown placeholder {unknown}",
            ),
            (
                serde_json::json!({"command":"tool","screens":{"trust":["["]}}),
                "bad regex",
            ),
            (
                serde_json::json!({"command":"tool","pass_env":["KEY=value"]}),
                "pass_env entries are variable names",
            ),
        ] {
            let error = Config::from_layers(
                serde_json::json!({}),
                serde_json::json!({"agents":{"broken":adapter}}),
            )
            .unwrap_err()
            .to_string();
            assert!(
                error.contains("agents.broken") && error.contains(reason),
                "{error}"
            );
        }
    }

    #[test]
    fn agent_env_lists_combine_across_scopes_and_hold_names_only() {
        let config = Config::from_layers(
            serde_json::json!({"agent_env":{"allow":["FOO_TOKEN"],"block":["FORGE_*"]}}),
            serde_json::json!({"agent_env":{"allow":["BAR_TOKEN","FOO_TOKEN"]}}),
        )
        .unwrap();
        assert_eq!(config.agent_env.allow, ["FOO_TOKEN", "BAR_TOKEN"]);
        assert_eq!(config.agent_env.block, ["FORGE_*"]);
        assert_eq!(
            config.merge.agent_env, config.agent_env,
            "checks get the lists"
        );
        let project_only = Config::from_layers(
            serde_json::json!({}),
            serde_json::json!({"agent_env":{"block":["EXTRA_*"]}}),
        )
        .unwrap();
        assert_eq!(project_only.agent_env.block, ["EXTRA_*"]);
        assert!(project_only.agent_env.allow.is_empty());
        for (global, project) in [
            (
                serde_json::json!({"agent_env":{"allow":["KEY=value"]}}),
                serde_json::json!({}),
            ),
            (
                serde_json::json!({}),
                serde_json::json!({"agent_env":{"block":[""]}}),
            ),
            (
                serde_json::json!({"agent_env":{"allow":"FOO"}}),
                serde_json::json!({"agent_env":{"allow":["BAR"]}}),
            ),
            (
                serde_json::json!({}),
                serde_json::json!({"agent_env":{"pass":["FOO"]}}),
            ),
        ] {
            assert!(Config::from_layers(global, project).is_err());
        }
        let defaults = serde_json::to_value(Config::default()).unwrap();
        assert!(defaults.get("agent_env").is_none());
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(
            saved["agent_env"],
            serde_json::json!({"allow":["FOO_TOKEN","BAR_TOKEN"],"block":["FORGE_*"]})
        );
    }

    #[test]
    fn terminal_is_global_with_partial_defaults_and_unknown_fields() {
        let config = super::Config::from_layers(
            serde_json::json!({"terminal":{"background":"#112233", "future":true}}),
            serde_json::json!({"terminal":{"background":"#ffffff"}}),
        )
        .unwrap();
        assert_eq!(config.terminal.background, 0x112233);
        assert_eq!(config.terminal.font_size, 13);
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["terminal"]["future"], true);
        for section in [serde_json::json!(false), serde_json::json!({"font_size":0})] {
            let config = super::Config::from_layers(
                serde_json::json!({"terminal":section}),
                serde_json::json!({}),
            )
            .unwrap();
            assert_eq!(config.terminal, Default::default());
        }
    }
    pub(super) struct TestDir(pub(super) std::path::PathBuf);

    impl TestDir {
        pub(super) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "treadle-config-{}",
                crate::sessions::uuid().unwrap()
            ));
            crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    #[test]
    fn profile_overrides_merge_every_field_and_reset_to_global() {
        let global = serde_json::json!({
            "profiles": {"shared": {"agent":"codex", "model":"global-model",
                "approval":"yolo", "about":"Shared recipe", "args":["--search"], "computer_use":true}},
            "allow_yolo":true, "disabled_profiles":["claude"]
        });
        let mut project = serde_json::json!({"profiles": {
            "shared":{"model":"project-model"}, "local":{"agent":"claude"}
        }, "allow_yolo":false, "disabled_profiles":["codex"]});
        let config = Config::from_layers(global.clone(), project.clone()).unwrap();
        let native = BTreeMap::from([("codex:fast".into(), config.profiles["shared"].clone())]);
        let resolved = config.resolve(&native, None, Some("shared"), None).unwrap();
        assert_eq!(resolved.agent, Agent::Codex);
        assert_eq!(resolved.args, ["-m", "project-model", "--search"]);
        assert_eq!(resolved.approval, Approval::Auto);
        assert_eq!(config.profiles["shared"].about, "Shared recipe");
        assert!(config.profiles["shared"].computer_use);
        let views = config.profile_views(&native);
        let view = |name: &str| views.iter().find(|view| view.name == name).unwrap();
        assert_eq!(view("shared").source, "override");
        assert_eq!(view("shared").overrides, ["model"]);
        assert_eq!(view("local").source, "project");
        assert_eq!(view("claude").source, "global");
        assert_eq!(view("codex:fast").source, "native");
        assert!(view("claude").enabled);
        assert!(!view("codex").enabled);

        project["profiles"]["shared"]
            .as_object_mut()
            .unwrap()
            .remove("model");
        let config = Config::from_layers(global.clone(), project.clone()).unwrap();
        assert_eq!(
            config.profiles["shared"].model.as_deref(),
            Some("global-model")
        );
        project["profiles"]
            .as_object_mut()
            .unwrap()
            .remove("shared");
        let config = Config::from_layers(global.clone(), project).unwrap();
        assert_eq!(config.profile_source("shared", &native), "global");
        assert!(
            config
                .profile_views(&native)
                .iter()
                .all(|view| view.overrides.is_empty())
        );
        let config = Config::from_layers(global, serde_json::json!({})).unwrap();
        assert!(config.allow_yolo);
        assert_eq!(config.disabled_profiles, ["claude"]);
    }

    #[test]
    fn existing_project_profiles_remain_project_only_and_are_not_rewritten() {
        let dir = TestDir::new();
        let project = dir.0.join("project.json");
        let bytes = r#"{"profiles":{"codex":{"agent":"codex","model":"custom"}}}"#;
        std::fs::write(&project, bytes).unwrap();
        let config = Config::load_layers(&dir.0.join("missing-global.json"), &project).unwrap();
        assert_eq!(config.profile_source("codex", &BTreeMap::new()), "project");
        assert_eq!(std::fs::read_to_string(project).unwrap(), bytes);
    }
    #[test]
    fn layers_preserve_sparse_files_and_reload_each_scope_independently() {
        let dir = TestDir::new();
        let global = dir.0.join("global.json");
        let project = dir.0.join("project.json");
        let global_bytes = r#"{"max_workers":9,"notify":{"waiting":false}}"#;
        let project_bytes = r#"{"stuck_after_min":3}"#;
        std::fs::write(&global, global_bytes).unwrap();
        std::fs::write(&project, project_bytes).unwrap();
        let config = super::Config::load_layers(&global, &project).unwrap();
        assert_eq!(config.max_workers, 9);
        assert_eq!(config.stuck_after_min, 3);
        assert!(!config.notify.waiting);
        assert!(config.notify.stuck);
        assert_eq!(std::fs::read_to_string(&global).unwrap(), global_bytes);
        assert_eq!(std::fs::read_to_string(&project).unwrap(), project_bytes);

        std::fs::write(&global, "broken").unwrap();
        std::fs::write(&project, r#"{"max_workers":4}"#).unwrap();
        let config = config.reload_layers(&global, &project);
        assert_eq!(config.max_workers, 4);
        assert!(!config.notify.waiting);
        assert_eq!(config.layers.errors.len(), 1);
        assert!(config.layers.errors[0].contains("global.json"));
        std::fs::write(&global, r#"{"max_workers":12}"#).unwrap();
        std::fs::remove_file(&project).unwrap();
        let config = config.reload_layers(&global, &project);
        assert_eq!(config.max_workers, 12);
        assert!(config.layers.errors.is_empty());
        assert!(config.notify.waiting);
        std::fs::write(&global, r#"{"max_workers":0}"#).unwrap();
        let config = config.reload_layers(&global, &project);
        assert_eq!(config.max_workers, 12);
        assert_eq!(config.layers.errors.len(), 1);
    }

    #[test]
    fn missing_layers_use_defaults_and_broken_global_is_reported_without_writing() {
        let dir = TestDir::new();
        let global = dir.0.join("global.json");
        let project = dir.0.join("project.json");
        let config = super::Config::load_layers(&global, &project).unwrap();
        assert_eq!(config.max_workers, 6);
        assert!(!global.exists() && !project.exists());
        std::fs::write(&global, "[]").unwrap();
        let config = super::Config::load_layers(&global, &project).unwrap();
        assert_eq!(config.max_workers, 6);
        assert_eq!(config.layers.errors.len(), 1);
    }

    #[test]
    fn worktree_setup_defaults_and_config_round_trip() {
        let mut config: super::Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.worktree_setup_timeout, 600);
        assert!(config.worktree_setup.is_none());
        config.worktree_setup = Some("npm ci && codegraph sync".into());
        config.worktree_setup_timeout = 120;
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["worktree_setup"], "npm ci && codegraph sync");
        assert_eq!(saved["worktree_setup_timeout"], 120);
        config.worktree_setup_timeout = 0;
        assert!(
            config
                .validate(&std::collections::BTreeMap::new())
                .unwrap_err()
                .to_string()
                .contains("worktree_setup_timeout")
        );
    }
    use super::*;

    #[test]
    fn settle_cleanup_defaults_to_worktree_and_rejects_unknown_modes() {
        assert_eq!(Config::default().settle_cleanup, SettleCleanup::Worktree);
        assert_eq!(
            serde_json::from_str::<Config>("{}").unwrap().settle_cleanup,
            SettleCleanup::Worktree
        );
        for mode in ["keep", "worktree"] {
            let config: Config =
                serde_json::from_value(serde_json::json!({"settle_cleanup": mode})).unwrap();
            assert_eq!(
                serde_json::to_value(config).unwrap()["settle_cleanup"],
                mode
            );
        }
        assert!(serde_json::from_str::<Config>(r#"{"settle_cleanup":"delete"}"#).is_err());
    }

    #[test]
    fn max_workers_defaults_round_trips_and_rejects_limits_below_one() {
        assert_eq!(Config::default().max_workers, 6);
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap().max_workers, 6);
        for limit in [1, 3, 12] {
            let config: Config = serde_json::from_value(serde_json::json!({
                "max_workers": limit
            }))
            .unwrap();
            assert_eq!(config.max_workers, limit);
            assert_eq!(serde_json::to_value(&config).unwrap()["max_workers"], limit);
            assert!(!config.extra.contains_key("max_workers"));
            config.validate(&BTreeMap::new()).unwrap();
        }
        for value in ["0", "-1", "1.5", "null", "\"6\""] {
            assert!(
                serde_json::from_str::<Config>(&format!("{{\"max_workers\":{value}}}")).is_err()
            );
        }
        let config = Config {
            max_workers: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(&BTreeMap::new()).unwrap_err().to_string(),
            "max_workers must be at least 1"
        );
    }

    #[test]
    fn hibernation_modes_and_restore_limit_round_trip() {
        for mode in ["pause", "close", "off"] {
            let config: Config = serde_json::from_value(serde_json::json!({
                "hibernate": mode, "restore_limit": 3, "hibernate_root": true,
                "hibernate_after_min": 7, "orchestrator": null,
                "notify": {"waiting": false, "stuck": true, "done": true}
            }))
            .unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["hibernate"], mode);
            assert_eq!(saved["restore_limit"], 3);
            assert_eq!(saved["hibernate_root"], true);
            assert_eq!(saved["hibernate_after_min"], 7);
            assert!(config.validate(&BTreeMap::new()).is_ok());
        }
        let old: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(old.hibernate, Hibernate::Pause);
        assert_eq!(old.restore_limit, 8);
        assert!(serde_json::from_str::<Config>(r#"{"hibernate":"invalid"}"#).is_err());
    }

    #[test]
    fn auto_recovery_defaults_and_previous_reviewers_round_trip() {
        let expected = serde_json::json!({
            "delivery_retries": 3,
            "delivery_retry_after_s": 60,
            "rereview_on_idle": true,
            "stale_working_after_s": 60,
            "agent_error_wait_s": [60, 120, 300, 600, 900],
            "agent_error_retries": 12,
            "check_main_on_failure": true
        });
        for config in [
            Config::default(),
            serde_json::from_str::<Config>("{}").unwrap(),
            Config::from_layers(serde_json::json!({}), serde_json::json!({})).unwrap(),
        ] {
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["recovery"], expected);
            assert_eq!(saved["review"]["previous_reviewers"], "hibernate");
            let restored: Config = serde_json::from_value(saved).unwrap();
            assert_eq!(restored.recovery, config.recovery);
            assert_eq!(
                restored.review.previous_reviewers,
                PreviousReviewers::Hibernate
            );
        }
    }

    #[test]
    fn auto_recovery_layers_defaults_then_global_then_project() {
        let global = serde_json::json!({
            "recovery": {
                "delivery_retries": 8,
                "delivery_retry_after_s": 30,
                "rereview_on_idle": false,
                "stale_working_after_s": 40,
                "agent_error_wait_s": [10, 20],
                "agent_error_retries": 4,
                "check_main_on_failure": false
            },
            "review": {"previous_reviewers": "close"}
        });
        let inherited = Config::from_layers(global.clone(), serde_json::json!({})).unwrap();
        let saved = serde_json::to_value(&inherited).unwrap();
        assert_eq!(saved["recovery"], global["recovery"]);
        assert_eq!(
            inherited.review.previous_reviewers,
            PreviousReviewers::Close
        );

        let project = serde_json::json!({
            "recovery": {
                "delivery_retries": 0,
                "agent_error_wait_s": [5],
                "agent_error_retries": null
            },
            "review": {"previous_reviewers": "hibernate"}
        });
        let config = Config::from_layers(global.clone(), project.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&config).unwrap()["recovery"],
            serde_json::json!({
                "delivery_retries": 0,
                "delivery_retry_after_s": 30,
                "rereview_on_idle": false,
                "stale_working_after_s": 40,
                "agent_error_wait_s": [5],
                "agent_error_retries": null,
                "check_main_on_failure": false
            })
        );
        assert_eq!(
            config.review.previous_reviewers,
            PreviousReviewers::Hibernate
        );
        assert_eq!(config.layers.global, global);
        assert_eq!(config.layers.project, project);

        let config = Config::from_layers(
            serde_json::json!({"recovery": {"delivery_retries": 7}}),
            serde_json::json!({"recovery": {"rereview_on_idle": false}}),
        )
        .unwrap();
        assert_eq!(
            config.recovery,
            AutoRecovery {
                delivery_retries: 7,
                rereview_on_idle: false,
                ..Default::default()
            }
        );
        let config = Config::from_layers(serde_json::json!({}), global).unwrap();
        assert_eq!(config.recovery, inherited.recovery);
        assert_eq!(config.review.previous_reviewers, PreviousReviewers::Close);
    }

    #[test]
    fn auto_recovery_accepts_limits_and_unlimited_agent_retries() {
        for retries in [
            serde_json::json!(0),
            serde_json::json!(12),
            serde_json::Value::Null,
        ] {
            for deliveries in [0, 20] {
                let config = Config::from_layers(
                    serde_json::json!({}),
                    serde_json::json!({"recovery": {
                        "delivery_retries": deliveries,
                        "delivery_retry_after_s": 5,
                        "stale_working_after_s": 10,
                        "agent_error_wait_s": [1],
                        "agent_error_retries": retries
                    }}),
                )
                .unwrap();
                config.validate(&BTreeMap::new()).unwrap();
                let saved = serde_json::to_value(&config).unwrap();
                assert_eq!(saved["recovery"]["agent_error_retries"], retries);
                let restored: Config = serde_json::from_value(saved).unwrap();
                assert_eq!(restored.recovery, config.recovery);
            }
        }
    }

    #[test]
    fn auto_recovery_invalid_values_report_config_issues_in_both_scopes() {
        use serde_json::json;
        let cases = [
            (
                "recovery",
                "delivery_retries",
                vec![json!(21)],
                "between 0 and 20",
            ),
            (
                "recovery",
                "delivery_retries",
                vec![json!(-1), json!(1.5), json!("3"), json!(null), json!(true)],
                "must be",
            ),
            (
                "recovery",
                "delivery_retry_after_s",
                vec![json!(0), json!(4)],
                "at least 5",
            ),
            (
                "recovery",
                "delivery_retry_after_s",
                vec![json!(-1), json!(5.5), json!("60"), json!(null)],
                "must be",
            ),
            (
                "recovery",
                "stale_working_after_s",
                vec![json!(0), json!(9)],
                "at least 10",
            ),
            (
                "recovery",
                "stale_working_after_s",
                vec![json!(-1), json!(10.5), json!("60"), json!(null)],
                "must be",
            ),
            (
                "recovery",
                "agent_error_wait_s",
                vec![json!([]), json!([0]), json!([60, 0])],
                "non-empty list of positive integers",
            ),
            (
                "recovery",
                "agent_error_wait_s",
                vec![json!([-1]), json!([1.5]), json!(["60"])],
                "must be",
            ),
            (
                "recovery",
                "agent_error_wait_s",
                vec![json!(60), json!(null), json!("60")],
                "non-empty list of positive integers",
            ),
            (
                "recovery",
                "agent_error_retries",
                vec![json!(-1), json!(1.5), json!("12"), json!(false)],
                "must be",
            ),
            (
                "recovery",
                "rereview_on_idle",
                vec![json!(1), json!("true"), json!(null)],
                "boolean",
            ),
            (
                "recovery",
                "check_main_on_failure",
                vec![json!(1), json!("true"), json!(null)],
                "boolean",
            ),
            (
                "review",
                "previous_reviewers",
                vec![json!("pause"), json!("Hibernate"), json!("")],
                "review.previous_reviewers must be `hibernate` or `close`",
            ),
            (
                "review",
                "previous_reviewers",
                vec![json!(null), json!(false), json!(1), json!({"close": null})],
                "review.previous_reviewers must be `hibernate` or `close`",
            ),
        ];
        for (section, key, values, message) in cases {
            for value in values {
                let mut invalid = json!({});
                invalid[section] = json!({});
                invalid[section][key] = value;
                for scope in ["global", "project"] {
                    let dir = TestDir::new();
                    let global = dir.0.join("global.json");
                    let project = dir.0.join("project.json");
                    let path = if scope == "global" { &global } else { &project };
                    let good = r#"{"recovery":{"delivery_retries":7},"review":{"previous_reviewers":"close"}}"#;
                    std::fs::write(path, good).unwrap();
                    let previous = Config::load_layers(&global, &project).unwrap();
                    assert!(previous.layers.issues.is_empty());
                    let bytes = invalid.to_string();
                    std::fs::write(path, &bytes).unwrap();
                    let loaded = previous.reload_layers(&global, &project);
                    assert_eq!(loaded.layers.issues.len(), 1, "{scope}: {invalid}");
                    let issue = &loaded.layers.issues[0];
                    assert_eq!(issue.scope, scope);
                    assert_eq!(issue.path, *path);
                    assert!(issue.can_restore);
                    if key != "rereview_on_idle" && key != "check_main_on_failure" {
                        assert!(issue.message.contains(&format!("{section}.{key}")));
                    }
                    assert!(
                        issue.message.contains(message),
                        "{invalid}: {}",
                        issue.message
                    );
                    assert_eq!(loaded.recovery, previous.recovery);
                    assert_eq!(loaded.review.previous_reviewers, PreviousReviewers::Close);
                    assert_eq!(std::fs::read_to_string(path).unwrap(), bytes);
                    assert!(Config::from_layers(invalid.clone(), json!({})).is_err());
                    assert!(Config::from_layers(json!({}), invalid.clone()).is_err());
                }
            }
        }
    }

    #[test]
    fn legacy_root_settings_load_without_selecting_a_profile() {
        let dir = TestDir::new();
        let global = dir.0.join("global.json");
        let project = dir.0.join("config.json");
        std::fs::write(&global, r#"{"orchestrator":"missing"}"#).unwrap();
        std::fs::write(&project, r#"{"root_role":"missing-too"}"#).unwrap();
        let config = Config::load_layers(&global, &project).unwrap();
        assert!(config.layers.errors.is_empty());
        config.validate(&BTreeMap::new()).unwrap();
        let resolved = config.resolve(&BTreeMap::new(), None, None, None).unwrap();
        assert_eq!(resolved.agent, Agent::Claude);
        assert!(resolved.profile.is_none());
        let defaults = serde_json::to_value(Config::default()).unwrap();
        assert!(defaults.get("orchestrator").is_none());
        assert!(defaults.get("root_role").is_none());
    }

    #[test]
    fn profiles_are_the_new_defaults_and_model_flags_precede_recipe_args() {
        let config = Config::default();
        assert_eq!(config.profiles.len(), 2);
        assert!(!config.review.enabled);
        assert!(!config.review.close_after_verdict);
        assert_eq!(
            config.profiles["claude"].about,
            "Plans, designs and writes specs and docs; no product code"
        );
        for (agent, flag) in [
            (Agent::Claude, Some("--model")),
            (Agent::Codex, Some("-m")),
            (Agent::Smith, Some("--model")),
            (Agent::Shell, None),
        ] {
            let profile = Profile {
                approve_plan: PlanApproval::Inherit,
                review: None,
                computer_use: false,
                agent,
                model: Some("custom-model".into()),
                args: vec!["recipe-arg".into()],
                approval: Approval::Ask,
                about: String::new(),
            };
            let expected: Vec<String> = flag
                .into_iter()
                .flat_map(|f| [f.into(), "custom-model".into()])
                .chain(["recipe-arg".into()])
                .collect();
            assert_eq!(profile_args(&profile).unwrap(), expected);
        }
    }

    #[test]
    fn reviewer_close_defaults_off_and_round_trips_both_values() {
        let mut config: Config =
            serde_json::from_str(r#"{"review":{"enabled":true,"profile":"codex"}}"#).unwrap();
        assert!(!config.review.close_after_verdict);
        for close in [false, true] {
            config.review.close_after_verdict = close;
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["review"]["close_after_verdict"], close);
            let reloaded: Config = serde_json::from_value(saved).unwrap();
            assert_eq!(reloaded.review.close_after_verdict, close);
            assert_eq!(reloaded.review.profile, config.review.profile);
        }
    }

    #[test]
    fn worker_hibernate_on_pass_defaults_on_and_round_trips_both_values() {
        for document in ["{}", r#"{"review":{"enabled":false}}"#] {
            let mut config: Config = serde_json::from_str(document).unwrap();
            assert!(config.review.hibernate_on_pass);
            for enabled in [false, true] {
                config.review.hibernate_on_pass = enabled;
                let saved = serde_json::to_value(&config).unwrap();
                assert_eq!(saved["review"]["hibernate_on_pass"], enabled);
                let reloaded: Config = serde_json::from_value(saved).unwrap();
                assert_eq!(reloaded.review.hibernate_on_pass, enabled);
            }
        }
        assert!(
            serde_json::from_str::<Config>(r#"{"review":{"hibernate_on_pass":"yes"}}"#).is_err()
        );
    }

    #[test]
    fn disabled_profiles_and_review_references_are_validated() {
        let mut config = Config::default();
        let native = BTreeMap::new();
        config.disabled_profiles = vec!["codex:disappeared".into(), "unknown".into()];
        assert!(config.validate(&native).is_ok());
        config.review.enabled = true;
        assert!(config.validate(&native).is_err());
        config.review.profile = Some("codex".into());
        assert!(config.validate(&native).is_ok());
        config.disabled_profiles.push("codex".into());
        assert!(config.validate(&native).is_err());
        let error = config
            .resolve(&native, None, Some("codex"), None)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("profile codex is disabled; enable it in Settings"));
        assert!(
            !config
                .profile_views(&native)
                .iter()
                .find(|p| p.name == "codex")
                .unwrap()
                .enabled
        );
        config.disabled_profiles.clear();
        for model in [
            "",
            " space",
            "has space",
            "line\nbreak",
            "null\0byte",
            "tab\tmodel",
        ] {
            config.profiles.get_mut("codex").unwrap().model = Some(model.into());
            assert!(config.validate(&native).is_err(), "{model:?}");
        }
        config.profiles.get_mut("codex").unwrap().model = Some("provider/model:latest".into());
        assert!(config.validate(&native).is_ok());
        assert!(serde_json::from_str::<Config>(r#"{"review":{"enabled":true,"extra":1}}"#).is_ok());
        let future: Config = serde_json::from_str(r#"{"new_unknown_field":{"nested":1}}"#).unwrap();
        assert!(
            future
                .validate(&native)
                .unwrap_err()
                .to_string()
                .contains("new_unknown_field")
        );
    }

    #[test]
    fn config_validation_rejects_native_writes_and_bad_names() {
        let native = BTreeMap::from([(
            "codex:coder".into(),
            Profile {
                approve_plan: PlanApproval::Inherit,
                review: None,
                computer_use: false,
                agent: Agent::Codex,
                model: None,
                args: vec![],
                approval: Approval::Ask,
                about: String::new(),
            },
        )]);
        let mut config = Config::default();
        let profile = native["codex:coder"].clone();
        for name in ["", " space", "line\nbreak", "codex:coder", "smith:native"] {
            config.profiles = BTreeMap::from([(name.into(), profile.clone())]);
            assert!(config.validate(&native).is_err(), "{name:?}");
        }
        config.profiles = BTreeMap::from([("local".into(), profile)]);
        assert!(config.validate(&native).is_ok());
        config.stuck_after_min = u64::MAX;
        assert!(config.validate(&native).is_err());
    }

    #[test]
    fn config_schema_and_notification_defaults_are_validated() {
        let config: Config = serde_json::from_str("{}").unwrap();
        assert!(config.notify.waiting && config.notify.stuck && !config.notify.done);
        for json in [
            r#"{"worktree_dir":42}"#,
            r#"{"stuck_after_min":-1}"#,
            r#"{"notify":{"waiting":"yes"}}"#,
            r#"{"profiles":{"test":{"agent":"bad/name"}}}"#,
            r#"{"hibernate_root":1}"#,
            r#"{"profiles":{"test":{"agent":"codex","approval":"never"}}}"#,
        ] {
            assert!(serde_json::from_str::<Config>(json).is_err());
        }
    }

    #[test]
    fn profile_resolution_follows_the_contract_order() {
        let config: Config = serde_json::from_str(
            r#"{
            "profiles": {
                "task": {"agent":"codex","approval":"yolo"},
                "explicit": {"agent":"claude"}
            }
        }"#,
        )
        .unwrap();
        let native = BTreeMap::new();
        let resolve =
            |agent, explicit, task| config.resolve(&native, agent, explicit, task).unwrap();
        assert_eq!(
            resolve(Some(Agent::Shell), Some("explicit"), Some("task")).agent,
            Agent::Shell
        );
        assert_eq!(
            resolve(None, Some("explicit"), Some("task"))
                .profile
                .as_deref(),
            Some("explicit")
        );
        let task = resolve(None, None, Some("task"));
        assert_eq!(task.agent, Agent::Codex);
        assert_eq!(task.approval, Approval::Auto);
        assert_eq!(resolve(None, None, None).agent, Agent::Claude);
        assert!(resolve(None, None, None).profile.is_none());
        assert!(
            config
                .resolve(&native, None, Some("missing"), None)
                .is_err()
        );
        let mut native = BTreeMap::new();
        native.insert(
            "codex:coder".into(),
            Profile {
                approve_plan: PlanApproval::Inherit,
                review: None,
                computer_use: false,
                agent: Agent::Codex,
                model: None,
                args: vec!["-p".into(), "coder".into()],
                approval: Approval::Ask,
                about: "Native".into(),
            },
        );
        assert_eq!(
            config
                .resolve(&native, None, Some("codex:coder"), None)
                .unwrap()
                .args,
            ["-p", "coder"]
        );
    }
}
