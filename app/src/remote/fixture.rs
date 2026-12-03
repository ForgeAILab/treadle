//! A disposable local management socket backed by the Remote v1 fixtures.

use super::*;
use std::{
    io::{Read, Write},
    os::unix::net::UnixListener,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

pub struct Fixture {
    pub endpoint: Endpoint,
    #[cfg(test)]
    pub requests: Arc<Mutex<Vec<(String, String, Value)>>>,
    #[cfg(test)]
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    path: PathBuf,
}

pub struct State {
    pub settings: Value,
    pub pairing: Option<Value>,
    pub probe_failed: bool,
    pub revoke_failed: bool,
}

fn body(source: &str, name: &str) -> Value {
    let data: Value = serde_json::from_str(source).unwrap();
    data["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap()["response"]["body"]
        .clone()
}

const ADMIN: &str = include_str!("../../../docs/mobile/pairing/admin.json");
const PAIRING: &str = include_str!("../../../docs/mobile/pairing/exchanges.json");

impl Fixture {
    pub fn start(mode: &str) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(format!(
            "/private/tmp/t264-remote-{}-{}.sock",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let endpoint = Endpoint::unix(&path);
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let disconnected = mode == "disconnected"
            || std::env::var("TREADLE_FIXTURE_REMOTE_DISCONNECTED").as_deref() == Ok("1");
        let mut settings = body(
            ADMIN,
            if disconnected {
                "tailscale_not_connected"
            } else if mode == "off" {
                "off_by_default"
            } else if matches!(mode, "unverified" | "probe_failed") {
                "enable_listener"
            } else {
                "complete_probe"
            },
        );
        if settings["availability"] == "available" {
            settings["verified_at"] = json!(if mode == "stale" { now - 300_000 } else { now });
        }
        let mut devices = body(PAIRING, "list_devices_local");
        let paired = mode == "paired"
            || std::env::var("TREADLE_FIXTURE_REMOTE_PAIRED").as_deref() == Ok("1");
        if mode != "devices" && !paired {
            devices["devices"] = json!([]);
        }
        let mut qr = body(PAIRING, "create_qr");
        qr["qr"]["expires_at"] = json!(now + 120_000);
        let mut pairing = if paired {
            Some(body(PAIRING, "local_paired_status"))
        } else if mode == "pairing" {
            Some(body(PAIRING, "local_qr_status"))
        } else {
            None
        };
        if let Some(status) = &mut pairing {
            status["expires_at"] = json!(now + 120_000);
        }
        let error_mode = mode == "error";
        let mut seeded = pairing.is_some();
        let state = Arc::new(Mutex::new(State {
            settings,
            pairing,
            probe_failed: mode == "probe_failed"
                || std::env::var("TREADLE_FIXTURE_REMOTE_PROBE_FAILED").as_deref() == Ok("1"),
            revoke_failed: false,
        }));
        let serving = state.clone();
        let mut next_pairing = 0;
        let delayed = mode == "delayed";
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        let thread = std::thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let parsed = loop {
                    let Ok(n) = socket.read(&mut buffer) else {
                        break None;
                    };
                    if n == 0 {
                        break None;
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                    if bytes.len() > 65536 {
                        break None;
                    }
                    let text = String::from_utf8_lossy(&bytes);
                    if let Some((headers, content)) = text.split_once("\r\n\r\n") {
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|n| n.parse().ok())
                            })
                            .unwrap_or(0);
                        if content.len() >= length {
                            let mut first = headers.split_whitespace();
                            let method = first.next().unwrap_or_default().to_owned();
                            let path = first.next().unwrap_or_default().to_owned();
                            let body = serde_json::from_str(content).unwrap_or(json!({}));
                            break Some((method, path, body));
                        }
                    }
                };
                let Some((method, path, input)) = parsed else {
                    continue;
                };
                received
                    .lock()
                    .unwrap()
                    .push((method.clone(), path.clone(), input.clone()));
                let mut code = 200;
                let mut state = serving.lock().unwrap();
                let State {
                    settings,
                    pairing,
                    probe_failed,
                    revoke_failed,
                } = &mut *state;
                let response = if error_mode {
                    code = 503;
                    json!({"error":{"code":"listener_failed","message":"Fixture request failed."}})
                } else {
                    match (method.as_str(), path.as_str()) {
                    ("GET", "/api/remote/settings") => settings.clone(),
                    ("PATCH", "/api/remote/settings") => {
                        if input.as_object().is_none_or(|fields| fields.keys().any(|key| !matches!(key.as_str(), "enabled" | "port"))) {
                            code = 400;
                            json!({"error":{"code":"invalid_request","message":"Unknown remote setting."}})
                        } else {
                        for key in ["enabled", "port"] { if let Some(value) = input.get(key) { settings[key] = value.clone(); } }
                        let enabled = settings["enabled"] == true;
                        let port = settings["port"].clone();
                        *settings = body(ADMIN, if !enabled { "disable_listener" } else if disconnected { "tailscale_not_connected" } else { "enable_listener" });
                        settings["port"] = port; *pairing = None; settings.clone()
                        }
                    },
                    ("POST", "/api/remote/probes") => body(ADMIN, "create_probe"),
                    ("POST", path) if path.ends_with("/complete") => {
                        if *probe_failed {
                            code = 502;
                            settings["availability"] = json!("listening_not_verified");
                            settings["verified_at"] = Value::Null;
                            settings["error"] = json!("TLS self-check failed.");
                            json!({"error":{"code":"probe_failed","message":"TLS self-check failed."}})
                        } else {
                        settings["availability"] = json!("available");
                        settings["error"] = Value::Null;
                        settings["verified_at"] = json!(chrono::Utc::now().timestamp_millis()); settings.clone()
                        }
                    },
                    ("POST", "/api/remote/pairings") => {
                        if std::mem::take(&mut seeded) { qr.clone() } else {
                        if pairing.as_ref().is_some_and(|p| p["state"] == "qr" && p["expires_at"].as_u64().unwrap() > chrono::Utc::now().timestamp_millis() as u64) {
                            code = 409;
                            json!({"error":{"code":"pairing_busy","message":"A pairing is already active."}})
                        } else {
                        next_pairing += 1;
                        let id = format!("fixture-pairing-{next_pairing}");
                        qr["pairing_id"] = json!(id);
                        let expires = chrono::Utc::now().timestamp_millis() as u64 + 120_000;
                        qr["qr"]["expires_at"] = json!(expires);
                        let mut status = body(PAIRING, "local_qr_status"); status["expires_at"] = json!(expires); status["pairing_id"] = json!(id);
                        *pairing = Some(status); qr.clone()
                        }
                        }
                    },
                    ("GET", path) if path.starts_with("/api/remote/pairings/") => pairing.as_ref().filter(|p| path.ends_with(p["pairing_id"].as_str().unwrap())).map(|p| {
                        if p["state"] == "qr" && p["expires_at"].as_u64().unwrap() <= chrono::Utc::now().timestamp_millis() as u64 {
                            code = 410; json!({"error":{"code":"pairing_expired","message":"Pairing expired."}})
                        } else { p.clone() }
                    }).unwrap_or_else(|| { code = 401; json!({"error":{"code":"invalid_pairing","message":"Unknown pairing."}}) }),
                    ("DELETE", path) if path.starts_with("/api/remote/pairings/") => {
                        if pairing.as_ref().is_some_and(|p| path.ends_with(p["pairing_id"].as_str().unwrap())) { *pairing = None; }
                        json!({})
                    },
                    ("GET", "/api/remote/devices") => devices.clone(),
                    ("DELETE", path) if path.starts_with("/api/remote/devices/") => {
                        if *revoke_failed {
                            code = 503;
                            json!({"error":{"code":"internal_error","message":"Couldn't remove this iPhone."}})
                        } else {
                        for device in devices["devices"].as_array_mut().unwrap() { if path.ends_with(device["device_id"].as_str().unwrap()) { device["revoked_at"] = json!(chrono::Utc::now().timestamp_millis()); } }
                        json!({})
                        }
                    },
                    ("GET", path) if path.starts_with("/api/remote/audit?") => {
                        if mode_has_actions(&devices) && path.contains("offset=0&") { body(include_str!("../../../docs/mobile/logs/audit.json"), "local_action_log_read") }
                        else { json!({"records":[],"next_offset":620,"eof":true}) }
                    },
                    _ => { code = 404; json!({"error":{"code":"not_found","message":"Fixture route not found."}}) },
                }
                };
                let response = response.to_string();
                drop(state);
                if delayed && method == "POST" && path == "/api/remote/pairings" {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = write!(
                    socket,
                    "HTTP/1.0 {code} Fixture\r\nContent-Length: {}\r\n\r\n{response}",
                    response.len()
                );
            }
        });
        Ok(Self {
            endpoint,
            #[cfg(test)]
            requests,
            #[cfg(test)]
            state,
            stop,
            thread: Some(thread),
            path,
        })
    }
}

fn mode_has_actions(devices: &Value) -> bool {
    !devices["devices"].as_array().unwrap().is_empty()
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}
