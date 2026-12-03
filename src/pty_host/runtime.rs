use super::{control::InputLedger, engine, wire::*};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CHECKPOINT_MAGIC: &[u8] = b"TREADLE-HOST-CHECKPOINT-1\n";

pub fn new_id() -> Result<Id> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Id::new(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
        .map_err(anyhow::Error::msg)
}

pub fn private_write(
    directory: &Path,
    name: &str,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<PathBuf> {
    ensure!(
        !name.contains('/') && name != "." && name != "..",
        "invalid private record name"
    );
    let target = directory.join(name);
    let temporary = directory.join(format!(".{}.tmp", new_id()?.as_str()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temporary)?;
        write(&mut file)?;
        file.sync_all()?;
        std::fs::rename(&temporary, &target)?;
        File::open(directory)?.sync_all()?;
        Ok(target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

pub fn private_directory(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "host directory must be absolute");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "host directory is not a private directory"
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    Ok(path.canonicalize()?)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    pub schema: u16,
    pub target: Target,
    pub nonce: Id,
    pub creation_digest: String,
    pub kind: TerminalKind,
    pub owner: Owner,
    pub pid: u32,
    pub process_start: Option<String>,
    pub started_at: u64,
    pub grid: Grid,
    pub sequence: u64,
    pub generation: u64,
    pub last_output_at: u64,
    #[serde(default)]
    pub history_bytes: usize,
    #[serde(default)]
    pub history_limit: usize,
    #[serde(default)]
    pub history_lines: usize,
    #[serde(default)]
    pub disk_history_bytes: u64,
    #[serde(default)]
    pub disk_history_lines: usize,
    #[serde(default)]
    pub history_error: Option<String>,
    #[serde(default)]
    pub history_total_lines: usize,
    pub paused: bool,
    #[serde(default)]
    pub foreground: Option<String>,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub stop_requested: bool,
    pub conversation: Option<Conversation>,
    pub exit: Option<engine::Exit>,
    pub checkpoint: Option<String>,
    #[serde(default)]
    pub closing: Option<CloseReason>,
}

pub struct Slot {
    pub info: Mutex<Info>,
    pub engine: Mutex<Option<Arc<engine::Terminal>>>,
    pub input: Mutex<InputLedger>,
    pub(crate) transition: Arc<tokio::sync::Mutex<()>>,
    pub(crate) acknowledged: std::sync::atomic::AtomicBool,
}

impl Slot {
    pub fn live(&self) -> Option<Arc<engine::Terminal>> {
        self.engine.lock().unwrap().clone()
    }

    pub fn info(&self) -> Info {
        let mut info = self.info.lock().unwrap().clone();
        if let Some(engine) = self.live() {
            let view = engine.status();
            info.grid = view.grid;
            info.sequence = view.sequence;
            info.paused = view.paused;
            info.exit = view.exit;
            info.last_output_at = view.last_output_at;
            info.history_bytes = view.history_bytes;
            info.history_limit = view.history_limit;
            info.history_lines = view.history_lines;
            info.disk_history_bytes = view.disk_history_bytes;
            info.disk_history_lines = view.disk_history_lines;
            info.history_error = view.history_error;
            info.history_total_lines = view.history_total_lines;
            (info.foreground, info.running) = engine.foreground();
            info.stop_requested = engine.stop_requested();
        }
        info.generation = self.input.lock().unwrap().generation();
        info
    }
}

pub struct Runtime {
    pub identity: HostIdentity,
    pub directory: PathBuf,
    pub(crate) slots: Mutex<BTreeMap<Id, Arc<Slot>>>,
    pub(crate) epoch: Mutex<std::num::NonZeroU64>,
    settings: Mutex<crate::terminal_colors::TerminalSettings>,
    budget: Mutex<super::budget::Budget>,
    connected: std::sync::atomic::AtomicBool,
    idle_timeout: Duration,
    errors: Mutex<Vec<String>>,
    // Last: test cleanup must follow all runtime resources and Arc-held writers.
    #[cfg(test)]
    fixture_owner: Mutex<Option<Box<dyn std::any::Any + Send + Sync>>>,
}

impl Runtime {
    pub fn new(identity: HostIdentity, directory: &Path) -> Result<Arc<Self>> {
        let timeout = if option_env!("TREADLE_UPGRADE_FIXTURE") == Some("b7") {
            let path = directory
                .parent()
                .context("fixture host has no root")?
                .join("fixture-orphan-ms");
            match std::fs::read_to_string(path) {
                Ok(value) => {
                    let milliseconds: u64 = value.trim().parse()?;
                    ensure!(
                        (100..=60_000).contains(&milliseconds),
                        "invalid fixture orphan timeout"
                    );
                    Duration::from_millis(milliseconds)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => engine::ORPHAN_IDLE,
                Err(error) => return Err(error.into()),
            }
        } else {
            engine::ORPHAN_IDLE
        };
        Self::build(identity, directory, timeout)
    }

    fn build(
        identity: HostIdentity,
        directory: &Path,
        idle_timeout: Duration,
    ) -> Result<Arc<Self>> {
        let directory = private_directory(directory)?;
        let budget = super::budget::Budget::new(
            directory.parent().context("host directory has no parent")?,
            &identity,
        )?;
        let runtime = Arc::new(Self {
            identity,
            directory,
            budget: Mutex::new(budget),
            connected: std::sync::atomic::AtomicBool::new(true),
            slots: Mutex::new(BTreeMap::new()),
            epoch: Mutex::new(std::num::NonZeroU64::new(1).unwrap()),
            settings: Mutex::new(Default::default()),
            idle_timeout,
            errors: Mutex::new(Vec::new()),
            #[cfg(test)]
            fixture_owner: Mutex::new(None),
        });
        let weak = Arc::downgrade(&runtime);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Some(runtime) = weak.upgrade() else { break };
                if let Err(error) = runtime.sweep().await {
                    let mut errors = runtime.errors.lock().unwrap();
                    if errors.len() == 16 {
                        errors.remove(0);
                    }
                    errors.push(error.to_string());
                }
            }
        });
        Ok(runtime)
    }

    #[cfg(test)]
    pub(crate) fn retain_fixture_owner(&self, owner: impl std::any::Any + Send + Sync) {
        let mut held = self.fixture_owner.lock().unwrap();
        assert!(held.is_none(), "fixture owner is already attached");
        *held = Some(Box::new(owner));
    }

    #[cfg(test)]
    pub fn for_test(
        identity: HostIdentity,
        directory: &Path,
        timeout: Duration,
    ) -> Result<Arc<Self>> {
        Self::build(identity, directory, timeout)
    }

    pub fn create(
        &self,
        nonce: Id,
        kind: TerminalKind,
        owner: Owner,
        launch: &Launch,
    ) -> Result<Arc<Slot>> {
        let mut slots = self.slots.lock().unwrap();
        let digest = Sha256::digest(serde_json::to_vec(&(kind, &owner, launch))?);
        let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(slot) = slots
            .values()
            .find(|s| s.info.lock().unwrap().nonce == nonce)
        {
            ensure!(
                slot.info.lock().unwrap().creation_digest == digest,
                "creation nonce reused with different arguments"
            );
            return Ok(slot.clone());
        }
        let nonce_path = self
            .directory
            .join(format!("nonce-{}.json", nonce.as_str()));
        ensure!(
            !nonce_path.exists(),
            "creation nonce was already acknowledged or failed; use a fresh nonce"
        );
        let target = Target {
            terminal: new_id()?,
            run: new_id()?,
        };
        private_write(
            &self.directory,
            &format!("nonce-{}.json", nonce.as_str()),
            |file| {
                serde_json::to_writer(
                    file,
                    &serde_json::json!({"schema":1,"target":target,"digest":digest}),
                )?;
                Ok(())
            },
        )?;
        let started_at = engine::now_ms();
        let terminal = engine::Terminal::spawn_with_storage(
            launch,
            kind,
            self.settings.lock().unwrap().clone(),
            0,
            (kind != TerminalKind::Agent).then(|| {
                self.directory
                    .join(format!("{}.history.zst", target.terminal.as_str()))
            }),
        )?;
        let info = Info {
            schema: 1,
            target: target.clone(),
            nonce,
            creation_digest: digest,
            kind,
            owner,
            pid: terminal.pid(),
            process_start: super::discovery::process_start(terminal.pid()),
            started_at,
            grid: launch.grid,
            sequence: 0,
            generation: 0,
            last_output_at: 0,
            history_bytes: 0,
            history_limit: 0,
            history_lines: 0,
            disk_history_bytes: 0,
            disk_history_lines: 0,
            history_error: None,
            history_total_lines: 0,
            paused: false,
            foreground: None,
            running: false,
            stop_requested: false,
            conversation: None,
            exit: None,
            checkpoint: None,
            closing: None,
        };
        let slot = Arc::new(Slot {
            info: Mutex::new(info),
            engine: Mutex::new(Some(terminal)),
            input: Mutex::new(InputLedger::new(
                target.clone(),
                *self.epoch.lock().unwrap(),
                0,
            )),
            transition: Arc::new(tokio::sync::Mutex::new(())),
            acknowledged: std::sync::atomic::AtomicBool::new(false),
        });
        slots.insert(target.terminal.clone(), slot.clone());
        if let Err(error) = self.save_info(&slot.info()) {
            if let Some(engine) = slot.live() {
                engine.force_stop();
            }
            slots.remove(&target.terminal);
            return Err(error);
        }
        drop(slots);
        self.rebalance();
        Ok(slot)
    }

    pub fn slot(&self, target: &Target) -> Result<Arc<Slot>> {
        let slot = self
            .slots
            .lock()
            .unwrap()
            .get(&target.terminal)
            .cloned()
            .context("unknown hosted terminal")?;
        ensure!(
            slot.info.lock().unwrap().target == *target,
            "hosted run incarnation changed"
        );
        Ok(slot)
    }

    pub fn lookup_creation(
        &self,
        nonce: &Id,
        kind: TerminalKind,
        owner: &Owner,
        launch: &Launch,
    ) -> Result<Arc<Slot>> {
        let digest = Sha256::digest(serde_json::to_vec(&(kind, owner, launch))?);
        let digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let slots = self.slots.lock().unwrap();
        let slot = slots
            .values()
            .find(|s| s.info.lock().unwrap().nonce == *nonce)
            .context("creation result is pending, unknown or already acknowledged")?;
        ensure!(
            slot.info.lock().unwrap().creation_digest == digest,
            "creation nonce reused with different arguments"
        );
        Ok(slot.clone())
    }

    pub fn list(&self) -> Vec<Info> {
        self.slots
            .lock()
            .unwrap()
            .values()
            .map(|s| s.info())
            .collect()
    }

    pub fn connected(&self, connected: bool) {
        self.connected
            .store(connected, std::sync::atomic::Ordering::Release);
        for slot in self.slots.lock().unwrap().values() {
            if let Some(engine) = slot.live() {
                engine.connected(connected);
            }
        }
    }

    pub fn save_info(&self, info: &Info) -> Result<PathBuf> {
        private_write(
            &self.directory,
            &format!("{}.json", info.target.terminal.as_str()),
            |file| {
                serde_json::to_writer(file, info)?;
                Ok(())
            },
        )
    }

    fn save_checkpoint(&self, info: &Info, export: &engine::Export) -> Result<String> {
        ensure!(
            export.bytes.len() as u64 <= MAX_CHECKPOINT_BYTES,
            "checkpoint export exceeds wire limit"
        );
        let name = format!("{}.checkpoint", info.target.terminal.as_str());
        let metadata = serde_json::to_vec(info)?;
        ensure!(
            metadata.len() <= MAX_FRAME_BYTES,
            "checkpoint metadata too large"
        );
        private_write(&self.directory, &name, |file| {
            file.write_all(CHECKPOINT_MAGIC)?;
            file.write_all(&(metadata.len() as u32).to_be_bytes())?;
            file.write_all(&(export.bytes.len() as u64).to_be_bytes())?;
            file.write_all(&metadata)?;
            file.write_all(&export.bytes)?;
            Ok(())
        })?;
        Ok(name)
    }

    pub fn read_checkpoint(&self, info: &Info) -> Result<Vec<u8>> {
        read_checkpoint(&self.directory, info)
    }

    async fn sweep(&self) -> Result<()> {
        let slots: Vec<_> = self.slots.lock().unwrap().values().cloned().collect();
        let results =
            futures_util::future::join_all(slots.into_iter().map(|slot| self.sweep_slot(slot)))
                .await;
        for result in results {
            result?;
        }
        self.rebalance();
        Ok(())
    }

    async fn sweep_slot(&self, slot: Arc<Slot>) -> Result<()> {
        let Some(observed) = slot.live() else {
            return Ok(());
        };
        #[cfg(test)]
        {
            let gate =
                super::runtime_tests::inspection_gate(&slot.info.lock().unwrap().target.terminal);
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
        }
        let inspect = observed.clone();
        let mut view = tokio::task::spawn_blocking(move || inspect.status()).await?;
        let _transition = slot.transition.lock().await;
        if slot.acknowledged.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(());
        }
        let Some(terminal) = slot.live() else {
            return Ok(());
        };
        if !Arc::ptr_eq(&observed, &terminal) {
            return Ok(());
        }
        if let Some((generation, export)) = terminal.idle_candidate(self.idle_timeout) {
            let name = self.save_checkpoint(&slot.info(), &export)?;
            let held = self
                .fixture_idle_barrier(&slot.info().target, &terminal, export.view.sequence)
                .await?;
            let committed = terminal.commit_idle_close(generation, self.idle_timeout);
            if held && !committed {
                private_write(
                    &self.directory,
                    &format!(
                        "fixture-idle-cancelled-{}",
                        slot.info().target.terminal.as_str()
                    ),
                    |file| {
                        serde_json::to_writer(file, &terminal.status().sequence)?;
                        Ok(())
                    },
                )?;
            }
            if committed {
                let mut info = slot.info();
                info.checkpoint = Some(name);
                info.closing = Some(CloseReason::ClosedWhenIdle);
                if let Err(error) = self.save_info(&info) {
                    terminal.cancel_idle_close();
                    return Err(error);
                }
                *slot.info.lock().unwrap() = info;
                terminal.stop(CloseReason::ClosedWhenIdle).await?;
                view = terminal.status();
            }
        }
        if view.exit.is_some() {
            // A final status is read under the transition guard only after exit
            // was observed; live input never waits for the passive screen read.
            let view = terminal.status();
            if view.exit.is_none() {
                return Ok(());
            }
            let mut info = slot.info();
            if info.checkpoint.is_none() {
                info.checkpoint = Some(self.save_checkpoint(&info, &terminal.export_checkpoint())?);
            }
            terminal.set_history_limit(0);
            let status = terminal.status();
            info.history_bytes = 0;
            info.history_limit = 0;
            info.history_lines = 0;
            info.disk_history_bytes = status.disk_history_bytes;
            info.disk_history_lines = status.disk_history_lines;
            info.history_error = status.history_error;
            self.save_info(&info)?;
            *slot.info.lock().unwrap() = info;
            slot.engine.lock().unwrap().take();
        }
        Ok(())
    }

    async fn fixture_idle_barrier(
        &self,
        target: &Target,
        terminal: &engine::Terminal,
        cut: u64,
    ) -> Result<bool> {
        if option_env!("TREADLE_UPGRADE_FIXTURE") != Some("b7") {
            return Ok(false);
        }
        let hold = self.directory.join("fixture-hold-idle");
        if !hold.exists() {
            return Ok(false);
        }
        let name = format!("fixture-idle-candidate-{}", target.terminal.as_str());
        private_write(&self.directory, &name, |file| {
            serde_json::to_writer(file, &serde_json::json!({"sequence":cut}))?;
            Ok(())
        })?;
        let mut sequence = cut;
        while hold.exists() {
            let current = terminal.status().sequence;
            if current != sequence {
                sequence = current;
                private_write(
                    &self.directory,
                    &format!("fixture-idle-observed-{}", target.terminal.as_str()),
                    |file| {
                        serde_json::to_writer(
                            file,
                            &serde_json::json!({"sequence":sequence,
                        "connected":self.connected.load(std::sync::atomic::Ordering::Acquire)}),
                        )?;
                        Ok(())
                    },
                )?;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(true)
    }

    pub async fn shutdown(&self) -> Result<()> {
        let slots: Vec<_> = self.slots.lock().unwrap().values().cloned().collect();
        let results = futures_util::future::join_all(slots.into_iter().map(|slot| async move {
            let _transition = slot.transition.lock().await;
            if let Some(engine) = slot.live() {
                engine.stop(CloseReason::Stopped).await?;
            }
            Ok::<_, anyhow::Error>(())
        }))
        .await;
        for result in results {
            result?;
        }
        self.sweep().await
    }

    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().clone()
    }

    fn rebalance(&self) {
        let budget = self.budget.lock().unwrap();
        let terminals: Vec<_> = self
            .slots
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(id, slot)| slot.live().map(|engine| (id.clone(), engine)))
            .collect();
        if let Err(error) = budget.rebalance(
            &terminals,
            self.connected.load(std::sync::atomic::Ordering::Acquire),
        ) {
            for (_, engine) in terminals {
                engine.set_history_limit(0);
            }
            let mut errors = self.errors.lock().unwrap();
            if errors.len() == 16 {
                errors.remove(0);
            }
            errors.push(format!(
                "history allocation unavailable; agents remain live: {error}"
            ));
        }
    }

    pub fn history_allocations(&self) -> Result<Vec<super::budget::Allocation>> {
        self.budget.lock().unwrap().allocations()
    }

    pub fn configure(&self, patch: BTreeMap<String, serde_json::Value>) -> Result<()> {
        let mut value = serde_json::to_value(self.settings.lock().unwrap().clone())?;
        value.as_object_mut().unwrap().extend(patch);
        let settings: crate::terminal_colors::TerminalSettings = serde_json::from_value(value)?;
        settings.validate().map_err(anyhow::Error::msg)?;
        *self.settings.lock().unwrap() = settings.clone();
        let slots: Vec<_> = self.slots.lock().unwrap().values().cloned().collect();
        for slot in slots {
            if let Some(engine) = slot.live() {
                if engine.status().exit.is_none() {
                    engine.configure(settings.clone())?;
                }
            }
        }
        Ok(())
    }

    pub fn bind_session(&self, slot: &Arc<Slot>, conversation: Conversation) -> Result<()> {
        let mut info = slot.info();
        if let Some(engine) = slot.live() {
            engine.bind_session(info.started_at, serde_json::to_string(&conversation)?);
        }
        info.conversation = Some(conversation);
        self.save_info(&info)?;
        *slot.info.lock().unwrap() = info;
        Ok(())
    }

    pub async fn acknowledge(&self, target: &Target, sequence: u64) -> Result<()> {
        let slot = self.slot(target)?;
        self.sweep_slot(slot.clone()).await?;
        let _transition = slot.transition.lock().await;
        let info = slot.info();
        ensure!(
            info.exit.is_some() && info.sequence == sequence,
            "exit acknowledgement does not match final sequence"
        );
        slot.acknowledged
            .store(true, std::sync::atomic::Ordering::Release);
        self.slots.lock().unwrap().remove(&target.terminal);
        for name in [
            Some(format!("{}.json", target.terminal.as_str())),
            info.checkpoint,
            Some(format!("{}.history.zst", target.terminal.as_str())),
        ] {
            if let Some(name) = name {
                match std::fs::remove_file(self.directory.join(name)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        File::open(&self.directory)?.sync_all()?;
        Ok(())
    }

    pub fn saved_records(directory: &Path) -> Result<Vec<Info>> {
        let mut records = Vec::new();
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().and_then(|s| s.to_str()) != Some("json")
                || stem.len() != 32
                || !stem.bytes().all(|b| b.is_ascii_hexdigit())
            {
                continue;
            }
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)?;
            ensure!(
                file.metadata()?.len() <= MAX_FRAME_BYTES as u64,
                "saved host record too large"
            );
            let info: Info = serde_json::from_reader(file)?;
            ensure!(info.schema == 1, "unsupported saved host record version");
            records.push(info);
        }
        Ok(records)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        for slot in self.slots.get_mut().unwrap().values() {
            if let Some(engine) = slot.live() {
                engine.set_history_limit(0);
                engine.force_stop();
            }
        }
    }
}

pub fn read_checkpoint(directory: &Path, info: &Info) -> Result<Vec<u8>> {
    let name = info
        .checkpoint
        .as_ref()
        .context("terminal has no saved checkpoint")?;
    ensure!(
        name == &format!("{}.checkpoint", info.target.terminal.as_str()),
        "checkpoint identity mismatch"
    );
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory.join(name))?;
    let mut magic = vec![0; CHECKPOINT_MAGIC.len()];
    file.read_exact(&mut magic)?;
    ensure!(magic == CHECKPOINT_MAGIC, "invalid host checkpoint version");
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    let metadata_len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
    let bytes_len = u64::from_be_bytes(header[4..].try_into().unwrap());
    ensure!(
        metadata_len <= MAX_FRAME_BYTES
            && bytes_len <= MAX_CHECKPOINT_BYTES
            && file.metadata()?.len()
                == (CHECKPOINT_MAGIC.len() + 12 + metadata_len) as u64 + bytes_len,
        "invalid host checkpoint lengths"
    );
    let mut metadata = vec![0; metadata_len];
    file.read_exact(&mut metadata)?;
    let saved: Info = serde_json::from_slice(&metadata)?;
    ensure!(
        saved.schema == 1 && saved.target == info.target,
        "checkpoint target mismatch"
    );
    let mut bytes = vec![0; bytes_len as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub fn read_history(
    directory: &Path,
    info: &Info,
    before: usize,
    count: usize,
) -> Result<super::retention::Page> {
    let end = if before == 0 {
        info.history_total_lines
    } else {
        before.min(info.history_total_lines)
    };
    let offset = info.history_total_lines - end;
    let lines = super::disk_history::Disk::saved_text(
        directory.join(format!("{}.history.zst", info.target.terminal.as_str())),
        offset,
        count,
    )?;
    let cursor = end.saturating_sub(lines.len());
    Ok(super::retention::Page {
        lines,
        before: cursor,
        has_more: cursor
            > info
                .history_total_lines
                .saturating_sub(info.disk_history_lines),
    })
}
