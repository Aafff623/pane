//! UI locale for tray + Windows toasts. The popover translates in TypeScript;
//! these strings have to live here because they are painted by Rust.

use serde_json::Value;

pub fn resolved_locale(cfg: &Value) -> &'static str {
    match cfg.get("locale").and_then(Value::as_str) {
        Some("zh") => "zh",
        Some("ru") => "ru",
        Some("en") => "en",
        _ => system_ui_locale(),
    }
}

pub fn quit_label(cfg: &Value) -> &'static str {
    match resolved_locale(cfg) {
        "zh" => "退出 Pane",
        "ru" => "Выйти из Pane",
        _ => "Quit Pane",
    }
}

// Tray menu (M2 dual-form work). Same pattern as quit_label: Rust paints
// these, so the strings live here.
pub fn open_panel_label(cfg: &Value) -> &'static str {
    match resolved_locale(cfg) {
        "zh" => "打开主面板",
        "ru" => "Открыть главную панель",
        _ => "Open main panel",
    }
}

pub fn show_popover_label(cfg: &Value) -> &'static str {
    match resolved_locale(cfg) {
        "zh" => "显示悬浮窗",
        "ru" => "Показать всплывающее окно",
        _ => "Show floating window",
    }
}

pub fn refresh_all_label(cfg: &Value) -> &'static str {
    match resolved_locale(cfg) {
        "zh" => "刷新全部额度",
        "ru" => "Обновить все квоты",
        _ => "Refresh all quotas",
    }
}

pub fn refresh_failed_notification(cfg: &Value, providers: &str) -> (&'static str, String) {
    match resolved_locale(cfg) {
        "zh" => ("Pane · 额度查询连续失败", format!("{providers} 连续 3 次查询失败。打开 Pane 查看原因和处理方式。")),
        "ru" => ("Pane · Не удалось обновить квоты", format!("{providers}: три неудачные проверки подряд. Откройте Pane, чтобы узнать причину.")),
        _ => ("Pane · Quota refresh failed", format!("{providers} failed three checks in a row. Open Pane to see the error and next steps.")),
    }
}

/// Aggregate toast for newly discovered services Pane can already read.
/// Names are provider display names joined by the caller; no credential
/// values ever appear here.
pub fn discovery_prompt_notification(cfg: &Value, services: &str) -> (&'static str, String) {
    match resolved_locale(cfg) {
        "zh" => (
            "Pane · 发现可用服务",
            format!("{services} 已在本机检测到凭据并可读取额度。打开 Pane 一键开启。"),
        ),
        "ru" => (
            "Pane · Найдены доступные сервисы",
            format!("{services}: найдены локальные учётные данные и квоты. Откройте Pane, чтобы включить их одним нажатием."),
        ),
        _ => (
            "Pane · Services ready to add",
            format!("{services} have local credentials Pane can read. Open Pane to enable them in one click."),
        ),
    }
}

pub fn tray_left_label(cfg: &Value, n: i64) -> String {
    match resolved_locale(cfg) {
        "zh" => format!("剩余 {n}%"),
        "ru" => format!("осталось {n}%"),
        _ => format!("{n}% left"),
    }
}

pub fn tray_more_label(cfg: &Value, n: usize) -> String {
    match resolved_locale(cfg) {
        "zh" => format!("还有 {n} 个供应商…"),
        "ru" => format!("ещё {n} поставщиков…"),
        _ => format!("{n} more providers…"),
    }
}

pub fn settings_label(cfg: &Value) -> &'static str {
    match resolved_locale(cfg) {
        "zh" => "设置…",
        "ru" => "Настройки…",
        _ => "Settings…",
    }
}

pub fn autostart_label(cfg: &Value) -> &'static str {
    match resolved_locale(cfg) {
        "zh" => "开机自启",
        "ru" => "Запускать с Windows",
        _ => "Start with Windows",
    }
}

pub fn metric_label(cfg: &Value, label: &str) -> String {
    match resolved_locale(cfg) {
        "zh" => zh_metric(label),
        "ru" => ru_metric(label),
        _ => label.to_string(),
    }
}

fn zh_metric(label: &str) -> String {
    match label {
        "Session" => "会话".into(),
        "Weekly" => "每周".into(),
        "Monthly" => "每月".into(),
        "Daily" => "每天".into(),
        "Usage" => "用量".into(),
        "Credits" => "额度".into(),
        "Credits used" => "已用额度".into(),
        "API" => "API".into(),
        "Balance" => "余额".into(),
        "Vouchers" => "代金券".into(),
        "Cash" => "现金".into(),
        "Limit" => "上限".into(),
        "Used" => "已用".into(),
        "On-demand" => "按量".into(),
        "Cursor Models" => "Cursor 模型".into(),
        "Other Models" => "其他模型".into(),
        "Total usage" => "总用量".into(),
        "Bonus" => "赠送".into(),
        "Extra usage" => "额外用量".into(),
        "Extra credits" => "额外额度".into(),
        "Reset credit" => "重置额度".into(),
        "Reset credits" => "重置额度".into(),
        "Extra balance" => "额外余额".into(),
        "Kilo Pass" => "Kilo Pass".into(),
        "Requests today" => "今日请求".into(),
        "Requests this month" => "本月请求".into(),
        "Requests this cycle" => "本周期请求".into(),
        "Last used" => "上次使用".into(),
        "Recent models" => "最近使用的模型".into(),
        "Via" => "经由".into(),
        "Sessions" => "会话数".into(),
        other if other.starts_with("Reset credit ") => {
            format!("重置额度 {}", other.trim_start_matches("Reset credit "))
        }
        other if other.ends_with(" weekly") => {
            format!("{} 每周", other.trim_end_matches(" weekly"))
        }
        other => other.to_string(),
    }
}

fn ru_metric(label: &str) -> String {
    match label {
        "Session" => "Сессия".into(),
        "Weekly" => "За неделю".into(),
        "Monthly" => "За месяц".into(),
        "Daily" => "За день".into(),
        "Usage" => "Использование".into(),
        "Credits" => "Кредиты".into(),
        "Credits used" => "Использовано кредитов".into(),
        "API" => "API".into(),
        "Balance" => "Баланс".into(),
        "Vouchers" => "Ваучеры".into(),
        "Cash" => "Наличные".into(),
        "Limit" => "Лимит".into(),
        "Used" => "Использовано".into(),
        "On-demand" => "По факту".into(),
        "Cursor Models" => "Модели Cursor".into(),
        "Other Models" => "Другие модели".into(),
        "Total usage" => "Всего".into(),
        "Bonus" => "Бонус".into(),
        "Extra usage" => "Дополнительно".into(),
        "Extra credits" => "Доп. кредиты".into(),
        "Reset credit" => "Сброс лимита".into(),
        "Reset credits" => "Сброс лимита".into(),
        "Extra balance" => "Доп. баланс".into(),
        "Kilo Pass" => "Kilo Pass".into(),
        "Requests today" => "Запросы сегодня".into(),
        "Requests this month" => "Запросы в этом месяце".into(),
        "Requests this cycle" => "Запросы за цикл".into(),
        "Last used" => "Последнее использование".into(),
        "Recent models" => "Недавние модели".into(),
        "Via" => "Через".into(),
        "Sessions" => "Сессии".into(),
        other if other.starts_with("Reset credit ") => {
            format!("Сброс лимита {}", other.trim_start_matches("Reset credit "))
        }
        other if other.ends_with(" weekly") => {
            format!("{} за неделю", other.trim_end_matches(" weekly"))
        }
        other => other.to_string(),
    }
}

pub fn pct_left(cfg: &Value, name: &str, label: &str, left: f64) -> String {
    let shown = metric_label(cfg, label);
    match resolved_locale(cfg) {
        "zh" => format!("{name} {shown}: 剩余 {left:.0}%"),
        "ru" => format!("{name} {shown}: осталось {left:.0}%"),
        _ => format!("{name} {shown}: {left:.0}% left"),
    }
}

/// The OS *display* language, not the regional-format locale. Same source
/// the popover asks for via the `system_ui_locale` command.
pub fn system_ui_locale() -> &'static str {
    crate::platform::system_ui_language()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explicit_locale_wins() {
        assert_eq!(resolved_locale(&json!({"locale": "zh"})), "zh");
        assert_eq!(resolved_locale(&json!({"locale": "en"})), "en");
        assert_eq!(resolved_locale(&json!({"locale": "ru"})), "ru");
    }

    #[test]
    fn zh_metric_labels() {
        let zh = json!({"locale": "zh"});
        assert_eq!(metric_label(&zh, "Session"), "会话");
        assert_eq!(metric_label(&zh, "Sonnet weekly"), "Sonnet 每周");
        assert_eq!(metric_label(&zh, "Reset credit 2"), "重置额度 2");
        assert_eq!(metric_label(&json!({"locale": "en"}), "Session"), "Session");
    }

    #[test]
    fn ru_metric_labels() {
        let ru = json!({"locale": "ru"});
        assert_eq!(metric_label(&ru, "Session"), "Сессия");
        assert_eq!(metric_label(&ru, "Sonnet weekly"), "Sonnet за неделю");
        assert_eq!(metric_label(&ru, "Reset credit"), "Сброс лимита");
        assert_eq!(metric_label(&ru, "Reset credit 2"), "Сброс лимита 2");
        assert_eq!(metric_label(&ru, "Recent models"), "Недавние модели");
        assert_eq!(quit_label(&ru), "Выйти из Pane");
    }
}
