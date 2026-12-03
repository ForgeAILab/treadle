//! Hydrates `PATH` from the user's login shell when launched from a macOS GUI
//! bundle whose LaunchServices environment only has standard system paths.

use std::collections::HashSet;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const MARKER: &str = "__TREADLE_PATH__";
const INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(3);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_PROBE_BYTES: u64 = 64 * 1024;

/// True when `path` contains only standard system directories (such as macOS
/// LaunchServices' default `/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin`),
/// meaning user-installed CLIs (nvm, Homebrew, `~/.local/bin`, Cargo) are missing.
pub(crate) fn needs_hydration(path: &str) -> bool {
    path.split(':')
        .filter(|entry| !entry.is_empty())
        .all(is_system_default_dir)
}

fn is_system_default_dir(entry: &str) -> bool {
    let normalized = entry.trim_end_matches('/');
    matches!(
        normalized,
        "/usr/local/bin"
            | "/usr/local/sbin"
            | "/usr/bin"
            | "/bin"
            | "/usr/sbin"
            | "/sbin"
            | "/Library/Apple/usr/bin"
    ) || normalized.starts_with("/System/Cryptexes/")
        || normalized.starts_with("/var/run/com.apple.security.cryptexd/")
}

/// Extracts the sentinel-delimited `PATH` emitted by the login-shell probe,
/// ignoring any startup banners or warnings printed by shell rc files.
pub(crate) fn extract_sentinel(output: &str) -> Option<&str> {
    let after_start = output.split_once(MARKER)?.1;
    let extracted = after_start.split_once(MARKER)?.0.trim();
    (!extracted.is_empty()).then_some(extracted)
}

/// Merges `shell_path` ahead of `inherited`, removing empty and duplicate entries
/// while preserving first-seen precedence.
pub(crate) fn merge_paths(shell_path: &str, inherited: &str) -> String {
    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for entry in shell_path
        .split(':')
        .chain(inherited.split(':'))
        .filter(|entry| !entry.is_empty())
    {
        if seen.insert(entry) {
            merged.push(entry);
        }
    }
    merged.join(":")
}

pub(crate) fn resolve_with(inherited: &str, probe: impl FnOnce() -> Option<String>) -> String {
    if !needs_hydration(inherited) {
        return inherited.to_owned();
    }
    match probe() {
        Some(shell_path) => merge_paths(&shell_path, inherited),
        None => inherited.to_owned(),
    }
}

/// Returns `PATH` hydrated once from the user's login shell when the inherited
/// `PATH` only holds system defaults. Skips shell probing in fixture runs.
pub(crate) fn hydrated_path() -> String {
    let inherited = std::env::var("PATH").unwrap_or_default();
    if std::env::var_os("TREADLE_FIXTURE_RUN").is_some() || !needs_hydration(&inherited) {
        return inherited;
    }
    static CACHED: OnceLock<Option<String>> = OnceLock::new();
    let probed = CACHED.get_or_init(probe_user_shell);
    match probed.as_deref() {
        Some(shell_path) => merge_paths(shell_path, &inherited),
        None => inherited,
    }
}

fn probe_user_shell() -> Option<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/zsh".to_owned());
    let script = format!("printf '{MARKER}%s{MARKER}' \"$PATH\"");
    probe_shell(&shell, &["-ilc", &script], INTERACTIVE_TIMEOUT)
        .or_else(|| probe_shell(&shell, &["-lc", &script], LOGIN_TIMEOUT))
}

fn probe_shell(shell: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(shell)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(MAX_PROBE_BYTES).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().ok()?;
                if !status.success() {
                    return None;
                }
                let text = String::from_utf8_lossy(&bytes);
                return extract_sentinel(&text).map(str::to_owned);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn needs_hydration_when_path_only_has_macos_gui_system_dirs() {
        assert!(needs_hydration(""));
        assert!(needs_hydration(
            "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        ));
        assert!(needs_hydration(
            "/usr/local/bin:/System/Cryptexes/App/usr/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        ));
    }

    #[test]
    fn skips_hydration_when_user_tool_dirs_are_already_on_path() {
        assert!(!needs_hydration(
            "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        ));
        assert!(!needs_hydration(
            "/Users/alice/.nvm/versions/node/v24/bin:/usr/bin:/bin"
        ));
        assert!(!needs_hydration("/Users/alice/.local/bin:/usr/bin:/bin"));
    }

    #[test]
    fn extracts_sentinel_while_ignoring_noisy_shell_startup_output() {
        let noisy = "Welcome to zsh!\n__TREADLE_PATH__/Users/a/.nvm/bin:/opt/homebrew/bin__TREADLE_PATH__\nbye\n";
        assert_eq!(
            extract_sentinel(noisy),
            Some("/Users/a/.nvm/bin:/opt/homebrew/bin")
        );
        assert_eq!(extract_sentinel("no marker here"), None);
        assert_eq!(
            extract_sentinel("__TREADLE_PATH__   __TREADLE_PATH__"),
            None
        );
    }

    #[test]
    fn merges_shell_path_first_and_deduplicates_inherited_entries() {
        let merged = merge_paths(
            "/Users/a/.nvm/bin:/opt/homebrew/bin:/usr/bin:",
            "/usr/local/bin:/usr/bin:/bin:/sbin",
        );
        assert_eq!(
            merged,
            "/Users/a/.nvm/bin:/opt/homebrew/bin:/usr/bin:/usr/local/bin:/bin:/sbin"
        );
    }

    #[test]
    fn resolve_with_skips_probe_when_path_is_already_hydrated() {
        let called = Cell::new(false);
        let resolved = resolve_with("/opt/homebrew/bin:/usr/bin:/bin", || {
            called.set(true);
            Some("/should/not/run".to_owned())
        });
        assert!(!called.get());
        assert_eq!(resolved, "/opt/homebrew/bin:/usr/bin:/bin");
    }

    #[test]
    fn resolve_with_hydrates_gui_path_from_probe() {
        let resolved = resolve_with("/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", || {
            Some("/Users/a/.nvm/versions/node/v24/bin:/usr/bin".to_owned())
        });
        assert_eq!(
            resolved,
            "/Users/a/.nvm/versions/node/v24/bin:/usr/bin:/usr/local/bin:/bin:/usr/sbin:/sbin"
        );
    }

    #[test]
    fn probe_shell_returns_sentinel_path_and_times_out_hanging_shells() {
        let found = probe_shell(
            "/bin/sh",
            &[
                "-c",
                "printf 'noise\\n__TREADLE_PATH__/custom/bin:/usr/bin__TREADLE_PATH__\\n'",
            ],
            Duration::from_secs(1),
        );
        assert_eq!(found.as_deref(), Some("/custom/bin:/usr/bin"));

        let timed_out = probe_shell("/bin/sh", &["-c", "sleep 5"], Duration::from_millis(60));
        assert_eq!(timed_out, None);
    }
}
