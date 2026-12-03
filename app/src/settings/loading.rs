use super::{Config, Models, NativeProfile};
use crate::daemon::{self, Endpoint};
use gpui_kit::base::async_util::{Receiver, unbounded};
use serde::{Deserialize, de::DeserializeOwned};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn debug(generation: u64, event: &str, details: serde_json::Value) {
    if std::env::var_os("TREADLE_DEBUG_SETTINGS").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    eprintln!(
        "settings-load {}",
        serde_json::json!({
            "generation": generation,
            "event": event,
            "ms": START.get_or_init(Instant::now).elapsed().as_millis(),
            "details": details,
        })
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub(super) enum Part {
    Project,
    Config,
    Profiles,
    Models,
}

impl Part {
    pub const ALL: [Self; 4] = [Self::Project, Self::Config, Self::Profiles, Self::Models];

    fn read(self, endpoint: &Endpoint, timeout: Duration) -> Result<Loaded, String> {
        match self {
            Self::Project => {
                #[derive(Deserialize)]
                struct Measured {
                    #[serde(default)]
                    worktree_bytes: Option<u64>,
                }
                #[derive(Deserialize)]
                struct Project {
                    repo: PathBuf,
                    #[serde(default)]
                    agents: Vec<crate::daemon::AgentChoice>,
                    #[serde(default)]
                    tasks: Vec<Measured>,
                    #[serde(default)]
                    disk_free_bytes: Option<u64>,
                }
                request::<Project>(endpoint, "/api/state", "project folder", timeout).map(
                    |project| {
                        let storage = super::pages::workspaces::Storage::measure(
                            project.disk_free_bytes,
                            project.tasks.iter().map(|task| task.worktree_bytes),
                        );
                        Loaded::Project(project.repo, project.agents, storage)
                    },
                )
            }
            Self::Config => {
                request(endpoint, "/api/config/scopes", "settings", timeout).map(Loaded::Config)
            }
            Self::Profiles => {
                request(endpoint, "/api/profiles", "agent profiles", timeout).map(Loaded::Profiles)
            }
            Self::Models => {
                request(endpoint, "/api/models", "model suggestions", timeout).map(Loaded::Models)
            }
        }
    }
}

pub(super) enum Loaded {
    Project(
        PathBuf,
        Vec<crate::daemon::AgentChoice>,
        super::pages::workspaces::Storage,
    ),
    Config(Config),
    Profiles(Vec<NativeProfile>),
    Models(Models),
}

pub(super) fn request<T: DeserializeOwned + Send + 'static>(
    endpoint: &Endpoint,
    path: &str,
    name: &str,
    timeout: Duration,
) -> Result<T, String> {
    daemon::request_json_with_timeout(endpoint, "GET", path, None, timeout)
        .map_err(|error| format!("Couldn't read {name} ({error})"))
}

pub(super) fn skills<T: DeserializeOwned + Send + 'static>(
    endpoint: &Endpoint,
) -> Result<T, String> {
    request(endpoint, "/api/skills", "agent skills", TIMEOUT)
}

pub(super) fn start(
    endpoint: Endpoint,
    parts: Vec<Part>,
    generation: u64,
) -> Receiver<(Part, Result<Loaded, String>)> {
    start_with_timeout(endpoint, parts, TIMEOUT, generation)
}

fn start_with_timeout(
    endpoint: Endpoint,
    parts: Vec<Part>,
    timeout: Duration,
    generation: u64,
) -> Receiver<(Part, Result<Loaded, String>)> {
    let (sender, receiver) = unbounded();
    for part in parts {
        let endpoint = endpoint.clone();
        let sender = sender.clone();
        std::thread::spawn(move || {
            debug(
                generation,
                "part-start",
                serde_json::json!({"part": format!("{part:?}")}),
            );
            let result = part.read(&endpoint, timeout);
            debug(
                generation,
                "part-result",
                serde_json::json!({"part": format!("{part:?}"), "error": result.as_ref().err()}),
            );
            if sender.try_send((part, result)).is_err() {
                debug(
                    generation,
                    "receiver-dropped",
                    serde_json::json!({"part": format!("{part:?}")}),
                );
            }
        });
    }
    receiver
}

#[cfg(test)]
mod tests;
