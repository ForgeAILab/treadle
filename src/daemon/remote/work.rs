use super::*;
use std::process::{Command, Stdio};
fn command(path: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(path)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stderr(Stdio::null());
    c
}
pub(super) fn revision(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStringExt;
    let mut hash = Sha256::new();
    let mut diff = command(path)
        .args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "HEAD",
            "--",
            ".",
            ":(exclude,glob)**/.treadle/**",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut out = diff.stdout.take()?;
    let mut buffer = [0; 16384];
    loop {
        let n = out.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    if !diff.wait().ok()?.success() {
        return None;
    }
    let others = command(path)
        .args([
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
            ":(exclude,glob)**/.treadle/**",
        ])
        .output()
        .ok()?;
    if !others.status.success() {
        return None;
    }
    hash.update(&others.stdout);
    for name in others.stdout.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let relative = PathBuf::from(std::ffi::OsString::from_vec(name.to_vec()));
        if relative.is_absolute()
            || relative
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return None;
        }
        let file = path.join(relative);
        let meta = std::fs::symlink_metadata(&file).ok()?;
        if meta.file_type().is_symlink() {
            hash.update(
                std::fs::read_link(file)
                    .ok()?
                    .as_os_str()
                    .as_encoded_bytes(),
            );
        } else if meta.is_file() {
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(file)
                .ok()?;
            loop {
                let n = file.read(&mut buffer).ok()?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
        }
    }
    Some(format!("{:x}", hash.finalize()))
}
