use super::*;
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) const FAILING: &str = "Main is failing checks";

fn directory(app: &App, sha: &str) -> PathBuf {
    app.dot.join("merges").join("main").join(sha)
}

/// Main's result for one command.
pub(super) enum Run {
    Checked(merge::CheckReport),
    /// `.worktreeinclude` or `worktree_setup` failed: the command never ran
    /// and nothing was cached.
    Unprepared {
        error: String,
        log: String,
    },
}

#[cfg(test)]
impl Run {
    fn checked(self) -> merge::CheckReport {
        match self {
            Self::Checked(report) => report,
            Self::Unprepared { error, .. } => panic!("unprepared: {error}"),
        }
    }
}

/// The cache key covers how the checkout is prepared, so a result recorded in
/// a differently prepared checkout, or before checkouts were prepared, is never
/// reused.
fn key(app: &App, project: &crate::config::Config, command: &str) -> String {
    let setup = project
        .worktree_setup
        .as_deref()
        .filter(|setup| !setup.trim().is_empty())
        .unwrap_or_default();
    let include = std::fs::read(app.repo.join(".worktreeinclude")).unwrap_or_default();
    let mut hash = Sha256::new();
    for part in [
        b"prepared".as_slice(),
        command.as_bytes(),
        setup.as_bytes(),
        &include,
    ] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    format!("{:x}", hash.finalize())
}

// The lock also covers cache reads so concurrent failures share one baseline run.
pub(super) async fn command(
    app: &App,
    sha: &str,
    config: &merge::Config,
    command: &str,
) -> Result<Run> {
    let project = app.reload_config();
    let key = key(app, &project, command);
    let id = format!("main-{sha}-{key}");
    let _guard = app.check_lock(&id).lock_owned().await;
    let directory = directory(app, sha);
    let cache = directory.join(format!("{key}.json"));
    if cache.exists() {
        return Ok(Run::Checked(serde_json::from_slice(&std::fs::read(
            cache,
        )?)?));
    }
    let slot = check_slot(app, &id, crate::workspace_status::CheckKind::Landing).await?;
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{key}-worktree"));
    git::run_git(
        &app.repo,
        &[
            "worktree",
            "add",
            "--detach",
            &path.display().to_string(),
            sha,
        ],
    )
    .await?;
    let mut worktree = Worktree {
        repo: &app.repo,
        path,
        armed: true,
    };
    let result = async {
        std::fs::create_dir_all(worktree.path.join(".treadle"))?;
        let log = directory.join(format!("{key}.log"));
        {
            // Prepared like a new task worktree; a failed preparation runs and
            // caches nothing, since it says nothing about main's own commit.
            let mut output = std::fs::File::create(&log)?;
            let terminal = app.terminal_settings.read().unwrap().clone();
            if let Err(error) =
                merge::prepare_checkout(&app.repo, &worktree.path, &project, &terminal, &output)
                    .await
            {
                let error = format!("{error:#}");
                use std::io::Write;
                writeln!(output, "\nSetup failed: {error}")?;
                return Ok(Run::Unprepared {
                    error,
                    log: log.display().to_string(),
                });
            }
        }
        let size = *app.term_size.lock().unwrap();
        // Main is checked as itself: nothing changed relative to its own commit.
        let report = merge::run_checks_with(
            &worktree.path,
            config,
            &[command.into()],
            &log,
            slot.path(),
            merge::CheckRunner {
                size,
                settings: app.terminal_settings.clone(),
                publish: &|_, _| {},
            },
            &merge::CheckContext {
                kind: merge::ChangeKind::Main,
                base: sha.into(),
                files: Vec::new(),
            },
        )
        .await?;
        ensure!(
            !report.entries.iter().any(|entry| entry.stopped),
            "Main check stopped; no baseline result recorded"
        );
        let pending = cache.with_extension("pending");
        std::fs::write(&pending, serde_json::to_vec(&report)?)?;
        std::fs::rename(pending, cache)?;
        Ok(Run::Checked(report))
    }
    .await;
    worktree.clear().await;
    result
}

// Cancellation must remove the detached worktree as well as release its slot.
struct Worktree<'a> {
    repo: &'a Path,
    path: PathBuf,
    armed: bool,
}

impl Worktree<'_> {
    async fn clear(&mut self) {
        if git::run_git(
            self.repo,
            &[
                "worktree",
                "remove",
                "--force",
                &self.path.to_string_lossy(),
            ],
        )
        .await
        .is_ok()
        {
            self.armed = false;
        }
    }
}

impl Drop for Worktree<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let repo = self.repo.to_owned();
        let path = self.path.to_string_lossy().into_owned();
        tokio::spawn(async move {
            let _ = git::run_git(&repo, &["worktree", "remove", "--force", &path]).await;
        });
    }
}

/// What main's baseline says about an item's failing check.
pub(super) enum Verdict {
    /// Main fails the same way: the item stops as "Main is failing checks".
    Same(merge::CheckReport),
    /// Main fails differently: the item's own failure stands.
    Different,
    /// Main's checkout could not be prepared; the item's own failure stands.
    Unprepared { log: String },
}

/// Main's verdict on the item's failure, with the text of the need it raises.
pub(super) async fn failure(
    app: &App,
    sha: &str,
    config: &merge::Config,
    report: &merge::CheckReport,
) -> Result<Option<(Verdict, String)>> {
    if !app.reload_config().recovery.check_main_on_failure {
        return Ok(None);
    }
    for entry in report
        .entries
        .iter()
        .filter(|entry| !entry.passed && !entry.stopped)
    {
        let item = output(report, &entry.command);
        let item_line = {
            let tests: Vec<_> = failing_tests(&item).into_iter().collect();
            if tests.is_empty() {
                first_error(&item).unwrap_or("no output").to_owned()
            } else if tests.len() > 5 {
                format!(
                    "fails {} and {} more",
                    tests[..5].join(", "),
                    tests.len() - 5
                )
            } else {
                format!("fails {}", tests.join(", "))
            }
        };
        let note = |headline: &str, main: &str| {
            format!(
                "{headline} on {}: {}\nMain: {main}\nThis task: {item_line}",
                &sha[..sha.len().min(12)],
                entry.command
            )
        };
        match command(app, sha, config, &entry.command).await? {
            Run::Checked(baseline) if !baseline.passed() => {
                let main = output(&baseline, &entry.command);
                let main_line = first_error(&main).unwrap_or("no output");
                return Ok(Some(if same_failure(&main, &item) {
                    (Verdict::Same(baseline), note(FAILING, main_line))
                } else {
                    (Verdict::Different, note(DIFFERENT, main_line))
                }));
            }
            Run::Checked(_) => {}
            Run::Unprepared { error, log } => {
                let main = match setup_error(&log) {
                    Some(line) => format!("{error}: {line}"),
                    None => error,
                };
                return Ok(Some((Verdict::Unprepared { log }, note(UNPREPARED, &main))));
            }
        }
    }
    Ok(None)
}

const DIFFERENT: &str = "Main fails differently";
const UNPREPARED: &str = "Main's checkout setup failed";

/// `command`'s failing output in `report`'s log, without terminal codes;
/// the retained tail when the log is gone.
fn output(report: &merge::CheckReport, command: &str) -> String {
    match std::fs::read(&report.log) {
        Ok(bytes) => section(&plain(&bytes), command).to_owned(),
        Err(_) => report
            .entries
            .iter()
            .find(|entry| entry.command == command)
            .map(|entry| entry.tail.clone())
            .unwrap_or_default(),
    }
}

fn plain(bytes: &[u8]) -> String {
    merge::plain_check_output(bytes)
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect()
}

/// The failing part of `log` for `command`: from its first run after any
/// other command's output to the end, so a retry stays in it.
fn section<'a>(log: &'a str, command: &str) -> &'a str {
    let header = format!("$ {command}  (");
    let mut start = None;
    let mut ours = false;
    let mut offset = 0;
    for line in log.split_inclusive('\n') {
        if line.starts_with("$ ") {
            let header = line.starts_with(&header);
            if header && !ours {
                start = Some(offset);
            }
            ours = header;
        }
        offset += line.len();
    }
    start.map_or(log, |start| &log[start..])
}

/// Test names a log reports as failing: cargo's `test <name> ... FAILED`
/// lines and closing `failures:` list, Go's `--- FAIL:` and pytest's `FAILED`.
fn failing_tests(text: &str) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    let mut listing = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "failures:" {
            listing = true;
            continue;
        }
        if listing {
            if line.starts_with("    ") && !trimmed.contains(char::is_whitespace) {
                names.insert(trimmed.to_owned());
                continue;
            }
            listing = trimmed.is_empty();
        }
        let name = trimmed
            .strip_prefix("test ")
            .and_then(|rest| rest.strip_suffix(" ... FAILED"))
            .or_else(|| {
                trimmed
                    .strip_prefix("--- FAIL: ")
                    .map(|rest| rest.split(" (").next().unwrap_or(rest))
            })
            .or_else(|| {
                trimmed
                    .strip_prefix("FAILED ")
                    .map(|rest| rest.split(" - ").next().unwrap_or(rest))
            });
        if let Some(name) = name.filter(|name| !name.is_empty()) {
            names.insert(name.to_owned());
        }
    }
    names
}

static ERROR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)^(error|fatal)\b|error(\[\w+\])?:|panicked at|\btimed out\b|(?-i:\bFAILED\b)",
    )
    .unwrap()
});

/// The first line reporting an error, else the first line of output.
fn first_error(text: &str) -> Option<&str> {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty() && !line.starts_with("$ ") && *line != "retrying failed check once"
        })
        .peekable();
    let first = lines.peek().copied();
    lines.find(|line| ERROR.is_match(line)).or(first)
}

/// Why a setup command failed, from its log: the first line reporting an
/// error, else its last line of output.
fn setup_error(log: &str) -> Option<String> {
    let text = plain(&std::fs::read(log).ok()?);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("$ ")
                && !line.starts_with("Setup failed: ")
                && !(line.starts_with("Copied ") && line.ends_with(" from .worktreeinclude."))
        })
        .collect();
    lines
        .iter()
        .find(|line| ERROR.is_match(line))
        .or(lines.last())
        .map(|line| (*line).to_owned())
}

/// `line` with digits and absolute paths normalized, so runs in different
/// checkouts and at different times compare equal.
fn normalized(line: &str) -> String {
    static PATH: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"(^|[\s'"`(=:])/[^\s'"`)]*"#).unwrap());
    static DIGITS: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\d+").unwrap());
    let line = PATH.replace_all(line, "$1<path>");
    DIGITS.replace_all(&line, "0").trim().to_owned()
}

/// Main takes the blame only when its baseline fails the same way as the
/// item: a shared failing test when either names tests, else the same first
/// error line.
fn same_failure(main: &str, item: &str) -> bool {
    let (main, item) = (plain(main.as_bytes()), plain(item.as_bytes()));
    let (main_tests, item_tests) = (failing_tests(&main), failing_tests(&item));
    if !main_tests.is_empty() || !item_tests.is_empty() {
        return !main_tests.is_disjoint(&item_tests);
    }
    first_error(&main).map(normalized) == first_error(&item).map(normalized)
}

/// Stops the item when main fails the same check: it leaves the queue as
/// "Main is failing checks" and stays there, even when main moves, until an
/// explicit merge re-queues it. Otherwise the item's own failure stands, with
/// any note on main's different failure or failed setup kept for its need.
pub(super) async fn stop(
    app: &Shared,
    task: &TaskRecord,
    sha: &str,
    config: &merge::Config,
    report: &merge::CheckReport,
) -> Result<bool> {
    match failure(app, sha, config, report).await? {
        Some((Verdict::Same(baseline), note)) => {
            set_stop(app, &task.id, sha, &report.tree, &baseline, note)?;
            Ok(true)
        }
        found => {
            let message = found.as_ref().map(|(verdict, note)| {
                let headline = note.lines().next().unwrap_or_default();
                match verdict {
                    Verdict::Unprepared { log } => format!("main check: {headline}; log: {log}"),
                    _ => format!("main check: {headline}"),
                }
            });
            let note = found.map(|(_, note)| note);
            update(app, &task.id, |record| {
                record.messages.extend(message.clone());
                record.main_note = note.clone();
            })?;
            Ok(false)
        }
    }
}

fn set_stop(
    app: &Shared,
    id: &str,
    sha: &str,
    task_tree: &str,
    baseline: &merge::CheckReport,
    note: String,
) -> Result<()> {
    let command = &baseline
        .entries
        .iter()
        .find(|entry| !entry.passed)
        .unwrap()
        .command;
    let error = format!("{FAILING} on {}: {command}", &sha[..sha.len().min(12)]);
    update(app, id, |record| {
        record.main_failure = Some(merge::MainFailure {
            commit: sha.into(),
            command: command.clone(),
            log: baseline.log.clone(),
            task_tree: task_tree.into(),
        });
        record.main_note = Some(note.clone());
        record.state = MergeState::Queued;
        record.stage = "main-failing".into();
        record.reason = Some(FAILING.into());
        record.error = Some(error.clone());
        record.log = Some(baseline.log.clone());
        record.blockers.clear();
        record.position = None;
        record.queued = false;
        record.held = true;
        record.held_for_step = None;
        record.requeue = None;
        record.auto_stopped = record.automatic;
        record.messages.push(format!("stopped: {error}"));
    })?;
    {
        let mut store = app.store.lock().unwrap();
        store.merge_queue.retain(|item| item.task != id);
        app.persist(&store);
    }
    let marker = directory(app, sha).join(format!("notified-{id}"));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
    {
        Ok(mut file) => {
            use std::io::Write;
            let message = format!(
                "{id}: merge stopped; {error}\nLog: {}\nIt stays out of the queue until treadle merge {id} or its Retry re-queues it with a fresh main check.",
                baseline.log
            );
            file.write_all(message.as_bytes())?;
            queue::notify(app, message);
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// An explicit merge retries `failure` on a fresh baseline: the cached
/// failing main results for that commit are dropped, passing ones kept.
pub(super) fn retry(app: &App, failure: &merge::MainFailure) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(directory(app, &failure.commit)) else {
        return Ok(());
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let failed = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<merge::CheckReport>(&bytes).ok())
            .is_none_or(|report| !report.passed());
        if failed {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::merges::queue::tests::commit;
    use crate::daemon::test_support::{TestDir, git_workspace};

    #[tokio::test]
    async fn main_check_caches_by_commit_and_command_without_touching_a_task() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let sha = git::head_sha(&app.repo).await.unwrap();
        let log = app.dot.join("runs");
        let command = format!("echo run >> '{}'; test ! -e new.txt", log.display());
        let config = app.reload_config().merge;
        let (first, second) = tokio::join!(
            super::command(&app, &sha, &config, &command),
            super::command(&app, &sha, &config, &command)
        );
        let first = first.unwrap().checked();
        assert!(first.passed());
        assert_eq!(first.log, second.unwrap().checked().log);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "run\n");
        assert!(app.task("t1").unwrap().check.is_none());
        assert!(app.store.lock().unwrap().checks.is_empty());
        assert!(
            std::fs::read_to_string(&first.log)
                .unwrap()
                .contains(&command)
        );
        let other = format!("{command}; true");
        assert!(
            super::command(&app, &sha, &config, &other)
                .await
                .unwrap()
                .checked()
                .passed()
        );
        commit(&app.repo, "next.txt", "next").await;
        let next = git::head_sha(&app.repo).await.unwrap();
        assert!(
            super::command(&app, &next, &config, &command)
                .await
                .unwrap()
                .checked()
                .passed()
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 3);
        let trees = git::run_git(&app.repo, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();
        assert!(!trees.contains("-worktree"));
    }

    #[tokio::test]
    async fn main_check_waits_for_the_machine_slot_and_caches_failure() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.checks.max_parallel = 1;
        config.write_atomic(&app.config_file).unwrap();
        let holder = check_slot(&app, "holder", crate::workspace_status::CheckKind::Worker)
            .await
            .unwrap();
        let sha = git::head_sha(&app.repo).await.unwrap();
        let running = app.clone();
        let run = tokio::spawn(async move {
            command(&running, &sha, &config.merge, "echo broken; exit 1").await
        });
        crate::test_wait::timeout(async {
            while slot_pool(&app).status().unwrap().waiting != 1 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!run.is_finished());
        drop(holder);
        let report = crate::test_wait::timeout(run)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .checked();
        assert!(!report.passed());
        let sha = git::head_sha(&app.repo).await.unwrap();
        let cached = command(
            &app,
            &sha,
            &app.reload_config().merge,
            "echo broken; exit 1",
        )
        .await
        .unwrap()
        .checked();
        assert_eq!(report.entries[0].at, cached.entries[0].at);
        assert_eq!(slot_pool(&app).status().unwrap().running, 0);
    }

    fn prepare_with(app: &App, setup: Option<&str>, timeout: u64) {
        let mut config = app.reload_config();
        config.worktree_setup = setup.map(str::to_owned);
        config.worktree_setup_timeout = timeout;
        config.write_atomic(&app.config_file).unwrap();
    }

    fn cached(app: &App, sha: &str) -> Vec<PathBuf> {
        std::fs::read_dir(directory(app, sha))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn main_check_runs_in_a_checkout_prepared_like_a_task_worktree() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        // `dist/` is ignored, so only the setup command builds it; the
        // ignored `local.env` reaches the checkout only through .worktreeinclude.
        commit(&app.repo, ".gitignore", "target/\ndist/\nlocal.env\n").await;
        std::fs::write(app.repo.join("local.env"), "local\n").unwrap();
        std::fs::write(app.repo.join(".worktreeinclude"), "local.env\n").unwrap();
        prepare_with(
            &app,
            Some("echo setup-ran; mkdir dist && cp local.env dist/out.txt"),
            600,
        );
        let sha = git::head_sha(&app.repo).await.unwrap();
        let report = command(
            &app,
            &sha,
            &app.reload_config().merge,
            "test -e dist/out.txt",
        )
        .await
        .unwrap()
        .checked();
        assert!(report.passed(), "{report:?}");
        let log = std::fs::read_to_string(&report.log).unwrap();
        assert!(
            log.contains("Copied 1 local files from .worktreeinclude."),
            "{log}"
        );
        let setup = log.find("setup-ran").expect("setup output is in the log");
        assert!(setup < log.find("$ test -e dist/out.txt").unwrap(), "{log}");
    }

    #[tokio::test]
    async fn failed_or_timed_out_setup_runs_nothing_and_caches_nothing() {
        for (setup, timeout, error) in [
            ("echo setup-broke; exit 3", 600, "worktree_setup exited"),
            ("sleep 30", 1, "worktree_setup timed out after 1 seconds"),
        ] {
            let dir = TestDir::new();
            let app = git_workspace(&dir).await;
            prepare_with(&app, Some(setup), timeout);
            let sha = git::head_sha(&app.repo).await.unwrap();
            let runs = app.dot.join("runs");
            let check = format!("echo run >> '{}'", runs.display());
            let Run::Unprepared {
                error: message,
                log,
            } = command(&app, &sha, &app.reload_config().merge, &check)
                .await
                .unwrap()
            else {
                panic!("{setup}: an unprepared checkout must not run the check");
            };
            assert!(message.contains(error), "{message}");
            assert!(!runs.exists(), "{setup}");
            let text = std::fs::read_to_string(&log).unwrap();
            assert!(text.contains(&format!("$ {setup}")), "{text}");
            assert!(cached(&app, &sha).is_empty(), "{setup}");
            let trees = git::run_git(&app.repo, &["worktree", "list", "--porcelain"])
                .await
                .unwrap();
            assert!(!trees.contains("-worktree"), "{trees}");
        }
    }

    #[tokio::test]
    async fn cached_main_results_are_keyed_by_how_the_checkout_was_prepared() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let sha = git::head_sha(&app.repo).await.unwrap();
        let runs = app.dot.join("runs");
        let check = format!("echo run >> '{}'", runs.display());
        // A result recorded before checkouts were prepared is never reused.
        let legacy =
            directory(&app, &sha).join(format!("{:x}.json", Sha256::digest(check.as_bytes())));
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let failed = merge::CheckReport {
            tree: String::new(),
            reusable: true,
            result: "failed".into(),
            entries: vec![merge::CheckResult {
                stopped: false,
                command: check.clone(),
                passed: false,
                at: 1,
                tail: "error: frontendDist does not exist".into(),
            }],
            log: String::new(),
        };
        std::fs::write(&legacy, serde_json::to_vec(&failed).unwrap()).unwrap();
        async fn runs_after(app: &App, sha: &str, check: &str, runs: &Path) -> usize {
            let report = command(app, sha, &app.reload_config().merge, check)
                .await
                .unwrap()
                .checked();
            assert!(report.passed());
            std::fs::read_to_string(runs).unwrap().lines().count()
        }
        assert_eq!(runs_after(&app, &sha, &check, &runs).await, 1);
        assert_eq!(
            runs_after(&app, &sha, &check, &runs).await,
            1,
            "same preparation reuses"
        );
        prepare_with(&app, Some("true"), 600);
        assert_eq!(
            runs_after(&app, &sha, &check, &runs).await,
            2,
            "another setup command reruns"
        );
        assert_eq!(runs_after(&app, &sha, &check, &runs).await, 2);
        std::fs::write(app.repo.join(".worktreeinclude"), "local.env\n").unwrap();
        assert_eq!(
            runs_after(&app, &sha, &check, &runs).await,
            3,
            "another .worktreeinclude reruns"
        );
        assert_eq!(runs_after(&app, &sha, &check, &runs).await, 3);
    }

    #[test]
    fn a_check_section_starts_at_its_first_run_after_other_output() {
        let log = "$ pnpm build\nbuilt\n\
                   $ one  (1 of 2)\r\nok\r\n\
                   $ two  (2 of 2)\r\nerror: first\r\nretrying failed check once\r\n\
                   $ two  (2 of 2)\r\nerror: second\r\n";
        let part = section(log, "two");
        assert!(part.starts_with("$ two  (2 of 2)"), "{part}");
        assert!(part.contains("error: first") && part.ends_with("error: second\r\n"));
        assert!(!part.contains("ok"));
        assert_eq!(section("no header\n", "two"), "no header\n");
    }

    #[test]
    fn main_takes_the_blame_only_for_the_same_failure() {
        let failed = |names: &[&str]| {
            names
                .iter()
                .map(|name| format!("test {name} ... \x1b[31mFAILED\x1b[0m\r\n"))
                .collect::<String>()
        };
        let built = "   Compiling app v0.1.0\r\n\x1b[1;31merror\x1b[0m: proc macro panicked\r\n\
                     error: could not compile `app` due to 6 previous errors\r\n";
        // A build failure on main says nothing about the item's failing tests.
        assert!(!same_failure(built, &failed(&["gateway::signals_stop"])));
        assert!(!same_failure(&failed(&["a::one"]), built));
        assert!(!same_failure(&failed(&["a::one"]), &failed(&["b::two"])));
        assert!(same_failure(
            &failed(&["a::one", "b::two"]),
            &failed(&["b::two"])
        ));
        // `cargo test -q` lists failing tests only in its failures block.
        assert!(same_failure(
            "failures:\n    a::one\n\ntest result: FAILED. 3 passed; 1 failed\n",
            &failed(&["a::one"])
        ));
        // Without test names, first error lines compare with ANSI codes,
        // digits and absolute paths normalized.
        assert!(same_failure(
            &format!("{built}\nerror: couldn't read `/tmp/a/dist/index.js` (os error 2)"),
            "   Compiling app v0.2.0\n\x1b[31merror\x1b[0m: proc macro panicked\n"
        ));
        assert!(same_failure(
            "error: couldn't read `/Users/a/main/dist/index.js` (os error 2)\n",
            "error: couldn't read `/Volumes/b/t1/dist/index.js` (os error 3)\n"
        ));
        assert!(!same_failure(
            "error: proc macro panicked\n",
            "error[E0308]: mismatched types\n"
        ));
        assert!(same_failure("", ""), "two silent failures are the same");
    }
}
