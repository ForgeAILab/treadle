use super::*;
use crate::daemon::merges::lock_tests::{agent, agent_mode, wait_for};
use crate::daemon::test_support::{TestDir, git_workspace};
use crate::merge::Checks;
use crate::workspace_status::CheckKind;
use tokio::io::AsyncWriteExt;

fn configure(app: &App, command: &str) {
    let mut config = app.reload_config();
    config.checks.max_parallel = 1;
    config.merge.check = Some(Checks::Command(command.into()));
    config.write_atomic(&app.config_file).unwrap();
}

fn connection(app: &Shared) -> (tokio::net::UnixStream, tokio::task::JoinHandle<()>) {
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let router = axum::Router::new()
        .route("/api/tasks/{id}/check", axum::routing::post(check_task))
        .with_state(app.clone());
    let serving = tokio::spawn(async move {
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(
                hyper_util::rt::TokioIo::new(server),
                hyper_util::service::TowerToHyperService::new(router),
            )
            .await;
    });
    (client, serving)
}

async fn request(app: &Shared) -> (tokio::net::UnixStream, tokio::task::JoinHandle<()>) {
    let (mut client, serving) = connection(app);
    client.write_all(b"POST /api/tasks/t1/check HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}")
        .await.unwrap();
    (client, serving)
}

async fn disconnect(client: tokio::net::UnixStream, serving: tokio::task::JoinHandle<()>) {
    drop(client);
    crate::test_wait::timeout(serving)
        .await
        .expect("HTTP connection detects the caller disconnect")
        .unwrap();
}

fn messages(app: &App) -> Vec<String> {
    let path = app
        .task("t1")
        .unwrap()
        .worktree
        .unwrap()
        .join(".treadle/messages");
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            (value["event"] == "text").then(|| value["value"].as_str().unwrap().to_owned())
        })
        .collect()
}

async fn told(app: &Shared) -> String {
    wait_for(|| {
        app.recent_tells
            .lock()
            .unwrap()
            .get("t1")
            .is_some_and(|tells| !tells.is_empty())
    })
    .await;
    let messages = messages(app);
    assert_eq!(
        messages.len(),
        1,
        "one tell for the entire run: {messages:?}"
    );
    assert_eq!(app.recent_tells.lock().unwrap()["t1"].len(), 1);
    assert_eq!(app.store.lock().unwrap().checks.len(), 1);
    messages[0].clone()
}

fn configure_focused(app: &App, run: &str, focused: &str) {
    let mut config = app.reload_config();
    config.checks.max_parallel = 1;
    config.merge.check = Some(Checks::Scoped(vec![crate::merge::Entry {
        paths: vec!["file.txt".into()],
        run: run.into(),
        focused: Some(focused.into()),
    }]));
    config.write_atomic(&app.config_file).unwrap();
}

fn start_step(app: &App) {
    app.with_task("t1", |task| {
        task.steps[0].status = StepStatus::InProgress;
        Ok(())
    })
    .unwrap();
}

fn runs(app: &App, name: &str) -> usize {
    let path = app
        .task("t1")
        .unwrap()
        .worktree
        .unwrap()
        .join(".treadle")
        .join(name);
    std::fs::read_to_string(path)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

/// Waiting slot tickets in line order, by the id after the project prefix.
fn waiting(app: &App) -> Vec<String> {
    slot_pool(app)
        .status()
        .unwrap()
        .positions
        .into_iter()
        .map(|(key, _)| key.rsplit('#').next().unwrap().to_owned())
        .collect()
}

/// A worker check request whose caller reads the response.
fn ask(app: &Shared, focused: bool) -> tokio::task::JoinHandle<CheckResponse> {
    let app = app.clone();
    tokio::spawn(async move {
        check_task_response(
            State(app),
            UrlPath("t1".into()),
            Json(CheckRequest {
                focused,
                ..CheckRequest::default()
            }),
        )
        .await
        .unwrap()
        .0
    })
}

async fn answered(request: tokio::task::JoinHandle<CheckResponse>) -> CheckResponse {
    crate::test_wait::timeout(request)
        .await
        .expect("the request answered")
        .unwrap()
}

/// Another project's waiting ticket, behind whatever is already in line.
fn other(app: &Shared) -> tokio::task::JoinHandle<crate::check_slots::Permit> {
    let app = app.clone();
    tokio::spawn(async move { check_slot(&app, "other", CheckKind::Worker).await.unwrap() })
}

/// Waits until no request for the task waits, runs or holds its check lock.
async fn finished(app: &Shared) {
    wait_for(|| {
        let status = slot_pool(app).status().unwrap();
        status.waiting == 0 && status.running == 0 && app.check_lock("t1").try_lock_owned().is_ok()
    })
    .await;
}

/// Asserts that no result tell was sent. Tells queue on the task's lifecycle
/// lock, and a wrong result tell queues within milliseconds of the result, so
/// a later tell that arrives alone proves none was sent.
async fn no_result_tell(app: &Shared) {
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let after = "After the check";
    let report = crate::daemon::tell::tell(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(crate::daemon::tell::Request {
            sender: None,
            text: after.into(),
            now: false,
            timeout: crate::test_wait::LIMIT.as_secs(),
        }),
    )
    .await
    .0;
    assert_eq!(
        report.state,
        crate::daemon::tell::DeliveryState::Delivered,
        "{report:?}"
    );
    wait_for(|| messages(app).last().is_some_and(|text| text == after)).await;
    assert_eq!(messages(app), [after]);
}

#[tokio::test]
async fn disconnected_waiting_caller_finishes_and_gets_one_failure_tell() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    let command =
        "echo 'test ServerTrustTests::testAppTransportSecurityUsesDefaults ... FAILED'; exit 1";
    configure(&app, command);
    let term = agent(&app, "t1").await;
    let slot = check_slot(&app, "holder", CheckKind::Worker).await.unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
    disconnect(client, serving).await;
    assert!(app.task("t1").unwrap().check.is_none());
    drop(slot);
    let text = told(&app).await;
    let report = app.task("t1").unwrap().check.unwrap();
    assert!(!report.passed());
    assert!(
        text.contains(&format!("Your treadle check failed: {command}")),
        "{text}"
    );
    assert!(text.contains("ServerTrustTests::testAppTransportSecurityUsesDefaults"));
    assert!(text.contains(&format!("Log: {}", report.log)), "{text}");
    assert!(text.ends_with("Fix it, then run treadle check again."));
    assert_eq!(
        std::fs::read_to_string(report.log)
            .unwrap()
            .matches("$ echo")
            .count(),
        2,
        "the ordinary failed-command retry still runs"
    );
    term.kill_and_wait().await;
}

#[tokio::test]
async fn disconnected_running_caller_gets_a_pass_tell_held_while_busy() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(
        &app,
        "touch .treadle/active; while [ ! -e .treadle/release ]; do sleep 0.02; done",
    );
    let term = agent_mode(&app, "t1", "busy").await;
    start_step(&app);
    app.agent_states.lock().unwrap().insert(
        "t1".into(),
        crate::monitor::HookState::new(crate::model::AgentState::Working, now_ms()),
    );
    let path = app.task("t1").unwrap().worktree.unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| path.join(".treadle/active").exists()).await;
    disconnect(client, serving).await;
    std::fs::write(path.join(".treadle/release"), "").unwrap();
    assert_eq!(
        told(&app).await,
        "Your treadle check passed (1 commands). Continue with your current step."
    );
    assert!(app.task("t1").unwrap().check.unwrap().passed());
    let pending = crate::daemon::tell::pending(&app, "t1", &term.read_screen(usize::MAX, 0));
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert!(pending[0].text.starts_with("Your treadle check passed"));
    term.kill_and_wait().await;
}

#[tokio::test]
async fn received_failure_or_pass_response_produces_no_tell() {
    for command in ["echo failed; exit 1", "true"] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(&app, command);
        let term = agent(&app, "t1").await;
        let (client, serving) = connection(&app);
        let (mut sender, client_connection) =
            hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(client))
                .await
                .unwrap();
        let client_connection = tokio::spawn(client_connection);
        let response = sender
            .send_request(
                axum::http::Request::post("/api/tasks/t1/check")
                    .header("Content-Type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let bytes = axum::body::to_bytes(Body::new(response.into_body()), usize::MAX)
            .await
            .unwrap();
        let response: CheckResponse = serde_json::from_slice(&bytes).unwrap();
        drop(sender);
        crate::test_wait::timeout(client_connection)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        crate::test_wait::timeout(serving).await.unwrap().unwrap();
        let report = response.report.unwrap();
        assert_eq!(report.passed(), command == "true");
        assert_eq!(app.task("t1").unwrap().check.unwrap().log, report.log);
        assert!(messages(&app).is_empty());
        assert!(app.recent_tells.lock().unwrap().is_empty());
        term.kill_and_wait().await;
    }
}

#[tokio::test]
async fn dropped_completed_response_still_tells_once() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "true");
    let term = agent(&app, "t1").await;
    start_step(&app);
    let response = check_task(
        State(app.clone()),
        UrlPath("t1".into()),
        Json(CheckRequest::default()),
    )
    .await
    .unwrap();
    assert!(app.recent_tells.lock().unwrap().is_empty());
    drop(response);
    assert!(told(&app).await.starts_with("Your treadle check passed"));
    term.kill_and_wait().await;
}

#[tokio::test]
async fn cancelled_disconnected_check_produces_no_tell() {
    for stop in [false, true] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(
            &app,
            "if [ -e .treadle/active ]; then exit 1; fi; touch .treadle/active; sleep 30",
        );
        let term = agent(&app, "t1").await;
        let path = app.task("t1").unwrap().worktree.unwrap();
        let (client, serving) = request(&app).await;
        wait_for(|| path.join(".treadle/active").exists()).await;
        disconnect(client, serving).await;
        let update = slot_pool(&app).close_admission().unwrap().unwrap();
        assert!(update.try_ready().unwrap().is_none());
        if stop {
            crate::daemon::lifecycle::stop_task_processes(&app, "t1").await;
        } else {
            let shell = app
                .shell_views("t1")
                .into_iter()
                .find(|shell| shell.check.is_some())
                .unwrap();
            app.shell_term(&shell.id).unwrap().write(b"\x03").unwrap();
        }
        wait_for(|| app.task("t1").unwrap().check.is_some()).await;
        wait_for(|| slot_pool(&app).status().unwrap().running == 0).await;
        let report = app.task("t1").unwrap().check.unwrap();
        assert!(!report.passed(), "stop={stop}: {report:?}");
        if !stop {
            assert!(report.entries.iter().any(|entry| entry.stopped));
            assert!(
                std::fs::read_to_string(&report.log)
                    .unwrap()
                    .contains("Stopped by the user")
            );
        }
        assert!(update.try_ready().unwrap().is_some());
        assert!(
            merge::proof(
                &app.store.lock().unwrap().checks,
                &report.tree,
                &report
                    .entries
                    .iter()
                    .map(|entry| entry.command.clone())
                    .collect::<Vec<_>>()
            )
            .is_none()
        );
        drop(update);
        let messages = messages(&app);
        assert!(
            messages
                .iter()
                .all(|text| !text.starts_with("Your treadle check")),
            "stop={stop}: {report:?}; {:?}",
            messages
        );
        assert!(app.recent_tells.lock().unwrap().is_empty());
        term.kill_and_wait().await;
    }
}

#[tokio::test]
async fn stopping_a_disconnected_slot_wait_releases_it_without_a_tell() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "true");
    let term = agent(&app, "t1").await;
    let slot = check_slot(&app, "holder", CheckKind::Worker).await.unwrap();
    let update = slot_pool(&app).close_admission().unwrap().unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
    disconnect(client, serving).await;
    app.with_run("t1", |run| run.stopped = true).unwrap();
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 0).await;
    wait_for(|| app.check_lock("t1").try_lock_owned().is_ok()).await;
    assert!(app.task("t1").unwrap().check.is_none());
    assert!(app.store.lock().unwrap().checks.is_empty());
    assert!(messages(&app).is_empty());
    assert!(app.recent_tells.lock().unwrap().is_empty());
    drop(slot);
    assert!(update.try_ready().unwrap().is_some());
    drop(update);
    term.kill_and_wait().await;
}

#[tokio::test]
async fn train_and_landing_checks_produce_no_result_tell() {
    for kind in [CheckKind::Train, CheckKind::Landing] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        configure(&app, "echo failed; exit 1");
        let term = agent(&app, "t1").await;
        let task = app.task("t1").unwrap();
        let _lock = app.check_lock("t1").lock_owned().await;
        let report = check_locked(
            &app,
            &task,
            &app.reload_config().merge,
            &["echo failed; exit 1".into()],
            kind,
        )
        .await
        .unwrap();
        assert!(!report.passed());
        assert!(messages(&app).is_empty());
        assert!(app.recent_tells.lock().unwrap().is_empty());
        term.kill_and_wait().await;
    }
}

#[tokio::test]
async fn a_disconnected_check_result_with_a_draft_is_saved_for_retry() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "true");
    let term = agent(&app, "t1").await;
    start_step(&app);
    term.typed_input(b"\x1b[200~someone else's draft\x1b[201~")
        .unwrap();
    wait_for(|| {
        crate::agent_message::MessageAdapter::new(crate::model::Agent::Codex)
            .unwrap()
            .composer(&term.read_screen(usize::MAX, 0))
            .is_some_and(|composer| !composer.empty)
    })
    .await;
    let slot = check_slot(&app, "holder", CheckKind::Worker).await.unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| slot_pool(&app).status().unwrap().waiting == 1).await;
    disconnect(client, serving).await;
    drop(slot);
    wait_for(|| !app.task("t1").unwrap().run.delivery_retries.is_empty()).await;
    assert_eq!(messages(&app), ["someone else's draft"]);
    let task = app.task("t1").unwrap();
    assert!(task.check.unwrap().passed());
    assert!(
        task.run.delivery_retries[0]
            .text
            .starts_with("Your treadle check passed")
    );
    term.kill_and_wait().await;
}

#[tokio::test]
async fn newest_waiting_request_replaces_older_ones_and_keeps_the_oldest_place() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure_focused(
        &app,
        "echo full >> .treadle/full-runs",
        "echo focused >> .treadle/focused-runs",
    );
    let term = agent(&app, "t1").await;
    let holder = check_slot(&app, "holder", CheckKind::Worker).await.unwrap();
    let first = ask(&app, false);
    wait_for(|| waiting(&app) == ["t1"]).await;
    let other = other(&app);
    wait_for(|| waiting(&app) == ["t1", "other"]).await;

    let second = ask(&app, false);
    let first = answered(first).await;
    assert!(first.replaced && first.report.is_none());
    assert_eq!(
        waiting(&app),
        ["t1", "other"],
        "the newer request kept the place"
    );

    let focused = ask(&app, true);
    wait_for(|| waiting(&app) == ["t1", "other", "t1"]).await;
    let newer_focused = ask(&app, true);
    assert!(answered(focused).await.replaced);
    assert!(
        !second.is_finished(),
        "a focused request never drops a waiting full one"
    );
    assert_eq!(waiting(&app), ["t1", "other", "t1"]);

    let third = ask(&app, false);
    assert!(answered(second).await.replaced);
    assert!(
        answered(newer_focused).await.replaced,
        "a full request replaces focused ones too"
    );
    assert_eq!(waiting(&app), ["t1", "other"]);

    drop(holder);
    let third = answered(third).await;
    assert!(!third.replaced);
    assert!(third.report.unwrap().passed());
    drop(crate::test_wait::timeout(other).await.unwrap().unwrap());
    assert_eq!(
        (runs(&app, "full-runs"), runs(&app, "focused-runs")),
        (1, 0)
    );
    assert_eq!(app.store.lock().unwrap().checks.len(), 1);
    no_result_tell(&app).await;
    term.kill_and_wait().await;
}

#[tokio::test]
async fn waiting_full_request_reuses_a_pass_recorded_while_it_waited() {
    for received in [true, false] {
        let dir = TestDir::new();
        let app = git_workspace(&dir).await;
        let command = "echo full >> .treadle/full-runs";
        configure(&app, command);
        let term = agent(&app, "t1").await;
        start_step(&app);
        let holder = check_slot(&app, "holder", CheckKind::Worker).await.unwrap();
        let (asked, raw) = if received {
            (Some(ask(&app, false)), None)
        } else {
            (None, Some(request(&app).await))
        };
        wait_for(|| waiting(&app) == ["t1"]).await;
        if let Some((client, serving)) = raw {
            disconnect(client, serving).await;
        }
        // Another check of the same tree and commands passes while the request waits.
        let checking_app = app.clone();
        let checking = tokio::spawn(async move {
            let task = checking_app.task("t1").unwrap();
            let config = checking_app.reload_config().merge;
            check(&checking_app, &task, &config, &[command.into()])
                .await
                .unwrap()
        });
        wait_for(|| waiting(&app) == ["t1", "t1"]).await;
        drop(holder);
        assert!(
            crate::test_wait::timeout(checking)
                .await
                .unwrap()
                .unwrap()
                .passed()
        );
        if let Some(asked) = asked {
            let response = answered(asked).await;
            assert!(response.reused.is_some(), "received={received}");
            assert!(response.report.unwrap().passed());
        }
        finished(&app).await;
        assert_eq!(
            runs(&app, "full-runs"),
            1,
            "received={received}: nothing ran again"
        );
        assert_eq!(app.store.lock().unwrap().checks.len(), 1, "no new result");
        let logs = std::fs::read_dir(app.dot.join("merges"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "log")
            })
            .count();
        assert_eq!(logs, 1, "no new check log");
        no_result_tell(&app).await;
        term.kill_and_wait().await;
    }
}

#[tokio::test]
async fn disconnected_pass_without_a_step_in_progress_sends_nothing() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(
        &app,
        "touch .treadle/active; while [ ! -e .treadle/release ]; do sleep 0.02; done",
    );
    let term = agent(&app, "t1").await;
    let path = app.task("t1").unwrap().worktree.unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| path.join(".treadle/active").exists()).await;
    disconnect(client, serving).await;
    std::fs::write(path.join(".treadle/release"), "").unwrap();
    wait_for(|| app.task("t1").unwrap().check.is_some()).await;
    finished(&app).await;
    assert!(app.task("t1").unwrap().check.unwrap().passed());
    no_result_tell(&app).await;
    term.kill_and_wait().await;
}

#[tokio::test]
async fn disconnected_failure_of_an_older_tree_sends_nothing() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(
        &app,
        "touch .treadle/active; while [ ! -e .treadle/release ]; do sleep 0.02; done; exit 1",
    );
    let term = agent(&app, "t1").await;
    start_step(&app);
    let path = app.task("t1").unwrap().worktree.unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| path.join(".treadle/active").exists()).await;
    disconnect(client, serving).await;
    super::queue::tests::commit(&path, "changed.txt", "changed while checking").await;
    std::fs::write(path.join(".treadle/release"), "").unwrap();
    wait_for(|| app.task("t1").unwrap().check.is_some()).await;
    finished(&app).await;
    assert!(!app.task("t1").unwrap().check.unwrap().passed());
    no_result_tell(&app).await;
    term.kill_and_wait().await;
}

#[tokio::test]
async fn disconnected_waiting_request_keeps_its_place_until_a_newer_one_replaces_it() {
    let dir = TestDir::new();
    let app = git_workspace(&dir).await;
    configure(&app, "echo full >> .treadle/full-runs");
    let term = agent(&app, "t1").await;
    start_step(&app);
    let holder = check_slot(&app, "holder", CheckKind::Worker).await.unwrap();
    let (client, serving) = request(&app).await;
    wait_for(|| waiting(&app) == ["t1"]).await;
    let other = other(&app);
    wait_for(|| waiting(&app) == ["t1", "other"]).await;
    disconnect(client, serving).await;
    assert_eq!(
        waiting(&app),
        ["t1", "other"],
        "a disconnect keeps the place"
    );
    let newer = ask(&app, false);
    drop(holder);
    let newer = answered(newer).await;
    assert!(!newer.replaced);
    assert!(newer.report.unwrap().passed());
    drop(crate::test_wait::timeout(other).await.unwrap().unwrap());
    finished(&app).await;
    assert_eq!(runs(&app, "full-runs"), 1, "the replaced request never ran");
    no_result_tell(&app).await;
    term.kill_and_wait().await;
}
