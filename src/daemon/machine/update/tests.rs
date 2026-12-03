use super::*;
use crate::daemon::test_support;

fn machine(apps: &[Shared], directory: &Path) -> Machine {
    let peers = apps
        .first()
        .map(|app| app.machine_peers.clone())
        .unwrap_or_default();
    for app in apps {
        peers.lock().unwrap().push(Arc::downgrade(app));
    }
    Arc::new(Server {
        remote: Arc::new(remote::Gateway::load(directory).unwrap()),
        tenants: Default::default(),
        socket: directory.join("machine.sock"),
        access: None,
        with_root: false,
        restore: true,
        registry: directory.join("projects.json"),
        projects: tokio::sync::watch::Sender::new(Vec::new()),
        peers,
        native_profiles: Default::default(),
        opening: Default::default(),
        no_lease: true,
        lease: Mutex::new(lease::Lease::new(Some(Duration::from_secs(60)))),
        started_at: now_ms(),
        quit: Default::default(),
        exit: Default::default(),
        stopping: Default::default(),
    })
}

async fn tenant(server: &Server, app: Shared) {
    server.tenants.lock().await.insert(
        crate::transport::project_id(&app.repo),
        Tenant {
            app,
            router: Router::new(),
        },
    );
}

fn agent(app: &Shared, directory: &Path) -> (Arc<Host>, Arc<Terminal>) {
    let host = Host::fixture(&directory.join("pty-hosts")).unwrap();
    bind_agent(app, directory, host)
}

fn bind_agent(app: &Shared, directory: &Path, host: Arc<Host>) -> (Arc<Host>, Arc<Terminal>) {
    bind_command(app, directory, host, "printf READY; exec sleep 120")
}

fn bind_command(
    app: &Shared,
    directory: &Path,
    host: Arc<Host>,
    command: &str,
) -> (Arc<Host>, Arc<Terminal>) {
    let term = host
        .create(
            TerminalKind::Agent,
            app.host_owner(ROOT).unwrap(),
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &["-c".into(), command.into()],
                cwd: directory,
                env: &[],
                cols: 40,
                rows: 8,
            },
            app.terminal_settings.clone(),
            |_| {},
        )
        .unwrap();
    let info = term.hosted_info().unwrap();
    app.root.lock().unwrap().run.hosted = Some(crate::model::HostedRun {
        directory: host.manifest.directory.clone(),
        machine: host.manifest.identity.machine.as_str().into(),
        host: host.manifest.identity.host.as_str().into(),
        nonce: info.nonce.as_str().into(),
        target: Some((
            info.target.terminal.as_str().into(),
            info.target.run.as_str().into(),
        )),
        closed_when_idle: false,
    });
    app.terms.lock().unwrap().insert(ROOT.into(), term.clone());
    (host, term)
}

async fn external_host(
    directory: &Path,
    timeout: Duration,
) -> (
    Arc<crate::pty_host::server::Server>,
    tokio::task::JoinHandle<()>,
    Arc<Host>,
) {
    let identity = HostIdentity {
        machine: Id::new("machine").unwrap(),
        host: runtime::new_id().unwrap(),
    };
    let runtime = runtime::Runtime::for_test(
        identity.clone(),
        &directory.join("pty-hosts").join(identity.host.as_str()),
        timeout,
    )
    .unwrap();
    runtime::private_write(&runtime.directory, "credential", |file| {
        use std::io::Write;
        file.write_all(
            crate::pty_host::discovery::credential()?
                .expose()
                .as_bytes(),
        )?;
        Ok(())
    })
    .unwrap();
    let server = crate::pty_host::server::Server::bind(runtime).unwrap();
    let serving = tokio::spawn({
        let server = server.clone();
        async move {
            server.serve().await.unwrap();
        }
    });
    let host =
        Host::shared(crate::pty_host::discovery::read_manifest(&server.runtime.directory).unwrap())
            .unwrap();
    (server, serving, host)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_launch_and_crash_before_or_after_ack_keep_the_same_child_and_transaction() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let source = machine(&[app.clone()], &dir.0);
    tenant(&source, app.clone()).await;
    let (host_server, serving, host) = external_host(&dir.0, Duration::from_millis(80)).await;
    let (host, term) = bind_command(
        &app,
        &dir.0,
        host,
        "while :; do printf 'HEARTBEAT\\r\\n'; sleep 0.01; done",
    );
    let pid = term.pid();
    let token = crate::pty_host::discovery::process_start(pid.unwrap());
    let id = source.prepare_update().await.unwrap().handoff_id.unwrap();
    let input = std::thread::spawn({
        let term = term.clone();
        move || term.typed_input(b"UNSENT\r")
    });
    detach(State(source.clone()), UrlPath(id.clone()))
        .await
        .unwrap();
    assert!(source.detach_update(&format!("update handoff {id}")));
    source.release_update();
    assert!(input.join().unwrap().is_err());
    let cut = host_server.runtime.list()[0].sequence;
    crate::test_wait::timeout(async {
        while host_server.runtime.list()[0].sequence < cut + 20 {
            assert!(host_server.runtime.list()[0].exit.is_none());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // No replacement has launched. A detached controller cannot stop the host child.
    assert!(host.request(Command::List).is_err());
    assert!(host_server.runtime.list()[0].exit.is_none());
    assert_eq!(
        crate::pty_host::discovery::process_start(pid.unwrap()),
        token
    );
    let replacement = machine(&[], &dir.0);
    replacement.load_update().unwrap();
    assert_eq!(
        replacement.lease_exit_reason(60, false),
        format!("update handoff {id}")
    );
    assert_eq!(
        replacement.lease_exit_reason(60, true),
        "no app for 1 min and nothing running"
    );
    replacement.attach_update_hosts().unwrap();
    app.terms.lock().unwrap().clear();
    crate::daemon::restore::reconcile_hosts(&app).await.unwrap();
    tenant(&replacement, app.clone()).await;
    assert_eq!(
        replacement.finish_attachment().await.unwrap().phase,
        "attaching"
    );
    assert_eq!(app.term(ROOT).unwrap().pid(), pid);
    assert_eq!(app.term(ROOT).unwrap().input_generation(), 0);
    // An attach attempt that crashes before acknowledgement leaves the one-use record pending.
    let pending: Record = crate::transport::read_private_json(&record_path(&replacement))
        .unwrap()
        .unwrap();
    assert_eq!(pending.phase, "detached");
    assert_eq!(pending.id, id);
    let completed = acknowledge(State(replacement.clone()), UrlPath(id.clone()))
        .await
        .unwrap()
        .0;
    assert_eq!(completed.phase, "complete");
    assert_eq!(
        acknowledge(State(replacement.clone()), UrlPath(id.clone()))
            .await
            .unwrap()
            .0
            .phase,
        "complete"
    );
    let restarted = machine(&[], &dir.0);
    restarted.load_update().unwrap();
    assert_eq!(
        restarted.lease_exit_reason(60, false),
        "no app for 1 min and nothing running"
    );
    restarted.attach_update_hosts().unwrap();
    tenant(&restarted, app.clone()).await;
    assert_eq!(
        restarted.finish_attachment().await.unwrap().phase,
        "complete"
    );
    assert_eq!(app.term(ROOT).unwrap().pid(), pid);
    app.term(ROOT).unwrap().kill_and_wait().await;
    host_server.runtime.shutdown().await.unwrap();
    serving.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orphan_idle_close_is_a_durable_detail_and_never_a_fabricated_host_loss_exit() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let source = machine(&[app.clone()], &dir.0);
    tenant(&source, app.clone()).await;
    let (host_server, serving, host) = external_host(&dir.0, Duration::from_millis(80)).await;
    let (_host, term) = bind_agent(&app, &dir.0, host);
    crate::test_wait::timeout(async {
        while !term.lines(10).join("\n").contains("READY") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    term.pause().unwrap();
    let id = source.prepare_update().await.unwrap().handoff_id.unwrap();
    detach(State(source.clone()), UrlPath(id.clone()))
        .await
        .unwrap();
    assert!(source.detach_update(&format!("update handoff {id}")));
    source.release_update();
    crate::test_wait::timeout(async {
        while host_server.runtime.list()[0].exit.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let replacement = machine(&[], &dir.0);
    replacement.load_update().unwrap();
    replacement.attach_update_hosts().unwrap();
    app.terms.lock().unwrap().clear();
    crate::daemon::restore::reconcile_hosts(&app).await.unwrap();
    tenant(&replacement, app.clone()).await;
    let observed = replacement.finish_attachment().await.unwrap();
    assert_eq!(observed.closed_when_idle.len(), 1);
    assert_eq!(
        observed.closed_when_idle[0].exit.as_ref().unwrap().reason,
        CloseReason::ClosedWhenIdle
    );
    assert!(!app.run(ROOT).unwrap().resume_on_launch);
    assert!(
        app.term(ROOT).is_none(),
        "an acknowledged idle close has no live host facade"
    );
    assert_eq!(observed.closed_when_idle[0].generation, 0);
    assert!(
        app.snapshots.lock().unwrap()[ROOT]
            .lines(10)
            .join("\n")
            .contains("READY")
    );
    assert!(
        host_server.runtime.list().is_empty(),
        "durably saved idle close must be acknowledged before wake"
    );
    host_server.runtime.shutdown().await.unwrap();
    serving.abort();
}

#[tokio::test]
async fn checks_in_another_tenant_hold_admission_until_drain_and_cancellation_reopens_it() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let other = test_support::app();
    let server = machine(&[app.clone(), other.clone()], &dir.0);
    tenant(&server, app).await;
    tenant(&server, other).await;
    let pool = crate::check_slots::Pool::fixture(dir.0.join("check-slots"));
    let permit = pool.acquire("other-tenant".into(), 1, false).await.unwrap();
    let waiting = server.prepare_update().await.unwrap();
    assert_eq!(waiting.phase, "waiting_checks");
    assert!(pool.close_admission().unwrap().is_none());
    let id = waiting.handoff_id.unwrap();
    assert!(
        detach(State(server.clone()), UrlPath(id.clone()))
            .await
            .is_err()
    );
    drop(permit);
    let prepared = server.prepare_update().await.unwrap();
    assert_eq!(prepared.handoff_id.as_deref(), Some(id.as_str()));
    assert_eq!(prepared.phase, "prepared");
    cancel(State(server.clone()), UrlPath(id)).await.unwrap();
    assert!(pool.close_admission().unwrap().is_some());
}

#[tokio::test]
async fn a_queued_http_check_does_not_deadlock_the_update_write_gate() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    server
        .peers
        .update
        .ready
        .store(true, std::sync::atomic::Ordering::Release);
    let pool = crate::check_slots::Pool::fixture(dir.0.join("check-slots"));
    let active = pool.acquire("active".into(), 1, false).await.unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let router = Router::new().route(
        "/api/tasks/t1/check",
        post({
            let pool = pool.clone();
            let entered = entered.clone();
            let ran = ran.clone();
            move || {
                let pool = pool.clone();
                let entered = entered.clone();
                let ran = ran.clone();
                async move {
                    entered.notify_one();
                    let _permit = pool.acquire("queued".into(), 1, false).await.unwrap();
                    ran.store(true, std::sync::atomic::Ordering::Release);
                    StatusCode::OK
                }
            }
        }),
    );
    let project = crate::transport::project_id(&app.repo);
    server
        .tenants
        .lock()
        .await
        .insert(project.clone(), Tenant { app, router });
    assert_eq!(
        server.prepare_update().await.unwrap().phase,
        "waiting_checks"
    );
    let queued = tokio::spawn(super::super::route(
        State(server.clone()),
        axum::http::Request::builder()
            .method("POST")
            .uri("/api/tasks/t1/check")
            .header("x-treadle-project", project)
            .body(axum::body::Body::empty())
            .unwrap(),
    ));
    entered.notified().await;
    drop(active);
    let prepared = crate::test_wait::timeout(server.prepare_update())
        .await
        .expect("queued HTTP check must release the machine read gate")
        .unwrap();
    assert_eq!(prepared.phase, "prepared");
    assert!(!ran.load(std::sync::atomic::Ordering::Acquire));
    server.abort_update();
    let response = crate::test_wait::timeout(queued).await.unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(ran.load(std::sync::atomic::Ordering::Acquire));
}

#[tokio::test]
async fn state_server_and_each_project_expose_the_same_verified_observation() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    tenant(&server, app.clone()).await;
    let (_, observation) = server.preflight().await.unwrap();
    *server.peers.update.observation.lock().unwrap() = observation;
    let state = serde_json::to_value(
        crate::daemon::views::get_state(State(app.clone()))
            .await
            .unwrap()
            .0,
    )
    .unwrap();
    let server_info = info(State(server.clone())).await.0;
    let project_list = projects(State(server)).await.0;
    assert_eq!(state["update"], server_info["update"]);
    assert_eq!(state["update"], project_list["update"]);
    assert_eq!(state["update"], project_list["projects"][0]["update"]);
}

#[tokio::test]
async fn an_in_flight_launch_temporarily_blocks_updates_without_disabling_the_tenant() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    tenant(&server, app.clone()).await;
    let (_host, term) = agent(&app, &dir.0);
    let target = app
        .root
        .lock()
        .unwrap()
        .run
        .hosted
        .as_mut()
        .unwrap()
        .target
        .take();
    server
        .peers
        .update
        .ready
        .store(true, std::sync::atomic::Ordering::Release);
    let watcher = tokio::spawn(watch(server.clone()));
    crate::test_wait::timeout(async {
        while server.peers.update.observation.lock().unwrap().phase != "blocked" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        server
            .peers
            .update
            .ready
            .load(std::sync::atomic::Ordering::Acquire)
    );
    term.typed_input(b"still connected\r").unwrap();
    app.root.lock().unwrap().run.hosted.as_mut().unwrap().target = target;
    crate::test_wait::timeout(async {
        while server.peers.update.observation.lock().unwrap().phase != "ready" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        server
            .peers
            .update
            .ready
            .load(std::sync::atomic::Ordering::Acquire)
    );
    watcher.abort();
    term.kill_and_wait().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess fixture invoked by the host-loss test"]
async fn host_process_fixture() {
    let directory = PathBuf::from(std::env::var_os("TREADLE_HANDOFF_HOST_FIXTURE").unwrap());
    let identity: HostIdentity =
        serde_json::from_slice(&std::fs::read(directory.join("identity.json")).unwrap()).unwrap();
    let runtime = runtime::Runtime::new(identity, &directory).unwrap();
    let server = crate::pty_host::server::Server::bind(runtime).unwrap();
    server.serve().await.unwrap();
}

struct FixtureProcess(std::process::Child);
impl std::ops::Deref for FixtureProcess {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for FixtureProcess {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for FixtureProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_host_process_loss_blocks_handoff_without_inventing_an_exit_or_spawning() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    tenant(&server, app.clone()).await;
    let identity = HostIdentity {
        machine: Id::new("machine").unwrap(),
        host: runtime::new_id().unwrap(),
    };
    let directory = dir.0.join("pty-hosts").join(identity.host.as_str());
    runtime::private_directory(&directory).unwrap();
    runtime::private_write(&directory, "identity.json", |file| {
        serde_json::to_writer(file, &identity)?;
        Ok(())
    })
    .unwrap();
    runtime::private_write(&directory, "credential", |file| {
        use std::io::Write;
        file.write_all(
            crate::pty_host::discovery::credential()?
                .expose()
                .as_bytes(),
        )?;
        Ok(())
    })
    .unwrap();
    let mut child = FixtureProcess(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "daemon::machine::update::tests::host_process_fixture",
            ])
            .env("TREADLE_HANDOFF_HOST_FIXTURE", &directory)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    crate::test_wait::timeout(async {
        while !directory.join("host.sock").exists() || !directory.join("host.json").exists() {
            assert!(child.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let host =
        Host::shared(crate::pty_host::discovery::read_manifest(&directory).unwrap()).unwrap();
    let (host, term) = bind_agent(&app, &dir.0, host);
    let info = term.hosted_info().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    crate::test_wait::timeout(async {
        while term.transport_error().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(server.prepare_update().await.is_err());
    assert!(term.exit_code().is_none());
    assert!(term.hosted_info().unwrap().exit.is_none());
    assert_eq!(app.terms.lock().unwrap().len(), 1);
    assert!(crate::pty_host::discovery::confirmed_dead(&host.manifest));
    if crate::pty_host::discovery::process_start(info.pid) == info.process_start {
        unsafe {
            libc::kill(-(info.pid as i32), libc::SIGKILL);
        }
    }
}

#[tokio::test]
async fn preflight_checks_all_tenants_and_persists_one_use_epoch_cut() {
    let dir = test_support::TestDir::new();
    let first = test_support::app();
    let second = test_support::app();
    let server = machine(&[first.clone(), second.clone()], &dir.0);
    tenant(&server, first.clone()).await;
    tenant(&server, second.clone()).await;
    let (host, term) = agent(&first, &dir.0);
    let before = term.pid();
    let prepared = server.prepare_update().await.unwrap();
    assert_eq!(prepared.phase, "prepared");
    assert_eq!(prepared.live_terminals, 1);
    assert_eq!(
        server.prepare_update().await.unwrap().handoff_id,
        prepared.handoff_id
    );
    let record: Record =
        serde_json::from_slice(&std::fs::read(record_path(&server)).unwrap()).unwrap();
    assert_eq!(record.tenants.len(), 2);
    assert_eq!(record.hosts[0].terminals[0].pid, before.unwrap());
    assert!(record.hosts[0].welcome.epoch.get() > 0);
    assert!(server.peers.update.gate.try_read().is_err());
    let state = crate::test_wait::timeout(crate::daemon::views::get_state(State(first.clone())))
        .await
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(
        serde_json::to_value(state).unwrap()["update"]["phase"],
        "prepared"
    );
    let transaction = server
        .peers
        .update
        .transaction
        .lock()
        .unwrap()
        .take()
        .unwrap();
    host.thaw().unwrap();
    drop(transaction);
    assert_eq!(term.pid(), before);
    term.kill_and_wait().await;
}

#[tokio::test]
async fn unknown_live_association_blocks_update_without_stopping_the_child() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    tenant(&server, app.clone()).await;
    let (_host, term) = agent(&app, &dir.0);
    app.root.lock().unwrap().run.hosted = None;
    assert!(
        server
            .prepare_update()
            .await
            .unwrap_err()
            .to_string()
            .contains("association")
    );
    assert!(term.exit_code().is_none());
    assert!(server.peers.update.gate.try_read().is_ok());
    term.kill_and_wait().await;
}

#[tokio::test]
async fn cancelling_a_prepared_update_thaws_hosts_and_stale_ids_cannot_detach() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    tenant(&server, app.clone()).await;
    let (_host, term) = agent(&app, &dir.0);
    let prepared = server.prepare_update().await.unwrap();
    assert!(
        detach(State(server.clone()), UrlPath("stale".into()))
            .await
            .is_err()
    );
    let id = prepared.handoff_id.unwrap();
    assert!(!server.detach_update("signal SIGTERM"));
    let cancelled = cancel(State(server.clone()), UrlPath(id.clone()))
        .await
        .unwrap()
        .0;
    assert_eq!(cancelled.phase, "ready");
    assert!(term.exit_code().is_none());
    term.pause().unwrap();
    term.resume().unwrap();
    assert!(detach(State(server.clone()), UrlPath(id)).await.is_err());
    assert!(server.peers.update.gate.try_read().is_ok());
    term.kill_and_wait().await;
}

#[tokio::test]
async fn a_signal_wins_over_update_and_reopens_frozen_controllers_for_explicit_cleanup() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let server = machine(&[app.clone()], &dir.0);
    tenant(&server, app.clone()).await;
    let (_host, term) = agent(&app, &dir.0);
    let id = server.prepare_update().await.unwrap().handoff_id.unwrap();
    server.stop("signal SIGTERM".into());
    assert!(detach(State(server.clone()), UrlPath(id)).await.is_err());
    assert!(!server.detach_update("signal SIGTERM"));
    server.abort_update();
    term.kill_and_wait().await;
    assert!(term.exit_code().is_some());
}

#[tokio::test]
async fn stopped_group_wake_keeps_old_generation_until_actual_exit_and_acknowledgement() {
    let dir = test_support::TestDir::new();
    let app = test_support::app();
    let (host, term) = agent(&app, &dir.0);
    let pid = term.pid();
    host.request(Command::RetireWhenEmpty).unwrap();
    term.pause().unwrap();
    term.resume().unwrap();
    assert_eq!(term.pid(), pid);
    assert!(!host.manifest.directory.join("retired").exists());
    term.kill_and_wait().await;
    assert!(!host.manifest.directory.join("retired").exists());
    let info = host.list().unwrap().pop().unwrap();
    host.acknowledge(&info).unwrap();
    let receipt = generation::receipt(&host.manifest, &info.target).unwrap();
    assert_eq!(receipt.sequence, info.sequence);
    assert_eq!(
        serde_json::to_value(receipt.exit).unwrap(),
        serde_json::to_value(info.exit).unwrap()
    );
    crate::test_wait::timeout(async {
        while !host.manifest.directory.join("retired").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        generation::attach_all(&dir.0.join("pty-hosts"))
            .unwrap()
            .is_empty()
    );
}
