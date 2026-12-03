//! Isolated project tenants hosted by the machine server.

#[path = "machine/check_admission.rs"]
mod check_admission;
mod machine;
pub(crate) use machine::log_file;
pub(crate) use machine::shell_path;
pub use machine::serve;

mod agent_errors;
pub mod agent_updates;
pub mod archive;
mod attention;
mod away;
mod collisions;
mod config_routes;
mod config_scopes;
mod cua;
mod diffs;
mod dispatch;
mod folder_workspaces;
mod glance;
mod input;
mod kickoff;
mod lead_route;
mod lifecycle;
mod memory;
pub mod merges;
mod monitor;
mod parts;
mod plans;
mod restore;
mod review;
mod shells;
mod slow_requests;
mod spec_inputs;
mod stages;
mod store_writer;
mod tasks;
mod tcp;
pub mod tell;
mod views;
mod workspace_run;
mod workspace_status;
mod workspaces;
mod worktree_size;
mod worktree_trust;

#[cfg(test)]
mod test_support;

#[path = "../terminals.rs"]
pub mod terminals;

use crate::config::{Approval, Config, Profile};
use crate::git;
use crate::interaction;
use crate::model::*;
use crate::process_metrics;
use crate::profiles;
use crate::pty::Terminal;
use crate::snapshot::Snapshot;
use crate::specs;
use crate::specs::Spec;
use crate::terminal_colors::TerminalSettings;
use anyhow::{Context, Result, anyhow};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use config_routes::{get_config, get_models, get_profiles, put_config, skills_routes};
use diffs::get_diff_options;
use dispatch::dispatch;
use input::{agent_input, get_screen, read_term_size, send_input, shell_ws, term_ws};
use lifecycle::{hibernate, kill, kill_inactive, wake};
use monitor::ticker;
use restore::{load_snapshot, preserve_running, restore_on_start};
use review::request_review;
use serde::{Deserialize, Serialize};
use shells::{Shells, create_shell, delete_shell, rename_shell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tasks::{add_step, create_task, update_step};
use views::{get_spec, get_state};
pub mod open_files;
mod workspace_files;
use workspaces::{add_agent, create_workspace};

pub const ROOT: &str = "root";

const WORKING_WINDOW_MS: u64 = 3000;

/// Default has no task record, so its resumable run is stored separately.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
struct RootRecord {
    #[serde(flatten)]
    run: RunRecord,
    agent: Option<Agent>,
    profile: Option<String>,
    approval: Approval,
    dispatched_at: Option<u64>,
    branch: Option<String>,
    events_offset: u64,
}
crate::model::versioned_file!(RootRecord, "RootRecord", "root.json");

pub struct App {
    remote_controls: Mutex<HashMap<String, Arc<machine::remote::terminal::Control>>>,
    memory: Mutex<crate::memory::Store>,
    machine_peers: Arc<machine::update::Peers>,
    open_files: Mutex<Vec<open_files::OpenFile>>,
    git: std::sync::atomic::AtomicBool,
    repo: PathBuf,
    common: PathBuf,
    /// `.treadle/` in the main worktree: config, board and daemon marker.
    dot: PathBuf,
    state_file: PathBuf,
    persistence: Mutex<Option<Arc<store_writer::Writer>>>,
    board_write_error: store_writer::WriteErrors,
    root_persistence: Mutex<Option<Arc<store_writer::Writer<RootRecord>>>>,
    has_commits: std::sync::atomic::AtomicBool,
    /// Busy agents in this tenant, stored by each board build; the ticker builds one every 2 s.
    busy_agents: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    input_attempted: std::sync::atomic::AtomicU64,
    config_file: PathBuf,
    global_config_file: PathBuf,
    exe: PathBuf,
    config: Mutex<Config>,
    merge_gate: tokio::sync::Mutex<()>,
    merge_running: std::sync::atomic::AtomicBool,
    merge_resolving: Mutex<HashSet<String>>,
    merge_preparing: Mutex<HashSet<String>>,
    terminal_settings: Arc<RwLock<TerminalSettings>>,
    processes: Mutex<process_metrics::Table>,
    cua: crate::cua::Service,
    native_profiles: Mutex<std::collections::BTreeMap<String, Profile>>,
    native_config_paths: Mutex<std::collections::BTreeMap<String, String>>,
    /// This project's handle on the machine's native profile cache.
    native_import: profiles::cache::Tenant,
    models: Mutex<profiles::Models>,
    wake_inputs: Mutex<HashMap<String, interaction::InputQueue>>,
    review_exits: Mutex<HashMap<String, u64>>,
    review_starting: Mutex<review::Starts>,
    recent_tells: Mutex<HashMap<String, Vec<tell::RecentTell>>>,
    agent_errors: agent_errors::Cache,
    compacting: Mutex<HashSet<String>>,
    activity: Mutex<HashMap<String, crate::monitor::Activity>>,
    snapshots: Mutex<HashMap<String, Snapshot>>,
    snapshot_tails: Mutex<HashMap<String, ([u8; 32], Vec<String>)>>,
    snapshot_persistence: tokio::sync::Mutex<()>,
    discovering: Mutex<HashSet<String>>,
    shutting_down: std::sync::atomic::AtomicBool,
    root: Mutex<RootRecord>,
    store: Mutex<Store>,
    board_revision: std::sync::atomic::AtomicU64,
    settled_revision: std::sync::atomic::AtomicU64,
    board_cache: Mutex<views::BoardCache>,
    terms: Mutex<HashMap<String, Arc<Terminal>>>,
    starting: Mutex<HashSet<String>>,
    setups: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    shells: Mutex<Shells>,
    lifecycle: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    check_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    cua_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    stop_cleanups: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    agent_states: Mutex<HashMap<String, crate::monitor::HookState>>,
    codex_questions: Mutex<crate::codex_questions::Cache>,
    collisions: collisions::Cache,
    diffs: Mutex<HashMap<String, DiffStat>>,
    diff_cache: diffs::Cache,
    specs: Mutex<Vec<Spec>>,
    /// Last terminal size a viewer reported, so new agents start at the size
    /// they will be shown at instead of redrawing on first attach.
    term_size: Mutex<(u16, u16)>,
    #[cfg(test)]
    _test_dir: Option<test_support::TestDir>,
}

type Shared = Arc<App>;

struct Starting<'a> {
    app: &'a App,
    id: &'a str,
    owned: bool,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        if self.owned {
            self.app.starting.lock().unwrap().remove(self.id);
        }
    }
}

impl App {
    /// Sums the busy agents each tenant stored when it last built its board.
    fn machine_busy_agents(&self) -> Option<usize> {
        let peers = self.machine_peers.lock().unwrap().clone();
        if peers.is_empty() {
            return None;
        }
        Some(
            peers
                .into_iter()
                .filter_map(|peer| peer.upgrade())
                .map(|app| app.busy_agents.load(std::sync::atomic::Ordering::Relaxed))
                .sum(),
        )
    }

    fn cancel_setup(&self, id: &str) {
        if let Some(cancel) = self.setups.lock().unwrap().remove(id) {
            let _ = cancel.send(());
        }
    }

    fn starting<'a>(&'a self, id: &'a str) -> Starting<'a> {
        Starting {
            app: self,
            id,
            owned: self.starting.lock().unwrap().insert(id.into()),
        }
    }
}

async fn open_project(
    repo: &Path,
    machine_peers: Arc<machine::update::Peers>,
    native_cache: profiles::cache::Cache,
) -> Result<(Shared, Router)> {
    open_project_in(
        repo,
        machine_peers,
        crate::config::global_config_path()?,
        native_cache,
    )
    .await
}

#[cfg(test)]
async fn open_project_with_config(
    repo: &Path,
    machine_peers: Arc<machine::update::Peers>,
    global_config_file: PathBuf,
) -> Result<(Shared, Router)> {
    open_project_in(repo, machine_peers, global_config_file, Default::default()).await
}

async fn open_project_in(
    repo: &Path,
    machine_peers: Arc<machine::update::Peers>,
    global_config_file: PathBuf,
    native_cache: profiles::cache::Cache,
) -> Result<(Shared, Router)> {
    let folder = std::fs::canonicalize(repo)?;
    anyhow::ensure!(folder.is_dir(), "project must be a folder");
    let found = git::repo_root(&folder).await.ok();
    let is_git = found.is_some();
    let repo = std::fs::canonicalize(found.unwrap_or(folder))?;
    let common = if is_git {
        git::common_dir(&repo).await?
    } else {
        repo.join(".git")
    };
    if !is_git
        && git::run_git(&repo, &["rev-parse", "--is-bare-repository"])
            .await
            .is_ok_and(|bare| bare == "true")
    {
        anyhow::bail!("a bare repository has no project folder");
    }
    if is_git && common.parent() != Some(repo.as_path()) {
        anyhow::bail!(
            "run treadle serve from the main worktree ({}), not a linked one",
            common.parent().unwrap_or(&common).display()
        );
    }
    let dot = repo.join(".treadle");
    tokio::fs::create_dir_all(&dot).await?;
    if is_git {
        git::ensure_excluded(&common, ".treadle/").await?;
    }
    let state_file = dot.join("state.json");
    let config_file = dot.join("config.json");
    let config = Config::load_layers(&global_config_file, &config_file)?;
    if is_git {
        crate::memory::tracking(&common, config.memory.track_in_git)?;
    }
    let memory = crate::memory::Store::load(
        dot.join("memory"),
        global_config_file.parent().unwrap().join("memory"),
    )?;
    for error in &config.layers.errors {
        eprintln!("treadle: {error}");
    }
    let mut store: Store = match tokio::fs::read(&state_file).await {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| {
            format!(
                "parse {}; a durable backup may be available at {} (restore manually)",
                state_file.display(),
                state_file.with_extension("json.last-good").display()
            )
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Store::default(),
        Err(error) => return Err(error).with_context(|| format!("read {}", state_file.display())),
    };
    let queued: HashSet<_> = store
        .merge_queue
        .iter()
        .map(|item| item.task.clone())
        .collect();
    for task in &mut store.tasks {
        if task.run.queued_dispatch.is_none() {
            task.starting_reason = None;
        }
        task.run.after_restart();
        if let Some(record) = &mut task.merge {
            record.queued = queued.contains(&task.id);
            if record.state == crate::merge::State::Running {
                record.state = crate::merge::State::Queued;
                record.stage = "restart".into();
            }
        }
        if let Some(setup) = &mut task.setup {
            if setup.running {
                setup.running = false;
                setup.error = Some(
                    "Setup was interrupted by a daemon restart. Retry or start anyway.".into(),
                );
            }
        }
    }
    let mut root: RootRecord = match tokio::fs::read(dot.join("root.json")).await {
        Ok(bytes) => serde_json::from_slice(&bytes).context("parse root.json")?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RootRecord::default(),
        Err(e) => return Err(e.into()),
    };
    root.run.after_restart();
    if let Ok(branch) = git::run_git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).await {
        root.branch = Some(branch);
    }
    let native_import = native_cache.tenant(&repo, dot.join("daemon.log"));
    let fixture = std::env::var_os("TREADLE_FIXTURE_RUN").is_some();
    let native = if fixture {
        profiles::fixture()
    } else {
        native_import
            .changed()
            .await
            .map(|imported| (*imported).clone())
            .unwrap_or_default()
    };
    config
        .validate(&native.profiles)
        .context("validate config.json")?;
    let models = if fixture {
        profiles::Models::default()
    } else {
        profiles::model_suggestions(&native.profiles)
    };
    let review_exits = store
        .tasks
        .iter()
        .filter(|task| task.review_of.is_some())
        .map(|task| (task.id.clone(), now_ms()))
        .collect();
    let app = Arc::new(App {
        remote_controls: Default::default(),
        memory: Mutex::new(memory),
        machine_peers,
        git: std::sync::atomic::AtomicBool::new(is_git),
        has_commits: std::sync::atomic::AtomicBool::new(
            is_git && git::head_sha(&repo).await.is_ok(),
        ),
        board_revision: Default::default(),
        settled_revision: Default::default(),
        board_cache: Default::default(),
        persistence: Mutex::default(),
        board_write_error: Default::default(),
        root_persistence: Mutex::default(),
        busy_agents: Default::default(),
        #[cfg(test)]
        input_attempted: std::sync::atomic::AtomicU64::new(0),
        specs: Mutex::new(specs::scan(&repo)),
        open_files: Mutex::default(),
        repo,
        common,
        dot: dot.clone(),
        state_file,
        config_file,
        global_config_file,
        exe: std::env::current_exe()?,
        terminal_settings: Arc::new(RwLock::new(config.terminal.clone())),
        config: Mutex::new(config),
        merge_gate: tokio::sync::Mutex::new(()),
        merge_running: std::sync::atomic::AtomicBool::new(false),
        merge_resolving: Mutex::default(),
        merge_preparing: Mutex::default(),
        processes: Mutex::default(),
        cua: crate::cua::Service::default(),
        native_profiles: Mutex::new(native.profiles),
        native_config_paths: Mutex::new(native.config_paths),
        native_import,
        models: Mutex::new(models),
        wake_inputs: Mutex::new(HashMap::new()),
        review_exits: Mutex::new(review_exits),
        review_starting: Mutex::default(),
        recent_tells: Mutex::default(),
        agent_errors: Default::default(),
        compacting: Mutex::new(HashSet::new()),
        activity: Mutex::new(HashMap::new()),
        snapshots: Mutex::new(HashMap::new()),
        snapshot_tails: Mutex::new(HashMap::new()),
        snapshot_persistence: Default::default(),
        discovering: Mutex::new(HashSet::new()),
        shutting_down: std::sync::atomic::AtomicBool::new(false),
        root: Mutex::new(root),
        store: Mutex::new(store),
        terms: Mutex::new(HashMap::new()),
        starting: Mutex::default(),
        setups: Mutex::default(),
        shells: Mutex::new(shells::load(&dot)?),
        lifecycle: Mutex::new(HashMap::new()),
        check_locks: Mutex::default(),
        cua_locks: Mutex::default(),
        stop_cleanups: Mutex::new(Vec::new()),
        agent_states: Mutex::new(HashMap::new()),
        codex_questions: Mutex::default(),
        collisions: collisions::Cache::default(),
        diffs: Mutex::new(HashMap::new()),
        diff_cache: diffs::Cache::default(),
        term_size: Mutex::new(read_term_size(&dot).unwrap_or((120, 36))),
        #[cfg(test)]
        _test_dir: None,
    });

    {
        let app = app.clone();
        crate::pty::Host::blocking(move || shells::reattach(&app)).await?;
    }
    parts::load(&app)?;
    {
        let store = app.store.lock().unwrap();
        for task in &store.tasks {
            if task.run.hibernated {
                if let Some(worktree) = &task.worktree {
                    load_snapshot(&app, &task.id, worktree, task.workspace.is_some());
                }
            }
        }
        app.persist(&store);
        let root = app.root.lock().unwrap();
        if root.run.hibernated {
            load_snapshot(&app, ROOT, &app.repo, false);
        }
        app.persist_root(&root);
    }

    restore::reconcile_hosts(&app)
        .await
        .map_err(|error| anyhow::anyhow!(error.1))?;

    let router = Router::new()
        .merge(terminals::routes())
        .merge(cua::routes())
        .route("/api/state", get(views::get_state_conditional))
        .route("/api/usage", get(|| async { Json(serde_json::json!({})) }))
        .route("/api/memory", get(memory::list).post(memory::add))
        .route("/api/memory/{id}", get(memory::show))
        .route("/api/open", post(open_files::open))
        .route("/api/specs/{id}", get(get_spec))
        .route("/api/profiles", get(get_profiles))
        .route("/api/models", get(get_models))
        .route("/api/agents", get(agent_updates::list))
        .route("/api/agents/versions", get(agent_updates::versions))
        .route("/api/agents/{agent}/update", post(agent_updates::update))
        .route("/api/agents/{agent}/activity", get(agent_updates::activity))
        .route(
            "/api/agents/{agent}/prepare-update",
            post(agent_updates::prepare_update),
        )
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/config/recover", post(config_scopes::recover_config))
        .route(
            "/api/config/scopes",
            get(config_scopes::get_config_scopes).patch(config_scopes::edit_config),
        )
        .route("/api/tasks", post(create_task))
        .route("/api/prune", post(tasks::prune))
        .route("/api/land-part", post(parts::land_part))
        .route("/api/tasks/{id}/shared-part/cancel", post(parts::cancel))
        .route("/api/archive", post(archive::run))
        .route("/api/workspaces", post(create_workspace))
        .route("/api/tasks/{id}/dispatch", post(dispatch))
        .route("/api/tasks/{id}/spec", get(views::get_task_spec))
        .route("/api/tasks/{id}/spec/approve", post(tasks::approve_spec))
        .route("/api/tasks/{id}/spec/archive", post(tasks::archive_spec))
        .route("/api/tasks/{id}/seen", post(attention::seen))
        .route("/api/tasks/{id}/start", post(stages::start))
        .route("/api/tasks/{id}/wait", post(stages::wait::set))
        .route(
            "/api/tasks/{id}/overlaps/{peer}/resolve",
            post(collisions::resolve),
        )
        .route(
            "/api/tasks/{id}/overlaps/{peer}/tell",
            post(collisions::tell),
        )
        .route(
            "/api/tasks/{id}/overlaps/{peer}/ignore",
            post(collisions::ignore),
        )
        .route("/api/tasks/{id}/shells", post(create_shell))
        .route(
            "/api/tasks/{id}",
            get(archive::get_task).patch(tasks::update_task),
        )
        .route("/api/tasks/{id}/run", post(workspace_run::run))
        .route("/api/shells/{id}/visible", post(shells::shell_visibility))
        .route("/api/tasks/{id}/agents", post(add_agent))
        .route("/api/tasks/{id}/report", get(workspaces::report_read))
        .route("/api/tasks/{id}/events", get(away::get))
        .route("/api/tasks/{id}/events/answer", post(away::answer))
        .route("/api/tasks/{id}/steps", post(add_step))
        .route(
            "/api/tasks/{id}/steps/{step}",
            patch(update_step).delete(plans::delete_step),
        )
        .route(
            "/api/tasks/{id}/plan/ready",
            post(plans::ready_after_events),
        )
        .route(
            "/api/tasks/{id}/plan/approve",
            post(plans::approve_with_agent),
        )
        .route("/api/tasks/{id}/plan/send-back", post(plans::send_back))
        .route("/api/tasks/{id}/plan", get(plans::get_plan))
        .route("/api/tasks/{id}/diff", get(get_diff_options))
        .route("/api/tasks/{id}/file", get(workspace_files::get_file))
        .route("/api/tasks/{id}/screen", get(get_screen))
        .route("/api/tasks/{id}/glance", get(glance::get))
        .route("/api/tasks/{id}/input", post(send_input))
        .route("/api/tasks/{id}/tell", post(tell::tell))
        .route("/api/tasks/{id}/kill", post(kill))
        .route("/api/tasks/{id}/settle", post(folder_workspaces::endpoint))
        .route(
            "/api/tasks/{id}/merge",
            get(merges::queue::get_record)
                .post(merges::queue::enqueue_one)
                .delete(merges::queue::cancel),
        )
        .route(
            "/api/merges",
            get(merges::queue::status).post(merges::queue::enqueue),
        )
        .route("/api/tasks/{id}/check", post(merges::check_task))
        .route("/api/tasks/{id}/check-slot", get(merges::check_position))
        .route(
            "/api/tasks/{id}/merge/preview",
            get(merges::preview::preview),
        )
        .route("/api/tasks/{id}/hibernate", post(hibernate))
        .route("/api/tasks/{id}/wake", post(wake))
        .route("/api/tasks/{id}/review", post(request_review))
        .route("/api/tasks/{id}/term", get(term_ws))
        .route(
            "/api/shells/{sid}",
            delete(delete_shell).patch(rename_shell),
        )
        .route("/api/tasks/{id}/close-inactive", post(kill_inactive))
        .route("/api/shells/{sid}/term", get(shell_ws))
        .with_state(app.clone())
        .merge(skills_routes(
            crate::skills::Locations::discover(None)?,
            std::env::current_exe()?,
        ))
        .layer(axum::middleware::map_response(build_header))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            store_writer::flush_mutations,
        ))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            slow_requests::log_slow_request,
        ));

    Ok((app, router))
}

fn start_project(app: Shared, _with_root: bool, restore: bool) {
    machine::update::spawn(&app, restore::checkpoint_terminals(app.clone()));
    machine::update::spawn(&app, ticker(app.clone()));
    machine::update::spawn(&app, monitor::refresher(app.clone()));
    machine::update::spawn(&app, cua::reap_apps(Arc::downgrade(&app)));
    let metrics_app = app.clone();
    machine::update::spawn(&app, async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if metrics_app
                .shutting_down
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                break;
            }
            let sample = process_metrics::sample().await;
            *metrics_app.processes.lock().unwrap() = sample;
        }
    });

    if restore {
        machine::update::spawn(&app, restore_on_start(app.clone()));
    }
}

async fn close_project(app: &Shared) -> Result<()> {
    app.collisions.stop();
    preserve_running(app).await;
    app.cua.stop_all();
    finish_stops(app).await;
    app.flush_store().await.map_err(|error| anyhow!(error.1))?;
    Ok(())
}

async fn finish_stops(app: &App) {
    let cleanups = std::mem::take(&mut *app.stop_cleanups.lock().unwrap());
    let _ = futures_util::future::join_all(cleanups).await;
}

async fn build_header(mut response: Response) -> Response {
    response.headers_mut().insert(
        "x-treadle-build",
        axum::http::HeaderValue::from_static(crate::build_id::BUILD_ID),
    );
    response
}

/// Waits for SIGINT or SIGTERM and names the one that arrived.
async fn shutdown_signal() -> &'static str {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => "SIGINT", _ = term.recv() => "SIGTERM" }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "SIGINT"
    }
}

// ---------- errors ----------

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl ApiError {
    fn default_code(status: StatusCode) -> &'static str {
        match status {
            StatusCode::NOT_FOUND => "not_found",
            StatusCode::CONFLICT => "conflict",
            status if status.is_client_error() => "bad_request",
            _ => "internal",
        }
    }

    async fn normalize(response: Response) -> Response {
        if !response.status().is_client_error() && !response.status().is_server_error() {
            return response;
        }
        let (mut parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .unwrap_or_default();
        let mut value = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({}));
        // Remote v1 owns its nested error contract, including on local admin routes.
        if value["error"]["code"].is_string()
            || (value["error"].is_string() && value["code"].is_string())
        {
            return Response::from_parts(parts, axum::body::Body::from(bytes));
        }
        if !value["error"].is_string() {
            value["error"] = if bytes.is_empty() {
                parts
                    .status
                    .canonical_reason()
                    .unwrap_or("Request failed")
                    .into()
            } else {
                String::from_utf8_lossy(&bytes).into_owned().into()
            };
        }
        value["code"] = Self::default_code(parts.status).into();
        parts.headers.remove(axum::http::header::CONTENT_LENGTH);
        parts.headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        Response::from_parts(
            parts,
            axum::body::Body::from(serde_json::to_vec(&value).unwrap()),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(serde_json::json!({ "error": self.1, "code": Self::default_code(self.0) })),
        )
            .into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
    }
}

#[cfg(test)]
mod api_error_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    async fn body(response: Response, status: StatusCode) -> Value {
        assert_eq!(response.status(), status);
        assert_eq!(response.headers()["content-type"], "application/json");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn local_routes_return_each_default_error_code() {
        for (method, path, payload, status, code) in [
            (
                "GET",
                "/api/tasks/missing",
                "",
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "POST",
                "/api/tasks/t1/start",
                "",
                StatusCode::CONFLICT,
                "conflict",
            ),
            (
                "PUT",
                "/api/config",
                "{",
                StatusCode::BAD_REQUEST,
                "bad_request",
            ),
            (
                "PUT",
                "/api/config",
                "{}",
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
            ),
        ] {
            let mut app = test_support::app();
            if status == StatusCode::INTERNAL_SERVER_ERROR {
                let inner = Arc::get_mut(&mut app).unwrap();
                inner.config_file = inner.dot.clone();
            }
            app.store.lock().unwrap().tasks.push(test_support::task());
            let router = Router::new()
                .route("/api/tasks/{id}", get(archive::get_task))
                .route("/api/tasks/{id}/start", post(stages::start))
                .route("/api/config", axum::routing::put(put_config))
                .with_state(app);
            let response = router
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header("content-type", "application/json")
                        .body(Body::from(payload))
                        .unwrap(),
                )
                .await
                .unwrap();
            let value = body(response, status).await;
            assert_eq!(value["code"], code);
            assert!(!value["error"].as_str().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn local_framework_rejections_have_codes_and_keep_headers() {
        let router = Router::new()
            .route("/api/config/recover", post(config_scopes::recover_config))
            .with_state(test_support::app())
            .layer(axum::middleware::map_response(ApiError::normalize));
        for (method, path, payload, status, code) in [
            (
                "GET",
                "/api/missing",
                "",
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "GET",
                "/api/config/recover",
                "",
                StatusCode::METHOD_NOT_ALLOWED,
                "bad_request",
            ),
            (
                "POST",
                "/api/config/recover",
                "{}",
                StatusCode::UNPROCESSABLE_ENTITY,
                "bad_request",
            ),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header("content-type", "application/json")
                        .body(Body::from(payload))
                        .unwrap(),
                )
                .await
                .unwrap();
            if status == StatusCode::METHOD_NOT_ALLOWED {
                assert!(response.headers().contains_key("allow"));
            }
            let value = body(response, status).await;
            assert_eq!(value["code"], code);
            assert!(value["error"].is_string());
        }
        for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            let response = ApiError::normalize(status.into_response()).await;
            assert_eq!(body(response, status).await["code"], "bad_request");
        }
    }

    #[tokio::test]
    async fn explicit_local_codes_keep_their_data_and_remote_v1_keeps_its_shape() {
        let response = tasks::SettleError::Uncommitted {
            task: "t1".into(),
            count: 3,
        }
        .into_response();
        let value = body(ApiError::normalize(response).await, StatusCode::CONFLICT).await;
        assert_eq!(value["code"], "uncommitted_changes");
        assert_eq!(value["uncommitted"], 3);
        for value in [
            json!({"code":"folder_copy_conflicts","error":"Choose a file","conflicts":[{"path":"a"}]}),
            json!({"error":{"code":"pairing_expired","message":"Changed wording"}}),
        ] {
            let response = (StatusCode::CONFLICT, Json(value.clone())).into_response();
            assert_eq!(
                body(ApiError::normalize(response).await, StatusCode::CONFLICT).await,
                value
            );
        }
    }
}

fn not_found(what: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("{what} not found"))
}

fn conflict(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::CONFLICT, msg.into())
}

type ApiResult<T> = std::result::Result<Json<T>, ApiError>;

// ---------- derived views ----------

impl App {
    fn has_git(&self) -> bool {
        if self.git.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        if self.common.join("HEAD").is_file() {
            self.git.store(true, std::sync::atomic::Ordering::Relaxed);
            return true;
        }
        false
    }

    fn require_git(&self) -> std::result::Result<(), ApiError> {
        if self.has_git() {
            Ok(())
        } else {
            Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "{} isn't a git repository",
                    self.repo.file_name().unwrap_or_default().to_string_lossy()
                ),
            ))
        }
    }

    fn process(&self, term: Option<&Arc<Terminal>>) -> Option<process_metrics::Process> {
        self.processes.lock().unwrap().tree(term?.pid()?)
    }

    fn persist_root(&self, root: &RootRecord) {
        if let Err(e) = store_writer::for_path(
            &self.root_persistence,
            &self.dot.join("root.json"),
            self.board_write_error.clone(),
        )
        .map(|writer| writer.queue(root))
        {
            eprintln!("treadle: failed to save root: {e:#}");
        }
    }

    fn run(&self, id: &str) -> std::result::Result<RunRecord, ApiError> {
        if id == ROOT {
            Ok(self.root.lock().unwrap().run.clone())
        } else {
            Ok(self.task(id)?.run)
        }
    }

    fn with_run<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut RunRecord) -> T,
    ) -> std::result::Result<T, ApiError> {
        if id == ROOT {
            let mut root = self.root.lock().unwrap();
            let result = f(&mut root.run);
            self.persist_root(&root);
            Ok(result)
        } else {
            self.with_task(id, |task| Ok(f(&mut task.run)))
        }
    }

    fn persist(&self, store: &Store) {
        self.settled_revision
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        self.persist_live(store);
    }

    fn persist_live(&self, store: &Store) {
        self.board_revision
            .fetch_add(1, std::sync::atomic::Ordering::Release);
        if let Err(e) = self.store_writer().map(|writer| writer.queue(store)) {
            eprintln!("treadle: failed to save state: {e:#}");
        }
    }

    fn store_writer(&self) -> std::io::Result<Arc<store_writer::Writer>> {
        store_writer::for_path(
            &self.persistence,
            &self.state_file,
            self.board_write_error.clone(),
        )
    }

    fn board_write_error(&self) -> Option<String> {
        let errors = self.board_write_error.lock().unwrap();
        (!errors.is_empty()).then(|| errors.values().cloned().collect::<Vec<_>>().join("\n"))
    }

    async fn flush_store_durable(&self) -> std::result::Result<(), ApiError> {
        let writer = self.persistence.lock().unwrap().clone();
        if let Some(writer) = writer {
            tokio::task::spawn_blocking(move || writer.flush_durable())
                .await
                .map_err(|error| anyhow!("state writer failed: {error}"))?
                .map_err(anyhow::Error::from)?;
        }
        let root = self.root_persistence.lock().unwrap().clone();
        if let Some(writer) = root {
            tokio::task::spawn_blocking(move || writer.flush_durable())
                .await
                .map_err(|error| anyhow!("root writer failed: {error}"))?
                .map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    async fn flush_store(&self) -> std::result::Result<(), ApiError> {
        let writer = self.persistence.lock().unwrap().clone();
        if let Some(writer) = writer {
            tokio::task::spawn_blocking(move || writer.flush())
                .await
                .map_err(|error| anyhow!("state writer failed: {error}"))?
                .map_err(anyhow::Error::from)?;
        }
        let root = self.root_persistence.lock().unwrap().clone();
        if let Some(writer) = root {
            tokio::task::spawn_blocking(move || writer.flush())
                .await
                .map_err(|error| anyhow!("root writer failed: {error}"))?
                .map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    fn term(&self, id: &str) -> Option<Arc<Terminal>> {
        self.terms.lock().unwrap().get(id).cloned()
    }

    /// Serialize process starts and settlement for each task.
    fn lifecycle(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.lifecycle
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    fn check_lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.check_locks
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    fn cua_lock(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.cua_locks
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_default()
            .clone()
    }

    fn overall(&self) -> Progress {
        let mut progress = Progress::default();
        for t in &self.store.lock().unwrap().tasks {
            progress += t.progress();
        }
        if let Ok(summaries) = archive::summaries(self) {
            let store = self.store.lock().unwrap();
            for task in summaries
                .iter()
                .filter(|archived| !store.tasks.iter().any(|live| live.id == archived.id))
            {
                progress += task.progress;
            }
        }
        progress
    }

    fn with_task<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut TaskRecord) -> std::result::Result<T, ApiError>,
    ) -> std::result::Result<T, ApiError> {
        let edit = |task: &mut TaskRecord| -> std::result::Result<T, ApiError> {
            let before = task.merge.as_ref().map(|record| {
                serde_json::json!([
                    record.state,
                    record.held,
                    record.queued,
                    record.reason,
                    record.error
                ])
            });
            let messages = task
                .merge
                .as_ref()
                .map(|record| record.messages.clone())
                .unwrap_or_default();
            let out = f(task)?;
            let after = task.merge.as_ref().map(|record| {
                serde_json::json!([
                    record.state,
                    record.held,
                    record.queued,
                    record.reason,
                    record.error
                ])
            });
            let now = now_ms();
            if before != after {
                task.merge_updated_at = Some(now);
            }
            if let Some(record) = &task.merge {
                let common = messages
                    .iter()
                    .zip(&record.messages)
                    .take_while(|(a, b)| a == b)
                    .count();
                task.merge_message_times.resize(common, None);
                task.merge_message_times
                    .resize(record.messages.len(), Some(now));
            }
            Ok(out)
        };
        let mut store = self.store.lock().unwrap();
        if let Some(task) = store.tasks.iter_mut().find(|t| t.id == id) {
            let was_settled = task.settled;
            let out = edit(task)?;
            if was_settled || task.settled {
                self.persist(&store);
            } else {
                self.persist_live(&store);
            }
            return Ok(out);
        }
        drop(store);
        let mut task = archive::record(&self.dot, id)?.ok_or_else(|| not_found("task"))?;
        let out = edit(&mut task)?;
        archive::update(self, &task)?;
        Ok(out)
    }

    fn task(&self, id: &str) -> std::result::Result<TaskRecord, ApiError> {
        if let Some(task) = self
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .find(|t| t.id == id)
            .cloned()
        {
            return Ok(task);
        }
        archive::record(&self.dot, id)?.ok_or_else(|| not_found("task"))
    }

    async fn verified_worktree<'a>(
        &self,
        task: &'a TaskRecord,
    ) -> anyhow::Result<Option<&'a Path>> {
        let Some(path) = task.worktree.as_deref().filter(|path| path.exists()) else {
            return Ok(None);
        };
        git::verify_worktree(path, &self.common, task.branch.as_deref(), true).await?;
        Ok(Some(path))
    }
}

#[cfg(test)]
mod tests {
    use super::machine::server_lock;

    use super::test_support::TestDir;

    async fn open_board(dir: &TestDir) -> anyhow::Result<(super::Shared, axum::Router)> {
        super::open_project_with_config(
            &dir.0,
            Default::default(),
            dir.0.join("global/config.json"),
        )
        .await
    }

    #[tokio::test]
    async fn removed_sub_agent_routes_return_not_found() {
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let dir = TestDir::new();
        let (app, router) = open_board(&dir).await.unwrap();
        for (method, uri) in [
            ("GET", "/api/tasks/root/sub-agents"),
            ("POST", "/api/tasks/root/sub-agents"),
            ("GET", "/api/tasks/root/sub-agents/results?wait=true"),
            ("POST", "/api/tasks/t1/sub-done"),
            ("POST", "/api/tasks/t1/sub-stop"),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {uri}");
        }
        drop(router);
        super::close_project(&app).await.unwrap();
    }

    #[tokio::test]
    async fn old_state_fields_are_ignored_without_losing_tasks() {
        use serde_json::json;

        for version in [None, Some(1)] {
            let dir = TestDir::new();
            let dot = dir.0.join(".treadle");
            std::fs::create_dir_all(&dot).unwrap();
            let host = super::test_support::task();
            let guest = crate::model::TaskRecord {
                id: "t2".into(),
                title: "Guest".into(),
                workspace: Some(host.id.clone()),
                manual: true,
                ..host.clone()
            };
            let mut old = serde_json::to_value(crate::model::Store {
                next_task: 3,
                tasks: vec![host, guest],
                ..Default::default()
            })
            .unwrap();
            match version {
                Some(version) => old["version"] = json!(version),
                None => {
                    old.as_object_mut().unwrap().remove("version");
                }
            }
            for (index, task) in old["tasks"].as_array_mut().unwrap().iter_mut().enumerate() {
                task["sub_of"] = if index == 0 { json!(null) } else { json!("t1") };
                task["write"] = json!(index != 0);
                task["result"] = if index == 0 {
                    json!(null)
                } else {
                    json!({"findings": []})
                };
                task["sub_agents"] = json!([{"id": "t2", "result": null}]);
            }
            std::fs::write(dot.join("state.json"), serde_json::to_vec(&old).unwrap()).unwrap();

            let (app, router) = open_board(&dir).await.unwrap();
            assert_eq!(app.store.lock().unwrap().next_task, 3);
            assert_eq!(app.store.lock().unwrap().tasks.len(), 2);
            assert_eq!(app.task("t2").unwrap().workspace.as_deref(), Some("t1"));
            assert!(app.task("t2").unwrap().manual);
            let state = serde_json::to_value(app.state_view()).unwrap();
            for task in state["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .chain([&state["root"]])
            {
                for field in ["sub_of", "write", "result", "sub_agents"] {
                    assert!(task.get(field).is_none(), "state view still has {field}");
                }
            }
            let detail = serde_json::to_value(app.view(&app.task("t2").unwrap())).unwrap();
            for field in ["sub_of", "write", "result", "sub_agents"] {
                assert!(detail.get(field).is_none(), "task view still has {field}");
            }
            app.with_task("t2", |task| {
                task.title = "Retained guest".into();
                Ok(())
            })
            .unwrap();
            app.flush_store().await.unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(dot.join("state.json")).unwrap()).unwrap();
            assert_eq!(saved["tasks"].as_array().unwrap().len(), 2);
            for task in saved["tasks"].as_array().unwrap() {
                for field in ["sub_of", "write", "result", "sub_agents"] {
                    assert!(task.get(field).is_none(), "record still has {field}");
                }
            }
            let reloaded: crate::model::Store = serde_json::from_value(saved).unwrap();
            assert_eq!(reloaded.tasks[1].title, "Retained guest");
            drop(router);
            super::close_project(&app).await.unwrap();
        }
    }

    #[tokio::test]
    async fn board_files_refuse_future_versions_without_overwriting_any_file() {
        for name in ["state.json", "root.json", "shells.json"] {
            let dir = TestDir::new();
            let dot = dir.0.join(".treadle");
            std::fs::create_dir_all(&dot).unwrap();
            let original = match name {
                "state.json" => br#"{"version":2,"next_task":7,"tasks":[]}"#.as_slice(),
                "root.json" => br#"{"version":2}"#.as_slice(),
                _ => br#"{"version":2,"records":[]}"#.as_slice(),
            };
            std::fs::write(dot.join(name), original).unwrap();
            let error = open_board(&dir).await.err().expect("future version opened");
            let message = format!("{error:#}");
            assert!(message.contains(name), "{message}");
            assert!(message.contains('2') && message.contains('1'), "{message}");
            assert_eq!(std::fs::read(dot.join(name)).unwrap(), original);
            assert!(!dot.join("state.json.tmp").exists());
        }
        let dir = TestDir::new();
        let original = br#"{"version":2,"task_id":"t1","repo":"/tmp/project"}"#;
        std::fs::write(dir.0.join("task.json"), original).unwrap();
        let error = crate::client::marker(&dir.0)
            .err()
            .expect("future marker opened");
        assert!(format!("{error:#}").contains("task.json"));
        assert_eq!(std::fs::read(dir.0.join("task.json")).unwrap(), original);
    }

    #[tokio::test]
    async fn missing_board_opens_but_unreadable_and_malformed_boards_do_not() {
        let dir = TestDir::new();
        let (app, router) = open_board(&dir).await.unwrap();
        assert!(app.store.lock().unwrap().tasks.is_empty());
        drop(router);
        drop(app);

        for name in ["state.json", "shells.json"] {
            let dir = TestDir::new();
            let path = dir.0.join(".treadle").join(name);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("keep"), b"untouched").unwrap();
            let error = open_board(&dir)
                .await
                .err()
                .expect("unreadable board opened");
            assert!(
                error
                    .chain()
                    .any(|cause| cause.downcast_ref::<std::io::Error>().is_some())
            );
            assert_eq!(std::fs::read(path.join("keep")).unwrap(), b"untouched");

            std::fs::remove_dir_all(&path).unwrap();
            std::fs::write(&path, b"invalid json").unwrap();
            let error = open_board(&dir)
                .await
                .err()
                .expect("malformed board opened");
            assert!(format!("{error:#}").contains(name));
            if name == "state.json" {
                assert!(format!("{error:#}").contains("state.json.last-good"));
            }
            assert_eq!(std::fs::read(&path).unwrap(), b"invalid json");
        }
    }

    #[tokio::test]
    async fn versionless_board_files_save_as_version_one() {
        let dir = TestDir::new();
        let dot = dir.0.join(".treadle");
        std::fs::create_dir_all(&dot).unwrap();
        for (name, bytes) in [
            ("state.json", r#"{"next_task":7,"tasks":[]}"#),
            ("root.json", "{}"),
            ("shells.json", r#"{"records":[]}"#),
        ] {
            std::fs::write(dot.join(name), bytes).unwrap();
        }
        let (app, router) = open_board(&dir).await.unwrap();
        assert_eq!(app.store.lock().unwrap().next_task, 7);
        app.flush_store().await.unwrap();
        super::shells::checkpoint(&app).await;
        for name in ["state.json", "root.json", "shells.json"] {
            let value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(dot.join(name)).unwrap()).unwrap();
            assert_eq!(value["version"], 1, "{name}");
        }
        drop(router);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn permission_denied_board_reads_preserve_the_file_bytes() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        for (name, original) in [
            (
                "state.json",
                br#"{"version":1,"next_task":7,"tasks":[]}"#.as_slice(),
            ),
            ("shells.json", br#"{"version":1,"records":[]}"#.as_slice()),
        ] {
            let dir = TestDir::new();
            let dot = dir.0.join(".treadle");
            std::fs::create_dir_all(&dot).unwrap();
            let path = dot.join(name);
            std::fs::write(&path, original).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0)).unwrap();
            let result = open_board(&dir).await;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            let error = result.err().expect("permission-denied file opened");
            assert!(error.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
            }));
            assert_eq!(std::fs::read(path).unwrap(), original);
        }
    }

    #[tokio::test]
    async fn archived_task_mutations_keep_merge_timestamps() {
        let app = super::test_support::app();
        let mut task = super::test_support::task();
        task.settled = true;
        task.settled_at = Some(123);
        task.prompt = "Retained archive payload".into();
        task.merge = Some(crate::merge::Record {
            messages: vec!["queued: earlier".into()],
            ..Default::default()
        });
        task.merge_message_times = vec![Some(42)];
        task.merge_updated_at = Some(42);
        app.store.lock().unwrap().tasks.push(task);
        super::archive::archive_tasks(&app, &["t1".into()])
            .await
            .unwrap();
        assert!(app.store.lock().unwrap().tasks.is_empty());

        let before = crate::model::now_ms();
        let result = app
            .with_task("t1", |task| {
                let merge = task.merge.as_mut().unwrap();
                merge.state = crate::merge::State::Running;
                merge.messages.push("checking: new".into());
                Ok(17)
            })
            .unwrap();
        assert_eq!(result, 17);
        let archived = app.task("t1").unwrap();
        assert_eq!(archived.prompt, "Retained archive payload");
        assert!(archived.merge_updated_at.unwrap() >= before);
        assert_eq!(archived.merge_message_times[0], Some(42));
        assert!(archived.merge_message_times[1].unwrap() >= before);
        assert!(
            app.store.lock().unwrap().tasks.is_empty(),
            "archive edits stay out of the live store"
        );

        app.with_task("t1", |task| {
            task.title = "Updated title".into();
            Ok(())
        })
        .unwrap();
        let repeated = app.task("t1").unwrap();
        assert_eq!(repeated.title, "Updated title");
        assert_eq!(repeated.merge_updated_at, archived.merge_updated_at);
        assert_eq!(repeated.merge_message_times, archived.merge_message_times);
    }

    #[test]
    fn machine_activity_ignores_paused_agents_even_with_old_compaction_state() {
        let app = super::test_support::app();
        app.machine_peers
            .lock()
            .unwrap()
            .push(std::sync::Arc::downgrade(&app));
        app.root.lock().unwrap().agent = Some(crate::model::Agent::Codex);
        app.compacting.lock().unwrap().insert(super::ROOT.into());
        assert_eq!(app.state_view().server_busy_agents, Some(1));
        app.with_run(super::ROOT, |run| {
            run.paused = true;
            run.hibernated = true;
        })
        .unwrap();
        assert_eq!(app.state_view().server_busy_agents, Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn daemon_ownership_is_exclusive_and_released_when_the_owner_exits() {
        let dir = TestDir::new();
        let first = server_lock(&dir.0).unwrap();
        assert!(server_lock(&dir.0).is_err());
        drop(first);
        // A concurrent test's fork can retain the descriptor until it execs.
        crate::test_wait::until("daemon lock release", || server_lock(&dir.0).ok());
    }
}
