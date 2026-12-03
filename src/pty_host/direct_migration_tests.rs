use super::*;
use std::time::Duration;

fn spawn(command: &str) -> Arc<Terminal> {
    Terminal::spawn_hosted(
        Spawn {
            program: "/bin/sh",
            args: &["-c".into(), command.into()],
            cwd: Path::new("/"),
            env: &[("PATH".into(), "/usr/bin:/bin".into())],
            cols: 91,
            rows: 27,
        },
        |_| {},
    )
    .unwrap()
}

fn modes(term: &Terminal) -> crate::terminal_modes::Modes {
    term.fixture_engine().view(usize::MAX, 0).screen.modes
}

fn assert_input_modes_off(terminal: &ghostty_vt::Terminal) {
    use ghostty_vt::terminal::Mode;
    assert!(
        !terminal.is_mouse_tracking().unwrap(),
        "stale mouse tracking"
    );
    for mode in [
        Mode::X10_MOUSE,
        Mode::NORMAL_MOUSE,
        Mode::BUTTON_MOUSE,
        Mode::ANY_MOUSE,
        Mode::UTF8_MOUSE,
        Mode::SGR_MOUSE,
        Mode::URXVT_MOUSE,
        Mode::SGR_PIXELS_MOUSE,
        Mode::ALT_SCROLL,
        Mode::FOCUS_EVENT,
        Mode::BRACKETED_PASTE,
    ] {
        assert!(!terminal.mode(mode).unwrap(), "stale {mode:?}");
    }
    assert!(terminal.kitty_keyboard_flags().unwrap().is_empty());
}

async fn mouse_fixture(mode: u16) -> Arc<Terminal> {
    let term = spawn(&format!(
        "set -- {mode} wait; {}",
        include_str!("../../tests/data/mouse_modes.sh")
    ));
    crate::test_wait::timeout(async {
        while !term.lines(10).iter().any(|line| line.contains("READY")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(modes(&term).mouse_tracking);
    term
}

#[cfg(unix)]
#[tokio::test]
async fn paused_viewers_drop_input_modes_without_changing_the_agent_and_resume_restores_them() {
    for mode in [1000, 1002, 1003] {
        let term = mouse_fixture(mode).await;
        let (frame, _, mut rx) = term.subscribe();
        let mut viewer = crate::terminal_screen::new(27, 91, 100);
        viewer.vt_write(&frame);
        let expected_modes = crate::terminal_modes::read(&viewer);
        assert!(expected_modes.mouse_tracking && expected_modes.alternate_screen);
        term.pause().unwrap();
        crate::test_wait::timeout(async {
            while viewer.is_mouse_tracking().unwrap() {
                if let TermEvent::Data(bytes) = rx.recv().await.unwrap() {
                    viewer.vt_write(&bytes);
                }
            }
        })
        .await
        .unwrap();
        assert_input_modes_off(&viewer);
        assert_eq!(
            crate::terminal_modes::read(&viewer).alternate_screen,
            expected_modes.alternate_screen
        );
        assert_eq!(modes(&term), expected_modes);

        // Bytes already in flight at SIGSTOP cannot re-enable viewer tracking.
        term.fixture_output(format!("\x1b[?{mode}h").as_bytes());
        if let TermEvent::Data(bytes) = rx.recv().await.unwrap() {
            viewer.vt_write(&bytes);
        }
        assert_input_modes_off(&viewer);
        let mut reconnected = crate::terminal_screen::new(27, 91, 100);
        reconnected.vt_write(&term.subscribe().0);
        assert_input_modes_off(&reconnected);
        assert!(term.paused());
        assert!(crate::terminal_screen::text(&viewer).contains("READY"));

        term.resume().unwrap();
        crate::test_wait::timeout(async {
            while crate::terminal_modes::read(&viewer) != expected_modes {
                if let TermEvent::Data(bytes) = rx.recv().await.unwrap() {
                    viewer.vt_write(&bytes);
                }
            }
        })
        .await
        .unwrap();
        assert!(!term.paused());
        assert_eq!(modes(&term), expected_modes);
        term.kill_and_wait().await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pause_and_resume_cover_the_process_group_including_its_child() {
    let heartbeat =
        std::env::temp_dir().join(format!("treadle-group-{}-{}", std::process::id(), now_ms()));
    let term = Terminal::spawn_hosted(Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "sleep 60 & sleeper=$!; /bin/sh -c 'while :; do printf x >> \"$1\"; sleep 0.05; done' heartbeat \"$1\" & printf '%s %s\\n' \"$sleeper\" \"$!\"; wait".into(), "fixture".into(), heartbeat.to_string_lossy().into()],
            cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 91, rows: 27,
        }, |_| {}).unwrap();
    crate::test_wait::timeout(async {
        while !term.has_live_screen() || std::fs::metadata(&heartbeat).map_or(0, |m| m.len()) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let group = unsafe { libc::getpgid(term.pid().unwrap() as i32) };
    for child in term.lines(1)[0]
        .split_whitespace()
        .map(|pid| pid.parse::<i32>().unwrap())
    {
        assert_eq!(unsafe { libc::getpgid(child) }, group);
    }
    term.pause().unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let stopped_size = std::fs::metadata(&heartbeat).unwrap().len();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(std::fs::metadata(&heartbeat).unwrap().len(), stopped_size);
    term.resize(100, 30).unwrap();
    assert!(term.paused());
    term.resume().unwrap();
    crate::test_wait::timeout(async {
        while std::fs::metadata(&heartbeat).unwrap().len() == stopped_size {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!term.paused());
    term.kill_and_wait().await;
    std::fs::remove_file(heartbeat).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn paused_stop_and_kill_continue_before_teardown() {
    for graceful in [true, false] {
        let term = spawn(
            "trap 'printf continued' CONT; trap '' INT; printf ready; while :; do sleep 1; done",
        );
        while !term.has_live_screen() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        term.pause().unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        crate::test_wait::timeout(async {
            if graceful {
                term.stop().await;
            }
            term.kill_and_wait().await;
        })
        .await
        .unwrap();
        assert!(term.exit_code().is_some());
        if graceful {
            assert!(term.snapshot().lines(100).join("\n").contains("continued"));
        }
    }
}

#[tokio::test]
async fn program_status_is_live_only_and_never_restored_from_a_screen() {
    let term = spawn("exec sleep 30");
    term.fixture_output(b"visible\x1b]7501;state=done:app=fixture\x07\x1b]0;old title\x07");
    assert_eq!(term.program_status()[0].state, program_status::State::Done);
    assert_eq!(term.chat_title().as_deref(), Some("old title"));
    let snapshot = term.snapshot();
    assert_eq!(snapshot.lines(1), ["visible"]);
    term.kill_and_wait().await;
    assert!(
        term.program_status().is_empty(),
        "reports end with their process"
    );
    assert_eq!(term.chat_title(), None);
    let restored = spawn("exec sleep 30");
    restored.fixture_output(&snapshot.frame());
    assert_eq!(restored.lines(1), ["visible"]);
    assert!(
        restored.program_status().is_empty(),
        "saved screens contain no reports"
    );
    assert_eq!(restored.chat_title(), None);
    restored.kill_and_wait().await;
}

#[tokio::test]
async fn a_spinner_prefixed_osc_title_from_a_script_becomes_a_plain_run_label() {
    // The script titles its "chat" the way Claude Code does: a status
    // glyph, then the topic, terminated by BEL and then by ST.
    let term = spawn(
        "printf '\\033]0;\\342\\234\\263 Fix lease\\tsetup\\007'; \
             printf '\\033]2;\\342\\240\\202  Fix lease expiry \\033\\\\'; \
             printf 'ready\\n'; exec sleep 30",
    );
    crate::test_wait::timeout(async {
        while !term.lines(5).iter().any(|line| line == "ready") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("script prints ready");
    assert_eq!(term.chat_title().as_deref(), Some("Fix lease expiry"));
    assert!(
        term.lines(5).iter().all(|line| !line.contains("Fix lease")),
        "a title is never screen text"
    );
    let run = crate::model::RunRecord {
        started_at: Some(term.hosted_info().unwrap().started_at),
        session: Some(crate::model::Session {
            agent: crate::model::Agent::Codex,
            id: "original-chat".into(),
        }),
        ..Default::default()
    };
    term.bind_known_session(&run).unwrap();
    assert_eq!(
        term.chat_title_for(&run).as_deref(),
        Some("Fix lease expiry")
    );
    let next = crate::model::RunRecord {
        started_at: Some(term.hosted_info().unwrap().started_at + 1),
        ..Default::default()
    };
    assert_eq!(term.chat_title_for(&next), None, "a later run is untitled");
    let mut bound = run.clone();
    bound.session = Some(crate::model::Session {
        agent: crate::model::Agent::Codex,
        id: "next-chat".into(),
    });
    term.bind_known_session(&bound).unwrap();
    assert_eq!(
        term.chat_title(),
        None,
        "binding a new session resets the title"
    );
    term.kill_and_wait().await;
}

#[tokio::test]
async fn viewer_redraws_do_not_replace_work_observations_but_typed_work_does() {
    let term = spawn("stty -echo; printf READY; exec sleep 30");
    crate::test_wait::timeout(async {
        while !term.lines(1).iter().any(|line| line.contains("READY")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let before = term.last_output_at().unwrap();
    term.note_viewer_activity();
    term.fixture_output(b"\r\nredraw");
    assert_eq!(term.last_output_at(), Some(before));
    assert_eq!(term.heuristic_status(before + 3000, 3000), TaskStatus::Idle);
    term.typed_input(b"x").unwrap();
    tokio::time::sleep(Duration::from_millis(2)).await;
    term.fixture_output(b"\r\nworking");
    let after = term.last_output_at().unwrap();
    assert!(after > before);
    assert_eq!(term.heuristic_status(after, 3000), TaskStatus::Working);
    assert_eq!(term.input_generation(), 1);
    term.kill_and_wait().await;
}

#[tokio::test]
async fn check_facade_keeps_its_screen_log_and_cancel_without_agent_observations() {
    let directory =
        Path::new("/tmp").join(format!("th-check-{}", runtime::new_id().unwrap().as_str()));
    let _root = crate::fixture_cleanup::FixtureRoot::new(directory.clone()).unwrap();
    let stopped = Arc::new(AtomicBool::new(false));
    let term = Terminal::spawn_check(Spawn {
        program: "/bin/sh",
        args: &["-c".into(), "printf 'CHECK\\033]7501;state=working\\007\\033]0;check title\\007'; exec sleep 30".into()],
        cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 91, rows: 27,
    }, None, Arc::default(), Arc::new(super::super::CheckIo {
        log: Mutex::new(std::fs::File::create(directory.join("check.log")).unwrap()),
        stopped: stopped.clone(), error: Mutex::new(None),
    })).unwrap();
    crate::test_wait::timeout(async {
        while !term.lines(1).iter().any(|line| line.contains("CHECK")) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let run = RunRecord::default();
    term.bind_program_run(&run);
    term.bind_known_session(&run).unwrap();
    assert!(term.program_status().is_empty());
    assert!(term.program_status_for(&run).is_empty());
    assert_eq!(term.chat_title(), None);
    assert_eq!(term.chat_title_for(&run), None);
    assert!(term.pause().is_err());
    assert!(term.resume().is_err());
    assert!(!term.paused());
    term.note_viewer_activity();
    term.typed_input(b"ignored").unwrap();
    assert_eq!(term.input_generation(), 0);
    term.resize(100, 30).unwrap();
    assert_eq!(term.size(), (30, 100));
    assert!(term.snapshot().lines(10).join("\n").contains("CHECK"));
    term.viewer_input(b"\x03").unwrap();
    crate::test_wait::timeout(term.kill_and_wait())
        .await
        .unwrap();
    assert!(stopped.load(Ordering::Acquire));
    assert!(term.exit_code().is_some());
    assert!(
        std::fs::read_to_string(directory.join("check.log"))
            .unwrap()
            .contains("CHECK")
    );
}
