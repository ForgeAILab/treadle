use super::*;
use axum::extract::{
    FromRequestParts,
    ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
};
use futures_util::StreamExt;

#[path = "attachments.rs"]
mod attachments;

#[cfg(test)]
#[path = "attachment_tests.rs"]
mod attachment_tests;

#[derive(Clone)]
enum Owner {
    Mac,
    Device(String, String),
}
#[derive(Default)]
struct Ownership {
    owner: Option<Owner>,
    deadline: Option<u64>,
}
pub(in crate::daemon) struct Control {
    inner: Mutex<Ownership>,
    changed: watch::Sender<u64>,
}
impl Default for Control {
    fn default() -> Self {
        Self {
            inner: Default::default(),
            changed: watch::channel(0).0,
        }
    }
}
impl Control {
    fn expire(&self) {
        let mut c = self.inner.lock().unwrap();
        if c.deadline.is_some_and(|d| now_ms() >= d) {
            c.owner = None;
            c.deadline = None;
            drop(c);
            self.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
    }
    fn owns(&self, id: &str) -> bool {
        self.expire();
        matches!(&self.inner.lock().unwrap().owner,Some(Owner::Device(owner,_)) if owner==id)
    }
    fn acquire(&self, device: &Device) -> std::result::Result<(), Response> {
        self.expire();
        let mut c = self.inner.lock().unwrap();
        if matches!(&c.owner,Some(Owner::Device(id,_)) if id!=&device.device_id) {
            return Err(error(409, "control_busy"));
        }
        c.owner = Some(Owner::Device(device.device_id.clone(), device.name.clone()));
        c.deadline = Some(now_ms() + 60000);
        drop(c);
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
        Ok(())
    }
    fn release(&self, id: &str) {
        let mut c = self.inner.lock().unwrap();
        if matches!(&c.owner,Some(Owner::Device(owner,_)) if owner==id) {
            c.owner = None;
            c.deadline = None;
            drop(c);
            self.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
    }
    fn touch(&self, id: &str) {
        let mut c = self.inner.lock().unwrap();
        if matches!(&c.owner,Some(Owner::Device(owner,_)) if owner==id) {
            c.deadline = Some(now_ms() + 60000);
        }
    }
    fn value(&self, size: (u16, u16)) -> Value {
        self.expire();
        let c = self.inner.lock().unwrap();
        let owner = match &c.owner {
            Some(Owner::Mac) => json!({"kind":"mac"}),
            Some(Owner::Device(id, name)) => json!({"kind":"device","device_id":id,"name":name}),
            None => Value::Null,
        };
        json!({"controller":owner,"idle_deadline":c.deadline,"size":{"rows":size.0,"cols":size.1}})
    }
}
fn control(app: &App, id: &str) -> Arc<Control> {
    app.remote_controls
        .lock()
        .unwrap()
        .entry(id.into())
        .or_default()
        .clone()
}
pub(in crate::daemon) fn mac_input(app: &App, id: &str) {
    let c = control(app, id);
    let mut state = c.inner.lock().unwrap();
    state.owner = Some(Owner::Mac);
    state.deadline = Some(now_ms() + 60000);
    drop(state);
    c.changed.send_modify(|n| *n = n.wrapping_add(1));
}
fn terminal_id(app: &App, term: &Arc<Terminal>) -> Option<String> {
    app.terms
        .lock()
        .unwrap()
        .iter()
        .find(|(_, t)| Arc::ptr_eq(term, t))
        .map(|(id, _)| id.clone())
        .or_else(|| {
            app.shells
                .lock()
                .unwrap()
                .live
                .iter()
                .find(|(_, s)| Arc::ptr_eq(term, &s.term))
                .map(|(id, _)| id.clone())
        })
}
pub(in crate::daemon) fn mac_terminal(app: &App, term: &Arc<Terminal>) {
    if let Some(id) = terminal_id(app, term) {
        mac_input(app, &id);
    }
}
pub(in crate::daemon) fn can_mac_resize_target(app: &App, id: &str) -> bool {
    let c = control(app, id);
    c.expire();
    !matches!(c.inner.lock().unwrap().owner, Some(Owner::Device(..)))
}
pub(in crate::daemon) fn can_mac_resize(app: &App, term: &Arc<Terminal>) -> bool {
    terminal_id(app, term).is_none_or(|id| {
        let c = control(app, &id);
        c.expire();
        !matches!(c.inner.lock().unwrap().owner, Some(Owner::Device(..)))
    })
}
pub(in crate::daemon) fn summary(app: &App, id: &str, size: (u16, u16)) -> Value {
    control(app, id).value(size)
}
pub(super) fn release_device(server: &Machine, device: &str) {
    if let Ok(tenants) = server.tenants.try_lock() {
        for t in tenants.values() {
            for c in t.app.remote_controls.lock().unwrap().values() {
                c.release(device);
            }
        }
    }
}
pub(super) async fn release_all(server: &Machine) {
    let tenants = server.tenants.lock().await;
    for tenant in tenants.values() {
        for control in tenant.app.remote_controls.lock().unwrap().values() {
            let mut state = control.inner.lock().unwrap();
            if matches!(state.owner, Some(Owner::Device(..))) {
                state.owner = None;
                state.deadline = None;
                drop(state);
                control.changed.send_modify(|n| *n = n.wrapping_add(1));
            }
        }
    }
}
fn term(app: &App, id: &str) -> Option<Arc<Terminal>> {
    app.term(id).or_else(|| app.shell_term(id))
}
fn size(app: &App, id: &str) -> (u16, u16) {
    term(app, id)
        .map(|t| t.size())
        .or_else(|| {
            app.snapshots
                .lock()
                .unwrap()
                .get(id)
                .map(|s| (s.rows, s.cols))
        })
        .unwrap_or_else(|| {
            let (c, r) = *app.term_size.lock().unwrap();
            (r, c)
        })
}
fn state(app: &App, id: &str, project: &str, run: &str, c: &Control) -> Value {
    json!({"project_id":project,"target":id,"run_id":run,"control":c.value(size(app,id))})
}
fn selected(server: &Server, device: &str, project: &str, id: &str) -> bool {
    server
        .remote
        .selected
        .lock()
        .unwrap()
        .get(device)
        .is_some_and(|(p, t)| p == project && t == id)
}
fn permitted(
    server: &Server,
    app: &App,
    device: &str,
    project: &str,
    id: &str,
    c: &Control,
) -> bool {
    server.remote.active(device)
        && selected(server, device, project, id)
        && c.owns(device)
        && !app.shutting_down.load(std::sync::atomic::Ordering::SeqCst)
        && server.tenants.try_lock().is_ok_and(|tenants| {
            tenants
                .get(project)
                .is_some_and(|t| std::ptr::eq(t.app.as_ref(), app))
        })
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Input {
    text: String,
    keys: Vec<String>,
    paste: bool,
    enter: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mode {
    mode: String,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Frame {
    Input { data: String },
    Resize { cols: u32, rows: u32 },
}
struct Slot {
    server: std::sync::Weak<Server>,
    project: String,
    id: String,
    device: String,
    control: Arc<Control>,
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(server) = self.server.upgrade() {
            let mut selections = server.remote.selected.lock().unwrap();
            if selections.get(&self.device) == Some(&(self.project.clone(), self.id.clone())) {
                selections.remove(&self.device);
            }
        }
        self.control.release(&self.device);
    }
}
pub(super) async fn handle(
    server: Machine,
    device: Device,
    app: Shared,
    project: String,
    id: String,
    request: Request,
) -> std::result::Result<Response, Response> {
    if request.uri().path().ends_with("/attachments") {
        return attachments::handle(&server, &device, &app, &project, &id, request).await;
    }
    if request.uri().query().is_some() {
        return Err(error(400, "invalid_request"));
    }
    let epoch = server.remote.feed.lock().await.epoch.clone();
    let run = state::run_id(&epoch, &app, &id).ok_or_else(|| error(404, "not_found"))?;
    let c = control(&app, &id);
    if request.uri().path().ends_with("/control") {
        if request.method() == Method::GET {
            return Ok(response(state(&app, &id, &project, &run, &c)));
        }
        if request.method() == Method::DELETE {
            c.release(&device.device_id);
            server.remote.audit(
                &device.device_id,
                Some(&project),
                Some(&id),
                None,
                "terminal_control",
                "accepted",
            );
            return Ok(response(state(&app, &id, &project, &run, &c)));
        }
        if request.method() != Method::POST {
            return Err(error(404, "route_not_allowed"));
        }
        let mode: Mode = body(request).await?;
        if mode.mode != "type" {
            return Err(error(400, "invalid_request"));
        }
        if !selected(&server, &device.device_id, &project, &id) {
            return Err(error(409, "control_required"));
        }
        if !server.remote.active(&device.device_id) {
            return Err(error(401, "unauthorized"));
        }
        c.acquire(&device)?;
        server.remote.audit(
            &device.device_id,
            Some(&project),
            Some(&id),
            None,
            "terminal_control",
            "accepted",
        );
        return Ok(response(state(&app, &id, &project, &run, &c)));
    }
    if request.method() == Method::POST {
        let body: Input = body(request).await?;
        if !body.paste && body.text.contains(['\n', '\r']) {
            return Err(error(400, "invalid_request"));
        }
        let mut keys = Vec::new();
        for key in body.keys {
            if key != key.to_lowercase() {
                return Err(error(400, "invalid_key"));
            }
            keys.extend(terminals::key_bytes(&key).map_err(|_| error(400, "invalid_key"))?);
        }
        if body.text.len() + keys.len() + usize::from(body.enter) > 65536 {
            return Err(error(413, "input_too_large"));
        }
        let input = interaction::Input {
            data: body.text.into_bytes(),
            keys,
            paste: body.paste,
            enter: body.enter,
            typed: true,
            ..Default::default()
        };
        input_to(&server, &device, &app, &project, &id, &c, input).await?;
        return Ok(response(json!({})));
    }
    let (mut parts, _) = request.into_parts();
    let ws = WebSocketUpgrade::from_request_parts(&mut parts, &())
        .await
        .map_err(|_| error(400, "invalid_request"))?
        .max_message_size(65536)
        .max_frame_size(65536);
    {
        let mut selected = server.remote.selected.lock().unwrap();
        if selected.contains_key(&device.device_id) {
            return Err(error(429, "connection_limit"));
        }
        selected.insert(device.device_id.clone(), (project.clone(), id.clone()));
    }
    let slot = Slot {
        server: Arc::downgrade(&server),
        project: project.clone(),
        id: id.clone(),
        device: device.device_id.clone(),
        control: c.clone(),
    };
    Ok(ws.on_upgrade(move |socket| {
        pump(
            server, device, app, project, id, epoch, run, c, socket, slot,
        )
    }))
}
async fn input_to(
    server: &Machine,
    device: &Device,
    app: &Shared,
    project: &str,
    id: &str,
    c: &Arc<Control>,
    mut input: interaction::Input,
) -> std::result::Result<(), Response> {
    if !permitted(server, app, &device.device_id, project, id, c) {
        return Err(error(409, "control_required"));
    }
    if term(app, id).is_some_and(|t| t.exit_code().is_some())
        && !app.run(id).is_ok_and(|r| r.hibernated)
    {
        return Err(error(410, "terminal_gone"));
    }
    let generation = *server.remote.generation.borrow();
    let weak = Arc::downgrade(server);
    let weak_app = Arc::downgrade(app);
    let owner = device.device_id.clone();
    let guard_project = project.to_owned();
    let target = id.to_owned();
    let ctl = c.clone();
    input.guard = Some(Arc::new(move || {
        let server = weak.upgrade().ok_or("unauthorized")?;
        let app = weak_app.upgrade().ok_or("terminal_gone")?;
        if *server.remote.generation.borrow() == generation
            && permitted(&server, &app, &owner, &guard_project, &target, &ctl)
        {
            Ok(())
        } else {
            Err("control_required".into())
        }
    }));
    if app.shell_term(id).is_some() {
        terminals::write_input(&term(app, id).unwrap(), input)
            .await
            .map_err(|_| error(409, "control_required"))?;
    } else {
        input::agent_input(app, id, input, false)
            .await
            .map_err(|e| {
                if e.1.contains("queue") || e.1.contains("4096") {
                    error(413, "input_too_large")
                } else {
                    error(409, "control_required")
                }
            })?;
    }
    c.touch(&device.device_id);
    server.remote.audit(
        &device.device_id,
        Some(&project),
        Some(id),
        None,
        "terminal_input",
        "accepted",
    );
    Ok(())
}
async fn send(socket: &mut WebSocket, v: Value) -> bool {
    tokio::time::timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(v.to_string().into())),
    )
    .await
    .is_ok_and(|r| r.is_ok())
}
async fn close(socket: &mut WebSocket, code: u16) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: "remote terminal closed".into(),
        })))
        .await;
}
async fn ws_error(socket: &mut WebSocket, r: Response) {
    let bytes = to_bytes(r.into_body(), 65536).await.unwrap_or_default();
    if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
        send(socket, json!({"type":"error","error":v["error"]})).await;
    }
}
async fn pump(
    server: Machine,
    device: Device,
    app: Shared,
    project: String,
    id: String,
    epoch: String,
    run: String,
    c: Arc<Control>,
    mut socket: WebSocket,
    _slot: Slot,
) {
    let mut revoked = server.remote.generation.subscribe();
    let opened = *revoked.borrow_and_update();
    let mut controls = c.changed.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut filter = interaction::ViewerInput::default();
    if !server.remote.active(&device.device_id) {
        close(&mut socket, 4001).await;
        return;
    }
    let (export, mut output) = if let Some(term) = term(&app, &id) {
        let (bytes, _, rx) = term.subscribe();
        (bytes, Some(rx))
    } else {
        (
            app.snapshots
                .lock()
                .unwrap()
                .get(&id)
                .map(|s| s.frame().into())
                .unwrap_or_else(|| b"No saved screen. Type to resume.".to_vec().into()),
            None,
        )
    };
    if socket.send(Message::Binary(export.into())).await.is_err() {
        return;
    }
    let mut control_message = state(&app, &id, &project, &run, &c);
    control_message["type"] = json!("control");
    if !send(&mut socket, control_message).await {
        return;
    }
    loop {
        let deadline = filter.replies.deadline();
        tokio::select! {
            _=revoked.changed()=>{if !server.remote.active(&device.device_id)||*revoked.borrow()!=opened{close(&mut socket,4001).await;return;}},
            _=controls.changed()=>{let mut v=state(&app,&id,&project,&run,&c);v["type"]=json!("control");if !send(&mut socket,v).await{return;}},
            _=tick.tick()=>{
                c.expire();
                let active=server.tenants.lock().await.get(&project).is_some_and(|t|Arc::ptr_eq(&t.app,&app));
                let waking=app.wake_inputs.lock().unwrap().get(&id).is_some_and(|q|q.active());
                if !active || (!waking && state::run_id(&epoch,&app,&id).as_deref()!=Some(&run)) {close(&mut socket,1000).await;return;}
            },
            bytes=async{match &mut output{Some(rx)=>rx.recv().await,None=>std::future::pending().await}}=>{
                match bytes {Ok(crate::pty::TermEvent::Data(bytes))=>{if tokio::time::timeout(Duration::from_secs(5),socket.send(Message::Binary(bytes.into()))).await.is_err(){return;}},Ok(crate::pty::TermEvent::Exit)|Err(_)=>{close(&mut socket,1000).await;return;}}
            },
            _=tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)),if deadline.is_some()=>{
                let data=filter.replies.flush_pending();if !data.is_empty(){if let Err(r)=input_to(&server,&device,&app,&project,&id,&c,interaction::Input{data,force:true,..Default::default()}).await{ws_error(&mut socket,r).await;}}
            },
            message=socket.next()=>{
                match message {
                    Some(Ok(Message::Text(text)))=>match serde_json::from_str::<Frame>(&text){
                        Ok(Frame::Input{data})=>{
                            if data.len()>65536{ws_error(&mut socket,error(413,"input_too_large")).await;continue;}
                            let data=filter.replies.filter(data.as_bytes());if data.is_empty(){continue;}
                            if let Err(r)=input_to(&server,&device,&app,&project,&id,&c,interaction::Input{data,force:true,..Default::default()}).await{ws_error(&mut socket,r).await;}
                        },
                        Ok(Frame::Resize{cols,rows})=>{
                            if cols==0||rows==0{ws_error(&mut socket,error(400,"invalid_request")).await;continue;}
                            if !permitted(&server,&app,&device.device_id,&project,&id,&c){ws_error(&mut socket,error(409,"control_required")).await;continue;}
                            if let Some(term)=term(&app,&id){let _=term.resize(cols.clamp(20,300)as u16,rows.clamp(6,200)as u16);c.changed.send_modify(|n|*n=n.wrapping_add(1));server.remote.audit(&device.device_id,Some(&project),Some(&id),None,"terminal_resize","accepted");}
                        },Err(_)=>{ws_error(&mut socket,error(400,"invalid_request")).await;}
                    },
                    Some(Ok(Message::Ping(_)|Message::Pong(_)))=>{},Some(Ok(Message::Binary(_)))=>{ws_error(&mut socket,error(400,"invalid_request")).await;},_=>return,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{phone, server};
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message as ClientMessage, client::IntoClientRequest};
    #[test]
    fn control_handoff_and_idle_expiry_do_not_follow_passive_resize() {
        let c = Control::default();
        let device = Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: 0,
            last_seen_at: None,
            revoked_at: None,
            digest: String::new(),
        };
        assert!(c.value((27, 91))["controller"].is_null());
        c.acquire(&device).unwrap();
        let deadline = c.value((27, 91))["idle_deadline"].clone();
        assert_eq!(c.value((40, 120))["idle_deadline"], deadline);
        let other = Device {
            device_id: uuid(),
            ..device.clone()
        };
        assert_eq!(c.acquire(&other).err().unwrap().status(), 409);
        c.release(&other.device_id);
        assert!(c.owns(&device.device_id));
        c.inner.lock().unwrap().deadline = Some(0);
        assert!(!c.owns(&device.device_id));
        assert!(c.value((27, 91))["controller"].is_null());
    }
    #[tokio::test]
    async fn two_viewers_cannot_resize_until_type_and_mac_typing_takes_back_control() {
        let dir = super::super::super::super::test_support::TestDir::new();
        let s = server(&dir.0);
        let app = super::super::super::super::test_support::app();
        let term = super::super::super::super::test_support::test_terminal().await;
        let mut task = super::super::super::super::test_support::task();
        task.agent = Some(Agent::Shell);
        app.store.lock().unwrap().tasks.push(task);
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        s.tenants.lock().await.insert(
            "1111222233334444".into(),
            Tenant {
                app: app.clone(),
                router: Router::new(),
            },
        );
        let tokens = [secret(), secret()];
        let devices: Vec<_> = tokens
            .iter()
            .map(|token| Device {
                device_id: uuid(),
                name: "Phone".into(),
                scope: scope(),
                created_at: now_ms(),
                last_seen_at: None,
                revoked_at: None,
                digest: digest(token),
            })
            .collect();
        {
            let mut d = s.remote.data.lock().unwrap();
            d.config.enabled = true;
            d.devices = devices.clone();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().fallback(remote).with_state(s.clone());
        let http = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let make = |token: &str| {
            let mut r = format!("ws://{address}/p/1111222233334444/api/tasks/t1/term")
                .into_client_request()
                .unwrap();
            r.headers_mut()
                .insert("authorization", format!("Bearer {token}").parse().unwrap());
            r
        };
        let (mut owner, _) = tokio_tungstenite::connect_async(make(&tokens[0]))
            .await
            .unwrap();
        let (mut watcher, _) = tokio_tungstenite::connect_async(make(&tokens[1]))
            .await
            .unwrap();
        for ws in [&mut owner, &mut watcher] {
            assert!(matches!(
                ws.next().await.unwrap().unwrap(),
                ClientMessage::Binary(_)
            ));
            assert!(
                ws.next()
                    .await
                    .unwrap()
                    .unwrap()
                    .to_text()
                    .unwrap()
                    .contains("control")
            );
        }
        let route = "/p/1111222233334444/api/remote/v1/terminals/t1/control";
        assert_eq!(
            phone(
                &s,
                "POST",
                route,
                Some(json!({"mode":"type"})),
                Some(&tokens[0])
            )
            .await
            .0,
            200
        );
        assert_eq!(
            phone(
                &s,
                "POST",
                route,
                Some(json!({"mode":"type"})),
                Some(&tokens[1])
            )
            .await
            .0,
            409
        );
        watcher
            .send(ClientMessage::Text(
                json!({"type":"resize","cols":150,"rows":50})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            loop {
                let m = watcher.next().await.unwrap().unwrap();
                if let Ok(text) = m.to_text() {
                    let v: Value = serde_json::from_str(text).unwrap();
                    if v["type"] == "error" {
                        assert_eq!(v["error"]["code"], "control_required");
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(term.size(), (27, 91));
        assert!(!can_mac_resize(&app, &term));
        owner
            .send(ClientMessage::Text(
                json!({"type":"resize","cols":10,"rows":1})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        crate::test_wait::timeout(async {
            while term.size() != (6, 20) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        mac_input(&app, "t1");
        assert!(can_mac_resize(&app, &term));
        assert_eq!(
            phone(
                &s,
                "POST",
                "/p/1111222233334444/api/terminals/t1/input",
                Some(json!({"keys":["enter"]})),
                Some(&tokens[0])
            )
            .await
            .0,
            409
        );
        assert_eq!(
            phone(
                &s,
                "POST",
                route,
                Some(json!({"mode":"type"})),
                Some(&tokens[0])
            )
            .await
            .0,
            200
        );
        assert_eq!(
            phone(
                &s,
                "POST",
                "/p/1111222233334444/api/terminals/t1/input",
                Some(json!({"keys":["enter","bogus"]})),
                Some(&tokens[0])
            )
            .await
            .0,
            400
        );
        let id = devices[0].device_id.clone();
        let r =
            super::super::tests::local(&s, "DELETE", &format!("/api/remote/devices/{id}"), None)
                .await;
        assert_eq!(r.0, 200);
        crate::test_wait::timeout(async {
            loop {
                if let ClientMessage::Close(Some(c)) = owner.next().await.unwrap().unwrap() {
                    assert_eq!(u16::from(c.code), 4001);
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(summary(&app, "t1", term.size())["controller"].is_null());
        let _ = watcher.close(None).await;
        term.kill_and_wait().await;
        http.abort();
    }
}

#[cfg(test)]
mod queued_tests {
    use super::*;
    #[tokio::test]
    async fn revocation_cancels_a_delayed_enter_after_text_was_already_written() {
        let dir = super::super::super::super::test_support::TestDir::new();
        let s = super::super::tests::server(&dir.0);
        let app = super::super::super::super::test_support::app();
        let log = dir.0.join("input-bytes");
        let term = Terminal::spawn_hosted_shell(
            crate::pty::Spawn {
                program: "/bin/sh",
                args: &[
                    "-c".into(),
                    "stty raw -echo; printf ready; cat > \"$REMOTE_INPUT_LOG\"".into(),
                ],
                cwd: Path::new("/"),
                env: &[
                    ("PATH".into(), "/usr/bin:/bin".into()),
                    ("REMOTE_INPUT_LOG".into(), log.display().to_string()),
                ],
                cols: 91,
                rows: 27,
            },
            |_| {},
        )
        .unwrap();
        crate::test_wait::timeout(async {
            while !term.has_live_screen() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let mut task = super::super::super::super::test_support::task();
        task.agent = Some(Agent::Shell);
        app.store.lock().unwrap().tasks.push(task);
        app.terms.lock().unwrap().insert("t1".into(), term.clone());
        s.tenants.lock().await.insert(
            "project".into(),
            Tenant {
                app: app.clone(),
                router: Router::new(),
            },
        );
        let device = Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: 0,
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&secret()),
        };
        {
            let mut d = s.remote.data.lock().unwrap();
            d.config.enabled = true;
            d.devices.push(device.clone());
        }
        s.remote
            .selected
            .lock()
            .unwrap()
            .insert(device.device_id.clone(), ("project".into(), "t1".into()));
        let c = control(&app, "t1");
        c.acquire(&device).unwrap();
        let writer = {
            let s = s.clone();
            let app = app.clone();
            let device = device.clone();
            let c = c.clone();
            tokio::spawn(async move {
                input_to(
                    &s,
                    &device,
                    &app,
                    "project",
                    "t1",
                    &c,
                    interaction::Input {
                        data: b"x".to_vec(),
                        enter: true,
                        typed: true,
                        ..Default::default()
                    },
                )
                .await
            })
        };
        crate::test_wait::timeout(async {
            while std::fs::metadata(&log).map_or(true, |m| m.len() == 0) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        s.remote.data.lock().unwrap().devices[0].revoked_at = Some(now_ms());
        assert!(writer.await.unwrap().is_err());
        assert_eq!(std::fs::read(&log).unwrap(), b"x");
        term.kill_and_wait().await;
    }
}
