mod exit;
mod lease;
mod limits;
pub(crate) mod log_file;
pub(crate) mod shell_path;
#[path = "remote/mod.rs"]
pub(super) mod remote;
pub(super) mod update;
mod usage;
use super::*;
use axum::extract::Request;
use tower::ServiceExt;

type Machine = Arc<Server>;
struct Tenant {
    app: Shared,
    router: Router,
}
struct Server {
    remote: Arc<remote::Gateway>,
    tenants: tokio::sync::Mutex<HashMap<String, Tenant>>,
    socket: PathBuf,
    access: Option<tcp::Access>,
    with_root: bool,
    restore: bool,
    registry: PathBuf,
    /// The open tenants' repos, sorted; app leases receive every change.
    projects: tokio::sync::watch::Sender<Vec<PathBuf>>,
    peers: Arc<update::Peers>,
    /// Native profiles, imported once per project for every tenant.
    native_profiles: profiles::cache::Cache,
    opening: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    no_lease: bool,
    lease: Mutex<lease::Lease>,
    started_at: u64,
    quit: tokio::sync::Notify,
    /// Why `quit` was notified; the first reason wins.
    exit: Mutex<Option<String>>,
    stopping: tokio::sync::Notify,
}

#[derive(Deserialize)]
struct Open {
    repo: PathBuf,
    #[serde(default = "resume_default")]
    resume_working: bool,
}

fn resume_default() -> bool {
    true
}

impl Server {
    /// Asks `serve` to shut down and records why.
    fn stop(&self, reason: String) {
        self.exit.lock().unwrap().get_or_insert(reason);
        self.quit.notify_one();
    }

    fn marker(&self, project: Option<&str>) -> serde_json::Value {
        let mut marker = serde_json::json!({"socket":self.socket,"pid":std::process::id(),"build_id":crate::build_id::BUILD_ID});
        if let Some(id) = project {
            marker["project"] = id.into();
        }
        if let Some(access) = &self.access {
            marker["url"] = access.origin.clone().into();
            marker["token"] = access.token.clone().into();
        }
        marker
    }

    /// Records the open tenants for restarts, then tells app leases.
    fn persist_projects(&self, tenants: &HashMap<String, Tenant>) -> Result<()> {
        let mut repos: Vec<_> = tenants
            .values()
            .map(|tenant| tenant.app.repo.clone())
            .collect();
        repos.sort();
        tcp::private_write(&self.registry, &serde_json::to_vec(&repos)?)?;
        self.projects.send_if_modified(|listed| {
            let changed = *listed != repos;
            *listed = repos;
            changed
        });
        Ok(())
    }

    async fn open(&self, repo: &Path, resume: bool) -> Result<serde_json::Value> {
        let _profile = crate::pty_host::profile::scope!("machine_open", repo.to_str());
        let folder = std::fs::canonicalize(repo)?;
        let repo = git::repo_root(&folder).await.unwrap_or(folder);
        let repo = std::fs::canonicalize(repo)?;
        let id = crate::transport::project_id(&repo);
        let gate = self
            .opening
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_default()
            .clone();
        let _guard = gate.lock_owned().await;
        if !self.tenants.lock().await.contains_key(&id) {
            let (app, router) = {
                let _profile =
                    crate::pty_host::profile::scope!("machine_load_project", repo.to_str());
                crate::pty_host::profile::timed(
                    "machine_load_poll",
                    repo.to_str(),
                    open_project(&repo, self.peers.clone(), self.native_profiles.clone()),
                )
                .await?
            };
            let marker = self.marker(Some(&id));
            tcp::private_write(&app.dot.join("daemon.json"), marker.to_string().as_bytes())?;
            self.peers.lock().unwrap().push(Arc::downgrade(&app));
            let mut tenants = self.tenants.lock().await;
            tenants.insert(
                id.clone(),
                Tenant {
                    app: app.clone(),
                    router,
                },
            );
            if self
                .peers
                .update
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
                && let Err(error) = self.persist_projects(&tenants)
            {
                tenants.remove(&id);
                return Err(error);
            }
            if self
                .peers
                .update
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                start_project(app, self.with_root, self.restore && resume);
            }
        }
        Ok(serde_json::json!({"id":id,"repo":repo,"socket":self.socket,
            "pid":std::process::id(),"build_id":crate::build_id::BUILD_ID}))
    }

    async fn close_all(&self) {
        let tenants = std::mem::take(&mut *self.tenants.lock().await);
        futures_util::future::join_all(tenants.into_values().map(|tenant| async move {
            if let Err(error) = close_project(&tenant.app).await {
                eprintln!("treadle: shutdown: {error:#}");
            }
        }))
        .await;
    }
}

async fn open(
    State(server): State<Machine>,
    Json(body): Json<Open>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _gate = server.peers.update.gate.read().await;
    server
        .open(&body.repo, body.resume_working)
        .await
        .map(Json)
        .map_err(|error| conflict(error.to_string()))
}

async fn projects(State(server): State<Machine>) -> Json<serde_json::Value> {
    let tenants: Vec<_> = server
        .tenants
        .lock()
        .await
        .iter()
        .map(|(id, tenant)| (id.clone(), tenant.app.clone()))
        .collect();
    let update = server.peers.update.observation.lock().unwrap().clone();
    Json(crate::pty::Host::blocking(move || {
        let projects: Vec<_> = tenants
            .iter()
            .map(|(id, app)| project_info(id, app))
            .collect();
        serde_json::json!({"pid":std::process::id(),"build_id":crate::build_id::BUILD_ID,
            "socket":server.socket,"update":update,"busy_agents":tenants.first().and_then(|(_, app)|app.machine_busy_agents()).unwrap_or(0),
            "projects":projects})
    }).await)
}

fn project_info(id: &str, app: &App) -> serde_json::Value {
    let (name, busy_agents, state) = app.project_summary();
    serde_json::json!({
        "id": id,
        "repo": app.repo,
        "name": name,
        "update": update::observation(app),
        "busy_agents": busy_agents,
        "state": state,
    })
}

async fn info(State(server): State<Machine>) -> Json<serde_json::Value> {
    let tenants = server.tenants.lock().await;
    Json(serde_json::json!({
        "pid": std::process::id(),
        "build_id": crate::build_id::BUILD_ID,
        "started_at": server.started_at,
        "socket": server.socket,
        "lease_state": server.lease.lock().unwrap().state(),
        "update": server.peers.update.observation.lock().unwrap().clone(),
        "busy_agents": tenants.values().next()
            .and_then(|tenant| tenant.app.machine_busy_agents()).unwrap_or(0),
    }))
}

async fn close(
    State(server): State<Machine>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let _machine_gate = server.peers.update.gate.read().await;
    let gate = server
        .opening
        .lock()
        .unwrap()
        .entry(id.clone())
        .or_default()
        .clone();
    let _guard = gate.lock_owned().await;
    let tenant = server
        .tenants
        .lock()
        .await
        .remove(&id)
        .ok_or_else(|| not_found("project"))?;
    server.persist_projects(&*server.tenants.lock().await)?;
    close_project(&tenant.app)
        .await
        .map_err(|error| conflict(error.to_string()))?;
    let _ = std::fs::remove_file(tenant.app.dot.join("daemon.json"));
    Ok(Json(serde_json::json!({"ok":true})))
}

async fn route(State(server): State<Machine>, mut request: Request) -> Response {
    let _profile = crate::pty_host::profile::scope!("http_route", Some(request.uri().path()));
    if request.uri().path().starts_with("/api/remote/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(rest) = request
        .uri()
        .path_and_query()
        .and_then(|path| path.as_str().strip_prefix("/p/"))
    {
        if let Some((id, path)) = rest.split_once('/') {
            if let (Ok(id), Ok(uri)) = (
                id.parse::<axum::http::HeaderValue>(),
                format!("/{path}").parse(),
            ) {
                request.headers_mut().insert("x-treadle-project", id);
                *request.uri_mut() = uri;
            }
        }
    }

    if request.uri().path().starts_with("/api/remote/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Checks hold admission through final recording. A queued check must not
    // hold this read lock while the update is waiting to take the write lock.
    let check = request.method() == axum::http::Method::POST
        && request
            .uri()
            .path()
            .strip_prefix("/api/tasks/")
            .and_then(|path| path.strip_suffix("/check"))
            .is_some_and(|id| !id.is_empty() && !id.contains('/'));
    let _gate = if check
        || (request.uri().path() == "/api/state" && request.method() == axum::http::Method::GET)
    {
        None
    } else {
        Some(server.peers.update.gate.read().await)
    };
    if !server
        .peers
        .update
        .ready
        .load(std::sync::atomic::Ordering::Acquire)
        && request.uri().path() != "/api/state"
    {
        return conflict(
            "host attachment is unresolved; reconnect hosts before using tenant routes",
        )
        .into_response();
    }
    let id = request
        .headers()
        .get("x-treadle-project")
        .and_then(|v| v.to_str().ok());
    let usage_request =
        request.method() == axum::http::Method::GET && request.uri().path() == "/api/usage";
    let tenant = {
        let tenants = server.tenants.lock().await;
        id.and_then(|id| tenants.get(id))
            .or_else(|| {
                (!request.uri().path().starts_with("/api/"))
                    .then(|| tenants.values().next())
                    .flatten()
            })
            .map(|t| (t.router.clone(), t.app.clone()))
    };
    match tenant {
        Some((router, app)) => {
            let config_edit = request.method() != axum::http::Method::GET
                && request.uri().path().starts_with("/api/config");
            let input = request.uri().path().ends_with("/input");
            let work = async move {
                if crate::pty_host::profile::enabled() {
                    let path = request.uri().path().to_owned();
                    crate::pty_host::profile::timed(
                        "route_poll",
                        Some(&path),
                        router.oneshot(request),
                    )
                    .await
                    .unwrap()
                } else {
                    router.oneshot(request).await.unwrap()
                }
            };
            let response = if crate::pty::Host::in_blocking_pool() {
                work.await
            } else {
                crate::pty::Host::request_work(input, work).await
            };
            if config_edit && response.status().is_success() {
                for tenant in server.tenants.lock().await.values() {
                    tenant.app.reload_config();
                }
            }
            if usage_request && response.status().is_success() {
                usage::respond(response, app, server.registry.with_file_name("pty-hosts")).await
            } else {
                response
            }
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(
                serde_json::json!({"error":"open a project and send its id in X-Treadle-Project"}),
            ),
        )
            .into_response(),
    }
}

pub async fn serve(
    repo: Option<&Path>,
    tcp_address: Option<&str>,
    with_root: bool,
    restore: bool,
    no_lease: bool,
    grace_seconds: Option<u64>,
) -> Result<()> {
    let path = crate::transport::socket_path(repo.unwrap_or_else(|| Path::new(".")))?;
    let home = crate::config::global_config_path()?;
    let run = home.parent().unwrap().join("run");
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&run)?;
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700))?;
    crate::pty_host::profile::start(&run, "server");
    let _lock = server_lock(&run)?;
    limits::raise_open_files();
    let (socket, listener) = crate::transport::Socket::bind(path.clone())?;
    let tcp_listener = match tcp_address {
        Some(address) => Some(tokio::net::TcpListener::bind(address).await?),
        None => None,
    };
    let (token_file, access) = if let Some(listener) = &tcp_listener {
        let (file, token) = tcp::TokenFile::create(socket.path.with_extension("token"))?;
        let origin = format!("http://{}", listener.local_addr()?);
        (Some(file), Some(tcp::Access { token, origin }))
    } else {
        let _ = std::fs::remove_file(socket.path.with_extension("token"));
        (None, None)
    };
    let server = Arc::new(Server {
        remote: Arc::new(remote::Gateway::load(home.parent().unwrap())?),
        tenants: Default::default(),
        socket: path.clone(),
        access: access.clone(),
        with_root,
        restore,
        registry: run.join("projects.json"),
        projects: tokio::sync::watch::Sender::new(Vec::new()),
        peers: Default::default(),
        native_profiles: Default::default(),
        opening: Default::default(),
        no_lease,
        lease: Mutex::new(lease::Lease::new(grace_seconds.map(Duration::from_secs))),
        started_at: now_ms(),
        quit: Default::default(),
        exit: Default::default(),
        stopping: Default::default(),
    });
    let marker = server.marker(None);
    tcp::private_write(&run.join("server.json"), marker.to_string().as_bytes())?;
    if std::env::var_os("TREADLE_FIXTURE_RUN").is_none() {
        crate::cua::sweep_stale_fixtures();
    }
    let mut previous: Vec<PathBuf> = std::fs::read(&server.registry)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let loaded = server.load_update();
    let can_attach = match loaded {
        Ok(expected) => {
            previous.extend(expected);
            match server.attach_update_hosts() {
                Ok(()) => true,
                Err(error) => {
                    server.update_failure(&error);
                    false
                }
            }
        }
        Err(error) => {
            server.update_failure(&error);
            false
        }
    };
    previous.sort();
    previous.dedup();
    // A failed authentication/version probe is uncertainty, never permission to cold restore.
    if can_attach {
        futures_util::future::join_all(previous.into_iter().map(|project| {
            let server = server.clone();
            async move {
                if let Err(error) = server.open(&project, true).await {
                    eprintln!("treadle: project {}: {error:#}", project.display());
                    server.update_failure(&error);
                }
            }
        }))
        .await;
        if let Some(repo) = repo {
            if let Err(error) = server.open(repo, true).await {
                eprintln!("treadle: project: {error:#}");
                server.update_failure(&error);
            }
        }
        let opening_failed = server.peers.update.observation.lock().unwrap().phase == "failed";
        if !opening_failed {
            match server.finish_attachment().await {
                Ok(observation) => {
                    server.persist_projects(&*server.tenants.lock().await)?;
                    if observation.phase != "attaching" {
                        for tenant in server.tenants.lock().await.values() {
                            start_project(tenant.app.clone(), with_root, restore);
                        }
                    }
                }
                Err(error) => server.update_failure(&error),
            }
        }
    }
    let router = Router::new()
        .route("/api/projects", get(projects).post(open))
        .route("/api/projects/{id}", delete(close))
        .route("/api/lease", get(lease::upgrade))
        .route("/api/server", get(info))
        .fallback(route)
        .with_state(server.clone())
        .layer(axum::middleware::map_response(build_header));
    if server
        .peers
        .update
        .ready
        .load(std::sync::atomic::Ordering::Acquire)
    {
        remote::start(&server).await;
    }
    tokio::spawn(lease::watchdog(server.clone()));
    tokio::spawn(update::watch(server.clone()));
    let local_router = Router::new()
        .route("/api/server/prepare-update", post(update::prepare))
        .route("/api/server/update/{id}/detach", post(update::detach))
        .route("/api/server/update/{id}", delete(update::cancel))
        .route("/api/server/update/{id}/ack", post(update::acknowledge))
        .route("/api/server/update/{id}/retry", post(update::retry))
        .with_state(server.clone())
        .merge(router.clone());
    let local = axum::serve(
        listener,
        remote::local_router(server.clone(), local_router)
            .layer(axum::middleware::map_response(ApiError::normalize)),
    );
    use std::future::IntoFuture;
    let network = async move {
        if let (Some(listener), Some(access)) = (tcp_listener, access) {
            axum::serve(
                listener,
                router
                    .layer(axum::middleware::from_fn_with_state(access, tcp::authorize))
                    .layer(axum::middleware::map_response(ApiError::normalize)),
            )
            .await
        } else {
            std::future::pending().await
        }
    };
    let served = |result: std::io::Result<()>| match result {
        Ok(()) => ("serve error: the listener closed".to_owned(), None),
        Err(error) => (format!("serve error: {error}"), Some(error)),
    };
    let (reason, failure) = tokio::select! {
        result = local.into_future() => served(result),
        result = network => served(result),
        signal = shutdown_signal() => (format!("signal {signal}"), None),
        _ = server.quit.notified() => (
            server.exit.lock().unwrap().take().unwrap_or_else(|| "app quit".into()),
            None,
        ),
    };
    // Record why before closing tenants, so a hung close cannot delay it.
    exit::record(&run, &reason, server.started_at);
    server.stopping.notify_waiters();
    server.remote.stop().await;
    let detached = server.detach_update(&reason);
    if detached {
        for tenant in server.tenants.lock().await.values() {
            tenant
                .app
                .shutting_down
                .store(true, std::sync::atomic::Ordering::Release);
            tenant.app.collisions.stop();
        }
        drop(token_file);
        drop(socket);
        drop(_lock);
        // Keep admission and launch guards through runtime teardown, including
        // blocked old-controller work, after releasing the machine lock.
        return Ok(());
    }
    server.abort_update();
    let apps: Vec<_> = server
        .tenants
        .lock()
        .await
        .values()
        .map(|tenant| tenant.app.clone())
        .collect();
    if tokio::time::timeout(Duration::from_secs(8), server.close_all())
        .await
        .is_err()
    {
        // A slow input or git operation must not keep process groups alive on quit.
        for app in &apps {
            for term in app.terms.lock().unwrap().values() {
                term.kill();
            }
            for shell in app.shells.lock().unwrap().live.values() {
                shell.term.kill();
            }
            app.cua.stop_all();
        }
    }
    drop(token_file);
    match failure {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

pub(super) fn server_lock(run: &Path) -> Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(run.join("server.lock"))?;
    lock.try_lock()
        .context("a machine server is already running")?;
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_summaries_share_the_machine_busy_source() {
        let first = super::super::test_support::app();
        let second = super::super::test_support::app();
        let peers = vec![Arc::downgrade(&first), Arc::downgrade(&second)];
        *first.machine_peers.lock().unwrap() = peers.clone();
        *second.machine_peers.lock().unwrap() = peers;
        let mut task = super::super::test_support::task();
        task.agent = Some(Agent::Codex);
        first.store.lock().unwrap().tasks.push(task);
        assert_eq!(project_info("one", &first)["state"], "open");
        let _starting = first.starting("t1");
        assert_eq!(project_info("one", &first)["state"], "working");
        assert_eq!(project_info("one", &first)["busy_agents"], 1);
        assert_eq!(project_info("two", &second)["busy_agents"], 0);
        assert_eq!(second.machine_busy_agents(), Some(1));
        first.with_run("t1", |run| run.paused = true).unwrap();
        assert_eq!(project_info("one", &first)["state"], "open");
        assert_eq!(second.machine_busy_agents(), Some(0));
    }
}
