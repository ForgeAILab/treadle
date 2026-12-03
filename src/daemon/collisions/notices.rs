use super::{Host, Mode, Overlap, Risk, Shared, Snapshot};
use crate::daemon::{lifecycle, tell};
use crate::model::{Agent, TaskRecord, TaskStatus, now_ms};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const MAX_LEDGER: usize = 16_000_000;
mod actions;
mod manual;
pub(super) use actions::{ignore, resolve};
pub(super) use manual::tell_pair;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Region {
    path: String,
    function: Option<String>,
}

impl Region {
    fn key(&self) -> String {
        serde_json::to_string(&(&self.path, &self.function)).unwrap()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Pending,
    Reserved,
    Delivered,
    Steered,
    Queued,
    Held,
    Unverified,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Message {
    #[serde(default)]
    fingerprint: Option<String>,
    #[serde(default)]
    part: Option<PartNotice>,
    #[serde(default)]
    resolve: bool,
    host: String,
    peer: String,
    regions: Vec<Region>,
    text: String,
    at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivered_at: Option<u64>,
    state: State,
    recipient: Option<String>,
    attempts: u32,
    retry_at: u64,
    reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::daemon) struct PartNotice {
    pub branch: String,
    pub revision: u64,
    pub ready: bool,
}

pub(in crate::daemon) async fn queue_part(
    app: &Shared,
    notice: PartNotice,
    host: &str,
    peer: &str,
    text: String,
) -> Result<(String, bool)> {
    ensure!(
        text.len() <= 16_000,
        "Shared part message exceeds the delivery limit; open the report"
    );
    let key = format!(
        "shared:{}:{}:{}:{host}",
        notice.branch,
        notice.revision,
        if notice.ready { "ready" } else { "failed" }
    );
    let receipt = key.clone();
    let host = host.to_owned();
    let peer = peer.to_owned();
    let delivered = app
        .collisions
        .notices
        .transaction(path(app), move |journal| {
            let changed = !journal.messages.contains_key(&receipt);
            let message = journal.messages.entry(receipt).or_insert(Message {
                fingerprint: None,
                part: Some(notice),
                resolve: false,
                host,
                peer,
                regions: Vec::new(),
                text,
                at: now_ms(),
                delivered_at: None,
                state: State::Pending,
                recipient: None,
                attempts: 0,
                retry_at: 0,
                reason: None,
            });
            Ok((
                matches!(
                    message.state,
                    State::Delivered | State::Steered | State::Queued
                ),
                changed,
            ))
        })
        .await?;
    schedule(app);
    Ok((key, delivered))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u8,
    touches: BTreeMap<String, BTreeMap<String, u64>>,
    seen: BTreeMap<String, [String; 2]>,
    messages: BTreeMap<String, Message>,
    #[serde(default)]
    pairs: BTreeMap<String, actions::PairContext>,
    #[serde(default)]
    ignored: BTreeMap<String, actions::Ignore>,
    #[serde(default)]
    told: BTreeMap<String, String>,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            version: 1,
            touches: BTreeMap::new(),
            seen: BTreeMap::new(),
            messages: BTreeMap::new(),
            pairs: BTreeMap::new(),
            ignored: BTreeMap::new(),
            told: BTreeMap::new(),
        }
    }
}

#[derive(Default)]
struct Stored {
    journal: Option<Journal>,
    problem: Option<String>,
}

#[derive(Default)]
pub(super) struct Notices {
    stored: Arc<tokio::sync::Mutex<Stored>>,
    choices: Arc<std::sync::RwLock<BTreeMap<String, (bool, bool)>>>,
    running: AtomicBool,
}

impl Notices {
    pub(super) fn fingerprints(&self, host: &str, peer: &str) -> (Option<String>, Option<String>) {
        let Ok(stored) = self.stored.try_lock() else {
            return (None, None);
        };
        let Some(journal) = &stored.journal else {
            return (None, None);
        };
        (
            journal
                .pairs
                .get(&actions::pair_key(host, peer))
                .map(manual::fingerprint),
            journal.told.get(&actions::direction(host, peer)).cloned(),
        )
    }
    pub(super) fn base(&self, host: &str, peer: &str) -> Option<String> {
        let stored = self.stored.try_lock().ok()?;
        let journal = stored.journal.as_ref()?;
        let key = if host < peer {
            actions::direction(host, peer)
        } else {
            actions::direction(peer, host)
        };
        journal.pairs.get(&key)?.base.clone()
    }
    pub(super) fn choices(&self, host: &str, peer: &str) -> (bool, bool) {
        self.choices
            .read()
            .unwrap()
            .get(&actions::direction(host, peer))
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn pending_resolves(&self, host: &str) -> Vec<(String, Vec<String>)> {
        let Ok(stored) = self.stored.try_lock() else {
            return Vec::new();
        };
        stored
            .journal
            .as_ref()
            .into_iter()
            .flat_map(|journal| journal.messages.values())
            .filter(|message| {
                message.resolve && message.host == host && self.choices(host, &message.peer).1
            })
            .map(|message| {
                (
                    message.peer.clone(),
                    message
                        .regions
                        .iter()
                        .map(|region| region.path.clone())
                        .collect(),
                )
            })
            .collect()
    }
    pub(super) fn told_at(&self, host: &str, peer: &str) -> Option<u64> {
        let stored = self.stored.try_lock().ok()?;
        if stored.problem.is_some() {
            return None;
        }
        stored
            .journal
            .as_ref()?
            .messages
            .values()
            .filter(|message| {
                message.part.is_none()
                    && message.fingerprint.is_some()
                    && message.host == host
                    && message.peer == peer
                    && matches!(
                        message.state,
                        State::Delivered | State::Steered | State::Queued
                    )
            })
            .filter_map(|message| message.delivered_at)
            .max()
    }

    async fn transaction<T: Send + 'static>(
        &self,
        path: PathBuf,
        op: impl FnOnce(&mut Journal) -> Result<(T, bool)> + Send + 'static,
    ) -> Result<T> {
        let mut stored = self.stored.clone().lock_owned().await;
        let choices = self.choices.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(problem) = &stored.problem {
                bail!("{problem}");
            }
            let result = (|| {
                if stored.journal.is_none() {
                    use std::io::Read;
                    let journal = match std::fs::File::open(&path) {
                        Ok(file) => {
                            let mut bytes = Vec::new();
                            file.take(MAX_LEDGER as u64 + 1).read_to_end(&mut bytes)?;
                            ensure!(
                                bytes.len() <= MAX_LEDGER,
                                "collision receipt journal limit reached"
                            );
                            let journal: Journal = serde_json::from_slice(&bytes)?;
                            ensure!(
                                journal.version == 1,
                                "unsupported collision receipt journal version"
                            );
                            journal
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            Journal::default()
                        }
                        Err(error) => return Err(error.into()),
                    };
                    stored.journal = Some(journal);
                }
                let journal = stored.journal.as_mut().unwrap();
                let (output, changed) = op(journal)?;
                if changed {
                    let value = serde_json::to_value(&*journal)?;
                    ensure!(
                        serde_json::to_vec(&value)?.len() <= MAX_LEDGER,
                        "collision receipt journal limit reached"
                    );
                    std::fs::create_dir_all(
                        path.parent().context("collision journal has no parent")?,
                    )?;
                    crate::config::Config::write_document_atomic(&value, &path)?;
                }
                let mut projection: BTreeMap<String, (bool, bool)> = journal
                    .ignored
                    .keys()
                    .map(|key| (key.clone(), (true, false)))
                    .collect();
                for message in journal.messages.values().filter(|message| message.resolve) {
                    let pending = !matches!(
                        message.state,
                        State::Delivered | State::Steered | State::Queued | State::Cancelled
                    );
                    projection
                        .entry(actions::direction(&message.host, &message.peer))
                        .or_default()
                        .1 = pending;
                }
                *choices.write().unwrap() = projection;
                Ok(output)
            })();
            if let Err(error) = &result {
                let problem = format!("Collision messages unavailable: {error}");
                eprintln!("treadle: {problem}");
                stored.problem = Some(problem);
            }
            result
        })
        .await?
    }
}

fn path(app: &Shared) -> PathBuf {
    app.dot.join("collision-receipts.json")
}

pub(super) async fn observe_snapshot(
    app: &Shared,
    host: &Host,
    snapshot: &Snapshot,
    at: u64,
) -> Result<()> {
    let id = host.id.clone();
    let regions: BTreeSet<_> = snapshot
        .regions()
        .into_iter()
        .map(|(path, function)| Region { path, function }.key())
        .collect();
    app.collisions
        .notices
        .transaction(path(app), move |journal| {
            let touches = journal.touches.entry(id).or_default();
            let before = touches.len();
            touches.retain(|key, _| regions.contains(key));
            let mut changed = touches.len() != before;
            for region in regions {
                if let std::collections::btree_map::Entry::Vacant(entry) = touches.entry(region) {
                    entry.insert(at);
                    changed = true;
                }
            }
            Ok(((), changed))
        })
        .await
}

fn regions(overlap: &Overlap) -> Vec<Region> {
    let paths: BTreeSet<_> = overlap
        .left
        .iter()
        .map(|place| place.path.clone())
        .collect();
    let mut result = Vec::new();
    for path in paths {
        let a: BTreeSet<_> = overlap
            .left
            .iter()
            .filter(|place| place.path == path)
            .filter_map(|place| place.function.clone())
            .collect();
        let b: BTreeSet<_> = overlap
            .right
            .iter()
            .filter(|place| place.path == path)
            .filter_map(|place| place.function.clone())
            .collect();
        let functions: Vec<_> = a.union(&b).cloned().collect();
        if functions.is_empty() {
            result.push(Region {
                path,
                function: None,
            });
        } else {
            result.extend(functions.into_iter().map(|function| Region {
                path: path.clone(),
                function: Some(function),
            }));
        }
    }
    result
}

pub(super) async fn observe_pair(
    app: &Shared,
    left: &Host,
    right: &Host,
    a: &Snapshot,
    b: &Snapshot,
    overlap: &Overlap,
    at: u64,
    mode: Mode,
) -> Result<()> {
    queue_pair(
        app,
        left,
        right,
        [(a.key.head.clone(), a.dirty), (b.key.head.clone(), b.dirty)],
        overlap,
        at,
        mode,
    )
    .await
}

pub(super) async fn refresh_base(
    app: &Shared,
    left: &Host,
    right: &Host,
    overlap: &Overlap,
) -> Result<()> {
    let files: Vec<_> = regions(overlap)
        .into_iter()
        .map(|region| region.path)
        .collect();
    let base = crate::daemon::parts::base_side(app, &left.id, &right.id, &files, None)
        .await
        .ok();
    let key = if left.id < right.id {
        actions::direction(&left.id, &right.id)
    } else {
        actions::direction(&right.id, &left.id)
    };
    app.collisions
        .notices
        .transaction(path(app), move |journal| {
            let changed = if let Some(pair) = journal.pairs.get_mut(&key) {
                let changed = pair.base != base;
                pair.base = base;
                changed
            } else {
                false
            };
            Ok(((), changed))
        })
        .await
}

async fn queue_pair(
    app: &Shared,
    left: &Host,
    right: &Host,
    _versions: [(String, bool); 2],
    overlap: &Overlap,
    _at: u64,
    mode: Mode,
) -> Result<()> {
    if mode == Mode::Off {
        return Ok(());
    }
    let left = left.clone();
    let right = right.clone();
    let overlap = overlap.clone();
    let regions = regions(&overlap);
    let files: Vec<_> = regions.iter().map(|region| region.path.clone()).collect();
    let base = crate::daemon::parts::base_side(app, &left.id, &right.id, &files, None)
        .await
        .ok();
    app.collisions
        .notices
        .transaction(path(app), move |journal| {
            let changed =
                actions::observe(journal, &left.id, &right.id, &regions, overlap.risk, base);
            Ok(((), changed))
        })
        .await
}

fn active(task: &TaskRecord) -> bool {
    task.dispatched_at.is_some()
        && !task.settled
        && !task
            .merge
            .as_ref()
            .is_some_and(|merge| merge.state == crate::merge::State::Merged)
}

fn recipient(app: &Shared, host: &str, regions: &[Region]) -> Option<String> {
    if host == crate::daemon::ROOT {
        return app
            .term(host)
            .filter(|term| term.exit_code().is_none())
            .filter(|_| {
                app.run(host)
                    .is_ok_and(|run| !run.hibernated && !run.paused && !run.stopped)
            })
            .filter(|term| app.blocking_prompt(host, term).is_none())
            .map(|_| host.to_owned());
    }
    let tasks = app.store.lock().unwrap().tasks.clone();
    let mut candidates: Vec<_> = tasks
        .iter()
        .filter(|task| task.id == host || task.workspace.as_deref() == Some(host))
        .filter(|task| !task.settled && task.review_of.is_none() && task.merge_of.is_none())
        .collect();
    let owners: Vec<_> = candidates
        .iter()
        .filter(|task| {
            !regions.is_empty()
                && regions
                    .iter()
                    .all(|region| crate::path_ownership::matches(&task.owns, &region.path))
        })
        .map(|task| task.id.clone())
        .collect();
    let preferred = if owners.len() == 1 {
        owners[0].clone()
    } else {
        host.to_owned()
    };
    candidates.sort_by_key(|task| {
        (
            task.id != preferred,
            std::cmp::Reverse(task.run.started_at.unwrap_or(task.created_at)),
        )
    });
    candidates.into_iter().find_map(|task| {
        let agent = task.agent.filter(|agent| *agent != Agent::Shell)?;
        if task.run.hibernated
            || task.run.paused
            || task.run.stopped
            || app.compacting.lock().unwrap().contains(&task.id)
        {
            return None;
        }
        let term = app
            .term(&task.id)
            .filter(|term| term.exit_code().is_none())?;
        if app.blocking_prompt(&task.id, &term).is_some()
            || matches!(
                app.live_status(&task.id, Some(agent), Some(&term)),
                TaskStatus::Waiting | TaskStatus::Stuck
            )
        {
            return None;
        }
        Some(task.id.clone())
    })
}

enum Current {
    Yes,
    No,
    Pending,
}

fn current(app: &Shared, message: &Message, journal: &Journal) -> Current {
    if let Some(part) = &message.part {
        return if crate::daemon::parts::notice_current(app, part) {
            Current::Yes
        } else {
            Current::No
        };
    }
    if message.resolve {
        return actions::current(app, message);
    }
    manual::current(app, message, journal)
}

struct Running(Shared);
impl Drop for Running {
    fn drop(&mut self) {
        self.0
            .collisions
            .notices
            .running
            .store(false, Ordering::Release);
    }
}

pub(super) fn schedule(app: &Shared) {
    if app.shutting_down.load(Ordering::Relaxed) {
        return;
    }
    let notices = &app.collisions.notices;
    let needed = notices.stored.try_lock().ok().is_some_and(|stored| {
        stored.problem.is_none()
            && stored.journal.as_ref().is_none_or(|journal| {
                journal
                    .messages
                    .values()
                    .any(|message| message.state == State::Pending)
            })
    });
    if !needed
        || notices
            .running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let app = app.clone();
    let running = Running(app.clone());
    tokio::spawn(async move {
        let _running = running;
        let _ = deliver_next(&app, now_ms()).await;
    });
}

fn outcome(state: tell::DeliveryState, reused: bool) -> State {
    if reused {
        return State::Unverified;
    }
    match state {
        tell::DeliveryState::Delivered => State::Delivered,
        tell::DeliveryState::Steered => State::Steered,
        tell::DeliveryState::Queued => State::Queued,
        tell::DeliveryState::Held => State::Held,
        tell::DeliveryState::Unverified | tell::DeliveryState::Failed => State::Unverified,
    }
}

pub(in crate::daemon) async fn deliver_next(app: &Shared, now: u64) -> Result<()> {
    let retained: BTreeSet<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .map(|task| task.id.clone())
        .collect();
    let candidates = app
        .collisions
        .notices
        .transaction(path(app), move |journal| {
            let before = (
                journal.messages.len(),
                journal.seen.len(),
                journal.touches.len(),
                journal.pairs.len(),
                journal.ignored.len(),
            );
            journal.messages.retain(|_, message| {
                message.part.is_some()
                    || (retained.contains(&message.host) && retained.contains(&message.peer))
            });
            journal
                .seen
                .retain(|_, pair| pair.iter().all(|id| retained.contains(id)));
            journal.touches.retain(|id, _| retained.contains(id));
            let retained_pair = |key: &String| {
                serde_json::from_str::<(String, String)>(key)
                    .ok()
                    .is_some_and(|(a, b)| retained.contains(&a) && retained.contains(&b))
            };
            journal.pairs.retain(|key, _| retained_pair(key));
            journal.ignored.retain(|key, _| retained_pair(key));
            let changed = before
                != (
                    journal.messages.len(),
                    journal.seen.len(),
                    journal.touches.len(),
                    journal.pairs.len(),
                    journal.ignored.len(),
                );
            let messages: Vec<_> = journal
                .messages
                .iter()
                .filter(|(_, message)| message.state == State::Pending && message.retry_at <= now)
                .map(|(key, message)| (key.clone(), message.clone()))
                .collect();
            Ok((messages, changed))
        })
        .await?;
    for (key, message) in candidates {
        let journal = app.collisions.notices.stored.lock().await;
        let state = current(app, &message, journal.journal.as_ref().unwrap());
        drop(journal);
        if matches!(state, Current::No) {
            let key = key.clone();
            app.collisions
                .notices
                .transaction(path(app), move |journal| {
                    if let Some(message) = journal.messages.get_mut(&key) {
                        message.state = State::Cancelled;
                    }
                    Ok(((), true))
                })
                .await?;
            continue;
        }
        if matches!(state, Current::Pending) {
            continue;
        }
        let Some(id) = recipient(app, &message.host, &message.regions) else {
            continue;
        };
        let owner =
            lifecycle::owner_lifecycle(app, &id).map_err(|error| anyhow::anyhow!(error.1))?;
        let _owner = match owner.as_ref().map(|owner| owner.try_lock()) {
            Some(Ok(guard)) => Some(guard),
            Some(Err(_)) => continue,
            None => None,
        };
        let Ok(_task) = app.lifecycle(&id).try_lock_owned() else {
            continue;
        };
        if app
            .run(&id)
            .map_err(|error| anyhow::anyhow!(error.1))?
            .hibernated
        {
            continue;
        }
        let receipt = key.clone();
        let target = id.clone();
        let reserved = app
            .collisions
            .notices
            .transaction(path(app), move |journal| {
                let Some(message) = journal
                    .messages
                    .get_mut(&receipt)
                    .filter(|message| message.state == State::Pending)
                else {
                    return Ok((false, false));
                };
                message.state = State::Reserved;
                message.recipient = Some(target);
                message.attempts = message.attempts.saturating_add(1);
                Ok((true, true))
            })
            .await?;
        if !reserved {
            continue;
        }
        let stored = app.collisions.notices.stored.lock().await;
        let recheck = current(app, &message, stored.journal.as_ref().unwrap());
        drop(stored);
        match recheck {
            Current::Yes => {}
            Current::No => {
                finish(app, key, State::Cancelled, None, now).await?;
                return Ok(());
            }
            Current::Pending => {
                finish(
                    app,
                    key,
                    State::Pending,
                    Some("Overlap is being rechecked; nothing was typed".into()),
                    now,
                )
                .await?;
                return Ok(());
            }
        }
        let request = tell::Request {
            sender: None,
            text: message.text.clone(),
            now: false,
            timeout: 5,
        };
        let require_idle = message.resolve;
        let result = tell::deliver_locked(
            app,
            &id,
            &request,
            tokio::time::Instant::now() + Duration::from_secs(request.timeout),
            require_idle,
        )
        .await;
        let report = result.unwrap_or_else(|error| tell::Report::failed(error.to_string()));
        tell::remember(app, &id, &request, &report);
        if report.state == tell::DeliveryState::Failed {
            crate::daemon::merges::delivery::failed(
                app,
                &id,
                &id,
                &request,
                crate::model::DeliveryPurpose::Collision { key: key.clone() },
                &report,
            )?;
            // The saved delivery now owns retries; the notice must not send in parallel.
            finish(app, key, State::Reserved, report.reason, now).await?;
        } else {
            finish(
                app,
                key,
                outcome(report.state, report.reused()),
                report.reason,
                now,
            )
            .await?;
        }
        return Ok(());
    }
    Ok(())
}

pub(in crate::daemon) async fn retry_current(app: &Shared, key: &str) -> Result<Option<bool>> {
    app.collisions
        .notices
        .transaction(path(app), |_journal| Ok(((), false)))
        .await?;
    let stored = app.collisions.notices.stored.lock().await;
    let journal = stored.journal.as_ref().unwrap();
    Ok(
        match journal
            .messages
            .get(key)
            .map(|message| current(app, message, journal))
        {
            Some(Current::Yes) => Some(true),
            Some(Current::Pending) => None,
            _ => Some(false),
        },
    )
}

pub(in crate::daemon) async fn retry_finished(
    app: &Shared,
    key: &str,
    report: &tell::Report,
) -> Result<()> {
    finish(
        app,
        key.into(),
        outcome(report.state, report.reused()),
        report.reason.clone(),
        now_ms(),
    )
    .await
}

async fn finish(
    app: &Shared,
    key: String,
    state: State,
    reason: Option<String>,
    now: u64,
) -> Result<()> {
    app.collisions
        .notices
        .transaction(path(app), move |journal| {
            if let Some(message) = journal.messages.get_mut(&key) {
                message.state = state;
                message.reason = reason;
                if matches!(state, State::Delivered | State::Steered | State::Queued) {
                    message.delivered_at = Some(now_ms());
                }
                if state == State::Pending {
                    message.retry_at = now.saturating_add(
                        (2_000_u64.saturating_mul(1_u64 << message.attempts.min(4))).min(30_000),
                    );
                }
            }
            Ok(((), true))
        })
        .await
}

#[cfg(test)]
mod tests;
