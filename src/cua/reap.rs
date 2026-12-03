//! Process groups left under a disposable fixture `HOME`, and fixture runs
//! whose app and server have exited. Uses only std, libc and serde_json, so
//! the app's fixture teardown includes this file too.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::fixture_cleanup as homes;
#[cfg(not(test))]
#[allow(dead_code)]
#[path = "../../tests/support/mod.rs"]
mod homes;

/// How long a stale fixture's groups get between SIGTERM and SIGKILL.
pub const SWEEP_GRACE: Duration = Duration::from_secs(3);

/// The temporary roots a fixture run may live under, canonical and distinct.
pub fn fixture_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for root in [PathBuf::from("/tmp"), std::env::temp_dir()] {
        if let Ok(root) = std::fs::canonicalize(root)
            && !roots.contains(&root)
        {
            roots.push(root);
        }
    }
    roots
}

/// Ends the stale fixture runs under `roots` and removes them; returns them.
pub fn sweep(roots: &[PathBuf]) -> Vec<PathBuf> {
    let stale = stale(roots);
    tear_down(&stale, SWEEP_GRACE);
    stale.into_iter().filter(|run| !run.exists()).collect()
}

/// Ends the process groups under each run's `home`, then removes the runs.
pub fn tear_down(runs: &[PathBuf], grace: Duration) {
    if runs.is_empty() {
        return;
    }
    let homes: Vec<_> = runs.iter().map(|run| run.join("home")).collect();
    terminate(&groups_under(&homes), grace);
    for run in runs {
        if let Err(error) = homes::cleanup_fixture(run)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("treadle: remove fixture {}: {error}", run.display());
        }
    }
}

/// Runs named `treadle-fixture-<app pid>-<ms>`, directly under a root or one
/// directory below it, that this user owns and whose app and recorded server
/// have both exited. A run holding this process's own `HOME` is never stale.
pub fn stale(roots: &[PathBuf]) -> Vec<PathBuf> {
    let own: Vec<PathBuf> = ["HOME", "TREADLE_HOME"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .flat_map(|path| [std::fs::canonicalize(&path).ok(), Some(path)])
        .flatten()
        .collect();
    let mut runs = Vec::new();
    for root in roots {
        for entry in directories(root) {
            if owners(&entry).is_some() {
                runs.push(entry);
            } else {
                runs.extend(
                    directories(&entry)
                        .into_iter()
                        .filter(|run| owners(run).is_some()),
                );
            }
        }
    }
    let uid = unsafe { libc::getuid() };
    runs.retain(|run| {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(run).is_ok_and(|meta| meta.uid() == uid)
            && !own.iter().any(|path| path.starts_with(run))
            && owners(run).is_some_and(|pids| {
                !pids
                    .into_iter()
                    .any(|(pid, latest)| running_since(pid, latest))
            })
    });
    runs
}

/// Each owner pid with the latest time, in ms, it can have started: the app
/// pid from the run's name, which it made at the named time, and the server
/// pid from its marker, written once it had started.
fn owners(run: &Path) -> Option<Vec<(i32, u64)>> {
    let name = run.file_name()?.to_str()?;
    let (app, created) = name.strip_prefix("treadle-fixture-")?.split_once('-')?;
    let mut pids = vec![(app.parse().ok()?, created.parse().ok()?)];
    let marker = run.join("home/.treadle/run/server.json");
    if let Some(server) = std::fs::read(&marker)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|marker| marker["pid"].as_i64())
        && let Some(written) = std::fs::metadata(&marker)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
    {
        pids.push((server as i32, written.as_millis() as u64));
    }
    Some(pids)
}

fn directories(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect()
}

/// True while `pid` runs and started no later than `latest` ms (plus a
/// second of clock slack), so a reused pid is not mistaken for the owner. A
/// fixture runs as this user, so a pid it cannot signal or read is not one;
/// nor is an exited process its parent has not reaped yet.
fn running_since(pid: i32, latest: u64) -> bool {
    pid > 1
        && unsafe { libc::kill(pid, 0) } == 0
        && started(pid).is_some_and(|started| started <= latest + 1000)
}

/// The groups, other than this process's own, of processes whose
/// environment holds a path at or under one of `homes`, or whose working
/// directory is there.
pub fn groups_under(homes: &[PathBuf]) -> Vec<i32> {
    let mut homes = homes.to_vec();
    for home in homes.clone() {
        if let Ok(real) = std::fs::canonicalize(&home)
            && !homes.contains(&real)
        {
            homes.push(real);
        }
    }
    let under = |path: &Path| homes.iter().any(|home| path.starts_with(home));
    let me = std::process::id() as i32;
    let own = unsafe { libc::getpgrp() };
    let mut groups = Vec::new();
    for pid in pids() {
        let Some(group) = member(pid) else {
            continue;
        };
        if pid == me || group <= 1 || group == own || groups.contains(&group) {
            continue;
        }
        if cwd(pid).is_some_and(|cwd| under(&cwd))
            || environment(pid).iter().any(|value| under(value))
        {
            groups.push(group);
        }
    }
    groups
}

/// SIGTERM each group, wait up to `grace` for all of them to empty, then
/// SIGKILL the rest and give them a moment to go.
pub fn terminate(groups: &[i32], grace: Duration) {
    if groups.is_empty() {
        return;
    }
    for &group in groups {
        unsafe { libc::kill(-group, libc::SIGTERM) };
    }
    if gone(groups, grace) {
        return;
    }
    for &group in groups {
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    gone(groups, Duration::from_secs(1));
}

fn gone(groups: &[i32], limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if !groups.iter().any(|&group| group_alive(group)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A group whose members have all exited is gone, reaped or not.
fn group_alive(group: i32) -> bool {
    let exists = unsafe { libc::kill(-group, 0) } == 0;
    exists && pids().into_iter().any(|pid| member(pid) == Some(group))
}

#[cfg(target_os = "macos")]
fn pids() -> Vec<i32> {
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(filled.max(0) as usize);
    pids.retain(|&pid| pid > 0);
    pids
}

/// The process group of a live process; none once it has exited.
fn member(pid: i32) -> Option<i32> {
    info(pid).map(|info| info.pbi_pgid as i32)
}

/// When a live process started, in ms since the epoch.
fn started(pid: i32) -> Option<u64> {
    info(pid).map(|info| info.pbi_start_tvsec * 1000 + info.pbi_start_tvusec / 1000)
}

/// A live process's BSD info; none for an exited one or another user's.
#[cfg(target_os = "macos")]
fn info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (read == size && info.pbi_status != libc::SZOMB).then_some(info)
}

#[cfg(target_os = "macos")]
fn cwd(pid: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    let path = &info.pvi_cdir.vip_path;
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(path.as_ptr().cast(), std::mem::size_of_val(path)) };
    let end = bytes.iter().position(|&byte| byte == 0)?;
    (end > 0).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&bytes[..end])))
}

/// The values of the process's environment; empty when it is unreadable:
/// another user's process, or a platform binary such as `/bin/sh`, whose
/// environment macOS hides. Their working directory stays readable.
#[cfg(target_os = "macos")]
fn environment(pid: i32) -> Vec<PathBuf> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    let query = |buffer: *mut libc::c_void, size: &mut libc::size_t, mib: &mut [i32; 3]| unsafe {
        libc::sysctl(mib.as_mut_ptr(), 3, buffer, size, std::ptr::null_mut(), 0)
    };
    if query(std::ptr::null_mut(), &mut size, &mut mib) != 0 || size == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u8; size];
    if query(buffer.as_mut_ptr().cast(), &mut size, &mut mib) != 0 {
        return Vec::new();
    }
    buffer.truncate(size);
    environment_values(&buffer)
}

/// Parses `KERN_PROCARGS2`: argc, the executable path and its NUL padding,
/// argc arguments, then `KEY=VALUE` entries up to an empty string.
fn environment_values(buffer: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let Some((argc, rest)) = buffer.split_first_chunk::<4>() else {
        return Vec::new();
    };
    let Some(path_end) = rest.iter().position(|&byte| byte == 0) else {
        return Vec::new();
    };
    let rest = &rest[path_end..];
    let start = rest
        .iter()
        .position(|&byte| byte != 0)
        .unwrap_or(rest.len());
    let mut strings = rest[start..].split(|&byte| byte == 0);
    strings
        .by_ref()
        .take(i32::from_ne_bytes(*argc).max(0) as usize)
        .for_each(drop);
    strings
        .take_while(|entry| !entry.is_empty())
        .filter_map(|entry| {
            let index = entry.iter().position(|&byte| byte == b'=')?;
            Some(PathBuf::from(std::ffi::OsStr::from_bytes(
                &entry[index + 1..],
            )))
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn pids() -> Vec<i32> {
    Vec::new()
}
#[cfg(not(target_os = "macos"))]
struct Info {
    pbi_pgid: u32,
    pbi_start_tvsec: u64,
    pbi_start_tvusec: u64,
}
#[cfg(not(target_os = "macos"))]
fn info(_: i32) -> Option<Info> {
    None
}
#[cfg(not(target_os = "macos"))]
fn cwd(_: i32) -> Option<PathBuf> {
    None
}
#[cfg(not(target_os = "macos"))]
fn environment(_: i32) -> Vec<PathBuf> {
    Vec::new()
}
