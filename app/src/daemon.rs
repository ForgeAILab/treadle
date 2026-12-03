#[path = "server_lease.rs"]
mod lease;
pub(crate) use lease::{
    ServerConnection, ServerProjects, ServerStatus, Stop as ServerStop,
    begin_start as begin_server_start, finish_start as finish_server_start,
    hold as hold_server_lease, hold_machine as hold_machine_lease,
    release as release_server_leases, server_projects, spend_auto_start as spend_server_auto_start,
    state as server_lease_state, status as server_status,
    take_auto_start as take_server_auto_start,
};
#[cfg(test)]
pub(crate) use lease::{set_test_state as set_test_server_state, tests::zombie as test_zombie};
// Unix socket and optional authenticated TCP transport for the daemon's state and terminal endpoints.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

use gpui_cn::terminal::{ExitStatus, StreamEvent, StreamPeer, Viewport};
use gpui_kit::base::async_util::{self, Receiver};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use tungstenite::{Message, error::Error as WsError, http::Uri};

const TIMEOUT: Duration = Duration::from_secs(2);
const DIFF_TIMEOUT: Duration = Duration::from_secs(15);
const MUTATION_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    authority: String,
    host: String,
    port: u16,
    socket: Option<std::path::PathBuf>,
    token: Option<String>,
    project: Option<String>,
}

impl Endpoint {
    pub fn unix(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            authority: "localhost".into(),
            host: "localhost".into(),
            port: 0,
            socket: Some(path.into()),
            token: None,
            project: None,
        }
    }

    pub fn project(mut self, id: impl Into<String>) -> Self {
        self.project = Some(id.into());
        self
    }
    pub fn project_id(&self) -> Option<&str> {
        self.project.as_deref()
    }
    pub fn is_local(&self) -> bool {
        self.socket.is_some()
    }
    pub fn machine(&self) -> Self {
        let mut endpoint = self.clone();
        endpoint.project = None;
        endpoint
    }

    pub fn url(&self) -> String {
        if let Some(socket) = &self.socket {
            return format!(
                "unix://{}{}",
                socket.display(),
                self.project
                    .as_ref()
                    .map(|id| format!("#{id}"))
                    .unwrap_or_default()
            );
        }
        format!("http://{}", self.authority)
    }
    pub fn parse(url: &str) -> Result<Self, String> {
        if let Some(path) = url.strip_prefix("unix://") {
            return Ok(match path.split_once('#') {
                Some((path, id)) => Self::unix(path).project(id),
                None => Self::unix(path),
            });
        }
        let uri: Uri = url
            .parse()
            .map_err(|error| format!("invalid URL: {error}"))?;
        let token = match uri.query() {
            None => None,
            Some(query) => Some(
                query
                    .strip_prefix("token=")
                    .filter(|token| {
                        !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    .ok_or("URL query must contain only token=<hex token>")?
                    .to_string(),
            ),
        };
        if uri.scheme_str() != Some("http") || uri.path() != "/" {
            return Err("--url must be an http://host[:port] base URL (no TLS)".into());
        }
        let authority = uri.authority().ok_or("URL has no host")?;
        if authority.as_str().contains('@') {
            return Err("--url must not contain credentials".into());
        }
        Ok(Self {
            authority: authority.to_string(),
            host: uri
                .host()
                .ok_or("URL has no host")?
                .trim_matches(['[', ']'])
                .to_owned(),
            port: uri.port_u16().unwrap_or(80),
            socket: None,
            token,
            project: None,
        })
    }

    fn connect(&self, timeout: Duration) -> io::Result<Connection> {
        if let Some(path) = &self.socket {
            use std::os::unix::ffi::OsStrExt;
            if path.as_os_str().as_bytes().len() >= 104 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Daemon socket path exceeds the macOS 103-byte limit; reopen this project",
                ));
            }
            let socket = Connection::Unix(std::os::unix::net::UnixStream::connect(path)?);
            socket.set_read_timeout(Some(timeout))?;
            socket.set_write_timeout(Some(timeout))?;
            return Ok(socket);
        }
        let mut last_error = io::Error::other("URL resolved to no addresses");
        for address in (self.host.as_str(), self.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, timeout) {
                Ok(socket) => {
                    socket.set_nodelay(true)?;
                    let socket = Connection::Tcp(socket);
                    socket.set_read_timeout(Some(timeout))?;
                    socket.set_write_timeout(Some(timeout))?;
                    return Ok(socket);
                }
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }
}

enum Connection {
    Unix(std::os::unix::net::UnixStream),
    Tcp(TcpStream),
}
impl Connection {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.timeout_result(match self {
            Self::Unix(s) => s.set_read_timeout(timeout),
            Self::Tcp(s) => s.set_read_timeout(timeout),
        })
    }
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.timeout_result(match self {
            Self::Unix(s) => s.set_write_timeout(timeout),
            Self::Tcp(s) => s.set_write_timeout(timeout),
        })
    }
    fn timeout_result(&self, result: io::Result<()>) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        if let (Self::Unix(socket), Err(error)) = (self, &result) {
            if error.raw_os_error() == Some(libc::EINVAL) {
                let mut fd = libc::pollfd {
                    fd: socket.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // Darwin rejects timeout changes after the Unix peer closes.
                // The next read must still drain its response and observe EOF.
                if unsafe { libc::poll(&mut fd, 1, 0) } > 0 && fd.revents & libc::POLLHUP != 0 {
                    return Ok(());
                }
            }
        }
        result
    }
}
impl Read for Connection {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Unix(s) => s.read(bytes),
            Self::Tcp(s) => s.read(bytes),
        }
    }
}
impl Write for Connection {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Unix(s) => s.write(bytes),
            Self::Tcp(s) => s.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Unix(s) => s.flush(),
            Self::Tcp(s) => s.flush(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

impl Progress {
    pub fn percentage(&self) -> f32 {
        if self.total == 0 {
            0.
        } else {
            (self.done.min(self.total) as f32 / self.total as f32) * 100.
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Step {
    #[serde(default)]
    pub kind: String,
    pub id: String,
    pub title: String,
    pub status: String,
    pub summary: Option<String>,
    pub verification: Option<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TaskInfo {
    #[serde(default)]
    pub spec_id: Option<String>,
    #[serde(default)]
    pub input_state: crate::plan_expansion::spec_input::SpecInputState,
    #[serde(default)]
    pub input_task_ids: Vec<String>,
    #[serde(default)]
    pub can_review: bool,
    #[serde(default)]
    pub owns: Vec<String>,
    #[serde(default)]
    pub shares: Vec<String>,
    #[serde(default)]
    pub last_seen_at: Option<u64>,
    #[serde(default)]
    pub unseen: bool,
    #[serde(default)]
    pub attention_id: Option<String>,
    #[serde(default)]
    pub attention_since: Option<u64>,
    #[serde(default)]
    pub need_id: Option<String>,
    #[serde(default)]
    pub need_since: Option<u64>,
    #[serde(default)]
    pub plan: Plan,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub workspace_status: crate::workspace_status::WorkspaceStatus,
    #[serde(default)]
    pub review_history: Vec<Review>,
    #[serde(default)]
    pub stage: Option<WorkspaceStage>,
    #[serde(default)]
    pub merge: Option<MergeRecord>,
    #[serde(default)]
    pub detail: Option<bool>,
    #[serde(default)]
    pub controlling: Option<String>,
    #[serde(default)]
    pub setup_error: Option<String>,
    #[serde(default)]
    pub last_lines: Vec<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub saved_screen: Option<bool>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default)]
    pub review_of: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub settled_at: Option<u64>,
    #[serde(default)]
    pub process: Option<Process>,
    #[serde(default)]
    pub shared_daemon: bool,
    #[serde(default)]
    pub last_progress_at: Option<u64>,
    #[serde(default)]
    pub last_output_at: Option<u64>,
    #[serde(default)]
    pub activity_status: Option<String>,
    pub id: String,
    pub title: String,
    /// The title the agent gives its chat (OSC 0/2), sanitized by the daemon.
    #[serde(default)]
    pub chat_title: Option<String>,
    pub agent: Option<String>,
    pub profile: Option<String>,
    #[serde(default = "default_approval")]
    pub approval: String,
    #[serde(default)]
    pub compacting: bool,
    pub session: Option<AgentSession>,
    #[serde(default)]
    pub module: String,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub progress: Progress,
    pub status: String,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub review_enabled: Option<bool>,
    pub has_terminal: bool,
    #[serde(default)]
    pub shells: Vec<ShellInfo>,
    #[serde(default)]
    pub settled: bool,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub dispatched_at: Option<u64>,
    #[serde(default)]
    pub spec_file: Option<String>,
    /// Estimated bytes in this owner's worktree; None until measured, for
    /// guests and once settled.
    #[serde(default)]
    pub worktree_bytes: Option<u64>,
}

#[derive(Deserialize)]
pub(crate) struct SpecDocument {
    pub id: String,
    pub title: String,
    pub status: Option<String>,
    pub path: String,
    pub body: String,
}

pub(crate) fn task_spec(endpoint: &Endpoint, task: &str) -> Result<SpecDocument, String> {
    request_json(
        endpoint,
        "GET",
        &format!("/api/tasks/{}/spec", path_segment(task)),
        None,
    )
}

pub(crate) fn approve_task_spec(endpoint: &Endpoint, task: &str) -> Result<TaskInfo, String> {
    request_json(
        endpoint,
        "POST",
        &format!("/api/tasks/{}/spec/approve", path_segment(task)),
        None,
    )
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub state: String,
    pub documents: Vec<String>,
    pub revision: String,
    pub unavailable: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanDocument {
    pub path: String,
    pub body: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanSnapshot {
    pub task: TaskInfo,
    pub documents: Vec<PlanDocument>,
    #[serde(default)]
    pub shared_files: Vec<PlanSharedFiles>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanSharedFiles {
    pub peer: String,
    pub title: String,
    pub branch: Option<String>,
    pub files: Vec<String>,
    pub lead: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PlanLead {
    pub peer: String,
    pub files: Vec<String>,
    pub lead: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WorkspaceStage {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub paused_agents: Vec<String>,
    pub after: String,
    pub queued: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MergeRecord {
    pub changed_files: Vec<String>,
    pub resolve_step: Option<String>,
    pub state: String,
    pub stage: String,
    pub queued: bool,
    pub held: bool,
    pub automatic: bool,
    pub auto_stopped: bool,
    pub blockers: Vec<String>,
    pub reason: Option<String>,
    pub error: Option<String>,
    pub log: Option<String>,
    pub messages: Vec<String>,
    pub attempt: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Running,
    Passed,
    Changes,
    Failed,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct VisualCheck {
    #[serde(default)]
    pub captures: Vec<crate::evidence_types::Evidence>,
    pub directory: std::path::PathBuf,
    #[serde(default)]
    pub screenshots: Vec<std::path::PathBuf>,
    #[serde(default)]
    pub skipped: bool,
}

/// The commit a round covers, as short shas; absent on rounds saved before pins.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ReviewPin {
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub moved_to: Option<String>,
    #[serde(default)]
    pub stale: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Review {
    #[serde(default)]
    pub visual: Option<VisualCheck>,
    pub reviewer: String,
    pub state: ReviewState,
    pub summary: Option<String>,
    pub at_steps: usize,
    pub requested_at: u64,
    pub finished_at: Option<u64>,
    #[serde(flatten)]
    pub pin: ReviewPin,
}

#[cfg(test)]
mod review_evidence_tests {
    use super::*;

    #[test]
    fn retained_screenshot_paths_and_permission_skips_survive_the_api() {
        let mut value = json!({"reviewer":"r1","state":"passed","summary":"Layout checked","at_steps":1,"requested_at":1,"finished_at":2});
        assert!(
            serde_json::from_value::<Review>(value.clone())
                .unwrap()
                .visual
                .is_none()
        );
        value["visual"] = json!({"directory":"/project/.treadle/reviews/t1/round-1","screenshots":["/project/.treadle/reviews/t1/round-1/report.png"],"skipped":false});
        let review: Review = serde_json::from_value(value.clone()).unwrap();
        let visual = review.visual.unwrap();
        assert_eq!(
            visual.screenshots,
            vec![std::path::PathBuf::from(
                "/project/.treadle/reviews/t1/round-1/report.png"
            )]
        );
        assert!(!visual.skipped);
        value["summary"] = json!("visual check skipped: no Screen Recording permission");
        value["visual"]["screenshots"] = json!([]);
        value["visual"]["skipped"] = json!(true);
        assert!(
            serde_json::from_value::<Review>(value)
                .unwrap()
                .visual
                .unwrap()
                .skipped
        );
    }
}

impl TaskInfo {
    pub fn agent_running(&self) -> bool {
        self.has_terminal
            && !self.settled
            && self.exit_code.is_none()
            && !matches!(self.status.as_str(), "draft" | "exited" | "hibernated")
    }

    pub fn can_hibernate(&self) -> bool {
        self.agent_running()
            && !self.compacting
            && self.resumable_session()
            && self.activity_status.as_deref().unwrap_or(&self.status) != "waiting"
    }

    pub fn can_wake(&self) -> bool {
        self.status == "hibernated" && !self.settled && (self.paused || self.resumable_session())
    }

    pub fn can_settle(&self) -> bool {
        self.id != "root"
            && self.workspace.as_deref() != Some("root")
            && !self.settled
            && !matches!(self.status.as_str(), "setting_up" | "setup_failed")
            && self.stage.as_ref().is_none_or(|stage| {
                !stage.queued
                    && !(stage.kind.as_deref() == Some("resume") && !stage.paused_agents.is_empty())
            })
    }

    fn resumable_session(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.agent != "shell" && !session.id.is_empty())
    }

    pub fn has_agent_terminal(&self) -> bool {
        self.has_terminal || self.status == "hibernated"
    }

    pub fn is_settled(&self) -> bool {
        self.settled
    }
}

fn default_approval() -> String {
    "ask".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct AgentSession {
    #[serde(default)]
    pub agent: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CheckShell {
    pub passed: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ShellInfo {
    #[serde(default)]
    pub terminal_status: Option<String>,
    #[serde(default)]
    pub check: Option<CheckShell>,
    #[serde(default)]
    pub run_generation: u64,
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub is_run: bool,
    #[serde(default)]
    pub foreground: Option<String>,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub process: Option<Process>,
    pub id: String,
    pub task: String,
    pub title: String,
    pub cwd: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Process {
    pub pid: u32,
    pub rss_mb: f64,
    pub cpu: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Totals {
    pub rss_mb: f64,
    pub usage: Option<ResourceUsage>,
    pub waiting: usize,
    pub stuck: usize,
    pub hibernated: usize,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct HostUsage {
    pub count: usize,
    pub rss_mb: f64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct ResourceUsage {
    pub server_rss_mb: f64,
    pub pty_hosts: HostUsage,
    pub agents_rss_mb: f64,
    pub shells_rss_mb: f64,
    pub checks_rss_mb: f64,
    pub leftover_hosts: HostUsage,
    pub total_rss_mb: f64,
    pub approximate: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Module {
    pub id: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    pub title: String,
    pub parent: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CheckStatus {
    pub running: usize,
    pub waiting: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct State {
    #[serde(default)]
    pub archive_bad_rows: usize,
    #[serde(default)]
    pub board_write_error: Option<String>,
    #[serde(default)]
    pub update: Option<ServerUpdate>,
    #[serde(default)]
    pub checks: CheckStatus,
    #[serde(default)]
    pub agents: Vec<AgentChoice>,
    #[serde(default)]
    pub memory: Vec<crate::memory_model::Note>,
    #[serde(default)]
    pub run_command: Option<String>,
    #[serde(default)]
    pub open_files: Vec<OpenFile>,
    #[serde(default)]
    pub permission_required_at: u64,
    #[serde(default)]
    pub cua_captures: Vec<crate::permissions::Capture>,
    #[serde(default)]
    pub cua_points: Vec<crate::agent_cursor::ActionPoint>,
    #[serde(default)]
    pub build_id: Option<String>,
    #[serde(default)]
    pub server_busy_agents: Option<usize>,
    #[serde(default = "git_default")]
    pub git: bool,
    #[serde(default = "git_default")]
    pub has_commits: bool,
    /// Free bytes on the volume that holds the worktree folder.
    #[serde(default)]
    pub disk_free_bytes: Option<u64>,
    pub repo: String,
    pub name: String,
    pub modules: Vec<Module>,
    pub root: TaskInfo,
    pub tasks: Vec<TaskInfo>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ServerUpdate {
    pub capabilities: Vec<String>,
    pub phase: String,
    pub compatible: bool,
    pub handoff_id: Option<String>,
    pub blockers: Vec<String>,
    pub hosts: usize,
    pub attached_hosts: usize,
    pub live_terminals: usize,
    pub host_builds: Vec<String>,
    pub rotation_deferred: bool,
    pub closed_when_idle: Vec<serde_json::Value>,
}

impl ServerUpdate {
    pub fn supported(&self) -> bool {
        self.capabilities
            .iter()
            .any(|capability| capability == "pty-host-handoff-v1")
    }

    pub fn can_prepare(&self) -> bool {
        self.supported()
            && self.compatible
            && self.blockers.is_empty()
            && matches!(self.phase.as_str(), "ready" | "complete" | "waiting_checks")
    }

    pub fn pending(&self) -> bool {
        self.supported()
            && self.handoff_id.is_some()
            && matches!(
                self.phase.as_str(),
                "waiting_checks" | "prepared" | "detaching" | "attaching" | "failed"
            )
    }
}

pub fn server_update(endpoint: &Endpoint) -> Result<Option<ServerUpdate>, String> {
    let server: serde_json::Value = request_json(&endpoint.machine(), "GET", "/api/server", None)?;
    server
        .get("update")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())
}

pub fn update_action(
    endpoint: &Endpoint,
    method: &str,
    action: &str,
) -> Result<ServerUpdate, String> {
    if !endpoint.is_local() {
        return Err("This attachment does not manage the machine server.".into());
    }
    request_json(
        &endpoint.machine(),
        method,
        &format!("/api/server/{action}"),
        None,
    )
}
fn git_default() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct AgentChoice {
    pub name: String,
    pub label: String,
    pub installed: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OpenFile {
    pub id: u64,
    pub workspace: String,
    pub path: std::path::PathBuf,
    pub line: u32,
    pub column: u32,
}

impl State {
    pub fn running_agent_label(&self) -> String {
        let count = self
            .workspaces()
            .filter(|task| {
                task.agent.as_deref().is_some_and(|agent| agent != "shell") && task.agent_running()
            })
            .count();
        format!(
            "{count} running {}",
            if count == 1 { "agent" } else { "agents" }
        )
    }
    pub fn workspaces(&self) -> impl Iterator<Item = &TaskInfo> {
        std::iter::once(&self.root).chain(&self.tasks)
    }

    pub fn workspace(&self, id: &str) -> Option<&TaskInfo> {
        self.workspaces().find(|task| task.id == id)
    }

    pub fn workspace_mut(&mut self, id: &str) -> Option<&mut TaskInfo> {
        if self.root.id == id {
            Some(&mut self.root)
        } else {
            self.tasks.iter_mut().find(|task| task.id == id)
        }
    }

    pub fn repo_name(&self) -> &str {
        if crate::folder_project::is_scratch(std::path::Path::new(&self.repo)) {
            return "Home";
        }
        std::path::Path::new(&self.repo)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.repo)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiffStat {
    pub files: usize,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DiffFile {
    pub path: String,
    pub insertions: usize,
    pub deletions: usize,
    pub untracked: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ConflictHunk {
    pub line: u32,
    pub end_line: u32,
    pub patch: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FileConflict {
    pub path: String,
    pub with: Option<String>,
    pub hunks: Vec<ConflictHunk>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Diff {
    pub stat: DiffStat,
    pub files: Vec<DiffFile>,
    #[serde(default)]
    pub conflicts: Vec<FileConflict>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub unavailable: bool,
}

pub struct DiffUpdate {
    pub id: String,
    pub result: Result<Diff, String>,
    pub reconnecting: bool,
}

impl DiffUpdate {
    pub fn apply(self, diff: &mut Option<Diff>, error: &mut Option<String>) {
        PollUpdate {
            result: self.result,
            reconnecting: self.reconnecting,
        }
        .apply(diff, error);
    }
}

pub struct PollUpdate<T> {
    pub result: Result<T, String>,
    pub reconnecting: bool,
}

impl<T> PollUpdate<T> {
    pub fn apply(self, data: &mut Option<T>, error: &mut Option<String>) {
        match self.result {
            Ok(updated) => {
                *data = Some(updated);
                *error = None;
            }
            Err(message) => *error = poll_error(message, self.reconnecting, data.is_some()),
        }
    }
}

pub(crate) fn poll_error(message: String, reconnecting: bool, has_data: bool) -> Option<String> {
    if has_data && !reconnecting {
        None
    } else if reconnecting && message != "Reconnecting…" {
        Some(format!("Reconnecting… {message}"))
    } else {
        Some(message)
    }
}

#[derive(Clone, Default)]
pub(crate) struct StatePollHealth(Arc<Mutex<StateFreshness>>);

struct StateFreshness {
    last_success: Instant,
    loaded: bool,
    failures: usize,
    error: Option<String>,
}

impl Default for StateFreshness {
    fn default() -> Self {
        Self {
            last_success: Instant::now(),
            loaded: false,
            failures: 0,
            error: None,
        }
    }
}

impl StatePollHealth {
    fn record<T>(&self, result: &Result<T, String>, now: Instant) {
        let mut health = self.0.lock().unwrap();
        match result {
            Ok(_) => {
                health.last_success = now;
                health.loaded = true;
                health.failures = 0;
                health.error = None;
            }
            Err(error) => {
                health.failures = health.failures.saturating_add(1);
                health.error = Some(error.clone());
            }
        }
    }

    /// A loaded board whose last `failures` polls failed.
    #[cfg(test)]
    pub(crate) fn failing(failures: usize) -> Self {
        let health = Self::default();
        let now = Instant::now();
        health.record(&Ok(()), now);
        for _ in 0..failures {
            health.record::<()>(&Err("connection refused".into()), now);
        }
        health
    }

    pub(crate) fn notice(&self, now: Instant) -> (bool, Option<String>) {
        let health = self.0.lock().unwrap();
        let reconnecting = health.failures >= 3
            || now.saturating_duration_since(health.last_success) >= Duration::from_secs(6);
        let error = if reconnecting || !health.loaded {
            health
                .error
                .clone()
                .or_else(|| reconnecting.then(|| "Reconnecting…".into()))
        } else {
            None
        };
        (
            reconnecting,
            error.and_then(|error| poll_error(error, reconnecting, health.loaded)),
        )
    }
}

#[derive(Default)]
pub(crate) struct PollHealth {
    failures: usize,
    since: Option<Instant>,
}

impl PollHealth {
    fn retry_delay(&self) -> Duration {
        Duration::from_secs((1u64 << self.failures.min(5)).min(30))
    }

    pub(crate) fn next_poll(&self, started: Instant, normal: Duration) -> Instant {
        if self.failures == 0 {
            started + normal
        } else {
            Instant::now() + self.retry_delay()
        }
    }

    fn record(&mut self, succeeded: bool, started: Instant) {
        if succeeded {
            self.failures = 0;
            self.since = None;
        } else {
            self.failures = self.failures.saturating_add(1);
            self.since.get_or_insert(started);
        }
    }

    fn reconnecting(&self, now: Instant) -> bool {
        self.failures >= 3
            || self
                .since
                .is_some_and(|since| now.saturating_duration_since(since) >= Duration::from_secs(6))
    }
}

pub(crate) fn poll_request<T: Send + 'static>(
    health: &mut PollHealth,
    request: impl FnOnce() -> Result<T, String> + Send + 'static,
    mut reconnecting: impl FnMut() -> bool,
) -> PollUpdate<T> {
    let started = Instant::now();
    let (sender, result) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(request());
    });
    let mut announced = health.reconnecting(started);
    loop {
        match result.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => {
                health.record(result.is_ok(), started);
                if let Err(error) = &result {
                    eprintln!("{error}");
                }
                return PollUpdate {
                    result,
                    reconnecting: health.reconnecting(Instant::now()),
                };
            }
            Err(RecvTimeoutError::Timeout) => {
                if !announced && health.reconnecting(Instant::now()) {
                    announced = true;
                    if !reconnecting() {
                        return PollUpdate {
                            result: Err("poll stopped".into()),
                            reconnecting: false,
                        };
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                health.record(false, started);
                return PollUpdate {
                    result: Err("request stopped".into()),
                    reconnecting: health.reconnecting(Instant::now()),
                };
            }
        }
    }
}

fn request_timeout(method: &str, path: &str) -> Duration {
    if method != "GET" {
        MUTATION_TIMEOUT
    } else if path.starts_with("/api/tasks/")
        && (path.ends_with("/diff") || path.ends_with("/report"))
    {
        DIFF_TIMEOUT
    } else {
        TIMEOUT
    }
}

fn readable_error(error: &(dyn std::error::Error + 'static), timeout: Duration) -> String {
    let mut cause = Some(error);
    while let Some(current) = cause {
        if let Some(error) = current.downcast_ref::<io::Error>() {
            match error.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                    return format!(
                        "Treadle's daemon took more than {}s to answer; retrying",
                        timeout.as_secs_f64()
                    );
                }
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound => {
                    return "Treadle's daemon isn't running".into();
                }
                _ => {}
            }
        }
        cause = current.source();
    }
    let message = error.to_string();
    if let Some((text, suffix)) = message.rsplit_once(" (os error ")
        && suffix
            .strip_suffix(')')
            .is_some_and(|n| n.parse::<i32>().is_ok())
    {
        text.to_owned()
    } else {
        message
    }
}

fn fetch_json<T: DeserializeOwned>(endpoint: &Endpoint, path: &str) -> Result<T, String> {
    request_json(endpoint, "GET", path, None)
}

pub(crate) fn fetch_json_conditional<T: DeserializeOwned>(
    endpoint: &Endpoint,
    path: &str,
    etag: Option<&str>,
) -> Result<(Option<T>, Option<String>), String> {
    let response = request_until(endpoint, "GET", path, None, None, etag).map_err(|error| {
        format!(
            "{path}: {}",
            readable_error(error.as_ref(), request_timeout("GET", path))
        )
    })?;
    if response.status == 304 {
        return Ok((None, response.etag.or_else(|| etag.map(str::to_owned))));
    }
    let value =
        serde_json::from_slice(&response.body).map_err(|error| format!("{path}: {error}"))?;
    Ok((Some(value), response.etag))
}

pub(crate) fn request_json<T: DeserializeOwned>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, String> {
    request_json_coded(endpoint, method, path, body).map_err(|error| error.to_string())
}

pub(crate) fn request_json_coded<T: DeserializeOwned>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, RequestError> {
    request_json_inner(endpoint, method, path, body).map_err(|error| {
        let message = format!(
            "{path}: {}",
            readable_error(error.as_ref(), request_timeout(method, path))
        );
        match error.downcast::<RequestError>() {
            Ok(mut error) => {
                error.message = message;
                *error
            }
            Err(_) => RequestError::new(message),
        }
    })
}

pub(crate) fn request_json_with_timeout<T: DeserializeOwned + Send + 'static>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
    timeout: Duration,
) -> Result<T, String> {
    let endpoint = endpoint.clone();
    let method = method.to_owned();
    let path = path.to_owned();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result =
            request_json_until(&endpoint, &method, &path, body, Some(timeout)).map_err(|error| {
                if error.downcast_ref::<io::Error>().is_some_and(|error| {
                    matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    )
                }) {
                    "timed out".into()
                } else {
                    readable_error(error.as_ref(), timeout)
                }
            });
        let _ = sender.send(result);
    });
    // Also bound name resolution and connection attempts, before a socket exists.
    receiver.recv_timeout(timeout).unwrap_or_else(|error| {
        Err(match error {
            RecvTimeoutError::Timeout => "timed out".into(),
            RecvTimeoutError::Disconnected => "request stopped".into(),
        })
    })
}

#[derive(Debug)]
pub(crate) struct RequestError {
    pub code: Option<String>,
    status: u16,
    uncommitted: Option<usize>,
    folder_conflicts: Vec<FolderCopyConflict>,
    message: String,
}
impl RequestError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            code: None,
            status: 0,
            uncommitted: None,
            folder_conflicts: Vec::new(),
            message: message.into(),
        }
    }
    /// Whether the server answered with an error status, as opposed to
    /// failing to answer at all.
    pub(crate) fn answered(&self) -> bool {
        self.status != 0
    }
}
impl std::fmt::Display for RequestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}
impl std::error::Error for RequestError {}

fn request_json_inner<T: DeserializeOwned>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, Box<dyn std::error::Error>> {
    request_json_until(endpoint, method, path, body, None)
}

fn request_json_until<T: DeserializeOwned>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
    timeout: Option<Duration>,
) -> Result<T, Box<dyn std::error::Error>> {
    let response = request_until(endpoint, method, path, body, timeout, None)?;
    Ok(serde_json::from_slice(&response.body)?)
}

struct HttpResponse {
    status: u16,
    etag: Option<String>,
    body: Vec<u8>,
}

fn request_until(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
    timeout: Option<Duration>,
    etag: Option<&str>,
) -> Result<HttpResponse, Box<dyn std::error::Error>> {
    let timeout = timeout.unwrap_or_else(|| request_timeout(method, path));
    let deadline = Instant::now() + timeout;
    let mut socket = endpoint.connect(timeout)?;
    socket.set_write_timeout(Some(remaining(deadline)?))?;
    // HTTP/1.0 plus Connection: close avoids chunked transfer encoding.
    write!(
        socket,
        "{method} {path} HTTP/1.0\r\nHost: {}\r\nConnection: close\r\n",
        endpoint.authority
    )?;
    if let Some(project) = &endpoint.project {
        write!(socket, "X-Treadle-Project: {project}\r\n")?;
    }
    if let Some(token) = &endpoint.token {
        write!(socket, "Authorization: Bearer {token}\r\n")?;
    }
    if let Some(etag) = etag {
        write!(socket, "If-None-Match: {etag}\r\n")?;
    }
    let body = body.as_ref().map(serde_json::to_vec).transpose()?;
    if let Some(body) = &body {
        write!(
            socket,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )?;
    }
    write!(socket, "\r\n")?;
    if let Some(body) = &body {
        socket.write_all(body)?;
    }
    let mut response = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        socket.set_read_timeout(Some(remaining(deadline)?))?;
        match socket.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => response.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    let split = response
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .ok_or("HTTP response has no headers")?;
    let headers = std::str::from_utf8(&response[..split])?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    if !(200..300).contains(&status) && !(status == 304 && etag.is_some()) {
        let body =
            serde_json::from_slice::<serde_json::Value>(&response[split + 4..]).unwrap_or_default();
        let detail = body["error"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "{}: {}",
                    body["error"]["code"].as_str().unwrap_or("request_failed"),
                    body["error"]["message"]
                        .as_str()
                        .unwrap_or("The daemon rejected the request.")
                )
            });
        return Err(RequestError {
            code: body["code"]
                .as_str()
                .or_else(|| body["error"]["code"].as_str())
                .map(str::to_owned),
            folder_conflicts: if body["code"] == "folder_copy_conflicts" {
                serde_json::from_value(body["conflicts"].clone()).unwrap_or_default()
            } else {
                Vec::new()
            },
            status,
            uncommitted: body["uncommitted"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok()),
            message: format!(
                "{}: {detail}",
                headers.lines().next().unwrap_or("HTTP error")
            ),
        }
        .into());
    }
    let etag = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
        .map(|(_, value)| value.trim().to_owned());
    Ok(HttpResponse {
        status,
        etag,
        body: response.split_off(split + 4),
    })
}

#[derive(Clone, Debug, Deserialize)]
pub struct FolderCopyConflict {
    pub path: String,
    pub reason: String,
}

pub fn settle_folder_workspace(
    endpoint: &Endpoint,
    task: &str,
    copy_back: bool,
    resolutions: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<FolderCopyConflict>, String> {
    match request_json_inner::<TaskInfo>(
        endpoint,
        "POST",
        &format!("/api/tasks/{}/settle", path_segment(task)),
        Some(json!({"settled":true,"copy_back":copy_back,"resolutions":resolutions})),
    ) {
        Ok(task) if task.settled => Ok(Vec::new()),
        Ok(_) => Err("The workspace was not settled. Refresh and try again.".into()),
        Err(error) => {
            if let Some(failure) = error.downcast_ref::<RequestError>() {
                if failure.status == 409
                    && failure.code.as_deref() == Some("folder_copy_conflicts")
                    && !failure.folder_conflicts.is_empty()
                {
                    return Ok(failure.folder_conflicts.clone());
                }
            }
            Err(error.to_string())
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
}

#[derive(Clone, Debug)]
pub enum Mutation {
    PlanApproveOptions {
        task: String,
        profile: Option<String>,
        leads: Vec<PlanLead>,
        revision: Option<String>,
    },
    #[cfg(test)]
    PlanApprove {
        task: String,
        revision: Option<String>,
    },
    PlanSendBack {
        task: String,
        note: String,
        revision: Option<String>,
    },
    RenameStep {
        task: String,
        step: String,
        title: String,
    },
    RemoveStep {
        task: String,
        step: String,
    },
    RequestWorkspace {
        name: String,
        branch: Option<String>,
        prompt: String,
        profile: Option<String>,
        agent: Option<String>,
        approve_plan: bool,
    },
    ShellVisibility {
        id: String,
        visible: bool,
    },
    Run {
        task: String,
        action: String,
    },
    SetReview {
        task: String,
        enabled: bool,
    },
    Review {
        task: String,
    },
    AddAgent {
        owner: String,
        profile: Option<String>,
        agent: Option<String>,
    },
    StartStage {
        task: String,
    },
    WaitWorkspace {
        task: String,
        after: Option<String>,
        cancel: bool,
    },
    ResolveOverlap {
        task: String,
        peer: String,
        base: Option<String>,
    },
    IgnoreOverlap {
        task: String,
        peer: String,
    },
    TellOverlap {
        task: String,
        peer: String,
    },
    CancelSharedPart {
        task: String,
        branch: String,
    },
    Workspace {
        name: String,
        branch: Option<String>,
        agent: Option<String>,
        profile: Option<String>,
    },
    NewShell {
        task: String,
    },
    DeleteShell {
        id: String,
    },
    RenameShell {
        id: String,
        title: String,
    },
    CloseInactiveAgent {
        task: String,
    },
    ResetModes {
        id: String,
    },
    Settle {
        task: String,
        settled: bool,
        force: bool,
    },
    Stop {
        task: String,
    },
    Dispatch {
        task: String,
    },
    StartAnyway {
        task: String,
    },
    Hibernate {
        task: String,
    },
    Wake {
        task: String,
    },
}

pub enum MutationResult {
    Uncommitted { task: String, count: usize },
    Workspace(TaskInfo),
    Shell(ShellInfo),
    Task(TaskInfo),
    Deleted,
}

impl Mutation {
    fn perform(&self, endpoint: &Endpoint) -> Result<MutationResult, String> {
        self.perform_at_size(endpoint, None)
    }

    fn perform_at_size(
        &self,
        endpoint: &Endpoint,
        viewport: Option<(u16, u16)>,
    ) -> Result<MutationResult, String> {
        match self {
            Self::PlanApproveOptions {
                task,
                profile,
                leads,
                revision,
            } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/plan/approve", path_segment(task)),
                Some(plan_body(
                    json!({"profile":profile,"leads":leads}),
                    revision,
                )),
            )
            .map(MutationResult::Task),
            #[cfg(test)]
            Self::PlanApprove { task, revision } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/plan/approve", path_segment(task)),
                Some(plan_body(json!({}), revision)),
            )
            .map(MutationResult::Task),
            Self::PlanSendBack {
                task,
                note,
                revision,
            } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/plan/send-back", path_segment(task)),
                Some(plan_body(json!({"note":note}), revision)),
            )
            .map(MutationResult::Task),
            Self::RenameStep { task, step, title } => request_json::<serde_json::Value>(
                endpoint,
                "PATCH",
                &format!(
                    "/api/tasks/{}/steps/{}",
                    path_segment(task),
                    path_segment(step)
                ),
                Some(json!({"title":title})),
            )
            .map(|_| MutationResult::Deleted),
            Self::RemoveStep { task, step } => request_json::<serde_json::Value>(
                endpoint,
                "DELETE",
                &format!(
                    "/api/tasks/{}/steps/{}",
                    path_segment(task),
                    path_segment(step)
                ),
                None,
            )
            .map(|_| MutationResult::Deleted),
            Self::RequestWorkspace {
                name,
                branch,
                prompt,
                profile,
                agent,
                approve_plan,
            } => {
                let mut body = json!({"name":name,"branch":branch,"prompt":prompt,"profile":profile,"approve_plan":approve_plan});
                if let Some(agent) = agent {
                    body["agent"] = json!(agent);
                }
                request_json(endpoint, "POST", "/api/workspaces", Some(body))
                    .map(MutationResult::Workspace)
            }
            Self::ShellVisibility { id, visible } => request_json::<serde_json::Value>(
                endpoint,
                "POST",
                &format!("/api/shells/{}/visible", path_segment(id)),
                Some(json!(visible)),
            )
            .map(|_| MutationResult::Deleted),
            Self::Run { task, action } => {
                let mut body = json!({"action":action});
                if let Some((cols, rows)) = viewport {
                    body["cols"] = json!(cols);
                    body["rows"] = json!(rows);
                }
                request_json::<Option<ShellInfo>>(
                    endpoint,
                    "POST",
                    &format!("/api/tasks/{}/run", path_segment(task)),
                    Some(body),
                )
                .map(|shell| {
                    shell
                        .map(MutationResult::Shell)
                        .unwrap_or(MutationResult::Deleted)
                })
            }
            Self::SetReview { task, enabled } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/review", path_segment(task)),
                Some(json!({"enabled": enabled})),
            )
            .map(MutationResult::Task),
            Self::Review { task } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/review", path_segment(task)),
                Some(json!({})),
            )
            .map(MutationResult::Task),
            Self::AddAgent {
                owner,
                profile,
                agent,
            } => {
                let mut body = json!({});
                if let Some(profile) = profile {
                    body["profile"] = json!(profile);
                } else if let Some(agent) = agent {
                    body["agent"] = json!(agent);
                }
                if let Some((cols, rows)) = viewport {
                    body["cols"] = json!(cols);
                    body["rows"] = json!(rows);
                }
                request_json(
                    endpoint,
                    "POST",
                    &format!("/api/tasks/{}/agents", path_segment(owner)),
                    Some(body),
                )
                .map(MutationResult::Task)
            }
            Self::StartStage { task } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/start", path_segment(task)),
                Some(json!({})),
            )
            .map(MutationResult::Task),
            Self::WaitWorkspace {
                task,
                after,
                cancel,
            } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/wait", path_segment(task)),
                Some(json!({"after":after,"cancel":cancel})),
            )
            .map(MutationResult::Task),
            Self::ResolveOverlap { task, peer, base } => request_json(
                endpoint,
                "POST",
                &format!(
                    "/api/tasks/{}/overlaps/{}/resolve{}",
                    path_segment(task),
                    path_segment(peer),
                    base.as_ref()
                        .map(|base| format!("?base={}", path_segment(base)))
                        .unwrap_or_default()
                ),
                None,
            )
            .map(MutationResult::Task),
            Self::CancelSharedPart { task, branch } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/shared-part/cancel", path_segment(task)),
                Some(json!({"branch":branch})),
            )
            .map(MutationResult::Task),
            Self::TellOverlap { task, peer } => request_json(
                endpoint,
                "POST",
                &format!(
                    "/api/tasks/{}/overlaps/{}/tell",
                    path_segment(task),
                    path_segment(peer)
                ),
                Some(json!({})),
            )
            .map(MutationResult::Task),
            Self::IgnoreOverlap { task, peer } => request_json(
                endpoint,
                "POST",
                &format!(
                    "/api/tasks/{}/overlaps/{}/{}",
                    path_segment(task),
                    path_segment(peer),
                    "ignore"
                ),
                None,
            )
            .map(MutationResult::Task),
            Self::Workspace {
                name,
                branch,
                agent,
                profile,
            } => request_json(
                endpoint,
                "POST",
                "/api/workspaces",
                Some(workspace_body(
                    name,
                    branch.as_deref(),
                    agent.as_deref(),
                    profile.as_deref(),
                )),
            )
            .map(MutationResult::Workspace),
            Self::NewShell { task } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/shells", path_segment(task)),
                Some(
                    viewport
                        .map(|(cols, rows)| json!({"cols":cols,"rows":rows}))
                        .unwrap_or_else(|| json!({})),
                ),
            )
            .map(MutationResult::Shell),
            Self::DeleteShell { id } => request_json::<serde_json::Value>(
                endpoint,
                "DELETE",
                &format!("/api/shells/{}", path_segment(id)),
                None,
            )
            .map(|_| MutationResult::Deleted),
            Self::RenameShell { id, title } => request_json(
                endpoint,
                "PATCH",
                &format!("/api/shells/{}", path_segment(id)),
                Some(json!({"title":title})),
            )
            .map(MutationResult::Shell),
            Self::CloseInactiveAgent { task } => request_json(
                endpoint,
                "POST",
                &format!("/api/tasks/{}/close-inactive", path_segment(task)),
                Some(json!({})),
            )
            .map(MutationResult::Task),
            Self::ResetModes { id } => request_json::<serde_json::Value>(
                endpoint,
                "POST",
                &format!("/api/terminals/{}/reset", path_segment(id)),
                Some(json!({})),
            )
            .map(|_| MutationResult::Deleted),
            Self::Settle {
                task,
                settled,
                force,
            } => {
                let path = format!("/api/tasks/{}/settle", path_segment(task));
                let mut body = json!({"settled":settled});
                if *force {
                    body["force"] = json!(true);
                }
                match request_json_inner(endpoint, "POST", &path, Some(body)) {
                    Ok(task) => Ok(MutationResult::Task(task)),
                    Err(error) => {
                        if *settled
                            && !force
                            && let Some(failure) = error.downcast_ref::<RequestError>()
                            && failure.status == 409
                            && failure.code.as_deref() == Some("uncommitted_changes")
                            && let Some(count) = failure.uncommitted.filter(|n| *n > 0)
                        {
                            return Ok(MutationResult::Uncommitted {
                                task: task.clone(),
                                count,
                            });
                        }
                        Err(format!(
                            "{path}: {}",
                            readable_error(error.as_ref(), MUTATION_TIMEOUT)
                        ))
                    }
                }
            }
            Self::Stop { task }
            | Self::Dispatch { task }
            | Self::StartAnyway { task }
            | Self::Hibernate { task }
            | Self::Wake { task } => {
                let command = match self {
                    Self::Stop { .. } => "kill",
                    Self::Hibernate { .. } => "hibernate",
                    Self::Wake { .. } => "wake",
                    _ => "dispatch",
                };
                request_json(
                    endpoint,
                    "POST",
                    &format!("/api/tasks/{}/{command}", path_segment(task)),
                    Some(if matches!(self, Self::StartAnyway { .. }) {
                        json!({"skip_setup": true})
                    } else {
                        json!({})
                    }),
                )
                .map(MutationResult::Task)
            }
        }
    }
}

fn plan_body(mut body: serde_json::Value, revision: &Option<String>) -> serde_json::Value {
    if let Some(revision) = revision {
        body["revision"] = json!(revision);
    }
    body
}

fn workspace_body(
    name: &str,
    branch: Option<&str>,
    agent: Option<&str>,
    profile: Option<&str>,
) -> serde_json::Value {
    let mut body = json!({"name": name});
    if let Some(branch) = branch {
        body["branch"] = json!(branch);
    }
    if let Some(agent) = agent {
        body["agent"] = json!(agent);
    }
    if let Some(profile) = profile {
        body["profile"] = json!(profile);
    }
    body
}

pub fn mutate(endpoint: Endpoint, mutation: Mutation) -> Receiver<Result<MutationResult, String>> {
    let (sender, updates) = async_util::unbounded();
    thread::spawn(move || {
        let _ = sender.try_send(mutation.perform(&endpoint));
    });
    updates
}

pub fn mutate_at_size(
    endpoint: Endpoint,
    mutation: Mutation,
    viewport: Option<(u16, u16)>,
) -> Receiver<Result<MutationResult, String>> {
    let (sender, updates) = async_util::unbounded();
    thread::spawn(move || {
        let _ = sender.try_send(mutation.perform_at_size(&endpoint, viewport));
    });
    updates
}

pub fn input(endpoint: Endpoint, task: String, text: String) -> Receiver<Result<(), String>> {
    let (sender, updates) = async_util::unbounded();
    thread::spawn(move || {
        let result = request_json::<serde_json::Value>(
            &endpoint,
            "POST",
            &format!("/api/tasks/{}/input", path_segment(&task)),
            Some(json!({"text":text})),
        )
        .map(|_| ());
        let _ = sender.try_send(result);
    });
    updates
}

/// Fixture-only: `TREADLE_FIXTURE_HOLD_STATE` names a file, and while it
/// exists the state poll waits before asking, like a server that has not
/// answered yet. Removing the file lets the poll through.
fn hold_state_for_fixture() {
    static FILE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let Some(path) = FILE.get_or_init(|| {
        std::env::var_os("TREADLE_FIXTURE_RUN")?;
        std::env::var_os("TREADLE_FIXTURE_HOLD_STATE").map(Into::into)
    }) else {
        return;
    };
    while path.exists() {
        thread::sleep(Duration::from_millis(100));
    }
}

pub(crate) fn poll_state(endpoint: Endpoint) -> (Receiver<PollUpdate<State>>, StatePollHealth) {
    let (sender, receiver) = async_util::unbounded();
    let freshness = StatePollHealth::default();
    let observed = freshness.clone();
    thread::spawn(move || {
        let mut health = PollHealth::default();
        let mut etag: Option<String> = None;
        while !sender.is_closed() {
            let start = Instant::now();
            let endpoint = endpoint.clone();
            let observed = observed.clone();
            let request_tag = etag.clone();
            let update = poll_request(
                &mut health,
                move || {
                    hold_state_for_fixture();
                    let result = fetch_json_conditional::<State>(
                        &endpoint,
                        "/api/state",
                        request_tag.as_deref(),
                    );
                    observed.record(&result, Instant::now());
                    result
                },
                || {
                    sender
                        .try_send(PollUpdate {
                            result: Err("Reconnecting…".into()),
                            reconnecting: true,
                        })
                        .is_ok()
                },
            );
            let result = match update.result {
                Ok((state, tag)) => {
                    etag = tag;
                    state.ok_or_else(String::new)
                }
                Err(error) => {
                    etag = None;
                    Err(error)
                }
            };
            if sender
                .try_send(PollUpdate {
                    result,
                    reconnecting: update.reconnecting,
                })
                .is_err()
            {
                break;
            }
            thread::sleep(
                health
                    .next_poll(start, Duration::from_secs(1))
                    .saturating_duration_since(Instant::now()),
            );
        }
    });
    (receiver, freshness)
}

pub fn poll_diff(endpoint: Endpoint) -> (Sender<String>, Receiver<DiffUpdate>) {
    const COMPARE_INTERVAL: Duration = Duration::from_secs(10);
    let (selection, requests) = mpsc::channel::<String>();
    let (sender, updates) = async_util::unbounded();
    thread::spawn(move || {
        let mut selected = None;
        let mut last: Option<(String, Diff)> = None;
        let mut cached_id: Option<String> = None;
        let mut visible = true;
        let mut health = PollHealth::default();
        let mut next_poll = Instant::now();
        let mut force = false;
        while !sender.is_closed() {
            let wait = if visible && selected.is_some() {
                next_poll.saturating_duration_since(Instant::now())
            } else {
                COMPARE_INTERVAL
            };
            match requests.recv_timeout(wait) {
                Ok(id) => {
                    // Plain ids refresh; ?id and @visible:id only compare. Hiding
                    // is sticky, so agent reports cannot restart a hidden poll.
                    // !id retries an unfinished status refresh at the next compare.
                    for request in std::iter::once(id).chain(requests.try_iter()) {
                        if let Some(id) = request.strip_prefix('!') {
                            if selected.as_deref() == Some(id) || cached_id.as_deref() == Some(id) {
                                selected = Some(id.to_owned());
                                last = None;
                                cached_id = None;
                            }
                            continue;
                        }
                        if request == "@hidden" {
                            visible = false;
                            continue;
                        }
                        let (id, refresh) = if let Some(id) = request.strip_prefix("@visible:") {
                            visible = true;
                            (id, false)
                        } else {
                            request
                                .strip_prefix('?')
                                .map_or((request.as_str(), true), |id| (id, false))
                        };
                        if id.is_empty() {
                            continue;
                        }
                        if selected.as_deref() != Some(id) {
                            if cached_id.as_deref() != Some(id) {
                                last = None;
                                cached_id = None;
                            }
                            health = PollHealth::default();
                            force = false;
                        }
                        if selected.as_deref() != Some(id) || health.failures == 0 {
                            next_poll = Instant::now();
                        }
                        selected = Some(id.to_owned());
                        force |= refresh;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !visible || Instant::now() < next_poll {
                continue;
            }
            if let Some(id) = &selected {
                let path = format!("/api/tasks/{}/diff", path_segment(id));
                let start = Instant::now();
                let endpoint = endpoint.clone();
                let mut saved = last.clone();
                let refresh = std::mem::take(&mut force);
                let mut noticed = health.failures > 0;
                let update = poll_request(
                    &mut health,
                    move || {
                        let diff = request_until(
                            &endpoint,
                            "GET",
                            &path,
                            None,
                            None,
                            saved.as_ref().map(|(etag, _)| etag.as_str()),
                        )
                        .and_then(|response| {
                            if response.status == 304
                                || response.etag.as_ref().is_some_and(|etag| {
                                    saved.as_ref().is_some_and(|(old, _)| old == etag)
                                })
                            {
                                return Ok(refresh.then(|| {
                                    saved
                                        .as_ref()
                                        .expect("matching ETag requires a cache")
                                        .1
                                        .clone()
                                }));
                            }
                            let diff: Diff = serde_json::from_slice(&response.body)?;
                            saved = response.etag.map(|etag| (etag, diff.clone()));
                            Ok(Some(diff))
                        })
                        .map_err(|error| {
                            format!("{path}: {}", readable_error(error.as_ref(), DIFF_TIMEOUT))
                        })?;
                        Ok((diff, saved))
                    },
                    || {
                        noticed = true;
                        sender
                            .try_send(DiffUpdate {
                                id: id.clone(),
                                result: Err("Reconnecting…".into()),
                                reconnecting: true,
                            })
                            .is_ok()
                    },
                );
                let result = update.result.map(|(diff, saved)| {
                    last = saved;
                    cached_id = last.as_ref().map(|_| id.clone());
                    diff
                });
                if result.is_err() {
                    force |= refresh;
                }
                let stop = result.as_ref().is_ok_and(|diff| {
                    diff.as_ref()
                        .is_some_and(|diff| diff.read_only || diff.unavailable)
                });
                next_poll = health.next_poll(start, COMPARE_INTERVAL);
                let result = match result {
                    Ok(Some(diff)) => Ok(diff),
                    // Clear a reconnecting notice without replacing the cached diff.
                    Ok(None) if noticed => Err(String::new()),
                    Ok(None) => continue,
                    Err(error) => Err(error),
                };
                if sender
                    .try_send(DiffUpdate {
                        id: id.clone(),
                        result,
                        reconnecting: update.reconnecting,
                    })
                    .is_err()
                {
                    break;
                }
                if stop {
                    selected = None;
                }
            }
        }
    });
    (selection, updates)
}

pub(crate) fn path_segment(id: &str) -> String {
    id.bytes().fold(String::new(), |mut path, byte| {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            path.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            write!(path, "%{byte:02X}").expect("writing to a String");
        }
        path
    })
}

pub struct TerminalStream {
    pub resize: Sender<Viewport>,
    pub output: Arc<AtomicBool>,
    pub live_output: Arc<AtomicBool>,
}

#[derive(Clone, Debug, Deserialize)]
struct TerminalInfo {
    id: String,
    status: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct HistoryPage {
    pub lines: Vec<String>,
    pub before: u64,
    pub has_more: bool,
}

pub(crate) fn terminal_history(
    endpoint: &Endpoint,
    id: &str,
    before: u64,
    lines: usize,
) -> Result<HistoryPage, String> {
    request_json(
        endpoint,
        "GET",
        &format!(
            "/api/terminals/{}/history?before={before}&lines={}",
            path_segment(id),
            lines.clamp(1, 1000)
        ),
        None,
    )
}

impl std::ops::Deref for TerminalStream {
    type Target = Sender<Viewport>;
    fn deref(&self) -> &Self::Target {
        &self.resize
    }
}

pub fn connect_terminal(endpoint: Endpoint, id: String, peer: StreamPeer) -> TerminalStream {
    connect_terminal_watched(endpoint, id, peer).0
}

pub(crate) fn connect_terminal_watched(
    endpoint: Endpoint,
    id: String,
    peer: StreamPeer,
) -> (TerminalStream, crate::terminal_pane::StreamLiveness) {
    let path = format!("/api/tasks/{}/term", path_segment(&id));
    connect_stream(endpoint, id, path, peer, None)
}

pub fn connect_snapshot(
    endpoint: Endpoint,
    id: String,
    worktree: std::path::PathBuf,
    shared: bool,
    peer: StreamPeer,
) -> TerminalStream {
    connect_snapshot_watched(endpoint, id, worktree, shared, peer).0
}

pub(crate) fn connect_snapshot_watched(
    endpoint: Endpoint,
    id: String,
    worktree: std::path::PathBuf,
    shared: bool,
    peer: StreamPeer,
) -> (TerminalStream, crate::terminal_pane::StreamLiveness) {
    let path = format!("/api/tasks/{}/term", path_segment(&id));
    connect_stream(endpoint, id, path, peer, Some((worktree, shared)))
}

pub fn connect_shell(endpoint: Endpoint, id: String, peer: StreamPeer) -> TerminalStream {
    connect_shell_watched(endpoint, id, peer).0
}

pub(crate) fn connect_shell_watched(
    endpoint: Endpoint,
    id: String,
    peer: StreamPeer,
) -> (TerminalStream, crate::terminal_pane::StreamLiveness) {
    let path = format!("/api/shells/{}/term", path_segment(&id));
    connect_stream(endpoint, id, path, peer, None)
}

fn connect_stream(
    endpoint: Endpoint,
    id: String,
    path: String,
    peer: StreamPeer,
    worktree: Option<(std::path::PathBuf, bool)>,
) -> (TerminalStream, crate::terminal_pane::StreamLiveness) {
    let (resize, sizes) = mpsc::channel();
    let output = Arc::new(AtomicBool::new(false));
    let received = output.clone();
    let live_output = Arc::new(AtomicBool::new(false));
    let live = live_output.clone();
    let frozen = worktree.is_some();
    let liveness = crate::terminal_pane::StreamLiveness::default();
    let observed = liveness.clone();
    thread::spawn(move || {
        let snapshot = worktree.and_then(|(path, shared)| {
            match crate::snapshot::Replay::load(&path, &id, shared) {
                Ok(snapshot) => Some(snapshot),
                Err(error) => {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        eprintln!("terminal {id} snapshot dimensions unavailable: {error}");
                    }
                    None
                }
            }
        });
        if let Err(error) = run_terminal(
            &endpoint,
            &path,
            &peer,
            &sizes,
            snapshot,
            received,
            Some((frozen, live)),
            observed.clone(),
        ) {
            eprintln!(
                "terminal {id} connection: {}",
                readable_error(error.as_ref(), TIMEOUT)
            );
        }
        observed.closed();
        // A WebSocket close carries no remote process exit code.
        peer.exit(ExitStatus::new(None, None::<String>));
    });
    (
        TerminalStream {
            resize,
            output,
            live_output,
        },
        liveness,
    )
}

#[derive(Default)]
struct InitialOutput {
    pending: Vec<u8>,
    saw_replay: bool,
    ready: bool,
    input_after: Option<Instant>,
    viewport: Option<Viewport>,
    snapshot: Option<crate::snapshot::Replay>,
    output: Arc<AtomicBool>,
    liveness: crate::terminal_pane::StreamLiveness,
}

impl InitialOutput {
    fn receive(&mut self, bytes: &[u8], peer: &StreamPeer) {
        self.saw_replay = true;
        if self.ready {
            if self.snapshot.is_some() {
                self.feed(bytes.to_vec(), peer);
            } else {
                self.send_output(bytes, peer);
            }
            self.input_after
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(250));
        } else {
            self.pending.extend_from_slice(bytes);
        }
    }

    fn release(&mut self, pane: Option<Viewport>, engine: Option<Viewport>, peer: &StreamPeer) {
        let measured = pane.zip(engine).is_some_and(|(pane, engine)| {
            pane.columns() == engine.columns() && pane.rows() == engine.rows()
        });
        if !measured {
            return;
        }
        self.viewport = pane;
        if self.ready {
            return;
        }
        // Engine mailboxes may parse reads before a queued resize. Its Resize
        // event acknowledges that the core has actually applied the grid.
        // Physical cell pixels can differ across scale samples; they do not
        // affect parsing and must not leave an otherwise sized replay buffered.
        self.ready = true;
        if self.saw_replay {
            let pending = std::mem::take(&mut self.pending);
            self.feed(pending, peer);
            self.input_after = Some(Instant::now() + Duration::from_millis(250));
        }
    }

    fn feed(&mut self, bytes: Vec<u8>, peer: &StreamPeer) {
        let bytes = match (self.snapshot.take(), self.viewport) {
            (Some(snapshot), Some(viewport)) => snapshot.fit(bytes, viewport),
            _ => bytes,
        };
        self.send_output(&bytes, peer);
    }

    fn send_output(&self, bytes: &[u8], peer: &StreamPeer) {
        if !bytes.is_empty() {
            self.output.store(true, Ordering::Release);
            self.liveness.delivered();
        }
        peer.output(bytes);
    }
}

#[derive(Default)]
struct MacTerminalControl {
    phone: bool,
}

impl MacTerminalControl {
    fn observe(&mut self, text: &str) -> bool {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(text) else {
            return false;
        };
        if message["type"] != "control" || !message["control"].is_object() {
            return false;
        }
        let was_phone = self.phone;
        self.phone = message["control"]["controller"]["kind"] == "device";
        was_phone && !self.phone
    }
}

fn run_terminal(
    endpoint: &Endpoint,
    path: &str,
    peer: &StreamPeer,
    sizes: &mpsc::Receiver<Viewport>,
    snapshot: Option<crate::snapshot::Replay>,
    output: Arc<AtomicBool>,
    live_output: Option<(bool, Arc<AtomicBool>)>,
    liveness: crate::terminal_pane::StreamLiveness,
) -> Result<(), Box<dyn std::error::Error>> {
    let socket = endpoint.connect(TIMEOUT)?;
    let url = format!("ws://{}{path}", endpoint.authority);
    use tungstenite::client::IntoClientRequest;
    let mut request = url.into_client_request()?;
    if let Some(project) = &endpoint.project {
        request
            .headers_mut()
            .insert("X-Treadle-Project", project.parse()?);
    }
    if let Some(token) = &endpoint.token {
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("treadle.{token}").parse()?,
        );
    }
    let (mut socket, _) = tungstenite::client(request, socket)?;
    // A short read timeout lets this owner thread also drain terminal input.
    socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(5)))?;
    let mut output = InitialOutput {
        snapshot,
        output,
        liveness: liveness.clone(),
        ..Default::default()
    };
    let mut pane_viewport = None;
    let mut engine_viewport = None;
    let mut remote_closed = false;
    let mut close_error: Option<Box<dyn std::error::Error>> = None;
    let mut startup_timeout = true;
    let mut live_seen = live_output.as_ref().is_some_and(|(frozen, _)| !frozen);
    let mut control = MacTerminalControl::default();
    let mut checkpoint_pending = false;
    loop {
        // The pane measures with gpui-cn's own Geometry. Its latest layout is
        // authoritative over an engine startup/late resize from a previous frame.
        let mut latest_viewport = None;
        loop {
            match sizes.try_recv() {
                Ok(viewport) => latest_viewport = Some(viewport),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    liveness.app_closed();
                    let _ = socket.close(None);
                    return Ok(());
                }
            }
        }
        if let Some(viewport) = latest_viewport {
            pane_viewport = Some(viewport);
            if !remote_closed
                && !control.phone
                && let Err(error) = socket.send(resize_message(viewport))
            {
                remote_closed = true;
                close_error = Some(error.into());
            }
        }
        while let Ok(event) = peer.events().try_recv() {
            let message = match event {
                StreamEvent::Input(bytes) => {
                    // Replayed PTY queries make a fresh engine emit stale DA1/DSR/kitty
                    // replies. Drop input until replay has been fed and settled; resizes
                    // must still reach the daemon while the terminal is starting.
                    if !live_seen
                        || output
                            .input_after
                            .is_none_or(|deadline| Instant::now() < deadline)
                    {
                        continue;
                    }
                    json!({"type": "input", "data": String::from_utf8_lossy(&bytes)})
                }
                StreamEvent::Resize(viewport) => {
                    // Startup/default and transient engine sizes never resize
                    // the remote PTY; the measured pane is authoritative.
                    engine_viewport = Some(viewport);
                    continue;
                }
                StreamEvent::Closed => {
                    liveness.app_closed();
                    socket.close(None)?;
                    return Ok(());
                }
                _ => continue,
            };
            socket.send(Message::Text(message.to_string().into()))?;
        }
        let parse_viewport = liveness
            .passive_grid()
            .and_then(|(cols, rows)| {
                pane_viewport.and_then(|pane: Viewport| {
                    Viewport::new(cols, rows, pane.cell_width(), pane.cell_height())
                })
            })
            .or(pane_viewport);
        output.release(parse_viewport, engine_viewport, peer);
        if live_seen
            && output.ready
            && output
                .input_after
                .is_some_and(|deadline| Instant::now() >= deadline)
            && let Some((_, live)) = &live_output
        {
            live.store(true, Ordering::Release);
        }
        if startup_timeout && output.ready && output.saw_replay {
            socket
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(20)))?;
            startup_timeout = false;
        }
        if remote_closed {
            liveness.closed();
            if output.ready {
                return close_error.map_or(Ok(()), Err);
            }
            // A short-lived process can close before first layout. Keep its
            // buffered output until it can be parsed at the committed size.
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Ok(message) = serde_json::from_str::<serde_json::Value>(&text)
                    && message["type"] == "checkpoint"
                {
                    liveness.checkpoint(message["history_before"].as_u64());
                    checkpoint_pending = true;
                }
                // Local human input already travels on this socket. D1 takes
                // control before writing it, then publishes this observation.
                let returned_to_mac = control.observe(&text);
                if control.phone {
                    if let Ok(screen) = request_json::<serde_json::Value>(
                        endpoint,
                        "GET",
                        &format!(
                            "/api/terminals/{}/screen?lines=1",
                            path_segment(path.split('/').nth(3).unwrap_or_default())
                        ),
                        None,
                    ) {
                        if let (Some(cols), Some(rows)) = (
                            screen["size"]["cols"]
                                .as_u64()
                                .and_then(|n| u16::try_from(n).ok()),
                            screen["size"]["rows"]
                                .as_u64()
                                .and_then(|n| u16::try_from(n).ok()),
                        ) {
                            liveness.set_passive_grid(Some((cols, rows)));
                        }
                    }
                } else {
                    liveness.set_passive_grid(None);
                }
                if returned_to_mac && let Some(viewport) = pane_viewport {
                    socket.send(resize_message(viewport))?;
                }
            }
            Ok(Message::Binary(bytes)) => {
                if bytes.starts_with(b"\x1bc") && !checkpoint_pending {
                    liveness.checkpoint(None);
                }
                checkpoint_pending = false;
                if output.saw_replay && bytes.starts_with(b"\x1bc") {
                    if !live_seen {
                        output.input_after = Some(Instant::now() + Duration::from_millis(250));
                    }
                    live_seen = true;
                }
                output.receive(&bytes, peer);
            }
            Ok(Message::Close(_)) | Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                let _ = socket.flush();
                remote_closed = true;
            }
            Ok(Message::Ping(_)) => socket.flush()?,
            Ok(_) => {}
            Err(WsError::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => {
                close_error = Some(error.into());
                remote_closed = true;
            }
        }
    }
}

fn resize_message(viewport: Viewport) -> Message {
    Message::Text(
        json!({"type": "resize", "cols": viewport.columns(), "rows": viewport.rows()})
            .to_string()
            .into(),
    )
}

#[cfg(test)]
#[path = "transport_bench.rs"]
mod transport_bench;

#[cfg(test)]
#[path = "../../tests/support/mod.rs"]
pub(crate) mod socket_test_support;

#[cfg(test)]
mod tests {
    use super::socket_test_support::Listener;
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;

    use gpui_cn::terminal::input::KeyInput;
    use gpui_cn::terminal::{
        Engine, EngineOptions, FrameSink, FrameSource, StartOptions, StreamSource, TerminalInput,
        TerminalStatus, Viewport,
    };

    /// Mock daemons wait this long for the client under test; the client's
    /// own TIMEOUT stays the production value.
    const MOCK_READ: Duration = crate::test_wait::LIMIT;

    #[test]
    fn state_poll_uses_one_request_and_retains_shell_status_on_304() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            for index in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(MOCK_READ)).unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    request.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                assert!(request.starts_with("GET /api/state HTTP/1.0\r\n"));
                assert_eq!(request.contains("If-None-Match: \"board\""), index > 0);
                if index == 0 {
                    let body = json!({"repo":"/repo", "name":"Board", "progress":{"done":0,"total":0}, "modules":[], "tasks":[],
                        "root":{"id":"root","title":"Default","status":"draft","has_terminal":false,
                        "shells":[{"id":"root.1","task":"root","title":"Shell","cwd":"/repo","terminal_status":"lost_control"}]}}).to_string();
                    write!(
                        socket,
                        "HTTP/1.0 200 OK\r\nETag: \"board\"\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                } else {
                    write!(
                        socket,
                        "HTTP/1.0 304 Not Modified\r\nETag: \"board\"\r\nContent-Length: 0\r\n\r\n"
                    )
                    .unwrap();
                }
            }
        });
        let (updates, _) = poll_state(endpoint);
        let mut state = None;
        let mut error = None;
        for _ in 0..2 {
            let deadline = Instant::now() + MOCK_READ;
            loop {
                if let Ok(update) = updates.try_recv() {
                    update.apply(&mut state, &mut error);
                    break;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(error.is_none());
        assert_eq!(
            state.unwrap().root.shells[0].terminal_status.as_deref(),
            Some("lost_control")
        );
        drop(updates);
        server.join().unwrap();
    }

    #[test]
    fn mac_fits_wait_for_daemon_control_after_phone_typing() {
        let mut control = MacTerminalControl::default();
        assert!(!control.phone);
        assert!(!control.observe(r#"{"type":"control","control":{"controller":{"kind":"device","name":"Fixture iPhone"}}}"#));
        assert!(control.phone);
        for message in [r#"{"type":"resize"}"#, r#"{"type":"error"}"#, "not json"] {
            assert!(!control.observe(message));
            assert!(control.phone);
        }
        assert!(control.observe(r#"{"type":"control","control":{"controller":{"kind":"mac"}}}"#));
        assert!(!control.phone);
        assert!(!control.observe(r#"{"type":"control","control":{"controller":null}}"#));
    }

    #[test]
    fn mac_typing_reaches_the_socket_before_the_takeover_resize() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            let read = |socket: &mut tungstenite::WebSocket<UnixStream>| {
                let Message::Text(text) = socket.read().unwrap() else {
                    panic!("expected terminal frame");
                };
                serde_json::from_str::<serde_json::Value>(&text).unwrap()
            };
            assert_eq!(read(&mut socket)["type"], "resize");
            socket.send(Message::Text(json!({"type":"control","control":{"controller":{"kind":"device","name":"Fixture iPhone"}}}).to_string().into())).unwrap();
            socket
                .send(Message::Binary(b"\x1bcphone controls".to_vec().into()))
                .unwrap();
            assert_eq!(read(&mut socket), json!({"type":"input","data":"x"}));
            socket
                .send(Message::Text(
                    json!({"type":"control","control":{"controller":{"kind":"mac"}}})
                        .to_string()
                        .into(),
                ))
                .unwrap();
            assert_eq!(
                read(&mut socket),
                json!({"type":"resize","cols":120,"rows":40})
            );
            socket.close(None).unwrap();
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(
            source,
            EngineOptions::default().with_respond_to_queries(false),
        ))
        .start(sink.clone(), StartOptions::default())
        .unwrap();
        let initial = Viewport::new(100, 30, 8, 16).unwrap();
        handle.resize(initial);
        let stream = connect_terminal(endpoint, "t43".into(), peer);
        stream.resize.send(initial).unwrap();
        let deadline = crate::test_wait::deadline();
        while !stream.live_output.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "terminal didn't finish replay");
            handle.request_frame();
            thread::sleep(Duration::from_millis(5));
        }
        let resized = Viewport::new(120, 40, 8, 16).unwrap();
        handle.resize(resized);
        stream.resize.send(resized).unwrap();
        handle
            .input(TerminalInput::Key(KeyInput::new("x").with_text("x")))
            .unwrap();
        server.join().unwrap();
        handle.close();
    }

    #[test]
    fn unix_deadlines_allow_the_final_read_after_the_peer_closes() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        let mut socket = Connection::Unix(socket);
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        peer.write_all(b"response").unwrap();
        drop(peer);
        socket
            .set_read_timeout(Some(Duration::from_nanos(1_999_999_999)))
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).unwrap();
        assert_eq!(response, "response");
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        socket.set_write_timeout(Some(TIMEOUT)).unwrap();
    }

    #[test]
    fn connecting_progress_waits_for_the_matching_grid_and_nonempty_output() {
        let (_, peer) = StreamSource::new();
        let pane = Viewport::new(99, 30, 16, 32).unwrap();
        let wrong = Viewport::new(80, 24, 8, 16).unwrap();
        let mut output = InitialOutput::default();
        output.receive(b"saved prompt", &peer);
        assert!(!output.output.load(Ordering::Acquire));
        output.release(Some(pane), Some(wrong), &peer);
        assert!(!output.output.load(Ordering::Acquire));
        output.release(Some(pane), Some(pane), &peer);
        assert!(output.output.load(Ordering::Acquire));
        assert!(output.input_after.unwrap() > Instant::now());
        let mut empty = InitialOutput::default();
        empty.receive(b"", &peer);
        empty.release(Some(pane), Some(pane), &peer);
        assert!(!empty.output.load(Ordering::Acquire));
        empty.receive(b"first prompt", &peer);
        assert!(empty.output.load(Ordering::Acquire));
    }

    #[test]
    fn endpoints_accept_plain_http_only() {
        let endpoint = Endpoint::parse("http://127.0.0.1:7420").unwrap();
        assert_eq!(endpoint.host, "127.0.0.1");
        assert_eq!(endpoint.port, 7420);
        assert_eq!(Endpoint::parse("http://localhost/").unwrap().port, 80);
        assert_eq!(Endpoint::parse("http://[::1]:7420/").unwrap().host, "::1");
        for url in [
            "https://localhost",
            "ws://localhost",
            "http://localhost/api",
            "http://localhost/?q=1",
        ] {
            assert!(Endpoint::parse(url).is_err(), "accepted {url}");
        }
    }

    #[test]
    fn closed_snapshot_replay_waits_for_grid_size_but_not_pixel_metrics() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (sent, first_frame) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            // Same alternate-screen, synchronized-output and screen replacement
            // controls as the inspected snapshot; no private conversation text.
            socket.send(Message::Binary(b"\x1b7\x1b[r\x1b8\x1b[?1049h\x1b[?2026hprior screen\x1b[?2026l\x1b[?25h\x1b[m\x1b[H\x1b[J\x1b[38;2;153;153;153mSaved snapshot\x1b[3;1HRead-only screen\x1b[m".to_vec().into())).unwrap();
            sent.send(()).unwrap();
            assert!(matches!(socket.read().unwrap(), Message::Text(_)));
            socket.close(None).unwrap();
            sent.send(()).unwrap();
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default())
            .unwrap();
        let resize = connect_terminal(endpoint, "t1".into(), peer);
        first_frame.recv_timeout(crate::test_wait::LIMIT).unwrap();
        let measured = Viewport::new(99, 46, 16, 32).unwrap();
        resize.send(measured).unwrap();
        first_frame.recv_timeout(crate::test_wait::LIMIT).unwrap();
        handle.request_frame();
        thread::sleep(Duration::from_millis(60));
        if let Some(snapshot) = sink.take() {
            assert!(snapshot.frame.text().trim().is_empty());
        }
        handle.resize(Viewport::new(99, 46, 8, 16).unwrap());
        let deadline = crate::test_wait::deadline();
        loop {
            assert!(
                Instant::now() < deadline,
                "snapshot remained buffered after matching grid resize"
            );
            handle.request_frame();
            if let Some(snapshot) = sink.take() {
                let text = snapshot.frame.text();
                if matches!(snapshot.status, TerminalStatus::Exited(_)) {
                    assert!(text.contains("Saved snapshot"));
                    assert!(text.contains("Read-only screen"));
                    assert!(!text.contains("prior screen"));
                    assert_eq!(
                        (
                            snapshot.frame.viewport.columns(),
                            snapshot.frame.viewport.rows()
                        ),
                        (99, 46)
                    );
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        handle.close();
        server.join().unwrap();
    }

    #[test]
    fn viewer_suppresses_query_replies_and_keeps_all_terminal_effects() {
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(
            source,
            EngineOptions::default().with_respond_to_queries(false),
        ))
        .start(sink.clone(), StartOptions::default())
        .unwrap();
        handle.set_visible(false);
        peer.output(b"\x1b[5n\x1b[6n\x1b[c\x1b[>c\x1b]10;?\x07\x1b]11;?\x07\x1b]52;c;Y2xpcGJvYXJk\x07\x07\x1b]2;Viewer title\x07\x1b]7;file://localhost/tmp/viewer\x07\x1b]777;notify;Terminal notice;Viewer body\x07");
        let deadline = crate::test_wait::deadline();
        loop {
            assert!(
                Instant::now() < deadline,
                "viewer effects did not reach the app engine"
            );
            if let Some(snapshot) = sink.take() {
                if snapshot.title == "Viewer title"
                    && snapshot.cwd.as_deref() == Some(std::path::Path::new("/tmp/viewer"))
                    && snapshot.bell_count > 0
                    && snapshot.clipboard.as_deref() == Some("clipboard")
                    && snapshot.notification.as_ref().is_some_and(|(title, body)| {
                        title.as_ref() == "Terminal notice" && body.as_ref() == "Viewer body"
                    })
                {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        while let Ok(event) = peer.events().try_recv() {
            assert!(
                !matches!(event, StreamEvent::Input(_)),
                "viewer answered a query"
            );
        }
        handle
            .input(TerminalInput::Key(KeyInput::new("x").with_text("x")))
            .unwrap();
        let deadline = crate::test_wait::deadline();
        loop {
            assert!(Instant::now() < deadline, "human input was lost");
            if let Ok(StreamEvent::Input(bytes)) = peer.events().try_recv() {
                assert_eq!(bytes, b"x");
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        handle.close();
    }

    #[test]
    fn terminal_encoder_uses_supplied_text_even_if_the_key_name_disagrees() {
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink, StartOptions::default())
            .unwrap();
        handle
            .input(TerminalInput::Key(KeyInput::new("a").with_text("ñ")))
            .unwrap();
        let deadline = crate::test_wait::deadline();
        loop {
            assert!(Instant::now() < deadline, "text was not encoded");
            if let Ok(StreamEvent::Input(bytes)) = peer.events().try_recv() {
                assert_eq!(bytes, "ñ".as_bytes());
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        handle.close();
    }

    #[test]
    fn home_folder_uses_its_builtin_display_name() {
        let state: State = serde_json::from_value(json!({
            "repo":crate::folder_project::scratch_path().unwrap(), "name":"scratch",
            "progress":{"done":0,"total":0}, "modules":[], "tasks":[],
            "root":{"id":"root","title":"Default","status":"draft","has_terminal":false}
        }))
        .unwrap();
        assert_eq!(state.repo_name(), "Home");
    }

    #[test]
    fn state_fetch_uses_http_and_puts_root_first() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut request = BufReader::new(&mut socket);
            let mut line = String::new();
            request.read_line(&mut line).unwrap();
            assert_eq!(line, "GET /api/state HTTP/1.0\r\n");
            loop {
                line.clear();
                request.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            let body = json!({
                "repo": "/tmp/my-repo", "name": "Ship the plan",
                "progress": {"done": 1, "total": 2},
                "modules": [{"id": "ui", "title": "Interface", "parent": null,
                             "progress": {"done": 1, "total": 2}}],
                "root": {"id": "root", "title": "Orchestrator", "role": null,
                         "agent": "claude", "status": "working", "has_terminal": true},
                "tasks": [{"id": "t1", "title": "Build", "role": "code", "agent": "codex",
                           "module": "ui", "progress": {"done": 1, "total": 2},
                           "steps": [{"id": "1", "title": "Implement", "status": "done",
                                      "summary": "Added the layout"},
                                     {"id": "2", "title": "Verify", "status": "pending", "summary": null}],
                           "status": "draft", "has_terminal": false}]
            })
            .to_string();
            write!(
                socket,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let state: State = fetch_json(&endpoint, "/api/state").unwrap();
        assert_eq!(
            state
                .workspaces()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            ["root", "t1"]
        );
        assert!(state.root.has_terminal);
        assert_eq!(state.repo_name(), "my-repo");
        assert_eq!(state.name, "Ship the plan");
        assert_eq!(state.modules[0].id, "ui");
        let task = state.workspace("t1").unwrap();
        assert_eq!(task.progress.percentage(), 50.);
        assert!(!task.has_terminal);
        assert_eq!(task.agent.as_deref(), Some("codex"));
        assert_eq!(task.steps[0].summary.as_deref(), Some("Added the layout"));
        server.join().unwrap();
    }

    fn receive<T>(updates: &Receiver<T>) -> T {
        let deadline = crate::test_wait::deadline();
        loop {
            if let Ok(update) = updates.try_recv() {
                return update;
            }
            assert!(Instant::now() < deadline, "timed out waiting for poll");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn reply_json(listener: &Listener, expected_path: &str, status: &str, body: &str) {
        respond(accept_get(listener, expected_path), status, body);
    }

    /// Accepts one GET for `expected_path` and reads its headers, leaving the
    /// response to the caller.
    fn accept_get(listener: &Listener, expected_path: &str) -> UnixStream {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(MOCK_READ)).unwrap();
        let mut request = BufReader::new(&mut socket);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert_eq!(line, format!("GET {expected_path} HTTP/1.0\r\n"));
        loop {
            line.clear();
            assert!(request.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        socket
    }

    fn respond(mut socket: UnixStream, status: &str, body: &str) {
        write!(
            socket,
            "HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }

    #[test]
    fn initial_connection_errors_are_visible_and_failed_polls_back_off_until_success() {
        let mut data: Option<usize> = None;
        let mut error = None;
        PollUpdate {
            result: Err("Treadle's daemon isn't running".into()),
            reconnecting: false,
        }
        .apply(&mut data, &mut error);
        assert_eq!(error.as_deref(), Some("Treadle's daemon isn't running"));
        let mut health = PollHealth::default();
        for seconds in [2, 4, 8, 16, 30, 30] {
            let now = Instant::now();
            health.record(false, now);
            assert_eq!(health.retry_delay(), Duration::from_secs(seconds));
            assert!(
                health.next_poll(now, Duration::from_secs(1)) >= now + Duration::from_secs(seconds)
            );
        }
        let now = Instant::now();
        health.record(true, now);
        assert_eq!(
            health.next_poll(now, Duration::from_secs(1)),
            now + Duration::from_secs(1)
        );
        assert!(
            Endpoint::unix("/tmp/".to_string() + &"x".repeat(104))
                .connect(TIMEOUT)
                .err()
                .unwrap()
                .to_string()
                .contains("103-byte")
        );
    }

    #[test]
    fn polling_preserves_data_and_hides_failures_until_the_third_failure() {
        let mut health = PollHealth::default();
        let mut data = Some(42);
        let mut error = None;
        for attempt in 1..=3 {
            let update =
                poll_request::<usize>(&mut health, || Err("temporary failure".into()), || true);
            assert_eq!(update.reconnecting, attempt == 3);
            update.apply(&mut data, &mut error);
            assert_eq!(data, Some(42));
            assert_eq!(
                error.as_deref(),
                (attempt == 3).then_some("Reconnecting… temporary failure")
            );
        }
        poll_request(&mut health, || Ok(43), || true).apply(&mut data, &mut error);
        assert_eq!(data, Some(43));
        assert!(error.is_none());
        assert!(!health.reconnecting(Instant::now()));
        poll_request::<usize>(&mut health, || Err("one more failure".into()), || true)
            .apply(&mut data, &mut error);
        assert!(error.is_none());
        assert_eq!(data, Some(43));
    }

    #[test]
    fn polling_reconnects_at_six_seconds_even_with_fewer_than_three_failures() {
        let started = Instant::now();
        let mut health = PollHealth::default();
        health.record(false, started);
        assert!(!health.reconnecting(started + Duration::from_millis(5999)));
        assert!(health.reconnecting(started + Duration::from_secs(6)));
        health.record(true, started + Duration::from_secs(7));
        assert!(!health.reconnecting(started + Duration::from_secs(100)));
    }

    #[test]
    fn pending_poll_announces_reconnecting_at_the_deadline_and_success_clears_it() {
        let mut health = PollHealth {
            failures: 1,
            since: Some(Instant::now() - Duration::from_millis(5950)),
        };
        let mut data = Some(42);
        let mut error = None;
        let mut notices = 0;
        let update = poll_request(
            &mut health,
            || {
                thread::sleep(Duration::from_millis(250));
                Ok(43)
            },
            || {
                notices += 1;
                PollUpdate::<usize> {
                    result: Err("Reconnecting…".into()),
                    reconnecting: true,
                }
                .apply(&mut data, &mut error);
                assert_eq!(data, Some(42));
                assert_eq!(error.as_deref(), Some("Reconnecting…"));
                true
            },
        );
        assert_eq!(notices, 1);
        update.apply(&mut data, &mut error);
        assert_eq!(data, Some(43));
        assert!(error.is_none());
    }

    #[test]
    fn state_freshness_expires_without_a_recorded_failure_and_preserves_readable_errors() {
        let health = StatePollHealth::default();
        let start = Instant::now();
        health.record(&Ok::<_, String>(()), start);
        assert_eq!(
            health.notice(start + Duration::from_millis(5999)),
            (false, None)
        );
        assert_eq!(
            health.notice(start + Duration::from_secs(6)),
            (true, Some("Reconnecting…".into()))
        );
        health.record(
            &Err::<(), _>("Connection timed out after 2s".into()),
            start + Duration::from_secs(7),
        );
        assert_eq!(
            health.notice(start + Duration::from_secs(7)),
            (
                true,
                Some("Reconnecting… Connection timed out after 2s".into())
            )
        );
        health.record(&Ok::<_, String>(()), start + Duration::from_secs(8));
        assert_eq!(health.notice(start + Duration::from_secs(8)), (false, None));

        let initial = StatePollHealth::default();
        initial.record(&Err::<(), _>("Daemon isn't running".into()), start);
        assert_eq!(
            initial.notice(start),
            (false, Some("Daemon isn't running".into()))
        );
        for _ in 0..2 {
            initial.record(&Err::<(), _>("Daemon isn't running".into()), start);
        }
        assert!(initial.notice(start).0);
    }

    #[test]
    fn hanging_state_endpoint_reconnects_after_six_seconds_and_recovers() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        listener.set_nonblocking(true).unwrap();
        let recover = Arc::new(AtomicBool::new(false));
        let responding = recover.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let server = thread::spawn(move || {
            let mut held = Vec::new();
            let mut first = true;
            while !stopped.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut socket, _)) if first || responding.load(Ordering::Acquire) => {
                        first = false;
                        let body = json!({
                            "repo":"/fixture", "name":"Fixture", "modules":[], "tasks":[],
                            "root":{"id":"root","title":"Default","status":"draft","has_terminal":false}
                        }).to_string();
                        let _ = write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                    }
                    Ok((socket, _)) => held.push(socket),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            }
        });
        let (updates, health) = poll_state(endpoint);
        let loaded = crate::test_wait::deadline();
        while !health.0.lock().unwrap().loaded {
            assert!(Instant::now() < loaded, "initial state did not load");
            thread::sleep(Duration::from_millis(10));
        }
        let last_success = health.0.lock().unwrap().last_success;
        // Only the 6 s lower bound is behaviour; a busy machine delays the
        // observation, so the upper bound is the shared test LIMIT.
        while !health.notice(Instant::now()).0 {
            assert!(
                last_success.elapsed() < crate::test_wait::LIMIT,
                "hanging endpoint stayed Connected"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert!(last_success.elapsed() >= Duration::from_secs(6));
        assert!(
            health
                .notice(Instant::now())
                .1
                .unwrap()
                .starts_with("Reconnecting…")
        );
        recover.store(true, Ordering::Release);
        let deadline = crate::test_wait::deadline();
        while health.notice(Instant::now()).0 {
            assert!(
                Instant::now() < deadline,
                "next successful state did not clear notice"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(health.notice(Instant::now()), (false, None));
        drop(updates);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn one_shot_reads_writes_and_explicit_timeouts_report_readable_errors_immediately() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        drop(listener);
        for (method, path) in [
            ("GET", "/api/state"),
            ("GET", "/api/config"),
            ("POST", "/api/tasks/t1/kill"),
        ] {
            let error =
                request_json::<serde_json::Value>(&endpoint, method, path, None).unwrap_err();
            assert!(error.contains("Treadle's daemon isn't running"));
            assert!(!error.contains("os error"));
        }
        let error = request_json_with_timeout::<serde_json::Value>(
            &endpoint,
            "GET",
            "/api/profiles",
            None,
            TIMEOUT,
        )
        .unwrap_err();
        assert_eq!(error, "Treadle's daemon isn't running");
        assert_eq!(
            readable_error(
                &WsError::Io(io::Error::from(io::ErrorKind::WouldBlock)),
                TIMEOUT
            ),
            "Treadle's daemon took more than 2s to answer; retrying"
        );
    }

    #[test]
    fn diff_and_report_allow_a_three_second_daemon_response() {
        for kind in ["diff", "report"] {
            let listener = Listener::bind().unwrap();
            let endpoint = Endpoint::unix(listener.path());
            let path = format!("/api/tasks/t1/{kind}");
            let expected = path.clone();
            let server = thread::spawn(move || {
                thread::sleep(Duration::from_secs(3));
                reply_json(&listener, &expected, "200 OK", r#"{"ok":true}"#);
            });
            let response: serde_json::Value = fetch_json(&endpoint, &path).unwrap();
            assert_eq!(response["ok"], true);
            server.join().unwrap();
        }
        assert_eq!(request_timeout("GET", "/api/state"), Duration::from_secs(2));
    }

    #[test]
    fn stalled_diff_keeps_last_success_and_has_readable_timeout() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (release, wait) = mpsc::channel();
        let server = thread::spawn(move || {
            reply_json(
                &listener,
                "/api/tasks/t1/diff",
                "200 OK",
                r#"{"stat":{"files":1,"insertions":7,"deletions":2},"files":[]}"#,
            );
            let (mut socket, _) = listener.accept().unwrap();
            let mut headers = BufReader::new(&mut socket);
            loop {
                let mut line = String::new();
                headers.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            wait.recv_timeout(Duration::from_secs(20)).unwrap();
        });
        let mut diff = None;
        let mut error = None;
        for _ in 0..2 {
            let result = fetch_json(&endpoint, "/api/tasks/t1/diff");
            if let Err(message) = &result {
                assert_eq!(
                    message,
                    "/api/tasks/t1/diff: Treadle's daemon took more than 15s to answer; retrying"
                );
            }
            DiffUpdate {
                id: "t1".into(),
                result,
                reconnecting: true,
            }
            .apply(&mut diff, &mut error);
        }
        release.send(()).unwrap();
        server.join().unwrap();
        assert_eq!(diff.unwrap().stat.insertions, 7);
        assert_eq!(
            error.as_deref(),
            Some(
                "Reconnecting… /api/tasks/t1/diff: Treadle's daemon took more than 15s to answer; retrying"
            )
        );
    }

    #[test]
    fn io_errors_are_readable_without_os_error_suffixes() {
        for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut] {
            assert_eq!(
                readable_error(&io::Error::from(kind), TIMEOUT),
                "Treadle's daemon took more than 2s to answer; retrying"
            );
        }
        assert_eq!(
            readable_error(&io::Error::from(io::ErrorKind::ConnectionRefused), TIMEOUT),
            "Treadle's daemon isn't running"
        );
        assert_eq!(
            readable_error(&io::Error::from_raw_os_error(13), TIMEOUT),
            "Permission denied"
        );
    }

    #[test]
    fn failed_diff_poll_retries_and_recovers_without_selection() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            let started = Instant::now();
            reply_json(
                &listener,
                "/api/tasks/t1/diff",
                "500 Internal Server Error",
                r#"{"error":"busy"}"#,
            );
            reply_json(
                &listener,
                "/api/tasks/t1/diff",
                "200 OK",
                r#"{"stat":{"files":1,"insertions":7,"deletions":2},"files":[]}"#,
            );
            assert!(started.elapsed() >= Duration::from_secs(2));
        });
        let (selection, updates) = poll_diff(endpoint);
        selection.send("t1".into()).unwrap();
        assert!(receive(&updates).result.is_err());
        for _ in 0..50 {
            selection.send("t1".into()).unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(receive(&updates).result.unwrap().stat.insertions, 7);
        drop(selection);
        server.join().unwrap();
    }

    #[test]
    fn conditional_diff_polls_recover_on_304_and_never_reuse_another_tasks_etag() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            for (path, tag, status, body) in [
                (
                    "root",
                    None,
                    "200 OK",
                    r#"{"stat":{"files":1,"insertions":7,"deletions":2},"files":[]}"#,
                ),
                (
                    "root",
                    Some("\"root\""),
                    "500 Internal Server Error",
                    r#"{"error":"busy"}"#,
                ),
                ("root", Some("\"root\""), "304 Not Modified", ""),
                (
                    "t1",
                    None,
                    "200 OK",
                    r#"{"stat":{"files":0,"insertions":0,"deletions":0},"files":[]}"#,
                ),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(DIFF_TIMEOUT)).unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, format!("GET /api/tasks/{path}/diff HTTP/1.0\r\n"));
                let mut actual_tag = None;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("If-None-Match: ") {
                        actual_tag = Some(value.trim().to_owned());
                    }
                }
                assert_eq!(actual_tag.as_deref(), tag);
                write!(
                    socket,
                    "HTTP/1.0 {status}\r\neTAG: \"{path}\"\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let (selection, updates) = poll_diff(endpoint);
        selection.send("root".into()).unwrap();
        let mut diff = None;
        let mut error = None;
        receive(&updates).apply(&mut diff, &mut error);
        receive(&updates).apply(&mut diff, &mut error);
        assert!(error.is_none(), "a single failed poll stays quiet");
        assert_eq!(diff.as_ref().unwrap().stat.insertions, 7);
        receive(&updates).apply(&mut diff, &mut error);
        assert!(error.is_none());
        assert_eq!(diff.unwrap().stat.insertions, 7);
        selection.send("t1".into()).unwrap();
        assert_eq!(receive(&updates).id, "t1");
        drop(selection);
        server.join().unwrap();
    }

    #[test]
    fn diff_poll_compares_every_ten_seconds_and_serves_a_new_selection_before_the_next_poll() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (polling, second_poll) = mpsc::channel();
        let (switched, switch) = mpsc::channel();
        let server = thread::spawn(move || {
            let body = json!({"stat": {"files": 1, "insertions": 7, "deletions": 2},
                "files": [{"path": "src/main.rs", "insertions": 7, "deletions": 2, "untracked": false}],
                "patch": "large patch ignored by the UI"}).to_string();
            let socket = accept_get(&listener, "/api/tasks/root/diff");
            let first = Instant::now();
            respond(socket, "200 OK", &body);
            let held = accept_get(&listener, "/api/tasks/root/diff");
            assert!(first.elapsed() >= Duration::from_millis(9900));
            // Hold the second poll until the new selection is queued and the
            // next periodic poll is overdue, so both are due when it returns.
            polling.send(()).unwrap();
            switch.recv_timeout(crate::test_wait::LIMIT).unwrap();
            thread::sleep(Duration::from_secs(10));
            respond(held, "200 OK", &body);
            // The next request is the selection's, not root's overdue poll.
            reply_json(&listener, "/api/tasks/t1/diff", "200 OK", &body);
        });
        let (selection, updates) = poll_diff(endpoint);
        selection.send("root".into()).unwrap();
        let first = receive(&updates);
        assert_eq!(first.id, "root");
        let diff = first.result.unwrap();
        assert_eq!(
            (diff.stat.files, diff.stat.insertions, diff.stat.deletions),
            (1, 7, 2)
        );
        assert_eq!(diff.files[0].path, "src/main.rs");
        second_poll.recv_timeout(crate::test_wait::LIMIT).unwrap();
        selection.send("t1".into()).unwrap();
        switched.send(()).unwrap();
        assert_eq!(receive(&updates).id, "root");
        assert_eq!(receive(&updates).id, "t1");
        drop(selection);
        server.join().unwrap();
    }

    #[test]
    fn diff_poll_ignores_an_empty_selection() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (checked, check) = mpsc::channel();
        let server = thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            listener.set_nonblocking(true).unwrap();
            let polled = listener.accept().map(|_| ()).map_err(|error| error.kind());
            listener.set_nonblocking(false).unwrap();
            checked.send(polled).unwrap();
            reply_json(
                &listener,
                "/api/tasks/t1/diff",
                "200 OK",
                r#"{"stat":{"files":0,"insertions":0,"deletions":0},"files":[]}"#,
            );
        });
        let (selection, updates) = poll_diff(endpoint);
        selection.send(String::new()).unwrap();
        assert_eq!(
            check.recv_timeout(crate::test_wait::LIMIT).unwrap(),
            Err(io::ErrorKind::WouldBlock),
            "an empty selection is never polled"
        );
        selection.send("t1".into()).unwrap();
        assert_eq!(receive(&updates).id, "t1");
        drop(selection);
        server.join().unwrap();
    }

    #[test]
    fn diff_poll_stops_after_settled_results_until_requested() {
        for (status, extra) in [
            ("200 OK", r#", "read_only": true"#),
            ("200 OK", r#", "unavailable": true"#),
        ] {
            let listener = Listener::bind().unwrap();
            let endpoint = Endpoint::unix(listener.path());
            let (checked, check) = mpsc::channel();
            let server = thread::spawn(move || {
                let body = format!(
                    r#"{{"stat": {{"files": 0, "insertions": 0, "deletions": 0}}, "files": []{extra}}}"#
                );
                reply_json(&listener, "/api/tasks/t1/diff", status, &body);
                thread::sleep(Duration::from_millis(2200));
                listener.set_nonblocking(true).unwrap();
                assert_eq!(
                    listener.accept().unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
                listener.set_nonblocking(false).unwrap();
                checked.send(()).unwrap();
                reply_json(
                    &listener,
                    "/api/tasks/root/diff",
                    "200 OK",
                    r#"{"stat":{"files":0,"insertions":0,"deletions":0},"files":[]}"#,
                );
            });
            let (selection, updates) = poll_diff(endpoint);
            selection.send("t1".into()).unwrap();
            let update = receive(&updates);
            assert_eq!(update.id, "t1");
            assert_eq!(update.result.is_err(), status.starts_with("500"));
            check.recv_timeout(crate::test_wait::LIMIT).unwrap();
            selection.send("root".into()).unwrap();
            assert!(receive(&updates).result.is_ok());
            drop(selection);
            server.join().unwrap();
        }
    }

    #[test]
    fn diff_errors_keep_the_daemons_explanation() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            reply_json(
                &listener,
                "/api/tasks/root/diff",
                "500 Internal Server Error",
                r#"{"error":"worktree no longer exists"}"#,
            )
        });
        let error = fetch_json::<Diff>(&endpoint, "/api/tasks/root/diff").unwrap_err();
        assert!(error.contains("500 Internal Server Error"));
        assert!(error.contains("worktree no longer exists"));
        server.join().unwrap();
    }

    #[test]
    fn task_ids_are_encoded_as_single_path_segments() {
        assert_eq!(path_segment("root"), "root");
        assert_eq!(path_segment("t1/a ?#"), "t1%2Fa%20%3F%23");
    }

    #[test]
    fn painted_pane_resizes_win_over_late_engine_events_and_return_to_the_old_size() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (ack, phases) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            let expect_size = |socket: &mut tungstenite::WebSocket<UnixStream>, cols, rows| {
                let Message::Text(text) = socket.read().unwrap() else {
                    panic!("expected resize")
                };
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&text).unwrap(),
                    json!({"type": "resize", "cols": cols, "rows": rows})
                );
            };
            expect_size(&mut socket, 100, 30);
            socket.send(Message::Binary(Vec::new().into())).unwrap();
            ack.send(()).unwrap();
            socket
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(120)))
                .unwrap();
            assert!(
                matches!(socket.read(), Err(WsError::Io(error)) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
            );
            socket.get_mut().set_read_timeout(Some(MOCK_READ)).unwrap();
            ack.send(()).unwrap();
            for (cols, rows) in [(131, 40), (100, 30)] {
                expect_size(&mut socket, cols, rows);
                ack.send(()).unwrap();
            }
            assert!(matches!(socket.read().unwrap(), Message::Close(_)));
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink, StartOptions::default())
            .unwrap();
        let resize = connect_terminal(endpoint, "root".into(), peer);
        resize
            .send(Viewport::new(100, 30, 16, 32).unwrap())
            .unwrap();
        handle.resize(Viewport::new(100, 30, 16, 32).unwrap());
        phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        handle.resize(Viewport::new(81, 25, 8, 16).unwrap());
        phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        for (cols, rows) in [(131, 40), (100, 30)] {
            resize
                .send(Viewport::new(cols, rows, 16, 32).unwrap())
                .unwrap();
            phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        }
        handle.close();
        server.join().unwrap();
    }

    fn exercise_terminal(server_closes: bool, shell: bool) {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept_hdr(
                socket,
                |request: &tungstenite::handshake::server::Request,
                 response: tungstenite::handshake::server::Response| {
                    assert_eq!(
                        request.uri().path(),
                        if shell {
                            "/api/shells/root.1/term"
                        } else {
                            "/api/tasks/root/term"
                        }
                    );
                    Ok(response)
                },
            )
            .unwrap();
            let read_json = |socket: &mut tungstenite::WebSocket<UnixStream>| {
                let Message::Text(text) = socket.read().unwrap() else {
                    panic!("expected JSON")
                };
                serde_json::from_str::<serde_json::Value>(&text).unwrap()
            };
            assert_eq!(
                read_json(&mut socket),
                json!({"type": "resize", "cols": 100, "rows": 30})
            );
            socket
                .send(Message::Binary(
                    b"replay$ \x1b[c\x1b[6n\x1b[?u".to_vec().into(),
                ))
                .unwrap();
            // Neither pre-replay input, replay query replies, nor input during the
            // settling period may reach the PTY. The first input must be live.
            assert_eq!(
                read_json(&mut socket),
                json!({"type": "input", "data": "a"})
            );
            socket
                .send(Message::Binary(b"\x1b[6n".to_vec().into()))
                .unwrap();
            let reply = read_json(&mut socket);
            assert_eq!(reply["type"], "input");
            let data = reply["data"].as_str().unwrap();
            assert!(data.starts_with("\x1b[") && data.ends_with('R'), "{data:?}");
            thread::sleep(Duration::from_millis(60));
            socket
                .send(Message::Binary(b"DONE".to_vec().into()))
                .unwrap();
            if server_closes {
                socket.close(None).unwrap();
            } else {
                assert!(matches!(socket.read().unwrap(), Message::Close(_)));
            }
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default())
            .unwrap();
        handle
            .input(TerminalInput::Key(KeyInput::new("b").with_text("before")))
            .unwrap();
        handle.resize(Viewport::new(100, 30, 8, 16).unwrap());
        let resize = if shell {
            connect_shell(endpoint, "root.1".into(), peer)
        } else {
            connect_terminal(endpoint, "root".into(), peer)
        };
        resize.send(Viewport::new(100, 30, 8, 16).unwrap()).unwrap();
        let deadline = crate::test_wait::deadline();
        let mut replay_seen = None;
        let mut sent_live_input = false;
        loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for terminal output/exit"
            );
            if let Some(snapshot) = sink.take() {
                handle.request_frame();
                let text = snapshot.frame.text();
                if text.contains("replay$") && replay_seen.is_none() {
                    replay_seen = Some(Instant::now());
                    handle
                        .input(TerminalInput::Key(KeyInput::new("d").with_text("during")))
                        .unwrap();
                }
                if text.contains("replay$ DONE")
                    && (!server_closes || matches!(snapshot.status, TerminalStatus::Exited(_)))
                {
                    break;
                }
            }
            if replay_seen.is_some_and(|at| at.elapsed() >= Duration::from_millis(350))
                && !sent_live_input
            {
                handle
                    .input(TerminalInput::Key(KeyInput::new("a").with_text("a")))
                    .unwrap();
                sent_live_input = true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        handle.close();
        server.join().unwrap();
    }

    #[test]
    fn websocket_bridges_replay_input_resize_and_remote_exit() {
        exercise_terminal(true, false);
    }

    #[test]
    fn closing_terminal_closes_websocket() {
        exercise_terminal(false, false);
    }

    #[test]
    fn extra_shell_uses_its_websocket_route_and_the_same_guarded_stream_bridge() {
        exercise_terminal(true, true);
    }

    #[test]
    fn replay_waits_for_the_committed_engine_viewport_and_preserves_byte_order() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (ack, phases) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            socket.send(Message::Binary(vec![b'X'; 50].into())).unwrap();
            let mut second = vec![b'X'; 49];
            second.extend_from_slice(b"\x1b[6");
            socket.send(Message::Binary(second.into())).unwrap();
            ack.send(()).unwrap();
            let Message::Text(resize) = socket.read().unwrap() else {
                panic!("expected pane resize")
            };
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&resize).unwrap(),
                json!({"type": "resize", "cols": 99, "rows": 24})
            );
            // These bytes arrive after the pane commits, before the engine has
            // applied its resize, and finish an escape sequence from frame 2.
            socket
                .send(Message::Binary(b"n\r\nAFTER".to_vec().into()))
                .unwrap();
            ack.send(()).unwrap();
            let Message::Text(input) = socket.read().unwrap() else {
                panic!("expected live input")
            };
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&input).unwrap(),
                json!({"type": "input", "data": "a"})
            );
            socket.close(None).unwrap();
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default())
            .unwrap();
        let resize = connect_terminal(endpoint, "root".into(), peer);
        phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        // Waiting longer than the replay guard proves its clock starts on feed,
        // not when the replay arrives over the socket.
        thread::sleep(Duration::from_millis(350));
        if let Some(snapshot) = sink.take() {
            assert!(snapshot.frame.text().trim().is_empty());
        }
        let viewport = Viewport::new(99, 24, 8, 16).unwrap();
        resize.send(viewport).unwrap();
        phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        let until = Instant::now() + Duration::from_millis(80);
        while Instant::now() < until {
            if let Some(snapshot) = sink.take() {
                assert!(
                    snapshot.frame.text().trim().is_empty(),
                    "output parsed before engine resize"
                );
            }
            handle.request_frame();
            thread::sleep(Duration::from_millis(5));
        }
        handle.resize(viewport);
        let deadline = crate::test_wait::deadline();
        let mut first_output = None;
        let mut sent_input = false;
        loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for sized replay"
            );
            if let Some(snapshot) = sink.take() {
                let text = snapshot.frame.text();
                if text.contains("AFTER") {
                    let mut lines = text.lines();
                    assert_eq!(lines.next(), Some("X".repeat(99).as_str()));
                    assert_eq!(lines.next(), Some("AFTER"));
                    assert_eq!(snapshot.frame.viewport.columns(), 99);
                    if first_output.is_none() {
                        first_output = Some(Instant::now());
                        handle
                            .input(TerminalInput::Key(KeyInput::new("d").with_text("during")))
                            .unwrap();
                    }
                    if matches!(snapshot.status, TerminalStatus::Exited(_)) {
                        break;
                    }
                }
            }
            if first_output.is_some_and(|at| at.elapsed() >= Duration::from_millis(350))
                && !sent_input
            {
                handle
                    .input(TerminalInput::Key(KeyInput::new("a").with_text("a")))
                    .unwrap();
                sent_input = true;
            }
            handle.request_frame();
            thread::sleep(Duration::from_millis(5));
        }
        handle.close();
        server.join().unwrap();
    }

    #[test]
    fn output_from_a_process_that_closes_before_measurement_is_not_lost() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (ack, closed) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            socket.send(Message::Binary(vec![b'Y'; 99].into())).unwrap();
            socket.close(None).unwrap();
            ack.send(()).unwrap();
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default())
            .unwrap();
        let resize = connect_terminal(endpoint, "root".into(), peer);
        closed.recv_timeout(crate::test_wait::LIMIT).unwrap();
        thread::sleep(Duration::from_millis(80));
        if let Some(snapshot) = sink.take() {
            assert!(snapshot.frame.text().trim().is_empty());
        }
        let viewport = Viewport::new(99, 24, 8, 16).unwrap();
        resize.send(viewport).unwrap();
        handle.resize(viewport);
        let deadline = crate::test_wait::deadline();
        loop {
            assert!(
                Instant::now() < deadline,
                "buffered output was not delivered after close"
            );
            if let Some(snapshot) = sink.take()
                && matches!(snapshot.status, TerminalStatus::Exited(_))
            {
                assert_eq!(
                    snapshot.frame.text().lines().next(),
                    Some("Y".repeat(99).as_str())
                );
                break;
            }
            handle.request_frame();
            thread::sleep(Duration::from_millis(5));
        }
        handle.close();
        server.join().unwrap();
    }

    fn task_json() -> serde_json::Value {
        json!({"id":"t1", "title":"Build", "role":null, "agent":"shell", "status":"idle",
            "has_terminal":true, "worktree":"/repo/t1", "branch":"treadle/t1", "exit_code":null})
    }

    fn serve_mutation(
        listener: &Listener,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
        status: &str,
        response: serde_json::Value,
    ) {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(MOCK_READ)).unwrap();
        let mut request = BufReader::new(&mut socket);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert_eq!(line, format!("{method} {path} HTTP/1.0\r\n"));
        let mut length = 0;
        loop {
            line.clear();
            assert!(request.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse::<usize>().unwrap();
            }
        }
        let mut bytes = vec![0; length];
        request.read_exact(&mut bytes).unwrap();
        match body {
            Some(body) => assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                body
            ),
            None => assert!(bytes.is_empty()),
        }
        let response = response.to_string();
        write!(
            socket,
            "HTTP/1.0 {status}\r\nContent-Length: {}\r\n\r\n{response}",
            response.len()
        )
        .unwrap();
    }

    #[test]
    fn folder_copy_back_returns_conflicts_and_sends_per_file_choices() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(json!({"settled":true,"copy_back":true,"resolutions":{}})),
                "409 Conflict",
                json!({"error":"Main changed", "code":"folder_copy_conflicts", "conflicts":[{"path":"idea.txt","reason":"Main folder changed"}]}),
            );
            let mut task = task_json();
            task["settled"] = json!(true);
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(
                    json!({"settled":true,"copy_back":true,"resolutions":{"idea.txt":"keep_main"}}),
                ),
                "200 OK",
                task,
            );
        });
        let conflicts =
            settle_folder_workspace(&endpoint, "t1", true, &Default::default()).unwrap();
        assert_eq!(conflicts[0].path, "idea.txt");
        assert_eq!(conflicts[0].reason, "Main folder changed");
        let choices = std::collections::BTreeMap::from([("idea.txt".into(), "keep_main".into())]);
        assert!(
            settle_folder_workspace(&endpoint, "t1", true, &choices)
                .unwrap()
                .is_empty()
        );
        server.join().unwrap();
    }

    #[test]
    fn mutations_use_the_exact_workspace_shell_and_task_contract() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/workspaces",
                Some(json!({"name":"Build 日本語 $`", "branch":"settings-zed", "agent":"codex"})),
                "201 Created",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/shells",
                Some(json!({})),
                "200 OK",
                json!({"id":"t1.2", "task":"t1", "title":"Shell 2", "cwd":"/repo/t1"}),
            );
            serve_mutation(
                &listener,
                "DELETE",
                "/api/shells/t1.2",
                None,
                "200 OK",
                json!({}),
            );
            let mut settled = task_json();
            settled["settled"] = json!(true);
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(json!({"settled":true})),
                "200 OK",
                settled,
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/root/kill",
                Some(json!({})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/dispatch",
                Some(json!({})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/dispatch",
                Some(json!({"skip_setup":true})),
                "200 OK",
                task_json(),
            );
        });
        let command = |mutation| receive(&mutate(endpoint.clone(), mutation)).unwrap();
        assert!(
            matches!(command(Mutation::Workspace { name:"Build 日本語 $`".into(), branch:Some("settings-zed".into()), agent:Some("codex".into()), profile:None }), MutationResult::Workspace(task) if task.id == "t1")
        );
        assert!(
            matches!(command(Mutation::NewShell { task:"t1".into() }), MutationResult::Shell(shell) if shell.id == "t1.2" && shell.task == "t1" && shell.cwd == "/repo/t1")
        );
        assert!(matches!(
            command(Mutation::DeleteShell { id: "t1.2".into() }),
            MutationResult::Deleted
        ));
        assert!(
            matches!(command(Mutation::Settle { task:"t1".into(), settled:true, force:false }), MutationResult::Task(task) if task.settled)
        );
        assert!(matches!(
            command(Mutation::Stop {
                task: "root".into()
            }),
            MutationResult::Task(_)
        ));
        assert!(matches!(
            command(Mutation::Dispatch { task: "t1".into() }),
            MutationResult::Task(_)
        ));
        assert!(matches!(
            command(Mutation::StartAnyway { task: "t1".into() }),
            MutationResult::Task(_)
        ));
        server.join().unwrap();
    }

    #[test]
    fn task_spec_read_and_approval_use_the_contract_and_preserve_errors() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "GET",
                "/api/tasks/t1/spec",
                None,
                "200 OK",
                json!({"id":"proposal", "title":"Proposal", "status":"draft", "path":".treadle/tasks/proposal.md", "body":"# Request"}),
            );
            let mut task = task_json();
            task["spec_file"] = json!(".treadle/tasks/proposal.md");
            task["status"] = json!("starting");
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/spec/approve",
                None,
                "200 OK",
                task,
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/spec/approve",
                None,
                "409 Conflict",
                json!({"error":"Dispatch rejected"}),
            );
        });
        let spec = task_spec(&endpoint, "t1").unwrap();
        assert_eq!(spec.title, "Proposal");
        assert_eq!(spec.status.as_deref(), Some("draft"));
        assert_eq!(spec.body, "# Request");
        let task = approve_task_spec(&endpoint, "t1").unwrap();
        assert_eq!(
            task.spec_file.as_deref(),
            Some(".treadle/tasks/proposal.md")
        );
        assert_eq!(task.status, "starting");
        assert!(
            approve_task_spec(&endpoint, "t1")
                .unwrap_err()
                .contains("Dispatch rejected")
        );
        server.join().unwrap();
    }

    #[test]
    fn request_and_plan_mutations_use_the_contract() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/workspaces",
                Some(
                    json!({"name":"Fix login","branch":null,"prompt":"Fix login tests","profile":"codex","approve_plan":true}),
                ),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/plan/approve",
                Some(json!({})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/plan/send-back",
                Some(json!({"note":"Keep assertions","revision":"reviewed"})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/plan/approve",
                Some(
                    json!({"revision":"reviewed","profile":"codex","leads":[{"peer":"t2","files":["app.rs"],"lead":"t2"}]}),
                ),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/plan/approve",
                Some(json!({"revision":"reviewed"})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "PATCH",
                "/api/tasks/t1/steps/2",
                Some(json!({"title":"Verify"})),
                "200 OK",
                json!({}),
            );
            serve_mutation(
                &listener,
                "DELETE",
                "/api/tasks/t1/steps/2",
                None,
                "200 OK",
                json!({}),
            );
        });
        for mutation in [
            Mutation::RequestWorkspace {
                name: "Fix login".into(),
                branch: None,
                prompt: "Fix login tests".into(),
                profile: Some("codex".into()),
                agent: None,
                approve_plan: true,
            },
            Mutation::PlanApprove {
                task: "t1".into(),
                revision: None,
            },
            Mutation::PlanSendBack {
                task: "t1".into(),
                note: "Keep assertions".into(),
                revision: Some("reviewed".into()),
            },
            Mutation::PlanApproveOptions {
                task: "t1".into(),
                profile: Some("codex".into()),
                leads: vec![PlanLead {
                    peer: "t2".into(),
                    files: vec!["app.rs".into()],
                    lead: "t2".into(),
                }],
                revision: Some("reviewed".into()),
            },
            Mutation::PlanApprove {
                task: "t1".into(),
                revision: Some("reviewed".into()),
            },
            Mutation::RenameStep {
                task: "t1".into(),
                step: "2".into(),
                title: "Verify".into(),
            },
            Mutation::RemoveStep {
                task: "t1".into(),
                step: "2".into(),
            },
        ] {
            receive(&mutate(endpoint.clone(), mutation)).unwrap();
        }
        server.join().unwrap();
    }

    #[test]
    fn tab_rename_and_safe_agent_close_use_their_dedicated_routes() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "PATCH",
                "/api/shells/t1.2",
                Some(json!({"title":"Build logs"})),
                "200 OK",
                json!({"id":"t1.2","task":"t1","title":"Build logs","cwd":"/repo/t1"}),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/close-inactive",
                Some(json!({})),
                "409 Conflict",
                json!({"error":"agent is active; skipped"}),
            );
        });
        assert!(
            matches!(receive(&mutate(endpoint.clone(), Mutation::RenameShell {id:"t1.2".into(), title:"Build logs".into()})).unwrap(), MutationResult::Shell(shell) if shell.title == "Build logs")
        );
        assert!(
            receive(&mutate(
                endpoint,
                Mutation::CloseInactiveAgent { task: "t1".into() }
            ))
            .err()
            .unwrap()
            .contains("agent is active; skipped")
        );
        server.join().unwrap();
    }

    #[test]
    fn missing_tasks_default_to_no_shells_and_not_settled() {
        let task: TaskInfo = serde_json::from_value(task_json()).unwrap();
        assert!(task.shells.is_empty());
        assert!(!task.settled);
        assert!(!task.manual);
        assert_eq!(task.approval, "ask");
        assert!(task.profile.is_none());
        assert!(task.review.is_none());
        assert!(task.review_of.is_none());
        assert!(task.session.is_none());
        assert!(!task.compacting);
        assert!(task.agent_running());
        let mut current = task_json();
        current["manual"] = json!(true);
        current["settled"] = json!(true);
        let task: TaskInfo = serde_json::from_value(current).unwrap();
        assert!(task.manual);
        assert!(!task.agent_running());
        assert!(task.is_settled());
    }

    #[test]
    fn attention_fields_accept_old_daemons_and_preserve_seen_identity_metadata() {
        let legacy: TaskInfo = serde_json::from_value(task_json()).unwrap();
        assert!(!legacy.unseen);
        assert!(legacy.need_id.is_none() && legacy.need_since.is_none());
        assert!(legacy.attention_id.is_none() && legacy.attention_since.is_none());
        let mut wire = task_json();
        wire["need_id"] = json!("question-1");
        wire["need_since"] = json!(1793520000000u64);
        wire["attention_id"] = json!("need:question-1");
        wire["attention_since"] = wire["need_since"].clone();
        wire["unseen"] = json!(true);
        let unseen: TaskInfo = serde_json::from_value(wire.clone()).unwrap();
        assert!(unseen.unseen);
        assert_eq!(unseen.need_id.as_deref(), Some("question-1"));
        assert_eq!(unseen.need_since, Some(1793520000000));
        wire["unseen"] = json!(false);
        let seen: TaskInfo = serde_json::from_value(wire).unwrap();
        assert!(!seen.unseen);
        assert_eq!(seen.attention_id, unseen.attention_id);
        assert_eq!(seen.attention_since, unseen.need_since);
    }

    #[test]
    fn dirty_settle_is_a_confirmation_and_only_explicit_force_retries_it() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(json!({"settled":true})),
                "409 Conflict",
                json!({"error":"uncommitted code", "code":"uncommitted_changes", "uncommitted":3}),
            );
            let mut settled = task_json();
            settled["settled"] = json!(true);
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(json!({"settled":true,"force":true})),
                "200 OK",
                settled,
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(json!({"settled":false})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/settle",
                Some(json!({"settled":true})),
                "409 Conflict",
                json!({"error":"another conflict"}),
            );
        });
        let command = |settled, force| {
            receive(&mutate(
                endpoint.clone(),
                Mutation::Settle {
                    task: "t1".into(),
                    settled,
                    force,
                },
            ))
        };
        assert!(
            matches!(command(true,false).unwrap(), MutationResult::Uncommitted {task,count:3} if task=="t1")
        );
        assert!(matches!(command(true,true).unwrap(), MutationResult::Task(task) if task.settled));
        assert!(
            matches!(command(false,false).unwrap(), MutationResult::Task(task) if !task.settled)
        );
        assert!(matches!(command(true,false), Err(error) if error.contains("another conflict")));
        server.join().unwrap();
    }

    #[test]
    fn coded_requests_preserve_local_and_remote_v1_codes_without_parsing_messages() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            for body in [
                json!({"error":"The preview expired","code":"not_found"}),
                json!({"error":{"code":"pairing_expired","message":"Scan another QR"}}),
                json!({"error":"not_found is only part of this sentence"}),
            ] {
                serve_mutation(
                    &listener,
                    "GET",
                    "/api/example",
                    None,
                    "404 Not Found",
                    body,
                );
            }
        });
        for (code, message) in [
            (Some("not_found"), "The preview expired"),
            (Some("pairing_expired"), "Scan another QR"),
            (None, "not_found is only part of this sentence"),
        ] {
            let error =
                request_json_coded::<serde_json::Value>(&endpoint, "GET", "/api/example", None)
                    .unwrap_err();
            assert_eq!(error.code.as_deref(), code);
            assert!(error.to_string().contains(message));
        }
        server.join().unwrap();
    }

    #[test]
    fn review_and_input_requests_keep_the_daemons_errors_for_inline_display() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            for (status, error) in [
                ("409 Conflict", "review is already running"),
                ("400 Bad Request", "no review profile is configured"),
            ] {
                serve_mutation(
                    &listener,
                    "POST",
                    "/api/tasks/t1/review",
                    Some(json!({})),
                    status,
                    json!({"error":error}),
                );
            }
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/input",
                Some(json!({"text":"paste 日本語\n\r"})),
                "200 OK",
                json!({}),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/input",
                Some(json!({"text":"x"})),
                "409 Conflict",
                json!({"error":"task is settled; unsettle it before sending input"}),
            );
        });
        for message in [
            "review is already running",
            "no review profile is configured",
        ] {
            let result = receive(&mutate(
                endpoint.clone(),
                Mutation::Review { task: "t1".into() },
            ));
            assert!(matches!(result,Err(error) if error.contains(message)));
        }
        assert!(
            receive(&input(
                endpoint.clone(),
                "t1".into(),
                "paste 日本語\n\r".into()
            ))
            .is_ok()
        );
        assert!(
            matches!(receive(&input(endpoint,"t1".into(),"x".into())), Err(error) if error.contains("unsettle"))
        );
        server.join().unwrap();
    }

    #[test]
    fn profiles_hibernate_and_wake_follow_the_contract() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "GET",
                "/api/profiles",
                None,
                "200 OK",
                json!([
                    {"name":"smith:visual", "source":"smith", "agent":"smith", "approval":"auto", "about":"Visual work"}
                ]),
            );
            let mut task = task_json();
            task["profile"] = json!("smith:visual");
            task["session"] = json!({"agent":"smith", "id":"session-1"});
            task["approval"] = json!("auto");
            serve_mutation(
                &listener,
                "POST",
                "/api/workspaces",
                Some(json!({"name":"Visual work", "profile":"smith:visual"})),
                "201 Created",
                task.clone(),
            );
            task["status"] = json!("hibernated");
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/hibernate",
                Some(json!({})),
                "200 OK",
                task.clone(),
            );
            task["status"] = json!("starting");
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/wake",
                Some(json!({})),
                "200 OK",
                task,
            );
        });
        let profiles: Vec<serde_json::Value> =
            request_json(&endpoint, "GET", "/api/profiles", None).unwrap();
        assert_eq!(profiles[0]["name"], "smith:visual");
        let result = receive(&mutate(
            endpoint.clone(),
            Mutation::Workspace {
                name: "Visual work".into(),
                branch: None,
                agent: None,
                profile: Some(profiles[0]["name"].as_str().unwrap().into()),
            },
        ))
        .unwrap();
        let MutationResult::Workspace(task) = result else {
            panic!("expected task")
        };
        assert_eq!(task.profile.as_deref(), Some("smith:visual"));
        assert_eq!(task.session.as_ref().unwrap().id, "session-1");
        assert!(
            matches!(receive(&mutate(endpoint.clone(), Mutation::Hibernate {task: "t1".into()})).unwrap(), MutationResult::Task(task) if task.status == "hibernated")
        );
        assert!(
            matches!(receive(&mutate(endpoint, Mutation::Wake {task: "t1".into()})).unwrap(), MutationResult::Task(task) if task.status == "starting")
        );
        server.join().unwrap();
    }

    #[test]
    fn task_review_toggle_returns_the_effective_policy_and_phase() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            let mut task = task_json();
            task["review_enabled"] = json!(false);
            task["phase"] = json!("done");
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/review",
                Some(json!({"enabled":false})),
                "200 OK",
                task,
            );
        });
        let result = receive(&mutate(
            endpoint,
            Mutation::SetReview {
                task: "t1".into(),
                enabled: false,
            },
        ))
        .unwrap();
        assert!(
            matches!(result, MutationResult::Task(task) if task.review_enabled == Some(false) && task.phase.as_str() == "done")
        );
        server.join().unwrap();
    }

    #[test]
    fn manual_workspace_and_added_agents_send_no_profiles() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/workspaces",
                Some(json!({"name":"Named","agent":"shell"})),
                "201 Created",
                task_json(),
            );
            for agent in ["claude", "codex", "smith"] {
                serve_mutation(
                    &listener,
                    "POST",
                    "/api/tasks/t1/agents",
                    Some(json!({"agent":agent})),
                    "200 OK",
                    task_json(),
                );
            }
        });
        receive(&mutate(
            endpoint.clone(),
            Mutation::Workspace {
                name: "Named".into(),
                branch: None,
                agent: Some("shell".into()),
                profile: None,
            },
        ))
        .unwrap();
        for agent in ["claude", "codex", "smith"] {
            receive(&mutate(
                endpoint.clone(),
                Mutation::AddAgent {
                    owner: "t1".into(),
                    agent: Some(agent.into()),
                    profile: None,
                },
            ))
            .unwrap();
        }
        server.join().unwrap();
    }

    #[test]
    fn workspace_wait_override_uses_the_start_endpoint() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/start",
                Some(json!({})),
                "200 OK",
                task_json(),
            );
        });
        receive(&mutate(
            endpoint.clone(),
            Mutation::StartStage { task: "t1".into() },
        ))
        .unwrap();
        server.join().unwrap();
    }

    #[test]
    fn collision_wait_mutations_use_the_same_wait_endpoint_for_after_and_cancel() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/wait",
                Some(json!({"after":"t2","cancel":false})),
                "200 OK",
                task_json(),
            );
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/wait",
                Some(json!({"after":null,"cancel":true})),
                "200 OK",
                task_json(),
            );
        });
        receive(&mutate(
            endpoint.clone(),
            Mutation::WaitWorkspace {
                task: "t1".into(),
                after: Some("t2".into()),
                cancel: false,
            },
        ))
        .unwrap();
        receive(&mutate(
            endpoint,
            Mutation::WaitWorkspace {
                task: "t1".into(),
                after: None,
                cancel: true,
            },
        ))
        .unwrap();
        server.join().unwrap();
    }

    #[test]
    fn hibernation_requires_a_running_resumable_non_compacting_agent() {
        let mut task: TaskInfo = serde_json::from_value(task_json()).unwrap();
        assert!(!task.can_hibernate());
        task.session = Some(AgentSession {
            agent: "claude".into(),
            id: "session-1".into(),
        });
        assert!(task.can_hibernate());
        task.activity_status = Some("waiting".into());
        assert!(!task.can_hibernate());
        task.activity_status = Some("idle".into());
        assert!(task.can_hibernate());
        task.compacting = true;
        assert!(!task.can_hibernate());
        task.compacting = false;
        task.status = "hibernated".into();
        assert!(!task.can_hibernate());
        assert!(!task.agent_running());
        assert!(task.can_wake());
        task.settled = true;
        assert!(!task.can_wake());
    }

    #[test]
    fn snapshot_is_replaced_by_a_live_redraw_on_the_same_socket_and_engine() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (wake, waking) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            socket
                .send(Message::Binary(b"\x1bcsaved snapshot".to_vec().into()))
                .unwrap();
            let Message::Text(resize) = socket.read().unwrap() else {
                panic!("expected first viewport")
            };
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&resize).unwrap(),
                json!({"type":"resize", "cols":99, "rows":30})
            );
            waking.recv_timeout(crate::test_wait::LIMIT).unwrap();
            // The daemon resets the saved screen before the resumed agent paints.
            socket
                .send(Message::Binary(b"\x1bclive resumed agent".to_vec().into()))
                .unwrap();
            assert!(matches!(socket.read().unwrap(), Message::Close(_)));
            listener.set_nonblocking(true).unwrap();
            assert!(
                listener.accept().is_err(),
                "wake must not open another socket"
            );
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default())
            .unwrap();
        let before_output = crate::workspace_report::now_ms();
        let (resize, health) = connect_snapshot_watched(
            endpoint,
            "t1".into(),
            std::path::PathBuf::from("/nonexistent-snapshot-test"),
            true,
            peer,
        );
        let viewport = Viewport::new(99, 30, 8, 16).unwrap();
        handle.resize(viewport);
        resize.send(viewport).unwrap();
        let wait_for = |expected: &str| {
            let deadline = crate::test_wait::deadline();
            loop {
                assert!(Instant::now() < deadline, "missing {expected}");
                if let Some(snapshot) = sink.take() {
                    handle.request_frame();
                    let text = snapshot.frame.text();
                    if text.contains(expected) {
                        return text;
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for("saved snapshot");
        let now = Instant::now();
        assert_eq!(health.observe(Some(before_output), now), None);
        assert_eq!(
            health.observe(Some(before_output), now + Duration::from_secs(3)),
            None
        );
        thread::sleep(Duration::from_millis(300));
        assert!(
            !resize.live_output.load(Ordering::Acquire),
            "saved replay is not a live attachment"
        );
        let before_wake = crate::workspace_report::now_ms();
        wake.send(()).unwrap();
        let text = wait_for("live resumed agent");
        assert!(!text.contains("saved snapshot"));
        let now = Instant::now();
        assert_eq!(health.observe(Some(before_wake), now), None);
        assert_eq!(
            health.observe(Some(before_wake), now + Duration::from_secs(3)),
            None
        );
        handle.close();
        server.join().unwrap();
    }

    #[test]
    fn frozen_engine_input_never_uses_the_socket_and_http_typing_is_sent_once() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (phase, phases) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(MOCK_READ)).unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            socket
                .send(Message::Binary(b"\x1b[?1004hsaved".to_vec().into()))
                .unwrap();
            assert!(matches!(socket.read().unwrap(), Message::Text(_)));
            phase.send(()).unwrap();
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/input",
                Some(json!({"text":"a"})),
                "200 OK",
                json!({}),
            );
            socket
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(250)))
                .unwrap();
            assert!(
                matches!(socket.read(),Err(WsError::Io(error)) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)),
                "a frozen stream must not send focus, replies or duplicate keystrokes"
            );
            phase.send(()).unwrap();
            socket.get_mut().set_read_timeout(Some(MOCK_READ)).unwrap();
            assert!(matches!(socket.read().unwrap(), Message::Close(_)));
        });
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let handle = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink, StartOptions::default())
            .unwrap();
        let stream = connect_snapshot(
            endpoint.clone(),
            "t1".into(),
            std::path::PathBuf::from("/nonexistent-frozen-test"),
            true,
            peer,
        );
        let viewport = Viewport::new(99, 30, 8, 16).unwrap();
        handle.resize(viewport);
        stream.send(viewport).unwrap();
        phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        thread::sleep(Duration::from_millis(350));
        handle.input(TerminalInput::Focus(true)).unwrap();
        handle
            .input(TerminalInput::Text("\x1b[I\x1b[?1;2c".into()))
            .unwrap();
        handle
            .input(TerminalInput::Key(KeyInput::new("a").with_text("a")))
            .unwrap();
        receive(&input(endpoint, "t1".into(), "a".into())).unwrap();
        phases.recv_timeout(crate::test_wait::LIMIT).unwrap();
        handle.close();
        server.join().unwrap();
    }

    #[test]
    fn new_shell_conflicts_keep_the_daemons_error_for_the_ui() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let server = thread::spawn(move || {
            serve_mutation(
                &listener,
                "POST",
                "/api/tasks/t1/shells",
                Some(json!({})),
                "409 Conflict",
                json!({"error":"task has never been dispatched"}),
            )
        });
        let result = receive(&mutate(endpoint, Mutation::NewShell { task: "t1".into() }));
        assert!(
            matches!(result, Err(error) if error.contains("409 Conflict") && error.contains("never been dispatched"))
        );
        server.join().unwrap();
    }

    #[test]
    fn dropping_terminal_stream_closes_the_websocket() {
        let listener = Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path());
        let (connected, is_connected) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut socket = tungstenite::accept(socket).unwrap();
            connected.send(()).unwrap();
            let closed = matches!(
                socket.read(),
                Ok(Message::Close(_)) | Err(WsError::ConnectionClosed | WsError::AlreadyClosed)
            );
            assert!(
                closed,
                "server websocket stayed open after TerminalStream was dropped (FD leak)"
            );
        });
        let (_source, peer) = StreamSource::new();
        let stream = connect_terminal(endpoint, "t1".into(), peer);
        is_connected.recv_timeout(crate::test_wait::LIMIT).unwrap();
        drop(stream);
        server.join().unwrap();
    }
}
