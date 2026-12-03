use super::observations::Reports;
use super::wire::{CloseReason, Grid, Launch, TerminalKind};
use crate::terminal_colors::TerminalSettings;
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

pub const ORPHAN_IDLE: Duration = Duration::from_secs(60 * 60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub reason: CloseReason,
}

#[derive(Clone, Debug)]
pub enum Change {
    Output(Bytes),
    Resnapshot,
    Exit(Exit),
}

#[derive(Clone, Debug)]
pub struct Event {
    pub sequence: u64,
    pub change: Change,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub sequence: u64,
    pub grid: Grid,
    pub paused: bool,
    pub exit: Option<Exit>,
    pub last_output_at: u64,
    pub history_bytes: usize,
    pub history_limit: usize,
    pub history_lines: usize,
    pub disk_history_bytes: u64,
    pub disk_history_lines: usize,
    pub history_error: Option<String>,
    pub history_total_lines: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct View {
    pub sequence: u64,
    pub grid: Grid,
    pub paused: bool,
    pub exit: Option<Exit>,
    pub last_output_at: u64,
    pub screen: crate::terminal_screen::Screen,
    pub title: Option<String>,
    pub reports: Vec<super::observations::Record>,
}

pub struct Export {
    pub view: View,
    pub status: Status,
    pub bytes: Bytes,
    pub events: broadcast::Receiver<Event>,
}

struct Screen {
    terminal: ghostty_vt::Terminal,
    output: crate::terminal_modes::Output,
    reports: Reports,
    history: super::retention::History,
    settings: TerminalSettings,
    sequence: u64,
    paused: bool,
    exit: Option<Exit>,
    last_output_at: u64,
    events: broadcast::Sender<Event>,
}

impl Screen {
    fn status(&self) -> Status {
        Status {
            sequence: self.sequence,
            grid: Grid {
                rows: self.terminal.rows().unwrap().try_into().unwrap(),
                cols: self.terminal.cols().unwrap().try_into().unwrap(),
            },
            paused: self.paused,
            exit: self.exit.clone(),
            last_output_at: self.last_output_at,
            history_bytes: self.history.bytes(),
            history_limit: self.history.limit(),
            history_lines: self.history.lines(),
            disk_history_bytes: self.history.disk_bytes(),
            disk_history_lines: self.history.disk_lines(),
            history_error: self.history.error(),
            history_total_lines: self.history.position(),
        }
    }
    fn event(&mut self, change: Change) {
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("terminal output sequence exhausted");
        let _ = self.events.send(Event {
            sequence: self.sequence,
            change,
        });
    }

    fn view(&self, lines: usize, history: usize) -> View {
        let mut screen = crate::terminal_screen::read(&self.terminal, lines, history);
        let visible = crate::terminal_screen::read(&self.terminal, usize::MAX, 0)
            .lines
            .len()
            .min(lines);
        let remaining = history.saturating_sub(screen.lines.len().saturating_sub(visible));
        let mut before = self.history.text(remaining);
        before.append(&mut screen.lines);
        screen.lines = before;
        View {
            sequence: self.sequence,
            grid: Grid {
                rows: self.terminal.rows().unwrap().try_into().unwrap(),
                cols: self.terminal.cols().unwrap().try_into().unwrap(),
            },
            paused: self.paused,
            exit: self.exit.clone(),
            last_output_at: self.last_output_at,
            screen,
            title: self.reports.title(),
            reports: self.reports.records(),
        }
    }
}

type Job = Box<dyn FnOnce(&mut Screen) + Send>;

struct Worker(mpsc::SyncSender<Job>);

impl Worker {
    fn new(
        grid: Grid,
        settings: TerminalSettings,
        history_limit: usize,
        disk: Option<std::path::PathBuf>,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Job>(64);
        std::thread::spawn(move || {
            let mut terminal = crate::terminal_screen::new(
                grid.rows.get(),
                grid.cols.get(),
                settings.scrollback_lines,
            );
            crate::terminal_screen::configure(&mut terminal, &settings);
            crate::terminal_modes::reset(&mut terminal, false);
            terminal.events().for_each(drop);
            terminal
                .set_scrollback_max_bytes(Some(0))
                .expect("start without native retained history");
            let (events, _) = broadcast::channel(128);
            let mut screen = Screen {
                terminal,
                settings,
                output: Default::default(),
                reports: Default::default(),
                history: super::retention::History::new(history_limit).with_disk(disk),
                sequence: 0,
                paused: false,
                exit: None,
                last_output_at: 0,
                events,
            };
            for job in rx {
                job(&mut screen);
            }
        });
        Self(tx)
    }

    fn call<T: Send + 'static>(&self, job: impl FnOnce(&mut Screen) -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::sync_channel(1);
        self.0
            .send(Box::new(move |screen| {
                let _ = tx.send(job(screen));
            }))
            .expect("host terminal worker");
        rx.recv().expect("host terminal result")
    }
}

struct Child {
    process: Box<dyn portable_pty::Child>,
    exit: Option<std::process::ExitStatus>,
}

impl Child {
    fn poll(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        if self.exit.is_none() {
            self.exit = self
                .process
                .downcast_mut::<std::process::Child>()
                .expect("native Unix child")
                .try_wait()?;
        }
        Ok(self.exit)
    }
}

struct Activity {
    connected: bool,
    disconnected_at: Instant,
    output_at: Instant,
    output_generation: u64,
    closing: bool,
    reason: CloseReason,
    stop_requested: bool,
}

pub struct Terminal {
    pid: u32,
    kind: TerminalKind,
    login_shell: bool,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    child: Mutex<Child>,
    worker: Worker,
    activity: Mutex<Activity>,
    exited: AtomicBool,
}

impl Terminal {
    pub fn spawn(
        launch: &Launch,
        kind: TerminalKind,
        settings: TerminalSettings,
    ) -> Result<Arc<Self>> {
        Self::spawn_with_history(launch, kind, settings, 3 * 1024 * 1024)
    }

    pub fn spawn_with_history(
        launch: &Launch,
        kind: TerminalKind,
        settings: TerminalSettings,
        history_limit: usize,
    ) -> Result<Arc<Self>> {
        Self::spawn_with_storage(launch, kind, settings, history_limit, None)
    }

    pub fn spawn_with_storage(
        launch: &Launch,
        kind: TerminalKind,
        settings: TerminalSettings,
        history_limit: usize,
        disk: Option<std::path::PathBuf>,
    ) -> Result<Arc<Self>> {
        launch.validate().map_err(anyhow::Error::msg)?;
        settings.validate().map_err(anyhow::Error::msg)?;
        let pair = native_pty_system().openpty(PtySize {
            rows: launch.grid.rows.get(),
            cols: launch.grid.cols.get(),
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut command = CommandBuilder::new(&launch.program);
        command.cwd(&launch.cwd);
        command.env_clear();
        for (key, value) in &launch.env {
            command.env(key, value);
        }
        let login_shell = super::shell_integration::configure(
            &mut command,
            &launch.program,
            &launch.args,
            &launch.env,
        )?;
        command.args(&launch.args);
        let mut child: Box<dyn portable_pty::Child> = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        if !child.is::<std::process::Child>() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("PTY host requires the native Unix child implementation");
        }
        let pid = child.process_id().context("host child has no pid")?;
        let fd = pair
            .master
            .as_raw_fd()
            .context("host requires a Unix PTY")?;
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        ensure!(
            flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
            "set nonblocking PTY"
        );
        let reader = pair.master.try_clone_reader()?;
        let now = Instant::now();
        let terminal = Arc::new(Self {
            pid,
            kind,
            login_shell,
            master: Mutex::new(Some(pair.master)),
            child: Mutex::new(Child {
                process: child,
                exit: None,
            }),
            worker: Worker::new(launch.grid, settings, history_limit, disk),
            activity: Mutex::new(Activity {
                connected: true,
                disconnected_at: now,
                output_at: now,
                output_generation: 0,
                closing: false,
                reason: CloseReason::Exited,
                stop_requested: false,
            }),
            exited: AtomicBool::new(false),
        });
        let monitor = terminal.clone();
        std::thread::spawn(move || monitor.read_loop(reader, fd));
        Ok(terminal)
    }

    fn read_loop(self: Arc<Self>, mut reader: Box<dyn Read + Send>, fd: libc::c_int) {
        let mut buffer = [0; 16 * 1024];
        let mut drained_at = None;
        let mut previous_foreground = None;
        loop {
            let exited = self.child.lock().unwrap().poll().ok().flatten();
            if exited.is_some() {
                drained_at.get_or_insert_with(Instant::now);
            }
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut poll, 1, 20) };
            if ready < 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                break;
            }
            if ready > 0 {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(length) => self.output(&buffer[..length]),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => break,
                }
            }
            if self.login_shell && exited.is_none() {
                let foreground = unsafe { libc::tcgetpgrp(fd) };
                if foreground > 0 {
                    if foreground == self.pid as i32
                        && previous_foreground.is_some_and(|previous| previous != foreground)
                    {
                        self.worker.call(|screen| {
                            let reset = crate::terminal_modes::reset(&mut screen.terminal, true);
                            screen.event(Change::Output(Bytes::from(reset)));
                        });
                    }
                    previous_foreground = Some(foreground);
                }
            }
            if let Some(at) = drained_at {
                if ready == 0 || at.elapsed() >= Duration::from_millis(100) {
                    break;
                }
            }
        }
        drop(reader);
        let status = loop {
            match self.child.lock().unwrap().poll() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(_) => break None,
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let reason = self.activity.lock().unwrap().reason;
        self.exited.store(true, Ordering::Release);
        let exit = Exit {
            code: status.and_then(|s| s.code()),
            signal: status.and_then(|s| s.signal()),
            reason,
        };
        self.worker.call(move |screen| {
            screen.exit = Some(exit.clone());
            screen.paused = false;
            screen.reports.reset();
            let reset = crate::terminal_modes::reset(&mut screen.terminal, true);
            screen.event(Change::Output(Bytes::from(reset)));
            screen.event(Change::Exit(exit));
        });
        self.master.lock().unwrap().take();
    }

    #[cfg(test)]
    pub(crate) fn fixture_output(&self, bytes: &[u8]) {
        self.output(bytes);
    }

    fn output(&self, bytes: &[u8]) {
        let mut activity = self.activity.lock().unwrap();
        activity.output_at = Instant::now();
        activity.output_generation = activity.output_generation.saturating_add(1);
        let bytes = bytes.to_vec();
        self.worker
            .0
            .send(Box::new(move |screen| {
                screen.last_output_at = now_ms();
                screen.reports.feed(&bytes, screen.last_output_at);
                screen
                    .terminal
                    .set_scrollback_max_bytes(Some(1024 * 1024))
                    .expect("bounded history scratch");
                let mut bytes = screen.output.write(&mut screen.terminal, &bytes);
                screen
                    .history
                    .capture(&mut screen.terminal, screen.settings.scrollback_lines);
                if screen.paused {
                    bytes.extend_from_slice(crate::terminal_modes::INPUT_RESET);
                }
                screen.event(Change::Output(Bytes::from(bytes)));
            }))
            .expect("host output worker");
        drop(activity);
        let replies = self
            .worker
            .call(|screen| crate::terminal_screen::replies(&mut screen.terminal));
        if !replies.is_empty() {
            let _ = self.write(&replies);
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
    pub fn kind(&self) -> TerminalKind {
        self.kind
    }

    pub fn history_page(&self, before: usize, lines: usize) -> Result<super::retention::Page> {
        self.worker
            .call(move |screen| screen.history.page(before, lines))
    }

    pub fn note_input(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.activity.lock().unwrap().stop_requested = bytes.contains(&3);
        }
    }

    pub fn stop_requested(&self) -> bool {
        self.activity.lock().unwrap().stop_requested
    }

    pub fn foreground(&self) -> (Option<String>, bool) {
        if self.status().exit.is_some() {
            return (None, false);
        }
        let group = self
            .master
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|m| m.as_raw_fd())
            .map(|fd| unsafe { libc::tcgetpgrp(fd) })
            .filter(|g| *g > 0)
            .unwrap_or(self.pid as i32);
        #[cfg(target_os = "macos")]
        let name = {
            unsafe extern "C" {
                fn proc_name(pid: i32, buffer: *mut libc::c_void, size: u32) -> i32;
            }
            let mut buffer = [0u8; 1024];
            let length =
                unsafe { proc_name(group, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
            (length > 0).then(|| {
                String::from_utf8_lossy(&buffer[..length as usize])
                    .trim_end_matches('\0')
                    .to_owned()
            })
        };
        #[cfg(not(target_os = "macos"))]
        let name = None;
        (name, !self.login_shell || group != self.pid as i32)
    }

    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        let master = self.master.lock().unwrap();
        let fd = master
            .as_ref()
            .and_then(|master| master.as_raw_fd())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "hosted terminal exited")
            })?;
        let deadline = Instant::now() + WRITE_TIMEOUT;
        let mut offset = 0;
        while offset < bytes.len() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "host PTY input timed out; outcome uncertain",
                ));
            }
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut poll, 1, remaining.as_millis().min(100) as i32) };
            if ready < 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if ready == 0 {
                continue;
            }
            let written =
                unsafe { libc::write(fd, bytes[offset..].as_ptr().cast(), bytes.len() - offset) };
            if written < 0 {
                let error = std::io::Error::last_os_error();
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) {
                    continue;
                }
                return Err(error);
            }
            if written == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "host PTY write zero",
                ));
            }
            offset += written as usize;
        }
        Ok(())
    }

    pub fn view(&self, lines: usize, history: usize) -> View {
        self.worker
            .call(move |screen| screen.view(lines, history.min(screen.settings.scrollback_lines)))
    }

    pub fn status(&self) -> Status {
        self.worker.call(|screen| screen.status())
    }

    pub fn export(&self) -> Export {
        self.export_at(None)
    }

    pub fn export_checkpoint(&self) -> Export {
        self.export_presentation(None, self.kind != TerminalKind::Agent)
    }

    pub fn export_at(&self, view: Option<Grid>) -> Export {
        self.export_presentation(view, true)
    }

    fn export_presentation(&self, view: Option<Grid>, history: bool) -> Export {
        let _profile = super::profile::scope!("engine_export", None);
        self.worker.call(move |screen| {
            let _profile = super::profile::scope!("engine_export_render", None);
            let frame = if let Some(view) = view.filter(|view| {
                view.rows.get() != screen.terminal.rows().unwrap()
                    || view.cols.get() != screen.terminal.cols().unwrap()
            }) {
                let mut model = Vec::new();
                ghostty_vt::snapshot::encode_to(&screen.terminal, &mut model)
                    .expect("clone host model");
                let mut decoder = ghostty_vt::snapshot::Decoder::from_slice(&model);
                decoder
                    .set_retain_continuation(true)
                    .expect("retain clone parser state");
                let mut copy = decoder.decode().expect("same-version host model");
                copy.resize(view.cols.get(), view.rows.get(), 0, 0)
                    .expect("fit display copy");
                crate::terminal_screen::live_frame(&copy)
            } else {
                crate::terminal_screen::live_frame(&screen.terminal)
            };
            let padding =
                usize::from(view.map_or(screen.terminal.rows().unwrap(), |view| view.rows.get()));
            let capacity = frame.len()
                + padding * 2
                + crate::terminal_modes::INPUT_RESET.len()
                + if history { screen.history.bytes() } else { 0 };
            static BUFFERS: std::sync::OnceLock<Arc<super::client::BufferPool>> =
                std::sync::OnceLock::new();
            let buffers =
                BUFFERS.get_or_init(|| super::client::BufferPool::new(1, 32 * 1024 * 1024));
            let mut bytes = buffers.take(capacity);
            bytes.extend_from_slice(b"\x1bc");
            if history && screen.history.lines() > 0 {
                screen.history.write_vt(&mut bytes);
                bytes.extend_from_slice(
                    "\r\n"
                        .repeat(usize::from(
                            view.map_or(screen.terminal.rows().unwrap(), |view| view.rows.get()),
                        ))
                        .as_bytes(),
                );
            }
            bytes.extend_from_slice(frame.strip_prefix(b"\x1bc").unwrap_or(&frame));
            if screen.paused {
                bytes.extend_from_slice(crate::terminal_modes::INPUT_RESET);
            }
            // The VT frame already contains retained history. Export callers use
            // this View's cut/exit metadata, not a second plaintext archive read.
            let view = screen.view(0, 0);
            super::profile::point("engine_export_view_lines", None, view.screen.lines.len());
            Export {
                view,
                status: screen.status(),
                bytes: buffers.freeze(bytes),
                events: screen.events.subscribe(),
            }
        })
    }

    pub fn bind_session(&self, started_at: u64, session: String) {
        self.worker
            .call(move |screen| screen.reports.bind_process(Some(started_at), Some(session)));
    }

    pub fn set_history_limit(&self, bytes: usize) {
        self.worker
            .call(move |screen| screen.history.set_limit(bytes));
    }

    pub fn is_closing(&self) -> bool {
        self.exited.load(Ordering::Acquire) || self.activity.lock().unwrap().closing
    }

    pub fn configure(&self, settings: TerminalSettings) -> Result<()> {
        settings.validate().map_err(anyhow::Error::msg)?;
        let replies = self.worker.call(move |screen| {
            if screen.exit.is_some() {
                return Vec::new();
            }
            crate::terminal_screen::configure(&mut screen.terminal, &settings);
            screen
                .terminal
                .set_scrollback_max_bytes(Some(0))
                .expect("native history remains scratch only");
            screen.settings = settings;
            screen.event(Change::Resnapshot);
            crate::terminal_screen::replies(&mut screen.terminal)
        });
        if !replies.is_empty() {
            self.write(&replies)?;
        }
        Ok(())
    }

    pub fn resize(&self, grid: Grid) -> Result<()> {
        self.master
            .lock()
            .unwrap()
            .as_ref()
            .context("terminal exited")?
            .resize(PtySize {
                rows: grid.rows.get(),
                cols: grid.cols.get(),
                pixel_width: 0,
                pixel_height: 0,
            })?;
        let replies = self.worker.call(move |screen| -> Result<Vec<u8>> {
            ensure!(screen.exit.is_none(), "terminal exited");
            screen
                .terminal
                .resize(grid.cols.get(), grid.rows.get(), 0, 0)?;
            screen.event(Change::Resnapshot);
            Ok(crate::terminal_screen::replies(&mut screen.terminal))
        })?;
        if !replies.is_empty() {
            self.write(&replies)?;
        }
        Ok(())
    }

    pub fn reset_modes(&self) {
        self.worker.call(|screen| {
            if screen.exit.is_some() {
                return;
            }
            let reset = crate::terminal_modes::reset(&mut screen.terminal, true);
            screen.event(Change::Output(Bytes::from(reset)));
        });
    }

    fn signal(&self, signal: i32) -> Result<()> {
        let mut child = self.child.lock().unwrap();
        if child.poll()?.is_some() {
            return Ok(());
        }
        let group = unsafe { libc::getpgid(self.pid as i32) };
        if group <= 1 && child.poll()?.is_some() {
            return Ok(());
        }
        ensure!(
            group == self.pid as i32 && group > 1 && group != unsafe { libc::getpgrp() },
            "unsafe host child group"
        );
        if let Some(fd) = self
            .master
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|master| master.as_raw_fd())
        {
            let foreground = unsafe { libc::tcgetpgrp(fd) };
            if foreground > 1
                && foreground != group
                && foreground != unsafe { libc::getpgrp() }
                && unsafe { libc::getsid(foreground) } == self.pid as i32
            {
                unsafe {
                    libc::killpg(foreground, signal);
                }
            }
        }
        if unsafe { libc::killpg(group, signal) } != 0 {
            let error = std::io::Error::last_os_error();
            if child.poll()?.is_some() {
                return Ok(());
            }
            return Err(error).with_context(|| format!("signal {signal} to hosted group {group}"));
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<()> {
        let status = self.status();
        ensure!(status.exit.is_none(), "terminal exited");
        if status.paused {
            return Ok(());
        }
        self.signal(libc::SIGSTOP)?;
        self.worker.call(|screen| {
            if screen.exit.is_none() {
                screen.paused = true;
                screen.event(Change::Resnapshot);
            }
        });
        Ok(())
    }

    pub fn resume(&self) -> Result<()> {
        if !self.status().paused {
            return Ok(());
        }
        self.signal(libc::SIGCONT)?;
        self.worker.call(|screen| {
            screen.paused = false;
            if screen.exit.is_none() {
                screen.event(Change::Resnapshot);
            }
        });
        Ok(())
    }

    pub fn connected(&self, connected: bool) {
        let mut activity = self.activity.lock().unwrap();
        if activity.connected != connected {
            activity.connected = connected;
            activity.disconnected_at = Instant::now();
        }
    }

    pub fn idle_candidate(&self, timeout: Duration) -> Option<(u64, Export)> {
        let activity = self.activity.lock().unwrap();
        if activity.connected
            || activity.closing
            || activity.output_at.max(activity.disconnected_at).elapsed() < timeout
        {
            return None;
        }
        let generation = activity.output_generation;
        let export = self.export_checkpoint();
        if export.view.exit.is_some() {
            return None;
        }
        Some((generation, export))
    }

    pub fn commit_idle_close(&self, output_generation: u64, timeout: Duration) -> bool {
        let mut activity = self.activity.lock().unwrap();
        if activity.connected
            || activity.closing
            || activity.output_generation != output_generation
            || activity.output_at.max(activity.disconnected_at).elapsed() < timeout
        {
            return false;
        }
        if let Some(fd) = self
            .master
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|master| master.as_raw_fd())
        {
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut poll, 1, 0) } > 0 && poll.revents & libc::POLLIN != 0 {
                return false;
            }
        }
        activity.closing = true;
        activity.reason = CloseReason::ClosedWhenIdle;
        true
    }

    pub fn cancel_idle_close(&self) {
        let mut activity = self.activity.lock().unwrap();
        activity.closing = false;
        activity.reason = CloseReason::Exited;
    }

    pub fn force_stop(&self) {
        {
            let mut activity = self.activity.lock().unwrap();
            activity.reason = CloseReason::Stopped;
            activity.stop_requested = true;
            activity.closing = true;
        }
        let _ = self.signal(libc::SIGCONT);
        let _ = self.signal(libc::SIGHUP);
        let _ = self.signal(libc::SIGKILL);
    }

    async fn wait_for_exit(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.status().exit.is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn stop(&self, reason: CloseReason) -> Result<()> {
        {
            let mut activity = self.activity.lock().unwrap();
            activity.reason = reason;
            activity.stop_requested = true;
            activity.closing = true;
        }
        self.resume()?;
        if self.kind == TerminalKind::Agent {
            for (keys, delay) in [
                (b"\x1b".as_slice(), 500),
                (b"\x03".as_slice(), 400),
                (b"\x03".as_slice(), 2000),
            ] {
                if self.status().exit.is_some() {
                    return Ok(());
                }
                let _ = self.write(keys);
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
        let hangup = self.signal(libc::SIGHUP);
        if self.wait_for_exit(Duration::from_millis(100)).await {
            return Ok(());
        }
        let killed = self.signal(libc::SIGKILL);
        if self.wait_for_exit(Duration::from_secs(5)).await {
            return Ok(());
        }
        killed.context("host child remains alive after stop escalation")?;
        hangup.context("host child remains alive after hangup")?;
        bail!("host child did not exit after kill");
    }
}
