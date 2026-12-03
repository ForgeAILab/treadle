use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckSettings {
    pub max_parallel: usize,
}
impl Default for CheckSettings {
    fn default() -> Self {
        Self { max_parallel: 2 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MergeSettings {
    pub auto: String,
    pub check: Option<MergeChecks>,
    pub check_timeout: u64,
    pub resolve_timeout: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
impl Default for MergeSettings {
    fn default() -> Self {
        Self {
            auto: "off".into(),
            check: None,
            check_timeout: 1800,
            resolve_timeout: 600,
            extra: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MergeChecks {
    Command(String),
    Scoped(Vec<MergeCheck>),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeCheck {
    pub paths: Vec<String>,
    pub run: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
impl MergeCheck {
    pub fn validate(&self) -> Result<(), String> {
        if self.paths.is_empty() {
            return Err("Enter at least one path pattern".into());
        }
        let mut builder = ignore::overrides::OverrideBuilder::new(".");
        for pattern in &self.paths {
            builder.add(pattern).map_err(|error| error.to_string())?;
        }
        builder.build().map_err(|error| error.to_string())?;
        if self.run.trim().is_empty() {
            return Err("Enter a check command".into());
        }
        Ok(())
    }
}
impl MergeSettings {
    pub fn entries(&self) -> Vec<MergeCheck> {
        match &self.check {
            None => vec![],
            Some(MergeChecks::Scoped(entries)) => entries.clone(),
            Some(MergeChecks::Command(run)) => vec![MergeCheck {
                paths: vec!["**".into()],
                run: run.clone(),
                extra: BTreeMap::new(),
            }],
        }
    }
}
