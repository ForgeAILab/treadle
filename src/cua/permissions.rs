use super::{Window, native};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenRecordingState {
    Granted,
    Denied,
    NotWorking,
}

pub(crate) trait Backend: Send + Sync {
    fn preflight(&self) -> bool;
    fn windows(&self) -> Result<Vec<Window>>;
    fn capture_region(&self, window: &Window) -> Result<()>;
}

struct Native;
impl Backend for Native {
    fn preflight(&self) -> bool {
        native::screen_recording_preflight()
    }
    fn windows(&self) -> Result<Vec<Window>> {
        native::windows()
    }
    fn capture_region(&self, window: &Window) -> Result<()> {
        super::capture::probe(window.id, window.x, window.y).map_err(anyhow::Error::msg)
    }
}

pub(super) struct Probe {
    backend: Box<dyn Backend>,
    cached: Mutex<Option<(Instant, ScreenRecordingState)>>,
}
impl Default for Probe {
    fn default() -> Self {
        Self::new(Box::new(Native))
    }
}
impl Probe {
    pub(super) fn new(backend: Box<dyn Backend>) -> Self {
        Self {
            backend,
            cached: Mutex::new(None),
        }
    }
    pub(super) fn read(&self, refresh: bool) -> ScreenRecordingState {
        self.read_at(Instant::now(), refresh)
    }
    fn read_at(&self, now: Instant, refresh: bool) -> ScreenRecordingState {
        let mut cached = self.cached.lock().unwrap();
        if !refresh
            && let Some((at, state)) = *cached
            && now.saturating_duration_since(at) < Duration::from_secs(30)
        {
            return state;
        }
        let state = if !self.backend.preflight() {
            ScreenRecordingState::Denied
        } else if self.capture().is_ok() {
            ScreenRecordingState::Granted
        } else {
            ScreenRecordingState::NotWorking
        };
        *cached = Some((now, state));
        state
    }
    fn capture(&self) -> Result<()> {
        let window = self
            .backend
            .windows()?
            .into_iter()
            .find(|window| {
                window.onscreen
                    && window.pid != std::process::id()
                    && !window.title.trim().is_empty()
            })
            .context("no other process has an on-screen window with a readable title")?;
        ensure!(window.id != 0, "invalid probe window");
        self.backend.capture_region(&window)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    #[derive(Default)]
    pub(crate) struct Fake {
        pub preflight: AtomicBool,
        pub captures_work: AtomicBool,
        pub calls: AtomicUsize,
        pub unreadable: AtomicBool,
        pub offscreen_only: AtomicBool,
    }
    impl Backend for Arc<Fake> {
        fn preflight(&self) -> bool {
            self.preflight.load(Ordering::Relaxed)
        }
        fn windows(&self) -> Result<Vec<Window>> {
            let window = Window {
                id: 42,
                pid: std::process::id() + 1,
                app: "Other app".into(),
                title: if self.unreadable.load(Ordering::Relaxed) {
                    String::new()
                } else {
                    "Document".into()
                },
                x: 0.,
                y: 0.,
                width: 100.,
                height: 100.,
                frontmost: false,
                onscreen: !self.offscreen_only.load(Ordering::Relaxed),
            };
            Ok(vec![
                Window {
                    id: 41,
                    onscreen: false,
                    ..window.clone()
                },
                window,
            ])
        }
        fn capture_region(&self, window: &Window) -> Result<()> {
            assert_ne!(window.pid, std::process::id());
            assert!(window.onscreen);
            self.calls.fetch_add(1, Ordering::Relaxed);
            ensure!(
                self.captures_work.load(Ordering::Relaxed),
                "window capture failed"
            );
            Ok(())
        }
    }
    #[test]
    fn real_probe_distinguishes_denied_broken_and_working_and_requires_a_title() {
        let fake = Arc::new(Fake::default());
        let probe = Probe::new(Box::new(fake.clone()));
        assert_eq!(probe.read(true), ScreenRecordingState::Denied);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 0);
        fake.preflight.store(true, Ordering::Relaxed);
        assert_eq!(probe.read(true), ScreenRecordingState::NotWorking);
        fake.captures_work.store(true, Ordering::Relaxed);
        assert_eq!(probe.read(true), ScreenRecordingState::Granted);
        fake.unreadable.store(true, Ordering::Relaxed);
        assert_eq!(probe.read(true), ScreenRecordingState::NotWorking);
        fake.unreadable.store(false, Ordering::Relaxed);
        fake.offscreen_only.store(true, Ordering::Relaxed);
        assert_eq!(probe.read(true), ScreenRecordingState::NotWorking);
    }
    #[test]
    fn result_expires_after_thirty_seconds_and_can_be_refreshed_early() {
        let fake = Arc::new(Fake::default());
        fake.preflight.store(true, Ordering::Relaxed);
        fake.captures_work.store(true, Ordering::Relaxed);
        let probe = Probe::new(Box::new(fake.clone()));
        let now = Instant::now();
        assert_eq!(probe.read_at(now, false), ScreenRecordingState::Granted);
        fake.captures_work.store(false, Ordering::Relaxed);
        assert_eq!(
            probe.read_at(now + Duration::from_secs(29), false),
            ScreenRecordingState::Granted
        );
        assert_eq!(fake.calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            probe.read_at(now + Duration::from_secs(30), false),
            ScreenRecordingState::NotWorking
        );
        fake.captures_work.store(true, Ordering::Relaxed);
        assert_eq!(probe.read(true), ScreenRecordingState::Granted);
        assert_eq!(fake.calls.load(Ordering::Relaxed), 3);
    }
}
