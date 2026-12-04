//! RTK release checks and explicit upgrades.
//!
//! Pane only changes an RTK binary through a package manager it can prove
//! owns that binary. Today that is winget's exact `rtk-ai.rtk` package.
//! Cargo, Scoop, Homebrew and Chocolatey installs are detected and reported,
//! but Pane never replaces those binaries itself.
//!
//! Release checks are cached (six hours on success, fifteen minutes on
//! failure). The status command also resolves an unclear winget ownership in
//! the background. Only [`rtk_update`] starts an installer, and only after
//! the caller explicitly clicks it.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const RTK_RELEASES_LATEST: &str = "https://github.com/rtk-ai/rtk/releases/latest";
const RTK_RELEASES_API: &str = "https://api.github.com/repos/rtk-ai/rtk/releases/latest";
const RTK_DOWNLOAD_BASE: &str = "https://github.com/rtk-ai/rtk/releases/download";
const RTK_WINDOWS_ASSET: &str = "rtk-x86_64-pc-windows-msvc.zip";
const WINGET_PACKAGE_ID: &str = "rtk-ai.rtk";

const LATEST_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const LATEST_FAIL_TTL: Duration = Duration::from_secs(15 * 60);
const OWNERSHIP_TTL: Duration = Duration::from_secs(10 * 60);
const BACKGROUND_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

const RELEASE_HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const STATUS_RELEASE_BUDGET: Duration = Duration::from_secs(3);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const WINGET_LIST_TIMEOUT: Duration = Duration::from_secs(15);
const WINGET_UPGRADE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RTK_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const RTK_DOWNLOAD_MAX: usize = 200 << 20;

const WINGET_NOT_FOUND: u32 = 0x8A15_0014;
const WINGET_NO_UPDATE: u32 = 0x8A15_002B;
const WINGET_IN_USE_1: u32 = 0x8A15_0101;
const WINGET_IN_USE_2: u32 = 0x8A15_0111;

static LATEST_CACHE: Mutex<Option<LatestCache>> = Mutex::new(None);
static OWNERSHIP_CACHE: Mutex<Option<OwnershipCache>> = Mutex::new(None);
static OWNERSHIP_REFRESHING: AtomicBool = AtomicBool::new(false);
static BACKGROUND_LOOP_STARTED: AtomicBool = AtomicBool::new(false);
static UPDATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The camelCase status object the webview receives.
#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RtkUpdateStatus {
    /// Normalized `major.minor.patch`, or null when RTK is not installed or
    /// its version could not be read.
    pub installed: Option<String>,
    /// Newest GitHub release Pane knows.
    pub latest: Option<String>,
    /// True only for a verified winget package or a supported standalone
    /// Windows install. Unknown installers never set this.
    pub can_update: bool,
    /// `winget`, `standalone`, `cargo`, `scoop`, `brew`, `chocolatey`, or
    /// `unknown`.
    pub channel: Option<String>,
    /// A non-fatal explanation: release check failures or why Pane will not
    /// replace a binary it does not own.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct InstalledProbe {
    path: Option<PathBuf>,
    version: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct LatestCache {
    at: Instant,
    success: bool,
    value: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct LatestOutcome {
    version: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ownership {
    Yes,
    No,
    Unknown,
}

#[derive(Clone, Debug)]
struct OwnershipCache {
    key: String,
    at: Instant,
    value: Ownership,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Winget { verified: bool },
    Standalone,
    Cargo,
    Scoop,
    Brew,
    Chocolatey,
    Unknown,
}

impl Channel {
    fn label(self) -> &'static str {
        match self {
            Channel::Winget { .. } => "winget",
            Channel::Standalone => "standalone",
            Channel::Cargo => "cargo",
            Channel::Scoop => "scoop",
            Channel::Brew => "brew",
            Channel::Chocolatey => "chocolatey",
            Channel::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateOutcome {
    Updated,
    NoUpdate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateAction {
    Winget,
    Standalone,
}

/// Release status for the RTK card. `force` bypasses the release and
/// installed-version caches, but never starts an installer.
#[tauri::command]
pub async fn rtk_update_status(force: Option<bool>) -> RtkUpdateStatus {
    status_inner(force.unwrap_or(false)).await
}

/// Explicit "Upgrade" click. Serialized across the process; verifies the
/// binary after winget finishes; returns a fresh status on success.
#[tauri::command]
pub async fn rtk_update() -> Result<RtkUpdateStatus, String> {
    update_inner().await
}

/// Starts the periodic, read-only check loop for the installed RTK and its release.
///
/// Main can call this once during setup. Calling it repeatedly is harmless.
pub fn spawn_background_checks() {
    if BACKGROUND_LOOP_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        // Let startup finish before the first network probe.
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            let _ = status_inner(false).await;
            tokio::time::sleep(BACKGROUND_INTERVAL).await;
        }
    });
}

async fn status_inner(force: bool) -> RtkUpdateStatus {
    let probe = installed_probe().await;
    let mut error = probe.error.clone();
    let mut status = RtkUpdateStatus {
        installed: probe.version.clone(),
        ..RtkUpdateStatus::default()
    };

    let Some(path) = probe.path else {
        status.error = error;
        return status;
    };
    if status.installed.is_none() {
        status.error = error;
        return status;
    }

    let channel = detect_channel(&path, force);
    status.channel = Some(channel.label().to_string());
    maybe_spawn_ownership_check(&path, channel, force);

    let latest = latest_release(force).await;
    if let Some(message) = latest.error {
        append_error(&mut error, message);
    }
    status.latest = latest.version.clone();

    if let (Some(installed), Some(latest)) = (status.installed.clone(), latest.version) {
        status.can_update = compute_can_update(&installed, Some(&latest), channel);
        if !status.can_update {
            if let Some(note) = no_update_note(channel, &latest, &installed) {
                append_error(&mut error, note);
            }
        }
    }

    status.error = error;
    status
}

async fn update_inner() -> Result<RtkUpdateStatus, String> {
    let _guard = UPDATE_LOCK.lock().await;

    let probe = installed_probe().await;
    let Some(path) = probe.path.clone() else {
        return Err("RTK is not installed".into());
    };
    let Some(before) = probe.version.clone() else {
        return Err(probe
            .error
            .unwrap_or_else(|| "could not read the installed RTK version".into()));
    };

    let real = real_path(&path);
    let channel = detect_channel(&path, true);
    let action = match channel {
        Channel::Winget { verified: true } => UpdateAction::Winget,
        Channel::Standalone if standalone_release_supported() => {
            match winget_list_ownership(&path).await {
                Ok(Ownership::Yes) => UpdateAction::Winget,
                Ok(Ownership::No) => UpdateAction::Standalone,
                _ => return Err("无法确认这个 rtk.exe 的安装来源，已停止自动替换。".into()),
            }
        }
        Channel::Winget { verified: false } | Channel::Unknown
            if standalone_candidate(&path, &real) =>
        {
            let ownership = winget_ownership(&path, &real).await;
            store_ownership(ownership_key(&real), ownership);
            match ownership {
                Ownership::Yes => UpdateAction::Winget,
                Ownership::No if standalone_release_supported() => UpdateAction::Standalone,
                _ => return Err(update_refusal(channel)),
            }
        }
        Channel::Winget { verified: false } => {
            let ownership = winget_ownership(&path, &real).await;
            store_ownership(ownership_key(&real), ownership);
            if matches!(ownership, Ownership::Yes) {
                UpdateAction::Winget
            } else {
                return Err(update_refusal(channel));
            }
        }
        _ => return Err(update_refusal(channel)),
    };

    let expected = latest_release(true).await.version;
    let standalone_version = if matches!(action, UpdateAction::Standalone) {
        let version = expected.clone().ok_or_else(|| {
            "Pane can't tell which RTK release to install — check the network and try again."
                .to_string()
        })?;
        if !is_newer(&version, &before) {
            return Err(format!(
                "RTK is already {before}; no newer official release is known."
            ));
        }
        Some(version)
    } else {
        None
    };

    let outcome = match action {
        UpdateAction::Winget => winget_upgrade().await?,
        UpdateAction::Standalone => {
            let version = standalone_version
                .as_deref()
                .ok_or_else(|| "Pane can't tell which RTK release to install".to_string())?;
            install_standalone_release(version, &real).await?;
            UpdateOutcome::Updated
        }
    };

    match outcome {
        UpdateOutcome::NoUpdate => {
            let mut status = status_inner(false).await;
            status.can_update = false;
            append_error(
                &mut status.error,
                format!("winget has no newer RTK than {before} yet."),
            );
            Ok(status)
        }
        UpdateOutcome::Updated => {
            crate::rtk_savings::invalidate_cache().await;
            reset_ownership_cache();

            let after = installed_probe().await;
            let Some(after_path) = after.path else {
                return Err("RTK finished updating, but Pane can no longer find rtk.exe".into());
            };
            if !after_path.is_file() {
                return Err("RTK finished updating, but the binary is missing".into());
            }
            let Some(after_version) = after.version else {
                return Err(after.error.unwrap_or_else(|| {
                    "RTK finished updating, but Pane could not read the new version".into()
                }));
            };

            if after_version == before
                && expected
                    .as_deref()
                    .is_none_or(|want| is_newer(want, &after_version))
            {
                return Err(format!(
                    "RTK reported success, but the binary is still {before}."
                ));
            }

            let mut status = status_inner(false).await;
            if let Some(want) = expected {
                if is_newer(&want, &after_version) {
                    append_error(
                        &mut status.error,
                        format!(
                            "RTK was updated to {after_version}, but {want} is the latest release."
                        ),
                    );
                }
            }
            Ok(status)
        }
    }
}

async fn installed_probe() -> InstalledProbe {
    let Some(bin) = crate::rtk_savings::rtk_binary() else {
        return InstalledProbe::default();
    };

    let mut probe = InstalledProbe {
        path: Some(bin.clone()),
        ..InstalledProbe::default()
    };
    match read_rtk_version(&bin).await {
        Ok(version) => probe.version = Some(version),
        Err(message) => probe.error = Some(message),
    }
    probe
}

async fn read_rtk_version(bin: &Path) -> Result<String, String> {
    let mut command = crate::platform::hidden_command(&bin.to_string_lossy());
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(VERSION_TIMEOUT, command.output())
        .await
        .map_err(|_| "RTK did not answer --version in time".to_string())?
        .map_err(|error| format!("could not start RTK: {error}"))?;
    if !output.status.success() {
        return Err(command_error(&output, "rtk --version failed"));
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("rtk "))
        .find_map(normalize_version)
        .ok_or_else(|| "rtk --version did not name an RTK version".into())
}

async fn latest_release(force: bool) -> LatestOutcome {
    let cached = latest_snapshot();
    if !force {
        if let Some(cache) = &cached {
            if cache.at.elapsed() < latest_ttl(cache) {
                return LatestOutcome {
                    version: cache.value.clone(),
                    error: cache.error.clone(),
                };
            }
        }
    }

    let old = cached.and_then(|cache| cache.value);
    match tokio::time::timeout(STATUS_RELEASE_BUDGET, fetch_latest_network()).await {
        Ok(Ok(version)) => {
            store_latest(Some(version.clone()), None);
            LatestOutcome {
                version: Some(version),
                error: None,
            }
        }
        Ok(Err(message)) => {
            store_latest(old.clone(), Some(message.clone()));
            LatestOutcome {
                version: old,
                error: Some(message),
            }
        }
        Err(_) => {
            let message = "RTK release check timed out".to_string();
            store_latest(old.clone(), Some(message.clone()));
            LatestOutcome {
                version: old,
                error: Some(message),
            }
        }
    }
}

async fn fetch_latest_network() -> Result<String, String> {
    let redirect_client = crate::providers::http_no_redirect();
    let response = redirect_client
        .head(RTK_RELEASES_LATEST)
        .timeout(RELEASE_HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            format!(
                "RTK release check failed: {}",
                crate::providers::error_chain(&error)
            )
        })?;
    if let Some(location) = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|value| value.to_str().ok())
    {
        if let Some(version) = version_from_release_location(location) {
            return Ok(version);
        }
    }

    let api_client = crate::providers::http();
    let response = api_client
        .get(RTK_RELEASES_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(RELEASE_HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|error| {
            format!(
                "RTK release check failed: {}",
                crate::providers::error_chain(&error)
            )
        })?;
    if !response.status().is_success() {
        return Err(format!(
            "RTK release check failed: GitHub answered {}",
            response.status()
        ));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|error| format!("RTK release check failed: {error}"))?;
    let tag = body
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "RTK release check failed: GitHub did not name a tag".to_string())?;
    normalize_version(tag).ok_or_else(|| format!("RTK release check failed: no version in {tag:?}"))
}

fn detect_channel(bin: &Path, force: bool) -> Channel {
    let real = real_path(bin);
    if is_cargo_bin(&real) || is_cargo_bin(bin) {
        return Channel::Cargo;
    }
    if is_scoop_bin(&real) || is_scoop_bin(bin) {
        return Channel::Scoop;
    }
    if is_brew_bin(&real) || is_brew_bin(bin) {
        return Channel::Brew;
    }
    if is_chocolatey_bin(&real) || is_chocolatey_bin(bin) {
        return Channel::Chocolatey;
    }

    let key = ownership_key(&real);
    let cached = if force { None } else { cached_ownership(&key) };
    match cached {
        Some(Ownership::Yes) => Channel::Winget { verified: true },
        Some(Ownership::No) if standalone_candidate(bin, &real) => Channel::Standalone,
        Some(_) if looks_winget(bin) || looks_winget(&real) => {
            Channel::Winget { verified: false }
        }
        _ if standalone_candidate(bin, &real) => Channel::Standalone,
        _ if looks_winget(bin) || looks_winget(&real) => Channel::Winget { verified: false },
        _ => Channel::Unknown,
    }
}

fn maybe_spawn_ownership_check(bin: &Path, channel: Channel, force: bool) {
    let bin = bin.to_path_buf();
    let real = real_path(&bin);
    let needs = match channel {
        Channel::Winget { verified: true } | Channel::Standalone => false,
        Channel::Winget { verified: false } => true,
        Channel::Unknown => standalone_candidate(&bin, &real),
        _ => false,
    };
    if !needs {
        return;
    }
    let key = ownership_key(&real);
    if !force && cached_ownership(&key).is_some() {
        return;
    }
    if OWNERSHIP_REFRESHING.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let ownership = winget_ownership(&bin, &real).await;
        store_ownership(key, ownership);
        OWNERSHIP_REFRESHING.store(false, Ordering::Release);
    });
}

async fn winget_ownership(bin: &Path, real: &Path) -> Ownership {
    let _ = real;
    winget_list_ownership(bin)
        .await
        .unwrap_or(Ownership::Unknown)
}

async fn winget_upgrade() -> Result<UpdateOutcome, String> {
    #[cfg(not(windows))]
    {
        Err("Automatic RTK updates through winget are Windows-only.".into())
    }
    #[cfg(windows)]
    {
        let mut command = crate::platform::hidden_command("winget.exe");
        command
            .args([
                "upgrade",
                "--id",
                WINGET_PACKAGE_ID,
                "--exact",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(WINGET_UPGRADE_TIMEOUT, command.output())
            .await
            .map_err(|_| "RTK update timed out after 10 minutes".to_string())?
            .map_err(|error| format!("could not start winget: {error}"))?;

        if output.status.success() {
            let said = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            if looks_no_upgrade(&said) {
                return Ok(UpdateOutcome::NoUpdate);
            }
            return Ok(UpdateOutcome::Updated);
        }

        match winget_exit_code(&output) {
            Some(WINGET_NO_UPDATE) => Ok(UpdateOutcome::NoUpdate),
            Some(WINGET_NOT_FOUND) => Err(
                "winget no longer has rtk-ai.rtk installed; Pane will not replace the binary on its own."
                    .into(),
            ),
            Some(WINGET_IN_USE_1) | Some(WINGET_IN_USE_2) => Err(
                "RTK is in use — close the agents and terminals running it, then try again.".into(),
            ),
            _ => Err(winget_error(&output, "winget could not update RTK")),
        }
    }
}

async fn install_standalone_release(version: &str, bin: &Path) -> Result<(), String> {
    if !standalone_release_supported() {
        return Err("RTK's official Windows release has no build for this architecture.".into());
    }

    let base = format!("{RTK_DOWNLOAD_BASE}/v{version}/");
    let sums = download_official(&format!("{base}checksums.txt"), 1 << 20)
        .await
        .map_err(|error| format!("couldn't read RTK {version}'s checksums: {error}"))?;
    let sums = String::from_utf8_lossy(&sums);
    let want = checksum_for(sums.as_ref(), RTK_WINDOWS_ASSET)
        .ok_or_else(|| format!("RTK {version}'s checksums don't list {RTK_WINDOWS_ASSET}"))?;

    let zip = download_official(&format!("{base}{RTK_WINDOWS_ASSET}"), RTK_DOWNLOAD_MAX)
        .await
        .map_err(|error| format!("couldn't download RTK {version}: {error}"))?;
    if hex_sha256(&zip) != want {
        return Err(format!(
            "the RTK {version} download doesn't match its checksum from rtk-ai/rtk; {} left as it was",
            bin.display()
        ));
    }

    let exe = rtk_exe_from_zip(&zip)?;
    replace_rtk_binary(bin, &exe)
}

async fn download_official(url: &str, max: usize) -> Result<Vec<u8>, String> {
    let client = crate::providers::http();
    let response = client
        .get(url)
        .timeout(RTK_DOWNLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|error| format!("{url}: {}", crate::providers::error_chain(&error)))?;
    if !response.status().is_success() {
        return Err(format!("{url}: {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(format!("{url}: too large"));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("{url}: {}", crate::providers::error_chain(&error)))?;
    if bytes.len() > max {
        return Err(format!("{url}: too large"));
    }
    Ok(bytes.to_vec())
}

fn checksum_for(sums: &str, name: &str) -> Option<String> {
    for line in sums.replace('\r', "\n").lines() {
        let mut fields = line.split_whitespace();
        let Some(hash) = fields.next() else {
            continue;
        };
        let Some(file) = fields.next() else {
            continue;
        };
        if fields.next().is_some() {
            continue;
        }
        let file = file.trim_start_matches('*');
        if file.eq_ignore_ascii_case(name)
            && hash.len() == 64
            && hash.chars().all(|ch| ch.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}", byte = *byte))
        .collect()
}

fn rtk_exe_from_zip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|error| format!("RTK's Windows release zip is unreadable: {error}"))?;
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|error| format!("RTK zip entry {index}: {error}"))?;
        if file.is_dir() {
            continue;
        }
        let name = file.name();
        let base = name
            .rsplit(|ch| ch == '/' || ch == '\\')
            .next()
            .unwrap_or(name);
        if !base.eq_ignore_ascii_case("rtk.exe") {
            continue;
        }
        if file.size() > RTK_DOWNLOAD_MAX as u64 {
            return Err("RTK's rtk.exe is too large".into());
        }
        let mut output = Vec::with_capacity(file.size() as usize);
        file.take(RTK_DOWNLOAD_MAX as u64)
            .read_to_end(&mut output)
            .map_err(|error| format!("couldn't read rtk.exe from RTK's release: {error}"))?;
        if output.is_empty() {
            return Err("RTK's Windows release has an empty rtk.exe".into());
        }
        if output.len() > RTK_DOWNLOAD_MAX {
            return Err("RTK's rtk.exe is too large".into());
        }
        return Ok(output);
    }
    Err("RTK's Windows release has no rtk.exe".into())
}

fn replace_rtk_binary(bin: &Path, bytes: &[u8]) -> Result<(), String> {
    // `state_file` writes a unique sibling staging file and replaces the
    // destination atomically. A failed replace leaves the working binary in
    // place and removes only the staging file this call created.
    crate::state_file::write_bytes_atomic(bin, bytes)
}

#[cfg(windows)]
async fn winget_list_ownership(bin: &Path) -> Result<Ownership, String> {
    let mut command = crate::platform::hidden_command("winget.exe");
    command
        .args([
            "list",
            "--id",
            WINGET_PACKAGE_ID,
            "--exact",
            "--accept-source-agreements",
            "--disable-interactivity",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(WINGET_LIST_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Ownership::No);
        }
        Ok(Err(error)) => return Err(format!("could not start winget: {error}")),
        Err(_) => return Err("winget list timed out".to_string()),
    };
    Ok(winget_ownership_from_list(&output, bin))
}

#[cfg(not(windows))]
async fn winget_list_ownership(_bin: &Path) -> Result<Ownership, String> {
    Err("winget is only available on Windows".into())
}

fn winget_ownership_from_list(output: &std::process::Output, bin: &Path) -> Ownership {
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if !stdout.to_ascii_lowercase().contains(WINGET_PACKAGE_ID) {
            return Ownership::No;
        }
        // winget has a package; only a path inside winget's own folders is
        // proof that this binary is that package.
        return if looks_winget(bin) {
            Ownership::Yes
        } else {
            Ownership::Unknown
        };
    }
    match winget_exit_code(output) {
        Some(WINGET_NOT_FOUND) => Ownership::No,
        _ => Ownership::Unknown,
    }
}

fn compute_can_update(installed: &str, newest: Option<&str>, channel: Channel) -> bool {
    let actionable = match channel {
        Channel::Winget { verified: true } => true,
        Channel::Standalone => standalone_release_supported(),
        _ => false,
    };
    if !actionable {
        return false;
    }
    let Some(newest) = newest else {
        return false;
    };
    if !is_newer(newest, installed) {
        return false;
    }
    true
}

fn no_update_note(channel: Channel, latest: &str, installed: &str) -> Option<String> {
    if !is_newer(latest, installed) {
        return None;
    }
    match channel {
        Channel::Winget { verified: true } => None,
        Channel::Winget { verified: false } => Some(
            "Pane is verifying which winget package owns this RTK; refresh again before updating."
                .into(),
        ),
        Channel::Standalone => {
            if standalone_release_supported() {
                None
            } else {
                Some(
                    "RTK's official Windows release has no build for this architecture; update it the way it was installed."
                        .into(),
                )
            }
        }
        Channel::Cargo => Some(
            "RTK was installed with cargo; Pane does not replace cargo-managed binaries. Run cargo install --git https://github.com/rtk-ai/rtk --branch master rtk --force in a terminal."
                .into(),
        ),
        Channel::Scoop => Some("RTK was installed with Scoop; run scoop update rtk.".into()),
        Channel::Brew => Some("RTK was installed with Homebrew; run brew upgrade rtk.".into()),
        Channel::Chocolatey => {
            Some("RTK was installed with Chocolatey; run choco upgrade rtk.".into())
        }
        Channel::Unknown => Some(
            "Pane could not verify who installed this RTK, so it will not replace the binary."
                .into(),
        ),
    }
}

fn update_refusal(channel: Channel) -> String {
    match channel {
        Channel::Winget { verified: true } => {
            "winget does not own this RTK, so Pane will not replace it.".into()
        }
        Channel::Winget { verified: false } => {
            "Pane could not verify that winget owns this RTK, so it will not replace the binary. Run winget upgrade --id rtk-ai.rtk --exact in a terminal."
                .into()
        }
        Channel::Standalone => {
            "RTK's official Windows release has no build for this architecture; update it the way it was installed."
                .into()
        }
        Channel::Cargo => {
            "RTK was installed with cargo, not winget; Pane does not replace cargo-managed binaries."
                .into()
        }
        Channel::Scoop => "RTK was installed with Scoop; run scoop update rtk.".into(),
        Channel::Brew => "RTK was installed with Homebrew; run brew upgrade rtk.".into(),
        Channel::Chocolatey => "RTK was installed with Chocolatey; run choco upgrade rtk.".into(),
        Channel::Unknown => {
            "Pane could not tell how this RTK was installed, so it will not replace the binary."
                .into()
        }
    }
}

fn latest_ttl(cache: &LatestCache) -> Duration {
    if cache.success {
        LATEST_TTL
    } else {
        LATEST_FAIL_TTL
    }
}

fn latest_snapshot() -> Option<LatestCache> {
    lock_or_recover(&LATEST_CACHE).clone()
}

fn store_latest(value: Option<String>, error: Option<String>) {
    *lock_or_recover(&LATEST_CACHE) = Some(LatestCache {
        at: Instant::now(),
        success: error.is_none(),
        value,
        error,
    });
}

fn cached_ownership(key: &str) -> Option<Ownership> {
    lock_or_recover(&OWNERSHIP_CACHE)
        .as_ref()
        .filter(|entry| entry.key == key && entry.at.elapsed() < OWNERSHIP_TTL)
        .map(|entry| entry.value)
}

fn store_ownership(key: String, value: Ownership) {
    *lock_or_recover(&OWNERSHIP_CACHE) = Some(OwnershipCache {
        key,
        at: Instant::now(),
        value,
    });
}

fn reset_ownership_cache() {
    *lock_or_recover(&OWNERSHIP_CACHE) = None;
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn append_error(slot: &mut Option<String>, message: impl Into<String>) {
    let message = message.into();
    if message.trim().is_empty() {
        return;
    }
    match slot {
        Some(existing) if !existing.contains(message.as_str()) => {
            existing.push_str("; ");
            existing.push_str(&message);
        }
        Some(_) => {}
        None => *slot = Some(message),
    }
}

fn command_error(output: &std::process::Output, fallback: &str) -> String {
    let said = useful_lines(
        &format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        4,
    );
    if said.is_empty() {
        fallback.to_string()
    } else {
        format!("{fallback}: {said}")
    }
}

fn winget_error(output: &std::process::Output, fallback: &str) -> String {
    let code = winget_exit_code(output);
    let mut message = match code {
        Some(code) => format!("winget failed (exit code 0x{code:08X})"),
        None => fallback.to_string(),
    };
    if let Some(says) = code.and_then(winget_says) {
        message.push_str(": ");
        message.push_str(says);
    }
    let said = useful_lines(
        &format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        3,
    );
    if !said.is_empty() {
        message.push_str(" — ");
        message.push_str(&said);
    }
    message
}

fn winget_says(code: u32) -> Option<&'static str> {
    match code {
        WINGET_NO_UPDATE => Some("winget has no newer RTK than this one yet"),
        WINGET_NOT_FOUND => Some("winget finds no rtk-ai.rtk package"),
        WINGET_IN_USE_1 | WINGET_IN_USE_2 => {
            Some("RTK is in use — close the agents running it and try again")
        }
        0x8A15_0050 => Some("winget can't tell which version of RTK is installed"),
        0x8A15_0052 => Some("winget couldn't put the new rtk.exe in place"),
        0x8A15_0107 => Some("winget couldn't reach the network"),
        0x8A15_0008 => Some("winget couldn't download RTK"),
        0x8A15_0011 => Some("the download didn't match winget's checksum"),
        0x8A15_0045 => Some("winget couldn't open its package source"),
        0x8A15_0046 => Some("winget's source agreements weren't accepted"),
        0x8A15_003A => Some("a policy on this machine blocks winget"),
        _ => None,
    }
}

fn winget_exit_code(output: &std::process::Output) -> Option<u32> {
    output.status.code().map(|code| code as u32)
}

fn looks_no_upgrade(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("no available upgrade")
        || lower.contains("no applicable upgrade")
        || lower.contains("no newer version")
        || lower.contains("already up to date")
        || lower.contains("up to date")
        || text.contains("没有可用的升级")
        || text.contains("无可用更新")
        || text.contains("已是最新")
}

fn useful_lines(text: &str, count: usize) -> String {
    let cleaned = strip_ansi(text);
    let normalized = cleaned.replace('\r', "\n");
    let mut lines: Vec<&str> = normalized
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.contains('█')
                && !line.contains('▒')
                && !line.starts_with("This application is licensed")
                && !line.starts_with("Microsoft is not responsible")
        })
        .collect();
    if lines.len() > count {
        lines = lines[lines.len() - count..].to_vec();
    }
    let joined = lines.join(" ");
    truncate(&joined, 600)
}

fn strip_ansi(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(next) = chars.next() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
        } else {
            output.push(ch);
        }
    }
    output
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let mut output: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        output.push('…');
    }
    output
}

fn normalize_version(text: &str) -> Option<String> {
    parse_version(text).map(|(major, minor, patch)| format!("{major}.{minor}.{patch}"))
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    static SEMVER: OnceLock<regex::Regex> = OnceLock::new();
    let semver = SEMVER
        .get_or_init(|| regex::Regex::new(r"(\d+)\.(\d+)\.(\d+)").expect("valid semver regex"));
    let parts = semver.captures(text)?;
    Some((
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
        parts[3].parse().ok()?,
    ))
}

fn is_newer(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn version_from_release_location(location: &str) -> Option<String> {
    let (_, tag) = location.split_once("/releases/tag/")?;
    normalize_version(tag)
}

fn real_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    windows_path(a) == windows_path(b)
}

fn windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let raw = raw.strip_prefix("\\\\?\\").unwrap_or(&raw);
    raw.trim_end_matches('\\').to_ascii_lowercase()
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn ownership_key(real: &Path) -> String {
    windows_path(real)
}

fn cargo_bins() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("CARGO_HOME") {
        let home = PathBuf::from(home);
        if home.is_absolute() {
            dirs.push(home.join("bin"));
        }
    }
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".cargo").join("bin"));
    }
    dirs
}

fn path_in_dirs(path: &Path, dirs: &[PathBuf]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    dirs.iter().any(|dir| paths_equal(parent, dir))
}

fn is_cargo_bin(path: &Path) -> bool {
    path_in_dirs(path, &cargo_bins())
}

fn is_scoop_bin(path: &Path) -> bool {
    if path.with_extension("shim").is_file() {
        return true;
    }
    slash_path(path).contains("/scoop/apps/rtk/")
}

fn is_brew_bin(path: &Path) -> bool {
    let path = slash_path(path);
    path.contains("/cellar/rtk/") || path.contains("/.linuxbrew/")
}

fn is_chocolatey_bin(path: &Path) -> bool {
    let path = slash_path(path);
    path.contains("/chocolatey/bin/") || path.contains("/chocolatey/lib/rtk/")
}

fn looks_winget(path: &Path) -> bool {
    let path = slash_path(path);
    path.contains("/microsoft/winget/links/")
        || path.contains("/microsoft/winget/packages/rtk-ai.rtk_")
        || path.contains("/winget/packages/rtk-ai.rtk_")
}

fn standalone_candidate(bin: &Path, real: &Path) -> bool {
    cfg!(windows) && is_rtk_exe(bin) && is_rtk_exe(real)
}

fn is_rtk_exe(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("rtk.exe"))
}

fn standalone_release_supported() -> bool {
    cfg!(windows) && std::env::consts::ARCH == "x86_64"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_numbers() {
        assert!(is_newer("0.51.0", "0.50.0"));
        assert!(!is_newer("0.50.0", "0.51.0"));
        assert!(is_newer("1.0.0", "0.99.9"));
        assert!(!is_newer("0.50.0", "0.50.0"));
        assert!(!is_newer("not a version", "0.50.0"));
        assert_eq!(normalize_version("rtk v1.2.3-beta.1"), Some("1.2.3".into()));
    }

    #[test]
    fn release_location_names_the_version() {
        assert_eq!(
            version_from_release_location("https://github.com/rtk-ai/rtk/releases/tag/v0.51.0"),
            Some("0.51.0".into())
        );
        assert_eq!(
            version_from_release_location("/rtk-ai/rtk/releases/tag/1.0.1"),
            Some("1.0.1".into())
        );
        assert_eq!(
            version_from_release_location("https://example.com/latest"),
            None
        );
    }

    #[test]
    fn status_serializes_camel_case() {
        let status = RtkUpdateStatus {
            installed: Some("0.50.0".into()),
            latest: Some("0.51.0".into()),
            can_update: true,
            channel: Some("winget".into()),
            error: None,
        };
        let value = serde_json::to_value(status).unwrap();
        assert_eq!(value["installed"], "0.50.0");
        assert_eq!(value["latest"], "0.51.0");
        assert_eq!(value["canUpdate"], true);
        assert_eq!(value["channel"], "winget");
        assert!(value.get("can_update").is_none());
        assert!(value["error"].is_null());
    }

    #[test]
    fn only_owned_channels_can_update() {
        assert!(compute_can_update(
            "0.50.0",
            Some("0.51.0"),
            Channel::Winget { verified: true }
        ));
        assert!(!compute_can_update(
            "0.50.0",
            Some("0.51.0"),
            Channel::Winget { verified: false }
        ));
        assert!(!compute_can_update(
            "0.50.0",
            Some("0.51.0"),
            Channel::Cargo
        ));
        assert!(!compute_can_update(
            "0.51.0",
            Some("0.51.0"),
            Channel::Winget { verified: true }
        ));
        #[cfg(windows)]
        assert!(compute_can_update(
            "0.50.0",
            Some("0.51.0"),
            Channel::Standalone
        ));
        #[cfg(not(windows))]
        assert!(!compute_can_update(
            "0.50.0",
            Some("0.51.0"),
            Channel::Standalone
        ));
    }

    #[test]
    fn known_package_manager_paths_are_classified() {
        assert!(looks_winget(Path::new(
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\rtk.exe"
        )));
        assert!(looks_winget(Path::new(
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\rtk-ai.rtk_Microsoft.Winget.Source_8wekyb3d8bbwe\rtk.exe"
        )));
        assert!(is_brew_bin(Path::new(
            "/home/me/.linuxbrew/Cellar/rtk/1.0.0/bin/rtk"
        )));
        assert!(is_chocolatey_bin(Path::new(
            r"C:\ProgramData\chocolatey\bin\rtk.exe"
        )));
        assert!(!looks_winget(Path::new(r"D:\tools\rtk.exe")));
    }

    #[test]
    fn standalone_checksum_reads_sha256sum_lines() {
        let hash = "350863b6a2ad31f6a359b4ce63a644e3fe859be6fd070dd0ea971b2bd4c0b971";
        let sums = format!(
            "d24223ad86b2e3ad258f985f476ac61b662449bf0da38527ca2ff2d15d639c55  rtk-proxy-x86_64-pc-windows-msvc.zip\r\n{hash} *{RTK_WINDOWS_ASSET}\r\n"
        );
        assert_eq!(checksum_for(&sums, RTK_WINDOWS_ASSET), Some(hash.into()));
        assert_eq!(checksum_for(&sums, "missing.zip"), None);
        assert_eq!(
            checksum_for(
                "not-a-hash  rtk-x86_64-pc-windows-msvc.zip",
                RTK_WINDOWS_ASSET
            ),
            None
        );
    }

    #[test]
    fn standalone_zip_takes_only_rtk_exe() {
        use std::io::Write as _;

        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("rtk-proxy.exe", options).unwrap();
        writer.write_all(b"not rtk").unwrap();
        writer.start_file("rtk.exe", options).unwrap();
        writer.write_all(b"rtk payload").unwrap();
        let zip = writer.finish().unwrap().into_inner();

        assert_eq!(rtk_exe_from_zip(&zip).unwrap(), b"rtk payload");
    }

    #[test]
    fn standalone_replace_only_touches_current_transaction() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("pane-rtk-replace-{}-{nonce}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("rtk.exe");
        std::fs::write(&bin, b"old").unwrap();
        std::fs::write(dir.join("rtk.exe.old-123"), b"older").unwrap();

        replace_rtk_binary(&bin, b"new").unwrap();

        assert_eq!(std::fs::read(&bin).unwrap(), b"new");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["rtk.exe".to_string(), "rtk.exe.old-123".to_string()]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
