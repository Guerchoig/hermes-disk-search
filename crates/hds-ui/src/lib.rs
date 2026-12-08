//! `hds-ui` — минимальный веб-интерфейс на Rust (`MIGRATION_PLAN_RUST.md` §4.1 W1):
//! **администрирование**: статус (индекс + роли `llm-host`), управление индексацией,
//! перезапуск резидента и смена модели чата (общий рантайм), запуск/остановка MCP,
//! правка конфига, транскрибация. Запросы (поиск/RAG) в UI не дублируются — для них
//! есть агенты (`Cline`), MCP-инструменты и CLI (`hds search` / `hds ask`).
//!
//! Это **перепроектированный** UI под Rust-стек (не 1:1-порт `hds/ui_server.py`:
//! тот обслуживал Python-операционку — `llama_server`, скачивание/смену моделей,
//! правку конфига; после перехода на `llm-host` это неактуально). Роли читаются по
//! HTTP из фасада `llm-host` (`/internal/status`).

#![forbid(unsafe_code)]

// Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3): модули вкладки «Агент» — только
// desktop-сборка. `server` сильнее `desktop`: в серверной поставке этого кода
// нет вовсе, вместе с маршрутами (`routes::agent`).
#[cfg(all(feature = "desktop", not(feature = "server")))]
pub mod agent;
#[cfg(all(feature = "desktop", not(feature = "server")))]
pub mod agent_session;
// B-5 (`ARCHITECTURE_REFACTOR_BACKLOG.md` §B-5): карточка «Анонимизация» живёт под
// фичей `anonymize` (аддитивная, по умолчанию включена). В сборке без неё `hds-ui`
// не зависит от крейта `hds-anonymize`, а `/api/anonymize/*` отвечает 404 — как
// отсутствующий раздел, а не как ошибка.
mod access;
#[cfg(feature = "anonymize")]
pub mod anonymize;
mod chat_model;
pub mod config_edit;
mod daemons;
mod llm_host;
pub mod middleware;
pub mod page;
mod router;
pub mod routes;
mod server;
mod services;
pub mod transcribe;
pub mod tree;
pub mod user;

use crate::llm_host::{llm_job_finish, llm_job_start};
use hds_app::{IndexService, StartOutcome};
use hds_core::config::{self, db_abs_path, dig, load, project_root, Config, TypedConfig};
use hds_core::db;
use serde_json::{json, Value};

// V2-16: публичные пути `hds_ui::llm_host_restart` / `hds_ui::llm_job_json` сохраняются.
pub use llm_host::{llm_host_restart, llm_job_json};
// V2-17: публичные пути `hds_ui::chat_model_json` / `chat_model_set_json` сохраняются.
pub use chat_model::{chat_model_json, chat_model_set_json};
// V2-18: публичные пути `hds_ui::watch_*`, `mcp_http_*`, `cline_sync_json` сохраняются.
pub use daemons::{cline_sync_json, mcp_http_action, mcp_http_status, watch_json, watch_status};
// V2-19: публичные пути `hds_ui::services_*` сохраняются.
pub use services::{
    services_action_json, services_action_profile, services_json, services_json_profile,
};
// V2-20: публичные пути `hds_ui::access_token_new` сохраняются.
pub use access::access_token_new;
// V2-23: публичные пути `hds_ui::route*` сохраняются.
pub use router::{route, route_full, route_with_access};
// V2-22: публичные пути `hds_ui::run_http` / `run_http_listener` сохраняются.
pub use server::{run_http, run_http_listener};
// V2-20/V2-21: пока `route_full` в `lib.rs` — берём перенесённое как `crate::access::*`.
use crate::access::{
    access_projects_json, access_token_revoke, access_user_add, access_user_del, access_user_grant,
    access_user_passwd, access_users_json, ui_login,
};

/// Ответ маршрута: `(статус, content-type, тело)`.
///
/// Тот же тип, что `hds_app::agent_service::Reply` (шаг 17 плана): вкладка «Агент»
/// строит ответ в прикладном слое, а UI пишет его в сокет.
pub use hds_app::agent_service::ServiceReply as Reply;

fn json_ok(v: Value) -> Reply {
    (200, "application/json", v.to_string())
}

/// Простое декодирование `%XX` и `+` (для query-параметров).
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Список строк из JSON-тела по ключу (`{"roots": [...]}`).
fn body_list(body: &str, key: &str) -> Vec<String> {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get(key).and_then(|a| a.as_array()).cloned())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Значение query-параметра (`?a=b&c=d`).
pub fn qp(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(pct_decode(v));
            }
        } else if pair == key {
            return Some(String::new());
        }
    }
    None
}

/// Типизированный конфиг для «мягких» чтений интерфейса (шаг 6 плана).
///
/// `None` — конфиг не разобрался (битый YAML/тип): вызывающий обязан взять
/// прежний `dig`, чтобы поведение не изменилось (`ARCHITECTURE_REFACTOR_PLAN.md`
/// §3 «Шаг 6», §6.4 плана шагов 16–17).
pub(crate) fn typed(cfg: &Config) -> Option<TypedConfig> {
    TypedConfig::from_value(cfg).ok()
}

/// Bind-адрес UI из конфига (M2 T3): секция `ui` — `ui.host`/`ui.port`;
/// CLI-флаги `--host/--port` переопределяют (решает вызывающий).
/// Дефолт — прежнее поведение: `127.0.0.1:8765`.
pub fn bind_from_config(cfg: &Config) -> (String, u16) {
    if let Some(t) = typed(cfg) {
        let ui = t.ui();
        return (ui.host.clone(), ui.port);
    }
    let host = dig(cfg, "ui.host")
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1")
        .to_string();
    let port = dig(cfg, "ui.port").and_then(|v| v.as_u64()).unwrap_or(8765) as u16;
    (host, port)
}

fn connect(cfg: &Config) -> Result<rusqlite::Connection, String> {
    // Шаг 6 плана: `embedding.dim` — из типизированного конфига, `dig` остаётся
    // фолбэком при ошибке разбора.
    let dim = match typed(cfg) {
        Some(t) => t.embedding().dim,
        None => dig(cfg, "embedding.dim")
            .and_then(|v| v.as_i64())
            .unwrap_or(1024),
    };
    let opts = db::DbOptions {
        busy_timeout_ms: config::db_busy_timeout_ms(cfg),
        journal_mode: config::db_journal_mode(cfg),
    };
    db::open_rw(&db_abs_path(cfg), dim, &opts).map_err(|e| e.message())
}

/// Подключение **читателя**: при `db.read_only_conns` (server-дефолт) —
/// read-only соединение без DDL; иначе прежнее rw-поведение (desktop, M4 T1).
/// Читатели: `/api/status`, `/api/search`, `/api/ask`, дерево (`tree.rs`).
fn connect_ro(cfg: &Config) -> Result<rusqlite::Connection, String> {
    if config::db_read_only_conns(cfg) {
        let opts = db::DbOptions {
            busy_timeout_ms: config::db_busy_timeout_ms(cfg),
            journal_mode: config::db_journal_mode(cfg),
        };
        db::open_ro(&db_abs_path(cfg), &opts).map_err(|e| e.message())
    } else {
        connect(cfg)
    }
}

/// Индексация сейчас идёт? (флаг процесса или heartbeat ≤ 30 с).
///
/// Логика — в [`hds_app::IndexService`] (шаг 16 плана). Если конфиг не читается,
/// остаётся heartbeat — ровно то, что UI показывал раньше (статус вместо ошибки).
pub fn index_running() -> bool {
    match index_service() {
        Ok(svc) => svc.running(),
        Err(_) => hds_app::heartbeat_running(&project_root()),
    }
}

/// Сервис индексации на процессном контексте (шаг 16 плана).
fn index_service() -> Result<IndexService, String> {
    routes::app_context().map(IndexService::new)
}

/// `/api/status`: состояние индекса + роли `llm-host` (из фасада `/internal/status`).
///
/// Логика — в [`routes::status`]; здесь только контекст процесса и локальный
/// признак «индексация идёт» (флаг `INDEXING` + heartbeat).
pub fn status_json() -> Value {
    match routes::app_context() {
        Ok(ctx) => routes::status::status_json(&ctx, index_running()),
        Err(e) => json!({ "error": e }),
    }
}

/// Заголовки запроса, важные для API (CSRF и тела).
#[derive(Debug, Default, Clone)]
pub struct ReqHeaders {
    pub origin: Option<String>,
    pub content_type: Option<String>,
    pub x_hds_ui: Option<String>,
    /// `Authorization: Bearer <token>` (M1 T5: server-режим — админ-токен).
    pub authorization: Option<String>,
    /// `X-Forwarded-For` (M3 T1: читается всегда, доверие решает
    /// `trusted_proxy` — без него заголовок игнорируется).
    pub x_forwarded_for: Option<String>,
    /// `X-Forwarded-Proto` (`https`, если прокси терминирует TLS).
    pub x_forwarded_proto: Option<String>,
    /// Реальный клиентский IP (M3 T1): заполняется серверным циклом
    /// (`hds_core::net::real_client_ip`), не приходит из запроса.
    pub client_ip: Option<String>,
    /// `Accept` (A5.3): `text/event-stream` — клиент ждёт поток SSE.
    pub accept: Option<String>,
    /// `Last-Event-ID` (A5.3): номер последнего события при переподключении
    /// `EventSource` — используется как `after` для потока.
    pub last_event_id: Option<String>,
}

/// `/api/diagnostics`: полный `hds check` (общий код `hds_app::domain::run_checks`,
/// тот же, что у `hds check`) плюс состояние резидентного `llm-host`
/// (владельца портов 8010–8012).
pub fn diagnostics_json() -> Value {
    diagnostics_json_with(&load())
}

/// То же с уже прочитанным конфигом (V2-24). При нечитаемом конфиге — одна
/// проверка `config` со статусом `fail` (контракт `hds check`).
pub(crate) fn diagnostics_json_with(cfg: &hds_core::error::Result<Config>) -> Value {
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            let checks = vec![
                json!({ "id": "config", "status": "fail", "title": "config.yaml",
                                       "msg": e.message() }),
            ];
            return json!({ "checks": checks, "ok": false, "config": config_path_str() });
        }
    };

    let mut checks: Vec<Value> = hds_app::domain::run_checks(cfg)
        .iter()
        .map(|c| json!({ "id": c.id, "status": c.status, "title": c.title, "msg": c.msg, "fix": c.fix }))
        .collect();

    let lh = routes::status::llm_host_status(cfg);
    checks.push(json!({
        "id": "llm_host",
        "status": if lh["up"].as_bool() == Some(true) { "ok" } else { "warn" },
        "title": "llm-host",
        "msg": if lh["up"].as_bool() == Some(true) { format!("up (pid {})", lh["pid"]) } else { "не отвечает".to_string() }
    }));

    let ok = checks.iter().all(|c| c["status"] != "fail");
    json!({ "checks": checks, "ok": ok, "config": config_path_str() })
}

/// Путь конфига (для диагностики).
fn config_path_str() -> String {
    hds_core::config::config_path().display().to_string()
}

/// `/api/search?q=&limit=&kinds=` — `projects` фильтрует выдачу по проектам
/// токена (R4.3): `None` — без фильтра (админ/десктоп), `Some(&[])` — ничего.
///
/// Логика — в [`routes::search`] поверх `hds_app::SearchService`; здесь только
/// контекст процесса с фильтром проектов этого запроса.
pub fn search_json(query: &str, limit: i64, kinds: &str, projects: Option<&[String]>) -> Value {
    match routes::search_service(projects.map(|p| p.to_vec())) {
        Ok(svc) => routes::search::search_json(&svc, query, limit, kinds),
        Err(e) => json!({ "error": e }),
    }
}

/// `/api/ask?q=` — RAG-ответ по содержимому локальных файлов.
pub fn ask_json(question: &str) -> Value {
    match routes::search_service(None) {
        Ok(svc) => routes::search::ask_json(&svc, question),
        Err(e) => json!({ "error": e }),
    }
}

/// Управление индексацией (`start`/`stop`/`pause`/`resume`).
///
/// `stop`/`pause`/`resume` — это файлы-сигналы в корне проекта: они работали и
/// при нечитаемом конфиге, поэтому при сбое контекста пишем их напрямую.
/// `start` — фоновый прогон через [`hds_app::IndexService`] (как и раньше —
/// поток этого процесса, не демон).
pub fn index_action(action: &str, full: bool) -> Value {
    let root = project_root();
    match action {
        "stop" => {
            match index_service() {
                Ok(svc) => {
                    let _ = svc.stop();
                }
                Err(_) => {
                    let _ = std::fs::write(root.join("index.stop"), b"");
                }
            }
            json!({ "ok": true, "msg": "сигнал остановки отправлен" })
        }
        "pause" => {
            match index_service() {
                Ok(svc) => {
                    let _ = svc.set_paused(true);
                }
                Err(_) => {
                    let _ = std::fs::write(root.join("index.pause"), b"");
                }
            }
            json!({ "ok": true, "msg": "индексация на паузе" })
        }
        "resume" => {
            match index_service() {
                Ok(svc) => {
                    let _ = svc.set_paused(false);
                }
                Err(_) => {
                    let _ = std::fs::remove_file(root.join("index.pause"));
                }
            }
            json!({ "ok": true, "msg": "пауза снята" })
        }
        "start" => {
            let svc = match index_service() {
                Ok(s) => s,
                Err(e) => {
                    return json!({ "ok": false, "msg": format!("ошибка конфигурации: {e}") });
                }
            };
            match svc.start(full) {
                Ok(StartOutcome::AlreadyRunning) => {
                    json!({ "ok": false, "msg": "индексация уже идёт" })
                }
                Ok(StartOutcome::Started) => json!({
                    "ok": true,
                    "msg": if full {
                        "запущена полная индексация"
                    } else {
                        "запущена инкрементальная индексация"
                    }
                }),
                Err(e) => json!({ "ok": false, "msg": e.message() }),
            }
        }
        other => json!({ "ok": false, "msg": format!("неизвестное действие: {other}") }),
    }
}

// Хелперы запуска процессов живут в `hds-app` (шаг 16 плана) — здесь реэкспорт,
// чтобы `transcribe.rs` и перезапуск резидента продолжали звать `crate::{…}`.
pub(crate) use hds_app::process::{find_exe, hds_exe, spawn_detached};
// Шаг 6 плана (продолжение): хелперы управления ролями служб переехали в `hds-app`
// (`service_control`) — их делят вкладка «Сервисы» UI и демон транскрибации.
pub(crate) use hds_app::service_control::{
    control_reply, service_state_json, wait_stopped, RESTART_STOP_TIMEOUT,
};
