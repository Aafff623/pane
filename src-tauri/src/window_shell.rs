//! Window shell: panel bounds, the panel window, and popover placement.
//!
//! Two window forms share one bundle: the tray popover ("main") and the
//! settings panel ("panel", built on demand). Everything here is native
//! window state — geometry, visibility, zoom, focus bookkeeping — not
//! provider or account policy. `lib.rs` keeps the tray/menu wiring and calls
//! these entry points.
//!
//! MUST only be reached from async contexts where noted: on Windows,
//! `WebviewWindowBuilder::build()` deadlocks inside synchronous commands or
//! `run_on_main_thread` (wry's own docs), and the deadlock leaves a live
//! frame with a permanently blank webview.

use crate::platform::{hide_window_border, set_webview_memory_level};
use crate::{
    apply_capture_exclusion_now, config_with_defaults, load_config, now_ms, platform,
    popover_geometry, set_config_inner,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::{Emitter, Manager};

// ---------------------------------------------------------------------------
// Panel window bounds — the desktop form remembers its last size/position.
// Stored separately from config.json (pure local UI state, like a window
// manager's session file), in physical pixels because that is exactly what
// outer_position/inner_size report and restore.
// ---------------------------------------------------------------------------

const PANEL_DEFAULT_SIZE: (f64, f64) = (980.0, 700.0);
const PANEL_MIN_SIZE: (f64, f64) = (860.0, 620.0);

fn panel_bounds_path() -> PathBuf {
    crate::providers::config_dir().join("panel-window.json")
}

fn load_panel_bounds() -> Option<(i32, i32, u32, u32)> {
    let raw = std::fs::read_to_string(panel_bounds_path()).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    Some((
        i32::try_from(value.get("x")?.as_i64()?).ok()?,
        i32::try_from(value.get("y")?.as_i64()?).ok()?,
        u32::try_from(value.get("width")?.as_u64()?).ok()?,
        u32::try_from(value.get("height")?.as_u64()?).ok()?,
    ))
}

pub(crate) fn save_panel_bounds(window: &tauri::Window) {
    // A minimized window reports an off-screen position — persisting that
    // would restore the panel in the void on the next open.
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) else {
        return;
    };
    let bounds = json!({
        "x": pos.x,
        "y": pos.y,
        "width": size.width,
        "height": size.height,
    });
    let _ = std::fs::write(panel_bounds_path(), bounds.to_string());
}

/// Coalesces the resize/move stream into one write: a drag emits dozens of
/// events per second, and every one of them would otherwise hit the disk.
pub(crate) fn schedule_panel_bounds_save(window: tauri::Window) {
    use std::sync::mpsc;
    static TX: OnceLock<mpsc::Sender<tauri::Window>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<tauri::Window>();
        std::thread::spawn(move || {
            while let Ok(mut latest) = rx.recv() {
                while let Ok(window) = rx.recv_timeout(std::time::Duration::from_millis(350)) {
                    latest = window;
                }
                save_panel_bounds(&latest);
            }
        });
        tx
    });
    let _ = tx.send(window);
}

/// The saved rect is only usable while a meaningful piece of it still sits
/// on a connected monitor — unplugging the display that held the panel must
/// not strand the window off-screen. The result is clamped into that
/// monitor, so a resolution change cannot leave it hanging off an edge.
fn restorable_panel_bounds(
    app: &tauri::AppHandle,
) -> Option<(tauri::PhysicalPosition<i32>, tauri::PhysicalSize<u32>)> {
    let (x, y, width, height) = load_panel_bounds()?;
    if width < 320 || height < 240 {
        return None;
    }
    let mut best: Option<(i64, i32, i32, u32, u32)> = None;
    for monitor in app.available_monitors().ok()? {
        let mp = monitor.position();
        let ms = monitor.size();
        let overlap_w = (i64::from(x) + i64::from(width))
            .min(i64::from(mp.x) + i64::from(ms.width))
            - i64::from(x).max(i64::from(mp.x));
        let overlap_h = (i64::from(y) + i64::from(height))
            .min(i64::from(mp.y) + i64::from(ms.height))
            - i64::from(y).max(i64::from(mp.y));
        let area = overlap_w.max(0) * overlap_h.max(0);
        if area > best.map_or(0, |b| b.0) {
            best = Some((area, mp.x, mp.y, ms.width, ms.height));
        }
    }
    let (area, mx, my, mw, mh) = best?;
    if area < 120 * 80 {
        return None;
    }
    let width = width.min(mw);
    let height = height.min(mh);
    let max_x = (mx + mw as i32 - width as i32).max(mx);
    let max_y = (my + mh as i32 - height as i32).max(my);
    Some((
        tauri::PhysicalPosition::new(x.clamp(mx, max_x), y.clamp(my, max_y)),
        tauri::PhysicalSize::new(width, height),
    ))
}

/// Shared panel-window opener: focus the existing window instead of stacking
/// duplicates, build it otherwise. Used by the open_panel_window command and
/// the tray menu ("Open main panel" / "Settings…"). Must be awaited from an
/// async context — see the module note.
pub(crate) async fn ensure_panel_window(app: &tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("panel") {
        // A prior close/minimize can leave the native handle alive while the
        // window is not visible. Make the tray action idempotent and visibly
        // recover the existing panel instead of flashing and disappearing.
        let _ = w.unminimize();
        let _ = w.show();
        apply_capture_exclusion_now(app);
        w.set_focus().map_err(|e| e.to_string())?;
        return Ok(());
    }
    // Built hidden so restoring a saved rect happens before the first paint
    // instead of flashing a centered window and then jumping.
    let restored = restorable_panel_bounds(app);
    #[allow(unused_mut)]
    let mut builder =
        tauri::WebviewWindowBuilder::new(app, "panel", tauri::WebviewUrl::App("index.html".into()))
            .title(if cfg!(all(windows, debug_assertions)) {
                "Pane (Dev)"
            } else {
                "Pane"
            })
            .inner_size(PANEL_DEFAULT_SIZE.0, PANEL_DEFAULT_SIZE.1)
            .min_inner_size(PANEL_MIN_SIZE.0, PANEL_MIN_SIZE.1)
            .center()
            .resizable(true)
            // On Windows the shadow adds a native outline to undecorated windows.
            .decorations(false)
            .shadow(false);
    // `transparent` is gated behind tauri's macOS private API; the Windows and
    // Linux builds support it directly. macOS keeps the borderless window with
    // an opaque frame instead of failing the whole release build.
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.transparent(true);
    }
    let window = builder
        .maximizable(false)
        .always_on_top(false)
        .skip_taskbar(false)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    if let Some((pos, size)) = restored {
        let _ = window.set_size(size);
        let _ = window.set_position(pos);
    }
    let _ = window.show();
    apply_capture_exclusion_now(app);
    let _ = window.set_focus();
    match window.url() {
        Ok(url) => eprintln!("[pane] panel window opened, url={url}"),
        Err(_) => eprintln!("[pane] panel window opened (url unreadable)"),
    }
    Ok(())
}

/// One physical-coordinate path for restore, summon, reset and scale.
/// The work area excludes the taskbar; oversized levels stay reachable.
fn place_popover(
    window: &tauri::WebviewWindow,
    width: u32,
    height: u32,
    saved: Option<(i32, i32)>,
    locked: bool,
) -> Result<(), String> {
    let monitor = window
        .current_monitor()
        .map_err(|e| e.to_string())?
        .or_else(|| window.primary_monitor().ok().flatten())
        .ok_or("popover monitor is unavailable")?;
    let work = monitor.work_area();
    let rect = popover_geometry::placement(
        popover_geometry::Rect {
            x: work.position.x,
            y: work.position.y,
            w: work.size.width,
            h: work.size.height,
        },
        width,
        height,
        saved,
        locked,
    );
    platform::set_window_rect(window, rect.x, rect.y, rect.w, rect.h)
}

#[tauri::command]
pub(crate) fn center_popover(app: tauri::AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or("main window is unavailable")?;
    let size = window.outer_size().map_err(|e| e.to_string())?;
    place_popover(&window, size.width, size.height, None, true)
}

/// Panel-form PoC (dual-form product work): a second window over the same
/// frontend bundle — resizable, decorated, taskbar-visible, not always-on-top.
/// Must stay an ASYNC command — see the module note.
#[tauri::command]
pub(crate) async fn open_panel_window(app: tauri::AppHandle) -> Result<(), String> {
    ensure_panel_window(&app).await
}

/// Window-form switch to "floating" closes the panel window; from inside the
/// panel window this is a self-close. No-op when it is not open.
#[tauri::command]
pub(crate) async fn close_panel_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("panel") {
        w.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn minimize_panel_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("panel") {
        w.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn get_window_form() -> String {
    config_with_defaults(load_config())
        .get("windowForm")
        .and_then(Value::as_str)
        .unwrap_or("floating")
        .to_string()
}

/// Persist the preferred window form ("floating" | "panel"). Async like the
/// other window commands: config writes take the CONFIG_WRITE mutex, which
/// must never be held on the main thread across window work.
#[tauri::command]
pub(crate) async fn set_window_form(app: tauri::AppHandle, form: String) -> Result<(), String> {
    let form = match form.as_str() {
        "panel" => "panel",
        _ => "floating",
    };
    set_config_inner(json!({ "windowForm": form }))?;
    // Same cross-window note as set_config: windowForm is a frontend key.
    let _ = app.emit("config-updated", ());
    Ok(())
}

// ---------------------------------------------------------------------------
// Tray + popover window plumbing
// ---------------------------------------------------------------------------

// Clicking the tray icon while the popover is open first steals focus
// (which hides the window) and then delivers the click event. Without a
// guard, that click would instantly re-open the window the user just
// closed. We remember when the last auto-hide happened and ignore tray
// clicks that arrive right after it.
static LAST_AUTO_HIDE_MS: AtomicU64 = AtomicU64::new(0);
/// When the "main" window last GAINED focus (ms epoch).
static LAST_FOCUS_GAINED_MS: AtomicU64 = AtomicU64::new(0);

/// The focus handler calls this when the popover gains focus.
pub(crate) fn note_focus_gained() {
    LAST_FOCUS_GAINED_MS.store(now_ms(), Ordering::Relaxed);
}

/// True while the popover was focused less than `window_ms` ago — a
/// gain→yank roundtrip is not "the user clicked away".
pub(crate) fn focus_gained_within(window_ms: u64) -> bool {
    let gained_at = LAST_FOCUS_GAINED_MS.load(Ordering::Relaxed);
    now_ms().saturating_sub(gained_at) < window_ms
}

/// The outside-click handler calls this after dismissing, so the tray click
/// that stole focus does not immediately re-open the window.
pub(crate) fn note_auto_hide() {
    LAST_AUTO_HIDE_MS.store(now_ms(), Ordering::Relaxed);
}

/// Locked is the default centered placement. Only unlocked adjustment mode
/// restores a custom position; old automatic offsets must not win.
fn popover_locked() -> bool {
    load_config()
        .get("popoverLock")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn saved_popover_position() -> Option<tauri::PhysicalPosition<i32>> {
    if popover_locked() {
        return None;
    }
    let cfg = load_config();
    let pos = cfg.get("popoverPos")?;
    let x = i32::try_from(pos.get("x")?.as_i64()?).ok()?;
    let y = i32::try_from(pos.get("y")?.as_i64()?).ok()?;
    Some(tauri::PhysicalPosition::new(x, y))
}

fn restore_popover_placement(window: &tauri::WebviewWindow) -> Result<(), String> {
    let cfg = config_with_defaults(load_config());
    let factor = cfg
        .get("windowScale")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    apply_popover_scale(window, factor)
}

fn apply_popover_scale(window: &tauri::WebviewWindow, factor: f64) -> Result<(), String> {
    let monitor = window
        .current_monitor()
        .map_err(|e| e.to_string())?
        .or_else(|| window.primary_monitor().ok().flatten())
        .ok_or("popover monitor is unavailable")?;
    let work = monitor.work_area();
    let area = popover_geometry::Rect {
        x: work.position.x,
        y: work.position.y,
        w: work.size.width,
        h: work.size.height,
    };
    let (w, h) = popover_geometry::scaled_size(area, factor);
    let saved = saved_popover_position().map(|p| (p.x, p.y));
    place_popover(window, w, h, saved, popover_locked())?;
    Ok(())
}

#[tauri::command]
pub(crate) fn set_popover_scale(app: tauri::AppHandle, factor: f64) -> Result<(), String> {
    if !factor.is_finite() || !(0.8..=1.75).contains(&factor) {
        return Err("popover scale is out of range".into());
    }
    let window = app
        .get_webview_window("main")
        .ok_or("main window is unavailable")?;
    apply_popover_scale(&window, factor)
}

/// Re-apply the pin preference on every summon. The window builder starts
/// unpinned; the stored config is the only authority, so a prior
/// always-on-top state cannot leak across hide/show.
fn apply_popover_pin(window: &tauri::WebviewWindow) {
    let pinned = load_config()
        .get("popoverPin")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let _ = window.set_always_on_top(pinned);
}

/// Remember custom placement only in unlocked adjustment mode. Default
/// centered placement and minimized parking coordinates are never persisted.
fn remember_popover_position(window: &tauri::WebviewWindow) {
    if popover_locked() || window.is_minimized().unwrap_or(false) {
        return;
    }
    let Ok(pos) = window.outer_position() else {
        return;
    };
    let _ = set_config_inner(json!({ "popoverPos": { "x": pos.x, "y": pos.y } }));
}

/// Dismisses the popover, remembering only an unlocked custom position.
pub(crate) fn dismiss_popover(window: &tauri::WebviewWindow) {
    remember_popover_position(window);
    let _ = window.hide();
    let _ = window.emit("popover-hidden", ());
    set_webview_memory_level(window, true);
}

#[derive(Clone, Copy)]
enum PopoverReveal {
    Summon,
    Reload { focused: bool },
    Tour,
}

struct PopoverReadiness {
    ready: bool,
    pending: Option<PopoverReveal>,
}

static POPOVER_READINESS: Mutex<PopoverReadiness> = Mutex::new(PopoverReadiness {
    ready: false,
    pending: None,
});

pub(crate) fn popover_is_ready() -> bool {
    POPOVER_READINESS.lock().unwrap().ready
}

/// A full navigation replaces the document, including a Vite reload. A
/// popover already on screen resumes when its replacement is ready.
pub(crate) fn popover_document_loading(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let visible = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    let focused = visible && window.is_focused().unwrap_or(false);
    {
        let mut state = POPOVER_READINESS.lock().unwrap();
        state.ready = false;
        if visible {
            state.pending = Some(PopoverReveal::Reload { focused });
        }
    }
    if visible {
        let _ = window.hide();
    }
}

#[tauri::command]
pub(crate) fn popover_ui_ready(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Ok(());
    }
    crate::startup_log::record("popover_ui_ready", Some("main"));
    let popover = window.clone();
    window
        .run_on_main_thread(move || {
            let pending = {
                let mut state = POPOVER_READINESS.lock().unwrap();
                state.ready = true;
                state.pending.take()
            };
            if let Some(reveal) = pending {
                show_popover(&popover, reveal);
            }
        })
        .map_err(|err| err.to_string())
}

// ---------------------------------------------------------------------------
// Update restart handoff
// ---------------------------------------------------------------------------

static UPDATE_RELEASE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

/// True while the updater is tearing the webview down before the installer
/// relaunches Pane. Destroying the last window normally exits the Tauri event
/// loop; the run handler keeps it alive until the WebView2 children are gone.
pub(crate) fn update_release_in_progress() -> bool {
    UPDATE_RELEASE_IN_PROGRESS.load(Ordering::SeqCst)
}

/// Number of `msedgewebview2` processes whose command line belongs to this
/// app's WebView2 data directory / exe (`--user-data-dir=...<identifier>...`
/// or `--webview-exe-name=...`).
pub(crate) fn webview_processes_for_identifier(
    processes: &[crate::platform::ProcessInfo],
    identifier: &str,
) -> usize {
    let needle = identifier.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return 0;
    }
    processes
        .iter()
        .filter(|process| process.command_line.to_ascii_lowercase().contains(&needle))
        .count()
}

/// Poll until no matching WebView2 process remains, or `timeout` elapses.
/// Returns the number still alive (0 when released).
pub(crate) fn wait_for_webview_processes(
    identifier: &str,
    timeout: std::time::Duration,
    interval: std::time::Duration,
    mut processes: impl FnMut() -> Vec<crate::platform::ProcessInfo>,
) -> usize {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let remaining = webview_processes_for_identifier(&processes(), identifier);
        if remaining == 0 {
            return 0;
        }
        if std::time::Instant::now() >= deadline {
            return remaining;
        }
        std::thread::sleep(interval);
    }
}

/// Release this process's WebView2 environment before the Windows updater
/// launches the NSIS installer and exits. Destroying the windows closes the
/// WebView2 controllers; waiting for their `msedgewebview2` children to exit
/// keeps the relaunched app from racing the old process over `EBWebView`.
pub(crate) fn release_webview_for_update(app: &tauri::AppHandle) {
    UPDATE_RELEASE_IN_PROGRESS.store(true, Ordering::SeqCst);
    if let Some(tray) = app.tray_by_id("tray") {
        let _ = tray.set_visible(false);
    }
    let windows: Vec<(String, tauri::WebviewWindow)> = app.webview_windows().into_iter().collect();
    for (label, window) in windows {
        let _ = window.hide();
        if let Err(error) = window.destroy() {
            eprintln!("[pane] update: destroy window {label}: {error}");
            crate::startup_log::record(
                "update_window_destroy_failed",
                Some(&format!("{label}: {error}")),
            );
        }
    }
    // Give the controller teardown a beat to start before polling.
    std::thread::sleep(std::time::Duration::from_millis(150));
    let identifier = app.config().identifier.clone();
    let started = std::time::Instant::now();
    let remaining = wait_for_webview_processes(
        &identifier,
        std::time::Duration::from_secs(5),
        std::time::Duration::from_millis(250),
        || crate::platform::list_processes(&["msedgewebview2"]),
    );
    let waited_ms = started.elapsed().as_millis();
    if remaining == 0 {
        crate::startup_log::record(
            "update_webview_released",
            Some(&format!("waited {waited_ms}ms")),
        );
    } else {
        crate::startup_log::record(
            "update_webview_release_timeout",
            Some(&format!(
                "{remaining} WebView2 process(es) still alive after {waited_ms}ms"
            )),
        );
    }
}

pub(crate) fn toggle_popover(app: &tauri::AppHandle, _click: tauri::PhysicalPosition<f64>) {
    // Tray, shortcut and second-instance activation use the same placement.
    toggle_popover_centered(app);
}

/// Popover entry point with no anchor: show centered on the primary monitor.
/// Used by the global shortcut and by the second-instance signal (no click
/// position available). Centering avoids the popover drifting toward the
/// taskbar / off-screen edges.
pub(crate) fn toggle_popover_centered(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    // Same iconic-as-hidden rule as toggle_popover: a Win+D-minimized
    // popover still counts as "visible" to is_visible(), which deadlocked
    // the Alt+2 / second-launch toggle in the hide branch forever.
    let minimized = window.is_minimized().unwrap_or(false);
    if window.is_visible().unwrap_or(false) && !minimized {
        dismiss_popover(&window);
        return;
    }

    if now_ms().saturating_sub(LAST_AUTO_HIDE_MS.load(Ordering::Relaxed)) < 300 {
        return;
    }

    {
        let mut state = POPOVER_READINESS.lock().unwrap();
        if !state.ready {
            // A second toggle cancels a summon that has not appeared yet.
            if state.pending.take().is_none() {
                state.pending = Some(PopoverReveal::Summon);
            }
            return;
        }
    }
    show_popover(&window, PopoverReveal::Summon);
}

fn show_popover(window: &tauri::WebviewWindow, reveal: PopoverReveal) {
    set_webview_memory_level(window, false);
    apply_popover_pin(window);

    // Restore out of the minimized parking position BEFORE computing geometry.
    let _ = window.unminimize();
    if matches!(reveal, PopoverReveal::Summon) {
        if let Err(error) = restore_popover_placement(window) {
            eprintln!("[pane] popover placement: {error}");
        }
    }
    let _ = window.show();
    apply_capture_exclusion_now(window.app_handle());
    if !matches!(reveal, PopoverReveal::Reload { focused: false }) {
        let _ = window.set_focus();
    }
    hide_window_border(window);
    let event = match reveal {
        PopoverReveal::Tour => "tour-replay",
        _ => "popover-shown",
    };
    let _ = window.emit(event, ());
}

/// Shows the popover (never toggles it off) and asks it to replay the
/// first-run spotlight tour. The tour highlights popover elements, so a
/// replay requested from the settings panel window must land in the
/// popover's own document rather than the panel's.
#[tauri::command]
pub(crate) fn replay_tour(app: tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    {
        let mut state = POPOVER_READINESS.lock().unwrap();
        if !state.ready {
            state.pending = Some(PopoverReveal::Tour);
            return;
        }
    }
    show_popover(&window, PopoverReveal::Tour);
}

/// Hide the popover from the webview (Esc key): mirrors the tray toggle's
/// hide branch so the webview drops to low memory while parked in the tray.
#[tauri::command]
pub(crate) fn hide_popover(app: tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    POPOVER_READINESS.lock().unwrap().pending = None;
    if window.is_visible().unwrap_or(false) {
        dismiss_popover(&window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ProcessInfo;
    use std::time::Duration;

    fn proc_with(command_line: &str) -> ProcessInfo {
        ProcessInfo {
            pid: 1,
            command_line: command_line.to_string(),
            executable: None,
        }
    }

    #[test]
    fn webview_process_count_matches_the_app_identifier() {
        let processes = vec![
            proc_with(r#""msedgewebview2.exe" --user-data-dir="C:\Users\me\AppData\Local\com.aafff623.pane\EBWebView""#),
            proc_with(r#""msedgewebview2.exe" --user-data-dir="C:\Users\me\AppData\Local\com.aafff623.pane.dev\EBWebView""#),
            proc_with(r#""msedgewebview2.exe" --user-data-dir="C:\Users\me\AppData\Local\other.app\EBWebView""#),
        ];
        assert_eq!(
            webview_processes_for_identifier(&processes, "com.aafff623.pane"),
            2
        );
        assert_eq!(
            webview_processes_for_identifier(&processes, "com.aafff623.pane.dev"),
            1
        );
        assert_eq!(webview_processes_for_identifier(&processes, "other.app"), 1);
        assert_eq!(webview_processes_for_identifier(&processes, ""), 0);
    }

    #[test]
    fn wait_polls_until_processes_exit_or_times_out() {
        let mut remaining = vec![2usize, 1, 0].into_iter();
        let count = wait_for_webview_processes(
            "com.aafff623.pane",
            Duration::from_secs(5),
            Duration::from_millis(0),
            || {
                remaining
                    .next()
                    .map(|n| (0..n).map(|_| proc_with("com.aafff623.pane")).collect())
                    .unwrap_or_default()
            },
        );
        assert_eq!(count, 0);

        let stuck = wait_for_webview_processes(
            "com.aafff623.pane",
            Duration::from_millis(0),
            Duration::from_millis(0),
            || vec![proc_with("com.aafff623.pane")],
        );
        assert_eq!(stuck, 1, "timeout reports the remaining processes");
    }
}
