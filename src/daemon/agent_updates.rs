//! Explicit agent maintenance across the machine server's project tenants.

use super::{ApiError, ApiResult, App, ROOT, Shared, conflict};
use crate::agents;
use crate::client::Client;
use crate::config::Hibernate;
use crate::model::{Agent, TaskStatus, now_ms};
use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::PathBuf;
use std::time::Duration;

pub type UpdateAgent = Agent;

#[derive(Default, Deserialize)]
pub(super) struct ListQuery {
    #[serde(default)]
    all: bool,
}

pub(super) async fn list(
    State(app): State<Shared>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Vec<crate::adapters::AgentChoice>> {
    let registry = app.reload_config().registry()?;
    Ok(Json(
        registry
            .choices(&agents::agent_path(&app.exe))
            .into_iter()
            .filter(|choice| query.all || choice.installed)
            .collect(),
    ))
}

#[derive(Subcommand)]
pub enum Command {
    /// Show installed CLI versions and latest registry versions (cached for six hours).
    Versions {
        #[arg(long)]
        json: bool,
    },
    /// Update a CLI once, refusing busy agents unless --hibernate is given.
    Update {
        agent: UpdateAgent,
        /// Close resumable agents first, so waking uses the new executable.
        #[arg(long)]
        hibernate: bool,
    },
}

pub async fn run(client: &Client, command: Command) -> Result<()> {
    match command {
        Command::Versions { json } => {
            let versions: Vec<Version> = client.get("/api/agents/versions").await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&versions)?);
            } else {
                for version in versions {
                    println!(
                        "{}\tinstalled: {}\tlatest: {}{}",
                        version.agent,
                        version.installed.as_deref().unwrap_or("not installed"),
                        version.latest.as_deref().unwrap_or("unknown"),
                        version
                            .error
                            .map(|error| format!(" ({error})"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        Command::Update { agent, hibernate } => {
            let result: Updated = client
                .post(
                    &format!("/api/agents/{agent}/update"),
                    serde_json::json!({"hibernate":hibernate}),
                )
                .await?;
            println!(
                "{} update finished{}",
                result.agent,
                if result.hibernated.is_empty() {
                    String::new()
                } else {
                    format!("; hibernated: {}", result.hibernated.join(", "))
                }
            );
            if !result.output.is_empty() {
                println!("{}", result.output);
            }
        }
    }
    Ok(())
}

fn directory(app: &App) -> Result<PathBuf> {
    Ok(app
        .global_config_file
        .parent()
        .context("global config directory unavailable")?
        .join("agent-updates"))
}

pub(super) struct MaintenanceLock(File);

impl Drop for MaintenanceLock {
    fn drop(&mut self) {
        // Another thread may have forked while this descriptor was open.
        let _ = self.0.unlock();
    }
}

fn lock(app: &App, name: &str, exclusive: bool) -> Result<MaintenanceLock> {
    let directory = directory(app)?;
    std::fs::create_dir_all(&directory)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(format!("{name}.lock")))?;
    if exclusive {
        file.try_lock()
            .context("agent maintenance is already in progress")?;
    } else {
        file.try_lock_shared()
            .context("agent update is in progress; wait before sending or launching")?;
    }
    Ok(MaintenanceLock(file))
}

pub(super) fn launch_guard(
    app: &App,
    agent: Option<Agent>,
) -> Result<Option<MaintenanceLock>, ApiError> {
    if let Some(agent) = agent.filter(|agent| {
        app.adapter(Some(*agent))
            .is_some_and(|adapter| !adapter.update.run.is_empty())
    }) {
        Ok(Some(
            lock(app, &agents::agent_name(agent), false)
                .map_err(|error| conflict(error.to_string()))?,
        ))
    } else {
        Ok(None)
    }
}

pub(super) fn updated_since_start(app: &App, agent: Agent, started_at: Option<u64>) -> bool {
    directory(app)
        .ok()
        .and_then(|directory| {
            std::fs::read_to_string(
                directory.join(format!("{}-updated-at", agents::agent_name(agent))),
            )
            .ok()
        })
        .and_then(|text| text.trim().parse::<u64>().ok())
        .is_some_and(|updated| updated >= started_at.unwrap_or(0))
}

// Registration happens under the launch lock. Updaters hold the exclusive lock
// while reading every registered daemon, preventing new turns during the check.
#[derive(Deserialize, Serialize)]
pub struct Version {
    agent: String,
    installed: Option<String>,
    latest: Option<String>,
    latest_source: Option<String>,
    checked_at: Option<u64>,
    cached: bool,
    error: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct CachedVersion {
    version: String,
    checked_at: u64,
    #[serde(default)]
    command: Vec<String>,
}

async fn read_command(
    app: &App,
    adapter: &crate::adapters::Adapter,
    program: &str,
    args: &[&str],
) -> Result<String> {
    let path = agents::agent_path(&app.exe);
    let program_path =
        agents::which(program, &path).with_context(|| format!("`{program}` not found on PATH"))?;
    let lists = app.config.lock().unwrap().agent_env.clone();
    let environment = agents::session_env(
        adapter,
        "maintenance",
        &app.repo,
        &app.exe,
        &app.terminal_settings.read().unwrap(),
        &lists,
    );
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(program_path)
            .args(args)
            .current_dir(&app.repo)
            .env_clear()
            .envs(environment)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("version check timed out")??;
    anyhow::ensure!(
        output.status.success(),
        "{program} {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub(super) async fn versions(State(app): State<Shared>) -> ApiResult<Vec<Version>> {
    let _lock = lock(&app, "versions", true).map_err(|error| conflict(error.to_string()))?;
    let mut versions = Vec::new();
    let registry = app.reload_config().registry()?;
    for choice in registry
        .choices(&agents::agent_path(&app.exe))
        .into_iter()
        .filter(|choice| choice.installed && choice.name != Agent::Shell)
    {
        let adapter = registry.get(choice.name)?;
        let agent = choice.name.to_string();
        let installed = read_command(&app, &adapter, &adapter.command, &["--version"]).await;
        let mut version = Version {
            agent: agent.clone(),
            installed: installed.as_ref().ok().cloned(),
            latest: None,
            latest_source: None,
            checked_at: None,
            cached: false,
            error: installed.err().map(|error| error.to_string()),
        };
        if let Some((program, args)) = adapter.update.version.split_first() {
            let path = directory(&app)?.join(format!("{agent}-version.json"));
            let cached = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<CachedVersion>(&bytes).ok())
                .filter(|cache| {
                    cache.checked_at <= now_ms()
                        && now_ms().saturating_sub(cache.checked_at) < 6 * 60 * 60 * 1000
                        && cache.command == adapter.update.version
                });
            let latest = if let Some(cache) = cached {
                version.cached = true;
                Ok(cache)
            } else {
                read_command(
                    &app,
                    &adapter,
                    program,
                    &args.iter().map(String::as_str).collect::<Vec<_>>(),
                )
                .await
                .and_then(|latest| {
                    anyhow::ensure!(!latest.is_empty(), "registry returned no version");
                    let cache = CachedVersion {
                        version: latest,
                        checked_at: now_ms(),
                        command: adapter.update.version.clone(),
                    };
                    std::fs::write(path, serde_json::to_vec(&cache)?)?;
                    Ok(cache)
                })
            };
            version.latest_source = Some(
                if program == "npm" && args.first().is_some_and(|arg| arg == "view") {
                    format!(
                        "npm:{}",
                        args.get(1).map(String::as_str).unwrap_or_default()
                    )
                } else {
                    adapter.update.version.join(" ")
                },
            );
            match latest {
                Ok(cache) => {
                    version.latest = Some(cache.version);
                    version.checked_at = Some(cache.checked_at);
                }
                Err(error) => {
                    version.error = Some(error.to_string());
                }
            }
        } else {
            version.error.get_or_insert_with(|| {
                format!("no read-only latest-version check is configured for {agent}")
            });
        }
        versions.push(version);
    }
    Ok(Json(versions))
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Activity {
    id: String,
    busy: bool,
    resumable: bool,
    compacting: bool,
}

fn activities(app: &App, agent: Agent) -> Vec<Activity> {
    let mut ids: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| task.agent == Some(agent))
        .map(|task| task.id.clone())
        .collect();
    if app.root.lock().unwrap().agent == Some(agent) {
        ids.push(ROOT.into());
    }
    ids.into_iter()
        .filter_map(|id| {
            let run = app.run(&id).ok()?;
            let term = app.term(&id);
            let setup = id != ROOT && app.task(&id).ok()?.setup.is_some_and(|setup| setup.running);
            if !setup && term.as_ref().is_none_or(|term| term.exit_code().is_some()) {
                return None;
            }
            let compacting = app.compacting.lock().unwrap().contains(&id);
            let busy = setup
                || compacting
                || !matches!(
                    app.live_status(&id, Some(agent), term.as_ref()),
                    TaskStatus::Idle | TaskStatus::Hibernated | TaskStatus::Exited
                )
                || app
                    .wake_inputs
                    .lock()
                    .unwrap()
                    .get(&id)
                    .is_some_and(|queue| queue.active());
            Some(Activity {
                id,
                busy,
                resumable: run.session.is_some(),
                compacting,
            })
        })
        .collect()
}

pub(super) async fn activity(
    State(app): State<Shared>,
    UrlPath(agent): UrlPath<UpdateAgent>,
) -> Json<Vec<Activity>> {
    if crate::pty::Host::in_blocking_pool() {
        return activity_blocking(State(app), UrlPath(agent)).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(activity_blocking(State(app), UrlPath(agent)))
    })
    .await
}

async fn activity_blocking(
    State(app): State<Shared>,
    UrlPath(agent): UrlPath<UpdateAgent>,
) -> Json<Vec<Activity>> {
    Json(activities(&app, agent))
}

async fn close_agents(app: &Shared, agent: Agent) -> Result<Vec<String>, ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return close_agents_blocking(&app, agent).await;
    }
    let app = app.clone();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(close_agents_blocking(&app, agent))).await
}

async fn close_agents_blocking(app: &Shared, agent: Agent) -> Result<Vec<String>, ApiError> {
    let activities = activities(app, agent);
    if let Some(activity) = activities
        .iter()
        .find(|activity| !activity.resumable || activity.compacting)
    {
        return Err(conflict(format!(
            "{} cannot hibernate: session unknown or compaction in progress",
            activity.id
        )));
    }
    let mut closed = Vec::new();
    for activity in activities {
        let owner = super::lifecycle::owner_lifecycle(app, &activity.id)?;
        let _owner_guard = if let Some(owner) = &owner {
            Some(owner.lock().await)
        } else {
            None
        };
        let _guard = app.lifecycle(&activity.id).lock_owned().await;
        super::lifecycle::hibernate_as_locked(app, &activity.id, false, Hibernate::Close).await?;
        closed.push(activity.id);
    }
    Ok(closed)
}

pub(super) async fn prepare_update(
    State(app): State<Shared>,
    UrlPath(agent): UrlPath<UpdateAgent>,
) -> ApiResult<Vec<String>> {
    if crate::pty::Host::in_blocking_pool() {
        return prepare_update_blocking(State(app), UrlPath(agent)).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(prepare_update_blocking(State(app), UrlPath(agent)))
    })
    .await
}

async fn prepare_update_blocking(
    State(app): State<Shared>,
    UrlPath(agent): UrlPath<UpdateAgent>,
) -> ApiResult<Vec<String>> {
    Ok(Json(close_agents(&app, agent).await?))
}

fn peers(app: &App) -> Vec<Shared> {
    app.machine_peers
        .lock()
        .unwrap()
        .iter()
        .filter_map(|peer| peer.upgrade())
        .filter(|peer| peer.repo != app.repo)
        .collect()
}

#[derive(Default, Deserialize)]
pub(super) struct Update {
    #[serde(default)]
    hibernate: bool,
}

#[derive(Deserialize, Serialize)]
pub struct Updated {
    agent: String,
    output: String,
    hibernated: Vec<String>,
}

pub(super) async fn update(
    State(app): State<Shared>,
    UrlPath(agent): UrlPath<UpdateAgent>,
    Json(body): Json<Update>,
) -> ApiResult<Updated> {
    if crate::pty::Host::in_blocking_pool() {
        return update_blocking(State(app), UrlPath(agent), Json(body)).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(update_blocking(State(app), UrlPath(agent), Json(body)))
    })
    .await
}

async fn update_blocking(
    State(app): State<Shared>,
    UrlPath(agent): UrlPath<UpdateAgent>,
    Json(body): Json<Update>,
) -> ApiResult<Updated> {
    let _update_lock = lock(&app, "update", true).map_err(|error| conflict(error.to_string()))?;
    let adapter = app.reload_config().registry()?.get(agent)?;
    let (program, args) = adapter
        .update
        .run
        .split_first()
        .ok_or_else(|| conflict(format!("no update recipe is configured for {agent}")))?;
    let name = agents::agent_name(agent);
    let _agent_lock = lock(&app, &name, true).map_err(|error| conflict(error.to_string()))?;
    let peers = peers(&app);
    let mut busy: Vec<_> = activities(&app, agent)
        .into_iter()
        .filter(|activity| activity.busy)
        .map(|activity| activity.id)
        .collect();
    for peer in &peers {
        busy.extend(
            activities(peer, agent)
                .into_iter()
                .filter(|activity| activity.busy)
                .map(|activity| format!("{}:{}", peer.repo.display(), activity.id)),
        );
    }
    if !body.hibernate && !busy.is_empty() {
        return Err(conflict(format!(
            "{name} agents are busy: {}; wait or use --hibernate",
            busy.join(", ")
        )));
    }
    let mut hibernated = Vec::new();
    if body.hibernate {
        hibernated.extend(close_agents(&app, agent).await?);
        for peer in &peers {
            hibernated.extend(
                close_agents(peer, agent)
                    .await?
                    .into_iter()
                    .map(|id| format!("{}:{id}", peer.repo.display())),
            );
        }
    }
    let path = agents::agent_path(&app.exe);
    let program = agents::which(program, &path).context("agent updater not found on PATH")?;
    let lists = app.config.lock().unwrap().agent_env.clone();
    let mut environment = agents::session_env(
        &adapter,
        "maintenance",
        &app.repo,
        &app.exe,
        &app.terminal_settings.read().unwrap(),
        &lists,
    );
    environment.retain(|(key, _)| !adapter.update.env.contains_key(key));
    let output = tokio::process::Command::new(program)
        .args(args)
        .current_dir(&app.repo)
        .env_clear()
        .envs(environment)
        .kill_on_drop(true)
        .output()
        .await
        .context("starting agent updater")?;
    let output_text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(anyhow::anyhow!(
            "{name} updater failed ({}): {}",
            output.status,
            output_text.trim()
        )
        .into());
    }
    std::fs::write(
        directory(&app)?.join(format!("{name}-updated-at")),
        now_ms().to_string(),
    )
    .context("recording updated CLI version")?;
    let _ = std::fs::remove_file(directory(&app)?.join(format!("{name}-version.json")));
    Ok(Json(Updated {
        agent: name.into(),
        output: output_text.trim().into(),
        hibernated,
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::test_support::{TestDir, test_terminal};
    use super::*;
    use crate::model::{AgentState, Session};
    use std::os::unix::fs::PermissionsExt;

    fn executable(dir: &TestDir, name: &str, script: &str) {
        std::fs::write(dir.0.join(name), script).unwrap();
        std::fs::set_permissions(dir.0.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn fixture(dir: &TestDir) -> Shared {
        let mut app = super::super::test_support::app();
        let inner = std::sync::Arc::get_mut(&mut app).unwrap();
        inner.repo = dir.0.clone();
        inner.exe = dir.0.join("treadle");
        inner.dot = dir.0.join(".treadle");
        inner.global_config_file = dir.0.join("global/config.json");
        inner.config_file = inner.dot.join("config.json");
        std::fs::create_dir_all(&inner.dot).unwrap();
        std::fs::write(
            inner.config_file.clone(),
            serde_json::to_vec(&serde_json::json!({
                "agents": {
                    "pi":{"command":dir.0.join("missing-pi")},
                    "grok":{"command":dir.0.join("missing-grok")}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(&inner.dot).unwrap();
        executable(
            dir,
            "npm",
            "#!/bin/sh\nif [ \"$1\" = view ]; then printf 'check\\n' >> checks; printf '9.9.9\\n'; exit 0; fi\n[ \"$*\" = 'install -g @openai/codex' ] || exit 2\nmkdir updating || exit 99\nprintf 'run\\n' >> updates\nsleep 0.4\nrmdir updating\nprintf 'updated\\n'\n",
        );
        for name in ["codex", "claude", "smith"] {
            executable(dir, name, "#!/bin/sh\nprintf '1.0.0\\n'\n");
        }
        app
    }

    #[tokio::test]
    async fn versions_use_read_only_commands_and_cache_registry_results_for_six_hours() {
        let dir = TestDir::new();
        let app = fixture(&dir);
        let Json(first) = versions(State(app.clone())).await.unwrap();
        assert_eq!(first[0].installed.as_deref(), Some("1.0.0"));
        assert_eq!(first[0].latest.as_deref(), Some("9.9.9"));
        let Json(second) = versions(State(app.clone())).await.unwrap();
        assert!(second[0].cached && second[1].cached);
        assert_eq!(
            std::fs::read_to_string(dir.0.join("checks"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        std::fs::write(
            directory(&app).unwrap().join("codex-version.json"),
            serde_json::to_vec(&CachedVersion {
                version: "old".into(),
                checked_at: now_ms() - 6 * 60 * 60 * 1000,
                command: vec![
                    "npm".into(),
                    "view".into(),
                    "@openai/codex".into(),
                    "version".into(),
                ],
            })
            .unwrap(),
        )
        .unwrap();
        let Json(third) = versions(State(app.clone())).await.unwrap();
        assert!(third[0].cached && !third[1].cached);
        assert_eq!(
            std::fs::read_to_string(dir.0.join("checks"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        assert!(!dir.0.join("updates").exists());
    }

    #[tokio::test]
    async fn updates_refuse_busy_agents_and_execute_only_once_under_a_global_lock() {
        let dir = TestDir::new();
        let app = fixture(&dir);
        let term = test_terminal().await;
        app.root.lock().unwrap().agent = Some(Agent::Codex);
        app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
        // A hook-reported turn stays Working while no empty composer shows;
        // one treadle records itself turns Idle after 3 s without output.
        app.agent_states.lock().unwrap().insert(
            ROOT.into(),
            crate::monitor::HookState::from_hook(AgentState::Working, now_ms()),
        );
        let error = update(
            State(app.clone()),
            UrlPath(UpdateAgent::Codex),
            Json(Update::default()),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.0, axum::http::StatusCode::CONFLICT);
        assert!(error.1.contains("root") && error.1.contains("busy"));
        assert!(!dir.0.join("updates").exists());
        app.agent_states.lock().unwrap().insert(
            ROOT.into(),
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        let updating = app.clone();
        let worker = tokio::spawn(async move {
            update(
                State(updating),
                UrlPath(UpdateAgent::Codex),
                Json(Update::default()),
            )
            .await
        });
        crate::test_wait::timeout(async {
            while !dir.0.join("updating").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(launch_guard(&app, Some(Agent::Codex)).is_err());
        let error = update(
            State(app.clone()),
            UrlPath(UpdateAgent::Claude),
            Json(Update::default()),
        )
        .await
        .err()
        .unwrap();
        assert!(error.1.contains("already in progress"));
        let _ = worker.await.unwrap().unwrap();
        let _guard = launch_guard(&app, Some(Agent::Codex)).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.0.join("updates"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn hibernate_before_update_closes_paused_processes_and_wake_reuses_the_session() {
        for hibernate in [false, true] {
            let dir = TestDir::new();
            let app = fixture(&dir);
            executable(
                &dir,
                "codex",
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > resumed-arguments\nprintf READY\nexec sleep 30\n",
            );
            let term = test_terminal().await;
            term.pause().unwrap();
            {
                let mut root = app.root.lock().unwrap();
                root.agent = Some(Agent::Codex);
                root.run.running = true;
                root.run.paused = true;
                root.run.hibernated = true;
                root.run.session = Some(Session {
                    agent: Agent::Codex,
                    id: "same-session".into(),
                });
            }
            app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
            let Json(updated) = update(
                State(app.clone()),
                UrlPath(UpdateAgent::Codex),
                Json(Update { hibernate }),
            )
            .await
            .unwrap();
            assert_eq!(updated.hibernated.is_empty(), !hibernate);
            assert_eq!(term.exit_code().is_some(), hibernate);
            assert!(app.run(ROOT).unwrap().hibernated);
            assert_eq!(app.run(ROOT).unwrap().paused, !hibernate);
            let _ = super::super::lifecycle::wake(State(app.clone()), UrlPath(ROOT.into()))
                .await
                .unwrap();
            crate::test_wait::timeout(async {
                while !std::fs::read_to_string(dir.0.join("resumed-arguments"))
                    .is_ok_and(|args| args.contains("resume\nsame-session"))
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(
                std::fs::read_to_string(dir.0.join("resumed-arguments"))
                    .unwrap()
                    .contains("resume\nsame-session")
            );
            app.term(ROOT).unwrap().kill_and_wait().await;
            assert!(term.exit_code().is_some());
        }
    }
}
