//! Machine-wide controller discovery and generation selection. No child is migrated.

use super::{control, discovery, runtime, wire::*};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[derive(Default)]
struct Lane {
    state: Mutex<LaneState>,
    changed: Condvar,
}

#[derive(Default)]
struct LaneState {
    paused: bool,
    active: usize,
    detached: bool,
}

fn lane(root: &Path) -> Arc<Lane> {
    static LANES: OnceLock<Mutex<std::collections::BTreeMap<std::path::PathBuf, Arc<Lane>>>> =
        OnceLock::new();
    LANES
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(root.to_owned())
        .or_default()
        .clone()
}

pub struct LaunchGuard(Arc<Lane>);
impl Drop for LaunchGuard {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().active -= 1;
        self.0.changed.notify_all();
    }
}

pub fn launching(root: &Path) -> Result<LaunchGuard> {
    let lane = lane(root);
    {
        let mut state = lane.state.lock().unwrap();
        while state.paused && !state.detached {
            state = lane.changed.wait(state).unwrap();
        }
        ensure!(
            !state.detached,
            "server controller detached; launch on the replacement"
        );
        state.active += 1;
    }
    Ok(LaunchGuard(lane))
}

pub struct Freeze(Arc<Lane>);
impl Freeze {
    pub fn detach(&self) {
        self.0.state.lock().unwrap().detached = true;
        self.0.changed.notify_all();
    }
}
impl Drop for Freeze {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().paused = false;
        self.0.changed.notify_all();
    }
}

pub fn pause_launches(root: &Path) -> Result<Freeze> {
    let lane = lane(root);
    {
        let mut state = lane.state.lock().unwrap();
        while state.paused && !state.detached {
            state = lane.changed.wait(state).unwrap();
        }
        ensure!(!state.detached, "server controller already detached");
        state.paused = true;
        while state.active != 0 {
            state = lane.changed.wait(state).unwrap();
        }
    }
    Ok(Freeze(lane))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cut {
    pub welcome: Welcome,
    pub terminals: Vec<runtime::Info>,
}

pub fn compatibility() -> Compatibility {
    let mut offer = Compatibility::v1();
    for capability in [
        "kind-history-v1",
        "canonical-attach-v1",
        "terminal-reset-v1",
    ] {
        offer.required.insert(capability.into());
    }
    offer
}

pub fn manifests(root: &Path) -> Result<Vec<discovery::Manifest>> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    discovery::discover(root)
}

pub fn attach_all(root: &Path) -> Result<Vec<discovery::Manifest>> {
    let manifests = manifests(root)?;
    let live: Vec<_> = manifests
        .into_iter()
        .filter(|m| !discovery::confirmed_dead(m) && !m.directory.join("retired").exists())
        .collect();
    ensure!(
        live.len() <= 2,
        "more than two live PTY host generations; update blocked"
    );
    // Validate every manifest before claiming any controller epoch.
    for manifest in &live {
        control::negotiate(&compatibility(), &manifest.compatibility)?;
    }
    Ok(live)
}

pub fn persist_receipt(manifest: &discovery::Manifest, info: &runtime::Info) -> Result<()> {
    ensure!(
        info.exit.is_some(),
        "a live terminal cannot have a reconciled receipt"
    );
    runtime::private_write(
        &manifest.directory,
        &format!("reconciled-{}.json", info.target.terminal.as_str()),
        |file| {
            serde_json::to_writer(file, info)?;
            Ok(())
        },
    )?;
    Ok(())
}

/// A consumed exit remains provable after its host slot and checkpoint retire.
pub fn receipt(manifest: &discovery::Manifest, target: &Target) -> Result<runtime::Info> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    discovery::read_credential(&manifest.directory)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(
            manifest
                .directory
                .join(format!("reconciled-{}.json", target.terminal.as_str())),
        )?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0
            && metadata.len() <= MAX_FRAME_BYTES as u64,
        "invalid reconciled host receipt"
    );
    let info: runtime::Info = serde_json::from_reader(file)?;
    ensure!(
        info.schema == 1 && info.target == *target && info.exit.is_some(),
        "reconciled exit identity mismatch"
    );
    Ok(info)
}

#[derive(Debug)]
pub enum Selection {
    Existing(discovery::Manifest),
    Launch,
}

/// A third build uses the newest compatible generation until an older one retires.
pub fn select(mut live: Vec<discovery::Manifest>, desired_build: &str) -> Result<Selection> {
    ensure!(live.len() <= 2, "more than two live host generations");
    for manifest in &live {
        control::negotiate(&compatibility(), &manifest.compatibility)?;
    }
    live.sort_by(|a, b| (a.started_at, &a.identity.host).cmp(&(b.started_at, &b.identity.host)));
    if live.len() == 2 || live.last().is_some_and(|m| m.build_id == desired_build) {
        return Ok(Selection::Existing(live.pop().unwrap()));
    }
    Ok(Selection::Launch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn detached_launch_waiters_unwind_without_holding_runtime_teardown() {
        let root = std::env::temp_dir().join(format!(
            "handoff-lane-{}",
            runtime::new_id().unwrap().as_str()
        ));
        let frozen = pause_launches(&root).unwrap();
        let (started, starting) = tokio::sync::oneshot::channel();
        let (done, completed) = tokio::sync::oneshot::channel();
        let worker = std::thread::spawn({
            let root = root.clone();
            move || {
                let _ = started.send(());
                let _ = done.send(launching(&root).is_err());
            }
        });
        crate::test_wait::timeout(starting).await.unwrap().unwrap();
        frozen.detach();
        assert!(crate::test_wait::timeout(completed).await.unwrap().unwrap());
        worker.join().unwrap();
        drop(frozen);
        assert!(launching(&root).is_err());
        assert!(pause_launches(&root).is_err());
    }

    fn manifest(id: &str, build: &str, started_at: u64) -> discovery::Manifest {
        discovery::Manifest {
            schema: 1,
            identity: HostIdentity {
                machine: Id::new("machine").unwrap(),
                host: Id::new(id).unwrap(),
            },
            directory: format!("/tmp/{id}").into(),
            socket: format!("/tmp/{id}/host.sock").into(),
            pid: 1,
            process_start: None,
            started_at,
            build_id: build.into(),
            compatibility: compatibility(),
            executable: None,
        }
    }

    #[test]
    fn two_generations_defer_a_third_and_rollback_uses_the_newest_compatible_host() {
        let old = manifest("old", "A", 1);
        let new = manifest("new", "B", 2);
        assert!(matches!(
            select(vec![old.clone()], "B").unwrap(),
            Selection::Launch
        ));
        for desired in ["A", "B", "C"] {
            let Selection::Existing(selected) =
                select(vec![new.clone(), old.clone()], desired).unwrap()
            else {
                panic!("third generation must wait")
            };
            assert_eq!(selected.identity, new.identity);
        }
        assert!(matches!(select(vec![new], "C").unwrap(), Selection::Launch));
        let mut incompatible = old.clone();
        incompatible.compatibility.versions[0].major = 99;
        assert!(select(vec![incompatible], "B").is_err());
        assert!(select(vec![old.clone(), old.clone(), old], "C").is_err());
    }
}
