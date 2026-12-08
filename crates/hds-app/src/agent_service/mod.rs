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

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hds_agent::factory::{anonymizer_factory, extractor_factory};
use hds_agent::mirror::{canonical_clean, LazyAnonymizer, LazyExtractor, Mirror};
use hds_agent::registry_db::Status;
use hds_agent::results::{
    self, Decision, DecisionReport, ResultsError, BACKUP_SUBDIR, CONFLICTS_DIR, SERVICE_DIR,
};
use hds_agent::secrets::Secrets;
// V2-32: имена `projects`/`settings` внутри этого модуля заняты подмодулями
// (`agent_service::projects`, позже `agent_service::settings`), поэтому реестр и
// настройки зоны из `hds-agent` подключаются под псевдонимами.
use hds_agent::{projects as agent_projects, settings as agent_settings};
use hds_core::config::{self, Config};
use serde_json::{json, Value};

use crate::agent_session::{self, AgentApi, ApiError};
/// Ответ use case-а вкладки «Агент»: `(статус, content-type, тело)`.
///
/// Тот же тип, что прежний `hds_ui::Reply`: интерфейс переэкспортирует его как
/// `Reply` и сам пишет HTTP/SSE, а тексты и коды остаются здесь (шаг 17 плана).
pub type Reply = (u16, &'static str, String);

/// Имя типа в терминах плана §5.2 — тот же tuple, без отдельной структуры.
pub type ServiceReply = Reply;

/// Сколько последних строк журнала отдаёт панель состояния.
pub const JOURNAL_TAIL: usize = 20;
/// Больше этого журнал не читаем (штатный ротируется при 1 МБ).
const JOURNAL_MAX_BYTES: u64 = 4 * 1024 * 1024;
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

// --- Подмодули (V2-32) -----------------------------------------------------
//
// Файл разрезан на каталог по областям вкладки. Публичные пути прежнего
// `hds_app::agent_service::*` сохранены реэкспортом ниже: `hds-ui/src/agent.rs`
// забирает их глобом, `hds-ui/src/lib.rs` — `ServiceReply`.
mod labels;
mod projects;

pub use labels::{labels_json, labels_merge_json, labels_unmerge_json};
use projects::registry_counts;
pub use projects::{
    available, gate, is_project_id, next_id, project_add_json, project_rm_json, projects_json,
};

/// `GET /api/agent/state?project=<P>`: демон зеркала, журнал, числа реестра.
pub fn state_json(cfg: &Config, project: &str) -> Reply {
    let id = project.trim();
    if id.is_empty() {
        return err(400, "нет параметра project");
    }
    // AG-24: опрос состояния — заодно тик выгрузки простаивающих сессий
    // (`agent.idle_unload_min`). Проект с идущим ходом не выгружается.
    agent_session::global(cfg).reap_idle();
    let Some(p) = agent_projects::get(cfg, id) else {
        return err(404, format!("проект {id} не зарегистрирован"));
    };
    let state_dir = agent_settings::state_dir_for(cfg, id);
    let lock = state_dir.as_ref().map(|d| d.join("sync.lock"));
    let daemon = lock
        .as_ref()
        .map(|l| l.is_file() && !hds_index::watch::lock_is_stale(l))
        .unwrap_or(false);
    let journal = state_dir
        .as_ref()
        .map(|d| tail_lines(&d.join("sync.log"), JOURNAL_TAIL))
        .unwrap_or_default();
    let (files, pending) = registry_counts(cfg, id);
    let history = state_dir
        .as_ref()
        .map(|dir| history_state(cfg, id, dir))
        .unwrap_or_else(|| json!({ "session": Value::Null, "uncleaned": false }));
    let agent = agent_settings::settings(cfg);
    ok(json!({
        "id": p.id,
        "name": p.name,
        "path": p.path,
        "provider": p.provider,
        "model": p.model,
        "enabled": agent.enabled,
        "root": agent.root.as_ref().map(|r| r.display().to_string()),
        "daemon": daemon,
        "lock": lock.as_ref().map(|l| l.display().to_string()),
        "journal": journal,
        "files": files,
        "pending": pending,
        "history": history,
    }))
}

/// Предупреждение о неочищенной истории сессии (AG-32, В-A6-10).
///
/// Сессия берётся из хода в памяти, иначе — последняя на диске. `uncleaned`
/// значит: файлы истории есть и менялись после «Очистить историю». Значения
/// не читаются (I8), поэтому это `warn`: ничего не блокируется и не чистится
/// автоматически.
fn history_state(cfg: &Config, project: &str, state_dir: &Path) -> Value {
    let session = agent_session::global(cfg)
        .state(project)
        .get("session")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| hds_agent::history::latest_session(state_dir).ok());
    let Some(session) = session else {
        return json!({ "session": Value::Null, "uncleaned": false, "hint": "" });
    };
    let uncleaned = hds_agent::history::needs_cleanup(state_dir, &session);
    json!({
        "session": session,
        "uncleaned": uncleaned,
        "hint": if uncleaned {
            "история сессии содержит открытые значения — нажмите «Очистить историю» (TR-6.6)"
        } else {
            ""
        },
    })
}

/// `GET /api/agent/files?project=<P>`: файлы проекта по реестру артефактов.
pub fn files_json(cfg: &Config, project: &str) -> Reply {
    let id = project.trim();
    if id.is_empty() {
        return err(400, "нет параметра project");
    }
    if agent_projects::get(cfg, id).is_none() {
        return err(404, format!("проект {id} не зарегистрирован"));
    }
    let Some(db) = agent_settings::registry_db(cfg, id) else {
        return err(
            400,
            format!("'{id}' не похож на идентификатор проекта (D21)"),
        );
    };
    if !db.is_file() {
        // Проект ещё не зеркалился — пустая таблица, а не ошибка.
        return ok(json!({ "count": 0, "pending": 0, "files": [] }));
    }
    let cached = match agent_session::global(cfg).open_registry(id, &db) {
        Ok(registry) => registry,
        Err(e) => return err(e.status, e.message),
    };
    let registry = cached.lock().unwrap_or_else(|e| e.into_inner());
    let rows = match registry.list() {
        Ok(rows) => rows,
        Err(e) => return err(500, format!("{e}")),
    };
    let pending = registry.list_pending().map(|v| v.len()).unwrap_or(0);
    let files: Vec<Value> = rows
        .iter()
        .map(|a| {
            json!({
                "orig": a.orig_rel,
                "anon": a.anon_rel,
                "kind": a.kind.as_str(),
                "status": a.status.as_str(),
                "ts": a.ts,
            })
        })
        .collect();
    ok(json!({
        "count": rows.len(),
        "pending": pending,
        "files": files,
    }))
}

/// Строковое поле JSON-тела (`{"text": "..."}`); нет поля — пусто.
fn body_str(body: &str, key: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get(key).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

/// `ApiError` вкладки → HTTP-ответ с текстом (§4.8: ошибки 400/403/409/503).
fn api_err(e: ApiError) -> Reply {
    err(e.status, e.message)
}

/// `POST /api/agent/preview` `{project,text}` — что уйдёт модели (TR-5.1).
pub fn preview_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.preview(cfg, &body_str(body, "project"), &body_str(body, "text")) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/label` `{project,value,type?}` — «Скрыть ещё…».
pub fn label_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.label(
        cfg,
        &body_str(body, "project"),
        &body_str(body, "value"),
        &body_str(body, "type"),
    ) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/keep` `{project,value}` — «Не скрывать» (глобальная база).
pub fn keep_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.keep(cfg, &body_str(body, "project"), &body_str(body, "value")) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/attach` `{project,path}` — образ файла проекта или копия
/// вложения в `workspace\_attachments` (TR-5.2).
pub fn attach_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.attach(cfg, &body_str(body, "project"), &body_str(body, "path")) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/message` `{project,text,session?}` — отправить ход.
pub fn message_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    let session = body_str(body, "session");
    let session = session.trim();
    let session = (!session.is_empty()).then_some(session);
    match api.message(
        cfg,
        &body_str(body, "project"),
        &body_str(body, "text"),
        session,
    ) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/abort` `{project}` — прервать текущий ход.
pub fn abort_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.abort(cfg, &body_str(body, "project")) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/stop` `{project}` — мягкая остановка сессии.
pub fn stop_json(cfg: &Config, body: &str) -> Reply {
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.stop(cfg, &body_str(body, "project")) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `POST /api/agent/answer` `{project, ask_id, answer}` — ответ на вопрос
/// агента (`ask_user`, A5.3 §4.3). `ask_id` — номер из события `ask` в ленте.
pub fn answer_json(cfg: &Config, body: &str) -> Reply {
    let value: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return err(400, format!("тело запроса не JSON: {e}")),
    };
    let project = value
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let answer = value.get("answer").and_then(Value::as_str).unwrap_or("");
    // `ask_id` принимаем числом или строкой: страница шлёт число, curl — как удобно.
    let ask_id = value.get("ask_id").and_then(|v| match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    });
    let Some(ask_id) = ask_id else {
        return err(400, "нужно поле ask_id — номер вопроса из ленты");
    };
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    match api.answer(cfg, &project, ask_id, answer) {
        Ok(v) => ok(v),
        Err(e) => api_err(e),
    }
}

/// `ResultsError` → HTTP-ответ вкладки (A5.4): 400 — плохой путь,
/// 404 — нет записи/варианта, 409 — решать нечего, файл занят, конфликт,
/// 500 — сбой ввода-вывода/реестра/воркера.
fn results_err(e: ResultsError) -> Reply {
    match &e {
        ResultsError::BadPath(_) => err(400, e.to_string()),
        ResultsError::NotFound(_)
        | ResultsError::NoVariant(_)
        | ResultsError::NoBackup { .. }
        | ResultsError::NoImage(_) => err(404, e.to_string()),
        ResultsError::WrongStatus { .. }
        | ResultsError::OriginalChanged(_)
        | ResultsError::NothingToDelegate(_)
        | ResultsError::NotApplicable { .. }
        | ResultsError::BadMarker(_)
        | ResultsError::Kind(_) => err(409, e.to_string()),
        // Текст A4: пользователь должен понять, что закрыть и что не потеряно.
        ResultsError::Busy(path) => err(
            409,
            format!(
                "файл занят: закройте {} в Word/Excel и повторите — вариант остался в pending, \
                 статус не изменён",
                path.display()
            ),
        ),
        // AG-23: решение отменено, оригинал возвращён — это не «файл занят»,
        // но и не успех: 500 с текстом (пользователь видит, что вернулось).
        ResultsError::RolledBack { .. } => err(500, e.to_string()),
        ResultsError::Io(..) | ResultsError::Registry(_) | ResultsError::Mirror(_) => {
            err(500, e.to_string())
        }
    }
}

/// Поднять зеркало по конфигу и выполнить действие над ним.
///
/// Воркеры ленивые (`hds_agent::factory`): для «Сравнить» `.md`/`.txt` Python
/// не запускается вообще, для docx поднимается только извлекатель. Второй
/// копии фабрик в UI нет (§5 «Воркер агента»).
fn with_mirror<T>(
    cfg: &Config,
    id: &str,
    action: impl for<'m> FnOnce(&mut Mirror<'m>) -> Result<T, ResultsError>,
) -> Result<T, Reply> {
    let Some(rec) = agent_projects::get(cfg, id) else {
        return Err(err(404, format!("проект {id} не зарегистрирован")));
    };
    let project_path = PathBuf::from(&rec.path);
    if !project_path.is_dir() {
        return Err(err(404, format!("папка проекта не найдена: {}", rec.path)));
    }
    let Some(db) = agent_settings::registry_db(cfg, id) else {
        return Err(err(
            400,
            format!("'{id}' не похож на идентификатор проекта (D21)"),
        ));
    };
    if !db.is_file() {
        return Err(err(
            404,
            format!("проект {id} ещё не зеркалился — запустите hds agent sync"),
        ));
    }
    let cached = agent_session::global(cfg)
        .open_registry(id, &db)
        .map_err(api_err)?;
    let registry = cached.lock().unwrap_or_else(|e| e.into_inner());
    let root = hds_core::config::project_root();
    let mut anonymizer = LazyAnonymizer::new(anonymizer_factory(cfg, &root));
    let mut extractor = LazyExtractor::new(extractor_factory(&root));
    let mut mirror = Mirror::from_config(
        cfg,
        id,
        &project_path,
        &registry,
        &mut anonymizer,
        &mut extractor,
    )
    .map_err(|e| err(500, format!("{e}")))?;
    action(&mut mirror).map_err(results_err)
}

/// Поднять зеркало поверх **общего** воркера анонимизации UI (A5.5).
///
/// `with_mirror` (A5.4) поднимает ленивый `LazyAnonymizer` — для панели меток
/// это дало бы второй Python-процесс на тот же `anonymize.db` (A5.4 §6 п.37).
/// Здесь берётся клиент `AgentApi::client` (один на процесс UI), замок
/// держится только на пересборку образов и проход зеркала.
fn with_client_mirror<T>(
    cfg: &Config,
    id: &str,
    action: impl for<'m> FnOnce(&mut Mirror<'m>) -> Result<T, Reply>,
) -> Result<T, Reply> {
    let Some(rec) = agent_projects::get(cfg, id) else {
        return Err(err(404, format!("проект {id} не зарегистрирован")));
    };
    let project_path = PathBuf::from(&rec.path);
    if !project_path.is_dir() {
        return Err(err(404, format!("папка проекта не найдена: {}", rec.path)));
    }
    let Some(db) = agent_settings::registry_db(cfg, id) else {
        return Err(err(
            400,
            format!("'{id}' не похож на идентификатор проекта (D21)"),
        ));
    };
    if !db.is_file() {
        return Err(err(
            404,
            format!("проект {id} ещё не зеркалился — запустите hds agent sync"),
        ));
    }
    let cached = agent_session::global(cfg)
        .open_registry(id, &db)
        .map_err(api_err)?;
    let registry = cached.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state_dir) = agent_settings::state_dir_for(cfg, id) else {
        return Err(err(503, "agent.root не задан: анонимная зона не настроена"));
    };
    let client = agent_session::global(cfg)
        .client(cfg, &state_dir)
        .map_err(api_err)?;
    let mut guard = client
        .lock()
        .map_err(|_| err(503, "воркер анонимизации занят"))?;
    let root = hds_core::config::project_root();
    let mut extractor = LazyExtractor::new(extractor_factory(&root));
    let mut mirror = Mirror::from_config(
        cfg,
        id,
        &project_path,
        &registry,
        &mut *guard,
        &mut extractor,
    )
    .map_err(|e| err(500, format!("{e}")))?;
    action(&mut mirror)
}

/// `GET /api/agent/pending?project=<P>` — варианты, ждущие решения (TR-7.6).
///
/// Источник — реестр: `list_pending()` (`pending_accept`) плюс
/// `list_by_status(Conflict)`. Для каждого варианта — отчёт валидатора
/// (TR-7.8) и признаки наличия варианта/основания/копий в `_conflicts`.
/// Значения документа сюда не попадают: только пути, статусы и вердикты.
pub fn pending_json(cfg: &Config, project: &str) -> Reply {
    let id = project.trim();
    if id.is_empty() {
        return err(400, "нет параметра project");
    }
    let Some(rec) = agent_projects::get(cfg, id) else {
        return err(404, format!("проект {id} не зарегистрирован"));
    };
    let Some(db) = agent_settings::registry_db(cfg, id) else {
        return err(
            400,
            format!("'{id}' не похож на идентификатор проекта (D21)"),
        );
    };
    if !db.is_file() {
        // Проект ещё не зеркалился — пустой список, а не ошибка (как `files`).
        return ok(json!({ "count": 0, "pending": 0, "conflicts": false, "items": [] }));
    }
    let cached = match agent_session::global(cfg).open_registry(id, &db) {
        Ok(registry) => registry,
        Err(e) => return err(e.status, e.message),
    };
    let registry = cached.lock().unwrap_or_else(|e| e.into_inner());
    let mut rows = match registry.list_pending() {
        Ok(rows) => rows,
        Err(e) => return err(500, format!("{e}")),
    };
    match registry.list_by_status(Status::Conflict) {
        Ok(conflicts) => rows.extend(conflicts),
        Err(e) => return err(500, format!("{e}")),
    }
    rows.sort_by(|a, b| {
        a.ts.total_cmp(&b.ts)
            .then_with(|| a.orig_rel.cmp(&b.orig_rel))
    });
    let project_dir = PathBuf::from(&rec.path);
    let conflicts_root = agent_settings::workspace_dir(cfg, id).map(|w| w.join(CONFLICTS_DIR));
    let has_conflicts = conflicts_root
        .as_ref()
        .map(|dir| {
            fs::read_dir(dir)
                .map(|mut it| it.next().is_some())
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let paths = results::variant_paths(&project_dir, &row.orig_rel);
            let report = hds_agent::validator::Report::read(&paths.pending);
            json!({
                "rel": row.orig_rel,
                "anon_rel": row.anon_rel,
                "kind": row.kind.as_str(),
                "status": row.status.as_str(),
                "ts": row.ts,
                "conflict": row.status == Status::Conflict,
                "variant": paths.pending.is_file(),
                "base": paths.base.is_file(),
                "conflicts": has_conflicts,
                "variant_path": paths.pending.display().to_string(),
                "report": report.map(|r| json!({
                    "verdict": r.verdict.as_str(),
                    "checks": r.checks.len(),
                    "rev": r.rev,
                })),
            })
        })
        .collect();
    ok(json!({
        "count": items.len(),
        "pending": items.len(),
        "conflicts": has_conflicts,
        "items": items,
    }))
}

/// `GET /api/agent/compare?project=<P>&rel=<отн. путь>` — `Mirror::compare`.
pub fn compare_json(cfg: &Config, project: &str, rel: &str) -> Reply {
    let id = project.trim();
    if id.is_empty() {
        return err(400, "нет параметра project");
    }
    let rel = rel.trim();
    if rel.is_empty() {
        return err(400, "нет параметра rel — относительный путь оригинала");
    }
    match with_mirror(cfg, id, |mirror| mirror.compare(rel)) {
        Ok(report) => match serde_json::to_value(&report) {
            Ok(value) => ok(value),
            Err(e) => err(500, format!("сравнение не сериализовано: {e}")),
        },
        Err(reply) => reply,
    }
}

/// Строка решения для ленты: путь и метки, без содержимого документа (I8).
fn decision_notice(decision: Decision, report: &DecisionReport) -> String {
    let action = match decision {
        Decision::Accept => "принято",
        Decision::Reject => "отклонено",
        Decision::Conflict(results::ConflictChoice::Agent) => "конфликт: оставлен вариант агента",
        Decision::Conflict(results::ConflictChoice::New) => "конфликт: взята новая версия",
        Decision::Conflict(results::ConflictChoice::Delegate) => "конфликт: поручено агенту",
    };
    let mut text = format!("решение по «{}»: {action}", report.orig_rel);
    if report.backup.is_some() {
        text.push_str(&format!(
            "; копия прежней версии — {SERVICE_DIR}\\{BACKUP_SUBDIR}"
        ));
    }
    if let Some(copy) = &report.conflict_copy {
        text.push_str(&format!("; правки для переноса — {copy}"));
    }
    text
}

/// `POST /api/agent/decision` `{project, rel, decision, choice?}`.
///
/// Решения A4 не переписываются: ядро — `Mirror::decide`. Коды ответа:
/// 400 (тело/решение/путь), 404 (проект/запись/вариант), 409 (файл занят,
/// решать нечего, конфликт), 503 (зона выключена), 500 (сбой).
pub fn decision_json(cfg: &Config, body: &str) -> Reply {
    let value: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(e) => return err(400, format!("тело запроса не JSON: {e}")),
    };
    let project = value
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let rel = value
        .get("rel")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let action = value
        .get("decision")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let choice = value.get("choice").and_then(Value::as_str);
    if project.is_empty() {
        return err(400, "нужно поле project");
    }
    if rel.is_empty() {
        return err(400, "нужно поле rel — относительный путь оригинала");
    }
    let Some(decision) = Decision::parse(&action, choice) else {
        return err(
            400,
            format!(
                "decision '{action}' не разобрано: accept|reject|conflict \
                 (для conflict — choice agent|new|delegate)"
            ),
        );
    };
    if agent_projects::get(cfg, &project).is_none() {
        return err(404, format!("проект {project} не зарегистрирован"));
    }
    if !agent_settings::settings(cfg).enabled {
        return err(
            503,
            "анонимная зона выключена (agent.enabled: false) — решения недоступны",
        );
    }
    match with_mirror(cfg, &project, |mirror| mirror.decide(&rel, decision)) {
        Ok(report) => {
            // Лента узнаёт о решении так же, как о «Стоп» — событием `notice`.
            agent_session::global(cfg).notice(&project, &decision_notice(decision, &report));
            let mut body = json!({
                "ok": true,
                "decision": decision.as_str(),
                "rel": report.orig_rel,
                "anon": report.anon_rel,
                "status": report.status.as_str(),
                "warnings": report.warnings,
            });
            if let Some(backup) = &report.backup {
                body["backup"] = json!(backup.display().to_string());
            }
            if let Some(copy) = &report.conflict_copy {
                body["conflict_copy"] = json!(copy);
            }
            if let Some(message) = &report.message {
                body["message"] = json!({
                    "kind": message.kind.as_str(),
                    "rel": message.rel,
                    "text": message.text,
                });
            }
            ok(body)
        }
        Err(reply) => reply,
    }
}

/// `GET /api/agent/backups?project=<P>&path=<rel>` — копии прежних версий.
///
/// `path` пустой — все копии проекта (без sha: список не читает содержимое);
/// путь файла — копии именно его, с sha256 (В-A6-4).
pub fn backups_json(cfg: &Config, project: &str, path: &str) -> Reply {
    let id = project.trim();
    if id.is_empty() {
        return err(400, "нет параметра project");
    }
    if agent_projects::get(cfg, id).is_none() {
        return err(404, format!("проект {id} не зарегистрирован"));
    }
    let filter = path.trim().to_string();
    let result = if filter.is_empty() {
        with_mirror(cfg, id, |mirror| mirror.backups(None))
    } else {
        with_mirror(cfg, id, |mirror| mirror.backups(Some(&filter)))
    };
    match result {
        Ok(copies) => ok(json!({
            "count": copies.len(),
            "copies": copies,
        })),
        Err(reply) => reply,
    }
}

/// Тело `{project, path, stamp?}` для restore/rebuild/relink/reveal.
fn action_body(body: &str) -> Result<(String, String, Option<String>), Reply> {
    let value: Value =
        serde_json::from_str(body).map_err(|e| err(400, format!("тело запроса не JSON: {e}")))?;
    let project = value
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let stamp = value
        .get("stamp")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|stamp| !stamp.is_empty())
        .map(str::to_string);
    if project.is_empty() {
        return Err(err(400, "нужно поле project"));
    }
    if path.is_empty() {
        return Err(err(400, "нужно поле path — относительный путь оригинала"));
    }
    Ok((project, path, stamp))
}

/// Отчёт операции «Вернуть»/«Пересоздать образ»/relink для вкладки.
fn result_body(action: &str, report: &DecisionReport) -> Value {
    let mut body = json!({
        "ok": true,
        "action": action,
        "rel": report.orig_rel,
        "anon": report.anon_rel,
        "status": report.status.as_str(),
        "warnings": report.warnings,
    });
    if let Some(stamp) = &report.stamp {
        body["stamp"] = json!(stamp);
    }
    if let Some(sha) = &report.sha256 {
        body["sha256"] = json!(sha);
    }
    if let Some(backup) = &report.backup {
        body["backup"] = json!(backup.display().to_string());
    }
    body
}

/// Общий хвост операций A6.4: `notice` в ленту (путь и статус, без значений).
fn finish_operation(
    cfg: &Config,
    project: &str,
    action: &str,
    outcome: Result<DecisionReport, Reply>,
) -> Reply {
    match outcome {
        Ok(report) => {
            let text = match action {
                "restore" => format!(
                    "файл возвращён из копии: {} · статус {}",
                    report.orig_rel,
                    report.status.as_str()
                ),
                "rebuild" => format!(
                    "образ пересоздан: {} · статус {}",
                    report.orig_rel,
                    report.status.as_str()
                ),
                _ => format!(
                    "запись восстановлена по маркеру: {} · статус {}",
                    report.orig_rel,
                    report.status.as_str()
                ),
            };
            agent_session::global(cfg).notice(project, &text);
            ok(result_body(action, &report))
        }
        Err(reply) => reply,
    }
}

/// `POST /api/agent/restore {project, path, stamp?}` — «Вернуть» (В-A6-4).
pub fn restore_json(cfg: &Config, body: &str) -> Reply {
    let (project, path, stamp) = match action_body(body) {
        Ok(parts) => parts,
        Err(reply) => return reply,
    };
    if agent_projects::get(cfg, &project).is_none() {
        return err(404, format!("проект {project} не зарегистрирован"));
    }
    if !agent_settings::settings(cfg).enabled {
        return err(
            503,
            "анонимная зона выключена (agent.enabled: false) — операции недоступны",
        );
    }
    let outcome = with_mirror(cfg, &project, |mirror| {
        mirror.restore(&path, stamp.as_deref())
    });
    finish_operation(cfg, &project, "restore", outcome)
}

/// `POST /api/agent/rebuild {project, path}` — «Пересоздать образ» (orphan).
pub fn rebuild_json(cfg: &Config, body: &str) -> Reply {
    let (project, path, _) = match action_body(body) {
        Ok(parts) => parts,
        Err(reply) => return reply,
    };
    if agent_projects::get(cfg, &project).is_none() {
        return err(404, format!("проект {project} не зарегистрирован"));
    }
    if !agent_settings::settings(cfg).enabled {
        return err(
            503,
            "анонимная зона выключена (agent.enabled: false) — операции недоступны",
        );
    }
    let outcome = with_mirror(cfg, &project, |mirror| mirror.rebuild(&path));
    finish_operation(cfg, &project, "rebuild", outcome)
}

/// `POST /api/agent/relink {project, path}` — починка записи по маркеру.
///
/// Только по кнопке/команде: в проходе зеркала relink не выполняется (В-A6-5).
pub fn relink_json(cfg: &Config, body: &str) -> Reply {
    let (project, path, _) = match action_body(body) {
        Ok(parts) => parts,
        Err(reply) => return reply,
    };
    if agent_projects::get(cfg, &project).is_none() {
        return err(404, format!("проект {project} не зарегистрирован"));
    }
    if !agent_settings::settings(cfg).enabled {
        return err(
            503,
            "анонимная зона выключена (agent.enabled: false) — операции недоступны",
        );
    }
    let outcome = with_mirror(cfg, &project, |mirror| mirror.relink(&path));
    finish_operation(cfg, &project, "relink", outcome)
}

/// `POST /api/agent/reveal {project, path}` — «Показать в Проводнике» (В-A6-7).
///
/// Отдельное действие с явным согласием в интерфейсе: запускается **только**
/// `explorer.exe /select,<файл>` (выделение в Проводнике), приложения не
/// открываются. Путь обязан быть внутри папки проекта или анонимной зоны —
/// иначе отказ 400.
pub fn reveal_json(cfg: &Config, body: &str) -> Reply {
    let (project, path, _) = match action_body(body) {
        Ok(parts) => parts,
        Err(reply) => return reply,
    };
    let Some(rec) = agent_projects::get(cfg, &project) else {
        return err(404, format!("проект {project} не зарегистрирован"));
    };
    let project_dir = PathBuf::from(&rec.path);
    let workspace = agent_settings::workspace_dir(cfg, &project);
    let target = match reveal_target(&project_dir, workspace.as_deref(), &path) {
        Ok(target) => target,
        Err(reply) => return reply,
    };
    if !target.is_file() {
        return err(404, format!("файл не найден: {}", target.display()));
    }
    #[cfg(windows)]
    {
        match std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", target.display()))
            .spawn()
        {
            Ok(_) => ok(json!({ "ok": true, "path": target.display().to_string() })),
            Err(e) => err(500, format!("Проводник не запустился: {e}")),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        err(409, "«Показать в Проводнике» доступно только в Windows")
    }
}

/// Файл для «Показать в Проводнике»: внутри папки проекта или workspace.
fn reveal_target(
    project_dir: &Path,
    workspace: Option<&Path>,
    path: &str,
) -> Result<PathBuf, Reply> {
    let raw = PathBuf::from(path.trim());
    let target = if raw.is_absolute() {
        raw
    } else {
        // `normalize_rel` отдаёт путь с разделителем платформы: его можно
        // присоединять к папке проекта как относительный `Path`.
        let rel = results::normalize_rel(path).map_err(results_err)?;
        project_dir.join(rel)
    };
    let canonical = canonical_clean(&target);
    let inside_project = canonical.starts_with(canonical_clean(project_dir));
    let inside_workspace = workspace
        .map(|dir| canonical.starts_with(canonical_clean(dir)))
        .unwrap_or(false);
    if !inside_project && !inside_workspace {
        return Err(err(
            400,
            "путь вне папки проекта и анонимной зоны — не показываем",
        ));
    }
    Ok(canonical)
}

/// `GET /api/agent/events?project=<P>&after=<seq>&limit=200` — события без SSE
/// (JSON-фолбэк для тестов, `curl.exe` и страницы без `EventSource`).
pub fn events_json(cfg: &Config, project: &str, after: Option<u64>, limit: Option<usize>) -> Reply {
    // AG-24/AG6-16: поток событий — тоже обращение к вкладке, поэтому тик
    // выгрузки простаивающих сессий делаем и здесь (не только в `/state`).
    agent_session::global(cfg).reap_idle();
    // Проект проверяем мягко: событий могло не быть вовсе — пустой ответ, а не
    // 404. Зона выключена — 503/RU-текст (как у остальных маршрутов вкладки).
    if let Err(e) = agent_projects::get(cfg, project.trim())
        .map(|_| ())
        .ok_or_else(|| ApiError::new(400, "нет параметра project"))
    {
        return api_err(e);
    }
    let api: &'static Arc<AgentApi> = agent_session::global(cfg);
    ok(api.events_json(
        project.trim(),
        after.unwrap_or(0),
        limit.unwrap_or(agent_session::EVENTS_DEFAULT),
    ))
}

// --- Настройки агента (A5.6): провайдер/модель/ключ, фильтр, MCP ----------

/// Пределы числовых настроек панели: вне диапазона — 400, а не тихая подмена.
pub const SETTINGS_MAX_LIVE: u64 = 8;
pub const SETTINGS_MIN_TIMEOUT_SEC: u64 = 10;
pub const SETTINGS_MIN_ASK_SEC: u64 = 30;
pub const SETTINGS_MIN_STALE_SEC: u64 = 30;

/// YAML-литерал строки (одинарные кавычки, `''` — экранирование).
fn yaml_str(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn yaml_bool(value: bool) -> String {
    if value {
        "true".to_string()
    } else {
        "false".to_string()
    }
}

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

/// Имя провайдера — оно же ключ `providers.<name>` в `secrets.json`.
fn check_provider(name: &str) -> Result<(), Reply> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        Err(err(
            400,
            format!("недопустимое имя провайдера {name:?}: буквы, цифры, '-', '_', '.' (до 64)"),
        ))
    }
}

/// Строка без управляющих символов (модель, ключ, команда, адрес API).
fn check_line(field: &str, text: &str, max: usize) -> Result<(), Reply> {
    if text.chars().any(char::is_control) {
        return Err(err(
            400,
            format!("в поле {field} есть управляющие символы или перевод строки"),
        ));
    }
    let len = text.chars().count();
    if len > max {
        return Err(err(
            400,
            format!("поле {field} длиннее {max} символов ({len})"),
        ));
    }
    Ok(())
}

/// Разобранное тело `POST /api/agent/settings`.
#[derive(Debug, Default)]
struct SettingsRequest {
    project: String,
    provider: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    base_url: Option<String>,
    /// Правки `config.yaml`: путь внутри `agent` и готовый YAML-литерал.
    config: Vec<(&'static str, String)>,
    /// Что меняется — для ответа `applied`.
    applied: Vec<String>,
    /// Нужен новый процесс: ключ, провайдер, модель, фильтр, MCP, таймауты.
    reopen: bool,
}

impl SettingsRequest {
    /// Ни одного поля: 400, а не пустая запись.
    fn is_empty(&self) -> bool {
        self.provider.is_none()
            && self.model.is_none()
            && self.api_key.is_none()
            && self.base_url.is_none()
            && self.config.is_empty()
    }
}

/// Разбор тела `POST /api/agent/settings`; все проверки — до записи файлов.
///
/// Своих регулярок нет: только сравнения строк и подсчёт символов (AG-1).
fn settings_request(body: &str) -> Result<SettingsRequest, Reply> {
    let value: Value =
        serde_json::from_str(body).map_err(|e| err(400, format!("тело запроса не JSON: {e}")))?;
    let project = field_str(&value, "project")?.unwrap_or_default();
    if project.is_empty() {
        return Err(err(400, "нужно поле project"));
    }
    let mut request = SettingsRequest {
        project,
        ..SettingsRequest::default()
    };

    if let Some(provider) = field_str(&value, "provider")? {
        check_provider(&provider)?;
        request.provider = Some(provider);
        request.applied.push("provider".to_string());
        request.reopen = true;
    }
    if let Some(model) = field_str(&value, "model")? {
        if model.is_empty() {
            return Err(err(400, "модель не может быть пустой"));
        }
        check_line("model", &model, 200)?;
        request.model = Some(model);
        request.applied.push("model".to_string());
        request.reopen = true;
    }
    if let Some(key) = field_str(&value, "api_key")? {
        if key.is_empty() {
            return Err(err(
                400,
                "пустой ключ: введите значение или не отправляйте поле api_key",
            ));
        }
        check_line("api_key", &key, 4096)?;
        request.api_key = Some(key);
        request.applied.push("api_key".to_string());
        request.reopen = true;
    }
    if let Some(url) = field_str(&value, "base_url")? {
        if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(err(
                400,
                "base_url должен начинаться с http:// или https:// (пусто — база по умолчанию)",
            ));
        }
        check_line("base_url", &url, 500)?;
        request.base_url = Some(url);
        request.applied.push("base_url".to_string());
        request.reopen = true;
    }

    // Общие настройки — в `config.yaml` (TR-8.3). Каждая правка означает новый
    // процесс: план сессии и MCP собираются при открытии шлюза.
    if let Some(flag) = field_bool(&value, "enabled")? {
        request.config.push(("enabled", yaml_bool(flag)));
        request.applied.push("enabled".to_string());
        request.reopen = true;
    }
    if let Some(flag) = field_bool(&value, "preview_outgoing")? {
        request.config.push(("preview_outgoing", yaml_bool(flag)));
        request.applied.push("preview_outgoing".to_string());
    }
    if let Some(flag) = field_bool(&value, "subagents")? {
        request.config.push(("subagents", yaml_bool(flag)));
        request.applied.push("subagents".to_string());
        request.reopen = true;
    }
    if let Some(flag) = field_bool(&value, "egress_log")? {
        request.config.push(("egress_log", yaml_bool(flag)));
        request.applied.push("egress_log".to_string());
        request.reopen = true;
    }
    if let Some(policy) = field_str(&value, "unknown")? {
        let policy = policy.to_ascii_lowercase();
        if !matches!(policy.as_str(), "label" | "block") {
            return Err(err(400, "поле unknown: допустимо 'label' или 'block'"));
        }
        request.config.push(("filter.unknown", yaml_str(&policy)));
        request.applied.push("unknown".to_string());
        request.reopen = true;
    }
    if let Some(root) = field_str(&value, "root")? {
        if root.is_empty() {
            return Err(err(400, "корень зоны не может быть пустым"));
        }
        if !crate::config_edit::looks_abs(&root) {
            return Err(err(400, "корень зоны должен быть абсолютным путём"));
        }
        if !Path::new(&root).is_dir() {
            return Err(err(400, format!("папка зоны не найдена: {root}")));
        }
        request.config.push(("root", yaml_str(&root)));
        request.applied.push("root".to_string());
        request.reopen = true;
    }
    if let Some(n) = field_u64(&value, "max_live_projects", 1, SETTINGS_MAX_LIVE)? {
        request.config.push(("max_live_projects", n.to_string()));
        request.applied.push("max_live_projects".to_string());
        request.reopen = true;
    }
    if let Some(n) = field_u64(
        &value,
        "request_timeout_sec",
        SETTINGS_MIN_TIMEOUT_SEC,
        3600,
    )? {
        request.config.push(("request_timeout_sec", n.to_string()));
        request.applied.push("request_timeout_sec".to_string());
        request.reopen = true;
    }
    if let Some(n) = field_u64(&value, "ask_timeout_sec", SETTINGS_MIN_ASK_SEC, 3600)? {
        request.config.push(("ask_timeout_sec", n.to_string()));
        request.applied.push("ask_timeout_sec".to_string());
        request.reopen = true;
    }
    if let Some(n) = field_u64(
        &value,
        "filter_max_stale_sec",
        SETTINGS_MIN_STALE_SEC,
        86_400,
    )? {
        request.config.push(("filter.max_stale_sec", n.to_string()));
        request.applied.push("filter_max_stale_sec".to_string());
        request.reopen = true;
    }
    if let Some(proxy) = field_str(&value, "proxy")? {
        check_line("proxy", &proxy, 500)?;
        request.config.push(("network.proxy", yaml_str(&proxy)));
        request.applied.push("proxy".to_string());
        request.reopen = true;
    }
    if let Some(flag) = field_bool(&value, "disk_search_enabled")? {
        request
            .config
            .push(("mcp.disk_search.enabled", yaml_bool(flag)));
        request.applied.push("disk_search_enabled".to_string());
        request.reopen = true;
    }
    if let Some(flag) = field_bool(&value, "onec_enabled")? {
        request
            .config
            .push(("mcp.onec_buddy.enabled", yaml_bool(flag)));
        request.applied.push("onec_enabled".to_string());
        request.reopen = true;
    }
    if let Some(command) = field_str(&value, "onec_command")? {
        check_line("onec_command", &command, 500)?;
        request
            .config
            .push(("mcp.onec_buddy.command", yaml_str(&command)));
        request.applied.push("onec_command".to_string());
        request.reopen = true;
    }
    if let Some(flag) = field_bool(&value, "tavily_enabled")? {
        request.config.push(("mcp.tavily.enabled", yaml_bool(flag)));
        request.applied.push("tavily_enabled".to_string());
        request.reopen = true;
    }
    if let Some(command) = field_str(&value, "tavily_command")? {
        check_line("tavily_command", &command, 500)?;
        request
            .config
            .push(("mcp.tavily.command", yaml_str(&command)));
        request.applied.push("tavily_command".to_string());
        request.reopen = true;
    }
    Ok(request)
}

/// Тело панели настроек: проект, ключи (только «задан/нет»), секция `agent:`,
/// живые процессы и пути файлов.
fn settings_body(cfg: &Config, rec: &agent_projects::Project, secrets: &Secrets) -> Value {
    let agent = agent_settings::settings(cfg);
    let provider = if !rec.provider.trim().is_empty() {
        rec.provider.trim().to_string()
    } else {
        secrets
            .project_provider(&rec.id)
            .unwrap_or_else(|| DEFAULT_PROVIDER.to_string())
    };
    let model = if !rec.model.trim().is_empty() {
        rec.model.trim().to_string()
    } else {
        secrets.project_model(&rec.id).unwrap_or_default()
    };
    let providers: Vec<Value> = secrets
        .provider_names()
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "key": { "set": secrets.has_provider_key(name) },
                "base_url": secrets.provider_base_url(name),
            })
        })
        .collect();
    let live: Vec<Value> = agent_session::global(cfg)
        .live()
        .iter()
        .map(|(project, idle)| json!({ "project": project, "idle_sec": idle }))
        .collect();
    json!({
        "project": {
            "id": rec.id,
            "name": rec.name,
            "provider": provider,
            "model": model,
            // Маски значения нет: только признак (В-A5.6-2).
            "key": { "set": secrets.has_provider_key(&provider) },
            "base_url": secrets.provider_base_url(&provider),
        },
        "providers": providers,
        "config": {
            "enabled": agent.enabled,
            "root": agent.root.as_ref().map(|p| p.display().to_string()),
            "preview_outgoing": agent.preview_outgoing,
            "subagents": agent.subagents,
            "unknown": agent.unknown.as_str(),
            "egress_log": agent.egress_log,
            "max_live_projects": agent.max_live_projects,
            "request_timeout_sec": agent.request_timeout_secs,
            "ask_timeout_sec": agent.ask_timeout_secs,
            "filter_max_stale_sec": agent.filter_max_stale_secs,
            "proxy": agent.proxy,
            "disk_search_enabled": agent.disk_search_enabled,
            "onec_enabled": agent.onec_enabled,
            "onec_command": agent.onec_command,
            "tavily_enabled": agent.tavily_enabled,
            "tavily_command": agent.tavily_command,
        },
        "live": live,
        "config_path": config::config_path().display().to_string(),
        "secrets_path": agent_settings::secrets_file(cfg).display().to_string(),
    })
}

/// `GET /api/agent/settings?project=<P>` — панель «Настройки агента».
///
/// Ключи отдаются признаком «задан/нет»; значения не попадают ни в ответ, ни
/// в журналы (TR-8.3, I8).
pub fn settings_json(cfg: &Config, project: &str) -> Reply {
    let id = project.trim();
    if id.is_empty() {
        return err(400, "нет параметра project");
    }
    let Some(rec) = agent_projects::get(cfg, id) else {
        return err(404, format!("проект {id} не зарегистрирован"));
    };
    let secrets = match Secrets::load_or_empty(&agent_settings::secrets_file(cfg)) {
        Ok(secrets) => secrets,
        Err(e) => return err(500, e.to_string()),
    };
    ok(settings_body(cfg, &rec, &secrets))
}

/// `POST /api/agent/settings` `{project, provider?, model?, api_key?, …}`.
///
/// Порядок: проверки → `projects.json` (провайдер и модель проекта) →
/// `secrets.json` (ключ; только этот файл, TR-8.3) → `config.yaml` (общие
/// настройки, редактор сохраняет комментарии) → `unload` шлюза и `notice`.
pub fn settings_save_json(cfg: &Config, body: &str) -> Reply {
    let request = match settings_request(body) {
        Ok(request) => request,
        Err(reply) => return reply,
    };
    if request.is_empty() {
        return err(
            400,
            "нечего менять: укажите provider/model/api_key или настройки agent.*",
        );
    }
    let Some(mut rec) = agent_projects::get(cfg, &request.project) else {
        return err(
            404,
            format!("проект {} не зарегистрирован", request.project),
        );
    };
    let mut changed = false;
    if let Some(provider) = &request.provider {
        if rec.provider != *provider {
            rec.provider = provider.clone();
            changed = true;
        }
    }
    if let Some(model) = &request.model {
        if rec.model != *model {
            rec.model = model.clone();
            changed = true;
        }
    }
    if changed {
        let mut registry = match agent_projects::load(cfg) {
            Ok(registry) => registry,
            Err(e) => return err(500, e),
        };
        registry.upsert(rec.clone());
        if let Err(e) = agent_projects::save(cfg, &registry) {
            return err(500, e);
        }
    }

    let provider_name = rec.provider.trim().to_string();
    let mut secrets = match Secrets::load_or_empty(&agent_settings::secrets_file(cfg)) {
        Ok(secrets) => secrets,
        Err(e) => return err(500, e.to_string()),
    };
    if let Some(key) = &request.api_key {
        secrets.set_provider_key(&provider_name, key);
    }
    if let Some(url) = &request.base_url {
        secrets.set_provider_base_url(&provider_name, url);
    }
    if request.api_key.is_some() || request.base_url.is_some() {
        if let Err(e) = secrets.save() {
            return err(500, format!("ключ не сохранён: {e}"));
        }
    }
    if !request.config.is_empty() {
        let values: Vec<(&str, &str)> = request
            .config
            .iter()
            .map(|(path, literal)| (*path, literal.as_str()))
            .collect();
        if let Err(e) = crate::config_edit::set_agent_values(&values) {
            return err(500, format!("config.yaml: {e}"));
        }
    }

    // Конфиг читаем заново: ответ должен показывать то, что записано на диске.
    let fresh = config::load().unwrap_or_else(|_| cfg.clone());
    let api = agent_session::global(&fresh);
    let unloaded = if request.reopen {
        api.unload(&rec.id)
    } else {
        false
    };
    if request.reopen {
        api.notice(
            &rec.id,
            "настройки применены — следующий ход откроет сессию заново",
        );
    }
    let mut warnings: Vec<String> = Vec::new();
    if request
        .applied
        .iter()
        .any(|field| field == "max_live_projects")
    {
        warnings.push("max_live_projects применится после перезапуска hds ui".to_string());
    }
    let secrets_after =
        Secrets::load_or_empty(&agent_settings::secrets_file(&fresh)).unwrap_or(secrets);
    let mut body = settings_body(&fresh, &rec, &secrets_after);
    if let Some(map) = body.as_object_mut() {
        map.insert("ok".to_string(), json!(true));
        map.insert("applied".to_string(), json!(request.applied));
        map.insert("reopened".to_string(), json!(request.reopen));
        map.insert("unloaded".to_string(), json!(unloaded));
        map.insert("warnings".to_string(), json!(warnings));
    }
    ok(body)
}

/// Разбор тела `POST /api/agent/history/clear`: `(project, session?)`.
///
/// Идентификатор сессии проверяется `hds_agent::history::valid_session_id`
/// (буквы/цифры/`-`/`_`, до 128): он подставляется в путь файлов истории.
fn history_request(body: &str) -> Result<(String, Option<String>), Reply> {
    let value: Value =
        serde_json::from_str(body).map_err(|e| err(400, format!("тело запроса не JSON: {e}")))?;
    let project = field_str(&value, "project")?.unwrap_or_default();
    if project.is_empty() {
        return Err(err(400, "нужно поле project"));
    }
    let session = match value.get("session") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => {
            let id = id.trim();
            if id.is_empty() {
                None
            } else if hds_agent::history::valid_session_id(id) {
                Some(id.to_string())
            } else {
                return Err(err(
                    400,
                    format!("недопустимый идентификатор сессии {id:?}: буквы, цифры, '-' и '_' (до 128)"),
                ));
            }
        }
        Some(_) => return Err(err(400, "поле session должно быть строкой")),
    };
    Ok((project, session))
}

/// Ошибка `run::clear_history` → HTTP-ответ (A5.6).
fn history_err(message: &str) -> Reply {
    if message.contains("недопустимый идентификатор") {
        err(400, message)
    } else if message.contains("не зарегистрирован")
        || message.contains("нет состояния проекта")
        || message.contains("не найден")
        || message.contains("укажите --session")
    {
        err(404, message)
    } else if message.contains("словарь недоступен") || message.contains("воркер анонимизации")
    {
        err(503, message)
    } else {
        err(500, message)
    }
}

/// `POST /api/agent/history/clear` `{project, session?}` — TR-6.6.
///
/// Порядок: если ход идёт — `stop` (не удалось — 409), затем `unload` шлюза
/// (SDK не должен держать файлы сессии), затем `run::clear_history` (тот же
/// путь, что у CLI: словарь фильтра и бэкапы) и `notice` в ленту. В ответе —
/// `{session, files, backups, replaced}` без значений (В-A5.6-4).
pub fn history_clear_json(cfg: &Config, body: &str) -> Reply {
    let (project, session) = match history_request(body) {
        Ok(parts) => parts,
        Err(reply) => return reply,
    };
    let Some(rec) = agent_projects::get(cfg, &project) else {
        return err(404, format!("проект {project} не зарегистрирован"));
    };
    if !agent_settings::settings(cfg).enabled {
        return err(
            503,
            "анонимная зона выключена (agent.enabled: false) — очистка истории недоступна",
        );
    }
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
    let unloaded = api.unload(&rec.id);
    let root = hds_core::config::project_root();
    let (session, outcome) =
        match hds_agent::run::clear_history(cfg, &rec.id, session.as_deref(), &root) {
            Ok(result) => result,
            Err(message) => return history_err(&message),
        };
    let files: Vec<String> = outcome
        .files
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let backups: Vec<String> = outcome
        .backups
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    api.notice(
        &rec.id,
        &format!(
            "история очищена: сессия {session}, файлов {}, замен {}, бэкапов {} — \
             значения в истории заменены метками",
            files.len(),
            outcome.replaced,
            backups.len()
        ),
    );
    ok(json!({
        "ok": true,
        "session": session,
        "files": files,
        "backups": backups,
        "files_count": files.len(),
        "backups_count": backups.len(),
        "replaced": outcome.replaced,
        "unloaded": unloaded,
    }))
}

/// Последние `n` строк файла; нет файла или слишком большой — пусто.
fn tail_lines(path: &Path, n: usize) -> Vec<String> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Vec::new();
    };
    if meta.len() > JOURNAL_MAX_BYTES {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("hds-ui-agent-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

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

    #[test]
    fn tail_lines_returns_last_n() {
        let dir = temp_dir("tail");
        let path = dir.join("sync.log");
        std::fs::write(&path, "a\nb\nc\n").unwrap();
        assert_eq!(tail_lines(&path, 2), vec!["b".to_string(), "c".to_string()]);
        assert_eq!(tail_lines(&path, 10).len(), 3);
        assert!(tail_lines(&dir.join("нет.log"), 5).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A5.4: `ResultsError` → код и текст HTTP-ответа вкладки.
    #[test]
    fn results_errors_map_to_http_codes() {
        let code = |e: ResultsError| {
            let (status, _, body) = results_err(e);
            let parsed: Value = serde_json::from_str(&body).expect("JSON ошибки");
            (status, parsed["error"].as_str().unwrap_or("").to_string())
        };
        assert_eq!(code(ResultsError::NotFound("Письмо.md".into())).0, 404);
        assert_eq!(code(ResultsError::NoVariant("Письмо.md".into())).0, 404);
        assert_eq!(
            code(ResultsError::WrongStatus {
                rel: "Письмо.md".into(),
                status: Status::Accepted,
            })
            .0,
            409
        );
        let (status, message) = code(ResultsError::OriginalChanged("Письмо.md".into()));
        assert_eq!(status, 409);
        assert!(message.contains("оригинал изменился"), "{message}");
        assert!(message.contains("conflict --choice"), "{message}");
        // Занятый файл — текст A4: что закрыть и что не потеряно.
        let (status, message) = code(ResultsError::Busy(PathBuf::from("C:/Проект/Письмо.docx")));
        assert_eq!(status, 409);
        assert!(message.contains("файл занят"), "{message}");
        assert!(message.contains("вариант остался в pending"), "{message}");
        assert!(message.contains("Письмо.docx"), "{message}");
        assert_eq!(code(ResultsError::BadPath("../вне.md".into())).0, 400);
        assert_eq!(
            code(ResultsError::Kind(hds_agent::registry_db::Kind::TextImage)).0,
            409
        );
        assert_eq!(
            code(ResultsError::Io(PathBuf::from("x"), "нет доступа".into())).0,
            500
        );
    }

    /// A5.6: разбор `POST /api/agent/settings` — 400 на всё, что не проходит
    /// проверку до записи файлов.
    #[test]
    fn settings_request_validates_body() {
        let status = |body: &str| match settings_request(body) {
            Ok(_) => 200,
            Err((status, _, _)) => status,
        };
        let ok = settings_request(
            r#"{"project":"P0001","model":"mock-model","api_key":"sk-test-123456",
                "unknown":"block","ask_timeout_sec":601,"egress_log":true}"#,
        )
        .expect("корректное тело");
        assert_eq!(ok.project, "P0001");
        assert_eq!(ok.model.as_deref(), Some("mock-model"));
        assert_eq!(ok.api_key.as_deref(), Some("sk-test-123456"));
        assert!(ok.reopen, "ключ/модель/фильтр — новый процесс");
        assert_eq!(
            ok.config,
            vec![
                ("egress_log", "true".to_string()),
                ("filter.unknown", "'block'".to_string()),
                ("ask_timeout_sec", "601".to_string()),
            ]
        );
        // Только `preview_outgoing` — процесс перезапускать не нужно.
        let quiet =
            settings_request(r#"{"project":"P0001","preview_outgoing":false}"#).expect("корректно");
        assert!(!quiet.reopen);
        assert_eq!(
            quiet.config,
            vec![("preview_outgoing", "false".to_string())]
        );

        assert_eq!(status("не json"), 400);
        assert_eq!(status("{}"), 400);
        assert_eq!(status(r#"{"project":""}"#), 400);
        assert_eq!(status(r#"{"project":7}"#), 400);
        // Тело разбирается, но менять нечего — 400 отдаёт маршрут (`is_empty`).
        assert!(settings_request(r#"{"project":"P0001"}"#)
            .unwrap()
            .is_empty());
        assert_eq!(status(r#"{"project":"P0001","api_key":""}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","api_key":"a\nb"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","model":"  "}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","provider":"../evil"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","unknown":"keep"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","egress_log":"да"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","ask_timeout_sec":5}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","max_live_projects":99}"#), 400);
        assert_eq!(
            status(r#"{"project":"P0001","filter_max_stale_sec":"300"}"#),
            400
        );
        assert_eq!(status(r#"{"project":"P0001","base_url":"ftp://x"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","root":"relative"}"#), 400);
    }

    /// A5.6: разбор `POST /api/agent/history/clear` — 400 на плохую сессию.
    #[test]
    fn history_request_validates_session() {
        let status = |body: &str| match history_request(body) {
            Ok(_) => 200,
            Err((status, _, _)) => status,
        };
        let (project, session) =
            history_request(r#"{"project":"P0001","session":"S-OLD_1"}"#).expect("корректно");
        assert_eq!(project, "P0001");
        assert_eq!(session.as_deref(), Some("S-OLD_1"));
        let (_, session) = history_request(r#"{"project":"P0001","session":"  "}"#).unwrap();
        assert!(session.is_none(), "пустая сессия — последняя");
        let (_, session) = history_request(r#"{"project":"P0001"}"#).unwrap();
        assert!(session.is_none());

        assert_eq!(status("не json"), 400);
        assert_eq!(status("{}"), 400);
        assert_eq!(status(r#"{"project":"P0001","session":"..\\..\\x"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","session":"a/b"}"#), 400);
        assert_eq!(status(r#"{"project":"P0001","session":7}"#), 400);
    }
}
