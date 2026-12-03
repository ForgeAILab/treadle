use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActionPoint {
    pub task: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub window: u32,
    #[serde(default)]
    pub pid: u32,
    pub sequence: u64,
    pub x: f64,
    pub y: f64,
    pub click: bool,
    pub until: u64,
}
