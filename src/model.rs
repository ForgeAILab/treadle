//! Persisted records and the derived views served to clients (docs/contract.md).

use crate::config::Approval;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    InProgress,
    Done,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    #[default]
    Work,
    Merge,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOrigin {
    Spec,
    Root,
    WorkspaceOwner(String),
    Worker(String),
    Treadle,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<StepOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<u64>,
    #[serde(default)]
    pub kind: StepKind,
    pub id: String,
    pub title: String,
    pub status: StepStatus,
    pub summary: Option<String>,
    pub verification: Option<String>,
    pub note: Option<String>,
}

impl Step {
    pub fn new(id: String, title: String) -> Self {
        Self {
            origin: Some(StepOrigin::Treadle),
            completed_at: None,
            kind: StepKind::Work,
            id,
            title,
            status: StepStatus::Pending,
            summary: None,
            verification: None,
            note: None,
        }
    }
}

pub use crate::adapters::AgentId as Agent;

/// What the agent itself reported through hooks; overrides output-activity guessing.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Working,
    Idle,
    Waiting,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Draft,
    SettingUp,
    SetupFailed,
    Starting,
    Working,
    Idle,
    Waiting,
    Done,
    #[default]
    Exited,
    Stuck,
    Hibernated,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::SettingUp => "setting_up",
            Self::SetupFailed => "setup_failed",
            Self::Starting => "starting",
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Waiting => "waiting",
            Self::Done => "done",
            Self::Exited => "exited",
            Self::Stuck => "stuck",
            Self::Hibernated => "hibernated",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Session {
    pub agent: Agent,
    pub id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosted: Option<HostedRun>,
    #[serde(skip)]
    pub reattached: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delivery_retries: Vec<PendingDelivery>,
    pub session: Option<Session>,
    pub running: bool,
    pub hibernated: bool,
    pub paused: bool,
    pub stopped: bool,
    /// The last checkpoint found work to continue after a server restart.
    pub resume_on_launch: bool,
    pub last_progress_at: Option<u64>,
    pub launch_args: Vec<String>,
    pub previous_sessions: Vec<String>,
    pub started_at: Option<u64>,
    pub last_update_restart_at: Option<u64>,
    /// Wall time the agent spent in each live status, for the settled report.
    pub time: StatusTime,
    pub peak_rss_mb: f64,
    pub wakes: u32,
    /// The review round already released this worker; waking is a follow-up.
    pub hibernated_review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_dispatch: Option<QueuedDispatch>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostedRun {
    pub directory: PathBuf,
    pub machine: String,
    pub host: String,
    pub nonce: String,
    pub target: Option<(String, String)>,
    #[serde(default)]
    pub closed_when_idle: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeliveryPurpose {
    Message,
    Kickoff {
        started_at: u64,
    },
    Merge {
        step: String,
    },
    Review {
        review: String,
        round: u8,
        limit: u8,
    },
    Collision {
        key: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingDelivery {
    pub target: String,
    pub text: String,
    pub timeout: u64,
    pub purpose: DeliveryPurpose,
    pub retries: u64,
    pub failed_at: u64,
    #[serde(default)]
    pub idle_ready: bool,
    pub reason: String,
    pub exhausted: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StatusTime {
    pub working_ms: u64,
    pub waiting_ms: u64,
    pub idle_ms: u64,
    pub stuck_ms: u64,
    pub hibernated_ms: u64,
}

impl StatusTime {
    pub fn add(&mut self, status: TaskStatus, ms: u64) {
        match status {
            TaskStatus::Working | TaskStatus::Starting => self.working_ms += ms,
            TaskStatus::Waiting => self.waiting_ms += ms,
            TaskStatus::Stuck => self.stuck_ms += ms,
            TaskStatus::Idle | TaskStatus::Done => self.idle_ms += ms,
            TaskStatus::Hibernated => self.hibernated_ms += ms,
            _ => {}
        }
    }

    pub fn merge(&mut self, other: &StatusTime) {
        self.working_ms += other.working_ms;
        self.waiting_ms += other.waiting_ms;
        self.idle_ms += other.idle_ms;
        self.stuck_ms += other.stuck_ms;
        self.hibernated_ms += other.hibernated_ms;
    }
}

impl RunRecord {
    pub fn after_restart(&mut self) {
        if self.stopped {
            self.hibernated = false;
        } else if self.running {
            self.hibernated = self.session.is_some();
        }
        self.running = false;
        self.paused = false;
    }
}

/// A task as stored in `state.json`. Status and progress are derived.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub required: bool,
    pub state: PlanState,
    pub planning_steps: usize,
    pub input: Option<String>,
    pub notes: Vec<String>,
    pub documents: Vec<String>,
    pub revision: String,
    pub unavailable: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanState {
    #[default]
    Planning,
    Pending,
    Approved,
}

/// A task as stored in `state.json`. Status and progress are derived.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SpecInputs {
    pub id: String,
    pub after: Vec<String>,
    pub approved: bool,
    pub revision: u64,
    pub attempted: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SpecInputState {
    #[default]
    None,
    Waiting {
        name: String,
    },
    Blocked {
        reason: String,
    },
    Ready,
}

impl SpecInputState {
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Waiting { name } => Some(format!("Waiting for {name}")),
            Self::Blocked { reason } => Some(reason.clone()),
            _ => None,
        }
    }
}

impl SpecInputs {
    pub fn from_spec(spec: &crate::specs::TaskSpec, text: &str) -> Self {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(text.as_bytes());
        Self {
            id: spec.id.clone(),
            after: spec.after.clone(),
            approved: spec.status == "active",
            revision: u64::from_be_bytes(digest[..8].try_into().unwrap()),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TaskRecord {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archive_files_removed: bool,
    #[serde(default)]
    pub spec_inputs: SpecInputs,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merge_message_times: Vec<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_updated_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_history: Vec<crate::review::Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<WorkspaceStage>,
    #[serde(default)]
    pub plan: Plan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve_plan: Option<bool>,
    #[serde(default)]
    pub review_fix: crate::review::FixProgress,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spec_archive: Vec<crate::task_specs::SpecMove>,
    #[serde(default)]
    pub spec_file: Option<PathBuf>,
    #[serde(default)]
    pub spec: Option<PathBuf>,
    #[serde(default)]
    pub acceptance: Vec<crate::specs::Acceptance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_enabled: Option<bool>,
    #[serde(default)]
    pub merge_of: Option<String>,
    #[serde(default)]
    pub check: Option<crate::merge::CheckReport>,
    #[serde(default)]
    pub prepared_steps: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_blocked: Option<String>,
    #[serde(default)]
    pub last_step_kind: Option<StepKind>,
    #[serde(default)]
    pub merge: Option<crate::merge::Record>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub setup: Option<WorktreeSetup>,
    #[serde(default)]
    pub review: Option<crate::review::Review>,
    #[serde(default)]
    pub review_of: Option<String>,
    #[serde(flatten)]
    pub run: RunRecord,
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub module: String,
    pub prompt: String,
    #[serde(default)]
    pub manual: bool,
    pub agent: Option<Agent>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub approval: Approval,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub settled: bool,
    #[serde(default)]
    pub settled_at: Option<u64>,
    /// The task whose worktree this agent shares. None: the task owns its worktree.
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub owns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_reason: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub shares: Vec<String>,
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
    pub base_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_git: Option<ReportGit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<String>,
    pub created_at: u64,
    pub dispatched_at: Option<u64>,
    /// The agent that dispatched this task (`root` or a task id), set at first dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// The last need routed to the lead: one tell per need, across restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_need: Option<LeadNeed>,
    pub exit_code: Option<i32>,
    /// Bytes of `.treadle/events.jsonl` already applied.
    #[serde(default)]
    pub events_offset: u64,
}

/// A worker need the daemon routed (or chose not to route) to the task's lead.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LeadNeed {
    /// The need's attention identity (`need:<id>`).
    pub need: String,
    pub lead: String,
    pub at: u64,
    pub outcome: LeadOutcome,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LeadOutcome {
    /// The tell reached the lead's terminal.
    Told,
    /// Typed, but no receipt appeared: never repeated, never shown as asked.
    Unverified,
    /// The lead was hibernated, exited or itself needed you; the board alone shows it.
    Skipped,
    /// Nothing was typed; a later pass tries again.
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueuedDispatch {
    pub agent: Option<Agent>,
    pub profile: Option<String>,
    pub args: Vec<String>,
    pub workspace: Option<String>,
    pub force: bool,
    pub skip_setup: bool,
    pub fresh: bool,
    pub viewport: Option<(u16, u16)>,
    pub requested_at: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    #[default]
    Resume,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkspaceStage {
    #[serde(default)]
    pub kind: StageKind,
    pub after: String,
    pub queued: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub results: Vec<StageResult>,
    #[serde(default)]
    pub paused_agents: Vec<String>,
    #[serde(default)]
    pub handoff_agents: Vec<String>,
    #[serde(default)]
    pub resume_on_launch: std::collections::BTreeMap<String, bool>,
    #[serde(default)]
    pub retry_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StageResult {
    #[serde(default)]
    pub commit: Option<String>,
    pub id: String,
    pub title: String,
    pub agent: String,
    pub summaries: Vec<String>,
    pub files: Vec<String>,
    pub review: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorktreeSetup {
    pub running: bool,
    pub copy_pending: bool,
    pub error: Option<String>,
}

/// An agent that owns its worktree reports through `events.jsonl` and reads
/// `TASK.md`; one sharing another task's worktree gets files named after it.
pub fn events_name(task: &str, shared: bool) -> String {
    if shared {
        format!("events-{task}.jsonl")
    } else {
        "events.jsonl".into()
    }
}

pub fn brief_name(task: &str, shared: bool) -> String {
    if shared {
        format!("TASK-{task}.md")
    } else {
        "TASK.md".into()
    }
}

pub fn snapshot_name(task: &str, shared: bool) -> String {
    if shared {
        format!("snapshot-{task}.bin")
    } else {
        "snapshot.bin".into()
    }
}

impl TaskRecord {
    pub fn human_review_error(&self) -> Option<&'static str> {
        if self.id == "root" || self.review_of.is_some() || self.merge_of.is_some() || self.settled
        {
            Some("review an active worker task")
        } else if self.work_steps() == 0 || self.progress().done != self.progress().total {
            Some("finish the task's steps before reviewing")
        } else {
            None
        }
    }

    pub fn work_steps(&self) -> usize {
        self.steps
            .iter()
            .filter(|step| step.kind == StepKind::Work)
            .count()
    }

    pub fn events_file(&self) -> Option<PathBuf> {
        Some(
            self.worktree
                .as_ref()?
                .join(".treadle")
                .join(events_name(&self.id, self.workspace.is_some())),
        )
    }

    pub fn brief_name(&self) -> String {
        brief_name(&self.id, self.workspace.is_some())
    }

    pub fn progress(&self) -> Progress {
        Progress {
            done: self
                .steps
                .iter()
                .filter(|s| s.status == StepStatus::Done)
                .count(),
            total: self.steps.len(),
        }
    }

    /// Accepts "2" or the qualified "t1.2".
    pub fn step_mut(&mut self, id: &str) -> Option<&mut Step> {
        let local = id
            .strip_prefix(&self.id)
            .and_then(|rest| rest.strip_prefix('.'))
            .unwrap_or(id);
        self.steps.iter_mut().find(|s| s.id == local)
    }

    pub fn add_step(&mut self, title: String, after: Option<&str>) -> Step {
        self.add_step_with_origin(title, after, StepOrigin::Treadle)
    }

    pub fn add_step_with_origin(
        &mut self,
        title: String,
        after: Option<&str>,
        origin: StepOrigin,
    ) -> Step {
        let next = self
            .steps
            .iter()
            .filter_map(|s| s.id.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let mut step = Step::new(next.to_string(), title);
        step.origin = Some(origin);
        let at = after
            .and_then(|a| self.steps.iter().position(|s| s.id == a))
            .map(|i| i + 1)
            .unwrap_or(self.steps.len());
        self.steps.insert(at, step.clone());
        step
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct NeedIdentity {
    pub fingerprint: String,
    pub id: String,
    pub since: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Attention {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<u64>,
    pub identity: Option<String>,
    pub seen: Option<String>,
    pub since: u64,
}

// Remote derives describe the record fields; the file envelope owns its version.
macro_rules! versioned_file {
    ($record:ident, $remote:literal, $filename:literal) => {
        impl serde::Serialize for $record {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                #[derive(serde::Serialize)]
                struct File<'a> {
                    version: u32,
                    #[serde(flatten, with = $remote)]
                    record: &'a $record,
                }
                File {
                    version: 1,
                    record: self,
                }
                .serialize(serializer)
            }
        }

        impl<'de> serde::Deserialize<'de> for $record {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                fn version_one() -> u32 {
                    1
                }
                fn read_version<'de, D: serde::Deserializer<'de>>(
                    deserializer: D,
                ) -> Result<u32, D::Error> {
                    let version = <u32 as serde::Deserialize>::deserialize(deserializer)?;
                    if version != 1 {
                        return Err(serde::de::Error::custom(format!(
                            "{} has version {version}; supported version is 1",
                            $filename
                        )));
                    }
                    Ok(version)
                }
                #[derive(serde::Deserialize)]
                struct File {
                    #[serde(default = "version_one", deserialize_with = "read_version")]
                    version: u32,
                    #[serde(flatten, with = $remote)]
                    record: $record,
                }
                let file = File::deserialize(deserializer)?;
                let _ = file.version;
                Ok(file.record)
            }
        }
    };
}
pub(crate) use versioned_file;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Store {
    #[serde(default)]
    pub need_identities: std::collections::HashMap<String, NeedIdentity>,
    #[serde(default)]
    pub attention: std::collections::HashMap<String, Attention>,
    #[serde(default)]
    pub merge_queue: Vec<crate::merge::QueueItem>,
    #[serde(default)]
    pub checks: Vec<crate::merge::CheckReport>,
    pub next_task: u64,
    pub tasks: Vec<TaskRecord>,
}
versioned_file!(Store, "Store", "state.json");

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

impl std::ops::AddAssign for Progress {
    fn add_assign(&mut self, other: Self) {
        self.done += other.done;
        self.total += other.total;
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct DiffStat {
    pub files: usize,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiffFile {
    pub path: String,
    pub insertions: usize,
    pub deletions: usize,
    pub untracked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct DiffView {
    pub stat: DiffStat,
    pub files: Vec<DiffFile>,
    pub patch: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub unavailable: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CheckShell {
    #[serde(default)]
    pub kind: crate::workspace_status::CheckKind,
    pub command: String,
    pub index: usize,
    pub total: usize,
    pub started_at: u64,
    pub passed: Option<bool>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Shell {
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
    pub id: String,
    pub task: String,
    pub title: String,
    pub cwd: PathBuf,
    #[serde(default)]
    pub process: Option<crate::process_metrics::Process>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AcceptanceView {
    pub id: String,
    pub text: String,
    pub ruling: Option<crate::review::Criterion>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TaskView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<String>,
    #[serde(default)]
    pub input_state: SpecInputState,
    #[serde(default)]
    pub input_task_ids: Vec<String>,
    #[serde(default)]
    pub can_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<u64>,
    #[serde(default)]
    pub unseen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_scope: Option<crate::review::module_scope::Scope>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_history: Vec<crate::review::Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<WorkspaceStage>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub workspace_status: crate::workspace_status::WorkspaceStatus,
    #[serde(default)]
    pub plan: Plan,
    #[serde(default)]
    pub review_fix: crate::review::FixProgress,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_blocked: Option<String>,
    #[serde(default = "default_git")]
    pub detail: bool,
    #[serde(default)]
    pub spec_file: Option<PathBuf>,
    #[serde(default)]
    pub spec: Option<PathBuf>,
    #[serde(default)]
    pub acceptance: Vec<AcceptanceView>,
    #[serde(default)]
    pub merge: Option<crate::merge::Record>,
    #[serde(default)]
    pub review_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controlling: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<String>,
    #[serde(default)]
    pub setup_error: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub saved_screen: bool,
    pub review: Option<crate::review::Review>,
    pub review_of: Option<String>,
    #[serde(default)]
    pub process: Option<crate::process_metrics::Process>,
    #[serde(default)]
    pub shared_daemon: bool,
    #[serde(default)]
    pub activity_status: TaskStatus,
    pub session: Option<Session>,
    pub last_progress_at: Option<u64>,
    pub id: String,
    pub title: String,
    /// The agent's sanitized OSC 0/2 terminal title for its current run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_title: Option<String>,
    pub module: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub manual: bool,
    pub agent: Option<Agent>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub approval: Approval,
    #[serde(default)]
    pub compacting: bool,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub settled: bool,
    #[serde(default)]
    pub settled_at: Option<u64>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub owns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_reason: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub shares: Vec<String>,
    pub status: TaskStatus,
    #[serde(default)]
    pub phase: String,
    pub progress: Progress,
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
    pub created_at: u64,
    pub dispatched_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    pub last_output_at: Option<u64>,
    pub exit_code: Option<i32>,
    pub diff: Option<DiffStat>,
    /// Estimated bytes in this owner's worktree; null until measured, for
    /// guests and root, and once settled (docs/contract.md).
    #[serde(default)]
    pub worktree_bytes: Option<u64>,
    #[serde(default)]
    pub last_lines: Vec<String>,
    pub has_terminal: bool,
    #[serde(default)]
    pub shells: Vec<Shell>,
}

impl TaskView {
    pub(crate) fn compact_settled(&mut self) {
        self.detail = false;
        self.review = None;
        self.review_history.clear();
        self.prompt.clear();
        self.steps.clear();
        self.acceptance.clear();
        self.last_lines.clear();
        self.session = None;
        self.owns.clear();
        self.shares.clear();
        self.warnings.clear();
        self.spec = None;
        self.spec_file = None;
        self.plan = Plan::default();
        self.review_fix = Default::default();
        self.process = None;
        self.shells.clear();
    }
}

/// Tokens an agent's sessions used, from the agent's own log.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub turns: u64,
    pub model: Option<String>,
}

impl Usage {
    pub fn merge(&mut self, other: &Usage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.turns += other.turns;
        if other.model.is_some() {
            self.model.clone_from(&other.model);
        }
    }
}

/// One agent's part in a workspace, for the report.
#[derive(Clone, Serialize, Deserialize)]
pub struct AgentReport {
    #[serde(default)]
    pub plan: Plan,
    #[serde(default)]
    pub workspace_status: crate::workspace_status::WorkspaceStatus,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub evidence: Vec<crate::evidence::Evidence>,
    #[serde(default)]
    pub review_rounds: usize,
    #[serde(default)]
    pub notes: Vec<String>,
    pub task: String,
    pub title: String,
    pub agent: Option<Agent>,
    pub profile: Option<String>,
    pub approval: Approval,
    pub status: TaskStatus,
    pub progress: Progress,
    pub steps: Vec<Step>,
    pub sessions: Vec<String>,
    pub time: StatusTime,
    pub peak_rss_mb: f64,
    pub wakes: u32,
    /// None when the agent keeps no session log treadle can read (shell, Smith).
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommitInfo {
    pub sha: String,
    pub subject: String,
    pub at: u64,
}

/// Git facts saved before a settled workspace is removed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReportGit {
    pub diff: DiffStat,
    pub files: Vec<DiffFile>,
    pub commits: Vec<CommitInfo>,
    pub tip_sha: String,
    pub merged: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CleanupOutcome {
    pub task: String,
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
    pub remove_worktree: bool,
    pub remove_branch: bool,
    pub bytes: u64,
    pub reason: String,
}

#[derive(Serialize, Deserialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub tasks: Vec<CleanupOutcome>,
}

/// What a workspace did, shown once it is settled.
#[derive(Clone, Serialize, Deserialize)]
pub struct WorkspaceReport {
    #[serde(default)]
    pub archive_files_removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_scope: Option<crate::review::module_scope::Scope>,
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(default)]
    pub review_rounds: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<String>,
    pub id: String,
    pub title: String,
    pub module: String,
    pub branch: Option<String>,
    pub created_at: u64,
    pub dispatched_at: Option<u64>,
    pub settled_at: Option<u64>,
    /// First dispatch to settle (or now).
    pub elapsed_ms: u64,
    pub time: StatusTime,
    pub progress: Progress,
    pub agents: Vec<AgentReport>,
    pub usage: Option<Usage>,
    pub diff: DiffStat,
    pub files: Vec<DiffFile>,
    pub commits: Vec<CommitInfo>,
    /// The branch is contained in the main checkout's HEAD.
    pub merged: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ModuleView {
    pub id: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub title: String,
    pub parent: Option<String>,
    pub path: Option<String>,
    pub status: Option<String>,
    pub progress: Progress,
    pub task_ids: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct StateView {
    #[serde(default)]
    pub archive_bad_rows: usize,
    #[serde(default)]
    pub checks: crate::check_slots::Status,
    #[serde(default)]
    pub agents: Vec<crate::adapters::AgentChoice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory: Vec<crate::memory::model::Note>,
    #[serde(default)]
    pub run_command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_files: Vec<crate::daemon::open_files::OpenFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config_errors: Vec<String>,
    #[serde(default)]
    pub permission_required_at: u64,
    #[serde(default)]
    pub cua_captures: Vec<crate::cua::CaptureRequest>,
    #[serde(default)]
    pub cua_points: Vec<crate::cua::ActionPoint>,
    #[serde(default)]
    pub capture_backend: Option<String>,
    #[serde(default)]
    pub build_id: Option<String>,
    #[serde(default)]
    pub server_busy_agents: Option<usize>,
    #[serde(default = "default_git")]
    pub git: bool,
    #[serde(default = "default_git")]
    pub has_commits: bool,
    #[serde(default)]
    pub totals: Totals,
    /// Free bytes on the volume that holds the project's worktree folder.
    #[serde(default)]
    pub disk_free_bytes: Option<u64>,
    pub repo: PathBuf,
    pub name: String,
    pub progress: Progress,
    pub modules: Vec<ModuleView>,
    #[serde(serialize_with = "serialize_state_tasks")]
    pub tasks: Vec<TaskView>,
    pub root: TaskView,
}

pub(crate) fn state_task_value(task: &TaskView) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serde_json::to_value(task)?;
    if !task.detail {
        let fields = value.as_object_mut().unwrap();
        for field in [
            "prompt",
            "steps",
            "review",
            "review_history",
            "acceptance",
            "last_lines",
            "session",
            "owns",
            "shares",
            "warnings",
            "spec",
            "spec_file",
            "plan",
            "review_fix",
            "process",
            "shells",
        ] {
            fields.remove(field);
        }
    }
    Ok(value)
}

fn default_git() -> bool {
    true
}

fn serialize_state_tasks<S: serde::Serializer>(
    tasks: &[TaskView],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    struct Row<'a>(&'a TaskView);
    impl Serialize for Row<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            if self.0.detail {
                return self.0.serialize(serializer);
            }
            state_task_value(self.0)
                .map_err(serde::ser::Error::custom)?
                .serialize(serializer)
        }
    }
    let mut rows = serializer.serialize_seq(Some(tasks.len()))?;
    for task in tasks {
        rows.serialize_element(&Row(task))?;
    }
    rows.end()
}

#[derive(Default, Serialize, Deserialize)]
pub struct Totals {
    pub agents_running: usize,
    pub waiting: usize,
    pub stuck: usize,
    pub hibernated: usize,
}

/// One line of `.treadle/events.jsonl`, written by agents via the CLI.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    Label {
        text: String,
    },
    Memory {
        write: crate::memory::model::Write,
    },
    PlanReady,
    Warning {
        message: String,
    },
    Review {
        verdict: crate::review::Verdict,
        summary: String,
        #[serde(default)]
        criteria: Vec<crate::review::Criterion>,
    },
    Compaction {
        active: bool,
    },
    Step {
        id: String,
        status: Option<StepStatus>,
        summary: Option<String>,
        verification: Option<String>,
        note: Option<String>,
    },
    StepAdd {
        #[serde(default)]
        kind: StepKind,
        title: String,
        after: Option<String>,
    },
    AgentState {
        state: AgentState,
        source: String,
    },
}

/// Written to `.treadle/task.json` so the CLI inside a worktree knows its task.
#[derive(Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct TaskMarker {
    pub task_id: String,
    pub repo: PathBuf,
}
versioned_file!(TaskMarker, "TaskMarker", "task.json");

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_marker_defaults_to_v1_and_refuses_future_versions() {
        let mut value = serde_json::json!({"task_id":"t1", "repo":"/tmp/project"});
        let marker: TaskMarker = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(marker).unwrap()["version"], 1);
        value["version"] = 2.into();
        let error = serde_json::from_value::<TaskMarker>(value)
            .err()
            .expect("future task marker opened");
        let message = error.to_string();
        assert!(
            message.contains("task.json") && message.contains('2') && message.contains('1'),
            "{message}"
        );
    }

    #[test]
    fn spec_revision_is_the_first_64_bits_of_sha256() {
        let spec = crate::specs::TaskSpec {
            approve_plan: Default::default(),
            id: "fixture".into(),
            after: vec![],
            title: "Fixture".into(),
            parent: "core-board".into(),
            status: "active".into(),
            profile: None,
            prompt: String::new(),
            acceptance: vec![],
            steps: vec![],
        };
        assert_eq!(
            SpecInputs::from_spec(&spec, "abc").revision,
            0xba78_16bf_8f01_cfea
        );
        assert_eq!(
            SpecInputs::from_spec(&spec, "abc").revision,
            SpecInputs::from_spec(&spec, "abc").revision
        );
    }

    #[test]
    fn unsupported_stage_kinds_are_parse_errors() {
        let mut value = serde_json::to_value(TaskRecord::default()).unwrap();
        value["stage"] = serde_json::json!({"kind":"start", "after":"t2", "queued":true});
        let error = serde_json::from_value::<TaskRecord>(value).unwrap_err();
        assert!(error.to_string().contains("unknown variant `start`"));
    }
    #[test]
    fn queued_launches_keep_the_recipe_without_restoring_a_running_agent() {
        let legacy: RunRecord = serde_json::from_str("{}").unwrap();
        assert!(legacy.queued_dispatch.is_none());
        let recipe = serde_json::json!({
            "agent":"claude", "profile":"review", "args":["--model", "fixture"],
            "workspace":"owner", "force":true, "skip_setup":true, "fresh":true,
            "viewport":[110, 42], "requested_at":123
        });
        let run: RunRecord = serde_json::from_value(serde_json::json!({
            "session":{"agent":"claude", "id":"earlier-session"},
            "queued_dispatch":recipe
        }))
        .unwrap();
        let mut saved: RunRecord =
            serde_json::from_slice(&serde_json::to_vec(&run).unwrap()).unwrap();
        saved.after_restart();
        assert!(!saved.running);
        assert!(!saved.hibernated);
        assert!(!saved.resume_on_launch);
        assert_eq!(saved.session.unwrap().id, "earlier-session");
        assert_eq!(
            serde_json::to_value(saved.queued_dispatch.unwrap()).unwrap(),
            recipe
        );
    }

    #[test]
    fn manual_defaults_to_false_and_survives_task_record_round_trips() {
        let mut json = serde_json::to_value(TaskRecord::default()).unwrap();
        json.as_object_mut().unwrap().remove("manual");
        let mut task: TaskRecord = serde_json::from_value(json).unwrap();
        assert!(!task.manual);
        task.manual = true;
        let saved = serde_json::to_vec(&task).unwrap();
        assert!(serde_json::from_slice::<TaskRecord>(&saved).unwrap().manual);
    }
    #[test]
    fn old_state_without_task_spec_fields_still_loads() {
        let store: Store = serde_json::from_value(serde_json::json!({
            "next_task": 1,
            "tasks": [{"id": "t1", "title": "Legacy", "module": "core", "prompt": "Do it", "steps": [], "created_at": 1, "spec_file": ".treadle/tasks/legacy.md"}]
        })).unwrap();
        assert!(store.tasks[0].spec.is_none());
        assert!(store.tasks[0].acceptance.is_empty());
        assert!(store.tasks[0].spec_file.is_some());
        assert!(store.tasks[0].approve_plan.is_none());
        assert!(!store.tasks[0].plan.required);
    }
    #[test]
    fn only_known_running_sessions_become_hibernated_after_restart() {
        let session = Some(Session {
            agent: Agent::Claude,
            id: "saved".into(),
        });
        let mut run = RunRecord {
            running: true,
            session: session.clone(),
            ..Default::default()
        };
        run.after_restart();
        assert!(run.hibernated);
        assert!(!run.running);
        assert_eq!(run.session, session);
        let mut unknown = RunRecord {
            running: true,
            ..Default::default()
        };
        unknown.after_restart();
        assert!(!unknown.hibernated);
        assert!(!unknown.running);
        let mut stopped = RunRecord {
            session,
            ..Default::default()
        };
        stopped.after_restart();
        assert!(!stopped.hibernated);
        stopped.stopped = true;
        stopped.running = true;
        stopped.hibernated = true;
        stopped.after_restart();
        assert!(!stopped.running && !stopped.hibernated);
        assert!(stopped.stopped);
    }
}
