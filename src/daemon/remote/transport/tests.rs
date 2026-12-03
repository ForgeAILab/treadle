use super::super::tests::server;
use super::*;
use tokio::io::AsyncReadExt;

fn temp() -> crate::daemon::test_support::TestDir {
    crate::daemon::test_support::TestDir::new()
}
fn running(ip: &str) -> Value {
    json!({"BackendState":"Running","Self":{"TailscaleIPs":["fd7a:115c:a1e0::1",ip]}})
}
#[test]
fn tailscale_status_and_peer_ranges_are_separate() {
    assert_eq!(
        status_address(&running("100.101.102.103")),
        Some("100.101.102.103".parse().unwrap())
    );
    for ip in [
        "127.0.0.1",
        "0.0.0.0",
        "192.168.1.2",
        "100.63.255.255",
        "100.128.0.0",
        "100.100.0.1",
        "100.100.100.1",
        "100.115.92.1",
        "100.115.93.255",
    ] {
        assert_eq!(status_address(&running(ip)), None, "{ip}");
    }
    assert_eq!(
        status_address(
            &json!({"BackendState":"Stopped","Self":{"TailscaleIPs":["100.101.102.103"]}})
        ),
        None
    );
    for ip in ["100.64.0.0", "100.127.255.255", "100.100.100.100"] {
        assert!(tailnet_peer(ip.parse().unwrap()));
    }
    for ip in ["127.0.0.1", "192.168.0.1", "::1", "::ffff:100.101.102.103"] {
        assert!(!tailnet_peer(ip.parse().unwrap()));
    }
}
#[test]
fn minimal_path_cli_lookup_prefers_path_then_fallbacks() {
    let dir = temp();
    let first = dir.0.join("first");
    let second = dir.0.join("second");
    for path in [&first, &second] {
        std::fs::create_dir(path).unwrap();
        std::fs::write(path.join("tailscale"), "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(
            path.join("tailscale"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    let fallback = [second.join("tailscale")];
    assert_eq!(
        find_cli(Some(first.into_os_string()), &fallback),
        Some(dir.0.join("first/tailscale"))
    );
    assert_eq!(
        find_cli(Some("/no/tailscale/here".into()), &fallback),
        Some(second.join("tailscale"))
    );
}
#[tokio::test]
async fn certificate_persists_is_private_p256_and_pin_is_der_spki_hash() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    let cert = std::fs::read(s.remote.dir.join("tls-cert.pem")).unwrap();
    let key = std::fs::read(s.remote.dir.join("tls-key.pem")).unwrap();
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
    assert_eq!(pin.len(), 43);
    let der = rustls_pemfile::certs(&mut cert.as_slice())
        .next()
        .unwrap()
        .unwrap();
    let (_, parsed) = x509_parser::certificate::X509Certificate::from_der(&der).unwrap();
    assert_eq!(
        pin,
        URL_SAFE_NO_PAD.encode(Sha256::digest(parsed.public_key().raw))
    );
    assert_eq!(
        parsed.signature_algorithm.algorithm.to_id_string(),
        "1.2.840.10045.4.3.2"
    );
    assert_eq!(parsed.version().0, 2);
    assert_eq!(
        parsed.validity().not_after.to_string(),
        "Dec 31 23:59:59 9999 +00:00"
    );
    let restarted = server(&dir.0);
    ensure_identity(&restarted).await.unwrap();
    assert_eq!(
        restarted
            .remote
            .data
            .lock()
            .unwrap()
            .tls
            .as_ref()
            .unwrap()
            .pin,
        pin
    );
    assert_eq!(
        std::fs::read(s.remote.dir.join("tls-key.pem")).unwrap(),
        key
    );
    assert_eq!(
        std::fs::read(s.remote.dir.join("tls-cert.pem")).unwrap(),
        cert
    );
    for name in ["tls-key.pem", "tls-cert.pem"] {
        assert_eq!(
            std::fs::metadata(s.remote.dir.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    std::fs::write(s.remote.dir.join("tls-cert.pem"), "bad cert").unwrap();
    ensure_identity(&restarted).await.unwrap();
    assert_eq!(
        restarted
            .remote
            .data
            .lock()
            .unwrap()
            .tls
            .as_ref()
            .unwrap()
            .pin,
        pin
    );
}
#[tokio::test]
async fn non_tailnet_connection_is_closed_before_tls_bytes_are_read() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    let tls = s.remote.data.lock().unwrap().tls.as_ref().unwrap().clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (stream, peer) = listener.accept().await.unwrap();
    let task = tokio::spawn(connection(s, stream, peer.ip(), tls));
    crate::test_wait::timeout(task).await.unwrap().unwrap();
    let mut bytes = [0; 1];
    assert_eq!(client.read(&mut bytes).await.unwrap(), 0);
}
#[tokio::test]
async fn served_certificate_matches_pin_and_wrong_pin_sends_no_bearer() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    s.remote.data.lock().unwrap().config.enabled = true;
    let identity = s.remote.data.lock().unwrap().tls.as_ref().unwrap().clone();
    let bearer = secret();
    let id = uuid();
    let machine = s.remote.data.lock().unwrap().config.machine_id.clone();
    s.remote.data.lock().unwrap().probe = Some(Probe {
        id: id.clone(),
        bearer: bearer.clone(),
        expires: now_ms() + 10000,
        used: false,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("https://{}", listener.local_addr().unwrap());
    let pin = identity.pin.clone();
    let serving_server = s.clone();
    let serving = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            connection(
                serving_server.clone(),
                stream,
                "100.101.102.104".parse().unwrap(),
                identity.clone(),
            )
            .await;
        }
    });
    assert!(
        https_probe(&origin, &URL_SAFE_NO_PAD.encode([0; 32]), &bearer)
            .await
            .is_none()
    );
    assert!(!s.remote.data.lock().unwrap().probe.as_ref().unwrap().used);
    assert_eq!(
        https_probe(&origin, &pin, &bearer).await,
        Some(json!({"version":1,"machine_id":machine,"probe_id":id}))
    );
    serving.abort();
}
#[tokio::test]
async fn bind_is_exact_tailnet_address_without_loopback_or_wildcard_fallback() {
    let dir = temp();
    let s = server(&dir.0);
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = reserved.local_addr().unwrap().port();
    drop(reserved);
    {
        let mut d = s.remote.data.lock().unwrap();
        d.config.enabled = true;
        d.config.port = port;
    }
    *s.remote.status.lock().unwrap() = Some(running("100.101.102.103"));
    refresh(&s).await.unwrap();
    let d = s.remote.data.lock().unwrap();
    assert_eq!(d.address, Some("100.101.102.103".parse().unwrap()));
    // This synthetic address is not assigned to the test machine. No fallback is allowed.
    assert_eq!(d.listener, "failed");
    assert_eq!(d.availability(), "listener_failed");
    assert_eq!(d.config.advertised_address, None);
    drop(d);
    assert!(
        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .is_err()
    );
}
#[tokio::test]
async fn disconnect_and_address_change_stop_listener_and_invalidate_pending_state() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    let address = "100.101.102.103".parse().unwrap();
    let token = secret();
    {
        let mut d = s.remote.data.lock().unwrap();
        d.config.enabled = true;
        d.config.advertised_address = Some(address);
        d.address = Some(address);
        d.listener = "listening";
        d.verified = Some(now_ms());
        d.devices.push(Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&token),
        });
    }
    let task = tokio::spawn(std::future::pending::<()>());
    let abort = task.abort_handle();
    *s.remote.listener.lock().await = Some(task);
    refresh(&s).await.unwrap();
    assert!(abort.is_finished());
    {
        let d = s.remote.data.lock().unwrap();
        assert_eq!(d.availability(), "tailscale_not_connected");
        assert!(d.verified.is_none());
        assert!(d.devices[0].revoked_at.is_none());
    }
    apply_address(&s, Some("100.101.102.104".parse().unwrap()))
        .await
        .unwrap();
    assert!(
        s.remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_some()
    );
    let restarted = server(&dir.0);
    assert!(
        restarted.remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_some()
    );
}

#[tokio::test]
async fn key_loss_changes_pin_and_revokes_persisted_devices() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    let previous = s
        .remote
        .data
        .lock()
        .unwrap()
        .tls
        .as_ref()
        .unwrap()
        .pin
        .clone();
    {
        let mut d = s.remote.data.lock().unwrap();
        d.devices.push(Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&secret()),
        });
    }
    std::fs::remove_file(s.remote.dir.join("tls-key.pem")).unwrap();
    ensure_identity(&s).await.unwrap();
    let d = s.remote.data.lock().unwrap();
    assert_ne!(previous, d.tls.as_ref().unwrap().pin);
    assert!(d.devices[0].revoked_at.is_some());
    assert_eq!(
        d.error.as_deref(),
        Some("TLS key changed. Pair iPhones again.")
    );
    drop(d);
    assert!(
        server(&dir.0).remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_some()
    );
}

#[tokio::test]
async fn tls12_and_tls13_allow_ip_without_sni_and_negotiate_only_http11() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    let identity = s.remote.data.lock().unwrap().tls.as_ref().unwrap().clone();
    for version in [&rustls::version::TLS12, &rustls::version::TLS13] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(identity.config.clone());
        let accepting = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let tls = acceptor.accept(tcp).await.unwrap();
            assert_eq!(tls.get_ref().1.server_name(), None);
            assert_eq!(
                tls.get_ref().1.alpn_protocol(),
                Some(b"http/1.1".as_slice())
            );
        });
        let mut config = rustls::ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[version])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinVerifier(identity.pin.clone())))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()), tcp)
            .await
            .unwrap();
        assert_eq!(tls.get_ref().1.protocol_version(), Some(version.version));
        accepting.await.unwrap();
    }
}

#[tokio::test]
async fn watcher_observes_disconnect_and_closes_existing_tls_connection() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    {
        let mut d = s.remote.data.lock().unwrap();
        let ip = "100.101.102.103".parse().unwrap();
        d.config.enabled = true;
        d.config.advertised_address = Some(ip);
        d.address = Some(ip);
        d.listener = "listening";
        d.verified = Some(now_ms());
    }
    let identity = s.remote.data.lock().unwrap().tls.as_ref().unwrap().clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = s.clone();
    let pin = identity.pin.clone();
    let connected = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        connection(server, tcp, "100.101.102.104".parse().unwrap(), identity).await;
    });
    let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut tls = tokio_rustls::TlsConnector::from(client_config(&pin).unwrap())
        .connect(ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()), tcp)
        .await
        .unwrap();
    watch(&s).await;
    let mut byte = [0; 1];
    tokio::time::timeout(Duration::from_secs(15), async {
        // The fake status is Stopped. The real 10-second watcher must tear down the connection.
        let _ = tls.read(&mut byte).await;
        connected.await.unwrap();
    })
    .await
    .unwrap();
    assert_eq!(
        s.remote.data.lock().unwrap().availability(),
        "tailscale_not_connected"
    );
    s.remote.stop().await;
}

#[tokio::test]
async fn pinned_wss_upgrade_uses_existing_auth_and_closes_on_transport_pause() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
    let token = secret();
    {
        let mut d = s.remote.data.lock().unwrap();
        d.config.enabled = true;
        d.devices.push(Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&token),
        });
    }
    let identity = s.remote.data.lock().unwrap().tls.as_ref().unwrap().clone();
    let pin = identity.pin.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = s.clone();
    let serving = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        connection(server, tcp, "100.101.102.104".parse().unwrap(), identity).await;
    });
    let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
    let tls = tokio_rustls::TlsConnector::from(client_config(&pin).unwrap())
        .connect(ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()), tcp)
        .await
        .unwrap();
    let mut request = format!("wss://{address}{PREFIX}/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(request, tls).await.unwrap();
    let first = crate::test_wait::timeout(ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first.to_text().unwrap().contains("\"snapshot\""));
    pause(&s).await;
    let close = crate::test_wait::timeout(ws.next()).await.unwrap();
    assert!(matches!(
        close,
        Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))
    ));
    serving.abort();
}

#[tokio::test]
async fn restart_reissues_certificate_for_existing_key_without_revoking_devices() {
    let dir = temp();
    let s = server(&dir.0);
    ensure_identity(&s).await.unwrap();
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
    {
        let mut d = s.remote.data.lock().unwrap();
        d.config.advertised_address = Some("100.101.102.103".parse().unwrap());
        d.devices.push(Device {
            device_id: uuid(),
            name: "Phone".into(),
            scope: scope(),
            created_at: now_ms(),
            last_seen_at: None,
            revoked_at: None,
            digest: digest(&secret()),
        });
        private_save(&s.remote.dir.join("config.json"), &d.config).unwrap();
        private_save(&s.remote.dir.join("devices.json"), &d.devices).unwrap();
    }
    std::fs::write(s.remote.dir.join("tls-cert.pem"), "damaged").unwrap();
    let restarted = server(&dir.0);
    ensure_identity(&restarted).await.unwrap();
    assert_eq!(
        restarted
            .remote
            .data
            .lock()
            .unwrap()
            .tls
            .as_ref()
            .unwrap()
            .pin,
        pin
    );
    assert!(
        restarted.remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_none()
    );
    std::fs::remove_file(s.remote.dir.join("tls-key.pem")).unwrap();
    let restarted = server(&dir.0);
    assert!(restarted.remote.data.lock().unwrap().tls.is_none());
    ensure_identity(&restarted).await.unwrap();
    assert_ne!(
        restarted
            .remote
            .data
            .lock()
            .unwrap()
            .tls
            .as_ref()
            .unwrap()
            .pin,
        pin
    );
    assert!(
        restarted.remote.data.lock().unwrap().devices[0]
            .revoked_at
            .is_some()
    );
}

#[tokio::test]
async fn one_scan_pairing_over_pinned_tls_opens_wss_and_revocation_closes_it() {
    use super::super::tests::{json_response, local, ready, request};
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

    let dir = temp();
    let s = server(&dir.0);
    ready(&s).await;
    let (status, qr) = local(&s, "POST", "/api/remote/pairings", Some(json!({}))).await;
    assert_eq!(status, 200);
    let identity = s.remote.data.lock().unwrap().tls.as_ref().unwrap().clone();
    let pin = qr["qr"]["tls_spki_sha256"].as_str().unwrap();
    assert_eq!(pin, identity.pin);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = s.clone();
    let serving = tokio::spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (tcp, _) = accepted.unwrap();
                    // Only the admitted peer is synthetic; TLS and HTTP/WSS use the production connection handler.
                    clients.spawn(connection(server.clone(), tcp, "100.101.102.104".parse().unwrap(), identity.clone()));
                }
                _ = clients.join_next(), if !clients.is_empty() => {}
            }
        }
    });
    let tls = tokio_rustls::TlsConnector::from(client_config(pin).unwrap())
        .connect(
            ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()),
            tokio::net::TcpStream::connect(address).await.unwrap(),
        )
        .await
        .unwrap();
    let (mut http, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    let http_task = tokio::spawn(connection);
    let submit = json!({"version":1,"machine_id":qr["qr"]["machine_id"],"secret":qr["qr"]["secret"],"device_name":"Disposable phone"});
    let response = http
        .send_request(request(
            "POST",
            &format!("{PREFIX}/pair"),
            Some(submit.clone()),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let (status, credential) = json_response(response.map(Body::new)).await;
    assert_eq!(status, 200);
    let token = credential["token"].as_str().unwrap();
    let device = credential["device_id"].as_str().unwrap();
    let response = http
        .send_request(request(
            "POST",
            &format!("{PREFIX}/pair"),
            Some(submit),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(json_response(response.map(Body::new)).await.0, 401);
    let response = http
        .send_request(request(
            "GET",
            &format!("{PREFIX}/session"),
            None,
            Some(token),
        ))
        .await
        .unwrap();
    let (status, session) = json_response(response.map(Body::new)).await;
    assert_eq!(status, 200);
    assert_eq!(session["device"]["device_id"], device);
    let id = qr["pairing_id"].as_str().unwrap();
    let (_, status) = local(&s, "GET", &format!("/api/remote/pairings/{id}"), None).await;
    assert_eq!(status["state"], "paired");
    assert_eq!(status["device_id"], device);
    assert_eq!(status["device_name"], "Disposable phone");
    let (_, devices) = local(&s, "GET", "/api/remote/devices", None).await;
    assert_eq!(devices["devices"][0]["device_id"], device);
    let (_, audit) = local(&s, "GET", "/api/remote/audit", None).await;
    assert_eq!(audit["records"][0]["action"], "pair");
    assert_eq!(audit["records"][0]["device_id"], device);
    for path in ["devices.json", "actions.jsonl"] {
        let stored = std::fs::read_to_string(s.remote.dir.join(path)).unwrap();
        assert!(!stored.contains(token));
        assert!(!stored.contains(qr["qr"]["secret"].as_str().unwrap()));
    }
    let tls = tokio_rustls::TlsConnector::from(client_config(pin).unwrap())
        .connect(
            ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()),
            tokio::net::TcpStream::connect(address).await.unwrap(),
        )
        .await
        .unwrap();
    let mut upgrade = format!("wss://{address}{PREFIX}/events")
        .into_client_request()
        .unwrap();
    upgrade
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(upgrade, tls).await.unwrap();
    let first = crate::test_wait::timeout(ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first.to_text().unwrap().contains("\"snapshot\""));
    assert_eq!(
        local(&s, "DELETE", &format!("/api/remote/devices/{device}"), None)
            .await
            .0,
        200
    );
    let close = crate::test_wait::timeout(ws.next()).await.unwrap();
    assert!(matches!(close, Some(Ok(Message::Close(_)))));
    http_task.abort();
    let tls = tokio_rustls::TlsConnector::from(client_config(pin).unwrap())
        .connect(
            ServerName::IpAddress(Ipv4Addr::LOCALHOST.into()),
            tokio::net::TcpStream::connect(address).await.unwrap(),
        )
        .await
        .unwrap();
    let (mut http, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    let http_task = tokio::spawn(connection);
    let response = http
        .send_request(request(
            "GET",
            &format!("{PREFIX}/session"),
            None,
            Some(token),
        ))
        .await
        .unwrap();
    assert_eq!(json_response(response.map(Body::new)).await.0, 401);
    http_task.abort();
    serving.abort();
    s.remote.stop().await;
}
