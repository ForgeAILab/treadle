use super::{
    codec,
    control::{Admission, Controller, negotiate},
    discovery, engine,
    runtime::{self, Runtime},
    wire::*,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{RwLock, Semaphore, mpsc, oneshot, watch};

struct Packet {
    frame: Frame,
    flushed: Option<oneshot::Sender<()>>,
}
type Sender = mpsc::Sender<Packet>;
type Subscriptions = Arc<Mutex<BTreeMap<Id, tokio::task::JoinHandle<()>>>>;

struct OutputBinding {
    welcome: Welcome,
    receiver: Option<mpsc::Receiver<Packet>>,
}

async fn write_packets(
    mut writer: impl tokio::io::AsyncWrite + Unpin,
    mut packets: mpsc::Receiver<Packet>,
    mut changed: watch::Receiver<Option<std::num::NonZeroU64>>,
    epoch: std::num::NonZeroU64,
) {
    loop {
        tokio::select! {
            biased;
            result = changed.changed() => {
                if result.is_err() || *changed.borrow() != Some(epoch) { break; }
            }
            packet = packets.recv() => {
                let Some(packet) = packet else { break };
                if !matches!(tokio::time::timeout(Duration::from_secs(5), codec::write(&mut writer, &packet.frame)).await, Ok(Ok(()))) { break; }
                if let Frame::Control(Control::Reply(Reply::Input { key, .. })) = &packet.frame {
                    super::profile::point("host_receipt_written", None, key.sequence.get() as usize);
                }
                if let Some(done) = packet.flushed { let _ = done.send(()); }
            }
        }
    }
}

fn read_only(command: &Command) -> bool {
    matches!(
        command,
        Command::List
            | Command::ReadScreen { .. }
            | Command::ReadHistory { .. }
            | Command::Attach { .. }
            | Command::AttachCanonical { .. }
            | Command::Export { .. }
    )
}

fn bulk_reply(command: &Command) -> bool {
    match command {
        Command::Attach { .. }
        | Command::AttachCanonical { .. }
        | Command::Export { .. }
        | Command::ReadHistory { .. } => true,
        Command::ReadScreen { history, .. } => *history > 0,
        _ => false,
    }
}

enum Barrier {
    Read {
        _guard: tokio::sync::OwnedRwLockReadGuard<()>,
    },
    Write {
        _guard: tokio::sync::OwnedRwLockWriteGuard<()>,
    },
}

fn command_target(command: &Command) -> Option<&Target> {
    match command {
        Command::Attach { target, .. }
        | Command::AttachCanonical { target }
        | Command::ReadScreen { target, .. }
        | Command::ReadHistory { target, .. }
        | Command::Export { target, .. }
        | Command::Resize { target, .. }
        | Command::Pause { target }
        | Command::Resume { target }
        | Command::ResetModes { target }
        | Command::Stop { target }
        | Command::Kill { target }
        | Command::BindSession { target, .. } => Some(target),
        _ => None,
    }
}

async fn send(tx: &Sender, frame: Frame, flush: bool) -> Result<()> {
    let (done, receiver) = oneshot::channel();
    tx.send(Packet {
        frame,
        flushed: flush.then_some(done),
    })
    .await
    .map_err(|_| anyhow::anyhow!("host connection closed"))?;
    if flush {
        tokio::time::timeout(Duration::from_secs(5), receiver).await??;
    }
    Ok(())
}

async fn reply(tx: &Sender, response: Reply, flush: bool) -> Result<()> {
    let frame = Frame::Control(Control::Reply(response));
    if codec::encode(&frame).is_err() {
        let Frame::Control(Control::Reply(response)) = frame else {
            unreachable!()
        };
        let key = match response {
            Reply::Ok { key, .. } | Reply::Error { key, .. } | Reply::Input { key, .. } => key,
        };
        return send(
            tx,
            Frame::Control(Control::Reply(Reply::Error {
                key,
                code: "response_too_large".into(),
                detail: None,
            })),
            flush,
        )
        .await;
    }
    send(tx, frame, flush).await
}

pub struct Server {
    pub runtime: Arc<Runtime>,
    listener: UnixListener,
    credential: Credential,
    manifest: discovery::Manifest,
    _lock: File,
    controller: Mutex<Option<Controller>>,
    output: Mutex<Option<OutputBinding>>,
    input: std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>,
    epoch: watch::Sender<Option<std::num::NonZeroU64>>,
    operations: Arc<RwLock<()>>,
    peers: Arc<Semaphore>,
    retiring: AtomicBool,
    quit: tokio::sync::Notify,
}

impl Server {
    pub fn bind(runtime: Arc<Runtime>) -> Result<Arc<Self>> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(runtime.directory.join("host.lock"))?;
        ensure!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            "host incarnation is already running"
        );
        ensure!(
            !runtime.directory.join("host.json").exists(),
            "host incarnation already has a manifest; do not adopt it"
        );
        let credential = discovery::read_credential(&runtime.directory)?;
        let manifest = discovery::manifest(runtime.identity.clone(), runtime.directory.clone())?;
        let listener = UnixListener::bind(discovery::socket_address(&manifest.directory)?)?;
        std::fs::set_permissions(&manifest.socket, std::fs::Permissions::from_mode(0o600))?;
        runtime::private_write(&runtime.directory, "host.json", |file| {
            serde_json::to_writer(file, &manifest)?;
            Ok(())
        })?;
        let (epoch, _) = watch::channel(None);
        let (input, inputs) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::Builder::new()
            .name("pty-host-input".into())
            .spawn(move || {
                for input in inputs {
                    input();
                }
            })?;
        Ok(Arc::new(Self {
            runtime,
            listener,
            credential,
            manifest,
            _lock: lock,
            controller: Mutex::new(None),
            output: Mutex::new(None),
            input,
            epoch,
            operations: Arc::new(RwLock::new(())),
            peers: Arc::new(Semaphore::new(4)),
            retiring: AtomicBool::new(false),
            quit: Default::default(),
        }))
    }

    pub async fn serve(self: &Arc<Self>) -> Result<()> {
        super::profile::start(&self.runtime.directory, "host");
        loop {
            tokio::select! {
                _ = self.quit.notified() => return Ok(()),
                accepted = self.listener.accept() => {
                    let (stream, _) = accepted?;
                    let Ok(permit) = self.peers.clone().try_acquire_owned() else { continue };
                    let server = self.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        if let Err(error) = server.connection(stream).await {
                            eprintln!("treadle host: connection: {error}");
                        }
                    });
                }
            }
        }
    }

    async fn claim(&self, hello: &Hello) -> Result<Welcome> {
        ensure!(
            hello.expected_host == self.runtime.identity,
            "host incarnation mismatch"
        );
        ensure!(
            bool::from(
                hello
                    .credential
                    .expose()
                    .as_bytes()
                    .ct_eq(self.credential.expose().as_bytes())
            ),
            "host authentication failed"
        );
        let negotiated = negotiate(&hello.compatibility, &Compatibility::v1())?;
        let _barrier = self.operations.write().await;
        let epoch = {
            let mut epoch = self.runtime.epoch.lock().unwrap();
            *epoch = std::num::NonZeroU64::new(
                epoch
                    .get()
                    .checked_add(1)
                    .context("controller epoch exhausted")?,
            )
            .unwrap();
            *epoch
        };
        for slot in self.runtime.slots.lock().unwrap().values() {
            slot.input.lock().unwrap().fence(epoch)?;
        }
        *self.controller.lock().unwrap() = Some(Controller::new(
            self.runtime.identity.clone(),
            hello.server.clone(),
            epoch,
        ));
        self.runtime.connected(true);
        self.epoch.send_replace(Some(epoch));
        Ok(Welcome {
            host: self.runtime.identity.clone(),
            build_id: crate::build_id::BUILD_ID.into(),
            server: hello.server.clone(),
            epoch,
            negotiated,
        })
    }

    async fn connection(self: &Arc<Self>, mut stream: UnixStream) -> Result<()> {
        ensure!(
            stream.peer_cred()?.uid() == unsafe { libc::geteuid() },
            "host peer uid mismatch"
        );
        let hello =
            tokio::time::timeout(Duration::from_secs(5), codec::read(&mut stream)).await??;
        let hello = match hello {
            Some(Frame::Control(Control::Hello(hello))) => hello,
            Some(Frame::Control(Control::OutputHello(binding))) => {
                return self.output_connection(stream, binding).await;
            }
            _ => bail!("host connection requires hello"),
        };
        let welcome = self.claim(&hello).await?;
        let epoch = welcome.epoch;
        let result = self.connected(stream, welcome).await;
        let _barrier = self.operations.write().await;
        if *self.epoch.borrow() == Some(epoch) {
            self.runtime.connected(false);
            self.epoch.send_replace(None);
        }
        result
    }

    async fn output_connection(&self, mut stream: UnixStream, binding: OutputHello) -> Result<()> {
        ensure!(
            binding.hello.expected_host == self.runtime.identity,
            "host incarnation mismatch"
        );
        ensure!(
            bool::from(
                binding
                    .hello
                    .credential
                    .expose()
                    .as_bytes()
                    .ct_eq(self.credential.expose().as_bytes())
            ),
            "host authentication failed"
        );
        let (welcome, receiver) = {
            let mut output = self.output.lock().unwrap();
            let output = output.as_mut().context("no output controller")?;
            ensure!(
                output.welcome.server == binding.hello.server
                    && output.welcome.epoch == binding.epoch
                    && *self.epoch.borrow() == Some(binding.epoch),
                "output controller fenced"
            );
            (
                output.welcome.clone(),
                output
                    .receiver
                    .take()
                    .context("output lane already bound")?,
            )
        };
        codec::write(&mut stream, &Frame::Control(Control::Welcome(welcome))).await?;
        let (mut reader, writer) = stream.into_split();
        tokio::select! {
            _ = write_packets(writer, receiver, self.epoch.subscribe(), binding.epoch) => {},
            _ = codec::read(&mut reader) => {},
        }
        Ok(())
    }

    async fn connected(self: &Arc<Self>, mut stream: UnixStream, welcome: Welcome) -> Result<()> {
        let (tx, rx) = mpsc::channel::<Packet>(64);
        let epoch = welcome.epoch;
        let output = if welcome
            .negotiated
            .capabilities
            .contains("separate-output-v1")
        {
            let (sender, receiver) = mpsc::channel(4);
            *self.output.lock().unwrap() = Some(OutputBinding {
                welcome: welcome.clone(),
                receiver: Some(receiver),
            });
            sender
        } else {
            tx.clone()
        };
        codec::write(
            &mut stream,
            &Frame::Control(Control::Welcome(welcome.clone())),
        )
        .await?;
        let (mut reader, writer) = stream.into_split();
        let mut writer_task =
            tokio::spawn(write_packets(writer, rx, self.epoch.subscribe(), epoch));
        let mut changed = self.epoch.subscribe();
        let exports = Arc::new(tokio::sync::Mutex::new(()));
        let reads = Arc::new(Semaphore::new(16));
        let subscriptions: Subscriptions = Arc::new(Mutex::new(BTreeMap::new()));
        let mut requests = tokio::task::JoinSet::new();
        let result: Result<()> = async {
            loop {
                while requests.try_join_next().is_some() {}
                tokio::select! {
                    _ = &mut writer_task => break,
                    epoch_changed = changed.changed() => {
                        if epoch_changed.is_err() || *changed.borrow() != Some(epoch) { break; }
                    }
                    frame = codec::read(&mut reader) => {
                        let Some(frame) = frame? else { break };
                        let input_target = match &frame { Frame::Input(header, _) => Some(header.target.terminal.as_str()), _ => None };
                        let admission_profile = input_target.and_then(|target| super::profile::scope!("host_input_admission", Some(target)));
                        ensure!(matches!(frame, Frame::Control(Control::Request(_)) | Frame::Input(..)), "unexpected server-to-host frame");
                        let server = self.clone(); let tx = tx.clone(); let exports = exports.clone(); let subscriptions = subscriptions.clone();
                        let passive = matches!(&frame, Frame::Control(Control::Request(request)) if read_only(&request.command));
                        let response = if matches!(&frame, Frame::Control(Control::Request(request)) if bulk_reply(&request.command)) { output.clone() } else { tx.clone() };
                        // Acquire in receive order, before spawning operations that may finish out of order.
                        let global = matches!(&frame, Frame::Control(Control::Request(Request {
                            command: Command::Create { .. } | Command::Configure { .. } | Command::RetireWhenEmpty, ..
                        })));
                        let barrier = if passive { None } else if global {
                            Some(Barrier::Write { _guard: self.operations.clone().write_owned().await })
                        } else {
                            let waiting = self.operations.clone().read_owned();
                            let guard = if input_target.is_some() { super::profile::timed("host_input_barrier", input_target, waiting).await } else { waiting.await };
                            Some(Barrier::Read { _guard: guard })
                        };
                        let target = match &frame {
                            Frame::Control(Control::Request(request)) => command_target(&request.command),
                            Frame::Input(header, _) => Some(&header.target),
                            _ => None,
                        };
                        let slot = {
                            let _lookup = input_target.and_then(|target| super::profile::scope!("host_input_lookup", Some(target)));
                            target.filter(|_| !passive).and_then(|target| self.runtime.slot(target).ok())
                        };
                        let transition = if let Some(slot) = slot {
                            let waiting = slot.transition.clone().lock_owned();
                            Some(if input_target.is_some() { super::profile::timed("host_input_transition", input_target, waiting).await } else { waiting.await })
                        } else { None };
                        drop(admission_profile);
                        match &frame {
                            Frame::Control(Control::Request(request)) => {
                                let admission = self.admit(request.context.clone()).await?;
                                if let Err(error) = admission {
                                    reply(&tx, Reply::Error {key:request.context.key(),code:"command_rejected".into(),detail:Some(error.to_string())}, false).await?;
                                    continue;
                                }
                                let duplicate = admission.unwrap() == Admission::Duplicate;
                                let read_permit = if passive {
                                    match reads.clone().try_acquire_owned() {
                                        Ok(permit) => Some(permit),
                                        Err(_) => {
                                            reply(&tx, Reply::Error { key:request.context.key(), code:"read_busy".into(), detail:Some("host read queue is full".into()) }, false).await?;
                                            continue;
                                        }
                                    }
                                } else { None };
                                let executor = tokio::runtime::Handle::current();
                                requests.spawn_blocking(move || executor.block_on(async move {
                                    let _read_permit = read_permit;
                                    let _barrier = barrier;
                                    let _transition = transition;
                                    if let Frame::Control(Control::Request(request)) = frame {
                                        let key = request.context.key();
                                        if let Err(error) = server.request(request, duplicate, &response, exports, subscriptions).await {
                                            let _ = reply(&response, Reply::Error {key,code:"request_failed".into(),detail:Some(error.to_string())}, false).await;
                                        }
                                    }
                                }));
                            }
                            Frame::Input(header, _) => {
                                if self.fixture_drop_input("before") {
                                    bail!("fixture disconnected before the input write");
                                }
                                // Input admission and its PTY write stay together in Controller::input.
                                let key = header.context.key();
                                let input_result = if let Frame::Input(header, bytes) = frame {
                                    let server = server.clone();
                                    let (done, receiver) = oneshot::channel();
                                    self.input.send(Box::new(move || {
                                        let _barrier = barrier;
                                        let _transition = transition;
                                        let _ = done.send(server.input(header, &bytes));
                                    })).map_err(|_| anyhow::anyhow!("host input lane ended"))?;
                                    receiver.await?
                                } else { unreachable!() };
                                if self.fixture_drop_input("after") {
                                    bail!("fixture disconnected after the input write");
                                }
                                match input_result {
                                    Ok(receipt) => reply(&tx, Reply::Input {key,receipt}, false).await?,
                                    Err(error) => reply(&tx, Reply::Error {key,code:"input_rejected".into(),detail:Some(error.to_string())}, false).await?,
                                }
                            }
                            _ => unreachable!(),
                        }
                    }
                }
            }
            Ok(())
        }.await;
        while requests.join_next().await.is_some() {}
        let previous = std::mem::take(&mut *subscriptions.lock().unwrap());
        for (_, task) in previous {
            task.abort();
            let _ = task.await;
        }
        drop(tx);
        writer_task.abort();
        result
    }

    fn fixture_drop_input(&self, phase: &str) -> bool {
        if option_env!("TREADLE_UPGRADE_FIXTURE") != Some("b7") {
            return false;
        }
        let path = self.runtime.directory.join("fixture-drop-input");
        if std::fs::read_to_string(&path).ok().as_deref() == Some(phase) {
            return std::fs::remove_file(path).is_ok();
        }
        false
    }

    async fn admit(
        self: &Arc<Self>,
        context: CommandContext,
    ) -> Result<std::result::Result<Admission, super::control::Reject>> {
        let server = self.clone();
        let (done, receiver) = oneshot::channel();
        self.input
            .send(Box::new(move || {
                let result = server
                    .controller
                    .lock()
                    .unwrap()
                    .as_mut()
                    .context("no controller")
                    .map(|controller| controller.admit(&context));
                let _ = done.send(result);
            }))
            .map_err(|_| anyhow::anyhow!("host input lane ended"))?;
        receiver.await?
    }

    fn input(&self, header: InputHeader, bytes: &[u8]) -> Result<InputReceipt> {
        let _profile =
            super::profile::scope!("host_input_apply", Some(header.target.terminal.as_str()));
        let slot = self.runtime.slot(&header.target);
        let mut controller = self.controller.lock().unwrap();
        let controller = controller.as_mut().context("no host controller")?;
        let slot = match slot {
            Ok(slot) => slot,
            Err(error) => {
                controller.admit(&header.context)?;
                return Err(error);
            }
        };
        let mut ledger = slot.input.lock().unwrap();
        if let Some(engine) = slot.live().filter(|engine| {
            let _profile =
                super::profile::scope!("host_input_status", Some(header.target.terminal.as_str()));
            !engine.is_closing()
        }) {
            Ok(controller.input(&mut ledger, &header, bytes, |bytes| {
                let _profile =
                    super::profile::scope!("host_pty_write", Some(header.target.terminal.as_str()));
                engine.note_input(bytes);
                engine.write(bytes)
            })?)
        } else {
            match controller.admit(&header.context)? {
                Admission::Duplicate => Ok(ledger.lookup(&header, bytes)?),
                Admission::New => bail!("hosted terminal is closed or closing"),
            }
        }
    }

    async fn request(
        self: &Arc<Self>,
        request: Request,
        duplicate: bool,
        tx: &Sender,
        exports: Arc<tokio::sync::Mutex<()>>,
        subscriptions: Subscriptions,
    ) -> Result<()> {
        let key = request.context.key();
        if duplicate && !matches!(request.command, Command::Create { .. }) {
            bail!("command was already processed; inspect its result instead of replaying");
        }
        let data = match request.command {
            Command::Create {
                nonce,
                kind,
                owner,
                launch,
            } => {
                ensure!(
                    !self.retiring.load(Ordering::Acquire),
                    "host is retiring; route new terminals to its successor"
                );
                if duplicate {
                    json!(
                        self.runtime
                            .lookup_creation(&nonce, kind, &owner, &launch)?
                            .info()
                    )
                } else {
                    json!(self.runtime.create(nonce, kind, owner, &launch)?.info())
                }
            }
            Command::List => {
                json!({"terminals":self.runtime.list(),"errors":self.runtime.errors(),
                    "history_budget_bytes":super::budget::MACHINE_HISTORY_BYTES,
                    "history_allocations":self.runtime.history_allocations()?})
            }
            Command::Attach { target, view } | Command::Export { target, view } => {
                let _export = exports.lock().await;
                return self
                    .export(key, target, Some(view), tx, subscriptions)
                    .await;
            }
            Command::AttachCanonical { target } => {
                let _export = exports.lock().await;
                return self.export(key, target, None, tx, subscriptions).await;
            }
            Command::ReadScreen {
                target,
                lines,
                history,
            } => {
                let slot = self.runtime.slot(&target)?;
                if let Some(engine) = slot.live() {
                    json!({"info":slot.info(),"view":engine.view(lines as usize,history as usize)})
                } else {
                    let info = slot.info();
                    let mut display = crate::terminal_screen::new(
                        info.grid.rows.get(),
                        info.grid.cols.get(),
                        100_000,
                    );
                    display.vt_write(&self.runtime.read_checkpoint(&info)?);
                    json!({"info":info,"screen":crate::terminal_screen::read(&display,lines as usize,history as usize)})
                }
            }
            Command::ReadHistory {
                target,
                before,
                lines,
            } => {
                ensure!(
                    lines > 0 && lines <= 1000,
                    "history pages contain 1 to 1000 lines"
                );
                let slot = self.runtime.slot(&target)?;
                let before = usize::try_from(before)?;
                let page = if let Some(engine) = slot.live() {
                    engine.history_page(before, lines as usize)?
                } else {
                    runtime::read_history(
                        &self.runtime.directory,
                        &slot.info(),
                        before,
                        lines as usize,
                    )?
                };
                json!(page)
            }
            Command::Resize { target, grid } => {
                let slot = self.runtime.slot(&target)?;
                slot.live().context("terminal closed")?.resize(grid)?;
                json!(slot.info())
            }
            Command::Pause { target } => {
                let slot = self.runtime.slot(&target)?;
                slot.live().context("terminal closed")?.pause()?;
                json!(slot.info())
            }
            Command::Resume { target } => {
                let slot = self.runtime.slot(&target)?;
                let engine = slot
                    .live()
                    .context("terminal closed; server must resume its known conversation")?;
                ensure!(!engine.is_closing(), "terminal closing");
                engine.resume()?;
                json!(slot.info())
            }
            Command::Stop { target } => {
                let slot = self.runtime.slot(&target)?;
                if let Some(engine) = slot.live() {
                    engine.stop(CloseReason::Stopped).await?;
                }
                json!(slot.info())
            }
            Command::ResetModes { target } => {
                let slot = self.runtime.slot(&target)?;
                if let Some(engine) = slot.live() {
                    engine.reset_modes();
                }
                json!(slot.info())
            }
            Command::Kill { target } => {
                let slot = self.runtime.slot(&target)?;
                if let Some(engine) = slot.live() {
                    engine.force_stop();
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                    while engine.status().exit.is_none() {
                        ensure!(
                            tokio::time::Instant::now() < deadline,
                            "hosted child did not exit"
                        );
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
                json!(slot.info())
            }
            Command::Configure { settings } => {
                self.runtime.configure(settings)?;
                json!({})
            }
            Command::BindSession {
                target,
                conversation,
            } => {
                let slot = self.runtime.slot(&target)?;
                self.runtime.bind_session(&slot, conversation)?;
                json!(slot.info())
            }
            Command::AckExit { target, sequence } => {
                self.runtime.acknowledge(&target, sequence).await?;
                reply(
                    tx,
                    Reply::Ok {
                        key,
                        data: json!({}),
                    },
                    true,
                )
                .await?;
                self.check_retire()?;
                return Ok(());
            }
            Command::RetireWhenEmpty => {
                self.retiring.store(true, Ordering::Release);
                reply(
                    tx,
                    Reply::Ok {
                        key,
                        data: json!({}),
                    },
                    true,
                )
                .await?;
                self.check_retire()?;
                return Ok(());
            }
        };
        reply(tx, Reply::Ok { key, data }, false).await
    }

    async fn export(
        self: &Arc<Self>,
        key: CommandKey,
        target: Target,
        view: Option<Grid>,
        tx: &Sender,
        subscriptions: Subscriptions,
    ) -> Result<()> {
        let _profile = super::profile::scope!("host_export", Some(target.terminal.as_str()));
        let previous = subscriptions.lock().unwrap().remove(&target.terminal);
        if let Some(task) = previous {
            task.abort();
            let _ = task.await;
        }
        let slot = self.runtime.slot(&target)?;
        let mut info = slot.info();
        let live = slot.live();
        let mut export = live.as_ref().map(|engine| engine.export_at(view));
        if let Some(export) = &export {
            let status = &export.status;
            info.sequence = status.sequence;
            info.grid = status.grid;
            info.paused = status.paused;
            info.exit = status.exit.clone();
            info.last_output_at = status.last_output_at;
            info.history_bytes = status.history_bytes;
            info.history_limit = status.history_limit;
            info.history_lines = status.history_lines;
            info.disk_history_bytes = status.disk_history_bytes;
            info.disk_history_lines = status.disk_history_lines;
            info.history_error = status.history_error.clone();
            info.history_total_lines = status.history_total_lines;
        }
        let grid = view.unwrap_or(info.grid);
        let bytes = if let Some(export) = &mut export {
            std::mem::take(&mut export.bytes)
        } else {
            let saved = self.runtime.read_checkpoint(&info)?;
            let mut display =
                crate::terminal_screen::new(info.grid.rows.get(), info.grid.cols.get(), 100_000);
            display.vt_write(&saved);
            display.resize(grid.cols.get(), grid.rows.get(), 0, 0)?;
            bytes::Bytes::from(crate::terminal_screen::live_frame(&display))
        };
        super::profile::point(
            "host_export_bytes",
            Some(target.terminal.as_str()),
            bytes.len(),
        );
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 <= MAX_CHECKPOINT_BYTES,
            "checkpoint export too large"
        );
        let cut = export
            .as_ref()
            .map_or(info.sequence, |export| export.view.sequence);
        let checkpoint = Checkpoint {
            id: runtime::new_id()?,
            target: target.clone(),
            cut,
            grid,
            bytes: std::num::NonZeroU64::new(bytes.len() as u64).unwrap(),
        };
        reply(
            tx,
            Reply::Ok {
                key,
                data: json!({"info":info,"checkpoint":checkpoint}),
            },
            false,
        )
        .await?;
        send(
            tx,
            Frame::Control(Control::Checkpoint(checkpoint.clone())),
            false,
        )
        .await?;
        let mut offset = 0;
        for chunk in bytes.chunks(256 * 1024) {
            send(
                tx,
                Frame::Checkpoint(
                    CheckpointHeader {
                        checkpoint: checkpoint.id.clone(),
                        target: target.clone(),
                        offset,
                    },
                    chunk.to_vec(),
                ),
                false,
            )
            .await?;
            offset += chunk.len() as u64;
        }
        if let Some(mut export) = export.filter(|export| export.view.exit.is_none()) {
            let tx = tx.clone();
            let mut epoch_changed = self.epoch.subscribe();
            let epoch = *epoch_changed.borrow();
            let runtime = Arc::downgrade(&self.runtime);
            let subscription_target = target.clone();
            let cleanup = subscriptions.clone();
            let cleanup_target = target.terminal.clone();
            let (start, started) = oneshot::channel();
            let task = tokio::spawn(async move {
                if started.await.is_err() {
                    return;
                }
                loop {
                    tokio::select! {
                        changed = epoch_changed.changed() => { if changed.is_err() || *epoch_changed.borrow()!=epoch { break; } }
                        event = export.events.recv() => {
                            let frame = match event {
                                Ok(event) => match event.change {
                                    engine::Change::Output(bytes) => Frame::Output(OutputHeader {target:target.clone(),sequence:event.sequence},bytes.to_vec()),
                                    engine::Change::Exit(exit) => Frame::Control(Control::Event(Event::Exit {target:target.clone(),sequence:event.sequence,code:exit.code,signal:exit.signal.map(|n|n.to_string()),reason:exit.reason})),
                                    engine::Change::Resnapshot => Frame::Control(Control::Event(Event::Observations {target:target.clone(),sequence:event.sequence,values:[("resnapshot".into(),json!(true))].into()})),
                                },
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                    let sequence = runtime.upgrade().and_then(|runtime|runtime.slot(&target).ok()).map(|slot|slot.info().sequence);
                                    if let Some(sequence)=sequence {
                                        let _=send(&tx,Frame::Control(Control::Event(Event::Observations {target:target.clone(),sequence,values:[("resnapshot".into(),json!(true))].into()})),false).await;
                                    }
                                    break;
                                }
                                Err(_) => break,
                            };
                            let finished=matches!(frame,Frame::Control(Control::Event(Event::Exit {..}|Event::Observations {..})));
                            if send(&tx,frame,false).await.is_err() || finished { break; }
                        }
                    }
                }
                cleanup.lock().unwrap().remove(&cleanup_target);
            });
            subscriptions
                .lock()
                .unwrap()
                .insert(subscription_target.terminal, task);
            let _ = start.send(());
        }
        Ok(())
    }

    fn check_retire(&self) -> Result<()> {
        if self.retiring.load(Ordering::Acquire) && self.runtime.list().is_empty() {
            runtime::private_write(&self.runtime.directory, "retired", |file| {
                file.write_all(b"1\n")?;
                Ok(())
            })?;
            self.quit.notify_one();
        }
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.manifest.socket);
    }
}
