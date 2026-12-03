use super::*;
use axum::body::{Body, to_bytes};
use axum::http::{Method, header};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use tokio::sync::watch;
pub(in crate::daemon) mod actions;
mod details;
pub(in crate::daemon) mod state;
pub(in crate::daemon) mod terminal;
mod transport;
mod work;

const PREFIX: &str = "/api/remote/v1";
const ACTIONS: &[&str] = &[
    "answer_need",
    "tell",
    "plan_approve",
    "plan_send_back",
    "review_verdict",
    "merge",
    "merge_when_ready",
    "cancel",
    "retry",
];
fn scope() -> Value {
    json!({"projects":"all_open","actions":["needs","approvals","merge","terminal"]})
}
fn uuid() -> String {
    crate::sessions::uuid().expect("system randomness")
}
fn secret() -> String {
    let mut bytes = [0; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("system randomness");
    URL_SAFE_NO_PAD.encode(bytes)
}
fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}
fn error(status: u16, code: &str) -> Response {
    let mut r = (
        StatusCode::from_u16(status).unwrap(),
        Json(json!({"error":{"code":code,"message":code.replace('_'," ")}})),
    )
        .into_response();
    if status == 429 {
        r.headers_mut()
            .insert(header::RETRY_AFTER, "60".parse().unwrap());
    }
    r
}
fn response(value: Value) -> Response {
    Json(value).into_response()
}
fn private_save(path: &Path, v: &impl Serialize) -> Result<()> {
    tcp::private_write(path, &serde_json::to_vec(v)?)
}
fn machine_name() -> String {
    std::env::var("HOSTNAME").unwrap_or_else(|_| "Treadle Mac".into())
}

#[derive(Clone, Serialize, Deserialize)]
struct Config {
    enabled: bool,
    port: u16,
    advertised_address: Option<std::net::Ipv4Addr>,
    machine_id: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Device {
    device_id: String,
    name: String,
    scope: Value,
    created_at: u64,
    last_seen_at: Option<u64>,
    revoked_at: Option<u64>,
    digest: String,
}
impl Device {
    fn public(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap();
        v.as_object_mut().unwrap().remove("digest");
        v
    }
}
struct Pairing {
    id: String,
    secret: String,
    expires: u64,
    state: &'static str,
    name: Option<String>,
    device_id: Option<String>,
    attempts: u8,
}
impl Pairing {
    fn status(&self) -> Value {
        json!({"pairing_id":self.id,"state":self.state,"expires_at":self.expires,
            "device_name":self.name,"device_id":self.device_id})
    }
    fn failure(&self) -> Option<Response> {
        if self.state == "rejected" {
            Some(error(410, "pairing_rejected"))
        } else if self.state == "qr" && now_ms() >= self.expires {
            Some(error(410, "pairing_expired"))
        } else {
            None
        }
    }
}
struct Probe {
    id: String,
    bearer: String,
    expires: u64,
    used: bool,
}
struct Data {
    config: Config,
    devices: Vec<Device>,
    pairing: Option<Pairing>,
    probe: Option<Probe>,
    listener: &'static str,
    address: Option<std::net::Ipv4Addr>,
    tls: Option<transport::Identity>,
    verified: Option<u64>,
    error: Option<String>,
    bootstrap: VecDeque<u64>,
    requests: HashMap<String, VecDeque<u64>>,
}
impl Data {
    fn origin(&self) -> Option<String> {
        self.address
            .map(|address| format!("https://{address}:{}", self.config.port))
    }
    fn availability(&self) -> &'static str {
        if !self.config.enabled {
            "off"
        } else if self.address.is_none() {
            "tailscale_not_connected"
        } else if self.listener == "failed" {
            "listener_failed"
        } else if self.verified.is_some() {
            "available"
        } else {
            "listening_not_verified"
        }
    }
    fn settings(&self) -> Value {
        json!({"enabled":self.config.enabled,"port":self.config.port,"origin":self.origin(),
            "tailscale_address":self.address,"tls_spki_sha256":self.tls.as_ref().map(|tls| &tls.pin),
            "machine_id":self.config.machine_id,"listener":self.listener,
            "availability":self.availability(),
            "verified_at":self.verified,"error":self.error})
    }
    fn invalidate(&mut self) {
        self.verified = None;
        self.probe = None;
        if let Some(p) = &mut self.pairing {
            p.state = "rejected";
            p.secret.clear();
        }
    }
}
pub(super) struct Gateway {
    shutting: std::sync::atomic::AtomicBool,
    cache: Mutex<HashMap<(String, String), actions::Entry>>,
    selected: Mutex<HashMap<String, (String, String)>>,
    feed: tokio::sync::Mutex<state::Feed>,
    events: Mutex<HashSet<String>>,
    sampling: std::sync::atomic::AtomicBool,
    changed: watch::Sender<u64>,
    dir: PathBuf,
    data: Mutex<Data>,
    changing: tokio::sync::Mutex<()>,
    listener: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    monitor: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    #[cfg(test)]
    status: Mutex<Option<Value>>,
    generation: watch::Sender<u64>,
}
impl Gateway {
    pub(super) fn load(home: &Path) -> Result<Self> {
        let dir = home.join("remote");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let config = match std::fs::read(dir.join("config.json")) {
            Ok(v) => serde_json::from_slice(&v)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config {
                enabled: false,
                port: 57420,
                advertised_address: None,
                machine_id: uuid(),
            },
            Err(e) => return Err(e.into()),
        };
        private_save(&dir.join("config.json"), &config)?;
        let devices = match std::fs::read(dir.join("devices.json")) {
            Ok(v) => serde_json::from_slice(&v)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let tls = transport::Identity::read(&dir).ok();
        Ok(Self {
            shutting: Default::default(),
            cache: Default::default(),
            selected: Default::default(),
            feed: Default::default(),
            events: Default::default(),
            sampling: Default::default(),
            changed: watch::channel(0).0,
            dir,
            data: Mutex::new(Data {
                config,
                devices,
                pairing: None,
                probe: None,
                listener: "off",
                address: None,
                tls,
                verified: None,
                error: None,
                bootstrap: Default::default(),
                requests: Default::default(),
            }),
            changing: Default::default(),
            listener: Default::default(),
            monitor: Default::default(),
            #[cfg(test)]
            status: Default::default(),
            generation: watch::channel(0).0,
        })
    }
    fn disconnect(&self) {
        self.generation.send_modify(|n| *n = n.wrapping_add(1));
    }
    pub(super) async fn stop(&self) {
        if let Some(task) = self.monitor.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        self.stop_listener().await;
    }
    async fn stop_listener(&self) {
        self.shutting
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.disconnect();
        if let Some(task) = self.listener.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
    }
    fn active(&self, id: &str) -> bool {
        let d = self.data.lock().unwrap();
        !self.shutting.load(std::sync::atomic::Ordering::SeqCst)
            && d.config.enabled
            && d.devices
                .iter()
                .any(|v| v.device_id == id && v.revoked_at.is_none())
    }
    fn authenticate(&self, request: &Request) -> std::result::Result<Device, Response> {
        let Some(token) = bearer(request) else {
            return Err(error(401, "unauthorized"));
        };
        let hash = digest(token);
        let mut d = self.data.lock().unwrap();
        let Some(device) = d
            .devices
            .iter_mut()
            .find(|v| equal(&hash, &v.digest) && v.revoked_at.is_none())
        else {
            return Err(error(401, "unauthorized"));
        };
        device.last_seen_at = Some(now_ms());
        let device = device.clone();
        if !cap(d.requests.entry(device.device_id.clone()).or_default(), 120) {
            return Err(error(429, "rate_limited"));
        }
        Ok(device)
    }
    fn audit(
        &self,
        device: &str,
        project: Option<&str>,
        task: Option<&str>,
        request: Option<&str>,
        action: &str,
        result: &str,
    ) {
        let row = json!({"at":now_ms(),"device_id":device,"project_id":project,"task_id":task,"request_id":request,"action":action,"result":result});
        let write = (|| -> Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(self.dir.join("actions.jsonl"))?;
            writeln!(file, "{row}")?;
            Ok(())
        })();
        if write.is_err() {
            eprintln!("treadle: remote action log write failed");
        }
    }
}
fn cap(q: &mut VecDeque<u64>, limit: usize) -> bool {
    let now = now_ms();
    while q.front().is_some_and(|t| now.saturating_sub(*t) >= 60_000) {
        q.pop_front();
    }
    if q.len() >= limit {
        false
    } else {
        q.push_back(now);
        true
    }
}
fn bearer(request: &Request) -> Option<&str> {
    let mut values = request.headers().get_all(header::AUTHORIZATION).iter();
    let token = values.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
    (values.next().is_none()
        && token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(token)
}
fn transport(request: &Request) -> Option<Response> {
    if request.headers().contains_key(header::ORIGIN) {
        return Some(error(403, "origin_not_allowed"));
    }
    if request
        .headers()
        .contains_key(header::SEC_WEBSOCKET_PROTOCOL)
        || request.uri().query().is_some_and(|q| {
            reqwest::Url::parse(&format!("http://localhost/?{q}"))
                .is_ok_and(|u| u.query_pairs().any(|(k, _)| k == "token"))
        })
    {
        return Some(error(400, "invalid_auth_transport"));
    }
    None
}
fn query(request: &Request) -> std::result::Result<HashMap<String, String>, Response> {
    let mut q = HashMap::new();
    if let Some(s) = request.uri().query() {
        for (k, v) in reqwest::Url::parse(&format!("http://localhost/?{s}"))
            .map_err(|_| error(400, "invalid_request"))?
            .query_pairs()
        {
            if q.insert(k.into_owned(), v.into_owned()).is_some() {
                return Err(error(400, "invalid_request"));
            }
        }
    }
    Ok(q)
}
async fn body<T: serde::de::DeserializeOwned>(
    request: Request,
) -> std::result::Result<T, Response> {
    let bytes = to_bytes(request.into_body(), 65536)
        .await
        .map_err(|_| error(413, "body_too_large"))?;
    serde_json::from_slice(&bytes).map_err(|_| error(400, "invalid_request"))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsPatch {
    enabled: Option<bool>,
    port: Option<u16>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    version: u8,
    machine_id: String,
    secret: String,
    device_name: String,
}
pub(super) fn local_router(server: Machine, fallback: Router) -> Router {
    Router::new()
        .route("/api/remote/{*path}", axum::routing::any(admin))
        .with_state(server)
        .fallback_service(fallback)
}
pub(super) async fn start(server: &Machine) {
    let _guard = server.remote.changing.lock().await;
    if let Err(e) = transport::refresh(server).await {
        server.remote.data.lock().unwrap().error = Some(e.to_string());
    }
    transport::watch(server).await;
}
async fn admin(State(server): State<Machine>, request: Request) -> Response {
    let pairing = request.uri().path().starts_with("/api/remote/pairings");
    let result = match admin_inner(server, request).await {
        Ok(v) => v,
        Err(v) => v,
    };
    if pairing { no_store(result) } else { result }
}
async fn admin_inner(server: Machine, request: Request) -> std::result::Result<Response, Response> {
    if request.headers().contains_key("x-treadle-project") {
        return Err(error(400, "invalid_request"));
    }
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let q = query(&request)?;
    let gateway = &server.remote;
    if path == "/api/remote/settings" {
        if !q.is_empty() {
            return Err(error(400, "invalid_request"));
        }
        if method == Method::GET {
            return Ok(response(gateway.data.lock().unwrap().settings()));
        }
        if method == Method::PATCH {
            let patch: SettingsPatch = body(request).await?;
            let _guard = gateway.changing.lock().await;
            let mut cfg = gateway.data.lock().unwrap().config.clone();
            if let Some(v) = patch.enabled {
                cfg.enabled = v;
            }
            if let Some(v) = patch.port {
                cfg.port = v;
            }
            if cfg.port == 0 {
                return Err(error(400, "invalid_request"));
            }
            let prepare_key = cfg.enabled;
            transport::configure(&server, cfg, prepare_key)
                .await
                .map_err(|_| error(500, "internal_error"))?;
            transport::refresh(&server)
                .await
                .map_err(|_| error(500, "internal_error"))?;
            transport::watch(&server).await;
            let d = gateway.data.lock().unwrap();
            return if d.listener == "failed" {
                Err(error(503, "listener_failed"))
            } else {
                Ok(response(d.settings()))
            };
        }
    }
    if path == "/api/remote/audit" && method == Method::GET {
        if q.keys().any(|k| k != "offset" && k != "limit") {
            return Err(error(400, "invalid_request"));
        }
        let offset = q
            .get("offset")
            .map(|s| s.parse::<u64>())
            .transpose()
            .map_err(|_| error(400, "invalid_request"))?
            .unwrap_or(0);
        let limit = q
            .get("limit")
            .map(|s| s.parse::<usize>())
            .transpose()
            .map_err(|_| error(400, "invalid_request"))?
            .unwrap_or(100);
        if !(1..=100).contains(&limit) {
            return Err(error(400, "invalid_request"));
        }
        use std::io::{BufRead, Seek};
        let mut file = match std::fs::File::open(gateway.dir.join("actions.jsonl")) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(response(json!({"records":[],"next_offset":0,"eof":true})));
            }
            Err(_) => return Err(error(500, "internal_error")),
        };
        file.seek(std::io::SeekFrom::Start(offset))
            .map_err(|_| error(400, "invalid_request"))?;
        let mut reader = std::io::BufReader::new(file.take(65536));
        let mut rows = Vec::new();
        let mut next = offset;
        for _ in 0..limit {
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .map_err(|_| error(500, "internal_error"))?;
            if n == 0 || !line.ends_with('\n') {
                break;
            }
            next += n as u64;
            rows.push(
                serde_json::from_str::<Value>(&line).map_err(|_| error(500, "internal_error"))?,
            );
        }
        let len = std::fs::metadata(gateway.dir.join("actions.jsonl"))
            .map(|m| m.len())
            .unwrap_or(0);
        return Ok(response(
            json!({"records":rows,"next_offset":next,"eof":next>=len}),
        ));
    }
    if !q.is_empty() {
        return Err(error(400, "invalid_request"));
    }
    if path == "/api/remote/devices" && method == Method::GET {
        return Ok(response(
            json!({"devices":gateway.data.lock().unwrap().devices.iter().map(Device::public).collect::<Vec<_>>()}),
        ));
    }
    if let Some(id) = path.strip_prefix("/api/remote/devices/") {
        if method == Method::DELETE {
            {
                let mut d = gateway.data.lock().unwrap();
                let mut devices = d.devices.clone();
                let device = devices
                    .iter_mut()
                    .find(|v| v.device_id == id)
                    .ok_or_else(|| error(404, "not_found"))?;
                device.revoked_at.get_or_insert(now_ms());
                private_save(&gateway.dir.join("devices.json"), &devices)
                    .map_err(|_| error(500, "internal_error"))?;
                d.devices = devices;
                drop(d);
            }
            terminal::release_device(&server, id);
            gateway.generation.send_modify(|_| {});
            tokio::time::timeout(Duration::from_secs(6), async {
                loop {
                    let event_open = gateway.events.lock().unwrap().contains(id);
                    let terminal_open = gateway.selected.lock().unwrap().contains_key(id);
                    if !event_open && !terminal_open {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .map_err(|_| error(500, "internal_error"))?;
            return Ok(response(json!({})));
        }
    }
    if path == "/api/remote/probes" && method == Method::POST {
        let _: Empty = body(request).await?;
        let _guard = gateway.changing.lock().await;
        transport::refresh(&server)
            .await
            .map_err(|_| error(500, "internal_error"))?;
        let mut d = gateway.data.lock().unwrap();
        if !matches!(d.availability(), "listening_not_verified" | "available") || d.tls.is_none() {
            return Err(error(409, "remote_not_ready"));
        }
        let p = Probe {
            id: uuid(),
            bearer: secret(),
            expires: now_ms() + 10000,
            used: false,
        };
        let result = json!({"probe_id":p.id,"bearer":p.bearer,"expires_at":p.expires});
        d.probe = Some(p);
        return Ok(response(result));
    }
    if let Some(id) = path
        .strip_prefix("/api/remote/probes/")
        .and_then(|s| s.strip_suffix("/complete"))
    {
        if method == Method::POST {
            let _: Empty = body(request).await?;
            return complete_probe(&server, id).await;
        }
    }
    if path == "/api/remote/pairings" && method == Method::POST {
        let _: Empty = body(request).await?;
        let _guard = gateway.changing.lock().await;
        transport::refresh(&server)
            .await
            .map_err(|_| error(500, "internal_error"))?;
        let mut d = gateway.data.lock().unwrap();
        if d.availability() != "available"
            || d.tls.is_none()
            || !d
                .verified
                .is_some_and(|at| now_ms().saturating_sub(at) < 300000)
        {
            return Err(error(409, "remote_not_ready"));
        }
        if d.pairing
            .as_ref()
            .is_some_and(|p| p.state == "qr" && p.failure().is_none())
        {
            return Err(error(409, "pairing_busy"));
        }
        let p = Pairing {
            id: uuid(),
            secret: secret(),
            expires: now_ms() + 120000,
            state: "qr",
            name: None,
            device_id: None,
            attempts: 0,
        };
        let out = json!({"pairing_id":p.id,"qr":{"version":1,"origin":d.origin(),"machine_id":d.config.machine_id,"secret":p.secret,"expires_at":p.expires,"tls_spki_sha256":d.tls.as_ref().map(|tls| &tls.pin)}});
        d.pairing = Some(p);
        return Ok(no_store(response(out)));
    }
    if let Some(id) = path.strip_prefix("/api/remote/pairings/") {
        let mut d = gateway.data.lock().unwrap();
        let p = d
            .pairing
            .as_mut()
            .filter(|p| p.id == id)
            .ok_or_else(|| error(401, "invalid_pairing"))?;
        if method == Method::DELETE {
            p.state = "rejected";
            p.secret.clear();
            return Ok(response(json!({})));
        }
        if let Some(err) = p.failure() {
            return Err(err);
        }
        if method == Method::GET {
            return Ok(no_store(response(p.status())));
        }
    }
    Err(error(404, "route_not_allowed"))
}
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}
async fn complete_probe(server: &Machine, id: &str) -> std::result::Result<Response, Response> {
    let _guard = server.remote.changing.lock().await;
    let (origin, pin, machine_id, bearer) = {
        let d = server.remote.data.lock().unwrap();
        let p = d
            .probe
            .as_ref()
            .filter(|p| p.id == id && p.expires > now_ms() && !p.used)
            .ok_or_else(|| error(401, "invalid_probe"))?;
        (
            d.origin().ok_or_else(|| error(409, "remote_not_ready"))?,
            d.tls
                .as_ref()
                .ok_or_else(|| error(409, "remote_not_ready"))?
                .pin
                .clone(),
            d.config.machine_id.clone(),
            p.bearer.clone(),
        )
    };
    let fresh = transport::refresh(server).await.is_ok() && {
        let d = server.remote.data.lock().unwrap();
        d.listener == "listening"
            && d.origin().as_deref() == Some(&origin)
            && d.tls.as_ref().is_some_and(|tls| tls.pin == pin)
    };
    let verified = fresh
        && transport::https_probe(&origin, &pin, &bearer).await
            == Some(json!({"version":1,"machine_id":machine_id,"probe_id":id}));
    let mut d = server.remote.data.lock().unwrap();
    let verified = verified
        && d.probe
            .as_ref()
            .is_some_and(|p| p.id == id && p.expires > now_ms());
    d.probe = None;
    if !verified {
        d.verified = None;
        d.error = Some("TLS self-check failed.".into());
        return Err(error(502, "probe_failed"));
    }
    d.verified = Some(now_ms());
    d.error = None;
    Ok(response(d.settings()))
}
async fn remote(State(server): State<Machine>, request: Request) -> Response {
    let result = remote_inner(server, request).await;
    match result {
        Ok(v) => v,
        Err(v) => v,
    }
}
async fn remote_inner(
    server: Machine,
    mut request: Request,
) -> std::result::Result<Response, Response> {
    if let Some(err) = transport(&request) {
        return Err(err);
    }
    if server
        .remote
        .shutting
        .load(std::sync::atomic::Ordering::SeqCst)
        || !server.remote.data.lock().unwrap().config.enabled
    {
        return Err(error(401, "unauthorized"));
    }
    let project = details::normalize(&mut request)?;
    let path = request.uri().path().to_owned();
    let method = request.method().clone();
    if path == format!("{PREFIX}/probe") || path.starts_with(&format!("{PREFIX}/pair")) {
        if request.headers().contains_key("x-treadle-project") || request.uri().query().is_some() {
            return Err(error(400, "invalid_request"));
        }
        return bootstrap(&server, request, &path, &method)
            .await
            .map(no_store)
            .map_err(no_store);
    }
    let device = server.remote.authenticate(&request)?;
    if method == Method::GET
        && (path == format!("{PREFIX}/snapshot") || path == format!("{PREFIX}/events"))
    {
        return state::handle(server, device, request).await;
    }
    if path == format!("{PREFIX}/session") && method == Method::GET {
        if request.headers().contains_key("x-treadle-project") || request.uri().query().is_some() {
            return Err(error(400, "invalid_request"));
        }
        let d = server.remote.data.lock().unwrap();
        return Ok(response(
            json!({"version":1,"machine_id":d.config.machine_id,"machine_name":machine_name(),"origin":d.origin(),"build_id":crate::build_id::BUILD_ID,"device":device.public(),"capabilities":{"actions":ACTIONS,"terminal":true,"logs":true,"notifications":{"direct_foreground":true,"relay":false}},"limits":{"http_per_minute":120,"event_connections":1,"terminal_connections":1,"input_bytes":65536,"snapshot_bytes":8388608,"log_bytes":65536}}),
        ));
    }
    if path == format!("{PREFIX}/actions") || path.starts_with(&format!("{PREFIX}/actions/")) {
        return actions::handle(server, device, request, project).await;
    }
    details::handle(server, device, request, project).await
}
async fn bootstrap(
    server: &Machine,
    request: Request,
    path: &str,
    method: &Method,
) -> std::result::Result<Response, Response> {
    {
        let mut d = server.remote.data.lock().unwrap();
        if !cap(&mut d.bootstrap, 30) {
            return Err(error(429, "rate_limited"));
        }
    }
    if path == format!("{PREFIX}/probe") && method == Method::GET {
        let token = bearer(&request).ok_or_else(|| error(401, "invalid_probe"))?;
        let mut d = server.remote.data.lock().unwrap();
        let machine = d.config.machine_id.clone();
        let p = d
            .probe
            .as_mut()
            .filter(|p| p.expires > now_ms() && !p.used && equal(token, &p.bearer))
            .ok_or_else(|| error(401, "invalid_probe"))?;
        p.used = true;
        return Ok(response(
            json!({"version":1,"machine_id":machine,"probe_id":p.id}),
        ));
    }
    if path == format!("{PREFIX}/pair") && method == Method::POST {
        let pair: Pair = body(request).await?;
        if pair.version != 1 {
            return Err(error(400, "unsupported_version"));
        }
        let name = pair.device_name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(error(400, "invalid_request"));
        }
        let mut d = server.remote.data.lock().unwrap();
        let machine = d.config.machine_id.clone();
        if pair.machine_id != machine {
            return Err(error(401, "invalid_pairing"));
        }
        let p = d
            .pairing
            .as_mut()
            .ok_or_else(|| error(401, "invalid_pairing"))?;
        p.attempts = p.attempts.saturating_add(1);
        if p.attempts > 10 {
            return Err(error(429, "rate_limited"));
        }
        if p.state != "qr" || !equal(&pair.secret, &p.secret) {
            return Err(error(401, "invalid_pairing"));
        }
        if let Some(err) = p.failure() {
            return Err(err);
        }
        let raw = secret();
        let device = Device {
            device_id: uuid(),
            name: name.into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&raw),
        };
        let mut devices = d.devices.clone();
        devices.push(device.clone());
        private_save(&server.remote.dir.join("devices.json"), &devices)
            .map_err(|_| error(500, "internal_error"))?;
        d.devices = devices;
        let p = d.pairing.as_mut().unwrap();
        p.secret.clear();
        p.name = Some(device.name.clone());
        p.device_id = Some(device.device_id.clone());
        p.state = "paired";
        server
            .remote
            .audit(&device.device_id, None, None, None, "pair", "accepted");
        return Ok(no_store(response(
            json!({"version":1,"machine_id":machine,"machine_name":machine_name(),"device_id":device.device_id,"token":raw,"created_at":device.created_at,"scope":scope()}),
        )));
    }
    Err(error(404, "route_not_allowed"))
}

#[cfg(test)]
mod tests;
