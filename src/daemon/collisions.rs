use super::{ROOT, Shared};
use crate::collisions::{
    Config, Mode,
    detect::{self, Key, Location, Overlap, Risk, Snapshot},
};
use crate::model::{TaskRecord, now_ms};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub(super) mod notices;
mod stamp;

const POLL: u64 = 2_000;
const DEBOUNCE: u64 = 1_000;
const MAX_DEBOUNCE: u64 = 5_000;
const MAX_SNAPSHOTS: usize = 128;
const MAX_BYTES: usize = 64_000_000;
const MAX_PAIRS: usize = 512;
const MAX_REASONS: usize = 3;
type Pair = (String, String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Host {
    pub id: String,
    pub title: String,
    pub branch: String,
    pub base: String,
    pub path: PathBuf,
    pub dispatched_at: u64,
}

fn hosts(tasks: &[TaskRecord]) -> Vec<Host> {
    let mut selected = Vec::new();
    let mut seen = BTreeSet::new();
    for task in tasks {
        if task.id == ROOT
            || task.settled
            || task.workspace.is_some()
            || task.review_of.is_some()
            || task.merge_of.is_some()
            || task
                .merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Merged)
        {
            continue;
        }
        let (Some(dispatched_at), Some(path), Some(branch), Some(base)) = (
            task.dispatched_at,
            task.worktree.as_ref(),
            task.branch.as_ref(),
            task.base_branch.as_ref(),
        ) else {
            continue;
        };
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical.clone()) {
            continue;
        }
        selected.push(Host {
            id: task.id.clone(),
            title: task.title.clone(),
            branch: branch.clone(),
            base: base.clone(),
            path: canonical,
            dispatched_at,
        });
    }
    selected.sort_by(|a, b| a.id.cmp(&b.id));
    selected
}

#[derive(Clone, Debug)]
pub(super) struct Observation {
    pub peer: Host,
    pub own: Vec<Location>,
    pub other: Vec<Location>,
    pub risk: Option<Risk>,
    pub problem: Option<String>,
    pub head: String,
    pub dirty: bool,
    pub paths: Vec<String>,
}

#[derive(Clone)]
struct Pending {
    key: Key,
    first: u64,
    changed: u64,
}

#[derive(Default)]
struct Workspace {
    key: Option<Key>,
    stamp: Option<stamp::WorktreeStamp>,
    snapshot: Option<Arc<Snapshot>>,
    files: BTreeSet<String>,
    pending: Option<Pending>,
    error: Option<String>,
    retry_at: u64,
    used: u64,
    checked_at: u64,
    dirty: bool,
}

#[derive(Clone)]
struct ResultPair {
    keys: (Key, Key),
    overlap: Option<Overlap>,
    error: Option<String>,
    at: u64,
    bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Probes(usize),
    Pairs(usize, usize),
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Stats {
    pub probes: u64,
    pub git_probes: u64,
    pub captures: u64,
    pub pairs: u64,
}

#[derive(Default)]
struct Inner {
    config: Config,
    hosts: Vec<Host>,
    epoch: u64,
    next_scan: u64,
    round_at: u64,
    phase: Phase,
    workspaces: BTreeMap<String, Workspace>,
    pairs: BTreeMap<Pair, (u64, Arc<ResultPair>)>,
    reasons: BTreeMap<String, BTreeMap<String, ResultPair>>,
    stats: Stats,
}

#[derive(Default)]
pub(super) struct Cache {
    pub(super) parts: super::parts::Cache,
    inner: Mutex<Inner>,
    running: AtomicBool,
    job: Mutex<Option<tokio::task::JoinHandle<()>>>,
    notices: notices::Notices,
}

enum Job {
    Probe(Host),
    Pair(Host, Host),
    Yield,
}

struct Running(Shared);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.collisions.running.store(false, Ordering::Release);
    }
}

impl Inner {
    fn sync(&mut self, config: Config, hosts: Vec<Host>) -> bool {
        if self.config == config && self.hosts == hosts {
            return false;
        }
        self.config = config;
        self.hosts = hosts;
        self.epoch = self.epoch.wrapping_add(1);
        self.phase = Phase::Idle;
        self.next_scan = 0;
        self.pairs.clear();
        self.reasons.clear();
        self.workspaces.clear();
        true
    }

    fn next(&mut self, now: u64) -> Option<Job> {
        if self.config.mode == Mode::Off || self.hosts.len() < 2 {
            return None;
        }
        let mut scanned = 0;
        loop {
            match self.phase {
                Phase::Idle => {
                    if now < self.next_scan {
                        return None;
                    }
                    self.next_scan = now.saturating_add(POLL);
                    self.round_at = now;
                    self.phase = Phase::Probes(0);
                }
                Phase::Probes(index) => {
                    if let Some(host) = self.hosts.get(index) {
                        let host = host.clone();
                        self.phase = Phase::Probes(index + 1);
                        return Some(Job::Probe(host));
                    }
                    self.phase = Phase::Pairs(0, 1);
                }
                Phase::Pairs(a, b) => {
                    if scanned >= 256 {
                        return Some(Job::Yield);
                    }
                    scanned += 1;
                    if a + 1 >= self.hosts.len() {
                        self.phase = Phase::Idle;
                        return None;
                    }
                    if b >= self.hosts.len() {
                        self.phase = Phase::Pairs(a + 1, a + 2);
                        continue;
                    }
                    self.phase = Phase::Pairs(a, b + 1);
                    let left = &self.hosts[a];
                    let right = &self.hosts[b];
                    let (Some(x), Some(y)) = (
                        self.workspaces.get(&left.id),
                        self.workspaces.get(&right.id),
                    ) else {
                        continue;
                    };
                    if x.pending.is_some()
                        || y.pending.is_some()
                        || x.error.is_some()
                        || y.error.is_some()
                        || x.files.is_disjoint(&y.files)
                    {
                        continue;
                    }
                    return Some(Job::Pair(left.clone(), right.clone()));
                }
            }
        }
    }

    fn trim(&mut self, max_snapshots: usize, max_bytes: usize) {
        loop {
            let count = self
                .workspaces
                .values()
                .filter(|entry| entry.snapshot.is_some())
                .count();
            let bytes: usize = self
                .workspaces
                .values()
                .filter_map(|entry| entry.snapshot.as_ref())
                .map(|snapshot| snapshot.bytes)
                .sum();
            if count <= max_snapshots && bytes <= max_bytes {
                break;
            }
            let Some(oldest) = self
                .workspaces
                .iter()
                .filter(|(_, entry)| entry.snapshot.is_some())
                .min_by_key(|(id, entry)| (entry.used, *id))
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.workspaces.get_mut(&oldest).unwrap().snapshot = None;
        }
        let snapshots_bytes: usize = self
            .workspaces
            .values()
            .filter_map(|entry| entry.snapshot.as_ref())
            .map(|snapshot| snapshot.bytes)
            .sum();
        while self.pairs.len() > MAX_PAIRS
            || snapshots_bytes
                + self
                    .pairs
                    .values()
                    .map(|(_, pair)| pair.bytes)
                    .sum::<usize>()
                > max_bytes
        {
            if self.pairs.is_empty() {
                break;
            }
            let key = self
                .pairs
                .iter()
                .min_by_key(|(key, (used, _))| (*used, *key))
                .unwrap()
                .0
                .clone();
            self.pairs.remove(&key);
        }
    }

    fn remember(&mut self, pair: &Pair, result: Arc<ResultPair>, now: u64) {
        let hosts = &self.hosts;
        for (id, peer) in [(&pair.0, &pair.1), (&pair.1, &pair.0)] {
            let reasons = self.reasons.entry(id.clone()).or_default();
            if result.overlap.is_some() {
                reasons.insert(
                    peer.clone(),
                    ResultPair {
                        bytes: 0,
                        keys: result.keys.clone(),
                        error: result.error.clone(),
                        at: result.at,
                        overlap: result.overlap.as_ref().map(|overlap| Overlap {
                            risk: overlap.risk,
                            left: overlap.left.iter().take(4).cloned().collect(),
                            right: overlap.right.iter().take(4).cloned().collect(),
                        }),
                    },
                );
            } else {
                reasons.remove(peer);
            }
            if reasons.len() > MAX_REASONS {
                let worst = reasons
                    .iter()
                    .max_by_key(|(id, result)| {
                        (
                            risk_order(result.overlap.as_ref().map(|o| o.risk)),
                            hosts
                                .iter()
                                .find(|host| host.id.as_str() == id.as_str())
                                .map_or(u64::MAX, |host| host.dispatched_at),
                            *id,
                        )
                    })
                    .unwrap()
                    .0
                    .clone();
                reasons.remove(&worst);
            }
        }
        self.pairs.insert(pair.clone(), (now, result));
        self.trim(MAX_SNAPSHOTS, MAX_BYTES);
    }

    fn prune_resolved(&mut self) {
        for (id, reasons) in &mut self.reasons {
            reasons.retain(|peer, _| {
                let (Some(a), Some(b)) = (self.workspaces.get(id), self.workspaces.get(peer))
                else {
                    return false;
                };
                a.pending.is_some()
                    || b.pending.is_some()
                    || a.error.is_some()
                    || b.error.is_some()
                    || !a.files.is_disjoint(&b.files)
            });
        }
    }
}

fn pair_bytes(pair: &ResultPair) -> usize {
    pair.overlap.as_ref().map_or(0, |overlap| {
        (overlap.left.capacity() + overlap.right.capacity()) * std::mem::size_of::<Location>()
            + overlap
                .left
                .iter()
                .chain(&overlap.right)
                .map(|location| {
                    location.path.capacity()
                        + location.function.as_ref().map_or(0, String::capacity)
                        + location.summary.capacity()
                })
                .sum::<usize>()
    })
}

fn risk_order(risk: Option<Risk>) -> u8 {
    match risk {
        Some(Risk::MergeTree) => 0,
        Some(Risk::Hunks) => 1,
        Some(Risk::Clean) => 2,
        Some(Risk::Unknown) | None => 3,
    }
}

impl Cache {
    #[cfg(test)]
    pub(super) fn notices_reset_for_test(&mut self) {
        self.notices = notices::Notices::default();
    }
    pub(super) fn base(&self, host: &str, peer: &str) -> Option<String> {
        self.notices.base(host, peer)
    }
    pub(super) fn pending_resolves(&self, host: &str) -> Vec<(String, Vec<String>)> {
        self.notices.pending_resolves(host)
    }
    pub(super) fn choices(&self, host: &str, peer: &str) -> (bool, bool) {
        self.notices.choices(host, peer)
    }
    pub(super) fn told_at(&self, host: &str, peer: &str) -> Option<u64> {
        self.notices.told_at(host, peer)
    }
    pub(super) fn fingerprints(&self, host: &str, peer: &str) -> (Option<String>, Option<String>) {
        self.notices.fingerprints(host, peer)
    }
    pub(super) fn stop(&self) {
        if let Some(job) = self.job.lock().unwrap().take() {
            job.abort();
        }
        let mut inner = self.inner.lock().unwrap();
        inner.epoch = inner.epoch.wrapping_add(1);
        inner.workspaces.clear();
        inner.hosts.clear();
        inner.pairs.clear();
        inner.reasons.clear();
        inner.phase = Phase::Idle;
    }
    pub(super) fn observations(&self, id: &str, now: u64) -> Vec<Observation> {
        let inner = self.inner.lock().unwrap();
        if inner.config.mode == Mode::Off || inner.hosts.len() < 2 {
            return Vec::new();
        }
        let mut result = Vec::new();
        let mut records: BTreeMap<String, &ResultPair> = inner
            .reasons
            .get(id)
            .into_iter()
            .flatten()
            .map(|(peer, record)| (peer.clone(), record))
            .collect();
        for ((left, right), (_, record)) in &inner.pairs {
            if left == id {
                records.insert(right.clone(), record.as_ref());
            } else if right == id {
                records.insert(left.clone(), record.as_ref());
            }
        }
        for (peer, record) in &records {
            let Some(host) = inner.hosts.iter().find(|host| &host.id == peer) else {
                continue;
            };
            let (Some(own), Some(other)) = (inner.workspaces.get(id), inner.workspaces.get(peer))
            else {
                continue;
            };
            if own.pending.is_none()
                && other.pending.is_none()
                && own.error.is_none()
                && other.error.is_none()
                && own.files.is_disjoint(&other.files)
            {
                continue;
            }
            let Some(overlap) = &record.overlap else {
                continue;
            };
            let (own_key, peer_key) = if id < peer.as_str() {
                (&record.keys.0, &record.keys.1)
            } else {
                (&record.keys.1, &record.keys.0)
            };
            let fresh = own.pending.is_none()
                && other.pending.is_none()
                && own.error.is_none()
                && other.error.is_none()
                && own.key.as_ref() == Some(own_key)
                && other.key.as_ref() == Some(peer_key)
                && now.saturating_sub(own.checked_at.min(other.checked_at)) <= 10_000;
            let (local, remote) = if id < peer.as_str() {
                (&overlap.left, &overlap.right)
            } else {
                (&overlap.right, &overlap.left)
            };
            result.push(Observation {
                peer: host.clone(),
                own: local.clone(),
                other: remote.clone(),
                risk: if fresh && record.error.is_none() {
                    Some(overlap.risk)
                } else {
                    None
                },
                problem: own
                    .error
                    .clone()
                    .or_else(|| other.error.clone())
                    .or(record.error.clone()),
                head: peer_key.head.clone(),
                dirty: other.dirty,
                paths: own.files.intersection(&other.files).cloned().collect(),
            });
        }
        result.sort_by(|a, b| {
            (risk_order(a.risk), a.peer.dispatched_at, &a.peer.id).cmp(&(
                risk_order(b.risk),
                b.peer.dispatched_at,
                &b.peer.id,
            ))
        });
        result
    }

    pub(super) fn issue(&self, id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        if inner.config.mode == Mode::Off
            || inner.hosts.len() < 2
            || !inner.hosts.iter().any(|host| host.id == id)
        {
            return None;
        }
        match inner.workspaces.get(id) {
            Some(entry) if entry.error.is_some() => entry.error.clone(),
            Some(entry) if entry.pending.is_some() && entry.files.is_empty() => {
                Some("Overlap check pending".into())
            }
            None => Some("Overlap check pending".into()),
            _ => None,
        }
    }
}

pub(super) async fn resolve(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::extract::Path((id, peer)): axum::extract::Path<(String, String)>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> super::ApiResult<crate::model::TaskView> {
    let task = app.task(&id)?;
    notices::resolve(&app, &id, &peer, query.get("base").map(String::as_str))
        .await
        .map_err(|error| super::conflict(error.to_string()))?;
    Ok(axum::Json(app.view(&task)))
}

#[derive(serde::Deserialize)]
pub(super) struct TellRequest {
    #[serde(default)]
    sender: Option<String>,
}

pub(super) async fn tell(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::extract::Path((id, peer)): axum::extract::Path<(String, String)>,
    axum::Json(request): axum::Json<TellRequest>,
) -> super::ApiResult<crate::model::TaskView> {
    notices::tell_pair(&app, &id, &peer, request.sender.as_deref())
        .await
        .map_err(|error| super::conflict(error.to_string()))?;
    Ok(axum::Json(app.view(&app.task(&id)?)))
}

pub(super) async fn ignore(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::extract::Path((id, peer)): axum::extract::Path<(String, String)>,
) -> super::ApiResult<crate::model::TaskView> {
    let task = app.task(&id)?;
    notices::ignore(&app, &id, &peer)
        .await
        .map_err(|error| super::conflict(error.to_string()))?;
    Ok(axum::Json(app.view(&task)))
}

pub(super) fn schedule(app: &Shared) {
    super::parts::schedule(app);
    notices::schedule(app);
    if app.shutting_down.load(Ordering::Relaxed) {
        app.collisions.stop();
        return;
    }
    let config = app.config.lock().unwrap().collisions.clone();
    let selected = if config.mode == Mode::Off {
        Vec::new()
    } else {
        hosts(&app.store.lock().unwrap().tasks)
    };
    let now = now_ms();
    let changed = {
        let mut inner = app.collisions.inner.lock().unwrap();
        inner.sync(config, selected)
    };
    if changed && let Some(job) = app.collisions.job.lock().unwrap().take() {
        job.abort();
    }
    let due = {
        let inner = app.collisions.inner.lock().unwrap();
        inner.config.mode != Mode::Off
            && inner.hosts.len() >= 2
            && (inner.phase != Phase::Idle || now >= inner.next_scan)
    };
    if !due
        || app
            .collisions
            .running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let app = app.clone();
    let target = app.clone();
    let running = Running(app.clone());
    let job = tokio::spawn(async move {
        let _running = running;
        cycle(&app, now).await;
    });
    *target.collisions.job.lock().unwrap() = Some(job);
}

async fn cycle(app: &Shared, now: u64) {
    let (epoch, config) = {
        let inner = app.collisions.inner.lock().unwrap();
        (inner.epoch, inner.config.clone())
    };
    let started = Instant::now();
    let mut pairs = 0;
    while started.elapsed() < Duration::from_millis(500) && pairs < 8 {
        let job = {
            let mut inner = app.collisions.inner.lock().unwrap();
            if inner.epoch != epoch || app.shutting_down.load(Ordering::Relaxed) {
                return;
            }
            inner.next(now)
        };
        match job {
            Some(Job::Probe(host)) => {
                refresh(app, &host, &config, epoch, now, false).await;
            }
            Some(Job::Pair(left, right)) => {
                pairs += 1;
                pair(app, &left, &right, &config, epoch, now).await;
            }
            Some(Job::Yield) => break,
            None => break,
        }
    }
}

async fn refresh(
    app: &Shared,
    host: &Host,
    config: &Config,
    epoch: u64,
    now: u64,
    materialize: bool,
) -> Option<Arc<Snapshot>> {
    let stamp_path = host.path.clone();
    let stamp_base = host.base.clone();
    let current_stamp = tokio::task::spawn_blocking(move || {
        stamp::WorktreeStamp::read(&stamp_path, &stamp_base)
    })
    .await
    .ok()
    .flatten();
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return None;
        }
        inner.stats.probes += 1;
        if let Some(stamp) = &current_stamp
            && let Some(entry) = inner.workspaces.get_mut(&host.id)
            && entry.stamp.as_ref() == Some(stamp)
        {
            if entry.key.is_some() && entry.pending.is_none() && entry.error.is_none() {
                if let Some(snapshot) = &entry.snapshot {
                    entry.checked_at = now;
                    entry.used = now;
                    return Some(snapshot.clone());
                }
                if !materialize {
                    entry.checked_at = now;
                    entry.used = now;
                    return None;
                }
            } else if entry.error.is_some() && now < entry.retry_at {
                entry.checked_at = now;
                return None;
            }
        }
        inner.stats.git_probes += 1;
    }
    let probe = match detect::probe(&host.path, &host.base, &host.branch, config).await {
        Ok(probe) => probe,
        Err(error) => {
            problem(app, host, epoch, error.to_string(), now);
            let mut inner = app.collisions.inner.lock().unwrap();
            if inner.epoch == epoch
                && let Some(entry) = inner.workspaces.get_mut(&host.id)
            {
                entry.stamp = current_stamp;
            }
            return None;
        }
    };
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return None;
        }
        let entry = inner.workspaces.entry(host.id.clone()).or_default();
        entry.checked_at = now;
        entry.used = now;
        entry.stamp = current_stamp;
        if entry.key.as_ref() != Some(&probe.key) {
            entry.error = None;
            entry.retry_at = 0;
        }
        if entry.key.as_ref() == Some(&probe.key)
            && entry.pending.is_none()
            && entry.error.is_none()
        {
            if let Some(snapshot) = &entry.snapshot {
                return Some(snapshot.clone());
            }
            if !materialize {
                return None;
            }
        } else {
            let pending = entry.pending.get_or_insert(Pending {
                key: probe.key.clone(),
                first: now,
                changed: now,
            });
            if pending.key != probe.key {
                pending.key = probe.key.clone();
                pending.changed = now;
            }
            entry.key = Some(probe.key.clone());
            if now.saturating_sub(pending.changed) < DEBOUNCE
                && now.saturating_sub(pending.first) < MAX_DEBOUNCE
            {
                return None;
            }
            if entry.error.is_some() && now < entry.retry_at {
                return None;
            }
        }
        inner.stats.captures += 1;
    }
    let snapshot = match detect::capture(&probe, config).await {
        Ok(snapshot) => Arc::new(snapshot),
        Err(error) => {
            problem(app, host, epoch, error.to_string(), now);
            return None;
        }
    };
    let at = {
        let inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return None;
        }
        inner.round_at
    };
    let _ = notices::observe_snapshot(app, host, &snapshot, at).await;
    let mut inner = app.collisions.inner.lock().unwrap();
    if inner.epoch != epoch {
        return None;
    }
    let entry = inner.workspaces.entry(host.id.clone()).or_default();
    entry.key = Some(snapshot.key.clone());
    entry.files = snapshot.files.keys().cloned().collect();
    entry.snapshot = Some(snapshot.clone());
    entry.pending = None;
    entry.error = None;
    entry.dirty = snapshot.dirty;
    entry.used = now;
    entry.checked_at = now;
    inner.trim(MAX_SNAPSHOTS, MAX_BYTES);
    inner.prune_resolved();
    Some(snapshot)
}

fn problem(app: &Shared, host: &Host, epoch: u64, error: String, now: u64) {
    let mut inner = app.collisions.inner.lock().unwrap();
    if inner.epoch != epoch {
        return;
    }
    let entry = inner.workspaces.entry(host.id.clone()).or_default();
    if entry.error.as_deref() != Some(&error) {
        eprintln!("treadle: collision check for {}: {error}", host.id);
    }
    entry.error = Some(error);
    entry.retry_at = now.saturating_add(30_000);
    entry.checked_at = now;
}

async fn pair(app: &Shared, left: &Host, right: &Host, config: &Config, epoch: u64, now: u64) {
    let key = (left.id.clone(), right.id.clone());
    let cached = {
        let inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return;
        }
        inner
            .pairs
            .get(&key)
            .filter(|(_, pair)| {
                let a = inner.workspaces.get(&left.id).and_then(|w| w.key.as_ref());
                let b = inner.workspaces.get(&right.id).and_then(|w| w.key.as_ref());
                a == Some(&pair.keys.0)
                    && b == Some(&pair.keys.1)
                    && (pair.error.is_none() || now.saturating_sub(pair.at) < 30_000)
            })
            .map(|(_, pair)| pair.clone())
    };
    if let Some(cached) = cached {
        if let Some(overlap) = &cached.overlap {
            let _ = notices::refresh_base(app, left, right, overlap).await;
        }
        let mut inner = app.collisions.inner.lock().unwrap();
        if inner.epoch == epoch {
            inner.remember(&key, cached, now);
        }
        return;
    }
    let Some(a) = materialized(app, left, config, epoch, now).await else {
        return;
    };
    let Some(b) = materialized(app, right, config, epoch, now).await else {
        return;
    };
    {
        let mut inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return;
        }
        inner.stats.pairs += 1;
    }
    let result = detect::compare(&a, &b).await;
    for (host, snapshot) in [(left, &a), (right, &b)] {
        match detect::probe(&host.path, &host.base, &host.branch, config).await {
            Ok(probe) if probe.key == snapshot.key => {}
            Ok(probe) => {
                let mut inner = app.collisions.inner.lock().unwrap();
                if inner.epoch != epoch {
                    return;
                }
                let entry = inner.workspaces.entry(host.id.clone()).or_default();
                entry.key = Some(probe.key.clone());
                entry.stamp = None;
                entry.pending = Some(Pending {
                    key: probe.key,
                    first: now,
                    changed: now,
                });
                return;
            }
            Err(error) => {
                problem(app, host, epoch, error.to_string(), now);
                return;
            }
        }
    }
    let (mut overlap, error) = match result {
        Ok(overlap) => (overlap, None),
        Err(error) => (detect::candidate_overlap(&a, &b), Some(error.to_string())),
    };
    if let Some(overlap) = &mut overlap {
        for locations in [&mut overlap.left, &mut overlap.right] {
            let mut seen = BTreeSet::new();
            locations
                .retain(|location| seen.insert((location.path.clone(), location.function.clone())));
            locations.sort_by(|a, b| {
                (risk_order(Some(a.risk)), &a.path, &a.function).cmp(&(
                    risk_order(Some(b.risk)),
                    &b.path,
                    &b.function,
                ))
            });
            locations.shrink_to_fit();
        }
    }
    {
        let inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return;
        }
    }
    if let Some(overlap) = &overlap {
        let _ = notices::observe_pair(app, left, right, &a, &b, overlap, now, config.mode).await;
    }
    let mut inner = app.collisions.inner.lock().unwrap();
    if inner.epoch != epoch {
        return;
    }
    let mut result = ResultPair {
        keys: (a.key.clone(), b.key.clone()),
        overlap,
        error,
        at: now,
        bytes: 0,
    };
    result.bytes = pair_bytes(&result);
    inner.remember(&key, Arc::new(result), now);
}

async fn materialized(
    app: &Shared,
    host: &Host,
    config: &Config,
    epoch: u64,
    now: u64,
) -> Option<Arc<Snapshot>> {
    let cached = {
        let inner = app.collisions.inner.lock().unwrap();
        if inner.epoch != epoch {
            return None;
        }
        inner
            .workspaces
            .get(&host.id)
            .filter(|entry| entry.pending.is_none() && entry.error.is_none())
            .and_then(|entry| entry.snapshot.clone())
    };
    if cached.is_some() {
        cached
    } else {
        refresh(app, host, config, epoch, now, true).await
    }
}

#[cfg(test)]
mod tests;
