use super::wire::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::num::NonZeroU64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reject {
    InvalidOffer,
    NoCommonVersion,
    MissingCapability(String),
    HostMismatch,
    ControllerMismatch,
    EpochMismatch,
    NonIncreasingEpoch,
    CommandGap { expected: u64, received: u64 },
    CounterExhausted,
    TargetMismatch,
    ReceiptExpired,
    OperationReused,
    GenerationMismatch { expected: u64, actual: u64 },
    CheckpointTooLarge,
    CheckpointOrder,
    CheckpointIncomplete,
    OutputGap { expected: u64, received: u64 },
    AttachmentClosed,
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "host protocol: {self:?}")
    }
}

impl std::error::Error for Reject {}

pub fn negotiate(client: &Compatibility, host: &Compatibility) -> Result<Negotiated, Reject> {
    client.validate().map_err(|_| Reject::InvalidOffer)?;
    host.validate().map_err(|_| Reject::InvalidOffer)?;
    let version = client
        .versions
        .iter()
        .flat_map(|a| {
            host.versions.iter().filter_map(move |b| {
                let minor = a.max_minor.min(b.max_minor);
                (a.major == b.major && minor >= a.min_minor.max(b.min_minor)).then_some(Version {
                    major: a.major,
                    minor,
                })
            })
        })
        .max()
        .ok_or(Reject::NoCommonVersion)?;
    let capabilities: BTreeSet<_> = client
        .supported
        .intersection(&host.supported)
        .cloned()
        .collect();
    for capability in client.required.union(&host.required) {
        if !capabilities.contains(capability) {
            return Err(Reject::MissingCapability(capability.clone()));
        }
    }
    Ok(Negotiated {
        version,
        capabilities,
    })
}

pub fn validate_welcome(hello: &Hello, welcome: &Welcome) -> Result<(), Reject> {
    if hello.expected_host != welcome.host {
        return Err(Reject::HostMismatch);
    }
    if hello.server != welcome.server {
        return Err(Reject::ControllerMismatch);
    }
    hello
        .compatibility
        .validate()
        .map_err(|_| Reject::InvalidOffer)?;
    let selected = welcome.negotiated.version;
    if !hello
        .compatibility
        .versions
        .iter()
        .any(|v| v.major == selected.major && (v.min_minor..=v.max_minor).contains(&selected.minor))
    {
        return Err(Reject::NoCommonVersion);
    }
    if !welcome
        .negotiated
        .capabilities
        .is_subset(&hello.compatibility.supported)
    {
        return Err(Reject::InvalidOffer);
    }
    for capability in &hello.compatibility.required {
        if !welcome.negotiated.capabilities.contains(capability) {
            return Err(Reject::MissingCapability(capability.clone()));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    New,
    Duplicate,
}

pub struct Controller {
    host: HostIdentity,
    server: Id,
    epoch: NonZeroU64,
    through: u64,
}

impl Controller {
    /// Install only after the socket peer and reconnect credential are authenticated.
    pub fn new(host: HostIdentity, server: Id, epoch: NonZeroU64) -> Self {
        Self {
            host,
            server,
            epoch,
            through: 0,
        }
    }

    pub fn fence(&mut self, server: Id, epoch: NonZeroU64) -> Result<(), Reject> {
        if epoch <= self.epoch {
            return Err(Reject::NonIncreasingEpoch);
        }
        self.server = server;
        self.epoch = epoch;
        self.through = 0;
        Ok(())
    }

    /// A duplicate may look up a receipt; it must never execute an operation again.
    pub fn admit(&mut self, context: &CommandContext) -> Result<Admission, Reject> {
        if context.host != self.host {
            return Err(Reject::HostMismatch);
        }
        if context.server != self.server {
            return Err(Reject::ControllerMismatch);
        }
        if context.epoch != self.epoch {
            return Err(Reject::EpochMismatch);
        }
        if context.sequence.get() <= self.through {
            return Ok(Admission::Duplicate);
        }
        let next = self
            .through
            .checked_add(1)
            .ok_or(Reject::CounterExhausted)?;
        if context.sequence.get() != next {
            return Err(Reject::CommandGap {
                expected: next,
                received: context.sequence.get(),
            });
        }
        self.through = next;
        Ok(Admission::New)
    }

    pub fn input(
        &mut self,
        ledger: &mut InputLedger,
        header: &InputHeader,
        bytes: &[u8],
        write: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> Result<InputReceipt, Reject> {
        match self.admit(&header.context)? {
            Admission::New => ledger.apply(header, bytes, write),
            Admission::Duplicate => ledger.lookup(header, bytes),
        }
    }
}

struct RememberedInput {
    receipt: InputReceipt,
    digest: [u8; 32],
    source: InputSource,
    expected_generation: Option<u64>,
}

pub struct InputLedger {
    target: Target,
    epoch: NonZeroU64,
    generation: u64,
    through: u64,
    receipts: VecDeque<RememberedInput>,
}

impl InputLedger {
    pub fn new(target: Target, epoch: NonZeroU64, generation: u64) -> Self {
        Self {
            target,
            epoch,
            generation,
            through: 0,
            receipts: VecDeque::new(),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn fence(&mut self, epoch: NonZeroU64) -> Result<(), Reject> {
        if epoch <= self.epoch {
            return Err(Reject::NonIncreasingEpoch);
        }
        self.epoch = epoch;
        self.through = 0;
        self.receipts.clear();
        Ok(())
    }

    fn identity(&self, header: &InputHeader) -> Result<(), Reject> {
        if header.target != self.target {
            return Err(Reject::TargetMismatch);
        }
        if header.context.epoch != self.epoch {
            return Err(Reject::EpochMismatch);
        }
        Ok(())
    }

    pub(super) fn lookup(
        &self,
        header: &InputHeader,
        bytes: &[u8],
    ) -> Result<InputReceipt, Reject> {
        self.identity(header)?;
        let saved = self
            .receipts
            .iter()
            .find(|r| r.receipt.key == header.context.key())
            .ok_or(Reject::ReceiptExpired)?;
        if saved.digest != <[u8; 32]>::from(Sha256::digest(bytes))
            || saved.source != header.source
            || saved.expected_generation != header.expected_generation
        {
            return Err(Reject::OperationReused);
        }
        Ok(saved.receipt.clone())
    }

    /// The ordered terminal lane holds this exclusive borrow through the PTY write.
    pub(super) fn apply(
        &mut self,
        header: &InputHeader,
        bytes: &[u8],
        write: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> Result<InputReceipt, Reject> {
        self.identity(header)?;
        if header.context.sequence.get() <= self.through {
            return self.lookup(header, bytes);
        }
        if let Some(expected) = header.expected_generation {
            if expected != self.generation {
                return Err(Reject::GenerationMismatch {
                    expected,
                    actual: self.generation,
                });
            }
        }
        let generation = if bytes.is_empty() {
            self.generation
        } else {
            self.generation
                .checked_add(1)
                .ok_or(Reject::CounterExhausted)?
        };
        let receipt = InputReceipt {
            key: header.context.key(),
            generation,
            outcome: InputOutcome::Uncertain,
        };
        self.through = header.context.sequence.get();
        self.generation = generation;
        self.receipts.push_back(RememberedInput {
            receipt,
            digest: Sha256::digest(bytes).into(),
            source: header.source,
            expected_generation: header.expected_generation,
        });
        while self.receipts.len() > RECEIPTS_RETAINED {
            self.receipts.pop_front();
        }
        // Reserve an uncertain receipt before I/O, including a write that unwinds or partially fails.
        if bytes.is_empty() || write(bytes).is_ok() {
            self.receipts.back_mut().unwrap().receipt.outcome = InputOutcome::Applied;
        }
        Ok(self.receipts.back().unwrap().receipt.clone())
    }
}

pub struct Attachment {
    checkpoint: Checkpoint,
    received: u64,
    parts: u32,
    through: u64,
    closed: bool,
}

impl Attachment {
    pub fn new(checkpoint: Checkpoint) -> Result<Self, Reject> {
        if checkpoint.bytes.get() > MAX_CHECKPOINT_BYTES {
            return Err(Reject::CheckpointTooLarge);
        }
        let through = checkpoint.cut;
        Ok(Self {
            checkpoint,
            received: 0,
            parts: 0,
            through,
            closed: false,
        })
    }

    pub fn complete(&self) -> bool {
        !self.closed && self.received == self.checkpoint.bytes.get()
    }

    pub fn part(&mut self, header: &CheckpointHeader, length: usize) -> Result<(), Reject> {
        if self.closed {
            return Err(Reject::AttachmentClosed);
        }
        let end = self.received.checked_add(length as u64);
        if header.checkpoint != self.checkpoint.id
            || header.target != self.checkpoint.target
            || header.offset != self.received
            || length == 0
            || self.complete()
            || self.parts >= MAX_CHECKPOINT_PARTS
            || end.is_none_or(|end| end > self.checkpoint.bytes.get())
        {
            self.closed = true;
            return Err(Reject::CheckpointOrder);
        }
        self.received = end.unwrap();
        self.parts += 1;
        Ok(())
    }

    pub fn output(&mut self, target: &Target, sequence: u64) -> Result<(), Reject> {
        if self.closed {
            return Err(Reject::AttachmentClosed);
        }
        let result = if !self.complete() {
            Err(Reject::CheckpointIncomplete)
        } else if *target != self.checkpoint.target {
            Err(Reject::TargetMismatch)
        } else if let Some(next) = self.through.checked_add(1) {
            if sequence != next {
                Err(Reject::OutputGap {
                    expected: next,
                    received: sequence,
                })
            } else {
                Ok(())
            }
        } else {
            Err(Reject::CounterExhausted)
        };
        if result.is_err() {
            self.closed = true;
        } else {
            self.through = sequence;
        }
        result
    }
}
