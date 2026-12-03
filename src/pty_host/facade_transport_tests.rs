use super::{Host, Terminal};
use crate::pty::{Spawn, TermEvent};
use crate::pty_host::{discovery, engine, runtime, server::Server, wire::*};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

struct Fixture {
    root: PathBuf,
    server: Arc<Server>,
    serving: tokio::task::JoinHandle<anyhow::Result<()>>,
    manifest: discovery::Manifest,
}

impl Fixture {
    fn new(timeout: Duration) -> Self {
        let root =
            PathBuf::from("/tmp").join(format!("thf5-{}", runtime::new_id().unwrap().as_str()));
        crate::fixture_cleanup::create_fixture_dirs(&root).unwrap();
        let identity = HostIdentity {
            machine: Id::new("machine").unwrap(),
            host: Id::new("host").unwrap(),
        };
        let runtime = runtime::Runtime::for_test(identity, &root.join("host"), timeout).unwrap();
        runtime
            .retain_fixture_owner(crate::fixture_cleanup::FixtureRoot::new(root.clone()).unwrap());
        runtime::private_write(&runtime.directory, "credential", |file| {
            use std::io::Write;
            file.write_all(discovery::credential()?.expose().as_bytes())?;
            Ok(())
        })
        .unwrap();
        let server = Server::bind(runtime).unwrap();
        let manifest = discovery::read_manifest(&server.runtime.directory).unwrap();
        let running = server.clone();
        let serving = tokio::spawn(async move { running.serve().await });
        Self {
            root,
            server,
            serving,
            manifest,
        }
    }

    fn connect(&self) -> Arc<Host> {
        Host::connect(self.manifest.clone()).unwrap()
    }

    fn create(
        &self,
        host: &Arc<Host>,
        kind: TerminalKind,
        tenant: &str,
        script: &str,
        on_exit: impl FnOnce(i32) + Send + 'static,
    ) -> Arc<Terminal> {
        host.create(
            kind,
            Owner {
                tenant: Id::new(tenant).unwrap(),
                workspace: Id::new("root").unwrap(),
            },
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), script.into()],
                cwd: &self.root,
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            Arc::default(),
            on_exit,
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.serving.abort();
        for info in self.server.runtime.list() {
            if let Ok(slot) = self.server.runtime.slot(&info.target) {
                if let Some(engine) = slot.live() {
                    engine.force_stop();
                }
            }
        }
    }
}

async fn until(mut condition: impl FnMut() -> bool) {
    crate::test_wait::timeout(async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

async fn visible(term: &Terminal, text: &str) {
    until(|| term.lines(100).join("\n").contains(text)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checkpoint_cursor_is_explicit_and_crafted_output_cannot_spoof_it() {
    const CRAFTED: &[u8] = b"\x1b_TreadleCheckpointHistory;999999\x1b\\";
    let fixture = Fixture::new(engine::ORPHAN_IDLE);
    let host = fixture.connect();
    let term = fixture.create(
        &host,
        TerminalKind::Shell,
        "tenant",
        "stty -echo; printf READY; while IFS= read -r line; do printf '\\033_TreadleCheckpointHistory;999999\\033\\\\'; printf '%s' \"$line\"; done",
        |_| {},
    );
    visible(&term, "READY").await;
    let ((checkpoint, _, _, mut tail), before) = term.presentation_history().unwrap();
    assert!(before.is_some());
    assert!(
        !checkpoint
            .windows(CRAFTED.len())
            .any(|part| part == CRAFTED)
    );
    let copied = bytes::Bytes::copy_from_slice(&checkpoint);
    assert_eq!(copied, checkpoint);
    let length = checkpoint.len();
    drop(checkpoint);
    drop(copied);
    let ((_, _, _, _), replacement_before) = term.presentation_history().unwrap();
    let (TermEvent::Data(_), queued_before) = tail.recv_with_history().await.unwrap() else {
        panic!("replacement checkpoint");
    };
    assert_eq!(queued_before, replacement_before);
    let super::Backend::Hosted(hosted) = &term.backend else {
        unreachable!()
    };
    for _ in 0..256 {
        hosted
            .tx
            .send(TermEvent::Data(bytes::Bytes::from(vec![b'x'; length])))
            .unwrap();
        let (_, cursor) = tail.recv_with_history().await.unwrap();
        assert_eq!(cursor, None);
    }
    hosted
        .tx
        .send(TermEvent::Data(bytes::Bytes::from_static(CRAFTED)))
        .unwrap();
    let (TermEvent::Data(crafted), cursor) = tail.recv_with_history().await.unwrap() else {
        panic!("crafted ordinary output");
    };
    assert_eq!(crafted.as_ref(), CRAFTED);
    assert_eq!(cursor, None);

    term.typed_input(b"ORDINARY_OUTPUT\n").unwrap();
    let mut output = Vec::new();
    crate::test_wait::timeout(async {
        loop {
            match tail.recv_with_history().await.unwrap() {
                (TermEvent::Data(bytes), cursor) => {
                    if bytes.windows(CRAFTED.len()).any(|part| part == CRAFTED) {
                        assert_eq!(cursor, None);
                    }
                    if cursor.is_none() {
                        output.extend_from_slice(&bytes);
                    }
                    if output
                        .windows(b"ORDINARY_OUTPUT".len())
                        .any(|part| part == b"ORDINARY_OUTPUT")
                    {
                        break;
                    }
                }
                (TermEvent::Exit, _) => panic!("child exited before ordinary output"),
            }
        }
    })
    .await
    .unwrap();
    assert!(
        output.windows(CRAFTED.len()).any(|part| part == CRAFTED),
        "crafted child bytes reached the ordinary output path"
    );
    term.kill_and_wait().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facade_reconnect_keeps_pause_title_pid_and_generation_and_fences_the_old_controller() {
    let fixture = Fixture::new(engine::ORPHAN_IDLE);
    let first = fixture.connect();
    let old_exits = Arc::new(AtomicUsize::new(0));
    let count = old_exits.clone();
    let old = fixture.create(&first, TerminalKind::Agent, "tenant-a",
        r#"stty -echo; printf '\033]2;Hosted tab\007READY'; while IFS= read -r line; do printf '\r\n[%s]' "$line"; done"#,
        move |_| { count.fetch_add(1, Ordering::Relaxed); });
    let run = fixture.create(
        &first,
        TerminalKind::Run,
        "tenant-b",
        "printf READY; exec sleep 30",
        |_| {},
    );
    visible(&old, "READY").await;
    old.typed_input_at(b"first\n", 0).unwrap();
    visible(&old, "[first]").await;
    old.pause().unwrap();
    let identity = old.hosted_info().unwrap();
    let other = run.hosted_info().unwrap();
    assert_ne!(identity.target.terminal, other.target.terminal);
    assert_ne!(identity.target.run, other.target.run);
    assert_ne!(identity.owner.tenant, other.owner.tenant);
    assert_eq!(identity.owner.workspace, other.owner.workspace);

    let next = fixture.connect();
    let info = next
        .list()
        .unwrap()
        .into_iter()
        .find(|info| info.target == identity.target)
        .unwrap();
    let new_exits = Arc::new(AtomicUsize::new(0));
    let count = new_exits.clone();
    let restored = next
        .reattach(info, Arc::default(), move |_| {
            count.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
    assert_eq!(restored.pid(), Some(identity.pid));
    assert_eq!(restored.size(), (27, 91));
    assert!(restored.paused());
    assert_eq!(restored.chat_title().as_deref(), Some("Hosted tab"));
    assert_eq!(restored.input_generation(), 1);
    let _ = restored.subscribe_at(60, 17).unwrap();
    assert!(restored.paused());
    assert_eq!(restored.size(), (27, 91));
    assert_eq!(restored.input_generation(), 1);
    until(|| old.transport_error().is_some()).await;
    assert!(old.exit_code().is_none());
    assert!(old.typed_input(b"old-controller\n").is_err());
    assert_eq!(old_exits.load(Ordering::Relaxed), 0);
    restored.resume().unwrap();
    assert!(restored.typed_input_at(b"stale\n", 0).is_err());
    restored.typed_input_at(b"second\n", 1).unwrap();
    visible(&restored, "[second]").await;
    assert!(!restored.lines(100).join("\n").contains("[stale]"));
    assert_eq!(restored.input_generation(), 2);
    assert_eq!(restored.pid(), Some(identity.pid));
    restored.kill_and_wait().await;
    until(|| new_exits.load(Ordering::Relaxed) == 1).await;
    assert_eq!(old_exits.load(Ordering::Relaxed), 0);
    restored.acknowledge_exit().unwrap();
    next.request(Command::Kill {
        target: other.target.clone(),
    })
    .unwrap();
    let closed = next
        .list()
        .unwrap()
        .into_iter()
        .find(|info| info.target == other.target)
        .unwrap();
    next.acknowledge(&closed).unwrap();
    assert!(next.list().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lagged_viewer_gets_a_fresh_checkpoint_and_live_tail_without_replaying_input() {
    let fixture = Fixture::new(engine::ORPHAN_IDLE);
    let host = fixture.connect();
    let term = fixture.create(
        &host,
        TerminalKind::Shell,
        "tenant",
        r#"stty -echo; printf READY; while IFS= read -r line; do printf '\r\n%s' "$line"; done"#,
        |_| {},
    );
    visible(&term, "READY").await;
    let pid = term.pid();
    let (_, _, mut slow) = term.subscribe();
    for n in 0..512 {
        let label = format!("ROW_{n:04}");
        term.typed_input(format!("{label}\n").as_bytes()).unwrap();
        visible(&term, &label).await;
        if slow.len() > 128 {
            break;
        }
    }
    assert!(
        slow.len() > 128,
        "the real PTY stream must overrun the slow viewer"
    );
    assert!(matches!(
        slow.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
    ));
    let generation = term.input_generation();
    let (frame, canonical, _, mut tail) = term.presentation().unwrap();
    let mut viewer = crate::terminal_screen::new(canonical.rows.get(), canonical.cols.get(), 1000);
    viewer.vt_write(&frame);
    assert_eq!(
        crate::terminal_screen::read(&viewer, 100, 0).lines,
        term.lines(100)
    );
    assert_eq!(term.input_generation(), generation);
    term.typed_input_at(b"AFTER_LAG\n", generation).unwrap();
    crate::test_wait::timeout(async {
        while !crate::terminal_screen::text(&viewer).contains("AFTER_LAG") {
            match tail.recv().await.unwrap() {
                TermEvent::Data(bytes) => viewer.vt_write(&bytes),
                TermEvent::Exit => panic!("child exited while recovering a viewer"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(term.pid(), pid);
    assert_eq!(term.input_generation(), generation + 1);
    assert!(term.transport_error().is_none());
    term.kill_and_wait().await;
    term.acknowledge_exit().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosted_unicode_images_and_both_buffers_survive_passive_fitting_and_live_tail() {
    let fixture = Fixture::new(engine::ORPHAN_IDLE);
    let host = fixture.connect();
    let term = fixture.create(&host, TerminalKind::Shell, "tenant",
        r#"stty -echo; printf 'PRIMARY 界👩‍💻\033[?1049h\033[?2004h\033[2;4HALTERNATE\033[4;5H\033_Ga=T,f=32,s=1,v=1,i=7,p=2,c=3,r=2,z=-1,C=1,q=2;/wAA/w==\033\\\033[8;1HREADY\007\033]52;c;aGk=\007'; read go; printf '\033[?1049l\r\nTAIL'; exec sleep 30"#, |_| {});
    visible(&term, "READY").await;
    let original = term.read_screen(100, 0);
    assert_eq!(original.images.len(), 1);
    assert!(original.bracketed_paste);
    let pid = term.pid();
    let (fitted, _, _) = term.subscribe_at(60, 17).unwrap();
    assert!(!fitted.contains(&7));
    assert!(!fitted.windows(4).any(|bytes| bytes == b"\x1b]52"));
    let mut small = crate::terminal_screen::new(17, 60, 1000);
    small.resize(60, 17, 8, 16).unwrap();
    small.vt_write(&fitted);
    assert!(crate::terminal_screen::text(&small).contains("ALTERNATE"));
    assert_eq!(crate::terminal_images::placements(&small).unwrap().len(), 1);
    assert!(crate::terminal_screen::read(&small, 100, 0).bracketed_paste);
    assert_eq!(term.pid(), pid);
    assert_eq!(term.size(), (27, 91));
    assert_eq!(term.input_generation(), 0);
    let (frame, canonical, _, mut tail) = term.presentation().unwrap();
    let mut viewer = crate::terminal_screen::new(canonical.rows.get(), canonical.cols.get(), 1000);
    viewer
        .resize(canonical.cols.get(), canonical.rows.get(), 8, 16)
        .unwrap();
    viewer.vt_write(&frame);
    term.typed_input_at(b"finish\n", 0).unwrap();
    crate::test_wait::timeout(async {
        while !crate::terminal_screen::text(&viewer).contains("TAIL") {
            match tail.recv().await.unwrap() {
                TermEvent::Data(bytes) => viewer.vt_write(&bytes),
                TermEvent::Exit => panic!("child exited before its tail"),
            }
        }
    })
    .await
    .unwrap();
    assert!(crate::terminal_screen::text(&viewer).contains("PRIMARY 界👩‍💻"));
    let shown = crate::terminal_screen::read(&viewer, 100, 0);
    let live = term.read_screen(100, 0);
    assert_eq!(shown.lines, live.lines);
    assert_eq!(
        (shown.cursor.row, shown.cursor.col),
        (live.cursor.row, live.cursor.col)
    );
    assert!(!shown.modes.alternate_screen);
    term.kill_and_wait().await;
    term.acknowledge_exit().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn orphan_close_reattaches_as_closed_and_remains_readable_after_the_host_incarnation_dies() {
    let mut fixture = Fixture::new(Duration::from_millis(150));
    let host = fixture.connect();
    let term = fixture.create(
        &host,
        TerminalKind::Shell,
        "tenant",
        "printf QUIET; exec sleep 30",
        |_| {},
    );
    visible(&term, "QUIET").await;
    let identity = term.hosted_info().unwrap();
    drop(term);
    drop(host);
    until(|| {
        fixture
            .server
            .runtime
            .slot(&identity.target)
            .unwrap()
            .live()
            .is_none()
    })
    .await;
    let next = fixture.connect();
    let info = next
        .list()
        .unwrap()
        .into_iter()
        .find(|info| info.target == identity.target)
        .unwrap();
    assert_eq!(
        info.exit.as_ref().unwrap().reason,
        CloseReason::ClosedWhenIdle
    );
    let closed = next.reattach(info.clone(), Arc::default(), |_| {}).unwrap();
    assert!(closed.closed_when_idle());
    assert_eq!(closed.pid(), None);
    assert!(closed.lines(100).join("\n").contains("QUIET"));
    assert!(closed.typed_input(b"do-not-restart\n").is_err());
    assert_eq!(next.list().unwrap().len(), 1);
    drop(closed);
    drop(next);
    fixture.serving.abort();
    // Model a retired incarnation whose PID now belongs to another process.
    // The closure itself was produced by the real shortened orphan timer above.
    fixture.manifest.process_start = Some("retired-incarnation".into());
    runtime::private_write(&fixture.server.runtime.directory, "host.json", |file| {
        serde_json::to_writer(file, &fixture.manifest)?;
        Ok(())
    })
    .unwrap();
    let offline = Host::closed(fixture.manifest.clone()).unwrap();
    let receipt = discovery::read_info(&fixture.manifest, &identity.target.terminal).unwrap();
    let saved = offline
        .reattach(receipt.clone(), Arc::default(), |_| {})
        .unwrap();
    assert!(saved.closed_when_idle());
    assert!(saved.lines(100).join("\n").contains("QUIET"));
    assert_eq!(saved.input_generation(), 0);
    let _ = saved.subscribe_at(60, 17).unwrap();
    let checkpoint = fixture
        .server
        .runtime
        .directory
        .join(receipt.checkpoint.unwrap());
    assert!(checkpoint.exists());
    saved.acknowledge_exit().unwrap();
    assert!(!checkpoint.exists());
    assert!(discovery::read_info(&fixture.manifest, &identity.target.terminal).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_viewers_share_one_cut_and_receive_the_tail_while_input_keeps_moving() {
    let fixture = Fixture::new(engine::ORPHAN_IDLE);
    let host = fixture.connect();
    let term = fixture.create(&host, TerminalKind::Agent, "tenant",
        "stty -echo; printf READY; while IFS= read -r line; do printf '%s\\n' \"$line\" >> accepted; printf '\\r\\n%s' \"$line\"; done", |_| {});
    visible(&term, "READY").await;
    let super::Backend::Hosted(hosted) = &term.backend else {
        unreachable!()
    };
    let id = hosted.target().terminal;
    let gate = Arc::new(super::AttachGate::default());
    super::attach_gates()
        .lock()
        .unwrap()
        .insert(id.clone(), gate.clone());
    struct Release(Id, Arc<super::AttachGate>);
    impl Drop for Release {
        fn drop(&mut self) {
            super::attach_gates().lock().unwrap().remove(&self.0);
            self.1.release.notify_waiters();
            self.1.release.notify_one();
        }
    }
    let _release = Release(id, gate.clone());
    let mut answers = Vec::new();
    let (answer, receiver) = super::async_answer();
    host.calls
        .send(super::Call::Attach(hosted.clone(), answer))
        .unwrap();
    answers.push(receiver);
    crate::test_wait::timeout(gate.entered.notified())
        .await
        .unwrap();
    for _ in 0..2 {
        let (answer, receiver) = super::async_answer();
        host.calls
            .send(super::Call::Attach(hosted.clone(), answer))
            .unwrap();
        answers.push(receiver);
    }
    term.viewer_input_async(b"BUFFERED_TAIL\n".to_vec())
        .await
        .unwrap();
    crate::test_wait::timeout(gate.tail.notified())
        .await
        .unwrap();
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    gate.release.notify_one();
    let mut checkpoints = Vec::new();
    for answer in answers {
        let ((frame, grid, _, mut tail), _) = crate::test_wait::timeout(answer)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let mut display = crate::terminal_screen::new(grid.rows.get(), grid.cols.get(), 1000);
        display.vt_write(&frame);
        crate::test_wait::timeout(async {
            while !crate::terminal_screen::text(&display).contains("BUFFERED_TAIL") {
                if let TermEvent::Data(bytes) = tail.recv().await.unwrap() {
                    display.vt_write(&bytes);
                }
            }
        })
        .await
        .unwrap();
        checkpoints.push(frame);
    }
    // The retained frames share the single completed allocation; no viewer
    // causes another checkpoint while that same cut is being published.
    assert!(
        checkpoints
            .iter()
            .all(|frame| frame.as_ptr() == checkpoints[0].as_ptr())
    );
    assert_eq!(gate.calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        std::fs::read(fixture.root.join("accepted")).unwrap(),
        b"BUFFERED_TAIL\n"
    );
    term.kill_and_wait().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fixture_root_outlives_a_pending_runtime_writer_and_is_removed_afterward() {
    let fixture = Fixture::new(engine::ORPHAN_IDLE);
    let root = fixture.root.clone();
    let pending = fixture.server.runtime.clone();
    drop(fixture);
    assert!(
        root.exists(),
        "pending runtime work retains its fixture root"
    );
    runtime::private_write(&pending.directory, "late-writer", |file| {
        use std::io::Write;
        file.write_all(b"last pending write")?;
        Ok(())
    })
    .unwrap();
    drop(pending);
    until(|| !root.exists()).await;
}
