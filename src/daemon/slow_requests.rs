use super::Shared;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use std::time::{Duration, Instant};

pub(super) async fn log_slow_request(
    State(app): State<Shared>,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let route = request.uri().path().to_owned();
    let started = Instant::now();
    let response = next.run(request).await;
    let elapsed = started.elapsed();
    if elapsed > Duration::from_secs(1) {
        let line = format!(
            "slow HTTP {method} {route} duration_ms={} status={}",
            elapsed.as_millis(),
            response.status().as_u16()
        );
        let path = app.dot.join("daemon.log");
        let written =
            tokio::task::spawn_blocking(move || super::log_file::append(&path, &line)).await;
        if let Ok(Err(error)) = written {
            eprintln!("couldn't log slow HTTP request: {error}");
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, middleware, routing::get};
    use std::sync::Arc;

    #[tokio::test]
    async fn slow_handlers_log_the_route_and_duration_and_fast_handlers_do_not() {
        let dir = super::super::test_support::TestDir::new();
        let mut app = super::super::test_support::app();
        Arc::get_mut(&mut app).unwrap().dot = dir.0.clone();
        let router = Router::new()
            .route("/fast", get(|| async { "ok" }))
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(1100)).await;
                    "ok"
                }),
            )
            .layer(middleware::from_fn_with_state(app, log_slow_request));
        let (_socket_dir, listener) = super::super::test_support::socket_listener();
        let http = reqwest::Client::builder()
            .unix_socket(listener.local_addr().unwrap().as_pathname().unwrap())
            .build()
            .unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        assert!(
            http.get("http://localhost/fast")
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        assert!(!dir.0.join("daemon.log").exists());
        assert!(
            http.get("http://localhost/slow?ignored=query")
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        server.abort();
        let log = std::fs::read_to_string(dir.0.join("daemon.log")).unwrap();
        assert!(log.contains("slow HTTP GET /slow duration_ms="));
        assert_eq!(log.lines().count(), 1);
        let (stamp, rest) = log.split_once(' ').unwrap();
        assert_eq!(stamp.len(), 29, "a local ISO timestamp: {stamp}");
        assert!(stamp.starts_with("20") && stamp.contains('T'));
        assert!(rest.starts_with("slow HTTP GET /slow duration_ms="));
        assert!(log.contains("status=200"));
        assert!(!log.contains("/fast"));
        assert!(!log.contains("ignored=query"));
    }
}
