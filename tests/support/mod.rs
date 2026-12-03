use std::{
    io,
    ops::Deref,
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

#[allow(dead_code)]
#[path = "../../src/test_wait.rs"]
mod test_wait;

type EmbeddedCleanup = fn(&std::path::Path) -> io::Result<Vec<PathBuf>>;
static EMBEDDED_CLEANUP: std::sync::OnceLock<EmbeddedCleanup> = std::sync::OnceLock::new();

pub fn register_embedded_cleanup(cleanup: EmbeddedCleanup) {
    let _ = EMBEDDED_CLEANUP.set(cleanup);
}

fn ownership_registry() -> io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let path = PathBuf::from(format!("/tmp/treadle-fixture-ownership-{}", unsafe {
        libc::geteuid()
    }));
    match std::fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid fixture ownership registry",
        ));
    }
    Ok(path)
}

fn root_name(root: &std::path::Path) -> io::Result<PathBuf> {
    let absolute = if root.is_absolute() {
        root.to_owned()
    } else {
        std::env::current_dir()?.join(root)
    };
    let mut base = absolute.as_path();
    let mut missing = Vec::new();
    loop {
        if let Ok(mut path) = base.canonicalize() {
            for name in missing.iter().rev() {
                path.push(name);
            }
            return Ok(path);
        }
        missing.push(
            base.file_name()
                .ok_or_else(|| io::Error::other("fixture root has no parent"))?
                .to_owned(),
        );
        base = base
            .parent()
            .ok_or_else(|| io::Error::other("fixture root has no parent"))?;
    }
}

fn ownership_file(root: &std::path::Path) -> io::Result<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hash);
    Ok(ownership_registry()?.join(format!("{:016x}.json", hash.finish())))
}

fn record_created_root(root: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let root = root.canonicalize()?;
    let metadata = std::fs::symlink_metadata(&root)?;
    let record = serde_json::json!({"schema":1,"root":root,"device":metadata.dev(),"inode":metadata.ino(),
        "owner_pid":std::process::id(),"owner_start":process_start(std::process::id()),
        "build_id":option_env!("TREADLE_BUILD_ID")});
    let destination = ownership_file(&root)?;
    if destination.exists() {
        let old: serde_json::Value = serde_json::from_slice(&std::fs::read(&destination)?)?;
        if old["root"] != record["root"] {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "fixture ownership key collision",
            ));
        }
    }
    let temporary = destination.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec(&record)?)?;
    file.sync_all()?;
    std::fs::rename(temporary, destination)?;
    record_provenance(&record)?;
    Ok(())
}

fn record_provenance(record: &serde_json::Value) -> io::Result<()> {
    use std::os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        io::AsRawFd,
    };
    let Some(build) = record["build_id"].as_str() else {
        return Ok(());
    };
    // This survives teardown for leak attribution; it never grants deletion ownership.
    let directory = ownership_registry()?.join("provenance");
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        result => result?,
    }
    let name: String = build
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join(format!("{name}.jsonl")))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    use std::io::Write;
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

pub fn create_fixture_dir(root: impl AsRef<std::path::Path>) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let root = root.as_ref();
    std::fs::DirBuilder::new().mode(0o700).create(root)?;
    record_created_root(root)
}

pub fn create_fixture_dirs(root: impl AsRef<std::path::Path>) -> io::Result<()> {
    let root = root.as_ref();
    if root.is_dir() {
        return Ok(());
    }
    if let Some(parent) = root.parent() {
        if !parent.as_os_str().is_empty() {
            create_fixture_dirs(parent)?;
        }
    }
    match create_fixture_dir(root) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && root.is_dir() => Ok(()),
        result => result,
    }
}

pub fn require_owned_root(root: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if std::fs::symlink_metadata(root)?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fixture root is a link",
        ));
    }
    let root = root_name(root)?;
    let record_path = ownership_file(&root)?;
    let record_metadata = std::fs::symlink_metadata(&record_path).map_err(|_| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing uncreated fixture root {}", root.display()),
        )
    })?;
    if !record_metadata.is_file()
        || record_metadata.file_type().is_symlink()
        || record_metadata.uid() != unsafe { libc::geteuid() }
        || record_metadata.permissions().mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid fixture ownership record",
        ));
    }
    let record: serde_json::Value = serde_json::from_slice(&std::fs::read(record_path)?)?;
    let metadata = std::fs::symlink_metadata(&root)?;
    if record["schema"] != 1
        || record["root"] != serde_json::to_value(&root)?
        || record["device"].as_u64() != Some(metadata.dev())
        || record["inode"].as_u64() != Some(metadata.ino())
        || metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || root.ends_with("target/pty-host-upgrade")
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fixture root identity changed or is protected",
        ));
    }
    Ok(())
}

fn forget_roots(root: &std::path::Path) -> io::Result<()> {
    let root = root_name(root)?;
    for entry in std::fs::read_dir(ownership_registry()?)? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let record: serde_json::Value = serde_json::from_slice(&bytes)?;
            if record["root"]
                .as_str()
                .is_some_and(|path| std::path::Path::new(path).starts_with(&root))
            {
                match std::fs::remove_file(path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    result => result?,
                }
            }
        }
    }
    Ok(())
}

pub struct Listener {
    listener: UnixListener,
    path: PathBuf,
}
impl Listener {
    pub fn bind() -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = PathBuf::from(format!(
            "/tmp/tr-test-{}-{}.sock",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let listener = UnixListener::bind(&path)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self { listener, path })
    }
    pub fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}
impl Deref for Listener {
    type Target = UnixListener;
    fn deref(&self) -> &UnixListener {
        &self.listener
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Stops standalone hosts before their disposable home and manifests disappear.
pub fn stop_hosts(root: &std::path::Path) -> bool {
    if require_owned_root(root).is_err() {
        return false;
    }
    fn manifests(root: &std::path::Path, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                manifests(&entry.path(), found);
            } else if entry.file_name() == "host.json" {
                found.push(entry.path());
            }
        }
    }
    let mut paths = Vec::new();
    manifests(root, &mut paths);
    let mut hosts = Vec::new();
    for path in paths {
        let Some(value) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        else {
            continue;
        };
        let Some(pid) = value["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            continue;
        };
        let Some(start) = value["process_start"].as_str() else {
            continue;
        };
        if pid > 1
            && pid != std::process::id()
            && path.parent().and_then(|p| p.canonicalize().ok())
                == value["directory"].as_str().map(PathBuf::from)
            && process_start(pid).as_deref() == Some(start)
        {
            hosts.push((pid, start.to_owned()));
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
        }
    }
    let deadline = test_wait::deadline();
    while hosts
        .iter()
        .any(|(pid, start)| process_start(*pid).as_ref() == Some(start))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for (pid, start) in &hosts {
        if process_start(*pid).as_ref() == Some(start) {
            unsafe {
                libc::kill(*pid as i32, libc::SIGKILL);
            }
        }
    }
    let deadline = test_wait::deadline();
    while hosts
        .iter()
        .any(|(pid, start)| process_start(*pid).as_ref() == Some(start))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    !hosts
        .iter()
        .any(|(pid, start)| process_start(*pid).as_ref() == Some(start))
}

/// The caller owns this disposable tree. Never follows links out of it.
#[track_caller]
pub fn cleanup_fixture(root: &std::path::Path) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    let caller = std::panic::Location::caller();
    require_owned_root(root).map_err(|error| {
        eprintln!(
            "refused fixture cleanup {} at {}:{}: {error}",
            root.display(),
            caller.file(),
            caller.line()
        );
        error
    })?;
    if let Some(cleanup) = EMBEDDED_CLEANUP.get() {
        for host_root in cleanup(root)? {
            cleanup_files(&host_root)?;
        }
    }
    cleanup_files(root)
}

fn cleanup_files(root: &std::path::Path) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    require_owned_root(root)?;
    fn writable_copies(root: &std::path::Path, in_bin: bool) -> io::Result<()> {
        let metadata = match std::fs::symlink_metadata(root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if metadata.file_type().is_symlink() {
            return Ok(());
        }
        let in_bin = in_bin
            || (root.file_name().is_some_and(|name| name == "bin")
                && root
                    .parent()
                    .and_then(std::path::Path::file_name)
                    .is_some_and(|name| name == "pty-hosts"));
        if in_bin {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = metadata.permissions();
            permissions
                .set_mode(permissions.mode() | if metadata.is_dir() { 0o700 } else { 0o600 });
            std::fs::set_permissions(root, permissions)?;
        }
        if metadata.is_dir() {
            for entry in std::fs::read_dir(root)? {
                writable_copies(&entry?.path(), in_bin)?;
            }
        }
        Ok(())
    }
    if !stop_hosts(root) {
        return Err(io::Error::other(
            "fixture host did not exit; retaining its home",
        ));
    }
    writable_copies(root, false)?;
    match std::fs::remove_dir_all(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(()) => forget_roots(root),
        Err(error) => Err(error),
    }
}

pub struct FixtureRoot(PathBuf);

impl FixtureRoot {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        create_fixture_dirs(&root)?;
        require_owned_root(&root)?;
        Ok(Self(root))
    }
}

impl Drop for FixtureRoot {
    fn drop(&mut self) {
        if let Err(error) = cleanup_fixture(&self.0) {
            assert!(
                std::thread::panicking(),
                "fixture cleanup {}: {error}",
                self.0.display()
            );
            eprintln!("fixture cleanup {}: {error}", self.0.display());
        }
    }
}

fn process_start(pid: u32) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>();
        if unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size as i32,
            )
        } != size as i32
        {
            return None;
        }
        let info = unsafe { info.assume_init() };
        if info.pbi_status == libc::SZOMB {
            return None;
        }
        Some(format!(
            "{}.{:06}",
            info.pbi_start_tvsec, info.pbi_start_tvusec
        ))
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields: Vec<_> = text.rsplit_once(") ")?.1.split_whitespace().collect();
        if fields.first() == Some(&"Z") {
            return None;
        }
        Some(fields.get(19)?.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}
