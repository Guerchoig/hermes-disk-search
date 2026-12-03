//! Маршруты вкладки «Агент» (`/api/agent/*`, A5.x) — только desktop-сборка.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 9»: ветки перенесены из `lib.rs` как
//! есть, а сам модуль подключается лишь при `feature = "desktop"` без `server`
//! (`routes::mod`), поэтому в серверной поставке этих путей нет вовсе (404), а не
//! «403 в runtime» — метрика §4 плана.
//!
//! Порядок проверок не изменился: POST сюда попадает только после CSRF-гейта
//! (`route_full`), а каждый обработчик по-прежнему начинается с
//! [`agent::gate`] — в server-профиле он отдаёт 403 (D20), без конфига — 500.

use crate::agent;
use crate::qp;
use crate::Reply;

/// GET-маршруты вкладки «Агент». `None` — путь не агентский (роутер продолжает
/// поиск по остальным веткам), поэтому проверять `method` обязан вызывающий.
pub fn get_route(path: &str, query: &str) -> Option<Reply> {
    Some(match path {
        // A5.1: вкладка «Агент» — проекты, состояние зеркала, файлы реестра.
        // В серверном профиле — 403 (D20), без конфига — 500.
        "/api/agent/projects" => match agent::gate() {
            Ok(cfg) => agent::projects_json(&cfg),
            Err(reply) => reply,
        },
        "/api/agent/state" => match agent::gate() {
            Ok(cfg) => agent::state_json(&cfg, &qp(query, "project").unwrap_or_default()),
            Err(reply) => reply,
        },
        "/api/agent/files" => match agent::gate() {
            Ok(cfg) => agent::files_json(&cfg, &qp(query, "project").unwrap_or_default()),
            Err(reply) => reply,
        },
        // A5.4: панель «Результаты» — варианты, ожидающие решения, и
        // «Сравнить» (метаданные, отчёт валидатора, diff).
        "/api/agent/pending" => match agent::gate() {
            Ok(cfg) => agent::pending_json(&cfg, &qp(query, "project").unwrap_or_default()),
            Err(reply) => reply,
        },
        "/api/agent/compare" => match agent::gate() {
            Ok(cfg) => agent::compare_json(
                &cfg,
                &qp(query, "project").unwrap_or_default(),
                &qp(query, "rel").unwrap_or_default(),
            ),
            Err(reply) => reply,
        },
        // A6.4: копии прежних версий (`.hds-agent\backup\<штамп>\<rel>`).
        "/api/agent/backups" => match agent::gate() {
            Ok(cfg) => agent::backups_json(
                &cfg,
                &qp(query, "project").unwrap_or_default(),
                &qp(query, "path").unwrap_or_default(),
            ),
            Err(reply) => reply,
        },
        // A5.5: панель «Метки проекта» (формы — значения, зона пользователя).
        "/api/agent/labels" => match agent::gate() {
            Ok(cfg) => agent::labels_json(&cfg, &qp(query, "project").unwrap_or_default()),
            Err(reply) => reply,
        },
        // A5.6: панель «Настройки агента» — провайдер/модель/ключ (признак),
        // пороги фильтра, MCP; значения ключей не отдаются (TR-8.3, I8).
        "/api/agent/settings" => match agent::gate() {
            Ok(cfg) => agent::settings_json(&cfg, &qp(query, "project").unwrap_or_default()),
            Err(reply) => reply,
        },
        // A5.2: события хода без SSE (кольцо 500, `after=<seq>`). Поток
        // `text/event-stream` (`Accept: text/event-stream`) обслуживает
        // `run_http_listener` — там свой транспорт.
        "/api/agent/events" => match agent::gate() {
            Ok(cfg) => agent::events_json(
                &cfg,
                &qp(query, "project").unwrap_or_default(),
                qp(query, "after").and_then(|v| v.parse().ok()),
                qp(query, "limit").and_then(|v| v.parse().ok()),
            ),
            Err(reply) => reply,
        },
        _ => return None,
    })
}

/// POST-маршруты вкладки «Агент»; `None` — путь не агентский.
///
/// Вызывается уже после CSRF-гейта: порядок проверок в `route_full` тот же, что
/// был до выноса (CSRF → маршрут → аудит `admin_op`/`user_op`).
pub fn post_route(path: &str, body: &str) -> Option<Reply> {
    Some(match path {
        // A5.1: создание проекта вкладки «Агент» (CSRF уже проверен выше).
        "/api/agent/projects" => match agent::gate() {
            Ok(cfg) => agent::project_add_json(&cfg, body),
            Err(reply) => reply,
        },
        // A5.2: реплика — предпросмотр, метки, вложения, отправка,
        // стоп и события (все под тем же CSRF-гейтом и 403 в server).
        "/api/agent/preview" => match agent::gate() {
            Ok(cfg) => agent::preview_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/label" => match agent::gate() {
            Ok(cfg) => agent::label_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/keep" => match agent::gate() {
            Ok(cfg) => agent::keep_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/attach" => match agent::gate() {
            Ok(cfg) => agent::attach_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/message" => match agent::gate() {
            Ok(cfg) => agent::message_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/abort" => match agent::gate() {
            Ok(cfg) => agent::abort_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/stop" => match agent::gate() {
            Ok(cfg) => agent::stop_json(&cfg, body),
            Err(reply) => reply,
        },
        // A5.3: ответ на вопрос агента (`ask_user`).
        "/api/agent/answer" => match agent::gate() {
            Ok(cfg) => agent::answer_json(&cfg, body),
            Err(reply) => reply,
        },
        // A5.4: решения по вариантам — поверх `Mirror::decide`.
        "/api/agent/decision" => match agent::gate() {
            Ok(cfg) => agent::decision_json(&cfg, body),
            Err(reply) => reply,
        },
        // A6.4: «Вернуть», «Пересоздать образ», relink и «Показать
        // в Проводнике» — те же гейты, что у решений (D20/D21).
        "/api/agent/restore" => match agent::gate() {
            Ok(cfg) => agent::restore_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/rebuild" => match agent::gate() {
            Ok(cfg) => agent::rebuild_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/relink" => match agent::gate() {
            Ok(cfg) => agent::relink_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/reveal" => match agent::gate() {
            Ok(cfg) => agent::reveal_json(&cfg, body),
            Err(reply) => reply,
        },
        // A5.5: склейка и разъединение меток проекта (TR-2.6).
        "/api/agent/labels/merge" => match agent::gate() {
            Ok(cfg) => agent::labels_merge_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/labels/unmerge" => match agent::gate() {
            Ok(cfg) => agent::labels_unmerge_json(&cfg, body),
            Err(reply) => reply,
        },
        // A5.6: настройки (ключ — только в secrets.json) и
        // «Очистить историю» (стоп → unload → очистка → notice).
        "/api/agent/settings" => match agent::gate() {
            Ok(cfg) => agent::settings_save_json(&cfg, body),
            Err(reply) => reply,
        },
        "/api/agent/history/clear" => match agent::gate() {
            Ok(cfg) => agent::history_clear_json(&cfg, body),
            Err(reply) => reply,
        },
        // A6.5: удаление проекта — каталог зоны, реестр, токен и
        // запись `projects.json`; папка проекта не трогается.
        "/api/agent/project/rm" => match agent::gate() {
            Ok(cfg) => agent::project_rm_json(&cfg, body),
            Err(reply) => reply,
        },
        _ => return None,
    })
}
