//! Демоны и внешние процессы UI: `hds watch`, `hds mcp-http`, синхронизация
//! Cline (V2-18). Перенесено из `lib.rs` без изменения поведения
//! (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use hds_app::{WatchAction, WatchMessage, WatchOutcome, WatchSnapshot};
use hds_core::config::{dig, load, project_root, Config};
use hds_core::http;
use serde_json::{json, Value};

use crate::llm_host::process_alive;
use crate::{hds_exe, index_running, index_service, typed};

// --- Демон индексации (`hds watch`): статус и управление из UI -------------------

/// Статус демона индексации: `watch.lock` (с распознаванием устаревшего) плюс
/// состояние самой индексации по heartbeat / `index.pause` / `index.stop`.
///
/// Снимок собирает [`hds_app::IndexService::watch_status`]; при нечитаемом
/// конфиге — тот же деградированный вид (пустые корни), что был раньше.
pub fn watch_status() -> Value {
    match index_service() {
        Ok(svc) => watch_snapshot_json(&svc.watch_status()),
        Err(_) => watch_snapshot_json(&hds_app::watch_snapshot(
            &Config::Null,
            &project_root(),
            index_running(),
        )),
    }
}

/// JSON снимка демона — прежние ключи `watch_status` из UI.
fn watch_snapshot_json(snap: &WatchSnapshot) -> Value {
    json!({
        "running": snap.running,
        "stale": snap.stale,
        "pid": snap.pid,
        "lock": snap.lock,
        "stop_requested": snap.stop_requested,
        "paused": snap.paused,
        "indexing": snap.indexing,
        "roots": snap.roots,
        "agent_roots": snap.agent_roots,
        "agent_root": snap.agent_root,
    })
}

/// JSON результата действия: `{ok,pending,msg[,status]}` — как раньше.
fn watch_outcome_json(out: WatchOutcome) -> Value {
    let mut body = json!({
        "ok": out.ok,
        "pending": out.pending,
        "msg": watch_message_text(&out.message),
    });
    if let Some(status) = out.status.as_ref() {
        body["status"] = watch_snapshot_json(status);
    }
    body
}

/// Текст сообщения — дословно прежние строки `watch_json`/`stop_watch`.
fn watch_message_text(message: &WatchMessage) -> String {
    match message {
        WatchMessage::StopNotRunning => "демон индексации не запущен".to_string(),
        WatchMessage::StopWriteFailed { path, error } => format!("не создать {path}: {error}"),
        WatchMessage::Stopped => "демон индексации остановлен".to_string(),
        WatchMessage::StopPending {
            indexing,
            wait_secs,
        } => {
            if *indexing {
                "остановка запрошена: идёт индексация — watcher завершится сразу после текущего \
                 файла (index.stop уже стоит)"
                    .to_string()
            } else {
                format!(
                    "остановка запрошена (index.stop): watcher завершится на ближайшей проверке \
                     — за {wait_secs} с не успел (идёт обход дерева)"
                )
            }
        }
        WatchMessage::StartAlreadyRunning => "демон индексации уже запущен".to_string(),
        WatchMessage::StartNoRoots => {
            "в config.yaml не заданы index.roots — watcher выйдет сразу".to_string()
        }
        WatchMessage::StartExeNotFound => {
            "не найден бинарь hds (рядом с UI / bin / target/{release,debug})".to_string()
        }
        WatchMessage::StartSpawnFailed { exe, error } => format!("не запустить {exe}: {error}"),
        WatchMessage::StartLockTimeout { wait_secs } => format!(
            "watcher не занял watch.lock за {wait_secs} с — проверьте index.roots \
             и доступность дисков"
        ),
        WatchMessage::Started => "демон индексации запущен".to_string(),
        WatchMessage::RestartPending => {
            "текущий watcher ещё завершается (index.stop стоит) — повторите \
             перезапуск чуть позже"
                .to_string()
        }
        WatchMessage::Restarted { inner } => format!("перезапуск: {}", watch_message_text(inner)),
    }
}

/// Управление демоном индексации из UI: `start` | `stop` | `restart` | `status`.
///
/// Поведение — [`hds_app::IndexService::watch`] (шаг 16 плана): мягкая остановка
/// с честным `pending`, detached-запуск с проверкой `watch.lock`, перезапуск с
/// ожиданием 45 с. Здесь только рендер JSON и прежние тексты сообщений.
pub fn watch_json(action: &str) -> Value {
    let action = action.trim();
    match action {
        // Статус и неизвестное действие не требуют контекста: статус умеет
        // деградировать до пустых корней, как раньше.
        "" | "status" => return watch_status(),
        "start" | "stop" | "restart" => {}
        other => {
            return json!({ "ok": false,
                "msg": format!("неизвестное действие: {other} (start|stop|restart|status)") });
        }
    }
    let svc = match index_service() {
        Ok(s) => s,
        Err(e) => return json!({ "ok": false, "msg": e }),
    };
    let outcome = match action {
        "stop" => svc.watch(WatchAction::Stop),
        "start" => svc.watch(WatchAction::Start),
        _ => Ok(svc.watch_timeout(WatchAction::Restart, hds_app::RESTART_STOP_WAIT_SECS)),
    };
    match outcome {
        Ok(out) => watch_outcome_json(out),
        Err(e) => json!({ "ok": false, "msg": e.message() }),
    }
}

/// `POST /api/cline/sync`: привести настройки Cline под `config.yaml` — окна
/// контекста моделей (`~/.cline/data/settings/models.json`), MCP-сервер
/// (`cline_mcp_settings.json`, `mcp.json`), правило и скилл disk-search.
///
/// Логика одна на UI, CLI (`hds cline-sync`) и инсталляторы — `hds_core::cline::sync`.
pub fn cline_sync_json() -> Value {
    cline_sync_json_with(&load())
}

/// То же с уже прочитанным конфигом (V2-24).
pub(crate) fn cline_sync_json_with(cfg: &hds_core::error::Result<Config>) -> Value {
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => return json!({ "ok": false, "error": e.message() }),
    };
    hds_core::cline::sync(cfg, &project_root(), false).to_json()
}

// --- MCP-сервер disk-search (streamable-http): статус и управление из UI ----------

/// Проба общего MCP-сервера: `("mcp", info)` — наш инстанс (`/health` →
/// `{"app":"disk-search"}`), `("foreign", …)` — порт занят чужим сервисом,
/// `("down", …)` — не отвечает. Тот же контракт, что `hds mcp-http status`.
fn mcp_probe_cfg(cfg: &Config) -> (String, Value) {
    // Шаг 6 плана: `mcp_http.*` из типизированного конфига (секция была добавлена
    // в `hds-core` этим же шагом), `dig` — фолбэк при ошибке разбора.
    let (host, port) = match typed(cfg) {
        Some(t) => {
            let m = t.mcp_http();
            (m.host.clone(), m.port)
        }
        None => {
            let host = dig(cfg, "mcp_http.host")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1")
                .to_string();
            let port = dig(cfg, "mcp_http.port")
                .and_then(|v| v.as_u64())
                .unwrap_or(8787) as u16;
            (host, port)
        }
    };
    match http::request(
        &host,
        port,
        "GET",
        "/health",
        &[("Accept", "application/json")],
        None,
        std::time::Duration::from_secs(3),
    ) {
        Ok(r) if (200..300).contains(&r.status) => match r.json() {
            Ok(v) if v.get("app").and_then(|a| a.as_str()) == Some(hds_core::config::APP_NAME) => {
                ("mcp".to_string(), v)
            }
            Ok(v) => ("foreign".to_string(), v),
            Err(_) => ("foreign".to_string(), json!({})),
        },
        Ok(r) => ("foreign".to_string(), json!({ "status": r.status })),
        Err(_) => ("down".to_string(), json!({})),
    }
}

/// `GET /api/mcp-http`: состояние общего MCP-сервера (проба `/health` + живой
/// процесс из `data/mcp_http.pid`). Даже при нечитаемом `config.yaml` (CI,
/// распакованный архив) отдаём полную структуру с дефолтным URL — карточке
/// всегда есть что показать, причина — в поле `error`.
pub fn mcp_http_status() -> Value {
    mcp_http_status_with(&load())
}

/// То же с уже прочитанным конфигом (V2-24). При нечитаемом конфиге отдаётся
/// готовая структура «down» с дефолтным URL — карточке есть что показать.
pub(crate) fn mcp_http_status_with(cfg: &hds_core::error::Result<Config>) -> Value {
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            return json!({
                "state": "down",
                "url": "http://127.0.0.1:8787/mcp",
                "pid": Value::Null,
                "version": Value::Null,
                "error": e.message(),
            })
        }
    };
    let (state, info) = mcp_probe_cfg(cfg);
    let pid = std::fs::read_to_string(project_root().join("data").join("mcp_http.pid"))
        .ok()
        .and_then(|t| t.trim().parse::<u32>().ok())
        .filter(|p| process_alive(*p));
    json!({
        "state": state,
        "url": hds_core::cline::mcp_url(cfg),
        "pid": pid,
        "version": info.get("version").cloned().unwrap_or(Value::Null),
    })
}

/// `POST /api/mcp-http {"action": "start"|"stop"|"restart"}`: управление общим
/// MCP-сервером через CLI (`hds mcp-http <action>`) — один код управления
/// (проба/PID-файл/detached-запуск), без дублирования. Захват вывода безопасен:
/// CLI при detached-spawn сам снимает наследование std-хендлов, иначе родитель
/// висел бы на открытом пайпе (`crates/hds-cli/src/cmd/mcp_http.rs`).
///
/// Правдивость результата: CLI ориентируется на pid-файл и печатает «остановлен»
/// безусловно, а инстанс автозапуска (`mcp-http run` из задачи Планировщика)
/// pid-файла не пишет. Поэтому после действия перепроверяем порт и `ok/msg`
/// выставляем по факту.
pub fn mcp_http_action(action: &str) -> Value {
    mcp_http_action_with(action, &load())
}

/// То же с уже прочитанным конфигом (V2-24). Имя действия проверяется **до**
/// разбора конфига — неизвестное действие даёт свой ответ даже при битом YAML.
pub(crate) fn mcp_http_action_with(action: &str, cfg: &hds_core::error::Result<Config>) -> Value {
    match action {
        "start" | "stop" | "restart" => {}
        other => {
            return json!({ "ok": false,
                "msg": format!("неизвестное действие: {other} (start|stop|restart)") })
        }
    }
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => return json!({ "ok": false, "msg": e.message() }),
    };
    let Some(exe) = hds_exe() else {
        return json!({ "ok": false,
            "msg": "не найден бинарь hds (рядом с UI / bin / target/{release,debug})" });
    };
    let out = std::process::Command::new(&exe)
        .args(["mcp-http", action])
        .current_dir(project_root())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output();
    let (text, mut ok) = match out {
        Ok(o) => {
            let mut t = String::from_utf8_lossy(&o.stdout).into_owned();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                if !t.trim().is_empty() {
                    t.push('\n');
                }
                t.push_str(&err);
            }
            (t.trim().to_string(), o.status.success())
        }
        Err(e) => (format!("не запустить {}: {e}", exe.display()), false),
    };
    // Сверка с фактом на порту (mcp | foreign | down).
    let (state, _) = mcp_probe_cfg(cfg);
    let msg = match action {
        "stop" => {
            if state == "mcp" {
                ok = false;
                "остановка выполнена по pid-файлу, но порт по-прежнему отвечает живым \
                 инстансом (без pid-файла) — остановите его процесс или используйте restart"
                    .to_string()
            } else if ok {
                "MCP-сервер остановлен".to_string()
            } else {
                "остановка не удалась — см. вывод".to_string()
            }
        }
        _ => {
            if state == "mcp" && ok {
                if action == "start" {
                    "MCP-сервер запущен".to_string()
                } else {
                    "MCP-сервер перезапущен".to_string()
                }
            } else {
                ok = false;
                format!(
                    "{} не поднялся{} — см. вывод",
                    if action == "start" {
                        "MCP-сервер"
                    } else {
                        "перезапуск"
                    },
                    if state == "foreign" {
                        " (порт занят чужим сервисом)"
                    } else {
                        ""
                    }
                )
            }
        }
    };
    json!({ "ok": ok, "msg": msg, "detail": text, "state": state })
}
