use super::{engine, runtime, wire::*};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u16,
    pub identity: HostIdentity,
    pub directory: PathBuf,
    pub socket: PathBuf,
    pub pid: u32,
    pub process_start: Option<String>,
    pub started_at: u64,
    pub build_id: String,
    pub compatibility: Compatibility,
    #[serde(default)]
    pub executable: Option<super::executable::Artifact>,
}

pub fn confirmed_dead(manifest: &Manifest) -> bool {
    match (manifest.process_start.as_ref(), process_start(manifest.pid)) {
        (Some(expected), Some(actual)) => *expected != actual,
        _ => {
            (unsafe { libc::kill(manifest.pid as i32, 0) }) != 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }
}

pub fn read_info(manifest: &Manifest, terminal: &Id) -> Result<runtime::Info> {
    let path = manifest
        .directory
        .join(format!("{}.json", terminal.as_str()));
    owned_private(&path, false)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(
        file.metadata()?.len() <= MAX_FRAME_BYTES as u64,
        "host record too large"
    );
    let info: runtime::Info = serde_json::from_reader(file)?;
    ensure!(
        info.schema == 1 && info.target.terminal == *terminal,
        "host record identity mismatch"
    );
    Ok(info)
}

/// The socket node and authority stay in the host directory. A private directory
/// alias only shortens the address passed to kernels with a small sun_path.
pub fn socket_address(directory: &Path) -> Result<PathBuf> {
    let socket = directory.join("host.sock");
    if socket.as_os_str().as_encoded_bytes().len() < 100 {
        return Ok(socket);
    }
    owned_private(directory, true)?;
    let root = PathBuf::from(format!("/tmp/treadle-pty-hosts-{}", unsafe {
        libc::geteuid()
    }));
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    owned_private(&root, true)?;
    use sha2::{Digest, Sha256};
    let name = format!(
        "{:x}",
        Sha256::digest(directory.as_os_str().as_encoded_bytes())
    );
    let alias = root.join(&name[..32]);
    match std::os::unix::fs::symlink(directory, &alias) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    ensure!(
        std::fs::symlink_metadata(&alias)?.uid() == unsafe { libc::geteuid() }
            && std::fs::read_link(&alias)? == directory,
        "host socket alias changed"
    );
    Ok(alias.join("host.sock"))
}

pub fn process_start(pid: u32) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>();
        let count = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size as i32,
            )
        };
        if count != size as i32 {
            return None;
        }
        let info = unsafe { info.assume_init() };
        Some(format!(
            "{}.{:06}",
            info.pbi_start_tvsec, info.pbi_start_tvusec
        ))
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields = stat.rsplit_once(") ")?.1;
        Some(fields.split_whitespace().nth(19)?.to_owned())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

pub fn credential() -> Result<Credential> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Credential::new(bytes.iter().map(|b| format!("{b:02x}")).collect()).map_err(anyhow::Error::msg)
}

fn owned_private(path: &Path, directory: bool) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0
            && !metadata.file_type().is_symlink()
            && if directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            },
        "host path is not owned and private"
    );
    Ok(())
}

pub fn read_credential(directory: &Path) -> Result<Credential> {
    owned_private(directory, true)?;
    let path = directory.join("credential");
    owned_private(&path, false)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(file.metadata()?.len() == 64, "invalid host credential file");
    let mut value = String::new();
    file.take(65).read_to_string(&mut value)?;
    Credential::new(value).map_err(anyhow::Error::msg)
}

pub fn read_manifest(directory: &Path) -> Result<Manifest> {
    owned_private(directory, true)?;
    let path = directory.join("host.json");
    owned_private(&path, false)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(
        file.metadata()?.len() <= MAX_FRAME_BYTES as u64,
        "host manifest too large"
    );
    let manifest: Manifest = serde_json::from_reader(file)?;
    ensure!(
        manifest.schema == 1
            && manifest.directory == directory.canonicalize()?
            && manifest.socket == manifest.directory.join("host.sock"),
        "invalid host manifest identity"
    );
    manifest
        .compatibility
        .validate()
        .map_err(anyhow::Error::msg)?;
    Ok(manifest)
}

pub fn discover(root: &Path) -> Result<Vec<Manifest>> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_name() == "bin" {
            continue;
        }
        let manifest = read_manifest(&entry.path())?;
        ensure!(
            entry.file_name().to_str() == Some(manifest.identity.host.as_str()),
            "host directory identity mismatch"
        );
        result.push(manifest);
    }
    result.sort_by(|a, b| a.identity.host.cmp(&b.identity.host));
    Ok(result)
}

pub fn launch(executable: &Path, root: &Path, identity: &HostIdentity) -> Result<Child> {
    let root = runtime::private_directory(root)?;
    ensure!(
        identity.host.as_str() != "bin",
        "reserved host incarnation name"
    );
    let lease = super::executable::publish(executable, &root, crate::build_id::BUILD_ID)?;
    let directory = root.join(identity.host.as_str());
    ensure!(
        !directory.exists(),
        "host incarnation already exists; create a fresh host ID"
    );
    let directory = runtime::private_directory(&directory)?;
    super::fixture_cleanup::record(&directory, &root)?;
    let mut reference = super::executable::Reference {
        artifact: lease.artifact.clone(),
        pid: None,
        process_start: None,
    };
    super::executable::write_reference(&directory, &reference)?;
    let credential = credential()?;
    runtime::private_write(&directory, "credential", |file| {
        file.write_all(credential.expose().as_bytes())?;
        Ok(())
    })?;
    let log = OpenOptions::new()
        .create_new(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory.join("host.log"))?;
    let mut command = Command::new(&lease.artifact.path);
    command
        .args(["--directory"])
        .arg(&directory)
        .args([
            "--machine",
            identity.machine.as_str(),
            "--host",
            identity.host.as_str(),
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().context("launch private PTY host")?;
    reference.pid = Some(child.id());
    reference.process_start = process_start(child.id());
    if let Err(error) = super::executable::write_reference(&directory, &reference) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    drop(lease);
    Ok(child)
}

pub fn manifest(identity: HostIdentity, directory: PathBuf) -> Result<Manifest> {
    Ok(Manifest {
        schema: 1,
        identity,
        socket: directory.join("host.sock"),
        directory,
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        started_at: engine::now_ms(),
        build_id: crate::build_id::BUILD_ID.into(),
        compatibility: Compatibility::v1(),
        executable: super::executable::current()?,
    })
}
