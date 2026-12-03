use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{Seek, Write},
    path::PathBuf,
};

struct Progress(tokio::task::JoinHandle<()>);
impl Drop for Progress {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn with_progress<T>(
    id: &str,
    stderr: bool,
    request: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    let id = id.to_owned();
    let _progress = Progress(tokio::spawn(async move {
        let Ok(client) = crate::client::Client::discover() else {
            return;
        };
        let mut previous = None;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            if let Ok(position) = client
                .get::<Option<usize>>(&format!("/api/tasks/{id}/check-slot"))
                .await
            {
                if position != previous {
                    if let Some(position) = position {
                        if stderr {
                            eprintln!("Waiting for a check slot (#{position})");
                        } else {
                            println!("Waiting for a check slot (#{position})");
                        }
                    }
                    previous = position;
                }
            }
        }
    }));
    request.await
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub max_parallel: usize,
}
impl Default for Settings {
    fn default() -> Self {
        Self { max_parallel: 2 }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub running: usize,
    pub waiting: usize,
    pub positions: Vec<(String, usize)>,
    #[serde(default)]
    pub waiting_kinds: Vec<(String, crate::workspace_status::CheckKind)>,
}

#[derive(Serialize, Deserialize)]
struct Ticket {
    #[serde(default)]
    kind: crate::workspace_status::CheckKind,
    key: String,
    priority: bool,
    running: bool,
    limit: usize,
    /// A waiting ticket that cannot start yet: it keeps its place, and tickets
    /// behind it may start.
    #[serde(default)]
    held: bool,
}

#[derive(Clone)]
pub struct Pool {
    directory: PathBuf,
}

/// The status each pool's last `refresh` read, by pool directory.
static LATEST: std::sync::Mutex<std::collections::BTreeMap<PathBuf, Status>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(test)]
thread_local! {
    /// Gate locks this thread took, for tests that count slot reads.
    pub static GATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub struct Permit {
    path: PathBuf,
    _lease: Option<File>,
}

/// Closes runner admission until the update commits or is abandoned. Keep this
/// guard through server lock release; observing an empty pool alone is racy.
pub struct Admission {
    pool: Pool,
    _closed: File,
}

impl Admission {
    pub fn running(&self) -> Result<usize> {
        let _gate = self.pool.gate()?;
        let mut active: std::collections::BTreeSet<_> = self
            .pool
            .tickets(None)?
            .into_iter()
            .filter_map(|(path, ticket)| ticket.running.then_some(path))
            .collect();
        for entry in std::fs::read_dir(&self.pool.directory)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "runner") {
                continue;
            }
            let file = OpenOptions::new().read(true).write(true).open(&path)?;
            match lock(&file, false) {
                Ok(()) => std::fs::remove_file(&path)?,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    active.insert(serde_json::from_reader::<_, PathBuf>(file)?);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(active.len())
    }

    /// The returned permit borrows the closed barrier, so it cannot outlive
    /// admission closure. B5 may begin detaching only while holding this permit.
    #[allow(dead_code)] // Consumed by B5.
    pub fn try_ready(&self) -> Result<Option<UpdatePermit<'_>>> {
        Ok((self.running()? == 0).then_some(UpdatePermit { _closed: self }))
    }
}

pub struct UpdatePermit<'a> {
    _closed: &'a Admission,
}

/// Keeps a cancelled runner visible until its direct PTY has sealed final output,
/// even when its caller has already released the concurrency slot.
pub(crate) struct Runner {
    path: PathBuf,
    _lease: File,
}

impl Runner {
    pub(crate) fn start(lease: &std::path::Path) -> Result<Self> {
        let pool = Pool::fixture(
            lease
                .parent()
                .context("check lease has no pool")?
                .to_owned(),
        );
        let _gate = pool.gate()?;
        let parent = OpenOptions::new().read(true).write(true).open(lease)?;
        anyhow::ensure!(
            lock(&parent, false).is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock)
                && serde_json::from_reader::<_, Ticket>(parent)?.running,
            "check runner requires a live admitted slot"
        );
        let path = pool
            .directory
            .join(format!("{}.runner", crate::sessions::uuid()?));
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)?;
        lock(&file, true)?;
        serde_json::to_writer(&file, lease)?;
        Ok(Self { path, _lease: file })
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        let pool = Pool::fixture(self.path.parent().unwrap().to_owned());
        if let Ok(_gate) = pool.gate() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
impl Permit {
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn write_ticket(&self, ticket: &Ticket) -> Result<()> {
        let mut file = self._lease.as_ref().unwrap();
        file.rewind()?;
        file.set_len(0)?;
        serde_json::to_writer(&mut file, ticket)?;
        file.flush()?;
        Ok(())
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        if self._lease.is_none() {
            return;
        }
        let pool = Pool {
            directory: self.path.parent().unwrap().to_owned(),
        };
        if let Ok(_gate) = pool.gate() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn lock(file: &File, wait: bool) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let flags = libc::LOCK_EX | if wait { 0 } else { libc::LOCK_NB };
    if unsafe { libc::flock(file.as_raw_fd(), flags) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

impl Pool {
    fn admission_file(&self) -> Result<File> {
        Ok(OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("admission"))?)
    }

    /// Closes first, then lets the caller wait for starting/running checks to
    /// finish. Another update owns admission when this returns `None`.
    pub fn close_admission(&self) -> Result<Option<Admission>> {
        let _gate = self.gate()?;
        let closed = self.admission_file()?;
        match lock(&closed, false) {
            Ok(()) => Ok(Some(Admission {
                pool: self.clone(),
                _closed: closed,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub fn fixture(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub fn project(dot: &std::path::Path) -> Self {
        if cfg!(test) {
            Self::fixture(dot.join("check-slots"))
        } else {
            Self::from_environment(dot)
        }
    }

    fn from_environment(dot: &std::path::Path) -> Self {
        // CLI fixtures run the production binary, where cfg(test) is false.
        if std::env::var_os("TREADLE_FIXTURE_RUN").is_some() {
            Self::fixture(dot.join("check-slots"))
        } else {
            Self::machine()
        }
    }
    pub fn machine() -> Self {
        #[cfg(unix)]
        let user = unsafe { libc::geteuid() };
        #[cfg(not(unix))]
        let user = 0;
        Self {
            directory: PathBuf::from("/tmp").join(format!("treadle-check-slots-{user}")),
        }
    }

    fn gate(&self) -> Result<File> {
        #[cfg(test)]
        GATES.with(|gates| gates.set(gates.get() + 1));
        std::fs::create_dir_all(&self.directory)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("gate"))?;
        lock(&file, true)?;
        Ok(file)
    }

    fn tickets(&self, own: Option<&std::path::Path>) -> Result<Vec<(PathBuf, Ticket)>> {
        let mut tickets: Vec<(PathBuf, Ticket)> = Vec::new();
        for entry in std::fs::read_dir(&self.directory)? {
            let path = entry?.path();
            if path.extension().is_none_or(|ext| ext != "ticket") {
                continue;
            }
            let file = OpenOptions::new().read(true).write(true).open(&path)?;
            if Some(path.as_path()) != own && lock(&file, false).is_ok() {
                std::fs::remove_file(&path)?;
                continue;
            }
            tickets.push((path, serde_json::from_reader(file)?));
        }
        tickets.sort_by(|(a, x), (b, y)| y.priority.cmp(&x.priority).then_with(|| a.cmp(b)));
        Ok(tickets)
    }

    pub fn status(&self) -> Result<Status> {
        let _gate = self.gate()?;
        let tickets = self.tickets(None)?;
        let mut status = Status::default();
        for (_, ticket) in tickets {
            if ticket.running {
                status.running += 1;
            } else {
                status.waiting += 1;
                status.waiting_kinds.push((ticket.key.clone(), ticket.kind));
                status.positions.push((ticket.key, status.waiting));
            }
        }
        Ok(status)
    }

    /// Reads the pool and keeps the result for `latest`; the ticker calls this once per tick.
    pub fn refresh(&self) -> Result<Status> {
        let status = self.status()?;
        LATEST
            .lock()
            .unwrap()
            .insert(self.directory.clone(), status.clone());
        Ok(status)
    }

    /// The status the last `refresh` read, without taking the gate. Before the
    /// first refresh it reads the pool.
    pub fn latest(&self) -> Result<Status> {
        if let Some(status) = LATEST.lock().unwrap().get(&self.directory) {
            return Ok(status.clone());
        }
        self.status()
    }

    #[cfg(test)]
    pub async fn acquire(&self, key: String, limit: usize, priority: bool) -> Result<Permit> {
        self.acquire_kind(
            key,
            || limit,
            priority,
            crate::workspace_status::CheckKind::Worker,
        )
        .await
    }

    pub async fn acquire_kind(
        &self,
        key: String,
        limit: impl Fn() -> usize,
        priority: bool,
        kind: crate::workspace_status::CheckKind,
    ) -> Result<Permit> {
        self.acquire_kind_with_parent(
            key,
            limit,
            priority,
            kind,
            std::env::var_os("TREADLE_CHECK_LEASE").map(PathBuf::from),
        )
        .await
    }

    #[cfg(test)]
    async fn acquire_with_parent(
        &self,
        key: String,
        limit: usize,
        priority: bool,
        parent: Option<PathBuf>,
    ) -> Result<Permit> {
        self.acquire_kind_with_parent(
            key,
            || limit,
            priority,
            crate::workspace_status::CheckKind::Worker,
            parent,
        )
        .await
    }

    async fn acquire_kind_with_parent(
        &self,
        key: String,
        limit: impl Fn() -> usize,
        priority: bool,
        kind: crate::workspace_status::CheckKind,
        parent: Option<PathBuf>,
    ) -> Result<Permit> {
        let mut place = self.join_with_parent(key, limit(), priority, kind, parent)?;
        loop {
            match self.start(place, limit(), || Some(()))? {
                Turn::Started(permit, ()) => return Ok(permit),
                Turn::Waiting(waiting) => place = waiting,
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Takes a place at the end of the line.
    pub fn join(
        &self,
        key: String,
        limit: usize,
        priority: bool,
        kind: crate::workspace_status::CheckKind,
    ) -> Result<Place> {
        self.join_with_parent(
            key,
            limit,
            priority,
            kind,
            std::env::var_os("TREADLE_CHECK_LEASE").map(PathBuf::from),
        )
    }

    fn join_with_parent(
        &self,
        key: String,
        limit: usize,
        priority: bool,
        kind: crate::workspace_status::CheckKind,
        parent: Option<PathBuf>,
    ) -> Result<Place> {
        if let Some(path) = parent {
            let _gate = self.gate()?;
            if path.parent() == Some(self.directory.as_path()) {
                if let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) {
                    if lock(&file, false)
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock)
                        && serde_json::from_reader::<_, Ticket>(&file)
                            .is_ok_and(|ticket| ticket.running)
                    {
                        return Ok(Place(Permit { path, _lease: None }));
                    }
                }
            }
        }
        let _gate = self.gate()?;
        let sequence = self.directory.join("sequence");
        let next = std::fs::read_to_string(&sequence)
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
            + 1;
        std::fs::write(sequence, next.to_string())?;
        let path = self.directory.join(format!("{next:020}.ticket"));
        let lease = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)?;
        lock(&lease, true)?;
        serde_json::to_writer(
            &lease,
            &Ticket {
                kind,
                key,
                priority,
                running: false,
                limit: limit.max(1),
                held: false,
            },
        )?;
        Ok(Place(Permit {
            path,
            _lease: Some(lease),
        }))
    }

    /// One look at the line. While `ready` returns `None` the ticket is held:
    /// it keeps its place and tickets behind it may start, so no slot waits on
    /// it. It starts when it is the first waiting ticket that is not held and a
    /// slot is free; the caller keeps `ready`'s value with the slot.
    pub fn start<G>(
        &self,
        place: Place,
        limit: usize,
        ready: impl FnOnce() -> Option<G>,
    ) -> Result<Turn<G>> {
        let permit = place.0;
        let _gate = self.gate()?;
        let admission = self.admission_file()?;
        match lock(&admission, false) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Ok(Turn::Waiting(Place(permit)));
            }
            Err(error) => return Err(error.into()),
        }
        // Nested in a running parent's lease, which already holds the slot.
        if permit._lease.is_none() {
            let parent = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&permit.path)?;
            anyhow::ensure!(
                lock(&parent, false)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::WouldBlock)
                    && serde_json::from_reader::<_, Ticket>(&parent)?.running,
                "parent check finished before nested runner admission"
            );
            return Ok(match ready() {
                Some(value) => Turn::Started(permit, value),
                None => Turn::Waiting(Place(permit)),
            });
        }
        let mut tickets = self.tickets(Some(&permit.path))?;
        let own = tickets
            .iter()
            .position(|(path, _)| path == &permit.path)
            .context("check ticket disappeared")?;
        let value = ready();
        tickets[own].1.limit = limit.max(1);
        tickets[own].1.held = value.is_none();
        let limit = tickets
            .iter()
            .map(|(_, ticket)| ticket.limit)
            .min()
            .unwrap_or(1);
        let running = tickets.iter().filter(|(_, ticket)| ticket.running).count();
        let first = tickets
            .iter()
            .position(|(_, ticket)| !ticket.running && !ticket.held);
        if running < limit
            && first == Some(own)
            && let Some(value) = value
        {
            tickets[own].1.running = true;
            permit.write_ticket(&tickets[own].1)?;
            return Ok(Turn::Started(permit, value));
        }
        permit.write_ticket(&tickets[own].1)?;
        Ok(Turn::Waiting(Place(permit)))
    }
}

/// A waiting ticket. Moving it to another request hands over its place in line;
/// dropping it leaves the line.
pub struct Place(Permit);

impl Place {
    /// Earlier places sort first among tickets of the same priority.
    pub fn path(&self) -> &std::path::Path {
        &self.0.path
    }
}

pub enum Turn<G> {
    Started(Permit, G),
    Waiting(Place),
}

#[cfg(not(unix))]
fn lock(file: &File, wait: bool) -> std::io::Result<()> {
    if wait {
        file.lock()
    } else {
        file.try_lock().map_err(std::io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn update_closes_admission_before_waiting_for_running_slots() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-admission-{}",
            crate::sessions::uuid().unwrap()
        ));
        let one = Pool::fixture(directory.clone());
        let two = Pool::fixture(directory.clone());
        let running = one
            .acquire("tenant-one#worker".into(), 2, false)
            .await
            .unwrap();
        let update = two.close_admission().unwrap().unwrap();
        assert_eq!(update.running().unwrap(), 1);
        assert!(one.close_admission().unwrap().is_none());
        for kind in [
            crate::workspace_status::CheckKind::Worker,
            crate::workspace_status::CheckKind::Train,
            crate::workspace_status::CheckKind::Landing,
        ] {
            let queued = two.join("tenant-two#check".into(), 2, false, kind).unwrap();
            let Turn::Waiting(queued) = two
                .start::<()>(queued, 2, || panic!("closed admission took the task lock"))
                .unwrap()
            else {
                panic!("closed admission started a check");
            };
            drop(queued);
        }
        drop(running);
        assert_eq!(update.running().unwrap(), 0);
        let queued = two
            .join("tenant-two#queued".into(), 2, false, Default::default())
            .unwrap();
        let Turn::Waiting(queued) = two.start(queued, 2, || Some(())).unwrap() else {
            panic!("draining must not reopen admission");
        };
        drop(update);
        let Turn::Started(permit, ()) = two.start(queued, 2, || Some(())).unwrap() else {
            panic!("abandoning update reopens eligibility");
        };
        drop(permit);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn update_permit_waits_for_cancelled_child_drain_after_slot_release() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-admission-{}",
            crate::sessions::uuid().unwrap()
        ));
        let pool = Pool::fixture(directory.clone());
        let slot = pool.acquire("check".into(), 1, false).await.unwrap();
        let path = slot.path().to_owned();
        let update = pool.close_admission().unwrap().unwrap();
        assert!(update.try_ready().unwrap().is_none());
        // An admitted runner may continue its command sequence while draining.
        let child = Runner::start(&path).unwrap();
        assert_eq!(update.running().unwrap(), 1, "slot and child count once");
        drop(slot);
        assert_eq!(pool.status().unwrap().running, 0);
        assert!(update.try_ready().unwrap().is_none());
        assert!(
            Runner::start(&path).is_err(),
            "a finished slot cannot replay"
        );
        drop(child);
        assert!(update.try_ready().unwrap().is_some());
        drop(update);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn runner_start_races_with_update_closure_under_the_same_gate() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-admission-{}",
            crate::sessions::uuid().unwrap()
        ));
        let pool = Pool::fixture(directory.clone());
        for _ in 0..32 {
            let queued = pool
                .join("tenant#check".into(), 1, false, Default::default())
                .unwrap();
            let together = std::sync::Arc::new(std::sync::Barrier::new(2));
            let starting = together.clone();
            let worker_pool = pool.clone();
            let worker = std::thread::spawn(move || {
                starting.wait();
                worker_pool.start(queued, 1, || Some(())).unwrap()
            });
            together.wait();
            let update = pool.close_admission().unwrap().unwrap();
            let turn = worker.join().unwrap();
            match turn {
                Turn::Started(permit, ()) => {
                    assert!(update.try_ready().unwrap().is_none());
                    drop(permit);
                }
                Turn::Waiting(place) => {
                    assert!(update.try_ready().unwrap().is_some());
                    drop(place);
                }
            }
            assert!(update.try_ready().unwrap().is_some());
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn inherited_queued_checks_cannot_cross_closure_or_replay_a_finished_parent() {
        let directory = std::env::temp_dir().join(format!(
            "treadle-admission-{}",
            crate::sessions::uuid().unwrap()
        ));
        let pool = Pool::fixture(directory.clone());
        let parent = pool.acquire("parent".into(), 1, false).await.unwrap();
        let queued = pool
            .join_with_parent(
                "nested".into(),
                1,
                false,
                Default::default(),
                Some(parent.path().to_owned()),
            )
            .unwrap();
        let update = pool.close_admission().unwrap().unwrap();
        let Turn::Waiting(queued) = pool.start(queued, 1, || Some(())).unwrap() else {
            panic!("an inherited lease bypassed closure");
        };
        drop(parent);
        assert!(update.try_ready().unwrap().is_some());
        drop(update);
        assert!(pool.start(queued, 1, || Some(())).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn production_pool_defaults_to_machine_without_fixture_marker() {
        const CHILD: &str = "TREADLE_TEST_DEFAULT_SLOT_POOL";
        if std::env::var_os(CHILD).is_some() {
            assert!(std::env::var_os("TREADLE_FIXTURE_RUN").is_none());
            let dot = std::path::Path::new("/unused/project/.treadle");
            assert_eq!(
                Pool::from_environment(dot).directory,
                Pool::machine().directory
            );
            assert_ne!(
                Pool::from_environment(dot).directory,
                dot.join("check-slots")
            );
            assert_eq!(Pool::project(dot).directory, dot.join("check-slots"));
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "check_slots::tests::production_pool_defaults_to_machine_without_fixture_marker",
            ])
            .env_remove("TREADLE_FIXTURE_RUN")
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    async fn latest_serves_the_last_refresh_without_taking_the_gate() {
        let pool = Pool::fixture(std::env::temp_dir().join(format!(
            "treadle-slots-test-{}",
            crate::sessions::uuid().unwrap()
        )));
        let gates = || GATES.with(std::cell::Cell::get);
        let before = gates();
        assert_eq!(pool.latest().unwrap().running, 0);
        assert_eq!(
            gates() - before,
            1,
            "before a refresh, latest reads the pool"
        );
        let _running = pool.acquire("running".into(), 2, false).await.unwrap();
        assert_eq!(pool.refresh().unwrap().running, 1);
        let held = pool.gate().unwrap();
        let before = gates();
        assert_eq!(pool.latest().unwrap().running, 1);
        assert_eq!(gates(), before, "latest takes no gate after a refresh");
        drop(held);
        let _second = pool.acquire("second".into(), 2, false).await.unwrap();
        assert_eq!(
            pool.latest().unwrap().running,
            1,
            "the snapshot waits for a tick"
        );
        assert_eq!(pool.refresh().unwrap().running, 2);
        assert_eq!(pool.latest().unwrap().running, 2);
    }

    #[tokio::test]
    async fn waiting_tickets_refresh_limits_before_starting() {
        for release_running in [true, false] {
            let pool = Pool::fixture(std::env::temp_dir().join(format!(
                "treadle-slots-test-{}",
                crate::sessions::uuid().unwrap()
            )));
            let mut running = Some(pool.acquire("running".into(), 2, false).await.unwrap());
            let spare = pool.acquire("spare".into(), 2, false).await.unwrap();
            let limit = Arc::new(AtomicUsize::new(2));
            let mut waiters = Vec::new();
            for key in ["first", "second"] {
                let waiting_pool = pool.clone();
                let limit = limit.clone();
                waiters.push(tokio::spawn(async move {
                    waiting_pool
                        .acquire_kind_with_parent(
                            key.into(),
                            || limit.load(Ordering::SeqCst),
                            false,
                            crate::workspace_status::CheckKind::Worker,
                            None,
                        )
                        .await
                        .unwrap()
                }));
                crate::test_wait::timeout(async {
                    while pool.status().unwrap().waiting != waiters.len() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            }
            let positions = pool.status().unwrap().positions;
            limit.store(1, Ordering::SeqCst);
            drop(spare);
            crate::test_wait::timeout(async {
                loop {
                    {
                        let _gate = pool.gate().unwrap();
                        let tickets = pool.tickets(None).unwrap();
                        if tickets.iter().filter(|(_, ticket)| !ticket.running).count() == 2
                            && tickets
                                .iter()
                                .filter(|(_, ticket)| !ticket.running)
                                .all(|(_, ticket)| ticket.limit == 1)
                        {
                            break;
                        }
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let status = pool.status().unwrap();
            assert_eq!(status.running, 1);
            assert_eq!(status.positions, positions);
            assert!(waiters.iter().all(|waiter| !waiter.is_finished()));

            if release_running {
                drop(running.take());
            } else {
                limit.store(2, Ordering::SeqCst);
            }
            let first = crate::test_wait::timeout(waiters.remove(0))
                .await
                .unwrap()
                .unwrap();
            let status = pool.status().unwrap();
            assert_eq!(status.running, if release_running { 1 } else { 2 });
            assert_eq!(status.positions, [("second".into(), 1)]);
            drop(running);
            drop(first);
            drop(
                crate::test_wait::timeout(waiters.remove(0))
                    .await
                    .unwrap()
                    .unwrap(),
            );
            assert_eq!(pool.status().unwrap().running, 0);
            std::fs::remove_dir_all(pool.directory).unwrap();
        }
    }

    #[tokio::test]
    async fn a_held_ticket_keeps_its_place_while_tickets_behind_it_start() {
        let pool = Pool::fixture(std::env::temp_dir().join(format!(
            "treadle-slots-test-{}",
            crate::sessions::uuid().unwrap()
        )));
        let running = pool.acquire("running".into(), 1, false).await.unwrap();
        let held = pool
            .join(
                "held".into(),
                1,
                false,
                crate::workspace_status::CheckKind::Worker,
            )
            .unwrap();
        let behind_pool = pool.clone();
        let behind =
            tokio::spawn(async move { behind_pool.acquire("behind".into(), 1, false).await });
        crate::test_wait::timeout(async {
            while pool.status().unwrap().waiting != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        drop(running);
        let Turn::Waiting(held) = pool.start(held, 1, || None::<()>).unwrap() else {
            panic!("a ticket that is not ready never starts");
        };
        let behind = crate::test_wait::timeout(behind)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let status = pool.status().unwrap();
        assert_eq!(status.running, 1);
        assert_eq!(status.positions, [("held".into(), 1)]);
        let Turn::Waiting(held) = pool.start(held, 1, || Some(())).unwrap() else {
            panic!("no free slot");
        };
        drop(behind);
        assert!(matches!(
            pool.start(held, 1, || Some(())).unwrap(),
            Turn::Started(_, ())
        ));
        std::fs::remove_dir_all(pool.directory).unwrap();
    }

    #[tokio::test]
    async fn smallest_ticket_limit_still_caps_the_shared_pool() {
        let pool = Pool::fixture(std::env::temp_dir().join(format!(
            "treadle-slots-test-{}",
            crate::sessions::uuid().unwrap()
        )));
        let running = pool
            .acquire("project-a#running".into(), 1, false)
            .await
            .unwrap();
        let mut waiting = Box::pin(pool.acquire_kind_with_parent(
            "project-b#waiting".into(),
            || 3,
            false,
            crate::workspace_status::CheckKind::Worker,
            None,
        ));
        assert!(futures_util::poll!(&mut waiting).is_pending());
        assert_eq!(pool.status().unwrap().running, 1);
        assert_eq!(pool.status().unwrap().waiting, 1);
        drop(running);
        drop(crate::test_wait::timeout(waiting).await.unwrap().unwrap());
        std::fs::remove_dir_all(pool.directory).unwrap();
    }

    #[tokio::test]
    async fn fixture_descendants_share_the_live_check_lease_at_a_limit_of_one() {
        let pool = Pool {
            directory: std::env::temp_dir().join(format!(
                "treadle-slots-test-{}",
                crate::sessions::uuid().unwrap()
            )),
        };
        let parent = pool.acquire("suite".into(), 1, false).await.unwrap();
        let path = parent.path.clone();
        let nested = crate::test_wait::timeout(pool.acquire_with_parent(
            "fixture".into(),
            1,
            false,
            Some(path.clone()),
        ))
        .await
        .unwrap()
        .unwrap();
        assert!(nested._lease.is_none());
        drop(nested);
        assert_eq!(pool.status().unwrap().running, 1);
        drop(parent);
        let next = pool
            .acquire_with_parent("next".into(), 1, false, Some(path))
            .await
            .unwrap();
        assert!(next._lease.is_some());
        drop(next);
        std::fs::remove_dir_all(pool.directory).unwrap();
    }

    #[tokio::test]
    async fn child_holds_a_slot_until_killed() {
        let Some(directory) = std::env::var_os("TREADLE_TEST_SLOT_DIRECTORY") else {
            return;
        };
        let pool = Pool {
            directory: directory.into(),
        };
        let permit = pool.acquire("child".into(), 1, false).await.unwrap();
        let _runner = Runner::start(permit.path()).unwrap();
        std::future::pending::<()>().await;
    }

    #[tokio::test]
    async fn slots_cross_process_boundaries_and_reap_killed_callers() {
        let pool = Pool {
            directory: std::env::temp_dir().join(format!(
                "treadle-slots-test-{}",
                crate::sessions::uuid().unwrap()
            )),
        };
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "check_slots::tests::child_holds_a_slot_until_killed",
            ])
            .env("TREADLE_TEST_SLOT_DIRECTORY", &pool.directory)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        crate::test_wait::timeout(async {
            while pool.status().unwrap().running != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let update = pool.close_admission().unwrap().unwrap();
        assert!(update.try_ready().unwrap().is_none());
        child.kill().await.unwrap();
        child.wait().await.unwrap();
        assert_eq!(pool.status().unwrap().running, 0);
        assert!(
            update.try_ready().unwrap().is_some(),
            "dead process leases are reaped"
        );
        drop(update);
        let permit = pool.acquire("parent".into(), 1, false).await.unwrap();
        let waiter_pool = pool.clone();
        let waiter = tokio::spawn(async move {
            waiter_pool
                .acquire("cancelled".into(), 1, false)
                .await
                .unwrap()
        });
        crate::test_wait::timeout(async {
            while pool.status().unwrap().waiting != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        waiter.abort();
        assert!(waiter.await.is_err());
        assert_eq!(pool.status().unwrap().waiting, 0);
        drop(permit);
        std::fs::remove_dir_all(pool.directory).unwrap();
    }

    #[tokio::test]
    async fn one_slot_is_fifo_with_merge_priority_and_reports_waiting_positions() {
        let pool = Pool {
            directory: std::env::temp_dir().join(format!(
                "treadle-slots-test-{}",
                crate::sessions::uuid().unwrap()
            )),
        };
        let first = pool.acquire("one".into(), 1, false).await.unwrap();
        let mut handles = Vec::new();
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        for (key, priority) in [("two", false), ("three", false), ("merge", true)] {
            let worker_pool = pool.clone();
            let send = send.clone();
            handles.push(tokio::spawn(async move {
                let permit = worker_pool.acquire(key.into(), 1, priority).await.unwrap();
                let (release, done) = tokio::sync::oneshot::channel();
                send.send((key, release)).unwrap();
                done.await.unwrap();
                drop(permit);
            }));
            crate::test_wait::timeout(async {
                while pool.status().unwrap().waiting != handles.len() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
        let status = pool.status().unwrap();
        assert_eq!(status.running, 1);
        assert_eq!(
            status.positions,
            [("merge".into(), 1), ("two".into(), 2), ("three".into(), 3)]
        );
        drop(first);
        for expected in ["merge", "two", "three"] {
            let (key, release) = crate::test_wait::timeout(receive.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(key, expected);
            assert_eq!(pool.status().unwrap().running, 1);
            release.send(()).unwrap();
        }
        for handle in handles {
            handle.await.unwrap();
        }
        assert_eq!(pool.status().unwrap().running, 0);
        std::fs::remove_dir_all(pool.directory).unwrap();
    }
}
