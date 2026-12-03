use super::lifecycle::{owner_lifecycle, wake_locked};
use super::terminals;
use super::{ApiError, ApiResult, App, ROOT, Shared, conflict, not_found};
use crate::interaction;
use crate::model::now_ms;
use crate::monitor;
use crate::pty::{TermEvent, Terminal};
use crate::snapshot::Snapshot;
use anyhow::Result;
use axum::Json;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{
    Sink, SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use serde::Deserialize;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

/// Wait for the TUI's first paint to go quiet, then type the kickoff prompt.
/// While a dialog is asking the human (folder trust), wait for them however long it takes.
pub(super) async fn type_when_settled(
    app: Shared,
    id: String,
    term: Arc<Terminal>,
    agent: crate::model::Agent,
    text: String,
) {
    let mut deadline = now_ms() + 20_000;
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if term.exit_code().is_some() {
            return;
        }
        if crate::agent_screen::asks_human(
            app.adapter(Some(agent)).as_ref(),
            &term
                .blocking(|term| term.read_screen(usize::MAX, 0))
                .await
                .lines,
        ) {
            deadline = now_ms() + 20_000;
            continue;
        }
        let quiet = term
            .last_output_at()
            .is_some_and(|t| now_ms().saturating_sub(t) > 1500);
        if quiet || now_ms() > deadline {
            let Ok(_guard) = app.lifecycle(&id).try_lock_owned() else {
                continue;
            };
            if !app
                .term(&id)
                .is_some_and(|current| Arc::ptr_eq(&current, &term))
            {
                return;
            }
            let screen = term.blocking(|term| term.read_screen(usize::MAX, 0)).await;
            if crate::agent_message::MessageAdapter::new(agent)
                .and_then(|adapter| adapter.composer(&screen))
                .is_some_and(|composer| !composer.empty)
            {
                return;
            }
            let Ok(_update_guard) = super::agent_updates::launch_guard(&app, Some(agent)) else {
                continue;
            };
            if terminals::write_agent_input(
                &term,
                app.adapter(Some(agent)).as_ref(),
                &id,
                interaction::Input {
                    data: text.as_bytes().to_vec(),
                    enter: true,
                    paste: true,
                    typed: true,
                    ..Default::default()
                },
            )
            .await
            .is_ok()
            {
                return;
            }
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ScreenQuery {
    pub(super) lines: Option<usize>,
}

pub(super) async fn get_screen(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ScreenQuery>,
) -> ApiResult<serde_json::Value> {
    let run = app.run(&id)?;
    if id != ROOT && app.task(&id)?.settled {
        if let Some(snapshot) = super::archive::snapshot(&app.dot, &id)? {
            return Ok(Json(
                serde_json::json!({"lines": snapshot.lines(q.lines.unwrap_or(40))}),
            ));
        }
    }
    if run.hibernated && !run.paused {
        let lines = app
            .snapshots
            .lock()
            .unwrap()
            .get(&id)
            .map(|snapshot| snapshot.lines(q.lines.unwrap_or(40)))
            .unwrap_or_else(|| vec!["No saved screen. Type to resume.".into()]);
        return Ok(Json(serde_json::json!({"lines": lines})));
    }
    let term = app.term(&id).ok_or_else(|| not_found("terminal"))?;
    let count = q.lines.unwrap_or(40);
    let lines = term.blocking(move |term| term.lines(count)).await;
    Ok(Json(serde_json::json!({ "lines": lines })))
}

#[derive(Deserialize)]
pub(super) struct Input {
    text: String,
    #[serde(default)]
    enter: bool,
}

pub(super) async fn send_input(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Input>,
) -> ApiResult<serde_json::Value> {
    agent_input(
        &app,
        &id,
        interaction::Input {
            data: body.text.into_bytes(),
            enter: body.enter,
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(Json(serde_json::json!({})))
}

pub(super) fn input_blocked(app: &App, id: &str) -> std::result::Result<bool, ApiError> {
    Ok(id != ROOT && app.task(id)?.settled)
}

pub(super) async fn agent_input(
    app: &Shared,
    id: &str,
    input: interaction::Input,
    frozen: bool,
) -> std::result::Result<(), ApiError> {
    agent_input_from(app, id, input, frozen, None).await
}

async fn agent_input_from(
    app: &Shared,
    id: &str,
    mut input: interaction::Input,
    frozen: bool,
    typed: Option<Vec<u8>>,
) -> std::result::Result<(), ApiError> {
    let typed_input = input.typed;
    if !input.data.is_empty() || input.enter {
        super::agent_errors::cancel(app, id);
    }
    let _update_guard = super::agent_updates::launch_guard(app, app.run_agent(id))?;
    let owner = owner_lifecycle(app, id)?;
    let _owner_guard = if let Some(owner) = &owner {
        Some(owner.lock().await)
    } else {
        None
    };
    let lifecycle = app.lifecycle(id);
    #[cfg(test)]
    app.input_attempted
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _guard = lifecycle.lock().await;
    terminals::check_guard(&input).await.map_err(conflict)?;
    if input_blocked(app, id)? {
        return Err(conflict(
            "task is settled; unsettle it before sending input",
        ));
    }
    let run = app.run(id)?;
    if let Some(term) = app.term(id).filter(|term| term.exit_code().is_none()) {
        let blocking = if !input.force && (!input.data.is_empty() || input.enter) && !run.hibernated
        {
            let app = app.clone();
            let id = id.to_string();
            let term = term.clone();
            crate::pty::Host::blocking(move || app.blocking_prompt(&id, &term)).await
        } else {
            None
        };
        if let Some(kind) = blocking {
            return Err(conflict(crate::agent_screen::refusal(
                id,
                app.run_agent(id),
                kind,
            )));
        }
        // Explicit dialog answers must bypass a wake queue waiting on that dialog.
        if !run.hibernated && (input.force || (input.data.is_empty() && !input.keys.is_empty())) {
            write_input(app, id, &term, input).await?;
            return Ok(());
        }
    }
    let active = app
        .wake_inputs
        .lock()
        .unwrap()
        .get(id)
        .is_some_and(|q| q.active());
    if (frozen || run.hibernated || active)
        && let Some(typed) = typed
    {
        input.data = typed;
        if input.data.is_empty() && !input.enter {
            return Ok(());
        }
    }
    let mut relaunched = false;
    if run.paused {
        let previous = app.term(id);
        wake_locked(app, id).await?;
        let term = app.term(id).ok_or_else(|| not_found("terminal"))?;
        if previous.is_some_and(|previous| Arc::ptr_eq(&previous, &term)) {
            write_input(app, id, &term, input).await?;
            return Ok(());
        }
        relaunched = true;
    }
    if (run.hibernated && run.session.is_some()) || active {
        if !typed_input && let Some(term) = app.term(id) {
            term.note_viewer_activity();
        }
        let (start, generation) = {
            let mut queues = app.wake_inputs.lock().unwrap();
            let queue = queues.entry(id.into()).or_default();
            let start = queue.push(input).map_err(|_| {
                ApiError(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "wake input queue is limited to 4096 bytes".into(),
                )
            })?;
            (start, queue.generation())
        };
        if !start {
            return Ok(());
        }
        if run.hibernated && !relaunched {
            if let Err(error) = wake_locked(app, id).await {
                app.wake_inputs
                    .lock()
                    .unwrap()
                    .entry(id.into())
                    .or_default()
                    .clear();
                return Err(error);
            }
        }
        let term = app.term(id).ok_or_else(|| not_found("terminal"))?;
        if !typed_input {
            term.note_viewer_activity();
        }
        let app = app.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            deliver_wake_input(app, id, term, generation).await;
        });
        return Ok(());
    }
    if frozen && run.hibernated {
        return Ok(());
    }
    let term = app.term(id).ok_or_else(|| not_found("terminal"))?;
    write_input(app, id, &term, input).await?;
    Ok(())
}

pub(super) async fn write_input(
    app: &App,
    id: &str,
    term: &Terminal,
    input: interaction::Input,
) -> std::result::Result<(), ApiError> {
    let agent = app.run_agent(id);
    let _update_guard = super::agent_updates::launch_guard(app, agent)?;
    let submitted = input.enter || input.data.iter().any(|byte| matches!(byte, b'\r' | b'\n'));
    terminals::write_agent_input(term, app.adapter(agent).as_ref(), id, input)
        .await
        .map_err(|error| conflict(error.to_string()))?;
    if submitted && agent.is_some_and(|agent| agent != crate::model::Agent::Shell) {
        app.agent_states.lock().unwrap().insert(
            id.into(),
            monitor::HookState::new(crate::model::AgentState::Working, now_ms()),
        );
    }
    Ok(())
}

fn clear_wake_input(app: &App, id: &str, generation: u64) {
    if let Some(queue) = app.wake_inputs.lock().unwrap().get_mut(id) {
        if queue.generation() == generation {
            queue.clear();
        }
    }
}

async fn deliver_wake_input(app: Shared, id: String, term: Arc<Terminal>, generation: u64) {
    let deadline = now_ms().saturating_add(20_000);
    let mut hash = None;
    let mut changed = now_ms();
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if app
            .wake_inputs
            .lock()
            .unwrap()
            .get(&id)
            .is_none_or(|q| q.generation() != generation)
        {
            return;
        }
        if term.exit_code().is_some() {
            clear_wake_input(&app, &id, generation);
            return;
        }
        let next = monitor::screen_hash(
            &term
                .blocking(|term| term.lines(usize::MAX))
                .await
                .join("\n"),
        );
        if hash != Some(next) {
            hash = Some(next);
            changed = now_ms();
        }
        if (term.has_live_screen() && now_ms().saturating_sub(changed) >= 1500)
            || now_ms() >= deadline
        {
            break;
        }
    }
    loop {
        let owner = owner_lifecycle(&app, &id).ok().flatten();
        let _owner_guard = if let Some(owner) = &owner {
            Some(owner.lock().await)
        } else {
            None
        };
        let lifecycle = app.lifecycle(&id);
        let _guard = lifecycle.lock().await;
        let valid = !input_blocked(&app, &id).unwrap_or(true)
            && app.run(&id).is_ok_and(|r| !r.hibernated)
            && app
                .term(&id)
                .is_some_and(|current| Arc::ptr_eq(&current, &term))
            && term.exit_code().is_none();
        if !valid {
            clear_wake_input(&app, &id, generation);
            return;
        }
        if app.blocking_prompt(&id, &term).is_some() {
            drop(_guard);
            drop(_owner_guard);
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        let Ok(_update_guard) = super::agent_updates::launch_guard(&app, app.run_agent(&id)) else {
            drop(_guard);
            drop(_owner_guard);
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let input = {
            let mut queues = app.wake_inputs.lock().unwrap();
            let queue = queues.entry(id.clone()).or_default();
            if queue.generation() != generation {
                return;
            }
            queue.next()
        };
        let Some(input) = input else {
            return;
        };
        if write_input(&app, &id, &term, input).await.is_err() {
            clear_wake_input(&app, &id, generation);
            return;
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientMsg {
    Input { data: String },
    Resize { cols: u16, rows: u16 },
}

pub(super) async fn term_ws(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if app.run(&id).is_ok_and(|r| r.hibernated && !r.paused) {
        let snapshot = app
            .snapshots
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .unwrap_or_else(|| {
                let (cols, rows) = *app.term_size.lock().unwrap();
                Snapshot::new(cols, rows, b"No saved screen. Type to resume.")
            });
        return ws.on_upgrade(move |socket| frozen_pump(socket, snapshot, app, id));
    }
    upgrade_terminal(ws, app.term(&id), app, Some(id))
}

async fn frozen_pump(mut socket: WebSocket, snapshot: Snapshot, app: Shared, id: String) {
    if socket
        .send(Message::Binary(snapshot.frame().into()))
        .await
        .is_err()
    {
        return;
    }
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut input = interaction::ViewerInput::default();
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if app.shutting_down.load(std::sync::atomic::Ordering::Relaxed) { let _ = close(&mut socket).await; return; }
                if !app.run(&id).is_ok_and(|r| r.hibernated) {
                    if let Some(term) = app.term(&id) {
                        if socket.send(Message::Binary(bytes::Bytes::from_static(b"\x1bc"))).await.is_err() { return; }
                        pump(socket, term, app, Some(id)).await; return;
                    }
                }
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                    Ok(ClientMsg::Resize { cols, rows }) => {if super::machine::remote::terminal::can_mac_resize_target(&app,&id){record_size(&app,cols,rows);}},
                    Ok(ClientMsg::Input { data }) => { frozen_input(&app, &id, &mut input, data.as_bytes()).await; }
                    Err(_) => {}
                },
                Some(Ok(Message::Binary(bytes))) => { frozen_input(&app, &id, &mut input, &bytes).await; }
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                _ => {}
            }
        }
    }
}

async fn frozen_input(app: &Shared, id: &str, filter: &mut interaction::ViewerInput, bytes: &[u8]) {
    socket_input(app, id, filter, bytes, true).await;
}

pub(super) async fn socket_input(
    app: &Shared,
    id: &str,
    filter: &mut interaction::ViewerInput,
    bytes: &[u8],
    frozen: bool,
) {
    let typed = filter.typed(bytes);
    if !typed.is_empty() {
        super::machine::remote::terminal::mac_input(app, id);
    }
    let data = filter.replies.filter(bytes);
    if data.is_empty() {
        return;
    }
    let _ = crate::pty_host::profile::timed(
        "native_input_poll",
        Some(id),
        agent_input_from(
            app,
            id,
            interaction::Input {
                data,
                enter: false,
                force: true,
                ..Default::default()
            },
            frozen,
            Some(typed),
        ),
    )
    .await;
}

pub(super) async fn shell_ws(
    State(app): State<Shared>,
    UrlPath(id): UrlPath<String>,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(error) = super::shells::wake_saved(&app, &id).await {
        return error.into_response();
    }
    upgrade_terminal(ws, app.shell_term(&id), app, None)
}

fn upgrade_terminal(
    ws: WebSocketUpgrade,
    term: Option<Arc<Terminal>>,
    app: Shared,
    task: Option<String>,
) -> Response {
    match term {
        Some(term) => ws.on_upgrade(move |socket| pump(socket, term, app, task)),
        None => not_found("terminal").into_response(),
    }
}

/// `.treadle/term-size` holds the last viewer size as "cols rows".
pub(super) fn read_term_size(dot: &Path) -> Option<(u16, u16)> {
    let text = std::fs::read_to_string(dot.join("term-size")).ok()?;
    let mut parts = text.split_whitespace().map(|n| n.parse::<u16>().ok());
    match (parts.next()??, parts.next()??) {
        (0, _) | (_, 0) => None,
        size => Some(size),
    }
}

fn record_size(app: &App, cols: u16, rows: u16) {
    if cols > 0 && rows > 0 {
        let changed =
            std::mem::replace(&mut *app.term_size.lock().unwrap(), (cols, rows)) != (cols, rows);
        if changed {
            let _ = std::fs::write(app.dot.join("term-size"), format!("{cols} {rows}"));
        }
    }
}

struct InputTask(tokio::task::JoinHandle<()>);

impl Drop for InputTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn pump(socket: WebSocket, term: Arc<Terminal>, app: Shared, task: Option<String>) {
    let (output, input) = socket.split();
    let mut input = InputTask(tokio::spawn(pump_input(input, term.clone(), app, task)));
    tokio::select! {
        _ = &mut input.0 => {},
        _ = pump_output(output, term) => {},
    }
}

async fn pump_output(mut socket: SplitSink<WebSocket, Message>, term: Arc<Terminal>) {
    let (replay, exited, mut rx, history_before) = native_checkpoint(&term).await;
    if let Some(error) = term.transport_error() {
        let _ = socket
            .send(Message::Binary(
                format!("\x1bcHost unavailable: {error}")
                    .into_bytes()
                    .into(),
            ))
            .await;
        let _ = close(&mut socket).await;
        return;
    }
    if send_history_cursor(&mut socket, history_before)
        .await
        .is_err()
        || socket.send(Message::Binary(replay)).await.is_err()
    {
        return;
    }
    if exited.is_some() {
        let _ = close(&mut socket).await;
        return;
    }
    loop {
        match rx.recv_with_history().await {
            Ok((TermEvent::Data(bytes), history_before)) => {
                if send_history_cursor(&mut socket, history_before)
                    .await
                    .is_err()
                {
                    return;
                }
                if socket.send(Message::Binary(bytes)).await.is_err() {
                    return;
                }
                if term.transport_error().is_some() {
                    let _ = close(&mut socket).await;
                    return;
                }
            }
            Ok((TermEvent::Exit, _)) | Err(RecvError::Closed) => {
                let _ = close(&mut socket).await;
                return;
            }
            Err(RecvError::Lagged(_)) => {
                // The viewer fell behind: reset it and replay from a consistent point.
                let (replay, exited, fresh, history_before) = native_checkpoint(&term).await;
                rx = fresh;
                let frame = tokio::task::spawn_blocking(move || {
                    let mut frame = Vec::with_capacity(3 + replay.len());
                    frame.extend_from_slice(b"\x1bc");
                    frame.extend_from_slice(&replay);
                    frame
                })
                .await
                .expect("native checkpoint framing");
                if send_history_cursor(&mut socket, history_before)
                    .await
                    .is_err()
                    || socket.send(Message::Binary(frame.into())).await.is_err()
                {
                    return;
                }
                if exited.is_some() {
                    let _ = close(&mut socket).await;
                    return;
                }
            }
        }
    }
}

async fn native_checkpoint(
    term: &Terminal,
) -> (
    bytes::Bytes,
    Option<i32>,
    crate::pty_host::client::EventReceiver<crate::pty::TermEvent>,
    Option<u64>,
) {
    term.blocking(|term| match term.presentation_history() {
        Ok(((frame, _, exit, receiver), before)) => (frame, exit, receiver, before),
        Err(_) => {
            let (frame, exit, receiver) = term.subscribe();
            (frame, exit, receiver, None)
        }
    })
    .await
}

async fn send_history_cursor<S: Sink<Message, Error = axum::Error> + Unpin>(
    socket: &mut S,
    before: Option<u64>,
) -> Result<(), axum::Error> {
    if let Some(history_before) = before {
        socket
            .send(Message::Text(
                serde_json::json!({"type":"checkpoint", "history_before":history_before})
                    .to_string()
                    .into(),
            ))
            .await?;
    }
    Ok(())
}

async fn pump_input(
    mut socket: SplitStream<WebSocket>,
    term: Arc<Terminal>,
    app: Shared,
    task: Option<String>,
) {
    let mut input = interaction::ViewerInput::default();
    loop {
        let deadline = input.replies.deadline();
        tokio::select! {
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => {
                let data = input.replies.flush_pending();
                if !data.is_empty(){if let Some(id)=&task{super::machine::remote::terminal::mac_input(&app,id);}else{super::machine::remote::terminal::mac_terminal(&app,&term);}}
                if let Some(id) = &task {
                    let _ = agent_input_from(&app, id, interaction::Input { data, force: true, ..Default::default() }, false, Some(Vec::new())).await;
                } else {
                    let _ = term.write_async(data).await;
                }
            }
            msg = socket.next() => match msg {
                Some(Ok(Message::Text(text))) => match serde_json::from_str::<ClientMsg>(&text) {
                    Ok(ClientMsg::Input { data }) => { if let Some(id) = &task { socket_input(&app, id, &mut input, data.as_bytes(), false).await; } else { if !input.typed(data.as_bytes()).is_empty() {super::machine::remote::terminal::mac_terminal(&app,&term);} let data = input.replies.filter(data.as_bytes()); if !data.is_empty() { let _ = term.write_async(data).await; } } }
                    Ok(ClientMsg::Resize { cols, rows }) => {
                        if !super::machine::remote::terminal::can_mac_resize(&app,&term) {continue;}
                        let app = app.clone();
                        let term = term.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            record_size(&app, cols, rows);
                            let _ = term.resize(cols, rows);
                        }).await;
                    }
                    Err(_) => {}
                },
                Some(Ok(Message::Binary(bytes))) => { if let Some(id) = &task { socket_input(&app, id, &mut input, &bytes, false).await; } else {if !input.typed(&bytes).is_empty() {super::machine::remote::terminal::mac_terminal(&app,&term);} let data = input.replies.filter(&bytes); if !data.is_empty() { let _ = term.write_async(data).await; } } }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

async fn close<S: Sink<Message, Error = axum::Error> + Unpin>(
    socket: &mut S,
) -> Result<(), axum::Error> {
    socket
        .send(Message::Close(Some(CloseFrame {
            code: 1000,
            reason: "exited".into(),
        })))
        .await
}

// ---------- background work ----------

#[cfg(test)]
mod tests {
    use super::super::{ApiError, ROOT};
    use super::{Input, agent_input, clear_wake_input, deliver_wake_input, send_input, term_ws};
    use crate::interaction;
    use crate::model::{Agent, AgentState, Session};
    use crate::pty::{Spawn, Terminal};
    use crate::snapshot::Snapshot;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::{Json, Router};
    use futures_util::StreamExt;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::test_support::{TestDir, app, task};

    #[tokio::test]
    async fn native_checkpoint_cursor_names_the_same_memory_cut_before_binary_output() {
        use crate::pty_host::wire::{Id, Owner, TerminalKind};
        use axum::extract::WebSocketUpgrade;
        use tokio_tungstenite::tungstenite::Message as ClientMessage;
        let dir = TestDir::new();
        let host = crate::pty::Host::fixture(&dir.0).unwrap();
        let mut settings = crate::terminal_colors::TerminalSettings::default();
        settings.scrollback_lines = 4;
        let term = host.create(TerminalKind::Shell, Owner { tenant: Id::new("tenant").unwrap(), workspace: Id::new("root").unwrap() },
            Spawn { program: "/bin/sh", args: &["-c".into(), "i=0; while [ $i -lt 40 ]; do printf 'row-%s\\r\\n' $i; i=$((i+1)); done; printf READY; exec sleep 30".into()], cwd: Path::new("/tmp"), env: &[], cols: 40, rows: 4 },
            Arc::new(std::sync::RwLock::new(settings)), |_| {}).unwrap();
        crate::test_wait::timeout(async {
            while !term.lines(4).join("\n").contains("READY") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let ((_, _, _, _), before) = term.presentation_history().unwrap();
        let info = term.hosted_info().unwrap();
        assert_eq!(
            before,
            Some(info.history_total_lines.saturating_sub(info.history_lines) as u64)
        );
        assert!(before.unwrap() > 0);
        let ((_, _, _, mut existing), _) = term.presentation_history().unwrap();
        let ((_, _, _, _), replacement_before) = term.presentation_history().unwrap();
        let (crate::pty::TermEvent::Data(_), queued_before) =
            existing.recv_with_history().await.unwrap()
        else {
            panic!("replacement checkpoint")
        };
        assert_eq!(queued_before, replacement_before);
        let previous = term.read_history(before.unwrap(), 200).unwrap();
        assert_eq!(
            previous.before as u64 + previous.lines.len() as u64,
            before.unwrap()
        );

        let (_socket_dir, listener) = super::super::test_support::socket_listener();
        let address = listener
            .local_addr()
            .unwrap()
            .as_pathname()
            .unwrap()
            .to_path_buf();
        let attached = term.clone();
        let router = Router::new().route(
            "/term",
            get(move |ws: WebSocketUpgrade| {
                let term = attached.clone();
                async move {
                    ws.on_upgrade(move |socket| async move {
                        let (sink, _) = socket.split();
                        super::pump_output(sink, term).await;
                    })
                }
            }),
        );
        let serving = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let stream = tokio::net::UnixStream::connect(address).await.unwrap();
        let (mut socket, _) = tokio_tungstenite::client_async("ws://localhost/term", stream)
            .await
            .unwrap();
        let first = socket.next().await.unwrap().unwrap();
        let ClientMessage::Text(text) = first else {
            panic!("cursor must precede binary checkpoint")
        };
        let metadata: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(metadata["history_before"].as_u64(), before);
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            ClientMessage::Binary(_)
        ));
        serving.abort();
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn kickoff_paste_keeps_the_submit_carriage_return_outside_the_prompt() {
        let dir = TestDir::new();
        let bytes = dir.0.join("input");
        let text = crate::agents::review_kickoff("TASK-t537.md");
        let expected = format!("\x1b[200~{text}\x1b[201~\r");
        let app = app();
        app.store.lock().unwrap().tasks.push(task());
        let term = Terminal::spawn_hosted(Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "stty raw -echo; printf '\\033[?2004hREADY'; dd bs=1 count=\"$2\" of=\"$1\" 2>/dev/null; printf DONE; exec sleep 30".into(), "fixture".into(), bytes.to_string_lossy().into(), expected.len().to_string()],
            cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 120, rows: 48,
        }, |_| {}).unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        let sent = crate::test_wait::timeout(super::type_when_settled(
            app,
            "t1".into(),
            term.clone(),
            Agent::Claude,
            text,
        ))
        .await;
        crate::test_wait::timeout(async {
            while !term.lines(usize::MAX).join("\n").contains("DONE") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term.kill_and_wait().await;
        sent.unwrap();
        assert_eq!(std::fs::read(bytes).unwrap(), expected.as_bytes());
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn output_keeps_streaming_while_input_waits_for_lifecycle_and_then_arrives_in_order() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::{connect_async, tungstenite::Message as ClientMessage};
        let dir = TestDir::new();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        app.store.lock().unwrap().tasks.push(task());
        let term = Terminal::spawn_hosted(Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "stty -echo; printf 'READY\\r\\n'; IFS= read -r first; IFS= read -r second; printf 'ORDER:%s,%s\\r\\n' \"$first\" \"$second\"; exec sleep 30".into()],
            cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())],
            cols: 91, rows: 27,
        }, |_| {}).unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let attached = term.clone();
        let router = Router::new()
            .route(
                "/term",
                get(move |State(app), ws| {
                    let term = attached.clone();
                    async move { super::upgrade_terminal(ws, Some(term), app, Some("t1".into())) }
                }),
            )
            .with_state(app.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (mut socket, _) = connect_async(format!("ws://{address}/term")).await.unwrap();
        let mut output = Vec::new();
        crate::test_wait::timeout(async {
            while !output.windows(5).any(|bytes| bytes == b"READY") {
                if let ClientMessage::Binary(bytes) = socket.next().await.unwrap().unwrap() {
                    output.extend_from_slice(&bytes);
                }
            }
        })
        .await
        .unwrap();
        let lifecycle = app.lifecycle("t1");
        let guard = lifecycle.lock().await;
        socket
            .send(ClientMessage::Binary(b"first\r".to_vec().into()))
            .await
            .unwrap();
        socket
            .send(ClientMessage::Binary(b"second\r".to_vec().into()))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            while app
                .input_attempted
                .load(std::sync::atomic::Ordering::Relaxed)
                == 0
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        term.fixture_output(b"OUTPUT WHILE LOCKED\r\n");
        crate::test_wait::timeout(async {
            while !output
                .windows(19)
                .any(|bytes| bytes == b"OUTPUT WHILE LOCKED")
            {
                if let ClientMessage::Binary(bytes) = socket.next().await.unwrap().unwrap() {
                    output.extend_from_slice(&bytes);
                }
            }
        })
        .await
        .expect("output must not wait for the input lifecycle lock");
        drop(guard);
        crate::test_wait::timeout(async {
            while !output
                .windows(18)
                .any(|bytes| bytes == b"ORDER:first,second")
            {
                if let ClientMessage::Binary(bytes) = socket.next().await.unwrap().unwrap() {
                    output.extend_from_slice(&bytes);
                }
            }
        })
        .await
        .expect("queued input remains ordered");
        socket.close(None).await.unwrap();
        term.kill_and_wait().await;
        server.abort();
    }

    async fn dialog_fixture(agent: Agent, screen: &str) -> (super::Shared, Arc<Terminal>) {
        let app = app();
        app.store
            .lock()
            .unwrap()
            .tasks
            .push(crate::model::TaskRecord {
                agent: Some(agent),
                ..task()
            });
        let term = Terminal::spawn_hosted(Spawn {
            program: "/bin/sh",
            args: &["-c".into(), "stty -echo; printf '\\033[2J\\033[H%s' \"$1\"; IFS= read -r answer; printf '\\033[2J\\033[HREADY'; IFS= read -r message; printf 'RECEIVED:%s' \"$message\"; exec sleep 30".into(), "fixture".into(), screen.into()],
            cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 100, rows: 30,
        }, |_| {}).unwrap();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        crate::test_wait::timeout(async {
            while app.blocking_prompt("t1", &term).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        (app, term)
    }

    #[tokio::test]
    async fn blocking_dialogs_refuse_text_but_allow_explicit_keys_and_force() {
        for agent in [Agent::Codex, Agent::Claude, Agent::Smith] {
            for screen in [
                "Update available\r\n› 1. Update now\r\n  2. Skip",
                "Trust this folder?",
                "Allow once",
                "› 1. First\r\n  2. Second",
            ] {
                let (app, term) = dialog_fixture(agent, screen).await;
                let result = agent_input(
                    &app,
                    "t1",
                    interaction::Input {
                        data: b"continue".to_vec(),
                        enter: true,
                        typed: true,
                        ..Default::default()
                    },
                    false,
                )
                .await;
                assert!(
                    matches!(result, Err(ApiError(StatusCode::CONFLICT, ref message)) if message.contains("--key") && message.contains("--force"))
                );
                agent_input(
                    &app,
                    "t1",
                    interaction::Input {
                        keys: b"\r".to_vec(),
                        typed: true,
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap_or_else(|e| panic!("{}", e.1));
                crate::test_wait::timeout(async {
                    while !term.lines(usize::MAX).join("\n").contains("READY") {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                assert!(app.blocking_prompt("t1", &term).is_none());
                term.kill_and_wait().await;
            }
            let (app, term) = dialog_fixture(agent, "Allow once").await;
            agent_input(
                &app,
                "t1",
                interaction::Input {
                    data: b"yes".to_vec(),
                    enter: true,
                    force: true,
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_or_else(|e| panic!("{}", e.1));
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn automatic_kickoff_and_wake_messages_wait_for_the_dialog_to_clear() {
        for wake in [false, true] {
            let (app, term) = dialog_fixture(
                Agent::Codex,
                "Update available\r\n› 1. Update now\r\n  2. Skip",
            )
            .await;
            let worker = if wake {
                let mut queues = app.wake_inputs.lock().unwrap();
                let queue = queues.entry("t1".into()).or_default();
                queue
                    .push(interaction::Input {
                        data: b"review findings".to_vec(),
                        enter: true,
                        ..Default::default()
                    })
                    .unwrap();
                tokio::spawn(deliver_wake_input(
                    app.clone(),
                    "t1".into(),
                    term.clone(),
                    queue.generation(),
                ))
            } else {
                tokio::spawn(super::type_when_settled(
                    app.clone(),
                    "t1".into(),
                    term.clone(),
                    Agent::Codex,
                    "review findings".into(),
                ))
            };
            tokio::time::sleep(Duration::from_millis(1800)).await;
            assert!(
                !worker.is_finished(),
                "blocked messages must remain pending"
            );
            assert!(!term.lines(usize::MAX).join("\n").contains("READY"));
            agent_input(
                &app,
                "t1",
                interaction::Input {
                    keys: b"\r".to_vec(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_or_else(|e| panic!("{}", e.1));
            tokio::time::timeout(Duration::from_secs(6), worker)
                .await
                .unwrap()
                .unwrap();
            crate::test_wait::timeout(async {
                while !term
                    .lines(usize::MAX)
                    .join("\n")
                    .contains("RECEIVED:review findings")
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            term.kill_and_wait().await;
        }
    }

    #[tokio::test]
    async fn updating_a_paused_cli_keeps_wake_text_queued_behind_its_new_dialog() {
        let dir = TestDir::new();
        let mut app = super::super::test_support::restore_fixture(
            &dir,
            "#!/bin/sh\nstty -echo\nprintf 'Trust this folder?'\nIFS= read -r answer\nprintf '\\033[2J\\033[HREADY'\nIFS= read -r message\nprintf 'RECEIVED:%s' \"$message\"\nexec sleep 30\n",
        );
        Arc::get_mut(&mut app).unwrap().global_config_file = dir.0.join("global/config.json");
        let updates = dir.0.join("global/agent-updates");
        std::fs::create_dir_all(&updates).unwrap();
        std::fs::write(
            updates.join("claude-updated-at"),
            crate::model::now_ms().to_string(),
        )
        .unwrap();
        let old = super::super::test_support::test_terminal().await;
        old.pause().unwrap();
        app.terms.lock().unwrap().insert("t1".into(), old.clone());
        app.with_run("t1", |run| run.paused = true).unwrap();
        agent_input(
            &app,
            "t1",
            interaction::Input {
                data: b"continue work".to_vec(),
                enter: true,
                typed: true,
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
        let term = app.term("t1").unwrap();
        assert!(!Arc::ptr_eq(&old, &term));
        crate::test_wait::timeout(async {
            while app.blocking_prompt("t1", &term).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(app.wake_inputs.lock().unwrap()["t1"].active());
        agent_input(
            &app,
            "t1",
            interaction::Input {
                keys: b"\r".to_vec(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(6), async {
            while !term
                .lines(usize::MAX)
                .join("\n")
                .contains("RECEIVED:continue work")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        term.kill_and_wait().await;
    }

    #[tokio::test]
    async fn attached_agent_and_shell_viewers_cannot_duplicate_replies_but_keep_keyboard_input() {
        use futures_util::SinkExt as _;
        use tokio_tungstenite::{client_async, tungstenite::Message as ClientMessage};

        let colors = b"\x1b]10;rgb:dcdc/e0e0/e5e5\x07\x1b]11;rgb:0c0c/0f0f/1414\x1b\\\x1b]12;rgb:dcdc/e0e0/e5e5\x07\x1b]4;0;rgb:1d1d/1f1f/2121\x1b\\";
        let other = b"k\x1b[A\x1b[13;2u\x1b";
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        for shell in [false, true] {
            let app = app();
            app.store.lock().unwrap().tasks.push(task());
            let script = format!(
                "stty raw -echo; printf READY; dd bs=1 count=1 >/dev/null 2>/dev/null; \
                 printf '\\033]10;?\\007\\033]11;?\\033\\\\\\033]12;?\\007\\033]4;0;?\\033\\\\'; \
                 printf '<COLORS>'; dd bs=1 count={} 2>/dev/null | od -An -v -tx1; printf '</COLORS>'; \
                 printf '<INPUT>'; dd bs=1 count={} 2>/dev/null | od -An -v -tx1; printf '</INPUT>'; \
                 stty min 0 time 1; dd bs=1 count=1 2>/dev/null; printf CHECKED; exec sleep 30",
                colors.len(),
                other.len()
            );
            let term = Terminal::spawn_hosted_with_settings(
                Spawn {
                    program: "/bin/sh",
                    args: &["-c".into(), script],
                    cwd: Path::new("/"),
                    env: &[("PATH".into(), "/usr/bin:/bin".into())],
                    cols: 91,
                    rows: 27,
                },
                app.terminal_settings.clone(),
                |_| {},
            )
            .unwrap();
            app.terms.lock().unwrap().insert("t1".into(), term.clone());
            let (_socket_dir, listener) = super::super::test_support::socket_listener();
            let address = listener
                .local_addr()
                .unwrap()
                .as_pathname()
                .unwrap()
                .to_path_buf();
            let attached = term.clone();
            let router = Router::new()
                .route(
                    "/term",
                    get(move |State(app), ws| {
                        let attached = attached.clone();
                        async move {
                            super::upgrade_terminal(
                                ws,
                                Some(attached),
                                app,
                                (!shell).then(|| "t1".into()),
                            )
                        }
                    }),
                )
                .with_state(app);
            let server = tokio::spawn(async move {
                axum::serve(listener, router).await.unwrap();
            });
            let (mut socket, _) = client_async(
                "ws://localhost/term",
                tokio::net::UnixStream::connect(&address).await.unwrap(),
            )
            .await
            .unwrap();
            let outcome = crate::test_wait::timeout(async {
                let mut output = Vec::new();
                while !output.windows(5).any(|w| w == b"READY") {
                    if let ClientMessage::Binary(bytes) = socket.next().await.unwrap().unwrap() {
                        output.extend_from_slice(&bytes);
                    }
                }
                socket.send(ClientMessage::Binary(b"g".to_vec().into())).await.unwrap();
                while !output.windows(8).any(|w| w == b"</COLORS") {
                    if let ClientMessage::Binary(bytes) = socket.next().await.unwrap().unwrap() {
                        output.extend_from_slice(&bytes);
                    }
                }
                // Exercise JSON and binary viewer input, including a reply spanning frames.
                socket.send(ClientMessage::Text(serde_json::json!({"type": "input", "data": String::from_utf8_lossy(colors)}).to_string().into())).await.unwrap();
                for chunk in colors.chunks(5) {
                    socket.send(ClientMessage::Binary(chunk.to_vec().into())).await.unwrap();
                }
                socket.send(ClientMessage::Binary(b"\x1b]52;c;c2VjcmV0\x07".to_vec().into())).await.unwrap();
                socket.send(ClientMessage::Binary(b"\x1b[?1;2c\x1b[1;1R\x1b[?31u\x1bP>|viewer\x1b\\\x1b[4;0;0t\x1b[8;27;91t".to_vec().into())).await.unwrap();
                socket.send(ClientMessage::Binary(other[..other.len() - 1].to_vec().into())).await.unwrap();
                socket.send(ClientMessage::Binary(b"\x1b".to_vec().into())).await.unwrap();
                while !output.windows(7).any(|w| w == b"CHECKED") {
                    if let ClientMessage::Binary(bytes) = socket.next().await.unwrap().unwrap() {
                        output.extend_from_slice(&bytes);
                    }
                }
                output
            }).await;
            term.kill_and_wait().await;
            server.abort();
            let output = outcome.expect("viewer input reaches the PTY");
            let output = String::from_utf8_lossy(&output);
            for (tag, expected) in [("COLORS", colors.as_slice()), ("INPUT", other.as_slice())] {
                let actual = output
                    .split(&format!("<{tag}>"))
                    .nth(1)
                    .unwrap()
                    .split(&format!("</{tag}>"))
                    .next()
                    .unwrap();
                assert_eq!(
                    actual.split_whitespace().collect::<String>(),
                    hex(expected),
                    "{tag}, shell={shell}"
                );
            }
            assert!(
                output.ends_with("</INPUT>CHECKED"),
                "no extra bytes: {output:?}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn frozen_focus_and_da_do_not_wake_but_a_persons_key_resumes_once() {
        use futures_util::{SinkExt as _, StreamExt as _};
        use std::os::unix::fs::PermissionsExt as _;
        use tokio_tungstenite::{client_async, tungstenite::Message as ClientMessage};
        let dir = TestDir::new();
        // The launch adapter resolves this local fixture before PATH. No native agent runs.
        let stub = dir.0.join("claude");
        std::fs::write(
            &stub,
            "#!/bin/sh\nprintf ready\nwhile IFS= read -r line; do :; done\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut app = app();
        Arc::get_mut(&mut app).unwrap().exe = dir.0.join("treadle");
        Arc::get_mut(&mut app).unwrap().state_file = dir.0.join("state.json");
        Arc::get_mut(&mut app).unwrap().dot = dir.0.join(".treadle");
        std::fs::create_dir(&app.dot).unwrap();
        let mut task = task();
        task.worktree = Some(dir.0.clone());
        task.run.hibernated = true;
        task.run.session = Some(Session {
            agent: Agent::Claude,
            id: "fixture".into(),
        });
        app.store.lock().unwrap().tasks.push(task);
        app.snapshots
            .lock()
            .unwrap()
            .insert("t1".into(), Snapshot::new(91, 27, b"saved"));
        let (_socket_dir, listener) = super::super::test_support::socket_listener();
        let address = listener
            .local_addr()
            .unwrap()
            .as_pathname()
            .unwrap()
            .to_path_buf();
        let router = Router::new()
            .route("/api/tasks/{id}/term", get(term_ws))
            .with_state(app.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let (mut socket, _) = client_async(
            "ws://localhost/api/tasks/t1/term",
            tokio::net::UnixStream::connect(&address).await.unwrap(),
        )
        .await
        .unwrap();
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            ClientMessage::Binary(_)
        ));
        socket
            .send(ClientMessage::Text(
                serde_json::json!({"type":"input","data":"\u{1b}[I\u{1b}[?1;2c"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        socket
            .send(ClientMessage::Text(
                serde_json::json!({"type":"resize","cols":111,"rows":22})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            while *app.term_size.lock().unwrap() != (111, 22) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("resize acknowledges the preceding input frame");
        assert!(app.run("t1").unwrap().hibernated);
        assert!(!app.wake_inputs.lock().unwrap().contains_key("t1"));
        assert!(app.term("t1").is_none());
        socket
            .send(ClientMessage::Text(
                serde_json::json!({"type":"input","data":"a"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            while app.run("t1").unwrap().wakes == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a human key wakes the agent");
        let run = app.run("t1").unwrap();
        assert!(!run.hibernated);
        assert_eq!(run.wakes, 1);
        let term = app.term("t1").unwrap();
        assert_eq!(
            app.agent_states
                .lock()
                .unwrap()
                .get("t1")
                .map(|reported| reported.state),
            Some(AgentState::Idle)
        );
        socket
            .send(ClientMessage::Text(
                serde_json::json!({"type":"input","data":"\u{1b}[O\u{1b}[?31u"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        assert_eq!(app.run("t1").unwrap().wakes, 1);
        term.kill_and_wait().await;
        server.abort();
    }

    #[tokio::test]
    async fn missing_snapshot_websocket_serves_a_readable_resumable_placeholder() {
        use tokio_tungstenite::{client_async, tungstenite::Message as ClientMessage};
        let app = app();
        let mut task = task();
        task.run.hibernated = true;
        task.run.session = Some(Session {
            agent: Agent::Claude,
            id: "saved".into(),
        });
        app.store.lock().unwrap().tasks.push(task);
        let (_socket_dir, listener) = super::super::test_support::socket_listener();
        let address = listener
            .local_addr()
            .unwrap()
            .as_pathname()
            .unwrap()
            .to_path_buf();
        let router = Router::new()
            .route("/api/tasks/{id}/term", get(term_ws))
            .with_state(app);
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let (mut socket, _) = client_async(
            "ws://localhost/api/tasks/t1/term",
            tokio::net::UnixStream::connect(&address).await.unwrap(),
        )
        .await
        .unwrap();
        let message = crate::test_wait::timeout(socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            matches!(message, ClientMessage::Binary(bytes) if String::from_utf8_lossy(&bytes).contains("No saved screen. Type to resume."))
        );
        server.abort();
    }

    #[tokio::test]
    async fn settled_http_input_is_rejected_and_unknown_sessions_do_not_auto_wake() {
        let app = app();
        let mut task = task();
        task.settled = true;
        app.store.lock().unwrap().tasks.push(task);
        let result = send_input(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Input {
                text: "hello".into(),
                enter: true,
            }),
        )
        .await;
        assert!(
            matches!(result, Err(ApiError(StatusCode::CONFLICT, ref text)) if text.contains("settled"))
        );
        app.root.lock().unwrap().run.hibernated = true;
        agent_input(
            &app,
            ROOT,
            interaction::Input {
                data: b"ignored".to_vec(),
                enter: false,
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap_or_else(|e| panic!("{}", e.1));
        assert!(app.wake_inputs.lock().unwrap().is_empty());
        assert_eq!(app.root.lock().unwrap().run.wakes, 0);
    }

    #[test]
    fn cancelled_workers_cannot_clear_a_later_wake_queue() {
        let app = app();
        let mut queues = app.wake_inputs.lock().unwrap();
        let queue = queues.entry("t1".into()).or_default();
        queue
            .push(interaction::Input {
                data: b"old".to_vec(),
                enter: false,
                ..Default::default()
            })
            .unwrap();
        let old = queue.generation();
        queue.clear();
        queue
            .push(interaction::Input {
                data: b"new".to_vec(),
                enter: false,
                ..Default::default()
            })
            .unwrap();
        let new = queue.generation();
        drop(queues);
        clear_wake_input(&app, "t1", old);
        let mut queues = app.wake_inputs.lock().unwrap();
        let queue = queues.get_mut("t1").unwrap();
        assert_eq!(queue.generation(), new);
        assert_eq!(queue.next().unwrap().data, b"new");
    }

    #[tokio::test]
    async fn active_wake_queue_delivers_http_input_once_and_in_order() {
        let app = app();
        app.store.lock().unwrap().tasks.push(task());
        let term = Terminal::spawn_hosted(Spawn { program: "/bin/sh", args: &["-c".into(), "stty -echo; printf ready; while IFS= read -r line; do printf 'got:%s\\n' \"$line\"; done".into()], cwd: Path::new("/"), env: &[("PATH".into(), "/usr/bin:/bin".into())], cols: 91, rows: 27 }, |_| {}).unwrap();
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let output_at = term.last_output_at();
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        app.wake_inputs
            .lock()
            .unwrap()
            .entry("t1".into())
            .or_default()
            .push(interaction::Input {
                data: b"one".to_vec(),
                enter: true,
                ..Default::default()
            })
            .unwrap();
        let generation = app.wake_inputs.lock().unwrap()["t1"].generation();
        let worker = tokio::spawn(deliver_wake_input(
            app.clone(),
            "t1".into(),
            term.clone(),
            generation,
        ));
        let _ = send_input(
            State(app.clone()),
            UrlPath("t1".into()),
            Json(Input {
                text: "two".into(),
                enter: true,
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("{}", e.1));
        tokio::time::timeout(Duration::from_secs(6), worker)
            .await
            .expect("queued input is delivered")
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let replay = term.subscribe().0;
        let replay = String::from_utf8_lossy(&replay);
        assert_eq!(replay.matches("got:one").count(), 1);
        assert_eq!(replay.matches("got:two").count(), 1);
        assert!(replay.find("got:one").unwrap() < replay.find("got:two").unwrap());
        assert!(!app.wake_inputs.lock().unwrap()["t1"].active());
        assert_eq!(
            term.last_output_at(),
            output_at,
            "HTTP input must keep viewer-noise filtering"
        );
        assert_eq!(app.run("t1").unwrap_or_else(|e| panic!("{}", e.1)).wakes, 0);
        term.kill_and_wait().await;
    }
}
