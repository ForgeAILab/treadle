use super::{discovery, runtime};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NAME: &str = "treadle-pty-host";
const RECEIPT: &str = "executable.json";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Signature {
    pub identifier: String,
    pub team: Option<String>,
    pub cdhash: String,
    pub adhoc: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub schema: u16,
    pub build_id: String,
    pub sha256: String,
    pub signature: Option<Signature>,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reference {
    pub artifact: Artifact,
    pub pid: Option<u32>,
    pub process_start: Option<String>,
}

pub struct Lease {
    pub artifact: Artifact,
    _lock: File,
}

fn build_id(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 160
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_'))
            && value != "."
            && value != "..",
        "invalid host build identity"
    );
    Ok(())
}

fn signature(path: &Path) -> Result<Option<Signature>> {
    #[cfg(target_os = "macos")]
    {
        let valid = Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .context("verify host executable signature")?;
        ensure!(
            valid.status.success(),
            "host executable signature verification failed"
        );
        let display = Command::new("/usr/bin/codesign")
            .args(["--display", "--verbose=4"])
            .arg(path)
            .stdin(Stdio::null())
            .output()?;
        ensure!(
            display.status.success(),
            "host executable signing identity unavailable"
        );
        let text = String::from_utf8(display.stderr)?;
        let field = |prefix: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(prefix))
                .map(str::to_owned)
        };
        Ok(Some(Signature {
            identifier: field("Identifier=").context("missing host signing identifier")?,
            team: field("TeamIdentifier=").filter(|team| team != "not set"),
            cdhash: field("CDHash=").context("missing host code-directory hash")?,
            adhoc: field("Signature=").as_deref() == Some("adhoc"),
        }))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Ok(None)
    }
}

fn host_signature(path: &Path) -> Result<Option<Signature>> {
    let signing = signature(path)?;
    if let Some(signing) = &signing {
        let rust_id = signing
            .identifier
            .strip_prefix("treadle_pty_host-")
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_hexdigit())
            });
        ensure!(
            signing.identifier == "dev.treadle.pty-host" || signing.identifier == NAME || rust_id,
            "unexpected host executable signing identifier"
        );
    }
    Ok(signing)
}

fn launcher_team(signing: &Option<Signature>) -> Result<()> {
    if let (Some(host), Some(caller)) = (signing, signature(&std::env::current_exe()?)?) {
        ensure!(
            host.team == caller.team,
            "host executable signing team differs from its launcher"
        );
    }
    Ok(())
}

fn regular_owned(path: &Path, immutable: bool) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    protected_metadata(&meta, immutable)
}

fn protected_metadata(meta: &std::fs::Metadata, immutable: bool) -> Result<()> {
    ensure!(
        meta.is_file()
            && !meta.file_type().is_symlink()
            && (meta.uid() == unsafe { libc::geteuid() } || meta.uid() == 0)
            && meta.permissions().mode() & if immutable { 0o222 } else { 0o022 } == 0,
        "host executable file is not owned and protected"
    );
    Ok(())
}

fn digest(file: &mut File) -> Result<String> {
    let _profile = super::profile::scope!("executable_digest", None);
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn version(path: &Path, expected: &str) -> Result<()> {
    let output = Command::new(path)
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .context("read verified host build identity")?;
    ensure!(
        output.status.success()
            && output.stdout.len() < 4096
            && std::str::from_utf8(&output.stdout)?.trim() == format!("{NAME} {expected}"),
        "host executable build identity mismatch"
    );
    Ok(())
}

fn lock(root: &Path) -> Result<(PathBuf, File)> {
    let root = runtime::private_directory(root)?;
    let bin = runtime::private_directory(&root.join("bin"))?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(bin.join(".lock"))?;
    ensure!(
        lock.metadata()?.uid() == unsafe { libc::geteuid() },
        "host executable cache owner mismatch"
    );
    ensure!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } == 0,
        "lock host executable cache"
    );
    Ok((bin, lock))
}

pub fn verify(artifact: &Artifact, root: &Path) -> Result<()> {
    let _profile = super::profile::scope!("executable_verify", artifact.path.to_str());
    build_id(&artifact.build_id)?;
    let expected = root
        .canonicalize()?
        .join("bin")
        .join(&artifact.build_id)
        .join(NAME);
    let bin = std::fs::symlink_metadata(root.canonicalize()?.join("bin"))?;
    ensure!(
        bin.is_dir()
            && !bin.file_type().is_symlink()
            && bin.uid() == unsafe { libc::geteuid() }
            && bin.permissions().mode() & 0o077 == 0,
        "host executable cache is not private"
    );
    let recorded = read_artifact(expected.parent().unwrap())?;
    ensure!(recorded == *artifact, "host executable manifest changed");
    ensure!(
        artifact.schema == 1 && artifact.path == expected,
        "host executable cache identity mismatch"
    );
    regular_owned(&artifact.path, true)?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&artifact.path)?;
    ensure!(
        digest(&mut file)? == artifact.sha256,
        "host executable digest mismatch"
    );
    ensure!(
        host_signature(&artifact.path)? == artifact.signature,
        "host executable signing identity changed"
    );
    version(&artifact.path, &artifact.build_id)
}

pub fn publish(source: &Path, root: &Path, expected_build: &str) -> Result<Lease> {
    build_id(expected_build)?;
    regular_owned(source, false)?;
    let (bin, lock) = lock(root)?;
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(source)?;
    protected_metadata(&input.metadata()?, false)?;
    let source_hash = digest(&mut input)?;
    let final_directory = bin.join(expected_build);
    if final_directory.exists() {
        let artifact = read_artifact(&final_directory)?;
        ensure!(
            artifact.build_id == expected_build,
            "host cache build identity mismatch"
        );
        ensure!(
            artifact.sha256 == source_hash,
            "same host build identity has different executable bytes; refusing replacement"
        );
        verify(&artifact, bin.parent().unwrap())?;
        launcher_team(&artifact.signature)?;
        return Ok(Lease {
            artifact,
            _lock: lock,
        });
    }
    let temporary = bin.join(format!(".publish-{}", runtime::new_id()?.as_str()));
    std::fs::create_dir(&temporary)?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o700))?;
    let result = (|| {
        use std::io::{Seek, SeekFrom};
        input.seek(SeekFrom::Start(0))?;
        let path = temporary.join(NAME);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o500)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&path)?;
        std::io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o500))?;
        let copied_signature = host_signature(&path)?;
        launcher_team(&copied_signature)?;
        version(&path, expected_build)?;
        let mut copied = File::open(&path)?;
        ensure!(
            digest(&mut copied)? == source_hash,
            "host executable changed while copying"
        );
        let artifact = Artifact {
            schema: 1,
            build_id: expected_build.into(),
            sha256: source_hash,
            signature: copied_signature,
            path: final_directory.join(NAME),
        };
        let mut record = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(temporary.join("artifact.json"))?;
        serde_json::to_writer(&mut record, &artifact)?;
        record.sync_all()?;
        File::open(&temporary)?.sync_all()?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o500))?;
        std::fs::rename(&temporary, &final_directory)?;
        File::open(&bin)?.sync_all()?;
        Ok(artifact)
    })();
    if result.is_err() {
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&temporary);
    }
    Ok(Lease {
        artifact: result?,
        _lock: lock,
    })
}

fn read_artifact(directory: &Path) -> Result<Artifact> {
    let meta = std::fs::symlink_metadata(directory)?;
    ensure!(
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.permissions().mode() & 0o277 == 0,
        "invalid host executable directory"
    );
    let path = directory.join("artifact.json");
    regular_owned(&path, true)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(
        file.metadata()?.len() <= 64 * 1024,
        "host artifact record too large"
    );
    Ok(serde_json::from_reader(file)?)
}

pub fn write_reference(directory: &Path, reference: &Reference) -> Result<()> {
    runtime::private_write(directory, RECEIPT, |file| {
        serde_json::to_writer(file, reference)?;
        Ok(())
    })?;
    Ok(())
}

pub fn current() -> Result<Option<Artifact>> {
    let path = std::env::current_exe()?;
    let directory = path.parent().context("host executable has no directory")?;
    if !directory.join("artifact.json").exists() {
        return Ok(None);
    }
    let artifact = read_artifact(directory)?;
    ensure!(
        artifact.path == path,
        "running host artifact identity mismatch"
    );
    let root = directory
        .parent()
        .and_then(Path::parent)
        .context("invalid host cache layout")?;
    verify(&artifact, root)?;
    Ok(Some(artifact))
}

fn confirmed_dead(pid: u32, start: Option<&str>) -> bool {
    if pid <= 1 || pid > i32::MAX as u32 {
        return false;
    }
    match discovery::process_start(pid) {
        Some(current) => start.is_some_and(|old| old != current),
        None => {
            (unsafe { libc::kill(pid as i32, 0) }) != 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        }
    }
}

fn protected(root: &Path, artifact: &Artifact) -> Result<bool> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_name() == "bin" {
            continue;
        }
        let directory = entry.path();
        let reference_path = directory.join(RECEIPT);
        let manifest = if directory.join("host.json").exists() {
            Some(discovery::read_manifest(&directory)?)
        } else {
            None
        };
        if reference_path.exists() {
            regular_owned(&reference_path, false)?;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(reference_path)?;
            ensure!(
                file.metadata()?.len() <= 64 * 1024,
                "host launch reference too large"
            );
            let reference: Reference = serde_json::from_reader(file)?;
            if reference.artifact.build_id != artifact.build_id {
                continue;
            }
            if !reference
                .pid
                .is_some_and(|pid| confirmed_dead(pid, reference.process_start.as_deref()))
            {
                return Ok(true);
            }
        } else if !manifest
            .as_ref()
            .is_some_and(|host| host.build_id == artifact.build_id)
        {
            continue;
        }
        let Some(manifest) = manifest else {
            return Ok(true);
        };
        if !confirmed_dead(manifest.pid, manifest.process_start.as_deref()) {
            return Ok(true);
        }
        let retired = directory.join("retired");
        if !retired.exists() {
            return Ok(true);
        }
        regular_owned(&retired, false)?;
        let mut value = String::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(retired)?
            .take(4)
            .read_to_string(&mut value)?;
        if value != "1\n" || !runtime::Runtime::saved_records(&directory)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn cleanup(root: &Path, keep_build: &str) -> Result<Vec<String>> {
    build_id(keep_build)?;
    let (bin, _lock) = lock(root)?;
    let root = bin.parent().unwrap();
    let mut removed = Vec::new();
    for entry in std::fs::read_dir(&bin)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let artifact = read_artifact(&entry.path())?;
        ensure!(
            entry.file_name().to_str() == Some(artifact.build_id.as_str()),
            "host cache directory/build mismatch"
        );
        if artifact.build_id == keep_build || protected(root, &artifact)? {
            continue;
        }
        verify(&artifact, root)?;
        ensure!(
            std::fs::read_dir(entry.path())?.count() == 2,
            "unexpected files in host executable cache"
        );
        std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o700))?;
        std::fs::remove_file(entry.path().join(NAME))?;
        std::fs::remove_file(entry.path().join("artifact.json"))?;
        std::fs::remove_dir(entry.path())?;
        removed.push(artifact.build_id);
    }
    File::open(&bin)?.sync_all()?;
    Ok(removed)
}
