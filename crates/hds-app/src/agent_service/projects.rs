//! Проекты анонимной зоны для вкладки «Агент»: список, гейт, создание, удаление.
//!
//! V2-32 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md`): вынесено из
//! `agent_service.rs` без изменения поведения и текстов ответов. Публичные имена
//! реэкспортирует `mod.rs`, поэтому `hds_app::agent_service::*` видит их как
//! прежде.

use std::path::PathBuf;

use hds_agent::{projects, settings};
use hds_core::config::{self, Config, Profile};
use serde_json::{json, Value};

use crate::agent_session;

use super::results::api_err;
use super::{err, field_bool, field_str, ok, Reply};

/// Доступна ли вкладка: в серверном профиле — нет (D20).
pub fn available(cfg: &Config) -> bool {
    config::profile(cfg) != Profile::Server
}

/// Гейт маршрутов вкладки: `Err` — готовый ответ.
///
/// Конфиг читается на каждый запрос (ядро кэширует его по mtime), поэтому смена
/// `agent.root` и профиля подхватывается без перезапуска UI.
pub fn gate() -> Result<Config, Reply> {
    let cfg = match config::load() {
        Ok(cfg) => cfg,
        Err(e) => return Err(err(500, format!("конфиг: {}", e.message()))),
    };
    if !available(&cfg) {
        return Err(err(
            403,
            "вкладка «Агент» недоступна в серверном профиле (D20: функция рабочего стола)",
        ));
    }
    Ok(cfg)
}

/// `GET /api/agent/projects`: список проектов и состояние зоны.
pub fn projects_json(cfg: &Config) -> Reply {
    let agent = settings::settings(cfg);
    let list = match projects::load(cfg) {
        Ok(registry) => registry.projects,
        Err(e) => return err(500, e),
    };
    let items: Vec<Value> = list.iter().map(|p| project_item(cfg, p)).collect();
    ok(json!({
        "enabled": agent.enabled,
        "root": agent.root.as_ref().map(|p| p.display().to_string()),
        "projects": items,
    }))
}

fn project_item(cfg: &Config, p: &projects::Project) -> Value {
    let (files, pending) = registry_counts(cfg, &p.id);
    json!({
        "id": p.id,
        "name": p.name,
        "path": p.path,
        "provider": p.provider,
        "model": p.model,
        "files": files,
        "pending": pending,
    })
}

/// Числа реестра: файлов и ждущих решения. Нет БД — нули (ещё не зеркалился).
///
/// Реестр берётся из кэша `AgentApi` (AG-25): таблица проектов опрашивается
/// вместе с `/state`, и открывать SQLite на каждый вызов незачем.
///
/// `pub(super)`: ту же пару зовёт `/state` (`mod.rs`), чтобы не дублировать
/// чтение реестра (V2-32).
pub(super) fn registry_counts(cfg: &Config, id: &str) -> (i64, i64) {
    let Some(db) = settings::registry_db(cfg, id) else {
        return (0, 0);
    };
    if !db.is_file() {
        return (0, 0);
    }
    let Ok(cached) = agent_session::global(cfg).open_registry(id, &db) else {
        return (0, 0);
    };
    let registry = cached.lock().unwrap_or_else(|e| e.into_inner());
    (
        registry.count().unwrap_or(0),
        registry.list_pending().map(|v| v.len() as i64).unwrap_or(0),
    )
}

/// `P` + 4 цифры (D21) — та же проверка, что у CLI и `settings::registry_db`.
pub fn is_project_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 5 && bytes[0] == b'P' && bytes[1..].iter().all(|b| b.is_ascii_digit())
}

/// Следующий свободный идентификатор (кнопка «Новый проект»).
pub fn next_id<'a>(used: impl Iterator<Item = &'a str>) -> String {
    let mut max = 0u32;
    for id in used {
        if is_project_id(id) {
            if let Ok(n) = id[1..].parse::<u32>() {
                max = max.max(n);
            }
        }
    }
    format!("P{:04}", max + 1)
}

/// `POST /api/agent/projects`: создать проект (имя + папка; id — автоматически).
pub fn project_add_json(cfg: &Config, body: &str) -> Reply {
    let value: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return err(400, format!("тело запроса не JSON: {e}")),
    };
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if path.is_empty() {
        return err(400, "нужно поле path — папка проекта");
    }
    let dir = PathBuf::from(&path);
    if !dir.is_absolute() {
        return err(400, "path должен быть абсолютным путём папки проекта");
    }
    if !dir.is_dir() {
        return err(400, format!("папка проекта не найдена: {path}"));
    }
    // Проект — папка пользователя; `agent.root` — зона агента (TR-8.1).
    if let Some(zone) = settings::zone_root(cfg) {
        if dir.starts_with(&zone) {
            return err(400, "папка проекта не может лежать внутри agent.root");
        }
    }
    let registry = match projects::load(cfg) {
        Ok(registry) => registry,
        Err(e) => return err(500, e),
    };
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| next_id(registry.projects.iter().map(|p| p.id.as_str())));
    if !is_project_id(&id) {
        return err(
            400,
            format!("идентификатор проекта — P + 4 цифры (D21): {id}"),
        );
    }
    if registry.projects.iter().any(|p| p.id == id) {
        return err(409, format!("проект {id} уже есть"));
    }
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let provider = value
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let project = projects::create(&id, &path, name, provider, model);
    if let Err(e) = projects::add(cfg, project.clone()) {
        return err(500, e);
    }
    ok(json!({ "ok": true, "project": project_item(cfg, &project) }))
}

/// Тело `POST /api/agent/project/rm`: `(project, force, purge_meta)`.
fn remove_request(body: &str) -> Result<(String, bool, bool), Reply> {
    let value: Value =
        serde_json::from_str(body).map_err(|e| err(400, format!("тело запроса не JSON: {e}")))?;
    let project = field_str(&value, "project")?.unwrap_or_default();
    if project.is_empty() {
        return Err(err(400, "нужно поле project"));
    }
    if !is_project_id(&project) {
        return Err(err(
            400,
            format!("идентификатор проекта — P + 4 цифры (D21): {project}"),
        ));
    }
    let force = field_bool(&value, "force")?.unwrap_or(false);
    let purge_meta = field_bool(&value, "purge_meta")?.unwrap_or(false);
    Ok((project, force, purge_meta))
}

/// Отчёт об удалении для вкладки: пути и `bool`, без значений (I8).
fn remove_body(report: &hds_agent::remove::RemoveReport) -> Value {
    json!({
        "ok": true,
        "project": report.project,
        "removed": {
            "zone": report.zone.as_ref().map(|p| p.display().to_string()),
            "registry": report.registry.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "token": report.token,
            "record": report.record,
            "labels": report.labels,
        },
        "left": report.left.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    })
}

/// Ошибка удаления → HTTP-ответ (A6.5): 404 — повтор, 409 — демон/занятый
/// файл, 500 — ввод-вывод и воркер (в тексте — что осталось).
fn remove_err(e: hds_agent::remove::RemoveError) -> Reply {
    let status = match &e {
        hds_agent::remove::RemoveError::NotRegistered(_) => 404,
        hds_agent::remove::RemoveError::DaemonAlive(_)
        | hds_agent::remove::RemoveError::Busy { .. } => 409,
        hds_agent::remove::RemoveError::Io { .. }
        | hds_agent::remove::RemoveError::Worker { .. } => 500,
    };
    let mut message = e.to_string();
    if let Some(report) = e.report() {
        let left: Vec<String> = report
            .left
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        if !left.is_empty() {
            message.push_str(&format!("; не удалено: {}", left.join(", ")));
        }
    }
    err(status, message)
}

/// `POST /api/agent/project/rm {project, force?, purge_meta?}` — кнопка
/// «Удалить…» (A6.5).
///
/// Перед удалением (как `history_clear_json`): если ход идёт — `stop` (не
/// удалось — 409), затем `unload` шлюза: SDK не должен держать файлы сессии.
/// При живом демоне зеркала — 409 с подсказкой; `force: true` — принудительно.
/// `purge_meta: true` удаляет метки проекта через общий воркер UI.
pub fn project_rm_json(cfg: &Config, body: &str) -> Reply {
    let (project, force, purge_meta) = match remove_request(body) {
        Ok(parts) => parts,
        Err(reply) => return reply,
    };
    let Some(rec) = projects::get(cfg, &project) else {
        return err(
            404,
            format!("проект {project} не зарегистрирован — удалять нечего"),
        );
    };
    let api = agent_session::global(cfg);
    if let Some(turn) = api.existing_turn(&rec.id) {
        if turn.is_busy() {
            if let Err(e) = api.stop(cfg, &rec.id) {
                return err(
                    409,
                    format!(
                        "ход идёт и остановить его не удалось: {} — нажмите «Стоп» и повторите",
                        e.message
                    ),
                );
            }
        }
    }
    api.unload(&rec.id);
    // AG-25/A6.5: открытый реестр держит файл БД — на Windows удаление
    // упрётся в «файл занят». Кэш сбрасываем до удаления; в полёте другие
    // запросы вкладки к этому проекту уже не идут (сессия остановлена).
    api.drop_registry(&rec.id);
    let daemon_alive = settings::state_dir_for(cfg, &rec.id)
        .map(|state| {
            let lock = state.join("sync.lock");
            lock.is_file() && !hds_index::watch::lock_is_stale(&lock)
        })
        .unwrap_or(false);
    // --purge-meta: общий клиент воркера UI (A5.5, как `with_client_mirror`):
    // второй Python-процесс на ту же `anonymize.db` не поднимаем.
    let mut client = None;
    if purge_meta {
        let Some(state_dir) = settings::state_dir_for(cfg, &rec.id) else {
            return err(503, "agent.root не задан: анонимная зона не настроена");
        };
        match api.client(cfg, &state_dir) {
            Ok(shared) => client = Some(shared),
            Err(e) => return api_err(e),
        }
    }
    let mut purge = |id: &str| -> Result<(), String> {
        let Some(client) = client.as_ref() else {
            return Ok(());
        };
        let mut guard = client
            .lock()
            .map_err(|_| "воркер анонимизации занят".to_string())?;
        guard
            .drop_project(id)
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    let options = hds_agent::remove::RemoveOptions {
        force,
        daemon_alive,
        purge_labels: purge_meta,
    };
    // AG6-08: перед удалением ядро перепроверяет lock этим замыканием.
    let state_lock = settings::state_dir_for(cfg, &rec.id).map(|state| state.join("sync.lock"));
    let alive_now = || {
        state_lock
            .as_ref()
            .is_some_and(|lock| lock.is_file() && !hds_index::watch::lock_is_stale(lock))
    };
    let outcome = {
        let hook: Option<&mut hds_agent::remove::PurgeHook<'_>> =
            if purge_meta { Some(&mut purge) } else { None };
        hds_agent::remove::remove_project_checked(cfg, &project, options, hook, Some(&alive_now))
    };
    drop(client);
    match outcome {
        Ok(report) => ok(remove_body(&report)),
        Err(e) => remove_err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_ids_follow_d21() {
        assert!(is_project_id("P0001"));
        assert!(is_project_id("P9999"));
        for bad in [
            "p0001", "P001", "P00011", "P00a1", "P", "", "0001", "P0001 ",
        ] {
            assert!(!is_project_id(bad), "{bad}");
        }
    }

    #[test]
    fn next_id_takes_first_free() {
        assert_eq!(next_id(std::iter::empty()), "P0001");
        assert_eq!(next_id(["P0001", "P0003"].into_iter()), "P0004");
        assert_eq!(next_id(["мусор", "P0002"].into_iter()), "P0003");
    }
}
