use super::{
    discovery,
    engine::Terminal,
    runtime,
    wire::{HostIdentity, Id},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const MACHINE_HISTORY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Allocation {
    pub pid: u32,
    pub process_start: String,
    pub host: Id,
    pub terminal: Id,
    pub bytes: usize,
    #[serde(default)]
    pub kind: Option<super::wire::TerminalKind>,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    schema: u16,
    entries: BTreeMap<String, Allocation>,
}

pub struct Budget {
    directory: PathBuf,
    machine: Id,
    host: Id,
    process_start: String,
    rebalance_gate: Mutex<()>,
}

impl Budget {
    pub fn new(root: &Path, identity: &HostIdentity) -> Result<Self> {
        Ok(Self {
            directory: runtime::private_directory(root)?,
            machine: identity.machine.clone(),
            host: identity.host.clone(),
            process_start: discovery::process_start(std::process::id())
                .ok_or_else(|| anyhow::anyhow!("cannot verify host process birth identity"))?,
            rebalance_gate: Mutex::new(()),
        })
    }

    pub fn rebalance(&self, terminals: &[(Id, Arc<Terminal>)], connected: bool) -> Result<()> {
        let _rebalance = self.rebalance_gate.lock().unwrap();
        let mut limits = Vec::new();
        self.transaction(|state| {
            let prefix = format!("{}:", self.host.as_str());
            let live: BTreeSet<_> = terminals
                .iter()
                .map(|(id, _)| format!("{prefix}{}", id.as_str()))
                .collect();
            state.entries.retain(|key, entry| {
                let owner_alive = match discovery::process_start(entry.pid) {
                    Some(start) => start == entry.process_start,
                    None => {
                        let absent = unsafe { libc::kill(entry.pid as i32, 0) } != 0
                            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
                        !absent
                    }
                };
                owner_alive && (!key.starts_with(&prefix) || live.contains(key))
            });
            for (id, terminal) in terminals {
                let key = format!("{prefix}{}", id.as_str());
                state.entries.entry(key).or_insert_with(|| Allocation {
                    pid: std::process::id(),
                    process_start: self.process_start.clone(),
                    host: self.host.clone(),
                    terminal: id.clone(),
                    bytes: 0,
                    kind: Some(terminal.kind()),
                });
            }
            if state.entries.is_empty() {
                return Ok(());
            }
            if !connected {
                for (id, terminal) in terminals {
                    let key = format!("{prefix}{}", id.as_str());
                    terminal.set_history_limit(state.entries[&key].bytes);
                }
                return Ok(());
            }
            let count = state.entries.len();
            let agents = state
                .entries
                .values()
                .filter(|entry| entry.kind == Some(super::wire::TerminalKind::Agent))
                .count();
            let shells = count - agents;
            let agent_share = (MACHINE_HISTORY_BYTES / count).min(1024 * 1024);
            let remaining = MACHINE_HISTORY_BYTES - agent_share * agents;
            let mut desired = BTreeMap::new();
            let mut shell_index = 0;
            for (key, entry) in &state.entries {
                let bytes = if entry.kind == Some(super::wire::TerminalKind::Agent) {
                    agent_share
                } else {
                    let bytes = remaining / shells + usize::from(shell_index < remaining % shells);
                    shell_index += 1;
                    bytes
                };
                desired.insert(key.clone(), bytes);
            }
            // Release local excess before publishing it as free. Another generation
            // retains its old grant until that host has actually trimmed its buffers.
            for (id, terminal) in terminals {
                let key = format!("{prefix}{}", id.as_str());
                let entry = state.entries.get_mut(&key).unwrap();
                let bytes = entry.bytes.min(desired[&key]);
                terminal.set_history_limit(bytes);
                entry.bytes = bytes;
            }
            let used = state.entries.values().map(|a| a.bytes).sum::<usize>();
            ensure!(
                used <= MACHINE_HISTORY_BYTES,
                "history grant invariant violated"
            );
            let mut free = MACHINE_HISTORY_BYTES - used;
            for (id, terminal) in terminals {
                let key = format!("{prefix}{}", id.as_str());
                let entry = state.entries.get_mut(&key).unwrap();
                let extra = (desired[&key] - entry.bytes).min(free);
                entry.bytes += extra;
                free -= extra;
                limits.push((terminal.clone(), entry.bytes));
            }
            Ok(())
        })?;
        // Other generations cannot reclaim this grant until this host releases it.
        // The grant is on disk before the output worker may use the increase.
        for (terminal, bytes) in limits {
            terminal.set_history_limit(bytes);
        }
        Ok(())
    }

    pub fn allocations(&self) -> Result<Vec<Allocation>> {
        let mut allocations = Vec::new();
        self.transaction(|state| {
            allocations = state.entries.values().cloned().collect();
            Ok(())
        })?;
        Ok(allocations)
    }

    fn transaction(&self, update: impl FnOnce(&mut State) -> Result<()>) -> Result<()> {
        let lock_name = format!("history-{}.lock", self.machine.as_str());
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(self.directory.join(lock_name))?;
        ensure!(
            lock.metadata()?.uid() == unsafe { libc::geteuid() },
            "history allocator owner mismatch"
        );
        ensure!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == 0,
            "lock history allocator"
        );
        let state_name = format!("history-{}.json", self.machine.as_str());
        let path = self.directory.join(&state_name);
        let mut state = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(file) => {
                ensure!(
                    file.metadata()?.uid() == unsafe { libc::geteuid() }
                        && file.metadata()?.len() <= 16 * 1024 * 1024,
                    "invalid history allocator record"
                );
                serde_json::from_reader::<_, State>(file)?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => State {
                schema: 1,
                ..Default::default()
            },
            Err(error) => return Err(error.into()),
        };
        ensure!(state.schema == 1, "unsupported history allocator version");
        let previous = serde_json::to_vec(&state)?;
        let result = update(&mut state);
        if let Err(error) = result {
            return Err(error);
        }
        let encoded = serde_json::to_vec(&state)?;
        if encoded != previous {
            if let Err(error) = runtime::private_write(&self.directory, &state_name, |file| {
                file.write_all(&encoded)?;
                Ok(())
            }) {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        let prefix = format!("{}:", self.host.as_str());
        let _ = self.transaction(|state| {
            state.entries.retain(|key, _| !key.starts_with(&prefix));
            Ok(())
        });
    }
}
