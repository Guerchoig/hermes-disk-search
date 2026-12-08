//! Вкладка «Агент» (A5.1): проекты, состояние зеркала и файлы реестра.
//!
//! Границы под-этапа: только чтение и создание проекта; чат, лента событий,
//! решения, метки и настройки — A5.2…A5.6. В **серверном профиле** вкладка
//! недоступна (D20): маршруты отвечают 403, кнопка вкладки не рисуется.
//!
//! Значения документов здесь не появляются: `projects.json` содержит пути
//! пользователя (зона пользователя), реестр — относительные пути и статусы,
//! журнал демона — пути/счётчики/причины. Значения из базы меток в A5.1 не
//! читаются вообще (I8).

use serde_json::{json, Value};

/// Ответ use case-а вкладки «Агент»: `(статус, content-type, тело)`.
///
/// Тот же тип, что прежний `hds_ui::Reply`: интерфейс переэкспортирует его как
/// `Reply` и сам пишет HTTP/SSE, а тексты и коды остаются здесь (шаг 17 плана).
pub type Reply = (u16, &'static str, String);

/// Имя типа в терминах плана §5.2 — тот же tuple, без отдельной структуры.
pub type ServiceReply = Reply;

/// Сколько последних строк журнала отдаёт панель состояния.
pub const JOURNAL_TAIL: usize = 20;
/// Провайдер и модель по умолчанию — те же, что у `hds agent project add` (В-12).
pub const DEFAULT_PROVIDER: &str = hds_agent::projects::DEFAULT_PROVIDER;
pub const DEFAULT_MODEL: &str = hds_agent::projects::DEFAULT_MODEL;

fn ok(v: Value) -> Reply {
    (200, "application/json", v.to_string())
}

fn err(status: u16, message: impl Into<String>) -> Reply {
    let message: String = message.into();
    (
        status,
        "application/json",
        json!({ "error": message }).to_string(),
    )
}

// --- Подмодули (V2-32, V2-33) ----------------------------------------------
//
// Файл разрезан на каталог по областям вкладки. Публичные пути прежнего
// `hds_app::agent_service::*` сохранены реэкспортом ниже: `hds-ui/src/agent.rs`
// забирает их глобом, `hds-ui/src/lib.rs` — `ServiceReply`.
mod labels;
mod projects;
mod results;
mod settings;

pub use labels::{labels_json, labels_merge_json, labels_unmerge_json};
pub use projects::{
    available, gate, is_project_id, next_id, project_add_json, project_rm_json, projects_json,
};
pub use results::{
    abort_json, answer_json, attach_json, backups_json, compare_json, decision_json, events_json,
    files_json, keep_json, label_json, message_json, pending_json, preview_json, rebuild_json,
    relink_json, restore_json, reveal_json, state_json, stop_json,
};
pub use settings::{
    history_clear_json, settings_json, settings_save_json, SETTINGS_MAX_LIVE, SETTINGS_MIN_ASK_SEC,
    SETTINGS_MIN_STALE_SEC, SETTINGS_MIN_TIMEOUT_SEC,
};

// --- Общие хелперы подмодулей ----------------------------------------------
//
// `field_*` — разбор полей тела запроса: их зовут projects (`remove_request`),
// labels (`merge_request`) и settings (`settings_request`), поэтому они живут в
// `mod.rs` (V2-33).
/// Строковое поле тела; `None` — поля нет. Не строка — 400.
fn field_str(value: &Value, key: &str) -> Result<Option<String>, Reply> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim().to_string())),
        Some(_) => Err(err(400, format!("поле {key} должно быть строкой"))),
    }
}

/// Логическое поле тела; не `true`/`false` — 400.
fn field_bool(value: &Value, key: &str) -> Result<Option<bool>, Reply> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(err(400, format!("поле {key} должно быть true/false"))),
    }
}

/// Числовое поле с границами; границы попадают в текст ошибки.
fn field_u64(value: &Value, key: &str, min: u64, max: u64) -> Result<Option<u64>, Reply> {
    let Some(raw) = value.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let number = raw
        .as_u64()
        .ok_or_else(|| err(400, format!("поле {key} должно быть целым числом")))?;
    if number < min || number > max {
        return Err(err(
            400,
            format!("поле {key}: допустимо от {min} до {max} ({number})"),
        ));
    }
    Ok(Some(number))
}
