//! Timestamped, rotated logs: the server's stderr (`run/server.log`, or a
//! project's `.treadle/daemon.log` for a per-project server) and each
//! tenant's `.treadle/daemon.log` lines.
//!
//! Every line starts with a local ISO-8601 time. A file rotates when it
//! reaches 10 MB, keeping three files: the log, `.1` and `.2`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

pub(crate) const ROTATE_AT: u64 = 10 * 1024 * 1024;
/// The log and two older files.
pub(crate) const KEEP: usize = 3;

fn local(at_ms: u64) -> (libc::tm, u64) {
    let seconds = (at_ms / 1000) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&seconds, &mut tm) };
    (tm, at_ms % 1000)
}

/// `2026-11-05T21:26:35.123+01:00` in the local time zone.
pub(crate) fn timestamp(at_ms: u64) -> String {
    let (tm, millis) = local(at_ms);
    let offset = tm.tm_gmtoff / 60;
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{millis:03}{}{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        if offset < 0 { '-' } else { '+' },
        offset.abs() / 60,
        offset.abs() % 60,
    )
}

/// `21:27` in the local time zone.
pub(crate) fn clock(at_ms: u64) -> String {
    let (tm, _) = local(at_ms);
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

fn numbered(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

/// Moves `log` to `log.1` and `log.1` to `log.2`, dropping the oldest.
fn rotate(path: &Path) -> io::Result<()> {
    for index in (1..KEEP).rev() {
        let from = if index == 1 {
            path.to_path_buf()
        } else {
            numbered(path, index - 1)
        };
        match fs::rename(&from, numbered(path, index)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

fn line(text: &str) -> String {
    format!(
        "{} {}\n",
        timestamp(crate::model::now_ms()),
        text.trim_end_matches('\n')
    )
}

fn append_at(path: &Path, text: &str, limit: u64) -> io::Result<()> {
    let line = line(text);
    if fs::metadata(path).is_ok_and(|meta| meta.len() > 0 && meta.len() + line.len() as u64 > limit)
    {
        rotate(path)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Appends one timestamped tenant line to `daemon.log`, rotating first when
/// the line would take the file past 10 MB.
pub(crate) fn append(path: &Path, text: &str) -> io::Result<()> {
    append_at(path, text, ROTATE_AT)
}

/// Writes timestamped lines to one log file, reopening it when another
/// writer rotated it.
struct Writer {
    path: PathBuf,
    file: Option<File>,
    limit: u64,
}

impl Writer {
    fn write(&mut self, text: &[u8]) {
        let line = line(&String::from_utf8_lossy(text));
        let current = fs::metadata(&self.path).ok();
        let moved = match (&self.file, &current) {
            (Some(file), Some(current)) => file.metadata().map_or(true, |open| {
                open.ino() != current.ino() || open.dev() != current.dev()
            }),
            _ => true,
        };
        if current
            .as_ref()
            .is_some_and(|meta| meta.len() > 0 && meta.len() + line.len() as u64 > self.limit)
            && rotate(&self.path).is_ok()
        {
            self.file = None;
        } else if moved {
            self.file = None;
        }
        if self.file.is_none() {
            // Under EMFILE or ENOSPC the line is lost; there is nowhere else to report it.
            self.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .ok();
        }
        if let Some(file) = &mut self.file {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// A line no caller writes; the pump answers it so `flush` can wait.
const FLUSH_MARK: &[u8] = b"\x01treadle-log-flush";

#[derive(Default)]
struct Flushes {
    seen: Mutex<u64>,
    changed: Condvar,
}

static FLUSHES: OnceLock<Flushes> = OnceLock::new();

fn pump(mut pipe: File, mut writer: Writer, flushes: &Flushes) {
    let mut pending = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => pending.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let line = &line[..line.len() - 1];
            if line == FLUSH_MARK {
                *flushes.seen.lock().unwrap() += 1;
                flushes.changed.notify_all();
            } else {
                writer.write(line);
            }
        }
    }
    if !pending.is_empty() {
        writer.write(&pending);
    }
}

#[cfg(target_os = "macos")]
fn fd_path(fd: libc::c_int) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(fd, libc::F_GETPATH, buffer.as_mut_ptr()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..end])))
}

#[cfg(not(target_os = "macos"))]
fn fd_path(fd: libc::c_int) -> Option<PathBuf> {
    fs::read_link(format!("/proc/self/fd/{fd}")).ok()
}

fn regular_file(fd: libc::c_int) -> Option<libc::stat> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::fstat(fd, &mut stat) } == 0 && stat.st_mode & libc::S_IFMT == libc::S_IFREG)
        .then_some(stat)
}

/// Sends this process's stderr, and stdout when it is the same file, through
/// a pipe whose reader timestamps each line and rotates the file. Only a
/// regular-file stderr is redirected; a terminal keeps plain output. Panics
/// use Rust's default hook, then record and flush the exit before exiting 101.
pub(crate) fn install() {
    let started_at = crate::model::now_ms();
    let run = fd_path(2).and_then(|path| path.parent().map(Path::to_path_buf));
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        if let Some(run) = &run {
            super::exit::record(run, "panic", started_at);
        } else {
            eprintln!("treadle: server exit: panic");
        }
        flush();
        std::process::exit(101);
    }));
    let Some(stderr) = regular_file(2) else {
        return;
    };
    let Some(path) = fd_path(2) else {
        return;
    };
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    let (read, write) = (fds[0], fds[1]);
    unsafe {
        libc::fcntl(read, libc::F_SETFD, libc::FD_CLOEXEC);
        let same_stdout = regular_file(1)
            .is_some_and(|stdout| stdout.st_dev == stderr.st_dev && stdout.st_ino == stderr.st_ino);
        libc::dup2(write, 2);
        if same_stdout {
            libc::dup2(write, 1);
        }
        libc::close(write);
    }
    let pipe = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(read) };
    let flushes = FLUSHES.get_or_init(Default::default);
    let writer = Writer {
        path,
        file: None,
        limit: ROTATE_AT,
    };
    std::thread::spawn(move || pump(pipe, writer, flushes));
}

/// Waits, briefly, until every line written to stderr so far is in the log.
/// Does nothing unless `install` redirected stderr.
pub(crate) fn flush() {
    let Some(flushes) = FLUSHES.get() else {
        return;
    };
    let target = *flushes.seen.lock().unwrap() + 1;
    {
        let mut stderr = io::stderr().lock();
        let mut mark = FLUSH_MARK.to_vec();
        mark.push(b'\n');
        if stderr.write_all(&mark).is_err() {
            return;
        }
    }
    let seen = flushes.seen.lock().unwrap();
    let _ = flushes
        .changed
        .wait_timeout_while(seen, Duration::from_secs(2), |seen| *seen < target);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> super::super::super::test_support::TestDir {
        super::super::super::test_support::TestDir::new()
    }

    fn is_timestamp(text: &str) -> bool {
        let bytes = text.as_bytes();
        bytes.len() == 29
            && [4, 7].iter().all(|&at| bytes[at] == b'-')
            && bytes[10] == b'T'
            && [13, 16, 26].iter().all(|&at| bytes[at] == b':')
            && bytes[19] == b'.'
            && matches!(bytes[23], b'+' | b'-')
            && text
                .char_indices()
                .filter(|(at, _)| ![4, 7, 10, 13, 16, 19, 23, 26].contains(at))
                .all(|(_, c)| c.is_ascii_digit())
    }

    #[test]
    fn timestamps_are_local_iso_with_milliseconds_and_offset() {
        let at = 1_793_996_795_123;
        let stamp = timestamp(at);
        assert!(is_timestamp(&stamp), "{stamp}");
        assert!(stamp.contains(".123"), "{stamp}");
        assert_eq!(&stamp[11..16], clock(at));
        let (tm, _) = local(at);
        let utc_minutes = (at / 60_000) as i64;
        let local_minutes = utc_minutes + tm.tm_gmtoff / 60;
        assert_eq!(
            clock(at),
            format!(
                "{:02}:{:02}",
                local_minutes.rem_euclid(1440) / 60,
                local_minutes.rem_euclid(60)
            )
        );
    }

    #[test]
    fn tenant_lines_rotate_and_keep_three_files() {
        let dir = dir();
        let log = dir.0.join("daemon.log");
        for index in 0..12 {
            append_at(&log, &format!("slow tick stage=line{index}"), 200).unwrap();
        }
        let current = fs::read_to_string(&log).unwrap();
        assert!(
            current.lines().all(|line| is_timestamp(&line[..29])),
            "{current}"
        );
        assert!(current.contains("stage=line11"));
        assert!(numbered(&log, 1).exists() && numbered(&log, 2).exists());
        assert!(!numbered(&log, 3).exists(), "only three files are kept");
        for path in [log.clone(), numbered(&log, 1), numbered(&log, 2)] {
            assert!(fs::metadata(&path).unwrap().len() <= 200);
        }
        let all: String = [numbered(&log, 2), numbered(&log, 1), log.clone()]
            .iter()
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        let order: Vec<_> = all
            .lines()
            .map(|line| line.rsplit_once("=line").unwrap().1.parse::<u32>().unwrap())
            .collect();
        assert!(
            order.windows(2).all(|pair| pair[0] + 1 == pair[1]),
            "{order:?}"
        );
    }

    #[test]
    fn the_stderr_writer_follows_another_writers_rotation() {
        let dir = dir();
        let log = dir.0.join("daemon.log");
        let mut writer = Writer {
            path: log.clone(),
            file: None,
            limit: 10_000,
        };
        writer.write(b"treadle: before");
        append_at(&log, "tenant line", 10).unwrap();
        append_at(&log, "tenant line after rotation", 10).unwrap();
        writer.write(b"treadle: after");
        let current = fs::read_to_string(&log).unwrap();
        assert!(current.contains("treadle: after"), "{current}");
        assert!(
            !fs::read_to_string(numbered(&log, 1))
                .unwrap()
                .contains("after")
        );
        let mut small = Writer {
            path: dir.0.join("server.log"),
            file: None,
            limit: 120,
        };
        for index in 0..6 {
            small.write(format!("treadle: line {index}").as_bytes());
        }
        assert!(numbered(&dir.0.join("server.log"), 1).exists());
        assert!(
            fs::read_to_string(dir.0.join("server.log"))
                .unwrap()
                .contains("line 5")
        );
    }

    #[test]
    fn the_pump_timestamps_lines_answers_flushes_and_keeps_a_partial_tail() {
        let dir = dir();
        let log = dir.0.join("server.log");
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let mut input = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fds[1]) };
        let output = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fds[0]) };
        let flushes: &'static Flushes = Box::leak(Box::default());
        let writer = Writer {
            path: log.clone(),
            file: None,
            limit: ROTATE_AT,
        };
        let pump = std::thread::spawn(move || pump(output, writer, flushes));
        input.write_all(b"treadle: first\ntreadle: sec").unwrap();
        input.write_all(b"ond\n").unwrap();
        input.write_all(FLUSH_MARK).unwrap();
        input.write_all(b"\nno newline").unwrap();
        let seen = flushes.seen.lock().unwrap();
        let (seen, _) = flushes
            .changed
            .wait_timeout_while(seen, Duration::from_secs(5), |seen| *seen < 1)
            .unwrap();
        assert_eq!(*seen, 1);
        drop(seen);
        drop(input);
        pump.join().unwrap();
        let text = fs::read_to_string(&log).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines.iter().all(|line| is_timestamp(&line[..29])));
        assert!(lines[0].ends_with(" treadle: first"));
        assert!(lines[1].ends_with(" treadle: second"));
        assert!(lines[2].ends_with(" no newline"));
        assert!(!text.contains("treadle-log-flush"));
    }
}
