use super::*;
use axum::http::Request as HttpRequest;

pub(super) fn request(method: &str, path: &str, v: Option<Value>, token: Option<&str>) -> Request {
    let mut b = HttpRequest::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        b = b.header("authorization", format!("Bearer {token}"));
    }
    b.body(Body::from(v.map(|v| v.to_string()).unwrap_or_default()))
        .unwrap()
}
pub(super) async fn json_response(r: Response) -> (u16, Value) {
    let status = r.status().as_u16();
    let bytes = to_bytes(r.into_body(), 10_000_000).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
fn gateway() -> (super::super::super::test_support::TestDir, Gateway) {
    let dir = super::super::super::test_support::TestDir::new();
    let gateway = Gateway::load(&dir.0).unwrap();
    (dir, gateway)
}
#[test]
fn configuration_is_private_off_and_durable() {
    let (dir, g) = gateway();
    let d = g.data.lock().unwrap();
    assert!(!d.config.enabled);
    assert_eq!(d.config.port, 57420);
    let id = d.config.machine_id.clone();
    drop(d);
    assert_eq!(
        Gateway::load(&dir.0)
            .unwrap()
            .data
            .lock()
            .unwrap()
            .config
            .machine_id,
        id
    );
    assert_eq!(
        std::fs::metadata(g.dir.join("config.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&g.dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
}
#[test]
fn header_auth_caps_and_digest_persistence() {
    let (dir, g) = gateway();
    let token = secret();
    let id = uuid();
    {
        let mut d = g.data.lock().unwrap();
        d.config.enabled = true;
        d.devices.push(Device {
            device_id: id.clone(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&token),
        });
        private_save(&g.dir.join("devices.json"), &d.devices).unwrap();
    }
    let disk = std::fs::read_to_string(g.dir.join("devices.json")).unwrap();
    assert!(!disk.contains(&token));
    let restarted = Gateway::load(&dir.0).unwrap();
    assert_eq!(
        restarted
            .authenticate(&request("GET", "/", None, Some(&token)))
            .unwrap()
            .device_id,
        id
    );
    for i in 0..120 {
        assert!(
            g.authenticate(&request("GET", "/", None, Some(&token)))
                .is_ok(),
            "{i}"
        );
    }
    assert_eq!(
        g.authenticate(&request("GET", "/", None, Some(&token)))
            .err()
            .unwrap()
            .status(),
        429
    );
    assert_eq!(
        g.authenticate(&request("GET", "/", None, None))
            .err()
            .unwrap()
            .status(),
        401
    );
    for uri in [
        "/api/remote/v1/events?token=x",
        "/api/tasks/t1/term?%74oken=x",
    ] {
        assert_eq!(
            transport(&request("GET", uri, None, Some(&token)))
                .unwrap()
                .status(),
            400
        );
    }
    let r = HttpRequest::builder()
        .uri("/api/remote/v1/events")
        .header("sec-websocket-protocol", "x")
        .body(Body::empty())
        .unwrap();
    assert_eq!(transport(&r).unwrap().status(), 400);
}
#[test]
fn audit_has_no_input() {
    let (_dir, g) = gateway();
    g.audit(
        "device",
        Some("project"),
        Some("t1"),
        None,
        "terminal_input",
        "accepted",
    );
    let row: Value =
        serde_json::from_slice(&std::fs::read(g.dir.join("actions.jsonl")).unwrap()).unwrap();
    assert_eq!(row.as_object().unwrap().len(), 7);
    assert_eq!(row["result"], "accepted");
}
pub(super) fn server(dir: &Path) -> Machine {
    let s = Arc::new(Server {
        remote: Arc::new(Gateway::load(dir).unwrap()),
        tenants: Default::default(),
        socket: dir.join("socket"),
        access: None,
        with_root: false,
        restore: false,
        registry: dir.join("projects.json"),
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
    *s.remote.status.lock().unwrap() = Some(json!({"BackendState":"Stopped"}));
    s
}
pub(super) async fn ready(s: &Machine) {
    transport::ensure_identity(s).await.unwrap();
    *s.remote.status.lock().unwrap() =
        Some(json!({"BackendState":"Running","Self":{"TailscaleIPs":["100.101.102.103"]}}));
    let mut d = s.remote.data.lock().unwrap();
    d.config.enabled = true;
    d.address = Some("100.101.102.103".parse().unwrap());
    d.listener = "listening";
    d.verified = Some(now_ms());
}
pub(super) async fn local(s: &Machine, method: &str, path: &str, v: Option<Value>) -> (u16, Value) {
    json_response(admin(State(s.clone()), request(method, path, v, None)).await).await
}
pub(super) async fn phone(
    s: &Machine,
    method: &str,
    path: &str,
    v: Option<Value>,
    token: Option<&str>,
) -> (u16, Value) {
    json_response(remote(State(s.clone()), request(method, path, v, token)).await).await
}
#[tokio::test]
async fn pairing_is_one_request_durable_and_revocable() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    let (_, qr) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    assert_eq!(
        local(&s, "POST", "/api/remote/pairings", Some(json!({})))
            .await
            .0,
        409
    );
    let submit = json!({"version":1,"machine_id":qr["qr"]["machine_id"],"secret":qr["qr"]["secret"],"device_name":" iPhone "});
    let response = remote(
        State(s.clone()),
        request("POST", "/api/remote/v1/pair", Some(submit.clone()), None),
    )
    .await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let (status, credential) = json_response(response).await;
    assert_eq!(status, 200);
    assert_eq!(credential["version"], 1);
    assert_eq!(credential["machine_id"], qr["qr"]["machine_id"]);
    assert!(credential["machine_name"].is_string());
    assert_eq!(
        phone(&s, "POST", "/api/remote/v1/pair", Some(submit), None)
            .await
            .0,
        401
    );
    let id = qr["pairing_id"].as_str().unwrap();
    let (_, status) = local(&s, "GET", &format!("/api/remote/pairings/{id}"), None).await;
    assert_eq!(status["state"], "paired");
    assert_eq!(status["device_name"], "iPhone");
    assert_eq!(status["device_id"], credential["device_id"]);
    assert_eq!(status["expires_at"], qr["qr"]["expires_at"]);
    let (_, devices) = local(&s, "GET", "/api/remote/devices", None).await;
    assert_eq!(devices["devices"][0]["device_id"], credential["device_id"]);
    assert_eq!(devices["devices"][0]["name"], "iPhone");
    let (_, audit) = local(&s, "GET", "/api/remote/audit", None).await;
    assert_eq!(audit["records"][0]["device_id"], credential["device_id"]);
    assert_eq!(audit["records"][0]["action"], "pair");
    assert_eq!(audit["records"][0]["result"], "accepted");
    let restarted = Gateway::load(&dir.0).unwrap();
    assert_eq!(
        restarted.data.lock().unwrap().devices[0].device_id,
        credential["device_id"]
    );
    s.remote
        .data
        .lock()
        .unwrap()
        .pairing
        .as_mut()
        .unwrap()
        .expires = 0;
    assert_eq!(
        local(&s, "GET", &format!("/api/remote/pairings/{id}"), None)
            .await
            .1["state"],
        "paired"
    );
    assert_eq!(
        local(&s, "POST", "/api/remote/pairings", Some(json!({})))
            .await
            .0,
        200
    );
    let token = credential["token"].as_str().unwrap();
    assert_eq!(
        phone(&s, "GET", &format!("{PREFIX}/session"), None, Some(token))
            .await
            .0,
        200
    );
    assert!(
        !std::fs::read_to_string(s.remote.dir.join("devices.json"))
            .unwrap()
            .contains(token)
    );
    for path in [
        "/api/state",
        "/api/projects",
        "/api/lease",
        "/api/remote/settings",
        "/api/remote/v1/notifications",
    ] {
        assert_eq!(
            phone(&s, "GET", path, None, Some(token)).await.0,
            404,
            "{path}"
        );
    }
    assert_eq!(
        local(
            &s,
            "DELETE",
            &format!(
                "/api/remote/devices/{}",
                credential["device_id"].as_str().unwrap()
            ),
            None
        )
        .await
        .0,
        200
    );
    assert_eq!(
        phone(&s, "GET", &format!("{PREFIX}/session"), None, Some(token))
            .await
            .0,
        401
    );
}
#[tokio::test]
async fn pairing_expiry_and_restart_destroy_unused_qr() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    let (_, qr) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    s.remote
        .data
        .lock()
        .unwrap()
        .pairing
        .as_mut()
        .unwrap()
        .expires = 0;
    let submit = json!({"version":1,"machine_id":qr["qr"]["machine_id"],"secret":qr["qr"]["secret"],"device_name":"Phone"});
    let (status, error) = phone(&s, "POST", &format!("{PREFIX}/pair"), Some(submit), None).await;
    assert_eq!(status, 410);
    assert_eq!(error["error"]["code"], "pairing_expired");
    assert!(
        Gateway::load(&dir.0)
            .unwrap()
            .data
            .lock()
            .unwrap()
            .pairing
            .is_none()
    );
}
#[tokio::test]
async fn pairing_attempt_cap_and_cancellation_preserve_no_store() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    let (_, qr) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    let mut submit = json!({"version":1,"machine_id":qr["qr"]["machine_id"],"secret":"wrong","device_name":"Phone"});
    for _ in 0..10 {
        assert_eq!(
            phone(
                &s,
                "POST",
                &format!("{PREFIX}/pair"),
                Some(submit.clone()),
                None
            )
            .await
            .0,
            401
        );
    }
    submit["secret"] = qr["qr"]["secret"].clone();
    let response = remote(
        State(s.clone()),
        request(
            "POST",
            &format!("{PREFIX}/pair"),
            Some(submit.clone()),
            None,
        ),
    )
    .await;
    assert_eq!(response.status(), 429);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let id = qr["pairing_id"].as_str().unwrap();
    assert_eq!(
        local(&s, "DELETE", &format!("/api/remote/pairings/{id}"), None)
            .await
            .0,
        200
    );
    let (_, qr) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    submit["secret"] = qr["qr"]["secret"].clone();
    let id = qr["pairing_id"].as_str().unwrap();
    assert_eq!(
        local(&s, "DELETE", &format!("/api/remote/pairings/{id}"), None)
            .await
            .0,
        200
    );
    assert_eq!(
        phone(&s, "POST", &format!("{PREFIX}/pair"), Some(submit), None)
            .await
            .0,
        401
    );
    assert!(s.remote.data.lock().unwrap().devices.is_empty());
}
#[tokio::test]
async fn listener_toggles_live_and_legacy_router_has_no_admin() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reservation.local_addr().unwrap().port();
    drop(reservation);
    let (status, v) = local(
        &s,
        "PATCH",
        "/api/remote/settings",
        Some(json!({"enabled":true,"port":port})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(v["listener"], "off");
    assert_eq!(v["availability"], "tailscale_not_connected");
    assert!(v["verified_at"].is_null());
    assert_eq!(
        local(
            &s,
            "PATCH",
            "/api/remote/settings",
            Some(json!({"enabled":false}))
        )
        .await
        .0,
        200
    );
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
    let legacy = Router::new().fallback(route).with_state(s.clone());
    assert_eq!(
        legacy
            .oneshot(request("GET", "/api/remote/settings", None, None))
            .await
            .unwrap()
            .status(),
        404
    );
}
#[tokio::test]
async fn bootstrap_race_has_one_winner_and_upgrade_auth_is_header_only() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    let (_, qr) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    let payload = json!({"version":1,"machine_id":qr["qr"]["machine_id"],"secret":qr["qr"]["secret"],"device_name":"Phone"});
    let pair_path = format!("{PREFIX}/pair");
    let (a, b) = tokio::join!(
        phone(&s, "POST", &pair_path, Some(payload.clone()), None),
        phone(&s, "POST", &pair_path, Some(payload), None)
    );
    assert!((a.0 == 200 && b.0 == 401) || (b.0 == 200 && a.0 == 401));
    for path in [
        "/api/remote/v1/events",
        "/api/tasks/t1/term",
        "/api/shells/s1/term",
        "/p/1234567890abcdef/api/tasks/t1/term",
    ] {
        let r = HttpRequest::builder()
            .uri(path)
            .header("upgrade", "websocket")
            .header("connection", "upgrade")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(Body::empty())
            .unwrap();
        assert_eq!(remote(State(s.clone()), r).await.status(), 401, "{path}");
    }
}
#[tokio::test]
async fn settings_and_pairing_shapes_match_contract_fixtures() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    let fixture: Value =
        serde_json::from_str(include_str!("../../../docs/mobile/pairing/admin.json")).unwrap();
    let (status, mut observed) = local(&s, "GET", "/api/remote/settings", None).await;
    assert_eq!(status, 200);
    observed["machine_id"] = fixture["cases"][0]["response"]["body"]["machine_id"].clone();
    assert_eq!(observed, fixture["cases"][0]["response"]["body"]);
    assert_eq!(
        local(&s, "POST", "/api/remote/pairings", Some(json!({})))
            .await
            .0,
        409
    );
    assert_eq!(
        local(&s, "PATCH", "/api/remote/settings", Some(json!({"port":0})))
            .await
            .0,
        400
    );
    assert_eq!(
        local(
            &s,
            "PATCH",
            "/api/remote/settings",
            Some(json!({"enabled":true,"origin":"https://mac.example.ts.net/"}))
        )
        .await
        .0,
        400
    );
    assert_eq!(
        local(
            &s,
            "PATCH",
            "/api/remote/settings",
            Some(json!({"surprise":true}))
        )
        .await
        .0,
        400
    );
}
#[tokio::test]
async fn event_socket_cap_replay_and_revocation_close_are_enforced() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    let token = secret();
    let id = uuid();
    {
        let mut d = s.remote.data.lock().unwrap();
        d.config.enabled = true;
        d.devices.push(Device {
            device_id: id.clone(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&token),
        });
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().fallback(remote).with_state(s.clone());
    let http = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let make = || {
        let mut r = format!("ws://{address}{PREFIX}/events")
            .into_client_request()
            .unwrap();
        r.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        r
    };
    let (mut ws, _) = tokio_tungstenite::connect_async(make()).await.unwrap();
    let first = crate::test_wait::timeout(ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first.to_text().unwrap().contains("\"snapshot\""));
    let rejected = tokio_tungstenite::connect_async(make())
        .await
        .err()
        .unwrap();
    assert!(matches!(rejected,tokio_tungstenite::tungstenite::Error::Http(r) if r.status()==429));
    let app = super::super::super::test_support::app();
    s.tenants.lock().await.insert(
        "1111222233334444".into(),
        Tenant {
            app,
            router: Router::new(),
        },
    );
    let change = crate::test_wait::timeout(ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let change: Value = serde_json::from_str(change.to_text().unwrap()).unwrap();
    assert_eq!(change["type"], "changes");
    assert_eq!(change["projects"][0]["project_id"], "1111222233334444");
    assert_eq!(
        local(&s, "DELETE", &format!("/api/remote/devices/{id}"), None)
            .await
            .0,
        200
    );
    let close = crate::test_wait::timeout(ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        matches!(close,tokio_tungstenite::tungstenite::Message::Close(Some(c)) if u16::from(c.code)==4001)
    );
    let _ = ws.close(None).await;
    crate::test_wait::timeout(async {
        while s.remote.sampling.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    http.abort();
}

#[tokio::test]
async fn system_self_probe_refuses_plain_http() {
    assert!(
        transport::https_probe("http://127.0.0.1:1", &secret(), &secret())
            .await
            .is_none()
    );
}

#[tokio::test]
async fn pairing_requires_fresh_verification_and_rechecks_tailscale() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    s.remote.data.lock().unwrap().verified = None;
    assert_eq!(
        local(&s, "POST", "/api/remote/pairings", Some(json!({})))
            .await
            .0,
        409
    );
    s.remote.data.lock().unwrap().verified = Some(now_ms() - 300000);
    assert_eq!(
        local(&s, "POST", "/api/remote/pairings", Some(json!({})))
            .await
            .0,
        409
    );
    s.remote.data.lock().unwrap().verified = Some(now_ms());
    let (status, body) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    assert_eq!(status, 200);
    assert_eq!(body["qr"]["origin"], "https://100.101.102.103:57420");
    assert_eq!(
        body["qr"]["tls_spki_sha256"],
        s.remote.data.lock().unwrap().tls.as_ref().unwrap().pin
    );
    assert_eq!(body["qr"].as_object().unwrap().len(), 6);
    *s.remote.status.lock().unwrap() = Some(json!({"BackendState":"Stopped"}));
    assert_eq!(
        local(&s, "POST", "/api/remote/pairings", Some(json!({})))
            .await
            .0,
        409
    );
    assert_eq!(
        s.remote
            .data
            .lock()
            .unwrap()
            .pairing
            .as_ref()
            .unwrap()
            .state,
        "rejected"
    );
    assert_eq!(
        local(&s, "POST", "/api/remote/probes", Some(json!({})))
            .await
            .0,
        409
    );
    s.remote.stop().await;
}
#[tokio::test]
async fn probe_completion_detects_tailscale_loss_and_does_not_claim_verified() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    let (status, probe) = local(&s, "POST", "/api/remote/probes", Some(json!({}))).await;
    assert_eq!(status, 200);
    *s.remote.status.lock().unwrap() = Some(json!({"BackendState":"Stopped"}));
    let path = format!(
        "/api/remote/probes/{}/complete",
        probe["probe_id"].as_str().unwrap()
    );
    let (status, error) = local(&s, "POST", &path, Some(json!({}))).await;
    assert_eq!(status, 502);
    assert_eq!(error["error"]["code"], "probe_failed");
    let d = s.remote.data.lock().unwrap();
    assert!(d.verified.is_none());
    assert!(d.probe.is_none());
    assert_eq!(d.availability(), "tailscale_not_connected");
    assert_eq!(d.error.as_deref(), Some("TLS self-check failed."));
}
#[tokio::test]
async fn invalid_or_unsavable_settings_leave_configuration_and_key_unchanged() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    let config = std::fs::read(s.remote.dir.join("config.json")).unwrap();
    for body in [
        json!({"enabled":true,"port":0}),
        json!({"enabled":true,"origin":"https://100.101.102.103:57420"}),
        json!({"tailscale_address":"100.101.102.103"}),
        json!({"tls_spki_sha256":"A".repeat(43)}),
    ] {
        assert_eq!(
            local(&s, "PATCH", "/api/remote/settings", Some(body))
                .await
                .0,
            400
        );
        assert_eq!(
            std::fs::read(s.remote.dir.join("config.json")).unwrap(),
            config
        );
        assert!(!s.remote.dir.join("tls-key.pem").exists());
    }
    std::fs::create_dir(s.remote.dir.join("tls-cert.pem")).unwrap();
    assert_eq!(
        local(
            &s,
            "PATCH",
            "/api/remote/settings",
            Some(json!({"enabled":true}))
        )
        .await
        .0,
        500
    );
    assert_eq!(
        std::fs::read(s.remote.dir.join("config.json")).unwrap(),
        config
    );
    assert!(!s.remote.dir.join("tls-key.pem").exists());
    assert!(!s.remote.data.lock().unwrap().config.enabled);
}
#[tokio::test]
async fn port_changes_revoke_credentials_but_disable_retains_them_and_the_pin() {
    let dir = super::super::super::test_support::TestDir::new();
    let s = server(&dir.0);
    ready(&s).await;
    let token = secret();
    let id = uuid();
    {
        let mut d = s.remote.data.lock().unwrap();
        d.devices.push(Device {
            device_id: id.clone(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&token),
        });
    }
    let pin = s
        .remote
        .data
        .lock()
        .unwrap()
        .tls
        .as_ref()
        .unwrap()
        .pin
        .clone();
    let (status, body) = local(
        &s,
        "PATCH",
        "/api/remote/settings",
        Some(json!({"enabled":false})),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["availability"], "off");
    assert!(body["origin"].is_null());
    assert!(body["tailscale_address"].is_null());
    assert_eq!(body["tls_spki_sha256"], pin);
    assert!(
        s.remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_none()
    );
    assert_eq!(
        local(
            &s,
            "PATCH",
            "/api/remote/settings",
            Some(json!({"port":57421}))
        )
        .await
        .0,
        200
    );
    assert!(
        s.remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_some()
    );
    assert!(
        server(&dir.0).remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_some()
    );
    s.remote.stop().await;
}
