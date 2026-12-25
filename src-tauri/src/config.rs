//! App settings: the one reader/writer for `config.json`.
//!
//! The module is directory-parameterized on purpose: the composition root
//! binds the real `%APPDATA%PaneAafff623` directory, while tests and the
//! provider/HTTP readers pass their own. That keeps `providers` able to use
//! this reader without a module cycle (config never calls providers).

use crate::{popover_geometry, provider_catalog};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn config_path_in(dir: &Path) -> PathBuf {
    dir.join("config.json")
}

/// Catalog families already given a default-disabled decision in this config.
/// A family added to the catalog later (and default-disabled) is parked in
/// `disabled` on the first load after the upgrade; once recorded here, an
/// explicit enable is never undone by a later migration.
const DEFAULT_DISABLED_SEEN_KEY: &str = "defaultDisabledSeen";

/// Families that joined the catalog after config schema v1. Pre-v2 configs
/// have no `defaultDisabledSeen` marker, so this bootstrap list is the only
/// safe way to tell a newly added family from an older family the user had
/// explicitly enabled (and must not be re-disabled).
const DEFAULT_DISABLED_ADDED_SINCE_V1: &[&str] = &["openkodo", "api88", "zenmux"];

fn read_config_json(path: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

/// Whether the user has already configured this family: env key, multi-account
/// store, login account, legacy single-key file, or a keyvault entry (its
/// metadata names the service; the payload stays encrypted and unread).
fn family_has_credentials(dir: &Path, family: &str) -> bool {
    if provider_catalog::provider_env_vars(family)
        .iter()
        .any(|var| std::env::var(var).is_ok_and(|value| !value.trim().is_empty()))
    {
        return true;
    }
    if let Some(Value::Array(rows)) = read_config_json(&dir.join("accounts").join(format!("{family}.json"))) {
        if rows.iter().any(|row| {
            row.get("apiKey")
                .and_then(Value::as_str)
                .is_some_and(|key| !key.trim().is_empty())
                || row
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
        }) {
            return true;
        }
    }
    if let Some(Value::Array(rows)) = read_config_json(&dir.join("login-accounts").join(format!("{family}.json"))) {
        if rows.iter().any(|row| {
            ["access_token", "refresh_token", "accessToken", "refreshToken"]
                .iter()
                .any(|key| row.get(*key).and_then(Value::as_str).is_some_and(|v| !v.trim().is_empty()))
        }) {
            return true;
        }
    }
    if let Some(Value::Object(doc)) = read_config_json(&dir.join(format!("{family}.json"))) {
        if doc
            .get("apiKey")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.trim().is_empty())
        {
            return true;
        }
    }
    if let Some(Value::Object(doc)) = read_config_json(&dir.join("keyvault.json")) {
        if doc
            .get("entries")
            .and_then(Value::as_array)
            .is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry.get("service").and_then(Value::as_str) == Some(family)
                })
            })
        {
            return true;
        }
    }
    false
}

/// Merge later-added default-disabled catalog families into an existing
/// config's `disabled` list without touching families the user configured.
/// Runs on every config load; idempotent once `defaultDisabledSeen` is stored.
fn migrate_default_disabled_in(dir: &Path, cfg: &mut Value) {
    if !cfg.get("disabled").is_some_and(Value::is_array) {
        return;
    }
    let defaults = provider_catalog::default_disabled_families();
    let seen_before: Option<Vec<String>> = cfg
        .get(DEFAULT_DISABLED_SEEN_KEY)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect());
    let candidates: Vec<&str> = match &seen_before {
        None => DEFAULT_DISABLED_ADDED_SINCE_V1.to_vec(),
        Some(seen) => defaults
            .iter()
            .copied()
            .filter(|family| !seen.iter().any(|recorded| recorded == family))
            .collect(),
    };
    let mut disabled: Vec<String> = cfg["disabled"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let mut changed = false;
    for family in candidates {
        if disabled.iter().any(|id| id == family) || family_has_credentials(dir, family) {
            continue;
        }
        disabled.push(family.to_string());
        changed = true;
    }
    if changed {
        cfg["disabled"] = json!(disabled);
    }
    let marker_stale = seen_before.as_ref().is_none_or(|seen| {
        seen.len() != defaults.len() || defaults.iter().any(|family| !seen.iter().any(|s| s == family))
    });
    if marker_stale {
        cfg[DEFAULT_DISABLED_SEEN_KEY] = json!(defaults);
    }
}

/// A parse failure here once silently reset all settings to defaults, so
/// failures are now logged durably and the last good copy is used instead.
fn note_config_error(dir: &Path, context: &str) {
    let line = format!(
        "{} {}\r\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        context
    );
    let path = dir.join("config-error.log");
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(line.as_bytes());
    }
    eprintln!("[pane] {context}");
}

fn parse_config_file(path: &Path) -> Result<Value, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("read: {e}"))?;
    // Tolerate a UTF-8 BOM (Notepad and PowerShell 5.1 both write one).
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| format!("parse: {e}"))
}

/// Operational readers use the live file so a retired proxy or provider
/// setting cannot become active again from the editor's recovery copy.
pub(crate) fn load_primary_config_from(dir: &Path) -> Value {
    parse_config_file(&config_path_in(dir)).unwrap_or_else(|_| json!({}))
}

pub(crate) fn load_config_from(dir: &Path) -> Value {
    let path = config_path_in(dir);
    if !path.exists() {
        return json!({});
    }
    match parse_config_file(&path) {
        Ok(mut cfg) => {
            migrate_default_disabled_in(dir, &mut cfg);
            cfg
        }
        Err(e) => {
            note_config_error(
                dir,
                &format!("config.json unreadable ({e}) — trying backup"),
            );
            let backup = dir.join("config.json.bak");
            match parse_config_file(&backup) {
                Ok(mut cfg) => {
                    // Settings patches can write the recovered document back
                    // on startup. Keep the address for the editor, but never
                    // send traffic through a proxy enabled only in a backup.
                    if let Some(proxy) = cfg.get_mut("proxy").and_then(Value::as_object_mut) {
                        proxy.insert("enabled".into(), Value::Bool(false));
                    }
                    migrate_default_disabled_in(dir, &mut cfg);
                    cfg
                }
                Err(e2) => {
                    note_config_error(
                        dir,
                        &format!("config.json.bak also failed ({e2}) — defaults"),
                    );
                    json!({})
                }
            }
        }
    }
}

pub(crate) fn config_with_defaults(mut cfg: Value) -> Value {
    if !cfg.is_object() {
        cfg = json!({});
    }
    // Whether this install already has a layout decides the first-run
    // detection default: an install with a layout has been set up before
    // (upgrade path — the picker must never appear), a layout-less one is
    // brand new (the picker shows once). Computed BEFORE the layout key is
    // defaulted below, so it reflects what the user's file actually held.
    let already_set_up = cfg.get("layout").is_some_and(|l| !l.is_null());
    let had_disabled = cfg.get("disabled").is_some_and(Value::is_array);
    let obj = cfg.as_object_mut().unwrap();
    // Out-of-the-box experience: 5-min refresh, all three quota alerts on,
    // dark + compact. (Autostart defaults on in setup; tray icon defaults
    // to Auto via pinned = null.)
    obj.entry("refreshMinutes").or_insert(json!(5));
    // Fresh installs start lean: mainstream subscriptions visible, niche
    // vendors wait disabled in Customize until the user enables them.
    // Existing configs already carry their own list — entry() never
    // overwrites it.
    obj.entry("disabled")
        .or_insert(json!(provider_catalog::default_disabled_families()));
    if !had_disabled {
        obj.entry(DEFAULT_DISABLED_SEEN_KEY)
            .or_insert(json!(provider_catalog::default_disabled_families()));
    }
    obj.entry("pinned").or_insert(Value::Null);
    obj.entry("trayProviders").or_insert(json!([]));
    obj.entry("notifyAlmostOut").or_insert(json!(true));
    obj.entry("notifyCuttingClose").or_insert(json!(true));
    obj.entry("notifyWillRunOut").or_insert(json!(true));
    // 5-hour windows announce themselves when an hour or less remains.
    obj.entry("notifyResetSoon").or_insert(json!(true));
    obj.entry("spendTab").or_insert(json!("today"));
    obj.entry("overviewTab").or_insert(json!("5h"));
    obj.entry("overviewCategory").or_insert(json!("coding"));
    obj.entry("categoryOverrides").or_insert(json!({}));
    obj.entry("spendMetric").or_insert(json!("cost"));
    obj.entry("spendGrouping").or_insert(json!("tool"));
    // Cost view folds sub-threshold providers into "Others"; this lifts it.
    obj.entry("spendShowAll").or_insert(json!(false));
    obj.entry("displayCurrency").or_insert(json!("USD"));
    obj.entry("manualExchangeRates").or_insert(json!({}));
    obj.entry("cloudSync").or_insert(json!({
        "enabled": false,
        "backend": "webdav",
        "endpoint": "",
        "remotePath": "pane-backup.pane.enc",
        "username": "",
        "bucket": "",
        "region": "us-east-1"
    }));
    obj.entry("overviewStyle").or_insert(json!("bars"));
    // Bar convention: "used" keeps the original used-fills-up look.
    obj.entry("meterMode").or_insert(json!("used"));
    obj.entry("resetExact").or_insert(json!(false));
    obj.entry("timeFormat").or_insert(json!("auto"));
    obj.entry("layout").or_insert(Value::Null);
    obj.entry("appearance").or_insert(json!("dark"));
    obj.entry("colorPalette").or_insert(json!("default"));
    obj.entry("density").or_insert(json!("compact"));
    obj.entry("highContrast").or_insert(json!(false));
    obj.entry("accentColor").or_insert(json!(""));
    obj.entry("sidebarMode").or_insert(json!("auto"));
    // Empty = stock UI font stack; a family name replaces only the head of it.
    obj.entry("uiFont").or_insert(json!(""));
    obj.entry("uiFontCjk").or_insert(json!(""));
    obj.entry("uiFontPromptVersion").or_insert(json!(""));
    obj.entry("configNoticeVersion").or_insert(json!(""));
    obj.entry("glassEffects").or_insert(json!(true));
    obj.entry("shortcut").or_insert(json!("Alt+2"));
    obj.entry("categoryShortcut").or_insert(json!("Shift+1"));
    obj.entry("localShortcuts").or_insert(json!({}));
    // Multi-binding command overrides (#64-02): id -> array. An explicit
    // empty array means the user cleared the row and must NOT fall back to
    // the default; absence means "use defaults".
    obj.entry("shortcutBindings").or_insert(json!({}));
    // One-shot marker: an empty override map after migration is a real user
    // state and must not re-import localShortcuts on the next launch.
    obj.entry("shortcutBindingsMigrated")
        .or_insert(json!(false));
    obj.entry("proxy")
        .or_insert(json!({ "enabled": false, "url": "" }));
    obj.entry("showTotalSpend").or_insert(json!(true));
    // WSL spend collection is opt-in (#132). Missing/legacy/invalid values
    // are read as "off" in wsl.rs; seeding the explicit value keeps the
    // setting writable and visible in the panel.
    obj.entry("wslMode").or_insert(json!("off"));
    obj.entry("welcomeDismissed").or_insert(json!(false));
    // First-run spotlight tour: false until the user finishes or skips it
    // (or replays it from Settings). Frontend-owned; seeded here so the
    // key survives a config rewrite and the Settings row reads a real value.
    obj.entry("tourSeen").or_insert(json!(false));
    obj.entry("tourPending").or_insert(json!(false));
    // First-run three-step guide (ZCode borrow, #64-01). Two booleans keep
    // "finished" and "dismissed" distinct, so Settings can offer a replay
    // without asking a returning user again.
    obj.entry("onboardingSeen").or_insert(json!(false));
    obj.entry("onboardingDismissed").or_insert(json!(false));
    // Anonymous Statuspage attribution for failed/stale cards (#70).
    obj.entry("upstreamStatusProbe").or_insert(json!(true));
    // Empty = "never recorded": the frontend uses it to tell a fresh
    // install (no What's-new popup) from an update (popup with the notes).
    obj.entry("lastSeenVersion").or_insert(json!(""));
    obj.entry("reduceAnimations").or_insert(json!(false));
    obj.entry("jumpAnimation").or_insert(json!("smooth"));
    obj.entry("hideUsageWhileSharing").or_insert(json!(false));
    obj.entry("showTrend").or_insert(json!(true));
    obj.entry("locale").or_insert(json!("auto"));
    // Dual-form: "floating" (tray popover) stays the default; "panel" is the
    // large settings panel window. silentStart is stored-only for now —
    // the popover already launches hidden, so the flag carries no extra
    // behavior until the panel form learns auto-open-at-login semantics.
    obj.entry("windowForm").or_insert(json!("floating"));
    obj.entry("windowResizeEnabled").or_insert(json!(true));
    obj.entry("popoverSize").or_insert(Value::Null);
    popover_geometry::migrate_scale_settings(obj);
    obj.entry("windowScale").or_insert(json!(1.0));
    obj.entry("uiTextSize").or_insert(json!("small"));
    obj.entry("codeFont").or_insert(json!(""));
    obj.entry("codeFontWeight").or_insert(json!("400"));
    obj.entry("colorblindMode").or_insert(json!(false));
    obj.entry("silentStart").or_insert(json!(false));
    // Board cleanliness: bare "no credentials" cards fold into one collapsed
    // section instead of flooding the dashboard (issue: fresh/legacy configs
    // with an effectively empty disabled list show 50+ dead cards). Stays a
    // user toggle in Settings → General.
    obj.entry("hideUnconfigured").or_insert(json!(true));
    // First-run detection: marked once the user has walked the
    // "detected providers" picker (or dismissed it — dismissals count, the
    // defaults apply). The picker itself runs in the frontend; this key
    // only records that it is done, so it never shows twice. An install
    // that already had a layout predates the picker → starts marked done.
    obj.entry("setupPicked").or_insert(json!(already_set_up));
    // Version the detection picker last ran at. Empty on installs that
    // predate the upgrade pass; the frontend compares it with the running
    // version to decide whether the board needs a re-pick.
    obj.entry("setupPickedVersion").or_insert(json!(""));
    // Startup splash: on by default; lastStartupBootId is the boot session
    // it last played in (null = never). Seeded here so a frontend config
    // write can never drop the gate.
    obj.entry("startupAnimation").or_insert(json!(true));
    obj.entry("lastStartupBootId").or_insert(Value::Null);
    // Overview: multi-account families the user expanded (absent = folded
    // to the main account's ring/bar plus the N/M count).
    obj.entry("overviewExpanded").or_insert(json!([]));
    // Experimental features gate (skin market lives here): off means the
    // entry points don't even render.
    // Spend-card lightning tiers: null = built-in (100M/250M/500M per day);
    // an object {medium, high, max} overrides the daily thresholds.
    obj.entry("spendIconTiers").or_insert(Value::Null);
    // Category chips: off = single compact row; on = full two-row grid (3 per row, 6 max + … board).
    obj.entry("overviewCatFull").or_insert(json!(false));
    // Dashboard memory: where the card list was scrolled to when the
    // popover was last dismissed (0 = top).
    obj.entry("mainScrollTop").or_insert(json!(0));
    // Providers the user deleted from Customize: filtered out of the
    // drawer's list entirely (never offered as re-enable rows). Removal
    // also disables them, so they vanish from dashboards/tray; the drawer
    // footer offers restore.
    obj.entry("removedProviders").or_insert(json!([]));
    // Popover window chrome: pin (always-on-top) and the position lock.
    // Locked is the default — the popover is centered on every summon and
    // cannot be dragged. Unlocked, the user drags it anywhere and the
    // position survives dismissals.
    obj.entry("popoverPin").or_insert(json!(false));
    obj.entry("popoverLock").or_insert(json!(true));
    obj.entry("popoverPos").or_insert(Value::Null);
    // Which popover surface was open when it was dismissed: the next
    // summon lands back on it instead of the card list.
    obj.entry("lastView")
        .or_insert(json!({ "kind": "main", "id": null }));
    // Discovery prompts for whitelisted services detected locally but not yet
    // enabled. Rust-owned (commands in lib.rs); seeded so the key survives
    // config rewrites and the Settings/card flows can clear it.
    obj.entry("discoveryPrompts")
        .or_insert(json!({ "prompted": [], "dismissed": [], "closed": [], "active": [] }));
    // Smart grouping: non-secret AI endpoint settings. The API key lives in
    // the OS credential vault under `smartgrouping:key`, never in config.json.
    let smart_grouping = obj
        .entry("smartGrouping")
        .or_insert(json!({ "baseUrl": "", "model": "" }));
    if !smart_grouping.is_object() {
        *smart_grouping = json!({ "baseUrl": "", "model": "" });
    }
    if let Some(map) = smart_grouping.as_object_mut() {
        map.entry("baseUrl").or_insert(json!(""));
        map.entry("model").or_insert(json!(""));
    }
    cfg
}

pub(crate) const CONFIG_KEYS: &[&str] = &[
    // Migration marker for config.json (#104); the frontend writes it once
    // when the file predates the current schema.
    "configVersion",
    // Families whose default-disabled decision this config already applied
    // (see migrate_default_disabled_in).
    "defaultDisabledSeen",
    // Not seeded by config_with_defaults (the autostart plugin is the
    // source of truth at runtime) but persisted here so setup() can apply
    // the user's choice on launch.
    "autostart",
    "refreshMinutes",
    "disabled",
    "pinned",
    "trayProviders",
    "notifyAlmostOut",
    "notifyCuttingClose",
    "notifyWillRunOut",
    // Seeded true by config_with_defaults and read by alerts.rs; without it
    // here the settings toggle's save was dropped ("ignoring unknown key")
    // and the switch could never take effect.
    "notifyResetSoon",
    "spendMetric",
    "spendGrouping",
    "spendShowAll",
    "displayCurrency",
    "manualExchangeRates",
    "cloudSync",
    "overviewStyle",
    "spendTab",
    "overviewTab",
    "overviewCategory",
    "categoryOverrides",
    "meterMode",
    "resetExact",
    "timeFormat",
    "routingAccountNotes",
    "routingAccountLinks",
    "layout",
    "appearance",
    "colorPalette",
    "density",
    "highContrast",
    "accentColor",
    "sidebarMode",
    "uiFont",
    "uiFontCjk",
    "uiFontPromptVersion",
    "configNoticeVersion",
    "glassEffects",
    "shortcut",
    "categoryShortcut",
    "localShortcuts",
    "shortcutBindings",
    "shortcutBindingsMigrated",
    "proxy",
    "showTotalSpend",
    "wslMode",
    "welcomeDismissed",
    "tourSeen",
    "tourPending",
    "onboardingSeen",
    "onboardingDismissed",
    "upstreamStatusProbe",
    "lastSeenVersion",
    "reduceAnimations",
    "jumpAnimation",
    "hideUsageWhileSharing",
    "showTrend",
    "locale",
    "windowForm",
    "windowResizeEnabled",
    "popoverSize",
    "windowScale",
    "windowScaleVersion",
    "uiTextSize",
    "codeFont",
    "codeFontWeight",
    "colorblindMode",
    "silentStart",
    "hideUnconfigured",
    "setupPicked",
    "setupPickedVersion",
    "startupAnimation",
    "lastStartupBootId",
    "overviewExpanded",
    "spendIconTiers",
    "overviewCatFull",
    "mainScrollTop",
    "updateCheckHours",
    "removedProviders",
    // Frontend-owned: the popover's one-shot "open the panel here" request
    // (see applyPanelIntent in main.ts). Stored so the panel window can read
    // it on boot — the two windows share nothing else.
    "panelIntent",
    // Popover window chrome (pin / position lock / dragged position) and the
    // surface to restore on the next summon.
    "popoverPin",
    "popoverLock",
    "popoverPos",
    "lastView",
    // Rust-owned discovery prompt state (prompted/dismissed/closed/active).
    "discoveryPrompts",
    // Smart grouping endpoint/model (the API key is vault-only).
    "smartGrouping",
];

static CONFIG_WRITE: Mutex<()> = Mutex::new(());

fn apply_config_patch(cfg: &mut Value, patch: &Value) {
    if let (Some(target), Some(source)) = (cfg.as_object_mut(), patch.as_object()) {
        for (k, v) in source {
            if CONFIG_KEYS.contains(&k.as_str()) {
                if k == "locale" {
                    let ok = matches!(v.as_str(), Some("auto" | "en" | "zh" | "ru"));
                    target.insert(k.clone(), if ok { v.clone() } else { json!("auto") });
                } else if k == "windowForm" {
                    let ok = matches!(v.as_str(), Some("floating" | "panel"));
                    target.insert(k.clone(), if ok { v.clone() } else { json!("floating") });
                } else if k == "uiFont" {
                    // A font family name at most — trim and cap so a stray
                    // paste can't bloat config.json.
                    let name = v.as_str().map(str::trim).unwrap_or("");
                    let ok = name.chars().count() <= 100;
                    target.insert(k.clone(), json!(if ok { name } else { "" }));
                } else if k == "accentColor" {
                    let color = v.as_str().map(str::trim).unwrap_or("").to_lowercase();
                    let ok = color.is_empty()
                        || (color.len() == 7
                            && color.starts_with('#')
                            && color[1..].chars().all(|c| c.is_ascii_hexdigit()));
                    target.insert(
                        k.clone(),
                        Value::String(if ok { color } else { String::new() }),
                    );
                } else if k == "colorPalette" {
                    let palette = match v.as_str() {
                        Some("jade-vermilion" | "mountain-celadon" | "gold-cinnabar" | "camellia" | "crabapple") => v.clone(),
                        _ => json!("default"),
                    };
                    target.insert(k.clone(), palette);
                } else if k == "sidebarMode" {
                    let mode = match v.as_str() {
                        Some("expanded" | "compact") => v.clone(),
                        _ => json!("auto"),
                    };
                    target.insert(k.clone(), mode);
                } else if k == "highContrast" {
                    target.insert(k.clone(), json!(v.as_bool().unwrap_or(false)));
                } else if k == "wslMode" {
                    let mode = match v.as_str() {
                        Some("running") => json!("running"),
                        _ => json!("off"),
                    };
                    target.insert(k.clone(), mode);
                } else if k == "smartGrouping" {
                    let base = v.get("baseUrl").and_then(Value::as_str).map(str::trim).unwrap_or("");
                    let base_ok = base.chars().count() <= 500 && !base.chars().any(|c| c.is_control());
                    let model = v.get("model").and_then(Value::as_str).map(str::trim).unwrap_or("");
                    let model_ok = model.chars().count() <= 120 && !model.chars().any(|c| c.is_control());
                    target.insert(
                        k.clone(),
                        json!({
                            "baseUrl": if base_ok { base } else { "" },
                            "model": if model_ok { model } else { "" },
                        }),
                    );
                } else {
                    target.insert(k.clone(), v.clone());
                }
            } else {
                eprintln!("[pane] set_config: ignoring unknown key '{k}'");
            }
        }
    }
}

pub(crate) fn persist_config_in(dir: &Path, cfg: &Value) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create config dir: {e}"))?;
    let path = config_path_in(dir);
    // Keep the last good copy, then write atomically (temp file + rename) so
    // a crash or kill mid-write can never leave a truncated config behind.
    // A damaged primary must not replace the only good backup.
    if path.exists() && parse_config_file(&path).is_ok() {
        let _ = std::fs::copy(&path, dir.join("config.json.bak"));
    }
    let raw = serde_json::to_string_pretty(cfg).unwrap_or_default();
    crate::state_file::write_json_atomic(&path, raw).map_err(|e| format!("replace config: {e}"))
}

pub(crate) fn set_config_in(dir: &Path, patch: Value) -> Result<Value, String> {
    let _guard = CONFIG_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = config_with_defaults(load_config_from(dir));
    let wsl_before = crate::wsl::mode_from_config(&cfg);
    apply_config_patch(&mut cfg, &patch);
    // A switch must stop the next WSL I/O from a scan already in flight.
    if crate::wsl::mode_from_config(&cfg) != wsl_before {
        crate::wsl::bump_generation();
    }
    persist_config_in(dir, &cfg)?;
    Ok(cfg)
}

pub(crate) fn refresh_minutes_from(cfg: &Value) -> u64 {
    cfg.get("refreshMinutes")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .max(1)
}

pub(crate) fn removed_provider_families(cfg: &Value) -> Vec<String> {
    cfg.get("removedProviders")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn current_removed_provider_families() -> Vec<String> {
    removed_provider_families(&load_primary_config_from(&crate::providers::config_dir()))
}

/// True for a bare removed family id or any account card under it
/// (`family@<fingerprint>`), without touching lookalike families such as
/// `claude-desktop` when `claude` was removed.
pub(crate) fn id_matches_removed_family(id: &str, removed: &[String]) -> bool {
    removed
        .iter()
        .any(|family| id == family || id.strip_prefix(family).is_some_and(|rest| rest.starts_with('@')))
}

#[cfg(test)]
mod test_removed_families {
    use super::*;

    #[test]
    fn removed_family_predicate_matches_family_and_account_cards_only() {
        let cfg = json!({ "removedProviders": ["claude", "zcode"] });
        let removed = removed_provider_families(&cfg);
        assert!(id_matches_removed_family("claude", &removed));
        assert!(id_matches_removed_family("claude@abc123", &removed));
        assert!(id_matches_removed_family("zcode", &removed));
        assert!(!id_matches_removed_family("claude-desktop", &removed));
        assert!(!id_matches_removed_family("claude2@abc", &removed));
        assert!(!id_matches_removed_family("codex", &removed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_primary_does_not_reenable_an_old_proxy() {
        let dir = std::env::temp_dir().join(format!("pane-config-recovery-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let backup = json!({ "appearance": "light", "proxy": { "enabled": true, "url": "http://old-proxy.invalid" } });
        std::fs::write(dir.join("config.json.bak"), backup.to_string()).unwrap();
        std::fs::write(dir.join("config.json"), "{").unwrap();
        assert_eq!(load_primary_config_from(&dir), json!({}));
        let recovered = load_config_from(&dir);
        assert_eq!(recovered["appearance"], "light");
        assert_eq!(
            recovered["proxy"],
            json!({ "enabled": false, "url": "http://old-proxy.invalid" })
        );
        set_config_in(&dir, json!({ "lastStartupBootId": "boot" })).unwrap();
        assert_eq!(load_primary_config_from(&dir)["proxy"]["enabled"], false);

        std::fs::write(
            dir.join("config.json"),
            "\u{feff}{\"proxy\":{\"enabled\":false}}",
        )
        .unwrap();
        assert_eq!(load_primary_config_from(&dir)["proxy"]["enabled"], false);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_primary_does_not_overwrite_the_good_backup() {
        let dir = std::env::temp_dir().join(format!("pane-config-backup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json.bak"), json!({ "appearance": "light" }).to_string()).unwrap();
        std::fs::write(dir.join("config.json"), "{").unwrap();
        persist_config_in(&dir, &json!({ "appearance": "dark" })).unwrap();
        assert_eq!(parse_config_file(&dir.join("config.json.bak")).unwrap()["appearance"], "light");
        // Once the primary is valid again, the next save rotates it normally.
        persist_config_in(&dir, &json!({ "appearance": "solarized" })).unwrap();
        assert_eq!(parse_config_file(&dir.join("config.json.bak")).unwrap()["appearance"], "dark");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn appearance_preferences_are_validated() {
        assert_eq!(config_with_defaults(json!({}))["colorPalette"], "default");
        for palette in ["mountain-celadon", "gold-cinnabar", "camellia", "crabapple"] {
            let mut cfg = json!({});
            apply_config_patch(&mut cfg, &json!({ "colorPalette": palette }));
            assert_eq!(cfg["colorPalette"], palette);
        }
        let mut cfg = json!({});
        apply_config_patch(
            &mut cfg,
            &json!({
                "accentColor": "#2563EB",
                "colorPalette": "jade-vermilion",
                "highContrast": true,
                "sidebarMode": "compact"
            }),
        );
        assert_eq!(cfg["accentColor"], "#2563eb");
        assert_eq!(cfg["colorPalette"], "jade-vermilion");
        assert_eq!(cfg["highContrast"], true);
        assert_eq!(cfg["sidebarMode"], "compact");

        apply_config_patch(
            &mut cfg,
            &json!({
                "accentColor": "red",
                "colorPalette": "other",
                "highContrast": "yes",
                "sidebarMode": "wide"
            }),
        );
        assert_eq!(cfg["accentColor"], "");
        assert_eq!(cfg["colorPalette"], "default");
        assert_eq!(cfg["highContrast"], false);
        assert_eq!(cfg["sidebarMode"], "auto");
    }

    #[test]
    fn wsl_mode_is_whitelisted_and_invalid_values_fall_back_off() {
        assert_eq!(config_with_defaults(json!({}))["wslMode"], "off");
        let mut cfg = json!({});
        apply_config_patch(&mut cfg, &json!({ "wslMode": "running" }));
        assert_eq!(cfg["wslMode"], "running");
        apply_config_patch(&mut cfg, &json!({ "wslMode": "both" }));
        assert_eq!(cfg["wslMode"], "off");
        apply_config_patch(&mut cfg, &json!({ "wslMode": true }));
        assert_eq!(cfg["wslMode"], "off");
    }

    #[test]
    fn smart_grouping_config_keeps_only_endpoint_and_model() {
        let seeded = config_with_defaults(json!({}));
        assert_eq!(seeded["smartGrouping"], json!({ "baseUrl": "", "model": "" }));
        assert!(CONFIG_KEYS.contains(&"smartGrouping"));
        let mut cfg = json!({
            "smartGrouping": { "baseUrl": "https://old.example/v1", "model": "old" }
        });
        apply_config_patch(
            &mut cfg,
            &json!({
                "smartGrouping": {
                    "baseUrl": " https://api.example.com/v1 ",
                    "model": " gpt-4o-mini ",
                    "apiKey": "sk-must-not-persist",
                    "key": "sk-must-not-persist"
                }
            }),
        );
        assert_eq!(
            cfg["smartGrouping"],
            json!({ "baseUrl": "https://api.example.com/v1", "model": "gpt-4o-mini" })
        );
        let raw = cfg.to_string();
        assert!(!raw.contains("sk-must-not-persist"));
        // Control characters and overlong values sanitize to empty fields.
        apply_config_patch(
            &mut cfg,
            &json!({
                "smartGrouping": {
                    "baseUrl": format!("https://example.com/{}", "a".repeat(500)),
                    "model": "bad\nmodel"
                }
            }),
        );
        assert_eq!(cfg["smartGrouping"], json!({ "baseUrl": "", "model": "" }));
    }

    fn temp_config_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pane-config-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn legacy_config_parks_newly_added_default_disabled_families() {
        let dir = temp_config_dir("migrate-legacy");
        let old = json!({
            "configVersion": 1,
            "disabled": ["deepseek"],
            "layout": { "providerOrder": [], "providers": {} }
        });
        std::fs::write(dir.join("config.json"), old.to_string()).unwrap();
        let cfg = config_with_defaults(load_config_from(&dir));
        let disabled = cfg["disabled"].as_array().unwrap();
        for family in ["openkodo", "api88", "zenmux"] {
            assert!(
                disabled.iter().any(|id| id == family),
                "{family} must be parked disabled after upgrade"
            );
        }
        // Older explicitly enabled families stay untouched.
        for family in ["copilot", "brave", "apigoto"] {
            assert!(!disabled.iter().any(|id| id == family), "{family}");
        }
        assert!(cfg["defaultDisabledSeen"].is_array());

        // Explicitly enabling a migrated family survives the next load.
        let mut next = cfg.clone();
        next["disabled"] = json!(disabled
            .iter()
            .filter(|id| id.as_str() != Some("openkodo"))
            .cloned()
            .collect::<Vec<_>>());
        persist_config_in(&dir, &next).unwrap();
        let reloaded = config_with_defaults(load_config_from(&dir));
        assert!(!reloaded["disabled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id == "openkodo"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn configured_new_families_are_not_disabled_by_migration() {
        let dir = temp_config_dir("migrate-configured");
        std::fs::write(
            dir.join("config.json"),
            json!({ "configVersion": 1, "disabled": ["deepseek"] }).to_string(),
        )
        .unwrap();
        std::fs::write(dir.join("openkodo.json"), json!({ "apiKey": "sk-test" }).to_string()).unwrap();
        std::fs::create_dir_all(dir.join("accounts")).unwrap();
        std::fs::write(
            dir.join("accounts").join("api88.json"),
            json!([{ "label": "work", "apiKey": "sk-test" }]).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("keyvault.json"),
            json!({ "version": 3, "entries": [{ "id": "zenmux-1", "service": "zenmux" }] }).to_string(),
        )
        .unwrap();
        let cfg = config_with_defaults(load_config_from(&dir));
        let disabled = cfg["disabled"].as_array().unwrap();
        for family in ["openkodo", "api88", "zenmux"] {
            assert!(
                !disabled.iter().any(|id| id == family),
                "{family} has credentials and must stay enabled"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn later_catalog_addition_is_parked_once_marker_exists() {
        let dir = temp_config_dir("migrate-later");
        let defaults = provider_catalog::default_disabled_families();
        let seen_without_zenmux: Vec<&str> =
            defaults.iter().copied().filter(|family| *family != "zenmux").collect();
        std::fs::write(
            dir.join("config.json"),
            json!({
                "configVersion": 2,
                "disabled": defaults,
                "defaultDisabledSeen": seen_without_zenmux
            })
            .to_string(),
        )
        .unwrap();
        let cfg = config_with_defaults(load_config_from(&dir));
        let disabled = cfg["disabled"].as_array().unwrap();
        assert!(disabled.iter().any(|id| id == "zenmux"));
        let seen: Vec<&str> = cfg["defaultDisabledSeen"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(seen.contains(&"zenmux"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fresh_config_records_the_default_disabled_marker() {
        let cfg = config_with_defaults(json!({}));
        let defaults = provider_catalog::default_disabled_families();
        assert_eq!(cfg["disabled"], json!(defaults));
        let seen: Vec<&str> = cfg["defaultDisabledSeen"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(seen, defaults);
    }
}
