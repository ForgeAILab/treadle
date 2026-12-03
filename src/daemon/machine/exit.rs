//! The one record every server exit leaves: a stderr line and `run/last-exit.json`.

use super::*;

/// What `run/last-exit.json` holds. A hard kill writes nothing, so no record
/// then matches the dead server's pid.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Exit {
    pub pid: u32,
    pub build_id: String,
    pub reason: String,
    pub at_ms: u64,
}

/// `2h 13m`, `4m 2s` or `9s`.
pub(super) fn uptime(ms: u64) -> String {
    let seconds = ms / 1000;
    if seconds >= 3600 {
        format!("{}h {}m", seconds / 3600, seconds % 3600 / 60)
    } else if seconds >= 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

pub(super) fn line(exit: &Exit, started_at: u64) -> String {
    format!(
        "treadle: server exit: {} (pid {}, uptime {})",
        exit.reason,
        exit.pid,
        uptime(exit.at_ms.saturating_sub(started_at))
    )
}

/// Writes the exit line to stderr (server.log) and the same record to
/// `run/last-exit.json`. A failed write is reported and never stops the exit.
pub(super) fn record(run: &Path, reason: &str, started_at: u64) {
    let exit = Exit {
        pid: std::process::id(),
        build_id: crate::build_id::BUILD_ID.into(),
        reason: reason.into(),
        at_ms: now_ms(),
    };
    eprintln!("{}", line(&exit, started_at));
    let written = serde_json::to_vec(&exit)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| tcp::private_write(&run.join("last-exit.json"), &bytes));
    if let Err(error) = written {
        eprintln!("treadle: couldn't write last-exit.json: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_line_and_record_carry_reason_pid_and_uptime() {
        let dir = super::super::super::test_support::TestDir::new();
        let started = now_ms() - 7_385_000;
        record(&dir.0, "serve error: address in use", started);
        let exit: Exit =
            serde_json::from_slice(&std::fs::read(dir.0.join("last-exit.json")).unwrap()).unwrap();
        assert_eq!(exit.pid, std::process::id());
        assert_eq!(exit.build_id, crate::build_id::BUILD_ID);
        assert_eq!(exit.reason, "serve error: address in use");
        assert!(exit.at_ms >= started + 7_385_000);
        assert_eq!(
            line(&exit, started),
            format!(
                "treadle: server exit: serve error: address in use (pid {}, uptime 2h 3m)",
                exit.pid
            )
        );
        assert_eq!(uptime(9_400), "9s");
        assert_eq!(uptime(242_000), "4m 2s");
    }
}
