use super::*;
use crate::pty::Host;
use crate::pty_host::{generation, runtime, wire::*};
use anyhow::ensure;
use std::collections::BTreeMap;
use std::ops::Deref;

/// Tenants and their update observation share the machine's lifetime.
#[derive(Default)]
pub(in crate::daemon) struct Peers {
    apps: Mutex<Vec<std::sync::Weak<App>>>,
    pub update: Update,
}

impl Deref for Peers {
    type Target = Mutex<Vec<std::sync::Weak<App>>>;
    fn deref(&self) -> &Self::Target {
        &self.apps
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::daemon) struct Observation {
    pub capabilities: Vec<String>,
    pub phase: String,
    pub compatible: bool,
    pub handoff_id: Option<String>,
    pub blockers: Vec<String>,
    pub hosts: usize,
    pub attached_hosts: usize,
    pub live_terminals: usize,
    pub host_builds: Vec<String>,
    pub rotation_deferred: bool,
    pub closed_when_idle: Vec<runtime::Info>,
}

impl Default for Observation {
    fn default() -> Self {
        Self {
            capabilities: vec!["pty-host-handoff-v1".into()],
            phase: "starting".into(),
            compatible: false,
            handoff_id: None,
            blockers: vec!["host inventory not verified".into()],
            hosts: 0,
            attached_hosts: 0,
            live_terminals: 0,
            host_builds: Vec::new(),
            rotation_deferred: false,
            closed_when_idle: Vec::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct TenantCut {
    repo: PathBuf,
    root_offset: u64,
    events: BTreeMap<String, u64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Record {
    schema: u16,
    id: String,
    phase: String,
    source_pid: u32,
    source_start: Option<String>,
    hosts: Vec<generation::Cut>,
    tenants: Vec<TenantCut>,
}

struct Transaction {
    record: Record,
    admission: super::super::check_admission::Admission,
    hosts: Vec<Arc<Host>>,
    _gate: tokio::sync::OwnedRwLockWriteGuard<()>,
    _runs: Vec<tokio::sync::OwnedMutexGuard<()>>,
    _factory: generation::Freeze,
}

#[derive(Default)]
pub(in crate::daemon) struct Update {
    pub observation: Mutex<Observation>,
    operation: tokio::sync::Mutex<()>,
    pub gate: Arc<tokio::sync::RwLock<()>>,
    transaction: Mutex<Option<Transaction>>,
    waiting: Mutex<Option<(String, super::super::check_admission::Admission)>>,
    hosts: Mutex<Vec<Arc<Host>>>,
    recovered: Mutex<Option<Record>>,
    pub ready: std::sync::atomic::AtomicBool,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

pub(in crate::daemon) fn spawn(
    app: &Shared,
    future: impl std::future::Future<Output = ()> + Send + 'static,
) {
    let mut tasks = app.machine_peers.update.tasks.lock().unwrap();
    tasks.retain(|task| !task.is_finished());
    tasks.push(tokio::spawn(future).abort_handle());
}

pub(in crate::daemon) fn observation(app: &App) -> Observation {
    app.machine_peers.update.observation.lock().unwrap().clone()
}

fn root(server: &Server) -> PathBuf {
    server.registry.parent().unwrap().join("pty-hosts")
}

fn record_path(server: &Server) -> PathBuf {
    server.registry.with_file_name("update.json")
}

fn admission(server: &Server) -> Result<Option<super::super::check_admission::Admission>> {
    #[cfg(test)]
    {
        crate::check_slots::Pool::fixture(server.registry.with_file_name("check-slots"))
            .close_admission()
    }
    #[cfg(not(test))]
    {
        admission_pool(
            std::env::var_os("TREADLE_FIXTURE_RUN").is_some(),
            server.registry.with_file_name("check-slots"),
            crate::check_slots::Pool::machine(),
        )
        .close_admission()
    }
}

fn admission_pool(
    fixture: bool,
    directory: PathBuf,
    machine: crate::check_slots::Pool,
) -> crate::check_slots::Pool {
    if fixture {
        crate::check_slots::Pool::fixture(directory)
    } else {
        machine
    }
}

fn lifecycle_lock_order(tasks: &[TaskRecord]) -> Vec<String> {
    let mut entries: Vec<(&str, bool, &str)> = Vec::with_capacity(tasks.len() + 1);
    entries.push((ROOT, false, ROOT));
    for task in tasks {
        let id = task.id.as_str();
        if id == ROOT {
            continue;
        }
        match task.workspace.as_deref().filter(|owner| *owner != id) {
            Some(owner) => entries.push((owner, true, id)),
            None => entries.push((id, false, id)),
        }
    }
    entries.sort_unstable();
    let mut seen = HashSet::with_capacity(entries.len());
    entries
        .into_iter()
        .filter_map(|(_, _, id)| seen.insert(id).then(|| id.to_owned()))
        .collect()
}

#[cfg(test)]
mod fixture_admission_tests {
    use super::*;

    #[test]
    fn lifecycle_lock_order_puts_owners_and_root_before_guests_without_duplicates() {
        let make = |id: &str, workspace: Option<&str>| {
            let mut task = crate::daemon::test_support::task();
            task.id = id.into();
            task.workspace = workspace.map(str::to_owned);
            task
        };
        let tasks = vec![
            make("t10", Some("t9")),
            make("t9", None),
            make("t1", Some(ROOT)),
            make("t2", None),
            make("t3", Some("t3")),
            make("t9", None),
        ];
        let order = lifecycle_lock_order(&tasks);
        let pos = |id: &str| order.iter().position(|item| item == id).unwrap();
        assert!(
            pos("t9") < pos("t10"),
            "owner t9 must lock before guest t10: {order:?}"
        );
        assert!(
            pos(ROOT) < pos("t1"),
            "root must lock before root guest t1: {order:?}"
        );
        let unique: HashSet<_> = order.iter().collect();
        assert_eq!(unique.len(), order.len(), "ids must be unique: {order:?}");
        assert_eq!(order.len(), 6, "expected root + 5 distinct tasks: {order:?}");
    }

    #[test]
    fn update_observations_announce_the_handoff_list() {
        let value = serde_json::to_value(Observation::default()).unwrap();
        assert_eq!(
            value["capabilities"],
            serde_json::json!(["pty-host-handoff-v1"])
        );
        assert!(value.get("capability").is_none());
    }

    #[tokio::test]
    async fn absent_fixture_marker_keeps_real_runner_accounting() {
        let dir = crate::daemon::test_support::TestDir::new();
        let machine = crate::check_slots::Pool::fixture(dir.0.join("machine"));
        let fixture = dir.0.join("fixture");
        let permit = machine
            .acquire("real-runner".into(), 1, false)
            .await
            .unwrap();
        let runner = crate::check_slots::Runner::start(permit.path()).unwrap();
        let selected = admission_pool(false, fixture.clone(), machine.clone());
        let guard = selected.close_admission().unwrap().unwrap();
        assert_eq!(guard.running().unwrap(), 1);
        assert!(guard.try_ready().unwrap().is_none());
        let isolated = admission_pool(true, fixture, machine)
            .close_admission()
            .unwrap()
            .unwrap();
        assert_eq!(isolated.running().unwrap(), 0);
        assert!(isolated.try_ready().unwrap().is_some());
        drop(permit);
        assert_eq!(
            guard.running().unwrap(),
            1,
            "a draining runner still blocks"
        );
        drop(runner);
        assert_eq!(guard.running().unwrap(), 0);
    }
}

fn save(server: &Server, record: &Record) -> Result<()> {
    runtime::private_write(server.registry.parent().unwrap(), "update.json", |file| {
        serde_json::to_writer(file, record)?;
        Ok(())
    })?;
    Ok(())
}

fn known(app: &App) -> Result<BTreeMap<String, (String, HostIdentity, Target)>> {
    let mut known = BTreeMap::new();
    let store = app.store.lock().unwrap();
    let root = app.root.lock().unwrap();
    for (id, run) in std::iter::once((ROOT, &root.run))
        .chain(store.tasks.iter().map(|task| (task.id.as_str(), &task.run)))
    {
        if let Some(binding) = &run.hosted {
            let (terminal, run) = binding
                .target
                .as_ref()
                .context(format!("{id}: host creation outcome uncertain"))?;
            known.insert(
                binding.nonce.clone(),
                (
                    id.into(),
                    HostIdentity {
                        machine: Id::new(binding.machine.clone()).map_err(anyhow::Error::msg)?,
                        host: Id::new(binding.host.clone()).map_err(anyhow::Error::msg)?,
                    },
                    Target {
                        terminal: Id::new(terminal.clone()).map_err(anyhow::Error::msg)?,
                        run: Id::new(run.clone()).map_err(anyhow::Error::msg)?,
                    },
                ),
            );
        }
    }
    drop(root);
    drop(store);
    let path = app.dot.join("hosted-shells.json");
    if path.exists() {
        let shells: BTreeMap<String, serde_json::Value> =
            serde_json::from_slice(&std::fs::read(path)?)?;
        for (_, shell) in shells {
            ensure!(
                !shell["target"].is_null(),
                "shell creation outcome uncertain"
            );
            let text = |value: &serde_json::Value| -> Result<String> {
                Ok(value
                    .as_str()
                    .context("invalid hosted shell association")?
                    .into())
            };
            known.insert(
                text(&shell["nonce"])?,
                (
                    text(&shell["shell"]["task"])?,
                    serde_json::from_value(shell["host"].clone())?,
                    serde_json::from_value(shell["target"].clone())?,
                ),
            );
        }
    }
    Ok(known)
}

async fn inventory(server: &Server, hosts: &[Arc<Host>]) -> Result<Observation> {
    let apps: Vec<_> = server
        .tenants
        .lock()
        .await
        .values()
        .map(|t| t.app.clone())
        .collect();
    let mut associations = BTreeMap::new();
    let mut registered = HashSet::new();
    let mut seen = HashSet::new();
    let mut observation = Observation {
        phase: "ready".into(),
        compatible: true,
        blockers: Vec::new(),
        ..Default::default()
    };
    for app in &apps {
        let tenant = app.host_owner(ROOT)?.tenant;
        for (nonce, (workspace, host, target)) in known(app)? {
            associations.insert(nonce, (tenant.clone(), workspace, host, target));
        }
        for term in app
            .terms
            .lock()
            .unwrap()
            .values()
            .chain(app.shells.lock().unwrap().live.values().map(|s| &s.term))
        {
            if let Some(info) = term.hosted_info() {
                registered.insert(serde_json::to_string(&info.target)?);
            }
            ensure!(
                term.hosted_info().is_some() || term.exit_code().is_some(),
                "live pre-host terminal requires an interrupting restart"
            );
            ensure!(
                term.transport_error().is_none(),
                "terminal host attachment is uncertain"
            );
        }
    }
    for host in hosts {
        if crate::pty_host::discovery::confirmed_dead(&host.manifest)
            || host.manifest.directory.join("retired").exists()
        {
            continue;
        }
        let infos = match host.list() {
            Ok(infos) => infos,
            Err(_)
                if crate::pty_host::discovery::confirmed_dead(&host.manifest)
                    || host.manifest.directory.join("retired").exists() =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        observation.hosts += 1;
        observation.host_builds.push(host.manifest.build_id.clone());
        observation.attached_hosts += 1;
        for info in infos {
            seen.insert(info.nonce.as_str().to_owned());
            if info.exit.is_some() {
                if info
                    .exit
                    .as_ref()
                    .is_some_and(|e| e.reason == CloseReason::ClosedWhenIdle)
                {
                    observation.closed_when_idle.push(info);
                }
                continue;
            }
            let (tenant, workspace, expected_host, target) = associations
                .get(info.nonce.as_str())
                .context("live terminal has no known tenant association")?;
            ensure!(
                *tenant == info.owner.tenant
                    && workspace == info.owner.workspace.as_str()
                    && *expected_host == host.manifest.identity
                    && *target == info.target,
                "live terminal association mismatch"
            );
            ensure!(
                registered.contains(&serde_json::to_string(&info.target)?),
                "host terminal facade has not reconciled; do not restore or acknowledge"
            );
            observation.live_terminals += 1;
        }
    }
    observation.rotation_deferred = observation.hosts == 2
        && !observation
            .host_builds
            .iter()
            .any(|build| build == crate::build_id::BUILD_ID);
    for (nonce, (tenant, workspace, expected_host, target)) in &associations {
        if seen.contains(nonce) {
            continue;
        }
        let manifest = crate::pty_host::discovery::read_manifest(
            &root(server).join(expected_host.host.as_str()),
        )?;
        ensure!(
            manifest.identity == *expected_host,
            "durable host identity changed"
        );
        let info = match generation::receipt(&manifest, target) {
            Ok(info) => info,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                ensure!(
                    crate::pty_host::discovery::confirmed_dead(&manifest),
                    "associated live host was not attached"
                );
                runtime::Runtime::saved_records(&manifest.directory)?
                    .into_iter()
                    .find(|info| info.nonce.as_str() == nonce)
                    .context("associated terminal has no durable exit receipt")?
            }
            Err(error) => return Err(error),
        };
        ensure!(
            info.exit.is_some()
                && info.target == *target
                && info.nonce.as_str() == nonce
                && info.owner.tenant == *tenant
                && info.owner.workspace.as_str() == workspace,
            "host lost control; explicit recovery required"
        );
        if info
            .exit
            .as_ref()
            .is_some_and(|e| e.reason == CloseReason::ClosedWhenIdle)
        {
            observation.closed_when_idle.push(info);
        }
    }
    Ok(observation)
}

impl Server {
    async fn preflight(&self) -> Result<(Vec<Arc<Host>>, Observation)> {
        let hosts = generation::attach_all(&root(self))?
            .into_iter()
            .map(Host::shared)
            .collect::<Result<Vec<_>>>()?;
        let observation = inventory(self, &hosts).await?;
        Ok((hosts, observation))
    }

    async fn prepare_update(&self) -> Result<Observation> {
        let update = &self.peers.update;
        let _operation = update.operation.lock().await;
        if update.transaction.lock().unwrap().is_some() {
            return Ok(update.observation.lock().unwrap().clone());
        }
        let (id, admission) = match update.waiting.lock().unwrap().take() {
            Some(waiting) => waiting,
            None => (
                runtime::new_id()?.as_str().into(),
                admission(self)?.context("another update owns check admission")?,
            ),
        };
        // Keep the barrier closed while testing readiness and capturing the cut.
        if admission.try_ready()?.is_none() {
            let mut observation = update.observation.lock().unwrap().clone();
            observation.phase = "waiting_checks".into();
            observation.compatible = false;
            observation.handoff_id = Some(id.clone());
            observation.blockers = vec![format!(
                "{} check runners are starting, running or draining; finish or explicitly stop them",
                admission.running()?
            )];
            *update.waiting.lock().unwrap() = Some((id, admission));
            *update.observation.lock().unwrap() = observation.clone();
            return Ok(observation);
        }
        let gate = update.gate.clone().write_owned().await;
        self.preflight().await?;
        let apps: Vec<_> = self
            .tenants
            .lock()
            .await
            .values()
            .map(|t| t.app.clone())
            .collect();
        let mut runs = Vec::new();
        for app in &apps {
            let ids = lifecycle_lock_order(&app.store.lock().unwrap().tasks);
            for id in ids {
                runs.push(app.lifecycle(&id).lock_owned().await);
            }
        }
        let factory = generation::pause_launches(&root(self))?;
        // Revalidate after waiting for in-flight lifecycle transitions.
        let (hosts, mut observation) = self.preflight().await?;
        for task in update.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        let mut frozen: Vec<Arc<Host>> = Vec::new();
        let captured = async {
            let mut cuts = Vec::new();
            for host in &hosts {
                frozen.push(host.clone());
                cuts.push(host.freeze()?);
            }
            // Every controller and the generation factory are now fenced. Include
            // launches that finished while lifecycle locks were being acquired.
            inventory(self, &hosts).await?;
            let mut tenants = Vec::new();
            for tenant in self.tenants.lock().await.values() {
                let app = &tenant.app;
                let cut = {
                    let store = app.store.lock().unwrap();
                    let root = app.root.lock().unwrap();
                    app.persist(&store);
                    app.persist_root(&root);
                    TenantCut {
                        repo: app.repo.clone(),
                        root_offset: root.events_offset,
                        events: store
                            .tasks
                            .iter()
                            .map(|t| (t.id.clone(), t.events_offset))
                            .collect(),
                    }
                };
                app.flush_store().await.map_err(|e| anyhow!(e.1))?;
                tenants.push(cut);
            }
            let record = Record {
                schema: 1,
                id,
                phase: "prepared".into(),
                source_pid: std::process::id(),
                source_start: crate::pty_host::discovery::process_start(std::process::id()),
                hosts: cuts,
                tenants,
            };
            save(self, &record)?;
            Ok::<_, anyhow::Error>(record)
        }
        .await;
        let record = match captured {
            Ok(record) => record,
            Err(error) => {
                for host in frozen {
                    let _ = host.thaw();
                }
                for app in apps {
                    start_project(app, self.with_root, false);
                }
                return Err(error);
            }
        };
        observation.phase = "prepared".into();
        observation.handoff_id = Some(record.id.clone());
        *update.transaction.lock().unwrap() = Some(Transaction {
            record,
            admission,
            hosts,
            _gate: gate,
            _runs: runs,
            _factory: factory,
        });
        *update.observation.lock().unwrap() = observation.clone();
        Ok(observation)
    }

    pub(super) fn load_update(&self) -> Result<Vec<PathBuf>> {
        let record = crate::transport::read_private_json::<Record>(&record_path(self))?;
        let Some(record) = record else {
            return Ok(Vec::new());
        };
        ensure!(record.schema == 1, "unknown update transaction schema");
        if record.phase == "cancelled" {
            return Ok(Vec::new());
        }
        ensure!(
            ["prepared", "detached", "attaching", "complete"].contains(&record.phase.as_str()),
            "unknown update transaction phase"
        );
        let repos = if record.phase == "complete" {
            Vec::new()
        } else {
            record.tenants.iter().map(|t| t.repo.clone()).collect()
        };
        *self.peers.update.recovered.lock().unwrap() = Some(record);
        Ok(repos)
    }

    pub(super) fn attach_update_hosts(&self) -> Result<()> {
        let hosts = generation::attach_all(&root(self))?
            .into_iter()
            .map(Host::shared)
            .collect::<Result<Vec<_>>>()?;
        *self.peers.update.hosts.lock().unwrap() = hosts;
        Ok(())
    }

    pub(super) async fn finish_attachment(&self) -> Result<Observation> {
        let hosts = self.peers.update.hosts.lock().unwrap().clone();
        let mut observation = inventory(self, &hosts).await?;
        let recovered = self.peers.update.recovered.lock().unwrap().clone();
        let awaiting_ack = recovered.as_ref().is_some_and(|r| r.phase != "complete");
        if let Some(record) = recovered {
            if record.phase == "complete" {
                observation.handoff_id = Some(record.id);
                observation.phase = "complete".into();
                self.peers
                    .update
                    .ready
                    .store(true, std::sync::atomic::Ordering::Release);
                *self.peers.update.observation.lock().unwrap() = observation.clone();
                return Ok(observation);
            }
            let tenants = self.tenants.lock().await;
            for expected in &record.tenants {
                ensure!(
                    tenants.values().any(|t| t.app.repo == expected.repo),
                    "handoff tenant not reopened: {}",
                    expected.repo.display()
                );
            }
            for previous in &record.hosts {
                let host = hosts.iter().find(|h| {
                    h.manifest.identity == previous.welcome.host
                        && !crate::pty_host::discovery::confirmed_dead(&h.manifest)
                        && !h.manifest.directory.join("retired").exists()
                });
                let attached = if let Some(host) = host {
                    match host.freeze() {
                        Ok(cut) => Some((host, cut)),
                        Err(_)
                            if crate::pty_host::discovery::confirmed_dead(&host.manifest)
                                || host.manifest.directory.join("retired").exists() =>
                        {
                            None
                        }
                        Err(error) => return Err(error),
                    }
                } else {
                    None
                };
                if let Some((host, cut)) = attached {
                    let result = (|| {
                        ensure!(
                            cut.welcome.epoch > previous.welcome.epoch,
                            "replacement controller epoch did not advance"
                        );
                        for old in &previous.terminals {
                            // Acknowledged exits may already have been consumed by tenant reconciliation.
                            if let Some(current) =
                                cut.terminals.iter().find(|t| t.target == old.target)
                            {
                                ensure!(
                                    current.sequence >= old.sequence,
                                    "host event sequence regressed"
                                );
                            } else {
                                let receipt = generation::receipt(&host.manifest, &old.target)?;
                                ensure!(
                                    receipt.sequence >= old.sequence,
                                    "consumed exit sequence regressed"
                                );
                            }
                        }
                        Ok::<_, anyhow::Error>(())
                    })();
                    host.thaw()?;
                    result?;
                } else {
                    // Retired hosts still have authenticated, durable receipts; tenant startup
                    // must have reconciled them before acknowledgement can be accepted.
                    for old in &previous.terminals {
                        let manifest = crate::pty_host::discovery::read_manifest(
                            &root(self).join(previous.welcome.host.host.as_str()),
                        )?;
                        ensure!(
                            manifest.identity == previous.welcome.host,
                            "handoff host identity changed"
                        );
                        let info =
                            crate::pty_host::discovery::read_info(&manifest, &old.target.terminal)
                                .or_else(|error| {
                                    if error
                                        .downcast_ref::<std::io::Error>()
                                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                                    {
                                        generation::receipt(&manifest, &old.target)
                                    } else {
                                        Err(error)
                                    }
                                })?;
                        ensure!(
                            info.target == old.target
                                && info.exit.is_some()
                                && info.sequence >= old.sequence,
                            "lost host has no durable exit receipt"
                        );
                        if info
                            .exit
                            .as_ref()
                            .is_some_and(|e| e.reason == CloseReason::ClosedWhenIdle)
                        {
                            observation.closed_when_idle.push(info);
                        }
                    }
                }
            }
            observation.handoff_id = Some(record.id);
            observation.phase = if record.phase == "complete" {
                "complete"
            } else {
                "attaching"
            }
            .into();
        }
        let mut seen_closures = HashSet::new();
        observation.closed_when_idle.retain(|info| {
            seen_closures.insert((
                info.target.terminal.as_str().to_owned(),
                info.target.run.as_str().to_owned(),
            ))
        });
        self.peers
            .update
            .ready
            .store(!awaiting_ack, std::sync::atomic::Ordering::Release);
        *self.peers.update.observation.lock().unwrap() = observation.clone();
        Ok(observation)
    }

    pub(super) fn update_failure(&self, error: &anyhow::Error) {
        let mut observation = self.peers.update.observation.lock().unwrap();
        observation.compatible = false;
        observation.phase = "failed".into();
        observation.blockers = vec![format!("{error:#}")];
        if let Some(record) = &*self.peers.update.recovered.lock().unwrap() {
            observation.handoff_id = Some(record.id.clone());
        }
        self.peers
            .update
            .ready
            .store(false, std::sync::atomic::Ordering::Release);
        for task in self.peers.update.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
    }

    pub(super) fn abort_update(&self) {
        self.peers.update.waiting.lock().unwrap().take();
        if let Some(mut transaction) = self.peers.update.transaction.lock().unwrap().take() {
            for host in &transaction.hosts {
                let _ = host.thaw();
            }
            transaction.record.phase = "cancelled".into();
            if let Err(error) = save(self, &transaction.record) {
                self.update_failure(&error);
            }
        }
    }

    pub(super) fn detach_update(&self, reason: &str) -> bool {
        let mut pending = self.peers.update.transaction.lock().unwrap();
        let Some(transaction) = pending.as_mut() else {
            let recovered = self.peers.update.recovered.lock().unwrap().clone();
            if !recovered.is_some_and(|r| {
                r.phase != "complete" && reason == format!("update handoff {}", r.id)
            }) {
                return false;
            }
            for host in self.peers.update.hosts.lock().unwrap().iter() {
                let _ = host.detach();
            }
            return true;
        };
        if reason != format!("update handoff {}", transaction.record.id) {
            return false;
        }
        transaction._factory.detach();
        // Admission and lifecycle guards remain held until serve releases the machine lock.
        for host in &transaction.hosts {
            if let Err(error) = host.detach() {
                eprintln!("treadle: update detach: {error:#}");
            }
        }
        true
    }

    #[cfg(test)]
    fn release_update(&self) {
        self.peers.update.transaction.lock().unwrap().take();
    }

    pub(super) fn lease_exit_reason(&self, grace: u64, claimed: bool) -> String {
        if !claimed
            && let Some(record) = self.peers.update.recovered.lock().unwrap().as_ref()
            && record.phase != "complete"
        {
            return format!("update handoff {}", record.id);
        }
        lease::idle_exit_reason(grace)
    }
}

pub(super) async fn prepare(State(server): State<Machine>) -> Result<Json<Observation>, ApiError> {
    server.prepare_update().await.map(Json).map_err(|error| {
        let mut observation = server.peers.update.observation.lock().unwrap();
        observation.phase = "blocked".into();
        observation.compatible = false;
        observation.blockers = vec![format!("{error:#}")];
        conflict(format!("update blocked: {error:#}"))
    })
}

pub(super) async fn detach(
    State(server): State<Machine>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Observation>, ApiError> {
    let _operation = server.peers.update.operation.lock().await;
    let mut pending = server.peers.update.transaction.lock().unwrap();
    let transaction = pending
        .as_mut()
        .ok_or_else(|| conflict("no prepared update"))?;
    if transaction.record.id != id || transaction.record.phase != "prepared" {
        return Err(conflict("handoff is stale or already used"));
    }
    let mut exit = server.exit.lock().unwrap();
    if exit.is_some() {
        return Err(conflict("server is already stopping"));
    }
    if transaction
        .admission
        .try_ready()
        .map_err(ApiError::from)?
        .is_none()
    {
        return Err(conflict("check runner still active"));
    }
    transaction.record.phase = "detached".into();
    save(&server, &transaction.record).map_err(ApiError::from)?;
    *exit = Some(format!("update handoff {id}"));
    let mut observation = server.peers.update.observation.lock().unwrap();
    observation.phase = "detaching".into();
    server.quit.notify_one();
    Ok(Json(observation.clone()))
}

pub(super) async fn cancel(
    State(server): State<Machine>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Observation>, ApiError> {
    let _operation = server.peers.update.operation.lock().await;
    let waiting = server
        .peers
        .update
        .waiting
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(pending, _)| *pending == id);
    if waiting {
        server.peers.update.waiting.lock().unwrap().take();
        let (_, observation) = server.preflight().await.map_err(ApiError::from)?;
        *server.peers.update.observation.lock().unwrap() = observation.clone();
        return Ok(Json(observation));
    }
    {
        let pending = server.peers.update.transaction.lock().unwrap();
        let tx = pending
            .as_ref()
            .ok_or_else(|| conflict("no prepared update"))?;
        if tx.record.id != id || tx.record.phase != "prepared" {
            return Err(conflict("handoff cannot be cancelled after detach"));
        }
    }
    server.abort_update();
    let apps: Vec<_> = server
        .tenants
        .lock()
        .await
        .values()
        .map(|t| t.app.clone())
        .collect();
    for app in apps {
        start_project(app, server.with_root, false);
    }
    let (_, observation) = server.preflight().await.map_err(ApiError::from)?;
    *server.peers.update.observation.lock().unwrap() = observation.clone();
    Ok(Json(observation))
}

pub(super) async fn acknowledge(
    State(server): State<Machine>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Observation>, ApiError> {
    let _operation = server.peers.update.operation.lock().await;
    let mut record = server
        .peers
        .update
        .recovered
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| conflict("no replacement handoff"))?;
    if record.id != id {
        return Err(conflict("handoff is stale or already acknowledged"));
    }
    if record.phase == "complete" {
        let observation = server.peers.update.observation.lock().unwrap().clone();
        if observation.phase == "complete" {
            return Ok(Json(observation));
        }
        return Err(conflict("host observation is not current"));
    }
    if !server.no_lease && server.lease.lock().unwrap().state() != "connected" {
        return Err(conflict("claim the app lease before acknowledging handoff"));
    }
    let admission = admission(&server)
        .map_err(ApiError::from)?
        .ok_or_else(|| conflict("previous controller still owns check admission"))?;
    if admission.try_ready().map_err(ApiError::from)?.is_none() {
        return Err(conflict(
            "check runners must finish before handoff acknowledgement",
        ));
    }
    let mut observation = server.finish_attachment().await.map_err(|error| {
        server.update_failure(&error);
        conflict(format!("host attachment failed: {error:#}"))
    })?;
    record.phase = "complete".into();
    save(&server, &record).map_err(ApiError::from)?;
    *server.peers.update.recovered.lock().unwrap() = Some(record);
    observation.phase = "complete".into();
    *server.peers.update.observation.lock().unwrap() = observation.clone();
    server
        .peers
        .update
        .ready
        .store(true, std::sync::atomic::Ordering::Release);
    for tenant in server.tenants.lock().await.values() {
        start_project(tenant.app.clone(), server.with_root, server.restore);
    }
    remote::start(&server).await;
    Ok(Json(observation))
}

pub(super) async fn retry(
    State(server): State<Machine>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Observation>, ApiError> {
    let _operation = server.peers.update.operation.lock().await;
    let mut record = server
        .peers
        .update
        .recovered
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| conflict("no replacement handoff"))?;
    if record.id != id || record.phase == "complete" {
        return Err(conflict("handoff is stale or complete"));
    }
    let mut exit = server.exit.lock().unwrap();
    if exit.is_some() {
        return Err(conflict("server is already stopping"));
    }
    record.phase = "detached".into();
    save(&server, &record).map_err(ApiError::from)?;
    *server.peers.update.recovered.lock().unwrap() = Some(record);
    *exit = Some(format!("update handoff {id}"));
    server.quit.notify_one();
    let mut observation = server.peers.update.observation.lock().unwrap();
    observation.phase = "detaching".into();
    Ok(Json(observation.clone()))
}

pub(super) async fn watch(server: Machine) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if server.exit.lock().unwrap().is_some() {
            return;
        }
        let Ok(_operation) = server.peers.update.operation.try_lock() else {
            continue;
        };
        if server.peers.update.transaction.lock().unwrap().is_some() {
            continue;
        }
        {
            let waiting = server.peers.update.waiting.lock().unwrap();
            if let Some((_, admission)) = waiting.as_ref() {
                if let Ok(count) = admission.running() {
                    let mut observation = server.peers.update.observation.lock().unwrap();
                    observation.compatible = count == 0;
                    observation.blockers = if count == 0 {
                        Vec::new()
                    } else {
                        vec![format!(
                            "{count} check runners are starting, running or draining"
                        )]
                    };
                }
                continue;
            }
        }
        if !server
            .peers
            .update
            .ready
            .load(std::sync::atomic::Ordering::Acquire)
        {
            continue;
        }
        let refreshed = async {
            server.attach_update_hosts()?;
            let hosts = server.peers.update.hosts.lock().unwrap().clone();
            let mut observation = inventory(&server, &hosts).await?;
            let previous = server.peers.update.observation.lock().unwrap().clone();
            observation.handoff_id = previous.handoff_id;
            if ["attaching", "complete"].contains(&previous.phase.as_str()) {
                observation.phase = previous.phase;
            }
            if let Some(admission) = admission(&server)? {
                let count = admission.running()?;
                if count > 0 {
                    observation.compatible = false;
                    observation.blockers.push(format!(
                        "{count} check runners are starting, running or draining"
                    ));
                }
            } else {
                observation.compatible = false;
                observation
                    .blockers
                    .push("another update owns check admission".into());
            }
            Ok::<_, anyhow::Error>(observation)
        }
        .await;
        match refreshed {
            Ok(observation) => *server.peers.update.observation.lock().unwrap() = observation,
            Err(error) => {
                // Normal launches pass through durable nonce-only and unregistered
                // states. They block an update cut, not the running tenant itself.
                let mut observation = server.peers.update.observation.lock().unwrap();
                observation.phase = "blocked".into();
                observation.compatible = false;
                observation.attached_hosts = 0;
                observation.blockers = vec![format!("{error:#}")];
            }
        }
    }
}

#[cfg(test)]
mod tests;
