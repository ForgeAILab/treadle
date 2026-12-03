use super::*;
use axum::body::Body;
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;

pub(super) async fn start(
    app: Shared,
    id: String,
    request: CheckRequest,
) -> std::result::Result<Response, super::super::ApiError> {
    if request.list {
        return run(&app, &id, request)
            .await
            .map(IntoResponse::into_response);
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let response = run(&app, &id, request).await.map(|Json(response)| {
            let notice = Unreceived {
                app,
                id,
                // A reused result is not news to the agent.
                notice: response
                    .report
                    .as_ref()
                    .filter(|_| response.reused.is_none())
                    .and_then(Notice::new),
            };
            let (parts, body) = Json(response).into_response().into_parts();
            // Keep the notice through the response handoff, including an unpolled body.
            let body = futures_util::stream::once(async move {
                let mut notice = notice;
                let bytes = axum::body::to_bytes(body, usize::MAX).await?;
                notice.notice = None;
                Ok::<_, axum::Error>(bytes)
            });
            Response::from_parts(parts, Body::from_stream(body))
        });
        let _ = send.send(response);
    });
    receive.await.map_err(|error| anyhow::anyhow!(error))?
}

type Api<T> = std::result::Result<T, super::super::ApiError>;

async fn run(app: &Shared, id: &str, request: CheckRequest) -> ApiResult<CheckResponse> {
    app.require_git()?;
    let task = app.workspace_host(id, "")?;
    if request.list {
        return list(app, &task, &request).await.map(Json);
    }
    let stopping = stopped(app, id, !app.run(id)?.stopped);
    tokio::pin!(stopping);
    let turn = tokio::select! {
        biased;
        _ = &mut stopping => return Err(conflict("Stopped by the user")),
        turn = turn(app, &task.id, request.focused) => turn?,
    };
    let Some((slot, _guard)) = turn else {
        return Ok(Json(replaced()));
    };
    let task = app.workspace_host(id, "")?;
    let (config, mut response) = selection(app, &task, &request).await?;
    if !request.focused {
        let (tree, clean) = worktree(&task).await?;
        if let Some((proof, reused)) = reuse(app, &tree, clean, &response.commands) {
            response.report = Some(proof);
            response.reused = Some(reused);
            return Ok(Json(response));
        }
    }
    let commands = &response.commands;
    let report = {
        let cancel = async {
            stopping.await;
            loop {
                for shell in app.shell_views(&task.id) {
                    if shell.check.is_some_and(|check| check.passed.is_none())
                        && let Some(term) = app.shell_term(&shell.id)
                    {
                        // Use the check's cancellation path so the recorded result is stopped.
                        let _ = term.write(b"\x03");
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            report = check_with_slot(
                app,
                &task,
                &config,
                commands,
                slot.path(),
                crate::workspace_status::CheckKind::Worker,
                request.focused,
            ) => report?,
            _ = cancel => unreachable!(),
        }
    };
    response.report = Some(report);
    Ok(Json(response))
}

/// What a request would run, before any wait; a full listing also says
/// whether a pass of the committed tree can be reused.
async fn list(app: &App, task: &TaskRecord, request: &CheckRequest) -> Api<CheckResponse> {
    let (_, mut response) = selection(app, task, request).await?;
    if !request.focused {
        let (tree, clean) = worktree(task).await?;
        response.reused = reuse(app, &tree, clean, &response.commands).map(|(_, reused)| reused);
        response.repeat = app.task(&task.id)?.check.is_some_and(|last| {
            last.entries
                .last()
                .is_some_and(|entry| now_ms().saturating_sub(entry.at) < merge::REPEAT_WINDOW_MS)
                && (last.tree != tree || !clean)
        });
    }
    Ok(response)
}

/// The worktree's committed tree, and whether it has no uncommitted changes.
async fn worktree(task: &TaskRecord) -> Result<(String, bool)> {
    let path = task.worktree.as_deref().unwrap();
    Ok((
        merge::tree(path).await?,
        git::uncommitted_files(path).await? == 0,
    ))
}

/// A recorded pass of `tree` for these commands.
fn reuse(
    app: &App,
    tree: &str,
    clean: bool,
    commands: &[String],
) -> Option<(merge::CheckReport, merge::Reused)> {
    // Uncommitted edits share HEAD's tree, so only a clean worktree reuses its pass.
    if !clean {
        return None;
    }
    let proof = merge::proof(&app.store.lock().unwrap().checks, tree, commands)?;
    let at = proof
        .entries
        .iter()
        .map(|entry| entry.at)
        .max()
        .unwrap_or(0);
    Some((
        proof,
        merge::Reused {
            at,
            tree: tree.into(),
        },
    ))
}

async fn selection(
    app: &App,
    task: &TaskRecord,
    request: &CheckRequest,
) -> Api<(merge::Config, CheckResponse)> {
    let config = app.reload_config().merge;
    let base = base(app, task)?;
    let path = task.worktree.as_deref().unwrap();
    let changed = merge::changed_files(path, &base).await?;
    let selection = config.matched(
        &changed.iter().map(String::as_str).collect::<Vec<_>>(),
        request.all,
    )?;
    let response = CheckResponse {
        configured: config.check.is_some(),
        total: selection.total,
        labels: selection
            .entries
            .iter()
            .map(|entry| entry.label().to_owned())
            .collect(),
        first_changed: changed.first().cloned(),
        changed_count: changed.len(),
        commands: selection.commands(request.focused),
        report: None,
        reused: None,
        repeat: false,
        replaced: false,
    };
    Ok((config, response))
}

fn replaced() -> CheckResponse {
    CheckResponse {
        commands: Vec::new(),
        report: None,
        configured: true,
        total: 0,
        labels: Vec::new(),
        first_changed: None,
        changed_count: 0,
        reused: None,
        repeat: false,
        replaced: true,
    }
}

/// Waits for a free slot and the task's check lock, taken together, so a
/// waiting request holds neither. `None` when a newer request took its place.
async fn turn(
    app: &App,
    id: &str,
    focused: bool,
) -> Result<Option<(crate::check_slots::Permit, tokio::sync::OwnedMutexGuard<()>)>> {
    let pool = slot_pool(app);
    let line = Line::join(app, &pool, id, focused)?;
    let lock = app.check_lock(id);
    loop {
        let limit = app.reload_config().checks.max_parallel;
        match line.poll(&pool, limit, &lock)? {
            Poll::Started(slot, guard) => {
                slot_wait_ended(app, id)?;
                return Ok(Some((slot, guard)));
            }
            Poll::Replaced => return Ok(None),
            Poll::Waiting => slot_waiting(app, id)?,
        }
        tokio::select! {
            _ = line.replaced.notified() => {}
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
        }
    }
}

/// Waiting worker requests by slot key. Each holds a place in the slot line.
static WAITING: std::sync::Mutex<std::collections::BTreeMap<String, Vec<Waiting>>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Waiting {
    serial: u64,
    focused: bool,
    place: crate::check_slots::Place,
    replaced: Arc<tokio::sync::Notify>,
}

/// A worker request's entry in [`WAITING`]; dropping it leaves the line.
struct Line {
    key: String,
    serial: u64,
    replaced: Arc<tokio::sync::Notify>,
}

enum Poll {
    Started(crate::check_slots::Permit, tokio::sync::OwnedMutexGuard<()>),
    Waiting,
    Replaced,
}

impl Line {
    /// Joins the line in place of the task's older waiting requests: a full
    /// request replaces them all, a focused one only focused ones. It takes
    /// the oldest replaced place, or else the end of the line.
    fn join(app: &App, pool: &crate::check_slots::Pool, id: &str, focused: bool) -> Result<Self> {
        let key = slot_key(app, id);
        let limit = app.reload_config().checks.max_parallel;
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let replaced = Arc::new(tokio::sync::Notify::new());
        let mut waiting = WAITING.lock().unwrap();
        let entries = waiting.entry(key.clone()).or_default();
        let mut places = Vec::new();
        let mut index = 0;
        while index < entries.len() {
            if focused && !entries[index].focused {
                index += 1;
                continue;
            }
            let older = entries.remove(index);
            older.replaced.notify_one();
            places.push(older.place);
        }
        places.sort_by(|a, b| a.path().cmp(b.path()));
        let place = if places.is_empty() {
            match pool.join(
                key.clone(),
                limit,
                false,
                crate::workspace_status::CheckKind::Worker,
            ) {
                Ok(place) => place,
                Err(error) => {
                    if entries.is_empty() {
                        waiting.remove(&key);
                    }
                    return Err(error);
                }
            }
        } else {
            places.remove(0)
        };
        entries.push(Waiting {
            serial,
            focused,
            place,
            replaced: replaced.clone(),
        });
        Ok(Self {
            key,
            serial,
            replaced,
        })
    }

    fn poll(
        &self,
        pool: &crate::check_slots::Pool,
        limit: usize,
        lock: &Arc<tokio::sync::Mutex<()>>,
    ) -> Result<Poll> {
        let mut waiting = WAITING.lock().unwrap();
        let Some(entries) = waiting.get_mut(&self.key) else {
            return Ok(Poll::Replaced);
        };
        let Some(index) = entries.iter().position(|entry| entry.serial == self.serial) else {
            return Ok(Poll::Replaced);
        };
        let entry = entries.remove(index);
        let poll = match pool.start(entry.place, limit, || lock.clone().try_lock_owned().ok()) {
            Ok(crate::check_slots::Turn::Started(slot, guard)) => Ok(Poll::Started(slot, guard)),
            Ok(crate::check_slots::Turn::Waiting(place)) => {
                entries.insert(index, Waiting { place, ..entry });
                Ok(Poll::Waiting)
            }
            Err(error) => Err(error),
        };
        if entries.is_empty() {
            waiting.remove(&self.key);
        }
        poll
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let mut waiting = WAITING.lock().unwrap();
        if let Some(entries) = waiting.get_mut(&self.key) {
            entries.retain(|entry| entry.serial != self.serial);
            if entries.is_empty() {
                waiting.remove(&self.key);
            }
        }
    }
}

async fn stopped(app: &App, id: &str, enabled: bool) {
    if !enabled {
        std::future::pending::<()>().await;
    }
    loop {
        if app.run(id).is_ok_and(|run| run.stopped) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

struct Unreceived {
    app: Shared,
    id: String,
    notice: Option<Notice>,
}

impl Drop for Unreceived {
    fn drop(&mut self) {
        if let Some(notice) = self.notice.take()
            && !self.app.run(&self.id).is_ok_and(|run| run.stopped)
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let app = self.app.clone();
            let id = self.id.clone();
            runtime.spawn(async move {
                let Some(text) = notice.current(&app, &id).await else {
                    return;
                };
                super::delivery::send(
                    &app,
                    &id,
                    super::super::tell::Request {
                        sender: None,
                        text,
                        now: false,
                        timeout: 15,
                    },
                )
                .await;
            });
        }
    }
}

/// A result the caller never received, for the agent.
enum Notice {
    Passed(String),
    Failed { text: String, tree: String },
}

impl Notice {
    fn new(report: &merge::CheckReport) -> Option<Self> {
        if report.entries.iter().any(|entry| entry.stopped) || report.result == "not verified" {
            return None;
        }
        let Some(failure) = report.entries.iter().find(|entry| !entry.passed) else {
            return Some(Self::Passed(format!(
                "Your treadle check passed ({} commands). Continue with your current step.",
                report.entries.len()
            )));
        };
        let lines: Vec<_> = failure
            .tail
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('$'))
            .collect();
        let failures: Vec<_> = lines
            .iter()
            .copied()
            .filter(|line| {
                let line = line.to_ascii_lowercase();
                line.contains("fail") || line.contains("error") || line.contains("timed out")
            })
            .collect();
        let summary = if failures.is_empty() {
            &lines
        } else {
            &failures
        }
        .iter()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
        .join("; ");
        let summary: String = summary.chars().take(400).collect();
        let command = failure
            .command
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let command: String = command.chars().take(1024).collect();
        Some(Self::Failed {
            text: format!(
                "Your treadle check failed: {command} - {}. Log: {}. Fix it, then run treadle check again.",
                if summary.is_empty() {
                    "command failed"
                } else {
                    &summary
                },
                report.log
            ),
            tree: report.tree.clone(),
        })
    }

    /// The text to send, while the result still tells the agent something: a
    /// pass while a step is in progress, a failure while its tree is current.
    async fn current(self, app: &App, id: &str) -> Option<String> {
        match self {
            Self::Passed(text) => app
                .task(id)
                .ok()?
                .steps
                .iter()
                .any(|step| step.status == StepStatus::InProgress)
                .then_some(text),
            Self::Failed { text, tree } => {
                let task = app.workspace_host(id, "").ok()?;
                let current = merge::tree(task.worktree.as_deref()?).await.ok()?;
                (current == tree).then_some(text)
            }
        }
    }
}
