//! Local-only bindings for the daemon-owned Remote v1 management plane.

use crate::daemon::{self, Endpoint};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

pub mod fixture;

#[derive(Clone, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    pub machine_id: String,
    pub tailscale_address: Option<String>,
    pub origin: Option<String>,
    pub tls_spki_sha256: Option<String>,
    pub listener: Listener,
    pub availability: Availability,
    pub verified_at: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Listener {
    Off,
    Listening,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Off,
    TailscaleNotConnected,
    ListenerFailed,
    ListeningNotVerified,
    Available,
}

impl Settings {
    pub fn verified(&self, now: u64) -> bool {
        self.enabled
            && self.listener == Listener::Listening
            && self.availability == Availability::Available
            && self.tailscale_address.is_some()
            && self.origin.is_some()
            && self.tls_spki_sha256.is_some()
            && self
                .verified_at
                .is_some_and(|at| at <= now && now - at < 300_000)
    }

    pub fn status(&self) -> &'static str {
        match self.availability {
            Availability::Off => "Off",
            Availability::TailscaleNotConnected => "Tailscale not connected",
            Availability::ListenerFailed | Availability::ListeningNotVerified => "Not verified",
            Availability::Available => "Available",
        }
    }

    pub fn can_probe(&self) -> bool {
        matches!(
            self.availability,
            Availability::ListeningNotVerified | Availability::Available
        )
    }
}

fn request<T: DeserializeOwned>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<T, String> {
    request_coded(endpoint, method, path, body).map_err(|error| error.to_string())
}

fn request_coded<T: DeserializeOwned>(
    endpoint: &Endpoint,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<T, daemon::RequestError> {
    if !endpoint.url().starts_with("unix://") {
        return Err(daemon::RequestError::new(
            "Remote access settings require the local Mac socket.",
        ));
    }
    daemon::request_json_coded(&endpoint.machine(), method, path, body)
}

pub fn settings(endpoint: &Endpoint) -> Result<Settings, String> {
    request(endpoint, "GET", "/api/remote/settings", None)
}

pub fn patch(endpoint: &Endpoint, body: Value) -> Result<Settings, String> {
    request(endpoint, "PATCH", "/api/remote/settings", Some(body))
}

pub fn verify(endpoint: &Endpoint) -> Result<Settings, String> {
    #[derive(Deserialize)]
    struct Probe {
        probe_id: String,
    }
    // The daemon retains the probe bearer and checks its own pinned certificate.
    let probe: Probe = request(endpoint, "POST", "/api/remote/probes", Some(json!({})))?;
    request_coded(
        endpoint,
        "POST",
        &format!("/api/remote/probes/{}/complete", segment(&probe.probe_id)),
        Some(json!({})),
    )
    .map_err(|error| {
        if error.code.as_deref() == Some("probe_failed") {
            "TLS self-check failed.".into()
        } else {
            error.to_string()
        }
    })
}

pub fn segment(id: &str) -> String {
    id.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[derive(Deserialize)]
pub struct Pairing {
    pub pairing_id: String,
    pub qr: Value,
}

#[derive(Clone, Deserialize)]
pub struct PairingStatus {
    pub pairing_id: String,
    pub state: PairingState,
    pub device_id: Option<String>,
    pub expires_at: u64,
    pub device_name: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingState {
    Qr,
    Paired,
}

#[derive(Clone, Deserialize)]
pub struct Device {
    pub device_id: String,
    pub name: String,
    pub created_at: u64,
    pub last_seen_at: Option<u64>,
    pub revoked_at: Option<u64>,
}

#[derive(Deserialize)]
pub struct Devices {
    pub devices: Vec<Device>,
}

#[derive(Clone, Deserialize)]
pub struct Action {
    pub at: u64,
    pub device_id: Option<String>,
    pub project_id: Option<String>,
    pub task_id: Option<String>,
    pub action: String,
    pub result: String,
}

#[derive(Deserialize)]
pub struct Audit {
    pub records: Vec<Action>,
    pub next_offset: u64,
    pub eof: bool,
}

pub fn pair(endpoint: &Endpoint) -> Result<Pairing, String> {
    request(endpoint, "POST", "/api/remote/pairings", Some(json!({})))
}

pub fn pairing(endpoint: &Endpoint, id: &str) -> Result<PairingStatus, daemon::RequestError> {
    request_coded(
        endpoint,
        "GET",
        &format!("/api/remote/pairings/{}", segment(id)),
        None,
    )
}

pub fn cancel(endpoint: &Endpoint, id: &str) -> Result<(), String> {
    request::<Value>(
        endpoint,
        "DELETE",
        &format!("/api/remote/pairings/{}", segment(id)),
        None,
    )
    .map(|_| ())
}

pub fn devices(endpoint: &Endpoint) -> Result<Devices, String> {
    request(endpoint, "GET", "/api/remote/devices", None)
}

pub fn revoke(endpoint: &Endpoint, id: &str) -> Result<Devices, String> {
    request::<Value>(
        endpoint,
        "DELETE",
        &format!("/api/remote/devices/{}", segment(id)),
        None,
    )?;
    devices(endpoint)
}

pub fn audit(endpoint: &Endpoint, offset: u64) -> Result<Audit, String> {
    request(
        endpoint,
        "GET",
        &format!("/api/remote/audit?offset={offset}&limit=100"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn fixture(name: &str) -> Settings {
        let data: Value =
            serde_json::from_str(include_str!("../../docs/mobile/pairing/admin.json")).unwrap();
        serde_json::from_value(
            data["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name)
                .unwrap()["response"]["body"]
                .clone(),
        )
        .unwrap()
    }

    #[test]
    fn pairing_requires_confirmed_listener_identity_and_fresh_verification() {
        let now = 1793520000000;
        assert!(!fixture("off_by_default").enabled);
        assert_eq!(fixture("enable_listener").status(), "Not verified");
        let mut settings = fixture("complete_probe");
        assert!(settings.verified(now));
        assert!(!settings.verified(now + 300_000));
        settings.listener = Listener::Failed;
        assert!(!settings.verified(now));
        assert!(!fixture("failed_probe_observed").verified(now));
        for field in ["tailscale_address", "origin", "tls_spki_sha256"] {
            let data: Value =
                serde_json::from_str(include_str!("../../docs/mobile/pairing/admin.json")).unwrap();
            let mut settings = data["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|case| case["name"] == "complete_probe")
                .unwrap()["response"]["body"]
                .clone();
            settings[field] = Value::Null;
            assert!(
                !serde_json::from_value::<Settings>(settings)
                    .unwrap()
                    .verified(now)
            );
        }
    }

    #[test]
    fn availability_words_and_probe_eligibility_follow_daemon_facts() {
        for (name, status, probe) in [
            ("off_by_default", "Off", false),
            ("tailscale_not_connected", "Tailscale not connected", false),
            ("listener_failed_observed", "Not verified", false),
            ("enable_listener", "Not verified", true),
            ("complete_probe", "Available", true),
        ] {
            let settings = fixture(name);
            assert_eq!(settings.status(), status);
            assert_eq!(settings.can_probe(), probe);
        }
    }

    #[test]
    fn management_never_falls_back_to_tcp() {
        assert!(
            settings(&Endpoint::parse("http://127.0.0.1:9").unwrap())
                .err()
                .unwrap()
                .contains("local Mac socket")
        );
        assert_eq!(segment("phone/a?b"), "phone%2Fa%3Fb");
    }

    #[test]
    fn local_bindings_clear_tenant_headers_and_complete_the_daemon_probe() {
        use std::io::{Read, Write};
        let listener = daemon::socket_test_support::Listener::bind().unwrap();
        let endpoint = Endpoint::unix(listener.path()).project("tenant");
        let data: Value =
            serde_json::from_str(include_str!("../../docs/mobile/pairing/admin.json")).unwrap();
        let thread = std::thread::spawn(move || {
            for name in ["enable_listener", "create_probe", "complete_probe"] {
                let case = data["cases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| c["name"] == name)
                    .unwrap();
                let (mut socket, _) = listener.accept().unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = socket.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&bytes);
                    if let Some((headers, body)) = text.split_once("\r\n\r\n") {
                        let length: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length: ")
                                    .and_then(|s| s.parse().ok())
                            })
                            .unwrap_or(0);
                        if body.len() >= length {
                            break;
                        }
                    }
                }
                let text = String::from_utf8(bytes).unwrap();
                assert!(!text.to_lowercase().contains("x-treadle-project"));
                assert!(text.starts_with(&format!(
                    "{} {} ",
                    case["request"]["method"].as_str().unwrap(),
                    case["request"]["path"].as_str().unwrap()
                )));
                let (_, actual_body) = text.split_once("\r\n\r\n").unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(actual_body).unwrap(),
                    case["request"]["body"]
                );
                let body = case["response"]["body"].to_string();
                write!(
                    socket,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let observed = patch(&endpoint, json!({"enabled": true, "port": 57420})).unwrap();
        assert!(!observed.verified(1793520000000));
        assert!(verify(&endpoint).unwrap().verified(1793520000000));
        thread.join().unwrap();
    }
}
