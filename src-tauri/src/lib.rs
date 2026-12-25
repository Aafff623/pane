mod account_lifecycle;
mod accounts;
mod adaptive_interval;
mod account_token_lock;
mod discovery_prompts;
mod identity_guard;
mod limits;
mod lan_share;
mod login_commands;
mod onenewapi_commands;
mod meter_samples;
mod magpie_routing;
mod modeldial_quota;
mod modeldial_radar;
mod skill_usage;
mod wsl;
mod backup;
mod cloud_sync;
mod smart_grouping;
mod env_checker;
mod exchange_rates;
mod identity;
mod share_image;
mod secretstore;
mod antigravity_accounts;
mod auth_center;
mod codex_accounts;
mod credential_resync;
mod codebuddy_login;
mod codex_login;
mod cursor_accounts;
mod cursor_oauth;
mod fonts;
mod keyvault;
mod keyvault_v3;
mod import_sources;
mod legacy_autostart;
mod search_keys;
mod skin_packs;
mod font_packs;
mod agent_skill;
mod alerts;
mod httpapi;
mod pace;
mod resets;
mod i18n;
mod kiro_login;
mod login_accounts;
mod local_logins;
mod qoder_login;
mod trae_login;
mod zed_login;
mod windsurf_login;
mod oauth;
mod oauth_util;
mod platform;
mod account_index;
mod config;
mod state_file;
mod secret_identity;
mod text_scrub;
mod startup_log;
mod window_shell;
use providers::onenewapi::commands;
mod popover_geometry;
mod peak_pricing;
mod pricing;
mod pricing_timeline;
mod refresh_gate;
mod providers;
pub(crate) mod provider_catalog;
mod snapshot_store;
mod source_probe;
mod provider_dispatch;
mod qoder_sessions;
mod spend;
mod tray_projection;
mod usage_history;
pub mod usage_script;
mod usage_units;
mod spend_history;
mod rtk_savings;
mod rtk_upgrade;
mod wallpaper;

use platform::{hide_window_border, screen_is_being_shared};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};


use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use tauri::{
    menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, WindowEvent,
};
use account_index::*;
use config::*;
use provider_catalog::family_of;
use provider_dispatch::{account_snapshot, key_snapshot_for};
use snapshot_store::{CachedSnap, FailState, SNAPSHOT_CACHE_MS,
    cached_kimi_ok_from, fold_moonshot_into_kimi, retain_rate_limited_benches};

// ---------------------------------------------------------------------------
// App settings, stored at %APPDATA%\Pane\config.json
// ---------------------------------------------------------------------------

fn load_config() -> Value {
    config::load_config_from(&providers::config_dir())
}

#[tauri::command]
fn system_ui_locale() -> &'static str {
    i18n::system_ui_locale()
}

/// Boot-session id for the startup-animation gate. `None` where the OS
/// cannot answer — the frontend then plays once per app launch.
#[tauri::command]
fn get_boot_id() -> Option<u64> {
    platform::boot_id()
}

/// Effective proxy for the settings page: manual URL first, then the Windows
/// system proxy (static or PAC-mode fallback), then direct. This is read-only
/// and exists so the UI can say which path is actually in force instead of
/// leaving `enabled + empty URL` ambiguous.
#[tauri::command]
fn proxy_status() -> Value {
    let manual = providers::configured_proxy_url();
    let system = crate::platform::system_proxy();
    let (effective, source) = match (&manual, &system) {
        (Some(url), _) => (Some(url.clone()), "manual"),
        (None, Some(url)) => (Some(url.clone()), "system"),
        _ => (None, "direct"),
    };
    json!({ "manual": manual, "system": system, "effective": effective, "source": source })
}

#[tauri::command]
fn get_config() -> Value {
    let mut cfg = config_with_defaults(load_config());
    if let Some(shortcut) = debug_wake_shortcut() {
        cfg["fixedWakeShortcut"] = json!(shortcut);
    }
    cfg
}

/// Fresh-install hidden provider families, so "restore default settings"
/// matches a brand-new config instead of enabling every niche provider.
#[tauri::command]
fn default_disabled_families() -> Vec<String> {
    provider_catalog::default_disabled_families()
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Every key config.json may hold — the same set config_with_defaults seeds.
/// set_config drops anything else so a compromised frontend can't stash
/// arbitrary data in the config file.

fn set_config_inner(mut patch: Value) -> Result<Value, String> {
    if debug_wake_shortcut().is_some() {
        if let Some(fields) = patch.as_object_mut() {
            fields.remove("shortcut");
        }
    }
    let cfg = config::set_config_in(&providers::config_dir(), patch)?;
    HIDE_WANT.store(hide_usage_flag(&cfg), Ordering::Relaxed);
    Ok(cfg)
}

#[tauri::command]
fn set_config(app: tauri::AppHandle, patch: Value) -> Result<Value, String> {
    let cfg = set_config_inner(patch)?;
    apply_tray_locale(&app, &cfg);
    // Cross-window sync (dual-form M3): the other window's in-memory config
    // is stale the moment this write lands — tell every window to reload.
    // Empty payload: receivers pull get_config themselves and skip the event
    // when their own write just went out, so no echo loop.
    let _ = app.emit("config-updated", ());
    Ok(cfg)
}

#[tauri::command]
fn list_system_fonts() -> Vec<String> {
    fonts::system_font_families()
}

fn apply_tray_locale(app: &tauri::AppHandle, cfg: &Value) {
    let next = i18n::resolved_locale(cfg);
    static LAST: Mutex<Option<&'static str>> = Mutex::new(None);
    let Ok(mut last) = LAST.lock() else {
        return;
    };
    if *last == Some(next) {
        return;
    }
    *last = Some(next);
    drop(last);
    rebuild_tray_menu(app);
}

// ---------------------------------------------------------------------------
// Tray menu (dual-form M2): open panel · show popover (check) · refresh all ·
// settings · autostart (check) · quit. Rebuilt wholesale on state changes —
// Windows set_text is fine, but a rebuild is simpler and the menu is closed
// at every rebuild point anyway (after a click, or before it opens).
// ---------------------------------------------------------------------------

/// The popover's on-screen state, treating a Win+D-iconified window as
/// hidden — the same rule toggle_popover uses.
fn main_popover_visible(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
        .unwrap_or(false)
}

/// Debug builds never touch the OS autostart entry: their exe only works
/// while Vite serves the frontend, so registering it would boot a windowless
/// error page. The preference is still persisted — the installed build
/// applies it on its next launch.
fn autostart_manages_os_entry() -> bool {
    !cfg!(debug_assertions)
}

fn autostart_preference() -> bool {
    load_config()
        .get("autostart")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// The installer names shortcuts after productName (`Pane-Aafff623`); users
/// should see "Pane". The GUI installer creates the desktop link on its
/// finish page — after any NSIS post-install hook would have run — so the
/// first launch renames whatever the installer created. A pre-existing
/// `Pane.lnk` belongs to a legacy upstream install and is never overwritten.
#[cfg(windows)]
fn rename_install_shortcuts() {
    let mut dirs = Vec::new();
    if let Some(dir) = dirs::desktop_dir() {
        dirs.push(dir);
    }
    if let Some(dir) = dirs::data_dir() {
        dirs.push(
            dir.join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    for dir in dirs {
        let from = dir.join("Pane-Aafff623.lnk");
        let to = dir.join("Pane.lnk");
        if !from.exists() || to.exists() {
            continue;
        }
        if let Err(error) = std::fs::rename(&from, &to) {
            eprintln!("[pane] shortcut rename {}: {error}", from.display());
        }
    }
}

fn autostart_now_enabled(app: &tauri::AppHandle) -> bool {
    if !autostart_manages_os_entry() {
        return autostart_preference();
    }
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

/// The tray menu keeps a compact, read-only status list like ccSwitch. It is
fn effective_disabled_list(cfg: &Value) -> Vec<String> {
    let mut out: Vec<String> = cfg
        .get("disabled")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if let Some(removed) = cfg.get("removedProviders").and_then(Value::as_array) {
        for r in removed.iter().filter_map(Value::as_str) {
            if !out.iter().any(|d| d == r) {
                out.push(r.to_string());
            }
        }
    }
    out
}

/// Win32 (and Tauri's Windows menu) treats `&` as a mnemonic marker; a
/// provider called "A&B" would otherwise render as "AB" with B underlined.
fn menu_label(label: String) -> String {
    if cfg!(windows) {
        label.replace('&', "&&")
    } else {
        label
    }
}

/// Built from Pane's last-good snapshot cache, so opening the native menu does
/// not wait on network requests or the WebView. A click on one of these rows
/// returns to the live floating dashboard; the full management surface lives
/// behind the separate Settings… item below.
fn cached_tray_provider_rows(cfg: &Value) -> Vec<(String, String)> {
    const MAX_ROWS: usize = 8;
    let disabled: HashSet<String> = effective_disabled_list(cfg).into_iter().collect();
    let mut rows: Vec<(String, String)> = Vec::new();
    let Ok(cache) = last_ok().lock() else {
        return rows;
    };
    for (id, cached) in cache.iter() {
        if disabled.contains(id) || cached.snap.status != "ok" {
            continue;
        }
        let metric = cached
            .snap
            .metrics
            .iter()
            .find(|m| m.kind == "progress" && m.used_percent.is_some());
        let suffix = metric
            .and_then(|m| m.used_percent)
            .map(|used| {
                format!(
                    " · {}",
                    i18n::tray_left_label(cfg, (100.0 - used.clamp(0.0, 100.0)).round() as i64)
                )
            })
            .unwrap_or_default();
        rows.push((
            format!("tray_provider:{id}"),
            menu_label(format!("{}{}", cached.snap.name, suffix)),
        ));
    }
    rows.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    let hidden = rows.len().saturating_sub(MAX_ROWS);
    rows.truncate(MAX_ROWS);
    // Silence was the old behaviour: the ninth provider simply vanished.
    // A last row keeps the list honest and opens the dashboard on click.
    if hidden > 0 {
        rows.push(("tray_more".into(), menu_label(i18n::tray_more_label(cfg, hidden))));
    }
    rows
}

fn build_tray_menu(app: &tauri::AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let cfg = config_with_defaults(load_config());
    // "Open main panel" stays on top: when every window got lost, the tray
    // is the only way back (cc-switch's hard-won lesson).
    let open_panel = MenuItem::with_id(app, "open_panel", i18n::open_panel_label(&cfg), true, None::<&str>)?;
    let show_popover = CheckMenuItem::with_id(
        app,
        "show_popover",
        i18n::show_popover_label(&cfg),
        true,
        main_popover_visible(app),
        None::<&str>,
    )?;
    let refresh_all = MenuItem::with_id(app, "refresh_all", i18n::refresh_all_label(&cfg), true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let provider_items: Vec<MenuItem<tauri::Wry>> = cached_tray_provider_rows(&cfg)
        .into_iter()
        .map(|(id, label)| MenuItem::with_id(app, id, label, true, None::<&str>))
        .collect::<tauri::Result<Vec<_>>>()?;
    let provider_refs: Vec<&dyn IsMenuItem<tauri::Wry>> = provider_items
        .iter()
        .map(|item| item as &dyn IsMenuItem<tauri::Wry>)
        .collect();
    let sep_providers = PredefinedMenuItem::separator(app)?;
    let settings = MenuItem::with_id(app, "open_settings", i18n::settings_label(&cfg), true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        "autostart",
        i18n::autostart_label(&cfg),
        true,
        autostart_now_enabled(app),
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", i18n::quit_label(&cfg), true, None::<&str>)?;
    let mut items: Vec<&dyn IsMenuItem<tauri::Wry>> = vec![
        &open_panel,
        &show_popover,
        &refresh_all,
        &sep1,
    ];
    items.extend(provider_refs);
    if !provider_items.is_empty() {
        items.push(&sep_providers);
    }
    items.extend([&settings as &dyn IsMenuItem<tauri::Wry>, &autostart, &sep2, &quit]);
    Menu::with_items(app, &items)
}

/// FNV-1a over the menu's visible state: provider rows (including the left
/// percentage), popover visibility, autostart and locale. An unchanged
/// signature means rebuild would produce the same native menu, so skip it.
fn tray_menu_signature(
    rows: &[(String, String)],
    popover_visible: bool,
    autostart: bool,
    locale: &str,
) -> u64 {
    let mut hash = 0x811c_9dc5u64;
    let mut feed = |value: &str| {
        for byte in value.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0193);
    };
    for (id, label) in rows {
        feed(id);
        feed(label);
    }
    feed(if popover_visible { "visible" } else { "hidden" });
    feed(if autostart { "autostart" } else { "manual" });
    feed(locale);
    hash
}

static LAST_TRAY_MENU_SIG: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

fn rebuild_tray_menu(app: &tauri::AppHandle) {
    let Some(tray) = app.tray_by_id("tray") else {
        return;
    };
    let cfg = config_with_defaults(load_config());
    let signature = tray_menu_signature(
        &cached_tray_provider_rows(&cfg),
        main_popover_visible(app),
        autostart_now_enabled(app),
        cfg.get("locale").and_then(Value::as_str).unwrap_or("auto"),
    );
    if *LAST_TRAY_MENU_SIG
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        == Some(signature)
    {
        return;
    }
    match build_tray_menu(app) {
        Ok(menu) => {
            let _ = tray.set_menu(Some(menu));
            *LAST_TRAY_MENU_SIG
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(signature);
        }
        Err(e) => eprintln!("[pane] rebuild tray menu: {e}"),
    }
}

// ---------------------------------------------------------------------------
// Start with Windows
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_autostart(app: tauri::AppHandle) -> bool {
    autostart_now_enabled(&app)
}

#[tauri::command]
fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    // Remember the choice so startup knows whether to re-assert it.
    let _ = set_config_inner(json!({ "autostart": enabled }));
    if !autostart_manages_os_entry() {
        return Ok(());
    }
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    if enabled {
        manager.enable().map_err(|e| e.to_string())
    } else {
        manager.disable().map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Tray icon with the pinned metric drawn onto it
// ---------------------------------------------------------------------------

// 4x6 pixel digit font, one nibble per row (bit 3 = leftmost pixel).
const DIGIT_FONT: [[u8; 6]; 10] = [
    [0x6, 0x9, 0x9, 0x9, 0x9, 0x6], // 0
    [0x2, 0x6, 0x2, 0x2, 0x2, 0x7], // 1
    [0x6, 0x9, 0x1, 0x2, 0x4, 0xF], // 2
    [0xE, 0x1, 0x6, 0x1, 0x9, 0x6], // 3
    [0x2, 0x6, 0xA, 0xF, 0x2, 0x2], // 4
    [0xF, 0x8, 0xE, 0x1, 0x9, 0x6], // 5
    [0x6, 0x8, 0xE, 0x9, 0x9, 0x6], // 6
    [0xF, 0x1, 0x2, 0x2, 0x4, 0x4], // 7
    [0x6, 0x9, 0x6, 0x9, 0x9, 0x6], // 8
    [0x6, 0x9, 0x9, 0x7, 0x1, 0x6], // 9
];

/// Renders one or two numbers (0-100) stacked on a 32x32 RGBA tray icon —
/// two rows mimic the Mac menu bar's "100% / 36%" pair. White digits with a
/// black outline so they read on both light and dark taskbars.
fn draw_tray_numbers(values: &[u32]) -> Vec<u8> {
    draw_tray_numbers_system_font(values, [255, 255, 255])
        .unwrap_or_else(|| draw_tray_numbers_colored(values, [255, 255, 255]))
}

/// Same numbers through the system sans-serif at 32px. The old 4x6 pixel
/// font turns into blocks at 125%/150%; the system face keeps counters and
/// stroke weight, and still falls back to the pixel font if loading fails.
///
/// Glyphs are flattened to line segments and filled at 4x, then box-filtered
/// down. That is deliberately small (no image/font crates beyond font-kit)
/// and gives clean anti-aliasing at both 100% and scaled taskbars.
fn draw_tray_numbers_system_font(values: &[u32], color: [u8; 3]) -> Option<Vec<u8>> {
    use font_kit::family_name::FamilyName;
    use font_kit::outline::PointFlags;
    use font_kit::properties::Properties;

    const SIZE: usize = 32;
    const SS: usize = 4;
    let font = font_kit::source::SystemSource::new()
        .select_best_match(&[FamilyName::SansSerif], &Properties::new())
        .ok()?
        .load()
        .ok()?;
    let units = font.metrics().units_per_em as f32;
    if !(units.is_finite() && units > 0.0) {
        return None;
    }
    let font_size = if values.len() >= 2 { 12.0 } else { 20.0 };
    let scale = font_size / units * SS as f32;
    let rows: &[f32] = if values.len() >= 2 { &[1.0, 16.0] } else { &[4.0] };
    let hi_size = SIZE * SS;
    let mut hi = vec![false; hi_size * hi_size];

    for (value, y0) in values.iter().zip(rows) {
        let text = value.to_string();
        let glyphs: Vec<(u32, f32)> = text
            .chars()
            .map(|ch| {
                let gid = font.glyph_for_char(ch)?;
                let adv = font.advance(gid).ok()?.x() * scale;
                Some((gid, adv))
            })
            .collect::<Option<Vec<_>>>()?;
        if glyphs.is_empty() {
            return None;
        }
        let total: f32 = glyphs.iter().map(|(_, adv)| *adv).sum();
        let mut pen_x = (hi_size as f32 - total) / 2.0;
        let baseline = (y0 + font_size) * SS as f32;

        for (gid, adv) in glyphs {
            let mut builder = font_kit::outline::OutlineBuilder::new();
            font.outline(gid, font_kit::hinting::HintingOptions::None, &mut builder)
                .ok()?;
            let outline = builder.into_outline();
            let mut edges: Vec<((f32, f32), (f32, f32))> = Vec::new();
            for contour in &outline.contours {
                let mut first: Option<(f32, f32)> = None;
                let mut current: Option<(f32, f32)> = None;
                let mut ctrl0: Option<(f32, f32)> = None;
                let mut ctrl1: Option<(f32, f32)> = None;
                fn push_line(
                    a: (f32, f32),
                    b: (f32, f32),
                    edges: &mut Vec<((f32, f32), (f32, f32))>,
                ) {
                    if (a.0 - b.0).abs() > f32::EPSILON || (a.1 - b.1).abs() > f32::EPSILON {
                        edges.push((a, b));
                    }
                }
                fn flatten_quad(
                    a: (f32, f32),
                    c: (f32, f32),
                    b: (f32, f32),
                    edges: &mut Vec<((f32, f32), (f32, f32))>,
                ) {
                    let steps = 8;
                    let mut prev = a;
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let u = 1.0 - t;
                        let p = (
                            u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0,
                            u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1,
                        );
                        push_line(prev, p, edges);
                        prev = p;
                    }
                }
                fn flatten_cubic(
                    a: (f32, f32),
                    c0: (f32, f32),
                    c1: (f32, f32),
                    b: (f32, f32),
                    edges: &mut Vec<((f32, f32), (f32, f32))>,
                ) {
                    let steps = 10;
                    let mut prev = a;
                    for i in 1..=steps {
                        let t = i as f32 / steps as f32;
                        let u = 1.0 - t;
                        let p = (
                            u * u * u * a.0
                                + 3.0 * u * u * t * c0.0
                                + 3.0 * u * t * t * c1.0
                                + t * t * t * b.0,
                            u * u * u * a.1
                                + 3.0 * u * u * t * c0.1
                                + 3.0 * u * t * t * c1.1
                                + t * t * t * b.1,
                        );
                        push_line(prev, p, edges);
                        prev = p;
                    }
                }
                for (pos, flags) in contour.positions.iter().zip(contour.flags.iter()) {
                    let p = (pos.x(), pos.y());
                    if flags.contains(PointFlags::CONTROL_POINT_0) {
                        ctrl0 = Some(p);
                        continue;
                    }
                    if flags.contains(PointFlags::CONTROL_POINT_1) {
                        ctrl1 = Some(p);
                        continue;
                    }
                    if let Some(start) = current {
                        if let (Some(c0), Some(c1)) = (ctrl0, ctrl1) {
                            flatten_cubic(start, c0, c1, p, &mut edges);
                        } else if let Some(c0) = ctrl0 {
                            flatten_quad(start, c0, p, &mut edges);
                        } else {
                            push_line(start, p, &mut edges);
                        }
                    } else {
                        first = Some(p);
                    }
                    current = Some(p);
                    ctrl0 = None;
                    ctrl1 = None;
                }
                if let (Some(a), Some(b)) = (current, first) {
                    push_line(a, b, &mut edges);
                }
            }
            // Font units -> supersampled pixels (font y grows up).
            let edges: Vec<((f32, f32), (f32, f32))> = edges
                .into_iter()
                .map(|(a, b)| {
                    (
                        (pen_x + a.0 * scale, baseline - a.1 * scale),
                        (pen_x + b.0 * scale, baseline - b.1 * scale),
                    )
                })
                .collect();
            for py in 0..hi_size {
                let y = py as f32 + 0.5;
                let mut xs: Vec<f32> = Vec::new();
                for &(a, b) in &edges {
                    let (y1, y2) = (a.1, b.1);
                    if (y1 <= y && y2 > y) || (y2 <= y && y1 > y) {
                        let t = (y - y1) / (y2 - y1);
                        xs.push(a.0 + t * (b.0 - a.0));
                    }
                }
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                for pair in xs.chunks(2) {
                    if pair.len() < 2 {
                        break;
                    }
                    let x0 = pair[0].max(0.0);
                    let x1 = pair[1].min(hi_size as f32);
                    let mut x = x0.floor() as i32;
                    while (x as f32) < x1 {
                        if x >= 0 && (x as usize) < hi_size {
                            hi[py * hi_size + x as usize] = true;
                        }
                        x += 1;
                    }
                }
            }
            pen_x += adv;
        }
    }

    let mut coverage = vec![0u8; SIZE * SIZE];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut on = 0u32;
            for dy in 0..SS {
                for dx in 0..SS {
                    if hi[(y * SS + dy) * hi_size + x * SS + dx] {
                        on += 1;
                    }
                }
            }
            coverage[y * SIZE + x] = (on * 255 / (SS * SS) as u32) as u8;
        }
    }
    if coverage.iter().all(|c| *c == 0) {
        return None;
    }

    // Outline first, then anti-aliased color over it.
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = y * SIZE + x;
            if coverage[idx] > 0 {
                continue;
            }
            let near = (-1i32..=1).any(|dy| {
                (-1i32..=1).any(|dx| {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    nx >= 0
                        && ny >= 0
                        && (nx as usize) < SIZE
                        && (ny as usize) < SIZE
                        && coverage[ny as usize * SIZE + nx as usize] > 128
                })
            });
            if near {
                let p = idx * 4;
                rgba[p..p + 4].copy_from_slice(&[0, 0, 0, 230]);
            }
        }
    }
    for (idx, &cov) in coverage.iter().enumerate() {
        if cov == 0 {
            continue;
        }
        let src_a = cov as f32 / 255.0;
        let p = idx * 4;
        let dst_a = rgba[p + 3] as f32 / 255.0;
        let out_a = src_a + dst_a * (1.0 - src_a);
        if out_a <= 0.0 {
            continue;
        }
        for channel in 0..3 {
            let src = color[channel] as f32;
            let dst = rgba[p + channel] as f32;
            rgba[p + channel] = ((src * src_a + dst * dst_a * (1.0 - src_a)) / out_a) as u8;
        }
        rgba[p + 3] = (out_a * 255.0) as u8;
    }
    Some(rgba)
}

fn draw_tray_numbers_for(values: &[u32], severity: tray_projection::TraySeverity) -> Vec<u8> {
    let color = tray_severity_color(severity);
    draw_tray_numbers_system_font(values, color)
        .unwrap_or_else(|| draw_tray_numbers_colored(values, color))
}

fn draw_tray_numbers_colored(values: &[u32], color: [u8; 3]) -> Vec<u8> {
    const SIZE: usize = 32;
    let scale = 2usize;
    let glyph_w = 4 * scale;
    let _glyph_h = 6 * scale;
    let gap = scale;

    let mut mask = [false; SIZE * SIZE];
    let rows: &[usize] = if values.len() >= 2 { &[3, 17] } else { &[10] };

    for (value, y0) in values.iter().zip(rows) {
        let digits: Vec<usize> = value
            .to_string()
            .chars()
            .filter_map(|c| c.to_digit(10).map(|d| d as usize))
            .collect();
        let text_w = digits.len() * glyph_w + digits.len().saturating_sub(1) * gap;
        let x0 = (SIZE.saturating_sub(text_w)) / 2;

        for (i, d) in digits.iter().enumerate() {
            let gx = x0 + i * (glyph_w + gap);
            for (row, bits) in DIGIT_FONT[*d].iter().enumerate() {
                for col in 0..4 {
                    if bits & (0x8 >> col) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                let x = gx + col * scale + sx;
                                let y = y0 + row * scale + sy;
                                if x < SIZE && y < SIZE {
                                    mask[y * SIZE + x] = true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    // Outline pass: black anywhere adjacent to a text pixel.
    for y in 0..SIZE {
        for x in 0..SIZE {
            if mask[y * SIZE + x] {
                continue;
            }
            let near = (-1i32..=1).any(|dy| {
                (-1i32..=1).any(|dx| {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    nx >= 0
                        && ny >= 0
                        && (nx as usize) < SIZE
                        && (ny as usize) < SIZE
                        && mask[ny as usize * SIZE + nx as usize]
                })
            });
            if near {
                let p = (y * SIZE + x) * 4;
                rgba[p..p + 4].copy_from_slice(&[0, 0, 0, 230]);
            }
        }
    }
    for y in 0..SIZE {
        for x in 0..SIZE {
            if mask[y * SIZE + x] {
                let p = (y * SIZE + x) * 4;
                rgba[p..p + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
    rgba
}

fn tray_severity_color(severity: tray_projection::TraySeverity) -> [u8; 3] {
    match severity {
        tray_projection::TraySeverity::Close => [245, 158, 11],
        tray_projection::TraySeverity::Maxed => [239, 68, 68],
        // Overview uses orange for a failed card, red for a maxed bar.
        tray_projection::TraySeverity::Error => [249, 115, 22],
        tray_projection::TraySeverity::Stale => [156, 163, 175],
        tray_projection::TraySeverity::Ok => [255, 255, 255],
    }
}

fn apply_main_tray_projection(
    app: &tauri::AppHandle,
    projection: &tray_projection::MainTrayProjection,
) -> Result<(), String> {
    let tray = app
        .tray_by_id("tray")
        .ok_or_else(|| "main tray icon is unavailable".to_string())?;
    if HIDE_STRIP.load(Ordering::Relaxed) {
        let default = app
            .default_window_icon()
            .ok_or_else(|| "default Pane icon is unavailable".to_string())?;
        tray.set_icon(Some(default.clone()))
            .map_err(|error| format!("set hidden main tray icon: {error}"))?;
        tray.set_tooltip(Some("Pane"))
            .map_err(|error| format!("set hidden main tray tooltip: {error}"))?;
    } else {
        if let Err(_) = tray.set_tooltip(Some(&projection.tooltip)) {
            let _ = tray.set_tooltip(Some("Pane"));
        }
        match projection.icon_mode {
            tray_projection::MainTrayIconMode::Logo => {
                let default = app
                    .default_window_icon()
                    .ok_or_else(|| "default Pane icon is unavailable".to_string())?;
                tray.set_icon(Some(default.clone()))
                    .map_err(|error| format!("set main tray logo: {error}"))?;
            }
            tray_projection::MainTrayIconMode::Numbers => {
                let icon = tauri::image::Image::new_owned(
                    draw_tray_numbers_for(
                        &projection.remaining_percentages,
                        projection.severity,
                    ),
                    32,
                    32,
                );
                tray.set_icon(Some(icon))
                    .map_err(|error| format!("set main tray numbers: {error}"))?;
            }
        }
    }
    let saved = LastMainTray {
        lefts: projection.remaining_percentages.clone(),
        tooltip: projection.tooltip.clone(),
        severity: projection.severity,
        saved_at: chrono::Utc::now().timestamp_millis(),
    };
    if let Ok(mut slot) = last_main_tray().lock() {
        *slot = saved.clone();
    }
    save_persisted_main_tray(&saved);
    Ok(())
}

// ---------------------------------------------------------------------------
// Mac-style tray strip: a [provider logo][live numbers] icon pair per
// selected provider. The UI rasterizes each SVG logo to 32x32 RGBA (the
// webview already has the icons) and sends the pixels here.
// ---------------------------------------------------------------------------

/// Hide starred tray numbers while a screen share / presentation is on
/// (Settings → Privacy, off by default — Mac parity with OpenUsage #1013).
static HIDE_WANT: AtomicBool = AtomicBool::new(false);
static HIDE_STRIP: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Serialize, Deserialize)]
struct LastMainTray {
    lefts: Vec<u32>,
    tooltip: String,
    severity: tray_projection::TraySeverity,
    saved_at: i64,
}

#[derive(Serialize, Deserialize)]
struct PersistedMainTray {
    lefts: Vec<u32>,
    tooltip: String,
    severity: tray_projection::TraySeverity,
    #[serde(default)]
    saved_at: i64,
}

fn tray_projection_path() -> PathBuf {
    providers::config_dir().join("tray_projection.json")
}

/// Last successfully painted projection, including the age of the paint.
/// A boot paint older than 15 minutes is tinted stale instead of pretending
/// it is live; the next successful fetch replaces it.
fn load_persisted_main_tray() -> Option<LastMainTray> {
    let raw = fs::read_to_string(tray_projection_path()).ok()?;
    let doc = serde_json::from_str::<PersistedMainTray>(&raw).ok()?;
    let now = chrono::Utc::now().timestamp_millis();
    let old = doc.saved_at <= 0 || now - doc.saved_at > 15 * 60_000;
    let tray = LastMainTray {
        lefts: doc.lefts,
        tooltip: doc.tooltip,
        severity: if old {
            tray_projection::TraySeverity::Stale
        } else {
            doc.severity
        },
        saved_at: doc.saved_at,
    };
    if let Ok(mut slot) = last_main_tray().lock() {
        *slot = tray.clone();
    }
    Some(tray)
}

fn save_persisted_main_tray(tray: &LastMainTray) {
    let doc = PersistedMainTray {
        lefts: tray.lefts.clone(),
        tooltip: tray.tooltip.clone(),
        severity: tray.severity,
        saved_at: tray.saved_at,
    };
    let Ok(json) = serde_json::to_string(&doc) else { return };
    let _ = crate::state_file::write_json_atomic(&tray_projection_path(), json);
}

fn last_main_tray() -> &'static Mutex<LastMainTray> {
    static S: OnceLock<Mutex<LastMainTray>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(LastMainTray {
            lefts: Vec::new(),
            tooltip: String::from("Pane"),
            severity: tray_projection::TraySeverity::Ok,
            saved_at: 0,
        })
    })
}

fn last_strip() -> &'static Mutex<Vec<StripEntry>> {
    static S: OnceLock<Mutex<Vec<StripEntry>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

fn tray_strip_apply_lock() -> &'static tauri::async_runtime::Mutex<()> {
    static LOCK: OnceLock<tauri::async_runtime::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tauri::async_runtime::Mutex::new(()))
}

fn hide_usage_flag(cfg: &Value) -> bool {
    cfg.get("hideUsageWhileSharing").and_then(Value::as_bool) == Some(true)
}

fn set_main_tray_logo(app: &tauri::AppHandle) {
    let Some(tray) = app.tray_by_id("tray") else {
        return;
    };
    if let Some(default) = app.default_window_icon() {
        let _ = tray.set_icon(Some(default.clone()));
    }
    let _ = tray.set_tooltip(Some("Pane"));
}

fn paint_cached_main_tray(app: &tauri::AppHandle) {
    if HIDE_STRIP.load(Ordering::Relaxed) {
        set_main_tray_logo(app);
        return;
    }
    let cached = last_main_tray()
        .lock()
        .map(|g| (g.lefts.clone(), g.tooltip.clone(), g.severity))
        .unwrap_or_else(|_| (Vec::new(), String::from("Pane"), tray_projection::TraySeverity::Ok));
    let Some(tray) = app.tray_by_id("tray") else {
        return;
    };
    let _ = tray.set_tooltip(Some(&cached.1));
    if cached.0.is_empty() {
        if let Some(default) = app.default_window_icon() {
            let _ = tray.set_icon(Some(default.clone()));
        }
        return;
    }
    let icon = tauri::image::Image::new_owned(
        draw_tray_numbers_for(&cached.0, cached.2),
        32,
        32,
    );
    let _ = tray.set_icon(Some(icon));
}

/// Re-apply the capture exclusion the moment a window becomes visible, so a
/// window opened mid-share is covered before the 3 s watcher tick.
fn apply_capture_exclusion_now(app: &tauri::AppHandle) {
    let hide = HIDE_WANT.load(Ordering::Relaxed) && screen_is_being_shared();
    for label in ["main", "panel"] {
        if let Some(window) = app.get_webview_window(label) {
            platform::set_capture_excluded(&window, hide);
        }
    }
}

fn spawn_share_watcher(app: tauri::AppHandle) {
    HIDE_WANT.store(
        hide_usage_flag(&config_with_defaults(load_config())),
        Ordering::Relaxed,
    );
    tauri::async_runtime::spawn(async move {
        let mut was_hidden = false;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            // Re-read the setting every tick so flipping it applies without a
            // restart (the old code captured it once at spawn).
            HIDE_WANT.store(
                hide_usage_flag(&config_with_defaults(load_config())),
                Ordering::Relaxed,
            );
            let hide = HIDE_WANT.load(Ordering::Relaxed) && screen_is_being_shared();
            HIDE_STRIP.store(hide, Ordering::Relaxed);
            // WDA is OS-level: exclude both visible Pane windows while sharing,
            // including a panel opened mid-share. Cheap enough to re-apply.
            if hide {
                for label in ["main", "panel"] {
                    if let Some(window) = app.get_webview_window(label) {
                        platform::set_capture_excluded(&window, true);
                    }
                }
            }
            if hide == was_hidden {
                continue;
            }
            was_hidden = hide;
            let _guard = tray_strip_apply_lock().lock().await;
            let cached = last_strip().lock().map(|g| g.clone()).unwrap_or_default();
            if let Err(error) = apply_tray_strip(app.clone(), cached, hide, Vec::new(), false).await
            {
                let action = if hide { "hide" } else { "restore" };
                eprintln!("[pane] {action} tray strip: {error}");
            }
            if hide {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || set_main_tray_logo(&handle));
            } else {
                for label in ["main", "panel"] {
                    if let Some(window) = app.get_webview_window(label) {
                        platform::set_capture_excluded(&window, false);
                    }
                }
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || paint_cached_main_tray(&handle));
                let _ = app.emit("tray-strip-restore", ());
            }
        }
    });
}

#[derive(Clone, serde::Deserialize)]
struct StripEntry {
    id: String,
    logo: Vec<u8>, // 32x32 RGBA
    values: Vec<u32>,
    tooltip: String,
}

/// Every provider family that may appear in the tray strip. Frontend
/// strip ids are validated against this before becoming tray icon ids,
/// including `family@account` cards. Stale family-level strip icons are
/// removed for exactly this set.

async fn update_tray_strip(app: tauri::AppHandle, entries: Vec<StripEntry>) -> Result<(), String> {
    validate_strip_entries(&entries)?;
    let _guard = tray_strip_apply_lock().lock().await;
    let previous = last_strip()
        .lock()
        .map(|slot| slot.clone())
        .unwrap_or_default();
    let reset_ids = strip_reset_ids(&previous, &entries);
    let rebuild_order = !reset_ids.is_empty();
    let result = apply_tray_strip(
        app.clone(),
        entries.clone(),
        HIDE_STRIP.load(Ordering::Relaxed),
        reset_ids,
        rebuild_order,
    )
    .await;
    if result.is_err() {
        if clear_tray_strip_icons(app, &previous, &entries)
            .await
            .is_ok()
        {
            if let Ok(mut slot) = last_strip().lock() {
                slot.clear();
            }
        }
        return result;
    }
    let Ok(mut slot) = last_strip().lock() else {
        return result;
    };
    commit_strip_state_after_apply(&mut slot, &entries, result)
}

fn commit_strip_state_after_apply(
    current: &mut Vec<StripEntry>,
    next: &[StripEntry],
    result: Result<(), String>,
) -> Result<(), String> {
    result?;
    *current = next.to_vec();
    Ok(())
}

fn strip_is_active(strip_ok: bool, entries: &[StripEntry]) -> bool {
    strip_ok && !entries.is_empty()
}

fn strip_icon_ids_to_clear(known: &[StripEntry], attempted: &[StripEntry]) -> Vec<String> {
    let mut ids: Vec<String> = provider_catalog::provider_definitions()
        .iter()
        .map(|definition| definition.family_id.to_string())
        .collect();
    for entry in known.iter().chain(attempted) {
        if !ids.iter().any(|seen| seen == &entry.id) {
            ids.push(entry.id.clone());
        }
    }
    ids
}

#[tauri::command]
async fn sync_tray_surfaces(
    app: tauri::AppHandle,
    snapshots: Vec<providers::Snapshot>,
    projection: tray_projection::TrayProjectionConfig,
    entries: Vec<StripEntry>,
) -> Result<(), String> {
    let strip_result = update_tray_strip(app.clone(), entries.clone()).await;
    let main = tray_projection::project_main_tray(
        &snapshots,
        &projection,
        strip_is_active(strip_result.is_ok(), &entries),
    );
    let main_result = apply_main_tray_projection(&app, &main);
    match (main_result, strip_result) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(main_error), Err(strip_error)) => Err(format!("{main_error}; {strip_error}")),
    }
}

fn validate_strip_entries(entries: &[StripEntry]) -> Result<(), String> {
    if entries.len() > 4 {
        return Err("tray strip accepts at most 4 providers".into());
    }
    for (index, entry) in entries.iter().enumerate() {
        if !provider_catalog::valid_card_id(&entry.id) {
            return Err(format!("invalid tray strip provider id: {}", entry.id));
        }
        if entries[..index].iter().any(|seen| seen.id == entry.id) {
            return Err(format!("duplicate tray strip provider id: {}", entry.id));
        }
        if entry.logo.len() != 32 * 32 * 4 {
            return Err(format!("invalid tray strip logo for {}", entry.id));
        }
        if entry.values.is_empty() || entry.values.len() > 2 {
            return Err(format!("invalid tray strip values for {}", entry.id));
        }
    }
    Ok(())
}

fn strip_tray_key(id: &str) -> String {
    id.replace('@', "--")
}

fn strip_reset_ids(previous: &[StripEntry], next: &[StripEntry]) -> Vec<String> {
    let same_order = previous.len() == next.len()
        && previous.iter().zip(next).all(|(old, new)| old.id == new.id);
    if same_order {
        return Vec::new();
    }

    let mut ids = Vec::new();
    for entry in previous.iter().chain(next) {
        if !ids.contains(&entry.id) {
            ids.push(entry.id.clone());
        }
    }
    ids
}

fn strip_entry_application_order(entries: &[StripEntry], rebuild_order: bool) -> Vec<&StripEntry> {
    let mut ordered: Vec<&StripEntry> = entries.iter().collect();
    if rebuild_order {
        // Windows inserts each new tray icon to the left. Rebuild Provider
        // pairs from right to left so their visible order matches providerOrder.
        ordered.reverse();
    }
    ordered
}

async fn clear_tray_strip_icons(
    app: tauri::AppHandle,
    known: &[StripEntry],
    attempted: &[StripEntry],
) -> Result<(), String> {
    let ids = strip_icon_ids_to_clear(known, attempted);
    let handle = app.clone();
    let (sender, mut receiver) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        for id in &ids {
            let key = strip_tray_key(id);
            handle.remove_tray_by_id(&format!("strip-logo-{key}"));
            handle.remove_tray_by_id(&format!("strip-num-{key}"));
        }
        let _ = sender.blocking_send(());
    })
    .map_err(|error| error.to_string())?;
    receiver
        .recv()
        .await
        .ok_or_else(|| "tray strip clear ended before reporting a result".to_string())
}

async fn apply_tray_strip(
    app: tauri::AppHandle,
    entries: Vec<StripEntry>,
    hide_numbers: bool,
    reset_ids: Vec<String>,
    rebuild_order: bool,
) -> Result<(), String> {
    let handle = app.clone();
    let (sender, mut receiver) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        let result = (|| -> Result<(), String> {
            // Removal returns None when an icon is already absent; that is
            // the desired end state rather than an update failure.
            for definition in provider_catalog::provider_definitions() {
                let id = definition.family_id;
                if !entries.iter().any(|entry| entry.id == id) {
                    handle.remove_tray_by_id(&format!("strip-logo-{id}"));
                    handle.remove_tray_by_id(&format!("strip-num-{id}"));
                }
            }
            for id in &reset_ids {
                let key = strip_tray_key(id);
                handle.remove_tray_by_id(&format!("strip-logo-{key}"));
                handle.remove_tray_by_id(&format!("strip-num-{key}"));
            }

            for entry in strip_entry_application_order(&entries, rebuild_order) {
                let tray_key = strip_tray_key(&entry.id);
                let logo_id = format!("strip-logo-{tray_key}");
                let num_id = format!("strip-num-{tray_key}");
                let logo_icon = tauri::image::Image::new_owned(entry.logo.clone(), 32, 32);
                let num_icon = tauri::image::Image::new_owned(
                    if hide_numbers {
                        vec![0u8; 32 * 32 * 4]
                    } else {
                        draw_tray_numbers(&entry.values)
                    },
                    32,
                    32,
                );
                let tooltip = if hide_numbers {
                    entry
                        .tooltip
                        .split('\n')
                        .next()
                        .unwrap_or("Pane")
                        .to_string()
                } else {
                    entry.tooltip.clone()
                };

                let new_trays = if let Some(tray) = handle.tray_by_id(&num_id) {
                    tray.set_icon(Some(num_icon))
                        .map_err(|error| format!("set {} strip numbers: {error}", entry.id))?;
                    tray.set_tooltip(Some(&tooltip))
                        .map_err(|error| format!("set {} strip tooltip: {error}", entry.id))?;
                    if let Some(logo_tray) = handle.tray_by_id(&logo_id) {
                        logo_tray.set_tooltip(Some(&tooltip)).map_err(|error| {
                            format!("set {} strip logo tooltip: {error}", entry.id)
                        })?;
                        Vec::new()
                    } else {
                        vec![(logo_id, logo_icon)]
                    }
                } else {
                    vec![(num_id, num_icon), (logo_id, logo_icon)]
                };

                // New pairs are numbers first: Windows inserts each new tray
                // icon to the left, yielding "logo | numbers" on screen.
                for (tray_id, icon) in new_trays {
                    TrayIconBuilder::with_id(tray_id)
                        .icon(icon)
                        .tooltip(&tooltip)
                        .show_menu_on_left_click(false)
                        .on_tray_icon_event(|tray, event| {
                            if let TrayIconEvent::Click {
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                position,
                                ..
                            } = event
                            {
                                window_shell::toggle_popover(tray.app_handle(), position);
                            }
                        })
                        .build(&handle)
                        .map_err(|error| format!("build {} strip icon: {error}", entry.id))?;
                }
            }
            Ok(())
        })();
        let _ = sender.blocking_send(result);
    })
    .map_err(|error| error.to_string())?;
    receiver
        .recv()
        .await
        .ok_or_else(|| "tray strip update ended before reporting a result".to_string())?
}

// ---------------------------------------------------------------------------
// Usage fetching
// ---------------------------------------------------------------------------

/// A provider that just failed gets benched briefly instead of being
/// re-probed on every refresh: 60s for ordinary errors, 5 minutes for rate
/// limits (hammering a 429 makes it worse — learned that the hard way).
/// `rate_limited` benches survive a user-forced refresh; ordinary ones
/// must not stand between the user's click and a real fetch.
fn clear_soft_benches() {
    retain_rate_limited_benches(&mut fail_state().lock().unwrap_or_else(|error| error.into_inner()));
}

fn fail_state() -> &'static Mutex<HashMap<String, FailState>> {
    static STATE: OnceLock<Mutex<HashMap<String, FailState>>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn last_ok() -> &'static Mutex<HashMap<String, CachedSnap>> {
    static LAST_OK: OnceLock<Mutex<HashMap<String, CachedSnap>>> = OnceLock::new();
    LAST_OK.get_or_init(|| {
        let cache_file = providers::config_dir().join("last_snapshots.json");
        let loaded = std::fs::read_to_string(&cache_file)
            .ok()
            .and_then(|raw| snapshot_store::decode_cached_snapshots(&raw).ok())
            .unwrap_or_default();
        Mutex::new(loaded)
    })
}

/// The plan (subscription tier) of the last good snapshot for a family —
/// Codex reports team, Copilot reports Pro (Student), Antigravity reports
/// Google AI Pro, Grok reports X Premium/SuperGrok. Reads the in-memory
/// cache when warm, else the persisted last_snapshots.json.
fn cached_plan_for(family: &str) -> Option<String> {
    // The in-memory cache is fresher than the file, so it answers first.
    if let Ok(map) = last_ok().lock() {
        if let Some(entry) = map.get(family) {
            if entry.snap.status == "ok" {
                if let Some(plan) = &entry.snap.plan {
                    return Some(plan.clone());
                }
            }
        }
    }
    plans_on_disk().get(family).cloned()
}

/// `last_snapshots.json` parsed once per process. Without this the settings
/// batch re-read and re-parsed the same 30 KB file for every one of ~80
/// families, which dominated the cost after the per-family PATH scan was gone.
fn plans_on_disk() -> &'static std::collections::HashMap<String, String> {
    static PLANS: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    PLANS.get_or_init(|| {
        let mut plans = std::collections::HashMap::new();
        let path = providers::config_dir().join("last_snapshots.json");
        let Ok(raw) = std::fs::read_to_string(path) else {
            return plans;
        };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return plans;
        };
        let Some(entries) = doc.as_object() else {
            return plans;
        };
        for (family, entry) in entries {
            let Some(snap) = entry.get("snap") else { continue };
            if snap.get("status").and_then(serde_json::Value::as_str) != Some("ok") {
                continue;
            }
            if let Some(plan) = snap.get("plan").and_then(serde_json::Value::as_str) {
                plans.insert(family.clone(), plan.to_string());
            }
        }
        plans
    })
}

fn persist_last_ok_at(
    path: &std::path::Path,
    map: &HashMap<String, CachedSnap>,
) -> Result<(), String> {
    let serialized =
        serde_json::to_string(map).map_err(|e| format!("serialize snapshot cache: {e}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| "snapshot cache path has no parent".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("create snapshot cache dir: {e}"))?;
    state_file::write_json_atomic(path, serialized)
}

fn persist_last_ok(map: &HashMap<String, CachedSnap>) -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    let cache_file = providers::config_dir().join("last_snapshots.json");
    persist_last_ok_at(&cache_file, map)
}

fn forget_provider_snapshots(ids: &[String]) -> Result<(), String> {
    let mut map = last_ok().lock().unwrap_or_else(|e| e.into_inner());
    let mut next = map.clone();
    let mut changed = false;
    for id in ids {
        changed |= next.remove(id).is_some();
    }
    if changed {
        persist_last_ok(&next)?;
        *map = next;
    }
    drop(map);
    let mut failures = fail_state().lock().unwrap_or_else(|e| e.into_inner());
    for id in ids {
        failures.remove(id);
        alerts::forget_snapshot(id);
    }
    drop(failures);
    let mut polls = provider_polls().lock().unwrap_or_else(|error| error.into_inner());
    for id in ids {
        polls.remove(id);
    }
    Ok(())
}

fn forget_provider_snapshot(id: &str) -> Result<(), String> {
    forget_provider_snapshots(&[id.to_string()])
}

/// Removes one account card from the persisted layout. The bare family card
/// stays; only the `family@fingerprint` entry is reaped. Used when an account
/// is deleted, archived, or folded into the bare card by becoming default.
fn forget_account_layout(card_id: &str) -> Result<(), String> {
    let dir = providers::config_dir();
    let mut cfg = load_config_from(&dir);
    let mut changed = false;
    if let Some(order) = cfg
        .pointer_mut("/layout/providerOrder")
        .and_then(Value::as_array_mut)
    {
        let before = order.len();
        order.retain(|id| id.as_str() != Some(card_id));
        changed |= order.len() != before;
    }
    if let Some(providers) = cfg
        .pointer_mut("/layout/providers")
        .and_then(Value::as_object_mut)
    {
        changed |= providers.remove(card_id).is_some();
    }
    if let Some(disabled) = cfg.get_mut("disabled").and_then(Value::as_array_mut) {
        let before = disabled.len();
        disabled.retain(|id| id.as_str() != Some(card_id));
        changed |= disabled.len() != before;
    }
    if changed {
        persist_config_in(&dir, &cfg)?;
    }
    Ok(())
}

/// One/New API is two-level: family id `onenewapi` disables every key card.
fn card_is_disabled(id: &str, disabled: &[String]) -> bool {
    let family = family_of(id);
    disabled.iter().any(|d| d == id || d == &family)
}

// Owned id/name so dynamically discovered account cards (claude@<hash>)
// can ride the same guard as the static providers under a 'static spawn.
async fn guarded<F>(id: String, _name: String, fut: F) -> providers::Snapshot
where
    F: std::future::Future<Output = providers::Snapshot> + Send + 'static,
{
    let id = id.as_str();
    let mut snap = fut.await;
    // Long-window wall mirroring: while a weekly/monthly cap stands, short
    // windows would show a green mirage. Family-gated in
    // providers::WEEK_WALL_MIRROR_FAMILIES.
    providers::mirror_week_wall(id, &mut snap);
    snap
}

/// Last-good Kimi snapshot on disk. Used to skip the leftover Moonshot
/// fetch only when that card has actually painted *recently* — a
/// credentials file, or a day-old cache entry, must not hide the wallet.
/// Display name for a card id, used when a gate failure has no snapshot.
fn snapshot_name_for(id: &str) -> String {
    provider_catalog::provider_definition(&family_of(id))
        .map(|definition| definition.display_name.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Keep the error bench truthful when a background waiter consumed a Manual
/// leader's result (the Manual path does not run `guarded`'s bench tail).
fn settle_bench_after(snap: &providers::Snapshot) {
    let now = now_ms() as i64;
    let mut map = fail_state().lock().unwrap_or_else(|e| e.into_inner());
    if snap.status == "error" {
        map.insert(
            snap.id.clone(),
            snapshot_store::bench_after_failure(
                snap.error.as_deref().unwrap_or_default(),
                snap.error_info.as_ref(),
                now,
                60_000,
            ),
        );
    } else {
        map.remove(&snap.id);
    }
}

fn provider_cooldown(id: &str) -> Option<String> {
    let map = fail_state().lock().unwrap_or_else(|error| error.into_inner());
    map.get(id).filter(|state| state.rate_limited && (now_ms() as i64) < state.until_ms)
        .map(|state| state.note.clone())
}

fn cached_kimi_ok() -> bool {
    let path = providers::config_dir().join("last_snapshots.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    cached_kimi_ok_from(&doc, now_ms)
}

/// Consecutive failed fetches per card id — the degrade threshold needs
/// two in a row, so one network blip never paints ⚠ (the cache serves
/// silently). A live result clears the entry.
fn failure_streaks() -> &'static std::sync::Mutex<std::collections::HashMap<String, u32>> {
    static STREAKS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> =
        std::sync::OnceLock::new();
    STREAKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Default-account model migration, run once per family at fetch. A main
/// key saved through the old gear field imports as the FIRST (default)
/// account; after the import the old `<provider>.json` file is REMOVED so
/// deleting the account actually deletes the key (no zombie that re-imports
/// on the next fetch). When that same key was already added as an account —
/// identical fingerprint — nothing is written, and the stored file is
/// removed too: the account card IS that key now.
fn accounts_with_imported_main_key(family: &str) -> Vec<accounts::AccountEntry> {
    if !provider_catalog::supports_api_key(family) { return Vec::new(); }
    let _mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    match accounts::load_with_imported_main_key_from(&providers::config_dir(), family) {
        Ok(list) => list,
        Err(error) => {
            eprintln!("[pane] {family} account migration failed: {error}");
            accounts::load_accounts(family)
        }
    }
}

// ── Key vault commands: thin wrappers over keyvault.rs's plain API. ────────

#[tauri::command]
fn keyvault_list() -> Result<Vec<keyvault::VaultRow>, String> {
    keyvault::list()
}

#[tauri::command]
fn keyvault_add(
    service: String,
    label: String,
    key: String,
    note: String,
) -> Result<Vec<keyvault::VaultRow>, String> {
    let rows = keyvault::add(&service, &label, &key, &note)?;
    // The vault is the primary key source for the search/MCP quota
    // providers — drop their cached snapshots so the next tick picks the
    // new key set up instead of serving the old pool for 45 more minutes.
    providers::searchquota::invalidate_service(service.trim());
    Ok(rows)
}

#[tauri::command]
fn keyvault_remove(id: String) -> Result<Vec<keyvault::VaultRow>, String> {
    // Which service the id belongs to must be read BEFORE removal.
    let service = keyvault::service_of(&id);
    let rows = keyvault::remove(&id)?;
    if let Some(service) = service {
        providers::searchquota::invalidate_service(&service);
    }
    Ok(rows)
}

#[tauri::command]
fn keyvault_copy(id: String) -> Result<String, String> {
    keyvault::copy(&id)
}

#[tauri::command]
fn keyvault_status() -> keyvault::VaultStatus {
    keyvault::status()
}

#[tauri::command]
fn keyvault_set_password(password: String) -> Result<keyvault::VaultStatus, String> {
    keyvault::set_password(&password)
}

/// (Re)set the Q&A recovery questions — the master password is verified
/// against the on-disk canary first, so a stale session cannot rewrite them.
#[tauri::command]
fn keyvault_set_recovery(
    password: String,
    questions: Vec<(String, String)>,
) -> Result<keyvault::VaultStatus, String> {
    keyvault::set_recovery(&password, &questions)
}

/// The challenge surface for the forgot-password flow: (id, question) pairs,
/// readable while locked. Answers never leave this function unsealed.
#[tauri::command]
fn keyvault_recovery_questions() -> Vec<(String, String)> {
    keyvault::recovery_questions()
}

/// Forgot-password reset: every answer must verify, then the recovered old
/// password is used internally to re-seal the vault under `new_password`.
/// Rate-limited (5 misses → 5-minute cooldown) because answers are words.
#[tauri::command]
fn keyvault_recovery_reset(
    answers: Vec<String>,
    new_password: String,
) -> Result<keyvault::VaultStatus, String> {
    keyvault::recovery_reset(&answers, &new_password)
}

const BACKUP_SETTINGS_EXCLUDE: &[&str] = &[
    "proxy",
    "layout",
    "localShortcuts",
    "shortcut",
    "categoryShortcut",
    "colorPalette",
    "popoverPos",
    "popoverPin",
    "popoverLock",
    "panelIntent",
    "lastStartupBootId",
    "mainScrollTop",
    "pinned",
    "windowForm",
    "popoverSize",
    "lastView",
];

struct BackupSecretStore;

impl backup::BackupSecrets for BackupSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        match secretstore::get(key) {
            secretstore::Secret::Found(value) => Ok(Some(value)),
            secretstore::Secret::Missing => Ok(None),
            secretstore::Secret::Unavailable => Err("credential vault unavailable".into()),
        }
    }

    fn put(&mut self, key: &str, value: &str) -> Result<(), String> {
        secretstore::put(key, value)
    }

    fn remove(&mut self, key: &str) {
        secretstore::remove(key)
    }
}

fn sanitized_backup_settings(settings: std::collections::BTreeMap<String, Value>) -> std::collections::BTreeMap<String, Value> {
    settings
        .into_iter()
        .filter(|(key, _)| {
            CONFIG_KEYS.contains(&key.as_str()) && !BACKUP_SETTINGS_EXCLUDE.contains(&key.as_str())
        })
        .collect()
}

fn backup_settings_from(cfg: &Value) -> std::collections::BTreeMap<String, Value> {
    let all = cfg
        .as_object()
        .map(|object| {
            object
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    sanitized_backup_settings(all)
}

fn backup_selection(accounts: bool, keys: bool, settings: bool) -> backup::Selection {
    backup::Selection { accounts, keys, settings }
}

fn write_backup_file(path: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|error| format!("write {path}: {error}"))
}

fn read_backup_file(path: &str) -> Result<Vec<u8>, String> {
    let metadata = std::fs::metadata(path).map_err(|error| format!("read {path}: {error}"))?;
    if metadata.len() > backup::MAX_BACKUP_BYTES as u64 {
        return Err("backup file is too large".into());
    }
    std::fs::read(path).map_err(|error| format!("read {path}: {error}"))
}

fn backup_export_inner(
    path: &str,
    password: &str,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<(), String> {
    let selection = backup_selection(accounts, keys, settings);
    let settings_map = backup_settings_from(&get_config());
    let _account_lock = account_lifecycle::mutation_lock()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let bytes = backup::export_with_password(
        &providers::config_dir(),
        settings_map,
        selection,
        &BackupSecretStore,
        password,
    )?;
    write_backup_file(path, &bytes)
}

fn backup_apply_inner(
    app: &tauri::AppHandle,
    path: &str,
    password: &str,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<backup::ApplyResult, String> {
    let bytes = read_backup_file(path)?;
    let _account_lock = account_lifecycle::mutation_lock()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut result = backup::apply_with(
        &providers::config_dir(),
        &bytes,
        password,
        backup_selection(accounts, keys, settings),
        &mut BackupSecretStore,
        |settings| {
            let sanitized = sanitized_backup_settings(settings.clone());
            if sanitized.is_empty() {
                return Ok(());
            }
            let cfg = set_config_inner(Value::Object(sanitized.into_iter().collect()))?;
            apply_tray_locale(app, &cfg);
            Ok(())
        },
    )?;
    result.settings = sanitized_backup_settings(result.settings);
    Ok(result)
}

#[tauri::command]
async fn backup_export_dialog(
    app: tauri::AppHandle,
    password: String,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let picked = app
            .dialog()
            .file()
            .set_file_name(&format!(
                "pane-backup-{}.pane-backup",
                chrono::Local::now().format("%Y%m%d-%H%M")
            ))
            .add_filter("Pane backup", &["pane-backup", "json"])
            .blocking_save_file();
        let Some(picked) = picked else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|error| error.to_string())?;
        let path_text = path.display().to_string();
        backup_export_inner(&path_text, &password, accounts, keys, settings)?;
        Ok(Some(path_text))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn backup_preview_dialog(
    app: tauri::AppHandle,
    password: String,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<Option<backup::PreviewFile>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let picked = app
            .dialog()
            .file()
            .add_filter("Pane backup", &["pane-backup", "json"])
            .blocking_pick_file();
        let Some(picked) = picked else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|error| error.to_string())?;
        let bytes = read_backup_file(&path.display().to_string())?;
        let preview = backup::preview(
            &providers::config_dir(),
            &bytes,
            &password,
            backup_selection(accounts, keys, settings),
        )?;
        Ok(Some(backup::PreviewFile {
            path: path.display().to_string(),
            preview,
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn backup_apply_path(
    app: tauri::AppHandle,
    path: String,
    password: String,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<backup::ApplyResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        backup_apply_inner(&app, &path, &password, accounts, keys, settings)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Native "Save as…" for an exported text file (recovery-code TXT). The
/// dialog runs on a blocking thread; a cancelled dialog returns null, not
/// an error. The webview never touches the dialog plugin directly — this
/// app command is the only seam, same rule as the rest of the IPC surface.
#[tauri::command]
async fn save_text_file(
    app: tauri::AppHandle,
    contents: String,
    suggested_name: String,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let picked = app
            .dialog()
            .file()
            .set_file_name(&suggested_name)
            .add_filter("Text", &["txt"])
            .blocking_save_file();
        let Some(picked) = picked else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|e| e.to_string())?;
        std::fs::write(&path, contents).map_err(|e| format!("write {}: {e}", path.display()))?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// v3 setup wizard, one shot: create the vault (unlock code + exactly three
/// questions + enrolled recovery code) in a single atomic file write. The
/// printed recovery code comes back exactly once. Only valid while no vault
/// exists at all.
/// Plan / execute the AI-agent troubleshooting-skill install. `plan` is
/// read-only and shown to the user before anything is written; `install`
/// backs up replaced files and is idempotent.
#[tauri::command]
fn agent_skill_plan() -> Result<Vec<String>, String> {
    agent_skill::plan()
}

#[tauri::command]
fn agent_skill_install() -> Result<Vec<String>, String> {
    agent_skill::install()
}

#[tauri::command]
async fn font_pack_list() -> Result<Vec<font_packs::InstalledFontPack>, String> {
    font_packs::font_pack_list().await
}

#[tauri::command]
async fn font_pack_download(app: tauri::AppHandle, url: String, sha256: String) -> Result<font_packs::FontPackManifest, String> {
    let pack = font_packs::font_pack_download(url, sha256).await?;
    let _ = app.emit("font-packs-updated", ());
    Ok(pack)
}

#[tauri::command]
async fn font_pack_install(app: tauri::AppHandle, zip_path: String) -> Result<font_packs::FontPackManifest, String> {
    let pack = font_packs::font_pack_install(zip_path).await?;
    let _ = app.emit("font-packs-updated", ());
    Ok(pack)
}

#[tauri::command]
async fn font_pack_remove(app: tauri::AppHandle, id: String) -> Result<(), String> {
    font_packs::font_pack_remove(id).await?;
    let _ = app.emit("font-packs-updated", ());
    Ok(())
}

/// WorkBuddy's web-session fallback (ticket 06): the Customize panel's
/// explicit enable / import / clear surface. The cookie itself never
/// travels back to the frontend — only its presence does.
#[tauri::command]
fn workbuddy_web_status() -> providers::workbuddy_web::WebStatus {
    providers::workbuddy_web::status()
}

#[tauri::command]
fn workbuddy_web_set_enabled(enabled: bool) -> Result<(), String> {
    providers::workbuddy_web::set_enabled(enabled)
}

#[tauri::command]
fn workbuddy_web_import_chrome() -> Result<u32, String> {
    providers::workbuddy_web::import_from_chrome()
}

#[tauri::command]
fn workbuddy_web_save_cookie(cookie: String) -> Result<(), String> {
    providers::workbuddy_web::save_cookie(cookie)
}

#[tauri::command]
fn workbuddy_web_clear() -> Result<(), String> {
    providers::workbuddy_web::clear()
}

async fn migrate_web_session(family: &str) -> Result<(), String> {
    match family {
        "tokenrhythm" => providers::tokenrhythm::migrate_legacy_session().await,
        "xfyun" => providers::xfyun::migrate_legacy_session().await,
        "xfyun-speech" => providers::xfyun_speech::migrate_legacy_session().await,
        "opendesign" => providers::opendesign::migrate_legacy_session().await,
        _ => Ok(()),
    }
}

/// Generic web-session login surface. Each family owns its login window and
/// session reader; this command face only routes by family so the frontend
/// does not grow another `<family>_login` branch for every provider.
#[tauri::command]
fn web_session_login_status(family: String) -> Result<providers::tokenrhythm::LoginStatus, String> {
    match family.as_str() {
        "tokenrhythm" => Ok(providers::tokenrhythm::status()),
        "xfyun" => Ok(providers::xfyun::status()),
        "xfyun-speech" => Ok(providers::xfyun_speech::status()),
        "bibigpt" => Ok(providers::bibigpt::status()),
        "opendesign" => Ok(providers::opendesign::status()),
        _ => Err(format!("{family} is not a web-session provider")),
    }
}

/// Opens the sign-in window and waits for the console to report a session.
/// Async: WebviewWindowBuilder::build() deadlocks inside synchronous
/// commands on Windows (see ensure_panel_window).
#[tauri::command]
async fn web_session_login(family: String, app: tauri::AppHandle) -> Result<(), String> {
    match family.as_str() {
        "tokenrhythm" => providers::tokenrhythm::login(&app).await,
        "xfyun" => providers::xfyun::login(&app).await,
        "xfyun-speech" => providers::xfyun_speech::login(&app).await,
        "bibigpt" => providers::bibigpt::login(&app).await,
        "opendesign" => providers::opendesign::login(&app).await,
        _ => Err(format!("{family} is not a web-session provider")),
    }
}

#[tauri::command]
fn web_session_login_clear(family: String) -> Result<(), String> {
    match family.as_str() {
        "tokenrhythm" => providers::tokenrhythm::clear(),
        "xfyun" => providers::xfyun::clear(),
        "xfyun-speech" => providers::xfyun_speech::clear(),
        "bibigpt" => providers::bibigpt::clear(),
        "opendesign" => providers::opendesign::clear(),
        _ => Err(format!("{family} is not a web-session provider")),
    }
}

#[tauri::command]
fn keyvault_v3_setup(
    code: String,
    questions: Vec<(String, String)>,
) -> Result<(keyvault::VaultStatus, String), String> {
    keyvault::setup_v3(&code, &questions)
}

/// v3: enroll a fresh recovery code. The printed code is returned exactly
/// once (never stored); re-enrolling rotates the id/salt, revoking the old
/// code against the new file.
#[tauri::command]
fn keyvault_v3_enable_recovery_code(
    password: String,
) -> Result<(keyvault::VaultStatus, String), String> {
    keyvault::enable_recovery_code(&password)
}

#[tauri::command]
fn keyvault_v3_disable_recovery_code(password: String) -> Result<keyvault::VaultStatus, String> {
    keyvault::disable_recovery_code(&password)
}

/// v3 forgot-code reset. Exactly one factor: `answers` are (question_id,
/// answer) pairs — any two of three suffice — or `recovery_code` (typed or
/// lifted from the exported TXT; the same normalization applies). The DEK
/// never changes, so entries/questions stay byte-identical. Rate-limited
/// like the v2 flow.
#[tauri::command]
fn keyvault_v3_reset_unlock_code(
    answers: Option<Vec<(String, String)>>,
    recovery_code: Option<String>,
    new_code: String,
) -> Result<keyvault::VaultStatus, String> {
    if answers.is_none() == recovery_code.is_none() {
        return Err("provide exactly one recovery factor (answers or recovery code)".into());
    }
    keyvault::reset_unlock_code_v3(
        answers.as_deref().unwrap_or(&[]),
        recovery_code.as_deref(),
        &new_code,
    )
}

#[tauri::command]
async fn keyvault_unlock(password: String) -> Result<keyvault::VaultStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let status = keyvault::unlock(&password)?;
        providers::searchquota::invalidate_all();
        Ok(status)
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
async fn keyvault_unlock_with_answers(answers: Vec<(String, String)>) -> Result<keyvault::VaultStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let status = keyvault::unlock_with_recovery_answers(&answers)?;
        providers::searchquota::invalidate_all();
        Ok(status)
    }).await.map_err(|error| error.to_string())?
}

#[tauri::command]
fn keyvault_lock() -> keyvault::VaultStatus {
    let status = keyvault::lock();
    providers::searchquota::invalidate_all();
    status
}

#[tauri::command]
fn keyvault_reveal(id: String) -> Result<String, String> {
    keyvault::reveal(&id)
}

#[tauri::command]
fn keyvault_set_note(id: String, note: String) -> Result<Vec<keyvault::VaultRow>, String> {
    keyvault::set_note(&id, &note)
}

#[tauri::command]
fn keyvault_rename(id: String, label: String) -> Result<Vec<keyvault::VaultRow>, String> {
    let rows = keyvault::rename_key(&id, &label)?;
    if let Some(row) = rows.iter().find(|row| row.id == id) {
        providers::searchquota::invalidate_service(&row.service);
    }
    Ok(rows)
}

/// Called by the UI. Refreshes every enabled provider at the same time and
/// returns whatever each one found — data, "not signed in", or an error.
/// The disabled argument is accepted for compatibility but ignored:
/// config.json is the single source of truth, so the background refresh
/// loop and the UI can never disagree about who is enabled.
/// Shape of the `usage-updated` broadcast (#104-17). The origin window is part
/// of the payload so a window can tell its own refresh's echo from somebody
/// else's update: the caller already holds the snapshots `fetch_usage` returned,
/// so re-adopting them means a second render of the same numbers, and on the
/// panel that render can land on top of the user's own card interaction.
#[derive(serde::Serialize)]
struct UsageUpdate {
    /// Window label that caused the refresh ("main", "panel", …), or
    /// "backend" for the timer and tray paths that have no webview.
    origin: String,
    /// Unix milliseconds, for diagnosing out-of-order deliveries.
    at: u64,
    snapshots: Vec<providers::Snapshot>,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Coalesce usage-updated broadcasts: a refresh burst (timer + focus + a
/// manual click) must not repaint every open window three times. The last
/// payload wins; the first subscriber sees it ~200 ms later. Origins are
/// coalesced too — whoever triggered last is the one named, which is the
/// window that most needs to be skipped as an echo.
fn emit_usage_coalesced(app: &tauri::AppHandle, origin: &str, snapshots: &[providers::Snapshot]) {
    static PENDING: OnceLock<Mutex<Option<(String, Vec<providers::Snapshot>)>>> = OnceLock::new();
    static SCHEDULED: AtomicBool = AtomicBool::new(false);
    *PENDING
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) =
        Some((origin.to_string(), snapshots.to_vec()));
    if SCHEDULED.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        SCHEDULED.store(false, Ordering::SeqCst);
        let payload = PENDING
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some((origin, snapshots)) = payload {
            let update = UsageUpdate { origin, at: now_millis(), snapshots };
            let _ = app.emit("usage-updated", &update);
        }
    });
}

#[tauri::command]
async fn fetch_usage(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    disabled: Option<Vec<String>>,
    clear_benches: Option<bool>,
    probe_all: Option<bool>,
    reuse: Option<bool>,
) -> Vec<providers::Snapshot> {
    if reuse == Some(true) {
        let cfg = config_with_defaults(load_config());
        let disabled = effective_disabled_list(&cfg);
        let snapshots: Vec<_> = provider_polls().lock().unwrap_or_else(|error| error.into_inner())
            .values().filter_map(|poll| poll.snapshot.as_ref())
            .filter(|snapshot| !card_is_disabled(&snapshot.id, &disabled))
            .cloned().collect();
        return if snapshots.is_empty() { cached_usage() } else { snapshots };
    }
    // Only an explicit user click (Refresh button, Ctrl+R, the overview ⟳)
    // may knock again on ordinary-error benches; timer and refocus passes
    // stay bench-respecting so a failing provider isn't re-probed on every
    // focus. 429 cooldowns survive either way.
    if clear_benches.unwrap_or(false) {
        clear_soft_benches();
    }
    let snapshots = run_usage_fetch_inner_mode(&app, disabled, probe_all.unwrap_or(false), None).await;
    // The caller applies the returned snapshots itself, so the broadcast names
    // it and that window skips its own echo (#104-17).
    emit_usage_coalesced(&app, window.label(), &snapshots);
    snapshots
}

/// Refreshes ONE provider card on demand (the ⟳ button in the card head).
/// Dispatches to the same snapshot function the full refresh cycle uses,
/// but skips alert checking and the snapshot cache — those
/// belong to the global cycle. The returned snapshot is merged into the
/// frontend's `lastSnapshots` by the caller.
#[tauri::command]
async fn refresh_provider(provider_id: String, check_session: Option<bool>) -> Result<providers::Snapshot, String> {
    let family = family_of(&provider_id);
    let allow_disabled = check_session == Some(true) && family != provider_id
        && login_accounts::tracks_web_session(&family);
    if let Some(note) = provider_cooldown(&provider_id) {
        return Err(note);
    }
    // One fetch per card: a second ⟳ while the periodic scan is already
    // asking this provider joins that result instead of doubling the request.
    let id = provider_id.clone();
    let name = snapshot_name_for(&id);
    let gate_id = id.clone();
    let snap = refresh_gate::run(&gate_id, refresh_gate::Kind::Manual, async move {
        let mut snap = match fetch_provider_snapshot(id.clone(), allow_disabled).await {
            Ok(snap) => snap,
            Err(error) => providers::Snapshot::error(&id, &name, error),
        };
        if snap.status == "error" {
            return snap;
        }
        // Same long-wall mirroring the global cycle applies in guarded() — a
        // manual ⟳ must not paint the green mirage back over the wall.
        providers::mirror_week_wall(&id, &mut snap);
        snap
    })
    .await?;
    settle_bench_after(&snap);
    if snap.status == "error" {
        return Err(snap.error.unwrap_or_else(|| "refresh failed".into()));
    }
    if !allow_disabled {
        if let Ok(mut polls) = provider_polls().lock() {
            if let Some(poll) = polls.get_mut(&snap.id) {
                poll.snapshot = Some(snap.clone());
            }
        }
    }
    Ok(snap)
}

/// Connectivity test from the card menu: one real authenticated request with
/// the stored credential, timed. Disabled cards are allowed — the point is
/// testing a key BEFORE enabling the provider. For vendors whose quota
/// window only starts ticking on the first request (GLM 5h, Doubao), this
/// is also what opens the clock without burning a chat turn by hand.
/// Returns "ok:<ms>" or "<error>:<ms>" so the frontend can localize.
#[tauri::command]
async fn test_provider(provider_id: String) -> Result<String, String> {
    let started = std::time::Instant::now();
    let snap = fetch_provider_snapshot(provider_id, true).await?;
    let ms = started.elapsed().as_millis();
    Ok(match snap.status.as_str() {
        "ok" => format!("ok:{ms}"),
        // A credential that connects but cannot read quota is not a failed
        // test — the Customize panel must say what is missing instead of
        // painting it red (user rule 2026-10-15).
        "needs_setup" => format!(
            "needs_setup:{}:{ms}",
            snap.error.unwrap_or_else(|| "one more step needed".into())
        ),
        _ => format!("{}:{ms}", snap.error.unwrap_or_else(|| "unknown error".into())),
    })
}

async fn fetch_provider_snapshot(provider_id: String, allow_disabled: bool) -> Result<providers::Snapshot, String> {
    let family = family_of(&provider_id);
    if provider_catalog::is_web_session(&family) { migrate_web_session(&family).await?; }
    let before = account_index::managed_identities().remove(&provider_id);
    let result = fetch_provider_snapshot_unchecked(provider_id.clone(), allow_disabled).await?;
    if before != account_index::managed_identities().remove(&provider_id) {
        return Err("account changed while the query was running; retry".into());
    }
    Ok(result)
}

async fn fetch_provider_snapshot_unchecked(provider_id: String, allow_disabled: bool) -> Result<providers::Snapshot, String> {
    let family = family_of(&provider_id);
    let cfg = config_with_defaults(load_config());
    let disabled = effective_disabled_list(&cfg);
    if !allow_disabled
        && disabled.iter().any(|d| d == &family)
        && family_of(&provider_id) != "onenewapi"
    {
        return Err(format!("{family} is disabled"));
    }
    if family == "claude" && providers::claude::is_archived(&provider_id) {
        return Err(format!("claude account {provider_id} is archived"));
    }
    if accounts::archived_external_card_ids(&providers::config_dir()).contains(&provider_id) {
        return Err(format!("account {provider_id} is archived"));
    }

    // The bare card is accounts[0] whenever this family has pasted accounts.
    if provider_id == family && provider_catalog::provider_definition(&family)
        .is_some_and(|p| p.supports_api_key && p.supports_extra_accounts) {
        if let Some(entry) = accounts_with_imported_main_key(&family).first().cloned() {
            let identity = accounts::card_id_for_account(&family, &entry);
            let snap = account_snapshot(family.clone(), family.clone(), family.clone(),
                entry.api_key, entry.base_url).await;
            if accounts_with_imported_main_key(&family).first()
                .is_none_or(|current| accounts::card_id_for_account(&family, current) != identity) {
                return Err("account changed while the query was running; retry".into());
            }
            return Ok(snap);
        }
    }
    // No pasted default → the native provider path.
    if provider_id == family {
        let snap = provider_dispatch::native_snapshot(&family)
            .ok_or_else(|| format!("no single-provider refresh for {family}"))?.await;
        if provider_catalog::provider_definition(&family)
            .is_some_and(|p| p.supports_api_key && p.supports_extra_accounts)
            && !accounts_with_imported_main_key(&family).is_empty() {
            return Err("account changed while the query was running; retry".into());
        }
        return Ok(snap);
    }

    // Antigravity credential slots.
    if family == "antigravity" {
        let slot = antigravity_accounts::load_slots()
            .into_iter()
            .find(|s| antigravity_accounts::card_id_for_slot(s) == provider_id)
            .ok_or_else(|| format!("no antigravity slot {provider_id}"))?;
        let name = if slot.label.trim().is_empty() {
            "Antigravity — captured".to_string()
        } else {
            format!("Antigravity — {}", slot.label.trim())
        };
        return Ok(
            providers::antigravity::snapshot_for_slot(&slot.refresh_token, &provider_id, &name)
                .await,
        );
    }

    // Cursor imported accounts.
    if family == "cursor" {
        let account = cursor_accounts::load_accounts()
            .into_iter()
            .find(|a| cursor_accounts::card_id_for_account(a) == provider_id)
            .ok_or_else(|| format!("no cursor account {provider_id}"))?;
        let name = if account.label.trim().is_empty() {
            format!("Cursor — {}", account.email)
        } else {
            format!("Cursor — {}", account.label.trim())
        };
        return Ok(
            providers::cursor::snapshot_with_token_as(
                &account.access_token,
                account.refresh_token.as_deref(),
                &provider_id,
                &name,
                account.membership.as_deref(),
            )
            .await,
        );
    }

    // Claude / Codex extra accounts.
    if family == "claude" {
        if let Some(account) = providers::claude::discover_extra_accounts()
            .into_iter()
            .find(|a| a.id == provider_id)
        {
            return Ok(
                providers::claude::snapshot_at(account.dir, provider_id.clone(), account.name).await,
            );
        }
        if let Some(account) = providers::claude::discover_desktop_accounts()
            .into_iter()
            .find(|a| a.id == provider_id)
        {
            return Ok(providers::claude::snapshot_desktop_at(
                account.dir,
                provider_id.clone(),
                account.name,
                account.account_uuid,
            )
            .await);
        }
        return Err(format!("no claude account {provider_id}"));
    }
    if family == "codex" {
        if let Some(account) = providers::codex::discover_extra_accounts()
            .into_iter()
            .find(|a| a.id == provider_id)
        {
            return Ok(
                providers::codex::snapshot_at(account.dir, provider_id.clone(), account.name).await,
            );
        }
        // Pane-managed logins (auth center) mint their codex@ cards from the
        // account store; discovery only covers CLI homes.
        let login = codex_accounts::load_with_imported_single_login()
            .into_iter()
            .find(|l| codex_accounts::card_id_for_account(l) == provider_id)
            .ok_or_else(|| format!("no codex account {provider_id}"))?;
        return Ok(providers::codex::snapshot_with_login(login).await);
    }

    // Pane-managed Copilot/Grok logins (auth center): one card per stored
    // account, fetched under its own identity.
    if login_accounts::takes_login_accounts(&family) {
        let login = login_accounts::load_with_imported_single_login(&family)
            .into_iter()
            .find(|l| login_accounts::card_id_for_account(&family, &l) == provider_id)
            .ok_or_else(|| format!("no {family} account {provider_id}"))?;
        return Ok(match family.as_str() {
            "opendesign" => providers::opendesign::snapshot_with_login(login).await,
            "tokenrhythm" => providers::tokenrhythm::snapshot_with_login(login).await,
            "xfyun" => providers::xfyun::snapshot_with_login(login).await,
            "xfyun-speech" => providers::xfyun_speech::snapshot_with_login(login).await,
            "copilot" => providers::copilot::snapshot_with_login(login).await,
            "kiro" => providers::kiro::snapshot_with_login(login).await,
            "qoder" => providers::qoder::snapshot_with_login(login).await,
            // Every CodeBuddy-family member is one row in the family table.
            fam if codebuddy_login::family(fam).is_some() => {
                let f = codebuddy_login::known_family(fam);
                providers::codebuddy::snapshot_with_login(f, login).await
            }
            "windsurf" => providers::windsurf::snapshot_with_login(login).await,
            "trae" => providers::trae::snapshot_with_login(login).await,
            "zed" => providers::zed::snapshot_with_login(login).await,
            _ => providers::grok::snapshot_with_login(login).await,
        });
    }

    // One/New API relay accounts: cards come from the site store, keyed by
    // relay key id (or site id for token-only sites). The bare family id
    // resolves to the first card — the merged card's default tab.
    if family == "onenewapi" {
        let cards = providers::onenewapi::key_cards()?;
        let card = cards
            .iter()
            .find(|card| card.id == provider_id)
            .or_else(|| cards.first())
            .ok_or_else(|| "no One/New API sites configured".to_string())?;
        let client = providers::http_no_redirect();
        return Ok(providers::onenewapi::snapshot_key_with_client(
            client,
            card.clone(),
        )
        .await);
    }

    // API-key multi-account families (kimi@fp, deepseek@fp, …).
    if accounts::provider_takes_accounts(&family) {
        let locale = i18n::resolved_locale(&config_with_defaults(load_config()));
        let accounts = accounts::load_accounts(&family);
        let index = accounts
            .iter()
            .position(|a| accounts::card_id_for_account(&family, a) == provider_id)
            .ok_or_else(|| format!("no {family} account {provider_id}"))?;
        let acct = &accounts[index];
        let name = format!(
            "{} — {}",
            accounts::family_display_name(&family),
            accounts::display_label(&acct.label, index + 1, locale)
        );
        let snap = account_snapshot(
            family.clone(),
            provider_id.clone(),
            name,
            acct.api_key.clone(),
            acct.base_url.clone(),
        )
        .await;
        if accounts::snapshot_identities(&family, &accounts::load_accounts(&family))
            .get(&provider_id) != Some(&provider_id) {
            return Err("account changed while the query was running; retry".into());
        }
        return Ok(snap);
    }

    Err(format!("no single-provider refresh for {provider_id}"))
}

/// Only one usage refresh runs at a time: the background loop and a manual
/// Refresh press would otherwise race the same provider endpoints and the
/// snapshot cache.
fn usage_fetch_lock() -> &'static tauri::async_runtime::Mutex<()> {
    static LOCK: OnceLock<tauri::async_runtime::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tauri::async_runtime::Mutex::new(()))
}

/// The full refresh with no webview involved. The tray popover spends most
/// of its life hidden, where WebView2 throttles the frontend's setInterval
/// to a halt — so the auto-refresh loop in setup() drives this directly.
type PollIdentity = (Option<String>, Option<u64>);

#[derive(Default)]
struct ProviderPoll {
    identity: PollIdentity,
    cadence: adaptive_interval::Cadence,
    snapshot: Option<providers::Snapshot>,
}

fn provider_polls() -> &'static Mutex<HashMap<String, ProviderPoll>> {
    static POLLS: OnceLock<Mutex<HashMap<String, ProviderPoll>>> = OnceLock::new();
    POLLS.get_or_init(Default::default)
}

// ---------------------------------------------------------------------------
// Discovery prompts: one-time "we found a service you can already read"
// ---------------------------------------------------------------------------

fn archived_family_names(base: &std::path::Path) -> HashSet<String> {
    accounts::load_archived_from(base)
        .into_iter()
        .map(|entry| entry.provider)
        .chain(
            accounts::load_archived_external_from(base)
                .into_iter()
                .map(|entry| entry.provider),
        )
        .collect()
}

fn save_discovery_state(state: &discovery_prompts::DiscoveryState) -> Result<(), String> {
    config::set_config_in(
        &providers::config_dir(),
        json!({ "discoveryPrompts": discovery_prompts::state_to_value(state) }),
    )
    .map(|_| ())
}

fn emit_discovery_state(app: &tauri::AppHandle, state: &discovery_prompts::DiscoveryState) {
    let _ = app.emit("discovery-prompts-updated", &state.active);
}

/// Probe whitelisted, currently-off families once: local clue + a real
/// read-only quota read. State updates are persisted and a single aggregate
/// notification fires only for families never surfaced before. Failures are
/// swallowed so discovery can never disturb the normal refresh flow.
async fn scan_discovery_prompts(app: &tauri::AppHandle) {
    let cfg = config_with_defaults(load_config());
    let previous = discovery_prompts::state_from_config(&cfg);
    let mut state = previous.clone();
    let base = providers::config_dir();
    let stored: HashSet<String> = discovery_prompts::WHITELIST
        .iter()
        .filter(|family| source_probe::has_stored_credentials(family))
        .map(|family| (*family).to_string())
        .collect();
    let archived = archived_family_names(&base);
    let probes = source_probe::probe_families(discovery_prompts::WHITELIST.iter().copied());
    let clues = discovery_prompts::pre_candidates(&cfg, &state, &probes, &stored, &archived);
    let mut candidates = Vec::new();
    for mut clue in clues {
        // Same read path as a card refresh, but without touching config or
        // starting login flows; any failure (401/403/429/network/no plan)
        // simply drops this family from the prompt.
        match fetch_provider_snapshot(clue.family.clone(), true).await {
            Ok(snapshot) if discovery_prompts::reading_is_valid(&snapshot) => {
                clue.plan = snapshot.plan.filter(|plan| !plan.trim().is_empty());
                candidates.push(clue);
            }
            _ => {}
        }
    }
    discovery_prompts::prune_prompted(&mut state, &cfg, &stored, &archived);
    let (next_state, newly) = discovery_prompts::apply_scan(state, candidates);
    if next_state != previous {
        if let Err(error) = save_discovery_state(&next_state) {
            eprintln!("[pane] discovery prompts: save state failed: {error}");
        }
    }
    if !newly.is_empty() {
        use tauri_plugin_notification::NotificationExt;
        let names = newly
            .iter()
            .map(|candidate| candidate.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let (title, body) = i18n::discovery_prompt_notification(&cfg, &names);
        if let Err(error) = app.notification().builder().title(title).body(body).show() {
            eprintln!("[pane] discovery prompt notification: {error}");
        }
    }
    emit_discovery_state(app, &next_state);
}

fn maybe_spawn_discovery_scan(app: &tauri::AppHandle) {
    // Scanning hits the network for every detected candidate, so throttle it
    // to once per six hours per process — normally just the first refresh.
    static LAST_SCAN_MS: AtomicU64 = AtomicU64::new(0);
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let last = LAST_SCAN_MS.load(Ordering::Relaxed);
    if last != 0 && now.saturating_sub(last) < 6 * 60 * 60 * 1000 {
        return;
    }
    if LAST_SCAN_MS
        .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        scan_discovery_prompts(&app).await;
    });
}

fn discovery_prompts_snapshot() -> Vec<discovery_prompts::DiscoveryCandidate> {
    let cfg = config_with_defaults(load_config());
    discovery_prompts::state_from_config(&cfg).active
}

#[tauri::command]
fn discovery_prompts_state() -> Vec<discovery_prompts::DiscoveryCandidate> {
    discovery_prompts_snapshot()
}

#[tauri::command]
fn discovery_prompts_accept(
    app: tauri::AppHandle,
    families: Vec<String>,
) -> Result<Vec<discovery_prompts::DiscoveryCandidate>, String> {
    let cfg = config_with_defaults(load_config());
    let mut state = discovery_prompts::state_from_config(&cfg);
    discovery_prompts::accept_families(&mut state, &families);
    save_discovery_state(&state)?;
    emit_discovery_state(&app, &state);
    Ok(state.active)
}

#[tauri::command]
fn discovery_prompts_dismiss(
    app: tauri::AppHandle,
    families: Vec<String>,
) -> Result<Vec<discovery_prompts::DiscoveryCandidate>, String> {
    let cfg = config_with_defaults(load_config());
    let mut state = discovery_prompts::state_from_config(&cfg);
    discovery_prompts::dismiss_families(&mut state, &families);
    save_discovery_state(&state)?;
    emit_discovery_state(&app, &state);
    Ok(state.active)
}

#[tauri::command]
fn discovery_prompts_mark_closed(
    app: tauri::AppHandle,
    families: Vec<String>,
) -> Result<Vec<discovery_prompts::DiscoveryCandidate>, String> {
    let cfg = config_with_defaults(load_config());
    let mut state = discovery_prompts::state_from_config(&cfg);
    discovery_prompts::close_families(&mut state, &families);
    save_discovery_state(&state)?;
    emit_discovery_state(&app, &state);
    Ok(state.active)
}

/// `probe_all` ignores the config's own disabled list and probes every
/// provider that is not in `extra_disabled`. It exists for the first-run
/// detection pass, which must see providers the static default-disabled
/// list would otherwise skip before anything is spawned (that list is a
/// convenience for untouched installs, never a detection gate).
async fn run_usage_fetch_inner_mode(
    app: &tauri::AppHandle,
    extra_disabled: Option<Vec<String>>,
    probe_all: bool,
    scheduled_at: Option<std::time::Instant>,
) -> Vec<providers::Snapshot> {
    let _guard = usage_fetch_lock().lock().await;
    let cfg = config_with_defaults(load_config());
    let mut disabled: Vec<String> = if probe_all {
        Vec::new()
    } else {
        effective_disabled_list(&cfg)
    };
    if let Some(extra) = extra_disabled {
        for e in extra {
            if !disabled.iter().any(|d| d == &e) {
                disabled.push(e);
            }
        }
    }

    for family in provider_catalog::WEB_SESSION_FAMILIES {
        if !disabled.iter().any(|disabled_family| disabled_family.as_str() == *family) {
            // One-time single-session migration must precede the identity stamp.
            let _ = migrate_web_session(family).await;
        }
    }
    // Each provider future is boxed onto the heap and spawned as its own
    // task. A single tokio::join! over 28 inlined futures builds one huge
    // combined state machine on the calling thread's stack — at 28 providers
    // that overflowed the main thread's 1 MB stack and killed the app.
    type BoxedSnap =
        std::pin::Pin<Box<dyn std::future::Future<Output = providers::Snapshot> + Send>>;
    // Disabled providers are skipped BEFORE anything is spawned — a merely
    // post-filtered provider still did all its work invisibly: network
    // calls, file reads, and in Kiro's case spawning a CLI whose own
    // auto-updater downloaded a fresh installer to %TEMP% on every refresh
    // (gigabytes within days). Futures are lazy, so building and dropping
    // a disabled entry here runs none of its code.
    let base: Vec<(&str, BoxedSnap)> = provider_dispatch::registrations().map(|definition| {
        let future = provider_dispatch::native_snapshot(definition.family_id)
            .expect("registered provider has a snapshot adapter");
        (definition.family_id, Box::pin(guarded(
            definition.family_id.into(), definition.display_name.into(), future,
        )) as BoxedSnap)
    }).collect();
    let archived_claude = providers::claude::archived_ids();
    // Skip the leftover Moonshot fetch only when the last Kimi card
    // actually painted — a credentials file alone is not enough (expired
    // login / network blip would otherwise hide the wallet with nothing
    // to fall back to). The post-fetch retain still drops it whenever
    // this cycle's Kimi snapshot is ok.
    let kimi_card_live = cached_kimi_ok();
    // Default-account model (ccSwitch's accounts + default_account_id):
    // for multi-account families the accounts list owns every key. When it
    // is non-empty the family's own fetch (stored main key, CLI OAuth
    // fallback) is skipped and accounts[0] publishes under the bare family
    // id — the main card IS the default account, so one key can never show
    // twice.
    let mut extra_accounts: Vec<(&str, Vec<accounts::AccountEntry>)> = Vec::new();
    for definition in provider_catalog::provider_definitions()
        .iter()
        .filter(|definition| definition.supports_extra_accounts)
    {
        let list = accounts_with_imported_main_key(definition.family_id);
        if !list.is_empty() {
            extra_accounts.push((definition.family_id, list));
        }
    }
    let multi_account_families: HashSet<&str> =
        extra_accounts.iter().map(|(family, _)| *family).collect();
    let mut expected_key_identities: HashMap<String, String> = extra_accounts.iter()
        .flat_map(|(family, entries)| accounts::snapshot_identities(family, entries)).collect();
    for definition in provider_catalog::provider_definitions().iter()
        .filter(|p| p.supports_api_key && p.supports_extra_accounts) {
        expected_key_identities.entry(definition.family_id.into()).or_default();
    }
    expected_key_identities.extend(account_index::managed_identities());
    if let Some(identity) = providers::claude::default_identity() {
        expected_key_identities.insert("claude".into(), identity);
    }
    let mut futs: Vec<(String, BoxedSnap)> = base
        .into_iter()
        .filter(|(id, _)| {
            (*id != "moonshot"
                || !providers::kimi::has_credentials()
                || disabled.iter().any(|d| d == "kimi")
                || !kimi_card_live)
                && !(archived_claude.contains(*id) && providers::claude::is_family(id))
                && !multi_account_families.contains(*id)
        })
        .map(|(id, fut)| (id.to_string(), fut))
        .collect();
    // Extra Claude accounts (multi-login machines): each discovered config
    // dir renders its own card under a claude@<hash8> id, running the same
    // provider flow scoped to its dir. The default login keeps the bare id.
    for acct in providers::claude::discover_extra_accounts() {
        if archived_claude.contains(&acct.id) {
            continue;
        }
        let (id, name, dir) = (acct.id, acct.name, acct.dir);
        futs.push((
            id.clone(),
            Box::pin(guarded(
                id.clone(),
                name.clone(),
                providers::claude::snapshot_at(dir, id, name),
            )),
        ));
    }
    for acct in providers::claude::discover_desktop_accounts() {
        if archived_claude.contains(&acct.id) {
            continue;
        }
        let (id, name, dir, uuid) = (acct.id, acct.name, acct.dir, acct.account_uuid);
        futs.push((
            id.clone(),
            Box::pin(guarded(
                id.clone(),
                name.clone(),
                providers::claude::snapshot_desktop_at(dir, id, name, uuid),
            )),
        ));
    }
    for acct in providers::codex::discover_extra_accounts() {
        let (id, name, dir) = (acct.id, acct.name, acct.dir);
        futs.push((
            id.clone(),
            Box::pin(guarded(
                id.clone(),
                name.clone(),
                providers::codex::snapshot_at(dir, id, name),
            )),
        ));
    }
    // Pane-managed Codex logins (auth center): one card per stored account,
    // deduped against the CLI homes above and the default login — the same
    // ChatGPT account must never double-card.
    let mut codex_known: HashSet<String> = providers::codex::discover_extra_accounts()
        .into_iter()
        .map(|a| a.id)
        .collect();
    if let Some(default) = providers::codex::default_identity() {
        codex_known.insert(codex_accounts::card_id_for_account_id(&default));
    }
    for login in codex_accounts::load_with_imported_single_login() {
        let id = codex_accounts::card_id_for_account(&login);
        if !codex_known.insert(id.clone()) {
            continue;
        }
        let name = providers::codex::login_card_name(&login);
        futs.push((
            id.clone(),
            Box::pin(guarded(id.clone(), name, providers::codex::snapshot_with_login(login))),
        ));
    }
    // Pane-managed Copilot/Grok/Kiro logins (auth center): one card per
    // stored account. Dedup rules per family:
    // - the single OAuth slot renders as the BARE family card whenever it
    //   wins the default card's credential order, so a store entry that IS
    //   the slot's account (same identity, or same token for legacy slots
    //   that carry no account id) never double-cards;
    // - grok's CLI auth.json names its account uuid, and kiro's local
    //   database its profileArn, so a login for THAT account is skipped
    //   too (the bare card already renders it).
    for family in login_accounts::LOGIN_FAMILIES {
        let slot = oauth::load(family).map(|t| {
            (
                t.account_id.clone().unwrap_or_default(),
                t.access_token.clone(),
            )
        });
        let mut known: HashSet<String> = match family {
            "grok" => providers::grok::default_identity().into_iter().collect(),
            "kiro" => providers::kiro::default_identity().into_iter().collect(),
            "qoder" => providers::qoder::default_identity().await.into_iter().collect(),
            _ => HashSet::new(),
        };
        for (index, login) in login_accounts::load_with_imported_single_login(family).into_iter().enumerate() {
            // The first web-session account is already the bare family card.
            if provider_catalog::is_web_session(family) && index == 0 { continue; }
            if let Some((slot_acct, slot_tok)) = &slot {
                let same_as_slot = (!slot_acct.is_empty() && slot_acct == &login.account_id)
                    || slot_tok == &login.access_token;
                if same_as_slot {
                    continue;
                }
            }
            if !known.insert(login.account_id.clone()) {
                continue;
            }
            let id = login_accounts::card_id_for_account(family, &login);
            let (name, fut): (
                String,
                std::pin::Pin<Box<dyn std::future::Future<Output = providers::Snapshot> + Send>>,
            ) = match family {
                providers::opendesign::ID => (
                    providers::opendesign::login_card_name(&login),
                    Box::pin(providers::opendesign::snapshot_with_login(login)),
                ),
                "tokenrhythm" => (
                    providers::tokenrhythm::login_card_name(&login),
                    Box::pin(providers::tokenrhythm::snapshot_with_login(login)),
                ),
                "xfyun" => (
                    providers::xfyun::login_card_name(&login),
                    Box::pin(providers::xfyun::snapshot_with_login(login)),
                ),
                "xfyun-speech" => (
                    providers::xfyun_speech::login_card_name(&login),
                    Box::pin(providers::xfyun_speech::snapshot_with_login(login)),
                ),
                "copilot" => (
                    providers::copilot::login_card_name(&login),
                    Box::pin(providers::copilot::snapshot_with_login(login)),
                ),
                "kiro" => (
                    providers::kiro::login_card_name(&login),
                    Box::pin(providers::kiro::snapshot_with_login(login)),
                ),
                "qoder" => (
                    providers::qoder::login_card_name(&login),
                    Box::pin(providers::qoder::snapshot_with_login(login)),
                ),
                // CodeBuddy family: the table owns host, platform and name.
                fam if codebuddy_login::family(fam).is_some() => {
                    let f = codebuddy_login::known_family(fam);
                    (
                        providers::codebuddy::login_card_name(f, &login),
                        Box::pin(providers::codebuddy::snapshot_with_login(f, login)),
                    )
                }
                "windsurf" => (
                    providers::windsurf::login_card_name(&login),
                    Box::pin(providers::windsurf::snapshot_with_login(login)),
                ),
                "trae" => (
                    providers::trae::login_card_name(&login),
                    Box::pin(providers::trae::snapshot_with_login(login)),
                ),
                "zed" => (
                    providers::zed::login_card_name(&login),
                    Box::pin(providers::zed::snapshot_with_login(login)),
                ),
                _ => (
                    providers::grok::login_card_name(&login),
                    Box::pin(providers::grok::snapshot_with_login(login)),
                ),
            };
            futs.push((id.clone(), Box::pin(guarded(id.clone(), name, fut))));
        }
    }
    let mut expected_onenewapi_generations = HashMap::new();
    let mut expected_share_relay_identities = HashMap::new();
    let onenewapi_generation_before = commands::mutation_generation();
    let onenewapi_active_before = commands::active_mutations();
    if !disabled.iter().any(|d| d == "onenewapi") {
        if let Ok(cards) = providers::onenewapi::prepare_key_cards().await {
            let archived_cards = accounts::archived_external_card_ids(&providers::config_dir());
            let cards: Vec<_> = cards.into_iter().filter(|card| !archived_cards.contains(&card.id)).collect();
            expected_onenewapi_generations =
                commands::snapshot_generations(cards.iter().map(|card| card.id.clone()));
            let onenewapi_generation_after = commands::mutation_generation();
            let onenewapi_active_after = commands::active_mutations();
            let stable = onenewapi_active_before == 0
                && onenewapi_active_after == 0
                && onenewapi_generation_before == onenewapi_generation_after;
            if stable {
                let clients = providers::onenewapi::refresh_clients(&cards);
                for card in cards {
                    expected_share_relay_identities.insert(card.id.clone(), lan_share::relay_identity(&card));
                    let client = clients
                        .get(&card.origin)
                        .cloned()
                        .unwrap_or_else(providers::http_no_redirect);
                    let (id, name) = (card.id.clone(), card.name.clone());
                    futs.push((
                        id.clone(),
                        Box::pin(guarded(
                            id,
                            name,
                            providers::onenewapi::snapshot_key_with_client(client, card),
                        )),
                    ));
                }
            } else {
                expected_onenewapi_generations.clear();
            }
        }
    }
    // Extra API-key accounts: index 0 (the default account) publishes
    // under the bare family id — it IS the main card. The rest render
    // their own stable <provider>@<fingerprint> cards running the same
    // snapshot_with_key flow a pasted key uses.
    let locale = i18n::resolved_locale(&cfg);
    for (family, list) in &extra_accounts {
        for (i, acct) in list.iter().enumerate() {
            let (id, name) = if i == 0 {
                (
                    family.to_string(),
                    accounts::family_display_name(family),
                )
            } else {
                (
                    accounts::card_id_for_account(family, acct),
                    format!(
                        "{} — {}",
                        accounts::family_display_name(family),
                        accounts::display_label(&acct.label, i + 1, locale)
                    ),
                )
            };
            futs.push((
                id.clone(),
                Box::pin(guarded(
                    id.clone(),
                    name.clone(),
                    account_snapshot(
                        family.to_string(),
                        id.clone(),
                        name.clone(),
                        acct.api_key.clone(),
                        acct.base_url.clone(),
                    ),
                )),
            ));
        }
    }
    // Antigravity credential slots: captured Google accounts that are NOT
    // logged into the IDE. Each refreshes with its own refresh token and
    // queries Cloud Code directly, so slots work while the IDE is closed.
    // The bare antigravity card above stays the logged-in account — a slot
    // whose refresh token matches the current login IS that account, so it
    // spawns no card (same layout as Kimi: one card per account, never a
    // duplicate of the main card).
    let current_ag_refresh = providers::antigravity::current_refresh_token();
    let ag_slots = antigravity_accounts::load_slots();
    for slot in &ag_slots {
        if current_ag_refresh
            .as_deref()
            .is_some_and(|current| current == slot.refresh_token.trim())
        {
            continue;
        }
        let refresh = slot.refresh_token.clone();
        let id = antigravity_accounts::card_id_for_slot(slot);
        let name = if slot.label.trim().is_empty() {
            "Antigravity — captured".to_string()
        } else {
            format!("Antigravity — {}", slot.label.trim())
        };
        // The future must own its inputs: refresh/id/name are local here.
        let future = {
            let refresh = refresh.clone();
            let id = id.clone();
            let name = name.clone();
            async move { providers::antigravity::snapshot_for_slot(&refresh, &id, &name).await }
        };
        futs.push((
            id.clone(),
            Box::pin(guarded(id.clone(), name.clone(), future)),
        ));
    }
    // Cursor imported accounts: each queries with its own token pair.
    // The bare cursor card above stays the locally logged-in account.
    for acct in cursor_accounts::load_accounts() {
        let id = cursor_accounts::card_id_for_account(&acct);
        let label = if acct.label.trim().is_empty() {
            acct.email.clone()
        } else {
            acct.label.trim().to_string()
        };
        let name = if label.is_empty() {
            "Cursor — imported".to_string()
        } else {
            format!("Cursor — {label}")
        };
        let future = {
            let access = acct.access_token.clone();
            let refresh = acct.refresh_token.clone();
            let membership = acct.membership.clone();
            let id = id.clone();
            let name = name.clone();
            async move {
                providers::cursor::snapshot_with_token_as(
                    &access,
                    refresh.as_deref(),
                    &id,
                    &name,
                    membership.as_deref(),
                )
                .await
            }
        };
        futs.push((
            id.clone(),
            Box::pin(guarded(id.clone(), name.clone(), future)),
        ));
    }
    let futs: Vec<(String, BoxedSnap)> = futs
        .into_iter()
        .filter(|(id, _)| !card_is_disabled(id, &disabled))
        .collect();
    let mut all = Vec::with_capacity(futs.len());
    let mut queued = Vec::new();
    let mut identities = HashMap::new();
    {
        let mut polls = provider_polls().lock().unwrap_or_else(|error| error.into_inner());
        let maximum_minutes = refresh_minutes_from(&cfg).min(5);
        for (id, fut) in futs {
            let identity = (expected_key_identities.get(&id).cloned(), expected_onenewapi_generations.get(&id).copied());
            let previous = polls.get(&id).filter(|poll| poll.identity == identity);
            let waiting = scheduled_at.zip(previous).is_some_and(|(now, poll)| !poll.cadence.due(now, maximum_minutes));
            let cooldown = provider_cooldown(&id);
            if waiting || cooldown.is_some() {
                if let Some(snapshot) = previous.and_then(|poll| poll.snapshot.as_ref()) {
                    all.push(snapshot.clone());
                } else if let Some(note) = cooldown {
                    all.push(providers::Snapshot::error(&id, &snapshot_name_for(&id), note));
                }
            } else {
                queued.push((id.clone(), fut));
            }
            identities.insert(id, identity);
        }
        if scheduled_at.is_some() {
            polls.retain(|id, poll| identities.get(id) == Some(&poll.identity));
        }
    }
    let handles: Vec<_> = queued.into_iter()
        .map(|(id, fut)| {
            let name = snapshot_name_for(&id);
            tauri::async_runtime::spawn(async move {
                let snap = match refresh_gate::run(&id, refresh_gate::Kind::Background, fut).await {
                    Ok(snap) => snap,
                    Err(error) if error == "deferred by newer manual refresh" => return None,
                    Err(error) => providers::Snapshot::error(&id, &name, error),
                };
                settle_bench_after(&snap);
                Some(snap)
            })
        })
        .collect();
    let mut observed = HashMap::new();
    for h in handles {
        if let Ok(Some(snap)) = h.await {
            observed.insert(snap.id.clone(), snap.status == "error" || snap.stale);
            all.push(snap);
        }
    }
    retain_current_key_accounts(&mut all, &expected_key_identities);
    // Before the history/cache section: keys of one APIGOTO account must
    // not record credit/daily samples twice, so fold duplicates first.
    // Remember which ids entered this cycle so fold-dropped ones can be
    // evicted from the snapshot cache after the late pass below.
    let apigoto_ids_in_cycle: HashSet<String> = all
        .iter()
        .filter(|s| s.id == "apigoto" || s.id.starts_with("apigoto@"))
        .map(|s| s.id.clone())
        .collect();
    providers::apigoto::fold_same_account_keys(&mut all);
    let current_onenewapi_generations = commands::snapshot_generations(
        all.iter()
            .filter(|snapshot| family_of(&snapshot.id) == "onenewapi")
            .map(|snapshot| snapshot.id.clone()),
    );
    let stale_onenewapi_ids = commands::retain_current_results(
        &mut all,
        &expected_onenewapi_generations,
        &current_onenewapi_generations,
    );
    if !stale_onenewapi_ids.is_empty() {
        let mut failures = fail_state().lock().unwrap_or_else(|e| e.into_inner());
        for id in stale_onenewapi_ids {
            failures.remove(&id);
        }
    }

    for s in all.iter().filter(|snapshot| observed.contains_key(&snapshot.id)) {
        let log_id = if family_of(&s.id) == "onenewapi" {
            "onenewapi"
        } else {
            s.id.as_str()
        };
        eprintln!(
            "[pane] {}: {} ({} metrics){}",
            log_id,
            s.status,
            s.metrics.len(),
            s.error
                .as_deref()
                .map(|e| format!(" — {e}"))
                .unwrap_or_default()
        );
    }

    // Transient server errors (a 503, a timeout) shouldn't blank a card the
    // user was just reading: fall back to the last good snapshot, marked
    // stale so the UI can say "Outdated" with the real error on hover. The
    // cache is persisted to disk so it survives app restarts; entries older
    // than a day are too misleading to show and get skipped.
    {
        let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
        let cache = last_ok();
        // Cache identity stamp (upstream's Phase 1): if a DIFFERENT account
        // signed into a default home since the cache was written, that
        // family's cached last-good snapshot belongs to the old account —
        // drop it instead of painting the wrong account's numbers under the
        // bare id. Extra-account cards are immune: their ids are derived
        // from the account identity itself.
        {
            let stamp_file = providers::config_dir().join("cache_identities.json");
            let current = json!({
                "claude": providers::claude::default_identity(),
                "codex": providers::codex::default_identity(),
            });
            let stored: Value = std::fs::read_to_string(&stamp_file)
                .ok()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_else(|| json!({}));
            let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
            let _ = snapshot_store::reconcile_identities(
                &mut map, &stored, &current, persist_last_ok, |stamp| {
                    state_file::write_json_atomic(
                        &stamp_file,
                        serde_json::to_string_pretty(stamp).map_err(|error| error.to_string())?,
                    )
                },
            );
        }
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        providers::stamp_observations(&mut all, now_ms);
        if let Ok(mut map) = cache.lock() {
            retain_current_key_accounts(&mut all, &expected_key_identities);
            let mut dirty = false;
            let mut credit_samples = Vec::new();
            let mut daily_samples = Vec::new();
            let mut failures = failure_streaks().lock().unwrap_or_else(|error| error.into_inner());
            for s in all.iter_mut().filter(|snapshot| observed.contains_key(&snapshot.id)) {
                if family_of(&s.id) == "onenewapi" {
                    let current = commands::snapshot_generations([s.id.clone()]);
                    if expected_onenewapi_generations.get(&s.id) != current.get(&s.id) {
                        continue;
                    }
                }
                let (changed, credits, daily) = snapshot_store::merge_snapshot(
                    s, &mut map, &mut failures, now_ms,
                );
                dirty |= changed;
                credit_samples.extend(credits.into_iter().map(|reading| (s.id.clone(), reading)));
                daily_samples.extend(daily.into_iter().map(|days| (s.id.clone(), days)));
            }
            let observed_samples: Vec<_> = all.iter()
                .filter(|snapshot| observed.contains_key(&snapshot.id)).cloned().collect();
            meter_samples::record(&observed_samples, now_ms);
            if dirty {
                if let Err(error) = persist_last_ok(&map) {
                    eprintln!("[pane] snapshot cache refresh: {error}");
                }
                usage_history::record_meter_samples(&credit_samples);
                usage_history::record_daily_samples(&daily_samples);
            }
        }
    }

    retain_current_key_accounts(&mut all, &expected_key_identities);
    // A mutation can begin after the first post-request check. Recheck after
    // the cache critical section so an old result is neither published nor
    // included in alerts while its replacement is being saved.
    let current_onenewapi_generations = commands::snapshot_generations(
        all.iter()
            .filter(|snapshot| family_of(&snapshot.id) == "onenewapi")
            .map(|snapshot| snapshot.id.clone()),
    );
    let stale_onenewapi_ids = commands::retain_current_results(
        &mut all,
        &expected_onenewapi_generations,
        &current_onenewapi_generations,
    );
    if !stale_onenewapi_ids.is_empty() {
        let mut failures = fail_state().lock().unwrap_or_else(|e| e.into_inner());
        for id in stale_onenewapi_ids {
            failures.remove(&id);
        }
    }

    // One Kimi card: Session / Weekly / API. Hide the leftover Moonshot
    // wallet card whenever the plan card is actually showing.
    fold_moonshot_into_kimi(&mut all);
    // Second APIGOTO fold: the cache section above may restore a transient
    // error back to its last good snapshot, resurrecting a same-account
    // duplicate this late pass folds away again.
    providers::apigoto::fold_same_account_keys(&mut all);
    // A fold-dropped APIGOTO id is a dead card; its cached last-good entry
    // would repaint as a duplicate on the next boot, so evict exactly the
    // ids this cycle's folds removed (a disabled family dropped nothing
    // and keeps its cache).
    let folded_away: Vec<String> = apigoto_ids_in_cycle
        .iter()
        .filter(|id| !all.iter().any(|s| s.id == **id))
        .cloned()
        .collect();
    if !folded_away.is_empty() {
        let _account_mutation =
            account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(mut map) = last_ok().lock() {
            let removed = folded_away
                .iter()
                .filter(|id| map.remove(id.as_str()).is_some())
                .count();
            if removed > 0 {
                if let Err(error) = persist_last_ok(&map) {
                    eprintln!("[pane] snapshot cache evict: {error}");
                }
            }
        }
    }

    if scheduled_at.is_some() {
        let current_disabled = effective_disabled_list(&config_with_defaults(load_config()));
        all.retain(|snapshot| !card_is_disabled(&snapshot.id, &current_disabled));
    }
    lan_share::publish(&all, &expected_key_identities, &expected_onenewapi_generations, &expected_share_relay_identities);
    httpapi::publish(&all);

    let mut failed_providers = std::collections::BTreeSet::new();
    if !probe_all {
        let mut polls = provider_polls().lock().unwrap_or_else(|error| error.into_inner());
        for snapshot in all.iter().filter(|snapshot| observed.contains_key(&snapshot.id)) {
            let Some(identity) = identities.get(&snapshot.id) else { continue };
            let poll = polls.entry(snapshot.id.clone()).or_default();
            if &poll.identity != identity {
                *poll = ProviderPoll { identity: identity.clone(), ..ProviderPoll::default() };
            }
            if let Some(started) = scheduled_at {
                if poll.cadence.observe(started, observed[&snapshot.id]) {
                    failed_providers.insert(snapshot_name_for(&snapshot.id));
                }
            }
            poll.snapshot = Some(snapshot.clone());
        }
    }
    if !failed_providers.is_empty() {
        use tauri_plugin_notification::NotificationExt;
        let names = failed_providers.into_iter().collect::<Vec<_>>().join(", ");
        let (title, body) = i18n::refresh_failed_notification(&cfg, &names);
        match app.notification().builder().title(title).body(body).show() {
            Ok(()) => eprintln!("[pane] refresh failure notification sent: {names}"),
            Err(error) => eprintln!("[pane] refresh failure notification: {error}"),
        }
    }

    for alert in alerts::evaluate(&all, &cfg) {
        use tauri_plugin_notification::NotificationExt;
        let _ = app
            .notification()
            .builder()
            .title(&alert.title)
            .body(&alert.body)
            .show();
    }

    if !probe_all {
        maybe_spawn_discovery_scan(app);
    }
    all
}

/// Builds the tray projection config from config.json — the same data the
/// frontend passes to sync_tray_surfaces, so the background loop can keep
/// the main tray numbers fresh while the window is hidden.
fn tray_projection_config_from(cfg: &Value) -> Option<tray_projection::TrayProjectionConfig> {
    let layout = cfg.get("layout").cloned().unwrap_or(Value::Null);
    serde_json::from_value(json!({
        "disabled": cfg.get("disabled").cloned().unwrap_or_else(|| json!([])),
        "providerOrder": layout.get("providerOrder").cloned().unwrap_or_else(|| json!([])),
        "providers": layout.get("providers").cloned().unwrap_or_else(|| json!({})),
        "pinned": cfg.get("pinned").cloned().unwrap_or(Value::Null),
        "locale": i18n::resolved_locale(cfg),
    }))
    .ok()
}


/// One full refresh pass without a webview: fetch every provider, sync the
/// main tray numbers, and emit "usage-updated" so any open window can adopt
/// the fresh snapshots. Shared by the background loop and the tray menu's
/// "Refresh all quotas".
async fn fetch_and_broadcast_usage(app: &tauri::AppHandle, scheduled_at: Option<std::time::Instant>) {
    let mut snapshots = run_usage_fetch_inner_mode(app, None, false, scheduled_at).await;
    // The tray strip's provider logos are rasterized by the webview,
    // so the background loop only refreshes the main tray icon and
    // treats the last applied strip as the strip state.
    let cfg = config_with_defaults(load_config());
    providers::upstream_status::attach(
        &mut snapshots,
        cfg.get("upstreamStatusProbe").and_then(serde_json::Value::as_bool).unwrap_or(true),
    )
    .await;
    if let Some(projection_cfg) = tray_projection_config_from(&cfg) {
        let strip_active = last_strip().lock().map(|s| !s.is_empty()).unwrap_or(false);
        let projection =
            tray_projection::project_main_tray(&snapshots, &projection_cfg, strip_active);
        if let Err(error) = apply_main_tray_projection(app, &projection) {
            eprintln!("[pane] background tray sync: {error}");
        }
    }
    // Rebuild outside the native right-click event. Replacing a Win32 menu
    // while it is opening causes the white flash / immediate dismissal seen
    // when `set_menu` runs from MouseButtonState::Down.
    rebuild_tray_menu(&app);
    // No webview asked for this pass, so no window may skip it.
    emit_usage_coalesced(&app, "backend", &snapshots);
}

/// The native scheduler keeps working while both windows are closed.
fn spawn_auto_refresh(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(adaptive_interval::TICK);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let started = ticks.tick().await.into_std();
            fetch_and_broadcast_usage(&app, Some(started)).await;
        }
    });
}

/// The previous run's last-good snapshots, straight from the disk cache —
/// the instant first paint at launch. Cards show numbers in milliseconds
/// instead of a blank "Refreshing…" while the slowest provider answers
/// (at boot, with the network still coming up, that wait ran 30-40 s).
/// Everything is marked stale; the first live fetch replaces it.
#[tauri::command]
fn cached_usage() -> Vec<providers::Snapshot> {
    const MAX_STALE_MS: i64 = SNAPSHOT_CACHE_MS;
    let Ok(raw) = std::fs::read_to_string(providers::config_dir().join("last_snapshots.json"))
    else {
        return Vec::new();
    };
    let Ok(map) = snapshot_store::decode_cached_snapshots(&raw) else {
        return Vec::new();
    };

    let cfg = config_with_defaults(load_config());
    let disabled: Vec<String> = effective_disabled_list(&cfg);
    let configured_onenewapi: HashSet<String> = providers::onenewapi::key_cards()
        .map(|cards| cards.into_iter().map(|card| card.id).collect())
        .unwrap_or_default();
    let configured_extra_accounts = account_index::configured_card_ids();

    // Same account-swap rule as the live path: if a different account
    // signed into a default home since the cache was written, that
    // family's bare-id entry belongs to the old account — never paint it,
    // not even for the seconds until the live fetch lands.
    let stored: Value =
        std::fs::read_to_string(providers::config_dir().join("cache_identities.json"))
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_else(|| json!({}));
    let current = json!({
        "claude": providers::claude::default_identity(),
        "codex": providers::codex::default_identity(),
    });

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut out: Vec<providers::Snapshot> = map
        .into_iter()
        .filter(|(id, c)| {
            now_ms - c.at <= MAX_STALE_MS
                && !card_is_disabled(id, &disabled)
                && commands::cached_id_is_configured(id, &configured_onenewapi)
                && cached_extra_account_id_is_configured(id, &configured_extra_accounts)
                && !snapshot_store::identity_changed(&stored, &current, id)
        })
        .map(|(_, c)| {
            let mut s = c.snap;
            s.stale = true;
            // A warm start is a preheat, not a fault: the neutral
            // "cached · refreshing" chip replaces the failure-driven ⚠.
            s.boot_cache = true;
            s
        })
        .collect();
    fold_moonshot_into_kimi(&mut out);
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[derive(serde::Serialize)]
struct SpendUpdate {
    origin: String,
    at: u64,
    providers: Vec<spend::ProviderSpend>,
}

/// Coalesce `spend-updated` broadcasts (~250 ms debounce, mirroring CC
/// Switch's `usage_events::notify_log_recorded`) so overlapping local scans
/// and background pricing/Cursor completions never thrash open windows.
fn emit_spend_coalesced(app: &tauri::AppHandle, origin: &str, providers: &[spend::ProviderSpend]) {
    static PENDING: OnceLock<Mutex<Option<(String, Vec<spend::ProviderSpend>)>>> = OnceLock::new();
    static SCHEDULED: AtomicBool = AtomicBool::new(false);
    *PENDING
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner()) =
        Some((origin.to_string(), providers.to_vec()));
    if SCHEDULED.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        SCHEDULED.store(false, Ordering::SeqCst);
        let payload = PENDING
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some((origin, providers)) = payload {
            let update = SpendUpdate { origin, at: now_millis(), providers };
            let _ = app.emit("spend-updated", &update);
        }
    });
}

fn spend_signature(providers: &[spend::ProviderSpend]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for sp in providers {
        sp.id.hash(&mut hasher);
        sp.today.tokens.to_bits().hash(&mut hasher);
        sp.today.cost.to_bits().hash(&mut hasher);
        sp.yesterday.tokens.to_bits().hash(&mut hasher);
        sp.yesterday.cost.to_bits().hash(&mut hasher);
        sp.last30.tokens.to_bits().hash(&mut hasher);
        sp.last30.cost.to_bits().hash(&mut hasher);
        sp.unpriced.hash(&mut hasher);
    }
    hasher.finish()
}

fn last_spend_sig() -> &'static Mutex<Option<u64>> {
    static SIG: OnceLock<Mutex<Option<u64>>> = OnceLock::new();
    SIG.get_or_init(|| Mutex::new(None))
}

fn last_cursor_csv() -> &'static Mutex<Option<String>> {
    static CSV: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    CSV.get_or_init(|| Mutex::new(None))
}

fn record_and_maybe_emit_spend(
    app: &tauri::AppHandle,
    origin: &str,
    providers: &[spend::ProviderSpend],
    force_emit: bool,
) {
    let sig = spend_signature(providers);
    let changed = {
        let mut guard = last_spend_sig().lock().unwrap_or_else(|e| e.into_inner());
        let prev = *guard;
        *guard = Some(sig);
        prev != Some(sig)
    };
    if force_emit || changed {
        emit_spend_coalesced(app, origin, providers);
    }
}

async fn run_spend_scan_and_merge(
    cursor_csv: Option<String>,
    refresh_pricing: bool,
) -> Vec<spend::ProviderSpend> {
    let mut finished = None;
    for attempt in 0..2 {
        let generation = crate::wsl::generation();
        let wsl_enabled = crate::wsl::enabled();
        let csv = cursor_csv.clone();
        let scanned = tauri::async_runtime::spawn_blocking(move || {
            let token = crate::wsl::begin_scan(generation);
            let result = if refresh_pricing {
                spend::collect_daily(csv)
            } else {
                spend::collect_local_daily(csv)
            };
            crate::wsl::end_scan(token);
            (result, crate::wsl::generation() == generation)
        })
        .await
        .unwrap_or_default();
        finished = Some((scanned.0, wsl_enabled));
        if scanned.1 && crate::wsl::generation() == generation {
            break;
        }
        if attempt == 0 {
            eprintln!("[pane] spend: WSL setting changed mid-scan; rescanning");
        }
    }
    let (result, wsl_enabled) = finished.unwrap_or_default();
    if let Err(err) = spend_history::merge_daily(
        &result.1,
        if wsl_enabled { "all" } else { "native" },
    ) {
        eprintln!("[pane] spend history: {err}");
    }
    result.0
}

/// Refreshes remote pricing catalogs and optional Cursor CSV off the critical
/// path of `fetch_spend()`, then broadcasts `spend-updated` when data changes.
fn spawn_spend_remote_enrich(app: tauri::AppHandle) {
    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    static LAST_AT: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();
    let too_soon = {
        let guard = LAST_AT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60))
    };
    if too_soon || IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let cfg = config_with_defaults(load_config());
        let cursor_disabled = effective_disabled_list(&cfg).iter().any(|v| v == "cursor"); // provider-specific: Cursor CSV export is the only network spend source
        let csv = if cursor_disabled {
            None
        } else {
            providers::cursor::fetch_usage_csv().await
        };
        if let Some(ref text) = csv {
            *last_cursor_csv().lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
        } else if cursor_disabled {
            *last_cursor_csv().lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        let cached_csv = last_cursor_csv().lock().unwrap_or_else(|e| e.into_inner()).clone();
        let providers = run_spend_scan_and_merge(cached_csv, true).await;
        record_and_maybe_emit_spend(&app, "backend", &providers, false);
        *LAST_AT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
        IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

/// Computes local spend (Today / Yesterday / Last 30 Days) from the CLIs'
/// own session logs without waiting on pricing catalog or Cursor network
/// requests. Remote enrichment runs in the background and emits `spend-updated`
/// if anything changes.
#[tauri::command]
async fn fetch_spend(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Vec<spend::ProviderSpend> {
    eprintln!("[pane] spend: local scan starting");
    let started = std::time::Instant::now();
    let cached_csv = last_cursor_csv().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let result = run_spend_scan_and_merge(cached_csv, false).await;
    record_and_maybe_emit_spend(&app, window.label(), &result, false);
    spawn_spend_remote_enrich(app);
    eprintln!(
        "[pane] spend: {} providers in {:?}",
        result.len(),
        started.elapsed()
    );
    result
}

/// Background local spend loop (60 s tick): keeps spend warm even while the
/// popover is hidden in the tray, and emits `spend-updated` (250 ms debounce)
/// only when numbers actually change.
fn spawn_spend_refresh(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(std::time::Duration::from_secs(60));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticks.tick().await; // let boot paint finish first
        loop {
            ticks.tick().await;
            let cached_csv = last_cursor_csv().lock().unwrap_or_else(|e| e.into_inner()).clone();
            let result = run_spend_scan_and_merge(cached_csv, false).await;
            record_and_maybe_emit_spend(&app, "backend", &result, false);
        }
    });
}

/// Read-only RTK command-output savings. Independent of Total Spend and the
/// quota ledger; never touches `spend`, `usage_history` or config.
#[tauri::command]
async fn fetch_modeldial_quota(force: Option<bool>) -> Option<modeldial_quota::QuotaReference> {
    modeldial_quota::cached_reference(force.unwrap_or(false)).await
}

#[tauri::command]
async fn fetch_modeldial_radar() -> modeldial_radar::Radar {
    modeldial_radar::fetch().await
}

#[tauri::command]
async fn read_magpie_routing(app: tauri::AppHandle, cursor: Option<magpie_routing::Cursor>, background: Option<bool>) -> magpie_routing::Read {
    if background.unwrap_or(false) || main_popover_visible(&app) { magpie_routing::read(cursor).await }
    else { magpie_routing::Read::Hidden }
}

#[tauri::command]
async fn fetch_rtk_savings(force: Option<bool>) -> rtk_savings::RtkSavings {
    rtk_savings::fetch(force.unwrap_or(false)).await
}

#[tauri::command]
fn rtk_integration_targets() -> Vec<rtk_savings::RtkIntegrationTarget> {
    rtk_savings::integration_targets()
}

#[tauri::command]
async fn install_rtk() -> Result<(), String> {
    rtk_savings::install_rtk().await
}

#[tauri::command]
async fn install_rtk_integration(app: tauri::AppHandle, target: String) -> Result<bool, String> {
    let scope = rtk_savings::integration_scope(&target)
        .ok_or_else(|| "unknown RTK integration target".to_string())?;
    if scope != "project" {
        rtk_savings::install_integration(&target, None).await?;
        return Ok(true);
    }
    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog().file().blocking_pick_folder()
    })
    .await
    .map_err(|error| error.to_string())?;
    let Some(picked) = picked else {
        return Ok(false);
    };
    let project = picked.into_path().map_err(|error| error.to_string())?;
    rtk_savings::install_integration(&target, Some(&project)).await?;
    Ok(true)
}

/// Returns the local token-ledger inventory without scanning or contacting
/// providers. Used by diagnostics and future coverage UI.
#[tauri::command]
async fn fetch_exchange_rates() -> Result<exchange_rates::ExchangeRates, String> {
    exchange_rates::fetch_usd_rates().await
}

#[tauri::command]
fn get_cached_exchange_rates() -> Option<exchange_rates::ExchangeRates> {
    exchange_rates::load_cached()
}

#[tauri::command]
fn check_env_conflicts() -> Vec<env_checker::EnvConflict> {
    env_checker::check_env_conflicts()
}

#[tauri::command]
fn cloud_sync_save_secret(secret: String) -> Result<(), String> {
    cloud_sync::save_secret(&secret)
}

#[tauri::command]
fn smart_grouping_save_key(key: String) -> Result<(), String> {
    smart_grouping::save_key(&key)
}

#[tauri::command]
fn smart_grouping_key_status() -> bool {
    smart_grouping::key_status()
}

#[tauri::command]
async fn smart_grouping_test(
    base_url: String,
    model: String,
    key: Option<String>,
) -> Result<String, String> {
    smart_grouping::test_connection(&base_url, &model, key.as_deref()).await
}

#[tauri::command]
async fn smart_grouping_generate(
    base_url: String,
    model: String,
    cards: Vec<smart_grouping::SmartGroupingCardInput>,
    key: Option<String>,
) -> Result<String, String> {
    smart_grouping::generate_grouping(&base_url, &model, &cards, key.as_deref()).await
}

#[tauri::command]
async fn cloud_sync_test(
    cfg: cloud_sync::CloudSyncConfig,
    secret: Option<String>,
) -> Result<String, String> {
    cloud_sync::test_connection(&cfg, secret.as_deref()).await
}

#[tauri::command]
async fn cloud_sync_push(
    cfg: cloud_sync::CloudSyncConfig,
    secret: Option<String>,
    passphrase: String,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<usize, String> {
    if !cfg.enabled {
        return Err("Cloud sync is disabled.".into());
    }
    if passphrase.len() < 8 {
        return Err("Encryption passphrase must be at least 8 characters.".into());
    }
    let settings_map = backup_settings_from(&get_config());
    let sealed = backup::export_with_password(
        &providers::config_dir(),
        settings_map,
        backup_selection(accounts, keys, settings),
        &BackupSecretStore,
        &passphrase,
    )?;
    cloud_sync::upload_encrypted(&cfg, secret.as_deref(), sealed).await
}

#[tauri::command]
async fn cloud_sync_pull(
    cfg: cloud_sync::CloudSyncConfig,
    secret: Option<String>,
    passphrase: String,
    accounts: bool,
    keys: bool,
    settings: bool,
) -> Result<backup::BackupPreview, String> {
    cloud_sync::pull_and_preview(
        &providers::config_dir(),
        &cfg,
        secret.as_deref(),
        &passphrase,
        backup_selection(accounts, keys, settings),
    )
    .await
}

#[tauri::command]
fn fetch_spend_sources() -> Vec<spend::SpendSourceStatus> {
    spend::source_statuses()
}

#[tauri::command]
fn get_pricing_overrides() -> String {
    pricing::overrides_text()
}

#[tauri::command]
fn save_pricing_overrides(text: String) -> Result<(), String> {
    pricing::save_overrides_text(&text)?;
    // Overrides are forward-only observations: append the new effective pins
    // at "now" for every model the timeline has seen. History is untouched.
    spend::record_observations("override");
    Ok(())
}

/// Explicit "re-price everything" escape hatch. The observation timeline is
/// immutable, so a rebuild reproduces byte-identical dollars unless the
/// caller deliberately changed a pin; only the per-file cache is dropped.
#[tauri::command]
fn rebuild_spend_pricing() -> Result<(), String> {
    spend::reset_spend_cache();
    Ok(())
}

/// Daily credit consumption per card id. Qoder CN / Trae CN bill in credits,
/// not tokens — this series is theirs alone and never feeds token or
/// dollar totals.
#[tauri::command]
fn fetch_credit_history() -> std::collections::BTreeMap<String, Vec<Option<f64>>> {
    usage_history::credit_trend_map()
}

#[tauri::command]
fn fetch_meter_history() -> Vec<usage_history::MeterTrend> {
    usage_history::meter_trends()
}

/// Window-level burn-curve samples + an optional straight-line run-out ETA.
#[tauri::command]
fn fetch_meter_samples() -> Vec<meter_samples::MeterSeries> {
    meter_samples::series()
}

/// Long-range spend from permanent daily rollups. `None` means all retained history.
#[tauri::command]
fn fetch_spend_history(range_days: Option<u32>) -> Result<Vec<spend_history::RangeSpend>, String> {
    spend_history::range_spend(range_days)
}

/// Credits-denominated providers (Qoder CN / Trae CN): credits cannot be
/// converted into tokens or dollars honestly, so the spend panel lists them
/// separately instead of blending them into the totals.
#[tauri::command]
fn fetch_credit_extras() -> Vec<usage_history::CreditExtra> {
    usage_history::credit_extras()
}

/// Daily provider/model rows for the spend detail heatmap. Read-only.
#[tauri::command]
fn fetch_spend_daily(range_days: Option<u32>) -> Result<Vec<spend_history::DailySpendRow>, String> {
    spend_history::daily_spend(range_days)
}

/// Claude Skill usage side ledger (#71); independent of spend.
#[tauri::command]
async fn fetch_skill_usage(force: bool) -> Vec<skill_usage::SkillRow> {
    tauri::async_runtime::spawn_blocking(move || skill_usage::collect(force))
        .await
        .unwrap_or_default()
}

/// Median-of-seven-days month projection for the spend range column (#72).
#[tauri::command]
fn fetch_spend_projection() -> Result<Option<spend_history::SpendProjection>, String> {
    spend_history::month_projection()
}

/// ZCode-only turn/tool metrics for the stats KPI (#64-06). Read-only on the
/// CLI database; None when the tables or database are absent.
#[tauri::command]
fn fetch_zcode_usage_metrics() -> Option<spend::ZcodeUsageMetrics> {
    spend::zcode_usage_metrics()
}

/// Qoder CN local transcripts (GitHub #28): measured credits plus derived
/// billed input tokens. Kept out of Total Spend and the dollar donut —
/// credits are a separate unit and the derived tokens are not measured.
#[tauri::command]
async fn fetch_qoder_spend() -> qoder_sessions::QoderSpend {
    tauri::async_runtime::spawn_blocking(qoder_sessions::collect)
        .await
        .unwrap_or_default()
}

/// Explicit rescan after a parser fix: clears the in-memory transcript cache,
/// recomputes credits/tokens and reports how many archived/deleted sessions
/// still have a transcript. Read-only on Qoder's files and database.
#[tauri::command]
async fn rescan_qoder_sessions() -> Result<qoder_sessions::QoderRescan, String> {
    tauri::async_runtime::spawn_blocking(qoder_sessions::rescan)
        .await
        .map_err(|error| error.to_string())
}

/// Validates a relay base URL for a provider that takes one; the rejection
/// message names the provider's own card, never the other relay family.
fn validate_relay_base_url(provider: &str, url: &str) -> Result<(), String> {
    let name = provider_catalog::provider_definition(provider)
        .map(|definition| definition.display_name)
        .unwrap_or("relay");
    providers::relaybalance::validate_base_url_for(name, url)
}

/// Saves (or clears, when `key` is empty) a user-pasted API key to
/// %APPDATA%\Pane\<provider>.json. Providers with a user-chosen endpoint
/// (relaybalance) pass `base_url` too, stored alongside as `baseUrl`.
#[tauri::command]
fn set_api_key(provider: String, key: String, base_url: Option<String>) -> Result<(), String> {
    providers::save_api_key(&provider, &key, base_url.as_deref())
}

/// The reveal gate's "set a password first" spelling — the frontend matches
/// this to route the user into the vault setup instead of showing an error.
const NO_MASTER_PASSWORD: &str = "no master password is set";

/// Shared prologue for the reveal commands: no password → guidance error;
/// unlocked session → pass; otherwise verify and open the session. One
/// verification covers the vault and every provider/account reveal until a
/// lock.
fn reveal_gate(password: &str) -> Result<(), String> {
    if !keyvault::status().has_password {
        return Err(NO_MASTER_PASSWORD.into());
    }
    if keyvault::session_open() {
        return Ok(());
    }
    keyvault::verify_for_reveal(password)
}

/// Reveal a provider's saved API key after master-password verification.
#[tauri::command]
fn reveal_provider_key(provider: String, password: String) -> Result<String, String> {
    let family = family_of(&provider);
    reveal_gate(&password)?;
    providers::stored_key_file(&family)
        .ok_or_else(|| "no saved key for this provider".to_string())
}

/// Reveal one account key (addressed by its stable card id) after
/// master-password verification.
#[tauri::command]
fn reveal_account_key(provider: String, id: String, password: String) -> Result<String, String> {
    let family = family_of(&provider);
    reveal_gate(&password)?;
    if let Some(key) = accounts::load_accounts(&family)
        .into_iter()
        .find(|a| accounts::card_id_for_account(&family, a) == id)
        .map(|a| a.api_key)
        .filter(|k| !k.trim().is_empty())
    {
        return Ok(key);
    }
    let base = crate::providers::config_dir();
    accounts::load_archived_from(&base)
        .into_iter()
        .find(|a| a.provider == family && a.card_id == id)
        .map(|a| a.api_key)
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| "no saved key for this account".to_string())
}

/// Change the master password: verify the old one first, then re-seal the
/// whole vault under the new one.
#[tauri::command]
fn change_master_password(old: String, new: String) -> Result<keyvault::VaultStatus, String> {
    keyvault::change_password(&old, &new)
}

/// The base URL saved alongside a provider's API key (Custom Balance's and
/// Linkso's user-chosen relay host), so Settings can pre-fill its input.
#[tauri::command]
fn get_base_url(provider: String) -> Option<String> {
    if provider_catalog::takes_base_url(&provider) {
        providers::stored_base_url(&provider)
    } else {
        None
    }
}

/// One family's live snapshot for a bare key — the shared probe behind
/// the Settings test-before-save button and the generic extra-account
/// fetch (which re-brands the result with the account's card id/name).
#[tauri::command]
fn import_scan() -> import_sources::ImportScan {
    import_sources::scan()
}

#[tauri::command]
async fn import_probe(ids: Vec<String>) -> Vec<import_sources::ImportProbeResult> {
    import_sources::probe(&ids).await
}

#[tauri::command]
fn import_apply(ids: Vec<String>) -> Vec<import_sources::ImportOutcome> {
    import_sources::import(&ids)
}

/// Outcome of a live test_api_key probe, shown in the Customize ⚙ panel:
/// the metric count on success, the backend's error verbatim on failure.
#[derive(serde::Serialize)]
struct TestResult {
    ok: bool,
    metrics: usize,
    message: String,
    snapshot: providers::Snapshot,
}

/// Live test of a pasted API key against its provider (Customize "Test
/// connection"). Pure probe — nothing is written, the key never touches
/// disk. Custom Balance and Linkso additionally need the relay's base URL;
/// testing always uses the pasted values, never the stored ones.
#[tauri::command]
async fn test_api_key(
    provider: String,
    key: String,
    base_url: Option<String>,
) -> Result<TestResult, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("API key is empty".into());
    }
    let snap = key_snapshot_for(&provider, key, base_url).await?;
    Ok(TestResult {
        ok: snap.status == "ok",
        metrics: snap.metrics.len(),
        message: snap.error.clone().unwrap_or_default(),
        snapshot: snap,
    })
}

/// Captures the IDE's current Google OAuth bundle (Windows Credential
/// Manager `gemini:antigravity-unified` / `gemini:antigravity`) into a named Antigravity slot so its
/// quota keeps being monitored after the user logs into another account.
#[tauri::command]
fn antigravity_capture_account(label: String) -> Result<(), String> {
    // Snapshot the IDE's current Google OAuth bundle into a slot.
    let token = providers::antigravity::load_stored_token_pub()
        .ok_or_else(|| "Antigravity 未登录 — 先在 IDE 里登录要捕获的账号".to_string())?;
    if token.refresh_token.as_deref().unwrap_or_default().trim().is_empty() {
        return Err("凭据管理器里的 token 没有 refresh_token，无法捕获".into());
    }
    let mut slots = antigravity_accounts::load_slots();
    let candidate = antigravity_accounts::AgSlot {
        label: label.trim().to_string(),
        refresh_token: token.refresh_token.unwrap_or_default(),
        access_token: token.access_token,
        expires_at: token
            .expires_at_ms
            .map(|ms| chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc3339()))
            .flatten(),
        captured_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let candidate_id = antigravity_accounts::card_id_for_slot(&candidate);
    if slots
        .iter()
        .any(|s| antigravity_accounts::card_id_for_slot(s) == candidate_id)
    {
        return Err("该 Google 账号已捕获过".into());
    }
    slots.push(candidate);
    antigravity_accounts::save_slots(&slots)
}

/// Appends one extra API-key account (Customize ⚙ → "Add account") to
/// %APPDATA%\Pane\accounts\<provider>.json. Failed probes may also be
/// saved for later repair; nothing here touches the network.
#[tauri::command]
fn account_add(
    provider: String,
    label: String,
    api_key: String,
    base_url: Option<String>,
) -> Result<String, String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    if provider == "codex" {
        // Codex accounts are Pane sign-ins, not pasted keys — the store is
        // codex_accounts and the entry point is the auth center.
        return Err(
            "Codex accounts are added by signing in: Auth center → Codex → Add account".into(),
        );
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    if !provider_catalog::provider_definition(&provider).is_some_and(|p| p.supports_api_key) {
        return Err("this provider requires its own sign-in flow".into());
    }
    let key = api_key.trim();
    if key.is_empty() {
        return Err("API key is empty".into());
    }
    let base_url = base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    if let Some(url) = &base_url {
        if provider_catalog::takes_base_url(&provider) {
            validate_relay_base_url(&provider, url)?;
        } else {
            return Err("this provider does not take a base URL".into());
        }
    }
    if provider_catalog::takes_base_url(&provider) && base_url.is_none() {
        return Err("a base URL is required for this provider".into());
    }
    let mut entries = accounts::load_accounts(&provider);
    let candidate = accounts::AccountEntry {
        label: label.trim().to_string(),
        api_key: key.to_string(),
        base_url,
    };
    let candidate_id = accounts::card_id_for_account(&provider, &candidate);
    if accounts::archived_id_exists(&providers::config_dir(), &provider, &candidate_id) {
        return Err("this credential is archived; restore it from the archived list instead".into());
    }
    if entries
        .iter()
        .any(|entry| accounts::card_id_for_account(&provider, entry) == candidate_id)
    {
        return Err("this API key and relay URL are already added".into());
    }
    entries.push(candidate);
    accounts::save_accounts(&provider, &entries)?;
    let _ = forget_provider_snapshot(&provider);
    Ok(candidate_id)
}

/// Replaces a pasted credential by stable identity, never by a stale row
/// index. The new fingerprint is returned so the UI can reconcile its tabs.
#[tauri::command]
fn account_update(provider: String, card_id: String, label: String, api_key: String,
    base_url: Option<String>) -> Result<String, String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    if !provider_catalog::provider_definition(&provider).is_some_and(|p| p.supports_api_key && p.supports_extra_accounts) {
        return Err("this provider requires its own sign-in flow".into());
    }
    let mut entries = accounts::load_accounts(&provider);
    let index = entries.iter().position(|entry| accounts::card_id_for_account(&provider, entry) == card_id)
        .ok_or("account no longer exists")?;
    if api_key.trim().is_empty() { return Err("credential is empty".into()); }
    let base_url = base_url.filter(|url| !url.trim().is_empty());
    if provider_catalog::takes_base_url(&provider) {
        validate_relay_base_url(&provider, base_url.as_deref().ok_or("a base URL is required")?)?;
    } else if base_url.is_some() { return Err("this provider does not take a base URL".into()); }
    let candidate = accounts::AccountEntry { label: label.trim().into(), api_key: api_key.trim().into(), base_url };
    let new_id = accounts::card_id_for_account(&provider, &candidate);
    if accounts::archived_id_exists(&providers::config_dir(), &provider, &new_id) {
        return Err("this credential is archived; restore it from the archived list instead".into());
    }
    if entries.iter().enumerate().any(|(i, entry)| i != index && accounts::card_id_for_account(&provider, entry) == new_id) {
        return Err("this credential is already added".into());
    }
    // Rotating the key of the legacy account must retire its old provider
    // source first; otherwise the next refresh re-imports the old identity.
    accounts::retire_legacy_card_from(&providers::config_dir(), &provider, &card_id)?;
    entries[index] = candidate;
    accounts::save_accounts(&provider, &entries)?;
    let _ = forget_provider_snapshot(&card_id);
    if index == 0 { let _ = forget_provider_snapshot(&provider); }
    Ok(new_id)
}

/// Removes the account at `index` — its position in the accounts file,
/// 0-based, the same order account_list reports. The account's
/// <provider>@<fingerprint> card disappears on the next fetch.
#[tauri::command]
fn account_remove(provider: String, index: usize) -> Result<(), String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    if provider == "antigravity" {
        let mut slots = antigravity_accounts::load_slots();
        if index >= slots.len() {
            return Err(format!("no antigravity slot #{index}"));
        }
        slots.remove(index);
        return antigravity_accounts::save_slots(&slots);
    }
    if provider == "cursor" {
        let mut accounts = cursor_accounts::load_accounts();
        if index >= accounts.len() {
            return Err(format!("no cursor account #{index}"));
        }
        accounts.remove(index);
        return cursor_accounts::save_accounts(&accounts);
    }
    if provider == "codex" {
        let mut logins = codex_accounts::load_with_imported_single_login_from_unlocked(&providers::config_dir());
        let has_cli = providers::codex::default_account_info().is_some();
        let target_idx = if has_cli {
            if index == 0 {
                return Err("默认 CLI 账号由本地环境管理，无法在面板中删除".into());
            }
            index - 1
        } else {
            index
        };
        if target_idx >= logins.len() {
            return Err(format!("no codex account #{index}"));
        }
        logins.remove(target_idx);
        return codex_accounts::save_accounts(&logins);
    }
    if login_accounts::takes_login_accounts(&provider) {
        let mut logins = login_accounts::load_with_imported_single_login_from_unlocked(&providers::config_dir(), &provider);
        let position = login_accounts::account_position(&logins, &provider, Some(index), None)
            .ok_or_else(|| format!("no {provider} account #{index}"))?;
        let removed = logins.remove(position);
        // The legacy single OAuth slot imports lazily, so if the removed
        // account IS the slot's, delete the file too — otherwise the next
        // load resurrects the row and the bare family card keeps rendering
        // the very account the user just deleted.
        let removed_slot = oauth::load(&provider).is_some_and(|t| {
            t.account_id
                .as_deref()
                .is_some_and(|id| !id.is_empty() && id == removed.account_id)
                || t.access_token == removed.access_token
        });
        login_accounts::save(&provider, &logins)?;
        if removed_slot {
            let _ = oauth::logout(&provider);
        }
        return Ok(());
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    let mut entries = accounts::load_accounts(&provider);
    if index >= entries.len() {
        return Err(format!("no account #{index} for {provider}"));
    }
    // Removing index 0 promotes the next account to the bare family id —
    // clear that id's cache so the promoted account doesn't inherit the
    // deleted one's numbers on a failed fetch.
    let removed_default = index == 0;
    let removed_card_id = accounts::card_id_for_account(&provider, &entries[index]);
    accounts::retire_legacy_card_from(&providers::config_dir(), &provider, &removed_card_id)?;
    entries.remove(index);
    accounts::save_accounts(&provider, &entries)?;
    if removed_default {
        let _ = forget_provider_snapshot(&provider);
    }
    Ok(())
}

/// Deletes an account by stable card id. Removes the active row and every
/// archived twin, clears the card cache/layout entry, and drops usage history
/// unless the caller explicitly keeps it. Returns the removed active index so
/// the UI can clear a promoted default immediately.
#[tauri::command]
fn account_delete(
    provider: String,
    card_id: String,
    keep_usage: bool,
) -> Result<Option<usize>, String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    if family_of(&card_id) != provider { return Err("account does not belong to this provider".into()); }
    let base = crate::providers::config_dir();
    if providers::claude::is_family(&provider) {
        // Archived Claude entries are tombstones over credentials Pane does
        // not own (Claude Code config dirs / Claude Desktop cache). Deleting
        // the tombstone forgets the archive; the local login stays untouched.
        accounts::remove_archived_external_from(&base, &card_id)?;
        let _ = forget_provider_snapshot(&card_id);
        if providers::claude::is_default_card(&card_id) {
            let _ = forget_provider_snapshot(&provider);
        }
        if !keep_usage {
            usage_history::remove_card_history(&card_id);
        }
        let _ = forget_account_layout(&card_id);
        return Ok(None);
    }
    if provider == "antigravity" {
        let mut slots = antigravity_accounts::load_slots();
        let index = slots
            .iter()
            .position(|slot| antigravity_accounts::card_id_for_slot(slot) == card_id);
        if let Some(i) = index {
            slots.remove(i);
            antigravity_accounts::save_slots(&slots)?;
        }
        accounts::remove_archived_external_from(&base, &card_id)?;
        let _ = forget_provider_snapshot(&card_id);
        if !keep_usage {
            usage_history::remove_card_history(&card_id);
        }
        let _ = forget_account_layout(&card_id);
        return Ok(index);
    }
    if provider == "cursor" {
        let mut entries = cursor_accounts::load_accounts();
        let index = entries
            .iter()
            .position(|entry| cursor_accounts::card_id_for_account(entry) == card_id);
        if let Some(i) = index {
            entries.remove(i);
            cursor_accounts::save_accounts(&entries)?;
        }
        accounts::remove_archived_external_from(&base, &card_id)?;
        let _ = forget_provider_snapshot(&card_id);
        if !keep_usage {
            usage_history::remove_card_history(&card_id);
        }
        let _ = forget_account_layout(&card_id);
        return Ok(index);
    }
    if account_lifecycle::manages(&provider) {
        if card_id == "codex" { return Err("默认 CLI 账号由本地环境管理，无法在面板中删除".into()); }
        let removed = account_lifecycle::delete_from(&base, &provider, &card_id)?;
        finish_account_removal(&provider, &card_id, removed, keep_usage);
        return Ok(removed);
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    let removed = accounts::delete_account_from(&base, &provider, &card_id)?;
    let _ = forget_provider_snapshot(&card_id);
    if removed == Some(0) {
        let _ = forget_provider_snapshot(&provider);
        let next_default = accounts::load_accounts(&provider)
            .first()
            .map(|entry| accounts::card_id_for_account(&provider, entry));
        // The bare family id carries the default account's history. Move it
        // to the removed identity when history is kept, and promote the next
        // account's history onto the bare id so it cannot inherit the old
        // account's numbers.
        if keep_usage {
            usage_history::migrate_card_id(&provider, &card_id);
        } else {
            usage_history::remove_card_history(&provider);
            usage_history::remove_card_history(&card_id);
        }
        if let Some(next) = next_default {
            usage_history::migrate_card_id(&next, &provider);
        }
    } else if !keep_usage {
        usage_history::remove_card_history(&card_id);
    }
    let _ = forget_account_layout(&card_id);
    Ok(removed)
}

fn finish_account_removal(provider: &str, card_id: &str, removed: Option<usize>, keep_usage: bool) {
    let _ = forget_provider_snapshot(card_id);
    let _ = forget_account_layout(card_id);
    if provider_catalog::is_web_session(provider) && removed == Some(0) {
        let _ = forget_provider_snapshot(provider);
        if keep_usage { usage_history::migrate_card_id(provider, card_id); }
        else { usage_history::remove_card_history(provider); }
        if let Some(next) = login_accounts::load(provider).first() {
            usage_history::migrate_card_id(&login_accounts::card_id_for_account(provider, next), provider);
        }
    }
    if !keep_usage { usage_history::remove_card_history(card_id); }
}

/// Stable ids take precedence; index remains a compatibility fallback for
/// existing callers. Resolve immediately before reading the owning store.
fn account_action_index(provider: &str, index: Option<usize>, card_id: Option<&str>) -> Result<usize, String> {
    if let Some(id) = card_id {
        return account_list_unlocked(provider.to_string())?.iter()
            .position(|row| row.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| "account no longer exists".into());
    }
    index.ok_or_else(|| "account identity is required".into())
}

/// Archives an account before removing it from the active cards. The stable
/// card id is retained so credit history stays attached to this identity.
#[tauri::command]
fn account_archive(provider: String, index: Option<usize>, card_id: Option<String>) -> Result<(), String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::providers::config_dir();
    if account_lifecycle::manages(&provider) {
        let id = match card_id {
            Some(id) => id,
            None => {
                let index = account_action_index(&provider, index, None)?;
                let rows = account_list_unlocked(provider.clone())?;
                rows.get(index).and_then(|row| row["id"].as_str()).ok_or("account no longer exists")?.to_string()
            }
        };
        if id == "codex" { return Err("默认 CLI 账号由本地环境管理，无法归档".into()); } // provider-specific: the bare Codex row is the external CLI account
        let id = account_lifecycle::resolve_card_id(&base, &provider, &id)?;
        let removed = account_lifecycle::archive_from(&base, &provider, &id)?;
        finish_account_removal(&provider, &id, removed, true);
        return Ok(());
    }
    if providers::claude::is_family(&provider) {
        // Claude cards come from external Claude Code config dirs / Claude
        // Desktop's token cache, not a Pane-owned credential store. The
        // tombstone hides the card and stops polling; the credential stays in
        // place so restore only drops the tombstone.
        let id = match card_id {
            Some(id) => id,
            None => {
                let index = account_action_index(&provider, index, None)?;
                let rows = account_list_unlocked(provider.clone())?;
                rows.get(index).and_then(|row| row["id"].as_str()).ok_or("account no longer exists")?.to_string()
            }
        };
        providers::claude::archive_account_from(&base, &id)?;
        let _ = forget_provider_snapshot(&id);
        if providers::claude::is_default_card(&id) {
            let _ = forget_provider_snapshot(&provider);
        }
        let _ = forget_account_layout(&id);
        return Ok(());
    }
    let index = account_action_index(&provider, index, card_id.as_deref())?;
    if provider == "antigravity" {
        let mut slots = antigravity_accounts::load_slots();
        if index >= slots.len() {
            return Err(format!("no antigravity slot #{index}"));
        }
        let slot = slots.remove(index);
        let card_id = antigravity_accounts::card_id_for_slot(&slot);
        let label = slot.label.clone();
        let payload = serde_json::to_value(&slot).map_err(|e| format!("archive antigravity slot: {e}"))?;
        accounts::archive_external_with(&base, accounts::ArchivedExternalAccount {
            provider: provider.clone(), card_id: card_id.clone(), label, payload,
            archived_at: chrono::Utc::now().timestamp_millis(),
        }, || antigravity_accounts::save_slots(&slots))?;
        let _ = forget_provider_snapshot(&card_id);
        if index == 0 {
            let _ = forget_provider_snapshot(&provider);
        }
        let _ = forget_account_layout(&card_id);
        return Ok(());
    }
    if provider == "cursor" {
        let mut entries = cursor_accounts::load_accounts();
        if index >= entries.len() {
            return Err(format!("no cursor account #{index}"));
        }
        let entry = entries.remove(index);
        let card_id = cursor_accounts::card_id_for_account(&entry);
        let label = entry.label.clone();
        let payload = serde_json::to_value(&entry).map_err(|e| format!("archive cursor account: {e}"))?;
        accounts::archive_external_with(&base, accounts::ArchivedExternalAccount {
            provider: provider.clone(), card_id: card_id.clone(), label, payload,
            archived_at: chrono::Utc::now().timestamp_millis(),
        }, || cursor_accounts::save_accounts(&entries))?;
        let _ = forget_provider_snapshot(&card_id);
        if index == 0 {
            let _ = forget_provider_snapshot(&provider);
        }
        let _ = forget_account_layout(&card_id);
        return Ok(());
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    let mut entries = accounts::load_accounts(&provider);
    if index >= entries.len() {
        // Custom account stores keep their credentials outside accounts.json
        // (One/New API sites/keys). A tombstone hides the card and stops
        // polling while the store stays untouched, the same external-archive
        // mechanism discovered accounts use.
        let target_id = match card_id.as_deref() {
            Some(id) => Some(id.to_string()),
            None => account_list_unlocked(provider.clone()).ok()
                .and_then(|rows| rows.get(index).and_then(|row| row["id"].as_str().map(str::to_string))),
        };
        if let Some(id) = target_id {
            let label = account_list_unlocked(provider.clone()).ok()
                .and_then(|rows| rows.into_iter().find(|row| row["id"].as_str() == Some(id.as_str())))
                .and_then(|row| row["label"].as_str().map(str::to_string));
            if let Some(label) = label {
                accounts::archive_external_with(&base, accounts::ArchivedExternalAccount {
                    provider: provider.clone(),
                    card_id: id.clone(),
                    label,
                    payload: Value::Null,
                    archived_at: chrono::Utc::now().timestamp_millis(),
                }, || Ok(()))?;
                let _ = forget_provider_snapshot(&id);
                let _ = forget_account_layout(&id);
                return Ok(());
            }
        }
        return Err(format!("no account #{index} for {provider}"));
    }
    let entry = entries.remove(index);
    let card_id = accounts::card_id_for_account(&provider, &entry);
    accounts::retire_legacy_card_from(&base, &provider, &card_id)?;
    let had_tombstone = accounts::load_archived_from(&base)
        .iter()
        .any(|archived| archived.provider == provider && archived.card_id == card_id);
    accounts::archive_account(accounts::ArchivedAccount {
        provider: provider.clone(),
        label: entry.label.clone(),
        api_key: entry.api_key.clone(),
        base_url: entry.base_url.clone(),
        card_id: card_id.clone(),
        archived_at: chrono::Utc::now().timestamp_millis(),
    })?;
    if let Err(error) = accounts::save_accounts(&provider, &entries) {
        // Never leave the account both archived and active: the archive
        // write succeeded, so roll it back when the active save fails. Do not
        // reap a tombstone that already existed before this operation.
        if !had_tombstone {
            accounts::remove_archived(&card_id)
                .map_err(|rollback| format!("{error}; archive rollback failed: {rollback}"))?;
        }
        return Err(error);
    }
    let _ = forget_provider_snapshot(&card_id);
    if index == 0 {
        usage_history::migrate_card_id(&provider, &card_id);
        let _ = forget_provider_snapshot(&provider);
        if let Some(next) = accounts::load_accounts(&provider).first() {
            let next_id = accounts::card_id_for_account(&provider, next);
            usage_history::migrate_card_id(&next_id, &provider);
        }
    }
    let _ = forget_account_layout(&card_id);
    Ok(())
}

#[derive(serde::Serialize)]
struct ArchivedAccountSummary {
    provider: String,
    card_id: String,
    label: String,
    archived_at: i64,
    masked_key: String,
}

/// Lists the family's archived accounts without returning retained
/// credentials to the WebView.
#[tauri::command]
fn archived_accounts(provider: String) -> Vec<ArchivedAccountSummary> {
    let base = crate::providers::config_dir();
    let mut result: Vec<_> = accounts::load_archived_from(&base)
        .into_iter()
        .filter(|a| a.provider == provider)
        .map(|a| ArchivedAccountSummary {
            masked_key: secret_identity::mask_api_key(&a.api_key),
            provider: a.provider,
            card_id: a.card_id,
            label: a.label,
            archived_at: a.archived_at,
        })
        .collect();
    result.extend(
        accounts::load_archived_external_from(&base)
            .into_iter()
            .filter(|a| a.provider == provider)
            .map(|a| ArchivedAccountSummary {
                provider: a.provider,
                card_id: a.card_id,
                label: a.label,
                archived_at: a.archived_at,
                masked_key: "***".to_string(),
            }),
    );
    result
}

/// Deletes recorded usage history for a card when the user explicitly unchecks
/// the keep-usage option during card removal.
#[tauri::command]
fn remove_usage_history(card_id: String) {
    usage_history::remove_card_history(&card_id);
}

/// Deletes recorded usage history for a provider family and every account
/// card under it (`family@<fingerprint>`) when the provider is deleted
/// without keeping usage.
#[tauri::command]
fn remove_family_usage_history(family: String) {
    usage_history::remove_family_history(&family);
    if let Err(err) = spend_history::remove_family_history(&family) {
        eprintln!("[pane] spend history removal: {err}");
    }
}

/// A restored account becomes the family's default when the active list is
/// empty; from the next fetch it publishes under the bare family id, so the
/// history kept under its stable card id must move there too.
fn migrate_restored_default_history(
    provider: &str,
    card_id: &str,
    restored_index: usize,
    migrate: impl FnOnce(&str, &str),
) {
    if restored_index == 0 {
        migrate(card_id, provider);
    }
}

/// Restores an archived account: its kept credential re-enters the active
/// accounts file under the original stable card id, so usage history and
/// layout reattach without migration. Accounts archived before credentials
/// were kept have an empty key and are rejected (nothing to restore).
#[tauri::command]
fn account_restore(provider: String, card_id: String) -> Result<(), String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    let base = crate::providers::config_dir();
    if account_lifecycle::manages(&provider) {
        account_lifecycle::restore_from(&base, &provider, &card_id)?;
        let _ = forget_provider_snapshot(&card_id);
        if provider_catalog::is_web_session(&provider) {
            let _ = forget_provider_snapshot(&provider);
            if login_accounts::load(&provider).first()
                .is_some_and(|row| login_accounts::card_id_for_account(&provider, row) == card_id) {
                usage_history::migrate_card_id(&card_id, &provider);
            }
        }
        return Ok(());
    }
    if providers::claude::is_family(&provider) {
        providers::claude::restore_account_from(&base, &card_id)?;
        let _ = forget_provider_snapshot(&card_id);
        if providers::claude::is_default_card(&card_id) {
            let _ = forget_provider_snapshot(&provider);
        }
        return Ok(());
    }
    if provider == "antigravity" {
        let archived = accounts::load_archived_external_from(&base)
            .into_iter()
            .find(|a| a.provider == provider && a.card_id == card_id)
            .ok_or_else(|| format!("no archived account {card_id} for {provider}"))?;
        let slot: antigravity_accounts::AgSlot = serde_json::from_value(archived.payload)
            .map_err(|e| format!("restore antigravity slot: {e}"))?;
        let mut slots = antigravity_accounts::load_slots();
        if slots.iter().any(|s| antigravity_accounts::card_id_for_slot(s) == card_id) {
            return Err(format!("account {card_id} already exists"));
        }
        slots.push(slot);
        antigravity_accounts::save_slots(&slots)?;
        if let Err(error) = accounts::remove_archived_external_from(&base, &card_id) {
            slots.retain(|slot| antigravity_accounts::card_id_for_slot(slot) != card_id);
            antigravity_accounts::save_slots(&slots)
                .map_err(|rollback| format!("{error}; restore rollback failed: {rollback}"))?;
            return Err(error);
        }
        let _ = forget_provider_snapshot(&card_id);
        return Ok(());
    }
    if provider == "cursor" {
        let archived = accounts::load_archived_external_from(&base)
            .into_iter()
            .find(|a| a.provider == provider && a.card_id == card_id)
            .ok_or_else(|| format!("no archived account {card_id} for {provider}"))?;
        let entry: cursor_oauth::CursorAccount = serde_json::from_value(archived.payload)
            .map_err(|e| format!("restore cursor account: {e}"))?;
        let mut entries = cursor_accounts::load_accounts();
        if entries.iter().any(|e| cursor_accounts::card_id_for_account(e) == card_id) {
            return Err(format!("account {card_id} already exists"));
        }
        entries.push(entry);
        cursor_accounts::save_accounts(&entries)?;
        if let Err(error) = accounts::remove_archived_external_from(&base, &card_id) {
            entries.retain(|entry| cursor_accounts::card_id_for_account(entry) != card_id);
            cursor_accounts::save_accounts(&entries)
                .map_err(|rollback| format!("{error}; restore rollback failed: {rollback}"))?;
            return Err(error);
        }
        let _ = forget_provider_snapshot(&card_id);
        return Ok(());
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    let base = crate::providers::config_dir();
    if accounts::load_archived_external_from(&base)
        .iter()
        .any(|a| a.provider == provider && a.card_id == card_id && a.payload.is_null())
    {
        // Tombstone-only archive: the credential stayed in its custom store,
        // so restore only drops the tombstone and the next refresh lists it.
        accounts::remove_archived_external_from(&base, &card_id)?;
        let _ = forget_provider_snapshot(&card_id);
        return Ok(());
    }
    let archived = accounts::load_archived_from(&base)
        .into_iter()
        .find(|a| a.provider == provider && a.card_id == card_id)
        .ok_or_else(|| format!("no archived account {card_id} for {provider}"))?;
    if archived.api_key.trim().is_empty() {
        return Err(format!("archived account {card_id} kept no credential"));
    }
    let mut entries = accounts::load_accounts(&provider);
    if entries
        .iter()
        .any(|e| accounts::card_id_for_account(&provider, e) == card_id)
    {
        return Err(format!("account {card_id} already exists"));
    }
    let restored_index = entries.len();
    entries.push(accounts::AccountEntry {
        label: archived.label,
        api_key: archived.api_key,
        base_url: archived.base_url,
    });
    accounts::save_accounts(&provider, &entries)?;
    if let Err(error) = accounts::remove_archived(&card_id) {
        // Roll back the active row so a failed restore cannot leave the
        // same card id both active and archived.
        entries.retain(|entry| accounts::card_id_for_account(&provider, entry) != card_id);
        accounts::save_accounts(&provider, &entries)
            .map_err(|rollback| format!("{error}; restore rollback failed: {rollback}"))?;
        return Err(error);
    }
    let _ = forget_provider_snapshot(&card_id);
    migrate_restored_default_history(&provider, &card_id, restored_index, usage_history::migrate_card_id);
    if restored_index == 0 {
        let _ = forget_provider_snapshot(&provider);
    }
    Ok(())
}

/// Makes the account at `index` the default: it moves to position 0 and
/// publishes under the bare family id on the next fetch (its old
/// <provider>@<fingerprint> card folds away into the main card).
#[tauri::command]
fn account_set_default(provider: String, index: Option<usize>, card_id: Option<String>) -> Result<(), String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    let index = account_action_index(&provider, index, card_id.as_deref())?;
    if provider_catalog::is_web_session(&provider) {
        let mut entries = login_accounts::load_for_update(&provider);
        let position = login_accounts::account_position(&entries, &provider, Some(index), None)
            .ok_or("account no longer exists")?;
        if index > 0 {
            let old = entries.iter().find(|row| row.has_credential()).unwrap();
            let old = login_accounts::card_id_for_account(&provider, old);
            let entry = entries.remove(position);
            let promoted = login_accounts::card_id_for_account(&provider, &entry);
            entries.insert(0, entry);
            login_accounts::save(&provider, &entries)?;
            usage_history::migrate_card_id(&provider, &old);
            usage_history::migrate_card_id(&promoted, &provider);
            let _ = forget_provider_snapshot(&provider);
            let _ = forget_provider_snapshot(&promoted);
            let _ = forget_account_layout(&promoted);
        }
        return Ok(());
    }
    if account_lifecycle::manages(&provider) { return Err("this family has no default-account slot".into()); }
    if provider == "antigravity" || provider == "cursor" {
        return Err("该服务的账号是平行卡片，没有置顶概念".into());
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    let mut entries = accounts::load_accounts(&provider);
    if index >= entries.len() {
        return Err(format!("no account #{index} for {provider}"));
    }
    let old_default = accounts::card_id_for_account(&provider, &entries[0]);
    let promoted = accounts::card_id_for_account(&provider, &entries[index]);
    let entry = entries.remove(index);
    entries.insert(0, entry);
    accounts::save_accounts(&provider, &entries)?;
    if index > 0 {
        usage_history::migrate_card_id(&provider, &old_default);
        usage_history::migrate_card_id(&promoted, &provider);
    }
    // The bare id's meaning changes with the default account; the old
    // account's last-good cache must not bleed onto the new one's card
    // if the next fetch fails.
    let _ = forget_provider_snapshot(&provider);
    if index > 0 {
        // The promoted account now publishes under the bare family id; its
        // account-specific card folds away instead of leaving a duplicate.
        let promoted = accounts::card_id_for_account(&provider, &entries[0]);
        let _ = forget_provider_snapshot(&promoted);
        let _ = forget_account_layout(&promoted);
    }
    Ok(())
}

/// Renames the account at `index`. The label is display-only (the stable
/// fingerprint id never changes), so caches and layouts survive a rename;
/// the account card's title picks the new label up on the next fetch.
#[tauri::command]
fn account_rename(provider: String, index: Option<usize>, card_id: Option<String>, label: String) -> Result<(), String> {
    let _account_mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    if login_accounts::takes_login_accounts(&provider) {
        let mut logins = login_accounts::load_with_imported_single_login_from_unlocked(&providers::config_dir(), &provider);
        let position = login_accounts::account_position(&logins, &provider, index, card_id.as_deref())
            .ok_or("account no longer exists")?;
        logins[position].label = label.trim().to_string();
        return login_accounts::save(&provider, &logins);
    }
    let index = account_action_index(&provider, index, card_id.as_deref())?;
    if provider == "antigravity" {
        let mut slots = antigravity_accounts::load_slots();
        if index >= slots.len() {
            return Err(format!("no antigravity slot #{index}"));
        }
        slots[index].label = label.trim().to_string();
        return antigravity_accounts::save_slots(&slots);
    }
    if provider == "cursor" {
        let mut accounts = cursor_accounts::load_accounts();
        if index >= accounts.len() {
            return Err(format!("no cursor account #{index}"));
        }
        accounts[index].label = label.trim().to_string();
        return cursor_accounts::save_accounts(&accounts);
    }
    if provider == "codex" {
        let mut logins = codex_accounts::load_with_imported_single_login_from_unlocked(&providers::config_dir());
        let has_cli = providers::codex::default_account_info().is_some();
        let target_idx = if has_cli {
            if index == 0 {
                return Err("默认 CLI 账号标签跟随本地环境，如需重命名请在看板卡片备注中设置".into());
            }
            index - 1
        } else {
            index
        };
        if target_idx >= logins.len() {
            return Err(format!("no codex account #{index}"));
        }
        logins[target_idx].label = label.trim().to_string();
        return codex_accounts::save_accounts(&logins);
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    let mut entries = accounts::load_accounts(&provider);
    if index >= entries.len() {
        return Err(format!("no account #{index} for {provider}"));
    }
    entries[index].label = label.trim().to_string();
    accounts::save_accounts(&provider, &entries)
}

/// The saved extra accounts of a provider, for the gear panel's account
/// list. The key never leaves whole — only mask_vault_key's "sk-…abcd" tail.
#[tauri::command]
fn account_list(provider: String) -> Result<Vec<Value>, String> {
    let _mutation = account_lifecycle::mutation_lock().lock().unwrap_or_else(|e| e.into_inner());
    account_list_unlocked(provider)
}

fn account_list_unlocked(provider: String) -> Result<Vec<Value>, String> {
    if provider == "onenewapi" {
        // Relay sites are the accounts: one entry per site key, or a single
        // token-only entry when the site carries just a dashboard access
        // token. Ids mirror onenewapi::key_cards_at exactly, and store
        // order is the merged card's tab order.
        let sites = providers::onenewapi::list_sites().unwrap_or_default();
        return Ok(accounts::filter_archived_external_rows(
            &providers::config_dir(),
            sites
            .iter()
            .flat_map(|site| {
                let live_keys: Vec<_> = site.keys.iter().filter(|k| k.has_api_key).collect();
                if !live_keys.is_empty() {
                    let single = live_keys.len() == 1;
                    return live_keys
                        .into_iter()
                        .map(move |key| {
                            json!({
                                "id": format!("onenewapi@{}", key.id),
                                "label": if single {
                                    site.name.clone()
                                } else {
                                    format!("{} · {}", site.name, key.label)
                                },
                                "maskedKey": "sk-…",
                                "baseUrl": site.base_url,
                            })
                        })
                        .collect::<Vec<Value>>()
                }
                if site.has_access_token && !site.user_id.is_empty() {
                    return vec![json!({
                        "id": format!("onenewapi@{}", site.id),
                        "label": site.name,
                        "maskedKey": "access token",
                        "baseUrl": site.base_url,
                    })];
                }
                Vec::new()
            })
            .collect(),
        ));
    }
    if provider == "antigravity" {
        // Antigravity has no API-key accounts file; its "accounts" are the
        // captured Google credential slots.
        return Ok(antigravity_accounts::load_slots()
            .iter()
            .map(|slot| {
                json!({
                    "id": antigravity_accounts::card_id_for_slot(slot),
                    "label": slot.label,
                    "maskedKey": secret_identity::mask_login_token(&slot.refresh_token),
                    "baseUrl": null,
                })
            })
            .collect());
    }
    if providers::claude::is_family(&provider) {
        // Claude accounts are discovered from Claude Code config dirs and the
        // Claude Desktop token cache, not a Pane-owned store. Expose the live
        // ones so Settings → Keys & quota can list archived tombstones and
        // restore them.
        return Ok(providers::claude::active_cards()
            .into_iter()
            .map(|(id, label)| {
                json!({
                    "id": id,
                    "label": label,
                    "maskedKey": "local sign-in",
                    "baseUrl": null,
                })
            })
            .collect());
    }
    if provider == "cursor" {
        // Cursor accounts are imported token pairs / OAuth logins.
        return Ok(cursor_accounts::load_accounts()
            .iter()
            .map(|acct| {
                json!({
                    "id": cursor_accounts::card_id_for_account(acct),
                    "label": acct.label,
                    "email": acct.email,
                    "maskedKey": secret_identity::mask_login_token(&acct.access_token),
                    "baseUrl": null,
                })
            })
            .collect());
    }
    if provider == "codex" {
        let mut list = Vec::new();
        let default_info = providers::codex::default_account_info();
        if let Some((_account_id, email)) = &default_info {
            list.push(json!({
                "id": "codex",
                "label": email.as_ref().map(|value| format!("{value} · 桌面")).unwrap_or_else(|| "默认 (CLI)".into()),
                "email": email,
                "maskedKey": "CLI 登录",
                "baseUrl": null,
            }));
        }
        for login in codex_accounts::load_with_imported_single_login_from_unlocked(&providers::config_dir()) {
            if default_info.as_ref().is_some_and(|(id, _)| id == &login.account_id) {
                continue;
            }
            let id = codex_accounts::card_id_for_account(&login);
            if list.iter().any(|existing| existing.get("id").and_then(Value::as_str) == Some(&id)) {
                continue;
            }
            list.push(json!({
                "id": id,
                "label": if login.label.trim().is_empty() {
                    if login.email.trim().is_empty() {
                        "Codex 账号".into()
                    } else {
                        login.email.clone()
                    }
                } else {
                    login.label.clone()
                },
                "email": login.email,
                "maskedKey": secret_identity::mask_login_token(&login.access_token),
                "baseUrl": null,
            }));
        }
        return Ok(list);
    }
    // Login-backed families (auth center) keep their accounts in the login
    // store; the generic branch below reads the API-key store, which these
    // families never use (supports_api_key: false).
    if login_accounts::takes_login_accounts(&provider) {
        let mut logins = login_accounts::load_with_imported_single_login_from_unlocked(&providers::config_dir(), &provider);
        logins.retain(login_accounts::LoginAccount::has_credential);
        return Ok(login_accounts::account_rows(&provider, &logins));
    }
    if !accounts::provider_takes_accounts(&provider) {
        return Err(format!("unknown multi-account provider: {provider}"));
    }
    Ok(accounts::load_accounts(&provider)
        .into_iter()
        .map(|a| {
            json!({
                "id": accounts::card_id_for_account(&provider, &a),
                "label": a.label,
                "maskedKey": secret_identity::mask_api_key(&a.api_key),
                "baseUrl": a.base_url,
            })
        })
        .collect())
}

/// Identity stamps for login cards, including mutable bare default slots.
fn retain_current_key_accounts(snapshots: &mut Vec<providers::Snapshot>, expected: &HashMap<String, String>) {
    let families: HashSet<String> = expected.keys().map(|id| family_of(id)).collect();
    let mut current: HashMap<String, String> = families.iter().filter(|family|
        provider_catalog::provider_definition(family).is_some_and(|p| p.supports_api_key))
        .flat_map(|family| {
        let mut identities = accounts::snapshot_identities(family, &accounts::load_accounts(family));
        identities.entry(family.clone()).or_default();
        identities
    }).collect();
    current.extend(account_index::managed_identities());
    if let Some(identity) = providers::claude::default_identity() {
        current.insert("claude".into(), identity);
    }
    snapshot_store::retain_account_identities(snapshots, expected, &current);
}

/// The panel window's auth center (M3): every auth family with its account
/// rows — antigravity slots, cursor accounts, and the single OAuth login of
/// codex/copilot/grok. Read-only assembly over the existing stores; quota
/// history comes from the snapshot cache. Saved session status comes from
/// the owning credential store.
#[tauri::command]
fn auth_center_list() -> Vec<auth_center::AuthFamilyGroup> {
    let mut groups = auth_center::collect();
    if let Ok(map) = last_ok().lock() {
        auth_center::attach_last_ok_at(&mut groups, |id| map.get(id).map(|entry| entry.at));
    }
    let last_used = usage_history::last_used_map();
    auth_center::attach_last_used_at(&mut groups, |id| last_used.get(id).copied());
    groups
}

/// Read-only onboarding probe: installed tools, credential presence and the
/// source of each credential. Environment variables are re-read on every call.
#[tauri::command]
fn source_probe() -> source_probe::SourceProbeReport {
    source_probe::probe_all()
}

/// Credential probe for the Customize "?" and gear panels: is a key saved
/// in %APPDATA%\Pane\<provider>.json, is one of the provider's env vars
/// set, and which local CLI/desktop sign-in exists (a human-readable
/// description from the provider's local_credential_hint, null when none).
/// Account cards ("claude@ab12cd34") report their family's status — the
/// family owns every credential source.
/// The credential facts for one family. Kept separate from the command so the
/// batch variant can reuse an already-shared environment/PATH snapshot —
/// probing every family on its own re-read the registry and re-listed 149 PATH
/// directories per call, which is what made the settings page crawl.
fn credential_status_for(family: &str, probe: &source_probe::SourceProbe) -> Value {
    // Multi-account families: the account list is the key store now (the
    // old <provider>.json main key file was imported and removed), so
    // "stored key" means "the accounts list has at least one entry". Login
    // families keep their accounts in login-accounts/<family>.json, NOT in
    // accounts/<family>.json — reading the wrong store made a signed-in
    // CodeBuddy/WorkBuddy look unconfigured.
    // One vault read serves both the boolean and the masked preview: asking
    // `stored_key_file` twice per family doubled the secrets-store traffic on
    // every settings open.
    let key_store_family = login_accounts::takes_login_accounts(family)
        || accounts::provider_takes_accounts(family);
    let stored_secret = if key_store_family {
        None
    } else {
        providers::stored_key_file(family)
    };
    let stored_key = if login_accounts::takes_login_accounts(family) {
        !login_accounts::load(family).is_empty()
    } else if accounts::provider_takes_accounts(family) {
        !accounts::load_accounts(family).is_empty()
    } else {
        stored_secret.is_some()
    };
    let env_key = provider_catalog::provider_env_vars(&family)
        .iter()
        .any(|var| std::env::var(var).is_ok_and(|v| !v.trim().is_empty()));
    let mut local_cli = probe.local_hint.clone();
    // Subscription/membership badge: Cursor reads it straight from the
    // editor's local state DB (same source cockpit badges accounts with);
    // other providers surface their plan on the quota card itself.
    let membership = match family {
        "cursor" => providers::cursor::local_membership(),
        // Every other provider: the plan of the last good snapshot — Codex
        // reports team, Copilot reports Pro (Student), Antigravity reports
        // Google AI Pro, Grok reports X Premium/SuperGrok — so the tier is
        // visible even before the quota card paints.
        _ => cached_plan_for(family),
    };
    // Kimi can expose an old CLI OAuth file even when the card is actually
    // using the API key supplied to Pane. Report only the source selected by
    // the same precedence used by the refresh path.
    let active_source = if family == "kimi" {
        providers::kimi::preferred_source(stored_key || env_key, local_cli.is_some())
    } else {
        None
    };
    if family == "kimi" && active_source == Some("api_key") {
        local_cli = None;
    }
    // Pane's own OAuth login (the gear panel's "Sign in with browser") is
    // a credential source separate from the CLI's sign-in; report its
    // account label so the status chips can show it.
    let oauth_label = match family {
        "codex" | "grok" | "copilot" => oauth::label(family),
        _ => None,
    };
    let masked_key = stored_secret.as_deref().map(secret_identity::mask_api_key);
    json!({
        "storedKey": stored_key,
        "maskedKey": masked_key,
        "envKey": env_key,
        "envVars": probe.env_vars,
        "localCli": local_cli,
        "oauth": oauth_label,
        "activeSource": active_source,
        "membership": membership,
        "installState": probe.install_state,
        "installEvidence": probe.install_evidence,
        "credentialSource": probe.credential_source,
    })
}

/// Credential probe for the Customize "?" and gear panels: is a key saved
/// in %APPDATA%\Pane\<provider>.json, is one of the provider's env vars
/// set, and which local CLI/desktop sign-in exists (a human-readable
/// description from the provider's local_credential_hint, null when none).
/// Account cards ("claude@ab12cd34") report their family's status — the
/// family owns every credential source.
///
/// Async so Tauri runs it off the UI thread: the probe lists every PATH
/// directory, and a synchronous command stalled clicks for its whole run.
#[tauri::command]
async fn get_credential_status(provider: String) -> Value {
    let family = family_of(&provider);
    let probe = source_probe::probe_family(&family);
    credential_status_for(&family, &probe)
}

/// The same facts for many families at once, sharing ONE environment and
/// PATH listing. The settings page asks for ~80 families on open; probing
/// them one by one re-read the registry and re-listed the PATH on every
/// call, which is what made the page feel frozen.
#[tauri::command]
async fn get_credential_statuses(providers: Vec<String>) -> serde_json::Map<String, Value> {
    let families: Vec<String> = providers.iter().map(|id| family_of(id)).collect();
    let probes = source_probe::probe_families(families.iter().map(|family| family.as_str()));
    let mut out = serde_json::Map::new();
    for family in families {
        if out.contains_key(&family) {
            continue;
        }
        let probe = probes.get(&family);
        let status = match probe {
            Some(probe) => credential_status_for(&family, probe),
            None => credential_status_for(
                &family,
                &source_probe::SourceProbe {
                    family: family.clone(),
                    display_name: family.clone(),
                    install_state: "unknown",
                    install_evidence: Vec::new(),
                    credential_state: "absent",
                    credential_source: "none".to_string(),
                    env_vars: Vec::new(),
                    local_hint: None,
                },
            ),
        };
        out.insert(family, status);
    }
    out
}

/// Opens a provider quick link in the default browser. Only plain web URLs —
/// nothing that could launch a program.
#[tauri::command]
fn open_link(app: tauri::AppHandle, url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("only http(s) links allowed".into());
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("open link: {e}"))
}

/// A share card is a few hundred KB of PNG at 2x scale; 8 MB of base64
/// (6 MB decoded) leaves generous headroom while bounding what any code
/// running in the WebView can hand us.
const MAX_SHARE_PNG_BASE64: usize = 8 * 1024 * 1024;
/// Raw RGBA is 4 bytes per pixel, so 16 M pixels caps the expansion at
/// 64 MB. Real cards are ~1200x2400 (≈3 M pixels).
const MAX_SHARE_PNG_PIXELS: u64 = 16_000_000;

/// Reads width/height out of a PNG's IHDR chunk, which is always the first
/// chunk right after the 8-byte signature. Checking the declared dimensions
/// *before* handing the bytes to a decoder is what keeps a decompression
/// bomb (tiny file, billions of pixels) from being expanded at all.
fn png_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return Err("not a PNG".into());
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w == 0 || h == 0 {
        return Err("empty image".into());
    }
    Ok((w, h))
}

/// Validates the encoded size, PNG signature, declared dimensions and pixel
/// count before any decoder sees the bytes. Shared by clipboard copy and the
/// downloadable PNG so both paths have exactly the same bounds.
fn decode_share_png(png_base64: &str) -> Result<(Vec<u8>, u32, u32), String> {
    use base64::Engine;
    let png_base64 = png_base64.trim();
    if png_base64.len() > MAX_SHARE_PNG_BASE64 {
        return Err("share image too large".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(png_base64)
        .map_err(|e| format!("decode png: {e}"))?;
    let (dw, dh) = png_dimensions(&bytes)?;
    if u64::from(dw) * u64::from(dh) > MAX_SHARE_PNG_PIXELS {
        return Err("share image too large".into());
    }
    Ok((bytes, dw, dh))
}

/// Puts a share-card PNG (rendered by the frontend on a canvas) onto the
/// Windows clipboard as a real image.
///
/// Every command is callable by whatever JavaScript runs in the WebView, so
/// the encoded size and the declared pixel count are both bounded before any
/// decoding happens — otherwise a crafted PNG could force a multi-gigabyte
/// RGBA allocation and take the tray process down.
#[tauri::command]
fn copy_share_image(png_base64: String) -> Result<(), String> {
    let (bytes, dw, dh) = decode_share_png(&png_base64)?;
    let img = tauri::image::Image::from_bytes(&bytes).map_err(|e| format!("parse png: {e}"))?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w != dw as usize || h != dh as usize {
        return Err("share image dimensions mismatch".into());
    }
    let rgba = img.rgba().to_vec();
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("clipboard: {e}"))?;
    clipboard
        .set_image(arboard::ImageData {
            width: w,
            height: h,
            bytes: rgba.into(),
        })
        .map_err(|e| format!("copy image: {e}"))
}

/// Writes a share-card PNG into the user's Downloads folder (no native file
/// dialog: opening one would blur and hide the popover that owns the preview)
/// and returns the exact path so the preview can show it.
#[tauri::command]
fn save_share_image(
    app: tauri::AppHandle,
    png_base64: String,
    suggested_name: String,
) -> Result<String, String> {
    let (bytes, _, _) = decode_share_png(&png_base64)?;
    let dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|e| format!("save dir: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("create save dir: {e}"))?;
    let name = share_image::sanitize_file_name(&suggested_name);
    let path = share_image::unique_path(&dir, &name);
    std::fs::write(&path, &bytes).map_err(|e| format!("write image: {e}"))?;
    Ok(path.display().to_string())
}

fn debug_wake_shortcut() -> Option<&'static str> {
    cfg!(all(windows, debug_assertions)).then_some("Alt+3")
}

/// (Re-)registers the global toggle-popover shortcut. An empty string clears
/// it. The accelerator uses Tauri syntax, e.g. "Ctrl+Shift+U".
fn register_shortcut(app: &tauri::AppHandle, accel: &str) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let accel = accel.trim();
    if accel.is_empty() {
        return Ok(());
    }
    let shortcut: Shortcut = accel
        .parse()
        .map_err(|_| format!("could not parse shortcut \"{accel}\""))?;
    gs.on_shortcut(shortcut, |app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            window_shell::toggle_popover_centered(app);
        }
    })
    .map_err(|e| format!("register shortcut: {e}"))
}

#[tauri::command]
fn set_shortcut(app: tauri::AppHandle, shortcut: String) -> Result<(), String> {
    if let Some(fixed) = debug_wake_shortcut() {
        return Err(format!("The debug wake shortcut is fixed to {fixed}"));
    }
    let previous = load_config()
        .get("shortcut")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match register_shortcut(&app, &shortcut) {
        Ok(()) => Ok(()),
        Err(err) => {
            // register_shortcut clears the global registry before attempting
            // the new binding. Restore the last working shortcut so a failed
            // Alt+2 change does not leave the app unreachable.
            let _ = register_shortcut(&app, &previous);
            Err(format!("shortcut unavailable: {err}"))
        }
    }
}

/// Spends one banked Codex rate-limit reset credit. Irreversible — the
/// frontend shows a confirm dialog before calling this.
#[tauri::command]
async fn codex_redeem_credit(
    credit_id: String,
    provider_id: Option<String>,
) -> Result<String, String> {
    // provider_id routes multi-account redeems; absent = the default card
    // (older frontend builds during an update overlap).
    let pid = provider_id.unwrap_or_else(|| "codex".into());
    providers::codex::redeem_credit(&pid, &credit_id).await
}

#[tauri::command]
async fn opendesign_redeem_card(target: String) -> Result<(), String> {
    providers::opendesign::redeem_card(&target).await
}

/// Update manifest endpoints, tried in order. The original upstream's
/// trypane.xyz server and ItsJazii releases were dropped when the project
/// detached — their builds are signed with a key this app no longer trusts,
/// so querying them could only produce signature failures.
///
/// The first endpoint is our own edge route: the same GitHub manifest,
/// except CN clients get the Windows installer URL rewritten to the Gitee
/// mirror (GitHub release assets measure ~40 KB/s from Chinese networks
/// against ~1.9 MB/s from Gitee). The edge decides by the request's country
/// — but a CN user behind a global proxy exits abroad, so Cloudflare sees
/// the proxy's country and the geo branch misses exactly the users who
/// suffer most. A client that resolves a proxy therefore asks for the
/// mirror explicitly (`?source=gitee`); the route still probes the mirror
/// before offering it. Second comes the plain edge route (geo by IP), then
/// GitHub's own manifest as the reachable-everywhere fallback.
///
/// Ordering matters: tauri-plugin-updater only advances to the next URL when
/// a request fails or answers non-2xx, never for slowness.
fn updater_endpoint_strings() -> [String; 3] {
    let edge = "https://pane.threetwoa.live/update/latest.json";
    let first = if providers::outbound_proxy_url().is_some() {
        format!("{edge}?source=gitee")
    } else {
        edge.to_string()
    };
    let endpoints = [
        first,
        edge.to_string(),
        "https://github.com/Aafff623/pane/releases/latest/download/latest.json".into(),
    ];
    // Support aid: PANE_UPDATE_DEBUG=1 makes the resolved order visible in
    // the log, which is the only way to tell which manifest (and therefore
    // which download host) a machine actually took.
    if std::env::var_os("PANE_UPDATE_DEBUG").is_some() {
        eprintln!("[pane] updater endpoints: {endpoints:?}");
    }
    endpoints
}

fn build_updater(app: &tauri::AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;
    let endpoints = updater_endpoint_strings()
        .into_iter()
        .map(|endpoint| endpoint.parse().map_err(|e| format!("endpoint parse: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let mut builder = app
        .updater_builder()
        .endpoints(endpoints)
        .map_err(|e| e.to_string())?;
    // The plugin's client reads proxy env vars only — a Clash-style Windows
    // system proxy is invisible to it (the plugin builds reqwest without the
    // system-proxy feature), so manifest fetches rode a direct github.com
    // connection and died on flaky links with "error sending request". Feed
    // it the same chain every provider client uses. An unparsable proxy
    // value is skipped, not fatal — same tolerance as providers' http_builder.
    if let Some(url) = providers::outbound_proxy_url() {
        if let Ok(proxy) = url.parse() {
            builder = builder.proxy(proxy);
        }
    }
    // Cap the manifest check so a dead link errors in seconds instead of
    // parking the install button on OS-level TCP timeouts. The plugin
    // builds the download client without a total timeout, so this never
    // cuts a slow installer download short.
    builder = builder.timeout(std::time::Duration::from_secs(20));
    // On Windows the updater launches the NSIS installer and exits this
    // process itself. Release our WebView2 environment in the hook so the
    // installer's relaunch never races the old process over EBWebView.
    let release_handle = app.clone();
    builder = builder.on_before_exit(move || {
        window_shell::release_webview_for_update(&release_handle);
    });
    builder.build().map_err(|e| e.to_string())
}

/// Frontend boot diagnostics (WebView load failures, ready timeout, reload
/// attempts). Logged to startup.log; never accepts credentials.
#[tauri::command]
fn report_startup_event(event: String, detail: Option<String>) {
    startup_log::record(&event, detail.as_deref());
}

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
enum UpdateProgress {
    Checking,
    Downloading { percent: Option<u8> },
    Verifying,
    Installing,
    Failed { error: String },
}

static UPDATE_PROGRESS: Mutex<Option<UpdateProgress>> = Mutex::new(None);

fn publish_update_progress(app: &tauri::AppHandle, progress: UpdateProgress) {
    *UPDATE_PROGRESS.lock().unwrap_or_else(|error| error.into_inner()) = Some(progress.clone());
    let _ = app.emit("update-progress", progress);
}

#[tauri::command]
fn update_progress() -> Option<UpdateProgress> {
    UPDATE_PROGRESS.lock().unwrap_or_else(|error| error.into_inner()).clone()
}

#[tauri::command]
async fn install_update(app: tauri::AppHandle) -> Result<Option<UpdateProgress>, String> {
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(_guard) = INSTALL.try_lock() else {
        return Ok(update_progress());
    };
    publish_update_progress(&app, UpdateProgress::Checking);
    let result = download_and_install_update(&app).await;
    if let Err(error) = &result {
        publish_update_progress(&app, UpdateProgress::Failed { error: error.clone() });
    }
    result.map(|()| None)
}

async fn download_and_install_update(app: &tauri::AppHandle) -> Result<(), String> {
    let update = build_updater(app)?
        .check()
        .await
        .map_err(|error| error.to_string())?
        .ok_or("update no longer available — try again shortly")?;
    let mut downloaded = 0_u64;
    let mut last_percent = None;
    publish_update_progress(app, UpdateProgress::Downloading { percent: None });
    let installer = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                let percent = total.filter(|size| *size > 0).map(|size| {
                    (u128::from(downloaded.min(size)) * 100 / u128::from(size)) as u8
                });
                if percent != last_percent {
                    last_percent = percent;
                    publish_update_progress(app, UpdateProgress::Downloading { percent });
                }
            },
            || publish_update_progress(app, UpdateProgress::Verifying),
        )
        .await
        .map_err(|error| error.to_string())?;

    publish_update_progress(app, UpdateProgress::Installing);
    startup_log::record("update_install_started", Some(&update.version));
    let tray = app.tray_by_id("tray");
    if let Some(tray) = &tray {
        let _ = tray.set_visible(false);
    }
    #[cfg(windows)]
    std::env::set_var("REBOOT", "ReallySuppress");
    let result = update.install(installer);
    #[cfg(windows)]
    std::env::remove_var("REBOOT");
    if let Err(error) = result {
        startup_log::record("update_install_failed", Some(&error.to_string()));
        if let Some(tray) = &tray {
            let _ = tray.set_visible(true);
        }
        return Err(error.to_string());
    }
    // Windows never reaches this line: the updater launches the installer
    // and exits this process (after the on_before_exit hook above). Other
    // platforms return from install and restart through Tauri.
    app.restart();
}

/// Popover-open update check: the footer asks on every tray click and
/// shows an Update button when this returns a newer version.
#[tauri::command]
async fn check_update(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let updater = build_updater(&app)?;
    updater
        .check()
        .await
        .map(|u| u.map(|u| u.version.clone()))
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct UpdateInfo {
    version: String,
    notes: Option<String>,
}

/// Same check as `check_update`, plus the release body the updater already
/// parsed. The About page uses it for the notes summary; no extra request.
#[tauri::command]
async fn check_update_details(app: tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    let updater = build_updater(&app)?;
    updater
        .check()
        .await
        .map(|u| {
            u.map(|u| UpdateInfo {
                version: u.version.clone(),
                notes: u.body.clone(),
            })
        })
        .map_err(|e| e.to_string())
}

/// StepFun Step Plan: test pasted credentials (token pair, or account +
/// password which runs a throwaway login). Never writes anything.
#[tauri::command]
async fn stepfun_plan_test(
    token: String,
    username: String,
    password: String,
) -> Result<serde_json::Value, String> {
    let snap = providers::stepfun_plan::snapshot_with_creds(&token, &username, &password).await;
    Ok(serde_json::json!({
        "ok": snap.status == "ok",
        "status": snap.status,
        "metrics": snap.metrics.len(),
        "limited": snap.limited,
        "message": snap.error.unwrap_or_default(),
    }))
}

/// StepFun Step Plan: persist credentials. Account + password without a
/// token runs one real login so the stored pair is born here (and a bad
/// password fails at save time, not at the next refresh).
#[tauri::command]
async fn stepfun_plan_save(
    token: String,
    username: String,
    password: String,
) -> Result<(), String> {
    providers::stepfun_plan::save_creds_interactive(&token, &username, &password).await
}

/// StepFun Step Plan: drop the stored pair + account.
#[tauri::command]
async fn stepfun_plan_clear() {
    providers::stepfun_plan::clear_creds().await;
}

/// SenseNova: build the PKCE authorization URL for the one-time browser
/// sign-in (the verifier/state stay in memory for `sensenova_oauth_finish`).
#[tauri::command]
fn sensenova_oauth_start() -> String {
    providers::sensenova::oauth_start()
}

/// SenseNova: exchange/persist whatever the browser yielded (redirect URL,
/// token payload, bare access token, or raw code) and probe the pools.
#[tauri::command]
async fn sensenova_oauth_finish(input: String) -> Result<providers::Snapshot, String> {
    providers::sensenova::oauth_finish(&input).await
}

/// Startup + the user's chosen interval: quiet update check; a hit emits
/// "update-available" with the new version so the frontend can show its
/// banner. 404 (no releases yet) and offline are non-events. The interval is
/// re-read every half hour so a change in Settings takes effect without a
/// restart; 0 turns the automatic check off.
fn spawn_update_checker(app: &tauri::AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last_check: Option<std::time::Instant> = None;
        loop {
            let hours = config_with_defaults(load_config())
                .get("updateCheckHours")
                .and_then(Value::as_u64)
                .unwrap_or(4);
            let due = hours > 0
                && last_check.is_none_or(|at| {
                    at.elapsed() >= std::time::Duration::from_secs(hours * 3600)
                });
            if due {
                last_check = Some(std::time::Instant::now());
                if let Ok(updater) = build_updater(&handle) {
                    match updater.check().await {
                        Ok(Some(update)) => {
                            let _ = handle.emit("update-available", update.version.clone());
                        }
                        Ok(None) => {}
                        Err(e) => eprintln!("[pane] update check: {e}"),
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(30 * 60)).await;
        }
    });
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    #[cfg(all(windows, debug_assertions))]
    if let Err(error) = platform::set_taskbar_app_id(&context.config().identifier) {
        eprintln!("[pane] debug taskbar identity: {error}");
    }
    let app = tauri::Builder::default()
        // Second launches just poke the existing instance's popover open
        // instead of spawning a duplicate tray icon (Mac parity).
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            window_shell::toggle_popover_centered(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            lan_share::share_state,
            lan_share::share_start,
            lan_share::share_stop,
            lan_share::share_preview,
            lan_share::share_invite,
            lan_share::share_revoke,
            lan_share::receiver::share_add_source,
            lan_share::receiver::share_remove_source,
            lan_share::receiver::share_sources,
            keyvault_list,
            keyvault_add,
            keyvault_remove,
            keyvault_copy,
            keyvault_status,
            keyvault_set_password,
            keyvault_set_recovery,
            keyvault_recovery_questions,
            keyvault_recovery_reset,
            keyvault_v3_setup,
            agent_skill_plan,
            agent_skill_install,
            font_pack_list,
            font_pack_download,
            font_pack_install,
            font_pack_remove,
            workbuddy_web_status,
            workbuddy_web_set_enabled,
            workbuddy_web_import_chrome,
            workbuddy_web_save_cookie,
            workbuddy_web_clear,
            web_session_login_status,
            web_session_login,
            web_session_login_clear,
            save_text_file,
            backup_export_dialog,
            backup_preview_dialog,
            backup_apply_path,
            keyvault_v3_enable_recovery_code,
            keyvault_v3_disable_recovery_code,
            keyvault_v3_reset_unlock_code,
            keyvault_unlock,
            keyvault_unlock_with_answers,
            keyvault_lock,
            keyvault_reveal,
            keyvault_set_note,
            keyvault_rename,
            fetch_usage,
            refresh_provider,
            test_provider,
            cached_usage,
            fetch_spend,
            fetch_spend_sources,
            fetch_exchange_rates,
            get_cached_exchange_rates,
            check_env_conflicts,
            cloud_sync_save_secret,
            cloud_sync_test,
            cloud_sync_push,
            cloud_sync_pull,
            smart_grouping_save_key,
            smart_grouping_key_status,
            smart_grouping_test,
            smart_grouping_generate,
            fetch_rtk_savings,
            rtk_upgrade::rtk_update_status,
            rtk_upgrade::rtk_update,
            wallpaper::wallpaper_get,
            wallpaper::wallpaper_set,
            wallpaper::wallpaper_remove,
            rtk_integration_targets,
            install_rtk,
            install_rtk_integration,
            get_pricing_overrides,
            save_pricing_overrides,
            rebuild_spend_pricing,
            fetch_credit_history,
            fetch_meter_history,
            fetch_meter_samples,
            get_boot_id,
            fetch_spend_history,
            fetch_credit_extras,
            fetch_spend_daily,
            fetch_spend_projection,
            fetch_skill_usage,
            fetch_zcode_usage_metrics,
            fetch_qoder_spend,
            rescan_qoder_sessions,
            antigravity_capture_account,
            login_commands::cursor_oauth_start,
            login_commands::cursor_oauth_poll,
            login_commands::cursor_oauth_cancel,
            login_commands::cursor_import,
            set_api_key,
            reveal_provider_key,
            reveal_account_key,
            change_master_password,
            onenewapi_commands::onenewapi_list_sites,
            onenewapi_commands::onenewapi_probe_site,
            onenewapi_commands::onenewapi_create_site,
            onenewapi_commands::onenewapi_update_site,
            onenewapi_commands::onenewapi_set_site_access_token,
            onenewapi_commands::onenewapi_delete_site,
            onenewapi_commands::onenewapi_create_key,
            onenewapi_commands::onenewapi_update_key,
            onenewapi_commands::onenewapi_delete_key,
            get_base_url,
            test_api_key,
            import_scan,
            import_probe,
            import_apply,
            account_add,
            account_update,
            account_remove,
            account_delete,
            account_archive,
            account_restore,
            remove_usage_history,
            remove_family_usage_history,
            archived_accounts,
            account_rename,
            account_set_default,
            account_list,
            auth_center_list,
            get_credential_status,
            get_credential_statuses,
            source_probe,
            discovery_prompts_state,
            discovery_prompts_accept,
            discovery_prompts_dismiss,
            discovery_prompts_mark_closed,
            login_commands::oauth_start,
            login_commands::oauth_poll,
            login_commands::oauth_cancel,
            login_commands::codex_login_start,
            login_commands::codex_login_poll,
            login_commands::codex_login_cancel,
            login_commands::codex_paste_callback,
            login_commands::kiro_login_start,
            login_commands::kiro_login_poll,
            login_commands::kiro_login_cancel,
            login_commands::qoder_login_start,
            login_commands::qoder_login_poll,
            login_commands::qoder_login_cancel,
            login_commands::codebuddy_login_start,
            login_commands::codebuddy_login_poll,
            login_commands::codebuddy_login_cancel,
            login_commands::codebuddycn_login_start,
            login_commands::codebuddycn_login_poll,
            login_commands::codebuddycn_login_cancel,
            login_commands::workbuddy_login_start,
            login_commands::workbuddy_login_poll,
            login_commands::workbuddy_login_cancel,
            login_commands::workbuddyai_login_start,
            login_commands::workbuddyai_login_poll,
            login_commands::workbuddyai_login_cancel,
            login_commands::windsurf_login_start,
            login_commands::windsurf_login_poll,
            login_commands::windsurf_login_cancel,
            login_commands::trae_login_start,
            login_commands::trae_login_poll,
            login_commands::trae_login_cancel,
            login_commands::zed_login_start,
            login_commands::zed_login_poll,
            login_commands::zed_login_cancel,
            login_commands::oauth_logout,
            get_config,
            default_disabled_families,
            fetch_modeldial_quota,
            fetch_modeldial_radar,
            read_magpie_routing,
            proxy_status,
            set_config,
            system_ui_locale,
            list_system_fonts,
            get_autostart,
            set_autostart,
            sync_tray_surfaces,
            open_link,
            copy_share_image,
            save_share_image,
            set_shortcut,
            window_shell::hide_popover,
            window_shell::popover_ui_ready,
            report_startup_event,
            window_shell::replay_tour,
            codex_redeem_credit,
            opendesign_redeem_card,
            install_update,
            update_progress,
            check_update,
            check_update_details,
            window_shell::set_popover_scale,
            window_shell::center_popover,
            window_shell::open_panel_window,
            window_shell::close_panel_window,
            window_shell::minimize_panel_window,
            window_shell::get_window_form,
            window_shell::set_window_form,
            stepfun_plan_test,
            stepfun_plan_save,
            stepfun_plan_clear,
            sensenova_oauth_start,
            sensenova_oauth_finish
        ])
        .setup(|app| {
            lan_share::start_receiver();
            // Identity migration (#105) moved autostart to the new product
            // name but never deleted `Run\Pane`; a machine with an older
            // install kept booting it and re-offering the update it had
            // already installed. Retire that stale value every launch.
            #[cfg(windows)]
            if let Some(old) = legacy_autostart::retire_legacy_autostart() {
                eprintln!("[pane] retired legacy autostart entry: {old}");
            }
            // The old build writes its own Run value at the end of setup, so
            // when both versions launch at logon the early delete above is
            // undone seconds later. Re-check after the startup wave; one
            // successful removal ends the loop (the old build only writes
            // once per launch).
            #[cfg(windows)]
            tauri::async_runtime::spawn(async {
                for seconds in [12u64, 30, 90] {
                    tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                    if let Some(old) = legacy_autostart::retire_legacy_autostart() {
                        eprintln!(
                            "[pane] retired legacy autostart entry after old build startup: {old}"
                        );
                        break;
                    }
                }
            });
            // Identity migration (#105): the old app's autostart entry is
            // registered under the old product name. Carry the preference
            // over and point the entry at the executable that is running;
            // recording its path means a later install replaces a dev-build
            // entry instead of trusting a bare "already enabled" bit.
            let marker = providers::config_dir().join("identity-migrated");
            let current_exe = std::env::current_exe()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            let migrated_exe = std::fs::read_to_string(&marker)
                .map(|raw| raw.trim().to_string())
                .unwrap_or_default();
            if migrated_exe != current_exe {
                let cfg = config_with_defaults(load_config());
                if cfg
                    .get("autostart")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    && autostart_manages_os_entry()
                {
                    use tauri_plugin_autostart::ManagerExt;
                    let _ = app.autolaunch().enable();
                }
                let _ = std::fs::write(marker, &current_exe);
            }
            spawn_update_checker(app.handle());
            spawn_share_watcher(app.handle().clone());
            spawn_auto_refresh(app.handle().clone());
            spawn_spend_refresh(app.handle().clone());
            // Dev-build resilience: every window's WebView loads from the
            // Vite dev server on :1420. When pane starts before Vite is up
            // — or Vite is restarted while pane runs — the window sits on
            // the browser's connection-refused page and the panel looks
            // dead. Watch the dev origin and navigate every webview back
            // the moment it answers again. Installed builds bundle the
            // frontend and never take this path.
            #[cfg(debug_assertions)]
            {
                let dev_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    const DEV_ORIGIN: &str = "http://127.0.0.1:1420/";
                    let probe = reqwest::Client::builder()
                        .no_proxy()
                        .timeout(std::time::Duration::from_secs(2))
                        .build()
                        .expect("dev-origin probe client");
                    let up = || async {
                        probe
                            .get(DEV_ORIGIN)
                            .send()
                            .await
                            .map(|resp| resp.status().as_u16() < 500)
                            .unwrap_or(false)
                    };
                    let mut was_down = false;
                    loop {
                        let now_up = up().await;
                        if !now_up {
                            if !was_down {
                                eprintln!(
                                    "[pane] dev origin down — the panel will reload when Vite returns"
                                );
                                was_down = true;
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        } else {
                            if was_down {
                                let Ok(url) = DEV_ORIGIN.parse::<tauri::Url>() else {
                                    return;
                                };
                                for (_, window) in dev_handle.webview_windows() {
                                    if let Err(error) = window.navigate(url.clone()) {
                                        eprintln!("[pane] dev-origin reload: {error}");
                                    }
                                }
                                eprintln!("[pane] Vite is back — panel reloaded");
                                was_down = false;
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                        }
                    }
                });
            }
            let menu = build_tray_menu(app.handle())?;
            let cached_tray = load_persisted_main_tray();
            let cached_tooltip = cached_tray
                .as_ref()
                .map(|tray| tray.tooltip.as_str())
                .unwrap_or("Pane");
            let cached_icon = cached_tray.as_ref().and_then(|tray| {
                (!tray.lefts.is_empty()).then(|| {
                    tauri::image::Image::new_owned(
                        draw_tray_numbers_for(&tray.lefts, tray.severity),
                        32,
                        32,
                    )
                })
            });

            TrayIconBuilder::with_id("tray")
                .icon(cached_icon.unwrap_or_else(|| app.default_window_icon().unwrap().clone()))
                .tooltip(cached_tooltip)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| {
                    match event.id.as_ref() {
                        "quit" => app.exit(0),
                        // Menu callbacks are synchronous main-thread code —
                        // building a window here deadlocks (see
                        // ensure_panel_window), so hop to the async runtime.
                        "open_panel" | "open_settings" | "tray_more" => {
                            let handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(e) = window_shell::ensure_panel_window(&handle).await {
                                    eprintln!("[pane] tray open panel: {e}");
                                }
                            });
                        }
                        "show_popover" => {
                            window_shell::toggle_popover_centered(app);
                            rebuild_tray_menu(app);
                        }
                        "refresh_all" => {
                            let handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                // Same courtesy as the frontend Refresh
                                // button: ordinary error benches must not
                                // stand between the click and a real fetch.
                                clear_soft_benches();
                                fetch_and_broadcast_usage(&handle, None).await;
                            });
                        }
                        "autostart" => {
                            let enable = !autostart_now_enabled(app);
                            // Same pair as the set_autostart command: persist
                            // the choice, then flip the registry entry — the
                            // second half only outside dev builds.
                            let _ = set_config_inner(json!({ "autostart": enable }));
                            if autostart_manages_os_entry() {
                                use tauri_plugin_autostart::ManagerExt;
                                let manager = app.autolaunch();
                                let result = if enable {
                                    manager.enable()
                                } else {
                                    manager.disable()
                                };
                                if let Err(e) = result {
                                    eprintln!("[pane] tray autostart: {e}");
                                }
                            }
                            rebuild_tray_menu(app);
                        }
                        id if id.starts_with("tray_provider:") => {
                            // Provider rows are status shortcuts, not a
                            // second settings surface. Return to the live
                            // dashboard so the user can inspect that card.
                            window_shell::toggle_popover_centered(app);
                            rebuild_tray_menu(app);
                        }
                        _ => {}
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    match event {
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            position,
                            ..
                        } => window_shell::toggle_popover(tray.app_handle(), position),
                        // Refresh check states (popover visible, autostart)
                        // right before the menu opens.
                        TrayIconEvent::Click {
                            button: MouseButton::Right,
                            button_state: MouseButtonState::Down,
                            ..
                        } => {
                            // The native menu is already attached to the tray.
                            // Do not replace it during the opening gesture.
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // Leave the first WebView2 load at the normal memory target. Some
            // WebView2 versions can paint a blank/black surface when the
            // target is lowered before the hidden document finishes loading.
            // Later hide transitions still lower it after a real paint.
            if let Some(wv) = app.get_webview_window("main") {
                hide_window_border(&wv);
            }

            httpapi::set_app_identifier(app.config().identifier.clone());
            httpapi::start(app.handle().clone());
            rtk_upgrade::spawn_background_checks();

            // Installed builds only: a dev exe must not touch the user's
            // desktop or Start Menu.
            #[cfg(windows)]
            if !cfg!(debug_assertions) {
                rename_install_shortcuts();
            }

            let startup_config = load_config();
            let saved_shortcut = startup_config
                .get("shortcut")
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Err(e) = register_shortcut(app.handle(), debug_wake_shortcut().unwrap_or(saved_shortcut)) {
                eprintln!("[pane] shortcut: {e}");
            }

            // Start with Windows is on by default (like the Mac app's
            // launch-at-login) and re-asserted each launch so the registry
            // entry follows the exe if it moves — e.g. loose exe → installed.
            // An explicit "off" in Settings removes it for the same reason.
            // Debug builds never reach the registry at all: their exe is not
            // a standalone app.
            if autostart_manages_os_entry() {
                use tauri_plugin_autostart::ManagerExt;
                let manager = app.autolaunch();
                if autostart_preference() {
                    let _ = manager.enable();
                } else {
                    let _ = manager.disable();
                }
            }

            #[cfg(debug_assertions)]
            {
                let args: Vec<_> = std::env::args_os().collect();
                if args.iter().any(|arg| arg == "--open-settings") {
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = window_shell::ensure_panel_window(&handle).await {
                            eprintln!("[pane] debug open settings: {error}");
                        }
                    });
                }
                if args.iter().any(|arg| arg == "--open-dashboard") {
                    window_shell::toggle_popover_centered(app.handle());
                }
            }

            Ok(())
        })
        .on_page_load(|webview, payload| {
            let label = webview.label();
            match payload.event() {
                tauri::webview::PageLoadEvent::Started => {
                    if label == "main" {
                        window_shell::popover_document_loading(webview.app_handle());
                    }
                    startup_log::record("webview_page_load_started", Some(label));
                }
                tauri::webview::PageLoadEvent::Finished => {
                    startup_log::record(
                        "webview_page_load_finished",
                        Some(&format!("{label} {}", payload.url())),
                    );
                }
            }
        })
        .on_window_event(|window, event| {
            if window.label() == "panel" {
                match event {
                    WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
                        window_shell::schedule_panel_bounds_save(window.clone());
                    }
                    WindowEvent::CloseRequested { .. } => window_shell::save_panel_bounds(window),
                    _ => {}
                }
                return;
            }
            if window.label() == "main" {
                if let WindowEvent::Focused(gained) = event {
                    if *gained {
                        window_shell::note_focus_gained();
                        return;
                    }
                    if !window_shell::popover_is_ready() || !window.is_visible().unwrap_or(false) {
                        return;
                    }
                    #[cfg(debug_assertions)]
                    if std::env::args_os().any(|arg| arg == "--open-dashboard") {
                        return;
                    }
                    // When the pane process has no foreground rights (e.g.
                    // launched by an agent/automation), Windows grants the
                    // freshly shown window focus for a few milliseconds and
                    // immediately yanks it back. That gain→yank roundtrip is
                    // not "the user clicked away" — hiding on it is what made
                    // the popover impossible to summon. A real click-away
                    // happens after focus was held for a noticeable time.
                    if window_shell::focus_gained_within(500) {
                        return;
                    }
                    // A pinned window stays open above other apps; an
                    // unlocked window is in position-adjust mode and must
                    // stay put while the user drags it. Both exit through
                    // Esc / Alt+2 / the tray, not an outside click.
                    let cfg = load_config();
                    let pinned = cfg
                        .get("popoverPin")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let unlocked = !cfg
                        .get("popoverLock")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    if pinned || unlocked {
                        return;
                    }
                    if let Some(wv) = window.app_handle().get_webview_window("main") {
                        window_shell::dismiss_popover(&wv);
                    }
                    window_shell::note_auto_hide();
                }
            }
        })
        .build(context)
        .expect("error while building tauri application");
    app.run(|_app_handle, event| {
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            // Destroying the last window during an update restart would end
            // the event loop before the WebView2 children have exited.
            if window_shell::update_release_in_progress() {
                api.prevent_exit();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        cached_extra_account_id_is_configured, card_is_disabled,
        commit_strip_state_after_apply, load_config_from, migrate_restored_default_history,
        refresh_minutes_from, set_config_in, strip_entry_application_order, strip_icon_ids_to_clear,
        strip_is_active, strip_reset_ids, tray_menu_signature, updater_endpoint_strings,
        StripEntry,
    };
    use serde_json::json;

    #[test]
    fn restoring_default_account_moves_history_to_bare_family_id() {
        let mut moves = Vec::new();
        migrate_restored_default_history("openrouter", "openrouter@fp", 0, |from, to| {
            moves.push((from.to_string(), to.to_string()));
        });
        assert_eq!(moves, vec![("openrouter@fp".to_string(), "openrouter".to_string())]);

        let mut moves = Vec::new();
        migrate_restored_default_history("openrouter", "openrouter@fp", 2, |from, to| {
            moves.push((from.to_string(), to.to_string()));
        });
        assert!(moves.is_empty());
    }

    #[test]
    fn tray_signature_changes_only_with_visible_menu_state() {
        let rows = vec![("claude".to_string(), "Claude · 42% left".to_string())];
        let first = tray_menu_signature(&rows, true, false, "zh");
        assert_eq!(first, tray_menu_signature(&rows, true, false, "zh"));
        assert_ne!(first, tray_menu_signature(&rows, false, false, "zh"));
        assert_ne!(first, tray_menu_signature(&rows, true, true, "zh"));
        assert_ne!(
            first,
            tray_menu_signature(&rows, true, false, "en")
        );
        let changed = vec![("claude".to_string(), "Claude · 41% left".to_string())];
        assert_ne!(first, tray_menu_signature(&changed, true, false, "zh"));
    }
    fn strip_entry(id: &str, value: u32) -> StripEntry {
        StripEntry {
            id: id.into(),
            logo: vec![0; 32 * 32 * 4],
            values: vec![value],
            tooltip: id.into(),
        }
    }

    #[test]
    fn updater_points_at_own_github_releases() {
        // Edge-first ladder (CN mirror + direct edge), the project's own
        // GitHub releases last; no upstream project endpoint anywhere.
        let endpoints = updater_endpoint_strings();
        assert_eq!(endpoints.len(), 3, "ladder shape: {endpoints:?}");
        assert_eq!(
            endpoints.last().unwrap(),
            "https://github.com/Aafff623/pane/releases/latest/download/latest.json"
        );
        assert!(
            endpoints.iter().all(|e| !e.contains("ItsJazii")),
            "an upstream endpoint survived: {endpoints:?}"
        );
    }









    #[test]
    fn refresh_interval_is_re_read_and_clamped_to_one_minute() {
        assert_eq!(refresh_minutes_from(&json!({"refreshMinutes": 7})), 7);
        assert_eq!(refresh_minutes_from(&json!({"refreshMinutes": 0})), 1);
        assert_eq!(refresh_minutes_from(&json!({"refreshMinutes": "7"})), 5);
        assert_eq!(refresh_minutes_from(&json!({})), 5);
    }

    #[test]
    fn tray_strip_order_change_rebuilds_all_pairs_right_to_left() {
        let previous = vec![strip_entry("claude", 50), strip_entry("codex", 60)];
        let next = vec![strip_entry("codex", 60), strip_entry("claude", 50)];

        let reset_ids = strip_reset_ids(&previous, &next);
        let application_ids: Vec<&str> = strip_entry_application_order(&next, true)
            .into_iter()
            .map(|entry| entry.id.as_str())
            .collect();

        assert_eq!(reset_ids, vec!["claude", "codex"]);
        assert_eq!(application_ids, vec!["claude", "codex"]);
    }

    #[test]
    fn tray_strip_value_change_keeps_existing_pairs() {
        let previous = vec![strip_entry("claude", 50), strip_entry("codex", 60)];
        let next = vec![strip_entry("claude", 40), strip_entry("codex", 30)];

        assert!(strip_reset_ids(&previous, &next).is_empty());
    }

    #[test]
    fn failed_tray_strip_clear_invalidates_cache_so_retry_rebuilds() {
        let previous = vec![strip_entry("claude", 50), strip_entry("codex", 60)];
        let same_order = previous.clone();
        let reordered = vec![strip_entry("codex", 60), strip_entry("claude", 50)];
        let mut cached = previous.clone();

        let result: Result<(), String> = Err("native tray update failed".into());
        assert!(commit_strip_state_after_apply(&mut cached, &same_order, result).is_err());
        cached.clear();

        assert!(!strip_reset_ids(&cached, &same_order).is_empty());
        assert!(!strip_reset_ids(&cached, &reordered).is_empty());
    }

    #[test]
    fn successful_tray_strip_apply_commits_the_new_state() {
        let previous = vec![strip_entry("claude", 50), strip_entry("codex", 60)];
        let next = vec![strip_entry("codex", 60), strip_entry("claude", 50)];
        let mut cached = previous;

        assert!(commit_strip_state_after_apply(&mut cached, &next, Ok(())).is_ok());
        assert!(strip_reset_ids(&cached, &next).is_empty());
    }

    #[test]
    fn strip_is_inactive_when_apply_failed() {
        assert!(!strip_is_active(false, &[strip_entry("claude", 50)]));
    }

    #[test]
    fn strip_is_inactive_when_entries_are_empty() {
        assert!(!strip_is_active(true, &[]));
        assert!(!strip_is_active(false, &[]));
    }

    #[test]
    fn strip_is_active_when_apply_succeeded_with_entries() {
        assert!(strip_is_active(true, &[strip_entry("claude", 50)]));
    }

    #[test]
    fn strip_clear_ids_include_family_and_account_cards() {
        let known = vec![strip_entry("claude@work", 50)];
        let attempted = vec![strip_entry("codex", 40)];
        let ids = strip_icon_ids_to_clear(&known, &attempted);
        assert!(ids.contains(&"claude".into()));
        assert!(ids.contains(&"claude@work".into()));
        assert!(ids.contains(&"codex".into()));
    }













    #[test]
    fn disabling_a_service_pauses_its_accounts_and_leaves_other_services_running() {
        let family = vec!["onenewapi".into()];
        assert!(card_is_disabled("onenewapi@abc", &family));
        assert!(card_is_disabled("onenewapi", &family));
        assert!(!card_is_disabled("claude@home", &family));
        let one_key = vec!["onenewapi@abc".into()];
        assert!(card_is_disabled("onenewapi@abc", &one_key));
        assert!(!card_is_disabled("onenewapi@def", &one_key));
        let claude = vec!["claude".into()];
        assert!(card_is_disabled("claude", &claude));
        assert!(card_is_disabled("claude@home", &claude));
    }

    #[test]
    fn cached_extra_account_cards_must_still_exist_in_the_account_store() {
        let current = crate::accounts::AccountEntry {
            label: "work".into(),
            api_key: "sk-current".into(),
            base_url: None,
        };
        let id = crate::accounts::card_id_for_account("deepseek", &current);
        let configured = [id.clone()].into_iter().collect();
        assert!(cached_extra_account_id_is_configured(&id, &configured));
        assert!(!cached_extra_account_id_is_configured("deepseek@deleted", &configured));
        assert!(cached_extra_account_id_is_configured("claude@home", &configured));
    }

    struct TempConfig {
        dir: std::path::PathBuf,
    }

    impl TempConfig {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "pane-config-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for TempConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn concurrent_config_patches_keep_both_updates() {
        let tmp = TempConfig::new();
        std::fs::write(tmp.dir.join("config.json"), "{}").unwrap();
        for round in 0..8 {
            std::fs::write(tmp.dir.join("config.json"), "{}").unwrap();
            let dir_a = tmp.dir.clone();
            let dir_b = tmp.dir.clone();
            let t1 = std::thread::spawn(move || set_config_in(&dir_a, json!({ "disabled": ["claude"] })));
            let t2 = std::thread::spawn(move || set_config_in(&dir_b, json!({ "locale": "zh" })));
            t1.join()
                .expect("disabled patch thread")
                .unwrap_or_else(|e| panic!("round {round} disabled patch: {e}"));
            t2.join()
                .expect("locale patch thread")
                .unwrap_or_else(|e| panic!("round {round} locale patch: {e}"));
            let cfg = load_config_from(&tmp.dir);
            assert_eq!(
                cfg["disabled"],
                json!(["claude"]),
                "round {round} lost disabled patch"
            );
            assert_eq!(cfg["locale"], json!("zh"), "round {round} lost locale patch");
        }
    }

    }
