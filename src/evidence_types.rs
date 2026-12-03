use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Evidence {
    pub id: String,
    pub task: String,
    pub step: Option<String>,
    pub label: Option<String>,
    pub at: u64,
    #[serde(flatten)]
    pub content: Content,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Content {
    Terminal {
        terminal: String,
        rows: u16,
        cols: u16,
        vt: String,
        plain: String,
    },
    Image {
        path: PathBuf,
    },
}
