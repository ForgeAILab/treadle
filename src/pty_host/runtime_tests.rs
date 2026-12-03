use super::{engine, runtime, wire::*};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "treadle-host-test-{}",
            runtime::new_id().unwrap().as_str()
        ));
        crate::fixture_cleanup::create_fixture_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.0);
    }
}

fn id(name: &str) -> Id {
    Id::new(name).unwrap()
}
fn host() -> HostIdentity {
    HostIdentity {
        machine: id("machine"),
        host: id("host"),
    }
}
fn launch(dir: &Directory, script: &str) -> Launch {
    Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: dir.0.clone(),
        env: vec![
            ("TERM".into(), "xterm-256color".into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ],
        grid: Grid {
            rows: NonZeroU16::new(27).unwrap(),
            cols: NonZeroU16::new(91).unwrap(),
        },
    }
}
fn owner() -> Owner {
    Owner {
        tenant: id("project"),
        workspace: id("root"),
    }
}

#[tokio::test]
async fn kind_caps_spill_shell_history_and_exit_ack_deletes_the_shell_file() {
    let dir = Directory::new();
    let runtime = runtime::Runtime::new(host(), &dir.0.join("host")).unwrap();
    runtime
        .configure([("scrollback_lines".into(), serde_json::json!(10))].into())
        .unwrap();
    let mut slots = Vec::new();
    for (n, kind) in [
        TerminalKind::Agent,
        TerminalKind::Shell,
        TerminalKind::Agent,
        TerminalKind::Run,
    ]
    .into_iter()
    .enumerate()
    {
        let slot = runtime.create(id(&format!("kind-{n}")), kind, owner(), &launch(&dir,
            "i=0; while [ $i -lt 300 ]; do printf 'old-%04d-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\\r\\n' $i; i=$((i+1)); done; printf LIVE; exec sleep 30")).unwrap();
        visible(&slot.live().unwrap(), "LIVE").await;
        slots.push(slot);
    }
    until(|| {
        runtime
            .list()
            .iter()
            .filter(|info| info.kind == TerminalKind::Agent)
            .all(|info| info.history_limit == 1024 * 1024)
    })
    .await;
    for slot in &slots {
        let info = slot.info();
        assert!(info.history_bytes <= info.history_limit);
        let path = runtime
            .directory
            .join(format!("{}.history.zst", info.target.terminal.as_str()));
        if info.kind == TerminalKind::Agent {
            assert!(info.history_limit <= 1024 * 1024);
            assert_eq!(info.disk_history_bytes, 0);
            assert!(!path.exists());
        } else {
            assert!(info.disk_history_bytes > 0);
            assert_eq!(
                std::fs::metadata(path).unwrap().len(),
                info.disk_history_bytes
            );
            assert!(
                slot.live()
                    .unwrap()
                    .history_page(0, 1000)
                    .unwrap()
                    .lines
                    .iter()
                    .any(|line| line.contains("old-0000"))
            );
        }
        assert!(info.history_error.is_none());
    }
    assert!(
        runtime
            .history_allocations()
            .unwrap()
            .iter()
            .map(|a| a.bytes)
            .sum::<usize>()
            <= super::budget::MACHINE_HISTORY_BYTES
    );
    runtime.shutdown().await.unwrap();
    for slot in slots {
        let info = slot.info();
        let path = runtime
            .directory
            .join(format!("{}.history.zst", info.target.terminal.as_str()));
        if info.kind != TerminalKind::Agent {
            assert!(
                runtime::read_history(&runtime.directory, &info, 0, 1000)
                    .unwrap()
                    .lines
                    .iter()
                    .any(|line| line.contains("old-0000"))
            );
        }
        runtime
            .acknowledge(&info.target, info.sequence)
            .await
            .unwrap();
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn agent_durable_checkpoints_keep_live_grids_without_persisting_memory_history() {
    let dir = Directory::new();
    let runtime = runtime::Runtime::new(host(), &dir.0.join("host")).unwrap();
    let slot = runtime.create(id("agent-live-only"), TerminalKind::Agent, owner(), &launch(&dir,
        "stty -echo; read go; i=0; while [ $i -lt 300 ]; do printf 'old-%04d\\r\\n' $i; i=$((i+1)); done; printf LIVE; exec sleep 30")).unwrap();
    let engine = slot.live().unwrap();
    engine.write(b"go\r").unwrap();
    visible(&engine, "LIVE").await;
    assert!(engine.status().history_bytes > 0);
    runtime.shutdown().await.unwrap();
    let info = slot.info();
    let bytes = runtime.read_checkpoint(&info).unwrap();
    let mut display = crate::terminal_screen::new(info.grid.rows.get(), info.grid.cols.get(), 1000);
    display.vt_write(&bytes);
    assert!(crate::terminal_screen::text(&display).contains("LIVE"));
    assert_eq!(display.scrollback_rows().unwrap(), 0);
    assert!(!String::from_utf8_lossy(&bytes).contains("old-0000"));
    assert!(
        !runtime
            .directory
            .join(format!("{}.history.zst", info.target.terminal.as_str()))
            .exists()
    );
    runtime
        .acknowledge(&info.target, info.sequence)
        .await
        .unwrap();
}

async fn until(mut check: impl FnMut() -> bool) {
    crate::test_wait::timeout(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("host fixture condition");
}

async fn visible(terminal: &Arc<engine::Terminal>, text: &str) {
    until(|| {
        terminal
            .view(100, 100)
            .screen
            .lines
            .join("\n")
            .contains(text)
    })
    .await;
}

#[tokio::test]
async fn host_answers_a_split_query_and_keeps_its_pid_without_a_server() {
    let dir = Directory::new();
    let runtime = runtime::Runtime::new(host(), &dir.0.join("host")).unwrap();
    let slot = runtime.create(id("query-once"), TerminalKind::Shell, owner(), &launch(&dir,
        r"stty raw -echo; printf 'HOST\033[6'; sleep 0.1; printf 'n'; dd bs=1 count=6 of=reply 2>/dev/null; printf '\r\nACK'; exec sleep 30"
    )).unwrap();
    let terminal = slot.live().unwrap();
    let pid = terminal.pid();
    runtime.connected(false);
    visible(&terminal, "ACK").await;
    assert_eq!(std::fs::read(dir.0.join("reply")).unwrap(), b"\x1b[1;5R");
    assert_eq!(slot.info().pid, pid);
    assert!(terminal.view(0, 0).exit.is_none());
    let snapshot = terminal.export();
    let mut display = crate::terminal_screen::new(27, 91, 0);
    display.vt_write(&snapshot.bytes);
    assert!(crate::terminal_screen::text(&display).contains("ACK"));
    assert!(snapshot.view.sequence > 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn quiet_orphan_saves_its_last_screen_and_releases_the_live_model() {
    let dir = Directory::new();
    let runtime =
        runtime::Runtime::for_test(host(), &dir.0.join("host"), Duration::from_millis(80)).unwrap();
    let slot = runtime
        .create(
            id("quiet"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf 'last-screen'; exec sleep 30"),
        )
        .unwrap();
    visible(&slot.live().unwrap(), "last-screen").await;
    runtime.connected(false);
    until(|| slot.live().is_none()).await;
    let info = slot.info();
    assert_eq!(info.exit.unwrap().reason, CloseReason::ClosedWhenIdle);
    let bytes = runtime.read_checkpoint(&slot.info()).unwrap();
    let mut display = crate::terminal_screen::new(27, 91, 0);
    display.vt_write(&bytes);
    assert!(crate::terminal_screen::text(&display).contains("last-screen"));
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(runtime.directory.join(slot.info().checkpoint.unwrap()))
            .unwrap()
            .permissions(),
    );
    assert_eq!(mode & 0o777, 0o600);
    assert!(runtime.errors().is_empty(), "{:?}", runtime.errors());
}

#[tokio::test]
async fn connected_quiet_terminals_and_output_producing_orphans_stay_alive() {
    let dir = Directory::new();
    let runtime =
        runtime::Runtime::for_test(host(), &dir.0.join("host"), Duration::from_millis(120))
            .unwrap();
    let quiet = runtime
        .create(
            id("connected"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf 'QUIET'; exec sleep 30"),
        )
        .unwrap();
    visible(&quiet.live().unwrap(), "QUIET").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(quiet.info().exit.is_none());
    let producing = runtime
        .create(
            id("producing"),
            TerminalKind::Run,
            owner(),
            &launch(
                &dir,
                "printf 'WORKING'; while :; do printf '.'; sleep 0.02; done",
            ),
        )
        .unwrap();
    let pid = producing.info().pid;
    visible(&producing.live().unwrap(), "WORKING").await;
    runtime.connected(false);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(producing.info().exit.is_none());
    assert_eq!(producing.info().pid, pid);
    until(|| quiet.live().is_none()).await;
    assert_eq!(
        quiet.info().exit.unwrap().reason,
        CloseReason::ClosedWhenIdle
    );
    runtime.connected(true);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn pause_resize_resume_and_actual_exit_status_are_owned_by_the_host() {
    let dir = Directory::new();
    let runtime = runtime::Runtime::new(host(), &dir.0.join("host")).unwrap();
    let slot = runtime
        .create(
            id("pause"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf 'READY'; exec sleep 30"),
        )
        .unwrap();
    let terminal = slot.live().unwrap();
    visible(&terminal, "READY").await;
    let pid = terminal.pid();
    terminal.pause().unwrap();
    assert!(terminal.view(0, 0).paused);
    let resized = Grid {
        rows: NonZeroU16::new(32).unwrap(),
        cols: NonZeroU16::new(100).unwrap(),
    };
    terminal.resize(resized).unwrap();
    assert_eq!(terminal.view(0, 0).grid, resized);
    terminal.resume().unwrap();
    assert!(!terminal.view(0, 0).paused);
    assert_eq!(terminal.pid(), pid);
    terminal.stop(CloseReason::Stopped).await.unwrap();
    let exit = terminal.view(0, 0).exit.unwrap();
    assert!(exit.signal.is_some());
    assert!(exit.code.is_none());
    let normal = runtime
        .create(
            id("normal-exit"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf 'FINAL'; exit 7"),
        )
        .unwrap();
    let terminal = normal.live().unwrap();
    until(|| terminal.view(0, 0).exit.is_some()).await;
    assert_eq!(terminal.view(0, 0).exit.unwrap().code, Some(7));
    assert!(
        terminal
            .view(100, 0)
            .screen
            .lines
            .join("\n")
            .contains("FINAL")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn output_and_reconnection_cancel_an_orphan_candidate_before_close_commit() {
    let dir = Directory::new();
    let terminal = engine::Terminal::spawn(
        &launch(
            &dir,
            "stty -echo; printf 'READY'; read line; printf 'CHANGED'; exec sleep 30",
        ),
        TerminalKind::Shell,
        Default::default(),
    )
    .unwrap();
    visible(&terminal, "READY").await;
    terminal.connected(false);
    tokio::time::sleep(Duration::from_millis(30)).await;
    let (generation, _) = terminal.idle_candidate(Duration::from_millis(10)).unwrap();
    terminal.write(b"go\n").unwrap();
    visible(&terminal, "CHANGED").await;
    assert!(!terminal.commit_idle_close(generation, Duration::from_millis(10)));
    tokio::time::sleep(Duration::from_millis(30)).await;
    let (generation, _) = terminal.idle_candidate(Duration::from_millis(10)).unwrap();
    terminal.connected(true);
    assert!(!terminal.commit_idle_close(generation, Duration::from_millis(10)));
    assert!(terminal.idle_candidate(Duration::from_millis(10)).is_none());
    terminal.stop(CloseReason::Stopped).await.unwrap();
}

#[tokio::test]
async fn exported_checkpoint_and_tail_share_one_sequence_cut_and_no_clipboard_effect_replay() {
    let dir = Directory::new();
    let terminal = engine::Terminal::spawn(&launch(&dir,
        r"stty -echo; printf 'BEFORE\033]52;c;Zml4dHVyZQ==\007\r\nREADY'; read line; printf 'AFTER'; exec sleep 30"
    ), TerminalKind::Shell, Default::default()).unwrap();
    visible(&terminal, "READY").await;
    let mut export = terminal.export();
    assert!(!export.bytes.windows(4).any(|w| w == b"\x1b]52"));
    terminal.write(b"go\n").unwrap();
    let event = crate::test_wait::timeout(export.events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.sequence, export.view.sequence + 1);
    let engine::Change::Output(bytes) = event.change else {
        panic!("live output")
    };
    assert!(bytes.windows(5).any(|w| w == b"AFTER"));
    terminal.stop(CloseReason::Stopped).await.unwrap();
}

#[tokio::test]
async fn clipboard_reads_from_a_hosted_child_receive_no_response() {
    let dir = Directory::new();
    let terminal = engine::Terminal::spawn(&launch(&dir,
        r"stty raw -echo; printf '\033]52;c;?\007\033]52;c;?\033\\\033[6n'; dd bs=1 count=6 of=reply 2>/dev/null; printf 'CHECKED'; exec sleep 30"
    ), TerminalKind::Shell, Default::default()).unwrap();
    terminal.connected(false);
    visible(&terminal, "CHECKED").await;
    assert_eq!(std::fs::read(dir.0.join("reply")).unwrap(), b"\x1b[1;1R");
    terminal.stop(CloseReason::Stopped).await.unwrap();
}

#[tokio::test]
async fn repeated_stop_waits_for_exit_and_escalates_an_ignored_hangup() {
    let dir = Directory::new();
    for script in [
        "printf READY; exec sleep 30",
        "trap '' HUP; printf READY; exec sleep 30",
    ] {
        let terminal = engine::Terminal::spawn(
            &launch(&dir, script),
            TerminalKind::Shell,
            Default::default(),
        )
        .unwrap();
        visible(&terminal, "READY").await;
        terminal.stop(CloseReason::Stopped).await.unwrap();
        let status = terminal.status().exit.unwrap();
        assert!(status.signal.is_some());
        terminal.stop(CloseReason::Stopped).await.unwrap();
        terminal.force_stop();
        assert_eq!(terminal.status().exit.unwrap().signal, status.signal);
    }
}

#[tokio::test]
async fn two_host_generations_share_one_budget_and_never_reject_new_terminals() {
    let dir = Directory::new();
    let first = runtime::Runtime::new(
        HostIdentity {
            machine: id("machine"),
            host: id("old"),
        },
        &dir.0.join("old"),
    )
    .unwrap();
    let second = runtime::Runtime::new(
        HostIdentity {
            machine: id("machine"),
            host: id("new"),
        },
        &dir.0.join("new"),
    )
    .unwrap();
    let mut slots = Vec::new();
    for (index, runtime) in [first.clone(), second.clone(), second.clone()]
        .into_iter()
        .enumerate()
    {
        let slot = runtime
            .create(
                id(&format!("agent-{index}")),
                TerminalKind::Shell,
                owner(),
                &launch(&dir, "printf '\\033[?1049hLIVE'; exec sleep 30"),
            )
            .unwrap();
        visible(&slot.live().unwrap(), "LIVE").await;
        slots.push(slot);
    }
    let budget = super::budget::MACHINE_HISTORY_BYTES;
    until(|| {
        let allocations = first.history_allocations().unwrap();
        allocations.len() == 3
            && allocations.iter().map(|a| a.bytes).sum::<usize>() == budget
            && allocations
                .iter()
                .all(|a| a.bytes >= budget / 3 && a.bytes <= budget / 3 + 1)
    })
    .await;
    for slot in &slots {
        let engine = slot.live().unwrap();
        assert!(engine.status().history_bytes <= engine.status().history_limit);
        assert!(engine.view(100, 0).screen.lines.join("\n").contains("LIVE"));
    }
    first.shutdown().await.unwrap();
    until(|| {
        let allocations = second.history_allocations().unwrap();
        allocations.len() == 2 && allocations.iter().all(|a| a.bytes == budget / 2)
    })
    .await;
    second.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_unavailable_history_allocator_does_not_refuse_an_agent_or_trim_its_screen() {
    let dir = Directory::new();
    let runtime = runtime::Runtime::new(host(), &dir.0.join("host")).unwrap();
    std::fs::write(dir.0.join("history-machine.json"), b"not a grant file").unwrap();
    let slot = runtime
        .create(
            id("start-anyway"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf READY; exec sleep 30"),
        )
        .unwrap();
    let terminal = slot.live().unwrap();
    visible(&terminal, "READY").await;
    assert_eq!(terminal.status().history_limit, 0);
    assert_eq!(terminal.status().history_bytes, 0);
    assert!(terminal.status().exit.is_none());
    assert!(!runtime.errors().is_empty());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn disconnected_generation_freezes_its_grants_while_new_agents_still_start() {
    let dir = Directory::new();
    let old = runtime::Runtime::new(
        HostIdentity {
            machine: id("machine"),
            host: id("old"),
        },
        &dir.0.join("old"),
    )
    .unwrap();
    let new = runtime::Runtime::new(
        HostIdentity {
            machine: id("machine"),
            host: id("new"),
        },
        &dir.0.join("new"),
    )
    .unwrap();
    let first = old
        .create(
            id("first"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf READY; exec sleep 30"),
        )
        .unwrap();
    old.connected(false);
    let second = new
        .create(
            id("second"),
            TerminalKind::Shell,
            owner(),
            &launch(&dir, "printf READY; exec sleep 30"),
        )
        .unwrap();
    visible(&second.live().unwrap(), "READY").await;
    assert_eq!(
        first.live().unwrap().status().history_limit,
        super::budget::MACHINE_HISTORY_BYTES
    );
    assert_eq!(second.live().unwrap().status().history_limit, 0);
    old.connected(true);
    until(|| {
        let allocations = new.history_allocations().unwrap();
        allocations.len() == 2
            && allocations
                .iter()
                .all(|a| a.bytes == super::budget::MACHINE_HISTORY_BYTES / 2)
    })
    .await;
    old.shutdown().await.unwrap();
    new.shutdown().await.unwrap();
}

pub(super) struct InspectionGate {
    pub(super) entered: tokio::sync::Notify,
    pub(super) release: tokio::sync::Notify,
}
fn inspection_gates()
-> &'static std::sync::Mutex<std::collections::BTreeMap<Id, Arc<InspectionGate>>> {
    static GATES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<Id, Arc<InspectionGate>>>,
    > = std::sync::OnceLock::new();
    GATES.get_or_init(Default::default)
}
pub(super) fn inspection_gate(id: &Id) -> Option<Arc<InspectionGate>> {
    inspection_gates().lock().unwrap().get(id).cloned()
}

#[tokio::test]
async fn passive_maintenance_inspection_never_holds_the_input_transition() {
    struct Release(Id, Arc<InspectionGate>);
    impl Drop for Release {
        fn drop(&mut self) {
            inspection_gates().lock().unwrap().remove(&self.0);
            self.1.release.notify_one();
        }
    }
    let dir = Directory::new();
    let runtime = runtime::Runtime::new(host(), &dir.0.join("host")).unwrap();
    let slot = runtime.create(runtime::new_id().unwrap(), TerminalKind::Agent, owner(),
        &launch(&dir, "stty -echo; printf READY; IFS= read -r line; printf '%s' \"$line\" > accepted; exec sleep 30")).unwrap();
    let terminal = slot.live().unwrap();
    visible(&terminal, "READY").await;
    let id = slot.info.lock().unwrap().target.terminal.clone();
    let gate = Arc::new(InspectionGate {
        entered: Default::default(),
        release: Default::default(),
    });
    inspection_gates()
        .lock()
        .unwrap()
        .insert(id.clone(), gate.clone());
    let release = Release(id, gate.clone());
    // test-wait: the maintenance pass must reach its deliberately stalled passive inspection.
    tokio::time::timeout(crate::test_wait::LIMIT, gate.entered.notified())
        .await
        .unwrap();
    // test-wait: acquiring the actual host input transition cannot require the inspection to finish.
    let delivered = tokio::time::timeout(crate::test_wait::LIMIT, async {
        let _transition = slot.transition.lock().await;
        terminal.write(b"human\n").unwrap();
    })
    .await;
    drop(release);
    delivered.expect("input queued behind passive maintenance inspection");
    until(|| std::fs::read(dir.0.join("accepted")).is_ok_and(|bytes| bytes == b"human")).await;
    runtime.shutdown().await.unwrap();
}
