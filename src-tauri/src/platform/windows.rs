//! Windows implementation of the platform seam. See `platform/mod.rs` for
//! the contract each function has to honor.

use std::collections::BTreeMap;
use std::path::Path;

use super::{run_hidden, ProcessInfo};

/// Reads a generic credential's blob from Windows Credential Manager.
#[cfg(debug_assertions)]
pub(super) fn set_taskbar_app_id(id: &str) -> Result<(), String> {
    use windows::{core::HSTRING, Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID};

    unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(id)) }
        .map_err(|error| error.to_string())
}

pub fn secret_blob(target: &str) -> Option<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };
    let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut pcred: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        if CredReadW(PCWSTR(wide.as_ptr()), CRED_TYPE_GENERIC, None, &mut pcred).is_err() {
            return None;
        }
        let cred = &*pcred;
        let blob =
            std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
                .to_vec();
        CredFree(pcred as *mut std::ffi::c_void);
        Some(blob)
    }
}

/// Windows DPAPI per-user decryption (`CryptUnprotectData`). Chromium's
/// `os_crypt` (and therefore Qoder CN's `auth.v1.dat` master key) hands out
/// blobs encrypted this way under the current user.
pub fn dpapi_unprotect(blob: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Security::Cryptography::CryptUnprotectData;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB;
    let mut in_blob = CRYPT_INTEGER_BLOB {
        cbData: blob.len() as u32,
        pbData: blob.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if CryptUnprotectData(
            &mut in_blob,
            None,
            None,
            None,
            None,
            0, // no UI prompt — batch decryption must stay silent
            &mut out_blob,
        )
        .is_err()
        {
            return None;
        }
        // A zero-length success leaves pbData NULL — from_raw_parts
        // requires a valid pointer even for len 0.
        if out_blob.pbData.is_null() {
            return Some(Vec::new());
        }
        let plain =
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        Some(plain)
    }
}

/// Primary language 0x04 = Chinese (zh-CN, zh-TW, zh-HK, …).
fn langid_is_zh(langid: u16) -> bool {
    const LANG_CHINESE: u16 = 0x04;
    langid & 0x03FF == LANG_CHINESE
}

/// Primary language 0x19 = Russian (ru-RU, ru-MD, …).
fn langid_is_ru(langid: u16) -> bool {
    const LANG_RUSSIAN: u16 = 0x19;
    langid & 0x03FF == LANG_RUSSIAN
}

/// The Windows *display* language, not the regional-format locale.
pub fn system_ui_language() -> &'static str {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    let langid = unsafe { GetUserDefaultUILanguage() };
    if langid_is_zh(langid) {
        "zh"
    } else if langid_is_ru(langid) {
        "ru"
    } else {
        "en"
    }
}

pub fn screen_is_being_shared() -> bool {
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTECONTROL};

    // Someone is remotely controlling this session (Quick Assist, etc.).
    if unsafe { GetSystemMetrics(SM_REMOTECONTROL) } != 0 {
        return true;
    }
    if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
        // Presentation Settings / exclusive fullscreen — the closest
        // public Windows equivalent of macOS's screen-watcher flag.
        // QUNS_BUSY is skipped: a fullscreen YouTube tab would hide
        // numbers all evening.
        if state == QUNS_PRESENTATION_MODE || state == QUNS_RUNNING_D3D_FULL_SCREEN {
            return true;
        }
    }
    false
}

/// OS-level capture exclusion for a Pane window (#75). WDA_EXCLUDEFROMCAPTURE
/// hides the window from OBS/Teams window capture even when QUNS does not
/// report a share; old Win10 builds without the API fail silently.
pub fn set_capture_excluded(window: &tauri::WebviewWindow, exclude: bool) {
    #[cfg(not(feature = "harness"))]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WINDOW_DISPLAY_AFFINITY,
        };
        let Ok(hwnd) = window.hwnd() else { return };
        let hwnd = HWND(hwnd.0 as *mut core::ffi::c_void);
        let affinity = if exclude {
            // WDA_EXCLUDEFROMCAPTURE
            WINDOW_DISPLAY_AFFINITY(0x0000_0011)
        } else {
            WINDOW_DISPLAY_AFFINITY(0)
        };
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, affinity);
        }
    }
    #[cfg(feature = "harness")]
    {
        let _ = (window, exclude);
    }
}

/// Moves and resizes in one `SetWindowPos` call: size and position land in
/// the same frame, which matters when a scale change and a re-center happen
/// together. Harness builds never own a real HWND.
pub fn set_window_rect(
    window: &tauri::WebviewWindow,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<(), String> {
    #[cfg(not(feature = "harness"))]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
        let raw = window.hwnd().map_err(|e| e.to_string())?;
        let hwnd = HWND(raw.0 as *mut core::ffi::c_void);
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                width as i32,
                height as i32,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| e.to_string())
    }
    #[cfg(feature = "harness")]
    {
        let _ = (window, x, y, width, height);
        Ok(())
    }
}

/// Reads the two registry environment blocks. The caller keeps the
/// precedence rule (user first, machine second) and the PATH merge.
pub fn registry_environment() -> super::RegistryEnvironment {
    #[cfg(not(feature = "harness"))]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use winreg::{RegKey, HKEY};

        fn values(root: HKEY, path: &str) -> Vec<(String, String)> {
            RegKey::predef(root)
                .open_subkey(path)
                .map(|key| key.enum_values().flatten().map(|(n, v)| (n, v.to_string())).collect())
                .unwrap_or_default()
        }

        const MACHINE_ENV: &str =
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
        let machine_key = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(MACHINE_ENV).ok();
        let machine_path = machine_key
            .as_ref()
            .and_then(|key| key.get_value::<String, _>("Path").ok());
        let user_path = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Environment")
            .and_then(|key| key.get_value::<String, _>("Path"))
            .ok();
        super::RegistryEnvironment {
            user: values(HKEY_CURRENT_USER, "Environment"),
            machine: values(HKEY_LOCAL_MACHINE, MACHINE_ENV),
            user_path,
            machine_path,
        }
    }
    #[cfg(feature = "harness")]
    {
        super::RegistryEnvironment::default()
    }
}

pub fn user_run_value(name: &str) -> Result<Option<String>, String> {
    #[cfg(not(feature = "harness"))]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
        use winreg::RegKey;
        let run = match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            KEY_READ,
        ) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        match run.get_value::<String, _>(name) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
    #[cfg(feature = "harness")]
    {
        let _ = name;
        Ok(None)
    }
}

pub fn delete_user_run_value(name: &str) -> Result<bool, String> {
    #[cfg(not(feature = "harness"))]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
        use winreg::RegKey;
        let run = match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            KEY_WRITE,
        ) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.to_string()),
        };
        match run.delete_value(name) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.to_string()),
        }
    }
    #[cfg(feature = "harness")]
    {
        let _ = name;
        Ok(false)
    }
}

pub fn clear_startup_approved(name: &str) -> Result<(), String> {
    #[cfg(not(feature = "harness"))]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
        use winreg::RegKey;
        let key = match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
            KEY_WRITE,
        ) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        match key.delete_value(name) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
    #[cfg(feature = "harness")]
    {
        let _ = name;
        Ok(())
    }
}

pub fn list_processes(name_prefixes: &[&str]) -> Vec<ProcessInfo> {
    // The prefixes are compiled-in constants, but they land inside a
    // PowerShell regex literal — keep anything that could close the quote
    // or alter the pattern out of it.
    let safe: Vec<String> = name_prefixes
        .iter()
        .filter(|p| p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .map(|p| (*p).to_string())
        .collect();
    if safe.is_empty() {
        return Vec::new();
    }
    let script = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.Name -match '^({})' }} \
         | Select-Object ProcessId, Name, CommandLine, ExecutablePath | ConvertTo-Json -Compress",
        safe.join("|")
    );
    let raw = match run_hidden(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    ) {
        Some(r) if !r.trim().is_empty() => r,
        _ => return Vec::new(),
    };
    let parsed: serde_json::Value = match serde_json::from_str(raw.trim()) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    // ConvertTo-Json collapses a one-element result to a bare object.
    let procs = match parsed {
        serde_json::Value::Array(a) => a,
        obj @ serde_json::Value::Object(_) => vec![obj],
        _ => Vec::new(),
    };
    procs
        .iter()
        .filter_map(|p| {
            let pid = p.get("ProcessId").and_then(serde_json::Value::as_u64)? as u32;
            let command_line = p.get("CommandLine").and_then(serde_json::Value::as_str)?;
            if pid == 0 || command_line.is_empty() {
                return None;
            }
            let executable = p.get("ExecutablePath").and_then(serde_json::Value::as_str).map(std::path::PathBuf::from);
            Some(ProcessInfo { pid, command_line: command_line.to_string(), executable })
        })
        .collect()
}

pub fn listening_loopback_ports() -> BTreeMap<u32, Vec<u16>> {
    let raw = run_hidden("netstat", &["-ano", "-p", "TCP"]).unwrap_or_default();
    let mut map: BTreeMap<u32, Vec<u16>> = BTreeMap::new();
    for line in raw.lines() {
        if !line.contains("LISTENING") {
            continue;
        }
        let mut cols = line.split_whitespace();
        let (_proto, local) = (cols.next(), cols.next());
        let Some(local) = local else { continue };
        let Some(pid) = cols.last().and_then(|p| p.parse::<u32>().ok()) else { continue };
        let Some((addr, port)) = local.rsplit_once(':') else { continue };
        if addr != "127.0.0.1" && addr != "0.0.0.0" {
            continue;
        }
        let Ok(port) = port.parse::<u16>() else { continue };
        map.entry(pid).or_default().push(port);
    }
    for ports in map.values_mut() {
        ports.sort_unstable();
        ports.dedup();
    }
    map
}

/// Tells WebView2 to release memory while the popover is hidden and return
/// to normal when it shows. Tauri doesn't expose wry's setter for this, so
/// we make the same COM calls wry does (SetMemoryUsageTargetLevel).
pub fn set_webview_memory_level(window: &tauri::WebviewWindow, low: bool) {
    // The parse-tests harness compiles this file against a Tauri stub and
    // has no WebView2 headers — the COM call is the real app's concern.
    #[cfg(not(feature = "harness"))]
    {
        let _ = window.with_webview(move |webview| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL,
            };
            use windows_core::Interface;
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                    let level = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL(if low { 1 } else { 0 });
                    let _ = wv19.SetMemoryUsageTargetLevel(level);
                }
            }
        });
    }
    #[cfg(feature = "harness")]
    {
        let _ = (window, low);
    }
}

/// Reads the cookies a webview holds for `url` through WebView2's own cookie
/// manager. This is the only way to see the app's own profile cookies: the
/// browser process keeps `Cookies` locked with no share flags for as long as
/// the app runs, so a file read fails outright — and httpOnly values are
/// never visible to page script either.
///
/// Empty when the window has no such webview or the manager reports none.
pub async fn read_webview_cookies(
    window: &tauri::WebviewWindow,
    url: &str,
) -> Vec<(String, String)> {
    #[cfg(not(feature = "harness"))]
    {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<(String, String)>>();
        let window = window.clone();
        let url = url.to_owned();
        // with_webview dispatches onto the main thread and the cookie manager
        // answers through a completed handler pumped by that same loop, so
        // the wait has to happen off the runtime's worker threads.
        let dispatched = tokio::task::spawn_blocking(move || {
            let _ = window.with_webview(move |webview| {
                read_cookies_via_manager(&webview, &url, tx);
            });
        })
        .await;
        if dispatched.is_err() {
            return Vec::new();
        }
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_default()
    }
    #[cfg(feature = "harness")]
    {
        let _ = (window, url);
        Vec::new()
    }
}

/// The COM half of [`read_webview_cookies`]: ask the manager, hand the list
/// to the sender from inside the completed handler.
#[cfg(not(feature = "harness"))]
fn read_cookies_via_manager(
    webview: &tauri::webview::PlatformWebview,
    url: &str,
    tx: std::sync::mpsc::Sender<Vec<(String, String)>>,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_13, ICoreWebView2CookieList, ICoreWebView2GetCookiesCompletedHandler,
        ICoreWebView2GetCookiesCompletedHandler_Impl, ICoreWebView2Profile5,
    };
    use windows_core::{Interface, Ref};
    use windows_implement::implement;

    /// Receives the cookie list WebView2 answers with.
    #[implement(ICoreWebView2GetCookiesCompletedHandler)]
    struct CookiesHandler {
        tx: std::sync::mpsc::Sender<Vec<(String, String)>>,
    }

    impl ICoreWebView2GetCookiesCompletedHandler_Impl for CookiesHandler_Impl {
        fn Invoke(
            &self,
            errorcode: windows_core::HRESULT,
            result: Ref<'_, ICoreWebView2CookieList>,
        ) -> windows::core::Result<()> {
            let mut cookies = Vec::new();
            if errorcode.is_ok() {
                if let Some(list) = result.as_ref() {
                    unsafe {
                        let mut count = 0u32;
                        if list.Count(&mut count).is_ok() {
                            for index in 0..count {
                                let Ok(cookie) = list.GetValueAtIndex(index) else {
                                    continue;
                                };
                                let mut name = windows_core::PWSTR::null();
                                let mut value = windows_core::PWSTR::null();
                                let read = cookie.Name(&mut name).is_ok()
                                    && cookie.Value(&mut value).is_ok();
                                let (name, value) =
                                    (pwstr_to_string(name), pwstr_to_string(value));
                                if read && !name.is_empty() {
                                    cookies.push((name, value));
                                }
                            }
                        }
                    }
                }
            }
            let _ = self.tx.send(cookies);
            Ok(())
        }
    }

    unsafe {
        let Ok(core) = webview.controller().CoreWebView2() else {
            return;
        };
        // The cookie manager lives on the profile (v5+), not the webview.
        let Ok(profile) = core.cast::<ICoreWebView2_13>() else {
            return;
        };
        let Ok(profile) = profile.Profile() else {
            return;
        };
        let Ok(profile5) = profile.cast::<ICoreWebView2Profile5>() else {
            return;
        };
        let Ok(manager) = profile5.CookieManager() else {
            return;
        };
        let uri: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let handler: ICoreWebView2GetCookiesCompletedHandler =
            CookiesHandler { tx: tx.clone() }.into();
        if let Err(e) = manager.GetCookies(windows_core::PCWSTR(uri.as_ptr()), &handler) {
            let _ = tx.send(Vec::new());
            eprintln!("[pane] webview cookie manager: {e}");
        }
    }
}

/// Copies a COM-allocated wide string into a Rust `String` and frees the
/// buffer. A null pointer is an empty string (webview2-com keeps its own
/// helper private).
#[cfg(not(feature = "harness"))]
fn pwstr_to_string(value: windows_core::PWSTR) -> String {
    use windows::Win32::System::Com::CoTaskMemFree;
    if value.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *value.0.add(len) != 0 {
            len += 1;
        }
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(value.0, len));
        CoTaskMemFree(Some(value.0 as *const _));
        out
    }
}

/// Windows 11 draws a light focus stroke around a frameless HWND
/// (`DWMWA_BORDER_COLOR` default). On this dark popover it reads as a
/// thick white card frame. COLOR_NONE removes the stroke; the drop
/// shadow stays. Caption color is pinned to the zinc background so any
/// leftover DWM chrome blends into the card instead of flashing white.
pub fn hide_window_border(window: &tauri::WebviewWindow) {
    #[cfg(not(feature = "harness"))]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
            DWMWA_COLOR_NONE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        };
        let Ok(hwnd) = window.hwnd() else { return };
        let hwnd = HWND(hwnd.0 as *mut core::ffi::c_void);
        // COLORREF 0x00BBGGRR of --background (#09090b).
        const ZINC_BG: u32 = 0x000B_0909;
        let none: u32 = DWMWA_COLOR_NONE;
        let dark: i32 = 1;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &none as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &ZINC_BG as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
    #[cfg(feature = "harness")]
    {
        let _ = window;
    }
}

/// Boot instant as a unix timestamp: now minus the tick-count uptime.
/// GetTickCount64 wraps after ~585 million years, so no wrap handling.
pub fn boot_id() -> Option<u64> {
    use windows::Win32::System::SystemInformation::GetTickCount64;
    let uptime_secs = unsafe { GetTickCount64() } / 1000;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(now.saturating_sub(uptime_secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_langids_match() {
        assert!(langid_is_zh(0x0804)); // zh-CN
        assert!(langid_is_zh(0x0404)); // zh-TW
        assert!(langid_is_zh(0x0C04)); // zh-HK
        assert!(!langid_is_zh(0x0409)); // en-US
        assert!(!langid_is_zh(0x0411)); // ja
        assert!(!langid_is_zh(0x0419)); // ru-RU
    }

    #[test]
    fn russian_langids_match() {
        assert!(langid_is_ru(0x0419)); // ru-RU
        assert!(langid_is_ru(0x0819)); // ru-MD
        assert!(!langid_is_ru(0x0409)); // en-US
        assert!(!langid_is_ru(0x0804)); // zh-CN
    }

    #[test]
    fn process_name_prefixes_cannot_break_out_of_the_regex() {
        // A prefix carrying a quote would close the PowerShell string; the
        // filter drops it rather than building the command anyway.
        assert!(list_processes(&["'; Remove-Item C:\\ #"]).is_empty());
    }
}

/// The Windows system proxy (HKCU → Internet Settings), which Clash-style
/// tools flip whenever the user switches nodes or ports — following it keeps
/// Pane in step with the OS without a config edit. PAC scripts are ignored
/// (reqwest cannot execute them). Re-read on every client lookup, so a proxy
/// port change applies to the next request without restarting Pane.
/// True when a loopback proxy URL has a live TCP listener. Remote proxy URLs
/// are assumed reachable here — probing them on the settings path would add a
/// network round trip, and provider requests already have a direct rescue.
fn local_proxy_ready(url: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let hostport = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url);
    let Ok(addrs) = hostport.to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if addr.ip().is_loopback() {
            if TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(250)).is_ok() {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

pub fn system_proxy() -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    };
    let wide = |s: &str| {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<u16>>()
    };
    let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    unsafe {
        let mut enabled: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let name = wide("ProxyEnable");
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(subkey.as_ptr()),
            windows::core::PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut enabled as *mut u32 as *mut std::ffi::c_void),
            Some(&mut size),
        );
        let read_string = |name: &str| -> Option<String> {
            let name = wide(name);
            let mut buf = [0u16; 512];
            let mut size = (buf.len() * 2) as u32;
            let status = RegGetValueW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(subkey.as_ptr()),
                windows::core::PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
                Some(&mut size),
            );
            if status != ERROR_SUCCESS {
                return None;
            }
            let chars = (size as usize / 2).saturating_sub(1); // drop the NUL
            let raw = String::from_utf16_lossy(&buf[..chars.min(buf.len())]);
            (!raw.trim().is_empty()).then(|| raw.trim().to_string())
        };

        let proxy_server = read_string("ProxyServer");
        if status == ERROR_SUCCESS && enabled != 0 {
            return proxy_server.and_then(|raw| super::parse_win_proxy(&raw));
        }

        // ProxyEnable=0 is also what Windows writes when the user picked a
        // PAC/auto-config script. reqwest cannot execute PAC, but Clash,
        // Mihomo, Nextin and most local clients publish their mixed listener
        // in ProxyServer next to AutoConfigURL; use that only when the PAC is
        // actually configured and the loopback port answers. PAC-only setups
        // still need the manual URL in Settings → Network.
        let pac = read_string("AutoConfigURL");
        if pac.is_none() {
            return None;
        }
        let proxy = proxy_server.and_then(|raw| super::parse_win_proxy(&raw))?;
        local_proxy_ready(&proxy).then_some(proxy)
    }
}



pub(crate) fn current_user_sid() -> Result<String, String> {
    static SID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(s) = SID.get() {
        return Ok(s.clone());
    }
    let s = query_current_user_sid()?;
    Ok(SID.get_or_init(|| s).clone())
}

struct LocalAlloc(*mut core::ffi::c_void);

impl Drop for LocalAlloc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            use windows::Win32::Foundation::{LocalFree, HLOCAL};
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }
}

fn query_current_user_sid() -> Result<String, String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("restrict private file: {e}"))?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        let info = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        info.map_err(|e| format!("restrict private file: {e}"))?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid)
            .map_err(|e| format!("restrict private file: {e}"))?;
        let _free = LocalAlloc(sid.0.cast());
        sid.to_string()
            .map_err(|e| format!("restrict private file: {e}"))
    }
}

pub(crate) fn set_protected_dacl(path: &Path, sddl: &str) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{
        GetSecurityDescriptorDacl, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    };

    let path_w = path_wide(path);
    let sddl_w: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| format!("restrict private file: {e}"))?;
        let _free = LocalAlloc(sd.0);
        let mut present = windows::core::BOOL::default();
        let mut defaulted = windows::core::BOOL::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted)
            .map_err(|e| format!("restrict private file: {e}"))?;
        if !present.as_bool() || dacl.is_null() {
            return Err("restrict private file: missing DACL".into());
        }
        let err = SetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl),
            None,
        );
        if err != ERROR_SUCCESS {
            return Err(format!("restrict private file: {err:?}"));
        }
    }
    Ok(())
}

fn path_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
pub(crate) fn dacl_sddl(path: &Path) -> Result<String, String> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    let path_w = path_wide(path);
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        let err = GetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            &mut sd,
        );
        if err != ERROR_SUCCESS {
            return Err(format!("read DACL: {err:?}"));
        }
        let _free_sd = LocalAlloc(sd.0);
        let mut sddl = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut sddl,
            None,
        )
        .map_err(|e| format!("read DACL: {e}"))?;
        let _free_sddl = LocalAlloc(sddl.0.cast());
        sddl.to_string().map_err(|e| format!("read DACL: {e}"))
    }
}

pub fn rename_state_file(replacement: &Path, destination: &Path) -> std::io::Result<()> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    const DELETE_ACCESS: u32 = 0x0001_0000;

    fn delete_sharing_denied(path: &Path) -> bool {
        use std::os::windows::fs::OpenOptionsExt;
        let result = std::fs::OpenOptions::new().access_mode(DELETE_ACCESS).open(path);
        result.is_err_and(|error| error.raw_os_error() == Some(SHARING_VIOLATION))
    }

    // Rename can report access denied for a target held without delete
    // sharing. Requesting a handle with DELETE access distinguishes that
    // case from a permanent access denial, without altering the file.
    for delay_ms in (10..80).step_by(10) {
        match std::fs::rename(replacement, destination) {
            Ok(()) => return Ok(()),
            Err(error) => match error.raw_os_error() {
                Some(SHARING_VIOLATION | LOCK_VIOLATION) => {}
                Some(ACCESS_DENIED)
                    if delete_sharing_denied(destination) || delete_sharing_denied(replacement) => {}
                _ => return Err(error),
            },
        }
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
    }
    std::fs::rename(replacement, destination)
}

pub fn replace_file(replacement: &Path, destination: &Path) -> std::io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let destination = path_wide(destination);
    let replacement = path_wide(replacement);
    unsafe {
        MoveFileExW(
            PCWSTR(replacement.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(std::io::Error::other)
}


pub fn restrict_owner_only(path: &std::path::Path) -> Result<(), String> {
    let sid = current_user_sid()?;
    set_protected_dacl(path, &format!("D:P(A;;FA;;;SY)(A;;FA;;;{sid})"))
}

pub fn path_is_fully_absolute(path: &std::path::Path) -> bool {
    path.is_absolute() && matches!(path.components().next(), Some(std::path::Component::Prefix(_)))
}
