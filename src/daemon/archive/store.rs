use super::*;
use anyhow::Context;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::{fs, io::Cursor, path::PathBuf};

static WRITES: Mutex<()> = Mutex::new(());

/// Record facts, derived board rows and the shared reader between archive changes.
#[derive(Default)]
struct Cache {
    revision: u64,
    rows: Option<Arc<Vec<TaskView>>>,
    records: Option<Arc<Vec<TaskRecord>>>,
    reader: Option<Arc<Reader>>,
    bad_rows: usize,
    building: Arc<Mutex<()>>,
    reading: Arc<Mutex<()>>,
}

/// One read-only connection to an archive.db, kept until the archive
/// changes, with the ids it holds.
struct Reader {
    /// The file's (device, inode); a replaced file is reopened.
    file: (u64, u64),
    conn: Mutex<Connection>,
    ids: HashSet<String>,
    /// Workspace hosts of archived tasks, which `workspace` also matches.
    workspaces: HashSet<String>,
    /// Decoded records; they change only with the archive.
    records: Mutex<HashMap<String, TaskRecord>>,
}

impl Reader {
    /// Runs `read` on the shared connection. Callers decode after it returns,
    /// so no other read of this archive waits on that.
    fn query<T>(&self, read: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        Ok(read(&self.conn.lock().unwrap())?)
    }
}

/// Keyed by project `.treadle`. The map lock is held only to find an
/// archive's cache, never across a read.
static CACHES: Mutex<BTreeMap<PathBuf, Arc<Mutex<Cache>>>> = Mutex::new(BTreeMap::new());

fn cache(dot: &Path) -> Arc<Mutex<Cache>> {
    CACHES
        .lock()
        .unwrap()
        .entry(dot.to_owned())
        .or_default()
        .clone()
}

#[cfg(test)]
thread_local! {
    /// Connections this thread opened, for tests that count sqlite reads.
    pub(in crate::daemon) static OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Closes the shared reader, so the write that follows runs as the archive's
/// only connection and checkpoints its WAL on close as before.
fn release(dot: &Path) {
    cache(dot).lock().unwrap().reader = None;
}

/// Drops everything read from the archive; callers hold `WRITES` and have
/// finished writing.
fn changed(dot: &Path) {
    let cache = cache(dot);
    let mut cache = cache.lock().unwrap();
    cache.revision += 1;
    cache.rows = None;
    cache.records = None;
    cache.bad_rows = 0;
    cache.reader = None;
}

/// The shared reader, opened on first use. No archive file means no reader
/// and no open.
fn reader(dot: &Path) -> Result<Option<Arc<Reader>>> {
    use std::os::unix::fs::MetadataExt;
    let meta = match fs::symlink_metadata(dot.join("archive.db")) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(cache) = CACHES.lock().unwrap().get(dot) {
                cache.lock().unwrap().reader = None;
            }
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    ensure!(
        meta.is_file() && !meta.is_symlink(),
        "archive.db must be a regular file"
    );
    let file = (meta.dev(), meta.ino());
    let cache = cache(dot);
    let mut cache = cache.lock().unwrap();
    if let Some(reader) = cache.reader.as_ref().filter(|reader| reader.file == file) {
        return Ok(Some(reader.clone()));
    }
    cache.reader = None;
    let Some(conn) = connection(dot, false)? else {
        return Ok(None);
    };
    let mut ids = HashSet::new();
    let mut workspaces = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT id, workspace FROM settled")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            ids.insert(row.get::<_, String>(0)?);
            if let Some(workspace) = row.get::<_, Option<String>>(1)? {
                workspaces.insert(workspace);
            }
        }
    }
    let reader = Arc::new(Reader {
        file,
        conn: Mutex::new(conn),
        ids,
        workspaces,
        records: Mutex::default(),
    });
    cache.reader = Some(reader.clone());
    Ok(Some(reader))
}

/// Empty ids, `root` and shell terminals (`<task>.<n>`) are never archived
/// task ids, so looking them up reads nothing.
fn never_archived(id: &str) -> bool {
    id.is_empty() || id == super::super::ROOT || super::shell_id(id)
}

/// The shared reader when `id` is an archived task. Any other id is answered
/// without opening the archive once its ids are loaded.
fn archived(dot: &Path, id: &str) -> Result<Option<Arc<Reader>>> {
    if never_archived(id) {
        return Ok(None);
    }
    Ok(reader(dot)?.filter(|reader| reader.ids.contains(id)))
}

pub(super) struct Blob {
    pub kind: String,
    /// Relative to the project .treadle, or an @-prefixed generated value.
    pub name: String,
    pub data: Vec<u8>,
}

pub(super) struct Entry {
    pub task: TaskRecord,
    pub blobs: Vec<Blob>,
}

fn connection(dot: &Path, create: bool) -> Result<Option<Connection>> {
    let path = dot.join("archive.db");
    if let Ok(meta) = fs::symlink_metadata(&path) {
        ensure!(
            meta.is_file() && !meta.is_symlink(),
            "archive.db must be a regular file"
        );
    }
    if !create && !path.try_exists()? {
        return Ok(None);
    }
    if create {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
    }
    #[cfg(test)]
    OPENS.with(|opens| opens.set(opens.get() + 1));
    let conn = Connection::open_with_flags(
        &path,
        if create {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        },
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    ensure!(
        version <= 1,
        "{}: unsupported archive schema version {version} (maximum 1)",
        path.display()
    );
    if !create && version == 0 {
        drop(conn);
        return connection(dot, true);
    }
    if create {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        // v1 retains the unused NOT NULL summary column in every archive.
        // Inserts supply an empty string; presentation is always derived from record.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS settled (
                id TEXT PRIMARY KEY, title TEXT NOT NULL, module TEXT NOT NULL,
                branch TEXT, merged_commit TEXT, settled_at INTEGER,
                added INTEGER NOT NULL, removed INTEGER NOT NULL, files INTEGER NOT NULL,
                workspace TEXT, review_of TEXT, summary TEXT NOT NULL, record BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS settled_workspace ON settled(workspace);
            CREATE INDEX IF NOT EXISTS settled_review_of ON settled(review_of);
            CREATE TABLE IF NOT EXISTS blobs (
                task_id TEXT NOT NULL REFERENCES settled(id) ON DELETE CASCADE,
                kind TEXT NOT NULL CHECK(kind IN ('report','diff','screen','review','merge_log','check_log')),
                name TEXT NOT NULL, data BLOB NOT NULL, PRIMARY KEY(task_id,kind,name)
            );
            CREATE TABLE IF NOT EXISTS checks (
                task_id TEXT NOT NULL, digest TEXT NOT NULL, report BLOB NOT NULL,
                PRIMARY KEY(task_id,digest)
            );
            PRAGMA user_version=1; COMMIT;")?;
        for suffix in ["-wal", "-shm"] {
            let file = PathBuf::from(format!("{}{suffix}", path.display()));
            if file.try_exists()? {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
            }
        }
    }
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(Some(conn))
}

pub(super) fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    Ok(zstd::stream::encode_all(Cursor::new(bytes), 6)?)
}

fn decode(bytes: Vec<u8>) -> Result<Vec<u8>> {
    Ok(zstd::stream::decode_all(Cursor::new(bytes))?)
}

pub(super) fn write(dot: &Path, entries: &[Entry]) -> Result<()> {
    let _write = WRITES.lock().unwrap();
    release(dot);
    let written = write_entries(dot, entries);
    changed(dot);
    written
}

fn write_entries(dot: &Path, entries: &[Entry]) -> Result<()> {
    let mut conn = connection(dot, true)?.unwrap();
    let tx = conn.transaction()?;
    for entry in entries {
        let task = &entry.task;
        let json = serde_json::to_vec(task)?;
        let stat = task
            .report_git
            .as_ref()
            .map(|facts| facts.diff)
            .unwrap_or_default();
        tx.execute("INSERT OR REPLACE INTO settled
            (id,title,module,branch,merged_commit,settled_at,added,removed,files,workspace,review_of,summary,record)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'',?12)",
            params![task.id,task.title,task.module,task.branch,
                task.merge.as_ref().and_then(|merge| merge.commit.as_ref()),task.settled_at,
                stat.insertions,stat.deletions,stat.files,task.workspace,task.review_of,
                compress(&json)?])?;
        let saved: Vec<u8> =
            tx.query_row("SELECT record FROM settled WHERE id=?", [&task.id], |row| {
                row.get(0)
            })?;
        ensure!(
            decode(saved)? == json,
            "archive record verification failed for {}",
            task.id
        );
        let _: TaskRecord = serde_json::from_slice(&json)?;
        for blob in &entry.blobs {
            tx.execute(
                "INSERT INTO blobs(task_id,kind,name,data) VALUES (?1,?2,?3,?4)",
                params![task.id, blob.kind, blob.name, compress(&blob.data)?],
            )?;
            let saved: Vec<u8> = tx.query_row(
                "SELECT data FROM blobs WHERE task_id=?1 AND kind=?2 AND name=?3",
                params![task.id, blob.kind, blob.name],
                |row| row.get(0),
            )?;
            ensure!(
                decode(saved)? == blob.data,
                "archive blob verification failed for {}/{}",
                task.id,
                blob.name
            );
        }
    }
    tx.commit().context("commit settled archive")?;
    Ok(())
}

/// An archived task's record. Ids that aren't archived open nothing.
pub(in super::super) fn record(dot: &Path, id: &str) -> Result<Option<TaskRecord>> {
    let Some(reader) = archived(dot, id)? else {
        return Ok(None);
    };
    if let Some(task) = reader.records.lock().unwrap().get(id) {
        return Ok(Some(task.clone()));
    }
    let bytes = reader.query(|conn| {
        conn.query_row("SELECT record FROM settled WHERE id=?", [id], |row| {
            row.get::<_, Vec<u8>>(0)
        })
        .optional()
    })?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    let task: TaskRecord = serde_json::from_slice(&decode(bytes)?)?;
    reader
        .records
        .lock()
        .unwrap()
        .insert(id.to_owned(), task.clone());
    Ok(Some(task))
}

pub(in super::super) fn blob(
    dot: &Path,
    id: &str,
    kind: &str,
    name: &str,
) -> Result<Option<Vec<u8>>> {
    let Some(reader) = archived(dot, id)? else {
        return Ok(None);
    };
    reader
        .query(|conn| {
            conn.query_row(
                "SELECT data FROM blobs WHERE task_id=?1 AND kind=?2 AND name=?3",
                params![id, kind, name],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()
        })?
        .map(decode)
        .transpose()
}

/// The board rows of every archived task. Rows are parsed once per archive
/// change; `write`, `remove` and `update` invalidate them.
pub(in super::super) fn summaries(app: &App) -> Result<Vec<TaskView>> {
    Ok(summary_rows(app)?.as_ref().clone())
}

pub(in super::super) fn summary_rows(app: &App) -> Result<Arc<Vec<TaskView>>> {
    let dot = &app.dot;
    let cache = cache(dot);
    let building = cache.lock().unwrap().building.clone();
    let _building = building.lock().unwrap();
    let revision = {
        let cache = cache.lock().unwrap();
        if let Some(rows) = &cache.rows {
            return Ok(rows.clone());
        }
        cache.revision
    };
    let rows: Arc<Vec<TaskView>> = Arc::new(
        summary_records(dot)?
            .iter()
            .map(|task| app.projected_view(task, false))
            .collect(),
    );
    let mut cache = cache.lock().unwrap();
    // A write that finished during the read leaves the cache empty for the next call.
    if cache.revision == revision {
        cache.rows = Some(rows.clone());
    }
    Ok(rows)
}

/// Cached record facts for projection and named-input lookup. View-omitted
/// prompt and visual payloads stay on disk and remain available through `record`.
pub(in super::super) fn summary_records(dot: &Path) -> Result<Arc<Vec<TaskRecord>>> {
    let cache = cache(dot);
    let reading = cache.lock().unwrap().reading.clone();
    let _reading = reading.lock().unwrap();
    let revision = {
        let cache = cache.lock().unwrap();
        if let Some(records) = &cache.records {
            return Ok(records.clone());
        }
        cache.revision
    };
    let (records, errors) = read_records(dot)?;
    let records = Arc::new(records);
    let mut cache = cache.lock().unwrap();
    if cache.revision == revision {
        cache.records = Some(records.clone());
        cache.bad_rows = errors.len();
        for error in errors {
            let line = format!(
                "treadle: {}: skipped archived record {error}",
                dot.join("archive.db").display()
            );
            if let Err(error) = super::super::log_file::append(&dot.join("daemon.log"), &line) {
                eprintln!("{line}; could not write server log: {error}");
            }
        }
    }
    Ok(records)
}

pub(in super::super) fn bad_rows(dot: &Path) -> usize {
    cache(dot).lock().unwrap().bad_rows
}

fn read_records(dot: &Path) -> Result<(Vec<TaskRecord>, Vec<String>)> {
    let Some(reader) = reader(dot)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let rows: Vec<(String, rusqlite::Result<Vec<u8>>)> = reader.query(|conn| {
        let mut stmt = conn.prepare("SELECT id,record FROM settled ORDER BY rowid")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1))))?
            .collect()
    })?;
    let mut records = Vec::new();
    let mut errors = Vec::new();
    for (id, bytes) in rows {
        let decoded =
            (|| -> Result<TaskRecord> { Ok(serde_json::from_slice(&decode(bytes?)?)?) })();
        match decoded {
            Ok(mut task) => {
                task.prompt.clear();
                for round in task.review.iter_mut().chain(&mut task.review_history) {
                    round.visual = None;
                }
                records.push(task);
            }
            Err(error) => errors.push(format!("{id}: {error:#}")),
        }
    }
    Ok((records, errors))
}

/// The archived task `id` and the archived tasks it hosts.
pub(super) fn workspace(dot: &Path, id: &str) -> Result<Vec<Entry>> {
    if never_archived(id) {
        return Ok(Vec::new());
    }
    let Some(reader) =
        reader(dot)?.filter(|reader| reader.ids.contains(id) || reader.workspaces.contains(id))
    else {
        return Ok(Vec::new());
    };
    type Row = (Vec<u8>, Vec<(String, String, Vec<u8>)>);
    let rows: Vec<Row> = reader.query(|conn| {
        // One snapshot for the records and their blobs.
        let tx = conn.unchecked_transaction()?;
        let tasks = tx
            .prepare("SELECT id,record FROM settled WHERE id=?1 OR workspace=?1 ORDER BY rowid")?
            .query_map([id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut blobs =
            tx.prepare("SELECT kind,name,data FROM blobs WHERE task_id=? ORDER BY name")?;
        let rows = tasks
            .into_iter()
            .map(|(id, record)| {
                let blobs = blobs
                    .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((record, blobs))
            })
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(blobs);
        tx.commit()?;
        Ok(rows)
    })?;
    rows.into_iter()
        .map(|(record, blobs)| {
            Ok(Entry {
                task: serde_json::from_slice(&decode(record)?)?,
                blobs: blobs
                    .into_iter()
                    .map(|(kind, name, data)| {
                        Ok(Blob {
                            kind,
                            name,
                            data: decode(data)?,
                        })
                    })
                    .collect::<Result<_>>()?,
            })
        })
        .collect()
}

pub(super) fn remove(dot: &Path, ids: &[String]) -> Result<()> {
    let _write = WRITES.lock().unwrap();
    release(dot);
    let removed = remove_rows(dot, ids);
    changed(dot);
    removed
}

fn remove_rows(dot: &Path, ids: &[String]) -> Result<()> {
    let Some(mut conn) = connection(dot, true)? else {
        return Ok(());
    };
    let tx = conn.transaction()?;
    for id in ids {
        tx.execute("DELETE FROM settled WHERE id=?", [id])?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn update(dot: &Path, task: &TaskRecord) -> Result<()> {
    let _write = WRITES.lock().unwrap();
    release(dot);
    let updated = update_row(dot, task);
    changed(dot);
    updated
}

fn update_row(dot: &Path, task: &TaskRecord) -> Result<()> {
    let mut conn = connection(dot, true)?.unwrap();
    let tx = conn.transaction()?;
    let stat = task
        .report_git
        .as_ref()
        .map(|facts| facts.diff)
        .unwrap_or_default();
    ensure!(tx.execute("UPDATE settled SET title=?2,module=?3,branch=?4,merged_commit=?5,settled_at=?6,added=?7,removed=?8,files=?9,record=?10 WHERE id=?1",
        params![task.id,task.title,task.module,task.branch,task.merge.as_ref().and_then(|merge| merge.commit.as_ref()),task.settled_at,stat.insertions,stat.deletions,stat.files,compress(&serde_json::to_vec(task)?)?])? == 1, "archived task disappeared");
    let saved: Vec<u8> =
        tx.query_row("SELECT record FROM settled WHERE id=?", [&task.id], |row| {
            row.get(0)
        })?;
    ensure!(
        decode(saved)? == serde_json::to_vec(task)?,
        "archive update verification failed"
    );
    // A later prune/label edit changes these retained report fields too.
    let report: Option<Vec<u8>> = tx
        .query_row(
            "SELECT data FROM blobs WHERE task_id=? AND kind='report' AND name='@report'",
            [&task.id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(report) = report {
        let mut report: crate::model::WorkspaceReport = serde_json::from_slice(&decode(report)?)?;
        report.title = task.title.clone();
        report.cleanup = task.cleanup.clone();
        if let Some(facts) = &task.report_git {
            report.diff = facts.diff;
            report.files = facts.files.clone();
            report.commits = facts.commits.clone();
            report.merged = facts.merged;
        }
        tx.execute(
            "UPDATE blobs SET data=?2 WHERE task_id=?1 AND kind='report' AND name='@report'",
            params![task.id, compress(&serde_json::to_vec(&report)?)?],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn copy_to(dot: &Path, destination: &Path) -> Result<()> {
    let _write = WRITES.lock().unwrap();
    for name in ["archive.db", "archive.db-wal"] {
        let source = dot.join(name);
        match fs::symlink_metadata(&source) {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && !meta.is_symlink(),
                    "archive copy requires a regular file"
                );
                fs::copy(&source, destination.join(name))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) fn bytes(dot: &Path) -> Result<u64> {
    let mut total = 0;
    for name in ["archive.db", "archive.db-wal", "archive.db-shm"] {
        match fs::metadata(dot.join(name)) {
            Ok(meta) => total += meta.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(total)
}

pub(in super::super) fn files_removed(dot: &Path, id: &str) -> Result<bool> {
    let Some(reader) = reader(dot)? else {
        return Ok(false);
    };
    let records: Vec<Vec<u8>> = reader.query(|conn| {
        conn.prepare("SELECT record FROM settled WHERE id=?1 OR workspace=?1")?
            .query_map([id], |row| row.get(0))?
            .collect()
    })?;
    Ok(records
        .into_iter()
        .filter_map(|bytes| serde_json::from_slice::<TaskRecord>(&decode(bytes).ok()?).ok())
        .any(|task| task.archive_files_removed))
}

/// Called only by background maintenance. Records and check facts never leave.
pub(super) fn prune(dot: &Path, limit: u64) -> Result<usize> {
    if bytes(dot)? <= limit {
        return Ok(0);
    }
    let _write = WRITES.lock().unwrap();
    release(dot);
    let result = prune_blobs(dot, limit);
    changed(dot);
    result
}

fn compact(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
    )?;
    Ok(())
}

fn prune_blobs(dot: &Path, limit: u64) -> Result<usize> {
    let Some(mut conn) = connection(dot, true)? else {
        return Ok(0);
    };
    // Free pages from earlier deletes can satisfy the limit without losing files.
    compact(&conn)?;
    if bytes(dot)? <= limit {
        return Ok(0);
    }
    let candidates = conn.prepare(
        "SELECT id,record FROM settled WHERE EXISTS (SELECT 1 FROM blobs WHERE task_id=settled.id)
         ORDER BY settled_at, rowid"
    )?.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1))))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut pruned = 0;
    for (id, bytes) in candidates {
        let tx = conn.transaction()?;
        let value = (|| -> Result<serde_json::Value> {
            let json = decode(bytes?)?;
            let _: TaskRecord = serde_json::from_slice(&json)?;
            Ok(serde_json::from_slice(&json)?)
        })();
        if let Ok(mut value) = value {
            value["archive_files_removed"] = true.into();
            let marked = compress(&serde_json::to_vec(&value)?)?;
            tx.execute(
                "UPDATE settled SET record=?2 WHERE id=?1",
                params![id, marked],
            )?;
            let saved: Vec<u8> =
                tx.query_row("SELECT record FROM settled WHERE id=?", [&id], |row| {
                    row.get(0)
                })?;
            ensure!(
                saved == marked,
                "archive limit record verification failed for {id}"
            );
        }
        tx.execute("DELETE FROM blobs WHERE task_id=?", [&id])?;
        tx.commit()?;
        pruned += 1;
        let live_bytes: u64 = conn.query_row(
            "SELECT (page_count-freelist_count)*page_size FROM pragma_page_count,pragma_freelist_count,pragma_page_size", [], |row| row.get(0)
        )?;
        // Include SQLite's shared-memory sidecar in the on-disk budget.
        if live_bytes.saturating_add(32_768) <= limit {
            break;
        }
    }
    compact(&conn)?;
    Ok(pruned)
}

/// Identifies a check report row, so a repeated or retried write adds nothing.
pub(super) fn check_digest(report: &crate::merge::CheckReport) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(report)?)))
}

/// Check reports that left `state.json`. Live tasks write here too, so rows do
/// not reference `settled`.
pub(super) fn write_checks(
    dot: &Path,
    task: &str,
    reports: &[crate::merge::CheckReport],
) -> Result<()> {
    if reports.is_empty() {
        return Ok(());
    }
    let _write = WRITES.lock().unwrap();
    release(dot);
    let mut conn = connection(dot, true)?.unwrap();
    let tx = conn.transaction()?;
    for report in reports {
        let json = serde_json::to_vec(report)?;
        let digest = check_digest(report)?;
        tx.execute(
            "INSERT OR IGNORE INTO checks(task_id,digest,report) VALUES (?1,?2,?3)",
            params![task, digest, compress(&json)?],
        )?;
        let saved: Vec<u8> = tx.query_row(
            "SELECT report FROM checks WHERE task_id=?1 AND digest=?2",
            params![task, digest],
            |row| row.get(0),
        )?;
        ensure!(
            decode(saved)? == json,
            "archive check verification failed for {task}"
        );
    }
    tx.commit().context("commit archived checks")?;
    Ok(())
}

/// A task's archived check reports, oldest first. Live tasks have rows here
/// too, so this read doesn't check the archived ids.
pub(super) fn checks(dot: &Path, task: &str) -> Result<Vec<crate::merge::CheckReport>> {
    let Some(reader) = reader(dot)? else {
        return Ok(Vec::new());
    };
    let reports: Vec<Vec<u8>> = reader.query(|conn| {
        let tables: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='checks'",
            [],
            |row| row.get(0),
        )?;
        if tables == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare("SELECT report FROM checks WHERE task_id=? ORDER BY rowid")?;
        stmt.query_map([task], |row| row.get(0))?.collect()
    })?;
    reports
        .into_iter()
        .map(|bytes| Ok(serde_json::from_slice(&decode(bytes)?)?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::tasks::{Settle, settle};
    use crate::daemon::test_support::{TestDir, git_workspace};
    use axum::{
        Json,
        extract::{Path as UrlPath, State},
    };

    fn opens() -> usize {
        OPENS.with(std::cell::Cell::get)
    }

    fn incompressible(size: usize) -> Vec<u8> {
        let mut seed = 42u64;
        (0..size)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect()
    }

    #[test]
    fn archive_limit_prunes_oldest_files_and_vacuum_shrinks_the_database() {
        let app = crate::daemon::test_support::app();
        let mut entries = settled_entries(&app, 3);
        for (entry, at) in entries.iter_mut().zip([30, 10, 20]) {
            entry.task.settled_at = Some(at);
            entry.blobs.push(Blob {
                kind: "screen".into(),
                name: "@screen".into(),
                data: incompressible(1_200_000),
            });
        }
        write(&app.dot, &entries).unwrap();
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        let saved: Vec<u8> = db
            .query_row("SELECT record FROM settled WHERE id='t2'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&decode(saved).unwrap()).unwrap();
        value["future_fact"] = serde_json::json!({"kept":42});
        db.execute(
            "UPDATE settled SET record=? WHERE id='t2'",
            [compress(&serde_json::to_vec(&value).unwrap()).unwrap()],
        )
        .unwrap();
        drop(db);
        let before = bytes(&app.dot).unwrap();
        let cached = summary_rows(&app).unwrap();
        assert!(before > 3_600_000);
        let limit = 2 * 1024 * 1024;
        assert_eq!(prune(&app.dot, limit).unwrap(), 2);
        assert!(bytes(&app.dot).unwrap() < limit);
        assert!(fs::metadata(app.dot.join("archive.db")).unwrap().len() < before);
        assert!(blob(&app.dot, "t1", "screen", "@screen").unwrap().is_some());
        for id in ["t2", "t3"] {
            assert!(blob(&app.dot, id, "screen", "@screen").unwrap().is_none());
            assert!(record(&app.dot, id).unwrap().unwrap().archive_files_removed);
        }
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        let saved: Vec<u8> = db
            .query_row("SELECT record FROM settled WHERE id='t2'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&decode(saved).unwrap()).unwrap();
        assert_eq!(value["future_fact"], serde_json::json!({"kept":42}));
        drop(db);
        let rows = summary_rows(&app).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(!Arc::ptr_eq(&cached, &rows));
        assert_eq!(prune(&app.dot, limit).unwrap(), 0);
        assert!(blob(&app.dot, "t1", "screen", "@screen").unwrap().is_some());
        assert_eq!(prune(&app.dot, 1).unwrap(), 1);
        assert_eq!(
            summaries(&app).unwrap().len(),
            3,
            "even below the record floor, every record stays"
        );
    }

    #[test]
    fn archive_limit_leaves_live_folders_untouched() {
        let app = crate::daemon::test_support::app();
        for folder in ["reviews", "merges", "evidence"] {
            fs::create_dir_all(app.dot.join(folder)).unwrap();
            fs::write(app.dot.join(folder).join("live"), b"keep").unwrap();
        }
        let mut entries = settled_entries(&app, 1);
        entries[0].blobs.push(Blob {
            kind: "review".into(),
            name: "evidence/t1/image.png".into(),
            data: incompressible(1_200_000),
        });
        write(&app.dot, &entries).unwrap();
        assert_eq!(prune(&app.dot, 1024 * 1024).unwrap(), 1);
        for folder in ["reviews", "merges", "evidence"] {
            assert_eq!(
                fs::read(app.dot.join(folder).join("live")).unwrap(),
                b"keep"
            );
        }
    }

    #[test]
    fn a_bad_record_does_not_prevent_pruning_its_files() {
        let app = crate::daemon::test_support::app();
        let mut entries = settled_entries(&app, 2);
        entries[0].blobs.push(Blob {
            kind: "screen".into(),
            name: "@screen".into(),
            data: incompressible(1_200_000),
        });
        write(&app.dot, &entries).unwrap();
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        db.execute("UPDATE settled SET record=x'00' WHERE id='t1'", [])
            .unwrap();
        drop(db);
        assert_eq!(prune(&app.dot, 1024 * 1024).unwrap(), 1);
        assert!(bytes(&app.dot).unwrap() < 1024 * 1024);
        assert!(blob(&app.dot, "t1", "screen", "@screen").unwrap().is_none());
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        let saved: Vec<u8> = db
            .query_row("SELECT record FROM settled WHERE id='t1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(saved, [0]);
        assert_eq!(summaries(&app).unwrap().len(), 1);
        assert_eq!(bad_rows(&app.dot), 1);
    }

    #[test]
    fn pruning_verifies_the_record_before_removing_its_files() {
        let app = crate::daemon::test_support::app();
        let mut entries = settled_entries(&app, 1);
        entries[0].blobs.push(Blob {
            kind: "screen".into(),
            name: "@screen".into(),
            data: incompressible(1_200_000),
        });
        write(&app.dot, &entries).unwrap();
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        db.execute_batch("CREATE TRIGGER corrupt_prune AFTER UPDATE ON settled BEGIN UPDATE settled SET record=x'00' WHERE id=new.id; END;").unwrap();
        drop(db);
        assert!(
            prune(&app.dot, 1024 * 1024)
                .unwrap_err()
                .to_string()
                .contains("record verification")
        );
        assert!(
            !record(&app.dot, "t1")
                .unwrap()
                .unwrap()
                .archive_files_removed
        );
        assert_eq!(
            blob(&app.dot, "t1", "screen", "@screen").unwrap().unwrap(),
            entries[0].blobs[0].data
        );
    }

    #[test]
    fn archive_schema_is_complete_and_versioned_on_first_open() {
        let app = crate::daemon::test_support::app();
        write(&app.dot, &[]).unwrap();
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            1
        );
        for name in ["settled", "blobs", "checks"] {
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?",
                    [name],
                    |row| row.get::<_, usize>(0)
                )
                .unwrap(),
                1,
                "{name}"
            );
        }
    }

    #[test]
    fn opening_the_current_v0_layout_stamps_it_without_rewriting_rows() {
        let app = crate::daemon::test_support::app();
        write(&app.dot, &[]).unwrap();
        let path = app.dot.join("archive.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("DROP TABLE IF EXISTS checks; PRAGMA user_version=0;")
            .unwrap();
        drop(db);
        drop(connection(&app.dot, false).unwrap());
        let db = Connection::open(&path).unwrap();
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert!(db.prepare("SELECT report FROM checks").is_ok());
    }

    #[test]
    fn a_future_archive_is_refused_without_changing_its_bytes() {
        let app = crate::daemon::test_support::app();
        let path = app.dot.join("archive.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("PRAGMA user_version=2; CREATE TABLE future(value TEXT);")
            .unwrap();
        drop(db);
        let before = fs::read(&path).unwrap();
        for create in [false, true] {
            let error = connection(&app.dot, create)
                .err()
                .expect("future version must be refused");
            assert!(
                error.to_string().contains(&path.display().to_string()),
                "{error}"
            );
            assert!(error.to_string().contains('2'), "{error}");
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }

    fn settled_entries(_app: &App, count: usize) -> Vec<Entry> {
        (1..=count)
            .map(|n| {
                let mut task = crate::daemon::test_support::task();
                task.id = format!("t{n}");
                task.settled = true;
                task.settled_at = Some(n as u64);
                Entry {
                    task,
                    blobs: Vec::new(),
                }
            })
            .collect()
    }

    #[test]
    fn archive_summaries_use_current_display_rules_and_record_facts() {
        let app = crate::daemon::test_support::app();
        let entries = settled_entries(&app, 1);
        let expected = app.projected_view(&entries[0].task, false);
        write(&app.dot, &entries).unwrap();
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        let stored: String = db
            .query_row("SELECT summary FROM settled", [], |row| row.get(0))
            .unwrap();
        assert!(stored.is_empty(), "new writes contain no presentation");
        let mut obsolete = expected.clone();
        obsolete.title = "obsolete title".into();
        obsolete.workspace_status.detail = "obsolete display · settled years ago".into();
        obsolete.settled_at = Some(999);
        db.execute(
            "UPDATE settled SET summary=?",
            [serde_json::to_string(&obsolete).unwrap()],
        )
        .unwrap();
        drop(db);
        let rows = summaries(&app).unwrap();
        assert_eq!(rows[0].title, expected.title);
        assert_eq!(
            rows[0].workspace_status.detail,
            expected.workspace_status.detail
        );
        assert_eq!(rows[0].settled_at, Some(1));
    }

    #[test]
    fn one_bad_record_does_not_hide_the_other_nineteen_tasks() {
        let app = crate::daemon::test_support::app();
        write(&app.dot, &settled_entries(&app, 20)).unwrap();
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        db.execute("UPDATE settled SET record=x'00' WHERE id='t7'", [])
            .unwrap();
        drop(db);
        let rows = summaries(&app).unwrap();
        assert_eq!(rows.len(), 19);
        assert!(rows.iter().all(|row| row.id != "t7"));
        for _ in 0..5 {
            let state = app.state_view();
            assert_eq!(state.archive_bad_rows, 1);
            assert_eq!(state.tasks.len(), 19);
        }
        let log = || fs::read_to_string(app.dot.join("daemon.log")).unwrap();
        assert_eq!(log().matches("skipped archived record t7:").count(), 1);
        let mut task = record(&app.dot, "t1").unwrap().unwrap();
        task.title = "Changed archive".into();
        update(&app.dot, &task).unwrap();
        assert_eq!(summaries(&app).unwrap().len(), 19);
        assert_eq!(log().matches("skipped archived record t7:").count(), 2);
        // A second decode failure: valid compression containing invalid JSON.
        release(&app.dot);
        let db = Connection::open(app.dot.join("archive.db")).unwrap();
        db.execute(
            "UPDATE settled SET record=? WHERE id='t7'",
            [compress(b"{").unwrap()],
        )
        .unwrap();
        drop(db);
        changed(&app.dot);
        assert_eq!(summaries(&app).unwrap().len(), 19);
        assert_eq!(bad_rows(&app.dot), 1);
    }

    #[test]
    fn archived_summary_dependencies_use_record_facts_without_reentering_projection() {
        let app = crate::daemon::test_support::app();
        let mut entries = settled_entries(&app, 2);
        entries[0].task.spec_inputs.id = "source".into();
        entries[1].task.spec_inputs.id = "consumer".into();
        entries[1].task.spec_inputs.after = vec!["source".into()];
        write(&app.dot, &entries).unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(summary_rows(&app));
        });
        let rows = receive
            .recv_timeout(crate::test_wait::LIMIT)
            .expect("summary projection must not recursively wait on itself")
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].input_task_ids, ["t1"]);
    }

    fn board(app: &App) -> Option<TaskView> {
        app.state_view()
            .tasks
            .into_iter()
            .find(|task| task.id == "t1")
    }

    /// Reads the board and returns the sqlite connections that read opened.
    fn board_opens(app: &App) -> (Option<TaskView>, usize) {
        let before = opens();
        let view = board(app);
        (view, opens() - before)
    }

    #[tokio::test]
    async fn settle_update_and_undo_each_show_in_the_next_board() {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let request = |settled| {
            Json(Settle {
                settled,
                force: false,
            })
        };
        let _ = board(&app);

        let _ = settle(State(app.clone()), UrlPath("t1".into()), request(true))
            .await
            .unwrap();
        assert!(app.store.lock().unwrap().tasks.is_empty(), "t1 is archived");
        let (view, read) = board_opens(&app);
        assert!(view.unwrap().settled, "the settle shows on the next board");
        assert_eq!(read, 1, "the first board after a write reads sqlite once");
        let (view, read) = board_opens(&app);
        assert!(view.unwrap().settled);
        assert_eq!(read, 0, "an unchanged archive is not read again");

        app.with_task("t1", |task| {
            task.title = "Renamed while archived".into();
            Ok(())
        })
        .unwrap();
        let (view, read) = board_opens(&app);
        assert_eq!(view.unwrap().title, "Renamed while archived");
        assert_eq!(read, 1);

        let _ = settle(State(app.clone()), UrlPath("t1".into()), request(false))
            .await
            .unwrap();
        let (view, _) = board_opens(&app);
        assert!(!view.unwrap().settled, "the undo shows on the next board");
        assert!(
            summaries(&app).unwrap().iter().all(|view| view.id != "t1"),
            "the undone row left the archive"
        );
    }

    #[tokio::test]
    async fn a_board_read_after_a_tick_opens_no_sqlite_and_takes_no_slot_gate() {
        use crate::daemon::test_support::{app, task};
        let main = app();
        let peers: Vec<_> = (0..3).map(|_| app()).collect();
        for peer in &peers {
            for id in ["t1", "t2"] {
                let mut live = task();
                live.id = id.into();
                live.agent = Some(crate::model::Agent::Codex);
                peer.store.lock().unwrap().tasks.push(live);
            }
        }
        let tenants: Vec<_> = std::iter::once(&main).chain(&peers).collect();
        let weak: Vec<_> = tenants
            .iter()
            .map(|app| std::sync::Arc::downgrade(app))
            .collect();
        for tenant in &tenants {
            *tenant.machine_peers.lock().unwrap() = weak.clone();
        }
        let mut settled = task();
        settled.settled = true;
        settled.settled_at = Some(crate::model::now_ms());
        main.store.lock().unwrap().tasks.push(settled);
        archive_tasks(&main, &["t1".into()]).await.unwrap();
        let mut live = task();
        live.id = "t2".into();
        live.agent = Some(crate::model::Agent::Codex);
        main.store.lock().unwrap().tasks.push(live);
        let _starting = peers[0].starting("t1");
        // One tick in each tenant: read the slot pool, then build the board.
        for tenant in &tenants {
            crate::check_slots::Pool::project(&tenant.dot)
                .refresh()
                .unwrap();
            tenant.state_view();
        }
        let gates = || crate::check_slots::GATES.with(std::cell::Cell::get);
        let (sqlite, gate) = (opens(), gates());
        let board = main.state_view();
        assert_eq!(opens() - sqlite, 0, "sqlite opens per board read");
        assert_eq!(gates() - gate, 0, "check-slot gate locks per board read");
        assert!(
            board
                .tasks
                .iter()
                .any(|view| view.id == "t1" && view.settled)
        );
        assert!(
            board
                .tasks
                .iter()
                .any(|view| view.id == "t2" && !view.settled)
        );
        assert_eq!(board.server_busy_agents, Some(1));
    }

    #[tokio::test]
    async fn lookups_for_ids_that_are_not_archived_open_no_archive() {
        use crate::daemon::test_support::app;
        let empty = app();
        assert!(record(&empty.dot, "t1").unwrap().is_none());
        assert!(empty.task("t1").is_err());
        assert_eq!(opens(), 0, "no archive file means no open");
        assert!(!empty.dot.join("archive.db").exists());

        let app = app();
        super::super::archive_settled(&app, "t1").await;
        let before = opens();
        for id in ["", crate::daemon::ROOT, "t1.1", "root.1"] {
            assert!(record(&app.dot, id).unwrap().is_none(), "{id:?}");
            assert!(blob(&app.dot, id, "diff", "@diff").unwrap().is_none());
            assert!(workspace(&app.dot, id).unwrap().is_empty());
            if id != crate::daemon::ROOT {
                assert!(app.task(id).is_err());
                assert!(app.run(id).is_err());
            }
        }
        assert_eq!(opens() - before, 0, "ids that are never archived");
        assert!(app.task("t404").is_err());
        let loaded = opens() - before;
        assert!(loaded <= 1, "the first lookup may load the index once");
        for _ in 0..20 {
            assert!(app.task("t404").is_err());
            assert!(app.task("t1.1").is_err());
            assert!(blob(&app.dot, "t404", "diff", "@diff").unwrap().is_none());
            assert!(workspace(&app.dot, "t404").unwrap().is_empty());
        }
        assert_eq!(
            opens() - before,
            loaded,
            "unknown ids after the index loads"
        );
    }

    #[tokio::test]
    async fn archived_reads_share_one_connection_until_the_archive_changes() {
        use crate::daemon::test_support::app;
        let app = app();
        super::super::archive_settled(&app, "t1").await;
        let before = opens();
        let read = |dot: &Path| {
            let opened = opens();
            for _ in 0..25 {
                assert_eq!(record(dot, "t1").unwrap().unwrap().id, "t1");
                assert!(blob(dot, "t1", "diff", "@diff").unwrap().is_some());
                assert_eq!(workspace(dot, "t1").unwrap().len(), 1);
                assert!(checks(dot, "t1").unwrap().is_empty());
            }
            opens() - opened
        };
        // OPENS is per thread, so each reader reports its own count.
        let threaded: usize = std::thread::scope(|scope| {
            let readers: Vec<_> = (0..4).map(|_| scope.spawn(|| read(&app.dot))).collect();
            readers
                .into_iter()
                .map(|reader| reader.join().unwrap())
                .sum()
        });
        read(&app.dot);
        let opened = threaded + opens() - before;
        assert!(opened <= 1, "five readers opened {opened} connections");

        app.with_task("t1", |task| {
            task.title = "Renamed while archived".into();
            Ok(())
        })
        .unwrap();
        let after_write = opens();
        assert_eq!(app.task("t1").unwrap().title, "Renamed while archived");
        read(&app.dot);
        assert!(opens() - after_write <= 1, "one reopen after a write");

        super::super::restore(&app, "t1").unwrap();
        assert!(record(&app.dot, "t1").unwrap().is_none(), "restored");
        assert!(blob(&app.dot, "t1", "diff", "@diff").unwrap().is_none());
        assert_eq!(app.task("t1").unwrap().title, "Renamed while archived");
        super::super::archive_tasks(&app, &["t1".into()])
            .await
            .unwrap();
        assert_eq!(
            record(&app.dot, "t1").unwrap().unwrap().title,
            "Renamed while archived"
        );
    }

    #[test]
    fn summary_reads_strip_visual_without_rewriting_the_archive() {
        let app = crate::daemon::test_support::app();
        let mut task = crate::daemon::test_support::task();
        task.settled = true;
        task.review_history.push(
            serde_json::from_value(serde_json::json!({
                "reviewer":"reviewer", "state":"passed", "summary":"Verified",
                "at_steps":1, "requested_at":1, "finished_at":2,
                "visual":{"directory":"/tmp/visual", "captures":[{
                    "id":"capture", "task":"t1", "at":1, "kind":"terminal",
                    "terminal":"t1", "rows":24, "cols":80, "vt":"saved vt", "plain":"saved text"
                }]}
            }))
            .unwrap(),
        );
        write(
            &app.dot,
            &[Entry {
                task,
                blobs: Vec::new(),
            }],
        )
        .unwrap();
        let rows = summary_rows(&app).unwrap();
        assert!(rows[0].review_history[0].visual.is_none());
        let again = summary_rows(&app).unwrap();
        assert!(Arc::ptr_eq(&rows, &again));
        assert_eq!(
            record(&app.dot, "t1").unwrap().unwrap().review_history[0]
                .visual
                .as_ref()
                .unwrap()
                .captures
                .len(),
            1
        );
        let reader = reader(&app.dot).unwrap().unwrap();
        let stored: String = reader
            .query(|conn| {
                conn.query_row("SELECT summary FROM settled WHERE id='t1'", [], |row| {
                    row.get(0)
                })
            })
            .unwrap();
        assert!(stored.is_empty());
    }

    #[test]
    fn cached_rows_keep_the_settlement_timestamp_without_display_age() {
        let app = crate::daemon::test_support::app();
        let entries = settled_entries(&app, 1);
        write(&app.dot, &entries).unwrap();
        let rows = summary_rows(&app).unwrap();
        assert_eq!(rows[0].settled_at, Some(1));
        assert!(!rows[0].workspace_status.detail.contains("ago"));
    }
}
