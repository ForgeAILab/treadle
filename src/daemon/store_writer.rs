//! Coalesce ordinary snapshots and keep durable checkpoints in revision order.

use crate::model::Store;
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

type Sink<T> = dyn Fn(&Path, &T, bool) -> io::Result<()> + Send + Sync;
pub(super) type WriteErrors = Arc<Mutex<std::collections::BTreeMap<PathBuf, String>>>;

pub(super) fn for_path<T: Clone + Serialize + Send + Sync + 'static>(
    slot: &Mutex<Option<Arc<Writer<T>>>>,
    path: &Path,
    errors: WriteErrors,
) -> io::Result<Arc<Writer<T>>> {
    let mut writer = slot.lock().unwrap();
    if writer.as_ref().is_none_or(|writer| writer.path != path) {
        let created = Writer::with_sink(
            path.to_path_buf(),
            Duration::from_millis(250),
            Arc::new(write_snapshot),
            errors.clone(),
        )
        .inspect_err(|error| {
            errors.lock().unwrap().insert(
                path.to_path_buf(),
                format!("Failed to save {}: {error}", path.display()),
            );
        })?;
        *writer = Some(Arc::new(created));
    }
    Ok(writer.as_ref().unwrap().clone())
}

pub(super) async fn flush_mutations(
    axum::extract::State(app): axum::extract::State<super::Shared>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = request.uri().path();
    let mutation = !matches!(request.method().as_str(), "GET" | "HEAD" | "OPTIONS")
        && !path.starts_with("/api/cua/")
        && !path.ends_with("/input");
    let response = next.run(request).await;
    if mutation
        && response.status().is_success()
        && let Err(error) = app.flush_store().await
    {
        return error.into_response();
    }
    response
}

pub(super) struct Job<T = Store> {
    revision: u64,
    store: T,
}

struct Pending<T> {
    revision: u64,
    latest: Option<Arc<Job<T>>>,
}

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self {
            revision: 0,
            latest: None,
        }
    }
}

#[derive(Default)]
struct Written {
    revision: u64,
    durable: u64,
    failed_revision: Option<u64>,
    writes: usize,
}

struct Shared<T> {
    path: PathBuf,
    pending: Mutex<Pending<T>>,
    written: Mutex<Written>,
    errors: WriteErrors,
    sink: Arc<Sink<T>>,
}

impl<T> Shared<T> {
    fn write(&self, job: &Job<T>, durable: bool) -> io::Result<()> {
        let mut written = self.written.lock().unwrap();
        if written
            .failed_revision
            .is_some_and(|failed| job.revision < failed && written.revision < failed)
        {
            return Err(io::Error::other(format!(
                "refusing an older snapshot of {} after a newer write failed",
                self.path.display()
            )));
        }
        let result = if job.revision <= written.revision {
            if durable && written.durable < written.revision {
                sync_snapshot(&self.path).map(|()| written.durable = written.revision)
            } else {
                return Ok(());
            }
        } else {
            (self.sink)(&self.path, &job.store, durable).map(|()| {
                written.revision = job.revision;
                written.writes += 1;
                if durable {
                    written.durable = job.revision;
                }
            })
        };
        let mut errors = self.errors.lock().unwrap();
        if let Err(error) = &result {
            written.failed_revision = Some(job.revision.max(written.revision));
            errors.insert(
                self.path.clone(),
                format!("Failed to save {}: {error}", self.path.display()),
            );
        } else {
            written.failed_revision = None;
            errors.remove(&self.path);
        }
        result
    }

    fn flush(&self) -> io::Result<()> {
        let latest = self.pending.lock().unwrap().latest.clone();
        if let Some(job) = latest {
            self.write(&job, false)?;
        }
        Ok(())
    }

    fn flush_durable(&self) -> io::Result<()> {
        let latest = self.pending.lock().unwrap().latest.clone();
        if let Some(job) = latest {
            self.write(&job, true)?;
        }
        Ok(())
    }
}

pub(super) struct Writer<T = Store> {
    pub(super) path: PathBuf,
    shared: Arc<Shared<T>>,
    signal: Option<mpsc::SyncSender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl<T: Clone + Serialize + Send + Sync + 'static> Writer<T> {
    #[cfg(test)]
    pub(super) fn new(path: PathBuf) -> io::Result<Self> {
        Self::with_sink(
            path,
            Duration::from_millis(250),
            Arc::new(write_snapshot),
            Default::default(),
        )
    }

    fn with_sink(
        path: PathBuf,
        delay: Duration,
        sink: Arc<Sink<T>>,
        errors: WriteErrors,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            path: path.clone(),
            pending: Mutex::default(),
            written: Mutex::default(),
            errors,
            sink,
        });
        let (signal, receiver) = mpsc::sync_channel(1);
        let target = shared.clone();
        let worker = thread::Builder::new()
            .name("treadle-state".into())
            .spawn(move || {
                while receiver.recv().is_ok() {
                    let deadline = Instant::now() + delay;
                    let mut closing = false;
                    loop {
                        match receiver
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        {
                            Ok(()) => {}
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                closing = true;
                                break;
                            }
                        }
                    }
                    if let Err(error) = target.flush() {
                        eprintln!("treadle: failed to save state: {error}");
                    }
                    if closing {
                        return;
                    }
                }
                if let Err(error) = target.flush() {
                    eprintln!("treadle: failed to save state: {error}");
                }
            })?;
        Ok(Self {
            path,
            shared,
            signal: Some(signal),
            worker: Some(worker),
        })
    }

    fn snapshot(&self, store: &T, publish: bool) -> Arc<Job<T>> {
        let mut pending = self.shared.pending.lock().unwrap();
        pending.revision += 1;
        let job = Arc::new(Job {
            revision: pending.revision,
            store: store.clone(),
        });
        if publish {
            pending.latest = Some(job.clone());
        }
        job
    }

    pub(super) fn queue(&self, store: &T) {
        self.snapshot(store, true);
        let _ = self.signal.as_ref().unwrap().try_send(());
    }

    pub(super) fn checkpoint(&self, store: &T) -> Arc<Job<T>> {
        self.snapshot(store, false)
    }

    pub(super) fn write_checkpoint(&self, job: &Job<T>) -> io::Result<()> {
        self.shared.write(job, true)
    }

    pub(super) fn flush(&self) -> io::Result<()> {
        self.shared.flush()
    }

    pub(super) fn flush_durable(&self) -> io::Result<()> {
        self.shared.flush_durable()
    }
}

impl<T> Drop for Writer<T> {
    fn drop(&mut self) {
        self.signal.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Compact JSON: the board is rewritten often, and nothing reads it as text.
fn write_snapshot<T: Serialize>(path: &Path, store: &T, durable: bool) -> io::Result<()> {
    let bytes = serde_json::to_vec(store).map_err(io::Error::other)?;
    write_atomic(path, &bytes, durable)?;
    if durable {
        last_good(path, &bytes)?;
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8], durable: bool) -> io::Result<()> {
    let temporary = path.with_file_name(format!(
        "{}.tmp",
        path.file_name().unwrap().to_string_lossy()
    ));
    let mut file = fs::File::create(&temporary)?;
    file.write_all(bytes)?;
    if durable {
        file.sync_all()?;
    }
    fs::rename(temporary, path)?;
    if durable {
        sync_parent(path)?;
    }
    Ok(())
}

fn sync_parent(path: &Path) -> io::Result<()> {
    fs::File::open(path.parent().unwrap_or_else(|| Path::new(".")))?.sync_all()
}

fn last_good(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.file_name().is_some_and(|name| name == "state.json") {
        write_atomic(&path.with_extension("json.last-good"), bytes, true)?;
    }
    Ok(())
}

fn sync_snapshot(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()?;
    sync_parent(path)?;
    last_good(path, &fs::read(path)?)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{TestDir, app, task};

    #[tokio::test]
    async fn successful_mutations_are_saved_before_the_http_response() {
        use axum::{Router, extract::State, http::StatusCode, middleware, routing::post};
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        app.store.lock().unwrap().tasks.push(task());
        let router = Router::new()
            .route(
                "/change",
                post(|State(app): State<super::super::Shared>| async move {
                    app.with_run("t1", |run| run.last_progress_at = Some(17))
                        .unwrap();
                    StatusCode::NO_CONTENT
                }),
            )
            .with_state(app.clone())
            .layer(middleware::from_fn_with_state(app.clone(), flush_mutations));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        assert!(
            reqwest::Client::new()
                .post(format!("http://{address}/change"))
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let saved: Store = serde_json::from_slice(&fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(saved.tasks[0].run.last_progress_at, Some(17));
        assert!(!app.state_file.with_extension("json.last-good").exists());
        server.abort();
    }
    use super::*;

    #[test]
    fn many_run_updates_coalesce_and_the_final_value_is_flushed_on_drop() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        app.store.lock().unwrap().tasks.push(task());
        for value in 1..=100 {
            app.with_run("t1", |run| run.last_progress_at = Some(value))
                .unwrap();
        }
        let writer = app.store_writer().unwrap();
        writer.flush().unwrap();
        let writes = writer.shared.written.lock().unwrap().writes;
        assert!((1..=2).contains(&writes), "{writes} writes for 100 updates");
        app.with_run("t1", |run| run.last_progress_at = Some(101))
            .unwrap();
        drop(writer);
        drop(app);
        let saved: Store =
            serde_json::from_slice(&fs::read(dir.0.join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.tasks[0].run.last_progress_at, Some(101));
    }

    #[test]
    fn time_accounting_writes_only_when_a_sample_changes_the_record() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        let mut hibernated = task();
        hibernated.run.hibernated = true;
        app.store.lock().unwrap().tasks.push(hibernated);
        let writer = app.store_writer().unwrap();
        let writes = || {
            writer.flush().unwrap();
            writer.shared.written.lock().unwrap().writes
        };
        // Ten samples are what 100 ticks take.
        for _ in 0..10 {
            super::super::monitor::account_time(&app, 5_000);
            writes();
        }
        assert_eq!(writes(), 10);
        for _ in 0..10 {
            super::super::monitor::account_time(&app, 0);
        }
        assert_eq!(writes(), 10, "a sample with nothing new writes nothing");
        let saved: Store = serde_json::from_slice(&fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(saved.tasks[0].run.time.hibernated_ms, 50_000);
    }

    #[test]
    fn snapshots_are_compact_json_written_through_a_temporary_file() {
        let dir = TestDir::new();
        let path = dir.0.join("state.json");
        let mut store = Store::default();
        store.tasks.push(task());
        write_snapshot(&path, &store, true).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes, serde_json::to_vec(&store).unwrap());
        assert!(!bytes.contains(&b'\n'));
        assert!(!path.with_extension("json.tmp").exists());
        // The rename replaces the file instead of rewriting it in place.
        use std::os::unix::fs::MetadataExt;
        let before = fs::metadata(&path).unwrap().ino();
        let _reader = fs::File::open(&path).unwrap();
        write_snapshot(&path, &store, false).unwrap();
        assert_ne!(fs::metadata(&path).unwrap().ino(), before);
    }

    #[test]
    fn an_older_checkpoint_cannot_overwrite_a_newer_snapshot() {
        let dir = TestDir::new();
        let writer = Writer::new(dir.0.join("state.json")).unwrap();
        let mut store = Store::default();
        store.next_task = 10;
        let old = writer.checkpoint(&store);
        store.next_task = 20;
        let new = writer.checkpoint(&store);
        writer.write_checkpoint(&new).unwrap();
        writer.write_checkpoint(&old).unwrap();
        let saved: Store = serde_json::from_slice(&fs::read(&writer.path).unwrap()).unwrap();
        assert_eq!(saved.next_task, 20);
    }

    #[test]
    fn ordinary_flushes_leave_last_good_until_a_durable_checkpoint() {
        let dir = TestDir::new();
        let path = dir.0.join("state.json");
        let backup = path.with_extension("json.last-good");
        let flags = Arc::new(Mutex::new(Vec::new()));
        let observed = flags.clone();
        let writer = Writer::with_sink(
            path.clone(),
            Duration::from_secs(60),
            Arc::new(move |path, store: &Store, durable| {
                observed.lock().unwrap().push(durable);
                write_snapshot(path, store, durable)
            }),
            Default::default(),
        )
        .unwrap();
        let mut store = Store::default();
        writer.queue(&store);
        writer.flush().unwrap();
        assert_eq!(*flags.lock().unwrap(), [false]);
        assert!(!backup.exists());
        writer.flush_durable().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), fs::read(&path).unwrap());
        assert_eq!(writer.shared.written.lock().unwrap().durable, 1);

        let old = writer.checkpoint(&store);
        store.next_task = 20;
        writer.queue(&store);
        writer.flush().unwrap();
        let good: Store = serde_json::from_slice(&fs::read(&backup).unwrap()).unwrap();
        assert_eq!(good.next_task, 0);
        writer.write_checkpoint(&old).unwrap();
        let good: Store = serde_json::from_slice(&fs::read(&backup).unwrap()).unwrap();
        assert_eq!(
            good.next_task, 20,
            "an old checkpoint backs up the newer on-disk board"
        );
        store.next_task = 30;
        writer.write_checkpoint(&writer.checkpoint(&store)).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), fs::read(&path).unwrap());
        assert_eq!(*flags.lock().unwrap(), [false, false, true]);
    }

    #[test]
    fn a_failed_backup_cannot_let_an_older_snapshot_replace_the_checkpoint() {
        let dir = TestDir::new();
        let path = dir.0.join("state.json");
        let backup = path.with_extension("json.last-good");
        let writer = Writer::new(path.clone()).unwrap();
        let mut store = Store::default();
        writer.queue(&store);
        store.next_task = 20;
        let checkpoint = writer.checkpoint(&store);
        fs::create_dir(&backup).unwrap();
        assert!(writer.write_checkpoint(&checkpoint).is_err());
        assert!(writer.flush().is_err());
        let saved: Store = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.next_task, 20);
        fs::remove_dir(&backup).unwrap();
        writer.write_checkpoint(&checkpoint).unwrap();
        writer.flush().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), fs::read(&path).unwrap());
        assert!(writer.shared.errors.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn background_write_failures_stay_in_server_state_until_a_write_succeeds() {
        let app = app();
        let failing = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let inject = failing.clone();
        let (observed, failures) = mpsc::channel();
        let writer = Arc::new(
            Writer::with_sink(
                app.state_file.clone(),
                Duration::ZERO,
                Arc::new(move |path, store, durable| {
                    if inject.load(std::sync::atomic::Ordering::SeqCst) {
                        observed.send(()).unwrap();
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "injected write failure",
                        ));
                    }
                    write_snapshot(path, store, durable)
                }),
                app.board_write_error.clone(),
            )
            .unwrap(),
        );
        *app.persistence.lock().unwrap() = Some(writer.clone());
        app.persist(&Store::default());
        failures.recv_timeout(crate::test_wait::LIMIT).unwrap();
        crate::test_wait::until("retained write failure", || app.board_write_error());
        app.persist_root(&super::super::RootRecord::default());
        app.root_persistence
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .flush()
            .unwrap();
        assert!(
            app.board_write_error().is_some(),
            "a successful root write cannot hide a failed board write"
        );
        for _ in 0..2 {
            let state = super::super::views::get_state(axum::extract::State(app.clone()))
                .await
                .unwrap();
            let json = serde_json::to_value(state.0).unwrap();
            assert!(
                json["board_write_error"]
                    .as_str()
                    .unwrap()
                    .contains("injected write failure")
            );
        }
        failing.store(false, std::sync::atomic::Ordering::SeqCst);
        writer.flush().unwrap();
        assert!(app.board_write_error().is_none());
        let state = super::super::views::get_state(axum::extract::State(app.clone()))
            .await
            .unwrap();
        assert!(serde_json::to_value(state.0).unwrap()["board_write_error"].is_null());
    }

    #[test]
    fn task_creation_is_a_durable_checkpoint() {
        let app = app();
        let created = super::super::tasks::create_task_record(
            &app,
            super::super::tasks::CreateTask {
                title: "Checkpoint".into(),
                module: "core-board".into(),
                ..Default::default()
            },
            true,
        )
        .unwrap()
        .0;
        let saved: Store = serde_json::from_slice(
            &fs::read(app.state_file.with_extension("json.last-good")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.tasks[0].id, created.id);
        let writer = app.store_writer().unwrap();
        let written = writer.shared.written.lock().unwrap();
        assert_eq!(written.durable, written.revision);
    }

    #[tokio::test]
    async fn dispatch_landing_and_settlement_refresh_durable_backups() {
        use axum::{
            Json,
            extract::{Path as UrlPath, State},
        };
        let dir = TestDir::new();
        let app = super::super::test_support::git_workspace(&dir).await;
        let mut config = app.reload_config();
        config.merge.check = None;
        config.settle_cleanup = crate::config::SettleCleanup::Keep;
        config.write_atomic(&app.config_file).unwrap();
        app.with_task("t1", |task| {
            task.manual = true;
            Ok(())
        })
        .unwrap();
        let flags = Arc::new(Mutex::new(Vec::new()));
        let observed = flags.clone();
        let writer = Arc::new(
            Writer::with_sink(
                app.state_file.clone(),
                Duration::from_secs(60),
                Arc::new(move |path, store, durable| {
                    observed.lock().unwrap().push(durable);
                    write_snapshot(path, store, durable)
                }),
                app.board_write_error.clone(),
            )
            .unwrap(),
        );
        *app.persistence.lock().unwrap() = Some(writer);
        let backup = || -> Store {
            serde_json::from_slice(
                &fs::read(app.state_file.with_extension("json.last-good")).unwrap(),
            )
            .unwrap()
        };
        super::super::dispatch::dispatch(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(serde_json::from_value(serde_json::json!({"agent":"shell"})).unwrap()),
        )
        .await
        .unwrap();
        let dispatched = backup().tasks.remove(0);
        assert!(dispatched.dispatched_at.is_some());
        assert!(dispatched.run.hosted.as_ref().unwrap().target.is_some());
        assert!(flags.lock().unwrap().iter().any(|durable| *durable));
        app.term("t1").unwrap().kill_and_wait().await;
        // The terminal exit callback may still be accounting for the stopped shell.
        app.with_run("t1", |run| {
            run.running = false;
            run.stopped = true;
        })
        .unwrap();
        app.store
            .lock()
            .unwrap()
            .merge_queue
            .push(crate::merge::QueueItem {
                task: "t1".into(),
                when_ready: false,
                settle: false,
                waiting_resolution: false,
            });
        flags.lock().unwrap().clear();
        let landed = super::super::merges::merge_task(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(super::super::merges::Request {
                settle: false,
                when_ready: false,
            }),
        )
        .await
        .unwrap()
        .0;
        let merged = backup().tasks.remove(0).merge.unwrap();
        assert_eq!(merged.commit, landed.commit);
        assert_eq!(merged.state, crate::merge::State::Merged);
        assert!(
            backup().merge_queue.is_empty(),
            "the landed checkpoint also removes its queue item"
        );
        assert!(app.store.lock().unwrap().merge_queue.is_empty());
        assert!(flags.lock().unwrap().iter().any(|durable| *durable));
        flags.lock().unwrap().clear();
        super::super::tasks::settle(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(super::super::tasks::Settle {
                settled: true,
                force: false,
            }),
        )
        .await
        .unwrap();
        assert!(
            backup().tasks.is_empty(),
            "settled records were durably archived out of the live board"
        );
        assert!(app.task("t1").unwrap().settled);
        assert!(flags.lock().unwrap().iter().any(|durable| *durable));
    }

    #[test]
    fn slow_persistence_does_not_hold_the_store_or_block_state_views() {
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        app.store.lock().unwrap().tasks.push(task());
        let (entered, waiting) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let released = Mutex::new(released);
        let sink = Arc::new(move |path: &Path, store: &Store, durable| {
            entered.send(()).unwrap();
            released
                .lock()
                .unwrap()
                .recv_timeout(crate::test_wait::LIMIT)
                .unwrap();
            write_snapshot(path, store, durable)
        });
        let writer = Arc::new(
            Writer::with_sink(
                app.state_file.clone(),
                Duration::from_millis(1),
                sink,
                app.board_write_error.clone(),
            )
            .unwrap(),
        );
        *app.persistence.lock().unwrap() = Some(writer.clone());
        app.with_run("t1", |run| run.last_progress_at = Some(7))
            .unwrap();
        waiting.recv_timeout(crate::test_wait::LIMIT).unwrap();
        // The sink stays held until the view has returned, so a view that
        // waited on persistence could not finish here.
        let (viewed, view) = mpsc::channel();
        let viewer = app.clone();
        thread::spawn(move || {
            let _ = viewed.send(viewer.state_view().tasks[0].last_progress_at);
        });
        assert_eq!(
            view.recv_timeout(crate::test_wait::LIMIT),
            Ok(Some(7)),
            "state_view waited for the held write"
        );
        release.send(()).unwrap();
        writer.flush().unwrap();
    }
}
