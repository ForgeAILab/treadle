use anyhow::Result;
use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(super) struct Access {
    pub token: String,
    pub origin: String,
}

pub(super) struct TokenFile(PathBuf);
impl TokenFile {
    pub fn create(path: PathBuf) -> Result<(Self, String)> {
        let mut bytes = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        private_write(&path, token.as_bytes())?;
        Ok((Self(path), token))
    }
}
impl Drop for TokenFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(super) fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!("{}.tmp", crate::sessions::uuid()?));
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(bytes)?;
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

fn matches(candidate: &str, token: &str) -> bool {
    candidate.len() == token.len()
        && candidate
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |difference, (a, b)| difference | (a ^ b))
            == 0
}

pub(super) async fn authorize(
    State(access): State<Access>,
    request: Request,
    next: Next,
) -> Response {
    if let Some(origin) = request.headers().get("origin") {
        if origin.to_str().ok() != Some(access.origin.as_str()) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    // The frozen web bundle contains no project data and must load before JS can
    // attach Authorization. Every API route, including upgrades, is protected.
    let mut negotiated = None;
    if request.uri().path() == "/api"
        || request.uri().path().starts_with("/api/")
        || request.uri().path().starts_with("/p/")
    {
        let bearer = request
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        let websocket = request
            .headers()
            .get("upgrade")
            .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"));
        let protocol = websocket
            .then(|| {
                request
                    .headers()
                    .get("sec-websocket-protocol")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| {
                        v.split(',')
                            .map(str::trim)
                            .find_map(|v| v.strip_prefix("treadle."))
                    })
            })
            .flatten();
        let query = websocket
            .then(|| {
                request
                    .uri()
                    .query()
                    .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("token=")))
            })
            .flatten();
        if ![bearer, protocol, query]
            .into_iter()
            .flatten()
            .any(|candidate| matches(candidate, &access.token))
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        negotiated = protocol.map(|token| format!("treadle.{token}"));
    }
    let mut response = next.run(request).await;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        if let Some(protocol) = negotiated {
            response
                .headers_mut()
                .insert("sec-websocket-protocol", protocol.parse().unwrap());
        }
    }
    response
        .headers_mut()
        .insert("referrer-policy", "no-referrer".parse().unwrap());
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::WebSocketUpgrade, routing::get};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    #[tokio::test]
    async fn tcp_requires_token_and_own_origin_before_http_and_websocket_routes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/api/state", get(|| async { "private" }))
            .route(
                "/api/term",
                get(|ws: WebSocketUpgrade| async { ws.on_upgrade(|_| async {}) }),
            )
            .layer(axum::middleware::from_fn_with_state(
                Access {
                    token: "a1b2".into(),
                    origin: origin.clone(),
                },
                authorize,
            ));
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let client = reqwest::Client::new();
        for (token, origin_header, expected) in [
            (None, None, 401),
            (Some("wrong"), None, 401),
            (Some("a1b2"), Some("https://evil.example"), 403),
            (Some("a1b2"), Some(origin.as_str()), 200),
            (Some("a1b2"), None, 200),
        ] {
            let mut request = client.get(format!("{origin}/api/state"));
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            if let Some(origin) = origin_header {
                request = request.header("Origin", origin);
            }
            assert_eq!(request.send().await.unwrap().status().as_u16(), expected);
        }
        for (token, origin_header, expected) in [
            (None, None, 401),
            (Some("wrong"), None, 401),
            (Some("a1b2"), Some("https://evil.example"), 403),
            (Some("a1b2"), Some(origin.as_str()), 101),
            (Some("a1b2"), None, 101),
        ] {
            let mut request = format!("{}/api/term", origin.replacen("http", "ws", 1))
                .into_client_request()
                .unwrap();
            if let Some(token) = token {
                request.headers_mut().insert(
                    "Sec-WebSocket-Protocol",
                    format!("treadle.{token}").parse().unwrap(),
                );
            }
            if let Some(origin) = origin_header {
                request
                    .headers_mut()
                    .insert("Origin", origin.parse().unwrap());
            }
            let status = match tokio_tungstenite::connect_async(request).await {
                Ok((_, response)) => response.status().as_u16(),
                Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                    response.status().as_u16()
                }
                Err(error) => panic!("{error}"),
            };
            assert_eq!(status, expected);
        }
        let url = format!("{}/api/term?token=a1b2", origin.replacen("http", "ws", 1));
        assert!(tokio_tungstenite::connect_async(url).await.is_ok());
        server.abort();
        let _ = server.await;
    }
}
