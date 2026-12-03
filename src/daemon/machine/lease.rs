use super::*;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use futures_util::StreamExt;
use std::time::Instant;

pub(super) fn idle_exit_reason(grace: u64) -> String {
    let grace = if grace >= 60 && grace.is_multiple_of(60) {
        format!("{} min", grace / 60)
    } else {
        format!("{grace}s")
    };
    format!("no app for {grace} and nothing running")
}

pub(super) struct Lease {
    /// Counts every connection ever accepted; zero means no app has attached yet.
    generation: u64,
    /// Connections that are live now. Several apps may hold the lease at once.
    holders: std::collections::HashSet<u64>,
    expires: Instant,
    grace: Duration,
    held: Option<String>,
}
impl Lease {
    pub(super) fn state(&self) -> &str {
        if self.connected() {
            "connected"
        } else if let Some(reason) = &self.held {
            reason
        } else if self.expired() {
            "unreachable"
        } else if self.generation == 0 {
            "starting"
        } else {
            "reconnecting"
        }
    }
    pub fn new(grace: Option<Duration>) -> Self {
        let grace = grace.unwrap_or(Duration::from_secs(600));
        Self {
            generation: 0,
            holders: Default::default(),
            expires: Instant::now() + grace,
            grace,
            held: None,
        }
    }
    fn connected(&self) -> bool {
        !self.holders.is_empty()
    }
    fn acquire(&mut self) -> u64 {
        self.held = None;
        self.generation += 1;
        self.holders.insert(self.generation);
        self.generation
    }
    /// The grace period starts when the last holder goes.
    fn disconnect(&mut self, holder: u64) {
        if self.holders.remove(&holder) && self.holders.is_empty() {
            self.expires = Instant::now() + self.grace;
        }
    }
    /// A quitting app gives up its hold. True when no other app is attached,
    /// which is the only time its quit may stop the server.
    fn release(&mut self, holder: u64) -> bool {
        self.disconnect(holder);
        self.holders.is_empty()
    }
    fn expired(&self) -> bool {
        !self.connected() && self.held.is_none() && Instant::now() >= self.expires
    }

    fn observe(&mut self, busy: Option<String>) {
        if self.connected() {
            self.held = None;
            return;
        }
        // Start the full grace on the first idle observation, including grace zero.
        if busy.is_some() || self.held.is_some() {
            self.expires = Instant::now() + self.grace;
        }
        self.held = busy.map(|reason| format!("held: {reason}"));
    }
}

#[derive(Default)]
struct Busy(std::collections::BTreeMap<&'static str, std::collections::HashSet<(usize, String)>>);

impl Busy {
    fn status(
        &mut self,
        tenant: usize,
        id: &str,
        status: &crate::workspace_status::WorkspaceStatus,
    ) {
        if let Some(reason) = status.server_busy_reason() {
            self.0.entry(reason).or_default().insert((
                tenant,
                status.source_task.as_deref().unwrap_or(id).to_owned(),
            ));
        }
        for agent in &status.agents {
            self.status(tenant, &agent.task, &agent.status);
        }
    }

    fn reason(&self) -> Option<String> {
        let parts: Vec<_> = self
            .0
            .iter()
            .map(|(reason, tasks)| {
                let count = tasks.len();
                let (noun, action) = match *reason {
                    "checking" => ("check", "running"),
                    "merging" => ("merge", "running"),
                    "reviewing" => ("review", "running"),
                    "starting" => ("agent", "starting"),
                    "setting_up" => ("workspace", "setting up"),
                    "waiting" => ("agent", "waiting on you"),
                    _ => ("agent", "working"),
                };
                format!(
                    "{count} {noun}{} {action}",
                    if count == 1 { "" } else { "s" }
                )
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_exit_line_and_record_explain_the_full_grace() {
        let dir = super::super::super::test_support::TestDir::new();
        let reason = idle_exit_reason(600);
        assert_eq!(reason, "no app for 10 min and nothing running");
        assert_eq!(idle_exit_reason(1), "no app for 1s and nothing running");
        let started = now_ms();
        super::super::exit::record(&dir.0, &reason, started);
        let exit: super::super::exit::Exit =
            serde_json::from_slice(&std::fs::read(dir.0.join("last-exit.json")).unwrap()).unwrap();
        assert_eq!(exit.reason, reason);
        assert!(
            super::super::exit::line(&exit, started)
                .contains("server exit: no app for 10 min and nothing running")
        );
    }

    #[test]
    fn server_defaults_to_ten_minutes_of_idle_grace() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from(["treadle", "server"]).unwrap();
        let crate::Cmd::Serve { lease_grace, .. } = cli.cmd else {
            panic!("expected server command");
        };
        assert_eq!(
            lease_grace, None,
            "the CLI forwards absence without choosing policy"
        );
        let lease = Lease::new(lease_grace.map(Duration::from_secs));
        assert_eq!(lease.grace, Duration::from_secs(600));
        for seconds in [0, 60] {
            let cli = crate::Cli::try_parse_from([
                "treadle",
                "server",
                "--lease-grace",
                &seconds.to_string(),
            ])
            .unwrap();
            let crate::Cmd::Serve { lease_grace, .. } = cli.cmd else {
                panic!("expected server command");
            };
            let lease = Lease::new(lease_grace.map(Duration::from_secs));
            assert_eq!(lease.grace, Duration::from_secs(seconds));
        }
    }

    #[test]
    fn canonical_work_needs_checks_reviews_and_resolvers_restart_idle_grace() {
        use crate::workspace_status::WorkspaceStatus;
        for key in [
            "working",
            "starting",
            "setting_up",
            "waiting",
            "plan_pending",
            "checking",
            "merging",
            "reviewing",
            "retrying",
        ] {
            let mut busy = Busy::default();
            busy.status(0, "t1", &WorkspaceStatus::new(key));
            let mut lease = Lease::new(Some(Duration::from_millis(30)));
            let holder = lease.acquire();
            lease.disconnect(holder);
            lease.expires = Instant::now();
            lease.observe(busy.reason());
            assert!(!lease.expired(), "{key} must hold the server");
            assert!(lease.state().starts_with("held:"), "{key}");
            lease.expires = Instant::now();
            lease.observe(busy.reason());
            assert!(!lease.expired(), "{key} must reset an expired timer");
            let idle_at = Instant::now();
            lease.observe(None);
            assert!(lease.expires >= idle_at + lease.grace);
            let deadline = lease.expires;
            lease.observe(None);
            assert_eq!(lease.expires, deadline, "idle polls must not extend grace");
        }
        for key in ["idle", "hibernated", "exited", "draft", "done", "settled"] {
            let mut busy = Busy::default();
            busy.status(0, "t1", &WorkspaceStatus::new(key));
            assert_eq!(busy.reason(), None, "{key} must allow idle expiry");
        }
    }

    #[test]
    fn hold_reasons_deduplicate_views_but_count_each_tenant() {
        let status = crate::workspace_status::WorkspaceStatus::new("working");
        let mut busy = Busy::default();
        busy.status(0, "t1", &status);
        busy.status(0, "t1", &status);
        busy.status(1, "t1", &status);
        busy.status(1, "root", &status);
        assert_eq!(busy.reason().as_deref(), Some("3 agents working"));
    }

    #[tokio::test]
    async fn working_and_question_waits_hold_until_the_agent_becomes_idle() {
        let app = super::super::super::test_support::app();
        let mut task = super::super::super::test_support::task();
        task.manual = true;
        task.agent = Some(Agent::Claude);
        task.dispatched_at = Some(1);
        let id = task.id.clone();
        app.store.lock().unwrap().tasks.push(task);
        let term = super::super::super::test_support::test_terminal().await;
        app.terms.lock().unwrap().insert(id.clone(), term.clone());
        let mut busy = Busy::default();
        for state in [AgentState::Working, AgentState::Waiting] {
            app.agent_states
                .lock()
                .unwrap()
                .insert(id.clone(), crate::monitor::HookState::new(state, now_ms()));
            let mut lease = Lease::new(Some(Duration::from_millis(1)));
            lease.expires = Instant::now();
            for (id, status) in app.lease_work() {
                busy.status(0, &id, &status);
            }
            lease.observe(busy.reason());
            assert!(!lease.expired());
            assert!(lease.state().starts_with("held:"));
        }
        app.agent_states.lock().unwrap().insert(
            id,
            crate::monitor::HookState::new(AgentState::Idle, now_ms()),
        );
        let mut busy = Busy::default();
        for (id, status) in app.lease_work() {
            busy.status(0, &id, &status);
        }
        assert_eq!(busy.reason(), None);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn a_shell_guest_does_not_make_its_idle_workspace_busy() {
        let app = super::super::super::test_support::app();
        let owner = super::super::super::test_support::task();
        let mut shell = owner.clone();
        shell.id = "shell-guest".into();
        shell.workspace = Some(owner.id.clone());
        shell.manual = true;
        shell.agent = Some(Agent::Shell);
        shell.dispatched_at = Some(1);
        app.store.lock().unwrap().tasks = vec![owner, shell.clone()];
        let term = super::super::super::test_support::test_terminal().await;
        app.terms
            .lock()
            .unwrap()
            .insert(shell.id.clone(), term.clone());
        app.agent_states.lock().unwrap().insert(
            shell.id,
            crate::monitor::HookState::new(AgentState::Working, now_ms()),
        );
        let mut busy = Busy::default();
        for (id, status) in app.lease_work() {
            busy.status(0, &id, &status);
        }
        assert_eq!(busy.reason(), None);
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn busy_tenant_holds_an_unclaimed_server_then_gets_a_full_idle_grace() {
        let app = super::super::super::test_support::app();
        let mut task = super::super::super::test_support::task();
        task.starting_reason = Some("Starting automatically".into());
        app.store.lock().unwrap().tasks.push(task);
        let server = Arc::new(Server {
            remote: Arc::new(remote::Gateway::load(&app.repo).unwrap()),
            tenants: Default::default(),
            socket: app.repo.join("machine.sock"),
            access: None,
            with_root: false,
            restore: false,
            registry: app.repo.join("projects.json"),
            projects: tokio::sync::watch::Sender::new(Vec::new()),
            peers: Default::default(),
            native_profiles: Default::default(),
            opening: Default::default(),
            no_lease: false,
            lease: Mutex::new(Lease::new(Some(Duration::from_millis(300)))),
            started_at: now_ms(),
            quit: Default::default(),
            exit: Default::default(),
            stopping: Default::default(),
        });
        server.tenants.lock().await.insert(
            "busy".into(),
            Tenant {
                app: app.clone(),
                router: Router::new(),
            },
        );
        let watchdog = tokio::spawn(watchdog(server.clone()));
        tokio::time::sleep(Duration::from_millis(650)).await;
        let exit = server.exit.lock().unwrap().clone();
        if exit.is_some() {
            watchdog.abort();
        }
        assert_eq!(exit, None, "starting work must outlive the grace");
        assert!(server.lease.lock().unwrap().state().starts_with("held:"));
        let idle_at = Instant::now();
        app.store.lock().unwrap().tasks.clear();
        crate::test_wait::timeout(watchdog).await.unwrap().unwrap();
        assert!(
            idle_at.elapsed() >= Duration::from_millis(300),
            "a full idle grace is required"
        );
        assert!(server.exit.lock().unwrap().is_some());
    }

    #[test]
    fn status_tracks_acquisition_loss_grace_and_replacement() {
        let mut lease = Lease::new(Some(Duration::from_secs(60)));
        assert_eq!(lease.state(), "starting");
        let first = lease.acquire();
        assert_eq!(lease.state(), "connected");
        lease.disconnect(first);
        assert_eq!(lease.state(), "reconnecting");
        lease.expires = Instant::now();
        assert_eq!(lease.state(), "unreachable");
        let second = lease.acquire();
        lease.disconnect(first);
        assert_eq!(lease.state(), "connected");
        lease.disconnect(second);
        assert_eq!(lease.state(), "reconnecting");
    }

    #[test]
    fn one_app_quitting_does_not_release_a_lease_another_app_holds() {
        let mut lease = Lease::new(Some(Duration::from_secs(60)));
        let main = lease.acquire();
        let disposable = lease.acquire();
        assert!(!lease.release(disposable), "the main app is still attached");
        assert_eq!(lease.state(), "connected");
        assert!(!lease.expired());
        assert!(lease.release(main), "the last app to quit stops the server");
        assert_eq!(lease.state(), "reconnecting");
    }
}

pub(super) async fn upgrade(State(server): State<Machine>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| connection(server, socket))
        .into_response()
}

async fn connection(server: Machine, mut socket: WebSocket) {
    let generation = server.lease.lock().unwrap().acquire();
    let mut projects = server.projects.subscribe();
    let listed = projects.borrow_and_update().clone();
    if socket
        .send(Message::Text(
            serde_json::json!({"lease":generation,"headless":server.no_lease,"projects":listed})
                .to_string()
                .into(),
        ))
        .await
        .is_err()
    {
        server.lease.lock().unwrap().disconnect(generation);
        return;
    }
    loop {
        let message = tokio::select! {
            message = tokio::time::timeout(Duration::from_secs(60),socket.next()) => message,
            Ok(()) = projects.changed() => {
                let listed = projects.borrow_and_update().clone();
                let update = serde_json::json!({"projects":listed}).to_string();
                if socket.send(Message::Text(update.into())).await.is_err() {
                    break;
                }
                continue;
            }
            _ = server.stopping.notified() => break,
        };
        match message {
            Ok(Some(Ok(Message::Text(text)))) => {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                if let Some(grace) = value["grace_seconds"].as_u64() {
                    server.lease.lock().unwrap().grace = Duration::from_secs(grace.min(3600));
                }
                if value["shutdown_now"].as_bool() == Some(true) {
                    let _ = socket
                        .send(Message::Text("{\"released\":true}".into()))
                        .await;
                    let last = server.lease.lock().unwrap().release(generation);
                    if last && !server.no_lease {
                        server.stop("app quit".into());
                    }
                    break;
                }
                if socket
                    .send(Message::Text("{\"heartbeat\":true}".into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(Some(Ok(Message::Ping(bytes)))) => {
                if socket.send(Message::Pong(bytes)).await.is_err() {
                    break;
                }
            }
            Ok(Some(Ok(Message::Pong(_)))) => {}
            Err(_) => {
                eprintln!("treadle: app lease {generation} dropped: no message for 60s");
                break;
            }
            Ok(Some(Err(error))) => {
                eprintln!("treadle: app lease {generation} dropped: {error}");
                break;
            }
            _ => break,
        }
    }
    server.lease.lock().unwrap().disconnect(generation);
}

pub(super) async fn watchdog(server: Machine) {
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if server.no_lease {
            continue;
        }
        if server.lease.lock().unwrap().connected() {
            continue;
        }
        let apps: Vec<_> = server
            .tenants
            .lock()
            .await
            .values()
            .map(|tenant| tenant.app.clone())
            .collect();
        let busy = crate::pty::Host::blocking(move || {
            let mut busy = Busy::default();
            for (tenant, app) in apps.iter().enumerate() {
                for (id, status) in app.lease_work() {
                    busy.status(tenant, &id, &status);
                }
            }
            busy.reason()
        })
        .await;
        let expired = {
            let mut lease = server.lease.lock().unwrap();
            lease.observe(busy);
            lease
                .expired()
                .then(|| (lease.grace.as_secs(), lease.generation != 0))
        };
        if let Some((grace, claimed)) = expired {
            server.stop(server.lease_exit_reason(grace, claimed));
            return;
        }
    }
}
