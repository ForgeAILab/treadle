//! Server-owned check PTYs, with live screens, logs and cancellation.
//! Agents, shells and Run tabs use the hosted facade.

use crate::model::{TaskStatus, now_ms};
use crate::snapshot::Snapshot;
use crate::terminal_colors::TerminalSettings;
use anyhow::{Context, Result};
use bytes::Bytes;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::broadcast::{self, error::RecvError};

#[path = "program_status.rs"]
pub mod program_status;

const REPLAY_MAX: usize = 4 * 1024 * 1024;
const REPLAY_KEEP: usize = 3 * 1024 * 1024;
/// Viewer interaction can cause echo, focus changes and redraws without a turn.
const VIEWER_REDRAW_MS: u64 = 1500;

fn redraw_output(now: u64, viewer_at: u64) -> bool {
    viewer_at > 0 && now.saturating_sub(viewer_at) <= VIEWER_REDRAW_MS
}

fn output_status(last: Option<u64>, screen: bool, now: u64, window: u64) -> TaskStatus {
    if last.is_some_and(|at| now.saturating_sub(at) < window) {
        TaskStatus::Working
    } else if screen || last.is_some() {
        TaskStatus::Idle
    } else {
        TaskStatus::Starting
    }
}

#[derive(Clone, Debug)]
pub enum TermEvent {
    Data(Bytes),
    Exit,
}

struct Screen {
    replay: Vec<u8>,
    terminal: ghostty_vt::Terminal,
    history: std::rc::Rc<std::cell::RefCell<crate::terminal_history::History>>,
    exit_code: Option<i32>,
    frozen: Option<Frozen>,
    applied: TerminalSettings,
    output: crate::terminal_modes::Output,
}

struct Frozen {
    snapshot: Snapshot,
    view: crate::terminal_screen::Screen,
    visible: usize,
    frame: Vec<u8>,
}

impl Screen {
    fn reset_modes(&mut self, exit: bool) -> Vec<u8> {
        let reset = crate::terminal_modes::reset(&mut self.terminal, exit);
        if let Some(frozen) = &mut self.frozen {
            let mut terminal = frozen.snapshot.terminal();
            crate::terminal_modes::reset(&mut terminal, exit);
            frozen.frame = crate::terminal_screen::frame(&terminal);
            frozen.view =
                frozen
                    .snapshot
                    .read_from(&terminal, usize::MAX, self.applied.scrollback_lines);
            frozen.visible = crate::terminal_screen::read(&terminal, usize::MAX, 0)
                .lines
                .len();
            frozen.snapshot.screen = frozen.frame.clone();
            let model = frozen.snapshot.model.get_or_insert_with(Vec::new);
            model.clear();
            ghostty_vt::snapshot::encode_to(&terminal, model).expect("reset frozen snapshot");
            frozen.snapshot.model_error = None;
        }
        self.replay.extend_from_slice(&reset);
        reset
    }
}

impl Frozen {
    fn read(&self, count: usize, history: usize) -> crate::terminal_screen::Screen {
        let mut result = self.view.clone();
        let history_end = result.lines.len().saturating_sub(self.visible);
        let mut lines = result.lines[history_end.saturating_sub(history)..history_end].to_vec();
        lines.extend_from_slice(
            &result.lines[result.lines.len().saturating_sub(count.min(self.visible))..],
        );
        result.lines = lines;
        result
    }
}

// Ghostty handles stay on their creating thread; only owned results cross it.
type ScreenJob = Box<dyn FnOnce(&mut Screen) + Send>;
struct ScreenHandle(std::sync::mpsc::Sender<ScreenJob>);
impl ScreenHandle {
    fn new(
        rows: u16,
        cols: u16,
        replay: Vec<u8>,
        frozen: Option<Snapshot>,
        settings: Arc<RwLock<TerminalSettings>>,
    ) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<ScreenJob>();
        std::thread::spawn(move || {
            let applied = settings.read().unwrap().clone();
            let history = applied.scrollback_lines;
            let paints = std::rc::Rc::new(std::cell::RefCell::new(
                crate::terminal_history::History::default(),
            ));
            let mut terminal = frozen
                .as_ref()
                .map(Snapshot::terminal)
                .unwrap_or_else(|| crate::terminal_screen::new(rows, cols, history));
            let frozen = frozen.map(|snapshot| {
                let view = snapshot.read_from(&terminal, usize::MAX, history);
                let visible = crate::terminal_screen::read(&terminal, usize::MAX, 0)
                    .lines
                    .len();
                let frame = snapshot.frame();
                for line in &view.lines {
                    paints.borrow_mut().remember(line, history);
                }
                Frozen {
                    snapshot,
                    view,
                    visible,
                    frame,
                }
            });
            terminal.reset();
            if let Some(saved) = &frozen {
                terminal.vt_write(&saved.frame);
                terminal.vt_write("\r\n".repeat(usize::from(rows)).as_bytes());
                terminal.vt_write(b"\x1b[0m\x1b[H\x1b[2J");
                terminal.events().for_each(drop);
            }
            terminal
                .resize(cols, rows, 0, 0)
                .expect("initial terminal size");
            crate::terminal_screen::configure(&mut terminal, &applied);
            crate::terminal_modes::reset(&mut terminal, false);
            let captured = paints.clone();
            terminal.set_render_hold(Some(Box::new(move |terminal, _held| {
                if terminal.active_screen().ok() == Some(ghostty_vt::screen::Screen::Alternate) {
                    captured
                        .borrow_mut()
                        .remember(&crate::terminal_screen::text(terminal), history);
                }
            })));
            let mut screen = Screen {
                replay,
                terminal,
                history: paints,
                exit_code: None,
                frozen,
                applied,
                output: Default::default(),
            };
            for job in rx {
                job(&mut screen);
            }
        });
        Self(tx)
    }
    fn with<R: Send + 'static>(&self, job: impl FnOnce(&mut Screen) -> R + Send + 'static) -> R {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.0
            .send(Box::new(move |screen| {
                let _ = tx.send(job(screen));
            }))
            .expect("terminal worker");
        rx.recv().expect("terminal result")
    }
}

struct Direct {
    check_io: Option<Arc<CheckIo>>,
    login_shell: bool,
    settings: Arc<RwLock<TerminalSettings>>,
    pid: Option<u32>,
    screen: ScreenHandle,
    tx: broadcast::Sender<TermEvent>,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    ports_visible: AtomicBool,
    ports_hidden_at: AtomicU64,
    raw_output_at: AtomicU64,
    started_at: u64,
}

#[path = "pty_host/facade.rs"]
mod hosted;
pub use hosted::{Host, Terminal};

pub struct CheckIo {
    pub log: Mutex<std::fs::File>,
    pub stopped: Arc<AtomicBool>,
    pub error: Mutex<Option<String>>,
}

pub struct Spawn<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub cols: u16,
    pub rows: u16,
}

impl Direct {
    #[cfg(test)]
    pub fn spawn(
        spec: Spawn<'_>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<std::sync::Arc<Self>> {
        Self::spawn_restored(spec, None, Arc::default(), on_exit)
    }

    #[cfg(test)]
    pub fn spawn_restored(
        spec: Spawn<'_>,
        snapshot: Option<Snapshot>,
        settings: Arc<RwLock<TerminalSettings>>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<std::sync::Arc<Self>> {
        Self::spawn_inner(spec, snapshot, settings, None, on_exit)
    }

    pub fn spawn_check(
        spec: Spawn<'_>,
        snapshot: Option<Snapshot>,
        settings: Arc<RwLock<TerminalSettings>>,
        io: Arc<CheckIo>,
    ) -> Result<Arc<Self>> {
        Self::spawn_inner(spec, snapshot, settings, Some(io), |_| {})
    }

    fn spawn_inner(
        spec: Spawn<'_>,
        snapshot: Option<Snapshot>,
        settings: Arc<RwLock<TerminalSettings>>,
        check_io: Option<Arc<CheckIo>>,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Result<Arc<Self>> {
        let snapshot = snapshot.map(|saved| saved.sanitized());
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: spec.rows,
                cols: spec.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("open pty")?;
        let mut cmd = CommandBuilder::new(spec.program);
        cmd.cwd(spec.cwd);
        cmd.env_clear();
        for (k, v) in spec.env {
            cmd.env(k, v);
        }
        let shell = crate::pty_host::shell_integration::configure(
            &mut cmd,
            spec.program,
            spec.args,
            spec.env,
        )?;
        cmd.args(spec.args);
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("spawn {}", spec.program))?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let (tx, _) = broadcast::channel(1024);
        let mut replay = Vec::new();
        if let Some(snapshot) = &snapshot {
            replay.extend_from_slice(&snapshot.screen);
            replay.extend_from_slice(b"\r\n\x1bc");
        }
        let term = std::sync::Arc::new(Self {
            check_io,
            login_shell: shell,
            settings: settings.clone(),
            pid: child.process_id(),
            screen: ScreenHandle::new(spec.rows, spec.cols, replay, snapshot, settings.clone()),
            tx,
            writer: Mutex::new(pair.master.take_writer()?),
            killer: Mutex::new(child.clone_killer()),
            master: Mutex::new(pair.master),
            ports_visible: AtomicBool::new(false),
            ports_hidden_at: AtomicU64::new(now_ms()),
            raw_output_at: AtomicU64::new(0),
            started_at: now_ms(),
        });

        let t = term.clone();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(io) = &t.check_io {
                            let mut log = io.log.lock().unwrap();
                            if let Err(error) = log.write_all(&buf[..n]).and_then(|_| log.flush()) {
                                *io.error.lock().unwrap() = Some(error.to_string());
                            }
                        }
                        t.on_output(&buf[..n]);
                    }
                }
            }
        });

        let t = term.clone();
        std::thread::spawn(move || {
            let code = child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1);
            if t.check_io.is_some() {
                #[cfg(unix)]
                if let Some(pid) = t.pid {
                    unsafe {
                        libc::killpg(pid as i32, libc::SIGKILL);
                    }
                }
                let _ = reader_thread.join();
            } else {
                // Let the reader drain the final bytes before viewers see the exit.
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let tx = t.tx.clone();
            let check = t.check_io.is_some();
            t.screen.with(move |screen| {
                screen.exit_code = Some(code);
                let reset = screen.reset_modes(true);
                let _ = tx.send(TermEvent::Data(Bytes::from(reset)));
                // Retained check viewers also receive the runner's final timeout/flaky notes.
                if !check {
                    let _ = tx.send(TermEvent::Exit);
                }
            });
            on_exit(code);
        });

        #[cfg(unix)]
        if shell {
            let weak = Arc::downgrade(&term);
            std::thread::spawn(move || {
                let mut previous = None;
                loop {
                    let Some(term) = weak.upgrade() else { break };
                    if term.exit_code().is_some() {
                        break;
                    }
                    let foreground = term
                        .master
                        .lock()
                        .unwrap()
                        .as_raw_fd()
                        .map(|fd| unsafe { libc::tcgetpgrp(fd) })
                        .filter(|&group| group > 0);
                    if foreground == term.pid.map(|pid| pid as libc::pid_t)
                        && previous.is_some()
                        && previous != foreground
                    {
                        term.reset_modes();
                    }
                    if foreground.is_some() {
                        previous = foreground;
                    }
                    drop(term);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });
        }

        Ok(term)
    }

    fn on_output(&self, bytes: &[u8]) {
        let now = now_ms();
        self.raw_output_at.store(now, Ordering::Relaxed);
        let bytes = bytes.to_vec();
        let settings = self.settings.clone();
        let tx = self.tx.clone();
        let replies = self.screen.with(move |screen| {
            let settings = settings.read().unwrap();
            if *settings != screen.applied {
                crate::terminal_screen::configure(&mut screen.terminal, &settings);
                screen.applied = settings.clone();
            }
            let limit = settings.scrollback_lines;
            let mut bytes = screen.output.write(&mut screen.terminal, &bytes);
            if screen.exit_code.is_some() {
                bytes.extend(crate::terminal_modes::reset(&mut screen.terminal, true));
            }
            screen.replay.extend_from_slice(&bytes);
            if screen.replay.len() > REPLAY_MAX {
                let cut = screen.replay.len() - REPLAY_KEEP;
                let cut = screen.replay[cut..]
                    .iter()
                    .position(|&b| b == b'\n')
                    .map(|i| cut + i + 1)
                    .unwrap_or(cut);
                screen.replay.drain(..cut);
            }
            let replies = crate::terminal_screen::replies(&mut screen.terminal);
            if screen.terminal.active_screen().ok() == Some(ghostty_vt::screen::Screen::Alternate) {
                screen
                    .history
                    .borrow_mut()
                    .remember(&crate::terminal_screen::text(&screen.terminal), limit);
            }
            let redraw = screen.frozen.is_some()
                && !crate::terminal_screen::text(&screen.terminal)
                    .trim()
                    .is_empty();
            if redraw {
                screen.frozen = None;
            }
            let data = if redraw {
                crate::terminal_screen::frame(&screen.terminal)
            } else {
                bytes
            };
            let _ = tx.send(TermEvent::Data(Bytes::from(data)));
            replies
        });
        if !replies.is_empty() {
            let _ = self.write(&replies);
        }
    }

    /// Replay buffer plus a receiver positioned exactly after it.
    #[cfg(test)]
    pub fn subscribe(&self) -> (Bytes, Option<i32>, broadcast::Receiver<TermEvent>) {
        let (frame, _, exit, receiver) = self.subscribe_cut();
        (frame, exit, receiver)
    }

    fn subscribe_cut(
        &self,
    ) -> (
        Bytes,
        (u16, u16),
        Option<i32>,
        broadcast::Receiver<TermEvent>,
    ) {
        let tx = self.tx.clone();
        let check = self.check_io.is_some();
        self.screen.with(move |screen| {
            let frame = screen
                .frozen
                .as_ref()
                .map(|s| s.frame.clone())
                .unwrap_or_else(|| crate::terminal_screen::live_frame(&screen.terminal));
            (
                Bytes::from(frame),
                screen
                    .frozen
                    .as_ref()
                    .map(|s| (s.snapshot.rows, s.snapshot.cols))
                    .unwrap_or_else(|| {
                        (
                            screen.terminal.rows().unwrap(),
                            screen.terminal.cols().unwrap(),
                        )
                    }),
                if check { None } else { screen.exit_code },
                tx.subscribe(),
            )
        })
    }

    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        if let Some(io) = &self.check_io {
            if bytes.contains(&3) && self.exit_code().is_none() {
                io.stopped.store(true, Ordering::Release);
                self.kill();
            }
            return Ok(());
        }
        let mut w = self.writer.lock().unwrap();
        w.write_all(bytes)?;
        w.flush()?;
        Ok(())
    }

    pub fn check_message(&self, message: &str) -> Result<()> {
        if let Some(io) = &self.check_io {
            let mut log = io.log.lock().unwrap();
            log.write_all(message.as_bytes())?;
            log.flush()?;
        }
        self.on_output(message.as_bytes());
        Ok(())
    }

    pub fn reset_modes(&self) {
        let tx = self.tx.clone();
        self.screen.with(move |screen| {
            let reset = screen.reset_modes(true);
            let _ = tx.send(TermEvent::Data(Bytes::from(reset)));
        });
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid.filter(|_| self.exit_code().is_none())
    }

    pub fn port_visibility(&self, visible: bool) {
        if self.ports_visible.swap(visible, Ordering::Relaxed) && !visible {
            self.ports_hidden_at.store(now_ms(), Ordering::Relaxed);
        }
    }

    pub fn scan_ports(&self) -> bool {
        self.ports_visible.load(Ordering::Relaxed)
            || now_ms().saturating_sub(self.ports_hidden_at.load(Ordering::Relaxed)) <= 60_000
    }

    pub fn foreground(&self) -> (Option<String>, bool) {
        let Some(pid) = self.pid() else {
            return (None, false);
        };
        #[cfg(unix)]
        let group = self
            .master
            .lock()
            .unwrap()
            .as_raw_fd()
            .map(|fd| unsafe { libc::tcgetpgrp(fd) })
            .filter(|group| *group > 0)
            .unwrap_or(pid as i32);
        #[cfg(not(unix))]
        let group = pid as i32;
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
                    .to_string()
            })
        };
        #[cfg(not(target_os = "macos"))]
        let name = None;
        (name, !self.login_shell || group != pid as i32)
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        if cols == 0 || rows == 0 {
            return Ok(());
        }
        let master = self.master.lock().unwrap();
        if master
            .get_size()
            .is_ok_and(|size| size.cols == cols && size.rows == rows)
        {
            return Ok(());
        }
        master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        drop(master);
        let replies = self.screen.with(move |screen| -> Result<Vec<u8>> {
            screen.terminal.resize(cols, rows, 0, 0)?;
            Ok(crate::terminal_screen::replies(&mut screen.terminal))
        })?;
        if !replies.is_empty() {
            self.write(&replies)?;
        }
        Ok(())
    }

    pub fn kill(&self) {
        #[cfg(unix)]
        let _ = self.signal_group(libc::SIGHUP);
        let _ = self.killer.lock().unwrap().kill();
    }

    #[cfg(unix)]
    fn signal_group(&self, signal: libc::c_int) -> Result<()> {
        let pid = self.pid().context("check has exited")? as libc::pid_t;
        // portable-pty creates a new session for its child. Never signal our group.
        let group = unsafe { libc::getpgid(pid) };
        anyhow::ensure!(
            group > 1 && group != unsafe { libc::getpgrp() },
            "unsafe process group"
        );
        if unsafe { libc::killpg(group, signal) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub fn quiet_ms(&self, now: u64) -> u64 {
        let at = self.raw_output_at.load(Ordering::Relaxed);
        now.saturating_sub(if at == 0 { self.started_at } else { at })
    }

    pub fn size(&self) -> (u16, u16) {
        self.screen.with(|screen| {
            screen
                .frozen
                .as_ref()
                .map(|s| (s.snapshot.rows, s.snapshot.cols))
                .unwrap_or_else(|| {
                    (
                        screen.terminal.rows().unwrap(),
                        screen.terminal.cols().unwrap(),
                    )
                })
        })
    }

    pub fn read_screen(&self, count: usize, history: usize) -> crate::terminal_screen::Screen {
        let history = history.min(self.settings.read().unwrap().scrollback_lines);
        self.screen.with(move |screen| {
            if let Some(snapshot) = &screen.frozen {
                return snapshot.read(count, history);
            }
            let mut result = crate::terminal_screen::read(&screen.terminal, count, history);
            let visible = crate::terminal_screen::read(&screen.terminal, usize::MAX, 0)
                .lines
                .len()
                .min(count);
            let remaining = history.saturating_sub(result.lines.len().saturating_sub(visible));
            if remaining > 0 {
                let mut previous = screen.history.borrow().before(&result.lines, remaining);
                previous.append(&mut result.lines);
                result.lines = previous;
            }
            result
        })
    }

    /// Kill the process without typing into it, then wait for the final reader drain.
    pub async fn kill_and_wait(&self) {
        let mut rx = self.tx.subscribe();
        if self.exit_code().is_none() {
            self.kill();
        }
        while self.exit_code().is_none() {
            match tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await {
                Ok(Ok(TermEvent::Exit) | Err(RecvError::Closed)) => return,
                Ok(Ok(TermEvent::Data(_)) | Err(RecvError::Lagged(_))) => {}
                Err(_) => {
                    #[cfg(unix)]
                    let _ = self.signal_group(libc::SIGKILL);
                }
            }
        }
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.screen.with(|screen| screen.exit_code)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.screen.with(|screen| {
            if let Some(snapshot) = &screen.frozen {
                return snapshot.snapshot.clone();
            }
            let mut snapshot = Snapshot::capture(&screen.terminal);
            snapshot.history = screen.history.borrow().lines();
            snapshot.sanitized()
        })
    }

    /// Last `n` lines of the visible screen, trailing blank lines dropped.
    #[cfg(test)]
    pub fn lines(&self, n: usize) -> Vec<String> {
        self.read_screen(n, 0).lines
    }
}

#[cfg(test)]
mod tests {
    use super::Direct as Terminal;
    use super::*;
    use std::time::Duration;

    fn assert_input_modes_off(terminal: &ghostty_vt::Terminal) {
        use ghostty_vt::terminal::Mode;
        assert!(
            !terminal.is_mouse_tracking().unwrap(),
            "stale mouse tracking"
        );
        for mode in [
            Mode::X10_MOUSE,
            Mode::NORMAL_MOUSE,
            Mode::BUTTON_MOUSE,
            Mode::ANY_MOUSE,
            Mode::UTF8_MOUSE,
            Mode::SGR_MOUSE,
            Mode::URXVT_MOUSE,
            Mode::SGR_PIXELS_MOUSE,
            Mode::ALT_SCROLL,
            Mode::FOCUS_EVENT,
            Mode::BRACKETED_PASTE,
        ] {
            assert!(!terminal.mode(mode).unwrap(), "stale {mode:?}");
        }
        assert!(terminal.kitty_keyboard_flags().unwrap().is_empty());
    }

    async fn mouse_fixture(mode: u16) -> Arc<Terminal> {
        let term = spawn(&format!(
            "set -- {mode} wait; {}",
            include_str!("../tests/data/mouse_modes.sh")
        ));
        crate::test_wait::timeout(async {
            while !term.lines(10).iter().any(|line| line.contains("READY")) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            term.screen
                .with(|s| s.terminal.is_mouse_tracking().unwrap())
        );
        term
    }

    async fn assert_exit_modes(term: &Terminal, kill: bool) {
        let (frame, _, mut rx) = term.subscribe();
        let mut viewer = crate::terminal_screen::new(27, 91, 100);
        viewer.vt_write(&frame);
        assert!(viewer.is_mouse_tracking().unwrap());
        if kill {
            term.kill();
        } else {
            term.write(b"x").unwrap();
        }
        crate::test_wait::timeout(async {
            loop {
                match rx.recv().await.unwrap() {
                    TermEvent::Data(bytes) => viewer.vt_write(&bytes),
                    TermEvent::Exit => break,
                }
            }
        })
        .await
        .unwrap();
        term.screen.with(|s| assert_input_modes_off(&s.terminal));
        assert_input_modes_off(&viewer);
        assert_eq!(
            viewer.active_screen().unwrap(),
            ghostty_vt::screen::Screen::Primary
        );
        let mut reconnected = crate::terminal_screen::new(27, 91, 100);
        reconnected.vt_write(&term.subscribe().0);
        assert_input_modes_off(&reconnected);
    }

    #[tokio::test]
    async fn mouse_modes_clear_after_fixture_exit() {
        for mode in [1000, 1002, 1003] {
            assert_exit_modes(mouse_fixture(mode).await.as_ref(), false).await;
        }
    }

    #[tokio::test]
    async fn mouse_modes_clear_after_fixture_kill() {
        for mode in [1000, 1002, 1003] {
            assert_exit_modes(mouse_fixture(mode).await.as_ref(), true).await;
        }
    }

    #[tokio::test]
    async fn live_clipboard_writes_are_not_replayed_to_new_viewers_or_saved_screens() {
        let term = spawn("exec sleep 30");
        let (_, _, mut rx) = term.subscribe();
        term.on_output(b"clipboard fixture\x1b]52;c;Zml4dHVyZQ==\x07");
        let TermEvent::Data(live) = rx.recv().await.unwrap() else {
            panic!("live clipboard write");
        };
        assert!(live.windows(4).any(|bytes| bytes == b"\x1b]52"));
        for frame in [term.subscribe().0.to_vec(), term.snapshot().frame()] {
            assert!(!frame.windows(4).any(|bytes| bytes == b"\x1b]52"));
        }
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn mouse_modes_do_not_survive_hibernate_and_wake() {
        let term = mouse_fixture(1003).await;
        let saved = Snapshot::decode(&term.snapshot().encode()).unwrap();
        term.kill_and_wait().await;
        let restored = Terminal::spawn_restored(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "exec sleep 30".into()],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            Some(saved.clone()),
            Arc::default(),
            |_| {},
        )
        .unwrap();
        let (frame, _, _) = restored.subscribe();
        let mut viewer = crate::terminal_screen::new(27, 91, 100);
        viewer.vt_write(&frame);
        restored.kill_and_wait().await;
        assert_input_modes_off(&saved.terminal());
        assert_input_modes_off(&viewer);
        assert!(crate::terminal_screen::text(&viewer).contains("READY"));
    }

    #[tokio::test]
    async fn mouse_modes_clear_when_shell_marks_its_prompt() {
        let term = spawn(
            "printf '\\033]133;C\\007\\033[?1003h\\033[?1006h\\033[?1007h\\033[?1004h\\033[?2004h'; sleep 0.05; printf '\\033]133;D;0\\007\\033]133;A\\007PROMPT'; exec sleep 30",
        );
        crate::test_wait::timeout(async {
            while !term.lines(10).iter().any(|line| line.contains("PROMPT")) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let (frame, _, _) = term.subscribe();
        let mut viewer = crate::terminal_screen::new(27, 91, 100);
        viewer.vt_write(&frame);
        term.kill_and_wait().await;
        assert_input_modes_off(&viewer);
    }

    #[tokio::test]
    async fn manual_mode_reset_reaches_viewers_without_writing_to_the_program() {
        let term = mouse_fixture(1003).await;
        let (frame, _, mut rx) = term.subscribe();
        let mut viewer = crate::terminal_screen::new(27, 91, 100);
        viewer.vt_write(&frame);
        term.reset_modes();
        let TermEvent::Data(reset) = rx.recv().await.unwrap() else {
            panic!("reset output")
        };
        viewer.vt_write(&reset);
        assert_input_modes_off(&viewer);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            term.exit_code().is_none(),
            "the child is still waiting for its first input byte"
        );
        term.write(b"x").unwrap();
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn mouse_modes_clear_in_real_integrated_shells_after_a_fast_command() {
        for shell in ["/bin/zsh", "/bin/bash"] {
            if !Path::new(shell).exists() {
                continue;
            }
            let home = std::env::temp_dir().join(format!(
                "treadle-mode-shell-{}-{}",
                std::process::id(),
                Path::new(shell).file_name().unwrap().to_str().unwrap()
            ));
            std::fs::create_dir_all(&home).unwrap();
            for rc in [".zshrc", ".bashrc"] {
                std::fs::write(
                    home.join(rc),
                    "stty -echo\nPS1='fixture> '\nprintf 'RC_LOADED\\n'\n",
                )
                .unwrap();
            }
            let term = Terminal::spawn(
                Spawn {
                    program: shell,
                    args: &["-i".into()],
                    cwd: &home,
                    env: &[
                        ("PATH".into(), "/usr/bin:/bin".into()),
                        ("HOME".into(), home.to_string_lossy().into()),
                        ("TERM".into(), "xterm-256color".into()),
                    ],
                    cols: 91,
                    rows: 27,
                },
                |_| {},
            )
            .unwrap();
            crate::test_wait::timeout(async {
                while !term.lines(10).join("\n").contains("fixture>") {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            std::fs::write(home.join("mouse"), "printf '\\033[?1003h\\033[?1006h\\033[?1007h\\033[?1004h\\033[?2004h\\033[>31uRETURNED\\n'\n").unwrap();
            term.write(b"/bin/sh mouse\n").unwrap();
            let returned = tokio::time::timeout(Duration::from_secs(15), async {
                while !term.screen.with(|screen| {
                    !screen.terminal.is_mouse_tracking().unwrap()
                        && crate::terminal_screen::text(&screen.terminal).contains("RETURNED")
                }) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            if returned.is_err() {
                let replay = term.screen.with(|s| s.replay.clone());
                term.kill_and_wait().await;
                panic!(
                    "{shell} did not return to a clean prompt: {:?}",
                    String::from_utf8_lossy(&replay)
                );
            }
            let (frame, _, _) = term.subscribe();
            let mut viewer = crate::terminal_screen::new(27, 91, 100);
            viewer.vt_write(&frame);
            term.kill_and_wait().await;
            assert!(!viewer.is_mouse_tracking().unwrap(), "{shell}");
            assert!(
                crate::terminal_screen::text(&viewer).contains("RC_LOADED"),
                "{shell}: {:?}",
                crate::terminal_screen::text(&viewer)
            );
            std::fs::remove_dir_all(home).unwrap();
        }
    }

    #[tokio::test]
    async fn peek_monitor_snapshot_and_new_viewer_share_the_same_model() {
        let term = spawn("exec sleep 30");
        term.on_output(b"\x1b[?1049h\x1b[?2026hFirst answer\r\nSecond line\x1b[?2026l\x1b[?2026h\x1b[H\x1b[2JWorking (9s) 1/4\x1b[?2004h\x1b[?2026l");
        let before = crate::monitor::screen_hash(&term.lines(100).join("\n"));
        assert_eq!(
            term.read_screen(100, 100).lines,
            ["First answer", "Second line", "Working (9s) 1/4"]
        );
        term.on_output(b"\x1b[HWorking (135s) 2/40");
        assert_eq!(
            before,
            crate::monitor::screen_hash(&term.lines(100).join("\n"))
        );
        let live = term.read_screen(100, 0);
        let saved = Snapshot::decode(&term.snapshot().encode()).unwrap();
        assert!(saved.model.as_ref().is_some_and(|model| !model.is_empty()));
        assert_eq!(saved.read_screen(100, 0).lines, live.lines);
        let (frame, _, mut rx) = term.subscribe();
        let mut viewer = crate::terminal_screen::new(27, 91, 100);
        viewer.vt_write(&frame);
        let viewed = crate::terminal_screen::read(&viewer, 100, 0);
        assert_eq!(viewed.lines, live.lines);
        assert_eq!(viewed.cursor.row, live.cursor.row);
        assert_eq!(viewed.cursor.col, live.cursor.col);
        assert!(viewed.bracketed_paste);
        assert!(
            rx.try_recv().is_err(),
            "initial frame has no duplicate live event"
        );
        term.on_output(b"\x1b[HWriting files    ");
        assert_ne!(
            before,
            crate::monitor::screen_hash(&term.lines(100).join("\n"))
        );
        let TermEvent::Data(bytes) = rx.recv().await.unwrap() else {
            panic!("data")
        };
        viewer.vt_write(&bytes);
        assert_eq!(
            crate::terminal_screen::read(&viewer, 100, 0).lines,
            term.lines(100)
        );
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn restored_snapshot_is_replaced_only_after_a_visible_paint() {
        let snapshot = Snapshot::new(91, 27, b"old scrollback\r\nold screen");
        let term = Terminal::spawn_restored(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "sleep 0.2; printf 'new screen'; exec sleep 30".into(),
                ],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            Some(snapshot.clone()),
            Arc::default(),
            |_| {},
        )
        .unwrap();
        let (first, _, mut rx) = term.subscribe();
        let mut initial = crate::terminal_screen::new(27, 91, 100);
        initial.vt_write(&first);
        assert_eq!(
            crate::terminal_screen::read(&initial, 100, 100).lines,
            snapshot.read_screen(100, 100).lines
        );
        crate::test_wait::timeout(async {
            loop {
                if let Ok(TermEvent::Data(bytes)) = rx.recv().await {
                    if bytes.windows(10).any(|w| w == b"new screen") {
                        break;
                    }
                }
            }
        })
        .await
        .expect("agent redraws");
        let replay = term.subscribe().0;
        assert!(replay.windows(10).any(|w| w == b"old screen"));
        assert_eq!(term.snapshot().lines(1), ["new screen"]);
        assert!(replay.windows(14).any(|w| w == b"old scrollback"));
        assert!(String::from_utf8_lossy(&term.snapshot().frame()).contains("old scrollback"));
        assert_eq!(term.lines(1), ["new screen"]);
        term.kill_and_wait().await;
    }

    fn spawn(command: &str) -> std::sync::Arc<Terminal> {
        Terminal::spawn(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), command.into()],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .expect("spawn test PTY")
    }

    #[tokio::test]
    async fn every_query_writes_exactly_one_reply_to_the_pty_and_drops_the_viewers_copy() {
        for (index, &(query, expected)) in crate::terminal_screen::tests::QUERIES.iter().enumerate()
        {
            let path =
                std::env::temp_dir().join(format!("treadle-query-{}-{index}", std::process::id()));
            let octal: String = query.iter().map(|byte| format!("\\{byte:03o}")).collect();
            let term = spawn(&format!(
                "stty raw -echo min 0 time 2; printf READY; dd bs=1 count=1 >/dev/null 2>/dev/null; printf '{octal}'; dd bs=1 count={} of='{}' 2>/dev/null; printf REPLIED; dd bs=1 count=1 >>'{}' 2>/dev/null; printf CHECKED; exec sleep 30",
                expected.len(),
                path.display(),
                path.display()
            ));
            let wait = |marker: &'static [u8]| {
                let term = term.clone();
                async move {
                    crate::test_wait::timeout(async {
                        while !term
                            .screen
                            .with(move |s| s.replay.windows(marker.len()).any(|w| w == marker))
                        {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                    })
                    .await
                    .expect("child reaches marker");
                }
            };
            wait(b"READY").await;
            term.write(b"g").unwrap();
            wait(b"REPLIED").await;
            // ENQ is plain text; the app has no ENQ answer configured. All
            // framed replies are rejected even when split across WS frames.
            if query != b"\x05" {
                let mut viewer = crate::terminal_replies::ViewerReplies::default();
                for byte in expected {
                    let filtered = viewer.filter(&[*byte]);
                    term.write(&filtered).unwrap();
                }
            }
            wait(b"CHECKED").await;
            let actual = std::fs::read(&path).unwrap();
            term.kill_and_wait().await;
            std::fs::remove_file(path).unwrap();
            assert_eq!(actual, expected, "query {query:?}, exactly one PTY reply");
        }
    }

    #[tokio::test]
    async fn color_queries_without_a_viewer_receive_exactly_one_daemon_reply_each() {
        let queries =
            b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b]12;?\x1b\\";
        let expected = b"\x1b]10;rgb:dcdc/e0e0/e5e5\x07\x1b]11;rgb:0c0c/0f0f/1414\x07\x1b]12;rgb:dcdc/e0e0/e5e5\x07\x1b]10;rgb:dcdc/e0e0/e5e5\x1b\\\x1b]11;rgb:0c0c/0f0f/1414\x1b\\\x1b]12;rgb:dcdc/e0e0/e5e5\x1b\\";
        // The child echoes the replies back to output after reading from its raw PTY.
        // Reply reads block until all six answers arrive; scheduling delays must
        // not turn a partial read into a missing reply. Then check for extras.
        let term = spawn(&format!(
            "stty raw -echo min 1 time 0; printf READY; dd bs=1 count=1 >/dev/null 2>/dev/null; \
             printf '\\033]10;?\\007\\033]11;?\\007\\033]12;?\\007\\033]10;?\\033\\\\\\033]11;?\\033\\\\\\033]12;'; \
             sleep 0.02; printf '?\\033\\\\'; \
             dd bs=1 count={} 2>/dev/null; printf REPLIED; \
             stty min 0 time 10; dd bs=1 count=1 2>/dev/null; printf CHECKED; exec sleep 30",
            expected.len()
        ));
        let wait_for = |marker: &'static [u8]| {
            let term = term.clone();
            async move {
                loop {
                    if term.screen.with(move |screen| {
                        screen.replay.windows(marker.len()).any(|w| w == marker)
                    }) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
        };
        crate::test_wait::timeout(wait_for(b"READY")).await.unwrap();
        term.write(b"g").unwrap();
        let replied = crate::test_wait::timeout(wait_for(b"REPLIED")).await;
        let checked = crate::test_wait::timeout(wait_for(b"CHECKED")).await;
        let replay = term.screen.with(|screen| screen.replay.clone());
        term.kill_and_wait().await;
        replied.expect("daemon answers all six queries, including the split query");
        checked.expect("child completes its extra-reply check");
        let mut output = b"READY".to_vec();
        output.extend_from_slice(queries);
        output.extend_from_slice(expected);
        output.extend_from_slice(b"REPLIEDCHECKED");
        assert_eq!(
            replay, output,
            "one reply per query, with no viewer attached"
        );
    }

    #[tokio::test]
    async fn live_model_retains_history_without_reparsing() {
        let term = spawn("exec sleep 30");
        let mut output = Vec::new();
        for i in 0..260 {
            output.extend_from_slice(format!("line {i}\r\n").as_bytes());
        }
        output.extend_from_slice(b"END");
        term.on_output(&output);
        let before = term.snapshot().screen;
        for _ in 0..2 {
            assert!(
                term.screen
                    .with(|screen| screen.terminal.scrollback_rows().unwrap() > 200)
            );
            let screen = term.read_screen(1, 200);
            assert_eq!(screen.lines.len(), 201);
            assert_eq!(screen.lines.last().unwrap(), "END");
        }
        assert_eq!(
            term.snapshot().screen,
            before,
            "history reads preserve state"
        );
        term.settings.write().unwrap().scrollback_lines = 1;
        assert_eq!(term.read_screen(1, 200).lines.len(), 2);
        term.settings.write().unwrap().scrollback_lines = 0;
        assert_eq!(term.read_screen(1, 200).lines, ["END"]);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn kill_and_wait_records_exit_and_notifies_viewers() {
        let term = spawn("exec sleep 30");
        let (_, exited, mut rx) = term.subscribe();
        assert!(exited.is_none());
        crate::test_wait::timeout(term.kill_and_wait())
            .await
            .expect("shell exits after kill");
        assert!(term.exit_code().is_some());
        let Ok(TermEvent::Data(reset)) = rx.recv().await else {
            panic!("reset precedes exit")
        };
        assert_eq!(reset.as_ref(), crate::terminal_modes::INPUT_RESET);
        assert!(matches!(rx.recv().await, Ok(TermEvent::Exit)));
        assert!(term.subscribe().1.is_some());
        crate::test_wait::timeout(term.kill_and_wait())
            .await
            .expect("killing an exited shell returns immediately");
    }

    #[tokio::test]
    async fn natural_exit_preserves_output_for_replay() {
        let term = spawn("printf 'shell output'; exit 7");
        let (_, exited, mut rx) = term.subscribe();
        if exited.is_none() {
            crate::test_wait::timeout(async {
                while !matches!(rx.recv().await, Ok(TermEvent::Exit)) {}
            })
            .await
            .expect("shell exits naturally");
        }
        let (replay, exited, _) = term.subscribe();
        assert_eq!(exited, Some(7));
        let mut viewer = crate::terminal_screen::new(27, 91, 0);
        viewer.vt_write(&replay);
        assert_eq!(
            crate::terminal_screen::read(&viewer, 1, 0).lines,
            ["shell output"]
        );
        assert_eq!(term.lines(1), ["shell output"]);
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    #[test]
    fn input_focus_and_resize_redraws_do_not_become_work_but_sustained_output_does() {
        assert!(redraw_output(6_500, 5_000));
        assert!(!redraw_output(6_501, 5_000));
        assert!(!redraw_output(1, 0));
        // Suppressed echo leaves the previous genuine output timestamp unchanged.
        assert_eq!(
            output_status(Some(1_000), true, 5_100, 3_000),
            TaskStatus::Idle
        );
        assert_eq!(output_status(None, true, 6_500, 3_000), TaskStatus::Idle);
        assert_eq!(
            output_status(Some(1_000), true, 6_501, 3_000),
            TaskStatus::Idle
        );
        assert_eq!(
            output_status(Some(6_501), true, 6_502, 3_000),
            TaskStatus::Working
        );
        assert_eq!(
            output_status(Some(6_501), true, 9_501, 3_000),
            TaskStatus::Idle
        );
        assert_eq!(
            output_status(None, false, 1_000, 3_000),
            TaskStatus::Starting
        );
        // Interaction also must not erase genuine recent work.
        assert_eq!(
            output_status(Some(4_900), true, 5_100, 3_000),
            TaskStatus::Working
        );
    }
}
