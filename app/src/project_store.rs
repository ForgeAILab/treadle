//! Best-effort window persistence and repository-scoped daemon discovery.

use crate::daemon::{self, Endpoint, State};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProject {
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub project: PathBuf,
    #[serde(default = "root")]
    pub workspace: String,
    #[serde(default)]
    pub tab: Option<String>,
}
fn root() -> String {
    "root".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    version: u32,
    pub projects: Vec<SavedProject>,
    pub selection: Option<Selection>,
    pub layouts: std::collections::BTreeMap<PathBuf, crate::panes::Layout>,
    pub panel_widths: std::collections::BTreeMap<PathBuf, crate::panel_widths::PanelWidths>,
}
impl Default for Saved {
    fn default() -> Self {
        Self {
            version: 1,
            projects: Vec::new(),
            selection: None,
            layouts: Default::default(),
            panel_widths: Default::default(),
        }
    }
}

impl Saved {
    pub fn attached(
        projects: impl Iterator<Item = (PathBuf, bool)>,
        selection: Option<Selection>,
    ) -> Self {
        let projects = projects
            .filter_map(|(path, persistent)| persistent.then_some(SavedProject { path }))
            .collect();
        let mut saved = Self {
            version: 1,
            projects,
            selection,
            layouts: Default::default(),
            panel_widths: Default::default(),
        };
        saved.retain_selection();
        saved
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::load_with(path, |path| fs::read(path))
    }

    fn load_with(
        path: &Path,
        read: impl FnOnce(&Path) -> std::io::Result<Vec<u8>>,
    ) -> Result<Self, String> {
        let result = (|| -> Result<Self, String> {
            let bytes = match read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let mut saved = Self::default();
                    saved.register_scratch();
                    return Ok(saved);
                }
                Err(error) => return Err(error.to_string()),
            };
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            if !value.is_object() {
                return Err("expected a project list object".into());
            }
            let mut saved: Self =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            if saved.version != 1 {
                return Err(format!(
                    "unsupported project list version {}; expected 1",
                    saved.version
                ));
            }
            saved.register_scratch();
            saved.retain_selection();
            Ok(saved)
        })();
        result.map_err(|error| {
            format!(
                "Could not load {}: {error}. The file will not be overwritten.",
                path.display()
            )
        })
    }
    pub fn register_scratch(&mut self) {
        if let Some(path) = crate::folder_project::scratch_path() {
            if !self
                .projects
                .iter()
                .any(|project| crate::folder_project::is_scratch(&project.path))
            {
                self.projects.push(SavedProject { path });
            }
        }
    }
    pub fn save(&self, path: &Path) {
        let write = || -> Result<(), Box<dyn std::error::Error>> {
            fs::create_dir_all(path.parent().ok_or("missing parent")?)?;
            let temp = path.with_extension("json.tmp");
            fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
            fs::rename(temp, path)?;
            Ok(())
        };
        let _ = write();
    }
    pub fn retain_selection(&mut self) {
        self.panel_widths
            .retain(|path, _| self.projects.iter().any(|project| &project.path == path));
        self.layouts
            .retain(|path, _| self.projects.iter().any(|project| &project.path == path));
        if self.selection.as_ref().is_some_and(|selected| {
            !self
                .projects
                .iter()
                .any(|project| project.path == selected.project)
        }) {
            self.selection = None;
        }
    }
}

pub fn location() -> Option<PathBuf> {
    std::env::var_os("TREADLE_HOME")
        .map(|home| PathBuf::from(home).join("app/projects.json"))
        .or_else(|| {
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home).join("Library/Application Support/Treadle/projects.json")
            })
        })
}

fn git(path: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(path)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("Choose a folder in a Git repository.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub fn main_worktree(path: &Path) -> Result<PathBuf, String> {
    if git(path, &["rev-parse", "--is-bare-repository"])? == "true" {
        return Err("A bare repository has no project folder.".into());
    }
    let common = git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let list = git(
        path,
        &[
            "--git-dir",
            &common,
            "worktree",
            "list",
            "--porcelain",
            "-z",
        ],
    )?;
    let main = list
        .split('\0')
        .find_map(|line| line.strip_prefix("worktree "))
        .ok_or("Git did not report a main worktree")?;
    fs::canonicalize(main).map_err(|error| error.to_string())
}

pub fn resolve(path: &Path) -> Result<(PathBuf, bool), String> {
    let folder = if crate::folder_project::is_scratch(path) {
        crate::folder_project::ensure_scratch(path)?
    } else {
        fs::canonicalize(path).map_err(|error| error.to_string())?
    };
    if crate::folder_project::is_scratch(path) {
        return Ok((folder, false));
    }
    if !folder.is_dir() {
        return Err("Choose a folder.".into());
    }
    if git(&folder, &["rev-parse", "--is-bare-repository"]).is_ok_and(|bare| bare == "true") {
        return Err("A bare repository has no project folder.".into());
    }
    if git(&folder, &["rev-parse", "--show-toplevel"]).is_ok() {
        Ok((main_worktree(&folder)?, true))
    } else {
        Ok((folder, false))
    }
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

pub fn binary_candidates(
    exe: &Path,
    override_bin: Option<PathBuf>,
    cwd: &Path,
    path: &std::ffi::OsStr,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(parent) = exe.parent() {
        candidates.push(parent.join("treadle"));
    }
    candidates.extend(override_bin);
    for base in [cwd.to_path_buf(), PathBuf::from(env!("CARGO_MANIFEST_DIR"))] {
        for profile in ["release", "debug"] {
            candidates.push(base.join("../target").join(profile).join("treadle"));
        }
    }
    candidates.extend(std::env::split_paths(path).map(|directory| directory.join("treadle")));
    candidates
}

pub fn binary() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    binary_candidates(
        &exe,
        std::env::var_os("TREADLE_BIN").map(PathBuf::from),
        &cwd,
        &std::env::var_os("PATH").unwrap_or_default(),
    )
    .into_iter()
    .find(|candidate| executable(candidate) && candidate != &exe)
    .and_then(|path| fs::canonicalize(path).ok())
    .ok_or_else(|| "Could not find treadle. Set TREADLE_BIN to the CLI binary.".into())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Marker {
    pub pid: u32,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub socket: Option<PathBuf>,
    #[serde(default)]
    pub build_id: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Update {
    #[default]
    Current,
    Available,
    Later,
    Restarted,
}

fn deferred() -> &'static std::sync::Mutex<std::collections::HashSet<PathBuf>> {
    static DEFERRED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    DEFERRED.get_or_init(Default::default)
}

fn deferred_key(repo: &Path) -> PathBuf {
    fs::read(repo.join(".treadle/daemon.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Marker>(&bytes).ok())
        .and_then(|marker| marker.socket)
        .unwrap_or_else(|| repo.to_path_buf())
}
pub fn later(repo: &Path) {
    deferred().lock().unwrap().insert(deferred_key(repo));
}

pub fn defer_update(
    repo: &Path,
    endpoint: &Endpoint,
    update: Option<&daemon::ServerUpdate>,
) -> Result<(), String> {
    if let Some(update) = update.filter(|update| update.pending()) {
        if !matches!(update.phase.as_str(), "waiting_checks" | "prepared") {
            return Err("The server has detached; reconnect to finish the update.".into());
        }
        let id = update
            .handoff_id
            .as_deref()
            .ok_or("Missing server handoff ID")?;
        daemon::update_action(
            endpoint,
            "DELETE",
            &format!("update/{}", daemon::path_segment(id)),
        )?;
    }
    later(repo);
    Ok(())
}

pub fn update(state: &State) -> Update {
    if state.build_id.as_deref() == Some(crate::build_id::BUILD_ID) {
        Update::Current
    } else {
        Update::Available
    }
}

pub fn busy(state: &State) -> bool {
    state
        .server_busy_agents
        .unwrap_or_else(|| busy_count(state))
        > 0
}

pub fn busy_count(state: &State) -> usize {
    state
        .workspaces()
        .filter(|task| {
            task.agent.as_deref() != Some("shell")
                && !task.paused
                && task.status != "hibernated"
                && (task.compacting
                    || [Some(task.status.as_str()), task.activity_status.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|status| {
                            matches!(status, "starting" | "working" | "waiting" | "stuck")
                        }))
        })
        .count()
}

pub struct Attachment {
    pub endpoint: Endpoint,
    pub repo: PathBuf,
    pub marker: Marker,
    pub started: bool,
    pub update: Update,
}

pub fn open_scratch() -> Result<Attachment, String> {
    let path = crate::folder_project::scratch_path().ok_or("Could not find your home folder")?;
    open_folder(&path)
}

pub fn open(path: &Path) -> Result<Attachment, String> {
    if crate::folder_project::is_scratch(path) {
        return open_scratch();
    }
    open_folder(path)
}

fn open_folder(path: &Path) -> Result<Attachment, String> {
    let (repo, _) = resolve(path)?;
    let marker = fs::read(repo.join(".treadle/daemon.json")).unwrap_or_default();
    if let Some((endpoint, marker, state)) = live(&repo, &marker) {
        return reconcile(repo, endpoint, marker, state, None, false, false);
    }
    attach(&repo, &binary()?)
}

/// True while `pid` names a running process. An exited process that its
/// parent has not reaped yet (a zombie) still answers `kill(pid, 0)`, but it
/// is dead: it holds no socket and will never answer again.
pub fn pid_alive(pid: u32) -> bool {
    if !(2..=i32::MAX as u32).contains(&pid) {
        return false;
    }
    #[cfg(unix)]
    {
        let exists = unsafe {
            libc::kill(pid as i32, 0) == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        };
        exists && !zombie(pid)
    }
    #[cfg(not(unix))]
    false
}

/// A zombie keeps its pid but has no task: process info fails with ESRCH
/// (or, in a short window while it exits, reports `SZOMB`).
#[cfg(target_os = "macos")]
fn zombie(pid: u32) -> bool {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if read == size {
        return info.pbi_status == libc::SZOMB;
    }
    read <= 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn zombie(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(')')
                .map(|(_, rest)| rest.trim_start().starts_with('Z'))
        })
        .unwrap_or(false)
}

fn live(repo: &Path, bytes: &[u8]) -> Option<(Endpoint, Marker, State)> {
    let marker: Marker = serde_json::from_slice(bytes).ok()?;
    if !pid_alive(marker.pid) {
        return None;
    }
    let endpoint = match &marker.socket {
        Some(path) => Endpoint::unix(path),
        None if marker.port != 0 => {
            Endpoint::parse(&format!("http://127.0.0.1:{}", marker.port)).ok()?
        }
        None => return None,
    };
    let endpoint = if let Some(project) = &marker.project {
        endpoint.project(project)
    } else {
        endpoint
    };
    daemon::hold_server_lease(&endpoint);
    let state: State = daemon::request_json(&endpoint, "GET", "/api/state", None).ok()?;
    (fs::canonicalize(&state.repo).ok()?.as_path() == repo).then_some((endpoint, marker, state))
}

fn server_home(repo: &Path) -> PathBuf {
    #[cfg(test)]
    {
        repo.join(".test-home/.treadle")
    }
    #[cfg(not(test))]
    {
        let _ = repo;
        std::env::var_os("TREADLE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".treadle"))
    }
}

/// `$TREADLE_HOME/run`: the machine server's marker, exit record and log.
pub(crate) fn run_dir() -> PathBuf {
    server_home(Path::new(".")).join("run")
}

pub fn ensure_machine() -> Result<Endpoint, String> {
    ensure_machine_at(
        &server_home(Path::new(".")),
        &binary()?,
        crate::app_lifecycle::Preferences::load().resume_working,
    )
}

/// Start server: `ensure_machine()`. When the server it spawned wrote to
/// `server.log`, a launch failure uses its last line. A predecessor's stopping
/// timeout keeps its own message even if the log grew during the wait.
pub fn start_server() -> Result<Endpoint, String> {
    start_server_at(&server_home(Path::new(".")), &binary()?)
}

fn start_server_at(home: &Path, bin: &Path) -> Result<Endpoint, String> {
    start_server_with_timeout(home, bin, PREDECESSOR_STOP_TIMEOUT)
}

fn start_server_with_timeout(
    home: &Path,
    bin: &Path,
    timeout: Duration,
) -> Result<Endpoint, String> {
    let log = home.join("run/server.log");
    let before = fs::metadata(&log).map_or(0, |meta| meta.len());
    ensure_machine_with_timeout(
        home,
        bin,
        crate::app_lifecycle::Preferences::load().resume_working,
        timeout,
    )
    .map_err(|error| {
        let MachineStartError::Failed(error) = error else {
            return error.message();
        };
        fs::metadata(&log)
            .is_ok_and(|meta| meta.len() != before)
            .then(|| last_line(&log))
            .flatten()
            .unwrap_or(error)
    })
}

fn last_line(path: &Path) -> Option<String> {
    log_tail(path)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

fn ensure_machine_at(home: &Path, bin: &Path, resume: bool) -> Result<Endpoint, String> {
    ensure_machine_with_timeout(home, bin, resume, PREDECESSOR_STOP_TIMEOUT)
        .map_err(MachineStartError::message)
}

fn ensure_machine_with_timeout(
    home: &Path,
    bin: &Path,
    resume: bool,
    timeout: Duration,
) -> Result<Endpoint, MachineStartError> {
    let run = home.join("run");
    let live = || -> Option<(Endpoint, Marker, serde_json::Value)> {
        let marker: Marker =
            serde_json::from_slice(&fs::read(run.join("server.json")).ok()?).ok()?;
        if !pid_alive(marker.pid) {
            return None;
        }
        let endpoint = Endpoint::unix(marker.socket.as_ref()?);
        let listing =
            daemon::request_json::<serde_json::Value>(&endpoint, "GET", "/api/projects", None)
                .ok()?;
        Some((endpoint, marker, listing))
    };
    if let Some((endpoint, marker, listing)) = live() {
        let current = listing["build_id"].as_str() == Some(crate::build_id::BUILD_ID);
        let observation = listing
            .get("update")
            .cloned()
            .map(serde_json::from_value::<daemon::ServerUpdate>)
            .transpose()
            .map_err(|e| e.to_string())?;
        if let Some(observation) = observation.filter(daemon::ServerUpdate::supported) {
            daemon::hold_machine_lease(&endpoint);
            if observation.phase == "waiting_checks" && !observation.can_prepare() {
                return Ok(endpoint);
            }
            if observation.pending()
                || (!current
                    && observation.can_prepare()
                    && !deferred()
                        .lock()
                        .unwrap()
                        .contains(&marker.socket.clone().unwrap_or_default()))
            {
                return handoff(home, &endpoint, marker.pid, bin, resume).map_err(Into::into);
            }
            return Ok(endpoint);
        } else {
            daemon::hold_machine_lease(&endpoint);
            return Ok(endpoint);
        }
    }
    launch_machine_with_timeout(home, bin, resume, timeout)
}

// serve gives close_all 8 s before its kill fallback; allow both to finish.
const PREDECESSOR_STOP_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
pub(crate) struct ExitRecord {
    pid: u32,
    pub(crate) reason: String,
    pub(crate) at_ms: u64,
}

pub(crate) fn matching_exit(run: &Path, pid: u32) -> Option<ExitRecord> {
    fs::read(run.join("last-exit.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ExitRecord>(&bytes).ok())
        .filter(|exit| exit.pid == pid)
}

#[derive(Debug)]
enum MachineStartError {
    Failed(String),
    PredecessorStopping { pid: u32, timeout: Duration },
}

impl MachineStartError {
    fn message(self) -> String {
        match self {
            Self::Failed(error) => error,
            Self::PredecessorStopping { pid, timeout } => format!(
                "The previous server (pid {pid}) is still stopping after {} s",
                timeout.as_secs_f64()
            ),
        }
    }
}

impl From<String> for MachineStartError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// Wait only when the lock holder's live marker also has an exit record.
/// The file drops (and releases any acquired lock) before the caller spawns.
fn wait_for_stopping_server(run: &Path, timeout: Duration) -> Result<bool, MachineStartError> {
    let Ok(file) = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(run.join("server.lock"))
    else {
        return Ok(false);
    };
    if !matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        return Ok(false);
    }
    let Some(marker) = fs::read(run.join("server.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Marker>(&bytes).ok())
        .filter(|marker| matching_exit(run, marker.pid).is_some() && pid_alive(marker.pid))
    else {
        return Ok(false);
    };
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(MachineStartError::PredecessorStopping {
                    pid: marker.pid,
                    timeout,
                });
            }
            Err(error) => {
                return Err(format!("Could not verify server lock release: {error}").into());
            }
        }
    }
}

fn launch_machine_at(home: &Path, bin: &Path, resume: bool) -> Result<Endpoint, String> {
    launch_machine_with_timeout(home, bin, resume, PREDECESSOR_STOP_TIMEOUT)
        .map_err(MachineStartError::message)
}

fn launch_machine_with_timeout(
    home: &Path,
    bin: &Path,
    resume: bool,
    timeout: Duration,
) -> Result<Endpoint, MachineStartError> {
    let run = home.join("run");
    fs::create_dir_all(&run).map_err(|e| e.to_string())?;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run.join("server.log"))
        .map_err(|e| e.to_string())?;
    let mut command = Command::new(bin);
    if !resume {
        command.arg("server").arg("--no-root").arg("--no-restore");
    } else {
        command.args(["server", "--no-root"]);
    }
    #[cfg(test)]
    command.env("TREADLE_FIXTURE_RUN", "1");
    command
        .env("PATH", crate::shell_path::hydrated_path())
        .env("TREADLE_HOME", home)
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    wait_for_stopping_server(&run, timeout)?;
    for attempt in 0..2 {
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start machine server: {e}"))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut exited = false;
        while Instant::now() < deadline && !exited {
            // A server that exits early cannot become ready; check once more in
            // case another one won the machine lock.
            exited = child.try_wait().is_ok_and(|status| status.is_some());
            let endpoint = fs::read(run.join("server.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Marker>(&bytes).ok())
                .filter(|marker| pid_alive(marker.pid))
                .and_then(|marker| marker.socket.map(Endpoint::unix));
            if let Some(endpoint) = endpoint
                && daemon::request_json::<serde_json::Value>(
                    &endpoint,
                    "GET",
                    "/api/projects",
                    None,
                )
                .is_ok()
            {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                daemon::hold_machine_lease(&endpoint);
                acknowledge(&endpoint)?;
                return Ok(endpoint);
            }
            if !exited {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        if !exited || attempt == 1 || !wait_for_stopping_server(&run, timeout)? {
            break;
        }
    }
    Err(format!(
        "Machine server did not become ready: {}",
        log_tail(&run.join("server.log"))
    )
    .into())
}

fn update_lock() -> &'static std::sync::Mutex<()> {
    static UPDATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    &UPDATE
}

fn update_problem(update: &daemon::ServerUpdate) -> String {
    if update.blockers.is_empty() {
        format!("Server update is {}. Reconnect to continue.", update.phase)
    } else {
        update.blockers.join("\n")
    }
}

fn acknowledge(endpoint: &Endpoint) -> Result<(), String> {
    let Some(update) = daemon::server_update(endpoint)? else {
        return Ok(());
    };
    if !update.pending() {
        return Ok(());
    }
    let id = update
        .handoff_id
        .as_deref()
        .ok_or("Missing server handoff ID")?;
    if !matches!(update.phase.as_str(), "attaching" | "failed") {
        return Err(update_problem(&update));
    }
    // A newly opened lease has not necessarily received its first acknowledgement.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match daemon::update_action(
            endpoint,
            "POST",
            &format!("update/{}/ack", daemon::path_segment(id)),
        ) {
            Ok(done) if done.phase == "complete" && done.compatible && done.blockers.is_empty() => {
                return Ok(());
            }
            Ok(other) => return Err(update_problem(&other)),
            Err(error) if Instant::now() < deadline => {
                if let Ok(Some(observed)) = daemon::server_update(endpoint)
                    && observed.phase == "failed"
                {
                    return Err(update_problem(&observed));
                }
                let _ = error;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    }
}

fn wait_for_server_lock(home: &Path) -> Result<(), String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(home.join("run/server.lock"))
        .map_err(|e| format!("Could not verify server lock release: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(error) => return Err(format!("Server has not released its update lock: {error}")),
        }
    }
}

fn handoff(
    home: &Path,
    endpoint: &Endpoint,
    source_pid: u32,
    bin: &Path,
    resume: bool,
) -> Result<Endpoint, String> {
    let _operation = update_lock().lock().unwrap();
    let endpoint = endpoint.machine();
    let server: serde_json::Value = daemon::request_json(&endpoint, "GET", "/api/server", None)?;
    let mut observed: daemon::ServerUpdate =
        serde_json::from_value(server["update"].clone()).map_err(|e| e.to_string())?;
    if !observed.supported() {
        return Err("This server does not support a live update.".into());
    }
    if observed.handoff_id.is_some() && matches!(observed.phase.as_str(), "attaching" | "failed") {
        if acknowledge(&endpoint).is_ok() {
            return Ok(endpoint);
        }
        observed =
            daemon::server_update(&endpoint)?.ok_or("Server update observation unavailable")?;
        if observed.phase != "failed" {
            return Err(update_problem(&observed));
        }
        let id = observed
            .handoff_id
            .as_deref()
            .ok_or("Missing server handoff ID")?;
        // A lost detach/retry response is ambiguous. Wait for the lock, never signal.
        let _ = daemon::update_action(
            &endpoint,
            "POST",
            &format!("update/{}/retry", daemon::path_segment(id)),
        );
    } else {
        if server["pid"].as_u64() != Some(source_pid as u64)
            && server["build_id"].as_str() == Some(crate::build_id::BUILD_ID)
        {
            return Ok(endpoint);
        }
        if !matches!(observed.phase.as_str(), "prepared" | "waiting_checks")
            && !observed.can_prepare()
        {
            return Err(update_problem(&observed));
        }
        if observed.phase != "prepared" {
            observed = daemon::update_action(&endpoint, "POST", "prepare-update")?;
        }
        if observed.phase != "prepared" {
            return Err(update_problem(&observed));
        }
        let id = observed
            .handoff_id
            .as_deref()
            .ok_or("Missing prepared server handoff ID")?;
        let _ = daemon::update_action(
            &endpoint,
            "POST",
            &format!("update/{}/detach", daemon::path_segment(id)),
        );
    }
    wait_for_server_lock(home)?;
    let replacement = launch_machine_at(home, bin, resume)?;
    let server: serde_json::Value = daemon::request_json(&replacement, "GET", "/api/server", None)?;
    if server["build_id"].as_str() != Some(crate::build_id::BUILD_ID) {
        return Err("The replacement server's build differs from this app.".into());
    }
    Ok(replacement)
}

fn open_on_machine(repo: &Path) -> Option<Attachment> {
    let marker: Marker =
        serde_json::from_slice(&fs::read(server_home(repo).join("run/server.json")).ok()?).ok()?;
    let endpoint = Endpoint::unix(marker.socket.as_ref()?);
    let project: serde_json::Value = daemon::request_json(
        &endpoint,
        "POST",
        "/api/projects",
        Some(serde_json::json!({"repo":repo,"resume_working":crate::app_lifecycle::Preferences::load().resume_working})),
    )
    .ok()?;
    let endpoint = endpoint.project(project["id"].as_str()?);
    daemon::hold_server_lease(&endpoint);
    let state: State = daemon::request_json(&endpoint, "GET", "/api/state", None).ok()?;
    Some(Attachment {
        endpoint,
        repo: repo.to_path_buf(),
        marker,
        started: false,
        update: update(&state),
    })
}

pub fn attach(path: &Path, bin: &Path) -> Result<Attachment, String> {
    let (repo, _) = resolve(path)?;
    let dot = repo.join(".treadle");
    let marker_file = dot.join("daemon.json");
    let previous = fs::read(&marker_file).unwrap_or_default();
    if let Some((endpoint, marker, state)) = live(&repo, &previous) {
        return reconcile(repo, endpoint, marker, state, Some(bin), false, false);
    }
    if let Some(attachment) = open_on_machine(&repo) {
        return Ok(attachment);
    }
    start(&repo, bin, false)
}

pub fn close(endpoint: &Endpoint) {
    let Some(id) = endpoint.project_id().map(str::to_owned) else {
        return;
    };
    let endpoint = endpoint.machine();
    std::thread::spawn(move || {
        let _ = daemon::request_json::<serde_json::Value>(
            &endpoint,
            "DELETE",
            &format!("/api/projects/{id}"),
            None,
        );
    });
}

pub fn restart_updated(path: &Path) -> Result<Attachment, String> {
    let (repo, _) = resolve(path)?;
    let bytes = fs::read(repo.join(".treadle/daemon.json")).map_err(|e| e.to_string())?;
    let (endpoint, marker, state) = live(&repo, &bytes).ok_or("Project daemon is unreachable.")?;
    reconcile(repo, endpoint, marker, state, None, true, false)
}

pub fn restart_idle(path: &Path) -> Result<Attachment, String> {
    let (repo, _) = resolve(path)?;
    let bytes = fs::read(repo.join(".treadle/daemon.json")).map_err(|e| e.to_string())?;
    let (endpoint, marker, state) = live(&repo, &bytes).ok_or("Server is unreachable.")?;
    reconcile(repo, endpoint, marker, state, None, false, true)
}

fn reconcile(
    repo: PathBuf,
    endpoint: Endpoint,
    marker: Marker,
    state: State,
    bin: Option<&Path>,
    force: bool,
    restart_current: bool,
) -> Result<Attachment, String> {
    let mut attachment = Attachment {
        endpoint,
        repo,
        marker,
        started: false,
        update: update(&state),
    };
    let pending = state
        .update
        .as_ref()
        .is_some_and(daemon::ServerUpdate::pending);
    if !restart_current && attachment.update == Update::Current && !pending {
        return Ok(attachment);
    }
    if !force
        && !pending
        && !restart_current
        && deferred()
            .lock()
            .unwrap()
            .contains(&deferred_key(&attachment.repo))
    {
        attachment.update = Update::Later;
        return Ok(attachment);
    }
    if let Some(observation) = state.update.as_ref().filter(|update| update.supported()) {
        if !attachment.endpoint.is_local() {
            return Ok(attachment);
        }
        if !force && !pending && !observation.can_prepare() {
            return Ok(attachment);
        }
        if !force && observation.phase == "waiting_checks" && !observation.can_prepare() {
            return Ok(attachment);
        }
        let resolved;
        let bin = match bin {
            Some(bin) => bin,
            None => {
                resolved = binary()?;
                &resolved
            }
        };
        handoff(
            &server_home(&attachment.repo),
            &attachment.endpoint,
            attachment.marker.pid,
            bin,
            crate::app_lifecycle::Preferences::load().resume_working,
        )?;
        let bytes =
            fs::read(attachment.repo.join(".treadle/daemon.json")).map_err(|e| e.to_string())?;
        let (endpoint, marker, state) = live(&attachment.repo, &bytes)
            .ok_or("Updated project is unreachable. Reconnect to continue.")?;
        attachment.endpoint = endpoint;
        attachment.marker = marker;
        attachment.update = if state.update.as_ref().is_some_and(|u| u.phase == "complete") {
            Update::Restarted
        } else {
            update(&state)
        };
        return Ok(attachment);
    }
    if !attachment.endpoint.is_local() || !force {
        return Ok(attachment);
    }
    let resolved;
    let bin = match bin {
        Some(bin) => bin,
        None => {
            resolved = binary()?;
            &resolved
        }
    };
    // Re-read ownership and activity immediately before signalling. A stale
    // marker must never stop another project's daemon or a replacement process.
    let bytes =
        fs::read(attachment.repo.join(".treadle/daemon.json")).map_err(|e| e.to_string())?;
    let (endpoint, marker, state) =
        live(&attachment.repo, &bytes).ok_or("Project daemon changed; reconnect and try again.")?;
    if marker.pid != attachment.marker.pid || endpoint != attachment.endpoint {
        return Err("Project daemon changed; reconnect and try again.".into());
    }
    if !restart_current && update(&state) == Update::Current {
        attachment.update = Update::Current;
        return Ok(attachment);
    }
    stop(&marker, Duration::from_secs(10))?;
    let mut attachment = start(&attachment.repo, bin, false)?;
    if attachment.update != Update::Current {
        return Err("The replacement daemon's build differs from this app. Check the bundled treadle binary.".into());
    }
    attachment.update = Update::Restarted;
    deferred()
        .lock()
        .unwrap()
        .remove(&deferred_key(&attachment.repo));
    Ok(attachment)
}

fn stop(marker: &Marker, timeout: Duration) -> Result<(), String> {
    #[cfg(unix)]
    if unsafe { libc::kill(marker.pid as i32, libc::SIGTERM) } != 0 {
        return Err(format!(
            "Could not stop project daemon: {}",
            std::io::Error::last_os_error()
        ));
    }
    #[cfg(not(unix))]
    return Err("Graceful daemon restart is unavailable on this platform.".into());
    let deadline = Instant::now() + timeout;
    while pid_alive(marker.pid) {
        if Instant::now() >= deadline {
            return Err(
                "Project daemon has not exited after 10 seconds. Reconnect to try again.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn start(repo: &Path, bin: &Path, no_restore: bool) -> Result<Attachment, String> {
    let dot = repo.join(".treadle");
    let marker_file = dot.join("daemon.json");
    let previous = fs::read(&marker_file).unwrap_or_default();
    fs::create_dir_all(&dot).map_err(|error| error.to_string())?;
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dot.join("daemon.log"))
        .map_err(|error| error.to_string())?;
    let mut command = Command::new(bin);
    #[cfg(test)]
    {
        let home = repo.join(".test-home");
        fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        command
            .env("SHELL", "/bin/sh")
            .env("TREADLE_FIXTURE_RUN", "1")
            .env("HOME", &home)
            .env("TREADLE_HOME", home.join(".treadle"));
    }
    command
        .env("PATH", crate::shell_path::hydrated_path())
        .args(["server", "--repo"])
        .arg(&repo)
        .arg("--no-root")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log);
    if no_restore || !crate::app_lifecycle::Preferences::load().resume_working {
        command.arg("--no-restore");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start treadle: {error}"))?;
    let spawned = child.id();
    #[cfg(test)]
    tests::own(repo, spawned);
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(bytes) = fs::read(&marker_file)
            && bytes != previous
            && let Some((endpoint, marker, state)) = live(repo, &bytes)
        {
            let started = marker.pid == spawned;
            return Ok(Attachment {
                endpoint,
                repo: repo.to_path_buf(),
                marker,
                started,
                update: update(&state),
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let last = last_line(&dot.join("daemon.log")).unwrap_or_else(|| "No daemon log output.".into());
    Err(format!(
        "Daemon did not become ready within 10 seconds: {last}"
    ))
}

fn log_tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    let size = file.metadata().map_or(0, |meta| meta.len());
    let _ = file.seek(SeekFrom::Start(size.saturating_sub(8192)));
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_eligibility_uses_only_the_daemons_observation() {
        let mut observation: daemon::ServerUpdate = serde_json::from_value(serde_json::json!({
            "capabilities":["future-handoff", "pty-host-handoff-v1"], "phase":"ready", "compatible":true,
            "hosts":2, "attached_hosts":2, "live_terminals":24
        }))
        .unwrap();
        assert!(observation.can_prepare());
        for phase in ["starting", "blocked", "failed", "attaching"] {
            observation.phase = phase.into();
            assert!(!observation.can_prepare());
        }
        observation.phase = "ready".into();
        observation
            .blockers
            .push("another tenant is draining a check".into());
        assert!(!observation.can_prepare());
        observation.blockers.clear();
        observation.capabilities = vec!["future-capability".into()];
        assert!(!observation.can_prepare());
        assert!(!observation.supported());
    }

    #[test]
    fn tcp_attachments_cannot_submit_update_transactions() {
        let endpoint = Endpoint::parse("http://127.0.0.1:1").unwrap();
        assert!(
            daemon::update_action(&endpoint, "POST", "prepare-update")
                .unwrap_err()
                .contains("does not manage")
        );
    }
    struct OwnedDaemon(u32);
    impl OwnedDaemon {
        fn stop(&self) -> bool {
            for signal in [libc::SIGTERM, libc::SIGKILL] {
                if !pid_alive(self.0) {
                    return true;
                }
                unsafe {
                    libc::kill(self.0 as i32, signal);
                }
                let deadline = crate::test_wait::deadline();
                while pid_alive(self.0) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            !pid_alive(self.0)
        }
    }
    impl Drop for OwnedDaemon {
        fn drop(&mut self) {
            if !self.stop() {
                eprintln!("test daemon {} did not exit after SIGKILL", self.0);
            }
        }
    }

    fn daemons() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, Vec<OwnedDaemon>>>
    {
        static DAEMONS: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashMap<PathBuf, Vec<OwnedDaemon>>>,
        > = std::sync::OnceLock::new();
        DAEMONS.get_or_init(Default::default)
    }

    pub(super) fn own(repo: &Path, pid: u32) {
        let owned = OwnedDaemon(pid);
        daemons()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get_mut(repo)
            .expect("real daemon tests must hold a Temp guard")
            .push(owned);
    }

    fn old_daemon(repo: &Path, build: &str, status: &str, delay: &str) -> OwnedDaemon {
        crate::fixture_cleanup::create_fixture_dirs(repo.join(".treadle")).unwrap();
        fs::write(
            repo.join(".treadle/config.json"),
            br#"{"hibernate":"pause"}"#,
        )
        .unwrap();
        let mut child = Command::new("/usr/bin/python3")
            .args(["-c", include_str!("../tests/data/project_store_fake.py")])
            .arg(repo)
            .args([build, status, delay])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let pid = child.id();
        let owned = OwnedDaemon(pid);
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        let deadline = crate::test_wait::deadline();
        while fs::read(repo.join(".treadle/daemon.json"))
            .ok()
            .and_then(|bytes| live(&repo.canonicalize().unwrap(), &bytes))
            .is_none()
        {
            assert!(Instant::now() < deadline, "fake old daemon did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        owned
    }

    fn cli() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/debug/treadle")
    }

    fn ready(endpoint: &Endpoint) {
        crate::test_wait::until("canonical update preflight", || {
            daemon::server_update(endpoint)
                .ok()
                .flatten()
                .filter(daemon::ServerUpdate::can_prepare)
        });
    }

    #[test]
    fn an_exited_server_restarts_and_opens_the_same_board() {
        let dir = Temp::new();
        let first = attach(&dir.0, &cli()).unwrap();
        let task: serde_json::Value = daemon::request_json(&first.endpoint, "POST", "/api/tasks",
            Some(serde_json::json!({"title":"Survive server exit","module":"manual","steps":[],"prompt":""}))).unwrap();
        assert!(OwnedDaemon(first.marker.pid).stop());
        let machine = start_server_at(&server_home(&dir.0), &cli()).unwrap();
        let second = attach(&dir.0, &cli()).unwrap();
        own(&dir.0, second.marker.pid);
        assert_ne!(first.marker.pid, second.marker.pid);
        assert_eq!(machine.url(), second.endpoint.machine().url());
        let board: serde_json::Value = daemon::request_json(&second.endpoint, "GET", "/api/state", None).unwrap();
        assert!(board["tasks"].as_array().unwrap().iter().any(|saved| saved["id"] == task["id"] && saved["title"] == task["title"]));
    }

    #[test]
    fn update_reattaches_two_tenants_and_reopen_keeps_the_acknowledged_server() {
        let dir = Temp::new();
        let other = Temp::new();
        let first = attach(&dir.0, &cli()).unwrap();
        let project: serde_json::Value = daemon::request_json(
            &first.endpoint.machine(),
            "POST",
            "/api/projects",
            Some(serde_json::json!({"repo":other.0})),
        )
        .unwrap();
        let second = first
            .endpoint
            .machine()
            .project(project["id"].as_str().unwrap());
        ready(&first.endpoint);
        let bytes = fs::read(dir.0.join(".treadle/daemon.json")).unwrap();
        let (endpoint, marker, state) = live(&dir.0, &bytes).unwrap();
        let updated = reconcile(
            dir.0.clone(),
            endpoint,
            marker,
            state,
            Some(&cli()),
            false,
            true,
        )
        .unwrap();
        own(&dir.0, updated.marker.pid);
        assert_ne!(updated.marker.pid, first.marker.pid);
        assert_eq!(updated.update, Update::Restarted);
        let a: State = daemon::request_json(&updated.endpoint, "GET", "/api/state", None).unwrap();
        let b: State = daemon::request_json(&second, "GET", "/api/state", None).unwrap();
        assert_eq!(a.update, b.update);
        assert_eq!(a.update.as_ref().unwrap().phase, "complete");
        let reopened = attach(&other.0, &cli()).unwrap();
        assert_eq!(reopened.marker.pid, updated.marker.pid);
        assert_eq!(reopened.update, Update::Current);
        let exit: serde_json::Value = serde_json::from_slice(
            &fs::read(server_home(&dir.0).join("run/last-exit.json")).unwrap(),
        )
        .unwrap();
        assert!(
            exit["reason"]
                .as_str()
                .unwrap()
                .starts_with("update handoff ")
        );
    }

    #[test]
    fn failed_replacement_launch_recovers_the_pending_transaction_on_reopen() {
        let dir = Temp::new();
        let first = attach(&dir.0, &cli()).unwrap();
        ready(&first.endpoint);
        let home = server_home(&dir.0);
        let error = handoff(
            &home,
            &first.endpoint,
            first.marker.pid,
            &dir.0.join("missing-server"),
            true,
        )
        .unwrap_err();
        assert!(
            error.starts_with("Could not start machine server"),
            "{error}"
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(home.join("run/update.json")).unwrap()).unwrap();
        let recovered = ensure_machine_at(&home, &cli(), true).unwrap();
        let update = daemon::server_update(&recovered).unwrap().unwrap();
        let marker: Marker =
            serde_json::from_slice(&fs::read(home.join("run/server.json")).unwrap()).unwrap();
        own(&dir.0, marker.pid);
        assert_eq!(update.phase, "complete");
        assert_eq!(update.handoff_id.as_deref(), saved["id"].as_str());
        assert_ne!(marker.pid, first.marker.pid);
    }

    #[test]
    fn matching_build_keeps_server_and_unknown_handoff_needs_explicit_restart() {
        let dir = Temp::new();
        let matching = old_daemon(&dir.0, crate::build_id::BUILD_ID, "idle", "0");
        let attached = attach(&dir.0, &cli()).unwrap();
        assert_eq!(attached.marker.pid, matching.0);
        assert_eq!(attached.update, Update::Current);
        assert!(!dir.0.join(".treadle/sigterm").exists());
        drop(matching);

        for build in ["missing", "older-bundle"] {
            let dir = Temp::new();
            let old = old_daemon(&dir.0, build, "idle", "0.3");
            let attached = attach(&dir.0, &cli()).unwrap();
            assert_eq!(attached.update, Update::Available);
            assert_eq!(attached.marker.pid, old.0);
            assert!(!dir.0.join(".treadle/sigterm").exists());
            let start = Instant::now();
            let bytes = fs::read(dir.0.join(".treadle/daemon.json")).unwrap();
            let (endpoint, marker, state) = live(&attached.repo, &bytes).unwrap();
            let attached = reconcile(
                attached.repo,
                endpoint,
                marker,
                state,
                Some(&cli()),
                true,
                false,
            )
            .unwrap();
            assert_eq!(attached.update, Update::Restarted);
            assert_ne!(old.0, attached.marker.pid);
            assert!(!pid_alive(old.0));
            assert!(start.elapsed() >= Duration::from_millis(300));
            assert!(dir.0.join(".treadle/finished-snapshot").exists());
            assert_eq!(
                attached.marker.build_id.as_deref(),
                Some(crate::build_id::BUILD_ID)
            );
            let state: State =
                daemon::request_json(&attached.endpoint, "GET", "/api/state", None).unwrap();
            assert_eq!(update(&state), Update::Current);
            assert_eq!(state.tasks[0].status, "hibernated");
            assert!(!state.tasks[0].has_terminal && !state.tasks[0].paused);
            assert_eq!(state.tasks[0].session.as_ref().unwrap().id, "saved-session");
        }
    }

    #[test]
    fn busy_agents_offer_restart_and_later_survives_reconnect_until_forced() {
        for status in ["working", "waiting", "starting", "stuck"] {
            let dir = Temp::new();
            let old = old_daemon(&dir.0, "previous-build", status, "0");
            let attached = attach(&dir.0, &cli()).unwrap();
            assert_eq!(attached.update, Update::Available);
            assert_eq!(attached.marker.pid, old.0);
            assert!(!dir.0.join(".treadle/sigterm").exists());
            later(&attached.repo);
            assert_eq!(attach(&dir.0, &cli()).unwrap().update, Update::Later);
            // An explicit binary keeps this test away from installed apps.
            let bytes = fs::read(dir.0.join(".treadle/daemon.json")).unwrap();
            let (endpoint, marker, state) = live(&attached.repo, &bytes).unwrap();
            let restarted = reconcile(
                attached.repo,
                endpoint,
                marker,
                state,
                Some(&cli()),
                true,
                false,
            )
            .unwrap();
            assert_eq!(restarted.update, Update::Restarted);
            assert!(!pid_alive(old.0));
            assert!(!deferred().lock().unwrap().contains(&restarted.repo));
        }
    }

    #[test]
    fn busy_detection_includes_root_activity_and_compaction_but_not_shells_or_pauses() {
        let mut state: State = serde_json::from_str(r#"{"repo":"/repo","name":"x","modules":[],"tasks":[],"progress":{"done":0,"total":0},"root":{"id":"root","title":"root","status":"idle","has_terminal":true}}"#).unwrap();
        state.root.activity_status = Some("working".into());
        assert!(busy(&state));
        state.root.activity_status = None;
        state.root.compacting = true;
        assert!(busy(&state));
        state.root.paused = true;
        assert!(!busy(&state));
        state.root.paused = false;
        state.root.agent = Some("shell".into());
        assert!(!busy(&state));
    }
    #[test]
    fn quit_counts_working_waiting_and_compacting_agents_across_the_project() {
        let mut state: State=serde_json::from_str(r#"{"repo":"/repo","name":"x","modules":[],"tasks":[],"progress":{"done":0,"total":0},"root":{"id":"root","title":"root","status":"working","has_terminal":true}}"#).unwrap();
        let mut worker = state.root.clone();
        worker.id = "t1".into();
        worker.status = "waiting".into();
        state.tasks.push(worker);
        assert_eq!(busy_count(&state), 2);
        state.tasks[0].status = "idle".into();
        state.tasks[0].compacting = true;
        assert_eq!(busy_count(&state), 2);
        state.tasks[0].paused = true;
        assert_eq!(busy_count(&state), 1);
        state.root.status = "idle".into();
        assert_eq!(busy_count(&state), 0);
    }

    fn machine_marker(home: &Path, pid: u32) {
        crate::fixture_cleanup::create_fixture_dirs(home.join("run")).unwrap();
        fs::write(
            home.join("run/server.json"),
            serde_json::json!({"pid":pid,"socket":home.join("run/missing.sock")}).to_string(),
        )
        .unwrap();
    }

    fn machine_exit(home: &Path, pid: u32) {
        fs::write(
            home.join("run/last-exit.json"),
            serde_json::json!({"pid":pid,"reason":"app quit","at_ms":1}).to_string(),
        )
        .unwrap();
    }

    fn held_machine_lock(home: &Path) -> fs::File {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(home.join("run/server.lock"))
            .unwrap();
        file.try_lock().unwrap();
        file
    }

    fn recording_server(dir: &Temp, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.0.join("recording-server");
        fs::write(
            &bin,
            format!("#!/bin/sh\necho spawn >> \"$TREADLE_HOME/run/spawns\"\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    fn recorded_spawns(home: &Path) -> usize {
        fs::read_to_string(home.join("run/spawns"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn lease_owner(home: &Path, endpoint: &Endpoint) -> OwnedDaemon {
        let marker: Marker =
            serde_json::from_slice(&fs::read(home.join("run/server.json")).unwrap()).unwrap();
        let owner = OwnedDaemon(marker.pid);
        crate::test_wait::until("machine server lease", || {
            daemon::request_json::<serde_json::Value>(endpoint, "GET", "/api/server", None)
                .ok()
                .filter(|server| server["lease_state"] == "connected")
        });
        owner
    }

    #[test]
    fn a_stopping_predecessor_releases_its_lock_before_the_only_spawn() {
        let dir = Temp::new();
        let home = dir.0.join("machine-home");
        machine_marker(&home, std::process::id());
        machine_exit(&home, std::process::id());
        let lock = held_machine_lock(&home);
        let bin = recording_server(
            &dir,
            &format!(
                "exec {} \"$@\"",
                shell_words::quote(cli().to_str().unwrap())
            ),
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            drop(lock);
            Instant::now()
        });
        let endpoint = ensure_machine_at(&home, &bin, true).unwrap();
        let ready_at = Instant::now();
        let _owner = lease_owner(&home, &endpoint);
        assert!(ready_at >= release.join().unwrap());
        assert_eq!(recorded_spawns(&home), 1);
    }

    #[test]
    fn an_exit_record_written_after_spawn_waits_then_retries_once() {
        let dir = Temp::new();
        let home = dir.0.join("machine-home");
        machine_marker(&home, std::process::id());
        let lock = held_machine_lock(&home);
        let bin = recording_server(
            &dir,
            &format!(
                "printf '{{\"pid\":{},\"reason\":\"app quit\",\"at_ms\":1}}' > \"$TREADLE_HOME/run/last-exit.json\"\nexec {} \"$@\"",
                std::process::id(),
                shell_words::quote(cli().to_str().unwrap())
            ),
        );
        let log = home.join("run/server.log");
        let release = std::thread::spawn(move || {
            crate::test_wait::until("first child fails on the predecessor lock", || {
                fs::read_to_string(&log)
                    .ok()
                    .filter(|log| log.contains("a machine server is already running"))
            });
            std::thread::sleep(Duration::from_secs(1));
            drop(lock);
        });
        let endpoint = ensure_machine_at(&home, &bin, true).unwrap();
        let _owner = lease_owner(&home, &endpoint);
        release.join().unwrap();
        assert_eq!(recorded_spawns(&home), 2);
    }

    #[test]
    fn a_stopping_timeout_names_the_predecessor_even_when_the_start_log_grows() {
        for after_spawn in [false, true] {
            let dir = Temp::new();
            let home = dir.0.join("machine-home");
            machine_marker(&home, std::process::id());
            let _lock = held_machine_lock(&home);
            let bin = recording_server(
                &dir,
                &format!(
                    "printf '{{\"pid\":{},\"reason\":\"app quit\",\"at_ms\":1}}' > \"$TREADLE_HOME/run/last-exit.json\"\necho 'first child failed' >&2\nexit 1",
                    std::process::id()
                ),
            );
            if !after_spawn {
                machine_exit(&home, std::process::id());
            }
            let log = home.join("run/server.log");
            let writer = std::thread::spawn(move || {
                use std::io::Write;
                std::thread::sleep(Duration::from_millis(50));
                writeln!(
                    fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(log)
                        .unwrap(),
                    "predecessor still closing tenants"
                )
                .unwrap();
            });
            let timeout = Duration::from_millis(200);
            let start = Instant::now();
            let error = start_server_with_timeout(&home, &bin, timeout).unwrap_err();
            assert!(start.elapsed() >= timeout);
            assert!(start.elapsed() < Duration::from_secs(3));
            writer.join().unwrap();
            assert_eq!(
                error,
                format!(
                    "The previous server (pid {}) is still stopping after 0.2 s",
                    std::process::id()
                )
            );
            assert_eq!(recorded_spawns(&home), usize::from(after_spawn));
        }
    }

    #[test]
    fn unproven_predecessors_keep_start_failures_fast() {
        for case in [
            "missing exit",
            "mismatched exit",
            "malformed exit",
            "missing lock",
            "dead pid",
        ] {
            let dir = Temp::new();
            let home = dir.0.join("machine-home");
            let pid = if case == "dead pid" {
                let mut child = Command::new("/usr/bin/true").spawn().unwrap();
                let pid = child.id();
                child.wait().unwrap();
                assert!(!pid_alive(pid));
                pid
            } else {
                std::process::id()
            };
            machine_marker(&home, pid);
            let _lock = (case != "missing lock").then(|| held_machine_lock(&home));
            match case {
                "missing exit" => {}
                "mismatched exit" => machine_exit(&home, pid + 1),
                "malformed exit" => fs::write(home.join("run/last-exit.json"), "{").unwrap(),
                _ => machine_exit(&home, pid),
            }
            let bin = recording_server(&dir, "echo 'fake server refused to start' >&2\nexit 1");
            let start = Instant::now();
            let error = ensure_machine_at(&home, &bin, true).unwrap_err();
            assert!(start.elapsed() < Duration::from_secs(3), "{case}: {error}");
            assert!(
                error.starts_with("Machine server did not become ready:"),
                "{case}: {error}"
            );
            assert!(
                error.contains("fake server refused to start"),
                "{case}: {error}"
            );
            assert_eq!(recorded_spawns(&home), 1, "{case}");
            let start = Instant::now();
            assert_eq!(
                start_server_at(&home, &bin).unwrap_err(),
                "fake server refused to start",
                "{case}"
            );
            assert!(start.elapsed() < Duration::from_secs(3), "{case}");
            assert_eq!(recorded_spawns(&home), 2, "one spawn per start: {case}");
            if case == "missing lock" {
                assert!(!home.join("run/server.lock").exists());
            }
        }
    }

    #[test]
    fn missing_locks_and_dead_markers_allow_one_ready_spawn() {
        for dead in [false, true] {
            let dir = Temp::new();
            let home = dir.0.join("machine-home");
            let pid = if dead {
                let mut child = Command::new("/usr/bin/true").spawn().unwrap();
                let pid = child.id();
                child.wait().unwrap();
                assert!(!pid_alive(pid));
                pid
            } else {
                std::process::id()
            };
            machine_marker(&home, pid);
            machine_exit(&home, pid);
            if dead {
                drop(held_machine_lock(&home));
            }
            let bin = recording_server(
                &dir,
                &format!(
                    "exec {} \"$@\"",
                    shell_words::quote(cli().to_str().unwrap())
                ),
            );
            let endpoint = ensure_machine_at(&home, &bin, true).unwrap();
            let _owner = lease_owner(&home, &endpoint);
            assert_eq!(recorded_spawns(&home), 1);
        }
    }

    #[test]
    fn a_failed_retry_never_spawns_a_third_server() {
        let dir = Temp::new();
        let home = dir.0.join("machine-home");
        machine_marker(&home, std::process::id());
        let lock = held_machine_lock(&home);
        let bin = recording_server(
            &dir,
            &format!(
                "printf '{{\"pid\":{},\"reason\":\"app quit\",\"at_ms\":1}}' > \"$TREADLE_HOME/run/last-exit.json\"\necho 'replacement failed' >&2\nexit 1",
                std::process::id()
            ),
        );
        let releasing_home = home.clone();
        let release = std::thread::spawn(move || {
            crate::test_wait::until("first spawn", || {
                (recorded_spawns(&releasing_home) == 1).then_some(())
            });
            std::thread::sleep(Duration::from_millis(200));
            drop(lock);
        });
        let error = ensure_machine_at(&home, &bin, true).unwrap_err();
        release.join().unwrap();
        assert!(
            error.starts_with("Machine server did not become ready:"),
            "{error}"
        );
        assert!(error.contains("replacement failed"), "{error}");
        assert_eq!(recorded_spawns(&home), 2);
    }

    #[test]
    fn a_failed_start_reports_the_last_server_log_line_without_waiting() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = Temp::new();
        let home = dir.0.join("machine-home");
        crate::fixture_cleanup::create_fixture_dirs(home.join("run")).unwrap();
        fs::write(home.join("run/server.log"), "an older line\n").unwrap();
        // Before it exits, the failing server leaves a marker for a live pid
        // whose socket counts readiness probes. Probes made once the start has
        // reaped the server are the wait the test rules out.
        let probes = crate::daemon::socket_test_support::Listener::bind().unwrap();
        probes.set_nonblocking(true).unwrap();
        let bin = dir.0.join("failing-treadle");
        fs::write(
            &bin,
            format!(
                "#!/bin/sh\necho $$ > \"$TREADLE_HOME/run/child.pid\"\necho 'treadle: open-file limit 256' >&2\necho 'treadle: No space left on device (os error 28)' >&2\nprintf '{{\"pid\":{},\"socket\":\"{}\"}}' > \"$TREADLE_HOME/run/server.json\"\nexit 1\n",
                std::process::id(),
                probes.path()
            ),
        )
        .unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let child_pid = home.join("run/child.pid");
        let counter = std::thread::spawn(move || {
            let mut after_exit = 0;
            while !stopped.load(Ordering::Acquire) {
                match probes.accept() {
                    // The start is blocked on this probe, so it can't reap the
                    // server between the probe and this check. kill(pid, 0)
                    // still finds an exited server until it is reaped.
                    Ok(_) => {
                        let pid: i32 = fs::read_to_string(&child_pid)
                            .unwrap()
                            .trim()
                            .parse()
                            .unwrap();
                        after_exit += usize::from(unsafe { libc::kill(pid, 0) } != 0);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            }
            after_exit
        });
        let error = start_server_at(&home, &bin).unwrap_err();
        stop.store(true, Ordering::Release);
        assert_eq!(error, "treadle: No space left on device (os error 28)");
        // One last probe follows the reap: another server may have won. A
        // probe accepted after the client's 2 s read gave up also counts; a
        // start that kept waiting would probe about 200 times.
        assert!(
            counter.join().unwrap() <= 3,
            "start kept waiting after its server exited"
        );
        let missing = dir.0.join("missing-treadle");
        let error = start_server_at(&home, &missing).unwrap_err();
        assert!(
            error.starts_with("Could not start machine server"),
            "no new log output keeps the start error: {error}"
        );
    }

    #[test]
    fn an_empty_app_starts_one_leased_server_without_a_cwd_project() {
        let dir = Temp::new();
        let home = dir.0.join("machine-home");
        let endpoint = ensure_machine_at(&home, &cli(), true).unwrap();
        let marker: Marker =
            serde_json::from_slice(&fs::read(home.join("run/server.json")).unwrap()).unwrap();
        let _owner = OwnedDaemon(marker.pid);
        let listing: serde_json::Value =
            daemon::request_json(&endpoint, "GET", "/api/projects", None).unwrap();
        assert_eq!(listing["projects"].as_array().unwrap().len(), 0);
        assert_eq!(ensure_machine_at(&home, &cli(), true).unwrap(), endpoint);
        assert!(!dir.0.join(".treadle/daemon.json").exists());
    }

    #[test]
    fn empty_app_preserves_unknown_handoffs_until_explicit_restart() {
        for status in ["idle", "working"] {
            let dir = Temp::new();
            let old = old_daemon(&dir.0, "previous-build", status, "0");
            let home = dir.0.join("machine-home");
            crate::fixture_cleanup::create_fixture_dirs(home.join("run")).unwrap();
            fs::copy(
                dir.0.join(".treadle/daemon.json"),
                home.join("run/server.json"),
            )
            .unwrap();
            let _endpoint = ensure_machine_at(&home, &cli(), true).unwrap();
            let marker: Marker =
                serde_json::from_slice(&fs::read(home.join("run/server.json")).unwrap()).unwrap();
            let _owner = OwnedDaemon(marker.pid);
            assert_eq!(marker.pid, old.0);
            assert!(!dir.0.join(".treadle/sigterm").exists());
        }
    }

    #[test]
    fn machine_bootstrap_respects_disabled_resume_for_registered_projects() {
        let dir = Temp::new();
        let repo = dir.0.join("repo");
        let dot = repo.join(".treadle");
        let home = dir.0.join("machine-home");
        crate::fixture_cleanup::create_fixture_dirs(&dot).unwrap();
        crate::fixture_cleanup::create_fixture_dirs(home.join("run")).unwrap();
        fs::write(
            dot.join("config.json"),
            r#"{"agents":{"claude":{"command":"/bin/false"}}}"#,
        )
        .unwrap();
        fs::write(dot.join("root.json"),r#"{"agent":"claude","session":{"agent":"claude","id":"saved-off"},"hibernated":true,"resume_on_launch":true}"#).unwrap();
        fs::write(
            home.join("run/projects.json"),
            serde_json::to_vec(&vec![repo.canonicalize().unwrap()]).unwrap(),
        )
        .unwrap();
        let endpoint = ensure_machine_at(&home, &cli(), false).unwrap();
        let marker: Marker =
            serde_json::from_slice(&fs::read(home.join("run/server.json")).unwrap()).unwrap();
        let _owner = OwnedDaemon(marker.pid);
        std::thread::sleep(Duration::from_millis(500));
        let listing: serde_json::Value =
            daemon::request_json(&endpoint, "GET", "/api/projects", None).unwrap();
        let endpoint = endpoint.project(listing["projects"][0]["id"].as_str().unwrap());
        let state: serde_json::Value =
            daemon::request_json(&endpoint, "GET", "/api/state", None).unwrap();
        assert_eq!(state["root"]["status"], "hibernated");
        assert_eq!(state["root"]["has_terminal"], false);
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            // The clock can repeat for tests that start together.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let path = std::path::PathBuf::from("/tmp").join(format!(
                "treadle-projects-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            crate::fixture_cleanup::create_fixture_dir(&path).unwrap();
            let path = fs::canonicalize(path).unwrap();
            daemons().lock().unwrap().insert(path.clone(), Vec::new());
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let mut owned = daemons()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&self.0)
                .unwrap_or_default();
            if let Ok(bytes) = fs::read(self.0.join(".treadle/daemon.json"))
                && let Ok(marker) = serde_json::from_slice::<Marker>(&bytes)
                && !owned.iter().any(|daemon| daemon.0 == marker.pid)
            {
                owned.push(OwnedDaemon(marker.pid));
            }
            let stopped = owned
                .iter()
                .fold(true, |stopped, daemon| daemon.stop() && stopped);
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
            if !std::thread::panicking() {
                assert!(stopped, "test daemons must exit before deleting their repo");
            }
        }
    }
    #[test]
    fn temp_guard_stops_real_daemons_on_panic_even_without_the_marker() {
        for remove_marker in [false, true] {
            let mut pid = 0;
            let mut repo = PathBuf::new();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let temp = Temp::new();
                repo = temp.0.clone();
                pid = attach(&temp.0, &cli()).unwrap().marker.pid;
                assert!(pid_alive(pid));
                if remove_marker {
                    fs::remove_file(temp.0.join(".treadle/daemon.json")).unwrap();
                }
                panic!("exercise daemon cleanup while unwinding");
            }));
            assert!(result.is_err());
            assert!(
                pid > 1 && !pid_alive(pid),
                "daemon must be stopped and reaped"
            );
            assert!(!repo.exists());
        }
    }
    #[test]
    fn scratch_registration_is_lazy_and_unique() {
        let mut saved = Saved::default();
        saved.register_scratch();
        saved.register_scratch();
        let path = crate::folder_project::scratch_path().unwrap();
        assert_eq!(
            saved
                .projects
                .iter()
                .filter(|project| project.path == path)
                .count(),
            1
        );
        assert_eq!(path.file_name().unwrap(), "scratch");
    }

    #[test]
    fn loading_home_keeps_existing_saved_entries_without_migration() {
        let dir = Temp::new();
        let file = dir.0.join("projects.json");
        let home = crate::folder_project::scratch_path().unwrap();
        let mut saved = Saved::default();
        saved.projects = vec![
            SavedProject { path: home.clone() },
            SavedProject {
                path: "/project".into(),
            },
        ];
        saved.save(&file);
        let before = fs::read(&file).unwrap();
        let loaded = Saved::load(&file).unwrap();
        assert_eq!(loaded.projects, saved.projects);
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(crate::folder_project::is_scratch(&loaded.projects[0].path));
        assert!(!crate::folder_project::is_scratch(&loaded.projects[1].path));
    }

    fn check_project_list_in_child(home: &Path, treadle_home: Option<&Path>, test: &str) {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", test, "--nocapture"])
            .env("TREADLE_PROJECT_LIST_TEST", "1")
            .env("HOME", home);
        if let Some(treadle_home) = treadle_home {
            child.env("TREADLE_HOME", treadle_home);
        } else {
            child.env_remove("TREADLE_HOME");
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn isolated_project_list_leaves_application_support_untouched() {
        if std::env::var_os("TREADLE_PROJECT_LIST_TEST").is_some() {
            let path = location().unwrap();
            let mut saved = Saved::load(&path).unwrap();
            let scratch = PathBuf::from(std::env::var_os("TREADLE_HOME").unwrap()).join("scratch");
            let personal_scratch =
                PathBuf::from(std::env::var_os("HOME").unwrap()).join(".treadle/scratch");
            assert_eq!(crate::folder_project::scratch_path(), Some(scratch.clone()));
            assert_eq!(
                saved.projects,
                vec![SavedProject {
                    path: scratch.clone()
                }]
            );
            assert!(crate::folder_project::is_scratch(&scratch));
            assert!(!crate::folder_project::is_scratch(&personal_scratch));
            assert!(!scratch.exists(), "registering Scratch must stay lazy");
            assert_eq!(resolve(&scratch).unwrap(), (scratch, false));
            assert!(
                saved
                    .projects
                    .iter()
                    .all(|project| project.path != Path::new("/personal"))
            );
            saved.projects.push(SavedProject {
                path: "/isolated".into(),
            });
            saved.save(&path);
            assert_eq!(Saved::load(&path).unwrap(), saved);
            assert_eq!(
                path,
                PathBuf::from(std::env::var_os("TREADLE_HOME").unwrap()).join("app/projects.json")
            );
            return;
        }
        let dir = Temp::new();
        let home = dir.0.join("home");
        let isolated = dir.0.join("isolated");
        let personal = home.join("Library/Application Support/Treadle/projects.json");
        let personal_scratch = home.join(".treadle/scratch");
        fs::create_dir_all(personal.parent().unwrap()).unwrap();
        fs::create_dir_all(&personal_scratch).unwrap();
        fs::write(personal_scratch.join("keep.txt"), b"personal scratch").unwrap();
        let before = br#"{"version":1,"projects":[{"path":"/personal"}]}"#;
        fs::write(&personal, before).unwrap();
        check_project_list_in_child(
            &home,
            Some(&isolated),
            "project_store::tests::isolated_project_list_leaves_application_support_untouched",
        );
        assert_eq!(fs::read(&personal).unwrap(), before);
        let saved: Saved =
            serde_json::from_slice(&fs::read(isolated.join("app/projects.json")).unwrap()).unwrap();
        assert_eq!(saved.projects[0].path, isolated.join("scratch"));
        assert!(isolated.join("scratch").is_dir());
        assert!(
            saved
                .projects
                .iter()
                .all(|project| project.path != personal_scratch)
        );
        assert_eq!(
            fs::read(personal_scratch.join("keep.txt")).unwrap(),
            b"personal scratch"
        );
        assert_eq!(fs::read_dir(&personal_scratch).unwrap().count(), 1);
        assert!(
            saved
                .projects
                .iter()
                .any(|project| project.path == Path::new("/isolated"))
        );
        assert!(
            saved
                .projects
                .iter()
                .all(|project| project.path != Path::new("/personal"))
        );
        assert_eq!(fs::read_dir(personal.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn default_project_list_keeps_application_support_location_and_contents() {
        if std::env::var_os("TREADLE_PROJECT_LIST_TEST").is_some() {
            let path = location().unwrap();
            assert_eq!(
                path,
                PathBuf::from(std::env::var_os("HOME").unwrap())
                    .join("Library/Application Support/Treadle/projects.json")
            );
            let before = fs::read(&path).unwrap();
            let saved = Saved::load(&path).unwrap();
            assert_eq!(saved.projects[0].path, Path::new("/personal"));
            let scratch = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".treadle/scratch");
            assert_eq!(crate::folder_project::scratch_path(), Some(scratch.clone()));
            assert!(saved.projects.iter().any(|project| project.path == scratch));
            assert_eq!(fs::read(&path).unwrap(), before);
            saved.save(&path);
            assert_eq!(Saved::load(&path).unwrap(), saved);
            return;
        }
        let dir = Temp::new();
        let personal = dir
            .0
            .join("Library/Application Support/Treadle/projects.json");
        fs::create_dir_all(personal.parent().unwrap()).unwrap();
        fs::write(
            &personal,
            br#"{"version":1,"projects":[{"path":"/personal"}]}"#,
        )
        .unwrap();
        check_project_list_in_child(
            &dir.0,
            None,
            "project_store::tests::default_project_list_keeps_application_support_location_and_contents",
        );
        assert!(!dir.0.join(".treadle/app").exists());
    }

    #[test]
    fn persistence_keeps_qualified_selection_and_defaults_a_missing_file() {
        let dir = Temp::new();
        let path = dir.0.join("projects.json");
        let mut expected = Saved::default();
        expected.register_scratch();
        assert_eq!(Saved::load(&path).unwrap(), expected);
        let mut saved = Saved {
            version: 1,
            layouts: Default::default(),
            panel_widths: Default::default(),
            projects: vec![
                SavedProject {
                    path: "/repo/a".into(),
                },
                SavedProject {
                    path: "/repo/b".into(),
                },
            ],
            selection: Some(Selection {
                project: "/repo/b".into(),
                workspace: "t1".into(),
                tab: Some("t2".into()),
            }),
        };
        saved.register_scratch();
        saved.save(&path);
        assert_eq!(Saved::load(&path).unwrap(), saved);
        saved
            .projects
            .retain(|project| project.path != Path::new("/repo/b"));
        saved.retain_selection();
        assert!(saved.selection.is_none());
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["version"], 1);
    }
    #[test]
    fn project_list_load_errors_preserve_bytes_and_missing_versions_mean_one() {
        let dir = Temp::new();
        let path = dir.0.join("projects.json");
        fs::write(&path, br#"{"projects":[{"path":"/project"}]}"#).unwrap();
        assert_eq!(Saved::load(&path).unwrap().version, 1);
        for bytes in [
            b"broken".as_slice(),
            b"{\"version\":2,\"projects\":[]}",
            b"[]",
            b"[{\"path\":\"/old\"}]",
            b"{\"projects\":null}",
            b"\xff",
        ] {
            fs::write(&path, bytes).unwrap();
            let error = Saved::load(&path).unwrap_err();
            assert!(error.contains("projects.json") && error.contains("will not be overwritten"));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        let before = fs::read(&path).unwrap();
        let error = Saved::load_with(&path, |_| {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        })
        .unwrap_err();
        assert!(error.contains("permission denied"));
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn binary_order_is_sibling_override_dev_builds_then_path() {
        let paths = binary_candidates(
            Path::new("/App/MacOS/treadle-workbench"),
            Some("/custom/cli".into()),
            Path::new("/checkout/app"),
            std::ffi::OsStr::new("/bin:/other"),
        );
        assert_eq!(paths[0], PathBuf::from("/App/MacOS/treadle"));
        assert_eq!(paths[1], PathBuf::from("/custom/cli"));
        assert_eq!(
            paths[2],
            PathBuf::from("/checkout/app/../target/release/treadle")
        );
        assert_eq!(
            &paths[paths.len() - 2..],
            &[
                PathBuf::from("/bin/treadle"),
                PathBuf::from("/other/treadle")
            ]
        );
    }

    #[test]
    fn project_selection_is_qualified_and_dev_attachments_never_persist() {
        let projects = vec![
            (PathBuf::from("/a"), true),
            (PathBuf::from("/b"), true),
            (PathBuf::from("/dev"), false),
        ];
        let a = Selection {
            project: "/a".into(),
            workspace: "t1".into(),
            tab: Some("t2".into()),
        };
        let b = Selection {
            project: "/b".into(),
            workspace: "t1".into(),
            tab: Some("t2".into()),
        };
        for selected in [a.clone(), b, a] {
            let saved = Saved::attached(projects.clone().into_iter(), Some(selected.clone()));
            assert_eq!(saved.projects.len(), 2);
            assert_eq!(saved.selection, Some(selected));
        }
        let dev = Selection {
            project: "/dev".into(),
            workspace: "root".into(),
            tab: None,
        };
        assert!(
            Saved::attached(projects.into_iter(), Some(dev))
                .selection
                .is_none()
        );
    }

    #[test]
    fn three_panes_restore_per_project_and_missing_tabs_collapse() {
        use crate::panes::{Layout, Tab, Zone};
        let dir = Temp::new();
        let path = dir.0.join("projects.json");
        let mut layout = Layout::default();
        let tabs: Vec<_> = ["a", "b", "c"]
            .into_iter()
            .map(|id| Tab {
                workspace: id.into(),
                id: id.into(),
            })
            .collect();
        for tab in &tabs {
            layout.show(tab.clone());
        }
        layout.move_tab(&tabs[1], 1, Zone::Right);
        layout.move_tab(&tabs[2], 1, Zone::Bottom);
        let mut saved = Saved::attached(
            vec![(PathBuf::from("/a"), true), (PathBuf::from("/b"), true)].into_iter(),
            None,
        );
        saved.layouts.insert("/a".into(), layout.clone());
        saved.layouts.insert("/b".into(), Layout::default());
        let widths = crate::panel_widths::PanelWidths {
            projects: 180.,
            inspector: 260.,
        };
        saved.panel_widths.insert("/a".into(), widths);
        saved.save(&path);
        let restored = Saved::load(&path).unwrap();
        assert_eq!(restored.panel_widths[&PathBuf::from("/a")], widths);
        assert_eq!(restored.layouts[&PathBuf::from("/a")], layout);
        assert_eq!(restored.layouts[&PathBuf::from("/b")].panes().len(), 1);
        let mut layout = restored.layouts[&PathBuf::from("/a")].clone();
        layout.reconcile(&tabs[..2]);
        assert_eq!(layout.panes().len(), 2);
        assert!(
            layout
                .panes()
                .iter()
                .all(|pane| pane.tabs.iter().all(|tab| tab.id != "c"))
        );
    }

    #[test]
    fn a_reordered_tab_order_survives_save_and_restore() {
        use crate::panes::{Layout, Tab};
        use crate::workspace_tabs::WorkspaceTabs;
        let dir = Temp::new();
        let path = dir.0.join("projects.json");
        let shells = || {
            let mut tabs = WorkspaceTabs::default();
            for n in 1..=3 {
                tabs.add_shell(&crate::daemon::ShellInfo {
                    id: format!("a.{n}"),
                    task: "a".into(),
                    ..Default::default()
                });
            }
            tabs
        };
        let mut tabs = shells();
        assert!(tabs.move_tab("a.3", 0));
        let mut layout = Layout::default();
        for id in tabs.order() {
            layout.show(Tab {
                workspace: "a".into(),
                id,
            });
        }
        layout.remember_order("a", tabs.order());
        let mut saved = Saved::attached(vec![(PathBuf::from("/a"), true)].into_iter(), None);
        saved.layouts.insert("/a".into(), layout.clone());
        saved.save(&path);
        let restored = Saved::load(&path).unwrap().layouts[&PathBuf::from("/a")].clone();
        assert_eq!(restored, layout);
        let order = restored.tab_order("a").unwrap();
        assert_eq!(order, ["a.3", "a.1", "a.2"]);
        // A new run rebuilds the tabs in the default order, then applies the saved one.
        let mut fresh = shells();
        assert!(!fresh.reordered());
        fresh.restore_order(order);
        assert!(fresh.reordered());
        assert_eq!(fresh.order(), ["a.3", "a.1", "a.2"]);
    }

    #[cfg(unix)]
    #[test]
    fn two_real_socket_daemons_attach_reuse_live_markers_and_replace_stale_pids() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let bin = root.join("target/debug/treadle");
        if !bin.is_file() {
            assert!(
                Command::new("cargo")
                    .args(["build", "--offline"])
                    .current_dir(&root)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let a = Temp::new();
        let b = Temp::new();
        for path in [&a.0, &b.0] {
            assert!(
                Command::new("git")
                    .args(["init", "--quiet"])
                    .arg(path)
                    .status()
                    .unwrap()
                    .success()
            );
            crate::fixture_cleanup::create_fixture_dir(path.join(".treadle")).unwrap();
            fs::write(
                path.join(".treadle/config.json"),
                br#"{"hibernate":"off","restore_limit":0}"#,
            )
            .unwrap();
            fs::write(
                path.join(".treadle/daemon.json"),
                br#"{"pid":4294967295,"port":1}"#,
            )
            .unwrap();
        }
        let first = attach(&a.0, &bin).unwrap();
        let second = attach(&b.0, &bin).unwrap();
        assert!(first.started && second.started);
        for attached in [&first, &second] {
            assert_eq!(
                unsafe { libc::getsid(attached.marker.pid as i32) },
                attached.marker.pid as i32,
                "daemon starts a new session"
            );
        }
        assert_ne!(first.marker.socket, second.marker.socket);
        assert_eq!(first.repo, a.0.canonicalize().unwrap());
        assert_eq!(second.repo, b.0.canonicalize().unwrap());
        for attached in [&first, &second] {
            let state: State =
                daemon::request_json(&attached.endpoint, "GET", "/api/state", None).unwrap();
            assert_eq!(PathBuf::from(state.repo), attached.repo);
            assert!(state.tasks.is_empty());
            assert!(state.root.agent.is_none());
        }
        let reused = attach(&a.0, &bin).unwrap();
        assert!(!reused.started);
        assert_eq!(reused.marker.pid, first.marker.pid);
        // A live PID and answering socket still cannot attach a different repo.
        assert!(live(&second.repo, &serde_json::to_vec(&first.marker).unwrap()).is_none());
    }

    #[test]
    fn linked_worktree_resolves_to_main_and_non_git_paths_fail() {
        let temp = Temp::new();
        assert!(main_worktree(&temp.0).is_err());
        assert_eq!(
            resolve(&temp.0).unwrap(),
            (temp.0.canonicalize().unwrap(), false)
        );
        let repo = temp.0.join("main with space");
        let linked = temp.0.join("linked with space");
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .arg(&repo)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .args([
                    "-c",
                    "user.name=Treadle",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "commit",
                    "--allow-empty",
                    "--quiet",
                    "-m",
                    "fixture"
                ])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .args(["worktree", "add", "--quiet", "-b", "linked"])
                .arg(&linked)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            main_worktree(&linked).unwrap(),
            repo.canonicalize().unwrap()
        );
        let sub = repo.join("subfolder");
        crate::fixture_cleanup::create_fixture_dir(&sub).unwrap();
        assert_eq!(resolve(&sub).unwrap(), (repo.canonicalize().unwrap(), true));
    }

    #[cfg(unix)]
    #[test]
    fn open_without_git_serves_folder_agents_and_initialization_refreshes_the_same_daemon() {
        let temp = Temp::new();
        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/debug/treadle");
        let attached = attach(&temp.0, &bin).unwrap();
        let state: State =
            daemon::request_json(&attached.endpoint, "GET", "/api/state", None).unwrap();
        assert!(!state.git && !state.has_commits);
        assert!(state.root.branch.is_none());
        assert!(!temp.0.join(".git").exists());
        let agent: crate::daemon::TaskInfo = daemon::request_json(
            &attached.endpoint,
            "POST",
            "/api/tasks/root/agents",
            Some(serde_json::json!({"agent":"shell"})),
        )
        .unwrap();
        assert!(agent.has_terminal);
        assert_eq!(agent.workspace.as_deref(), Some("root"));
        assert!(agent.branch.is_none());
        assert_eq!(agent.worktree.as_deref(), attached.repo.to_str());
        assert!(
            temp.0
                .join(format!(".treadle/events-{}.jsonl", agent.id))
                .is_file()
        );
        let draft: crate::daemon::TaskInfo = daemon::request_json(
            &attached.endpoint,
            "POST",
            "/api/tasks",
            Some(serde_json::json!({"title":"Work","module":"manual","steps":[],"prompt":""})),
        )
        .unwrap();
        let workspace: crate::daemon::TaskInfo = daemon::request_json(
            &attached.endpoint,
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"name":"Work"})),
        )
        .unwrap();
        let dispatched: crate::daemon::TaskInfo = daemon::request_json(
            &attached.endpoint,
            "POST",
            &format!("/api/tasks/{}/dispatch", draft.id),
            Some(serde_json::json!({"agent":"shell"})),
        )
        .unwrap();
        for task in [workspace, dispatched] {
            let path = PathBuf::from(task.worktree.unwrap());
            assert!(path.starts_with(temp.0.join(".treadle/worktrees")));
            assert!(task.branch.is_none());
            let _: serde_json::Value = daemon::request_json(
                &attached.endpoint,
                "POST",
                &format!("/api/tasks/{}/settle", task.id),
                Some(serde_json::json!({"settled":true})),
            )
            .unwrap();
            assert!(!path.exists());
        }
        for suffix in ["merge", "check", "review"] {
            let error = daemon::request_json::<serde_json::Value>(
                &attached.endpoint,
                "POST",
                &format!("/api/tasks/{}/{suffix}", draft.id),
                Some(serde_json::json!({})),
            )
            .unwrap_err();
            assert!(
                error.contains("400") && error.contains("isn't a git repository"),
                "{error}"
            );
        }
        crate::folder_project::initialize(&temp.0, false).unwrap();
        let state: State =
            daemon::request_json(&attached.endpoint, "GET", "/api/state", None).unwrap();
        assert!(state.git && !state.has_commits);
        assert!(state.workspace(&agent.id).unwrap().has_terminal);
        let same = attach(&temp.0, &bin).unwrap();
        assert_eq!(same.marker.pid, attached.marker.pid);
        assert!(!same.started);
        let error = daemon::request_json::<serde_json::Value>(
            &attached.endpoint,
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"name":"Work"})),
        )
        .unwrap_err();
        assert!(error.contains("Make a first commit; workspaces branch from it."));
        let _: serde_json::Value = daemon::request_json(
            &attached.endpoint,
            "POST",
            &format!("/api/tasks/{}/kill", agent.id),
            Some(serde_json::json!({})),
        )
        .unwrap();
    }
}
