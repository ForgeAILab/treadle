use super::{client::Client, discovery, runtime::Runtime, server::Server, wire::*};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn id(s: &str) -> Id {
    Id::new(s).unwrap()
}
fn grid() -> Grid {
    Grid {
        rows: NonZeroU16::new(27).unwrap(),
        cols: NonZeroU16::new(91).unwrap(),
    }
}

struct Fixture {
    root: PathBuf,
    runtime: Arc<Runtime>,
    server: Arc<Server>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
    manifest: discovery::Manifest,
}
impl Fixture {
    fn new(timeout: Duration) -> Self {
        let root = PathBuf::from("/tmp").join(format!(
            "ths-{}",
            super::runtime::new_id().unwrap().as_str()
        ));
        crate::fixture_cleanup::create_fixture_dirs(&root).unwrap();
        let runtime = Runtime::for_test(
            HostIdentity {
                machine: id("machine"),
                host: id("host"),
            },
            &root.join("host"),
            timeout,
        )
        .unwrap();
        let credential = discovery::credential().unwrap();
        super::runtime::private_write(&runtime.directory, "credential", |file| {
            use std::io::Write;
            file.write_all(credential.expose().as_bytes())?;
            Ok(())
        })
        .unwrap();
        let server = Server::bind(runtime.clone()).unwrap();
        let manifest = discovery::read_manifest(&runtime.directory).unwrap();
        let serving = server.clone();
        let task = tokio::spawn(async move { serving.serve().await });
        Self {
            root,
            runtime,
            server,
            task,
            manifest,
        }
    }
    async fn client(&self, name: &str) -> Client {
        Client::connect(&self.manifest, id(name)).await.unwrap()
    }
    fn create(&self, nonce: &str, script: &str) -> Command {
        Command::Create {
            nonce: id(nonce),
            kind: TerminalKind::Shell,
            owner: Owner {
                tenant: id("project"),
                workspace: id("root"),
            },
            launch: Launch {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                cwd: self.root.clone(),
                env: vec![
                    ("PATH".into(), "/usr/bin:/bin".into()),
                    ("TERM".into(), "xterm-256color".into()),
                ],
                grid: grid(),
            },
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
        for info in self.runtime.list() {
            if let Ok(slot) = self.runtime.slot(&info.target) {
                if let Some(engine) = slot.live() {
                    engine.force_stop();
                }
            }
        }
        let _ = crate::fixture_cleanup::cleanup_fixture(&self.root);
    }
}

async fn until(mut check: impl FnMut() -> bool) {
    crate::test_wait::timeout(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn ready(client: &mut Client, target: &Target) {
    visible(client, target, "READY").await;
}

async fn visible(client: &mut Client, target: &Target, expected: &str) {
    crate::test_wait::timeout(async {
        loop {
            let value = client
                .request(Command::ReadScreen {
                    target: target.clone(),
                    lines: 100,
                    history: 0,
                })
                .await
                .unwrap();
            if value["view"]["screen"]["lines"]
                .to_string()
                .contains(expected)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn authenticated_reconnect_fences_the_old_server_without_restarting_its_child() {
    let fixture = Fixture::new(Duration::from_secs(3600));
    let mut first = fixture.client("server-a").await;
    let command = fixture.create("once", "printf READY; exec sleep 30");
    let info: super::runtime::Info =
        serde_json::from_value(first.request(command.clone()).await.unwrap()).unwrap();
    ready(&mut first, &info.target).await;
    first
        .request(Command::BindSession {
            target: info.target.clone(),
            conversation: Conversation {
                agent: "fake".into(),
                session: "conversation-a".into(),
            },
        })
        .await
        .unwrap();
    let mut second = fixture.client("server-b").await;
    assert!(second.welcome.epoch > first.welcome.epoch);
    let repeated: super::runtime::Info =
        serde_json::from_value(second.request(command).await.unwrap()).unwrap();
    assert_eq!(repeated.target, info.target);
    assert_eq!(repeated.pid, info.pid);
    assert_eq!(repeated.conversation.unwrap().session, "conversation-a");
    assert!(first.request(Command::List).await.is_err());
    assert!(
        fixture
            .runtime
            .slot(&info.target)
            .unwrap()
            .info()
            .exit
            .is_none()
    );
    fixture.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn rejected_credentials_and_versions_do_not_take_over_the_current_controller() {
    let fixture = Fixture::new(Duration::from_secs(3600));
    let mut current = fixture.client("current").await;
    let original = current.welcome.epoch;
    assert!(
        Client::connect_with(
            &fixture.manifest,
            id("bad-token"),
            Credential::new("b".repeat(64)).unwrap(),
            Compatibility::v1()
        )
        .await
        .is_err()
    );
    let mut unsupported = Compatibility::v1();
    unsupported.versions[0].major = 2;
    assert!(
        Client::connect_with(
            &fixture.manifest,
            id("bad-version"),
            discovery::read_credential(&fixture.runtime.directory).unwrap(),
            unsupported
        )
        .await
        .is_err()
    );
    current.request(Command::List).await.unwrap();
    assert_eq!(current.welcome.epoch, original);
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&fixture.manifest.socket)
                .unwrap()
                .permissions()
        ) & 0o777,
        0o600
    );
}

#[tokio::test]
async fn a_second_checkpoint_replaces_the_subscription_and_discards_older_buffered_output() {
    let fixture = Fixture::new(Duration::from_secs(3600));
    let mut client = fixture.client("server").await;
    let info: super::runtime::Info = serde_json::from_value(
        client
            .request(fixture.create(
                "stream",
                "stty -echo; printf READY; while IFS= read -r line; do printf '%s' \"$line\"; done",
            ))
            .await
            .unwrap(),
    )
    .unwrap();
    ready(&mut client, &info.target).await;
    client.attach(info.target.clone(), grid()).await.unwrap();
    client
        .input(
            info.target.clone(),
            InputSource::Human,
            Some(0),
            b"old\n".to_vec(),
        )
        .await
        .unwrap();
    visible(&mut client, &info.target, "old").await;
    let mut small = grid();
    small.cols = NonZeroU16::new(40).unwrap();
    let snapshot = client.attach(info.target.clone(), small).await.unwrap();
    assert_eq!(snapshot.checkpoint.grid, small);
    assert_eq!(
        fixture.runtime.slot(&info.target).unwrap().info().grid,
        grid()
    );
    client
        .input(
            info.target.clone(),
            InputSource::Human,
            Some(1),
            b"new\n".to_vec(),
        )
        .await
        .unwrap();
    let frame = crate::test_wait::timeout(client.next_event())
        .await
        .unwrap()
        .unwrap();
    let Frame::Output(header, bytes) = frame else {
        panic!("live output")
    };
    assert!(header.sequence > snapshot.checkpoint.cut);
    assert!(bytes.windows(3).any(|s| s == b"new"));
    fixture.runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn disconnected_idle_close_is_reconciled_as_closed_with_a_saved_screen() {
    let fixture = Fixture::new(Duration::from_millis(150));
    let mut client = fixture.client("first").await;
    let info: super::runtime::Info = serde_json::from_value(
        client
            .request(fixture.create("quiet", "printf READY; exec sleep 30"))
            .await
            .unwrap(),
    )
    .unwrap();
    ready(&mut client, &info.target).await;
    drop(client);
    until(|| fixture.runtime.slot(&info.target).unwrap().live().is_none()).await;
    let mut next = fixture.client("next").await;
    let saved = next.attach(info.target.clone(), grid()).await.unwrap();
    assert_eq!(saved.info.exit.unwrap().reason, CloseReason::ClosedWhenIdle);
    let mut display = crate::terminal_screen::new(27, 91, 0);
    display.vt_write(&saved.bytes);
    assert!(crate::terminal_screen::text(&display).contains("READY"));
    assert_eq!(
        Runtime::saved_records(&fixture.runtime.directory).unwrap()[0].target,
        info.target
    );
}

#[tokio::test]
async fn post_exit_mode_and_settings_commands_preserve_the_final_ack_sequence() {
    let fixture = Fixture::new(Duration::from_secs(3600));
    let mut client = fixture.client("server").await;
    let info: super::runtime::Info = serde_json::from_value(
        client
            .request(fixture.create(
                "final-sequence",
                "stty -echo; printf READY; read go; printf FINAL; exit 23",
            ))
            .await
            .unwrap(),
    )
    .unwrap();
    ready(&mut client, &info.target).await;
    let engine = fixture.runtime.slot(&info.target).unwrap().live().unwrap();
    client.attach_canonical(info.target.clone()).await.unwrap();
    client
        .input(
            info.target.clone(),
            InputSource::Human,
            Some(0),
            b"go\n".to_vec(),
        )
        .await
        .unwrap();
    until(|| engine.status().exit.is_some()).await;
    let final_state = engine.status();
    assert_eq!(final_state.exit.as_ref().unwrap().code, Some(23));
    for _ in 0..3 {
        // The retained engine also covers the interval before the runtime sweep
        // releases it, when a late command used to append after Exit.
        engine.reset_modes();
        engine.configure(Default::default()).unwrap();
        assert!(engine.pause().is_err());
        engine.resume().unwrap();
        assert!(engine.resize(grid()).is_err());
        assert_eq!(engine.status().sequence, final_state.sequence);
        let result = client
            .request(Command::ResetModes {
                target: info.target.clone(),
            })
            .await
            .unwrap();
        assert_eq!(result["sequence"], final_state.sequence);
    }
    let saved = client.attach_canonical(info.target.clone()).await.unwrap();
    assert_eq!(saved.checkpoint.cut, final_state.sequence);
    assert_eq!(saved.info.exit.unwrap().code, Some(23));
    let mut viewer = crate::terminal_screen::new(27, 91, 100);
    viewer.vt_write(&saved.bytes);
    assert!(crate::terminal_screen::text(&viewer).contains("FINAL"));
    client
        .request(Command::AckExit {
            target: info.target.clone(),
            sequence: final_state.sequence,
        })
        .await
        .unwrap();
    assert!(fixture.runtime.list().is_empty());
}
