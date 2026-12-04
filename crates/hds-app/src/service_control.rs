//! Управление ролями служб пакета (`hds service …`): тело ответа и подсказки.
//!
//! Перенесено из `hds-ui/src/lib.rs` (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6»,
//! продолжение): эти хелперы — use case-ы прикладного слоя, а не HTTP-детали. Их
//! используют и вкладка «Сервисы» UI (`/api/services`), и демон транскрибации
//! ([`crate::transcribe_service`]: `start|stop|restart|status` роли `transcribe`).
//! Тексты ответов сохранены дословно (контракт `/api/services`, план M7 §3.2).

use hds_core::service;
use serde_json::{json, Value};

/// Сколько ждать перехода службы в `stopped` после `stop` (M8 T0, M7-2).
pub const RESTART_STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Шаг опроса `status()` при ожидании останова (M8 T0, M7-2).
pub const RESTART_POLL_STEP: std::time::Duration = std::time::Duration::from_millis(400);

/// Состояние роли по контракту `/api/services` (`null`, если сериализация не удалась).
pub fn service_state_json(role: &str) -> Value {
    serde_json::to_value(service::status(role)).unwrap_or(Value::Null)
}

/// stdout+stderr управляющего действия одной строкой (для `msg`).
pub fn control_out(r: &service::ControlResult) -> String {
    let mut t = r.stdout.trim().to_string();
    let e = r.stderr.trim();
    if !e.is_empty() {
        if !t.is_empty() {
            t.push(' ');
        }
        t.push_str(e);
    }
    t
}

/// Подсказка для неуспешного действия: права администратора / служба не установлена.
pub fn control_hint(r: &service::ControlResult, action: &str) -> Option<String> {
    if r.permission_denied() {
        return Some(
            "нужны права администратора — запустите UI от администратора или из службы LocalSystem"
                .to_string(),
        );
    }
    let out = format!("{}{}", r.stdout, r.stderr).to_ascii_lowercase();
    if out.contains("1060") || out.contains("не существует") || out.contains("does not exist")
    {
        return Some(if action == "install" {
            "служба не создалась — проверьте права администратора и путь hds.exe".to_string()
        } else {
            "служба не установлена — сначала выполните install".to_string()
        });
    }
    None
}

/// Тело ответа по результату одного действия `control` (`{ok, msg, state, hint?}`).
pub fn control_reply(action: &str, role: &str, r: &service::ControlResult) -> Value {
    let ok = r.ok();
    let msg = if ok {
        match action {
            "install" => format!(
                "служба {} установлена (автостарт + авторестарт)",
                service::service_name(role)
            ),
            "uninstall" => format!("служба {} удалена", service::service_name(role)),
            "start" => format!("служба {} запущена", service::service_name(role)),
            "stop" => format!("служба {} остановлена", service::service_name(role)),
            "restart" => format!("служба {} перезапущена", service::service_name(role)),
            other => format!("{other}: готово"),
        }
    } else {
        let t = control_out(r);
        if t.is_empty() {
            format!("{action}: не удалось")
        } else {
            t
        }
    };
    let mut body = json!({ "ok": ok, "msg": msg, "state": service_state_json(role) });
    if !ok {
        if let Some(h) = control_hint(r, action) {
            body["hint"] = json!(h);
        }
    }
    body
}

/// Ждать, пока служба роли не перестанет быть `running` (bounded). `true`, если она
/// остановилась (`stopped`/`absent`), `false` — таймаут.
pub fn wait_stopped(role: &str, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if matches!(service::status(role).state.as_str(), "stopped" | "absent") {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(RESTART_POLL_STEP);
    }
}
