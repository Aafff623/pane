use std::{
    collections::HashMap,
    net::IpAddr,
    net::{SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use http_body_util::Full;
use hyper::{
    body::{Bytes, Incoming},
    header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST as HOST_HEADER, ORIGIN},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet, time::timeout};
use tokio_rustls::{
    rustls::{
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
        ServerConfig,
    },
    TlsAcceptor,
};

use super::protocol::{self, HOST, INVITE_PATH, LIMITS_PATH, MAX_BYTES};

#[derive(Serialize, Deserialize)]
pub struct Identity {
    pub certificate: String,
    key: String,
}

impl Identity {
    pub fn generate() -> Result<Self, String> {
        let identity = rcgen::generate_simple_self_signed(vec![HOST.into()])
            .map_err(|_| "share_certificate_failed")?;
        Ok(Self {
            certificate: URL_SAFE_NO_PAD.encode(identity.cert.der()),
            key: URL_SAFE_NO_PAD.encode(identity.key_pair.serialize_der()),
        })
    }

    pub fn acceptor(&self) -> Result<TlsAcceptor, String> {
        let certificate = URL_SAFE_NO_PAD
            .decode(&self.certificate)
            .map_err(|_| "share_certificate_invalid")?;
        let key = URL_SAFE_NO_PAD
            .decode(&self.key)
            .map_err(|_| "share_certificate_invalid")?;
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| "share_tls_unsupported")?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(certificate)],
                PrivatePkcs8KeyDer::from(key).into(),
            )
            .map_err(|_| "share_certificate_invalid")?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

#[derive(Clone, Copy)]
pub enum Route {
    Pair,
    Limits,
}

pub type Handle = Arc<dyn Fn(Route, String) -> (StatusCode, Value) + Send + Sync>;

fn reply(status: StatusCode, payload: Value) -> Response<Full<Bytes>> {
    let body = serde_json::to_vec(&payload).unwrap_or_default();
    let (status, body) = if body.len() <= MAX_BYTES {
        (status, body)
    } else {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            br#"{"code":"share_payload_too_large"}"#.to_vec(),
        )
    };
    let mut response = Response::new(Full::new(Bytes::from(body)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/json"),
    );
    headers.insert(
        CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    response
}

const MAX_HEADER_BYTES: usize = 8 * 1024;

fn request(request: Request<Incoming>, host: &str, handle: &Handle) -> Response<Full<Bytes>> {
    let header_bytes: usize = request
        .headers()
        .iter()
        .map(|(name, value)| name.as_str().len() + value.len())
        .sum();
    if header_bytes > MAX_HEADER_BYTES {
        return reply(
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            json!({"code":"share_headers_too_large"}),
        );
    }
    if request.headers().contains_key(ORIGIN)
        || request
            .headers()
            .get(HOST_HEADER)
            .and_then(|value| value.to_str().ok())
            != Some(host)
        || request
            .headers()
            .contains_key(hyper::header::TRANSFER_ENCODING)
        || request
            .headers()
            .get(hyper::header::CONTENT_LENGTH)
            .is_some_and(|value| value != "0")
    {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"code":"invalid_share_request"}),
        );
    }
    let route = match (
        request.method(),
        request.uri().path_and_query().map(|value| value.as_str()),
    ) {
        (&Method::POST, Some(INVITE_PATH)) => Route::Pair,
        (&Method::GET, Some(LIMITS_PATH)) => Route::Limits,
        _ => {
            return reply(
                StatusCode::NOT_FOUND,
                json!({"code":"share_route_not_found"}),
            )
        }
    };
    let Some(secret) = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| protocol::valid_secret(value))
    else {
        return reply(
            StatusCode::UNAUTHORIZED,
            json!({"code":"share_unauthorized"}),
        );
    };
    let (status, body) = handle(route, secret.to_string());
    reply(status, body)
}

pub(crate) async fn serve(
    listener: TcpListener,
    port: u16,
    acceptor: TlsAcceptor,
    handle: Handle,
    allowed: fn(SocketAddr) -> bool,
) {
    let permits = Arc::new(Semaphore::new(8));
    let host = Arc::new(if port == 443 {
        HOST.into()
    } else {
        format!("{HOST}:{port}")
    });
    let mut connections = JoinSet::new();
    let mut peers = HashMap::<IpAddr, (tokio::time::Instant, u8)>::new();
    loop {
        tokio::select! {
            result = listener.accept() => {
                let Ok((stream, peer)) = result else { break };
                if !allowed(peer) { continue; }
                let now = tokio::time::Instant::now();
                peers.retain(|_, (started, _)| now.duration_since(*started) < Duration::from_secs(10));
                if peers.len() >= 128 && !peers.contains_key(&peer.ip()) { continue; }
                let (_, count) = peers.entry(peer.ip()).or_insert((now, 0));
                if *count >= 24 { continue; }
                *count += 1;
                let Ok(permit) = permits.clone().try_acquire_owned() else { continue };
                let (acceptor, handle, host) = (acceptor.clone(), handle.clone(), host.clone());
                connections.spawn(async move {
                    let _permit = permit;
                    let _ = timeout(Duration::from_secs(5), async {
                        let Ok(stream) = acceptor.accept(stream).await else { return; };
                        let services = service_fn(|incoming| async {
                            Ok::<_, std::convert::Infallible>(request(incoming, &host, &handle))
                        });
                        let _ = http1::Builder::new().keep_alive(false).max_buf_size(16384)
                            .serve_connection(TokioIo::new(stream), services).await;
                    }).await;
                });
            }
            _ = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

#[cfg(test)]
pub(super) async fn test_request(
    request: Request<Incoming>,
    host: &str,
    handle: &Handle,
) -> Response<Full<Bytes>> {
    super::transport::request(request, host, handle)
}

pub fn client(address: SocketAddrV4, certificate: &str) -> Result<reqwest::Client, String> {
    if certificate.len() > 8192 {
        return Err("share_certificate_invalid".into());
    }
    let der = URL_SAFE_NO_PAD
        .decode(certificate)
        .map_err(|_| "share_certificate_invalid")?;
    let certificate =
        reqwest::Certificate::from_der(&der).map_err(|_| "share_certificate_invalid")?;
    reqwest::Client::builder()
        .https_only(true)
        .http1_only()
        .pool_max_idle_per_host(0)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .tls_built_in_root_certs(false)
        .add_root_certificate(certificate)
        .resolve(HOST, SocketAddr::V4(address))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| "share_tls_unavailable".into())
}

pub async fn read_body(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BYTES as u64)
    {
        return Err("share_payload_too_large".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "share_read_failed")? {
        if body.len().saturating_add(chunk.len()) > MAX_BYTES {
            return Err("share_payload_too_large".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
