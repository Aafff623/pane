//! Optional end-to-end encrypted cloud sync (WebDAV / S3-compatible).
//!
//! Reuses `crate::backup` (Argon2id + AES-256-GCM envelope) verbatim: only
//! ciphertext ever leaves this machine, and Pane operates ZERO servers.
//! Disabled by default; users supply their own WebDAV or S3-compatible
//! endpoint and credentials (stored in the OS credential vault, never in
//! config.json). The encryption passphrase is never persisted.

use hmac::{Hmac, Mac};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use crate::backup::{self, BackupPreview, BackupSecrets, Selection};

const SYNC_TIMEOUT: Duration = Duration::from_secs(30);
const VAULT_SECRET_KEY: &str = "cloudsync:secret";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncBackend {
    Webdav,
    S3,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncConfig {
    pub enabled: bool,
    pub backend: SyncBackend,
    pub endpoint: String,
    pub remote_path: String,
    /// WebDAV username or S3 Access Key ID.
    pub username: String,
    /// S3 bucket (ignored for WebDAV).
    #[serde(default)]
    pub bucket: String,
    /// S3 region (default `us-east-1`).
    #[serde(default)]
    pub region: String,
}

impl Default for CloudSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            backend: SyncBackend::Webdav,
            endpoint: String::new(),
            remote_path: "pane-backup.pane.enc".to_string(),
            username: String::new(),
            bucket: String::new(),
            region: "us-east-1".to_string(),
        }
    }
}

fn is_loopback(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if bare.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = bare.parse::<Ipv4Addr>() {
        return ip.is_loopback();
    }
    if let Ok(ip) = bare.parse::<Ipv6Addr>() {
        return ip.is_loopback();
    }
    false
}

/// Validates sync endpoint URL: HTTPS required for remote hosts; plain HTTP
/// allowed only on loopback for local tests / local WebDAV servers.
pub fn validate_endpoint(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Sync endpoint URL is required.".into());
    }
    let url = Url::parse(trimmed).map_err(|_| "Invalid sync endpoint URL.".to_string())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Sync URL must not embed credentials.".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("Sync URL must not include a query or fragment.".into());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "Sync URL is missing a host.".to_string())?;
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback(host) => Ok(url),
        "http" => Err("Sync URL must use https:// (plain HTTP is allowed only on loopback).".into()),
        _ => Err("Sync URL must use https://.".into()),
    }
}

fn normalized_remote_key(remote_path: &str) -> Result<String, String> {
    let cleaned = remote_path.trim().trim_start_matches('/');
    if cleaned.is_empty() {
        return Err("Remote path is required.".into());
    }
    if cleaned.contains("..") || cleaned.contains('\\') || cleaned.contains('\0') {
        return Err("Remote path must not contain '..' or backslashes.".into());
    }
    Ok(cleaned.to_string())
}

fn webdav_object_url(cfg: &CloudSyncConfig) -> Result<String, String> {
    let base = validate_endpoint(&cfg.endpoint)?;
    let key = normalized_remote_key(&cfg.remote_path)?;
    Ok(format!("{}/{key}", base.as_str().trim_end_matches('/')))
}

fn s3_object_url(cfg: &CloudSyncConfig) -> Result<(Url, String, String), String> {
    let base = validate_endpoint(&cfg.endpoint)?;
    let bucket = cfg.bucket.trim();
    if bucket.is_empty() {
        return Err("S3 bucket name is required.".into());
    }
    let key = normalized_remote_key(&cfg.remote_path)?;
    let region = if cfg.region.trim().is_empty() {
        "us-east-1"
    } else {
        cfg.region.trim()
    };
    let full = format!("{}/{bucket}/{key}", base.as_str().trim_end_matches('/'));
    let parsed = Url::parse(&full).map_err(|_| "Invalid S3 object URL.".to_string())?;
    Ok((parsed, region.to_string(), format!("/{bucket}/{key}")))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac key");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// Standard AWS SigV4 headers for S3-compatible PUT/GET/HEAD.
pub fn s3_sigv4_headers(
    method: &str,
    host: &str,
    canonical_uri: &str,
    region: &str,
    access_key: &str,
    secret_key: &str,
    body: &[u8],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<(String, String)> {
    let x_amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let short_date = now.format("%Y%m%d").to_string();
    let payload_hash = sha256_hex(body);

    let canonical_headers = format!(
        "host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{x_amz_date}\n"
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{short_date}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{x_amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), short_date.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature: String = hmac_sha256(&k_signing, string_to_sign.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    vec![
        ("x-amz-date".into(), x_amz_date),
        ("x-amz-content-sha256".into(), payload_hash),
        ("Authorization".into(), auth),
    ]
}

fn resolve_secret(provided: Option<&str>) -> Result<String, String> {
    if let Some(s) = provided.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(s.to_string());
    }
    match crate::secretstore::get(VAULT_SECRET_KEY) {
        crate::secretstore::Secret::Found(s) if !s.trim().is_empty() => Ok(s),
        _ => Err("Sync secret/password is not set.".into()),
    }
}

pub fn save_secret(secret: &str) -> Result<(), String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        crate::secretstore::remove(VAULT_SECRET_KEY);
        return Ok(());
    }
    crate::secretstore::put(VAULT_SECRET_KEY, trimmed)
}

async fn upload_bytes(cfg: &CloudSyncConfig, secret: &str, bytes: Vec<u8>) -> Result<(), String> {
    let client = crate::providers::http();
    let resp = match cfg.backend {
        SyncBackend::Webdav => {
            let url = webdav_object_url(cfg)?;
            let mut req = client
                .put(url)
                .header("Content-Type", "application/octet-stream")
                .body(bytes)
                .timeout(SYNC_TIMEOUT);
            if !cfg.username.trim().is_empty() {
                req = req.basic_auth(cfg.username.trim(), Some(secret));
            }
            req.send().await.map_err(|e| crate::providers::error_chain(&e))?
        }
        SyncBackend::S3 => {
            let (url, region, uri) = s3_object_url(cfg)?;
            let host = match url.port() {
                Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
                None => url.host_str().unwrap_or_default().to_string(),
            };
            let mut req = client
                .put(url)
                .header("Content-Type", "application/octet-stream")
                .timeout(SYNC_TIMEOUT);
            for (k, v) in s3_sigv4_headers(
                "PUT",
                &host,
                &uri,
                &region,
                cfg.username.trim(),
                secret,
                &bytes,
                chrono::Utc::now(),
            ) {
                req = req.header(k, v);
            }
            req.body(bytes)
                .send()
                .await
                .map_err(|e| crate::providers::error_chain(&e))?
        }
    };
    if !resp.status().is_success() {
        return Err(format!("Cloud sync upload failed: HTTP {}", resp.status().as_u16()));
    }
    Ok(())
}

async fn download_bytes(cfg: &CloudSyncConfig, secret: &str) -> Result<Vec<u8>, String> {
    let client = crate::providers::http();
    let resp = match cfg.backend {
        SyncBackend::Webdav => {
            let url = webdav_object_url(cfg)?;
            let mut req = client.get(url).timeout(SYNC_TIMEOUT);
            if !cfg.username.trim().is_empty() {
                req = req.basic_auth(cfg.username.trim(), Some(secret));
            }
            req.send().await.map_err(|e| crate::providers::error_chain(&e))?
        }
        SyncBackend::S3 => {
            let (url, region, uri) = s3_object_url(cfg)?;
            let host = match url.port() {
                Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
                None => url.host_str().unwrap_or_default().to_string(),
            };
            let mut req = client.get(url).timeout(SYNC_TIMEOUT);
            for (k, v) in s3_sigv4_headers(
                "GET",
                &host,
                &uri,
                &region,
                cfg.username.trim(),
                secret,
                b"",
                chrono::Utc::now(),
            ) {
                req = req.header(k, v);
            }
            req.send().await.map_err(|e| crate::providers::error_chain(&e))?
        }
    };
    if !resp.status().is_success() {
        return Err(format!("Cloud sync download failed: HTTP {}", resp.status().as_u16()));
    }
    if resp
        .content_length()
        .is_some_and(|n| n > backup::MAX_BACKUP_BYTES as u64)
    {
        return Err("Remote sync artifact exceeds size limit.".into());
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| crate::providers::error_chain(&e))?;
    if bytes.len() > backup::MAX_BACKUP_BYTES {
        return Err("Remote sync artifact exceeds size limit.".into());
    }
    Ok(bytes.to_vec())
}

/// Tests remote connectivity (HEAD/GET without modifying remote data).
pub async fn test_connection(cfg: &CloudSyncConfig, secret: Option<&str>) -> Result<String, String> {
    let secret = resolve_secret(secret)?;
    let client = crate::providers::http();
    let resp = match cfg.backend {
        SyncBackend::Webdav => {
            let url = webdav_object_url(cfg)?;
            let mut req = client.head(url).timeout(SYNC_TIMEOUT);
            if !cfg.username.trim().is_empty() {
                req = req.basic_auth(cfg.username.trim(), Some(&secret));
            }
            req.send().await.map_err(|e| crate::providers::error_chain(&e))?
        }
        SyncBackend::S3 => {
            let (url, region, uri) = s3_object_url(cfg)?;
            let host = match url.port() {
                Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
                None => url.host_str().unwrap_or_default().to_string(),
            };
            let mut req = client.head(url).timeout(SYNC_TIMEOUT);
            for (k, v) in s3_sigv4_headers(
                "HEAD",
                &host,
                &uri,
                &region,
                cfg.username.trim(),
                &secret,
                b"",
                chrono::Utc::now(),
            ) {
                req = req.header(k, v);
            }
            req.send().await.map_err(|e| crate::providers::error_chain(&e))?
        }
    };
    let status = resp.status().as_u16();
    if status < 300 || status == 404 {
        Ok(if status == 404 {
            "Connected (remote backup file does not exist yet).".into()
        } else {
            "Connected (remote encrypted backup found).".into()
        })
    } else {
        Err(format!("Cloud sync check failed: HTTP {status}"))
    }
}

/// Uploads an already-sealed Argon2id + AES-256-GCM backup blob.
pub async fn upload_encrypted(
    cfg: &CloudSyncConfig,
    secret: Option<&str>,
    sealed: Vec<u8>,
) -> Result<usize, String> {
    if !cfg.enabled {
        return Err("Cloud sync is disabled.".into());
    }
    let secret = resolve_secret(secret)?;
    let len = sealed.len();
    upload_bytes(cfg, &secret, sealed).await?;
    Ok(len)
}

/// Seals a local backup with Argon2id + AES-256-GCM and uploads ciphertext.
#[cfg(test)]
pub async fn push_encrypted(
    base: &Path,
    settings_map: BTreeMap<String, Value>,
    secrets: &dyn BackupSecrets,
    cfg: &CloudSyncConfig,
    secret: Option<&str>,
    passphrase: &str,
    selection: Selection,
) -> Result<usize, String> {
    if !cfg.enabled {
        return Err("Cloud sync is disabled.".into());
    }
    if passphrase.len() < 8 {
        return Err("Encryption passphrase must be at least 8 characters.".into());
    }
    let sealed = backup::export_with_password(base, settings_map, selection, secrets, passphrase)?;
    upload_encrypted(cfg, secret, sealed).await
}

/// Downloads ciphertext, decrypts locally with `passphrase`, and previews it
/// against `base` without overwriting anything automatically.
pub async fn pull_and_preview(
    base: &Path,
    cfg: &CloudSyncConfig,
    secret: Option<&str>,
    passphrase: &str,
    selection: Selection,
) -> Result<BackupPreview, String> {
    if !cfg.enabled {
        return Err("Cloud sync is disabled.".into());
    }
    let secret = resolve_secret(secret)?;
    let ciphertext = download_bytes(cfg, &secret).await?;
    backup::preview(base, &ciphertext, passphrase, selection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validation_enforces_https_except_loopback() {
        assert!(validate_endpoint("https://dav.example.com/pane").is_ok());
        assert!(validate_endpoint("http://127.0.0.1:8080/dav").is_ok());
        assert!(validate_endpoint("http://localhost:9000").is_ok());
        assert!(validate_endpoint("http://dav.example.com/pane").is_err());
        assert!(validate_endpoint("https://user:pass@dav.example.com").is_err());
        assert!(validate_endpoint("https://dav.example.com?token=1").is_err());
        assert!(normalized_remote_key("../escape").is_err());
        assert!(normalized_remote_key("backups/pane.enc").is_ok());
    }

    #[test]
    fn s3_sigv4_headers_follow_aws_canonical_contract() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-22T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let headers = s3_sigv4_headers(
            "PUT",
            "s3.example.com",
            "/pane-bucket/backup.enc",
            "us-east-1",
            "AKTEST",
            "SKTEST",
            b"ciphertext",
            now,
        );
        let get = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
                .unwrap()
        };
        assert_eq!(get("x-amz-date"), "20261222T000000Z");
        assert!(get("Authorization").starts_with("AWS4-HMAC-SHA256 Credential=AKTEST/20261222/us-east-1/s3/aws4_request"));
        assert!(get("Authorization").contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date"));
    }

    #[tokio::test]
    async fn webdav_push_and_pull_roundtrip_sends_only_backup_ciphertext() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        struct MemSecrets;
        impl BackupSecrets for MemSecrets {
            fn get(&self, _key: &str) -> Result<Option<String>, String> { Ok(None) }
            fn put(&mut self, _key: &str, _value: &str) -> Result<(), String> { Ok(()) }
            fn remove(&mut self, _key: &str) {}
        }

        let dir = std::env::temp_dir().join(format!("pane-cloud-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), r#"{"refreshMinutes":5}"#).unwrap();

        let stored: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stored_srv = stored.clone();
        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut tmp).await.unwrap();
                    if n == 0 { break; }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if buf.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let head = String::from_utf8_lossy(&buf[..header_end.unwrap_or(buf.len())]).to_string();
                if head.starts_with("PUT ") {
                    let body = buf[header_end.unwrap()..].to_vec();
                    *stored_srv.lock().unwrap() = body;
                    let _ = stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                } else {
                    let body = stored_srv.lock().unwrap().clone();
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                }
            }
        });

        let cfg = CloudSyncConfig {
            enabled: true,
            backend: SyncBackend::Webdav,
            endpoint: format!("http://{addr}/dav"),
            remote_path: "pane.enc".into(),
            username: "u".into(),
            bucket: String::new(),
            region: String::new(),
        };
        let mut settings_map = BTreeMap::new();
        settings_map.insert("refreshMinutes".into(), Value::from(5));
        let pushed = push_encrypted(
            &dir,
            settings_map,
            &MemSecrets,
            &cfg,
            Some("test-pass"),
            "strong-e2e-passphrase",
            Selection { accounts: false, keys: false, settings: true },
        )
        .await
        .expect("push");
        assert!(pushed > 0);
        // Plaintext config values never appear in the uploaded ciphertext.
        let blob = stored.lock().unwrap().clone();
        assert!(!String::from_utf8_lossy(&blob).contains("refreshMinutes"));

        let preview = pull_and_preview(
            &dir,
            &cfg,
            Some("test-pass"),
            "strong-e2e-passphrase",
            Selection { accounts: false, keys: false, settings: true },
        )
        .await
        .expect("pull preview");
        assert!(preview.created_at > 0);

        let _ = srv.await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
