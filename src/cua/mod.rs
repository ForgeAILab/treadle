//! Computer use executes in the daemon, outside worker sandboxes.
mod capture;
mod changes;
mod cursor;
pub use cursor::ActionPoint;
mod delivery;
use delivery::Mode;
mod element;
use element::ElementRef;
mod error;
use error::Failure;
pub(crate) use error::error_value;
pub(crate) fn argument_error(error: anyhow::Error) -> anyhow::Error {
    Failure::safe("invalid_arguments", error.to_string()).into()
}
mod native;
pub(crate) mod permissions;
pub use permissions::ScreenRecordingState;
#[cfg(test)]
mod policy_tests;
mod reap;
#[cfg(test)]
mod reap_tests;
mod show;
#[cfg(test)]
mod stop_tests;
mod tree;

use base64::Engine as _;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Window {
    pub id: u32,
    pub pid: u32,
    pub app: String,
    pub title: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub frontmost: bool,
    pub onscreen: bool,
}
impl Window {
    fn require_onscreen(&self) -> Result<()> {
        ensure!(
            self.onscreen,
            "window {} is not on screen (hidden, minimised or on another Space); pick an on-screen window from `cua apps`",
            self.id
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Permissions {
    pub screen_recording: bool,
    pub screen_recording_state: ScreenRecordingState,
    pub accessibility: bool,
}

impl Permissions {
    fn new(screen_recording_state: ScreenRecordingState, accessibility: bool) -> Self {
        Self {
            screen_recording: screen_recording_state == ScreenRecordingState::Granted,
            screen_recording_state,
            accessibility,
        }
    }
    pub fn input(self) -> Result<()> {
        if !self.accessibility {
            return Err(PermissionDenied("Accessibility").into());
        }
        Ok(())
    }
    pub fn capture(self) -> Result<()> {
        if self.screen_recording_state == ScreenRecordingState::NotWorking {
            return Err(CaptureNotWorking.into());
        }
        if !self.screen_recording {
            return Err(PermissionDenied("Screen Recording").into());
        }
        Ok(())
    }
}

#[derive(Debug)]
struct PermissionDenied(&'static str);
impl std::fmt::Display for PermissionDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} permission is missing for Treadle.app. Use Settings > Permissions > Set up…; reopen Treadle after granting Screen Recording.",
            self.0
        )
    }
}
impl std::error::Error for PermissionDenied {}

#[derive(Debug)]
struct CaptureNotWorking;
impl std::fmt::Display for CaptureNotWorking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Screen Recording is allowed but not working: Allowed in System Settings, but captures fail. Turn Treadle off and on in Screen & System Audio Recording, then reopen Treadle")
    }
}
impl std::error::Error for CaptureNotWorking {}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureRequest {
    pub id: String,
    pub window: u32,
    pub path: PathBuf,
}
type PendingCapture = (
    CaptureRequest,
    std::sync::mpsc::SyncSender<std::result::Result<(), String>>,
);
#[derive(Clone, Debug, Default, Serialize, Deserialize, clap::Args)]
pub struct Target {
    #[arg(long, conflicts_with = "pid", value_parser = clap::value_parser!(u32).range(1..))]
    pub window: Option<u32>,
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=i32::MAX as i64))]
    pub pid: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, clap::Subcommand)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Apps,
    Launch {
        path: PathBuf,
        /// Build the fixture in the task worktree while holding a check slot.
        #[arg(long)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        build: Option<String>,
        #[arg(long)]
        #[serde(default)]
        env: Vec<String>,
        #[arg(last = true)]
        #[serde(default)]
        args: Vec<String>,
    },
    /// Close apps launched by this task, then reap them.
    Close {
        #[arg(required_unless_present = "all", conflicts_with = "all", value_parser = clap::value_parser!(u32).range(1..=i32::MAX as i64))]
        pid: Option<u32>,
        #[arg(long)]
        #[serde(default)]
        all: bool,
    },
    Screenshot {
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
        /// Display the capture inline using the Kitty graphics protocol.
        #[arg(long)]
        #[serde(default, skip_serializing)]
        show: bool,
    },
    Ax {
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
        /// Include window-relative element frames.
        #[arg(long)]
        #[serde(default)]
        frames: bool,
        /// Keep controls and their ancestors, preserving full-tree indexes.
        #[arg(long)]
        #[serde(default)]
        actionable: bool,
    },
    Click {
        #[arg(long, value_enum, default_value = "auto")]
        #[serde(default)]
        mode: Mode,
        #[arg(required_unless_present = "element", conflicts_with = "element")]
        x: Option<f64>,
        #[arg(
            requires = "x",
            required_unless_present = "element",
            conflicts_with = "element"
        )]
        y: Option<f64>,
        #[arg(long)]
        element: Option<ElementRef>,
        #[arg(long)]
        #[serde(default)]
        right: bool,
        #[arg(long)]
        #[serde(default)]
        double: bool,
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
    },
    Scroll {
        #[arg(long, value_enum, default_value = "auto")]
        #[serde(default)]
        mode: Mode,
        #[arg(long)]
        element: Option<ElementRef>,
        x: f64,
        y: f64,
        #[arg(allow_hyphen_values = true)]
        dx: i32,
        #[arg(allow_hyphen_values = true)]
        dy: i32,
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
    },
    Drag {
        #[arg(long, value_enum, default_value = "auto")]
        #[serde(default)]
        mode: Mode,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
    },
    Type {
        #[arg(long, value_enum, default_value = "auto")]
        #[serde(default)]
        mode: Mode,
        #[arg(long)]
        element: Option<ElementRef>,
        text: String,
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
    },
    Key {
        #[arg(long, value_enum, default_value = "auto")]
        #[serde(default)]
        mode: Mode,
        #[arg(long)]
        element: Option<ElementRef>,
        combo: String,
        /// Permit quit and session shortcuts for this task's launched app.
        #[arg(long)]
        #[serde(default)]
        force: bool,
        #[command(flatten)]
        #[serde(flatten)]
        target: Target,
    },
    Wait {
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=i32::MAX as i64))]
        pid: u32,
        #[arg(long)]
        text: String,
        /// Maximum seconds to wait (1–120).
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=120))]
        #[serde(default = "wait_timeout")]
        timeout: u64,
    },
}
impl Action {
    fn mode(&self) -> Mode {
        match self {
            Self::Click { mode, .. }
            | Self::Type { mode, .. }
            | Self::Key { mode, .. }
            | Self::Scroll { mode, .. }
            | Self::Drag { mode, .. } => *mode,
            _ => Mode::Auto,
        }
    }
    fn element(&self) -> Option<&ElementRef> {
        match self {
            Self::Click { element, .. }
            | Self::Type { element, .. }
            | Self::Key { element, .. }
            | Self::Scroll { element, .. } => element.as_ref(),
            _ => None,
        }
    }
    fn validate(&self) -> Result<()> {
        let target = match self {
            Self::Screenshot { target, .. }
            | Self::Ax { target, .. }
            | Self::Click { target, .. }
            | Self::Scroll { target, .. }
            | Self::Drag { target, .. }
            | Self::Type { target, .. }
            | Self::Key { target, .. } => Some(target),
            _ => None,
        };
        if let Some(target) = target {
            ensure!(
                target.window.is_none() || target.pid.is_none(),
                "choose either window or pid"
            );
            ensure!(
                target.window.is_none_or(|id| id > 0)
                    && target
                        .pid
                        .is_none_or(|pid| pid > 0 && pid <= i32::MAX as u32),
                "invalid window or pid"
            );
        }
        match self {
            Self::Close { pid, all } => ensure!(
                (pid.is_some() != *all) && pid.is_none_or(|pid| pid > 0 && pid <= i32::MAX as u32),
                "choose a positive pid or --all"
            ),
            Self::Wait { pid, timeout, .. } => ensure!(
                *pid > 0 && *pid <= i32::MAX as u32 && (1..=120).contains(timeout),
                "pid must be positive and timeout must be 1–120 seconds"
            ),
            Self::Key { combo, .. } => {
                key(combo)?;
            }
            Self::Type { text, .. } => ensure!(!text.contains('\0'), "text cannot contain NUL"),
            Self::Click { x, y, element, .. } => {
                ensure!(
                    matches!(
                        (x, y, element),
                        (Some(_), Some(_), None) | (None, None, Some(_))
                    ),
                    "choose x and y or --element"
                );
                if let (Some(x), Some(y)) = (x, y) {
                    ensure!(
                        x.is_finite() && y.is_finite() && *x >= 0. && *y >= 0.,
                        "coordinates must be finite and nonnegative"
                    );
                }
            }
            Self::Scroll { x, y, .. } => ensure!(
                x.is_finite() && y.is_finite() && *x >= 0. && *y >= 0.,
                "coordinates must be finite and nonnegative"
            ),
            Self::Drag { x1, y1, x2, y2, .. } => ensure!(
                [x1, y1, x2, y2]
                    .into_iter()
                    .all(|v| v.is_finite() && *v >= 0.),
                "coordinates must be finite and nonnegative"
            ),
            _ => {}
        }
        Ok(())
    }
}
fn wait_timeout() -> u64 {
    30
}

#[derive(Default)]
pub struct Service {
    permissions: permissions::Probe,
    children: Mutex<HashMap<String, Vec<Process>>>,
    idle_since: Mutex<HashMap<String, u64>>,
    targets: Mutex<HashMap<String, u32>>,
    input: Mutex<()>,
    snapshots: Mutex<HashMap<(String, u32), CachedSnapshot>>,
    controlling: Mutex<HashMap<String, (String, u64)>>,
    points: Mutex<HashMap<String, ActionPoint>>,
    sequence: std::sync::atomic::AtomicU64,
    permission_required_at: std::sync::atomic::AtomicU64,
    captures: Mutex<HashMap<String, PendingCapture>>,
    capture_backend: std::sync::atomic::AtomicU8,
}
struct CachedSnapshot {
    id: String,
    native: native::Snapshot,
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Removes the fixture runs under the temporary roots whose app and server
/// have exited, after ending the process groups left under their `HOME`.
/// Runs on its own thread, so a server start never waits for it.
pub fn sweep_stale_fixtures() {
    std::thread::spawn(|| {
        let removed = reap::sweep(&reap::fixture_roots());
        if !removed.is_empty() {
            eprintln!("treadle: removed {} stale fixture runs", removed.len());
        }
    });
}

/// Sends SIGTERM to each running app's process group, waits up to 3 s for
/// every group to empty, then SIGKILLs the rest. One deadline covers all apps.
fn terminate(processes: Vec<Process>) -> Result<()> {
    let mut live = Vec::new();
    for mut process in processes {
        if process.0.try_wait().context("check closed app")?.is_none() {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(process.0.id() as i32), libc::SIGTERM);
            }
            #[cfg(not(unix))]
            let _ = process.0.kill();
            live.push(process);
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !live.is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        let mut pending = Vec::new();
        for mut process in live {
            let exited = process.0.try_wait().context("check closed app")?.is_some();
            #[cfg(unix)]
            let group_alive = unsafe { libc::kill(-(process.0.id() as i32), 0) } == 0;
            #[cfg(not(unix))]
            let group_alive = false;
            if !exited || group_alive {
                pending.push(process);
            }
        }
        live = pending;
    }
    for process in &mut live {
        #[cfg(unix)]
        unsafe {
            libc::kill(-(process.0.id() as i32), libc::SIGKILL);
        }
        let _ = process.0.kill();
        process.0.wait().context("reap closed app")?;
    }
    Ok(())
}

/// How long the app keeps showing "controlling" after the last input, so a
/// person notices even a single click.
const CONTROL_HOLD_MS: u64 = 5000;

struct Control<'a> {
    service: &'a Service,
    task: &'a str,
}
impl Drop for Control<'_> {
    fn drop(&mut self) {
        if let Some(point) = self.service.points.lock().unwrap().get_mut(self.task) {
            point.until = crate::model::now_ms() + CONTROL_HOLD_MS;
        }
        if let Some((_, until)) = self.service.controlling.lock().unwrap().get_mut(self.task) {
            *until = crate::model::now_ms() + CONTROL_HOLD_MS;
        }
    }
}
impl Service {
    fn authorize(
        &self,
        task: &str,
        action: &Action,
        window: &Window,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<String, Vec<Process>>>> {
        let mut children = self.children.lock().unwrap();
        let process = children.get_mut(task).and_then(|processes| {
            processes
                .iter_mut()
                .find(|process| process.0.id() == window.pid)
        });
        let live = match process {
            Some(process) => matches!(process.0.try_wait(), Ok(None)),
            None => false,
        };
        if !live {
            return Err(Failure::safe("input_not_task_launched", format!("input refused: pid {} was not launched by task {task}, or has exited; use cua launch for this task", window.pid)).into());
        }
        if let Action::Key {
            combo,
            force: false,
            ..
        } = action
        {
            let (code, flags) = key(combo)?;
            let command = flags & (1 << 20) != 0;
            let option = flags & (1 << 19) != 0;
            if command && (code == 12 || (code == 53 && option)) {
                return Err(Failure::safe(
                    "shortcut_requires_force",
                    "quit and session shortcuts require --force (MCP: force:true)",
                )
                .into());
            }
        }
        // Keep the child unreaped until input finishes, preventing pid reuse
        // between this ownership check and the native posts.
        Ok(children)
    }
    pub fn permissions(&self, refresh: bool) -> Permissions {
        Permissions::new(self.permissions.read(refresh), native::accessibility())
    }
    #[cfg(test)]
    pub(crate) fn with_permission_backend(backend: Box<dyn permissions::Backend>) -> Self {
        Self {
            permissions: permissions::Probe::new(backend),
            ..Self::default()
        }
    }
    pub fn action_points(&self) -> Vec<ActionPoint> {
        let now = crate::model::now_ms();
        let mut points = self.points.lock().unwrap();
        points.retain(|_, point| point.until > now);
        points.values().cloned().collect()
    }
    pub fn permission_required_at(&self) -> u64 {
        self.permission_required_at
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn capture_backend(&self) -> Option<&'static str> {
        match self
            .capture_backend
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            1 => Some("daemon"),
            2 => Some("app"),
            _ => None,
        }
    }
    pub fn capture_requests(&self) -> Vec<CaptureRequest> {
        self.captures
            .lock()
            .unwrap()
            .values()
            .map(|(job, _)| job.clone())
            .collect()
    }
    pub fn finish_capture(&self, id: &str, error: Option<String>) -> bool {
        self.captures
            .lock()
            .unwrap()
            .remove(id)
            .is_some_and(|(_, sender)| sender.send(error.map_or(Ok(()), Err)).is_ok())
    }
    fn capture(&self, window: &Window, path: &Path) -> Result<()> {
        self.capture_with(
            window,
            || native::capture(window, path),
            || self.capture_in_app(window.id, path),
        )
    }
    fn capture_with(
        &self,
        window: &Window,
        capture: impl FnOnce() -> Result<()>,
        fallback: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        window.require_onscreen()?;
        let result = match capture() {
            Ok(()) => {
                self.capture_backend
                    .store(1, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            }
            Err(error) if error.downcast_ref::<PermissionDenied>().is_some() => {
                self.permissions(true);
                fallback()
            }
            Err(error) => Err(error),
        };
        result.map_err(|error| {
            let permissions = self.permissions(true);
            match permissions.screen_recording_state {
                ScreenRecordingState::NotWorking => anyhow::Error::new(CaptureNotWorking)
                    .context(format!("{CaptureNotWorking}: {error}")),
                ScreenRecordingState::Denied => PermissionDenied("Screen Recording").into(),
                ScreenRecordingState::Granted
                    if error.downcast_ref::<PermissionDenied>().is_some() =>
                {
                    anyhow::anyhow!("window {} capture returned no image", window.id)
                }
                ScreenRecordingState::Granted => error,
            }
        })
    }
    fn capture_in_app(&self, window: u32, path: &Path) -> Result<()> {
        let id = crate::sessions::uuid()?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        self.captures.lock().unwrap().insert(
            id.clone(),
            (
                CaptureRequest {
                    id: id.clone(),
                    window,
                    path: path.to_owned(),
                },
                sender,
            ),
        );
        let result = receiver.recv_timeout(std::time::Duration::from_secs(8));
        self.captures.lock().unwrap().remove(&id);
        match result {
            Ok(Ok(())) => {
                self.capture_backend
                    .store(2, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            }
            Ok(Err(message)) if !message.contains("Screen Recording") => {
                anyhow::bail!("app capture failed: {message}")
            }
            _ => Err(PermissionDenied("Screen Recording").into()),
        }
    }
    pub fn controlling(&self, task: &str) -> Option<String> {
        self.controlling
            .lock()
            .unwrap()
            .get(task)
            .filter(|(_, until)| *until > crate::model::now_ms())
            .map(|(app, _)| app.clone())
    }
    pub fn has_children(&self, task: &str) -> bool {
        self.children
            .lock()
            .unwrap()
            .get(task)
            .is_some_and(|p| !p.is_empty())
    }
    pub fn owners(&self) -> Vec<String> {
        self.children.lock().unwrap().keys().cloned().collect()
    }
    pub fn idle_expired(&self, task: &str, idle: bool, now: u64) -> bool {
        let mut idle_since = self.idle_since.lock().unwrap();
        if !idle {
            idle_since.remove(task);
            return false;
        }
        now.saturating_sub(*idle_since.entry(task.into()).or_insert(now)) > 10 * 60 * 1000
    }
    pub fn close(&self, task: &str, pid: Option<u32>) -> Result<Vec<u32>> {
        let processes = {
            let mut children = self.children.lock().unwrap();
            if let Some(pid) = pid {
                let owned = children
                    .get_mut(task)
                    .and_then(|processes| {
                        processes
                            .iter()
                            .position(|p| p.0.id() == pid)
                            .map(|index| processes.remove(index))
                    })
                    .with_context(|| format!("pid {pid} was not launched by task {task}"))?;
                vec![owned]
            } else {
                children.remove(task).unwrap_or_default()
            }
        };
        self.forget(task);
        let pids = processes.iter().map(|process| process.0.id()).collect();
        terminate(processes)?;
        Ok(pids)
    }
    pub fn reap(&self) {
        let mut children = self.children.lock().unwrap();
        children.retain(|_, processes| {
            processes.retain_mut(|process| !matches!(process.0.try_wait(), Ok(Some(_))));
            !processes.is_empty()
        });
        self.idle_since
            .lock()
            .unwrap()
            .retain(|task, _| children.contains_key(task));
    }
    fn forget(&self, task: &str) {
        self.targets.lock().unwrap().remove(task);
        self.snapshots
            .lock()
            .unwrap()
            .retain(|(owner, _), _| owner != task);
        self.controlling.lock().unwrap().remove(task);
        self.points.lock().unwrap().remove(task);
        self.idle_since.lock().unwrap().remove(task);
    }
    /// Ends the task's apps like `close`; blocks for at most the grace period.
    pub fn stop(&self, task: &str) {
        let processes = self
            .children
            .lock()
            .unwrap()
            .remove(task)
            .unwrap_or_default();
        self.forget(task);
        if let Err(error) = terminate(processes) {
            eprintln!("treadle: stop apps for {task}: {error:#}");
        }
    }
    /// Ends every task's apps under one shared grace period.
    pub fn stop_all(&self) {
        let processes: Vec<_> = self
            .children
            .lock()
            .unwrap()
            .drain()
            .flat_map(|(_, processes)| processes)
            .collect();
        self.idle_since.lock().unwrap().clear();
        self.targets.lock().unwrap().clear();
        self.snapshots.lock().unwrap().clear();
        self.controlling.lock().unwrap().clear();
        self.points.lock().unwrap().clear();
        if let Err(error) = terminate(processes) {
            eprintln!("treadle: stop apps: {error:#}");
        }
    }
    #[cfg(test)]
    pub fn execute(&self, task: &str, cwd: &Path, action: Action) -> Result<Value> {
        self.execute_labeled(task, task, cwd, action)
    }
    pub fn execute_labeled(
        &self,
        task: &str,
        label: &str,
        cwd: &Path,
        action: Action,
    ) -> Result<Value> {
        let result = self.execute_inner(task, label, cwd, action);
        self.record_failure(result.as_ref().err());
        result
    }
    fn record_failure(&self, error: Option<&anyhow::Error>) {
        if error.is_some_and(|e| {
            e.downcast_ref::<PermissionDenied>().is_some()
                || e.downcast_ref::<CaptureNotWorking>().is_some()
        }) {
            self.permission_required_at
                .store(crate::model::now_ms(), std::sync::atomic::Ordering::Relaxed);
        }
    }
    fn execute_inner(&self, task: &str, label: &str, cwd: &Path, action: Action) -> Result<Value> {
        action
            .validate()
            .map_err(|error| Failure::safe("invalid_arguments", error.to_string()))?;
        match action {
            Action::Apps => Ok(serde_json::to_value(native::windows()?)?),
            Action::Close { pid, .. } => Ok(json!({"closed": self.close(task, pid)?})),
            Action::Launch {
                path, env, args, ..
            } => {
                let mut command = launch_command(cwd, &path, &env, &args)?;
                let directory = cwd.join(".treadle/cua");
                std::fs::create_dir_all(&directory)?;
                let log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(directory.join("launch.log"))?;
                command
                    .stdin(Stdio::null())
                    .stdout(log.try_clone()?)
                    .stderr(log);
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt;
                    command.process_group(0);
                }
                let child = command.spawn().context("launch app in daemon")?;
                let pid = child.id();
                self.idle_since.lock().unwrap().remove(task);
                self.children
                    .lock()
                    .unwrap()
                    .entry(task.into())
                    .or_default()
                    .push(Process(child));
                Ok(json!({"pid": pid}))
            }
            Action::Screenshot {
                target: Target { window, pid },
                ..
            } => {
                let target = self.target(task, window, pid)?;
                let directory = cwd.join(".treadle/cua");
                std::fs::create_dir_all(&directory)?;
                let path =
                    directory.join(format!("{}-{}.png", target.id, crate::sessions::uuid()?));
                self.capture(&target, &path)?;
                self.targets.lock().unwrap().insert(task.into(), target.id);
                let image = base64::engine::general_purpose::STANDARD.encode(std::fs::read(&path)?);
                Ok(json!({"path": path, "window": target, "image": image}))
            }
            Action::Ax {
                target,
                frames,
                actionable,
            } => {
                self.permissions(false).input()?;
                let window = self.target(task, target.window, target.pid)?;
                let _input = self.input.lock().unwrap();
                let (tree, snapshot) = native::snapshot(&window)?;
                let id = crate::sessions::uuid()?;
                self.snapshots.lock().unwrap().insert(
                    (task.into(), window.id),
                    CachedSnapshot {
                        id: id.clone(),
                        native: snapshot,
                    },
                );
                self.targets.lock().unwrap().insert(task.into(), window.id);
                let mut tree = tree::view(tree, frames, actionable);
                tree["snapshot"] = id.into();
                Ok(tree)
            }
            Action::Wait { pid, text, timeout } => {
                ensure!(
                    (1..=120).contains(&timeout),
                    "timeout must be 1–120 seconds"
                );
                self.permissions(false).input()?;
                wait_for_text(&text, std::time::Duration::from_secs(timeout), || {
                    let window = self.target(task, None, Some(pid))?;
                    native::ax(&window)
                })
            }
            action => {
                let target = match &action {
                    Action::Click { target, .. }
                    | Action::Scroll { target, .. }
                    | Action::Drag { target, .. }
                    | Action::Type { target, .. }
                    | Action::Key { target, .. } => target,
                    _ => unreachable!(),
                };
                let _input = self.input.lock().unwrap();
                let window = self.target(task, target.window, target.pid)?;
                let _ownership = self.authorize(task, &action, &window)?;
                self.permissions(false).input()?;
                let name = if window.title.is_empty() {
                    window.app.clone()
                } else {
                    format!("{} ({})", window.app, window.title)
                };
                self.controlling
                    .lock()
                    .unwrap()
                    .insert(task.into(), (name, u64::MAX));
                let _control = Control {
                    service: self,
                    task,
                };
                let snapshots = self.snapshots.lock().unwrap();
                let snapshot = snapshots.get(&(task.into(), window.id));
                if let Some(reference) = action.element() {
                    reference.check_snapshot(
                        &snapshot
                            .ok_or_else(|| {
                                Failure::safe(
                                    "snapshot_required",
                                    "run cua ax for this task and window before --element",
                                )
                            })?
                            .id,
                    )?;
                }
                let report =
                    native::input(&window, &action, snapshot.map(|s| &s.native), |x, y| {
                        let sequence = self
                            .sequence
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        self.points.lock().unwrap().insert(
                            task.into(),
                            ActionPoint {
                                task: task.into(),
                                label: label.into(),
                                window: window.id,
                                pid: window.pid,
                                sequence,
                                x,
                                y,
                                click: matches!(action, Action::Click { .. }),
                                until: u64::MAX,
                            },
                        );
                    })?;
                self.targets.lock().unwrap().insert(task.into(), window.id);
                let mut receipt = json!({"window": window.id, "ok": report.verified, "rung": report.rung, "delivered": report.delivered, "verified": report.verified, "verification": report.verification, "attempts": report.attempts, "changes":report.changes});
                if !report.verified {
                    receipt["code"] = "input_unverified".into();
                    receipt["retry"] = json!(error::Retry::Unsafe);
                }
                Ok(receipt)
            }
        }
    }
    fn target(&self, task: &str, window: Option<u32>, pid: Option<u32>) -> Result<Window> {
        let window = if window.is_none() && pid.is_none() {
            self.targets.lock().unwrap().get(task).copied()
        } else {
            window
        };
        select_window(native::windows()?, window, pid)
            .map_err(|error| Failure::safe("target_unavailable", error.to_string()).into())
    }
}

fn select_window(windows: Vec<Window>, window: Option<u32>, pid: Option<u32>) -> Result<Window> {
    ensure!(
        window.is_none() || pid.is_none(),
        "choose either window or pid"
    );
    if let Some(pid) = pid {
        return windows
            .into_iter()
            .filter(|w| w.pid == pid && w.onscreen)
            .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
            .with_context(|| {
                format!("pid {pid} has no on-screen window yet; wait for it to open, or pick one from `cua apps`")
            });
    }
    windows
        .into_iter()
        .find(|w| Some(w.id) == window)
        .context("no target window; select one with screenshot --window <id> or --pid <pid>")
}

fn launch_command(cwd: &Path, path: &Path, env: &[String], args: &[String]) -> Result<Command> {
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        cwd.join(path)
    };
    let executable = if path.extension().is_some_and(|e| e == "app") {
        let output = Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", "Print :CFBundleExecutable"])
            .arg(path.join("Contents/Info.plist"))
            .output()
            .context("read app bundle executable")?;
        ensure!(output.status.success(), "cannot read app bundle executable");
        let name = String::from_utf8(output.stdout)?;
        ensure!(
            !name.trim().contains('/') && !name.trim().is_empty(),
            "invalid bundle executable"
        );
        path.join("Contents/MacOS").join(name.trim())
    } else {
        path
    };
    let mut command = Command::new(executable);
    command.current_dir(cwd).args(args);
    for pair in env {
        let (key, value) = pair.split_once('=').context("environment must be K=V")?;
        ensure!(
            !key.is_empty() && !key.contains('\0') && !value.contains('\0'),
            "invalid environment variable"
        );
        command.env(key, value);
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn window(id: u32, pid: u32, onscreen: bool, width: f64, height: f64) -> Window {
        Window {
            id,
            pid,
            app: "Fixture".into(),
            title: "Workspace".into(),
            x: 0.,
            y: 0.,
            width,
            height,
            frontmost: false,
            onscreen,
        }
    }
    #[test]
    fn pid_targets_the_largest_onscreen_window_even_when_hidden_windows_come_first() {
        let windows = vec![
            window(1, 42, false, 500., 500.),
            window(2, 99, true, 2000., 2000.),
            window(3, 42, true, 1000., 30.),
            window(4, 42, true, 900., 600.),
            window(5, 42, false, 3000., 3000.),
        ];
        assert_eq!(
            select_window(windows.clone(), None, Some(42)).unwrap().id,
            4
        );
        assert_eq!(select_window(windows.clone(), Some(1), None).unwrap().id, 1);
        assert!(select_window(windows, Some(1), Some(42)).is_err());
        for windows in [vec![window(1, 42, false, 500., 500.)], vec![]] {
            let error = select_window(windows, None, Some(42)).unwrap_err();
            assert_eq!(
                error.to_string(),
                "pid 42 has no on-screen window yet; wait for it to open, or pick one from `cua apps`"
            );
        }
    }
    #[test]
    fn offscreen_capture_reports_visibility_before_consulting_permissions() {
        let fake = std::sync::Arc::new(permissions::tests::Fake::default());
        let service = Service::with_permission_backend(Box::new(fake.clone()));
        let target = select_window(vec![window(7, 42, false, 500., 500.)], Some(7), None).unwrap();
        let error = service
            .capture(&target, Path::new("/unused.png"))
            .unwrap_err();
        service.record_failure(Some(&error));
        assert_eq!(
            error.to_string(),
            "window 7 is not on screen (hidden, minimised or on another Space); pick an on-screen window from `cua apps`"
        );
        assert!(!error.to_string().contains("Screen Recording"));
        assert_eq!(service.permission_required_at(), 0);
        assert_eq!(fake.calls.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert!(service.capture_requests().is_empty());
    }
    #[test]
    fn capture_failures_name_permission_only_when_the_refreshed_probe_does() {
        use std::sync::{Arc, atomic::Ordering};
        let target = window(7, 42, true, 900., 600.);
        for state in [
            ScreenRecordingState::Denied,
            ScreenRecordingState::NotWorking,
            ScreenRecordingState::Granted,
        ] {
            let fake = Arc::new(permissions::tests::Fake::default());
            fake.preflight
                .store(state != ScreenRecordingState::Denied, Ordering::Relaxed);
            fake.captures_work
                .store(state == ScreenRecordingState::Granted, Ordering::Relaxed);
            let service = Service::with_permission_backend(Box::new(fake));
            let error = service
                .capture_with(
                    &target,
                    || anyhow::bail!("window 7 capture returned no image"),
                    || panic!("unexpected fallback"),
                )
                .unwrap_err();
            service.record_failure(Some(&error));
            assert_eq!(
                error.to_string().contains("Screen Recording"),
                state != ScreenRecordingState::Granted,
            );
            if state == ScreenRecordingState::Granted {
                assert_eq!(error.to_string(), "window 7 capture returned no image");
                assert_eq!(service.permission_required_at(), 0);
                let error = service
                    .capture_with(
                        &target,
                        || Err(PermissionDenied("Screen Recording").into()),
                        || Err(PermissionDenied("Screen Recording").into()),
                    )
                    .unwrap_err();
                assert_eq!(error.to_string(), "window 7 capture returned no image");
            }
        }
    }
    #[test]
    fn screenshot_failure_refreshes_the_probe_and_names_the_effective_state() {
        use std::sync::{Arc, atomic::Ordering};
        let fake = Arc::new(permissions::tests::Fake::default());
        fake.preflight.store(true, Ordering::Relaxed);
        fake.captures_work.store(true, Ordering::Relaxed);
        let service = Service::with_permission_backend(Box::new(fake.clone()));
        assert!(service.permissions(false).screen_recording);
        fake.captures_work.store(false, Ordering::Relaxed);
        let result = service.capture_with(
            &window(42, 2, true, 900., 600.),
            || anyhow::bail!("window capture failed"),
            || panic!("unexpected fallback"),
        );
        service.record_failure(result.as_ref().err());
        let error = result.unwrap_err().to_string();
        assert!(
            error.starts_with("Screen Recording is allowed but not working:"),
            "{error}"
        );
        assert!(error.contains("window capture failed"));
        assert_eq!(
            service.permissions(false).screen_recording_state,
            ScreenRecordingState::NotWorking
        );
        assert!(!service.permissions(false).screen_recording);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 2);
        assert!(service.permission_required_at() > 0);
    }
    #[test]
    fn missing_screen_grant_names_the_permission() {
        assert!(
            Permissions {
                screen_recording: false,
                screen_recording_state: ScreenRecordingState::Denied,
                accessibility: true
            }
            .capture()
            .unwrap_err()
            .to_string()
            .contains("Screen Recording")
        );
    }
    #[test]
    fn launch_keeps_args_and_environment_literal() {
        let command = launch_command(
            Path::new("/tmp"),
            Path::new("fixture"),
            &["A=x=y".into()],
            &["a b; $(x)".into()],
        )
        .unwrap();
        assert_eq!(command.get_program(), "/tmp/fixture");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["a b; $(x)"]);
        assert_eq!(command.get_envs().next().unwrap().1.unwrap(), "x=y");
        assert!(launch_command(Path::new("/tmp"), Path::new("x"), &["bad".into()], &[]).is_err());
    }
    #[test]
    fn logical_coordinates_include_window_origin_and_reject_invalid_points() {
        let w = Window {
            id: 1,
            pid: 2,
            app: String::new(),
            title: String::new(),
            x: -1440.,
            y: 80.,
            width: 900.,
            height: 600.,
            frontmost: false,
            onscreen: true,
        };
        assert_eq!(point(&w, 200., 100.).unwrap(), (-1240., 180.));
        for (x, y) in [
            (-1., 0.),
            (900., 0.),
            (0., 600.),
            (f64::NAN, 0.),
            (0., f64::INFINITY),
        ] {
            assert!(point(&w, x, y).is_err());
        }
    }
    #[test]
    fn shortcuts_and_text_use_physical_key_codes() {
        assert_eq!(key("cmd+,").unwrap(), (43, 1 << 20));
        assert_eq!(
            key("ctrl+shift+left").unwrap(),
            (123, (1 << 18) | (1 << 17))
        );
        assert_eq!(text_key('A').unwrap(), (0, 1 << 17));
        assert_eq!(text_key('?').unwrap(), (44, 1 << 17));
        assert_eq!(text_key('"').unwrap(), (39, 1 << 17));
        assert!(key("bad+a").is_err());
        assert!(
            Permissions {
                screen_recording: true,
                screen_recording_state: ScreenRecordingState::Granted,
                accessibility: false
            }
            .input()
            .unwrap_err()
            .to_string()
            .contains("Accessibility")
        );
    }
    #[cfg(unix)]
    #[test]
    fn stopped_task_kills_launched_processes_only() {
        let service = Service::default();
        let result = service
            .execute(
                "t1",
                Path::new("/tmp"),
                Action::Launch {
                    build: None,
                    path: "/bin/sleep".into(),
                    env: vec![],
                    args: vec!["120".into()],
                },
            )
            .unwrap();
        let pid = result["pid"].as_u64().unwrap() as i32;
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        service.stop("other");
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        service.stop("t1");
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }
}

fn tree_contains(tree: &Value, text: &str) -> bool {
    match tree {
        Value::String(s) => s.contains(text),
        Value::Array(a) => a.iter().any(|v| tree_contains(v, text)),
        Value::Object(o) => o.values().any(|v| tree_contains(v, text)),
        _ => false,
    }
}
fn point(window: &Window, x: f64, y: f64) -> Result<(f64, f64)> {
    ensure!(
        x.is_finite()
            && y.is_finite()
            && x >= 0.
            && y >= 0.
            && x < window.width
            && y < window.height,
        "coordinates must be finite and inside the target window ({} × {})",
        window.width,
        window.height
    );
    Ok((window.x + x, window.y + y))
}
fn key(combo: &str) -> Result<(u16, u64)> {
    let mut flags = 0;
    let mut parts = combo.split('+').collect::<Vec<_>>();
    let name = parts.pop().unwrap_or_default().to_ascii_lowercase();
    for modifier in parts {
        flags |= match modifier.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "super" => 1 << 20,
            "shift" => 1 << 17,
            "ctrl" | "control" => 1 << 18,
            "alt" | "opt" | "option" => 1 << 19,
            _ => anyhow::bail!("unknown key modifier: {modifier}"),
        };
    }
    let code = match name.as_str() {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" => 24,
        "9" => 25,
        "7" => 26,
        "-" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "enter" | "return" => 36,
        "l" => 37,
        "j" => 38,
        "'" => 39,
        "k" => 40,
        ";" => 41,
        "\\" => 42,
        "," => 43,
        "/" => 44,
        "n" => 45,
        "m" => 46,
        "." => 47,
        "tab" => 48,
        "space" | " " => 49,
        "`" => 50,
        "backspace" => 51,
        "escape" | "esc" => 53,
        "delete" => 117,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        _ => anyhow::bail!("unsupported key: {name}"),
    };
    Ok((code, flags))
}
fn text_key(c: char) -> Result<(u16, u64)> {
    if c == '\n' {
        return key("enter");
    }
    if c == '\t' {
        return key("tab");
    }
    if c.is_ascii_uppercase() {
        let (code, _) = key(&c.to_ascii_lowercase().to_string())?;
        return Ok((code, 1 << 17));
    }
    let shifted = "!@#$%^&*()_+{}|:\"<>?~";
    let base = "1234567890-=[]\\;'.,/`";
    if let Some(i) = shifted.chars().position(|v| v == c) {
        let (code, _) = key(&base.chars().nth(i).unwrap().to_string())?;
        return Ok((code, 1 << 17));
    }
    key(&c.to_string())
}

pub fn task_id(explicit: Option<String>) -> Result<String> {
    let task = explicit
        .or_else(|| std::env::var("TREADLE_TASK").ok())
        .or_else(|| {
            crate::client::task_dir(&std::env::current_dir().ok()?)
                .and_then(|dir| marker_task(&dir))
        })
        .unwrap_or_else(|| "root".into());
    ensure!(
        !task.is_empty()
            && task
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "invalid task id"
    );
    Ok(task)
}
pub async fn request(task: &str, action: &Action) -> Result<Value> {
    let client = crate::client::Client::discover()?;
    let path = format!("/api/tasks/{task}/cua");
    let request = client.post::<Value>(&path, serde_json::to_value(action)?);
    if matches!(action, Action::Launch { .. }) {
        crate::check_slots::with_progress(task, true, request).await
    } else {
        request.await
    }
}

pub async fn run(action: Action) -> Result<()> {
    let result = request(&task_id(None)?, &action)
        .await
        .unwrap_or_else(|error| error_value(&error));
    if result.get("ok").and_then(Value::as_bool) == Some(false) {
        println!("{}", serde_json::to_string(&result)?);
        anyhow::bail!("{}", result["error"].as_str().unwrap_or("input was not verified; inspect code and retry in the delivery receipt before retrying"));
    }
    match action {
        Action::Screenshot { show, .. } => {
            if show {
                show::inline(
                    &mut std::io::stdout().lock(),
                    result["image"]
                        .as_str()
                        .context("screenshot returned no image")?,
                )?;
            }
            println!(
                "{}",
                result["path"]
                    .as_str()
                    .context("screenshot returned no path")?
            );
        }
        Action::Launch { .. } => println!("{}", result["pid"]),
        _ => {
            println!("{}", serde_json::to_string(&result)?);
        }
    }
    Ok(())
}

fn wait_for_text(
    text: &str,
    timeout: std::time::Duration,
    mut poll: impl FnMut() -> Result<Value>,
) -> Result<Value> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let observation = poll();
        match &observation {
            Ok(tree) if tree_contains(tree, text) => return observation,
            Err(error) if error.downcast_ref::<PermissionDenied>().is_some() => return observation,
            _ => {}
        }
        if std::time::Instant::now() >= deadline {
            let detail = observation
                .err()
                .map(|e| format!(": {e:#}"))
                .unwrap_or_default();
            anyhow::bail!("timed out waiting for AX text {text:?}{detail}");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn marker_task(directory: &Path) -> Option<String> {
    let marker: Value =
        serde_json::from_slice(&std::fs::read(directory.join("task.json")).ok()?).ok()?;
    marker["task_id"]
        .as_str()
        .or_else(|| marker["id"].as_str())
        .map(str::to_owned)
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn wait_tolerates_window_startup_but_missing_grants_fail_immediately() {
        let mut calls = 0;
        let result = wait_for_text("Settings", Duration::from_secs(1), || {
            calls += 1;
            match calls {
                1 => anyhow::bail!("no window yet"),
                2 => Ok(json!({"label":"Loading"})),
                _ => Ok(json!({"label":"Settings"})),
            }
        })
        .unwrap();
        assert_eq!(result["label"], "Settings");
        assert_eq!(calls, 3);
        let error = wait_for_text("Settings", Duration::from_secs(1), || {
            Err(PermissionDenied("Accessibility").into())
        })
        .unwrap_err();
        assert!(error.to_string().contains("Accessibility"));
        assert!(!error.to_string().contains("timed out"));
        assert!(
            wait_for_text("missing", Duration::ZERO, || Ok(json!({})))
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
    #[test]
    fn app_capture_handoff_reports_backend_and_permission_failures_emit_events() {
        for missing in [false, true] {
            let service = std::sync::Arc::new(Service::default());
            let capture = service.clone();
            let worker = std::thread::spawn(move || {
                capture.capture_in_app(42, Path::new("/tmp/cua-test.png"))
            });
            let deadline = crate::test_wait::deadline();
            let request = loop {
                if let Some(request) = service.capture_requests().into_iter().next() {
                    break request;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(request.window, 42);
            assert_eq!(request.path, Path::new("/tmp/cua-test.png"));
            assert!(service.finish_capture(
                &request.id,
                missing.then(|| "Screen Recording permission is missing".into())
            ));
            let result = worker.join().unwrap();
            service.record_failure(result.as_ref().err());
            assert!(service.capture_requests().is_empty());
            assert!(!service.finish_capture(&request.id, None));
            if missing {
                assert!(service.permission_required_at() > 0);
                assert!(result.unwrap_err().to_string().contains("Screen Recording"));
            } else {
                assert_eq!(service.capture_backend(), Some("app"));
                assert_eq!(service.permission_required_at(), 0);
                result.unwrap();
            }
        }
        let service = Service::default();
        service.record_failure(Some(
            &Permissions {
                screen_recording: true,
                screen_recording_state: ScreenRecordingState::Granted,
                accessibility: false,
            }
            .input()
            .unwrap_err(),
        ));
        assert!(service.permission_required_at() > 0);
    }
    #[test]
    fn http_arguments_validate_selectors_before_native_work() {
        for value in [
            json!({"action":"close"}),
            json!({"action":"close","pid":0}),
            json!({"action":"close","pid":4294967295u32}),
            json!({"action":"close","pid":42,"all":true}),
            json!({"action":"close","all":false}),
            json!({"action":"screenshot","pid":0}),
            json!({"action":"ax","pid":4294967295u32}),
            json!({"action":"screenshot","pid":42,"window":7}),
            json!({"action":"wait","pid":42,"text":"x","timeout":0}),
            json!({"action":"click","x":-1,"y":0}),
        ] {
            let action: Action = serde_json::from_value(value).unwrap();
            assert!(action.validate().is_err());
        }
    }
    #[test]
    fn task_marker_uses_task_id_so_manual_worktree_calls_own_their_apps() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-cua-marker-{}",
            crate::sessions::uuid().unwrap()
        ));
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(
            directory.join("task.json"),
            br#"{"task_id":"t50","repo":"/repo"}"#,
        )
        .unwrap();
        assert_eq!(marker_task(&directory).as_deref(), Some("t50"));
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
#[path = "../../app/src/agent_cursor/model.rs"]
mod overlay_model_tests;
