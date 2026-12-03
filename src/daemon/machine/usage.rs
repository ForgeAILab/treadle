use super::*;
use crate::pty_host::discovery;
use std::time::Instant;

const CACHE_TTL: Duration = Duration::from_secs(10);
static PROCESSES: tokio::sync::Mutex<Cache> = tokio::sync::Mutex::const_new(Cache { sample: None });

#[derive(Clone)]
struct Process {
    pid: u32,
    uid: u32,
    rss_mb: f64,
    host: bool,
    process_start: Option<String>,
}

fn parse(ps: &str) -> Vec<Process> {
    ps.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let uid = fields.next()?.parse().ok()?;
            let rss: f64 = fields.next()?.parse().ok()?;
            if !rss.is_finite() || rss < 0. {
                return None;
            }
            let command = fields.collect::<Vec<_>>().join(" ");
            let host =
                Path::new(&command).file_name() == Some(std::ffi::OsStr::new("treadle-pty-host"));
            // Linux's comm is limited to fifteen bytes; verify the executable.
            #[cfg(target_os = "linux")]
            let host = host
                || (command == "treadle-pty-hos" && {
                    std::fs::read_link(format!("/proc/{pid}/exe"))
                        .ok()
                        .and_then(|path| path.file_name().map(|name| name == "treadle-pty-host"))
                        .unwrap_or(false)
                });
            Some(Process {
                pid,
                uid,
                rss_mb: rss / 1024.,
                host,
                process_start: None,
            })
        })
        .collect()
}

async fn scan() -> Result<Vec<Process>, String> {
    let output = tokio::process::Command::new("ps")
        .args(["-ww", "-axo", "pid=,uid=,rss=,comm="])
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("process sample failed".into());
    }
    let mut processes = parse(&String::from_utf8_lossy(&output.stdout));
    for process in &mut processes {
        if process.host && process.uid == unsafe { libc::geteuid() } {
            process.process_start = discovery::process_start(process.pid);
        }
    }
    Ok(processes)
}

#[derive(Default)]
struct Cache {
    sample: Option<(Instant, Result<Vec<Process>, String>)>,
}

impl Cache {
    async fn get<F: std::future::Future<Output = Result<Vec<Process>, String>>>(
        &mut self,
        now: Instant,
        scan: impl FnOnce() -> F,
    ) -> Result<Vec<Process>, String> {
        if let Some((sampled, result)) = &self.sample
            && now.saturating_duration_since(*sampled) < CACHE_TTL
        {
            return result.clone();
        }
        let result = scan().await;
        self.sample = Some((now, result.clone()));
        result
    }
}

#[derive(Default, Serialize)]
struct Group {
    count: usize,
    rss_mb: f64,
}

#[derive(Default, Serialize)]
struct HostSample {
    server_rss_mb: f64,
    pty_hosts: Group,
    leftover_hosts: Group,
}

impl HostSample {
    fn observe(root: &Path, processes: &[Process]) -> Result<Self> {
        let hosts = match discovery::discover(root) {
            Ok(hosts) => hosts,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    && !root.exists() =>
            {
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        let own: HashSet<_> = hosts
            .iter()
            .filter(|host| {
                processes.iter().any(|process| {
                    process.pid == host.pid
                        && host
                            .process_start
                            .as_ref()
                            .is_none_or(|start| process.process_start.as_ref() == Some(start))
                })
            })
            .map(|host| host.pid)
            .collect();
        let mut result = Self::default();
        let user = unsafe { libc::geteuid() };
        for process in processes.iter().filter(|process| process.uid == user) {
            if process.pid == std::process::id() {
                result.server_rss_mb = process.rss_mb;
            }
            let group = if own.contains(&process.pid) {
                &mut result.pty_hosts
            } else if process.host {
                &mut result.leftover_hosts
            } else {
                continue;
            };
            group.count += 1;
            group.rss_mb += process.rss_mb;
        }
        Ok(result)
    }
}

#[derive(Default, Serialize)]
struct ProjectUsage {
    agents_rss_mb: f64,
    shells_rss_mb: f64,
    checks_rss_mb: f64,
    approximate: bool,
}

impl ProjectUsage {
    fn observe(app: &App) -> Self {
        let mut kinds: HashMap<_, _> = app
            .store
            .lock()
            .unwrap()
            .tasks
            .iter()
            .map(|task| (task.id.clone(), (task.agent, task.settled)))
            .collect();
        kinds.insert(ROOT.into(), (app.root.lock().unwrap().agent, false));
        let mut result = Self::default();
        for (id, term) in app.terms.lock().unwrap().iter() {
            let Some((agent, false)) = kinds.get(id) else {
                continue;
            };
            let Some(process) = app.process(Some(term)) else {
                continue;
            };
            if *agent == Some(Agent::Shell) {
                result.shells_rss_mb += process.rss_mb;
            } else {
                result.agents_rss_mb += process.rss_mb;
                result.approximate |= *agent == Some(Agent::Codex);
            }
        }
        // Include hidden check tabs while their process is still alive.
        for session in app.shells.lock().unwrap().live.values() {
            let Some(process) = app.process(Some(&session.term)) else {
                continue;
            };
            if session.shell.check.is_some() {
                result.checks_rss_mb += process.rss_mb;
            } else if kinds
                .get(&session.shell.task)
                .is_some_and(|(_, settled)| !settled)
            {
                result.shells_rss_mb += process.rss_mb;
            }
        }
        result
    }
}

#[derive(Serialize)]
struct Usage {
    #[serde(flatten)]
    hosts: HostSample,
    #[serde(flatten)]
    project: ProjectUsage,
    total_rss_mb: f64,
    processes: HashMap<String, process_metrics::Process>,
    rss_mb: f64,
}

impl Usage {
    fn observe(app: &App, root: &Path, processes: &[Process]) -> Result<Self> {
        let hosts = HostSample::observe(root, processes)?;
        let project = ProjectUsage::observe(app);
        let total_rss_mb = hosts.server_rss_mb
            + hosts.pty_hosts.rss_mb
            + hosts.leftover_hosts.rss_mb
            + project.agents_rss_mb
            + project.shells_rss_mb
            + project.checks_rss_mb;
        let mut metrics = HashMap::new();
        for (id, term) in app.terms.lock().unwrap().iter() {
            if let Some(process) = app.process(Some(term)) {
                metrics.insert(id.clone(), process);
            }
        }
        for (id, shell) in &app.shells.lock().unwrap().live {
            if let Some(process) = app.process(Some(&shell.term)) {
                metrics.insert(id.clone(), process);
            }
        }
        let rss_mb = metrics.values().map(|process| process.rss_mb).sum();
        Ok(Self {
            hosts,
            project,
            total_rss_mb,
            processes: metrics,
            rss_mb,
        })
    }
}

pub(super) async fn respond(response: Response, app: Shared, root: PathBuf) -> Response {
    let processes = PROCESSES.lock().await.get(Instant::now(), scan).await;
    let (mut parts, body) = response.into_parts();
    let body = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(body) => body,
        Err(error) => return ApiError::from(anyhow::anyhow!(error)).into_response(),
    };
    let result = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let _: serde_json::Value = serde_json::from_slice(&body)?;
        let usage = processes
            .ok()
            .and_then(|processes| Usage::observe(&app, &root, &processes).ok());
        Ok(serde_json::to_vec(&usage)?)
    })
    .await;
    match result {
        Ok(Ok(body)) => {
            parts.headers.remove(axum::http::header::CONTENT_LENGTH);
            Response::from_parts(parts, axum::body::Body::from(body))
        }
        Ok(Err(error)) => ApiError::from(error).into_response(),
        Err(error) => ApiError::from(anyhow::anyhow!(error)).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{shells::ShellSession, test_support};
    use crate::pty_host::{
        discovery, runtime,
        wire::{HostIdentity, Id},
    };
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn process_rows_require_exact_host_names_and_finite_rss() {
        let rows = parse(
            "1 501 2048 /some home/treadle-pty-host\n2 501 1024 treadle-pty-host-helper\n3 501 512 /bin/ps\n4 501 NaN treadle-pty-host\n5 501 -2 treadle-pty-host\nbad row",
        );
        assert_eq!(rows.len(), 3);
        assert!(rows[0].host);
        assert_eq!(rows[0].rss_mb, 2.);
        assert!(!rows[1].host);
        assert!(!rows[2].host);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "subprocess fixture for memory reporting"]
    async fn host_process_fixture() {
        let directory = PathBuf::from(std::env::var_os("TREADLE_USAGE_HOST").unwrap());
        let identity = HostIdentity {
            machine: Id::new("usage-test").unwrap(),
            host: Id::new(directory.file_name().unwrap().to_str().unwrap()).unwrap(),
        };
        let runtime = runtime::Runtime::new(identity, &directory).unwrap();
        runtime::private_write(&runtime.directory, "credential", |file| {
            use std::io::Write;
            file.write_all(discovery::credential()?.expose().as_bytes())?;
            Ok(())
        })
        .unwrap();
        let server = crate::pty_host::server::Server::bind(runtime).unwrap();
        server.serve().await.unwrap();
    }

    struct HostProcess(Child);
    impl Drop for HostProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    async fn host(executable: &Path, root: &Path, name: &str) -> HostProcess {
        let directory = root.join(name);
        let mut child = HostProcess(
            Command::new(executable)
                .args([
                    "--ignored",
                    "--exact",
                    "--nocapture",
                    "daemon::machine::usage::tests::host_process_fixture",
                ])
                .env("TREADLE_USAGE_HOST", &directory)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        crate::test_wait::timeout(async {
            while !directory.join("host.json").exists() {
                if let Some(status) = child.0.try_wait().unwrap() {
                    use std::io::Read;
                    let mut output = String::new();
                    child
                        .0
                        .stdout
                        .as_mut()
                        .unwrap()
                        .read_to_string(&mut output)
                        .unwrap();
                    panic!("host fixture exited {status}: {output}");
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        child
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn own_generations_and_a_host_in_another_home_have_separate_rss() {
        let dir = test_support::TestDir::new();
        let binaries = dir
            .0
            .join("long executable paths with spaces must not truncate process names");
        std::fs::create_dir_all(&binaries).unwrap();
        let executable = binaries.join("treadle-pty-host");
        std::fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
        let root = dir.0.join("own-home/run/pty-hosts");
        let other = dir.0.join("other-home/run/pty-hosts");
        let first = host(&executable, &root, "first").await;
        let draining = host(&executable, &root, "draining").await;
        let leftover = host(&executable, &other, "leftover").await;
        let pids = [first.0.id(), draining.0.id(), leftover.0.id()];
        let mut processes = scan().await.unwrap();
        processes.retain(|row| pids.contains(&row.pid) || row.pid == std::process::id());
        assert_eq!(processes.iter().filter(|row| row.host).count(), 3);
        let report = HostSample::observe(&root, &processes).unwrap();
        assert_eq!(report.pty_hosts.count, 2);
        assert!(report.pty_hosts.rss_mb > 0.);
        assert_eq!(report.leftover_hosts.count, 1);
        assert!(report.leftover_hosts.rss_mb > 0.);
        assert!(report.server_rss_mb > 0.);
        let mut foreign = processes
            .iter()
            .find(|row| row.pid == leftover.0.id())
            .unwrap()
            .clone();
        foreign.pid = 2_000_000_001;
        foreign.uid += 1;
        processes.push(foreign);
        assert_eq!(
            HostSample::observe(&root, &processes)
                .unwrap()
                .leftover_hosts
                .count,
            1
        );
        drop(leftover);
        assert!(discovery::read_manifest(&other.join("leftover")).is_ok());
        // Dead manifests and PID reuse must not attribute a different process to this root.
        let path = root.join("first");
        let mut manifest = discovery::read_manifest(&path).unwrap();
        manifest.process_start = Some("a previous process".into());
        runtime::private_write(&path, "host.json", |file| {
            serde_json::to_writer(file, &manifest)?;
            Ok(())
        })
        .unwrap();
        let report = HostSample::observe(&root, &processes).unwrap();
        assert_eq!(report.pty_hosts.count, 1);
        assert_eq!(report.leftover_hosts.count, 2);
        assert!(first.0.id() > 0 && draining.0.id() > 0);
    }

    #[tokio::test]
    async fn the_scan_is_lazy_shared_for_ten_seconds_and_refreshes_only_on_request() {
        let mut cache = Cache::default();
        let scans = std::cell::Cell::new(0);
        let scan = || async {
            scans.set(scans.get() + 1);
            Ok(Vec::new())
        };
        let start = Instant::now();
        assert_eq!(scans.get(), 0);
        cache.get(start, scan).await.unwrap();
        cache
            .get(start + Duration::from_millis(9_999), scan)
            .await
            .unwrap();
        assert_eq!(scans.get(), 1);
        cache
            .get(start + Duration::from_secs(10), scan)
            .await
            .unwrap();
        assert_eq!(scans.get(), 2);
        cache
            .get(start + Duration::from_secs(19), scan)
            .await
            .unwrap();
        assert_eq!(scans.get(), 2);
    }

    #[tokio::test]
    async fn failed_scans_are_also_cached_without_reporting_zero_usage() {
        let mut cache = Cache::default();
        let start = Instant::now();
        assert!(
            cache
                .get(start, || async { Err("no process table".into()) })
                .await
                .is_err()
        );
        assert!(
            cache
                .get(start + Duration::from_secs(9), || async {
                    panic!("a failed scan must not be retried on every poll");
                })
                .await
                .is_err()
        );
        assert!(
            cache
                .get(start + Duration::from_secs(10), || async { Ok(vec![]) })
                .await
                .is_ok()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn machine_usage_routes_return_process_usage() {
        let dir = test_support::TestDir::new();
        let app = test_support::app();
        let server = Arc::new(Server {
            remote: Arc::new(remote::Gateway::load(&dir.0).unwrap()),
            tenants: Default::default(),
            socket: dir.0.join("machine.sock"),
            access: None,
            with_root: false,
            restore: true,
            registry: dir.0.join("projects.json"),
            projects: tokio::sync::watch::Sender::new(Vec::new()),
            peers: Default::default(),
            native_profiles: Default::default(),
            opening: Default::default(),
            no_lease: true,
            lease: Mutex::new(lease::Lease::new(Some(Duration::from_secs(60)))),
            started_at: now_ms(),
            quit: Default::default(),
            exit: Default::default(),
            stopping: Default::default(),
        });
        server
            .peers
            .update
            .ready
            .store(true, std::sync::atomic::Ordering::Release);
        let original = serde_json::json!({"totals": {"rss_mb": 7., "agents_running": 2,
            "waiting": 1, "stuck": 0, "hibernated": 3}, "tasks": [], "marker": "kept"});
        server.tenants.lock().await.insert(
            "project".into(),
            Tenant {
                app,
                router: Router::new().route(
                    "/api/usage",
                    get({
                        let original = original.clone();
                        move || {
                            let original = original.clone();
                            async move { Json(original) }
                        }
                    }),
                ),
            },
        );
        for uri in ["/api/usage", "/p/project/api/usage"] {
            let request = Request::builder()
                .uri(uri)
                .header("x-treadle-project", "project")
                .body(axum::body::Body::empty())
                .unwrap();
            let response = route(State(server.clone()), request).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let usage: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert!(usage.is_object(), "{usage}");
            assert!(usage["server_rss_mb"].as_f64().unwrap() > 0.);
            assert_eq!(usage["pty_hosts"]["count"], 0);
            let sum: f64 = [
                usage["server_rss_mb"].as_f64().unwrap(),
                usage["pty_hosts"]["rss_mb"].as_f64().unwrap(),
                usage["leftover_hosts"]["rss_mb"].as_f64().unwrap(),
                usage["agents_rss_mb"].as_f64().unwrap(),
                usage["shells_rss_mb"].as_f64().unwrap(),
                usage["checks_rss_mb"].as_f64().unwrap(),
            ]
            .iter()
            .sum();
            assert_eq!(usage["total_rss_mb"], sum);
        }
    }

    #[tokio::test]
    async fn categories_use_existing_trees_and_report_the_moved_total() {
        let app = test_support::app();
        let agent = test_support::test_terminal().await;
        let shell_agent = test_support::test_terminal().await;
        let shell = test_support::test_terminal().await;
        let check = test_support::test_terminal().await;
        let mut task = test_support::task();
        task.agent = Some(Agent::Codex);
        task.dispatched_at = Some(1);
        app.store.lock().unwrap().tasks.push(task);
        app.root.lock().unwrap().agent = Some(Agent::Shell);
        app.root.lock().unwrap().dispatched_at = Some(1);
        app.terms.lock().unwrap().extend([
            ("t1".into(), agent.clone()),
            (ROOT.into(), shell_agent.clone()),
        ]);
        {
            let mut shells = app.shells.lock().unwrap();
            let (mut view, number) = shells.allocate("t1", app.repo.clone());
            view.is_run = true;
            shells.live.insert(
                view.id.clone(),
                ShellSession {
                    shell: view,
                    number,
                    term: shell.clone(),
                },
            );
        }
        app.publish_check(
            "t1",
            &app.repo,
            check.clone(),
            crate::model::CheckShell {
                kind: Default::default(),
                command: "sleep 30".into(),
                index: 1,
                total: 1,
                started_at: 1,
                passed: None,
            },
            true,
        );
        *app.processes.lock().unwrap() = process_metrics::Table::parse(&format!(
            "{} 1 1024 0\n2000000001 {} 2048 0\n{} 1 4096 0\n{} 1 8192 0\n{} 1 16384 0",
            agent.pid().unwrap(),
            agent.pid().unwrap(),
            shell_agent.pid().unwrap(),
            shell.pid().unwrap(),
            check.pid().unwrap()
        ));
        let usage = Usage::observe(&app, &app.dot.join("pty-hosts"), &[]).unwrap();
        let project = ProjectUsage::observe(&app);
        assert_eq!(project.agents_rss_mb, 3.);
        assert_eq!(project.shells_rss_mb, 12.);
        assert_eq!(project.checks_rss_mb, 16.);
        assert!(project.approximate);
        assert_eq!(usage.rss_mb, 31.);
        assert_eq!(usage.processes["t1"].rss_mb, 3.);
        let check_id = app
            .shells
            .lock()
            .unwrap()
            .live
            .values()
            .find(|session| session.shell.check.is_some())
            .unwrap()
            .shell
            .id
            .clone();
        let _ = crate::daemon::shells::delete_shell(State(app.clone()), UrlPath(check_id))
            .await
            .unwrap();
        assert_eq!(
            ProjectUsage::observe(&app).checks_rss_mb,
            16.,
            "hidden checks still use memory"
        );
        for term in [agent, shell_agent, shell, check] {
            term.kill_and_wait().await;
        }
        let project = ProjectUsage::observe(&app);
        assert_eq!(
            project.agents_rss_mb + project.shells_rss_mb + project.checks_rss_mb,
            0.
        );
        assert!(!project.approximate);
    }
}
