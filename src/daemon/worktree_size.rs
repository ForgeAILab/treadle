//! Worktree sizes: each unsettled owner's estimated disk use and the free
//! space on the worktree volume, measured off the request path and cached in
//! memory (docs/contract.md, "Worktree size").

use super::{App, ROOT};
use crate::config::Config;
use crate::model::{TaskRecord, TaskStatus, TaskView, now_ms};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// An owner whose agent worked since its last walk is walked again after this.
pub(super) const REFRESH_MS: u64 = 10 * 60 * 1000;

/// File lengths under `path`, including ignored build output, without
/// following symlinks. Prune uses the same estimate. A nested entry that
/// disappears during the walk counts as zero; a missing `path` is an error.
pub(super) fn directory_bytes(path: &Path) -> std::io::Result<u64> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut size = 0;
    for entry in std::fs::read_dir(path)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        size += directory_bytes(&entry.path())?;
    }
    Ok(size)
}

/// One unsettled owner with a worktree, as the state view sees it.
pub(super) struct Target {
    pub id: String,
    pub path: PathBuf,
    /// Dispatch setup has finished (or never ran).
    pub ready: bool,
    /// Its merge has landed.
    pub merged: bool,
    /// The latest time one of its agents was seen working.
    pub active_at: Option<u64>,
}

/// Free space is read again at most this often.
const FREE_MS: u64 = 60 * 1000;

/// A project's measurements. The state view only queues work and reads
/// results; one thread at a time walks, so a project never runs two walks.
#[derive(Default)]
pub(super) struct Sizes {
    inner: Mutex<Inner>,
    /// Tests hold this to keep a walk in progress.
    #[cfg(test)]
    hold: Mutex<()>,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, Entry>,
    /// Owners waiting for a walk, oldest first.
    queue: VecDeque<String>,
    /// A measuring thread is running.
    worker: bool,
    in_flight: usize,
    max_in_flight: usize,
    walks: u64,
    volume: Option<PathBuf>,
    free: Option<u64>,
    /// When free space was last requested.
    free_at: Option<u64>,
    free_due: bool,
}

struct Entry {
    path: PathBuf,
    /// The last finished walk; kept while the next one is queued.
    bytes: Option<u64>,
    /// When the latest walk was queued.
    queued_at: u64,
    /// The merge had landed when that walk was queued.
    merged: bool,
    /// One of its agents worked after that walk was queued.
    active: bool,
}

enum Job {
    Free(Option<PathBuf>),
    Walk(String, PathBuf),
}

static PROJECTS: LazyLock<Mutex<HashMap<PathBuf, Arc<Sizes>>>> = LazyLock::new(Default::default);

/// The measurements for the project whose `.treadle` folder is `dot`.
pub(super) fn project(dot: &Path) -> Arc<Sizes> {
    let mut projects = PROJECTS.lock().unwrap();
    if let Some(sizes) = projects.get(dot) {
        return sizes.clone();
    }
    projects.entry(dot.to_path_buf()).or_default().clone()
}

/// A task view's `worktree_bytes`: owners only, null once settled.
pub(super) fn bytes(app: &App, task: &TaskRecord) -> Option<u64> {
    (task.id != ROOT && !task.settled && task.workspace.is_none())
        .then(|| project(&app.dot).bytes(&task.id))
        .flatten()
}

/// Hands the state view's owners to the measurer and returns the cached free
/// space. Only reads memory; walks and `statvfs` run on the measurer's thread.
pub(super) fn observe(
    app: &App,
    config: &Config,
    records: &[TaskRecord],
    views: &[TaskView],
) -> Option<u64> {
    let now = now_ms();
    let targets: Vec<_> = records
        .iter()
        .filter(|task| task.id != ROOT && !task.settled && task.workspace.is_none())
        .filter_map(|task| {
            let path = task.worktree.clone()?;
            let active_at = views
                .iter()
                .filter(|view| {
                    !view.settled
                        && (view.id == task.id || view.workspace.as_deref() == Some(&task.id))
                })
                .filter_map(|view| {
                    if view.activity_status == TaskStatus::Working {
                        Some(now)
                    } else {
                        view.last_progress_at
                    }
                })
                .max();
            Some(Target {
                id: task.id.clone(),
                path,
                ready: task.setup.as_ref().is_none_or(|setup| !setup.running),
                merged: task
                    .merge
                    .as_ref()
                    .is_some_and(|record| record.state == crate::merge::State::Merged),
                active_at,
            })
        })
        .collect();
    let volume = if app.has_git() {
        crate::worktrees::root(
            &app.repo,
            config.worktree_dir.as_deref(),
            dirs::home_dir().as_deref(),
        )
        .unwrap_or_else(|_| app.dot.join("worktrees"))
    } else {
        app.dot.join("worktrees")
    };
    let sizes = project(&app.dot);
    sizes.observe(&targets, &volume, now);
    sizes.free()
}

impl Sizes {
    /// Records what the state view saw and queues the walks that are due:
    /// after setup, after the merge lands, and at most every
    /// [`REFRESH_MS`] while an agent works. Owners missing from `targets`
    /// (settled or gone) lose their measurement. Never walks on the caller's
    /// thread.
    pub(super) fn observe(self: &Arc<Self>, targets: &[Target], volume: &Path, now: u64) {
        let mut inner = self.inner.lock().unwrap();
        let Inner { entries, queue, .. } = &mut *inner;
        entries.retain(|id, _| targets.iter().any(|target| &target.id == id));
        queue.retain(|id| entries.contains_key(id));
        for target in targets.iter().filter(|target| target.ready) {
            let due = match entries.get_mut(&target.id) {
                None => true,
                Some(entry) if entry.path != target.path => {
                    entry.bytes = None;
                    true
                }
                Some(entry) => {
                    entry.active |= target.active_at.is_some_and(|at| at > entry.queued_at);
                    (target.merged && !entry.merged)
                        || (entry.active && now >= entry.queued_at.saturating_add(REFRESH_MS))
                }
            };
            if !due {
                continue;
            }
            let entry = entries.entry(target.id.clone()).or_insert_with(|| Entry {
                path: target.path.clone(),
                bytes: None,
                queued_at: now,
                merged: false,
                active: false,
            });
            entry.path.clone_from(&target.path);
            entry.queued_at = now;
            entry.merged = target.merged;
            entry.active = false;
            if !queue.contains(&target.id) {
                queue.push_back(target.id.clone());
            }
        }
        if inner.volume.as_deref() != Some(volume)
            || inner
                .free_at
                .is_none_or(|at| now >= at.saturating_add(FREE_MS))
        {
            inner.volume = Some(volume.to_path_buf());
            inner.free_at = Some(now);
            inner.free_due = true;
        }
        if (inner.free_due || !inner.queue.is_empty()) && !inner.worker {
            inner.worker = true;
            let sizes = self.clone();
            let spawned = std::thread::Builder::new()
                .name("worktree-size".into())
                .spawn(move || sizes.work());
            if let Err(error) = spawned {
                inner.worker = false;
                eprintln!("treadle: could not start the worktree size thread: {error}");
            }
        }
    }

    /// Runs queued jobs until none are left, one walk at a time.
    fn work(&self) {
        loop {
            let job = {
                let mut inner = self.inner.lock().unwrap();
                if inner.free_due {
                    inner.free_due = false;
                    Job::Free(inner.volume.clone())
                } else if let Some(id) = inner.queue.pop_front() {
                    let Some(path) = inner.entries.get(&id).map(|entry| entry.path.clone())
                    else {
                        continue;
                    };
                    inner.in_flight += 1;
                    inner.max_in_flight = inner.max_in_flight.max(inner.in_flight);
                    Job::Walk(id, path)
                } else {
                    inner.worker = false;
                    return;
                }
            };
            match job {
                Job::Free(volume) => {
                    let free = volume.as_deref().and_then(free_bytes);
                    self.inner.lock().unwrap().free = free;
                }
                Job::Walk(id, path) => {
                    #[cfg(test)]
                    let held = self.hold.lock().unwrap();
                    let bytes = directory_bytes(&path).ok();
                    #[cfg(test)]
                    drop(held);
                    let mut inner = self.inner.lock().unwrap();
                    inner.in_flight -= 1;
                    inner.walks += 1;
                    if let Some(entry) = inner.entries.get_mut(&id)
                        && entry.path == path
                    {
                        entry.bytes = bytes;
                    }
                }
            }
        }
    }

    pub(super) fn bytes(&self, id: &str) -> Option<u64> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .get(id)
            .and_then(|entry| entry.bytes)
    }

    pub(super) fn free(&self) -> Option<u64> {
        self.inner.lock().unwrap().free
    }

    #[cfg(test)]
    fn stats(&self) -> Stats {
        let inner = self.inner.lock().unwrap();
        Stats {
            walks: inner.walks,
            in_flight: inner.in_flight,
            max_in_flight: inner.max_in_flight,
            queued: inner.queue.len(),
        }
    }
}

/// Space available to unprivileged writers on the volume holding `folder`,
/// or on its nearest existing parent.
fn free_bytes(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let existing = folder.ancestors().find(|path| path.is_dir())?;
    let path = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is NUL-terminated and statvfs fills `stat` when it returns 0.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    // Block counts are 32-bit on macOS and 64-bit on Linux.
    #[allow(clippy::unnecessary_cast)]
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(test)]
#[derive(Debug, Default, PartialEq, Eq)]
struct Stats {
    walks: u64,
    in_flight: usize,
    max_in_flight: usize,
    queued: usize,
}

#[cfg(test)]
mod tests {
    use super::super::test_support;
    use super::*;
    use crate::model::WorktreeSetup;
    use crate::test_wait;
    use std::time::Duration;

    const T0: u64 = 1_000_000;

    fn fill(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.join("target/debug")).unwrap();
        std::fs::write(path.join("README.md"), vec![b'a'; bytes / 2]).unwrap();
        std::fs::write(
            path.join("target/debug/build.bin"),
            vec![b'b'; bytes - bytes / 2],
        )
        .unwrap();
    }

    fn worktree(app: &App, name: &str, bytes: usize) -> PathBuf {
        let path = app.dot.join("worktrees").join(name);
        fill(&path, bytes);
        path
    }

    fn owner(id: &str, path: PathBuf) -> TaskRecord {
        TaskRecord {
            id: id.into(),
            worktree: Some(path),
            dispatched_at: Some(1),
            ..test_support::task()
        }
    }

    fn bytes(app: &App, id: &str) -> Option<u64> {
        app.state_view()
            .tasks
            .iter()
            .find(|task| task.id == id)
            .unwrap()
            .worktree_bytes
    }

    fn settle_walks(sizes: &Sizes, walks: u64) {
        test_wait::until("the walks to finish", || {
            let stats = sizes.stats();
            (stats.walks == walks && stats.in_flight == 0 && stats.queued == 0).then_some(())
        });
    }

    /// Long enough for a wrongly scheduled walk to start.
    fn pause() {
        std::thread::sleep(Duration::from_millis(100));
    }

    #[test]
    fn a_dispatched_workspace_is_measured_after_setup_and_reads_use_the_cache() {
        let app = test_support::app();
        let path = worktree(&app, "t1", 3000);
        let mut task = owner("t1", path);
        task.setup = Some(WorktreeSetup {
            running: true,
            copy_pending: false,
            error: None,
        });
        app.store.lock().unwrap().tasks.push(task);
        let sizes = project(&app.dot);
        assert_eq!(bytes(&app, "t1"), None);
        pause();
        assert_eq!(sizes.stats().walks, 0, "setup is still running");
        app.store.lock().unwrap().tasks[0].setup = None;
        let measured = test_wait::until("the first measurement", || bytes(&app, "t1"));
        assert_eq!(measured, 3000);
        for _ in 0..5 {
            assert_eq!(bytes(&app, "t1"), Some(3000));
        }
        pause();
        assert_eq!(sizes.stats().walks, 1, "repeated reads use the cache");
    }

    #[test]
    fn one_walk_runs_at_a_time_per_project() {
        let app = test_support::app();
        for id in ["t1", "t2", "t3"] {
            let path = worktree(&app, id, 100);
            app.store.lock().unwrap().tasks.push(owner(id, path));
        }
        let sizes = project(&app.dot);
        let held = sizes.hold.lock().unwrap();
        app.state_view();
        test_wait::until("the first walk", || {
            (sizes.stats().in_flight == 1).then_some(())
        });
        pause();
        app.state_view();
        assert_eq!(
            sizes.stats(),
            Stats {
                walks: 0,
                in_flight: 1,
                max_in_flight: 1,
                queued: 2
            }
        );
        drop(held);
        settle_walks(&sizes, 3);
        for id in ["t1", "t2", "t3"] {
            assert_eq!(bytes(&app, id), Some(100));
        }
        assert_eq!(sizes.stats().max_in_flight, 1);
    }

    #[test]
    fn landing_and_working_agents_measure_again_at_most_every_ten_minutes() {
        let directory = test_support::TestDir::new();
        let path = directory.0.join("wt");
        fill(&path, 100);
        let sizes = Arc::new(Sizes::default());
        let target = |merged, active_at| Target {
            id: "t1".into(),
            path: path.clone(),
            ready: true,
            merged,
            active_at,
        };
        sizes.observe(&[target(false, None)], &directory.0, T0);
        settle_walks(&sizes, 1);
        assert_eq!(sizes.bytes("t1"), Some(100));

        fill(&path, 250);
        sizes.observe(&[target(false, Some(T0))], &directory.0, T0 + 1);
        pause();
        assert_eq!(sizes.stats().walks, 1, "nothing is due yet");
        assert_eq!(sizes.bytes("t1"), Some(100));

        sizes.observe(&[target(true, None)], &directory.0, T0 + 2);
        settle_walks(&sizes, 2);
        assert_eq!(sizes.bytes("t1"), Some(250), "the merge landed");

        fill(&path, 400);
        sizes.observe(&[target(true, Some(T0 + 3))], &directory.0, T0 + 3);
        sizes.observe(&[target(true, None)], &directory.0, T0 + 2 + REFRESH_MS - 1);
        pause();
        assert_eq!(sizes.stats().walks, 2, "under ten minutes since the last walk");
        sizes.observe(&[target(true, None)], &directory.0, T0 + 2 + REFRESH_MS);
        settle_walks(&sizes, 3);
        assert_eq!(sizes.bytes("t1"), Some(400), "the agent worked since");

        sizes.observe(&[target(true, None)], &directory.0, T0 + 2 + 5 * REFRESH_MS);
        pause();
        assert_eq!(sizes.stats().walks, 3, "no agent worked since the last walk");

        sizes.observe(&[], &directory.0, T0 + 2 + 5 * REFRESH_MS);
        assert_eq!(sizes.bytes("t1"), None, "settling clears it");
    }

    #[test]
    fn settling_clears_the_measurement_and_unsettling_measures_again() {
        let app = test_support::app();
        let path = worktree(&app, "t1", 500);
        app.store.lock().unwrap().tasks.push(owner("t1", path));
        test_wait::until("the first measurement", || bytes(&app, "t1"));
        app.store.lock().unwrap().tasks[0].settled = true;
        assert_eq!(bytes(&app, "t1"), None);
        assert_eq!(project(&app.dot).bytes("t1"), None);
        app.store.lock().unwrap().tasks[0].settled = false;
        test_wait::until("the measurement after unsettle", || bytes(&app, "t1"));
        assert_eq!(project(&app.dot).stats().walks, 2);
    }

    #[test]
    fn disk_free_bytes_is_present() {
        let app = test_support::app();
        let free = test_wait::until("free space", || {
            app.state_view().disk_free_bytes.filter(|free| *free > 0)
        });
        assert!(free > 0);
    }

    #[test]
    fn state_fields_serialize_as_documented_including_null() {
        let contract = include_str!("../../docs/contract.md");
        assert!(contract.contains("worktree_bytes: number | null;"));
        assert!(contract.contains("disk_free_bytes: number | null;"));
        let app = test_support::app();
        let path = worktree(&app, "t1", 64);
        app.store
            .lock()
            .unwrap()
            .tasks
            .push(owner("t1", path.clone()));
        let mut guest = owner("t2", path);
        guest.workspace = Some("t1".into());
        let mut settled = owner("t3", worktree(&app, "t3", 32));
        settled.settled = true;
        app.store.lock().unwrap().tasks.extend([guest, settled]);

        let mut state = app.state_view();
        state.disk_free_bytes = None;
        state.tasks[0].worktree_bytes = None;
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(json["disk_free_bytes"], serde_json::Value::Null);
        assert_eq!(json["root"]["worktree_bytes"], serde_json::Value::Null);
        for (index, id) in ["t1", "t2", "t3"].into_iter().enumerate() {
            let task = &json["tasks"][index];
            assert_eq!(task["id"], id);
            assert!(task.as_object().unwrap().contains_key("worktree_bytes"));
            assert_eq!(task["worktree_bytes"], serde_json::Value::Null);
        }
        assert_eq!(json["tasks"][2]["detail"], false, "a settled summary row");

        let json = test_wait::until("both fields", || {
            let json = serde_json::to_value(app.state_view()).unwrap();
            (json["tasks"][0]["worktree_bytes"].is_u64() && json["disk_free_bytes"].is_u64())
                .then_some(json)
        });
        assert_eq!(json["tasks"][0]["worktree_bytes"], 64);
        assert_eq!(json["tasks"][1]["worktree_bytes"], serde_json::Value::Null);
        assert_eq!(json["tasks"][2]["worktree_bytes"], serde_json::Value::Null);
    }
}
