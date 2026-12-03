//! MCP-инструменты disk-search — порт `hds/mcp_server.py`: поиск, RAG, статус,
//! индексация. Возвращают готовые строки (как Python-инструменты).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use hds_app::{parse_kinds, SearchService};
use hds_core::access::AuthCtx;
use hds_core::config::{self, db_abs_path, dig, load, project_root, Config};
use hds_core::db;
use hds_index::heartbeat::{self, HeartbeatFile};
use hds_index::{Embedder, RunIndexArgs, Sidecar};

/// Запущена ли фоновая индексация этим процессом MCP (порт `_idx_state["running"]`).
static INDEXING: AtomicBool = AtomicBool::new(false);

/// Подключение к БД **писателя** (порт `_conn`; `reindex_path`/`run_indexing`).
fn connect(cfg: &Config) -> Result<rusqlite::Connection, String> {
    let dim = dig(cfg, "embedding.dim")
        .and_then(|v| v.as_i64())
        .unwrap_or(1024);
    let opts = db::DbOptions {
        busy_timeout_ms: config::db_busy_timeout_ms(cfg),
        journal_mode: config::db_journal_mode(cfg),
    };
    db::open_rw(&db_abs_path(cfg), dim, &opts).map_err(|e| e.message())
}

/// Подключение к БД **читателя**: при `db.read_only_conns` (server-дефолт) —
/// read-only соединение без DDL; иначе прежнее rw-поведение (desktop, M4 T1).
/// Читатели: `search_local_files`, `ask_my_files`, `index_status`.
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

/// Запустить Python-воркер (лемматизация/извлечение) — как `build_sidecar` в CLI.
/// Для пакетных операций (индексация/переиндексация): отдельный процесс,
/// владелец глушит его после работы.
fn sidecar(root: &Path) -> Result<Sidecar, String> {
    let py = hds_extract::discover_python(root)
        .ok_or_else(|| format!("не найден интерпретатор воркера в {}", root.display()))?;
    Sidecar::spawn(&py, root, false).map_err(|e| e.message())
}

/// Сервис поиска/RAG с фильтром проектов токена (шаг 5 плана).
///
/// Контекст — процессный (`hds_app::app_context`): sidecar-воркер один на
/// процесс и переиспользуется между вызовами (раньше это делал статический
/// `SIDECAR` здесь). Фильтр проектов накладывается копией контекста, поэтому
/// воркер остаётся общим.
fn service(projects: Option<Vec<String>>) -> Result<SearchService, String> {
    hds_app::search_service(projects)
}

/// Инструмент `search_local_files` (ГЛАВНЫЙ — «найди на этом компе/диске…»).
///
/// `auth` (M1 T4): фильтр проектов из токена (`None` = без фильтра).
/// `scope` — маршрут (TR-4.4): на маршруте агента выдача дополняется
/// предупреждением об отставании индекса по проекту (TR-4.7) и не упоминает
/// `ask_my_files`, которого там нет.
pub fn search_local_files(
    auth: Option<&AuthCtx>,
    scope: &crate::scope::Scope,
    query: &str,
    limit: i64,
    kinds: &str,
) -> String {
    let svc = match service(crate::auth::project_filter(auth)) {
        Ok(s) => s,
        Err(e) => return format!("Ошибка конфигурации: {e}"),
    };
    let conn = match svc.ctx().connect() {
        Ok(c) => c,
        Err(e) => return format!("База данных недоступна: {}", e.message()),
    };
    let kinds_v = parse_kinds(kinds);
    let lim = limit.clamp(1, 30) as usize;
    let res = match svc.search_in(&conn, query, lim, kinds_v.as_deref()) {
        Ok(r) => r,
        Err(e) => return format!("Воркер извлечения/лемматизации: {}", e.message()),
    };
    // TR-4.7: предупреждение об отставании индекса — только на маршруте агента:
    // агент не должен считать выдачу полной, пока часть образов в очереди.
    let lag = match scope.agent_project.as_deref() {
        Some(project) => hds_app::lag_note(&conn, &svc.ctx().cfg, project),
        None => String::new(),
    };
    if res.is_empty() {
        return format!(
            "Ничего не найдено по запросу: {query}. Если ожидаете файлы — уточните запрос \
             или проверьте состояние индекса инструментом index_status.{lag}"
        );
    }
    // Выдача упёрлась в лимит → это заведомо не весь результат: подсказываем
    // повторить поиск шире, иначе модель выдаёт первые N фрагментов за полный ответ.
    let capped = res.len() as i64 >= limit.clamp(1, 30) && res.len() < 30;
    let next = if scope.is_agent() {
        // На маршруте агента локальной генерации нет: ответ синтезирует модель.
        " Ответ синтезируйте сами по фрагментам и укажите путь файла и страницу."
    } else {
        " Для готового ответа используй инструмент ask_my_files."
    };
    format!(
        "Найдено {} фрагментов:\n\n{}\n\nОтвечая пользователю, приводи пути файлов и номера \
         источников [N]. Одна выдача — это фрагменты, а не список файлов: на обзорные вопросы \
         («какие есть…», «есть ли ещё…») повтори поиск другими формулировками и с другими \
         kinds и объедини результаты.{} {next}{lag}",
        res.len(),
        hds_app::format_results(&res),
        if capped {
            " Выдача упёрлась в limit — увеличьте его (до 30) и/или сделайте ещё запросы."
        } else {
            ""
        }
    )
}

/// Инструмент `ask_my_files` (RAG-ответ по содержимому файлов).
///
/// `limit` — глубина выборки фрагментов, попадающих в контекст ответа. Обзорные
/// вопросы («какие есть ТЗ/проекты/документы») требуют больше контекста, чем
/// точечные: при 8 фрагментах модель объявляет полным очевидно неполный ответ.
/// `auth` (M1 T4): фильтр проектов из токена (`None` = без фильтра).
pub fn ask_my_files(auth: Option<&AuthCtx>, question: &str, limit: i64) -> String {
    let svc = match service(crate::auth::project_filter(auth)) {
        Ok(s) => s,
        Err(e) => return format!("Ошибка конфигурации: {e}"),
    };
    let conn = match svc.ctx().connect() {
        Ok(c) => c,
        Err(e) => return format!("База данных недоступна: {}", e.message()),
    };
    let lim = limit.clamp(1, 30) as usize;
    let out = match svc.ask_in(&conn, question, lim) {
        Ok(a) => a,
        Err(e) => return format!("Воркер извлечения/лемматизации: {}", e.message()),
    };
    let src = out
        .sources
        .iter()
        .enumerate()
        .map(|(i, r)| {
            format!(
                "[{}] {}",
                i + 1,
                hds_search::format_location(&r.path, r.page, r.t_start)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{}\n\nИсточники:\n{}",
        out.answer,
        if src.is_empty() {
            "(нет)"
        } else {
            src.as_str()
        }
    )
}

/// Инструмент `index_status` (состояние индекса).
pub fn index_status() -> String {
    let cfg = match load() {
        Ok(c) => c,
        Err(e) => return format!("Ошибка конфигурации: {}", e.message()),
    };
    let conn = match connect_ro(&cfg) {
        Ok(c) => c,
        Err(e) => return format!("База данных недоступна: {e}"),
    };
    let st = db::stats(&conn).unwrap_or_default();
    let hb = HeartbeatFile::new(&project_root());
    let running = INDEXING.load(Ordering::Relaxed) || heartbeat::index_running(&hb, 30.0);
    let mut lines = vec![format!(
        "Индексация сейчас: {}",
        if running {
            "идёт"
        } else {
            "не запущена"
        }
    )];
    // прогресс — из heartbeat-файла (кросс-процессный; в Python — in-process reporter)
    if let Some(v) = hb.read() {
        let seen = v.get("seen").and_then(|x| x.as_u64());
        let processed = v.get("processed").and_then(|x| x.as_u64());
        let errors = v.get("errors").and_then(|x| x.as_u64());
        if seen.is_some() || processed.is_some() {
            lines.push(format!(
                "Прогресс: просмотрено {}, обработано {}, ошибок {}",
                seen.unwrap_or(0),
                processed.unwrap_or(0),
                errors.unwrap_or(0)
            ));
        }
        if let Some(p) = v.get("path").and_then(|x| x.as_str()) {
            let phase = v.get("phase").and_then(|x| x.as_str()).unwrap_or("");
            lines.push(format!("Сейчас: {p} ({phase})"));
        }
    }
    lines.push(format!(
        "Файлы по типам: {}",
        st.by_kind
            .iter()
            .map(|(k, n)| format!("{}={}", k.clone().unwrap_or_else(|| "?".into()), n))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    lines.push(format!(
        "По статусам: {}",
        st.by_status
            .iter()
            .map(|(k, n)| format!("{}={}", k.clone().unwrap_or_default(), n))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    lines.push(format!("Чанков: {}", st.chunks));
    if !st.errors.is_empty() {
        lines.push(format!(
            "Примеры ошибок: {}",
            st.errors
                .iter()
                .take(5)
                .map(|(p, _)| p.clone())
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    lines.join("\n")
}

/// Инструмент `index_status` на маршруте агента — **по проекту** (TR-4.7 п.2).
///
/// Отвечает теми же полями, что требует план: всего образов, проиндексировано,
/// в очереди, ошибки и признак первичного построения. Формат — JSON: агент
/// читает его как данные, а не как текст для человека.
pub fn index_status_for(project: &str) -> String {
    let cfg = match load() {
        Ok(c) => c,
        Err(e) => return format!("Ошибка конфигурации: {}", e.message()),
    };
    let conn = match connect_ro(&cfg) {
        Ok(c) => c,
        Err(e) => return format!("База данных недоступна: {e}"),
    };
    match hds_index::lag::project_lag(&conn, &cfg, project) {
        Ok(lag) => serde_json::to_string_pretty(&serde_json::json!({
            "project": lag.project,
            "total": lag.total,
            "done": lag.done,
            "pending": lag.pending,
            "errors": lag.errors,
            "building": lag.building,
            "pending_paths": lag.pending_paths,
            "error_paths": lag.error_paths,
        }))
        .unwrap_or_else(|e| format!("Ошибка сериализации: {e}")),
        Err(e) => format!("Ошибка чтения индекса: {}", e.message()),
    }
}

/// Инструмент `start_indexing` (фоновая индексация корней из конфига).
pub fn start_indexing(full: bool) -> String {
    let hb = HeartbeatFile::new(&project_root());
    if INDEXING.load(Ordering::Relaxed) || heartbeat::index_running(&hb, 30.0) {
        return "Индексация уже идёт. Проверьте инструментом index_status.".to_string();
    }
    INDEXING.store(true, Ordering::Relaxed);
    std::thread::spawn(move || {
        let _ = run_indexing(full);
        INDEXING.store(false, Ordering::Relaxed);
    });
    format!(
        "Фоновая индексация запущена ({}). Прогресс — через index_status. Остановка — \
         инструментом stop_indexing.",
        if full {
            "полная"
        } else {
            "инкрементальная"
        }
    )
}

/// Инструмент `stop_indexing` (создать `index.stop`).
pub fn stop_indexing() -> String {
    let stop = project_root().join("index.stop");
    let _ = std::fs::write(&stop, b"");
    "Сигнал остановки отправлен. Индексатор завершит текущий файл и остановится; \
     проверьте завершение через index_status."
        .to_string()
}

/// Инструмент `reindex_path` (переиндексация файла/папки).
pub fn reindex_path(path: &str) -> String {
    let cfg = match load() {
        Ok(c) => c,
        Err(e) => return format!("Ошибка конфигурации: {}", e.message()),
    };
    let conn = match connect(&cfg) {
        Ok(c) => c,
        Err(e) => return format!("База данных недоступна: {e}"),
    };
    let emb = Embedder::from_config(&cfg);
    let root = project_root();
    let side = match sidecar(&root) {
        Ok(s) => s,
        Err(e) => return format!("Воркер извлечения/лемматизации: {e}"),
    };
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| Path::new(path).to_path_buf());
    let args = RunIndexArgs {
        single_paths: Some(vec![abs.clone()]),
        full: true,
        prune: false,
        quiet: true,
        ..RunIndexArgs::default()
    };
    let res = hds_index::pipeline::run_index(&conn, &cfg, &emb, &side, &side, &args);
    side.shutdown();
    match res {
        Ok(counters) => format!("Переиндексация {}: {}", abs.display(), counters),
        Err(e) => format!("Ошибка переиндексации {}: {}", abs.display(), e.message()),
    }
}

/// Фоновый прогон `run_index` (для `start_indexing`).
fn run_indexing(full: bool) -> Result<(), String> {
    let cfg = load().map_err(|e| e.message())?;
    let conn = connect(&cfg)?;
    let emb = Embedder::from_config(&cfg);
    let root = project_root();
    let side = sidecar(&root)?;
    let stop = root.join("index.stop");
    if stop.exists() {
        let _ = std::fs::remove_file(&stop); // leftover от прошлой остановки
    }
    let args = RunIndexArgs {
        full,
        prune: true,
        quiet: true,
        ..RunIndexArgs::default()
    };
    let r = hds_index::pipeline::run_index(&conn, &cfg, &emb, &side, &side, &args);
    side.shutdown();
    r.map(|_| ()).map_err(|e| e.message())
}
