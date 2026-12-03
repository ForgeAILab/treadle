//! Queue-loop errors, kept in memory per project. Three identical failed
//! passes stop the queue: queued items read "Merge queue stopped" until a
//! pass succeeds.
use super::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub(super) const STOPPED: &str = "Merge queue stopped";
const STOP_AFTER: u32 = 3;
/// A repeating error is logged again at most this often.
const LOG_EVERY: Duration = Duration::from_secs(600);

struct Failure {
    error: String,
    repeats: u32,
    logged: Instant,
    /// Set on the third identical failure; only a passing pass clears it.
    stopped: bool,
}

/// Keyed by the project's `.treadle` folder.
static FAILURES: LazyLock<Mutex<HashMap<PathBuf, Failure>>> = LazyLock::new(Default::default);

/// Records the outcome of one queue pass.
pub(super) fn observe(app: &Shared, result: &Result<()>) {
    let Err(error) = result else {
        let cleared = FAILURES.lock().unwrap().remove(&app.dot);
        if cleared.is_some_and(|failure| failure.stopped) {
            log(app, "treadle: merge queue: running again".into());
        }
        return;
    };
    let error = format!("{error:#}");
    let (line, stopping) = {
        let mut failures = FAILURES.lock().unwrap();
        let failure = failures.entry(app.dot.clone()).or_insert_with(|| Failure {
            error: String::new(),
            repeats: 0,
            logged: Instant::now(),
            stopped: false,
        });
        let repeated = failure.error == error;
        if !repeated {
            failure.error = error.clone();
            failure.repeats = 0;
        }
        failure.repeats += 1;
        let line = (!repeated || failure.logged.elapsed() >= LOG_EVERY).then(|| {
            failure.logged = Instant::now();
            format!("treadle: merge queue: {error}")
        });
        let stopping = failure.repeats >= STOP_AFTER && !failure.stopped;
        failure.stopped |= stopping;
        (line, stopping)
    };
    if let Some(line) = line {
        log(app, line);
    }
    if stopping {
        let queued = app
            .store
            .lock()
            .unwrap()
            .merge_queue
            .iter()
            .map(|item| item.task.clone())
            .collect::<Vec<_>>();
        let waiting = if queued.is_empty() {
            String::new()
        } else {
            format!(" Queued merges waiting: {}.", queued.join(", "))
        };
        queue::notify(
            app,
            format!(
                "{STOPPED}: {}.{waiting} It shows on each queued item until a queue pass succeeds; treadle merge --status lists them.",
                first_line(&error)
            ),
        );
    }
}

/// The first line of the error that stopped this project's queue.
pub(in crate::daemon) fn stopped(app: &App) -> Option<String> {
    FAILURES
        .lock()
        .unwrap()
        .get(&app.dot)
        .filter(|failure| failure.stopped)
        .map(|failure| first_line(&failure.error).to_owned())
}

fn first_line(error: &str) -> &str {
    error.lines().next().unwrap_or_default()
}

#[cfg(test)]
static LOGGED: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());

fn log(app: &App, line: String) {
    #[cfg(test)]
    LOGGED.lock().unwrap().push((app.dot.clone(), line.clone()));
    #[cfg(not(test))]
    let _ = app;
    eprintln!("{line}");
}

/// Queue-loop log lines written for this project, for tests.
#[cfg(test)]
pub(super) fn logged(app: &App) -> usize {
    LOGGED
        .lock()
        .unwrap()
        .iter()
        .filter(|(dot, _)| *dot == app.dot)
        .count()
}
