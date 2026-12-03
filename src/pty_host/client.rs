use super::{
    codec,
    control::{Attachment, validate_welcome},
    discovery,
    runtime::Info,
    wire::*,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::sync::{Arc, Mutex};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Debug)]
pub struct Lagged {
    pub targets: Vec<Target>,
    pub through: BTreeMap<Id, u64>,
}
impl std::fmt::Display for Lagged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("host output lagged; attach a fresh checkpoint")
    }
}
impl std::error::Error for Lagged {}

#[derive(Debug)]
pub struct RemoteError {
    pub code: String,
    pub detail: Option<String>,
}
impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "host {}: {}",
            self.code,
            self.detail.as_deref().unwrap_or_default()
        )
    }
}
impl std::error::Error for RemoteError {}

struct Outbound {
    bytes: Vec<u8>,
    done: oneshot::Sender<Result<(), String>>,
}

pub(crate) struct BufferPool {
    available: Mutex<Vec<Vec<u8>>>,
    entries: usize,
    byte_limit: usize,
}
impl BufferPool {
    pub(crate) fn new(entries: usize, byte_limit: usize) -> Arc<Self> {
        Arc::new(Self {
            available: Default::default(),
            entries,
            byte_limit,
        })
    }
    pub(crate) fn take(&self, bytes: usize) -> Vec<u8> {
        let rounded = bytes
            .checked_next_power_of_two()
            .unwrap_or(bytes)
            .min(MAX_CHECKPOINT_BYTES as usize + 64)
            .max(bytes);
        let mut available = self.available.lock().unwrap();
        if let Some(index) = available
            .iter()
            .enumerate()
            .filter(|(_, buffer)| buffer.capacity() >= bytes && buffer.capacity() <= rounded)
            .min_by_key(|(_, buffer)| buffer.capacity())
            .map(|(index, _)| index)
        {
            return available.swap_remove(index);
        }
        drop(available);
        Vec::with_capacity(rounded)
    }
    fn put(&self, mut bytes: Vec<u8>) {
        bytes.clear();
        let capacity = bytes.capacity();
        if capacity > self.byte_limit {
            return;
        }
        let mut evicted = Vec::with_capacity(self.entries);
        let mut available = self.available.lock().unwrap();
        let mut total: usize = available.iter().map(Vec::capacity).sum();
        while available.len() >= self.entries || total + capacity > self.byte_limit {
            let smallest = available
                .iter()
                .enumerate()
                .filter(|(_, old)| old.capacity() < capacity)
                .min_by_key(|(_, old)| old.capacity())
                .map(|(index, _)| index);
            let Some(index) = smallest else { break };
            let old = available.swap_remove(index);
            total -= old.capacity();
            evicted.push(old);
        }
        if available.len() < self.entries && total + capacity <= self.byte_limit {
            available.push(bytes);
        }
        drop(available);
        drop(evicted);
    }
    pub(crate) fn freeze(self: &Arc<Self>, bytes: Vec<u8>) -> bytes::Bytes {
        struct Owned {
            bytes: Vec<u8>,
            pool: Arc<BufferPool>,
        }
        impl AsRef<[u8]> for Owned {
            fn as_ref(&self) -> &[u8] {
                &self.bytes
            }
        }
        impl Drop for Owned {
            fn drop(&mut self) {
                self.pool.put(std::mem::take(&mut self.bytes));
            }
        }
        bytes::Bytes::from_owner(Owned {
            bytes,
            pool: self.clone(),
        })
    }
}

pub struct Snapshot {
    pub info: Info,
    pub checkpoint: Checkpoint,
    pub bytes: bytes::Bytes,
}

struct Session {
    welcome: Welcome,
    outgoing: mpsc::Sender<Outbound>,
    next: Mutex<u64>,
    replies: Mutex<BTreeMap<CommandKey, oneshot::Sender<Reply>>>,
    checkpoints: Mutex<BTreeMap<Id, mpsc::Sender<Frame>>>,
    attaching: Mutex<BTreeMap<Id, Arc<tokio::sync::Mutex<()>>>>,
    cuts: Mutex<BTreeMap<Id, u64>>,
    lagged: Mutex<BTreeMap<Id, (Target, u64)>>,
    error: Mutex<Option<String>>,
    stop: watch::Sender<bool>,
    reads: Arc<tokio::sync::Semaphore>,
    backfill: Arc<tokio::sync::Semaphore>,
    buffers: Arc<BufferPool>,
}

#[derive(Clone)]
pub struct Rpc(Arc<Session>);

pub struct Pending {
    key: CommandKey,
    session: Arc<Session>,
    written: oneshot::Receiver<Result<(), String>>,
    response: oneshot::Receiver<Reply>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.session.replies.lock().unwrap().remove(&self.key);
    }
}

impl Pending {
    pub async fn finish(mut self) -> Result<Reply> {
        (&mut self.written)
            .await
            .context("host writer ended")?
            .map_err(anyhow::Error::msg)?;
        let reply = (&mut self.response)
            .await
            .context("host connection ended")?;
        if let Reply::Error { code, detail, .. } = reply {
            return Err(RemoteError { code, detail }.into());
        }
        Ok(reply)
    }
    pub async fn value(self) -> Result<Value> {
        let Reply::Ok { data, .. } = self.finish().await? else {
            bail!("unexpected host reply")
        };
        Ok(data)
    }
    pub async fn receipt(self) -> Result<InputReceipt> {
        let result = async {
            let Reply::Input { receipt, .. } = self.finish().await? else {
                bail!("unexpected input receipt")
            };
            Ok(receipt)
        }
        .await;
        uncertain(result)
    }
}

fn uncertain<T>(result: Result<T>) -> Result<T> {
    result.map_err(|error| {
        if error.is::<RemoteError>() {
            error
        } else {
            error.context("input outcome uncertain; do not retry")
        }
    })
}

fn failed(session: &Session, error: String) {
    session.error.lock().unwrap().get_or_insert(error);
    session.replies.lock().unwrap().clear();
    session.checkpoints.lock().unwrap().clear();
    session.stop.send_replace(true);
}

async fn receive(
    session: Arc<Session>,
    mut reader: impl tokio::io::AsyncRead + Unpin,
    events: mpsc::Sender<Frame>,
) {
    let mut stop = session.stop.subscribe();
    loop {
        let frame = tokio::select! {
            _ = stop.changed() => break,
            frame = codec::read(&mut reader) => frame,
        };
        match frame {
            Ok(Some(Frame::Control(Control::Reply(reply)))) => {
                let key = match &reply {
                    Reply::Ok { key, .. } | Reply::Error { key, .. } | Reply::Input { key, .. } => {
                        *key
                    }
                };
                if let Some(answer) = session.replies.lock().unwrap().remove(&key) {
                    let _ = answer.send(reply);
                }
            }
            Ok(Some(frame @ (Frame::Checkpoint(..) | Frame::Control(Control::Checkpoint(_))))) => {
                let target = match &frame {
                    Frame::Checkpoint(header, _) => &header.target,
                    Frame::Control(Control::Checkpoint(header)) => &header.target,
                    _ => unreachable!(),
                };
                let sender = session
                    .checkpoints
                    .lock()
                    .unwrap()
                    .get(&target.terminal)
                    .cloned();
                if let Some(sender) = sender {
                    tokio::select! { _ = stop.changed() => break, _ = sender.send(frame) => {} }
                }
            }
            Ok(Some(frame)) => {
                let target = match &frame {
                    Frame::Output(header, _) => Some((header.target.clone(), header.sequence)),
                    Frame::Control(Control::Event(
                        Event::Exit {
                            target, sequence, ..
                        }
                        | Event::Paused {
                            target, sequence, ..
                        }
                        | Event::Observations {
                            target, sequence, ..
                        },
                    )) => Some((target.clone(), *sequence)),
                    _ => None,
                };
                if let Some((target, sequence)) = target {
                    if events.try_send(frame).is_err() {
                        session
                            .lagged
                            .lock()
                            .unwrap()
                            .insert(target.terminal.clone(), (target, sequence));
                    }
                }
            }
            Ok(None) => {
                failed(&session, "host connection closed".into());
                break;
            }
            Err(error) => {
                failed(&session, error.to_string());
                break;
            }
        }
    }
}

impl Rpc {
    pub fn error(&self) -> Option<String> {
        self.0.error.lock().unwrap().clone()
    }
    fn start(&self, frame: impl FnOnce(CommandContext) -> Frame) -> Result<Pending> {
        if let Some(error) = self.0.error.lock().unwrap().clone() {
            bail!("{error}")
        }
        // One short, non-I/O critical section assigns and enqueues every ordered
        // command. Waiting for any reply never holds this lane.
        let mut next = self.0.next.lock().unwrap();
        let context = CommandContext {
            host: self.0.welcome.host.clone(),
            server: self.0.welcome.server.clone(),
            epoch: self.0.welcome.epoch,
            sequence: std::num::NonZeroU64::new(*next)
                .context("host command sequence exhausted")?,
        };
        let key = context.key();
        let bytes = codec::encode(&frame(context))?;
        let following = next
            .checked_add(1)
            .context("host command sequence exhausted")?;
        let (done, written) = oneshot::channel();
        let (answer, response) = oneshot::channel();
        self.0.replies.lock().unwrap().insert(key, answer);
        if let Err(error) = self.0.outgoing.try_send(Outbound { bytes, done }) {
            self.0.replies.lock().unwrap().remove(&key);
            bail!("host control writer unavailable: {error}");
        }
        *next = following;
        Ok(Pending {
            key,
            session: self.0.clone(),
            written,
            response,
        })
    }

    pub fn begin(&self, command: Command) -> Result<Pending> {
        self.start(|context| Frame::Control(Control::Request(Request { context, command })))
    }

    pub fn begin_input(
        &self,
        target: Target,
        source: InputSource,
        expected_generation: Option<u64>,
        bytes: Vec<u8>,
    ) -> Result<Pending> {
        uncertain(self.start(|context| {
            Frame::Input(
                InputHeader {
                    context,
                    target,
                    source,
                    expected_generation,
                },
                bytes,
            )
        }))
    }

    pub async fn request(&self, command: Command) -> Result<Value> {
        self.begin(command)?.value().await
    }

    pub async fn read(&self, command: Command) -> Result<Value> {
        let live = matches!(
            &command,
            Command::List | Command::ReadScreen { history: 0, .. }
        );
        let _permit = if live {
            self.0.reads.acquire().await?
        } else {
            self.0.backfill.acquire().await?
        };
        self.request(command).await
    }

    pub async fn input(
        &self,
        target: Target,
        source: InputSource,
        expected_generation: Option<u64>,
        bytes: Vec<u8>,
    ) -> Result<InputReceipt> {
        let _profile = super::profile::scope!("client_input", Some(target.terminal.as_str()));
        let sending = super::profile::scope!("client_input_send", Some(target.terminal.as_str()));
        let pending = self.begin_input(target, source, expected_generation, bytes)?;
        drop(sending);
        let _receiving = super::profile::scope!("client_receipt_wait", None);
        pending.receipt().await
    }

    async fn checkpoint(
        &self,
        command: Command,
        target: Target,
        prefix: Option<fn(&Info) -> Vec<u8>>,
    ) -> Result<Snapshot> {
        let gate = self
            .0
            .attaching
            .lock()
            .unwrap()
            .entry(target.terminal.clone())
            .or_default()
            .clone();
        let _gate = gate.lock().await;
        let (sender, mut receiver) = mpsc::channel(4);
        self.0
            .checkpoints
            .lock()
            .unwrap()
            .insert(target.terminal.clone(), sender);
        struct Registration {
            session: Arc<Session>,
            terminal: Id,
        }
        impl Drop for Registration {
            fn drop(&mut self) {
                self.session
                    .checkpoints
                    .lock()
                    .unwrap()
                    .remove(&self.terminal);
            }
        }
        let _registration = Registration {
            session: self.0.clone(),
            terminal: target.terminal.clone(),
        };
        let data = self.read(command).await?;
        let info: Info = serde_json::from_value(data["info"].clone())?;
        ensure!(
            info.target == target,
            "host attachment metadata identity changed"
        );
        let expected: Checkpoint = serde_json::from_value(data["checkpoint"].clone())?;
        Attachment::new(expected.clone())?;
        let prefix = prefix.map_or_else(Vec::new, |prefix| prefix(&info));
        ensure!(
            prefix.len() <= 64,
            "checkpoint presentation prefix exceeds limit"
        );
        let size = usize::try_from(expected.bytes.get())?
            .checked_add(prefix.len())
            .context("checkpoint allocation overflow")?;
        let mut bytes = self.0.buffers.take(size);
        bytes.extend_from_slice(&prefix);
        let mut tracker = None;
        loop {
            match receiver.recv().await.context("host checkpoint ended")? {
                Frame::Control(Control::Checkpoint(checkpoint)) if checkpoint.id == expected.id => {
                    ensure!(
                        checkpoint == expected && checkpoint.target == target,
                        "checkpoint identity changed"
                    );
                    tracker = Some(Attachment::new(checkpoint)?);
                }
                Frame::Checkpoint(header, part) if header.checkpoint == expected.id => {
                    let tracker = tracker
                        .as_mut()
                        .context("checkpoint part before its header")?;
                    tracker.part(&header, part.len())?;
                    bytes.extend_from_slice(&part);
                    if tracker.complete() {
                        self.0
                            .cuts
                            .lock()
                            .unwrap()
                            .insert(target.terminal.clone(), expected.cut);
                        return Ok(Snapshot {
                            info,
                            checkpoint: expected,
                            bytes: self.0.buffers.freeze(bytes),
                        });
                    }
                }
                _ => bail!("checkpoint identity changed"),
            }
        }
    }

    pub async fn attach_presentation(
        &self,
        target: Target,
        prefix: fn(&Info) -> Vec<u8>,
    ) -> Result<Snapshot> {
        let snapshot = self
            .checkpoint(
                Command::AttachCanonical {
                    target: target.clone(),
                },
                target,
                Some(prefix),
            )
            .await?;
        ensure!(
            snapshot.checkpoint.grid == snapshot.info.grid,
            "canonical attachment grid changed"
        );
        Ok(snapshot)
    }
    pub async fn attach_canonical(&self, target: Target) -> Result<Snapshot> {
        let _profile = super::profile::scope!("client_attach", Some(target.terminal.as_str()));
        let snapshot = self
            .checkpoint(
                Command::AttachCanonical {
                    target: target.clone(),
                },
                target,
                None,
            )
            .await?;
        ensure!(
            snapshot.checkpoint.grid == snapshot.info.grid,
            "canonical attachment grid changed"
        );
        Ok(snapshot)
    }
}

pub struct Client {
    pub welcome: Welcome,
    rpc: Rpc,
    incoming: mpsc::Receiver<Frame>,
    buffered: VecDeque<Frame>,
}

impl Client {
    pub async fn connect(manifest: &discovery::Manifest, server: Id) -> Result<Self> {
        let credential = discovery::read_credential(&manifest.directory)?;
        Self::connect_with(manifest, server, credential, Compatibility::v1()).await
    }

    pub async fn connect_with(
        manifest: &discovery::Manifest,
        server: Id,
        credential: Credential,
        compatibility: Compatibility,
    ) -> Result<Self> {
        ensure!(
            manifest.socket == manifest.directory.join("host.sock"),
            "host socket path mismatch"
        );
        let metadata = std::fs::symlink_metadata(&manifest.socket)?;
        ensure!(
            metadata.file_type().is_socket()
                && metadata.uid() == unsafe { libc::geteuid() }
                && metadata.permissions().mode() & 0o077 == 0,
            "host socket is not private and owned"
        );
        let mut stream =
            UnixStream::connect(discovery::socket_address(&manifest.directory)?).await?;
        ensure!(
            stream.peer_cred()?.uid() == unsafe { libc::geteuid() },
            "host peer uid mismatch"
        );
        let hello = Hello {
            expected_host: manifest.identity.clone(),
            server,
            compatibility,
            credential,
        };
        codec::write(&mut stream, &Frame::Control(Control::Hello(hello.clone()))).await?;
        let Some(Frame::Control(Control::Welcome(welcome))) =
            tokio::time::timeout(std::time::Duration::from_secs(10), codec::read(&mut stream))
                .await??
        else {
            bail!("host rejected handshake")
        };
        validate_welcome(&hello, &welcome)?;
        let output = if welcome
            .negotiated
            .capabilities
            .contains("separate-output-v1")
        {
            let mut output =
                UnixStream::connect(discovery::socket_address(&manifest.directory)?).await?;
            ensure!(
                output.peer_cred()?.uid() == unsafe { libc::geteuid() },
                "host output peer uid mismatch"
            );
            codec::write(
                &mut output,
                &Frame::Control(Control::OutputHello(OutputHello {
                    hello: hello.clone(),
                    epoch: welcome.epoch,
                })),
            )
            .await?;
            let Some(Frame::Control(Control::Welcome(bound))) =
                tokio::time::timeout(std::time::Duration::from_secs(10), codec::read(&mut output))
                    .await??
            else {
                bail!("host rejected output binding")
            };
            validate_welcome(&hello, &bound)?;
            ensure!(
                bound.epoch == welcome.epoch && bound.negotiated == welcome.negotiated,
                "output controller changed"
            );
            Some(output)
        } else {
            None
        };
        let (reader, mut writer) = stream.into_split();
        let (outgoing, mut outgoing_rx) = mpsc::channel::<Outbound>(64);
        let (events, incoming) = mpsc::channel(128);
        let (stop, _) = watch::channel(false);
        let session = Arc::new(Session {
            welcome: welcome.clone(),
            outgoing,
            next: Mutex::new(1),
            replies: Default::default(),
            checkpoints: Default::default(),
            attaching: Default::default(),
            cuts: Default::default(),
            lagged: Default::default(),
            error: Default::default(),
            stop,
            reads: Arc::new(tokio::sync::Semaphore::new(8)),
            backfill: Arc::new(tokio::sync::Semaphore::new(2)),
            buffers: BufferPool::new(2, 32 * 1024 * 1024),
        });
        tokio::spawn(receive(session.clone(), reader, events.clone()));
        if let Some(output) = output {
            tokio::spawn(receive(session.clone(), output, events));
        }
        let mut writer_stop = session.stop.subscribe();
        let writing = session.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            loop {
                let packet = tokio::select! { _ = writer_stop.changed() => break, packet = outgoing_rx.recv() => packet };
                let Some(packet) = packet else { break };
                let result = tokio::select! {
                    _ = writer_stop.changed() => Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "host client closed")),
                    result = async { writer.write_all(&packet.bytes).await?; writer.flush().await } => result,
                };
                match result {
                    Ok(()) => {
                        let _ = packet.done.send(Ok(()));
                    }
                    Err(error) => {
                        let message = error.to_string();
                        failed(&writing, message.clone());
                        let _ = packet.done.send(Err(message));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            welcome,
            rpc: Rpc(session),
            incoming,
            buffered: VecDeque::new(),
        })
    }

    pub fn rpc(&self) -> Rpc {
        self.rpc.clone()
    }
    pub async fn request(&mut self, command: Command) -> Result<Value> {
        self.rpc.request(command).await
    }
    pub async fn input(
        &mut self,
        target: Target,
        source: InputSource,
        expected_generation: Option<u64>,
        bytes: Vec<u8>,
    ) -> Result<InputReceipt> {
        self.rpc
            .input(target, source, expected_generation, bytes)
            .await
    }
    pub async fn attach(&mut self, target: Target, view: Grid) -> Result<Snapshot> {
        self.rpc
            .checkpoint(
                Command::Attach {
                    target: target.clone(),
                    view,
                },
                target,
                None,
            )
            .await
    }
    pub async fn attach_canonical(&mut self, target: Target) -> Result<Snapshot> {
        self.rpc.attach_canonical(target).await
    }

    pub async fn next_event(&mut self) -> Result<Frame> {
        let lagged = {
            let active = self.rpc.0.checkpoints.lock().unwrap();
            let cuts = self.rpc.0.cuts.lock().unwrap();
            let mut lost = self.rpc.0.lagged.lock().unwrap();
            lost.retain(|id, (_, through)| !cuts.get(id).is_some_and(|cut| cut >= through));
            let ready: Vec<_> = lost
                .keys()
                .filter(|id| !active.contains_key(*id))
                .cloned()
                .collect();
            ready
                .into_iter()
                .filter_map(|id| lost.remove(&id))
                .collect::<Vec<_>>()
        };
        if !lagged.is_empty() {
            return Err(Lagged {
                targets: lagged.iter().map(|(target, _)| target.clone()).collect(),
                through: lagged
                    .into_iter()
                    .map(|(target, through)| (target.terminal, through))
                    .collect(),
            }
            .into());
        }
        loop {
            let frame = if let Some(frame) = self.buffered.pop_front() {
                frame
            } else {
                self.incoming
                    .recv()
                    .await
                    .context("host connection ended")?
            };
            let (target, sequence) = match &frame {
                Frame::Output(h, _) => (&h.target, h.sequence),
                Frame::Control(Control::Event(
                    Event::Exit {
                        target, sequence, ..
                    }
                    | Event::Paused {
                        target, sequence, ..
                    }
                    | Event::Observations {
                        target, sequence, ..
                    },
                )) => (target, *sequence),
                _ => continue,
            };
            if self
                .rpc
                .0
                .cuts
                .lock()
                .unwrap()
                .get(&target.terminal)
                .is_some_and(|cut| sequence <= *cut)
            {
                continue;
            }
            return Ok(frame);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.rpc.0.stop.send_replace(true);
        failed(&self.rpc.0, "host client closed".into());
    }
}

// Full presentations supersede older cuts. Keeping them outside the ordinary
// tail ring prevents a stalled viewer from retaining a ringful of large models.
struct CheckpointEvent<T> {
    index: u64,
    event: T,
    history_before: Option<u64>,
}
struct EventState<T> {
    next: u64,
    ring: VecDeque<(u64, T, usize)>,
    bytes: usize,
    checkpoint: Option<CheckpointEvent<T>>,
    receivers: usize,
    closed: bool,
}
struct EventLog<T> {
    state: Mutex<EventState<T>>,
    changed: tokio::sync::Notify,
    capacity: usize,
    byte_limit: usize,
    weight: fn(&T) -> usize,
}
struct Publishing<T>(Arc<EventLog<T>>);
impl<T> Drop for Publishing<T> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().closed = true;
        self.0.changed.notify_waiters();
    }
}
#[derive(Clone)]
pub struct LatestSender<T>(Arc<Publishing<T>>);

pub enum EventReceiver<T: Clone> {
    Broadcast(tokio::sync::broadcast::Receiver<T>),
    Latest(LatestReceiver<T>),
}
pub struct LatestReceiver<T> {
    log: Arc<EventLog<T>>,
    next: u64,
}
impl<T> Drop for LatestReceiver<T> {
    fn drop(&mut self) {
        let mut state = self.log.state.lock().unwrap();
        state.receivers -= 1;
        if state.receivers == 0 {
            state.checkpoint = None;
            state.ring.clear();
            state.bytes = 0;
        }
    }
}
impl<T: Clone> From<tokio::sync::broadcast::Receiver<T>> for EventReceiver<T> {
    fn from(receiver: tokio::sync::broadcast::Receiver<T>) -> Self {
        Self::Broadcast(receiver)
    }
}
impl<T: Clone> LatestSender<T> {
    pub fn new(capacity: usize, byte_limit: usize, weight: fn(&T) -> usize) -> Self {
        Self(Arc::new(Publishing(Arc::new(EventLog {
            state: Mutex::new(EventState {
                next: 0,
                ring: VecDeque::new(),
                bytes: 0,
                checkpoint: None,
                receivers: 0,
                closed: false,
            }),
            changed: Default::default(),
            capacity,
            byte_limit,
            weight,
        }))))
    }
    pub fn subscribe(&self) -> EventReceiver<T> {
        EventReceiver::latest(self.0.0.clone())
    }
    pub fn send(&self, event: T) -> Result<usize, ()> {
        self.publish(event, false, None)
    }
    pub fn checkpoint(&self, event: T) -> Result<usize, ()> {
        self.publish(event, true, None)
    }
    pub fn checkpoint_with_history(&self, event: T, history_before: u64) -> Result<usize, ()> {
        self.publish(event, true, Some(history_before))
    }
    fn publish(
        &self,
        event: T,
        checkpoint: bool,
        history_before: Option<u64>,
    ) -> Result<usize, ()> {
        let log = &self.0.0;
        let mut state = log.state.lock().unwrap();
        let index = state.next;
        state.next = state
            .next
            .checked_add(1)
            .expect("terminal event sequence exhausted");
        let receivers = state.receivers;
        if checkpoint {
            state.ring.clear();
            state.bytes = 0;
            state.checkpoint = (receivers > 0).then_some(CheckpointEvent {
                index,
                event,
                history_before,
            });
        } else if receivers > 0 {
            let bytes = (log.weight)(&event);
            state.bytes += bytes;
            state.ring.push_back((index, event, bytes));
            while state.ring.len() > log.capacity || state.bytes > log.byte_limit {
                let (_, _, bytes) = state.ring.pop_front().unwrap();
                state.bytes -= bytes;
            }
        }
        drop(state);
        log.changed.notify_waiters();
        if receivers == 0 {
            Err(())
        } else {
            Ok(receivers)
        }
    }
}
impl<T: Clone> EventReceiver<T> {
    fn latest(log: Arc<EventLog<T>>) -> Self {
        let next = {
            let mut state = log.state.lock().unwrap();
            state.receivers += 1;
            state.next
        };
        Self::Latest(LatestReceiver { log, next })
    }
    pub fn resubscribe(&self) -> Self {
        match self {
            Self::Broadcast(receiver) => Self::Broadcast(receiver.resubscribe()),
            Self::Latest(receiver) => Self::latest(receiver.log.clone()),
        }
    }
    pub fn len(&self) -> usize {
        match self {
            Self::Broadcast(receiver) => receiver.len(),
            Self::Latest(receiver) => receiver
                .log
                .state
                .lock()
                .unwrap()
                .next
                .saturating_sub(receiver.next)
                .try_into()
                .unwrap_or(usize::MAX),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn try_recv(
        &mut self,
    ) -> std::result::Result<T, tokio::sync::broadcast::error::TryRecvError> {
        if let Self::Broadcast(receiver) = self {
            return receiver.try_recv();
        }
        self.try_recv_with_history().map(|(event, _)| event)
    }
    pub fn try_recv_with_history(
        &mut self,
    ) -> std::result::Result<(T, Option<u64>), tokio::sync::broadcast::error::TryRecvError> {
        use tokio::sync::broadcast::error::TryRecvError;
        match self {
            Self::Broadcast(receiver) => receiver.try_recv().map(|event| (event, None)),
            Self::Latest(receiver) => {
                let state = receiver.log.state.lock().unwrap();
                let oldest = state
                    .ring
                    .front()
                    .map_or(state.next, |(index, _, _)| *index);
                if let Some(checkpoint) = &state.checkpoint {
                    if receiver.next <= checkpoint.index && oldest == checkpoint.index + 1 {
                        receiver.next = checkpoint.index + 1;
                        return Ok((checkpoint.event.clone(), checkpoint.history_before));
                    }
                }
                if receiver.next < oldest {
                    let lost = oldest - receiver.next;
                    receiver.next = oldest;
                    return Err(TryRecvError::Lagged(lost));
                }
                if let Some((_, event, _)) = state
                    .ring
                    .iter()
                    .find(|(index, _, _)| *index == receiver.next)
                {
                    receiver.next += 1;
                    return Ok((event.clone(), None));
                }
                if state.closed {
                    Err(TryRecvError::Closed)
                } else {
                    Err(TryRecvError::Empty)
                }
            }
        }
    }
    pub async fn recv(
        &mut self,
    ) -> std::result::Result<T, tokio::sync::broadcast::error::RecvError> {
        if let Self::Broadcast(receiver) = self {
            return receiver.recv().await;
        }
        self.recv_with_history().await.map(|(event, _)| event)
    }
    pub async fn recv_with_history(
        &mut self,
    ) -> std::result::Result<(T, Option<u64>), tokio::sync::broadcast::error::RecvError> {
        use tokio::sync::broadcast::error::{RecvError, TryRecvError};
        if let Self::Broadcast(receiver) = self {
            return receiver.recv().await.map(|event| (event, None));
        }
        loop {
            let log = match self {
                Self::Latest(receiver) => receiver.log.clone(),
                _ => unreachable!(),
            };
            let notified = log.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.try_recv_with_history() {
                Ok(event) => return Ok(event),
                Err(TryRecvError::Closed) => return Err(RecvError::Closed),
                Err(TryRecvError::Lagged(lost)) => return Err(RecvError::Lagged(lost)),
                Err(TryRecvError::Empty) => notified.await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{runtime, server::Server};
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    #[tokio::test]
    async fn a_stalled_viewer_retains_only_the_latest_queued_model_and_its_tail() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Model {
            generation: usize,
            _bytes: Vec<u8>,
            live: Arc<AtomicUsize>,
        }
        impl Drop for Model {
            fn drop(&mut self) {
                self.live.fetch_sub(1, Ordering::Relaxed);
            }
        }
        #[derive(Clone)]
        enum Event {
            Model(Arc<Model>),
            Byte(u8),
        }
        let live = Arc::new(AtomicUsize::new(0));
        let make = |generation| {
            live.fetch_add(1, Ordering::Relaxed);
            Event::Model(Arc::new(Model {
                generation,
                _bytes: vec![0; 64 * 1024],
                live: live.clone(),
            }))
        };
        let sender = LatestSender::new(128, 2 * 1024 * 1024, |event| match event {
            Event::Model(model) => model._bytes.len(),
            Event::Byte(_) => 1,
        });
        let mut viewer = sender.subscribe();
        sender.checkpoint(make(0)).unwrap();
        let first = viewer.recv().await.unwrap();
        for generation in 1..=256 {
            sender.checkpoint(make(generation)).unwrap();
            for byte in 1..=4 {
                sender.send(Event::Byte(byte)).unwrap();
            }
            assert_eq!(
                live.load(Ordering::Relaxed),
                2,
                "one model being sent and one latest queued model"
            );
        }
        let latest = viewer.recv().await.unwrap();
        let Event::Model(model) = &latest else {
            panic!("latest model must precede its tail")
        };
        assert_eq!(model.generation, 256);
        for expected in 1..=4 {
            let Event::Byte(byte) = viewer.recv().await.unwrap() else {
                panic!("expected ordered live tail")
            };
            assert_eq!(byte, expected);
        }
        drop(first);
        assert_eq!(live.load(Ordering::Relaxed), 1);
        drop(latest);
        drop(viewer);
        assert_eq!(live.load(Ordering::Relaxed), 0);
        let mut closing = sender.subscribe();
        drop(sender);
        assert!(matches!(
            crate::test_wait::timeout(closing.recv()).await.unwrap(),
            Err(tokio::sync::broadcast::error::RecvError::Closed)
        ));
    }

    #[test]
    fn transfer_buffers_return_only_after_the_last_reader_and_keep_a_bounded_cache() {
        let pool = BufferPool::new(2, 64 * 1024);
        let mut first = pool.take(1024);
        first.resize(1024, b'a');
        let first = pool.freeze(first);
        let held = first.clone();
        drop(first);
        let mut second = pool.take(1024);
        second.resize(1024, b'b');
        let second = pool.freeze(second);
        assert!(held.iter().all(|byte| *byte == b'a'));
        assert!(second.iter().all(|byte| *byte == b'b'));
        drop(held);
        drop(second);
        for size in [500, 1000, 2000, 4000, 8000, 16000, 32000, 65536] {
            let mut bytes = pool.take(size);
            bytes.resize(size, b'x');
            drop(pool.freeze(bytes));
            let cached = pool.available.lock().unwrap();
            assert!(cached.len() <= 2);
            assert!(cached.iter().map(Vec::capacity).sum::<usize>() <= 64 * 1024);
        }
        assert_eq!(pool.available.lock().unwrap()[0].capacity(), 64 * 1024);
    }

    struct Fixture {
        root: PathBuf,
        runtime: Arc<runtime::Runtime>,
        serving: tokio::task::JoinHandle<()>,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "treadle-input-lane-{}",
                runtime::new_id().unwrap().as_str()
            ));
            crate::fixture_cleanup::create_fixture_dir(&root).unwrap();
            let identity = HostIdentity {
                machine: Id::new("machine").unwrap(),
                host: Id::new("host").unwrap(),
            };
            let directory = root.join("host");
            let runtime = runtime::Runtime::new(identity, &directory).unwrap();
            runtime::private_write(&directory, "credential", |file| {
                use std::io::Write;
                file.write_all(discovery::credential()?.expose().as_bytes())?;
                Ok(())
            })
            .unwrap();
            let server = Server::bind(runtime.clone()).unwrap();
            let serving = tokio::spawn(async move {
                server.serve().await.unwrap();
            });
            Self {
                root,
                runtime,
                serving,
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.serving.abort();
            let runtime = self.runtime.clone();
            std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(runtime.shutdown())
                    .unwrap();
            })
            .join()
            .unwrap();
            crate::fixture_cleanup::cleanup_fixture(&self.root).unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn receipts_and_ordered_mutations_complete_while_checkpoint_consumption_is_stalled() {
        let fixture = Fixture::new();
        let manifest = discovery::read_manifest(&fixture.runtime.directory).unwrap();
        let client = Client::connect(&manifest, Id::new("controller").unwrap())
            .await
            .unwrap();
        assert!(
            client
                .welcome
                .negotiated
                .capabilities
                .contains("separate-output-v1")
        );
        let rpc = client.rpc();
        rpc.request(Command::Configure {
            settings: [("scrollback_lines".into(), serde_json::json!(100000))].into(),
        })
        .await
        .unwrap();
        let info: Info = serde_json::from_value(rpc.request(Command::Create {
            nonce: Id::new("once").unwrap(), kind: TerminalKind::Shell,
            owner: Owner { tenant: Id::new("project").unwrap(), workspace: Id::new("root").unwrap() },
            launch: Launch {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "stty -echo; yes 'history-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx' | head -n 40000; touch ready; IFS= read -r first; IFS= read -r second; printf '%s,%s' \"$first\" \"$second\" > accepted; exec sleep 30".into()],
                cwd: fixture.root.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into())],
                grid: Grid { rows: 27.try_into().unwrap(), cols: 91.try_into().unwrap() },
            },
        }).await.unwrap()).unwrap();
        crate::test_wait::timeout(async {
            while !tokio::fs::try_exists(fixture.root.join("ready"))
                .await
                .unwrap()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // The decoder fills this bounded queue, then stops reading the output
        // socket. The control reader must continue accepting input receipts.
        let (parts, held) = mpsc::channel(4);
        rpc.0
            .checkpoints
            .lock()
            .unwrap()
            .insert(info.target.terminal.clone(), parts);
        let checkpoint = rpc
            .request(Command::AttachCanonical {
                target: info.target.clone(),
            })
            .await
            .unwrap();
        let bytes = checkpoint["checkpoint"]["bytes"].as_u64().unwrap();
        assert!(bytes > 2 * 1024 * 1024);
        crate::test_wait::timeout(async {
            while held.len() != 4 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // test-wait: bound input latency while checkpoint I/O stays deliberately blocked.
        let first = tokio::time::timeout(
            Duration::from_millis(250),
            rpc.input(
                info.target.clone(),
                InputSource::Human,
                None,
                b"first\r".to_vec(),
            ),
        )
        .await
        .expect("receipt queued behind the stalled checkpoint")
        .unwrap();
        assert_eq!(first.outcome, InputOutcome::Applied);
        let grid = Grid {
            rows: 30.try_into().unwrap(),
            cols: 100.try_into().unwrap(),
        };
        let resized: Info = serde_json::from_value(
            // test-wait: an ordered mutation must not wait for the blocked checkpoint.
            tokio::time::timeout(
                Duration::from_millis(250),
                rpc.request(Command::Resize {
                    target: info.target.clone(),
                    grid,
                }),
            )
            .await
            .expect("mutation queued behind output")
            .unwrap(),
        )
        .unwrap();
        assert_eq!(resized.grid, grid);
        // test-wait: the second receipt must also finish without releasing checkpoint I/O.
        let second = tokio::time::timeout(
            Duration::from_millis(250),
            rpc.input(
                info.target.clone(),
                InputSource::Human,
                Some(first.generation),
                b"second\r".to_vec(),
            ),
        )
        .await
        .expect("second receipt queued behind output")
        .unwrap();
        assert_eq!(second.outcome, InputOutcome::Applied);
        assert_eq!(second.generation, first.generation + 1);
        crate::test_wait::timeout(async {
            while tokio::fs::read(fixture.root.join("accepted"))
                .await
                .unwrap_or_default()
                != b"first,second"
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            held.len(),
            4,
            "the checkpoint remained stalled throughout both input receipts"
        );
        rpc.0
            .checkpoints
            .lock()
            .unwrap()
            .remove(&info.target.terminal);
        drop(held);
        drop(rpc);
        drop(client);
    }
}
