use super::*;
use crate::cua::Action;

pub(super) async fn close_apps_locked(app: &Shared, id: &str) -> Result<(), ApiError> {
    let app = app.clone();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || app.cua.close(&id, None))
        .await
        .map_err(|error| anyhow!("close launched apps: {error}"))??;
    Ok(())
}

pub(super) async fn close_apps(app: &Shared, id: &str) -> Result<(), ApiError> {
    let _guard = app.lifecycle(id).lock_owned().await;
    close_apps_locked(app, id).await
}

fn task_idle(app: &App, id: &str, now: u64) -> bool {
    let agent = if id == ROOT {
        app.root.lock().unwrap().agent
    } else {
        app.task(id).ok().and_then(|task| task.agent)
    };
    matches!(
        app.live_status_at(id, agent, app.term(id).as_ref(), now),
        TaskStatus::Idle | TaskStatus::Exited
    )
}

pub(super) fn close_idle_apps(app: &Shared, now: u64) {
    for id in app.cua.owners() {
        if !app.cua.idle_expired(&id, task_idle(app, &id, now), now) {
            continue;
        }
        // Launch bookkeeping or other lifecycle work is running; retry next tick.
        let Ok(guard) = app.lifecycle(&id).try_lock_owned() else {
            continue;
        };
        let app = app.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let now = now.max(now_ms());
            if app.cua.idle_expired(&id, task_idle(&app, &id, now), now)
                && let Err(error) = close_apps_locked(&app, &id).await
            {
                eprintln!("treadle: close idle apps for {id}: {}", error.1);
            }
        });
    }
}

pub(super) async fn reap_apps(app: std::sync::Weak<App>) {
    let mut interval = tokio::time::interval(Duration::from_millis(100));
    loop {
        interval.tick().await;
        let Some(app) = app.upgrade() else {
            return;
        };
        if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        app.cua.reap();
    }
}

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/tasks/{id}/cua", post(execute))
        .route("/api/cua/permissions", get(permissions))
        .route("/api/cua/captures/{id}", post(finish_capture))
}
#[derive(Default, Deserialize)]
struct PermissionQuery {
    #[serde(default)]
    refresh: bool,
}
async fn permissions(
    State(app): State<Shared>,
    Query(query): Query<PermissionQuery>,
) -> ApiResult<crate::cua::Permissions> {
    tokio::task::spawn_blocking(move || Json(app.cua.permissions(query.refresh)))
        .await
        .map_err(|error| ApiError::from(anyhow!("Screen Recording probe failed: {error}")))
}

fn cursor_label(app: &App, id: &str) -> Result<String, ApiError> {
    let task = if id == ROOT {
        None
    } else {
        Some(app.task(id)?)
    };
    let owner = task
        .as_ref()
        .and_then(|task| task.workspace.as_deref())
        .unwrap_or(id);
    if owner == ROOT {
        return Ok("Default".into());
    }
    let workspace = if owner == id {
        task.unwrap()
    } else {
        app.task(owner)?
    };
    Ok(super::workspace_status::name(&workspace).to_owned())
}
fn action_cwd(app: &App, id: &str, launching: bool) -> Result<PathBuf, ApiError> {
    Ok(if id == ROOT {
        if launching && app.root.lock().unwrap().run.stopped {
            return Err(conflict("task is stopped"));
        }
        app.repo.clone()
    } else {
        let task = app.task(id)?;
        if task.settled {
            return Err(conflict("task is settled"));
        }
        if launching && task.run.stopped {
            return Err(conflict("task is stopped"));
        }
        task.worktree.unwrap_or_else(|| app.repo.clone())
    })
}

/// A priority check slot for a fixture launch and its build. The key matches
/// `merges::check_slot` so `cua launch` can poll its waiting position; the
/// Worker kind keeps a waiting launch shown as a check, not a merge.
async fn launch_slot(app: &App, id: &str) -> anyhow::Result<crate::check_slots::Permit> {
    crate::check_slots::Pool::project(&app.dot)
        .acquire_kind(
            format!("{}#{id}", app.repo.display()),
            || app.reload_config().checks.max_parallel,
            true,
            crate::workspace_status::CheckKind::Worker,
        )
        .await
}

async fn execute(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(mut action): Json<Action>,
) -> ApiResult<serde_json::Value> {
    let cua_guard = app.cua_lock(&id).lock_owned().await;
    let launching = matches!(action, Action::Launch { .. });
    // Every launch holds a slot through startup: the fixture's private server
    // inherits its lease. It is a priority ticket, like landing and train
    // checks, so a reviewer's fixture does not queue behind worker checks.
    let slot = if launching {
        Some(launch_slot(&app, &id).await?)
    } else {
        None
    };
    let mut guard = app.lifecycle(&id).lock_owned().await;
    let mut cwd = action_cwd(&app, &id, launching)?;
    if let Action::Launch {
        build: Some(command),
        ..
    } = &action
    {
        if command.trim().is_empty() {
            return Err(conflict("fixture build command is empty"));
        }
        drop(guard);
        let directory = cwd.join(".treadle/cua");
        std::fs::create_dir_all(&directory).map_err(anyhow::Error::from)?;
        let log =
            std::fs::File::create(directory.join("build.log")).map_err(anyhow::Error::from)?;
        let config = app.reload_config();
        let mut env = crate::agents::env(&id, &cwd, &app.exe, &config.terminal, &config.agent_env);
        if let Some(slot) = &slot {
            env.push((
                "TREADLE_CHECK_LEASE".into(),
                slot.path().display().to_string(),
            ));
        }
        crate::worktree_setup::run_command(
            &cwd,
            command,
            Duration::from_secs(config.merge.check_timeout),
            &log,
            &env,
        )
        .await
        .map_err(|error| {
            anyhow!(
                "fixture build failed: {error}; see {}",
                directory.join("build.log").display()
            )
        })?;
        guard = app.lifecycle(&id).lock_owned().await;
        // Stop or settle may have completed while the build ran.
        cwd = action_cwd(&app, &id, launching)?;
    }
    if let (Some(slot), Action::Launch { env, .. }) = (&slot, &mut action) {
        env.push(format!("TREADLE_CHECK_LEASE={}", slot.path().display()));
    }
    let label = cursor_label(&app, &id)?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let _guard = guard;
        let _cua_guard = cua_guard;
        app.cua
            .execute_labeled(&id, &label, &cwd, action)
            .map(Json)
            .or_else(|error| Ok(Json(crate::cua::error_value(&error))))
    })
    .await
    .map_err(|e| anyhow!("computer-use service failed: {e}"))?
}

#[derive(Deserialize)]
struct CaptureResult {
    error: Option<String>,
}
async fn finish_capture(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<CaptureResult>,
) -> ApiResult<serde_json::Value> {
    if !app.cua.finish_capture(&id, body.error) {
        return Err(not_found("capture request"));
    }
    Ok(Json(serde_json::json!({"ok":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::test_support::{self, TestDir};

    async fn wait_for(mut ready: impl FnMut() -> bool) {
        crate::test_wait::timeout(async {
            while !ready() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn queued_fixture_launch_and_build_do_not_block_tell() {
        use crate::daemon::tell::{self, DeliveryState};
        let (dir, app, term) = tell::message_fixture(Agent::Codex, "busy").await;
        let mut task = test_support::task();
        task.agent = Some(Agent::Codex);
        task.worktree = Some(dir.0.clone());
        app.store.lock().unwrap().tasks.push(task);
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
        let slots = [
            pool.acquire("busy-1".into(), 2, false).await.unwrap(),
            pool.acquire("busy-2".into(), 2, false).await.unwrap(),
        ];
        let launching = tokio::spawn(execute(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Action::Launch {
                path: "/bin/sh".into(),
                build: Some("printf '%s' \"$TREADLE_CHECK_LEASE\" > build-lease; echo started > build-started; while [ ! -e release-build ]; do sleep 0.02; done".into()),
                env: vec![],
                args: vec!["-c".into(), "printf '%s' \"$TREADLE_CHECK_LEASE\" > launch-lease; exec sleep 120".into()],
            }),
        ));
        wait_for(|| pool.status().unwrap().waiting == 1).await;
        let message = |text: &str| {
            tell::tell(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(tell::Request {
                    sender: None,
                    text: text.into(),
                    now: false,
                    timeout: crate::test_wait::LIMIT.as_secs(),
                }),
            )
        };
        let queued = message("Continue while the fixture waits").await.0;
        assert!(!launching.is_finished());
        assert!(!dir.0.join("build-started").exists());
        drop(slots);
        wait_for(|| dir.0.join("build-started").exists()).await;
        let building = message("Continue while the fixture builds").await.0;
        assert!(!launching.is_finished());
        assert_eq!(pool.status().unwrap().running, 1);
        let lease = std::fs::read_to_string(dir.0.join("build-lease")).unwrap();
        assert!(!lease.is_empty());
        assert!(std::path::Path::new(&lease).exists());
        std::fs::write(dir.0.join("release-build"), "release").unwrap();
        let pid = crate::test_wait::timeout(launching)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .0["pid"]
            .as_i64()
            .unwrap() as i32;
        wait_for(|| dir.0.join("launch-lease").exists()).await;
        close_apps(&app, "t1").await.unwrap();
        term.kill_and_wait().await;
        assert_reaped(pid);
        assert_eq!(queued.state, DeliveryState::Steered, "{queued:?}");
        assert_eq!(building.state, DeliveryState::Steered, "{building:?}");
        assert_eq!(pool.status().unwrap().running, 0);
        assert_eq!(
            lease,
            std::fs::read_to_string(dir.0.join("launch-lease")).unwrap(),
            "the build and launch inherit the same slot lease"
        );
    }

    #[tokio::test]
    async fn stop_and_settle_during_slot_wait_or_build_prevent_launch() {
        for building in [false, true] {
            for settling in [false, true] {
                let dir = TestDir::new();
                let app = test_support::git_workspace(&dir).await;
                let pid = launch(&app, "t1", "/bin/sleep", &["120"]).await;
                let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
                let mut slots = Vec::new();
                if !building {
                    for id in ["busy-1", "busy-2"] {
                        slots.push(pool.acquire(id.into(), 2, false).await.unwrap());
                    }
                }
                let started = app.dot.join("build-started");
                let release = app.dot.join("release-build");
                let launching = tokio::spawn(execute(
                    State(app.clone()),
                    UrlPath("t1".into()),
                    Json(Action::Launch {
                        path: "/bin/sleep".into(),
                        build: building.then(|| {
                            format!(
                                "echo started > '{}'; while [ ! -e '{}' ]; do sleep 0.02; done",
                                started.display(),
                                release.display()
                            )
                        }),
                        env: vec![],
                        args: vec!["120".into()],
                    }),
                ));
                wait_for(|| {
                    if building {
                        started.exists()
                    } else {
                        pool.status().unwrap().waiting == 1
                    }
                })
                .await;
                if settling {
                    let _ = crate::test_wait::timeout(super::super::tasks::settle(
                        State(app.clone()),
                        UrlPath("t1".into()),
                        Json(super::super::tasks::Settle {
                            settled: true,
                            force: false,
                        }),
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                } else {
                    let _ = crate::test_wait::timeout(super::super::lifecycle::kill(
                        State(app.clone()),
                        UrlPath("t1".into()),
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                }
                assert_reaped(pid);
                assert!(!launching.is_finished());
                drop(slots);
                std::fs::write(release, "release").unwrap();
                let error = crate::test_wait::timeout(launching)
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap_err();
                assert_eq!(error.0, StatusCode::CONFLICT, "{}", error.1);
                assert!(
                    error
                        .1
                        .contains(if settling { "settled" } else { "stopped" }),
                    "{}",
                    error.1
                );
                assert!(!app.cua.has_children("t1"));
                assert_eq!(pool.status().unwrap().running, 0);
            }
        }
    }

    #[tokio::test]
    async fn launch_bookkeeping_waits_for_lifecycle_and_resets_idle_cleanup() {
        let dir = TestDir::new();
        let app = fixture(&dir);
        let first = launch(&app, "t1", "/bin/sleep", &["120"]).await;
        let now = now_ms();
        close_idle_apps(&app, now);
        let guard = app.lifecycle("t1").lock_owned().await;
        let launching = tokio::spawn(execute(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Action::Launch {
                path: "/bin/sleep".into(),
                build: None,
                env: vec![],
                args: vec!["120".into()],
            }),
        ));
        let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
        wait_for(|| pool.status().unwrap().running == 1).await;
        close_idle_apps(&app, now + 600_001);
        assert!(
            !launching.is_finished(),
            "launch bookkeeping needs the lifecycle lock"
        );
        assert_eq!(unsafe { libc::kill(first, 0) }, 0);
        drop(guard);
        let second = crate::test_wait::timeout(launching)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .0["pid"]
            .as_i64()
            .unwrap() as i32;
        close_idle_apps(&app, now + 600_002);
        // Drain a cleanup already scheduled by the tick, if any.
        let guard = app.lifecycle("t1").lock_owned().await;
        assert_eq!(unsafe { libc::kill(first, 0) }, 0);
        assert_eq!(unsafe { libc::kill(second, 0) }, 0);
        drop(guard);
        close_apps(&app, "t1").await.unwrap();
        assert_reaped(first);
        assert_reaped(second);
    }

    #[tokio::test]
    async fn fixture_launches_are_admitted_ahead_of_a_queued_worker_check() {
        for building in [false, true] {
            let dir = TestDir::new();
            let app = fixture(&dir);
            let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
            let mut held = vec![
                pool.acquire("busy-1".into(), 2, false).await.unwrap(),
                pool.acquire("busy-2".into(), 2, false).await.unwrap(),
            ];
            let worker = {
                let pool = pool.clone();
                tokio::spawn(async move { pool.acquire("queued".into(), 2, false).await })
            };
            wait_for(|| pool.status().unwrap().waiting == 1).await;
            // An admitted launch keeps its slot while it waits for the lifecycle lock.
            let lifecycle = app.lifecycle("t1").lock_owned().await;
            let launching = tokio::spawn(execute(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Action::Launch {
                    path: "/bin/sleep".into(),
                    build: building.then(|| "echo built".into()),
                    env: vec![],
                    args: vec!["120".into()],
                }),
            ));
            wait_for(|| pool.status().unwrap().waiting == 2).await;
            held.pop();
            wait_for(|| {
                let status = pool.status().unwrap();
                (status.running, status.waiting) == (2, 1)
            })
            .await;
            assert_eq!(
                pool.status().unwrap().positions,
                [("queued".to_owned(), 1)],
                "the launch (build: {building}) is admitted before the queued worker check"
            );
            assert!(!worker.is_finished());
            drop(lifecycle);
            let pid = crate::test_wait::timeout(launching)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .0["pid"]
                .as_i64()
                .unwrap() as i32;
            let _worker = crate::test_wait::timeout(worker)
                .await
                .expect("the worker check runs once the launch releases its slot")
                .unwrap()
                .unwrap();
            close_apps(&app, "t1").await.unwrap();
            assert_reaped(pid);
        }
    }

    #[tokio::test]
    async fn fixture_build_holds_a_slot_and_failure_does_not_launch() {
        let dir = TestDir::new();
        let app = fixture(&dir);
        let result = execute(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Action::Launch {
                path: "/bin/sleep".into(),
                build: Some("echo built; exit 1".into()),
                env: vec![],
                args: vec!["120".into()],
            }),
        )
        .await;
        assert!(result.is_err());
        assert!(!app.cua.has_children("t1"));
        let pool = crate::check_slots::Pool::fixture(app.dot.join("check-slots"));
        assert_eq!(pool.status().unwrap().running, 0);
        assert!(
            std::fs::read_to_string(app.repo.join(".treadle/cua/build.log"))
                .unwrap()
                .contains("built")
        );
    }

    #[tokio::test]
    async fn permissions_endpoint_reports_probe_state_and_only_grants_working_capture() {
        use crate::cua::{Service, permissions::tests::Fake};
        use std::sync::atomic::Ordering;
        for (preflight, works, expected) in [
            (false, false, "denied"),
            (true, false, "not_working"),
            (true, true, "granted"),
        ] {
            let fake = Arc::new(Fake::default());
            fake.preflight.store(preflight, Ordering::Relaxed);
            fake.captures_work.store(works, Ordering::Relaxed);
            let mut app = test_support::app();
            Arc::get_mut(&mut app).unwrap().cua =
                Service::with_permission_backend(Box::new(fake.clone()));
            let response = permissions(State(app.clone()), Query(PermissionQuery::default()))
                .await
                .unwrap();
            let value = serde_json::to_value(response.0).unwrap();
            assert_eq!(value["screen_recording_state"], expected);
            assert_eq!(value["screen_recording"], expected == "granted");
            fake.captures_work.store(false, Ordering::Relaxed);
            let response = permissions(State(app), Query(PermissionQuery { refresh: true }))
                .await
                .unwrap();
            assert!(!response.0.screen_recording);
        }
    }

    fn fixture(directory: &TestDir) -> Shared {
        let mut app = test_support::app();
        let settings = Arc::get_mut(&mut app).unwrap();
        settings.repo = directory.0.clone();
        settings.dot = directory.0.join(".treadle");
        settings.state_file = settings.dot.join("state.json");
        std::fs::create_dir_all(&settings.dot).unwrap();
        for id in ["t1", "t2"] {
            let mut task = test_support::task();
            task.id = id.into();
            task.worktree = Some(directory.0.clone());
            task.workspace = (id == "t2").then(|| "t1".into());
            task.add_step("Work".into(), None);
            settings.store.lock().unwrap().tasks.push(task);
        }
        app
    }

    #[test]
    fn cursor_uses_the_workspace_display_name() {
        let directory = TestDir::new();
        let app = fixture(&directory);
        app.with_task("t1", |task| {
            task.title = "A very long request title which must never reach the cursor".into();
            task.branch = Some("treadle/request-workspaces".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(cursor_label(&app, "t1").unwrap(), "request-workspaces");
        assert_eq!(cursor_label(&app, "t2").unwrap(), "request-workspaces");
        app.with_task("t1", |task| {
            task.label = Some("Login fix".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(cursor_label(&app, "t1").unwrap(), "Login fix");
        assert_eq!(cursor_label(&app, "t2").unwrap(), "Login fix");
        app.with_task("t1", |task| {
            task.label = Some("  ".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(cursor_label(&app, "t1").unwrap(), "request-workspaces");
        assert_eq!(cursor_label(&app, ROOT).unwrap(), "Default");
        app.with_task("t1", |task| {
            task.branch = None;
            task.title = "Folder workspace".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(cursor_label(&app, "t1").unwrap(), "Folder workspace");
        assert_eq!(cursor_label(&app, "t2").unwrap(), "Folder workspace");
    }

    async fn launch(app: &Shared, id: &str, path: &str, args: &[&str]) -> i32 {
        execute(
            State(app.clone()),
            UrlPath(id.into()),
            Json(Action::Launch {
                build: None,
                path: path.into(),
                env: vec![],
                args: args.iter().map(|s| (*s).into()).collect(),
            }),
        )
        .await
        .unwrap()
        .0["pid"]
            .as_i64()
            .unwrap() as i32
    }

    fn assert_reaped(pid: i32) {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "app still exists");
        assert_eq!(
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    async fn wait_reaped(pid: i32) {
        crate::test_wait::timeout(async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("launched app was reaped");
        assert_reaped(pid);
    }

    #[tokio::test]
    async fn close_pid_and_all_refuse_other_tasks_and_reap_only_owned_apps() {
        let directory = TestDir::new();
        let app = fixture(&directory);
        let first = launch(&app, "t1", "/bin/sleep", &["120"]).await;
        let second = launch(&app, "t1", "/bin/sleep", &["120"]).await;
        let other = launch(&app, "t2", "/bin/sleep", &["120"]).await;
        let close = |pid, all| Json(Action::Close { pid, all });
        let error = execute(
            State(app.clone()),
            UrlPath("t1".into()),
            close(Some(other as u32), false),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(error["ok"], false);
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("was not launched by task t1")
        );
        assert_eq!(unsafe { libc::kill(other, 0) }, 0);
        let closed = execute(
            State(app.clone()),
            UrlPath("t1".into()),
            close(Some(first as u32), false),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(closed, serde_json::json!({"closed":[first]}));
        assert_reaped(first);
        assert_eq!(unsafe { libc::kill(second, 0) }, 0);
        let closed = execute(State(app.clone()), UrlPath("t1".into()), close(None, true))
            .await
            .unwrap()
            .0;
        assert_eq!(closed, serde_json::json!({"closed":[second]}));
        assert_reaped(second);
        assert_eq!(unsafe { libc::kill(other, 0) }, 0);
        let _ = execute(State(app.clone()), UrlPath("t2".into()), close(None, true))
            .await
            .unwrap();
        assert_reaped(other);
        assert_eq!(
            execute(State(app), UrlPath("t1".into()), close(None, true))
                .await
                .unwrap()
                .0,
            serde_json::json!({"closed":[]})
        );
    }

    #[tokio::test]
    async fn close_gives_sigterm_a_grace_period_and_kills_a_stubborn_app_after_three_seconds() {
        let directory = TestDir::new();
        let app = fixture(&directory);
        for stubborn in [false, true] {
            let script = if stubborn {
                "trap '' TERM; echo ready > ready; exec sleep 120"
            } else {
                "trap 'echo terminated > terminated; exit 0' TERM; echo ready > ready; while :; do sleep 1; done"
            };
            let pid = launch(&app, "t1", "/bin/sh", &["-c", script]).await;
            crate::test_wait::timeout(async {
                while !directory.0.join("ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let started = std::time::Instant::now();
            let _ = execute(
                State(app.clone()),
                UrlPath("t1".into()),
                Json(Action::Close {
                    pid: Some(pid as u32),
                    all: false,
                }),
            )
            .await
            .unwrap();
            // The lower bound and the marker show the grace period; the upper
            // bound only rules out a hang, so it is the shared budget.
            if stubborn {
                assert!(started.elapsed() >= Duration::from_secs(3));
            } else {
                assert!(
                    directory.0.join("terminated").exists(),
                    "SIGTERM handler ran before close returned"
                );
            }
            assert!(started.elapsed() < crate::test_wait::LIMIT);
            assert_reaped(pid);
            std::fs::remove_file(directory.0.join("ready")).unwrap();
        }
    }

    #[tokio::test]
    async fn step_done_file_events_and_http_updates_close_launched_apps() {
        for http in [false, true] {
            let directory = TestDir::new();
            let app = fixture(&directory);
            let pid = launch(&app, "t1", "/bin/sleep", &["120"]).await;
            if http {
                let _ = super::super::tasks::update_step(
                    State(app.clone()),
                    UrlPath(("t1".into(), "1".into())),
                    Json(serde_json::from_value(serde_json::json!({"status":"done"})).unwrap()),
                )
                .await
                .unwrap();
            } else {
                crate::client::append_event(
                    &directory.0.join(".treadle"),
                    "events.jsonl",
                    &AgentEvent::Step {
                        id: "1".into(),
                        status: Some(StepStatus::Done),
                        summary: None,
                        verification: None,
                        note: None,
                    },
                )
                .unwrap();
                super::super::monitor::apply_events(&app).await.unwrap();
                wait_reaped(pid).await;
            }
            assert_eq!(app.task("t1").unwrap().steps[0].status, StepStatus::Done);
            assert_reaped(pid);
        }
    }

    #[tokio::test]
    async fn verdict_closes_apps_even_when_automatic_hibernation_is_disabled() {
        let directory = TestDir::new();
        let app = fixture(&directory);
        app.config.lock().unwrap().hibernate = crate::config::Hibernate::Off;
        app.with_task("t1", |task| {
            task.review = Some(crate::review::Review {
                criteria: Vec::new(),
                visual: None,
                reviewer: "t2".into(),
                state: crate::review::ReviewState::Running,
                summary: None,
                at_steps: 1,
                requested_at: 1,
                finished_at: None,
                pin: Default::default(),
            });
            Ok(())
        })
        .unwrap();
        app.with_task("t2", |task| {
            task.review_of = Some("t1".into());
            Ok(())
        })
        .unwrap();
        let pid = launch(&app, "t2", "/bin/sleep", &["120"]).await;
        crate::client::append_event(
            &directory.0.join(".treadle"),
            "events-t2.jsonl",
            &AgentEvent::Review {
                criteria: Vec::new(),
                verdict: crate::review::Verdict::Pass,
                summary: "Reviewed".into(),
            },
        )
        .unwrap();
        super::super::monitor::apply_events(&app).await.unwrap();
        assert_eq!(
            app.task("t1").unwrap().review.unwrap().state,
            crate::review::ReviewState::Passed
        );
        wait_reaped(pid).await;
    }

    #[tokio::test]
    async fn idle_apps_close_only_after_ten_continuous_minutes_and_work_resets_the_timer() {
        let directory = TestDir::new();
        let app = fixture(&directory);
        let term = test_support::test_terminal().await;
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        let pid = launch(&app, "t1", "/bin/sleep", &["120"]).await;
        let start = now_ms();
        let hook = |state, at| {
            app.agent_states
                .lock()
                .unwrap()
                .insert("t1".into(), crate::monitor::HookState::new(state, at));
        };
        hook(AgentState::Idle, start);
        close_idle_apps(&app, start);
        close_idle_apps(&app, start + 600_000);
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        // A pass while t1's lifecycle lock is held finishes before the lock is
        // released, and leaves the app running.
        let guard = app.lifecycle("t1").lock_owned().await;
        let cleaner = app.clone();
        crate::test_wait::timeout(tokio::task::spawn_blocking(move || {
            close_idle_apps(&cleaner, start + 600_001)
        }))
        .await
        .expect("idle close waited for the held lifecycle lock")
        .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        drop(guard);
        close_idle_apps(&app, start + 600_001);
        wait_reaped(pid).await;

        let pid = launch(&app, "t1", "/bin/sleep", &["120"]).await;
        hook(AgentState::Idle, start + 600_002);
        close_idle_apps(&app, start + 600_002);
        close_idle_apps(&app, start + 1_200_002);
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        hook(AgentState::Working, start + 1_200_003);
        close_idle_apps(&app, start + 1_200_003);
        hook(AgentState::Idle, start + 1_200_004);
        close_idle_apps(&app, start + 1_200_004);
        close_idle_apps(&app, start + 1_800_004);
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        close_idle_apps(&app, start + 1_800_005);
        wait_reaped(pid).await;
        term.kill_and_wait().await;
        // An exited worker cannot leave its launches indefinitely either.
        let pid = launch(&app, "t2", "/bin/sleep", &["120"]).await;
        close_idle_apps(&app, start);
        close_idle_apps(&app, start + 600_001);
        wait_reaped(pid).await;
    }

    #[tokio::test]
    async fn pause_and_close_hibernation_close_launched_apps() {
        use crate::{
            config::Hibernate,
            model::{Agent, Session},
        };
        for mode in [Hibernate::Pause, Hibernate::Close] {
            let directory = TestDir::new();
            let app = fixture(&directory);
            let term = test_support::test_terminal().await;
            app.terms.lock().unwrap().insert("t1".into(), term.clone());
            app.with_run("t1", |run| {
                run.running = true;
                run.session = Some(Session {
                    agent: Agent::Claude,
                    id: "fixture".into(),
                });
            })
            .unwrap();
            app.agent_states.lock().unwrap().insert(
                "t1".into(),
                crate::monitor::HookState::new(AgentState::Idle, now_ms()),
            );
            let pid = launch(&app, "t1", "/bin/sleep", &["120"]).await;
            tokio::time::sleep(Duration::from_millis(1550)).await;
            super::super::lifecycle::hibernate_as_locked(&app, "t1", false, mode)
                .await
                .unwrap();
            assert_reaped(pid);
            assert!(app.run("t1").unwrap().hibernated);
            assert_eq!(app.run("t1").unwrap().paused, mode == Hibernate::Pause);
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn externally_killed_app_is_reaped() {
        let app = test_support::app();
        tokio::spawn(reap_apps(Arc::downgrade(&app)));
        let pid = launch(&app, ROOT, "/bin/sleep", &["30"]).await;
        assert!(app.cua.has_children(ROOT));
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        crate::test_wait::timeout(async {
            while app.cua.has_children(ROOT) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("externally stopped app was reaped");
        assert_reaped(pid);
    }

    #[tokio::test]
    async fn normally_exited_app_is_reaped_without_another_cua_request() {
        let app = test_support::app();
        tokio::spawn(reap_apps(Arc::downgrade(&app)));
        let Json(result) = execute(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Json(Action::Launch {
                path: "/bin/sh".into(),
                build: None,
                env: vec![],
                args: vec!["-c".into(), "exit 0".into()],
            }),
        )
        .await
        .unwrap();
        let pid = result["pid"].as_i64().unwrap() as i32;
        crate::test_wait::timeout(async {
            while app.cua.has_children(ROOT) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("exited app reaped");
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }

    #[tokio::test]
    async fn daemon_launches_in_task_cwd_and_stop_kills_and_prevents_relaunch() {
        let directory = TestDir::new();
        let app = test_support::app();
        let mut task = test_support::task();
        task.worktree = Some(directory.0.clone());
        app.store.lock().unwrap().tasks.push(task);
        let action = || Action::Launch {
            build: None,
            path: "/bin/sleep".into(),
            env: vec![],
            args: vec!["120".into()],
        };
        let Json(result) = execute(State(app.clone()), UrlPath("t1".into()), Json(action()))
            .await
            .unwrap();
        let pid = result["pid"].as_i64().unwrap() as i32;
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        let _ = super::super::lifecycle::kill(State(app.clone()), UrlPath("t1".into()))
            .await
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            execute(State(app), UrlPath("t1".into()), Json(action()))
                .await
                .unwrap_err()
                .0,
            StatusCode::CONFLICT
        );
    }
}
