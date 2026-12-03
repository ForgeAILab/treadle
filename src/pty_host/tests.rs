use super::{codec, control::*, wire::*};
use serde_json::json;
use std::io;
use std::num::{NonZeroU16, NonZeroU64};
use tokio::io::{AsyncWriteExt, duplex};

fn id(value: &str) -> Id {
    Id::new(value).unwrap()
}

fn number(value: u64) -> NonZeroU64 {
    NonZeroU64::new(value).unwrap()
}

fn host() -> HostIdentity {
    HostIdentity {
        machine: id("machine"),
        host: id("host-a"),
    }
}

fn target() -> Target {
    Target {
        terminal: id("terminal-a"),
        run: id("run-a"),
    }
}

fn grid() -> Grid {
    Grid {
        rows: NonZeroU16::new(27).unwrap(),
        cols: NonZeroU16::new(91).unwrap(),
    }
}

fn context(sequence: u64) -> CommandContext {
    CommandContext {
        host: host(),
        server: id("server-a"),
        epoch: number(1),
        sequence: number(sequence),
    }
}

fn input(sequence: u64) -> InputHeader {
    InputHeader {
        context: context(sequence),
        target: target(),
        source: InputSource::Human,
        expected_generation: None,
    }
}

fn hello() -> Hello {
    Hello {
        expected_host: host(),
        server: id("server-a"),
        compatibility: Compatibility::v1(),
        credential: Credential::new("a".repeat(64)).unwrap(),
    }
}

fn checkpoint(bytes: u64) -> Checkpoint {
    Checkpoint {
        id: id("checkpoint-a"),
        target: target(),
        cut: 12,
        grid: grid(),
        bytes: number(bytes),
    }
}

fn part(offset: u64) -> CheckpointHeader {
    CheckpointHeader {
        checkpoint: id("checkpoint-a"),
        target: target(),
        offset,
    }
}

fn raw_control(value: serde_json::Value) -> Vec<u8> {
    let json = serde_json::to_vec(&value).unwrap();
    let mut bytes = ((json.len() + 1) as u32).to_be_bytes().to_vec();
    bytes.push(1);
    bytes.extend(json);
    bytes
}

async fn decoded(bytes: &[u8]) -> io::Result<Option<Frame>> {
    codec::read(&mut &bytes[..]).await
}

#[tokio::test]
async fn framing_round_trips_control_and_binary_data_at_every_split() {
    let frames = [
        Frame::Control(Control::Hello(hello())),
        Frame::Input(input(1), b"\0\xff\x1b[200~\nhello\x1b[201~".to_vec()),
        Frame::Output(
            OutputHeader {
                target: target(),
                sequence: 13,
            },
            "a界\0\x1b[6n".as_bytes().to_vec(),
        ),
        Frame::Checkpoint(part(0), b"\x1bc\x1b[?1049hcheckpoint".to_vec()),
    ];
    for frame in frames {
        let encoded = codec::encode(&frame).unwrap();
        for split in 0..=encoded.len() {
            let (mut reader, mut writer) = duplex(19);
            let bytes = encoded.clone();
            let sender = tokio::spawn(async move {
                writer.write_all(&bytes[..split]).await.unwrap();
                tokio::task::yield_now().await;
                writer.write_all(&bytes[split..]).await.unwrap();
                writer.shutdown().await.unwrap();
            });
            let actual = codec::read(&mut reader).await.unwrap().unwrap();
            assert_eq!(codec::encode(&actual).unwrap(), encoded, "split {split}");
            assert!(codec::read(&mut reader).await.unwrap().is_none());
            sender.await.unwrap();
        }
    }
}

#[tokio::test]
async fn v1_input_fixture_locks_the_prefix_tag_header_and_payload_contract() {
    let fixture: Vec<u8> = include_str!("fixtures/v1-input.hex")
        .split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect();
    let Frame::Input(header, bytes) = decoded(&fixture).await.unwrap().unwrap() else {
        panic!("V1 input fixture");
    };
    assert_eq!(header, input(1));
    assert_eq!(bytes, b"echo once\n");
    assert_eq!(
        codec::encode(&Frame::Input(header, bytes)).unwrap(),
        fixture
    );
}

#[tokio::test]
async fn writer_and_reader_preserve_coalesced_frame_boundaries() {
    let (mut reader, mut writer) = duplex(32);
    let sender = tokio::spawn(async move {
        for sequence in 1..=4 {
            codec::write(
                &mut writer,
                &Frame::Input(input(sequence), vec![sequence as u8]),
            )
            .await
            .unwrap();
        }
        writer.shutdown().await.unwrap();
    });
    for sequence in 1..=4 {
        let Frame::Input(header, bytes) = codec::read(&mut reader).await.unwrap().unwrap() else {
            panic!("input frame")
        };
        assert_eq!(header.context.sequence.get(), sequence);
        assert_eq!(bytes, [sequence as u8]);
    }
    assert!(codec::read(&mut reader).await.unwrap().is_none());
    sender.await.unwrap();
}

#[tokio::test]
async fn clean_eof_is_distinct_from_every_truncated_frame_boundary() {
    assert!(decoded(b"").await.unwrap().is_none());
    let bytes = codec::encode(&Frame::Input(input(1), b"payload".to_vec())).unwrap();
    for length in 1..bytes.len() {
        assert_eq!(
            decoded(&bytes[..length]).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof,
            "length {length}"
        );
    }
}

#[tokio::test]
async fn invalid_lengths_are_rejected_without_waiting_for_a_body() {
    for length in [0, MAX_FRAME_BYTES as u32 + 1, u32::MAX] {
        let (mut reader, mut writer) = duplex(4);
        writer.write_all(&length.to_be_bytes()).await.unwrap();
        let result = crate::test_wait::timeout(codec::read(&mut reader))
            .await
            .unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    for bytes in [
        vec![0, 0, 0, 1, 255],
        vec![0, 0, 0, 1, 1],
        vec![0, 0, 0, 5, 2, 0, 0, 0, 0],
        vec![0, 0, 0, 5, 3, 0, 0, 16, 1],
        vec![0, 0, 0, 6, 4, 0, 0, 0, 2, b'{'],
    ] {
        assert_eq!(
            decoded(&bytes).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[tokio::test]
async fn byte_frame_limit_is_inclusive_and_oversized_encoding_never_writes() {
    let header = OutputHeader {
        target: target(),
        sequence: 1,
    };
    let overhead = 1 + 4 + serde_json::to_vec(&header).unwrap().len();
    let frame = Frame::Output(header.clone(), vec![42; MAX_FRAME_BYTES - overhead]);
    let encoded = codec::encode(&frame).unwrap();
    assert_eq!(encoded.len(), MAX_FRAME_BYTES + 4);
    assert_eq!(
        codec::encode(&decoded(&encoded).await.unwrap().unwrap()).unwrap(),
        encoded
    );
    let oversized = Frame::Output(header, vec![42; MAX_FRAME_BYTES - overhead + 1]);
    assert_eq!(
        codec::encode(&oversized).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("oversized".into(), json!("x".repeat(MAX_FRAME_BYTES)));
    let control = Frame::Control(Control::Request(Request {
        context: context(1),
        command: Command::Configure { settings: fields },
    }));
    let (mut reader, mut writer) = duplex(8);
    assert_eq!(
        codec::write(&mut writer, &control)
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    writer.shutdown().await.unwrap();
    assert!(codec::read(&mut reader).await.unwrap().is_none());
}

#[tokio::test]
async fn optional_fields_are_ignored_but_unknown_operations_and_invalid_identities_fail() {
    let mut value = serde_json::to_value(Control::Hello(hello())).unwrap();
    value["future_optional"] = json!({"anything":true});
    value["body"]["compatibility"]["future_optional"] = json!(10);
    let Frame::Control(Control::Hello(actual)) =
        decoded(&raw_control(value)).await.unwrap().unwrap()
    else {
        panic!("hello")
    };
    assert_eq!(actual.server, id("server-a"));
    for value in [
        json!({"type":"future_required_operation","body":{}}),
        json!({"type":"request","body":{"context":context(1),"command":{"op":"future_required_operation"}}}),
        json!({"type":"request","body":{"context":context(1),"command":{"op":"resize","target":target(),"grid":{"rows":0,"cols":80}}}}),
    ] {
        assert_eq!(
            decoded(&raw_control(value)).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    for value in ["", "../host", "host\0", "host name", &"x".repeat(129)] {
        assert!(Id::new(value).is_err());
        assert!(serde_json::from_value::<Id>(json!(value)).is_err());
    }
    assert!(
        serde_json::from_value::<CommandContext>(
            json!({"host":host(),"server":"server-a","epoch":0,"sequence":1})
        )
        .is_err()
    );
}

#[test]
fn launch_validation_and_debug_output_do_not_expose_credentials_or_input() {
    let mut launch = Launch {
        program: "/bin/sh".into(),
        args: vec!["-l".into()],
        cwd: "/tmp".into(),
        env: vec![],
        grid: grid(),
    };
    assert!(launch.validate().is_ok());
    launch.env.push(("BAD=KEY".into(), "value".into()));
    assert!(launch.validate().is_err());
    launch.env.clear();
    launch.cwd = "relative".into();
    assert!(launch.validate().is_err());
    assert!(!format!("{:?}", hello()).contains(&"a".repeat(64)));
    assert!(
        !format!("{:?}", Frame::Input(input(1), b"private input".to_vec()))
            .contains("private input")
    );
    assert!(Credential::new("bad".into()).is_err());
}

#[test]
fn a_new_server_negotiates_with_a_v1_host_and_ignores_optional_capabilities() {
    let mut server = Compatibility::v1();
    server.versions = vec![
        VersionRange {
            major: 2,
            min_minor: 0,
            max_minor: 3,
        },
        VersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 4,
        },
    ];
    server.supported.insert("future-optional".into());
    let host = Compatibility::v1();
    let selected = negotiate(&server, &host).unwrap();
    assert_eq!(selected.version, Version { major: 1, minor: 0 });
    assert!(!selected.capabilities.contains("future-optional"));
    let mut future_host = host.clone();
    future_host.versions = vec![VersionRange {
        major: 1,
        min_minor: 2,
        max_minor: 3,
    }];
    assert_eq!(
        negotiate(&server, &future_host).unwrap().version,
        Version { major: 1, minor: 3 }
    );
    assert_eq!(negotiate(&host, &future_host), Err(Reject::NoCommonVersion));
}

#[test]
fn required_capabilities_on_either_side_and_bad_ranges_prevent_negotiation() {
    let host = Compatibility::v1();
    let mut newer = host.clone();
    newer.supported.insert("new-required".into());
    newer.required.insert("new-required".into());
    assert_eq!(
        negotiate(&newer, &host),
        Err(Reject::MissingCapability("new-required".into()))
    );
    assert_eq!(
        negotiate(&host, &newer),
        Err(Reject::MissingCapability("new-required".into()))
    );
    let mut incompatible = host.clone();
    incompatible.versions[0].major = 2;
    assert_eq!(
        negotiate(&host, &incompatible),
        Err(Reject::NoCommonVersion)
    );
    for versions in [
        vec![],
        vec![VersionRange {
            major: 1,
            min_minor: 2,
            max_minor: 1,
        }],
        vec![host.versions[0]; 17],
    ] {
        incompatible.versions = versions;
        assert_eq!(negotiate(&host, &incompatible), Err(Reject::InvalidOffer));
    }
    incompatible = host.clone();
    incompatible.required.insert("not-advertised".into());
    assert_eq!(negotiate(&host, &incompatible), Err(Reject::InvalidOffer));
}

#[test]
fn welcome_must_match_the_expected_host_controller_offer_and_required_features() {
    let hello = hello();
    let welcome = Welcome {
        host: host(),
        build_id: "old-build".into(),
        server: hello.server.clone(),
        epoch: number(1),
        negotiated: negotiate(&hello.compatibility, &Compatibility::v1()).unwrap(),
    };
    validate_welcome(&hello, &welcome).unwrap();
    let mut wrong = welcome.clone();
    wrong.host.host = id("other-host");
    assert_eq!(validate_welcome(&hello, &wrong), Err(Reject::HostMismatch));
    wrong = welcome.clone();
    wrong.server = id("other-server");
    assert_eq!(
        validate_welcome(&hello, &wrong),
        Err(Reject::ControllerMismatch)
    );
    wrong = welcome.clone();
    wrong.negotiated.version.minor = 1;
    assert_eq!(
        validate_welcome(&hello, &wrong),
        Err(Reject::NoCommonVersion)
    );
    wrong = welcome.clone();
    wrong.negotiated.capabilities.insert("unoffered".into());
    assert_eq!(validate_welcome(&hello, &wrong), Err(Reject::InvalidOffer));
    wrong = welcome;
    wrong.negotiated.capabilities.remove("input-receipts-v1");
    assert_eq!(
        validate_welcome(&hello, &wrong),
        Err(Reject::MissingCapability("input-receipts-v1".into()))
    );
}

#[test]
fn controller_fences_old_hosts_servers_epochs_and_out_of_order_commands() {
    let mut controller = Controller::new(host(), id("server-a"), number(1));
    let mut wrong = context(1);
    wrong.host.machine = id("other-machine");
    assert_eq!(controller.admit(&wrong), Err(Reject::HostMismatch));
    wrong = context(1);
    wrong.server = id("server-b");
    assert_eq!(controller.admit(&wrong), Err(Reject::ControllerMismatch));
    wrong = context(1);
    wrong.epoch = number(2);
    assert_eq!(controller.admit(&wrong), Err(Reject::EpochMismatch));
    assert_eq!(
        controller.admit(&context(2)),
        Err(Reject::CommandGap {
            expected: 1,
            received: 2
        })
    );
    assert_eq!(controller.admit(&context(1)), Ok(Admission::New));
    assert_eq!(controller.admit(&context(1)), Ok(Admission::Duplicate));
    assert_eq!(controller.admit(&context(2)), Ok(Admission::New));
    assert_eq!(
        controller.fence(id("server-b"), number(1)),
        Err(Reject::NonIncreasingEpoch)
    );
    controller.fence(id("server-b"), number(2)).unwrap();
    assert_eq!(
        controller.admit(&context(3)),
        Err(Reject::ControllerMismatch)
    );
    let mut next = context(1);
    next.server = id("server-b");
    next.epoch = number(2);
    assert_eq!(controller.admit(&next), Ok(Admission::New));
}

#[test]
fn lost_acknowledgements_and_partial_writes_never_replay_input() {
    let mut ledger = InputLedger::new(target(), number(1), 0);
    let mut written = Vec::new();
    let first = ledger
        .apply(&input(1), b"first\n", |bytes| {
            written.extend(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(first.outcome, InputOutcome::Applied);
    assert_eq!(
        ledger
            .apply(&input(1), b"first\n", |_| panic!("duplicate write"))
            .unwrap(),
        first
    );
    let uncertain = ledger
        .apply(&input(2), b"second\n", |bytes| {
            written.extend_from_slice(&bytes[..2]);
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "partial write"))
        })
        .unwrap();
    assert_eq!(uncertain.outcome, InputOutcome::Uncertain);
    assert_eq!(uncertain.generation, 2);
    assert_eq!(
        ledger
            .apply(&input(2), b"second\n", |_| panic!("uncertain write replay"))
            .unwrap(),
        uncertain
    );
    assert_eq!(written, b"first\nse");
    assert_eq!(
        ledger
            .apply(&input(2), b"different", |_| panic!("reused operation"))
            .unwrap_err(),
        Reject::OperationReused
    );
}

#[tokio::test]
async fn decoded_input_cannot_bypass_controller_identity_or_reuse_a_key_on_another_terminal() {
    let mut controller = Controller::new(host(), id("server-a"), number(1));
    let mut first = InputLedger::new(target(), number(1), 0);
    let other_target = Target {
        terminal: id("terminal-b"),
        run: id("run-b"),
    };
    let mut other = InputLedger::new(other_target.clone(), number(1), 0);
    let wire = codec::encode(&Frame::Input(input(1), b"once".to_vec())).unwrap();
    let Frame::Input(header, bytes) = decoded(&wire).await.unwrap().unwrap() else {
        panic!("input")
    };
    let mut written = Vec::new();
    let applied = controller
        .input(&mut first, &header, &bytes, |bytes| {
            written.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        controller
            .input(&mut first, &header, &bytes, |_| panic!("duplicate input"))
            .unwrap(),
        applied
    );
    let mut reused = header.clone();
    reused.target = other_target;
    assert_eq!(
        controller
            .input(&mut other, &reused, &bytes, |_| panic!(
                "cross-terminal replay"
            ))
            .unwrap_err(),
        Reject::ReceiptExpired
    );
    assert_eq!(other.generation(), 0);
    let mut impostor = input(2);
    impostor.context.server = id("other-server");
    assert_eq!(
        controller
            .input(&mut first, &impostor, b"bad", |_| panic!(
                "unowned controller"
            ))
            .unwrap_err(),
        Reject::ControllerMismatch
    );
    let mut next = input(2);
    next.expected_generation = Some(1);
    controller
        .input(&mut first, &next, b"next", |bytes| {
            written.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
    controller.fence(id("server-b"), number(2)).unwrap();
    first.fence(number(2)).unwrap();
    assert_eq!(
        controller
            .input(&mut first, &next, b"next", |_| panic!(
                "old connection replay"
            ))
            .unwrap_err(),
        Reject::ControllerMismatch
    );
    assert_eq!(written, b"oncenext");
    assert_eq!(first.generation(), 2);
}

#[test]
fn receipt_eviction_keeps_the_high_watermark_without_retaining_input_bytes() {
    let mut ledger = InputLedger::new(target(), number(1), 0);
    for sequence in 1..=RECEIPTS_RETAINED as u64 + 1 {
        ledger.apply(&input(sequence), b"same", |_| Ok(())).unwrap();
    }
    assert_eq!(
        ledger
            .apply(&input(1), b"same", |_| panic!("expired write replay"))
            .unwrap_err(),
        Reject::ReceiptExpired
    );
    assert_eq!(
        ledger
            .lookup(&input(RECEIPTS_RETAINED as u64 + 1), b"same")
            .unwrap()
            .outcome,
        InputOutcome::Applied
    );
    assert_eq!(ledger.generation(), RECEIPTS_RETAINED as u64 + 1);
}

#[test]
fn generation_run_and_epoch_checks_precede_writes_and_empty_input_does_not_advance() {
    let mut ledger = InputLedger::new(target(), number(1), 7);
    let mut header = input(1);
    header.expected_generation = Some(6);
    assert_eq!(
        ledger
            .apply(&header, b"x", |_| panic!("stale generation write"))
            .unwrap_err(),
        Reject::GenerationMismatch {
            expected: 6,
            actual: 7
        }
    );
    header = input(1);
    header.target.run = id("old-run");
    assert_eq!(
        ledger
            .apply(&header, b"x", |_| panic!("old run write"))
            .unwrap_err(),
        Reject::TargetMismatch
    );
    header = input(1);
    header.context.epoch = number(2);
    assert_eq!(
        ledger
            .apply(&header, b"x", |_| panic!("unfenced epoch write"))
            .unwrap_err(),
        Reject::EpochMismatch
    );
    assert_eq!(
        ledger
            .apply(&input(1), b"", |_| panic!("empty write"))
            .unwrap()
            .generation,
        7
    );
    let mut header = input(2);
    header.source = InputSource::Automated;
    header.expected_generation = Some(7);
    ledger.apply(&header, b"automated", |_| Ok(())).unwrap();
    assert_eq!(ledger.generation(), 8);
    ledger.fence(number(2)).unwrap();
    assert_eq!(ledger.generation(), 8);
    assert_eq!(
        ledger
            .apply(&header, b"automated", |_| panic!("old epoch replay"))
            .unwrap_err(),
        Reject::EpochMismatch
    );
    header.context.epoch = number(2);
    header.context.sequence = number(1);
    header.expected_generation = Some(8);
    assert_eq!(
        ledger
            .apply(&header, b"new input", |_| Ok(()))
            .unwrap()
            .generation,
        9
    );
    let mut full = InputLedger::new(target(), number(1), u64::MAX);
    assert_eq!(
        full.apply(&input(1), b"x", |_| panic!("generation overflow write"))
            .unwrap_err(),
        Reject::CounterExhausted
    );
}

#[test]
fn a_write_that_unwinds_already_has_an_uncertain_receipt() {
    let mut ledger = InputLedger::new(target(), number(1), 0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ledger.apply(&input(1), b"once", |_| panic!("writer interrupted"))
    }));
    assert!(result.is_err());
    assert_eq!(
        ledger
            .apply(&input(1), b"once", |_| panic!("unwound write replay"))
            .unwrap()
            .outcome,
        InputOutcome::Uncertain
    );
    assert_eq!(ledger.generation(), 1);
}

#[test]
fn checkpoint_parts_and_tail_have_one_cut_without_allocating_the_declared_export() {
    let mut attach = Attachment::new(checkpoint(6)).unwrap();
    attach.part(&part(0), 2).unwrap();
    assert!(!attach.complete());
    attach.part(&part(2), 4).unwrap();
    assert!(attach.complete());
    attach.output(&target(), 13).unwrap();
    attach.output(&target(), 14).unwrap();
    assert_eq!(
        attach.output(&target(), 16),
        Err(Reject::OutputGap {
            expected: 15,
            received: 16
        })
    );
    assert_eq!(attach.output(&target(), 15), Err(Reject::AttachmentClosed));
    assert!(Attachment::new(checkpoint(MAX_CHECKPOINT_BYTES)).is_ok());
    assert!(matches!(
        Attachment::new(checkpoint(MAX_CHECKPOINT_BYTES + 1)),
        Err(Reject::CheckpointTooLarge)
    ));
}

#[test]
fn checkpoint_reordering_wrong_identity_duplicates_and_early_tail_require_a_new_attach() {
    let mut attach = Attachment::new(checkpoint(2)).unwrap();
    assert_eq!(
        attach.output(&target(), 13),
        Err(Reject::CheckpointIncomplete)
    );
    assert_eq!(attach.part(&part(0), 2), Err(Reject::AttachmentClosed));
    for (header, length) in [
        (part(1), 1),
        (
            CheckpointHeader {
                checkpoint: id("old-checkpoint"),
                ..part(0)
            },
            1,
        ),
        (
            CheckpointHeader {
                target: Target {
                    run: id("old-run"),
                    ..target()
                },
                ..part(0)
            },
            1,
        ),
        (part(0), 0),
        (part(0), 3),
    ] {
        let mut attach = Attachment::new(checkpoint(2)).unwrap();
        assert_eq!(attach.part(&header, length), Err(Reject::CheckpointOrder));
        assert_eq!(attach.part(&part(0), 2), Err(Reject::AttachmentClosed));
    }
    let mut attach = Attachment::new(checkpoint(2)).unwrap();
    attach.part(&part(0), 1).unwrap();
    assert_eq!(attach.part(&part(0), 1), Err(Reject::CheckpointOrder));
    let mut attach = Attachment::new(checkpoint(2)).unwrap();
    attach.part(&part(0), 2).unwrap();
    assert_eq!(
        attach.output(
            &Target {
                terminal: id("other"),
                ..target()
            },
            13
        ),
        Err(Reject::TargetMismatch)
    );
}

#[test]
fn checkpoint_part_count_and_output_sequence_overflow_are_bounded() {
    let mut attach = Attachment::new(checkpoint(MAX_CHECKPOINT_PARTS as u64 + 1)).unwrap();
    for offset in 0..MAX_CHECKPOINT_PARTS {
        attach.part(&part(offset as u64), 1).unwrap();
    }
    assert_eq!(
        attach.part(&part(MAX_CHECKPOINT_PARTS as u64), 1),
        Err(Reject::CheckpointOrder)
    );
    let mut checkpoint = checkpoint(1);
    checkpoint.cut = u64::MAX;
    let mut attach = Attachment::new(checkpoint).unwrap();
    attach.part(&part(0), 1).unwrap();
    assert_eq!(attach.output(&target(), 0), Err(Reject::CounterExhausted));
}

#[test]
fn idle_close_receipts_have_a_distinct_wire_reason_without_a_fabricated_exit_code() {
    let event = Control::Event(Event::Exit {
        target: target(),
        sequence: 13,
        code: None,
        signal: None,
        reason: CloseReason::ClosedWhenIdle,
    });
    let value = serde_json::to_value(event).unwrap();
    assert_eq!(value["body"]["reason"], "closed_when_idle");
    assert!(value["body"]["code"].is_null());
}

#[tokio::test]
async fn v1_core_operations_and_responses_have_stable_tagged_envelopes() {
    let commands = vec![
        Command::Create {
            nonce: id("create-once"),
            kind: TerminalKind::Agent,
            owner: Owner {
                tenant: id("project"),
                workspace: id("t793"),
            },
            launch: Launch {
                program: "/bin/sh".into(),
                args: vec!["-l".into()],
                cwd: "/tmp".into(),
                env: vec![("TERM".into(), "xterm-256color".into())],
                grid: grid(),
            },
        },
        Command::List,
        Command::Attach {
            target: target(),
            view: grid(),
        },
        Command::ReadScreen {
            target: target(),
            lines: 48,
            history: 100,
        },
        Command::Export {
            target: target(),
            view: grid(),
        },
        Command::Resize {
            target: target(),
            grid: grid(),
        },
        Command::Pause { target: target() },
        Command::Resume { target: target() },
        Command::Stop { target: target() },
        Command::Kill { target: target() },
        Command::Configure {
            settings: std::collections::BTreeMap::new(),
        },
        Command::BindSession {
            target: target(),
            conversation: Conversation {
                agent: "codex".into(),
                session: "known-conversation".into(),
            },
        },
        Command::AckExit {
            target: target(),
            sequence: 13,
        },
        Command::RetireWhenEmpty,
    ];
    let mut controls: Vec<_> = commands
        .into_iter()
        .map(|command| {
            Control::Request(Request {
                context: context(1),
                command,
            })
        })
        .collect();
    controls.extend([
        Control::Welcome(Welcome {
            host: host(),
            build_id: "host-v1".into(),
            server: id("server-a"),
            epoch: number(1),
            negotiated: negotiate(&Compatibility::v1(), &Compatibility::v1()).unwrap(),
        }),
        Control::Reply(Reply::Ok {
            key: context(1).key(),
            data: json!({"optional_future_value":10}),
        }),
        Control::Reply(Reply::Error {
            key: context(1).key(),
            code: "receipt_expired".into(),
            detail: None,
        }),
        Control::Reply(Reply::Input {
            key: context(1).key(),
            receipt: InputReceipt {
                key: context(1).key(),
                generation: 1,
                outcome: InputOutcome::Uncertain,
            },
        }),
        Control::Checkpoint(checkpoint(20)),
        Control::Event(Event::Paused {
            target: target(),
            sequence: 13,
            paused: true,
        }),
    ]);
    for control in controls {
        let value = serde_json::to_value(&control).unwrap();
        let Frame::Control(actual) = decoded(&codec::encode(&Frame::Control(control)).unwrap())
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("control")
        };
        assert_eq!(serde_json::to_value(actual).unwrap(), value);
    }
    assert!(serde_json::from_value::<TerminalKind>(json!("check")).is_err());
}
