use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notify {
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
    pub waiting: bool,
    pub stuck: bool,
    pub done: bool,
    pub hold: bool,
}
impl Default for Notify {
    fn default() -> Self {
        Self {
            extra: BTreeMap::new(),
            waiting: true,
            stuck: true,
            done: false,
            hold: true,
        }
    }
}

#[cfg(test)]
mod notify_tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn hold_defaults_to_true_and_false_round_trips_with_other_keys() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"notify": {"done": true}}),
        ] {
            let config: Config = serde_json::from_value(value).unwrap();
            assert!(config.notify.hold);
        }
        let notify: Notify = serde_json::from_value(serde_json::json!({
            "hold": false, "waiting": false, "stuck": true, "done": true, "future": 42
        }))
        .unwrap();
        assert!(!notify.hold);
        let value = serde_json::to_value(&notify).unwrap();
        assert_eq!(value["hold"], false);
        assert_eq!(value["future"], 42);
        assert_eq!(serde_json::from_value::<Notify>(value).unwrap(), notify);
    }

    #[test]
    fn hold_row_uses_the_same_path_for_scoped_writes_and_reset() {
        assert_eq!(
            Config::row_path("notify-hold"),
            Some(vec!["notify".into(), "hold".into()])
        );
        assert_eq!(
            Config::row_value(
                &serde_json::json!({"notify": {"hold": false}}),
                "notify-hold"
            ),
            Some(&serde_json::json!(false))
        );
        let mut config = Config::default();
        config.notify.hold = false;
        config.notify.waiting = false;
        assert!(config.modified("notify-hold"));
        assert!(config.reset("notify-hold"));
        assert!(config.notify.hold);
        assert!(!config.notify.waiting);
    }

    #[test]
    fn hold_reads_raw_layers_when_the_daemons_typed_config_omits_the_key() {
        for (global, project, expected) in [
            (serde_json::json!({}), serde_json::json!({}), true),
            (
                serde_json::json!({"notify":{"hold":false}}),
                serde_json::json!({}),
                false,
            ),
            (
                serde_json::json!({"notify":{"hold":false}}),
                serde_json::json!({"notify":{"hold":true}}),
                true,
            ),
            (
                serde_json::json!({"notify":{"hold":true}}),
                serde_json::json!({"notify":{"hold":false}}),
                false,
            ),
        ] {
            let config: Config = serde_json::from_value(serde_json::json!({
                "notify":{"waiting":false,"stuck":true,"done":true},
                "_layers":{
                    "global":global,"project":project,"global_effective":{},
                    "global_path":"/fixture/global.json","project_path":"/fixture/project.json","errors":[]
                }
            })).unwrap();
            assert_eq!(config.hold_updates(), expected);
            assert_eq!(
                config.global_config().hold_updates(),
                global
                    .pointer("/notify/hold")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
            );
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub computer_use: bool,
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "ask")]
    pub approval: String,
    #[serde(default)]
    pub about: String,
}
pub(super) fn ask() -> String {
    "ask".into()
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Requests {
    pub approve_plan: bool,
}

pub(crate) fn plan_default(config: &Config, profile: Option<&str>) -> bool {
    match profile
        .and_then(|name| config.profiles.get(name))
        .and_then(|profile| profile.extra.get("approve_plan"))
        .and_then(|value| value.as_str())
    {
        Some("on") => true,
        Some("off") => false,
        _ => config.requests.approve_plan,
    }
}

#[path = "../../../src/collisions/settings.rs"]
pub(super) mod collision_settings;

impl collision_settings::Mode {
    pub(super) fn value(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Show => "show",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub archive: Archive,
    pub collisions: collision_settings::Config,
    pub memory: crate::memory_model::Settings,
    pub requests: Requests,
    pub merge: MergeSettings,
    pub checks: super::merge_model::CheckSettings,
    pub workspaces: WorkspaceCommands,
    #[serde(skip_serializing_if = "AgentEnv::is_empty")]
    pub agent_env: AgentEnv,
    #[serde(rename = "_global", skip_serializing_if = "std::ops::Not::not")]
    pub global: bool,
    #[serde(rename = "_layers", skip_serializing_if = "Option::is_none")]
    pub layers: Option<Layers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_setup: Option<String>,
    pub worktree_setup_timeout: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
    pub review: Review,
    pub disabled_profiles: Vec<String>,
    pub profiles: BTreeMap<String, Profile>,
    pub allow_yolo: bool,
    pub max_workers: usize,
    pub stuck_after_min: u64,
    pub hibernate_after_min: u64,
    pub hibernate: Hibernate,
    pub restore_limit: usize,
    pub hibernate_root: bool,
    pub notify: Notify,
    #[serde(
        default,
        deserialize_with = "crate::terminal_colors::deserialize_or_default"
    )]
    pub terminal: crate::terminal_colors::TerminalSettings,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            archive: Archive::default(),
            collisions: Default::default(),
            memory: Default::default(),
            requests: Requests::default(),
            merge: MergeSettings::default(),
            checks: Default::default(),
            global: false,
            workspaces: WorkspaceCommands::default(),
            agent_env: AgentEnv::default(),
            layers: None,
            worktree_dir: None,
            worktree_setup: None,
            worktree_setup_timeout: 600,
            extra: BTreeMap::new(),
            review: Review::default(),
            disabled_profiles: vec![],
            profiles: BTreeMap::new(),
            allow_yolo: false,
            max_workers: 6,
            stuck_after_min: 10,
            hibernate_after_min: 60,
            hibernate: Hibernate::Pause,
            restore_limit: 8,
            hibernate_root: false,
            notify: Notify::default(),
            terminal: Default::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Archive {
    pub limit_mb: u32,
}

impl Default for Archive {
    fn default() -> Self {
        Self { limit_mb: 1024 }
    }
}

/// `agent_env` name patterns; kept so a save round-trips them. No settings UI edits them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceCommands {
    pub run: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layers {
    pub(super) global: serde_json::Value,
    pub(super) project: serde_json::Value,
    pub(super) global_effective: serde_json::Value,
    pub(super) global_path: PathBuf,
    pub(super) project_path: PathBuf,
    pub(super) errors: Vec<String>,
    #[serde(default)]
    pub(super) issues: Vec<recovery::Issue>,
    #[serde(default)]
    pub(super) project_effective: Option<serde_json::Value>,
}

impl Config {
    pub(super) fn scoped(&self, global: bool) -> Self {
        let Some(layers) = &self.layers else {
            return self.clone();
        };
        if global {
            return self.global_config();
        }
        if let Some(value) = &layers.project_effective
            && let Ok(mut config) = serde_json::from_value::<Self>(value.clone())
        {
            config.layers = self.layers.clone();
            return config;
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
        let mut value = layers.global_effective.clone();
        merge(&mut value, &layers.project);
        value["terminal"] = layers.global_effective["terminal"].clone();
        let mut config: Self = serde_json::from_value(value).expect("effective configuration");
        config.layers = self.layers.clone();
        config
    }
    pub(super) fn global_config(&self) -> Self {
        let Some(layers) = &self.layers else {
            return self.clone();
        };
        let mut config: Self =
            serde_json::from_value(layers.global_effective.clone()).expect("global configuration");
        config.global = true;
        config.layers = self.layers.clone();
        config
    }

    pub(super) fn profile_source(&self, name: &str) -> &str {
        let Some(layers) = &self.layers else {
            return "project";
        };
        if !self.global && layers.project["profiles"].get(name).is_some() {
            if layers.global["profiles"].get(name).is_some() {
                "override"
            } else {
                "project"
            }
        } else {
            "global"
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hibernate {
    #[default]
    Pause,
    Close,
    Off,
}

impl Hibernate {
    pub(super) fn value(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Close => "close",
            Self::Off => "off",
        }
    }
    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Pause => "Resumes instantly and keeps the agent in memory.",
            Self::Close => "Frees memory. Reopening the saved session takes longer.",
            Self::Off => "Manual Hibernate still closes the agent.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub human: String,
    pub auto_fix: bool,
    pub auto_fix_rounds: u8,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
    pub enabled: bool,
    pub profile: Option<String>,
    pub instructions: Option<String>,
    pub close_after_verdict: bool,
    pub hibernate_on_pass: bool,
}

impl Default for Review {
    fn default() -> Self {
        Self {
            human: "off".into(),
            auto_fix: true,
            auto_fix_rounds: 2,
            extra: BTreeMap::new(),
            enabled: false,
            profile: None,
            instructions: None,
            close_after_verdict: false,
            hibernate_on_pass: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct NativeProfile {
    pub name: String,
    pub source: String,
    #[serde(default)]
    pub native_source: Option<String>,
    pub agent: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub config_path: Option<String>,
    pub approval: String,
    pub about: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
}
impl NativeProfile {
    pub(super) fn editable(&self) -> bool {
        matches!(
            self.source.as_str(),
            "treadle" | "global" | "project" | "override"
        )
    }

    pub(super) fn config_location(&self) -> &str {
        self.config_path
            .as_deref()
            .unwrap_or("Config path unavailable")
    }
}

fn enabled() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Models {
    claude: Vec<String>,
    codex: Vec<String>,
    smith: Vec<String>,
}

pub(super) fn agent_label(agent: &str) -> &str {
    match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "smith" => "Smith",
        _ => agent,
    }
}

impl Models {
    pub(super) fn for_agent(&self, agent: &str) -> &[String] {
        match agent {
            "claude" => &self.claude,
            "codex" => &self.codex,
            "smith" => &self.smith,
            _ => &[],
        }
    }
}

impl Config {
    pub(super) fn local_review_instructions(&self) -> Option<&str> {
        let text = if let Some(layers) = &self.layers {
            Self::row_value(
                if self.global {
                    &layers.global
                } else {
                    &layers.project
                },
                "review-instructions",
            )
            .and_then(serde_json::Value::as_str)
        } else {
            self.review.instructions.as_deref()
        };
        text.map(str::trim).filter(|text| !text.is_empty())
    }

    pub(crate) fn hold_updates(&self) -> bool {
        let Some(layers) = &self.layers else {
            return self.notify.hold;
        };
        let global = layers
            .global
            .pointer("/notify/hold")
            .and_then(|value| value.as_bool());
        let project = (!self.global)
            .then(|| {
                layers
                    .project
                    .pointer("/notify/hold")
                    .and_then(|value| value.as_bool())
            })
            .flatten();
        project.or(global).unwrap_or(self.notify.hold)
    }

    pub(super) fn row_path(id: &str) -> Option<Vec<String>> {
        let path: &[&str] = match id {
            "archive-limit" => &["archive", "limit_mb"],
            "memory-track" => &["memory", "track_in_git"],
            "requests-approve-plan" => &["requests", "approve_plan"],
            "collisions-mode" => &["collisions", "mode"],
            "collisions-ignore" => &["collisions", "ignore"],
            "merge-auto" => &["merge", "auto"],
            "merge-checks" => &["merge", "check"],
            "merge-check-timeout" => &["merge", "check_timeout"],
            "checks-max-parallel" => &["checks", "max_parallel"],
            "merge-resolve-timeout" => &["merge", "resolve_timeout"],
            "review-enabled" => &["review", "enabled"],
            "review-human" => &["review", "human"],
            "review-profile" => &["review", "profile"],
            "review-instructions" => &["review", "instructions"],
            "review-close-after-verdict" => &["review", "close_after_verdict"],
            "review-hibernate-on-pass" => &["review", "hibernate_on_pass"],
            "review-auto-fix" => &["review", "auto_fix"],
            "review-auto-fix-rounds" => &["review", "auto_fix_rounds"],
            "max-workers" => &["max_workers"],
            "hibernate-mode" => &["hibernate"],
            "Mark stuck after" => &["stuck_after_min"],
            "Hibernate finished after" => &["hibernate_after_min"],
            "allow-yolo" => &["allow_yolo"],
            "notify-waiting" => &["notify", "waiting"],
            "notify-stuck" => &["notify", "stuck"],
            "notify-done" => &["notify", "done"],
            "notify-hold" => &["notify", "hold"],
            "worktree-folder" => &["worktree_dir"],
            "worktree-setup" => &["worktree_setup"],
            "workspace-run" => &["workspaces", "run"],
            "worktree-setup-timeout" => &["worktree_setup_timeout"],
            _ => return id.strip_prefix("file-").map(|key| vec![key.to_owned()]),
        };
        Some(path.iter().map(|key| (*key).to_owned()).collect())
    }

    pub(super) fn row_overridden(&self, id: &str) -> bool {
        let Some(layers) = &self.layers else {
            return false;
        };
        Self::row_value(&layers.project, id).is_some()
    }

    pub(super) fn row_value<'a>(
        value: &'a serde_json::Value,
        id: &str,
    ) -> Option<&'a serde_json::Value> {
        Self::row_path(id)?
            .iter()
            .try_fold(value, |value, key| value.get(key))
    }

    pub(super) fn reset(&mut self, id: &str) -> bool {
        if let Some(field) = id.strip_prefix("terminal-") {
            return terminal::reset(&mut self.terminal, field);
        }
        let default = if !self.global && self.layers.is_some() {
            self.global_config()
        } else {
            Self::default()
        };
        match id {
            "archive-limit" => self.archive.limit_mb = default.archive.limit_mb,
            "memory-track" => self.memory = default.memory,
            "requests-approve-plan" => self.requests.approve_plan = default.requests.approve_plan,
            "collisions-mode" => self.collisions.mode = default.collisions.mode,
            "collisions-ignore" => self.collisions.ignore = default.collisions.ignore,
            "merge-auto" => self.merge.auto = default.merge.auto,
            "merge-checks" => self.merge.check = default.merge.check,
            "merge-check-timeout" => self.merge.check_timeout = default.merge.check_timeout,
            "checks-max-parallel" => self.checks.max_parallel = default.checks.max_parallel,
            "merge-resolve-timeout" => self.merge.resolve_timeout = default.merge.resolve_timeout,
            "review-enabled" => self.review.enabled = default.review.enabled,
            "review-human" => self.review.human = default.review.human,
            "review-profile" => self.review.profile = default.review.profile,
            "review-instructions" => self.review.instructions = None,
            "review-close-after-verdict" => {
                self.review.close_after_verdict = default.review.close_after_verdict
            }
            "review-hibernate-on-pass" => {
                self.review.hibernate_on_pass = default.review.hibernate_on_pass
            }
            "review-auto-fix" => self.review.auto_fix = default.review.auto_fix,
            "review-auto-fix-rounds" => {
                self.review.auto_fix_rounds = default.review.auto_fix_rounds
            }
            "max-workers" => self.max_workers = default.max_workers,
            "hibernate-mode" => self.hibernate = default.hibernate,
            "Mark stuck after" => self.stuck_after_min = default.stuck_after_min,
            "Hibernate finished after" => self.hibernate_after_min = default.hibernate_after_min,
            "allow-yolo" => self.allow_yolo = default.allow_yolo,
            "notify-waiting" => self.notify.waiting = default.notify.waiting,
            "notify-stuck" => self.notify.stuck = default.notify.stuck,
            "notify-done" => self.notify.done = default.notify.done,
            "notify-hold" => self.notify.hold = default.hold_updates(),
            "worktree-folder" => self.worktree_dir = default.worktree_dir,
            "worktree-setup" => self.worktree_setup = default.worktree_setup,
            "workspace-run" => self.workspaces.run = default.workspaces.run,
            "worktree-setup-timeout" => {
                self.worktree_setup_timeout = default.worktree_setup_timeout
            }
            _ => {
                if let Some(key) = id.strip_prefix("file-") {
                    let defaults = serde_json::to_value(default).unwrap();
                    if let Some(value) = defaults.get(key) {
                        let mut config = serde_json::to_value(&*self).unwrap();
                        config[key] = value.clone();
                        *self = serde_json::from_value(config).unwrap();
                        return true;
                    }
                }
                return false;
            }
        }
        true
    }

    pub(super) fn modified(&self, id: &str) -> bool {
        if let Some(layers) = &self.layers
            && Self::row_path(id).is_some()
        {
            return Self::row_value(
                if self.global {
                    &layers.global
                } else {
                    &layers.project
                },
                id,
            )
            .is_some();
        }
        let mut reset = self.clone();
        reset.reset(id) && reset != *self
    }

    pub(super) fn profile_enabled(&self, name: &str) -> bool {
        !self
            .disabled_profiles
            .iter()
            .any(|disabled| disabled == name)
    }

    pub(super) fn set_profile_enabled(
        &mut self,
        name: &str,
        enabled: bool,
    ) -> Result<(), &'static str> {
        if enabled {
            self.disabled_profiles.retain(|disabled| disabled != name);
        } else if self.profile_enabled(name) {
            self.disabled_profiles.push(name.into());
        }
        Ok(())
    }

    pub(super) fn repair_review(&mut self, native: &[NativeProfile]) -> Option<String> {
        let profiles = self.profile_catalog(native);
        let valid = |name: &str| profiles.iter().any(|p| p.name == name && p.enabled);
        let needs_profile = self.review.enabled && self.review.human != "instead_of_agent"
            || self.review.profile.is_some();
        if !needs_profile || self.review.profile.as_deref().is_some_and(valid) {
            return None;
        }
        self.review.profile = crate::profile_fallback::best(
            profiles
                .iter()
                .map(|p| (p.name.as_str(), p.agent == "claude", p.enabled)),
        );
        if let Some(name) = &self.review.profile {
            Some(format!("Using {name}"))
        } else {
            self.review.enabled = false;
            Some("Review is off until a profile is enabled.".into())
        }
    }

    pub(super) fn profile_catalog(&self, native: &[NativeProfile]) -> Vec<NativeProfile> {
        let mut profiles: BTreeMap<_, _> = native
            .iter()
            .cloned()
            .map(|profile| (profile.name.clone(), profile))
            .collect();
        for (name, profile) in &self.profiles {
            profiles.insert(
                name.clone(),
                NativeProfile {
                    name: name.clone(),
                    source: self.profile_source(name).into(),
                    native_source: None,
                    agent: profile.agent.clone(),
                    model: profile.model.clone(),
                    config_path: None,
                    approval: profile.approval.clone(),
                    about: profile.about.clone(),
                    enabled: true,
                },
            );
        }
        profiles
            .into_values()
            .map(|mut profile| {
                profile.enabled = self.profile_enabled(&profile.name);
                profile
            })
            .collect()
    }

    pub(super) fn review_error(&self, native: &[NativeProfile]) -> Option<&'static str> {
        let selected = self.review.profile.as_deref();
        if self.review.enabled && self.review.human != "instead_of_agent" && selected.is_none() {
            Some("Choose a review profile")
        } else if selected.is_some_and(|name| {
            !self.profile_enabled(name)
                || !(self.profiles.contains_key(name)
                    || native.iter().any(|profile| profile.name == name))
        }) {
            Some("Choose an enabled profile")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn collision_settings_share_defaults_and_reset_sparse_project_fields_independently() {
        let mut global = Config::default();
        global.collisions.mode = collision_settings::Mode::Show;
        global.collisions.ignore = vec!["generated/**".into()];
        let effective = serde_json::to_value(&global).unwrap();
        let mut config = global.clone();
        config.layers = Some(Layers {
            global: serde_json::json!({"collisions":{"mode":"show","ignore":["generated/**"]}}),
            project: serde_json::json!({"collisions":{"ignore":[]}}),
            global_effective: effective,
            global_path: "/fixture/global.json".into(),
            project_path: "/fixture/project.json".into(),
            errors: vec![],
            issues: vec![],
            project_effective: None,
        });
        let mut project = config.scoped(false);
        assert_eq!(project.collisions.mode, collision_settings::Mode::Show);
        assert!(project.collisions.ignore.is_empty());
        assert!(project.row_overridden("collisions-ignore"));
        assert!(!project.row_overridden("collisions-mode"));
        assert!(project.reset("collisions-ignore"));
        assert_eq!(project.collisions.ignore, ["generated/**"]);
        assert_eq!(project.collisions.mode, collision_settings::Mode::Show);
        assert_eq!(
            Config::row_path("collisions-mode"),
            Some(vec!["collisions".into(), "mode".into()])
        );
        assert_eq!(
            serde_json::to_value(Config::default()).unwrap()["collisions"],
            serde_json::to_value(collision_settings::Config::default()).unwrap()
        );
    }

    #[test]
    fn global_and_project_catalogs_use_effective_values_and_keep_scope_metadata() {
        let config: super::Config = serde_json::from_value(serde_json::json!({
            "profiles":{"shared":{"agent":"codex","model":"project","computer_use":true},"local":{"agent":"claude"}},
            "_global":false,
            "_layers":{
                "global":{"profiles":{"shared":{"agent":"codex","model":"global","computer_use":true}}},
                "project":{"profiles":{"shared":{"model":"project"},"local":{"agent":"claude"}}},
                "global_effective":{"profiles":{"shared":{"agent":"codex","model":"global","computer_use":true}}},
                "global_path":"/fixture/home/.treadle/config.json", "project_path":"/fixture/project/.treadle/config.json", "errors":[]
            }
        })).unwrap();
        let project = config.profile_catalog(&[]);
        assert_eq!(
            project
                .iter()
                .find(|profile| profile.name == "shared")
                .unwrap()
                .source,
            "override"
        );
        assert_eq!(
            project
                .iter()
                .find(|profile| profile.name == "local")
                .unwrap()
                .source,
            "project"
        );
        let global = config.global_config();
        assert!(global.global);
        assert!(!global.profiles.contains_key("local"));
        assert_eq!(global.profiles["shared"].model.as_deref(), Some("global"));
        assert_eq!(global.profile_catalog(&[])[0].source, "global");
        assert_eq!(global.scoped(false), config);
    }

    #[test]
    fn row_markers_and_reset_follow_raw_layers_even_when_values_equal_defaults() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "max_workers": 6,
            "review": {"enabled": false},
            "_layers": {
                "global": {"max_workers": 3, "notify": {"done": false}},
                "project": {"max_workers": 6, "review": {"enabled": false}},
                "global_effective": {"max_workers": 3, "notify": {"done": false}},
                "global_path": "/home/config.json", "project_path": "/repo/config.json", "errors": []
            }
        })).unwrap();
        assert!(config.row_overridden("max-workers"));
        assert!(config.modified("review-enabled"));
        assert!(!config.row_overridden("notify-done"));
        assert!(!config.modified("notify-done"));
        assert!(config.reset("max-workers"));
        assert_eq!(config.max_workers, 3);
        let mut global = config.global_config();
        assert!(global.modified("notify-done"));
        assert!(!global.modified("review-enabled"));
        assert!(global.reset("max-workers"));
        assert_eq!(global.max_workers, 6);
    }

    #[test]
    fn future_fields_survive_inside_every_config_object() {
        let original = serde_json::json!({
            "notify": {"future_event": {"enabled": true}},
            "review": {"future_policy": ["visual"]},
            "profiles": {"custom": {"agent": "codex", "approval": "ask", "future_launch": {"mode": 2}}},
            "future_root": "kept"
        });
        let mut config: super::Config = serde_json::from_value(original.clone()).unwrap();
        config.max_workers = 8;
        config.profiles.get_mut("custom").unwrap().about = "Edited live".into();
        config.reset("notify-done");
        let saved = serde_json::to_value(config).unwrap();
        for path in [
            "/notify/future_event",
            "/review/future_policy",
            "/profiles/custom/future_launch",
            "/future_root",
        ] {
            assert_eq!(saved.pointer(path), original.pointer(path));
        }
    }

    #[test]
    fn reset_restores_only_the_selected_default_and_retains_unknown_fields() {
        let mut config: super::Config = serde_json::from_value(serde_json::json!({
            "max_workers": 12, "allow_yolo": true, "notify": {"done": true},
            "future": {"enabled": true}, "worktree_dir": "/custom/tasks"
        }))
        .unwrap();
        assert!(config.modified("max-workers"));
        assert!(config.reset("max-workers"));
        assert_eq!(config.max_workers, 6);
        assert!(!config.modified("max-workers"));
        assert!(config.allow_yolo && config.notify.done);
        assert_eq!(config.extra["future"]["enabled"], true);
        assert!(config.reset("notify-done"));
        assert!(!config.notify.done);
        assert!(config.reset("worktree-folder"));
        assert!(config.worktree_dir.is_none());
        assert!(!config.reset("connection-url"));
    }

    #[test]
    fn hidden_config_keys_survive_unrelated_edits_including_absent_selections() {
        let defaults = serde_json::to_value(Config::default()).unwrap();
        assert!(defaults.get("orchestrator").is_none());
        assert!(defaults.get("root_role").is_none());
        for (selected, hibernate) in [(Some("old-profile"), true), (None, false)] {
            let mut draft: Config = serde_json::from_value(serde_json::json!({
                "orchestrator": selected,
                "root_role": "missing-role",
                "hibernate_root": hibernate,
                "agent_env": {"allow": ["FOO_TOKEN"], "block": ["FORGE_*"]},
                "profiles": {"old-profile":{"agent":"claude"}}
            }))
            .unwrap();
            draft.notify.done = true;
            draft.stuck_after_min = 5;
            draft.set_profile_enabled("old-profile", false).unwrap();
            draft.profiles.remove("old-profile");
            assert_eq!(draft.review_error(&[]), None);
            let saved: Config =
                serde_json::from_value(serde_json::to_value(draft).unwrap()).unwrap();
            assert_eq!(saved.extra["orchestrator"], serde_json::json!(selected));
            assert_eq!(saved.extra["root_role"], "missing-role");
            assert_eq!(saved.hibernate_root, hibernate);
            assert_eq!(saved.agent_env.allow, ["FOO_TOKEN"]);
            assert_eq!(saved.agent_env.block, ["FORGE_*"]);
        }
    }

    #[test]
    fn disabling_native_and_custom_profiles_round_trips_without_losing_unknown_names() {
        let mut draft: Config = serde_json::from_value(serde_json::json!({
            "profiles": {"custom": {"agent": "claude", "model": "opus", "about": "Plans"}},
            "disabled_profiles": ["smith:temporarily-missing"]
        }))
        .unwrap();
        draft.set_profile_enabled("custom", false).unwrap();
        draft.set_profile_enabled("codex:native", false).unwrap();
        draft.set_profile_enabled("custom", false).unwrap();
        let saved: Config = serde_json::from_value(serde_json::to_value(&draft).unwrap()).unwrap();
        assert_eq!(saved, draft);
        assert_eq!(
            saved.disabled_profiles,
            ["smith:temporarily-missing", "custom", "codex:native"]
        );
        assert_eq!(saved.profiles["custom"].model.as_deref(), Some("opus"));
        draft.set_profile_enabled("custom", true).unwrap();
        draft.set_profile_enabled("codex:native", true).unwrap();
        assert_eq!(draft.disabled_profiles, ["smith:temporarily-missing"]);
    }

    #[test]
    fn profile_catalog_combines_sources_and_validates_review_choices() {
        let mut config: Config = serde_json::from_value(serde_json::json!({
            "profiles": {"planner": {"agent": "claude", "model": "opus"}, "off": {"agent": "shell"}},
            "disabled_profiles": ["off", "smith:visual"]
        })).unwrap();
        let native: Vec<NativeProfile> = serde_json::from_value(serde_json::json!([
            {"name": "codex:code", "source": "codex", "agent": "codex", "model": null, "approval": "ask", "about": "Code", "enabled": true},
            {"name": "smith:visual", "source": "smith", "agent": "smith", "model": "image-model", "approval": "auto", "about": "Visual", "enabled": false}
        ])).unwrap();
        let catalog = config.profile_catalog(&native);
        assert_eq!(catalog.len(), 4);
        let enabled: Vec<_> = catalog
            .iter()
            .filter(|profile| profile.enabled)
            .map(|profile| profile.name.as_str())
            .collect();
        assert_eq!(enabled, ["codex:code", "planner"]);
        assert_eq!(config.review_error(&native), None);
        config.review.enabled = true;
        assert_eq!(
            config.review_error(&native),
            Some("Choose a review profile")
        );
        config.review.profile = Some("smith:visual".into());
        assert_eq!(
            config.review_error(&native),
            Some("Choose an enabled profile")
        );
        config.review.profile = Some("missing".into());
        assert!(config.review_error(&native).is_some());
        config.review.profile = Some("codex:code".into());
        assert_eq!(config.review_error(&native), None);
        config.set_profile_enabled("smith:visual", true).unwrap();
        assert!(
            config
                .profile_catalog(&native)
                .iter()
                .find(|profile| profile.name == "smith:visual")
                .unwrap()
                .enabled
        );
    }
}
