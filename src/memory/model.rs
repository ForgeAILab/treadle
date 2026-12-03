use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub track_in_git: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub kind: String,
    pub area: String,
    pub title: String,
    pub author: String,
    pub created: u64,
    pub updated: u64,
    pub status: String,
    pub body: String,
    pub scope: String,
}

impl Note {
    pub fn markdown(&self) -> String {
        let mut out = String::from("---\n");
        for (key, value) in [
            ("id", &self.id),
            ("kind", &self.kind),
            ("area", &self.area),
            ("title", &self.title),
            ("author", &self.author),
            ("status", &self.status),
        ] {
            out.push_str(&format!(
                "{key}: {}\n",
                serde_json::to_string(value).unwrap()
            ));
        }
        out.push_str(&format!(
            "created: {}\nupdated: {}\n---\n{}\n",
            self.created, self.updated, self.body
        ));
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Write {
    pub request: String,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Change {
    Promote {
        id: String,
        to: String,
    },
    Add {
        kind: String,
        area: String,
        title: String,
        body: String,
        #[serde(default)]
        user: bool,
    },
    Edit {
        id: String,
        kind: Option<String>,
        area: Option<String>,
        title: Option<String>,
        body: Option<String>,
        expected_updated: Option<u64>,
    },
    Retire {
        id: String,
        expected_updated: Option<u64>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Promotion {
    pub request: String,
    pub note: String,
    pub task: String,
    pub target: String,
    pub version: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    pub query: String,
    pub area: Option<String>,
    pub kind: Option<String>,
    pub scope: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Index {
    pub notes: Vec<Note>,
    pub tokens: BTreeMap<String, BTreeSet<usize>>,
}

pub fn tokens(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect()
}

impl Index {
    pub fn build(notes: impl IntoIterator<Item = Note>) -> Self {
        let mut index = Self {
            notes: notes.into_iter().collect(),
            ..Self::default()
        };
        for (position, note) in index.notes.iter().enumerate() {
            for token in tokens(&format!("{} {} {}", note.title, note.body, note.area)) {
                index.tokens.entry(token).or_default().insert(position);
            }
        }
        index
    }

    pub fn search(&self, search: &Search) -> Vec<Note> {
        let query = tokens(&search.query);
        let mut candidates: BTreeSet<usize> = (0..self.notes.len()).collect();
        for token in &query {
            let matches: BTreeSet<_> = self
                .tokens
                .iter()
                .filter(|(word, _)| word.starts_with(token.as_str()))
                .flat_map(|(_, positions)| positions.iter().copied())
                .collect();
            candidates.retain(|position| matches.contains(position));
        }
        let mut matches: Vec<_> = candidates
            .into_iter()
            .filter_map(|position| {
                let note = &self.notes[position];
                (note.status == "active"
                    && (search.scope.is_empty()
                        || search.scope == "all"
                        || note.scope == search.scope)
                    && search.area.as_ref().is_none_or(|area| &note.area == area)
                    && search.kind.as_ref().is_none_or(|kind| &note.kind == kind))
                .then(|| {
                    let title = tokens(&note.title);
                    let area = tokens(&note.area);
                    let score: usize = query
                        .iter()
                        .map(|token| {
                            if title.iter().any(|word| word.starts_with(token.as_str())) {
                                5
                            } else if area.iter().any(|word| word.starts_with(token.as_str())) {
                                3
                            } else {
                                1
                            }
                        })
                        .sum();
                    (score, note)
                })
            })
            .collect();
        matches.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .cmp(a_score)
                .then(b.updated.cmp(&a.updated))
                .then(a.id.cmp(&b.id))
        });
        matches.into_iter().map(|(_, note)| note.clone()).collect()
    }
}
