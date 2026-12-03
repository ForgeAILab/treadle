use super::super::{ApiResult, conflict};
use super::*;
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    sync::atomic::Ordering,
};

#[derive(Default, Deserialize)]
pub(in super::super) struct Request {
    #[serde(default)]
    pub apply: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveReport {
    pub apply: bool,
    pub count: usize,
    pub state_before: u64,
    pub state_after: u64,
    pub files_before: u64,
    pub archive_before: u64,
    pub archive_after: u64,
    pub before: u64,
    pub after: u64,
    pub backup: Option<PathBuf>,
}

pub(in super::super) async fn run(
    State(app): State<Shared>,
    Json(request): Json<Request>,
) -> ApiResult<ArchiveReport> {
    let _merge = app
        .merge_gate
        .try_lock()
        .map_err(|_| conflict("cannot archive while a merge is running"))?;
    let running = app.merge_running.load(Ordering::SeqCst)
        || app.store.lock().unwrap().tasks.iter().any(|task| {
            task.merge
                .as_ref()
                .is_some_and(|merge| merge.state == crate::merge::State::Running)
        });
    if running {
        return Err(conflict("cannot archive while a merge is running"));
    }
    let ids: Vec<_> = app
        .store
        .lock()
        .unwrap()
        .tasks
        .iter()
        .filter(|task| task.settled)
        .map(|task| task.id.clone())
        .collect();
    let mut guards = Vec::new();
    for id in &ids {
        guards.push(app.check_lock(id).lock_owned().await);
        guards.push(app.lifecycle(id).lock_owned().await);
    }
    if request.apply {
        app.flush_store().await?;
    }
    let entries = prepare(&app, &ids).await?;
    let target = app.clone();
    let result = tokio::task::spawn_blocking(move || execute(&target, &entries, request.apply))
        .await
        .map_err(|error| anyhow::anyhow!("archive command failed: {error}"))??;
    Ok(Json(result))
}

fn execute(app: &App, entries: &[store::Entry], apply: bool) -> Result<ArchiveReport, ApiError> {
    let live = app.store.lock().unwrap().clone();
    let state = match fs::read(&app.state_file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            serde_json::to_vec(&live).map_err(anyhow::Error::from)?
        }
        Err(error) => return Err(anyhow::Error::from(error).into()),
    };
    let mut files = BTreeMap::new();
    for entry in entries {
        for blob in &entry.blobs {
            if !blob.name.starts_with('@') {
                files.insert(blob.name.clone(), blob.data.len() as u64);
            }
        }
    }
    let mut report = ArchiveReport {
        apply,
        count: entries.len(),
        state_before: state.len() as u64,
        state_after: state.len() as u64,
        files_before: files.values().sum(),
        archive_before: store::bytes(&app.dot)?,
        archive_after: 0,
        before: 0,
        after: 0,
        backup: None,
    };
    report.archive_after = report.archive_before;
    if !entries.is_empty() {
        if apply {
            report.backup = Some(backup(app, entries)?);
            transfer(app, entries).map_err(|error| {
                ApiError(
                    error.0,
                    format!(
                        "{}; backup retained at {}",
                        error.1,
                        report.backup.as_ref().unwrap().display()
                    ),
                )
            })?;
            report.state_after = fs::metadata(&app.state_file)
                .map_err(anyhow::Error::from)?
                .len();
            report.archive_after = store::bytes(&app.dot)?;
        } else {
            let scratch = Scratch::new()?;
            store::copy_to(&app.dot, &scratch.0)?;
            let ids: Vec<_> = entries.iter().map(|entry| entry.task.id.clone()).collect();
            write_checks(&scratch.0, &live, &ids)?;
            store::write(&scratch.0, entries)?;
            report.archive_after = store::bytes(&scratch.0)?;
            let next = without(&live, &ids);
            report.state_after = serde_json::to_vec(&next)
                .map_err(anyhow::Error::from)?
                .len() as u64;
        }
    }
    report.before = report.state_before + report.files_before + report.archive_before;
    report.after = report.state_after + report.archive_after;
    Ok(report)
}

fn backup(app: &App, entries: &[store::Entry]) -> Result<PathBuf> {
    let live = app.store.lock().unwrap();
    super::super::tasks::save_store(app, &live)
        .map_err(|error| anyhow::anyhow!("save archive backup state: {}", error.1))?;
    let temporary = app
        .dot
        .join(format!(".archive-backup-{}", crate::sessions::uuid()?));
    fs::DirBuilder::new().mode(0o700).create(&temporary)?;
    let result = (|| {
        files::Restored::write(&temporary, entries)?.finish();
        let bytes = fs::read(&app.state_file)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temporary.join("state.json"))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        ensure!(
            fs::read(temporary.join("state.json"))? == bytes,
            "archive backup verification failed"
        );
        let destination = app
            .dot
            .join(format!("archive-backup-{}", crate::model::now_ms()));
        fs::rename(&temporary, &destination)?;
        Ok(destination)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "treadle-archive-preview-{}",
            crate::sessions::uuid()?
        ));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
