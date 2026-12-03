use super::{ApiError, ApiResult, ROOT, Shared, conflict, shells::ShellSession};
use crate::{agents, model::Shell, pty::Spawn};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use std::net::TcpListener;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Options {
    pub action: Action,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    #[default]
    Start,
    Stop,
    Restart,
}

pub(super) async fn run(
    State(app): State<Shared>,
    Path(workspace): Path<String>,
    body: Option<Json<Options>>,
) -> ApiResult<Option<Shell>> {
    if crate::pty::Host::in_blocking_pool() {
        return run_blocking(State(app), Path(workspace), body).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(run_blocking(State(app), Path(workspace), body))
    })
    .await
}

async fn run_blocking(
    State(app): State<Shared>,
    Path(workspace): Path<String>,
    body: Option<Json<Options>>,
) -> ApiResult<Option<Shell>> {
    let options = body.map(|v| v.0).unwrap_or_default();
    let lifecycle = app.lifecycle(&workspace);
    let _guard = lifecycle.lock().await;
    super::shells::reattach(&app)?;
    let cwd = if workspace == ROOT {
        app.repo.clone()
    } else {
        let task = app.task(&workspace)?;
        if task.workspace.is_some() {
            return Err(conflict("Run requires a workspace owner"));
        }
        if task.setup.is_some() {
            return Err(conflict("worktree setup is unfinished"));
        }
        task.worktree
            .ok_or_else(|| conflict("workspace has no worktree"))?
    };
    let existing = app
        .shells
        .lock()
        .unwrap()
        .live
        .values()
        .find(|s| s.shell.task == workspace && s.shell.is_run)
        .map(|s| (s.shell.clone(), s.number, s.term.clone()));
    if let Some((shell, _, term)) = &existing {
        if options.action == Action::Start && term.exit_code().is_none() {
            return Ok(Json(Some(shell.clone())));
        }
        if options.action != Action::Start {
            term.stop_owned().await?;
        }
    }
    if options.action == Action::Stop {
        reserve_port(&app, &workspace)?;
        return Ok(Json(existing.map(|(mut shell, _, _)| {
            shell.running = false;
            shell
        })));
    }
    let config = app.reload_config();
    let command = config
        .workspaces
        .run
        .clone()
        .filter(|command| !command.trim().is_empty())
        .ok_or_else(|| conflict("Configure workspaces.run before starting the app"))?;
    if command.contains('\0') {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Run command contains NUL".into(),
        ));
    }
    let port = reserve_port(&app, &workspace)?;
    let mut env = agents::env(
        &workspace,
        &cwd,
        &app.exe,
        &app.terminal_settings.read().unwrap(),
        &config.agent_env,
    );
    env.push(("TREADLE_WORKSPACE".into(), workspace.clone()));
    env.push(("TREADLE_PORT".into(), port.to_string()));
    let (cols, rows) = match (options.cols, options.rows) {
        (Some(cols), Some(rows)) if cols > 0 && rows > 0 => (cols, rows),
        (None, None) => *app.term_size.lock().unwrap(),
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "cols and rows must both be positive".into(),
            ));
        }
    };
    let host = app.pty_host()?;
    let mut shells = app.shells.lock().unwrap();
    let (mut shell, number) = existing
        .map(|(s, n, _)| (s, n))
        .unwrap_or_else(|| shells.allocate(&workspace, cwd.clone()));
    shell.title = "Run".into();
    shell.cwd = cwd;
    shell.is_run = true;
    shell.running = true;
    shell.run_generation += 1;
    shell.ports.clear();
    // Keep the port unavailable until immediately before the child can bind it.
    shells.run_ports.get_mut(&workspace).unwrap().1.take();
    let term = super::shells::spawn_hosted_shell(
        &app,
        &host,
        &mut shells,
        &shell,
        number,
        Spawn {
            program: "/bin/sh",
            args: &["-lc".into(), command],
            cwd: &shell.cwd,
            env: &env,
            cols,
            rows,
        },
    )?;
    shells.live.insert(
        shell.id.clone(),
        ShellSession {
            shell: shell.clone(),
            number,
            term,
        },
    );
    Ok(Json(Some(shell)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;
    #[tokio::test]
    async fn hosted_run_reattaches_the_same_tab_generation_and_bound_listener_port() {
        let directory = super::super::test_support::TestDir::new();
        let mut app = super::super::test_support::app();
        let state = Arc::get_mut(&mut app).unwrap();
        state.repo = directory.0.clone();
        state.dot = directory.0.join(".treadle");
        state.config_file = directory.0.join("config.json");
        state.global_config_file = directory.0.join("global.json");
        std::fs::create_dir_all(&state.dot).unwrap();
        std::fs::write(&state.config_file, serde_json::json!({"workspaces":{"run":
            "/usr/bin/python3 -u -c 'import os,socket,time; s=socket.socket(); s.bind((\"127.0.0.1\",int(os.environ[\"TREADLE_PORT\"]))); s.listen(); print(\"LISTEN\",flush=True); time.sleep(60)'"
        }}).to_string()).unwrap();
        let shell = run(State(app.clone()), Path(ROOT.into()), None)
            .await
            .unwrap()
            .0
            .unwrap();
        let original = app.shell_term(&shell.id).unwrap();
        crate::test_wait::timeout(async {
            while !original.lines(10).join("\n").contains("LISTEN") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let port = app.shells.lock().unwrap().run_ports[ROOT].0;
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
        *app.shells.lock().unwrap() = super::super::shells::load(&app.dot).unwrap();
        super::super::shells::reattach(&app).unwrap();
        let attached = app.shell_term(&shell.id).unwrap();
        assert_eq!(original.pid(), attached.pid());
        assert_eq!(
            original.hosted_info().unwrap().target,
            attached.hosted_info().unwrap().target
        );
        assert_eq!(
            attached.hosted_info().unwrap().kind,
            crate::pty_host::wire::TerminalKind::Run
        );
        let same = run(State(app.clone()), Path(ROOT.into()), None)
            .await
            .unwrap()
            .0
            .unwrap();
        assert_eq!(shell.id, same.id);
        assert_eq!(shell.run_generation, same.run_generation);
        assert_eq!(app.shells.lock().unwrap().run_ports[ROOT].0, port);
        assert!(app.shells.lock().unwrap().run_ports[ROOT].1.is_none());
        super::super::shells::delete_shell(State(app.clone()), Path(shell.id))
            .await
            .unwrap();
        assert!(attached.exit_code().is_some());
    }
    #[tokio::test]
    async fn workspace_runs_reuse_tabs_set_environment_and_stop_independently() {
        let directory = super::super::test_support::TestDir::new();
        let worktree = directory.0.join("worktree");
        std::fs::create_dir(&worktree).unwrap();
        let mut app = super::super::test_support::app();
        let state = Arc::get_mut(&mut app).unwrap();
        state.repo = directory.0.clone();
        state.config_file = directory.0.join("config.json");
        state.global_config_file = directory.0.join("global.json");
        std::fs::write(&state.config_file, serde_json::json!({"workspaces":{"run":r#"printf 'RUN:%s:%s:%s\n' "$TREADLE_WORKSPACE" "$TREADLE_PORT" "$PWD"; exec sleep 30"#}}).to_string()).unwrap();
        let mut task = super::super::test_support::task();
        task.worktree = Some(worktree.clone());
        app.store.lock().unwrap().tasks.push(task);
        let mut launched = Vec::new();
        for workspace in [ROOT, "t1"] {
            let shell = run(State(app.clone()), Path(workspace.into()), None)
                .await
                .unwrap()
                .0
                .unwrap();
            let term = app.shells.lock().unwrap().live[&shell.id].term.clone();
            crate::test_wait::timeout(async {
                while !term
                    .lines(20)
                    .join("\n")
                    .contains(&format!("RUN:{workspace}:"))
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let output = term.lines(20).join("\n");
            assert!(
                output.contains(if workspace == ROOT {
                    directory.0.to_str().unwrap()
                } else {
                    worktree.to_str().unwrap()
                }),
                "{output}"
            );
            let same = run(State(app.clone()), Path(workspace.into()), None)
                .await
                .unwrap()
                .0
                .unwrap();
            assert_eq!(same.id, shell.id);
            launched.push((shell, term));
        }
        {
            let shells = app.shells.lock().unwrap();
            assert_ne!(shells.run_ports[ROOT].0, shells.run_ports["t1"].0);
        }
        let _ = run(
            State(app.clone()),
            Path(ROOT.into()),
            Some(Json(Options {
                action: Action::Stop,
                ..Default::default()
            })),
        )
        .await
        .unwrap();
        assert!(launched[0].1.exit_code().is_some());
        assert!(launched[1].1.exit_code().is_none());
        let restarted = run(
            State(app.clone()),
            Path(ROOT.into()),
            Some(Json(Options {
                action: Action::Restart,
                ..Default::default()
            })),
        )
        .await
        .unwrap()
        .0
        .unwrap();
        assert_eq!(restarted.id, launched[0].0.id);
        assert!(restarted.run_generation > launched[0].0.run_generation);
        for workspace in [ROOT, "t1"] {
            let _ = run(
                State(app.clone()),
                Path(workspace.into()),
                Some(Json(Options {
                    action: Action::Stop,
                    ..Default::default()
                })),
            )
            .await
            .unwrap();
            let _ = run(
                State(app.clone()),
                Path(workspace.into()),
                Some(Json(Options {
                    action: Action::Stop,
                    ..Default::default()
                })),
            )
            .await
            .unwrap();
        }
    }
}

fn reserve_port(app: &Shared, workspace: &str) -> anyhow::Result<u16> {
    let mut shells = app.shells.lock().unwrap();
    if let Some((port, Some(_))) = shells.run_ports.get(workspace) {
        return Ok(*port);
    }
    let previous = shells.run_ports.get(workspace).map(|(port, _)| *port);
    let listener = loop {
        let candidate = previous
            .and_then(|port| TcpListener::bind(("127.0.0.1", port)).ok())
            .map(Ok)
            .unwrap_or_else(|| TcpListener::bind(("127.0.0.1", 0)))?;
        let port = candidate.local_addr()?.port();
        if !shells
            .run_ports
            .iter()
            .any(|(id, (reserved, _))| id != workspace && *reserved == port)
        {
            break candidate;
        }
        // Holding a duplicate candidate while requesting another prevents immediate reuse.
        let next = TcpListener::bind(("127.0.0.1", 0))?;
        if !shells.run_ports.iter().any(|(id, (reserved, _))| {
            id != workspace && *reserved == next.local_addr().map(|a| a.port()).unwrap_or(0)
        }) {
            break next;
        }
    };
    let port = listener.local_addr()?.port();
    shells
        .run_ports
        .insert(workspace.into(), (port, Some(listener)));
    Ok(port)
}
