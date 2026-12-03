use crate::daemon::{ApiError, machine::log_file, test_support};
use axum::{Router, extract::Request, http::StatusCode, routing::get};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;
use tower::ServiceExt;

#[test]
fn panic_handler_child() {
    if std::env::var_os("TREADLE_TEST_PANIC_EXIT").is_none() {
        return;
    }
    log_file::install();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let app = test_support::app();
        app.store.lock().unwrap().tasks.push(test_support::task());
        let router = Router::new().route(
            "/panic",
            get(move || {
                let app = app.clone();
                async move {
                    app.with_task("t1", |_| -> std::result::Result<(), ApiError> {
                        panic!("request handler panic with store held")
                    })
                    .unwrap();
                    "unreachable"
                }
            }),
        );
        let _ = router
            .oneshot(
                Request::builder()
                    .uri("/panic")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await;
    });
}

#[test]
fn a_request_panic_exits_the_server_after_flushing_the_log() {
    let dir = test_support::TestDir::new();
    let log = dir.0.join("server.log");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "daemon::merges::server_tests::panic_handler_child",
            "--nocapture",
        ])
        .env("TREADLE_TEST_PANIC_EXIT", "1")
        .env("TMPDIR", &dir.0)
        .stderr(std::fs::File::create(&log).unwrap())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(101));
    let log = std::fs::read_to_string(log).unwrap();
    assert!(
        log.contains("request handler panic with store held"),
        "{log}"
    );
    assert!(log.contains("server exit: panic"), "{log}");
    let exit: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.0.join("last-exit.json")).unwrap()).unwrap();
    assert_eq!(exit["reason"], "panic");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forty_long_polls_leave_state_responsive() {
    const STATE_RESPONSE_TIMEOUT: Duration = Duration::from_secs(1);
    let entered = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let router = Router::new()
        .route("/api/state", get(|| async { "ready" }))
        .fallback({
            let entered = entered.clone();
            let release = release.clone();
            move || {
                let entered = entered.clone();
                let release = release.clone();
                async move {
                    entered.fetch_add(1, Ordering::SeqCst);
                    while !release.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    "done"
                }
            }
        });
    async fn handle(router: Router, request: Request) -> axum::response::Response {
        crate::pty::Host::request_work(false, async move { router.oneshot(request).await.unwrap() })
            .await
    }
    let request = |method: &str, uri: &str| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header("x-treadle-project", "project")
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let mut polls = Vec::new();
    for index in 0..40 {
        let router = router.clone();
        let (method, uri) = [
            ("POST", "/api/tasks/t1/dispatch"),
            ("POST", "/api/tasks/t1/review"),
            ("GET", "/api/terminals/t1/screen"),
            ("POST", "/api/tasks/t1/check"),
        ][index % 4];
        let request = request(method, uri);
        polls.push(tokio::spawn(handle(router, request)));
    }
    let all_waiting = crate::test_wait::timeout(async {
        while entered.load(Ordering::SeqCst) < 40 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    // test-wait: state must answer within one second while forty polls remain held.
    let response = tokio::time::timeout(
        STATE_RESPONSE_TIMEOUT,
        handle(router, request("GET", "/api/state")),
    )
    .await;
    release.store(true, Ordering::SeqCst);
    for poll in polls {
        poll.await.unwrap();
    }
    assert!(all_waiting.is_ok(), "all forty polls must reach their wait");
    assert_eq!(
        response.expect("state was starved by long polls").status(),
        StatusCode::OK
    );
}
