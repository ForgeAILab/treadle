use super::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

struct Lease {
    release: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    status: Arc<Mutex<Status>>,
}

/// The one machine server state that the sidebar badge, status bar,
/// Settings › Projects and the project ⋯ menu all read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServerConnection {
    /// The app holds the lease.
    Connected,
    /// The lease is lost, but the pid in `run/server.json` is alive.
    Reconnecting,
    /// That pid is dead, or there is no marker for this socket.
    Stopped,
}

/// When and why the server stopped. Both come from `run/last-exit.json`, and
/// only when its pid matches the dead marker; a hard kill leaves neither.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stop {
    pub at_ms: Option<u64>,
    pub reason: Option<String>,
}

impl Stop {
    /// The reason as the status bar shows it: `lease expired after 60s`
    /// reads `lease expired`; other reasons are shown as recorded.
    pub(crate) fn short_reason(&self) -> Option<&str> {
        self.reason.as_deref().map(|reason| {
            if reason.starts_with("lease expired") {
                "lease expired"
            } else {
                reason
            }
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Probe {
    Alive,
    /// The marker for this socket names a dead pid.
    Dead(Stop),
    /// No marker describes this socket.
    Missing,
}

/// Verifies the server behind `socket` from its marker. The marker sits
/// beside the socket, or in the server home's run directory when a long home
/// moved the socket to `/tmp`.
fn probe(socket: &Path, home_run: &Path) -> Probe {
    for run in socket.parent().into_iter().chain([home_run]) {
        let Some(marker) = std::fs::read(run.join("server.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<crate::project_store::Marker>(&bytes).ok())
            .filter(|marker| marker.socket.as_deref() == Some(socket))
        else {
            continue;
        };
        if crate::project_store::pid_alive(marker.pid) {
            return Probe::Alive;
        }
        let stop = crate::project_store::matching_exit(run, marker.pid)
            .map(|exit| Stop {
                at_ms: Some(exit.at_ms),
                reason: Some(exit.reason),
            })
            .unwrap_or_default();
        return Probe::Dead(stop);
    }
    Probe::Missing
}

/// The single automatic start: only when the server has just become verified
/// Stopped, at most once every ten minutes, regardless of the stop reason.
#[derive(Debug)]
pub(crate) struct AutoStart {
    last: Option<Instant>,
    armed: bool,
}

impl Default for AutoStart {
    fn default() -> Self {
        Self {
            last: None,
            armed: true,
        }
    }
}

impl AutoStart {
    pub(crate) const EVERY: Duration = Duration::from_secs(600);

    /// Returns true once, on the observation that first sees Stopped, when an
    /// automatic start is allowed at `now`.
    pub(crate) fn observe(&mut self, connection: ServerConnection, now: Instant) -> bool {
        if connection != ServerConnection::Stopped {
            self.armed = true;
            return false;
        }
        if !std::mem::take(&mut self.armed) {
            return false;
        }
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < Self::EVERY)
        {
            return false;
        }
        self.last = Some(now);
        true
    }

    /// Counts as an automatic start at `now`, so none follows for ten minutes.
    pub(crate) fn spend(&mut self, now: Instant) {
        self.last = Some(now);
    }
}

/// How long the status bar says the server was restarted automatically.
pub(crate) const RESTARTED_NOTICE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Status {
    held: bool,
    stop: Option<Stop>,
    as_of_ms: Option<u64>,
    starting: Option<Stop>,
    start_failed: Option<String>,
    restarted: Option<(Instant, Stop)>,
    auto: AutoStart,
    auto_due: bool,
}

impl Status {
    fn connected(&mut self, now_ms: u64) {
        self.held = true;
        self.stop = None;
        self.as_of_ms = Some(now_ms);
        self.start_failed = None;
        self.observe(Instant::now());
    }

    /// A lost lease is Reconnecting until the probe proves the pid dead or
    /// finds no marker for the server the app started. Without a socket to
    /// probe (TCP attachments) it stays Reconnecting.
    fn lost(&mut self, probe: Option<Probe>, now: Instant) {
        self.held = false;
        self.stop = match probe {
            Some(Probe::Dead(stop)) => Some(stop),
            Some(Probe::Missing) => Some(Stop::default()),
            Some(Probe::Alive) | None => None,
        };
        self.observe(now);
    }

    fn observe(&mut self, now: Instant) {
        let connection = self.connection();
        if self.auto.observe(connection, now) && self.starting.is_none() {
            self.auto_due = true;
        }
        if connection != ServerConnection::Stopped {
            self.auto_due = false;
        }
    }

    fn connection(&self) -> ServerConnection {
        if self.held {
            ServerConnection::Connected
        } else if self.stop.is_some() {
            ServerConnection::Stopped
        } else {
            ServerConnection::Reconnecting
        }
    }

    fn snapshot(&self, now: Instant) -> ServerStatus {
        let connection = self.connection();
        ServerStatus {
            connection,
            stop: self.stop.clone(),
            as_of_ms: self
                .as_of_ms
                .filter(|_| connection != ServerConnection::Connected),
            starting: self.starting.is_some(),
            start_failed: self.start_failed.clone(),
            restarted: self
                .restarted
                .as_ref()
                .filter(|(at, _)| now.saturating_duration_since(*at) < RESTARTED_NOTICE)
                .map(|(_, stop)| stop.clone()),
        }
    }
}

/// What the app knows about one machine server, at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServerStatus {
    pub connection: ServerConnection,
    /// Set while Stopped.
    pub stop: Option<Stop>,
    /// While not Connected: the last lease acknowledgement, which cached
    /// project data is as of.
    pub as_of_ms: Option<u64>,
    pub starting: bool,
    /// The last `server.log` line after Start server failed.
    pub start_failed: Option<String>,
    /// The stop an automatic start recovered from, for ten seconds.
    pub restarted: Option<Stop>,
}

fn with_status<T>(endpoint: &Endpoint, read: impl FnOnce(&mut Status) -> T) -> Option<T> {
    let leases = leases().lock().unwrap();
    let mut status = leases
        .get(&endpoint.machine().url())?
        .status
        .lock()
        .unwrap();
    Some(read(&mut status))
}

/// A local server the app holds no lease on is still verified: when the
/// marker for its socket names a dead pid, it is Stopped.
fn unleased(endpoint: &Endpoint, home_run: &Path) -> Option<ServerStatus> {
    let Probe::Dead(stop) = probe(endpoint.socket.as_deref()?, home_run) else {
        return None;
    };
    Some(ServerStatus {
        connection: ServerConnection::Stopped,
        stop: Some(stop),
        as_of_ms: None,
        starting: false,
        start_failed: None,
        restarted: None,
    })
}

pub(crate) fn state(endpoint: &Endpoint) -> Option<ServerConnection> {
    status(endpoint).map(|status| status.connection)
}

pub(crate) fn status(endpoint: &Endpoint) -> Option<ServerStatus> {
    with_status(endpoint, |status| status.snapshot(Instant::now()))
        .or_else(|| unleased(endpoint, &crate::project_store::run_dir()))
}

/// Marks a Start server as running; false while another one is.
pub(crate) fn begin_start(endpoint: &Endpoint) -> bool {
    with_status(endpoint, |status| {
        if status.starting.is_some() {
            return false;
        }
        status.starting = Some(status.stop.clone().unwrap_or_default());
        status.start_failed = None;
        status.auto_due = false;
        true
    })
    .unwrap_or(true)
}

/// Records how a Start server ended. An automatic one that succeeded shows
/// the restarted notice for ten seconds; a failure keeps the log line.
pub(crate) fn finish_start(endpoint: &Endpoint, result: Result<(), String>, automatic: bool) {
    with_status(endpoint, |status| {
        let stop = status.starting.take().unwrap_or_default();
        match result {
            Ok(()) => {
                status.start_failed = None;
                if automatic {
                    status.restarted = Some((Instant::now(), stop));
                }
            }
            Err(line) => status.start_failed = Some(line),
        }
    });
}

/// True once when the automatic start is due for this machine.
pub(crate) fn take_auto_start(endpoint: &Endpoint) -> bool {
    let leases = leases().lock().unwrap();
    let Some(lease) = leases.get(&endpoint.machine().url()) else {
        return false;
    };
    !lease.release.load(Ordering::Acquire)
        && std::mem::take(&mut lease.status.lock().unwrap().auto_due)
}

/// Uses up the automatic start, as if one had just run.
pub(crate) fn spend_auto_start(endpoint: &Endpoint) {
    with_status(endpoint, |status| {
        status.auto.spend(Instant::now());
        status.auto_due = false;
    });
}

/// Gives `endpoint` a lease in the given state without a server, for tests
/// of the surfaces that read it; `None` releases its lease, real or not.
#[cfg(test)]
pub(crate) fn set_test_state(endpoint: &Endpoint, state: Option<(ServerConnection, Stop)>) {
    let key = endpoint.machine().url();
    let Some((connection, stop)) = state else {
        let lease = leases().lock().unwrap().remove(&key);
        if let Some(mut lease) = lease {
            lease.release.store(true, Ordering::Release);
            if let Some(thread) = lease.thread.take() {
                let _ = thread.join();
            }
        }
        return;
    };
    let mut status = Status {
        held: connection == ServerConnection::Connected,
        stop: (connection == ServerConnection::Stopped).then_some(stop),
        as_of_ms: Some(1),
        ..Default::default()
    };
    status.auto.spend(Instant::now());
    leases().lock().unwrap().insert(
        key,
        Lease {
            release: Arc::new(AtomicBool::new(false)),
            thread: None,
            status: Arc::new(Mutex::new(status)),
        },
    );
}

/// The local machine server's open projects, as its lease last pushed them:
/// on connect, then after every open or close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServerProjects {
    pub repos: Vec<PathBuf>,
}

#[derive(Default)]
struct ProjectListeners {
    latest: Option<ServerProjects>,
    senders: Vec<async_util::Sender<ServerProjects>>,
}

fn project_listeners() -> &'static Mutex<ProjectListeners> {
    static LISTENERS: OnceLock<Mutex<ProjectListeners>> = OnceLock::new();
    LISTENERS.get_or_init(Default::default)
}

/// Every project list the local server pushes, starting with the latest.
pub(crate) fn server_projects() -> Receiver<ServerProjects> {
    let (sender, receiver) = async_util::unbounded();
    let mut listeners = project_listeners().lock().unwrap();
    if let Some(latest) = &listeners.latest {
        let _ = sender.try_send(latest.clone());
    }
    listeners.senders.push(sender);
    receiver
}

fn publish_projects(projects: ServerProjects) {
    let mut listeners = project_listeners().lock().unwrap();
    listeners
        .senders
        .retain(|sender| sender.try_send(projects.clone()).is_ok());
    listeners.latest = Some(projects);
}

/// Only the server `run/server.json` names lists repos this app opens on it;
/// a development endpoint's server can live in another Treadle home.
fn local_machine(socket: &Path, home_run: &Path) -> bool {
    std::fs::read(home_run.join("server.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<crate::project_store::Marker>(&bytes).ok())
        .is_some_and(|marker| marker.socket.as_deref() == Some(socket))
}

fn leases() -> &'static Mutex<HashMap<String, Lease>> {
    static LEASES: OnceLock<Mutex<HashMap<String, Lease>>> = OnceLock::new();
    LEASES.get_or_init(Default::default)
}

pub(crate) fn hold(endpoint: &Endpoint) {
    if endpoint.project_id().is_none() {
        return;
    }
    hold_machine(endpoint);
}

pub(crate) fn hold_machine(endpoint: &Endpoint) {
    crate::app_lifecycle::Preferences::lease_grace_seconds();
    let endpoint = endpoint.machine();
    let key = endpoint.url();
    let mut leases = leases().lock().unwrap();
    if leases.contains_key(&key) {
        return;
    }
    let release = Arc::new(AtomicBool::new(false));
    let stop = release.clone();
    let status = Arc::new(Mutex::new(Status::default()));
    let live = status.clone();
    let thread = thread::spawn(move || {
        let home_run = crate::project_store::run_dir();
        while !stop.load(Ordering::Acquire) {
            let result = connection(&endpoint, &home_run, &stop, &live);
            if result.is_err() && !stop.load(Ordering::Acquire) {
                let was_connected = {
                    let mut status = live.lock().unwrap();
                    let connected = status.held;
                    status.lost(None, Instant::now());
                    connected
                };
                if was_connected {
                    eprintln!(
                        "treadle: app lease dropped: {}; reconnecting now",
                        result.unwrap_err()
                    );
                    continue;
                }
                let probe = endpoint
                    .socket
                    .as_deref()
                    .map(|socket| probe(socket, &home_run));
                live.lock().unwrap().lost(probe, Instant::now());
                thread::sleep(Duration::from_millis(200));
            }
        }
    });
    leases.insert(
        key,
        Lease {
            release,
            thread: Some(thread),
            status,
        },
    );
}

fn connection(
    endpoint: &Endpoint,
    home_run: &Path,
    release: &AtomicBool,
    status: &Mutex<Status>,
) -> Result<(), Box<dyn std::error::Error>> {
    use tungstenite::client::IntoClientRequest;
    let local = endpoint
        .socket
        .as_deref()
        .is_some_and(|socket| local_machine(socket, home_run));
    let socket = endpoint.connect(TIMEOUT)?;
    let mut request = format!("ws://{}/api/lease", endpoint.authority).into_client_request()?;
    if let Some(token) = &endpoint.token {
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            format!("treadle.{token}").parse()?,
        );
    }
    let (mut socket, _) = tungstenite::client(request, socket)?;
    socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut heartbeat = Instant::now() - Duration::from_secs(3);
    let mut acknowledged = Instant::now();
    loop {
        if release.load(Ordering::Acquire) {
            socket.send(Message::Text("{\"shutdown_now\":true}".into()))?;
            return Ok(());
        }
        if heartbeat.elapsed() >= Duration::from_secs(2) {
            let grace = crate::app_lifecycle::Preferences::lease_grace_seconds();
            socket.send(Message::Text(
                json!({"heartbeat":true,"grace_seconds":grace})
                    .to_string()
                    .into(),
            ))?;
            heartbeat = Instant::now();
        }
        match socket.read() {
            Ok(Message::Close(_)) => return Err("server closed lease".into()),
            Ok(Message::Text(text)) => {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                if local && let Some(repos) = value["projects"].as_array() {
                    publish_projects(ServerProjects {
                        repos: repos
                            .iter()
                            .filter_map(|repo| repo.as_str().map(PathBuf::from))
                            .collect(),
                    });
                }
                if value["lease"].is_u64() || value["heartbeat"] == true {
                    acknowledged = Instant::now();
                    status
                        .lock()
                        .unwrap()
                        .connected(crate::workspace_report::now_ms());
                }
            }
            Ok(_) => {}
            Err(WsError::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error.into()),
        }
        if acknowledged.elapsed() >= Duration::from_secs(60) {
            return Err("no lease acknowledgement for 60s".into());
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn a_dropped_lease_reconnects_in_under_a_second_and_sends_cached_grace() {
        let run = Run(std::path::PathBuf::from(format!(
            "/tmp/tr-app-lease-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        crate::fixture_cleanup::create_fixture_dirs(&run.0).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(run.socket()).unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint::unix(run.socket());
        struct Held(Endpoint);
        impl Drop for Held {
            fn drop(&mut self) {
                let lease = leases().lock().unwrap().remove(&self.0.url());
                if let Some(mut lease) = lease {
                    lease.release.store(true, Ordering::Release);
                    if let Some(thread) = lease.thread.take() {
                        thread.join().unwrap();
                    }
                }
            }
        }
        hold_machine(&endpoint);
        let _held = Held(endpoint.clone());
        let accept = |deadline: Instant| loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let mut socket = tungstenite::accept(stream).unwrap();
                    socket.send(Message::Text("{\"lease\":1}".into())).unwrap();
                    let heartbeat: serde_json::Value =
                        serde_json::from_str(&socket.read().unwrap().into_text().unwrap()).unwrap();
                    assert_eq!(heartbeat["heartbeat"], true);
                    assert_eq!(
                        heartbeat["grace_seconds"],
                        crate::app_lifecycle::Preferences::lease_grace_seconds()
                    );
                    return socket;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "lease failed to reconnect within one second"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        let mut socket = accept(Instant::now() + Duration::from_secs(1));
        let deadline = Instant::now() + Duration::from_secs(1);
        while state(&endpoint) != Some(ServerConnection::Connected) {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        socket.close(None).unwrap();
        drop(socket);
        let _reconnected = accept(Instant::now() + Duration::from_secs(1));
    }

    #[test]
    fn only_the_local_server_publishes_its_project_pushes() {
        let run = Run::new();
        let listener = std::os::unix::net::UnixListener::bind(run.socket()).unwrap();
        let endpoint = Endpoint::unix(run.socket());
        let updates = server_projects();
        let lease = |messages: &'static [&'static str]| {
            let release = Arc::new(AtomicBool::new(false));
            let status = Arc::new(Mutex::new(Status::default()));
            let client = {
                let (endpoint, home_run) = (endpoint.clone(), run.0.clone());
                let (release, status) = (release.clone(), status.clone());
                thread::spawn(move || {
                    connection(&endpoint, &home_run, &release, &status).map_err(|e| e.to_string())
                })
            };
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            for message in messages {
                socket.send(Message::Text((*message).into())).unwrap();
            }
            // The last message is a heartbeat, read after every push before it.
            crate::test_wait::until("lease acknowledged", || {
                status.lock().unwrap().held.then_some(())
            });
            release.store(true, Ordering::Release);
            client.join().unwrap().unwrap();
        };
        // No marker names this socket yet: another home's server.
        lease(&[r#"{"lease":1,"projects":["/other"]}"#]);
        assert!(updates.try_recv().is_err());
        run.marker(std::process::id());
        lease(&[
            r#"{"projects":["/a"]}"#,
            r#"{"projects":["/a","/b"]}"#,
            r#"{"heartbeat":true}"#,
        ]);
        let first = updates.try_recv().unwrap();
        let second = updates.try_recv().unwrap();
        assert_eq!(first.repos, [PathBuf::from("/a")]);
        assert_eq!(second.repos, [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(updates.try_recv().is_err());
    }

    struct Run(std::path::PathBuf);
    impl Run {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "treadle-lease-probe-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            crate::fixture_cleanup::create_fixture_dirs(&path).unwrap();
            Self(path)
        }
        fn socket(&self) -> std::path::PathBuf {
            self.0.join("treadle.sock")
        }
        fn marker(&self, pid: u32) {
            std::fs::write(
                self.0.join("server.json"),
                json!({"pid":pid,"socket":self.socket()}).to_string(),
            )
            .unwrap();
        }
        fn exit(&self, pid: u32, reason: &str) {
            std::fs::write(
                self.0.join("last-exit.json"),
                json!({"pid":pid,"build_id":"b","reason":reason,"at_ms":1_793_996_820_000u64})
                    .to_string(),
            )
            .unwrap();
        }
    }
    impl Drop for Run {
        fn drop(&mut self) {
            let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
        }
    }

    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    /// An exited child that is not reaped yet: `kill(pid, 0)` still succeeds.
    pub(crate) fn zombie() -> std::process::Child {
        let child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.id() as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            },
            0
        );
        assert_eq!(unsafe { libc::kill(child.id() as i32, 0) }, 0);
        child
    }

    #[test]
    fn an_unreaped_server_is_dead_and_its_lease_reaches_stopped() {
        let run = Run::new();
        let mut server = zombie();
        assert!(!crate::project_store::pid_alive(server.id()));
        run.marker(server.id());
        run.exit(server.id(), "lease expired after 60s");
        let stop = Stop {
            at_ms: Some(1_793_996_820_000),
            reason: Some("lease expired after 60s".into()),
        };
        assert_eq!(probe(&run.socket(), &run.0), Probe::Dead(stop.clone()));
        let endpoint = Endpoint::unix(run.socket()).project("one");
        hold(&endpoint);
        let deadline = Instant::now() + Duration::from_secs(10);
        while state(&endpoint) != Some(ServerConnection::Stopped) {
            assert!(Instant::now() < deadline, "{:?}", status(&endpoint));
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(status(&endpoint).unwrap().stop, Some(stop));
        set_test_state(&endpoint, None);
        server.wait().unwrap();
    }

    #[test]
    fn a_dead_server_is_stopped_without_a_lease_and_a_missing_one_is_unknown() {
        let run = Run::new();
        let endpoint = Endpoint::unix(run.socket()).project("one");
        assert_eq!(unleased(&endpoint, &run.0), None, "no marker, no verdict");
        let mut server = zombie();
        run.marker(server.id());
        assert_eq!(
            unleased(&endpoint, &run.0).map(|status| status.connection),
            Some(ServerConnection::Stopped)
        );
        server.wait().unwrap();
        run.marker(std::process::id());
        assert_eq!(
            unleased(&endpoint, &run.0),
            None,
            "a live pid is left to the polls"
        );
        assert_eq!(
            unleased(&Endpoint::parse("http://127.0.0.1:9").unwrap(), &run.0),
            None
        );
    }

    #[test]
    fn stopped_needs_a_dead_marker_pid_and_the_reason_needs_a_matching_record() {
        let run = Run::new();
        let elsewhere = Run::new();
        assert_eq!(
            probe(&run.socket(), &elsewhere.0),
            Probe::Missing,
            "no marker"
        );
        run.marker(std::process::id());
        run.exit(std::process::id(), "lease expired after 60s");
        assert_eq!(probe(&run.socket(), &elsewhere.0), Probe::Alive);
        let dead = dead_pid();
        run.marker(dead);
        assert_eq!(
            probe(&run.socket(), &elsewhere.0),
            Probe::Dead(Stop::default()),
            "a record for another pid gives no time or reason"
        );
        run.exit(dead, "lease expired after 60s");
        let stop = Stop {
            at_ms: Some(1_793_996_820_000),
            reason: Some("lease expired after 60s".into()),
        };
        assert_eq!(
            probe(&run.socket(), &elsewhere.0),
            Probe::Dead(stop.clone())
        );
        assert_eq!(stop.short_reason(), Some("lease expired"));
        std::fs::write(
            run.0.join("server.json"),
            json!({"pid":dead,"socket":"/elsewhere.sock"}).to_string(),
        )
        .unwrap();
        assert_eq!(
            probe(&run.socket(), &elsewhere.0),
            Probe::Missing,
            "another socket's marker does not describe this server"
        );
        let moved = Run::new();
        std::fs::write(
            elsewhere.0.join("server.json"),
            json!({"pid":std::process::id(),"socket":moved.socket()}).to_string(),
        )
        .unwrap();
        assert_eq!(
            probe(&moved.socket(), &elsewhere.0),
            Probe::Alive,
            "a socket moved to /tmp is verified from the home's marker"
        );
    }

    #[test]
    fn lease_status_is_connected_reconnecting_or_stopped() {
        let now = Instant::now();
        let mut status = Status::default();
        assert_eq!(status.connection(), ServerConnection::Reconnecting);
        status.connected(5);
        assert_eq!(status.connection(), ServerConnection::Connected);
        assert_eq!(status.as_of_ms, Some(5));
        status.lost(Some(Probe::Alive), now);
        assert_eq!(status.connection(), ServerConnection::Reconnecting);
        assert!(
            !status.auto_due,
            "never starts a server while its pid is alive"
        );
        status.lost(None, now);
        assert_eq!(
            status.connection(),
            ServerConnection::Reconnecting,
            "an unverifiable attachment is never Stopped"
        );
        status.lost(Some(Probe::Missing), now);
        assert_eq!(
            status.connection(),
            ServerConnection::Stopped,
            "no marker for the app's own server is Stopped"
        );
        status.lost(Some(Probe::Dead(Stop::default())), now);
        assert_eq!(status.connection(), ServerConnection::Stopped);
        assert_eq!(
            status.as_of_ms,
            Some(5),
            "cached data stays as of the last lease"
        );
        status.connected(9);
        assert_eq!(status.connection(), ServerConnection::Connected);
        assert_eq!(status.stop, None);
    }

    #[test]
    fn automatic_start_runs_once_per_ten_minutes_only_from_stopped() {
        let start = Instant::now();
        let mut auto = AutoStart::default();
        let stopped = ServerConnection::Stopped;
        assert!(!auto.observe(ServerConnection::Reconnecting, start));
        assert!(auto.observe(stopped, start));
        assert!(
            !auto.observe(stopped, start + Duration::from_secs(1)),
            "staying Stopped does not retry"
        );
        assert!(!auto.observe(ServerConnection::Connected, start));
        assert!(
            !auto.observe(stopped, start + Duration::from_secs(599)),
            "a second stop inside ten minutes waits for the button"
        );
        assert!(!auto.observe(ServerConnection::Connected, start));
        assert!(auto.observe(stopped, start + AutoStart::EVERY));
        let mut spent = AutoStart::default();
        spent.spend(start);
        assert!(!spent.observe(stopped, start + Duration::from_secs(1)));
    }

    #[test]
    fn a_running_app_restarts_once_after_another_apps_verified_quit() {
        let now = Instant::now();
        let mut status = Status::default();
        let quit = Stop {
            at_ms: Some(2),
            reason: Some("app quit".into()),
        };
        status.lost(Some(Probe::Alive), now);
        assert!(!status.auto_due, "a live pid must not trigger a start");
        status.lost(Some(Probe::Dead(quit.clone())), now);
        assert!(std::mem::take(&mut status.auto_due));
        status.lost(Some(Probe::Dead(quit.clone())), now + AutoStart::EVERY);
        assert!(!status.auto_due, "staying stopped must not retry");
        status.connected(3);
        status.lost(
            Some(Probe::Dead(quit.clone())),
            now + Duration::from_secs(599),
        );
        assert!(!status.auto_due, "app quit shares the ten-minute limit");
        status.connected(4);
        status.lost(Some(Probe::Dead(quit)), now + AutoStart::EVERY);
        assert!(status.auto_due);
    }

    #[test]
    fn a_panic_exit_offers_one_restart_with_the_recorded_reason() {
        let endpoint = Endpoint::unix("/tmp/treadle-panic-auto-start-test.sock");
        let mut status = Status::default();
        status.connected(1);
        let stop = Stop {
            at_ms: Some(2),
            reason: Some("panic".into()),
        };
        status.lost(Some(Probe::Dead(stop.clone())), Instant::now());
        leases().lock().unwrap().insert(
            endpoint.url(),
            Lease {
                release: Arc::new(AtomicBool::new(false)),
                thread: None,
                status: Arc::new(Mutex::new(status)),
            },
        );
        assert!(take_auto_start(&endpoint));
        assert!(!take_auto_start(&endpoint));
        assert!(begin_start(&endpoint));
        assert!(self::status(&endpoint).unwrap().starting);
        finish_start(&endpoint, Ok(()), true);
        assert_eq!(self::status(&endpoint).unwrap().restarted, Some(stop));
        leases().lock().unwrap().remove(&endpoint.url());
    }

    #[test]
    fn a_quitting_app_does_not_consume_a_pending_automatic_start() {
        let endpoint = Endpoint::unix("/tmp/treadle-quitting-auto-start-test.sock");
        let mut status = Status::default();
        status.lost(Some(Probe::Dead(Stop::default())), Instant::now());
        assert!(status.auto_due);
        leases().lock().unwrap().insert(
            endpoint.url(),
            Lease {
                release: Arc::new(AtomicBool::new(true)),
                thread: None,
                status: Arc::new(Mutex::new(status)),
            },
        );
        let due = take_auto_start(&endpoint);
        leases().lock().unwrap().remove(&endpoint.url());
        assert!(!due, "a released lease belongs to an app that is quitting");
    }

    #[test]
    fn start_records_its_stop_for_the_notice_and_failures_keep_the_log_line() {
        let endpoint = Endpoint::unix("/tmp/treadle-start-notice-test.sock");
        let live = Arc::new(Mutex::new(Status::default()));
        leases().lock().unwrap().insert(
            endpoint.url(),
            Lease {
                release: Arc::new(AtomicBool::new(false)),
                thread: None,
                status: live.clone(),
            },
        );
        let stop = Stop {
            at_ms: Some(7),
            reason: Some("signal SIGTERM".into()),
        };
        live.lock()
            .unwrap()
            .lost(Some(Probe::Dead(stop.clone())), Instant::now());
        assert!(take_auto_start(&endpoint));
        assert!(!take_auto_start(&endpoint));
        assert!(begin_start(&endpoint));
        assert!(!begin_start(&endpoint), "one start at a time");
        assert!(status(&endpoint).unwrap().starting);
        live.lock().unwrap().connected(8);
        finish_start(&endpoint, Ok(()), true);
        let shown = status(&endpoint).unwrap();
        assert_eq!(shown.connection, ServerConnection::Connected);
        assert_eq!(shown.restarted, Some(stop));
        live.lock().unwrap().restarted.as_mut().unwrap().0 -= RESTARTED_NOTICE;
        assert_eq!(status(&endpoint).unwrap().restarted, None);
        live.lock()
            .unwrap()
            .lost(Some(Probe::Dead(Stop::default())), Instant::now());
        assert!(begin_start(&endpoint));
        finish_start(&endpoint, Err("bind: Address already in use".into()), false);
        let failed = status(&endpoint).unwrap();
        assert_eq!(failed.connection, ServerConnection::Stopped);
        assert_eq!(
            failed.start_failed.as_deref(),
            Some("bind: Address already in use")
        );
        assert_eq!(failed.restarted, None);
        leases().lock().unwrap().remove(&endpoint.url());
    }
}

pub(crate) fn release() {
    let leases = std::mem::take(&mut *leases().lock().unwrap());
    for lease in leases.values() {
        lease.release.store(true, Ordering::Release);
    }
    for mut lease in leases.into_values() {
        if let Some(thread) = lease.thread.take() {
            let _ = thread.join();
        }
    }
}
