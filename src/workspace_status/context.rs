use super::ColourRole;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitAction {
    #[serde(default)]
    pub cancel: bool,
    pub task: String,
    pub after: String,
    pub enabled: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceContext {
    #[serde(default)]
    pub shared_part: Option<SharedPart>,
    #[serde(default)]
    pub resolve_base: Option<String>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default)]
    pub resolve_pending: bool,
    #[serde(default)]
    pub peer_landed: bool,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub told_at: Option<u64>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub told_fingerprint: Option<String>,
    #[serde(default)]
    pub tell: bool,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub location: String,
    pub text: String,
    pub summary: String,
    pub full: String,
    pub detail: String,
    #[serde(default)]
    pub tooltip: String,
    pub colour: ColourRole,
    pub peer: Option<String>,
    #[serde(default)]
    pub peer_name: Option<String>,
    pub wait: Option<WaitAction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedPart {
    pub branch: String,
    pub commit: String,
    pub base_task: String,
    pub state: String,
    pub summary: String,
    pub log: String,
}

impl SharedPart {
    pub fn label(&self) -> &'static str {
        match self.state.as_str() {
            "checking" => "Resolving: checking shared part",
            "ready" => "Shared part ready: merge it",
            "lost" => "Shared part lost",
            "done" => "Shared part done",
            "cancelled" => "Shared part cancelled",
            _ => "Shared part needs a hand",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionRisk {
    MergeTree,
    Hunks,
    Clean,
    Pending,
    Unavailable,
}

impl CollisionRisk {
    pub fn conflict(self) -> bool {
        matches!(self, Self::MergeTree | Self::Hunks)
    }
    fn short(self) -> &'static str {
        match self {
            Self::MergeTree | Self::Hunks => "Will conflict",
            Self::Clean => "Same file; merges cleanly",
            Self::Pending => "Overlap check pending",
            Self::Unavailable => "Overlap check unavailable",
        }
    }
    fn detail(self) -> &'static str {
        match self {
            Self::MergeTree => "Will conflict: Git reports a conflict.",
            Self::Hunks => "Will conflict: overlapping hunks.",
            Self::Clean => "Same file; merges cleanly.",
            Self::Pending => "Overlap check pending.",
            Self::Unavailable => "Overlap check unavailable.",
        }
    }
    fn colour(self) -> ColourRole {
        if matches!(self, Self::MergeTree | Self::Hunks) {
            ColourRole::Amber
        } else {
            ColourRole::Muted
        }
    }
}

#[derive(Clone, Debug)]
pub struct CollisionPlace {
    pub path: String,
    pub function: Option<String>,
    pub line: u32,
    pub summary: String,
    pub risk: CollisionRisk,
}

#[derive(Clone, Debug)]
pub struct CollisionFact {
    pub peer: String,
    /// Sidebar display name; `peer` remains the task id for actions.
    pub title: String,
    pub locations: Vec<CollisionPlace>,
    pub primary: Option<CollisionPlace>,
    pub paths: Vec<String>,
    pub risk: CollisionRisk,
    pub problem: Option<String>,
    pub branch: String,
    pub head: String,
    pub dirty: bool,
    pub wait: Option<WaitAction>,
}

#[derive(Clone, Debug)]
pub enum RadarIssue {
    Pending,
    Unavailable(String),
}

fn short_paths(paths: BTreeSet<String>) -> BTreeMap<String, String> {
    paths
        .iter()
        .map(|path| {
            let parts: Vec<_> = path.split('/').collect();
            let mut label = path.clone();
            for depth in 1..=parts.len() {
                let suffix = parts[parts.len() - depth..].join("/");
                let collides = paths.iter().any(|other| {
                    other != path && (other == &suffix || other.ends_with(&format!("/{suffix}")))
                });
                if !collides {
                    label = suffix;
                    break;
                }
            }
            (path.clone(), label)
        })
        .collect()
}

fn location(place: &CollisionPlace, path: &str) -> String {
    if let Some(function) = &place.function {
        format!("{function} ({path})")
    } else if place.line > 0 {
        format!("{path}:{}", place.line)
    } else {
        path.into()
    }
}

pub(super) fn format(facts: &[CollisionFact], issue: Option<&RadarIssue>) -> Vec<WorkspaceContext> {
    let labels = short_paths(
        facts
            .iter()
            .flat_map(|fact| {
                fact.paths
                    .iter()
                    .cloned()
                    .chain(fact.locations.iter().map(|place| place.path.clone()))
            })
            .collect(),
    );
    let mut contexts = Vec::new();
    for fact in facts {
        let fallback = fact.paths.first().map(|path| CollisionPlace {
            path: path.clone(),
            function: None,
            line: 0,
            summary: String::new(),
            risk: fact.risk,
        });
        let Some(primary) = fact
            .primary
            .as_ref()
            .filter(|place| place.risk == fact.risk)
            .or_else(|| fact.locations.iter().find(|place| place.risk == fact.risk))
            .or(fact.locations.first())
            .or(fallback.as_ref())
        else {
            continue;
        };
        let label = labels
            .get(&primary.path)
            .map(String::as_str)
            .unwrap_or(&primary.path);
        let text = format!("Overlaps {} in {}", fact.title, location(primary, label));
        let full = format!(
            "Overlaps {} in {}",
            fact.title,
            location(primary, &primary.path)
        );
        let mut lines = vec![full.clone(), fact.risk.detail().into()];
        if let Some(problem) = &fact.problem {
            lines.push(problem.clone());
        }
        lines.push(fact.title.clone());
        let mut shown = BTreeSet::new();
        for place in &fact.locations {
            shown.insert(place.path.as_str());
            lines.push(format!(
                "{}: {} {}",
                location(place, &place.path),
                place.risk.short(),
                place.summary
            ));
        }
        for path in &fact.paths {
            if !shown.contains(path.as_str()) {
                lines.push(path.clone());
            }
        }
        if !fact.head.is_empty() {
            lines.push(format!(
                "Peer snapshot: {} at {}{}.",
                fact.branch,
                fact.head.chars().take(7).collect::<String>(),
                if fact.dirty {
                    ", includes uncommitted edits"
                } else {
                    ""
                }
            ));
        }
        contexts.push(WorkspaceContext {
            shared_part: None,
            resolve_base: None,
            ignored: false,
            resolve_pending: false,
            peer_landed: false,
            conflict: fact.risk.conflict(),
            told_at: None,
            fingerprint: None,
            told_fingerprint: None,
            tell: false,
            paths: fact.paths.clone(),
            location: if primary.line > 0 {
                format!("{label}:{}", primary.line)
            } else {
                label.into()
            },
            tooltip: lines.join("\n"),
            summary: format!("{text} · {}", fact.risk.short()),
            full: format!("{full} · {}", fact.risk.short()),
            text,
            detail: lines.join("\n"),
            colour: fact.risk.colour(),
            peer: Some(fact.peer.clone()),
            peer_name: Some(fact.title.clone()),
            wait: None,
        });
    }
    if contexts.is_empty()
        && let Some(issue) = issue
    {
        let (text, detail) = match issue {
            RadarIssue::Pending => ("Overlap check pending", "Overlap check pending.".into()),
            RadarIssue::Unavailable(reason) => (
                "Overlap check unavailable",
                format!("Overlap check unavailable: {reason}"),
            ),
        };
        contexts.push(WorkspaceContext {
            shared_part: None,
            resolve_base: None,
            ignored: false,
            resolve_pending: false,
            peer_landed: false,
            conflict: false,
            told_at: None,
            fingerprint: None,
            told_fingerprint: None,
            tell: false,
            paths: Vec::new(),
            location: String::new(),
            tooltip: detail.clone(),
            text: text.into(),
            summary: text.into(),
            full: text.into(),
            detail,
            colour: ColourRole::Muted,
            peer: None,
            peer_name: None,
            wait: None,
        });
    }
    contexts
}

impl WorkspaceContext {
    pub fn tooltip_text(&self) -> &str {
        if self.tooltip.is_empty() {
            &self.full
        } else {
            &self.tooltip
        }
    }
}

#[cfg(test)]
#[path = "context/tests.rs"]
mod tests;
