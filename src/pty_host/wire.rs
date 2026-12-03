use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::{NonZeroU16, NonZeroU64};
use std::path::PathBuf;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_BYTE_HEADER_BYTES: usize = 4096;
pub const MAX_CHECKPOINT_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_CHECKPOINT_PARTS: u32 = 4096;
pub const RECEIPTS_RETAINED: usize = 256;
pub const CORE_CAPABILITIES: &[&str] = &[
    "core-v1",
    "live-checkpoint-v1",
    "host-query-replies-v1",
    "input-receipts-v1",
    "pause-v1",
    "orphan-idle-v1",
];

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Id(String);

impl Id {
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("invalid host protocol identity");
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Id {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Id> for String {
    fn from(value: Id) -> Self {
        value.0
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Credential(String);

impl Credential {
    pub fn new(value: String) -> Result<Self, &'static str> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("invalid host credential");
        }
        Ok(Self(value))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Credential {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Credential> for String {
    fn from(value: Credential) -> Self {
        value.0
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential([redacted])")
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HostIdentity {
    pub machine: Id,
    pub host: Id,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub terminal: Id,
    pub run: Id,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VersionRange {
    pub major: u16,
    pub min_minor: u16,
    pub max_minor: u16,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Compatibility {
    pub versions: Vec<VersionRange>,
    pub supported: BTreeSet<String>,
    #[serde(default)]
    pub required: BTreeSet<String>,
}

impl Compatibility {
    pub fn v1() -> Self {
        let required: BTreeSet<_> = CORE_CAPABILITIES.iter().map(|s| (*s).into()).collect();
        let mut supported = required.clone();
        supported.insert("kind-history-v1".into());
        supported.insert("canonical-attach-v1".into());
        supported.insert("terminal-reset-v1".into());
        supported.insert("separate-output-v1".into());
        // Only the separately built upgrade fixture advertises the additive minor.
        let fixture_minor = option_env!("TREADLE_UPGRADE_FIXTURE") == Some("b7");
        if fixture_minor {
            supported.insert("upgrade-fixture-v1".into());
        }
        Self {
            versions: vec![VersionRange {
                major: 1,
                min_minor: 0,
                max_minor: u16::from(fixture_minor),
            }],
            required,
            supported,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.versions.is_empty()
            || self.versions.len() > 16
            || self
                .versions
                .iter()
                .any(|v| v.major == 0 || v.min_minor > v.max_minor)
            || self.supported.len() > 64
            || self.supported.iter().any(|s| Id::new(s.clone()).is_err())
            || !self.required.is_subset(&self.supported)
        {
            return Err("invalid host compatibility offer");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Negotiated {
    pub version: Version,
    pub capabilities: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hello {
    pub expected_host: HostIdentity,
    pub server: Id,
    pub compatibility: Compatibility,
    pub credential: Credential,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputHello {
    pub hello: Hello,
    pub epoch: NonZeroU64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Welcome {
    pub host: HostIdentity,
    pub build_id: String,
    pub server: Id,
    pub epoch: NonZeroU64,
    pub negotiated: Negotiated,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommandContext {
    pub host: HostIdentity,
    pub server: Id,
    pub epoch: NonZeroU64,
    pub sequence: NonZeroU64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct CommandKey {
    pub epoch: NonZeroU64,
    pub sequence: NonZeroU64,
}

impl CommandContext {
    pub fn key(&self) -> CommandKey {
        CommandKey {
            epoch: self.epoch,
            sequence: self.sequence,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub rows: NonZeroU16,
    pub cols: NonZeroU16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKind {
    Agent,
    Shell,
    Run,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Owner {
    pub tenant: Id,
    pub workspace: Id,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub grid: Grid,
}

impl Launch {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.program.is_empty()
            || self.program.contains('\0')
            || self.args.iter().any(|s| s.contains('\0'))
            || !self.cwd.is_absolute()
            || self.cwd.as_os_str().as_encoded_bytes().contains(&0)
            || self.env.iter().any(|(k, v)| {
                k.is_empty() || k.contains('\0') || k.contains('=') || v.contains('\0')
            })
        {
            return Err("invalid hosted terminal launch");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conversation {
    pub agent: String,
    pub session: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    Create {
        nonce: Id,
        kind: TerminalKind,
        owner: Owner,
        launch: Launch,
    },
    List,
    Attach {
        target: Target,
        view: Grid,
    },
    AttachCanonical {
        target: Target,
    },
    ReadScreen {
        target: Target,
        lines: u32,
        history: u32,
    },
    ReadHistory {
        target: Target,
        before: u64,
        lines: u32,
    },
    Export {
        target: Target,
        view: Grid,
    },
    Resize {
        target: Target,
        grid: Grid,
    },
    Pause {
        target: Target,
    },
    Resume {
        target: Target,
    },
    ResetModes {
        target: Target,
    },
    Stop {
        target: Target,
    },
    Kill {
        target: Target,
    },
    Configure {
        settings: BTreeMap<String, Value>,
    },
    BindSession {
        target: Target,
        conversation: Conversation,
    },
    AckExit {
        target: Target,
        sequence: u64,
    },
    RetireWhenEmpty,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub context: CommandContext,
    pub command: Command,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Reply {
    Ok {
        key: CommandKey,
        #[serde(default)]
        data: Value,
    },
    Error {
        key: CommandKey,
        code: String,
        #[serde(default)]
        detail: Option<String>,
    },
    Input {
        key: CommandKey,
        receipt: InputReceipt,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: Id,
    pub target: Target,
    pub cut: u64,
    pub grid: Grid,
    pub bytes: NonZeroU64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Exited,
    Stopped,
    ClosedWhenIdle,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Exit {
        target: Target,
        sequence: u64,
        code: Option<i32>,
        signal: Option<String>,
        reason: CloseReason,
    },
    Observations {
        target: Target,
        sequence: u64,
        values: BTreeMap<String, Value>,
    },
    Paused {
        target: Target,
        sequence: u64,
        paused: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum Control {
    Hello(Hello),
    OutputHello(OutputHello),
    Welcome(Welcome),
    Request(Request),
    Reply(Reply),
    Checkpoint(Checkpoint),
    Event(Event),
}

impl Control {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Hello(hello) => hello.compatibility.validate(),
            Self::OutputHello(binding) => binding.hello.compatibility.validate(),
            Self::Welcome(welcome) => {
                if welcome.negotiated.version.major == 0
                    || welcome.negotiated.capabilities.len() > 64
                    || welcome
                        .negotiated
                        .capabilities
                        .iter()
                        .any(|s| Id::new(s.clone()).is_err())
                {
                    return Err("invalid host welcome");
                }
                Ok(())
            }
            Self::Request(Request {
                command: Command::Create { launch, .. },
                ..
            }) => launch.validate(),
            Self::Checkpoint(checkpoint) if checkpoint.bytes.get() > MAX_CHECKPOINT_BYTES => {
                Err("checkpoint too large")
            }
            Self::Reply(Reply::Input { key, receipt }) if *key != receipt.key => {
                Err("input receipt command mismatch")
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSource {
    Human,
    Automated,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InputHeader {
    pub context: CommandContext,
    pub target: Target,
    pub source: InputSource,
    pub expected_generation: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OutputHeader {
    pub target: Target,
    pub sequence: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CheckpointHeader {
    pub checkpoint: Id,
    pub target: Target,
    pub offset: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputOutcome {
    Applied,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InputReceipt {
    pub key: CommandKey,
    pub generation: u64,
    pub outcome: InputOutcome,
}

#[derive(Clone)]
pub enum Frame {
    Control(Control),
    Input(InputHeader, Vec<u8>),
    Output(OutputHeader, Vec<u8>),
    Checkpoint(CheckpointHeader, Vec<u8>),
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Control(_) => f.write_str("Frame::Control([payload omitted])"),
            Self::Input(_, bytes) => f.debug_tuple("Frame::Input").field(&bytes.len()).finish(),
            Self::Output(_, bytes) => f.debug_tuple("Frame::Output").field(&bytes.len()).finish(),
            Self::Checkpoint(_, bytes) => f
                .debug_tuple("Frame::Checkpoint")
                .field(&bytes.len())
                .finish(),
        }
    }
}
