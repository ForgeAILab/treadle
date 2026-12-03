#[allow(dead_code)]
#[path = "../../src/test_wait.rs"]
mod test_wait;
use gpui_cn::terminal::{
    Engine, EngineOptions, FrameSink, FrameSource, StartOptions, StreamEvent, StreamSource,
};
use std::time::{Duration, Instant};

fn check_replies(cases: &[(&[u8], &[u8])]) {
    let (source, peer) = StreamSource::new();
    let (sink, _wake) = FrameSink::new();
    let handle = Box::new(Engine::new(source, EngineOptions::default()))
        .start(sink, StartOptions::default())
        .unwrap();
    for &(query, expected) in cases {
        // DSR marks completion even when a denied query produces no reply.
        peer.output(&[query, b"\x1b[5n"].concat());
        let deadline = test_wait::deadline();
        let mut reply = Vec::new();
        while !reply.ends_with(b"\x1b[0n") {
            assert!(Instant::now() < deadline, "query {query:?}: {reply:?}");
            if let Ok(StreamEvent::Input(bytes)) = peer.events().try_recv() {
                reply.extend_from_slice(&bytes);
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(reply, [expected, b"\x1b[0n"].concat(), "query {query:?}");
    }
    handle.close();
}

#[test]
fn osc_52_clipboard_reads_stay_denied_for_both_terminators() {
    check_replies(&[(b"\x1b]52;c;?\x07", b""), (b"\x1b]52;c;?\x1b\\", b"")]);
}

#[test]
fn kitty_keyboard_negotiation_and_terminal_identity_answer_queries() {
    check_replies(&[
        (b"\x1b[?u", b"\x1b[?0u"),
        (b"\x1b[>1u\x1b[?u", b"\x1b[?1u"),
        (b"\x1b[<u\x1b[?u", b"\x1b[?0u"),
        (b"\x1b[>0q", b"\x1bP>|gpui-cn 0.8.0\x1b\\"),
    ]);
}
