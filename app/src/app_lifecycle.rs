use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};

static LEASE_GRACE_SECONDS: OnceLock<AtomicU64> = OnceLock::new();

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub confirm_quit: bool,
    pub resume_working: bool,
    pub grace_seconds: u64,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            confirm_quit: true,
            resume_working: true,
            grace_seconds: 600,
        }
    }
}
impl Preferences {
    /// Loaded before the heartbeat starts, then published by successful saves.
    pub(crate) fn lease_grace_seconds() -> u64 {
        LEASE_GRACE_SECONDS
            .get_or_init(|| AtomicU64::new(Self::load().grace_seconds))
            .load(Ordering::Acquire)
    }

    pub fn path() -> Option<PathBuf> {
        std::env::var_os("TREADLE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".treadle")))
            .map(|home| home.join("app-settings.json"))
    }
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("App settings folder unavailable")?;
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|error| error.to_string())?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec_pretty(self).unwrap())
            .map_err(|error| error.to_string())?;
        std::fs::rename(temp, path).map_err(|error| error.to_string())?;
        LEASE_GRACE_SECONDS
            .get_or_init(|| AtomicU64::new(self.grace_seconds))
            .store(self.grace_seconds, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_saved_preferences_keep_quit_and_resume_independent() {
        let defaults: Preferences = serde_json::from_str("{}").unwrap();
        assert!(defaults.confirm_quit && defaults.resume_working);
        assert_eq!(defaults.grace_seconds, 600);
        let saved: Preferences = serde_json::from_str(
            r#"{"confirm_quit":false,"resume_working":false,"grace_seconds":2}"#,
        )
        .unwrap();
        assert!(!saved.confirm_quit && !saved.resume_working);
        assert_eq!(saved.grace_seconds, 2);
        let saved: Preferences = serde_json::from_str(r#"{"grace_seconds":60}"#).unwrap();
        assert_eq!(saved.grace_seconds, 60);
    }
}

pub fn install_shutdown_signal(cx: &mut gpui_kit::App) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TERMINATE: AtomicBool = AtomicBool::new(false);
    unsafe extern "C" fn terminate(_: libc::c_int) {
        TERMINATE.store(true, Ordering::Release);
    }
    unsafe {
        libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t);
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            if TERMINATE.swap(false, Ordering::AcqRel) {
                let _ = cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
