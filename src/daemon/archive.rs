//! Settled records leave the live store only after a verified archive write.

mod command;
mod files;
mod store;

pub use command::ArchiveReport;
pub(super) use command::run;

use super::{ApiError, App, Shared};
use crate::merge::CheckReport;
use crate::model::{Store, TaskRecord, TaskView};
use anyhow::{Result, ensure};
use std::path::Path;

pub(super) use store::{
    bad_rows, blob, files_removed, record, summaries, summary_records, summary_rows,
};

#[derive(Default)]
struct Maintenance {
    started: Option<std::time::Instant>,
    running: bool,
}

impl Maintenance {
    fn start(&mut self, now: std::time::Instant) -> bool {
        if self.running
            || self
                .started
                .is_some_and(|at| now.duration_since(at) < std::time::Duration::from_secs(3600))
        {
            return false;
        }
        self.started = Some(now);
        self.running = true;
        true
    }
}

static MAINTENANCE: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, Maintenance>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Settle and the ticker only schedule work; SQLite pruning runs on a blocking worker.
pub(super) fn schedule(app: &Shared) {
    if !MAINTENANCE
        .lock()
        .unwrap()
        .entry(app.dot.clone())
        .or_default()
        .start(std::time::Instant::now())
    {
        return;
    }
    let alive = std::sync::Arc::downgrade(app);
    let dot = app.dot.clone();
    let limit = u64::from(app.config.lock().unwrap().archive.limit_mb) * 1024 * 1024;
    tokio::spawn(async move {
        let worker_dot = dot.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<()> {
            if alive.upgrade().is_none_or(|app| app.shutting_down.load(std::sync::atomic::Ordering::Relaxed)) {
                return Ok(());
            }
            store::prune(&worker_dot, limit)?;
            let remaining = store::bytes(&worker_dot)?;
            ensure!(remaining <= limit, "archive remains at {remaining} bytes after removing eligible files; records are retained (limit {limit})");
            Ok(())
        }).await;
        let error = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("{error:#}")),
            Err(error) => Some(error.to_string()),
        };
        if let Some(error) = error {
            let line = format!("treadle: {} archive limit: {error}", dot.display());
            if let Err(error) = super::log_file::append(&dot.join("daemon.log"), &line) {
                eprintln!("{line}; could not write server log: {error}");
            }
        }
        MAINTENANCE.lock().unwrap().entry(dot).or_default().running = false;
    });
}

/// Check rounds a task keeps in `state.json`; older ones are read from archive.db.
pub(super) const KEPT_CHECKS: usize = 20;

/// A shell terminal id, `<task>.<n>` or `root.<n>`. Task ids are `t<n>`, so a
/// shell id is never a task.
pub(super) fn shell_id(id: &str) -> bool {
    id.rsplit_once('.').is_some_and(|(owner, number)| {
        !owner.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
    })
}

/// The task a check report ran for, from its `merges/<task>-<n>.log` name.
pub(super) fn check_task(report: &CheckReport) -> Option<&str> {
    let name = Path::new(&report.log)
        .file_name()?
        .to_str()?
        .strip_suffix(".log")?;
    let (task, number) = name.rsplit_once('-')?;
    (!task.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then_some(task)
}

/// A task's check reports that left `state.json`, oldest first.
pub(super) fn checks(dot: &Path, id: &str) -> Result<Vec<CheckReport>> {
    store::checks(dot, id)
}

/// Moves a task's rounds beyond the last [`KEPT_CHECKS`] into archive.db,
/// writing outside the store lock. They leave memory only once written; a
/// failed write keeps them for the next round.
pub(super) fn bound_checks(app: &App, id: &str) {
    let overflow: Vec<CheckReport> = {
        let store = app.store.lock().unwrap();
        let own: Vec<_> = store
            .checks
            .iter()
            .filter(|report| check_task(report) == Some(id))
            .collect();
        own[..own.len().saturating_sub(KEPT_CHECKS)]
            .iter()
            .map(|report| (*report).clone())
            .collect()
    };
    if overflow.is_empty() {
        return;
    }
    let written = store::write_checks(&app.dot, id, &overflow).and_then(|()| {
        overflow
            .iter()
            .map(store::check_digest)
            .collect::<Result<std::collections::HashSet<_>>>()
    });
    let digests = match written {
        Ok(digests) => digests,
        Err(error) => {
            eprintln!("treadle: archive {id} check reports: {error:#}");
            return;
        }
    };
    let mut store = app.store.lock().unwrap();
    store.checks.retain(|report| {
        check_task(report) != Some(id)
            || !store::check_digest(report).is_ok_and(|digest| digests.contains(&digest))
    });
    app.persist(&store);
}

/// Snapshots matching check reports for each task id in `ids`.
fn snapshot_checks(live: &Store, ids: &[String]) -> Vec<(String, Vec<CheckReport>)> {
    ids.iter()
        .map(|id| {
            let reports = live
                .checks
                .iter()
                .filter(|report| check_task(report) == Some(id.as_str()))
                .cloned()
                .collect();
            (id.clone(), reports)
        })
        .collect()
}

fn write_check_snapshots(dot: &Path, snapshots: &[(String, Vec<CheckReport>)]) -> Result<()> {
    for (id, reports) in snapshots {
        store::write_checks(dot, id, reports)?;
    }
    Ok(())
}

/// Writes every check report of `ids` still in `live` to the archive at `dot`.
fn write_checks(dot: &Path, live: &Store, ids: &[String]) -> Result<()> {
    write_check_snapshots(dot, &snapshot_checks(live, ids))
}

fn validate_entries(live: &Store, entries: &[store::Entry]) -> Result<(), ApiError> {
    for entry in entries {
        let current = live
            .tasks
            .iter()
            .find(|task| task.id == entry.task.id)
            .ok_or_else(|| super::conflict("task changed during archiving; run archive again"))?;
        if serde_json::to_value(current).map_err(anyhow::Error::from)?
            != serde_json::to_value(&entry.task).map_err(anyhow::Error::from)?
        {
            return Err(super::conflict(format!(
                "{} changed during archiving; run archive again",
                current.id
            )));
        }
    }
    Ok(())
}

/// The live store once `ids` are archived: their records, check reports and
/// attention entries leave it.
fn without(live: &Store, ids: &[String]) -> Store {
    let mut next = live.clone();
    next.tasks.retain(|task| !ids.contains(&task.id));
    next.checks
        .retain(|report| check_task(report).is_none_or(|task| !ids.iter().any(|id| id == task)));
    super::attention::forget(&mut next, ids);
    next
}

pub(super) fn update(app: &App, task: &TaskRecord) -> Result<(), ApiError> {
    store::update(&app.dot, task)?;
    Ok(())
}

pub(super) async fn archive_tasks(app: &Shared, ids: &[String]) -> Result<(), ApiError> {
    let entries = prepare(app, ids).await?;
    transfer_async(app, entries).await?;
    schedule(app);
    Ok(())
}

async fn prepare(app: &Shared, ids: &[String]) -> Result<Vec<store::Entry>, ApiError> {
    let ids: Vec<String> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| ids.contains(&task.id))
        .map(|task| task.id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut reports = std::collections::HashMap::new();
    let mut diffs = std::collections::HashMap::new();
    for id in &ids {
        let task = app.task(id)?;
        if task.workspace.is_none() {
            let report = super::workspaces::get_report(
                axum::extract::State(app.clone()),
                axum::extract::Path(id.clone()),
            )
            .await?
            .0;
            reports.insert(
                id.clone(),
                serde_json::to_vec(&report).map_err(anyhow::Error::from)?,
            );
        }
        let previous_stat = app.diffs.lock().unwrap().get(id).copied();
        let mut retained = Vec::new();
        for (all, name) in [(false, "@diff"), (true, "@diff-all")] {
            let response = super::diffs::get_diff_options(
                axum::extract::State(app.clone()),
                axum::extract::Path(id.clone()),
                axum::extract::Query(
                    serde_json::from_value(serde_json::json!({"all":all}))
                        .map_err(anyhow::Error::from)?,
                ),
                axum::http::HeaderMap::new(),
            )
            .await?;
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .map_err(anyhow::Error::from)?;
            retained.push(store::Blob {
                kind: "diff".into(),
                name: name.into(),
                data: bytes.to_vec(),
            });
        }
        let mut stats = app.diffs.lock().unwrap();
        match previous_stat {
            Some(stat) => {
                stats.insert(id.clone(), stat);
            }
            None => {
                stats.remove(id);
            }
        }
        drop(stats);
        diffs.insert(id.clone(), retained);
    }
    let records: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|t| ids.contains(&t.id))
        .cloned()
        .collect();
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let app = app.clone();
    let entries = crate::pty::Host::blocking(move || {
        let app = &app;
        let entries = records
            .iter()
            .map(|task| {
                ensure!(task.settled, "{} is not settled", task.id);
                let mut blobs = files::collect(app, task)?;
                blobs.extend(diffs.remove(&task.id).unwrap_or_default());
                if let Some(report) = reports.remove(&task.id) {
                    blobs.push(store::Blob {
                        kind: "report".into(),
                        name: "@report".into(),
                        data: report,
                    });
                }
                Ok(store::Entry {
                    task: task.clone(),
                    blobs,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok::<_, anyhow::Error>(entries)
    })
    .await?;
    Ok(entries)
}

async fn transfer_async(app: &Shared, entries: Vec<store::Entry>) -> Result<(), ApiError> {
    if entries.is_empty() {
        return Ok(());
    }
    let app = app.clone();
    crate::pty::Host::blocking(move || transfer(&app, &entries)).await
}

fn transfer(app: &App, entries: &[store::Entry]) -> Result<(), ApiError> {
    if entries.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = entries.iter().map(|entry| entry.task.id.clone()).collect();
    let checks = {
        let live = app.store.lock().unwrap();
        validate_entries(&live, entries)?;
        snapshot_checks(&live, &ids)
    };
    write_check_snapshots(&app.dot, &checks)?;
    store::write(&app.dot, entries)?;
    let mut live = app.store.lock().unwrap();
    if let Err(error) = validate_entries(&live, entries) {
        drop(live);
        let _ = store::remove(&app.dot, &ids);
        return Err(error);
    }
    let moved = files::Moved::stage(&app.dot, entries)?;
    let next = without(&live, &ids);
    if let Err(error) = super::tasks::save_store(app, &next) {
        // Supersede the failed writer checkpoint so it cannot later drop records.
        app.store_writer()
            .map_err(anyhow::Error::from)?
            .queue(&live);
        drop(live);
        drop(moved);
        return Err(error);
    }
    *live = next;
    drop(live);
    moved.finish();
    let mut snapshots = app.snapshots.lock().unwrap();
    for id in &ids {
        snapshots.remove(id);
    }
    Ok(())
}

pub(super) fn restore(app: &App, id: &str) -> Result<(), ApiError> {
    if app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .any(|task| task.id == id)
    {
        return Ok(());
    }
    let entries = store::workspace(&app.dot, id)?;
    if entries.is_empty() {
        return Ok(());
    }
    let snapshots = entries
        .iter()
        .filter_map(|entry| {
            entry
                .blobs
                .iter()
                .find(|blob| blob.name == "@snapshot")
                .map(|blob| {
                    crate::snapshot::Snapshot::decode(&blob.data)
                        .map(|snapshot| (entry.task.id.clone(), snapshot))
                })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut entry_checks = std::collections::HashMap::with_capacity(entries.len());
    for entry in &entries {
        let archived = store::checks(&app.dot, &entry.task.id)?;
        let older = archived.len().saturating_sub(KEPT_CHECKS);
        entry_checks.insert(
            entry.task.id.clone(),
            archived.into_iter().skip(older).collect::<Vec<_>>(),
        );
    }
    let ids: Vec<String> = entries.iter().map(|e| e.task.id.clone()).collect();
    {
        let mut live = app.store.lock().unwrap();
        if live.tasks.iter().any(|task| task.id == id) {
            return Ok(());
        }
        let restored = files::Restored::write(&app.dot, &entries)?;
        let mut next = live.clone();
        for entry in entries
            .iter()
            .filter(|entry| !next_task(&live, &entry.task.id))
        {
            next.tasks.push(entry.task.clone());
            // A live task keeps its recent rounds in memory for tree-proof reuse.
            if let Some(recent) = entry_checks.remove(&entry.task.id) {
                next.checks.extend(recent);
            }
        }
        if let Err(error) = super::tasks::save_store(app, &next) {
            app.store_writer()
                .map_err(anyhow::Error::from)?
                .queue(&live);
            drop(live);
            drop(restored);
            return Err(error);
        }
        *live = next;
        restored.finish();
        app.snapshots.lock().unwrap().extend(snapshots);
    }
    store::remove(&app.dot, &ids)?;
    Ok(())
}

fn next_task(store: &Store, id: &str) -> bool {
    store.tasks.iter().any(|task| task.id == id)
}

pub(super) fn evidence(dot: &Path, id: &str) -> Result<Vec<crate::evidence::Evidence>> {
    if dot
        .join("evidence")
        .join(id)
        .join("index.json")
        .try_exists()?
    {
        return crate::evidence::list(dot, id);
    }
    match blob(dot, id, "review", &format!("evidence/{id}/index.json"))? {
        Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
        None => crate::evidence::list(dot, id),
    }
}

pub(super) async fn get_task(
    axum::extract::State(app): axum::extract::State<Shared>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> super::ApiResult<TaskView> {
    if !app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .any(|task| task.id == id)
    {
        materialize(&app.dot, &id)?;
    }
    let response = super::views::get_task(
        axum::extract::State(app.clone()),
        axum::extract::Path(id.clone()),
    )
    .await?;
    Ok(response)
}

pub(super) fn snapshot(dot: &Path, id: &str) -> Result<Option<crate::snapshot::Snapshot>> {
    blob(dot, id, "screen", "@snapshot")?
        .map(|bytes| crate::snapshot::Snapshot::decode(&bytes))
        .transpose()
}

pub(super) fn retained_log(dot: &Path, id: &str, path: &Path) -> Result<Option<Vec<u8>>> {
    let Ok(relative) = path.strip_prefix(dot) else {
        return Ok(None);
    };
    if relative.parent() != Some(Path::new("merges"))
        || !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Ok(None);
    }
    let Some(name) = relative.to_str() else {
        return Ok(None);
    };
    match blob(dot, id, "check_log", name)? {
        Some(data) => Ok(Some(data)),
        None => blob(dot, id, "merge_log", name),
    }
}

pub(super) fn log_chunk(
    app: &App,
    project: &str,
    id: &str,
    kind: &str,
    path: &Path,
    mut offset: u64,
    limit: usize,
    previous: Option<&str>,
) -> Result<Option<serde_json::Value>> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    if app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .any(|task| task.id == id)
    {
        return Ok(None);
    }
    let Some(data) = retained_log(&app.dot, id, path)? else {
        return Ok(None);
    };
    ensure!((1..=65536).contains(&limit), "invalid archive log limit");
    let log_id = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            project,
            id,
            kind,
            path,
            format!("{:x}", Sha256::digest(&data))
        ))?)
    );
    let reason = if previous.is_some_and(|previous| previous != log_id) {
        Some("replaced")
    } else if offset > data.len() as u64 {
        Some("truncated")
    } else {
        None
    };
    if reason.is_some() {
        offset = 0;
    }
    let end = (offset as usize).saturating_add(limit).min(data.len());
    let bytes = &data[offset as usize..end];
    Ok(Some(serde_json::json!({
        "project_id":project,"task_id":id,"kind":kind,"log_id":log_id,"offset":offset,
        "next_offset":end,"data_base64":base64::engine::general_purpose::STANDARD.encode(bytes),
        "eof":end == data.len(),"reset":reason.is_some(),"reset_reason":reason,
    })))
}

/// Native clients open retained image/log paths directly. Recreate only the
/// requested task's files, keeping the archive authoritative for future reads.
pub(super) fn materialize(dot: &Path, id: &str) -> Result<()> {
    let entries = store::workspace(dot, id)?;
    if !entries.is_empty() {
        files::Restored::write(dot, &entries)?.finish();
    }
    Ok(())
}

/// The archive connections this thread has opened.
#[cfg(test)]
pub(super) fn opens() -> usize {
    store::OPENS.with(std::cell::Cell::get)
}

/// Archives `id` as a settled task, for tests that need an archive present.
#[cfg(test)]
pub(super) async fn archive_settled(app: &Shared, id: &str) {
    let mut task = super::test_support::task();
    task.id = id.into();
    task.settled = true;
    task.settled_at = Some(crate::model::now_ms());
    app.store.lock().unwrap().tasks.push(task);
    archive_tasks(app, &[id.into()]).await.unwrap();
    assert!(store::record(&app.dot, id).unwrap().is_some());
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod lock_decoupling_tests {
    use super::*;

    #[tokio::test]
    async fn restore_is_idempotent_when_task_is_already_live() {
        let app = super::super::test_support::app();
        archive_settled(&app, "t1").await;
        restore(&app, "t1").unwrap();
        assert!(app.store.lock().unwrap().tasks.iter().any(|t| t.id == "t1"));
        // Second call sees t1 in live and returns Ok without error or duplicate records.
        restore(&app, "t1").unwrap();
        assert_eq!(
            app.store
                .lock()
                .unwrap()
                .tasks
                .iter()
                .filter(|t| t.id == "t1")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn transfer_rejects_stale_entry_with_conflict() {
        let app = super::super::test_support::app();
        let mut task = super::super::test_support::task();
        task.id = "t1".into();
        task.settled = true;
        task.settled_at = Some(123);
        app.store.lock().unwrap().tasks.push(task.clone());
        let entries = prepare(&app, &["t1".into()]).await.unwrap();
        // Mutate the live task before transfer runs.
        app.store.lock().unwrap().tasks[0].title = "Updated".into();
        let err = transfer_async(&app, entries).await.unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::CONFLICT);
        assert!(record(&app.dot, "t1").unwrap().is_none());
        assert_eq!(app.store.lock().unwrap().tasks.len(), 1);
    }
}
