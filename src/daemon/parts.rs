use super::{App, Shared};
use crate::model::now_ms;
use crate::{git, model::TaskRecord};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    Checking,
    Ready,
    NeedsHand,
    Done,
    Cancelled,
}

impl State {
    fn live(self) -> bool {
        !matches!(self, Self::Done | Self::Cancelled)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Check {
    pub passed: bool,
    pub summary: String,
    pub log: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    pub branch: String,
    pub commit: String,
    pub base_task: String,
    pub peer_task: String,
    pub files: Vec<String>,
    pub created_at: u64,
    pub state: State,
    pub check: Check,
    pub merged_by: BTreeMap<String, String>,
    pub landed_by: BTreeMap<String, String>,
    pub delivered_tell_ids: BTreeSet<String>,
    pub main: String,
    pub revision: u64,
    pub lost: bool,
    #[serde(default)]
    pub fallback_to: Option<String>,
}

impl Record {
    pub(super) fn belongs_to(&self, task: &str) -> bool {
        task == self.base_task || task == self.peer_task
    }
}

pub(super) fn context(
    app: &App,
    host: &str,
    status: &mut crate::workspace_status::WorkspaceStatus,
) {
    use crate::workspace_status::{ColourRole, SharedPart, WorkspaceContext};
    for record in records(app, host) {
        let peer = if host == record.base_task {
            record.peer_task.clone()
        } else {
            record.base_task.clone()
        };
        let state = if record.lost {
            "lost"
        } else {
            match record.state {
                State::Checking => "checking",
                State::Ready => "ready",
                State::NeedsHand => "needs_hand",
                State::Done => "done",
                State::Cancelled => "cancelled",
            }
        };
        let part = SharedPart {
            branch: record.branch.clone(),
            commit: record.commit.clone(),
            base_task: record.base_task.clone(),
            state: state.into(),
            summary: record.check.summary.clone(),
            log: record.check.log.clone(),
        };
        let label = part.label();
        let detail = format!(
            "{label}\nShared branch: {}\nCommit: {}\nBase: {}\nFiles: {}\nCheck: {}\nLog: {}\nMerged by: {}\nLanded by: {}",
            record.branch,
            record.commit,
            super::workspace_status::name_for_id(app, &record.base_task),
            record.files.join(", "),
            record.check.summary,
            record.check.log,
            record
                .merged_by
                .keys()
                .map(|id| super::workspace_status::name_for_id(app, id))
                .collect::<Vec<_>>()
                .join(", "),
            record
                .landed_by
                .keys()
                .map(|id| super::workspace_status::name_for_id(app, id))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let index = status.context.iter().position(|context| {
            context.peer.as_deref() == Some(&peer) && context.shared_part.is_none()
        });
        let index = index.unwrap_or_else(|| {
            status.context.push(WorkspaceContext {
                shared_part: None,
                resolve_base: None,
                ignored: false,
                resolve_pending: false,
                peer_landed: false,
                conflict: false,
                told_at: None,
                fingerprint: None,
                told_fingerprint: None,
                tell: false,
                paths: record.files.clone(),
                location: String::new(),
                text: label.into(),
                summary: label.into(),
                full: label.into(),
                detail: String::new(),
                tooltip: String::new(),
                colour: ColourRole::Muted,
                peer_name: Some(super::workspace_status::name_for_id(app, &peer)),
                peer: Some(peer),
                wait: None,
            });
            status.context.len() - 1
        });
        let context = &mut status.context[index];
        context.peer_name = context
            .peer
            .as_ref()
            .map(|peer| super::workspace_status::name_for_id(app, peer));
        context.resolve_base = Some(record.base_task);
        context.resolve_pending = record.state.live();
        if record.state.live() {
            context.ignored = false;
            context.colour = ColourRole::Amber;
            context.summary = format!("{label} · {}", record.branch);
            context.full = context.summary.clone();
        }
        if !context.detail.is_empty() {
            context.detail.push_str("\n\n");
        }
        context.detail.push_str(&detail);
        context.tooltip = context.detail.clone();
        context.shared_part = Some(part);
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u8,
    records: BTreeMap<String, Record>,
}

#[test]
fn shared_part_context_preserves_verified_conflict_flags() {
    let app = super::test_support::app();
    *app.collisions.parts.records.lock().unwrap() = Some(
        serde_json::from_value(serde_json::json!({
            "version":1,"records":{"shared/test":{
                "branch":"shared/test","commit":"abc","base_task":"t1","peer_task":"t2",
                "files":["file.rs"],"created_at":1,"state":"checking",
                "check":{"passed":false,"summary":"","log":""},"merged_by":{},"landed_by":{},
                "delivered_tell_ids":[],"main":"main","revision":1,"lost":false
            }}
        }))
        .unwrap(),
    );
    let mut status = crate::workspace_status::WorkspaceStatus::new("working");
    context(&app, "t1", &mut status);
    assert!(status.context[0].resolve_pending);
    assert!(!status.context[0].conflict);
    status.context[0].conflict = true;
    context(&app, "t1", &mut status);
    assert!(status.context[0].conflict);
}
impl Default for Ledger {
    fn default() -> Self {
        Self {
            version: 1,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    records: Mutex<Option<Ledger>>,
    gate: tokio::sync::Mutex<()>,
    running: AtomicBool,
    next_at: AtomicU64,
    check_terms: Mutex<BTreeMap<String, std::sync::Arc<crate::pty::Terminal>>>,
}

pub(super) fn load(app: &App) -> Result<()> {
    let mut cached = app.collisions.parts.records.lock().unwrap();
    if cached.is_none() {
        let ledger = match std::fs::read(app.dot.join("shared-parts.json")) {
            Ok(bytes) => {
                ensure!(
                    bytes.len() <= 16_000_000,
                    "shared parts store limit reached"
                );
                let ledger: Ledger =
                    serde_json::from_slice(&bytes).context("read shared parts store")?;
                ensure!(
                    ledger.version == 1,
                    "unsupported shared parts store version"
                );
                ledger
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ledger::default(),
            Err(error) => return Err(error.into()),
        };
        *cached = Some(ledger);
    }
    Ok(())
}

fn save(app: &App, record: &Record) -> Result<()> {
    let mut cached = app.collisions.parts.records.lock().unwrap();
    let mut ledger = cached.as_ref().context("shared parts not loaded")?.clone();
    let mut persisted = record.clone();
    if ledger.records.get(&record.branch).is_some_and(|current| {
        current.created_at == record.created_at
            && current.state == State::Cancelled
            && record.state != State::Cancelled
    }) {
        persisted.state = State::Cancelled;
    }
    ledger.records.insert(record.branch.clone(), persisted);
    let value = serde_json::to_value(&ledger)?;
    ensure!(
        serde_json::to_vec(&value)?.len() <= 16_000_000,
        "shared parts store limit reached"
    );
    crate::config::Config::write_document_atomic(&value, &app.dot.join("shared-parts.json"))?;
    *cached = Some(ledger);
    Ok(())
}

fn retain_cancellation(app: &App, record: &mut Record) {
    if all(app).iter().any(|current| {
        current.branch == record.branch
            && current.created_at == record.created_at
            && current.state == State::Cancelled
    }) {
        record.state = State::Cancelled;
    }
}

async fn remove_ref(app: &App, record: &Record) -> Result<()> {
    if record.commit.is_empty() || !git::branch_exists(&app.repo, &record.branch).await {
        return Ok(());
    }
    git::run_git(
        &app.repo,
        &[
            "update-ref",
            "-d",
            &format!("refs/heads/{}", record.branch),
            &record.commit,
        ],
    )
    .await
    .context("Shared branch changed; its ref was kept for inspection")?;
    Ok(())
}

pub(super) fn records(app: &App, task: &str) -> Vec<Record> {
    app.collisions
        .parts
        .records
        .lock()
        .unwrap()
        .as_ref()
        .into_iter()
        .flat_map(|ledger| ledger.records.values())
        .filter(|record| record.belongs_to(task))
        .cloned()
        .collect()
}

fn all(app: &App) -> Vec<Record> {
    app.collisions
        .parts
        .records
        .lock()
        .unwrap()
        .as_ref()
        .into_iter()
        .flat_map(|ledger| ledger.records.values())
        .cloned()
        .collect()
}

fn shared_branch(a: &str, b: &str) -> String {
    if a < b {
        format!("treadle/shared/{a}-{b}")
    } else {
        format!("treadle/shared/{b}-{a}")
    }
}

async fn head(app: &App, branch: &str) -> Result<String> {
    git::run_git(
        &app.repo,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )
    .await
}

async fn remove_worktree(app: &App, path: &std::path::Path) -> Result<()> {
    if path.exists() {
        git::run_git(
            &app.repo,
            &[
                "worktree",
                "remove",
                "--force",
                "--",
                &path.to_string_lossy(),
            ],
        )
        .await?;
    }
    Ok(())
}

fn worktree(app: &App, record: &Record) -> std::path::PathBuf {
    app.dot
        .join("shared-checks")
        .join(record.branch.strip_prefix("treadle/shared/").unwrap())
}

async fn build(app: &App, record: &Record, source: &str, cherry_pick: bool) -> Result<String> {
    let path = worktree(app, record);
    remove_worktree(app, &path).await?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let main = head(app, &record.main).await?;
    git::run_git(
        &app.repo,
        &[
            "worktree",
            "add",
            "--detach",
            "--",
            &path.to_string_lossy(),
            &main,
        ],
    )
    .await?;
    let result = async {
        if cherry_pick {
            let changed = git::run_git(
                &app.repo,
                &[
                    "diff-tree",
                    "--root",
                    "--no-commit-id",
                    "--name-only",
                    "--no-renames",
                    "-r",
                    "-z",
                    source,
                ],
            )
            .await?;
            let paths: Vec<_> = changed
                .split('\0')
                .filter(|path| !path.is_empty())
                .collect();
            ensure!(
                !paths.is_empty()
                    && paths
                        .iter()
                        .all(|path| record.files.iter().any(|file| file == path)),
                "Part commit must change only the overlapping files: {}",
                record.files.join(", ")
            );
            git::run_git(
                &path,
                &["-c", "core.hooksPath=/dev/null", "cherry-pick", source],
            )
            .await
            .context("Part cherry-pick refused; shared branch was not changed")?;
        } else {
            for file in &record.files {
                let literal = format!(":(literal){file}");
                if git::run_git(&app.repo, &["cat-file", "-e", &format!("{source}:{file}")])
                    .await
                    .is_ok()
                {
                    git::run_git(&path, &["checkout", source, "--", &literal]).await?;
                } else {
                    git::run_git(&path, &["rm", "-f", "--ignore-unmatch", "--", &literal]).await?;
                }
            }
            ensure!(git::run_git(&path, &["diff", "--cached", "--quiet"]).await.is_err(), "The base side has no committed overlap changes to extract from main; make a self-contained part commit");
            let title = format!("Part of {}: {}", super::workspace_status::name_for_id(app, &record.base_task), record.files.join(", "));
            git::run_git(
                &path,
                &[
                    "-c",
                    "core.hooksPath=/dev/null",
                    "commit",
                    "--allow-empty",
                    "-m",
                    &title,
                ],
            )
            .await?;
        }
        git::head_sha(&path).await
    }
    .await;
    let removed = remove_worktree(app, &path).await;
    let commit = result?;
    removed?;
    let old = if record.commit.is_empty() {
        String::new()
    } else {
        record.commit.clone()
    };
    git::run_git(
        &app.repo,
        &[
            "update-ref",
            &format!("refs/heads/{}", record.branch),
            &commit,
            &old,
        ],
    )
    .await?;
    Ok(commit)
}

fn failed(record: &mut Record, error: impl std::fmt::Display) {
    record.state = State::NeedsHand;
    record.check.passed = false;
    record.check.summary = error.to_string();
}

pub(super) async fn create(
    app: &Shared,
    base: &str,
    peer: &str,
    files: Vec<String>,
) -> Result<Record> {
    let _gate = app.collisions.parts.gate.lock().await;
    load(app)?;
    let branch = shared_branch(base, peer);
    let previous = all(app).into_iter().find(|record| record.branch == branch);
    if let Some(existing) = &previous {
        if existing.state.live() {
            return Ok(existing.clone());
        }
        if existing.state == State::Cancelled {
            remove_ref(app, existing).await?;
        }
    }
    ensure!(
        !git::branch_exists(&app.repo, &branch).await,
        "Shared branch already exists; inspect it before resolving again"
    );
    let task = app.task(base).map_err(|error| anyhow::anyhow!(error.1))?;
    let main = git::local_branch(&app.repo)
        .or_else(|| task.base_branch.clone())
        .context("main checkout HEAD is detached")?;
    ensure!(
        !files.is_empty()
            && files.iter().all(|file| !file.starts_with('/')
                && !file.split('/').any(|part| part == "..")
                && !file.starts_with(".treadle/")),
        "Invalid shared file list"
    );
    let created_at = now_ms().max(
        previous
            .as_ref()
            .map_or(0, |record| record.created_at.saturating_add(1)),
    );
    let revision = created_at.max(
        previous
            .as_ref()
            .map_or(0, |record| record.revision.saturating_add(1)),
    );
    let mut record = Record {
        branch,
        commit: String::new(),
        base_task: base.into(),
        peer_task: peer.into(),
        files,
        created_at,
        state: State::Checking,
        check: Check::default(),
        merged_by: BTreeMap::new(),
        landed_by: BTreeMap::new(),
        delivered_tell_ids: BTreeSet::new(),
        main,
        revision,
        lost: false,
        fallback_to: None,
    };
    save(app, &record)?;
    let built = async {
        let source = head(
            app,
            task.branch
                .as_deref()
                .context("Base workspace has no branch")?,
        )
        .await?;
        build(app, &record, &source, false).await
    }
    .await;
    match built {
        Ok(commit) => record.commit = commit,
        Err(error) => failed(&mut record, format!("{error:#}")),
    }
    retain_cancellation(app, &mut record);
    save(app, &record)?;
    if record.state == State::Cancelled {
        remove_ref(app, &record).await?;
    }
    drop(_gate);
    schedule(app);
    Ok(record)
}

async fn check(app: &Shared, record: &mut Record) -> Result<()> {
    let path = worktree(app, record);
    remove_worktree(app, &path).await?;
    git::run_git(
        &app.repo,
        &[
            "worktree",
            "add",
            "--detach",
            "--",
            &path.to_string_lossy(),
            &record.commit,
        ],
    )
    .await?;
    let result = async {
        std::fs::create_dir_all(path.join(".treadle"))?;
        let config = app.reload_config().merge;
        let paths: Vec<_> = record.files.iter().map(String::as_str).collect();
        let commands = config.select(&paths, false)?;
        let key = format!("{}#{}", app.repo.display(), record.branch);
        let pool = crate::check_slots::Pool::project(&app.dot);
        let slot = pool
            .acquire_kind(
                key,
                || app.reload_config().checks.max_parallel,
                false,
                crate::workspace_status::CheckKind::Worker,
            )
            .await?;
        let log = app.dot.join("shared-checks").join(format!(
            "{}-{}.log",
            record.branch.strip_prefix("treadle/shared/").unwrap(),
            record.revision
        ));
        record.check.log = log.display().to_string();
        if !commands.is_empty() {
            // Prepared like a new task worktree, so ignored build output exists.
            std::fs::create_dir_all(log.parent().unwrap())?;
            let output = std::fs::File::create(&log)?;
            let terminal = app.terminal_settings.read().unwrap().clone();
            let project = app.reload_config();
            if let Err(error) =
                crate::merge::prepare_checkout(&app.repo, &path, &project, &terminal, &output).await
            {
                return Ok(Check {
                    passed: false,
                    summary: format!("Check checkout setup failed: {error:#}"),
                    log: log.display().to_string(),
                });
            }
        }
        let size = *app.term_size.lock().unwrap();
        let branch = record.branch.clone();
        let publish = |term, _| {
            app.collisions
                .parts
                .check_terms
                .lock()
                .unwrap()
                .insert(branch.clone(), term);
        };
        let report = crate::merge::run_checks(
            &path,
            &config,
            &commands,
            &log,
            slot.path(),
            crate::merge::CheckRunner {
                size,
                settings: app.terminal_settings.clone(),
                publish: &publish,
            },
        )
        .await?;
        let passed = report.passed() && report.reusable;
        let summary = if passed {
            if commands.is_empty() {
                "No project checks apply".into()
            } else {
                format!("{} check(s) passed", commands.len())
            }
        } else {
            report
                .entries
                .iter()
                .filter(|entry| !entry.passed)
                .map(|entry| format!("{}: {}", entry.command, entry.tail))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok::<_, anyhow::Error>(Check {
            passed,
            summary,
            log: report.log,
        })
    }
    .await;
    let removed = remove_worktree(app, &path).await;
    app.collisions
        .parts
        .check_terms
        .lock()
        .unwrap()
        .remove(&record.branch);
    record.check = result?;
    removed?;
    record.state = if record.check.passed {
        State::Ready
    } else {
        State::NeedsHand
    };
    Ok(())
}

pub(super) fn schedule(app: &Shared) {
    if now_ms() < app.collisions.parts.next_at.load(Ordering::Relaxed)
        || app.shutting_down.load(Ordering::Relaxed)
        || app.collisions.parts.running.swap(true, Ordering::AcqRel)
    {
        return;
    }
    app.collisions
        .parts
        .next_at
        .store(now_ms().saturating_add(2_000), Ordering::Relaxed);
    let app = app.clone();
    tokio::spawn(async move {
        struct Running(Shared);
        impl Drop for Running {
            fn drop(&mut self) {
                self.0
                    .collisions
                    .parts
                    .running
                    .store(false, Ordering::Release);
            }
        }
        let _running = Running(app.clone());
        if let Err(error) = cycle(&app).await {
            eprintln!("treadle: shared parts: {error:#}");
        }
    });
}

pub(super) async fn cycle(app: &Shared) -> Result<()> {
    let _gate = app.collisions.parts.gate.lock().await;
    load(app)?;
    for record in all(app)
        .into_iter()
        .filter(|record| matches!(record.state, State::Done | State::Cancelled))
    {
        remove_ref(app, &record).await?;
    }
    for mut record in all(app).into_iter().filter(|record| record.state.live()) {
        let before = record.clone();
        if !record.commit.is_empty() {
            match head(app, &record.branch).await {
                Ok(commit) if commit == record.commit => {}
                _ => {
                    record.lost = true;
                    failed(
                        &mut record,
                        "Shared part lost: branch ref is missing or changed; open the report",
                    );
                    save(app, &record)?;
                    notify(app, &mut record).await?;
                    continue;
                }
            }
        }
        if record.state == State::Checking {
            if let Err(error) = check(app, &mut record).await {
                failed(&mut record, format!("{error:#}"));
            }
            if all(app)
                .iter()
                .any(|current| current.branch == record.branch && current.state == State::Cancelled)
            {
                continue;
            }
            save(app, &record)?;
        }
        ancestry(app, &mut record).await?;
        if record != before {
            save(app, &record)?;
        }
        notify(app, &mut record).await?;
    }
    Ok(())
}

pub(super) fn notice_current(app: &App, notice: &super::collisions::notices::PartNotice) -> bool {
    all(app).iter().any(|record| {
        record.branch == notice.branch
            && record.revision == notice.revision
            && record.state
                == if notice.ready {
                    State::Ready
                } else {
                    State::NeedsHand
                }
    })
}

async fn notify(app: &Shared, record: &mut Record) -> Result<()> {
    use super::collisions::notices::{PartNotice, queue_part};
    let files = record.files.join(", ");
    let messages = match record.state {
        State::Ready => vec![
            (
                record.base_task.clone(),
                record.peer_task.clone(),
                format!(
                    "Merge `{}` into your branch now; it holds {}'s version of {files}. Build on it.",
                    record.branch, record.base_task
                ),
            ),
            (
                record.peer_task.clone(),
                record.base_task.clone(),
                format!(
                    "Merge `{}` into your branch now; it holds {}'s version of {files}. Build on it.",
                    record.branch, record.base_task
                ),
            ),
        ],
        State::NeedsHand => {
            let summary: String = record.check.summary.chars().take(1200).collect();
            let lead_running = app
                .term(super::ROOT)
                .is_some_and(|term| term.exit_code().is_none())
                && app
                    .run_agent(super::ROOT)
                    .is_some_and(|agent| agent != crate::model::Agent::Shell);
            if record.fallback_to.is_none() {
                record.fallback_to = Some(if lead_running {
                    super::ROOT.into()
                } else {
                    record.base_task.clone()
                });
                save(app, record)?;
            }
            if record.fallback_to.as_deref() == Some(super::ROOT) {
                vec![(
                    super::ROOT.into(),
                    record.base_task.clone(),
                    format!(
                        "Shared part {} needs a hand. Workspaces: {} and {}. Files: {files}. Failure: {summary}. Check log: {}. Choose the fallback: ask {} for a self-contained part commit and `treadle land-part <sha> --branch {}`, dispatch a helper to prepare that commit, or ask the user. Keep the part off main.",
                        record.branch,
                        record.base_task,
                        record.peer_task,
                        record.check.log,
                        record.base_task,
                        record.branch
                    ),
                )]
            } else {
                vec![(
                    record.base_task.clone(),
                    record.peer_task.clone(),
                    format!(
                        "Resolve needs your help: make one self-contained commit containing only your changes to {files} that builds and passes checks on main by itself, then run `treadle land-part <sha> --branch {}`. Workspaces: {} and {}. Failure: {summary}. Check log: {}. The shared part stays off main until a workspace lands normally.",
                        record.branch, record.base_task, record.peer_task, record.check.log
                    ),
                )]
            }
        }
        _ => Vec::new(),
    };
    for (host, peer, text) in messages {
        let notice = PartNotice {
            branch: record.branch.clone(),
            revision: record.revision,
            ready: record.state == State::Ready,
        };
        let (id, delivered) = queue_part(app, notice, &host, &peer, text).await?;
        if delivered && record.delivered_tell_ids.insert(id) {
            save(app, record)?;
        }
    }
    Ok(())
}

async fn ancestor(app: &App, a: &str, b: &str) -> bool {
    git::run_git(&app.repo, &["merge-base", "--is-ancestor", a, b])
        .await
        .is_ok()
}

async fn ancestry(app: &Shared, record: &mut Record) -> Result<()> {
    if record.commit.is_empty() || record.lost {
        return Ok(());
    }
    let main = head(app, &record.main).await?;
    for id in [&record.base_task, &record.peer_task] {
        let Ok(task) = app.task(id) else {
            continue;
        };
        let tip = if let Some(branch) = &task.branch {
            head(app, branch).await.ok()
        } else {
            None
        }
        .or_else(|| task.report_git.as_ref().map(|facts| facts.tip_sha.clone()));
        if let Some(tip) = tip {
            if ancestor(app, &record.commit, &tip).await {
                record.merged_by.entry(id.clone()).or_insert(tip.clone());
                if ancestor(app, &tip, &main).await {
                    record.landed_by.entry(id.clone()).or_insert(main.clone());
                }
            }
        }
    }
    let both = record.merged_by.contains_key(&record.base_task)
        && record.merged_by.contains_key(&record.peer_task);
    let other_cancelled = [&record.base_task, &record.peer_task].iter().any(|id| {
        app.task(id).is_ok_and(|task| task.settled) && !record.landed_by.contains_key(*id)
    });
    if both || (other_cancelled && !record.landed_by.is_empty()) {
        record.state = State::Done;
        save(app, record)?;
        git::run_git(
            &app.repo,
            &[
                "update-ref",
                "-d",
                &format!("refs/heads/{}", record.branch),
                &record.commit,
            ],
        )
        .await?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct CancelRequest {
    branch: String,
}

pub(super) async fn cancel(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::extract::Path(task): axum::extract::Path<String>,
    axum::Json(request): axum::Json<CancelRequest>,
) -> super::ApiResult<crate::model::TaskView> {
    load(&app)?;
    let mut record = records(&app, &task)
        .into_iter()
        .find(|record| record.branch == request.branch && record.state.live())
        .ok_or_else(|| super::conflict("Shared part is no longer active"))?;
    record.state = State::Cancelled;
    save(&app, &record)?;
    let term = app
        .collisions
        .parts
        .check_terms
        .lock()
        .unwrap()
        .remove(&record.branch);
    if let Some(term) = term {
        term.kill_and_wait().await;
    }
    remove_ref(&app, &record).await?;
    Ok(axum::Json(app.view(&app.task(&task)?)))
}

#[derive(Deserialize)]
pub(super) struct LandRequest {
    task: String,
    sha: String,
    branch: Option<String>,
}

pub(super) async fn land_part(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::Json(request): axum::Json<LandRequest>,
) -> super::ApiResult<Record> {
    land(&app, &request.task, &request.sha, request.branch.as_deref())
        .await
        .map(axum::Json)
        .map_err(|error| super::conflict(format!("{error:#}")))
}

async fn land(app: &Shared, task: &str, sha: &str, branch: Option<&str>) -> Result<Record> {
    let _gate = app.collisions.parts.gate.lock().await;
    load(app)?;
    ensure!(
        sha.len() >= 7 && sha.len() <= 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Supply a commit SHA"
    );
    let candidates: Vec<_> = all(app)
        .into_iter()
        .filter(|record| {
            record.state == State::NeedsHand
                && !record.lost
                && (record.belongs_to(task) || task == super::ROOT)
                && branch.is_none_or(|branch| record.branch == branch)
        })
        .collect();
    ensure!(
        candidates.len() == 1,
        "Choose one shared part needing a hand with --branch; found {}",
        candidates.len()
    );
    let mut record = candidates.into_iter().next().unwrap();
    let commit = git::run_git(
        &app.repo,
        &["rev-parse", "--verify", &format!("{sha}^{{commit}}")],
    )
    .await?;
    let parents = git::run_git(&app.repo, &["rev-list", "--parents", "-n", "1", &commit]).await?;
    ensure!(
        parents.split_whitespace().count() <= 2,
        "Part must be a single non-merge commit"
    );
    if !record.commit.is_empty() {
        ensure!(
            head(app, &record.branch).await? == record.commit,
            "Shared part lost: ref changed"
        );
    }
    record.commit = build(app, &record, &commit, true).await?;
    record.state = State::Checking;
    record.check = Check::default();
    record.revision = record.revision.saturating_add(1);
    record.fallback_to = None;
    retain_cancellation(app, &mut record);
    save(app, &record)?;
    if record.state == State::Cancelled {
        remove_ref(app, &record).await?;
    }
    drop(_gate);
    schedule(app);
    Ok(record)
}

pub(super) fn preferred<'a>(
    a: &'a TaskRecord,
    b: &'a TaskRecord,
    files: &[String],
    committed: [bool; 2],
) -> &'a TaskRecord {
    let leads = |owner: &TaskRecord, peer: &TaskRecord| {
        !files.is_empty()
            && files.iter().all(|file| {
                crate::path_ownership::matches(&owner.owns, file)
                    && crate::path_ownership::matches(&peer.shares, file)
                    && !crate::path_ownership::matches(&peer.owns, file)
            })
    };
    match (leads(a, b), leads(b, a)) {
        (true, false) => return a,
        (false, true) => return b,
        _ => {}
    }
    let rank = |task: &TaskRecord, committed| {
        (
            committed,
            task.progress().done,
            std::cmp::Reverse(task.dispatched_at.unwrap_or(u64::MAX)),
        )
    };
    if rank(a, committed[0]) >= rank(b, committed[1]) {
        a
    } else {
        b
    }
}

pub(super) async fn base_side(
    app: &Shared,
    host: &str,
    peer: &str,
    files: &[String],
    choice: Option<&str>,
) -> Result<String> {
    let mut a = app.task(host).map_err(|error| anyhow::anyhow!(error.1))?;
    let mut b = app.task(peer).map_err(|error| anyhow::anyhow!(error.1))?;
    ensure!(
        host != peer && a.workspace.is_none() && b.workspace.is_none(),
        "Choose two separate workspaces"
    );
    if let Some(choice) = choice {
        ensure!(
            choice == host || choice == peer,
            "Base must be one of the overlapping workspaces"
        );
        return Ok(choice.into());
    }
    let guests = app.store.lock().unwrap().tasks.clone();
    for side in [&mut a, &mut b] {
        for guest in guests.iter().filter(|task| {
            task.workspace.as_deref() == Some(&side.id)
                && task.review_of.is_none()
                && task.merge_of.is_none()
        }) {
            side.owns.extend(guest.owns.clone());
            side.shares.extend(guest.shares.clone());
            side.steps.extend(guest.steps.clone());
        }
    }
    let mut committed = [false; 2];
    for (i, task) in [&a, &b].into_iter().enumerate() {
        if let Some(branch) = &task.branch {
            let base = task.base_branch.as_deref().unwrap_or("main");
            let range = format!("refs/heads/{base}...refs/heads/{branch}");
            let mut args = vec!["diff", "--name-only", &range, "--"];
            args.extend(files.iter().map(String::as_str));
            committed[i] = git::run_git(&app.repo, &args)
                .await
                .is_ok_and(|paths| !paths.is_empty());
        }
    }
    Ok(preferred(&a, &b, files, committed).id.clone())
}

#[cfg(test)]
#[path = "merges/part_tests.rs"]
mod tests;
