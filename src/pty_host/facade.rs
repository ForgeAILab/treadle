use super::{CheckIo, Direct, Spawn, TermEvent, program_status};
use crate::model::{RunRecord, TaskStatus, now_ms};
use crate::pty_host::{client, control::Attachment, discovery, engine, runtime, wire::*};
use crate::snapshot::Snapshot;
use crate::terminal_colors::TerminalSettings;
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak, mpsc};
use tokio::sync::mpsc as async_mpsc;

struct Answer<T>(Box<dyn FnOnce(Result<T>) + Send + Sync>);
impl<T> Answer<T> {
    fn send(self, value: Result<T>) {
        (self.0)(value);
    }
}
fn answer<T: Send + 'static>() -> (Answer<T>, mpsc::Receiver<Result<T>>) {
    let (sender, receiver) = mpsc::sync_channel(1);
    (
        Answer(Box::new(move |value| {
            let _ = sender.send(value);
        })),
        receiver,
    )
}
fn async_answer<T: Send + 'static>() -> (Answer<T>, tokio::sync::oneshot::Receiver<Result<T>>) {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    (
        Answer(Box::new(move |value| {
            let _ = sender.send(value);
        })),
        receiver,
    )
}
type ExitCallback = Box<dyn FnOnce(i32) + Send>;
pub type Presentation = (Bytes, Grid, Option<i32>, client::EventReceiver<TermEvent>);

thread_local! { static IN_BLOCKING_POOL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

type Observations = Arc<Mutex<BTreeMap<(PathBuf, Id), engine::View>>>;
thread_local! {
    static OBSERVATIONS: std::cell::RefCell<Option<Observations>> = const { std::cell::RefCell::new(None) };
}

async fn blocking_in<T: Send + 'static>(
    slots: &'static std::sync::OnceLock<Arc<tokio::sync::Semaphore>>,
    capacity: usize,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    if IN_BLOCKING_POOL.get() {
        return work();
    }
    let permit = slots
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(capacity)))
        .clone()
        .acquire_owned()
        .await
        .expect("terminal blocking pool");
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                IN_BLOCKING_POOL.set(self.0);
            }
        }
        let _restore = Restore(IN_BLOCKING_POOL.replace(true));
        let _sample = crate::pty_host::profile::sample_scope("blocking_work", None);
        work()
    })
    .await
    .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
}

pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    static SLOTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    blocking_in(&SLOTS, 32, work).await
}

#[track_caller]
fn wait<T>(work: impl FnOnce() -> T) -> T {
    if crate::pty_host::profile::enabled()
        && !IN_BLOCKING_POOL.get()
        && tokio::runtime::Handle::try_current().is_ok()
        && std::env::var_os("TREADLE_FIXTURE_SYNC_STACKS").is_some()
    {
        static SEEN: std::sync::OnceLock<Mutex<std::collections::HashSet<std::thread::ThreadId>>> =
            std::sync::OnceLock::new();
        let fresh = SEEN
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(std::thread::current().id());
        if fresh {
            let trace = format!(
                "{}:{}\n{}",
                std::panic::Location::caller().file(),
                std::panic::Location::caller().line(),
                std::backtrace::Backtrace::force_capture()
            );
            crate::pty_host::profile::point("unlabelled_facade_wait", Some(&trace), 1);
        }
    }
    crate::pty_host::profile::wait(work)
}

enum Call {
    Freeze(Answer<crate::pty_host::generation::Cut>),
    Thaw(Answer<()>),
    Detach(Answer<()>),
    Configure(TerminalSettings, Answer<()>),
    Request(Command, Answer<Value>),
    Input(
        Target,
        InputSource,
        Option<u64>,
        Vec<u8>,
        Answer<InputReceipt>,
    ),
    Attach(Arc<Hosted>, Answer<(Presentation, Option<u64>)>),
    Register(Arc<Hosted>, Answer<()>),
}

/// One authenticated controller connection, shared by all terminals in a host.
/// Its runtime lives on a separate thread because existing terminal callers are synchronous.
pub struct Host {
    calls: async_mpsc::UnboundedSender<Call>,
    pub manifest: discovery::Manifest,
    offline: bool,
    #[cfg(test)]
    ended: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

#[cfg(test)]
struct FixtureThread {
    host: Weak<Host>,
    ended: Arc<(Mutex<bool>, std::sync::Condvar)>,
    owners: std::collections::BTreeSet<PathBuf>,
}

#[cfg(test)]
fn fixture_threads() -> &'static Mutex<BTreeMap<PathBuf, FixtureThread>> {
    static THREADS: std::sync::OnceLock<Mutex<BTreeMap<PathBuf, FixtureThread>>> =
        std::sync::OnceLock::new();
    THREADS.get_or_init(Default::default)
}

fn shared_hosts() -> &'static Mutex<BTreeMap<PathBuf, Weak<Host>>> {
    static HOSTS: std::sync::OnceLock<Mutex<BTreeMap<PathBuf, Weak<Host>>>> =
        std::sync::OnceLock::new();
    HOSTS.get_or_init(Default::default)
}

impl Host {
    /// Only synchronous observation work may enter this scope; input reads stay fresh.
    pub fn observing<T>(work: impl FnOnce() -> T) -> T {
        Self::share_observations(work)()
    }

    pub fn share_observations<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
        let views = OBSERVATIONS
            .with(|slot| slot.borrow().clone())
            .unwrap_or_default();
        move || Self::with_observations(Some(views), work)
    }

    pub fn fresh_reads<T>(work: impl FnOnce() -> T) -> T {
        Self::with_observations(None, work)
    }

    fn with_observations<T>(views: Option<Observations>, work: impl FnOnce() -> T) -> T {
        struct Restore(Option<Observations>);
        impl Drop for Restore {
            fn drop(&mut self) {
                OBSERVATIONS.with(|slot| slot.replace(self.0.take()));
            }
        }
        let _restore = Restore(OBSERVATIONS.with(|slot| slot.replace(views)));
        work()
    }
    pub fn in_blocking_pool() -> bool {
        IN_BLOCKING_POOL.get()
    }
    pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        blocking(work).await
    }
    pub async fn request_work<T: Send + 'static>(
        input: bool,
        work: impl std::future::Future<Output = T> + Send + 'static,
    ) -> T {
        static REQUESTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        static INPUTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        struct Wake(tokio::sync::Notify);
        impl std::task::Wake for Wake {
            fn wake(self: Arc<Self>) {
                self.0.notify_one();
            }
            fn wake_by_ref(self: &Arc<Self>) {
                self.0.notify_one();
            }
        }
        let wake = Arc::new(Wake(tokio::sync::Notify::new()));
        let mut work = Box::pin(work);
        loop {
            let waker = std::task::Waker::from(wake.clone());
            let poll = move || {
                let result = work
                    .as_mut()
                    .poll(&mut std::task::Context::from_waker(&waker));
                (work, result)
            };
            let (next, result) = if input {
                blocking_in(&INPUTS, 8, poll).await
            } else {
                blocking_in(&REQUESTS, 32, poll).await
            };
            work = next;
            match result {
                std::task::Poll::Ready(result) => return result,
                std::task::Poll::Pending => wake.0.notified().await,
            }
        }
    }
    pub fn select(
        executable: &Path,
        root: &Path,
        machine: Id,
        known: Vec<Arc<Self>>,
    ) -> Result<Arc<Self>> {
        let _profile = crate::pty_host::profile::scope!("host_select", root.to_str());
        #[cfg(test)]
        {
            let _ = (executable, machine);
            return match known
                .into_iter()
                .filter(|h| !h.offline())
                .max_by_key(|h| h.manifest.started_at)
            {
                Some(host) => Ok(host),
                None => Self::fixture(root),
            };
        }
        #[cfg(not(test))]
        {
            let _ = known;
            let _launch = crate::pty_host::generation::launching(root)?;
            // The machine server lock excludes another server. This lock also serializes
            // concurrent first launches from different tenants in the same server.
            static SELECT: Mutex<()> = Mutex::new(());
            let _select = SELECT.lock().unwrap();
            let manifests = crate::pty_host::generation::attach_all(root)?;
            let selection =
                crate::pty_host::generation::select(manifests.clone(), crate::build_id::BUILD_ID)?;
            let host = match selection {
                crate::pty_host::generation::Selection::Existing(manifest) => {
                    Self::shared(manifest)?
                }
                crate::pty_host::generation::Selection::Launch => {
                    let _profile = crate::pty_host::profile::scope!("host_launch", root.to_str());
                    Self::launch(executable, root, machine)?
                }
            };
            for old in manifests {
                if old.identity != host.manifest.identity {
                    let old = Self::shared(old)?;
                    // Host retirement waits for real exits and persisted acknowledgements.
                    old.request(Command::RetireWhenEmpty)?;
                }
            }
            Ok(host)
        }
    }

    pub fn freeze(&self) -> Result<crate::pty_host::generation::Cut> {
        let (answer, receiver) = answer();
        self.calls
            .send(Call::Freeze(answer))
            .context("host controller ended")?;
        wait(|| receiver.recv()).context("host freeze ended")?
    }

    pub fn thaw(&self) -> Result<()> {
        let (answer, receiver) = answer();
        self.calls
            .send(Call::Thaw(answer))
            .context("host controller ended")?;
        wait(|| receiver.recv()).context("host thaw ended")?
    }

    /// Closes just this controller, even when terminal facades still retain it.
    pub fn detach(&self) -> Result<()> {
        let (answer, receiver) = answer();
        self.calls
            .send(Call::Detach(answer))
            .context("host controller ended")?;
        wait(|| receiver.recv()).context("host detach ended")?
    }

    pub fn connect(manifest: discovery::Manifest) -> Result<Arc<Self>> {
        Self::start(move || Ok(manifest), None)
    }

    pub fn shared(manifest: discovery::Manifest) -> Result<Arc<Self>> {
        let mut hosts = shared_hosts().lock().unwrap();
        hosts.retain(|_, host| host.strong_count() > 0);
        if let Some(host) = hosts
            .get(&manifest.directory)
            .and_then(Weak::upgrade)
            .filter(|host| !host.calls.is_closed())
        {
            return Ok(host);
        }
        let host = Self::connect(manifest)?;
        hosts.insert(host.manifest.directory.clone(), Arc::downgrade(&host));
        Ok(host)
    }

    pub fn closed(manifest: discovery::Manifest) -> Result<Arc<Self>> {
        let saved = discovery::read_manifest(&manifest.directory)?;
        ensure!(
            saved.identity == manifest.identity
                && saved.pid == manifest.pid
                && saved.process_start == manifest.process_start,
            "closed host identity changed"
        );
        ensure!(
            discovery::confirmed_dead(&manifest),
            "host death is not confirmed; retry authenticated attachment"
        );
        let (calls, _) = async_mpsc::unbounded_channel();
        Ok(Arc::new(Self {
            calls,
            manifest,
            offline: true,
            #[cfg(test)]
            ended: Arc::new((Mutex::new(true), std::sync::Condvar::new())),
        }))
    }
    pub fn offline(&self) -> bool {
        self.offline
    }

    pub fn launch(executable: &Path, root: &Path, machine: Id) -> Result<Arc<Self>> {
        let identity = HostIdentity {
            machine,
            host: runtime::new_id()?,
        };
        let mut child = discovery::launch(executable, root, &identity)?;
        let directory = root.join(identity.host.as_str());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let manifest = loop {
            if directory.join("host.sock").exists() && directory.join("host.json").exists() {
                break discovery::read_manifest(&directory)?;
            }
            ensure!(child.try_wait()?.is_none(), "PTY host exited during launch");
            ensure!(
                std::time::Instant::now() < deadline,
                "PTY host launch timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Self::shared(manifest)
    }

    fn start(
        manifest: impl FnOnce() -> Result<discovery::Manifest> + Send + 'static,
        fixture: Option<(PathBuf, HostIdentity)>,
    ) -> Result<Arc<Self>> {
        let (calls, receiver) = async_mpsc::unbounded_channel();
        let (ready, answer) = mpsc::sync_channel(1);
        #[cfg(test)]
        let ended = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        #[cfg(test)]
        let finished = ended.clone();
        std::thread::spawn(move || {
            let started = ready.clone();
            let run = || -> Result<()> {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()?;
                rt.block_on(async move {
                    let mut fixture_server = None;
                    let manifest = if let Some((directory, identity)) = fixture {
                        let runtime = runtime::Runtime::new(identity, &directory)?;
                        #[cfg(test)]
                        fixture_runtimes()
                            .lock()
                            .unwrap()
                            .insert(runtime.directory.clone(), Arc::downgrade(&runtime));
                        runtime::private_write(&directory, "credential", |file| {
                            use std::io::Write;
                            file.write_all(discovery::credential()?.expose().as_bytes())?;
                            Ok(())
                        })?;
                        let server = crate::pty_host::server::Server::bind(runtime)?;
                        let serving = server.clone();
                        tokio::spawn(async move {
                            let _ = serving.serve().await;
                        });
                        fixture_server = Some(server);
                        discovery::read_manifest(&directory)?
                    } else {
                        manifest()?
                    };
                    let mut compatibility = Compatibility::v1();
                    compatibility.required.insert("kind-history-v1".into());
                    compatibility.required.insert("canonical-attach-v1".into());
                    compatibility.required.insert("terminal-reset-v1".into());
                    let client = client::Client::connect_with(
                        &manifest,
                        runtime::new_id()?,
                        discovery::read_credential(&manifest.directory)?,
                        compatibility,
                    )
                    .await?;
                    let _ = started.send(Ok(manifest));
                    serve(client, receiver).await;
                    if let Some(server) = fixture_server {
                        server.runtime.shutdown().await?;
                    }
                    Ok(())
                })
            };
            if let Err(error) = run() {
                let _ = ready.send(Err(error));
            }
            #[cfg(test)]
            {
                *finished.0.lock().unwrap() = true;
                finished.1.notify_all();
            }
        });
        Ok(Arc::new(Self {
            calls,
            manifest: wait(|| answer.recv()).context("host controller startup ended")??,
            offline: false,
            #[cfg(test)]
            ended,
        }))
    }

    #[cfg(test)]
    pub fn fixture(root: &Path) -> Result<Arc<Self>> {
        crate::fixture_cleanup::create_fixture_dirs(root)?;
        crate::fixture_cleanup::require_owned_root(root)?;
        let identity = HostIdentity {
            machine: runtime::new_id()?,
            host: runtime::new_id()?,
        };
        let directory = root.join(identity.host.as_str());
        let host = Self::start(|| unreachable!(), Some((directory, identity)))?;
        shared_hosts()
            .lock()
            .unwrap()
            .insert(host.manifest.directory.clone(), Arc::downgrade(&host));
        fixture_threads().lock().unwrap().insert(
            host.manifest.directory.clone(),
            FixtureThread {
                host: Arc::downgrade(&host),
                ended: host.ended.clone(),
                owners: Default::default(),
            },
        );
        crate::fixture_cleanup::register_embedded_cleanup(Self::cleanup_fixtures);
        Ok(host)
    }

    #[cfg(test)]
    pub fn fixture_owner(&self, root: &Path) {
        if let Some(thread) = fixture_threads()
            .lock()
            .unwrap()
            .get_mut(&self.manifest.directory)
        {
            thread
                .owners
                .insert(root.canonicalize().unwrap_or_else(|_| root.to_owned()));
        }
    }

    #[cfg(test)]
    pub fn cleanup_fixtures(root: &Path) -> std::io::Result<Vec<PathBuf>> {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
        let threads = {
            let mut all = fixture_threads().lock().unwrap();
            let paths: Vec<_> = all
                .iter()
                .filter(|(path, thread)| {
                    path.starts_with(&root)
                        || thread.owners.iter().any(|owner| owner.starts_with(&root))
                })
                .map(|(path, _)| path.clone())
                .collect();
            paths
                .into_iter()
                .filter_map(|path| all.remove(&path).map(|thread| (path, thread)))
                .collect::<Vec<_>>()
        };
        let mut roots = std::collections::BTreeSet::new();
        for (directory, thread) in threads {
            fixture_runtimes().lock().unwrap().remove(&directory);
            if let Some(host) = thread.host.upgrade() {
                let _ = host.detach();
            }
            let (done, _) = thread
                .ended
                .1
                .wait_timeout_while(
                    thread.ended.0.lock().unwrap(),
                    crate::test_wait::LIMIT,
                    |done| !*done,
                )
                .unwrap();
            if !*done {
                return Err(std::io::Error::other("fixture host thread did not exit"));
            }
            roots.insert(directory.parent().unwrap().to_owned());
        }
        Ok(roots.into_iter().collect())
    }

    pub fn request(&self, command: Command) -> Result<Value> {
        let _profile = crate::pty_host::profile::scope!(
            "facade_request",
            Some(crate::pty_host::profile::command_name(&command)),
        );
        let (answer, receiver) = answer();
        self.calls
            .send(Call::Request(command, answer))
            .context("host controller ended")?;
        wait(|| receiver.recv()).context("host request ended")?
    }

    pub async fn request_async(&self, command: Command) -> Result<Value> {
        let (answer, receiver) = async_answer();
        self.calls
            .send(Call::Request(command, answer))
            .context("host controller ended")?;
        receiver.await.context("host request ended")?
    }

    pub fn configure(&self, settings: &TerminalSettings) -> Result<()> {
        settings.validate().map_err(anyhow::Error::msg)?;
        let (answer, receiver) = answer();
        self.calls
            .send(Call::Configure(settings.clone(), answer))
            .context("host controller ended")?;
        wait(|| receiver.recv()).context("host configure ended")?
    }

    pub async fn configure_async(&self, settings: TerminalSettings) -> Result<()> {
        settings.validate().map_err(anyhow::Error::msg)?;
        let (answer, receiver) = async_answer();
        self.calls
            .send(Call::Configure(settings, answer))
            .context("host controller ended")?;
        receiver.await.context("host configure ended")?
    }

    pub fn list(&self) -> Result<Vec<runtime::Info>> {
        Ok(serde_json::from_value(
            self.request(Command::List)?["terminals"].clone(),
        )?)
    }

    pub fn acknowledge(&self, info: &runtime::Info) -> Result<()> {
        ensure!(info.exit.is_some(), "cannot acknowledge a live terminal");
        if !self.offline {
            let observed = self
                .list()?
                .into_iter()
                .find(|observed| observed.target == info.target)
                .context("exit receipt no longer present")?;
            ensure!(
                observed.sequence == info.sequence
                    && serde_json::to_value(&observed.exit)? == serde_json::to_value(&info.exit)?,
                "exit receipt changed before reconciliation"
            );
            crate::pty_host::generation::persist_receipt(&self.manifest, &observed)?;
            self.request(Command::AckExit {
                target: info.target.clone(),
                sequence: info.sequence,
            })?;
            return Ok(());
        }
        ensure!(
            discovery::confirmed_dead(&self.manifest),
            "host death is not confirmed"
        );
        let saved = discovery::read_info(&self.manifest, &info.target.terminal)?;
        ensure!(
            saved.target == info.target && saved.sequence == info.sequence && saved.exit.is_some(),
            "closed receipt changed"
        );
        runtime::read_checkpoint(&self.manifest.directory, &saved)?;
        crate::pty_host::generation::persist_receipt(&self.manifest, &saved)?;
        runtime::private_write(
            &self.manifest.directory,
            &format!("ack-{}.json", info.target.terminal.as_str()),
            |file| {
                serde_json::to_writer(
                    file,
                    &serde_json::json!({"target":info.target,"sequence":info.sequence}),
                )?;
                Ok(())
            },
        )?;
        for name in [
            Some(format!("{}.json", info.target.terminal.as_str())),
            saved.checkpoint,
            Some(format!("{}.history.zst", info.target.terminal.as_str())),
        ] {
            if let Some(name) = name {
                match std::fs::remove_file(self.manifest.directory.join(name)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(())
    }

    pub fn create(
        self: &Arc<Self>,
        kind: TerminalKind,
        owner: Owner,
        spec: Spawn<'_>,
        settings: Arc<RwLock<TerminalSettings>>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Terminal>> {
        let info = self.create_info(
            runtime::new_id()?,
            kind,
            owner,
            spec,
            &settings.read().unwrap(),
        )?;
        self.reattach(info, settings, on_exit)
    }

    pub fn create_info(
        &self,
        nonce: Id,
        kind: TerminalKind,
        owner: Owner,
        spec: Spawn<'_>,
        settings: &TerminalSettings,
    ) -> Result<runtime::Info> {
        self.configure(settings)?;
        Ok(serde_json::from_value(self.request(Command::Create {
            nonce,
            kind,
            owner,
            launch: Launch {
                program: spec.program.into(),
                args: spec.args.into(),
                cwd: spec.cwd.into(),
                env: spec.env.into(),
                grid: grid(spec.cols, spec.rows)?,
            },
        })?)?)
    }

    pub fn reattach(
        self: &Arc<Self>,
        info: runtime::Info,
        settings: Arc<RwLock<TerminalSettings>>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Terminal>> {
        let tx = client::LatestSender::new(128, 2 * 1024 * 1024, |event| match event {
            TermEvent::Data(bytes) => bytes.len(),
            TermEvent::Exit => 0,
        });
        let hosted = Arc::new(Hosted {
            host: self.clone(),
            state: Mutex::new(info),
            tx,
            settings,
            error: Mutex::new(None),
            callback: Mutex::new(Some(Box::new(on_exit))),
            viewer_at: AtomicU64::new(0),
            last_output: AtomicU64::new(0),
            stop_requested: AtomicBool::new(false),
            ports_visible: AtomicBool::new(false),
            ports_hidden_at: AtomicU64::new(now_ms()),
            observation: Mutex::new(None),
            #[cfg(test)]
            screen_reads: AtomicU64::new(0),
            #[cfg(test)]
            screen_callers: Mutex::default(),
        });
        if self.offline {
            ensure!(
                hosted.state.lock().unwrap().exit.is_some(),
                "host is lost without a durable exit receipt; do not restart"
            );
            runtime::read_checkpoint(&self.manifest.directory, &hosted.state.lock().unwrap())?;
            return Ok(Arc::new(Terminal {
                backend: Backend::Hosted(hosted),
                #[cfg(test)]
                fixture_root: None,
            }));
        }
        let (answer, receiver) = answer();
        self.calls
            .send(Call::Register(hosted.clone(), answer))
            .context("host controller ended")?;
        wait(|| receiver.recv()).context("host registration ended")??;
        Ok(Arc::new(Terminal {
            backend: Backend::Hosted(hosted),
            #[cfg(test)]
            fixture_root: None,
        }))
    }
}

pub fn grid(cols: u16, rows: u16) -> Result<Grid> {
    Ok(Grid {
        rows: rows.try_into().context("zero terminal rows")?,
        cols: cols.try_into().context("zero terminal columns")?,
    })
}

struct Subscription {
    terminal: Weak<Hosted>,
    attachment: Attachment,
    cut: u64,
}

struct Attached {
    bytes: Bytes,
    grid: Grid,
    before: u64,
    info: runtime::Info,
    attachment: Attachment,
}

#[cfg(test)]
#[derive(Default)]
struct AttachGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    tail: tokio::sync::Notify,
    calls: std::sync::atomic::AtomicUsize,
}
#[cfg(test)]
fn attach_gates() -> &'static Mutex<BTreeMap<Id, Arc<AttachGate>>> {
    static GATES: std::sync::OnceLock<Mutex<BTreeMap<Id, Arc<AttachGate>>>> =
        std::sync::OnceLock::new();
    GATES.get_or_init(Default::default)
}

async fn attach(client: &client::Rpc, terminal: &Arc<Hosted>) -> Result<Attached> {
    let _profile = crate::pty_host::profile::scope!(
        "facade_attach",
        Some(terminal.target().terminal.as_str())
    );
    let mut snapshot = client
        .attach_presentation(terminal.target(), |_| Vec::new())
        .await?;
    snapshot.info.sequence = snapshot.checkpoint.cut;
    let mut attachment = Attachment::new(snapshot.checkpoint.clone())?;
    // Client::attach has already validated each wire part; advance the tail tracker to the same cut.
    attachment.part(
        &CheckpointHeader {
            checkpoint: snapshot.checkpoint.id,
            target: snapshot.info.target.clone(),
            offset: 0,
        },
        usize::try_from(snapshot.checkpoint.bytes.get())?,
    )?;
    let history_before = snapshot
        .info
        .history_total_lines
        .saturating_sub(snapshot.info.history_lines) as u64;
    let bytes = snapshot.bytes;
    #[cfg(test)]
    {
        let gate = attach_gates()
            .lock()
            .unwrap()
            .get(&terminal.target().terminal)
            .cloned();
        if let Some(gate) = gate {
            gate.calls.fetch_add(1, Ordering::Relaxed);
            gate.entered.notify_one();
            gate.release.notified().await;
        }
    }
    Ok(Attached {
        bytes,
        grid: snapshot.checkpoint.grid,
        before: history_before,
        info: snapshot.info,
        attachment,
    })
}

enum AttachWaiter {
    Register(Answer<()>, u64),
    Viewer(Answer<(Presentation, Option<u64>)>, u64),
}
struct Attaching {
    terminal: Arc<Hosted>,
    waiters: Vec<AttachWaiter>,
    tail: std::collections::VecDeque<Frame>,
    tail_bytes: usize,
    lost_through: u64,
}
type AttachResult = (Id, Result<Attached>);

fn schedule_attach(
    rpc: &client::Rpc,
    terminal: Arc<Hosted>,
    waiter: Option<AttachWaiter>,
    pending: &mut BTreeMap<Id, Attaching>,
    complete: &async_mpsc::UnboundedSender<AttachResult>,
    jobs: &mut tokio::task::JoinSet<()>,
) {
    let id = terminal.target().terminal;
    if let Some(inflight) = pending.get_mut(&id) {
        if let Some(waiter) = waiter {
            inflight.waiters.push(waiter);
        }
        return;
    }
    pending.insert(
        id.clone(),
        Attaching {
            terminal: terminal.clone(),
            waiters: waiter.into_iter().collect(),
            tail: Default::default(),
            tail_bytes: 0,
            lost_through: 0,
        },
    );
    let rpc = rpc.clone();
    let complete = complete.clone();
    jobs.spawn(async move {
        let result = attach(&rpc, &terminal).await;
        let _ = complete.send((id, result));
    });
}

fn deliver_frame(
    frame: Frame,
    subscriptions: &Mutex<BTreeMap<Id, Subscription>>,
) -> Option<Arc<Hosted>> {
    let (target, sequence) = match &frame {
        Frame::Output(header, _) => (&header.target, header.sequence),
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
        _ => return None,
    };
    let terminal = {
        let mut subscriptions = subscriptions.lock().unwrap();
        let subscription = subscriptions.get_mut(&target.terminal)?;
        let Some(terminal) = subscription.terminal.upgrade() else {
            subscriptions.remove(&target.terminal);
            return None;
        };
        if sequence <= subscription.cut {
            return None;
        }
        {
            let mut info = terminal.state.lock().unwrap();
            info.sequence = info.sequence.max(sequence);
        }
        if subscription.attachment.output(target, sequence).is_err()
            || matches!(
                &frame,
                Frame::Control(Control::Event(Event::Observations { .. }))
            )
        {
            return Some(terminal);
        }
        terminal
    };
    match frame {
        Frame::Output(_, bytes) => {
            let now = now_ms();
            {
                let mut info = terminal.state.lock().unwrap();
                info.last_output_at = now;
            }
            if !super::redraw_output(now, terminal.viewer_at.load(Ordering::Relaxed)) {
                terminal.last_output.store(now, Ordering::Relaxed);
            }
            let _ = terminal.tx.send(TermEvent::Data(Bytes::from(bytes)));
        }
        Frame::Control(Control::Event(Event::Exit {
            sequence,
            code,
            signal,
            reason,
            ..
        })) => {
            let mut info = terminal.state.lock().unwrap();
            info.sequence = sequence;
            info.exit = Some(engine::Exit {
                code,
                signal: signal.and_then(|s| s.parse().ok()),
                reason,
            });
            drop(info);
            terminal.finish_exit();
        }
        _ => {}
    }
    None
}

async fn serve(mut client: client::Client, mut calls: async_mpsc::UnboundedReceiver<Call>) {
    let rpc = client.rpc();
    let subscriptions = Arc::new(Mutex::new(BTreeMap::<Id, Subscription>::new()));
    let applied = Arc::new(Mutex::new(None::<TerminalSettings>));
    let mut frozen = false;
    let mut pending = std::collections::VecDeque::new();
    let mut attaching = BTreeMap::<Id, Attaching>::new();
    let (complete, mut completed) = async_mpsc::unbounded_channel::<AttachResult>();
    let mut jobs = tokio::task::JoinSet::new();
    let mut settings_tick = tokio::time::interval(std::time::Duration::from_millis(200));
    loop {
        while jobs.try_join_next().is_some() {}
        if let Some(error) = rpc.error() {
            for subscription in subscriptions.lock().unwrap().values() {
                if let Some(terminal) = subscription.terminal.upgrade() {
                    *terminal.error.lock().unwrap() = Some(error.clone());
                    let _ = terminal.tx.send(TermEvent::Data(Bytes::from(format!(
                        "\x1bcHost unavailable: {error}"
                    ))));
                }
            }
            break;
        }
        tokio::select! {
            biased;
            Some((id, result)) = completed.recv() => {
                let Some(inflight) = attaching.remove(&id) else { continue };
                let terminal = inflight.terminal;
                match result {
                    Ok(cut) => {
                        terminal.observe(cut.info.clone());
                        *terminal.error.lock().unwrap() = None;
                        subscriptions.lock().unwrap().insert(id, Subscription {
                            terminal: Arc::downgrade(&terminal), attachment: cut.attachment, cut: cut.info.sequence,
                        });
                        let _ = terminal.tx.checkpoint_with_history(TermEvent::Data(cut.bytes.clone()), cut.before);
                        let mut viewers = Vec::new();
                        let mut registrations = Vec::new();
                        let mut deferred = Vec::new();
                        for waiter in inflight.waiters {
                            let required = match &waiter { AttachWaiter::Register(_, through) | AttachWaiter::Viewer(_, through) => *through };
                            if required > cut.info.sequence { deferred.push(waiter); continue; }
                            match waiter {
                                AttachWaiter::Register(answer, _) => registrations.push(answer),
                                AttachWaiter::Viewer(answer, _) => viewers.push((answer, terminal.tx.subscribe())),
                            }
                        }
                        let mut recover = inflight.lost_through > cut.info.sequence;
                        for frame in inflight.tail { recover |= deliver_frame(frame, &subscriptions).is_some(); }
                        terminal.finish_exit();
                        for answer in registrations { answer.send(Ok(())); }
                        for (answer, receiver) in viewers {
                            answer.send(Ok(((cut.bytes.clone(), cut.grid, terminal.exit_code(), receiver), Some(cut.before))));
                        }
                        if recover { schedule_attach(&rpc, terminal.clone(), None, &mut attaching, &complete, &mut jobs); }
                        for waiter in deferred { schedule_attach(&rpc, terminal.clone(), Some(waiter), &mut attaching, &complete, &mut jobs); }
                    }
                    Err(error) => {
                        let message = error.to_string();
                        *terminal.error.lock().unwrap() = Some(message.clone());
                        for waiter in inflight.waiters {
                            match waiter {
                                AttachWaiter::Register(answer, _) => answer.send(Err(anyhow::anyhow!(message.clone()))),
                                AttachWaiter::Viewer(answer, _) => answer.send(Err(anyhow::anyhow!(message.clone()))),
                            }
                        }
                    }
                }
            }
            call = async {
                if !frozen && let Some(call) = pending.pop_front() { return Some(call); }
                calls.recv().await
            } => {
                let Some(call) = call else { break };
                let read_only = matches!(&call, Call::Freeze(_) | Call::Thaw(_) | Call::Detach(_) | Call::Attach(_, _)
                    | Call::Request(Command::List | Command::ReadScreen { .. } | Command::ReadHistory { .. }
                        | Command::Attach { .. } | Command::AttachCanonical { .. } | Command::Export { .. }, _));
                if frozen && !read_only { pending.push_back(call); continue; }
                match call {
                    Call::Freeze(answer) => {
                        frozen = true;
                        // The update gate already excludes new human input. Finish
                        // admitted operations before taking its durable machine cut.
                        while jobs.join_next().await.is_some() {}
                        let result = rpc.request(Command::List).await.and_then(|value| Ok(crate::pty_host::generation::Cut {
                            welcome: client.welcome.clone(), terminals: serde_json::from_value(value["terminals"].clone())?,
                        }));
                        answer.send(result);
                    }
                    Call::Thaw(answer) => { frozen = false; answer.send(Ok(())); }
                    Call::Detach(answer) => { jobs.abort_all(); drop(client); answer.send(Ok(())); return; }
                    Call::Configure(settings, answer) => {
                        if applied.lock().unwrap().as_ref() == Some(&settings) { answer.send(Ok(())); continue; }
                        let command = serde_json::to_value(&settings).and_then(serde_json::from_value)
                            .map(|settings| Command::Configure { settings }).map_err(anyhow::Error::from);
                        let started = command.and_then(|command| rpc.begin(command));
                        let applied = applied.clone();
                        jobs.spawn(async move {
                            let result = match started { Ok(pending) => pending.value().await.map(|_| ()), Err(error) => Err(error) };
                            if result.is_ok() { *applied.lock().unwrap() = Some(settings); }
                            answer.send(result);
                        });
                    }
                    Call::Request(command, answer) => {
                        let passive = matches!(&command, Command::List | Command::ReadScreen { .. } | Command::ReadHistory { .. });
                        if passive {
                            let rpc = rpc.clone();
                            jobs.spawn(async move {
                                let _profile = crate::pty_host::profile::scope!("facade_rpc", Some(crate::pty_host::profile::command_name(&command)));
                                answer.send(rpc.read(command).await);
                            });
                        } else {
                            // Enqueue mutations in Call receive order, before polling
                            // their independently completed receipts.
                            let started = rpc.begin(command);
                            jobs.spawn(async move { answer.send(match started { Ok(pending) => pending.value().await, Err(error) => Err(error) }); });
                        }
                    }
                    Call::Input(target, source, expected, bytes, answer) => {
                        let profile = crate::pty_host::profile::scope!("facade_input_rpc", Some(target.terminal.as_str()));
                        let input_target = target.terminal.clone();
                        let started = rpc.begin_input(target, source, expected, bytes);
                        jobs.spawn(async move {
                            let _profile = profile;
                            answer.send(match started { Ok(pending) => crate::pty_host::profile::timed("facade_receipt_poll", Some(input_target.as_str()), pending.receipt()).await, Err(error) => Err(error) });
                        });
                    }
                    Call::Attach(terminal, answer) => {
                        let through = terminal.state.lock().unwrap().sequence;
                        schedule_attach(&rpc, terminal, Some(AttachWaiter::Viewer(answer, through)), &mut attaching, &complete, &mut jobs);
                    }
                    Call::Register(terminal, answer) => {
                        let through = terminal.state.lock().unwrap().sequence;
                        schedule_attach(&rpc, terminal, Some(AttachWaiter::Register(answer, through)), &mut attaching, &complete, &mut jobs);
                    }
                }
            }
            frame = client.next_event(), if !frozen => {
                if let Err(error) = &frame {
                    if let Some(lag) = error.downcast_ref::<client::Lagged>() {
                        crate::pty_host::profile::point("facade_lag", None, lag.targets.len());
                        let mut terminals = Vec::new();
                        for target in &lag.targets {
                            if let Some(inflight) = attaching.get_mut(&target.terminal) {
                                inflight.lost_through = inflight.lost_through.max(lag.through[&target.terminal]);
                            } else if let Some(terminal) = subscriptions.lock().unwrap().get(&target.terminal).and_then(|s| s.terminal.upgrade()) {
                                terminals.push(terminal);
                            }
                        }
                        for terminal in terminals { schedule_attach(&rpc, terminal, None, &mut attaching, &complete, &mut jobs); }
                        continue;
                    }
                }
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(error) => {
                        for subscription in subscriptions.lock().unwrap().values() {
                            if let Some(terminal) = subscription.terminal.upgrade() {
                                *terminal.error.lock().unwrap() = Some(error.to_string());
                                let _ = terminal.tx.send(TermEvent::Data(Bytes::from(format!("\x1bcHost unavailable: {error}"))));
                            }
                        }
                        break;
                    }
                };
                let (target, sequence) = match &frame {
                    Frame::Output(header, _) => (&header.target, header.sequence),
                    Frame::Control(Control::Event(Event::Exit { target, sequence, .. } | Event::Paused { target, sequence, .. } | Event::Observations { target, sequence, .. })) => (target, *sequence),
                    _ => continue,
                };
                if let Some(inflight) = attaching.get_mut(&target.terminal) {
                    #[cfg(test)]
                    if matches!(&frame, Frame::Output(..)) {
                        if let Some(gate) = attach_gates().lock().unwrap().get(&target.terminal) { gate.tail.notify_one(); }
                    }
                    let length = match &frame { Frame::Output(_, bytes) => bytes.len(), _ => 0 };
                    if inflight.tail.len() >= 128 || inflight.tail_bytes + length > 2 * 1024 * 1024 {
                        inflight.lost_through = sequence;
                        inflight.tail.clear(); inflight.tail_bytes = 0;
                    }
                    inflight.tail_bytes += length;
                    inflight.tail.push_back(frame);
                    continue;
                }
                if let Some(terminal) = deliver_frame(frame, &subscriptions) {
                    schedule_attach(&rpc, terminal, None, &mut attaching, &complete, &mut jobs);
                }

            }
            _ = settings_tick.tick(), if !frozen => {
                let terminal = subscriptions.lock().unwrap().values().find_map(|s| s.terminal.upgrade());
                if let Some(terminal) = terminal {
                    let settings = terminal.settings.read().unwrap().clone();
                    if applied.lock().unwrap().as_ref() != Some(&settings) {
                        let command = serde_json::to_value(&settings).and_then(serde_json::from_value).map(|settings| Command::Configure { settings });
                        if let Ok(command) = command {
                            let started = rpc.begin(command);
                            let applied = applied.clone();
                            jobs.spawn(async move {
                                if let Ok(pending) = started && pending.value().await.is_ok() { *applied.lock().unwrap() = Some(settings); }
                            });
                        }
                    }
                }
            }
        }
    }
}

struct Hosted {
    host: Arc<Host>,
    state: Mutex<runtime::Info>,
    tx: client::LatestSender<TermEvent>,
    settings: Arc<RwLock<TerminalSettings>>,
    error: Mutex<Option<String>>,
    callback: Mutex<Option<ExitCallback>>,
    viewer_at: AtomicU64,
    last_output: AtomicU64,
    stop_requested: AtomicBool,
    ports_visible: AtomicBool,
    ports_hidden_at: AtomicU64,
    observation: Mutex<Option<engine::View>>,
    #[cfg(test)]
    screen_reads: AtomicU64,
    #[cfg(test)]
    screen_callers: Mutex<BTreeMap<String, u64>>,
}

impl Hosted {
    fn observed_view(&self, count: usize) -> Result<engine::View> {
        let Some(views) = OBSERVATIONS.with(|slot| slot.borrow().clone()) else {
            return self.view(count, 0);
        };
        let mut views = views.lock().unwrap();
        let key = (self.host.manifest.directory.clone(), self.target().terminal);
        if !views.contains_key(&key) {
            let mut previous = self.observation.lock().unwrap();
            let sequence = self.state.lock().unwrap().sequence;
            let reusable = previous
                .as_ref()
                .is_some_and(|view| view.sequence == sequence)
                && self.error.lock().unwrap().is_none()
                && !self.host.calls.is_closed();
            if !reusable {
                *previous = Some(self.view(usize::MAX, 0)?);
            }
            views.insert(key.clone(), previous.as_ref().unwrap().clone());
        }
        let mut view = views[&key].clone();
        let start = view.screen.lines.len().saturating_sub(count);
        view.screen.lines.drain(..start);
        Ok(view)
    }
    fn observe(&self, mut observed: runtime::Info) {
        let mut current = self.state.lock().unwrap();
        if observed.generation < current.generation {
            observed.stop_requested = current.stop_requested;
        }
        observed.generation = observed.generation.max(current.generation);
        if observed.sequence >= current.sequence {
            *current = observed;
        } else {
            current.generation = observed.generation;
        }
    }
    fn observe_receipt(&self, receipt: InputReceipt, nonempty: bool, stopped: bool) -> Result<()> {
        let mut info = self.state.lock().unwrap();
        let newest = receipt.generation >= info.generation;
        info.generation = info.generation.max(receipt.generation);
        ensure!(
            receipt.outcome == InputOutcome::Applied,
            "host input outcome uncertain; do not retry"
        );
        if newest && nonempty {
            self.stop_requested.store(stopped, Ordering::Relaxed);
            info.stop_requested = stopped;
        }
        Ok(())
    }
    fn target(&self) -> Target {
        self.state.lock().unwrap().target.clone()
    }
    fn exit_code(&self) -> Option<i32> {
        self.state
            .lock()
            .unwrap()
            .exit
            .as_ref()
            .and_then(|e| e.code.or_else(|| e.signal.map(|s| 128 + s)))
    }
    fn finish_exit(&self) {
        if let Some(code) = self.exit_code() {
            let _ = self.tx.send(TermEvent::Data(Bytes::from_static(
                crate::terminal_modes::INPUT_RESET,
            )));
            let _ = self.tx.send(TermEvent::Exit);
            if let Some(callback) = self.callback.lock().unwrap().take() {
                std::thread::spawn(move || callback(code));
            }
        }
    }
    fn request(&self, command: Command) -> Result<Value> {
        let result = self.host.request(command);
        if let Err(error) = &result
            && !error.is::<client::RemoteError>()
        {
            *self.error.lock().unwrap() = Some(error.to_string());
        }
        result
    }
    fn operation(&self, command: Command) -> Result<()> {
        let info: runtime::Info = serde_json::from_value(self.request(command)?)?;
        self.observe(info);
        // Binding a conversation can clear reports and title without PTY output.
        self.observation.lock().unwrap().take();
        Ok(())
    }
    fn input(&self, bytes: &[u8], source: InputSource, expected: Option<u64>) -> Result<()> {
        let _profile =
            crate::pty_host::profile::scope!("facade_input", Some(self.target().terminal.as_str()));
        {
            let _configure = crate::pty_host::profile::scope!(
                "facade_input_configure",
                Some(self.target().terminal.as_str()),
            );
            self.host.configure(&self.settings.read().unwrap())?;
        }
        let _waiting = crate::pty_host::profile::scope!(
            "facade_input_wait",
            Some(self.target().terminal.as_str())
        );
        let (answer, receiver) = answer();
        self.host
            .calls
            .send(Call::Input(
                self.target(),
                source,
                expected,
                bytes.into(),
                answer,
            ))
            .context("host controller ended")?;
        let receipt = wait(|| receiver.recv()).context("host input ended")??;
        self.observe_receipt(receipt, !bytes.is_empty(), bytes.contains(&3))
    }

    async fn input_async(
        &self,
        bytes: Vec<u8>,
        source: InputSource,
        expected: Option<u64>,
    ) -> Result<()> {
        let _profile =
            crate::pty_host::profile::scope!("facade_input", Some(self.target().terminal.as_str()));
        let settings = self.settings.read().unwrap().clone();
        self.host.configure_async(settings).await?;
        let _waiting = crate::pty_host::profile::scope!(
            "facade_input_wait",
            Some(self.target().terminal.as_str())
        );
        let stopped = bytes.contains(&3);
        let nonempty = !bytes.is_empty();
        let (answer, receiver) = async_answer();
        self.host
            .calls
            .send(Call::Input(self.target(), source, expected, bytes, answer))
            .context("input outcome uncertain; do not retry")?;
        let receipt = receiver
            .await
            .context("input outcome uncertain; do not retry")??;
        self.observe_receipt(receipt, nonempty, stopped)
    }
    #[cfg_attr(test, track_caller)]
    fn view(&self, count: usize, history: usize) -> Result<engine::View> {
        if self.host.offline {
            let info = self.state.lock().unwrap().clone();
            let saved = runtime::read_checkpoint(&self.host.manifest.directory, &info)?;
            let mut display =
                crate::terminal_screen::new(info.grid.rows.get(), info.grid.cols.get(), 100_000);
            display.vt_write(&saved);
            return Ok(engine::View {
                sequence: info.sequence,
                grid: info.grid,
                paused: false,
                exit: info.exit,
                last_output_at: info.last_output_at,
                screen: crate::terminal_screen::read(&display, count, history),
                title: None,
                reports: Vec::new(),
            });
        }
        #[cfg(test)]
        self.screen_reads.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        {
            *self
                .screen_callers
                .lock()
                .unwrap()
                .entry(std::panic::Location::caller().to_string())
                .or_default() += 1;
        }
        let value = self.request(Command::ReadScreen {
            target: self.target(),
            lines: count.min(u32::MAX as usize) as u32,
            history: history.min(u32::MAX as usize) as u32,
        })?;
        let info: runtime::Info = serde_json::from_value(value["info"].clone())?;
        self.observe(info.clone());
        if let Some(view) = value.get("view") {
            return Ok(serde_json::from_value(view.clone())?);
        }
        Ok(engine::View {
            sequence: info.sequence,
            grid: info.grid,
            paused: false,
            exit: info.exit,
            last_output_at: info.last_output_at,
            screen: serde_json::from_value(value["screen"].clone())?,
            title: None,
            reports: Vec::new(),
        })
    }
}

#[derive(Clone)]
enum Backend {
    Direct(Arc<Direct>),
    Hosted(Arc<Hosted>),
}
pub struct Terminal {
    backend: Backend,
    #[cfg(test)]
    fixture_root: Option<Arc<crate::fixture_cleanup::FixtureRoot>>,
}

macro_rules! delegate {
    (@direct $term:ident, $name:ident($($arg:ident),*), $body:block) => {{
        let $name = $term;
        $body
    }};
    (@direct $term:ident, $name:ident($($arg:ident),*)) => { $term.$name($($arg),*) };
    ($(fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $result:ty $body:block $(direct $direct:block)?)*) => {$(
        #[cfg_attr(test, track_caller)]
        pub fn $name(&self $(, $arg: $ty)*) -> $result {
            match &self.backend { Backend::Direct(term) => delegate!(@direct term, $name($($arg),*) $(, $direct)?), Backend::Hosted(hosted) => {
                let $name = hosted; $body
            }}
        }
    )*};
}

impl Terminal {
    pub fn observed_screen(&self) -> crate::terminal_screen::Screen {
        match &self.backend {
            Backend::Direct(term) => term.read_screen(usize::MAX, 0),
            Backend::Hosted(term) => term
                .observed_view(usize::MAX)
                .map(|view| view.screen)
                .unwrap_or_else(|_| self.read_screen(usize::MAX, 0)),
        }
    }

    pub fn observed_tail(&self, count: usize) -> Vec<String> {
        let lines = self.observed_screen().lines;
        let mut lines: Vec<_> = lines
            .into_iter()
            .rev()
            .take(200)
            .filter(|line| !line.trim().is_empty())
            .take(count)
            .collect();
        lines.reverse();
        lines
    }
    #[cfg(test)]
    pub(crate) fn screen_callers(&self) -> BTreeMap<String, u64> {
        match &self.backend {
            Backend::Hosted(term) => std::mem::take(&mut *term.screen_callers.lock().unwrap()),
            Backend::Direct(_) => BTreeMap::new(),
        }
    }
    #[cfg(test)]
    pub(crate) fn screen_reads(&self) -> u64 {
        match &self.backend {
            Backend::Hosted(term) => term.screen_reads.load(Ordering::Relaxed),
            Backend::Direct(_) => panic!("screen request counting needs a hosted terminal"),
        }
    }
    pub async fn write_async(&self, bytes: Vec<u8>) -> Result<()> {
        match &self.backend {
            Backend::Hosted(term) => term.input_async(bytes, InputSource::Automated, None).await,
            Backend::Direct(_) => self.blocking(move |term| term.write(&bytes)).await,
        }
    }
    pub async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> T {
        let term = Self {
            backend: self.backend.clone(),
            #[cfg(test)]
            fixture_root: self.fixture_root.clone(),
        };
        blocking(move || work(&term)).await
    }

    pub async fn viewer_input_async(&self, bytes: Vec<u8>) -> Result<()> {
        match &self.backend {
            Backend::Hosted(term) => {
                term.viewer_at.store(now_ms(), Ordering::Relaxed);
                term.input_async(bytes, InputSource::Human, None).await
            }
            Backend::Direct(_) => self.blocking(move |term| term.viewer_input(&bytes)).await,
        }
    }

    pub async fn typed_input_async(&self, bytes: Vec<u8>) -> Result<()> {
        match &self.backend {
            Backend::Hosted(term) => {
                term.viewer_at.store(0, Ordering::Relaxed);
                term.input_async(bytes, InputSource::Automated, None).await
            }
            Backend::Direct(_) => self.blocking(move |term| term.typed_input(&bytes)).await,
        }
    }
    #[cfg(test)]
    pub fn spawn(spec: Spawn<'_>, on_exit: impl FnOnce(i32) + Send + 'static) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            backend: Backend::Direct(Direct::spawn(spec, on_exit)?),
            fixture_root: None,
        }))
    }

    pub fn spawn_check(
        spec: Spawn<'_>,
        snapshot: Option<Snapshot>,
        settings: Arc<RwLock<TerminalSettings>>,
        io: Arc<CheckIo>,
    ) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            backend: Backend::Direct(Direct::spawn_check(spec, snapshot, settings, io)?),
            #[cfg(test)]
            fixture_root: None,
        }))
    }
    pub fn hosted_info(&self) -> Option<runtime::Info> {
        match &self.backend {
            Backend::Hosted(t) => Some(t.state.lock().unwrap().clone()),
            _ => None,
        }
    }
    pub fn bind_known_session(&self, run: &RunRecord) -> Result<()> {
        if let Backend::Hosted(term) = &self.backend {
            if let Some(session) = &run.session {
                term.operation(Command::BindSession {
                    target: term.target(),
                    conversation: Conversation {
                        agent: format!("{:?}", session.agent),
                        session: session.id.clone(),
                    },
                })?;
            }
        }
        Ok(())
    }
    pub fn transport_error(&self) -> Option<String> {
        match &self.backend {
            Backend::Hosted(t) => t.error.lock().unwrap().clone(),
            _ => None,
        }
    }
    pub fn ensure_control(&self) -> Result<()> {
        if let Backend::Hosted(term) = &self.backend {
            if term.state.lock().unwrap().exit.is_none() {
                term.view(0, 0)?;
            }
        }
        Ok(())
    }
    pub fn closed_when_idle(&self) -> bool {
        self.hosted_info().is_some_and(|i| {
            i.exit
                .is_some_and(|e| e.reason == CloseReason::ClosedWhenIdle)
        })
    }
    pub fn acknowledge_exit(&self) -> Result<()> {
        if let Backend::Hosted(t) = &self.backend {
            let info = t.state.lock().unwrap().clone();
            t.host.acknowledge(&info)?;
        }
        Ok(())
    }
    pub fn read_history(
        &self,
        before: u64,
        lines: u32,
    ) -> Result<crate::pty_host::retention::Page> {
        ensure!(
            lines > 0 && lines <= 1000,
            "history pages contain 1 to 1000 lines"
        );
        match &self.backend {
            Backend::Hosted(t) if t.host.offline => runtime::read_history(
                &t.host.manifest.directory,
                &t.state.lock().unwrap(),
                usize::try_from(before)?,
                lines as usize,
            ),
            Backend::Hosted(t) => Ok(serde_json::from_value(t.request(
                Command::ReadHistory {
                    target: t.target(),
                    before,
                    lines,
                },
            )?)?),
            Backend::Direct(_) => bail!("direct check terminals do not have archived history"),
        }
    }
    pub fn typed_input_at(&self, bytes: &[u8], generation: u64) -> Result<()> {
        match &self.backend {
            Backend::Hosted(t) => t.input(bytes, InputSource::Automated, Some(generation)),
            Backend::Direct(t) => t.write(bytes),
        }
    }
    pub fn presentation(&self) -> Result<Presentation> {
        self.presentation_history()
            .map(|(presentation, _)| presentation)
    }

    /// History before the in-memory rows in this same atomic presentation cut.
    pub fn presentation_history(&self) -> Result<(Presentation, Option<u64>)> {
        match &self.backend {
            Backend::Direct(t) => {
                let (frame, (rows, cols), exit, receiver) = t.subscribe_cut();
                Ok(((frame, grid(cols, rows)?, exit, receiver.into()), None))
            }
            Backend::Hosted(t) => {
                if t.host.offline {
                    let info = t.state.lock().unwrap().clone();
                    let bytes = runtime::read_checkpoint(&t.host.manifest.directory, &info)?;
                    let history_before =
                        info.history_total_lines.saturating_sub(info.history_lines) as u64;
                    return Ok((
                        (
                            Bytes::from(bytes),
                            info.grid,
                            t.exit_code(),
                            t.tx.subscribe(),
                        ),
                        Some(history_before),
                    ));
                }
                let (answer, receiver) = answer();
                t.host
                    .calls
                    .send(Call::Attach(t.clone(), answer))
                    .context("host controller ended")?;
                wait(|| receiver.recv()).context("host attach ended")?
            }
        }
    }
    pub fn subscribe(&self) -> (Bytes, Option<i32>, client::EventReceiver<TermEvent>) {
        match self.presentation() {
            Ok((frame, _, exit, receiver)) => (frame, exit, receiver),
            Err(error) => match &self.backend {
                Backend::Hosted(t) => {
                    *t.error.lock().unwrap() = Some(error.to_string());
                    (Bytes::new(), t.exit_code(), t.tx.subscribe())
                }
                Backend::Direct(_) => unreachable!("direct terminal grids are nonzero"),
            },
        }
    }
    /// Passive fitting uses the canonical grid returned by the same checkpoint cut.
    /// Consumers retain that canonical grid when interpreting the ordered live tail.
    pub fn subscribe_at(
        &self,
        cols: u16,
        rows: u16,
    ) -> Result<(Bytes, Option<i32>, client::EventReceiver<TermEvent>)> {
        grid(cols, rows)?;
        let (frame, canonical, exit, receiver) = self.presentation()?;
        let frame = if canonical == grid(cols, rows)? {
            frame
        } else {
            Bytes::from(crate::terminal_screen::fit_presentation(
                &frame,
                crate::terminal_screen::Size {
                    cols: canonical.cols.get(),
                    rows: canonical.rows.get(),
                },
                crate::terminal_screen::Size { cols, rows },
            ))
        };
        Ok((frame, exit, receiver))
    }
    delegate! {
        fn write(&self, bytes: &[u8]) -> Result<()> { write.input(bytes, InputSource::Automated, None) }
        fn typed_input(&self, bytes: &[u8]) -> Result<()> { typed_input.viewer_at.store(0, Ordering::Relaxed); typed_input.input(bytes, InputSource::Automated, None) } direct { typed_input.write(bytes) }
        fn viewer_input(&self, bytes: &[u8]) -> Result<()> { viewer_input.viewer_at.store(now_ms(), Ordering::Relaxed); viewer_input.input(bytes, InputSource::Human, None) } direct { viewer_input.write(bytes) }
        fn input_generation(&self) -> u64 { input_generation.state.lock().unwrap().generation } direct { let _ = input_generation; 0 }
        fn stop_requested(&self) -> bool { stop_requested.stop_requested.load(Ordering::Relaxed) || stop_requested.state.lock().unwrap().stop_requested } direct { let _ = stop_requested; false }
        fn check_message(&self, _message: &str) -> Result<()> { let _ = check_message; bail!("hosted terminals are not check logs") }
        fn reset_modes(&self) -> () { let _ = reset_modes.operation(Command::ResetModes { target: reset_modes.target() }); }
        fn note_viewer_activity(&self) -> () { note_viewer_activity.viewer_at.store(now_ms(), Ordering::Relaxed); } direct { let _ = note_viewer_activity; }
        fn pid(&self) -> Option<u32> { let info = pid.state.lock().unwrap(); info.exit.is_none().then_some(info.pid) }
        fn port_visibility(&self, visible: bool) -> () { if port_visibility.ports_visible.swap(visible, Ordering::Relaxed) && !visible { port_visibility.ports_hidden_at.store(now_ms(), Ordering::Relaxed); } }
        fn scan_ports(&self) -> bool { scan_ports.ports_visible.load(Ordering::Relaxed) || now_ms().saturating_sub(scan_ports.ports_hidden_at.load(Ordering::Relaxed)) <= 60_000 }
        fn foreground(&self) -> (Option<String>, bool) {
            // Foreground processes can change without producing PTY output.
            let _ = foreground.view(0, 0);
            let info = foreground.state.lock().unwrap();
            (info.foreground.clone(), info.running && info.exit.is_none())
        }
        fn resize(&self, cols: u16, rows: u16) -> Result<()> { if cols == 0 || rows == 0 { return Ok(()); } resize.viewer_at.store(now_ms(), Ordering::Relaxed); resize.operation(Command::Resize { target: resize.target(), grid: grid(cols, rows)? }) }
        fn kill(&self) -> () { kill.stop_requested.store(true, Ordering::Relaxed); let _ = kill.operation(Command::Kill { target: kill.target() }); }
        fn pause(&self) -> Result<()> { pause.operation(Command::Pause { target: pause.target() }) } direct { let _ = pause; bail!("check terminals cannot be paused") }
        fn resume(&self) -> Result<()> { resume.operation(Command::Resume { target: resume.target() }) } direct { let _ = resume; bail!("check terminals cannot be resumed") }
        fn paused(&self) -> bool { let info = paused.state.lock().unwrap(); info.paused && info.exit.is_none() } direct { let _ = paused; false }
        fn size(&self) -> (u16, u16) { let info = size.state.lock().unwrap(); (info.grid.rows.get(), info.grid.cols.get()) }
        fn exit_code(&self) -> Option<i32> { exit_code.exit_code() }
        fn last_output_at(&self) -> Option<u64> { match last_output_at.last_output.load(Ordering::Relaxed) { 0 => None, value => Some(value) } } direct { let _ = last_output_at; None }
        fn output_at(&self) -> u64 { output_at.state.lock().unwrap().last_output_at } direct { let _ = output_at; 0 }
        fn quiet_for(&self, now: u64, ms: u64) -> bool { let at = quiet_for.state.lock().unwrap().last_output_at; at > 0 && now.saturating_sub(at) >= ms } direct { let _ = (quiet_for, now, ms); false }
        fn quiet_ms(&self, now: u64) -> u64 { let info = quiet_ms.state.lock().unwrap(); now.saturating_sub(if info.last_output_at == 0 { info.started_at } else { info.last_output_at }) }
        fn program_status(&self) -> Vec<program_status::Record> { program_status.observed_view(0).map(|v| v.reports).unwrap_or_default() } direct { let _ = program_status; Vec::new() }
        fn chat_title(&self) -> Option<String> { chat_title.observed_view(0).ok().and_then(|v| v.title) } direct { let _ = chat_title; None }
        fn bind_program_run(&self, run: &RunRecord) -> () {
            if let Some(session) = &run.session {
                let _ = bind_program_run.operation(Command::BindSession { target: bind_program_run.target(),
                    conversation: Conversation { agent: format!("{:?}", session.agent), session: session.id.clone() } });
            }
        } direct { let _ = (bind_program_run, run); }
        fn program_status_for(&self, run: &RunRecord) -> Vec<program_status::Record> {
            if run.started_at.is_some_and(|at| at > program_status_for.state.lock().unwrap().started_at) { Vec::new() }
            else { program_status_for.observed_view(0).map(|v| v.reports).unwrap_or_default() }
        } direct { let _ = (program_status_for, run); Vec::new() }
        fn chat_title_for(&self, run: &RunRecord) -> Option<String> {
            if run.started_at.is_some_and(|at| at > chat_title_for.state.lock().unwrap().started_at) { None }
            else { chat_title_for.observed_view(0).ok().and_then(|v| v.title) }
        } direct { let _ = (chat_title_for, run); None }
        fn read_screen(&self, count: usize, history: usize) -> crate::terminal_screen::Screen {
            read_screen.view(count, history).map(|v| v.screen).unwrap_or_else(|error| {
                let info = read_screen.state.lock().unwrap();
                let terminal = crate::terminal_screen::new(info.grid.rows.get(), info.grid.cols.get(), 0);
                let mut screen = crate::terminal_screen::read(&terminal, 0, 0);
                screen.lines = vec![format!("Host unavailable: {error}")]; screen
            })
        }
    }
    #[cfg_attr(test, track_caller)]
    pub fn has_live_screen(&self) -> bool {
        match &self.backend {
            Backend::Direct(_) => false,
            Backend::Hosted(_) => {
                self.transport_error().is_none()
                    && self
                        .observed_screen()
                        .lines
                        .iter()
                        .any(|s| !s.trim().is_empty())
            }
        }
    }
    #[cfg_attr(test, track_caller)]
    pub fn heuristic_status(&self, now: u64, window: u64) -> TaskStatus {
        match &self.backend {
            Backend::Direct(_) => TaskStatus::Starting,
            Backend::Hosted(_) => {
                super::output_status(self.last_output_at(), self.has_live_screen(), now, window)
            }
        }
    }
    #[cfg_attr(test, track_caller)]
    pub fn lines(&self, n: usize) -> Vec<String> {
        self.read_screen(n, 0).lines
    }
    #[cfg_attr(test, track_caller)]
    pub fn tail(&self, n: usize) -> Vec<String> {
        let mut lines: Vec<_> = self
            .lines(200)
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        lines.split_off(lines.len().saturating_sub(n))
    }
    pub fn snapshot(&self) -> Snapshot {
        match &self.backend {
            Backend::Direct(t) => t.snapshot(),
            Backend::Hosted(t) => {
                let (bytes, _, _) = self.subscribe();
                let info = t.state.lock().unwrap().clone();
                let snapshot = Snapshot::new(info.grid.cols.get(), info.grid.rows.get(), &bytes);
                if info.kind == TerminalKind::Agent {
                    let mut display = snapshot.terminal();
                    display
                        .set_scrollback_max_bytes(Some(0))
                        .expect("agent previews contain live grids only");
                    Snapshot::capture(&display).sanitized()
                } else {
                    snapshot
                }
            }
        }
    }
    pub async fn stop(&self) {
        let _ = self.stop_owned().await;
    }
    pub async fn stop_owned(&self) -> Result<()> {
        match &self.backend {
            Backend::Direct(t) => {
                t.kill_and_wait().await;
                Ok(())
            }
            Backend::Hosted(t) => {
                if t.state.lock().unwrap().exit.is_some() {
                    return Ok(());
                }
                t.stop_requested.store(true, Ordering::Relaxed);
                let t = t.clone();
                blocking(move || {
                    t.operation(Command::Stop { target: t.target() })?;
                    ensure!(
                        t.state.lock().unwrap().exit.is_some(),
                        "host stop did not observe an exit"
                    );
                    Ok(())
                })
                .await
            }
        }
    }
    pub async fn kill_and_wait(&self) {
        let _ = self.kill_owned().await;
    }
    pub async fn kill_owned(&self) -> Result<()> {
        match &self.backend {
            Backend::Direct(t) => {
                t.kill_and_wait().await;
                Ok(())
            }
            Backend::Hosted(t) => {
                if t.state.lock().unwrap().exit.is_some() {
                    return Ok(());
                }
                let t = t.clone();
                blocking(move || {
                    t.operation(Command::Kill { target: t.target() })?;
                    ensure!(
                        t.state.lock().unwrap().exit.is_some(),
                        "host kill did not observe an exit"
                    );
                    Ok(())
                })
                .await
            }
        }
    }
    pub async fn interrupt_command(&self) {
        match &self.backend {
            Backend::Direct(t) => t.kill_and_wait().await,
            Backend::Hosted(t) => {
                let _ = t
                    .input_async(b"\x03".to_vec(), InputSource::Human, None)
                    .await;
                let _ = t
                    .host
                    .request_async(Command::Stop { target: t.target() })
                    .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn agent_cold_preview_keeps_its_live_grid_without_saving_scrollback() {
        let directory =
            Path::new("/tmp").join(format!("thc-{}", runtime::new_id().unwrap().as_str()));
        let _owned_root = crate::fixture_cleanup::FixtureRoot::new(directory.clone()).unwrap();
        let host = Host::fixture(&directory).unwrap();
        let term = host.create(TerminalKind::Agent, Owner { tenant: Id::new("tenant").unwrap(), workspace: Id::new("root").unwrap() },
            Spawn { program: "/bin/sh", args: &["-c".into(), "stty -echo; read go; i=0; while [ $i -lt 300 ]; do printf 'old-%04d\\r\\n' $i; i=$((i+1)); done; printf LIVE; exec sleep 30".into()],
                cwd: Path::new("/tmp"), env: &[], cols: 40, rows: 5 }, Arc::default(), |_| {}).unwrap();
        term.typed_input(b"go\r").unwrap();
        crate::test_wait::timeout(async {
            while !term.lines(10).join("\n").contains("LIVE")
                || term.hosted_info().unwrap().history_bytes == 0
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(term.hosted_info().unwrap().history_bytes > 0);
        let saved = term.snapshot();
        let display = saved.terminal();
        assert_eq!(display.scrollback_rows().unwrap(), 0);
        assert!(saved.history.is_empty());
        assert!(crate::terminal_screen::text(&display).contains("LIVE"));
        assert_eq!(term.input_generation(), 1);
        term.kill_and_wait().await;
        drop(term);
        drop(host);
        crate::fixture_cleanup::cleanup_fixture(&directory).unwrap();
    }

    #[tokio::test]
    async fn hosted_primitives_preserve_pid_generation_pause_screen_and_real_exit() {
        let directory = Path::new("/tmp").join(format!(
            "treadle-facade-{}",
            runtime::new_id().unwrap().as_str()
        ));
        let _owned_root = crate::fixture_cleanup::FixtureRoot::new(directory.clone()).unwrap();
        let host = Host::fixture(&directory).unwrap();
        let exits = Arc::new(AtomicU64::new(0));
        let exit_count = exits.clone();
        let term = host
            .create(
                TerminalKind::Shell,
                Owner {
                    tenant: Id::new("tenant").unwrap(),
                    workspace: Id::new("root").unwrap(),
                },
                Spawn {
                    program: "/bin/sh",
                    args: &[
                        "-c".into(),
                        "stty -echo; printf READY; read line; printf '\\r\\n%s' \"$line\"; exit 7"
                            .into(),
                    ],
                    cwd: Path::new("/tmp"),
                    env: &[],
                    cols: 50,
                    rows: 8,
                },
                Arc::default(),
                move |code| {
                    assert_eq!(code, 7);
                    exit_count.fetch_add(1, Ordering::Relaxed);
                },
            )
            .unwrap();
        let pid = term.pid().unwrap();
        crate::test_wait::timeout(async {
            while !term.lines(10).join("\n").contains("READY") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let (_, _, mut first_viewer) = term.subscribe();
        assert_eq!(
            serde_json::to_value(term.read_screen(10, 0).modes).unwrap(),
            serde_json::to_value(crate::terminal_modes::Modes::default()).unwrap()
        );
        let (fitted, _, _) = term.subscribe_at(30, 14).unwrap();
        assert_eq!(term.size(), (8, 50));
        assert_eq!(term.pid(), Some(pid));
        let mut fitted_viewer = crate::terminal_screen::new(14, 30, 100);
        fitted_viewer.vt_write(&fitted);
        assert!(crate::terminal_screen::text(&fitted_viewer).contains("READY"));
        assert!(matches!(first_viewer.try_recv(), Ok(TermEvent::Data(_))));
        term.pause().unwrap();
        assert!(term.paused());
        term.resume().unwrap();
        assert_eq!(term.pid(), Some(pid));
        term.resize(60, 12).unwrap();
        assert_eq!(term.size(), (12, 60));
        if let Backend::Hosted(hosted) = &term.backend {
            // A resize ACK and another caller's cached observation can cross.
            hosted.state.lock().unwrap().grid = grid(50, 8).unwrap();
        }
        let (_, canonical, _, _) = term.presentation().unwrap();
        assert_eq!(canonical, grid(60, 12).unwrap());
        assert_eq!(term.size(), (12, 60));
        term.typed_input_at(b"hello\r", 0).unwrap();
        assert_eq!(term.input_generation(), 1);
        assert!(term.typed_input_at(b"again\r", 0).is_err());
        crate::test_wait::timeout(async {
            while term.exit_code().is_none() || exits.load(Ordering::Relaxed) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(term.exit_code(), Some(7));
        assert!(term.lines(10).join("\n").contains("hello"));
        assert_eq!(exits.load(Ordering::Relaxed), 1);
        drop(term);
        drop(host);
        crate::fixture_cleanup::cleanup_fixture(&directory).unwrap();
    }
}

#[cfg(test)]
#[path = "facade_transport_tests.rs"]
mod transport_tests;

#[cfg(test)]
#[path = "direct_migration_tests.rs"]
mod direct_migration_tests;

#[cfg(test)]
#[path = "facade_fixture.rs"]
mod fixture;
#[cfg(test)]
use fixture::fixture_runtimes;
