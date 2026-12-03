use super::{ApiError, ApiResult, App, ROOT, Shared, conflict, not_found};
use crate::agents;
use crate::model::{Agent, Shell};
use crate::pty::{Host, Spawn, Terminal};
use crate::pty_host::{
    discovery, runtime,
    wire::{HostIdentity, Id, Owner, Target, TerminalKind},
};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(super) struct ShellSession {
    pub(super) shell: Shell,
    pub(super) number: u64,
    pub(super) term: Arc<Terminal>,
}

#[derive(Default)]
pub(super) struct Shells {
    hosts: HashMap<String, Arc<Host>>,
    associations: HashMap<String, Association>,
    association_error: Option<String>,
    hidden_checks: std::collections::HashSet<String>,
    next: HashMap<String, u64>,
    saved: HashMap<String, (Shell, u64)>,
    checkpoint_snapshots: HashMap<String, [u8; 32]>,
    checkpoint_records: Option<[u8; 32]>,
    pub(super) live: HashMap<String, ShellSession>,
    pub(super) run_ports: HashMap<String, (u16, Option<std::net::TcpListener>)>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Association {
    shell: Shell,
    number: u64,
    host: HostIdentity,
    nonce: Id,
    target: Option<Target>,
    #[serde(default)]
    port: Option<u16>,
}

fn tenant(app: &App) -> Id {
    use sha2::{Digest, Sha256};
    Id::new(format!(
        "{:x}",
        Sha256::digest(app.repo.as_os_str().as_encoded_bytes())
    ))
    .unwrap()
}

fn host_root(app: &App) -> PathBuf {
    #[cfg(test)]
    {
        use sha2::{Digest, Sha256};
        let mut scope = Sha256::new();
        scope.update(app.global_config_file.as_os_str().as_encoded_bytes());
        scope.update([0]);
        scope.update(tenant(app).as_str().as_bytes());
        let identity = format!("{:x}", scope.finalize());
        return PathBuf::from("/tmp").join(format!("thf-{}", &identity[..16]));
    }
    #[cfg(not(test))]
    app.global_config_file
        .parent()
        .unwrap()
        .join("run/pty-hosts")
}

fn save_associations(app: &App, shells: &Shells) -> anyhow::Result<()> {
    runtime::private_write(&app.dot, "hosted-shells.json", |file| {
        serde_json::to_writer(file, &shells.associations)?;
        Ok(())
    })?;
    Ok(())
}

pub(super) fn forget_task_history(app: &App, task: &str) -> anyhow::Result<()> {
    let mut shells = app.shells.lock().unwrap();
    let terms: Vec<_> = shells
        .live
        .values()
        .filter(|session| session.shell.task == task && session.term.hosted_info().is_some())
        .map(|session| session.term.clone())
        .collect();
    anyhow::ensure!(
        terms
            .iter()
            .all(|term| term.hosted_info().is_some_and(|info| info.exit.is_some())),
        "task history cannot be deleted before the hosted processes exit"
    );
    let previous = shells.associations.clone();
    shells
        .associations
        .retain(|_, association| association.shell.task != task);
    if let Err(error) = save_associations(app, &shells) {
        shells.associations = previous;
        return Err(error);
    }
    drop(shells);
    for term in terms {
        term.acknowledge_exit()?;
    }
    Ok(())
}

impl App {
    pub(super) fn pty_host(&self) -> anyhow::Result<Arc<Host>> {
        let host = Host::select(
            &self.exe.with_file_name("treadle-pty-host"),
            &host_root(self),
            Id::new("machine").unwrap(),
            self.shells
                .lock()
                .unwrap()
                .hosts
                .values()
                .cloned()
                .collect(),
        )?;
        #[cfg(test)]
        {
            host.fixture_owner(&self.repo);
            if let Some(owner) = &self._test_dir {
                host.fixture_owner(&owner.0);
            }
        }
        self.shells
            .lock()
            .unwrap()
            .hosts
            .insert(host.manifest.identity.host.as_str().into(), host.clone());
        Ok(host)
    }

    pub(super) fn host_owner(&self, workspace: &str) -> anyhow::Result<Owner> {
        Ok(Owner {
            tenant: tenant(self),
            workspace: Id::new(workspace).map_err(anyhow::Error::msg)?,
        })
    }
}

/// Authenticate first; uncertain associations never fall through to cold shell launch.
pub(super) fn reattach(app: &Shared) -> anyhow::Result<()> {
    if let Some(error) = &app.shells.lock().unwrap().association_error {
        anyhow::bail!("hosted shell associations: {error}; do not cold restart");
    }
    let records: Vec<_> = app
        .shells
        .lock()
        .unwrap()
        .associations
        .values()
        .cloned()
        .collect();
    for association in records {
        if app
            .shells
            .lock()
            .unwrap()
            .live
            .get(&association.shell.id)
            .is_some_and(|session| {
                session
                    .term
                    .hosted_info()
                    .is_some_and(|info| association.target.as_ref() == Some(&info.target))
            })
        {
            continue;
        }
        anyhow::ensure!(
            association.shell.id == format!("{}.{}", association.shell.task, association.number),
            "invalid shell namespace association"
        );
        let manifest =
            discovery::read_manifest(&host_root(app).join(association.host.host.as_str()))?;
        anyhow::ensure!(
            manifest.identity == association.host,
            "shell host identity changed"
        );
        let host = if discovery::confirmed_dead(&manifest) {
            Host::closed(manifest)?
        } else {
            if let Some(host) = app
                .shells
                .lock()
                .unwrap()
                .hosts
                .get(association.host.host.as_str())
                .cloned()
            {
                host
            } else {
                Host::shared(manifest)?
            }
        };
        let info = if discovery::confirmed_dead(&host.manifest) {
            discovery::read_info(
                &host.manifest,
                &association
                    .target
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("shell creation outcome uncertain"))?
                    .terminal,
            )?
        } else {
            host.list()?
                .into_iter()
                .find(|info| info.nonce == association.nonce)
                .ok_or_else(|| {
                    anyhow::anyhow!("shell creation outcome uncertain; do not restart")
                })?
        };
        anyhow::ensure!(
            info.owner.tenant == tenant(app)
                && info.owner.workspace.as_str() == association.shell.task
                && info.nonce == association.nonce
                && matches!(info.kind, TerminalKind::Shell | TerminalKind::Run)
                && association
                    .target
                    .as_ref()
                    .is_none_or(|target| *target == info.target),
            "shell host association mismatch"
        );
        if association.target.is_none() {
            let mut shells = app.shells.lock().unwrap();
            shells
                .associations
                .get_mut(&association.shell.id)
                .unwrap()
                .target = Some(info.target.clone());
            save_associations(app, &shells)?;
        }
        let callback = shell_exit_callback(app, association.shell.id.clone(), info.target.clone());
        let mut shells = app.shells.lock().unwrap();
        let term = host.reattach(info, app.terminal_settings.clone(), callback)?;
        if association.shell.is_run
            && let Some(port) = association.port
        {
            shells
                .run_ports
                .insert(association.shell.task.clone(), (port, None));
        }
        shells
            .hosts
            .insert(host.manifest.identity.host.as_str().into(), host);
        shells.saved.remove(&association.shell.id);
        shells
            .next
            .entry(association.shell.task.clone())
            .and_modify(|number| *number = (*number).max(association.number))
            .or_insert(association.number);
        shells.live.insert(
            association.shell.id.clone(),
            ShellSession {
                shell: association.shell,
                number: association.number,
                term,
            },
        );
    }
    Ok(())
}

impl Shells {
    pub(super) fn allocate(&mut self, task: &str, cwd: PathBuf) -> (Shell, u64) {
        let number = self.next.entry(task.to_string()).or_default();
        *number += 1;
        (
            Shell {
                check: None,
                run_generation: 0,
                ports: Vec::new(),
                is_run: false,
                foreground: None,
                running: false,
                id: format!("{task}.{number}"),
                task: task.to_string(),
                title: format!("Shell {number}"),
                cwd,
                process: None,
            },
            *number,
        )
    }

    fn view(&self, task: &str) -> Vec<Shell> {
        let mut shells: Vec<_> = self
            .live
            .values()
            .filter(|s| {
                s.shell.task == task
                    && !self.hidden_checks.contains(&s.shell.id)
                    && (s.shell.check.is_some()
                        || s.shell.is_run
                        || s.term.exit_code().is_none()
                        || s.term.closed_when_idle())
            })
            .collect();
        shells.sort_by_key(|s| s.number);
        let mut result: Vec<_> = shells.into_iter().map(|s| s.shell.clone()).collect();
        result.extend(
            self.saved
                .values()
                .filter(|(shell, _)| shell.task == task)
                .map(|(shell, _)| shell.clone()),
        );
        result
    }
}

impl App {
    pub(super) fn publish_check(
        &self,
        task: &str,
        cwd: &std::path::Path,
        term: Arc<Terminal>,
        check: crate::model::CheckShell,
        new_run: bool,
    ) {
        let mut shells = self.shells.lock().unwrap();
        let existing = shells
            .live
            .values()
            .find(|session| session.shell.task == task && session.shell.check.is_some())
            .map(|session| (session.shell.clone(), session.number));
        let (mut shell, number) = existing.unwrap_or_else(|| shells.allocate(task, cwd.into()));
        if new_run {
            shells.hidden_checks.remove(&shell.id);
        }
        shell.title = "Check".into();
        shell.check = Some(check);
        shell.running = true;
        shell.run_generation += 1;
        shells.live.insert(
            shell.id.clone(),
            ShellSession {
                shell,
                number,
                term,
            },
        );
    }

    pub(super) fn finish_check(&self, task: &str, passed: bool) {
        if let Some(session) = self
            .shells
            .lock()
            .unwrap()
            .live
            .values_mut()
            .find(|session| session.shell.task == task && session.shell.check.is_some())
        {
            session.shell.check.as_mut().unwrap().passed = Some(passed);
            session.shell.running = false;
        }
    }

    pub(super) async fn refresh_shell_ports(&self) {
        let sessions: Vec<_> = self
            .shells
            .lock()
            .unwrap()
            .live
            .iter()
            .map(|(id, session)| (id.clone(), session.shell.is_run, session.term.clone()))
            .collect();
        let samples = tokio::task::spawn_blocking(move || {
            sessions
                .into_iter()
                .map(|(id, is_run, term)| {
                    let running = if is_run {
                        term.exit_code().is_none()
                    } else {
                        term.foreground().1
                    };
                    let ports = if running && term.scan_ports() {
                        term.pid()
                            .map(crate::shell_ports::listening)
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    (id, term, ports)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let mut shells = self.shells.lock().unwrap();
        for (id, term, ports) in samples {
            if let Some(session) = shells.live.get_mut(&id)
                && Arc::ptr_eq(&session.term, &term)
            {
                session.shell.ports = ports;
            }
        }
    }

    pub(super) fn shell_views(&self, task: &str) -> Vec<Shell> {
        let shells = self.shells.lock().unwrap();
        shells
            .view(task)
            .into_iter()
            .map(|mut shell| {
                if let Some(session) = shells.live.get(&shell.id) {
                    let (foreground, running) = session.term.foreground();
                    shell.foreground = foreground;
                    shell.running = if let Some(check) = &shell.check {
                        check.passed.is_none()
                    } else if shell.is_run {
                        session.term.exit_code().is_none()
                    } else {
                        running
                    };
                }
                shell.process = self.process(shells.live.get(&shell.id).map(|s| &s.term));
                shell
            })
            .collect()
    }

    pub(super) fn shell_term(&self, id: &str) -> Option<Arc<Terminal>> {
        self.shells
            .lock()
            .unwrap()
            .live
            .get(id)
            .filter(|s| {
                s.shell.check.is_some() || s.term.exit_code().is_none() || s.term.closed_when_idle()
            })
            .map(|s| s.term.clone())
    }
}

#[derive(Default, Deserialize)]
pub(super) struct ShellOptions {
    title: Option<String>,
    command: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
}

pub(super) async fn create_shell(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<ShellOptions>>,
) -> ApiResult<Shell> {
    if crate::pty::Host::in_blocking_pool() {
        return create_shell_blocking(State(app), UrlPath(id), body).await;
    }

    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || {
        executor.block_on(create_shell_blocking(State(app), UrlPath(id), body))
    })
    .await
}

async fn create_shell_blocking(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    body: Option<Json<ShellOptions>>,
) -> ApiResult<Shell> {
    let options = body.map(|Json(options)| options).unwrap_or_default();
    let viewport = match (options.cols, options.rows) {
        (Some(cols), Some(rows)) if cols > 0 && rows > 0 => Some((cols, rows)),
        (None, None) => None,
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "cols and rows must both be positive".into(),
            ));
        }
    };
    let title = options.title;
    if options
        .command
        .as_ref()
        .is_some_and(|command| command.contains('\0'))
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "command contains NUL".into(),
        ));
    }
    if title.as_ref().is_some_and(|title| title.trim().is_empty()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "shell title must not be blank".into(),
        ));
    }
    let lifecycle = app.lifecycle(&id);
    let _guard = lifecycle.lock().await;
    let cwd = if id == ROOT {
        app.repo.clone()
    } else {
        let task = app.task(&id)?;
        if task.setup.is_some() {
            return Err(conflict(
                "worktree setup is unfinished; retry or start anyway first",
            ));
        }
        task.worktree
            .ok_or_else(|| conflict("task has no worktree; dispatch it first"))?
    };
    let mut launch = agents::launch(Agent::Shell, &app.exe, &[], None)?;
    if let Some(command) = options.command {
        launch.program = "/bin/sh".into();
        launch.args = vec!["-lc".into(), command];
    }
    let config = app.reload_config();
    let env = agents::env(
        &id,
        &cwd,
        &app.exe,
        &app.terminal_settings.read().unwrap(),
        &config.agent_env,
    );
    let (cols, rows) = viewport.unwrap_or_else(|| *app.term_size.lock().unwrap());
    let host = app.pty_host()?;
    let mut shells = app.shells.lock().unwrap();
    let (mut shell, number) = shells.allocate(&id, cwd);
    if let Some(title) = title {
        shell.title = title;
    }
    let term = spawn_hosted_shell(
        &app,
        &host,
        &mut shells,
        &shell,
        number,
        Spawn {
            program: &launch.program,
            args: &launch.args,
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
    Ok(Json(shell))
}

pub(super) fn spawn_hosted_shell(
    app: &Shared,
    host: &Arc<Host>,
    shells: &mut Shells,
    shell: &Shell,
    number: u64,
    spec: Spawn<'_>,
) -> anyhow::Result<Arc<Terminal>> {
    let nonce = runtime::new_id()?;
    let previous = shells
        .live
        .get(&shell.id)
        .map(|session| session.term.clone());
    if let Some(term) = &previous {
        anyhow::ensure!(
            term.exit_code().is_some(),
            "previous shell process has not exited"
        );
    }
    shells.associations.insert(
        shell.id.clone(),
        Association {
            shell: shell.clone(),
            number,
            host: host.manifest.identity.clone(),
            nonce: nonce.clone(),
            target: None,
            port: shell
                .is_run
                .then(|| shells.run_ports.get(&shell.task).map(|(port, _)| *port))
                .flatten(),
        },
    );
    save_associations(app, shells)?;
    // Keep registration and exit cleanup under the same lock, even for an immediate exit.
    let info = host.create_info(
        nonce,
        if shell.is_run {
            TerminalKind::Run
        } else {
            TerminalKind::Shell
        },
        app.host_owner(&shell.task)?,
        spec,
        &app.terminal_settings.read().unwrap(),
    );
    let info = match info {
        Ok(info) => info,
        Err(error) => {
            if error.is::<crate::pty_host::client::RemoteError>() {
                shells.associations.remove(&shell.id);
                save_associations(app, shells)?;
            }
            return Err(error);
        }
    };
    shells.associations.get_mut(&shell.id).unwrap().target = Some(info.target.clone());
    save_associations(app, shells)?;
    let callback = shell_exit_callback(app, shell.id.clone(), info.target.clone());
    let term = host.reattach(info, app.terminal_settings.clone(), callback)?;
    if let Some(previous) = previous {
        previous.acknowledge_exit()?;
    }
    Ok(term)
}

fn shell_exit_callback(
    app: &Shared,
    exit_id: String,
    exit_target: Target,
) -> impl FnOnce(i32) + Send + 'static {
    let exit_app = Arc::downgrade(app);
    move |_| {
        // Leave a brief window for wait/peek to read the final screen.
        std::thread::sleep(Duration::from_secs(1));
        if let Some(app) = exit_app.upgrade() {
            let mut shells = app.shells.lock().unwrap();
            if shells
                .associations
                .get(&exit_id)
                .is_some_and(|a| a.target.as_ref() == Some(&exit_target))
                && shells.live.get(&exit_id).is_some_and(|s| {
                    !s.shell.is_run
                        && !s.term.closed_when_idle()
                        && s.term
                            .hosted_info()
                            .is_some_and(|info| info.target == exit_target)
                })
            {
                let finished = shells.live.remove(&exit_id).unwrap();
                shells.associations.remove(&exit_id);
                if save_associations(&app, &shells).is_ok() {
                    drop(shells);
                    let _ = finished.term.acknowledge_exit();
                }
            }
        }
    }
}

pub(super) async fn delete_shell(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<serde_json::Value> {
    {
        let mut shells = app.shells.lock().unwrap();
        if shells.live.get(&id).is_some_and(|session| {
            session
                .shell
                .check
                .as_ref()
                .is_some_and(|check| check.passed.is_none())
        }) {
            shells.hidden_checks.insert(id);
            return Ok(Json(serde_json::json!({})));
        }
    }
    let term = app
        .shells
        .lock()
        .unwrap()
        .live
        .get(&id)
        .map(|s| s.term.clone());
    let saved = app.shells.lock().unwrap().saved.remove(&id);
    if let Some(term) = term {
        term.kill_owned().await?;
        let mut shells = app.shells.lock().unwrap();
        shells.live.remove(&id);
        shells.associations.remove(&id);
        save_associations(&app, &shells)?;
        drop(shells);
        term.acknowledge_exit()?;
    } else if saved.is_none() {
        return Err(not_found("shell"));
    }
    checkpoint(&app).await;
    Ok(Json(serde_json::json!({})))
}

pub(super) async fn shell_visibility(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(visible): Json<bool>,
) -> ApiResult<serde_json::Value> {
    let term = app.shell_term(&id).ok_or_else(|| not_found("shell"))?;
    term.port_visibility(visible);
    Ok(Json(serde_json::json!({})))
}

#[derive(Deserialize)]
pub(super) struct ShellTitle {
    pub(super) title: String,
}

pub(super) async fn rename_shell(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ShellTitle>,
) -> ApiResult<Shell> {
    let title = body.title.trim();
    if title.is_empty() || title.chars().any(char::is_control) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Enter a shell name without control characters".into(),
        ));
    }
    let mut shells = app.shells.lock().unwrap();
    let shell = shells
        .live
        .get_mut(&id)
        .filter(|shell| shell.term.exit_code().is_none())
        .ok_or_else(|| not_found(&format!("shell target {id:?}")))?;
    shell.shell.title = title.into();
    let result = shell.shell.clone();
    if let Some(association) = shells.associations.get_mut(&id) {
        association.shell.title = result.title.clone();
    }
    save_associations(&app, &shells)?;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::super::{ApiError, ROOT};
    use super::{ShellSession, ShellTitle, Shells, create_shell, delete_shell, rename_shell};
    use crate::model::TaskStatus;
    use crate::pty::{Spawn, Terminal};
    use axum::Json;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::super::test_support::{app, task};

    #[tokio::test]
    async fn rejected_shell_and_run_creations_roll_back_but_lost_creation_receipts_reattach_once() {
        use crate::pty::Host;
        use crate::pty_host::wire::{Command, TerminalKind};
        for is_run in [false, true] {
            let app = app();
            let host = app.pty_host().unwrap();
            let guard = host
                .create(
                    TerminalKind::Shell,
                    app.host_owner("guard").unwrap(),
                    Spawn {
                        program: "/bin/sh",
                        args: &["-c".into(), "exec sleep 30".into()],
                        cwd: &app.repo,
                        env: &[],
                        cols: 91,
                        rows: 27,
                    },
                    app.terminal_settings.clone(),
                    |_| {},
                )
                .unwrap();
            host.request(Command::RetireWhenEmpty).unwrap();
            let (mut shell, number) = app.shells.lock().unwrap().allocate(ROOT, app.repo.clone());
            shell.is_run = is_run;
            if is_run {
                app.shells
                    .lock()
                    .unwrap()
                    .run_ports
                    .insert(ROOT.into(), (41234, None));
            }
            let error = {
                let mut shells = app.shells.lock().unwrap();
                super::spawn_hosted_shell(
                    &app,
                    &host,
                    &mut shells,
                    &shell,
                    number,
                    Spawn {
                        program: "/bin/sh",
                        args: &[],
                        cwd: &app.repo,
                        env: &[],
                        cols: 91,
                        rows: 27,
                    },
                )
                .err()
                .unwrap()
            };
            assert!(
                error.is::<crate::pty_host::client::RemoteError>(),
                "{error}"
            );
            assert!(app.shells.lock().unwrap().associations.is_empty());
            assert!(super::load(&app.dot).unwrap().associations.is_empty());
            assert_eq!(host.list().unwrap().len(), 1);
            super::reattach(&app).unwrap();
            let successor = Host::fixture(&super::host_root(&app)).unwrap();
            let term = {
                let mut shells = app.shells.lock().unwrap();
                super::spawn_hosted_shell(
                    &app,
                    &successor,
                    &mut shells,
                    &shell,
                    number,
                    Spawn {
                        program: "/bin/sh",
                        args: &["-c".into(), "printf READY; exec sleep 30".into()],
                        cwd: &app.repo,
                        env: &[],
                        cols: 91,
                        rows: 27,
                    },
                )
                .unwrap()
            };
            let before = term.hosted_info().unwrap();
            {
                let mut shells = app.shells.lock().unwrap();
                // Simulate losing Create's reply before the target was committed.
                shells.associations.get_mut(&shell.id).unwrap().target = None;
                super::save_associations(&app, &shells).unwrap();
            }
            *app.shells.lock().unwrap() = super::load(&app.dot).unwrap();
            super::reattach(&app).unwrap();
            let restored = app.shell_term(&shell.id).unwrap();
            assert_eq!(restored.pid(), Some(before.pid));
            assert_eq!(restored.hosted_info().unwrap().target, before.target);
            assert_eq!(restored.input_generation(), 0);
            assert_eq!(successor.list().unwrap().len(), 1);
            assert_eq!(app.shell_views(ROOT)[0].is_run, is_run);
            if is_run {
                assert_eq!(app.shells.lock().unwrap().run_ports[ROOT].0, 41234);
            }
            delete_shell(State(app.clone()), UrlPath(shell.id))
                .await
                .unwrap();
            assert!(successor.list().unwrap().is_empty());
            assert!(guard.pid().is_some());
            guard.kill_owned().await.unwrap();
            guard.acknowledge_exit().unwrap();
        }
    }

    #[tokio::test]
    async fn uncertain_run_creation_keeps_its_nonce_and_blocks_a_duplicate_start() {
        use crate::pty_host::runtime;
        let app = app();
        let host = app.pty_host().unwrap();
        let (mut shell, number) = app.shells.lock().unwrap().allocate(ROOT, app.repo.clone());
        shell.is_run = true;
        let nonce = runtime::new_id().unwrap();
        {
            let mut shells = app.shells.lock().unwrap();
            shells.associations.insert(
                shell.id.clone(),
                super::Association {
                    shell: shell.clone(),
                    number,
                    host: host.manifest.identity.clone(),
                    nonce: nonce.clone(),
                    target: None,
                    port: Some(41234),
                },
            );
            super::save_associations(&app, &shells).unwrap();
        }
        assert!(
            super::super::workspace_run::run(State(app.clone()), UrlPath(ROOT.into()), None)
                .await
                .is_err()
        );
        assert!(host.list().unwrap().is_empty());
        assert_eq!(
            super::load(&app.dot).unwrap().associations[&shell.id].nonce,
            nonce
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn orphan_closed_run_keeps_its_tab_and_port_until_explicit_start() {
        use crate::pty::Host;
        use crate::pty_host::{discovery, runtime, server::Server, wire::*};
        use std::time::Duration;
        let app = app();
        std::fs::write(
            &app.config_file,
            serde_json::json!({"workspaces":{"run":"printf RESTART; exec sleep 30"}}).to_string(),
        )
        .unwrap();
        let identity = HostIdentity {
            machine: runtime::new_id().unwrap(),
            host: runtime::new_id().unwrap(),
        };
        let root = super::host_root(&app);
        let _owned_root = crate::fixture_cleanup::FixtureRoot::new(root.clone()).unwrap();
        let directory = root.join(identity.host.as_str());
        let runtime =
            runtime::Runtime::for_test(identity, &directory, Duration::from_millis(50)).unwrap();
        runtime::private_write(&directory, "credential", |file| {
            use std::io::Write;
            file.write_all(discovery::credential()?.expose().as_bytes())?;
            Ok(())
        })
        .unwrap();
        let server = Server::bind(runtime.clone()).unwrap();
        let mut serving = tokio::task::JoinSet::new();
        serving.spawn({
            let server = server.clone();
            async move { server.serve().await }
        });
        let host = Host::shared(discovery::read_manifest(&directory).unwrap()).unwrap();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let shell = {
            let mut shells = app.shells.lock().unwrap();
            let (mut shell, number) = shells.allocate(ROOT, app.repo.clone());
            shell.is_run = true;
            shell.title = "Run".into();
            shell.run_generation = 3;
            shells.run_ports.insert(ROOT.into(), (port, None));
            let term = super::spawn_hosted_shell(
                &app,
                &host,
                &mut shells,
                &shell,
                number,
                Spawn {
                    program: "/bin/sh",
                    args: &["-c".into(), "printf SAVED; exec sleep 30".into()],
                    cwd: &app.repo,
                    env: &[],
                    cols: 91,
                    rows: 27,
                },
            )
            .unwrap();
            shells.live.insert(
                shell.id.clone(),
                ShellSession {
                    shell: shell.clone(),
                    number,
                    term,
                },
            );
            shell
        };
        crate::test_wait::timeout(async {
            while !app
                .shell_term(&shell.id)
                .unwrap()
                .lines(10)
                .join("\n")
                .contains("SAVED")
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        *app.shells.lock().unwrap() = super::load(&app.dot).unwrap();
        drop(host);
        crate::test_wait::timeout(async {
            while runtime.list()[0].exit.is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        super::reattach(&app).unwrap();
        assert!(app.shell_term(&shell.id).unwrap().closed_when_idle());
        let restored = app.shell_views(ROOT);
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].id, shell.id);
        assert_eq!(restored[0].run_generation, 3);
        assert!(!restored[0].running);
        assert_eq!(runtime.list().len(), 1);
        assert_eq!(app.shells.lock().unwrap().run_ports[ROOT].0, port);
        let started =
            super::super::workspace_run::run(State(app.clone()), UrlPath(ROOT.into()), None)
                .await
                .unwrap()
                .0
                .unwrap();
        assert_eq!(started.id, shell.id);
        assert_eq!(started.run_generation, 4);
        assert!(!app.shell_term(&shell.id).unwrap().closed_when_idle());
        delete_shell(State(app.clone()), UrlPath(shell.id))
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
        serving.shutdown().await;
        drop(server);
        drop(runtime);
        crate::fixture_cleanup::cleanup_fixture(&root).unwrap();
    }

    #[test]
    fn fixture_host_roots_isolate_shared_repos_without_changing_tenant_identity() {
        let mut first = app();
        let mut second = app();
        Arc::get_mut(&mut first).unwrap().repo = std::env::temp_dir();
        Arc::get_mut(&mut second).unwrap().repo = std::env::temp_dir();
        assert_eq!(super::tenant(&first), super::tenant(&second));
        let first_root = super::host_root(&first);
        let second_root = super::host_root(&second);
        assert_ne!(first_root, second_root);
        assert_eq!(first_root, super::host_root(&first));
        for root in [first_root, second_root] {
            let socket = root.join("0123456789abcdef0123456789abcdef/host.sock");
            assert!(socket.as_os_str().as_encoded_bytes().len() < 104);
        }
    }

    #[tokio::test]
    async fn rename_shell_updates_the_shared_registry_and_rejects_invalid_names() {
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().repo = std::env::temp_dir();
        let shell = create_shell(State(app.clone()), UrlPath(ROOT.into()), None)
            .await
            .unwrap()
            .0;
        let rename = |title: &str| {
            rename_shell(
                State(app.clone()),
                UrlPath(shell.id.clone()),
                Json(ShellTitle {
                    title: title.into(),
                }),
            )
        };
        assert_eq!(
            rename("  Build logs  ").await.unwrap().0.title,
            "Build logs"
        );
        assert_eq!(app.shell_views(ROOT)[0].title, "Build logs");
        for title in [" ", "line\nbreak", "bad\u{1b}title"] {
            assert!(matches!(
                rename(title).await,
                Err(ApiError(StatusCode::BAD_REQUEST, _))
            ));
        }
        assert_eq!(app.shell_views(ROOT)[0].title, "Build logs");
        let _ = delete_shell(State(app.clone()), UrlPath(shell.id.clone()))
            .await
            .unwrap();
        assert!(matches!(
            rename("Gone").await,
            Err(ApiError(StatusCode::NOT_FOUND, _))
        ));
    }

    #[tokio::test]
    async fn shells_start_at_the_viewers_size_and_resize_independently() {
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().repo = std::env::temp_dir();
        *app.term_size.lock().unwrap() = (120, 40);
        let mut terms = Vec::new();
        for (cols, rows) in [(42, 8), (76, 22)] {
            let Json(shell) = create_shell(
                State(app.clone()),
                UrlPath(ROOT.into()),
                Some(Json(super::ShellOptions {
                    title: None,
                    command: None,
                    cols: Some(cols),
                    rows: Some(rows),
                })),
            )
            .await
            .unwrap();
            let term = app.shells.lock().unwrap().live[&shell.id].term.clone();
            assert_eq!(term.size(), (rows, cols));
            terms.push(term);
        }
        terms[0].resize(20, 6).unwrap();
        assert_eq!(terms[0].size(), (6, 20));
        assert_eq!(terms[1].size(), (22, 76));
        assert_eq!(*app.term_size.lock().unwrap(), (120, 40));
        for term in terms {
            term.kill_and_wait().await;
        }
        let result = create_shell(
            State(app),
            UrlPath(ROOT.into()),
            Some(Json(super::ShellOptions {
                title: None,
                command: None,
                cols: Some(0),
                rows: Some(8),
            })),
        )
        .await;
        assert!(matches!(result, Err(ApiError(StatusCode::BAD_REQUEST, _))));
    }

    #[tokio::test]
    async fn hosted_shell_reconciliation_keeps_pid_identity_title_and_namespace() {
        let app = app();
        let shell = create_shell(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Some(Json(super::ShellOptions {
                title: Some("Build logs".into()),
                command: Some("printf READY; exec sleep 30".into()),
                cols: Some(55),
                rows: Some(9),
            })),
        )
        .await
        .unwrap()
        .0;
        let term = app.shell_term(&shell.id).unwrap();
        let before = term.hosted_info().unwrap();
        app.shells.lock().unwrap().live.clear();
        super::reattach(&app).unwrap();
        let restored = app.shell_term(&shell.id).unwrap();
        let after = restored.hosted_info().unwrap();
        assert_eq!(before.target, after.target);
        assert_eq!(before.pid, after.pid);
        assert_eq!(restored.size(), (9, 55));
        assert_eq!(app.shell_views(ROOT)[0].title, "Build logs");
        assert_eq!(app.shells.lock().unwrap().next[ROOT], 1);
        restored.kill_and_wait().await;
        crate::test_wait::timeout(async {
            while !app.shells.lock().unwrap().associations.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!app.shells.lock().unwrap().live.contains_key(&shell.id));
    }

    #[tokio::test]
    async fn immediately_exiting_hosted_shell_registers_once_and_keeps_final_output() {
        let app = app();
        let shell = create_shell(
            State(app.clone()),
            UrlPath(ROOT.into()),
            Some(Json(super::ShellOptions {
                command: Some("printf FINAL; exit 23".into()),
                ..Default::default()
            })),
        )
        .await
        .unwrap()
        .0;
        let term = app.shells.lock().unwrap().live[&shell.id].term.clone();
        crate::test_wait::timeout(async {
            while term.exit_code().is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(term.exit_code(), Some(23));
        assert!(term.lines(10).join("\n").contains("FINAL"));
        assert_eq!(app.shells.lock().unwrap().associations.len(), 1);
        let _ = delete_shell(State(app), UrlPath(shell.id)).await.unwrap();
    }

    #[tokio::test]
    async fn settling_a_task_deletes_its_compressed_shell_history_after_exit() {
        let app = app();
        let shell = create_shell(State(app.clone()), UrlPath(ROOT.into()), Some(Json(super::ShellOptions {
            command: Some("stty -echo; read x; i=0; while [ $i -lt 300 ]; do printf 'row-%04d-xxxxxxxxxxxxxxxxxxxxxxxx\\r\\n' $i; i=$((i+1)); done; printf LIVE; exec sleep 30".into()),
            ..Default::default()
        }))).await.unwrap().0;
        app.terminal_settings.write().unwrap().scrollback_lines = 2;
        let term = app.shell_term(&shell.id).unwrap();
        term.typed_input(b"go\r").unwrap();
        crate::test_wait::timeout(async {
            while !term.lines(100).join("\n").contains("LIVE") {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let info = term.hosted_info().unwrap();
        let host = app.pty_host().unwrap();
        let path = host
            .manifest
            .directory
            .join(format!("{}.history.zst", info.target.terminal.as_str()));
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        super::super::lifecycle::stop_task_processes(&app, ROOT)
            .await
            .unwrap();
        assert!(term.exit_code().is_some());
        assert!(!path.exists());
        assert!(app.shells.lock().unwrap().associations.is_empty());
        assert!(app.shells.lock().unwrap().live.is_empty());
    }

    #[test]
    fn shell_numbers_are_per_task() {
        let mut shells = Shells::default();
        let cwd = PathBuf::from("/worktree");
        let (first, number) = shells.allocate("t3", cwd.clone());
        assert_eq!(number, 1);
        assert_eq!(first.id, "t3.1");
        assert_eq!(first.task, "t3");
        assert_eq!(first.title, "Shell 1");
        assert_eq!(first.cwd, cwd);

        let (root, _) = shells.allocate(ROOT, cwd.clone());
        assert_eq!(root.id, "root.1");
        let (second, _) = shells.allocate("t3", cwd.clone());
        assert_eq!(second.id, "t3.2");
        assert_eq!(second.title, "Shell 2");
        let (root, _) = shells.allocate(ROOT, cwd);
        assert_eq!(root.id, "root.2");
    }

    #[test]
    fn shell_numbers_are_not_reused_with_an_empty_live_map() {
        let mut shells = Shells::default();
        for number in 1..=12 {
            let (shell, allocated) = shells.allocate("t1", PathBuf::from("/worktree"));
            assert!(shells.live.is_empty());
            assert_eq!(allocated, number);
            assert_eq!(shell.id, format!("t1.{number}"));
            assert_eq!(shell.title, format!("Shell {number}"));
        }
    }

    #[tokio::test]
    async fn shells_require_an_existing_task_worktree() {
        let app = app();
        app.store.lock().unwrap().tasks.push(task());
        let result = create_shell(State(app.clone()), UrlPath("t1".into()), None).await;
        assert!(matches!(result, Err(ApiError(StatusCode::CONFLICT, _))));
        let result = create_shell(State(app.clone()), UrlPath("unknown".into()), None).await;
        assert!(matches!(result, Err(ApiError(StatusCode::NOT_FOUND, _))));
        assert!(app.shells.lock().unwrap().live.is_empty());
    }

    #[tokio::test]
    async fn shell_views_are_ordered_live_and_separate_from_agent_activity() {
        let app = app();
        let mut task = task();
        task.dispatched_at = Some(1);
        task.exit_code = Some(7);
        app.store.lock().unwrap().tasks.push(task);

        let term = Terminal::spawn_hosted_shell(
            Spawn {
                program: "/bin/sh",
                args: &["-c".into(), "printf 'shell activity'; exec sleep 30".into()],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .expect("spawn test shell");
        let (_, _, mut rx) = term.subscribe();
        while !term.has_live_screen() {
            crate::test_wait::timeout(rx.recv())
                .await
                .expect("shell produces output")
                .expect("shell output event");
        }
        {
            let mut shells = app.shells.lock().unwrap();
            for id in ["t1", ROOT] {
                for _ in 0..12 {
                    let (shell, number) = shells.allocate(id, app.repo.clone());
                    shells.live.insert(
                        shell.id.clone(),
                        ShellSession {
                            shell,
                            number,
                            term: term.clone(),
                        },
                    );
                }
            }
        }
        let state = app.state_view();
        assert_eq!(state.modules[0].title, "Unassigned");
        for view in [&state.root, &state.tasks[0]] {
            assert_eq!(view.shells.len(), 12);
            for (i, shell) in view.shells.iter().enumerate() {
                assert_eq!(shell.id, format!("{}.{}", view.id, i + 1));
            }
            assert!(view.last_output_at.is_none());
            assert!(view.last_lines.is_empty());
            assert!(!view.has_terminal);
        }
        assert_eq!(state.root.status, TaskStatus::Draft);
        assert_eq!(state.tasks[0].status, TaskStatus::Exited);
        assert_eq!(state.tasks[0].exit_code, Some(7));
        assert!(term.last_output_at().is_some());

        let result = delete_shell(State(app.clone()), UrlPath("t1.1".into())).await;
        assert!(matches!(result, Ok(Json(value)) if value == serde_json::json!({})));
        assert!(term.exit_code().is_some());
        let shells = app.shells.lock().unwrap();
        assert!(!shells.live.contains_key("t1.1"));
        assert!(shells.view("t1").is_empty());
        assert!(shells.view(ROOT).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkpoint_skips_unchanged_snapshots_and_rewrites_on_change_or_removal() {
        use std::os::unix::fs::MetadataExt;

        let app = app();
        let term = Terminal::spawn_hosted_shell(
            Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "stty -echo; printf FIRST; read x; printf SECOND; exec sleep 30".into(),
                ],
                cwd: Path::new("/"),
                env: &[("PATH".into(), "/usr/bin:/bin".into())],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .expect("spawn test shell");
        crate::test_wait::timeout(async {
            while !term.lines(10).join("\n").contains("FIRST") {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("shell prints FIRST");

        let shell_id = {
            let mut shells = app.shells.lock().unwrap();
            let (shell, number) = shells.allocate(ROOT, app.repo.clone());
            let id = shell.id.clone();
            shells.live.insert(
                id.clone(),
                ShellSession {
                    shell,
                    number,
                    term: term.clone(),
                },
            );
            id
        };

        let bin_path = app.dot.join("shells").join(format!("{shell_id}.bin"));
        let json_path = app.dot.join("shells.json");

        super::checkpoint(&app).await;
        assert!(bin_path.is_file());
        assert!(json_path.is_file());
        let bin_ino_1 = std::fs::metadata(&bin_path).unwrap().ino();
        let json_ino_1 = std::fs::metadata(&json_path).unwrap().ino();

        // Second checkpoint with unchanged shell content must skip rewriting both files.
        super::checkpoint(&app).await;
        assert_eq!(
            std::fs::metadata(&bin_path).unwrap().ino(),
            bin_ino_1,
            "unchanged shell snapshot must not be rewritten"
        );
        assert_eq!(
            std::fs::metadata(&json_path).unwrap().ino(),
            json_ino_1,
            "unchanged shells.json must not be rewritten"
        );

        // Changing terminal content rewrites only the snapshot file, not shells.json.
        term.write(b"go\r").unwrap();
        crate::test_wait::timeout(async {
            while !term.lines(10).join("\n").contains("SECOND") {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("shell prints SECOND");

        super::checkpoint(&app).await;
        let bin_ino_2 = std::fs::metadata(&bin_path).unwrap().ino();
        assert_ne!(
            bin_ino_2, bin_ino_1,
            "changed shell snapshot must be rewritten"
        );
        assert_eq!(
            std::fs::metadata(&json_path).unwrap().ino(),
            json_ino_1,
            "shells.json must still skip rewrite when metadata is unchanged"
        );

        // Removing either file forces a rewrite on the next checkpoint.
        std::fs::remove_file(&bin_path).unwrap();
        std::fs::remove_file(&json_path).unwrap();
        super::checkpoint(&app).await;
        assert!(bin_path.is_file(), "missing snapshot must be rewritten");
        assert!(json_path.is_file(), "missing shells.json must be rewritten");

        // Removing the shell prunes its cached snapshot digest and rewrites shells.json.
        let json_ino_3 = std::fs::metadata(&json_path).unwrap().ino();
        term.kill_owned().await.unwrap();
        app.shells.lock().unwrap().live.remove(&shell_id);
        super::checkpoint(&app).await;
        assert!(
            !app.shells
                .lock()
                .unwrap()
                .checkpoint_snapshots
                .contains_key(&shell_id),
            "dead shell digest must be pruned"
        );
        assert_ne!(
            std::fs::metadata(&json_path).unwrap().ino(),
            json_ino_3,
            "shells.json must be rewritten after shell removal"
        );
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(remote = "Self")]
struct ShellRecords {
    records: Vec<(Shell, u64)>,
}
crate::model::versioned_file!(ShellRecords, "ShellRecords", "shells.json");

pub(super) fn load(dot: &std::path::Path) -> anyhow::Result<Shells> {
    use anyhow::Context;
    let path = dot.join("shells.json");
    let records = match std::fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice::<ShellRecords>(&bytes)
                .with_context(|| format!("parse {}", path.display()))?
                .records
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if let Ok(markers) = std::fs::read_dir(dot.join("checks-running")) {
        use std::io::Write;
        for marker in markers.flatten() {
            if let Ok(name) = std::fs::read_to_string(marker.path())
                && name.ends_with(".log")
                && std::path::Path::new(&name).components().count() == 1
                && let Ok(mut log) = std::fs::OpenOptions::new()
                    .append(true)
                    .open(dot.join("merges").join(name))
            {
                let _ = writeln!(log, "Interrupted by a restart");
            }
            let _ = std::fs::remove_file(marker.path());
        }
    }
    let mut shells = Shells::default();
    match std::fs::read(dot.join("hosted-shells.json")) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(records) => shells.associations = records,
            Err(error) => shells.association_error = Some(error.to_string()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => shells.association_error = Some(error.to_string()),
    }
    for (mut shell, number) in records {
        if shell.check.is_some() {
            continue;
        }
        shell.running = false;
        shell.process = None;
        shell.foreground = None;
        shell.ports.clear();
        shells
            .next
            .entry(shell.task.clone())
            .and_modify(|n| *n = (*n).max(number))
            .or_insert(number);
        shells.saved.insert(shell.id.clone(), (shell, number));
    }
    Ok(shells)
}

pub(super) async fn checkpoint(app: &App) {
    use sha2::{Digest, Sha256};

    let (mut records, terms, saved_snapshots, saved_records) = {
        let shells = app.shells.lock().unwrap();
        let mut records: Vec<_> = shells.saved.values().cloned().collect();
        let mut terms = Vec::new();
        for session in shells.live.values() {
            if session.shell.check.is_none() && session.term.exit_code().is_none() {
                records.push((session.shell.clone(), session.number));
                terms.push((session.shell.id.clone(), session.term.clone()));
            }
        }
        (
            records,
            terms,
            shells.checkpoint_snapshots.clone(),
            shells.checkpoint_records,
        )
    };
    records.sort_by(|(a, _), (b, _)| a.id.cmp(&b.id));
    let mut written_snapshots = Vec::new();
    let mut written_records = None;
    let save = async {
        let directory = app.dot.join("shells");
        tokio::fs::create_dir_all(&directory).await?;
        for (id, term) in terms {
            let bytes = term.snapshot().encode();
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            let target = directory.join(format!("{id}.bin"));
            if saved_snapshots.get(&id) == Some(&digest)
                && tokio::fs::try_exists(&target).await?
            {
                continue;
            }
            let temp = directory.join(format!("{id}.tmp"));
            tokio::fs::write(&temp, &bytes).await?;
            tokio::fs::rename(temp, &target).await?;
            written_snapshots.push((id, digest));
        }
        let records_bytes = serde_json::to_vec(&ShellRecords { records }).unwrap();
        let records_digest: [u8; 32] = Sha256::digest(&records_bytes).into();
        let records_path = app.dot.join("shells.json");
        if saved_records != Some(records_digest) || !tokio::fs::try_exists(&records_path).await? {
            let temp = app.dot.join("shells.json.tmp");
            tokio::fs::write(&temp, &records_bytes).await?;
            tokio::fs::rename(temp, &records_path).await?;
            written_records = Some(records_digest);
        }
        Ok::<_, std::io::Error>(())
    }
    .await;
    {
        let mut guard = app.shells.lock().unwrap();
        let shells = &mut *guard;
        for (id, digest) in written_snapshots {
            shells.checkpoint_snapshots.insert(id, digest);
        }
        shells.checkpoint_snapshots.retain(|id, _| {
            shells
                .live
                .get(id)
                .is_some_and(|session| session.shell.check.is_none() && session.term.exit_code().is_none())
        });
        if let Some(digest) = written_records {
            shells.checkpoint_records = Some(digest);
        }
    }
    if let Err(error) = save {
        eprintln!("treadle: shell checkpoint: {error}");
    }
}

pub(super) async fn wake_saved(app: &Shared, id: &str) -> Result<(), ApiError> {
    if crate::pty::Host::in_blocking_pool() {
        return wake_saved_blocking(&app, &id).await;
    }
    let app = app.clone();
    let id = id.to_string();
    let executor = tokio::runtime::Handle::current();
    crate::pty::Host::blocking(move || executor.block_on(wake_saved_blocking(&app, &id))).await
}

async fn wake_saved_blocking(app: &Shared, id: &str) -> Result<(), ApiError> {
    let _guard = app.lifecycle(id).lock_owned().await;
    if app.shells.lock().unwrap().associations.contains_key(id) {
        if !app.shells.lock().unwrap().live.contains_key(id) {
            reattach(app)?;
        }
        return Ok(());
    }
    let Some((shell, number)) = app.shells.lock().unwrap().saved.get(id).cloned() else {
        return Ok(());
    };
    let launch = agents::launch(Agent::Shell, &app.exe, &[], None)?;
    let lists = app.reload_config().agent_env;
    let env = agents::env(
        &shell.task,
        &shell.cwd,
        &app.exe,
        &app.terminal_settings.read().unwrap(),
        &lists,
    );
    let (cols, rows) = *app.term_size.lock().unwrap();
    let host = app.pty_host()?;
    let mut shells = app.shells.lock().unwrap();
    let term = spawn_hosted_shell(
        app,
        &host,
        &mut shells,
        &shell,
        number,
        Spawn {
            program: &launch.program,
            args: &launch.args,
            cwd: &shell.cwd,
            env: &env,
            cols,
            rows,
        },
    )?;
    shells.saved.remove(id);
    shells.live.insert(
        id.into(),
        ShellSession {
            shell,
            number,
            term,
        },
    );
    Ok(())
}
