//! Raises the soft open-file limit once when the server starts.
//!
//! A server launched from the app inherits launchd's soft limit (256 by
//! default), which a few busy tenants exhaust.

/// Reads `(soft, hard)`, sets the soft value and reads the per-process
/// ceiling; injected so a failed raise can be tested.
pub(super) struct Limits<G, S, M> {
    pub get: G,
    pub set: S,
    pub per_process: M,
}

/// Returns the one log line for this start. A failure is logged and the
/// server keeps going with the old limit.
pub(super) fn raise<G, S, M>(limits: Limits<G, S, M>) -> String
where
    G: FnOnce() -> std::io::Result<(u64, u64)>,
    S: FnOnce(u64, u64) -> std::io::Result<()>,
    M: FnOnce() -> Option<u64>,
{
    let (soft, hard) = match (limits.get)() {
        Ok(values) => values,
        Err(error) => return format!("treadle: couldn't read the open-file limit: {error}"),
    };
    let target = (limits.per_process)().map_or(hard, |ceiling| hard.min(ceiling));
    if target <= soft {
        return format!("treadle: open-file limit {soft} (already at the maximum)");
    }
    match (limits.set)(target, hard) {
        Ok(()) => format!("treadle: open-file limit raised from {soft} to {target}"),
        Err(error) => format!("treadle: couldn't raise the open-file limit from {soft}: {error}"),
    }
}

/// Raises `RLIMIT_NOFILE` to the hard limit, capped at `kern.maxfilesperproc`
/// on macOS, and logs the old and new values.
pub(crate) fn raise_open_files() {
    let line = raise(Limits {
        get: || {
            let mut limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok((limit.rlim_cur as u64, limit.rlim_max as u64))
        },
        set: |soft, hard| {
            let limit = libc::rlimit {
                rlim_cur: soft as libc::rlim_t,
                rlim_max: hard as libc::rlim_t,
            };
            if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        },
        per_process: max_files_per_process,
    });
    eprintln!("{line}");
}

#[cfg(target_os = "macos")]
fn max_files_per_process() -> Option<u64> {
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let found = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&mut value as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    (found && value > 0).then_some(value as u64)
}

#[cfg(not(target_os = "macos"))]
fn max_files_per_process() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(soft: u64, hard: u64, ceiling: Option<u64>, fail: bool) -> (String, Option<u64>) {
        let mut set = None;
        let line = raise(Limits {
            get: || Ok((soft, hard)),
            set: |value, _| {
                set = Some(value);
                if fail {
                    Err(std::io::Error::from_raw_os_error(libc::EPERM))
                } else {
                    Ok(())
                }
            },
            per_process: || ceiling,
        });
        (line, set)
    }

    #[test]
    fn soft_limit_rises_to_the_capped_hard_limit_and_failures_only_log() {
        let infinite = libc::RLIM_INFINITY as u64;
        assert_eq!(
            run(256, infinite, Some(61_440), false),
            (
                "treadle: open-file limit raised from 256 to 61440".into(),
                Some(61_440)
            )
        );
        assert_eq!(
            run(256, 10_240, Some(61_440), false).1,
            Some(10_240),
            "the hard limit caps the raise"
        );
        assert_eq!(
            run(61_440, infinite, Some(61_440), false),
            (
                "treadle: open-file limit 61440 (already at the maximum)".into(),
                None
            )
        );
        let (line, _) = run(256, 10_240, None, true);
        assert!(
            line.starts_with("treadle: couldn't raise the open-file limit from 256: "),
            "{line}"
        );
        let unreadable = raise(Limits {
            get: || Err(std::io::Error::from_raw_os_error(libc::EINVAL)),
            set: |_, _| unreachable!(),
            per_process: || None,
        });
        assert!(unreadable.starts_with("treadle: couldn't read the open-file limit: "));
    }
}
