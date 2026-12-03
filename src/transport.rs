//! Private local daemon discovery and socket ownership.

use anyhow::{Context, Result, ensure};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub static SOCKET_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub(crate) fn read_private_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0
            && metadata.len() <= 16 * 1024 * 1024,
        "invalid private update record"
    );
    Ok(Some(serde_json::from_reader(file)?))
}

pub fn socket_path(repo: &Path) -> Result<PathBuf> {
    let home = crate::config::global_config_path()?;
    path_in(home.parent().context("no Treadle home")?, repo)
}

fn path_in(home: &Path, repo: &Path) -> Result<PathBuf> {
    ensure!(home.is_absolute(), "TREADLE_HOME must be an absolute path");
    let _ = repo;
    let name = "treadle.sock";
    let preferred = home.join("run").join(&name);
    let path = if preferred.as_os_str().as_bytes().len() < 104 {
        preferred
    } else {
        PathBuf::from("/tmp")
            .join(format!(
                "treadle-{}-{:x}",
                unsafe { libc::geteuid() },
                path_hash(home)
            ))
            .join(name)
    };
    ensure!(
        path.as_os_str().as_bytes().len() < 104,
        "Unix socket path exceeds the macOS 103-byte limit even after using the per-user temporary directory: {}",
        path.display()
    );
    Ok(path)
}

pub struct Socket {
    pub path: PathBuf,
}

impl Socket {
    /// Binding refuses an existing live server. The machine lock serializes startup.
    pub fn bind(path: PathBuf) -> Result<(Self, tokio::net::UnixListener)> {
        let run = path.parent().context("socket has no parent")?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(run)?;
        let metadata = std::fs::symlink_metadata(run)?;
        ensure!(
            metadata.is_dir() && metadata.uid() == unsafe { libc::geteuid() },
            "socket directory must be an owned directory: {}",
            run.display()
        );
        std::fs::set_permissions(run, std::fs::Permissions::from_mode(0o700))?;
        if let Ok(metadata) = std::fs::symlink_metadata(&path) {
            ensure!(
                metadata.file_type().is_socket(),
                "refusing to replace non-socket {}",
                path.display()
            );
            match std::os::unix::net::UnixStream::connect(&path) {
                Ok(_) => anyhow::bail!("a daemon is already listening on {}", path.display()),
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(&path)?
                }
                Err(error) => return Err(error).context("check stale daemon socket"),
            }
        }
        let listener = tokio::net::UnixListener::bind(&path)?;
        let owner = Self { path };
        std::fs::set_permissions(&owner.path, std::fs::Permissions::from_mode(0o600))?;
        Ok((owner, listener))
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn marker_socket(repo: &Path) -> Option<PathBuf> {
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(repo.join(".treadle/daemon.json")).ok()?).ok()?;
    value["socket"].as_str().map(PathBuf::from)
}

pub fn discover_socket(cwd: &Path) -> Result<PathBuf> {
    if let Some(socket) = SOCKET_OVERRIDE.get() {
        return Ok(socket.clone());
    }
    if let Some(socket) = std::env::var_os("TREADLE_SOCKET") {
        return Ok(socket.into());
    }
    project_socket(cwd)
}

pub fn project_socket(cwd: &Path) -> Result<PathBuf> {
    if let Some(socket) = socket_for_worktree(cwd) {
        return Ok(socket);
    }
    // Linked git worktrees may not be Treadle task worktrees.
    if let Ok(output) = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(cwd)
        .output()
    {
        if output.status.success() {
            let common = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
            if let Some(socket) = common.parent().and_then(marker_socket) {
                return Ok(socket);
            }
        }
    }
    anyhow::bail!(
        "no daemon socket for this project; start `treadle serve`, set TREADLE_SOCKET, or pass --socket <path>"
    )
}

pub fn socket_for_worktree(cwd: &Path) -> Option<PathBuf> {
    for parent in cwd.ancestors() {
        if let Some(socket) = marker_socket(parent) {
            return Some(socket);
        }
        if let Ok(marker) = crate::client::marker(&parent.join(".treadle")) {
            if let Some(socket) = marker_socket(&marker.repo) {
                return Some(socket);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_environment_uses_the_marker_socket_even_outside_the_repository() {
        let dir =
            std::env::temp_dir().join(format!("tr-discovery-{}", crate::sessions::uuid().unwrap()));
        let repo = dir.join("repo");
        let worker = dir.join("worker");
        for path in [&repo, &worker] {
            std::fs::create_dir_all(path.join(".treadle")).unwrap();
        }
        std::fs::write(
            repo.join(".treadle/daemon.json"),
            br#"{"socket":"/tmp/future-machine.sock"}"#,
        )
        .unwrap();
        std::fs::write(
            worker.join(".treadle/task.json"),
            serde_json::to_vec(&serde_json::json!({"task_id":"t1", "repo":repo})).unwrap(),
        )
        .unwrap();
        let env = crate::agents::env(
            "t1",
            &worker,
            Path::new("/bin/treadle"),
            &Default::default(),
            &Default::default(),
        );
        assert!(
            env.iter()
                .any(|(key, value)| key == "TREADLE_SOCKET" && value == "/tmp/future-machine.sock")
        );
        assert!(
            env.iter()
                .any(|(key, value)| key == "TREADLE_TASK" && value == "t1")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn private_socket_cleans_stale_files_and_preserves_live_listeners() {
        let dir =
            std::env::temp_dir().join(format!("tr-socket-{}", crate::sessions::uuid().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = path_in(&dir, &dir).unwrap();
        let (owner, listener) = Socket::bind(path.clone()).unwrap();
        assert_eq!(
            std::fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(Socket::bind(path.clone()).is_err());
        drop(listener);
        drop(owner);
        let stale = std::os::unix::net::UnixListener::bind(&path).unwrap();
        drop(stale);
        let (replacement, listener) = Socket::bind(path.clone()).unwrap();
        drop(listener);
        drop(replacement);
        assert!(!path.exists());
        let fallback = path_in(&dir.join("x".repeat(200)), &dir).unwrap();
        assert!(fallback.as_os_str().as_bytes().len() < 104);
        assert_eq!(fallback.file_name(), path.file_name());
        assert_eq!(
            fallback.parent().unwrap(),
            PathBuf::from(format!(
                "/tmp/treadle-{}-{:x}",
                unsafe { libc::geteuid() },
                path_hash(&dir.join("x".repeat(200)))
            ))
        );
        let (fallback_owner, listener) = Socket::bind(fallback.clone()).unwrap();
        assert_eq!(
            std::fs::metadata(fallback.parent().unwrap())
                .unwrap()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(std::fs::metadata(&fallback).unwrap().mode() & 0o777, 0o600);
        drop(listener);
        drop(fallback_owner);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

pub fn path_hash(path: &Path) -> u64 {
    path.as_os_str()
        .as_bytes()
        .iter()
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        })
}

pub fn project_id(repo: &Path) -> String {
    format!("{:016x}", path_hash(repo))
}

pub fn project_repo(cwd: &Path) -> Result<PathBuf> {
    for parent in cwd.ancestors() {
        if let Ok(marker) = crate::client::marker(&parent.join(".treadle")) {
            return Ok(marker.repo.canonicalize()?);
        }
        if parent.join(".treadle/daemon.json").is_file() {
            return Ok(parent.canonicalize()?);
        }
    }
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(cwd)
        .output()?;
    ensure!(
        output.status.success(),
        "cannot determine the project from cwd"
    );
    let common = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    Ok(common
        .parent()
        .context("git common directory has no parent")?
        .canonicalize()?)
}
