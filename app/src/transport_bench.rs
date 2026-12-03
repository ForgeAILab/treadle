//! Opt-in input-to-frame measurement against disposable real daemons.
use super::*;
use gpui_cn::terminal::input::KeyInput;
use gpui_cn::terminal::{
    Engine, EngineOptions, FrameSink, FrameSource, StartOptions, StreamSource, TerminalInput,
};

#[test]
#[ignore = "requires disposable daemons in TREADLE_BENCH_ENDPOINTS"]
fn input_to_frame_round_trip() {
    let endpoints: Vec<(String, String)> = serde_json::from_str(
        &std::env::var("TREADLE_BENCH_ENDPOINTS").expect("JSON label/URL pairs"),
    )
    .unwrap();
    for (label, url) in endpoints {
        let endpoint = Endpoint::parse(&url).unwrap();
        let _: State = request_json(&endpoint, "GET", "/api/state", None).unwrap();
        let shell: serde_json::Value = request_json(
            &endpoint,
            "POST",
            "/api/tasks/root/shells",
            Some(json!({"title":"Input latency", "cols":120,"rows":36})),
        )
        .unwrap();
        let id = shell["id"].as_str().unwrap().to_string();
        let _: serde_json::Value = request_json(
            &endpoint,
            "POST",
            &format!("/api/terminals/{id}/input"),
            Some(json!({"text":"stty raw -echo; printf 'RE%sDY' A; cat", "enter":true})),
        )
        .unwrap();
        let (source, peer) = StreamSource::new();
        let (sink, _wake) = FrameSink::new();
        let engine = Box::new(Engine::new(source, EngineOptions::default()))
            .start(sink.clone(), StartOptions::default())
            .unwrap();
        let viewport = Viewport::new(120, 36, 8, 16).unwrap();
        engine.resize(viewport);
        let stream = connect_shell(endpoint.clone(), id.clone(), peer);
        stream.send(viewport).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut previous = loop {
            assert!(Instant::now() < deadline, "{label}: no live shell frame");
            engine.request_frame();
            if let Some(frame) = sink.take() {
                let text = frame.frame.text();
                if text.contains("READY") {
                    break text;
                }
            }
            thread::sleep(Duration::from_micros(100));
        };
        thread::sleep(Duration::from_millis(400));
        let mut samples = Vec::new();
        for index in 0..220 {
            while let Some(frame) = sink.take() {
                previous = frame.frame.text();
            }
            let started = Instant::now();
            engine
                .input(TerminalInput::Key(KeyInput::new("a").with_text("a")))
                .unwrap();
            loop {
                assert!(
                    started.elapsed() < Duration::from_secs(3),
                    "{label}: input did not echo"
                );
                engine.request_frame();
                if let Some(frame) = sink.take() {
                    let text = frame.frame.text();
                    if text != previous {
                        previous = text;
                        break;
                    }
                }
                thread::sleep(Duration::from_micros(100));
            }
            if index >= 20 {
                samples.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "{label}: n={} p50={:.3}ms p95={:.3}ms",
            samples.len(),
            samples[99],
            samples[189]
        );
        engine.close();
        drop(stream);
        let _: serde_json::Value =
            request_json(&endpoint, "DELETE", &format!("/api/shells/{id}"), None).unwrap();
    }
}
