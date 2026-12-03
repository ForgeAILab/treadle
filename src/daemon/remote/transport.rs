use super::*;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256, PublicKeyData};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use x509_parser::prelude::FromDer;

#[derive(Clone)]
pub(super) struct Identity {
    pub pin: String,
    config: Arc<rustls::ServerConfig>,
}
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
pub(super) fn spki_pin(cert: &[u8]) -> Result<String> {
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(cert)
        .map_err(|_| anyhow::anyhow!("Invalid TLS certificate"))?;
    Ok(URL_SAFE_NO_PAD.encode(Sha256::digest(cert.public_key().raw)))
}
impl Identity {
    fn from_pem(key: &str, cert: &str) -> Result<Self> {
        let key = KeyPair::from_pem(key)?;
        anyhow::ensure!(
            key.algorithm() == &PKCS_ECDSA_P256_SHA256,
            "TLS key must be P-256"
        );
        let cert = rustls_pemfile::certs(&mut cert.as_bytes())
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing TLS certificate"))??;
        let pin = spki_pin(cert.as_ref())?;
        anyhow::ensure!(
            pin == URL_SAFE_NO_PAD.encode(Sha256::digest(key.subject_public_key_info())),
            "TLS key mismatch"
        );
        let key = PrivateKeyDer::Pkcs8(key.serialize_der().into());
        let mut config = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            pin,
            config: Arc::new(config),
        })
    }
    pub fn read(dir: &Path) -> Result<Self> {
        Self::from_pem(
            &std::fs::read_to_string(dir.join("tls-key.pem"))?,
            &std::fs::read_to_string(dir.join("tls-cert.pem"))?,
        )
    }
    fn prepare(dir: &Path) -> Result<(Self, Vec<(PathBuf, Vec<u8>)>, bool)> {
        let old_key = std::fs::read_to_string(dir.join("tls-key.pem")).ok();
        let key = old_key
            .as_deref()
            .and_then(|pem| KeyPair::from_pem(pem).ok())
            .filter(|key| key.algorithm() == &PKCS_ECDSA_P256_SHA256);
        if key.is_some() {
            if let Ok(identity) = Self::read(dir) {
                for file in ["tls-key.pem", "tls-cert.pem"] {
                    std::fs::set_permissions(
                        dir.join(file),
                        std::fs::Permissions::from_mode(0o600),
                    )?;
                }
                return Ok((identity, Vec::new(), false));
            }
        }
        // A damaged certificate can be reissued without changing the public key.
        let key_replaced = key.is_none();
        let key = match key {
            Some(key) => key,
            None => KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?,
        };
        let mut params = CertificateParams::default();
        params.not_after =
            rcgen::date_time_ymd(9999, 12, 31) + std::time::Duration::from_secs(86399);
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "Treadle Remote");
        let cert = params.self_signed(&key)?.pem();
        let key = key.serialize_pem();
        let identity = Self::from_pem(&key, &cert)?;
        Ok((
            identity,
            vec![
                (dir.join("tls-key.pem"), key.into_bytes()),
                (dir.join("tls-cert.pem"), cert.into_bytes()),
            ],
            key_replaced,
        ))
    }
}

// Stage every write before replacing any file. Restore earlier files if a rename fails.
pub(super) fn save_files(files: Vec<(PathBuf, Vec<u8>)>) -> Result<()> {
    let mut staged = Vec::new();
    let result = (|| -> Result<()> {
        for (path, bytes) in files {
            let old = match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            let temp = path.with_extension(format!("{}.pending", uuid()));
            tcp::private_write(&temp, &bytes)?;
            staged.push((path, temp, old));
        }
        for (done, (path, temp, _)) in staged.iter().enumerate() {
            if let Err(e) = std::fs::rename(temp, path) {
                for (path, _, old) in &staged[..done] {
                    if let Some(old) = old {
                        let _ = tcp::private_write(path, old);
                    } else {
                        let _ = std::fs::remove_file(path);
                    }
                }
                return Err(e.into());
            }
        }
        Ok(())
    })();
    for (_, temp, _) in staged {
        let _ = std::fs::remove_file(temp);
    }
    result
}

pub(super) fn tailnet_peer(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if u32::from(ip) & 0xffc0_0000 == 0x6440_0000)
}
fn usable(ip: Ipv4Addr) -> bool {
    let n = u32::from(ip);
    tailnet_peer(ip.into())
        && n & 0xffff_ff00 != 0x6464_0000
        && n & 0xffff_ff00 != 0x6464_6400
        && n & 0xffff_fe00 != 0x6473_5c00
}
pub(super) fn status_address(status: &Value) -> Option<Ipv4Addr> {
    if status["BackendState"] != "Running" {
        return None;
    }
    status["Self"]["TailscaleIPs"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str()?.parse::<Ipv4Addr>().ok())
        .find(|ip| usable(*ip))
}
fn executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
pub(super) fn find_cli(path: Option<std::ffi::OsString>, fallbacks: &[PathBuf]) -> Option<PathBuf> {
    path.into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|p| p.join("tailscale"))
        .chain(fallbacks.iter().cloned())
        .find(|p| executable(p))
}
async fn address(gateway: &Gateway) -> Option<Ipv4Addr> {
    #[cfg(test)]
    if let Some(status) = gateway.status.lock().unwrap().as_ref() {
        return status_address(status);
    }
    let _ = gateway;
    let cli = find_cli(
        std::env::var_os("PATH"),
        &[
            "/opt/homebrew/bin/tailscale".into(),
            "/usr/local/bin/tailscale".into(),
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale".into(),
        ],
    )?;
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::process::Command::new(cli)
            .args(["status", "--json"])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    status_address(&serde_json::from_slice::<Value>(&output.stdout).ok()?)
}
pub(super) async fn pause(server: &Machine) {
    server.remote.stop_listener().await;
    {
        let mut d = server.remote.data.lock().unwrap();
        d.invalidate();
        d.listener = "off";
        d.address = None;
        if !d
            .error
            .as_deref()
            .is_some_and(|error| error.ends_with("Pair iPhones again."))
        {
            d.error = None;
        }
    }
    terminal::release_all(server).await;
}
pub(super) fn revoke(server: &Machine, message: Option<&str>) -> Result<()> {
    let mut d = server.remote.data.lock().unwrap();
    let mut devices = d.devices.clone();
    for device in &mut devices {
        device.revoked_at.get_or_insert(now_ms());
    }
    private_save(&server.remote.dir.join("devices.json"), &devices)?;
    d.devices = devices;
    d.invalidate();
    d.error = message.map(str::to_owned);
    Ok(())
}
pub(super) async fn ensure_identity(server: &Machine) -> Result<()> {
    let cfg = server.remote.data.lock().unwrap().config.clone();
    // Listener startup also repairs a missing key, including when the daemon restarted.
    configure(server, cfg, true).await
}
pub(super) async fn configure(server: &Machine, cfg: Config, prepare_key: bool) -> Result<()> {
    let (identity, mut files, key_replaced) = if prepare_key {
        let (identity, files, key_replaced) = Identity::prepare(&server.remote.dir)?;
        (Some(identity), files, key_replaced)
    } else {
        (
            server.remote.data.lock().unwrap().tls.clone(),
            Vec::new(),
            false,
        )
    };
    let must_pause = {
        let mut d = server.remote.data.lock().unwrap();
        let key_changed = identity.as_ref().is_some_and(|identity| match &d.tls {
            Some(old) => old.pin != identity.pin,
            None => {
                key_replaced
                    && (d.config.advertised_address.is_some()
                        || !d.devices.is_empty()
                        || server.remote.dir.join("tls-cert.pem").exists())
            }
        });
        let port_changed = d.config.port != cfg.port;
        let changed = key_changed || port_changed || d.config.enabled != cfg.enabled;
        let mut devices = d.devices.clone();
        if key_changed || port_changed {
            for device in &mut devices {
                device.revoked_at.get_or_insert(now_ms());
            }
            files.push((
                server.remote.dir.join("devices.json"),
                serde_json::to_vec(&devices)?,
            ));
        }
        files.push((
            server.remote.dir.join("config.json"),
            serde_json::to_vec(&cfg)?,
        ));
        save_files(files)?;
        d.config = cfg;
        d.devices = devices;
        d.tls = identity;
        if changed {
            d.invalidate();
            d.address = None;
            d.listener = "off";
            d.error = if key_changed {
                Some("TLS key changed. Pair iPhones again.".into())
            } else {
                None
            };
        }
        changed
    };
    if must_pause {
        pause(server).await;
    }
    Ok(())
}
pub(super) async fn refresh(server: &Machine) -> Result<()> {
    if !server.remote.data.lock().unwrap().config.enabled {
        return Ok(());
    }
    apply_address(server, address(&server.remote).await).await
}
pub(super) async fn apply_address(server: &Machine, address: Option<Ipv4Addr>) -> Result<()> {
    let (cfg, current, listening) = {
        let d = server.remote.data.lock().unwrap();
        (d.config.clone(), d.address, d.listener == "listening")
    };
    if !cfg.enabled {
        return Ok(());
    }
    if address == current && listening {
        return Ok(());
    }
    pause(server).await;
    let Some(address) = address.filter(|ip| usable(*ip)) else {
        return Ok(());
    };
    ensure_identity(server).await?;
    if cfg
        .advertised_address
        .is_some_and(|previous| previous != address)
    {
        revoke(
            server,
            Some("Tailscale address changed. Pair iPhones again."),
        )?;
    }
    let listener = tokio::net::TcpListener::bind(SocketAddr::from((address, cfg.port))).await;
    let mut cfg = cfg;
    if listener.is_ok() {
        cfg.advertised_address = Some(address);
        private_save(&server.remote.dir.join("config.json"), &cfg)?;
    }
    let identity = {
        let mut d = server.remote.data.lock().unwrap();
        d.config = cfg;
        d.address = Some(address);
        d.listener = if listener.is_ok() {
            "listening"
        } else {
            "failed"
        };
        if listener.is_err()
            && !d
                .error
                .as_deref()
                .is_some_and(|error| error.ends_with("Pair iPhones again."))
        {
            d.error = Some("Remote listener bind failed".into());
        }
        d.tls.as_ref().unwrap().clone()
    };
    if let Ok(listener) = listener {
        server
            .remote
            .shutting
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let server = server.clone();
        let gateway = server.remote.clone();
        *gateway.listener.lock().await = Some(tokio::spawn(listen(server, listener, identity)));
    }
    Ok(())
}
pub(super) async fn watch(server: &Machine) {
    let mut monitor = server.remote.monitor.lock().await;
    if monitor.is_some() || !server.remote.data.lock().unwrap().config.enabled {
        return;
    }
    let weak = Arc::downgrade(server);
    *monitor = Some(tokio::spawn(async move {
        let mut poll = tokio::time::interval(Duration::from_secs(10));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        poll.tick().await;
        loop {
            poll.tick().await;
            let Some(server) = weak.upgrade() else {
                break;
            };
            let _guard = server.remote.changing.lock().await;
            if let Err(e) = refresh(&server).await {
                pause(&server).await;
                server.remote.data.lock().unwrap().error = Some(e.to_string());
            }
        }
    }));
}
async fn listen(server: Machine, listener: tokio::net::TcpListener, identity: Identity) {
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, peer)) = accepted else { break; };
                if !tailnet_peer(peer.ip()) { drop(stream); continue; }
                connections.spawn(connection(server.clone(), stream, peer.ip(), identity.clone()));
            }
            _ = connections.join_next(), if !connections.is_empty() => {}
        }
    }
    server
        .remote
        .shutting
        .store(true, std::sync::atomic::Ordering::SeqCst);
    server.remote.disconnect();
    {
        let mut d = server.remote.data.lock().unwrap();
        d.invalidate();
        d.listener = "failed";
        d.error = Some("Remote listener accept failed".into());
    }
    terminal::release_all(&server).await;
}
pub(super) async fn connection(
    server: Machine,
    stream: tokio::net::TcpStream,
    peer: IpAddr,
    identity: Identity,
) {
    if !tailnet_peer(peer) {
        return;
    }
    let mut generation = server.remote.generation.subscribe();
    let run = async {
        let Ok(Ok(tls)) = tokio::time::timeout(
            Duration::from_secs(5),
            tokio_rustls::TlsAcceptor::from(identity.config).accept(stream),
        )
        .await
        else {
            return;
        };
        let router = Router::new().fallback(remote).with_state(server);
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(tls), TowerToHyperService::new(router))
            .with_upgrades()
            .await;
    };
    tokio::select! { _ = run => {}, _ = generation.changed() => {} }
}

#[derive(Debug)]
struct PinVerifier(String);
impl rustls::client::danger::ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if spki_pin(cert.as_ref()).is_ok_and(|pin| equal(&pin, &self.0)) {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("TLS identity mismatch".into()))
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
pub(super) fn client_config(pin: &str) -> Result<Arc<rustls::ClientConfig>> {
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinVerifier(pin.into())))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}
pub(super) async fn https_probe(origin: &str, pin: &str, bearer: &str) -> Option<Value> {
    tokio::time::timeout(Duration::from_secs(6), async {
        let url = reqwest::Url::parse(origin).ok()?;
        if url.scheme() != "https" {
            return None;
        }
        let ip: Ipv4Addr = url.host_str()?.parse().ok()?;
        let port = url.port_or_known_default()?;
        let tcp = tokio::net::TcpStream::connect((ip, port)).await.ok()?;
        let tls = tokio_rustls::TlsConnector::from(client_config(pin).ok()?)
            .connect(ServerName::IpAddress(ip.into()), tcp)
            .await
            .ok()?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .ok()?;
        let request = axum::http::Request::builder()
            .uri(format!("{PREFIX}/probe"))
            .header("host", format!("{ip}:{port}"))
            .header("authorization", format!("Bearer {bearer}"))
            .body(Body::empty())
            .ok()?;
        let exchange = async {
            let response = sender.send_request(request).await.ok()?;
            if response.status() != StatusCode::OK {
                return None;
            }
            let bytes = to_bytes(Body::new(response.into_body()), 1024).await.ok()?;
            serde_json::from_slice(&bytes).ok()
        };
        tokio::pin!(connection);
        tokio::select! { result = exchange => result, _ = &mut connection => None }
    })
    .await
    .ok()?
}

#[cfg(test)]
mod tests;
