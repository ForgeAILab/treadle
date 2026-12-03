//! Lifetime guard for standalone hosts launched by disposable test daemons.

use super::{discovery, runtime};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
struct Owner {
    pid: u32,
    start: String,
    home: PathBuf,
}

pub fn record(directory: &Path, root: &Path) -> Result<()> {
    if std::env::var_os("TREADLE_FIXTURE_RUN").is_none() {
        return Ok(());
    }
    let home = match std::env::var_os("TREADLE_HOME") {
        Some(home) => PathBuf::from(home).canonicalize()?,
        None => root
            .parent()
            .and_then(Path::parent)
            .context("test host has no fixture home")?
            .canonicalize()?,
    };
    ensure!(
        root.starts_with(&home),
        "test host is outside its disposable home"
    );
    let pid = unsafe { libc::getppid() } as u32;
    ensure!(pid > 1, "test fixture owner already exited");
    let owner = Owner {
        pid,
        start: discovery::process_start(pid)
            .context("test fixture owner has no process identity")?,
        home,
    };
    runtime::private_write(directory, "fixture-owner.json", |file| {
        serde_json::to_writer(file, &owner)?;
        Ok(())
    })?;
    runtime::private_write(&owner.home, ".treadle-test-owner.json", |file| {
        serde_json::to_writer(file, &owner)?;
        Ok(())
    })?;
    Ok(())
}

pub async fn expired(directory: &Path) -> Result<()> {
    let path = directory.join("fixture-owner.json");
    if !path.exists() {
        return std::future::pending().await;
    }
    let owner: Owner = serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(
        owner.pid > 1 && directory.starts_with(&owner.home),
        "invalid fixture owner"
    );
    loop {
        if !directory.exists()
            || !owner.home.exists()
            || discovery::process_start(owner.pid).as_deref() != Some(&owner.start)
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
