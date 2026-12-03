use super::*;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd};

const LIMIT: usize = 10 * 1024 * 1024;
type UploadResult<T> = std::result::Result<T, &'static str>;

fn target(app: &App, id: &str) -> Option<Arc<Terminal>> {
    app.term(id).or_else(|| {
        app.shells
            .lock()
            .unwrap()
            .live
            .get(id)
            .map(|s| s.term.clone())
    })
}

fn exists(app: &App, id: &str) -> bool {
    target(app, id).is_some()
        || app
            .run(id)
            .is_ok_and(|r| r.hibernated && r.session.is_some())
}

fn checked(
    server: &Machine,
    device: &Device,
    app: &App,
    project: &str,
    id: &str,
    c: &Control,
) -> UploadResult<()> {
    if !permitted(server, app, &device.device_id, project, id, c) {
        return Err("control_required");
    }
    if target(app, id).is_some_and(|t| t.exit_code().is_some()) || !exists(app, id) {
        return Err("terminal_gone");
    }
    Ok(())
}

fn workspace(app: &App, id: &str) -> UploadResult<PathBuf> {
    let owner = app
        .shells
        .lock()
        .unwrap()
        .live
        .get(id)
        .map(|s| s.shell.task.clone());
    let id = owner.as_deref().unwrap_or(id);
    if id == ROOT {
        return Ok(app.repo.clone());
    }
    let task = app.task(id).map_err(|_| "not_found")?;
    match task.workspace.as_deref() {
        Some(ROOT) => Ok(app.repo.clone()),
        Some(owner) => app
            .task(owner)
            .map_err(|_| "not_found")?
            .worktree
            .ok_or("terminal_gone"),
        None => task.worktree.ok_or("terminal_gone"),
    }
}

pub(super) async fn handle(
    server: &Machine,
    device: &Device,
    app: &Shared,
    project: &str,
    id: &str,
    request: Request,
) -> std::result::Result<Response, Response> {
    let known = exists(app, id);
    let result = upload(server, device, app, project, id, request).await;
    server.remote.audit(
        &device.device_id,
        Some(project),
        known.then_some(id),
        None,
        "terminal_attachment",
        result.as_ref().err().copied().unwrap_or("accepted"),
    );
    result
        .map(|path| response(json!({"path":path})))
        .map_err(|code| {
            let status = match code {
                "invalid_request" => 400,
                "not_found" => 404,
                "control_required" => 409,
                "terminal_gone" => 410,
                "attachment_too_large" => 413,
                "unsupported_media_type" => 415,
                _ => 500,
            };
            error(status, code)
        })
}

async fn upload(
    server: &Machine,
    device: &Device,
    app: &Shared,
    project: &str,
    id: &str,
    request: Request,
) -> UploadResult<PathBuf> {
    if request.uri().query().is_some() || request.method() != Method::POST {
        return Err("invalid_request");
    }
    if !exists(app, id) {
        return Err("not_found");
    }
    let c = control(app, id);
    checked(server, device, app, project, id, &c)?;
    let generation = *server.remote.generation.borrow();
    let mut types = request.headers().get_all(header::CONTENT_TYPE).iter();
    let (extension, magic): (&str, &[u8]) = match types.next().and_then(|v| v.to_str().ok()) {
        Some("image/png") => ("png", b"\x89PNG\r\n\x1a\n"),
        Some("image/jpeg") => ("jpg", b"\xff\xd8\xff"),
        _ => return Err("unsupported_media_type"),
    };
    if types.next().is_some() {
        return Err("unsupported_media_type");
    }
    let mut stream = request.into_body().into_data_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "invalid_request")?;
        if chunk.len() > LIMIT - bytes.len() {
            return Err("attachment_too_large");
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.is_empty() {
        return Err("invalid_request");
    }
    if !bytes.starts_with(magic) {
        return Err("unsupported_media_type");
    }
    let directory = workspace(app, id)?;
    let server = server.clone();
    let device = device.clone();
    let app = app.clone();
    let project = project.to_owned();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        save(&directory, extension, &bytes, || {
            if *server.remote.generation.borrow() != generation {
                return Err("control_required");
            }
            checked(&server, &device, &app, &project, &id, &c)
        })
    })
    .await
    .map_err(|_| "internal_error")?
}

fn child(parent: &File, name: &CStr) -> std::io::Result<File> {
    // Anchor every operation to directory descriptors so symlinks cannot redirect an upload.
    let created = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
    if created != 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists {
        return Err(std::io::Error::last_os_error());
    }
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

struct Pending<'a> {
    directory: &'a File,
    name: CString,
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        unsafe {
            libc::unlinkat(self.directory.as_raw_fd(), self.name.as_ptr(), 0);
        }
    }
}

fn stamp(at: u64) -> String {
    let seconds = (at / 1000) as libc::time_t;
    let mut utc: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::gmtime_r(&seconds, &mut utc);
    }
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        utc.tm_year + 1900,
        utc.tm_mon + 1,
        utc.tm_mday,
        utc.tm_hour,
        utc.tm_min,
        utc.tm_sec
    )
}

fn rename_new(directory: &File, from: &CStr, to: &CStr) -> std::io::Result<()> {
    let fd = directory.as_raw_fd();
    #[cfg(target_os = "macos")]
    let result =
        unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result =
        unsafe { libc::renameat2(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE) };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let result = unsafe { libc::linkat(fd, from.as_ptr(), fd, to.as_ptr(), 0) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn save(
    directory: &Path,
    extension: &str,
    bytes: &[u8],
    allowed: impl Fn() -> UploadResult<()>,
) -> UploadResult<PathBuf> {
    allowed()?;
    let root = File::open(directory).map_err(|_| "internal_error")?;
    let dot = child(&root, c".treadle").map_err(|_| "internal_error")?;
    let folder = child(&dot, c"attachments").map_err(|_| "internal_error")?;
    let name = CString::new(format!(".upload-{}.tmp", uuid())).unwrap();
    let fd = unsafe {
        libc::openat(
            folder.as_raw_fd(),
            name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err("internal_error");
    }
    let pending = Pending {
        directory: &folder,
        name,
    };
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "internal_error")?;
    drop(file);
    let prefix = stamp(now_ms());
    for _ in 0..16 {
        let name = format!("{prefix}-{}.{extension}", &uuid()[..8]);
        let final_name = CString::new(name.as_str()).unwrap();
        allowed()?;
        match rename_new(&folder, &pending.name, &final_name) {
            Ok(()) => return Ok(directory.join(".treadle/attachments").join(name)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("internal_error"),
        }
    }
    Err("internal_error")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::TestDir;

    #[test]
    fn names_use_utc_and_exclusive_rename_preserves_existing_files() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_792_886_400_000), "20261025-000000");
        let dir = TestDir::new();
        std::fs::write(dir.0.join("pending"), b"new").unwrap();
        std::fs::write(dir.0.join("existing"), b"old").unwrap();
        let directory = File::open(&dir.0).unwrap();
        assert_eq!(
            rename_new(&directory, c"pending", c"existing")
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(dir.0.join("existing")).unwrap(), b"old");
        rename_new(&directory, c"pending", c"fresh").unwrap();
        assert_eq!(std::fs::read(dir.0.join("fresh")).unwrap(), b"new");
        assert!(!dir.0.join("pending").exists());
    }

    #[test]
    fn refused_publication_removes_the_temporary_file_and_symlinks_cannot_escape() {
        let dir = TestDir::new();
        let calls = std::cell::Cell::new(0);
        assert_eq!(
            save(&dir.0, "png", b"photo", || {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    Ok(())
                } else {
                    Err("control_required")
                }
            }),
            Err("control_required")
        );
        assert_eq!(
            std::fs::read_dir(dir.0.join(".treadle/attachments"))
                .unwrap()
                .count(),
            0
        );
        std::fs::remove_dir(dir.0.join(".treadle/attachments")).unwrap();
        let outside = TestDir::new();
        std::os::unix::fs::symlink(&outside.0, dir.0.join(".treadle/attachments")).unwrap();
        assert_eq!(
            save(&dir.0, "png", b"photo", || Ok(())),
            Err("internal_error")
        );
        assert_eq!(std::fs::read_dir(&outside.0).unwrap().count(), 0);
    }
}
