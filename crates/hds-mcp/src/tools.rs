//! MCP-инструменты disk-search — порт `hds/mcp_server.py`: поиск, RAG, статус,
//! индексация. Возвращают готовые строки (как Python-инструменты).
//!
//! Индексация — через [`hds_app::IndexService`] (шаг 16 плана): своего флага
//! «идёт», своего `connect`/`connect_ro` и своего запуска sidecar здесь больше
//! нет; тексты ответов инструментов прежние.

use hds_app::{parse_kinds, IndexService, ReindexError, SearchService, StartOutcome};
use hds_core::access::AuthCtx;
use hds_core::config::project_root;

/// Сервис индексации на процессном контексте (шаг 16 плана).
///
/// Контекст тот же, что у поиска (`hds_app::app_context`): один на процесс и
/// пересобирается при изменении `config.yaml`.
fn index_service() -> Result<IndexService, String> {
    hds_app::app_context().map(IndexService::new)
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
    let lim = hds_app::clamp_limit(limit.max(1) as usize);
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
    let capped = res.len() >= lim && res.len() < hds_app::MAX_LIMIT;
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
    let lim = hds_app::clamp_limit(limit.max(1) as usize);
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
    let svc = match index_service() {
        Ok(s) => s,
        Err(e) => return format!("Ошибка конфигурации: {e}"),
    };
    let snap = match svc.snapshot() {
        Ok(s) => s,
        Err(e) => return format!("База данных недоступна: {}", e.message()),
    };
    let mut lines = vec![format!(
        "Индексация сейчас: {}",
        if snap.running {
            "идёт"
        } else {
            "не запущена"
        }
    )];
    // прогресс — из heartbeat-файла (кросс-процессный; в Python — in-process reporter)
    if let Some(v) = snap.heartbeat.as_ref() {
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
    let st = &snap.stats;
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
    let svc = match index_service() {
        Ok(s) => s,
        Err(e) => return format!("Ошибка конфигурации: {e}"),
    };
    match svc.project_status(project) {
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
        Err(e) => {
            let prefix = match &e {
                hds_app::ProjectStatusError::Db(_) => "База данных недоступна",
                hds_app::ProjectStatusError::Query(_) => "Ошибка чтения индекса",
            };
            format!("{prefix}: {}", e.message())
        }
    }
}

/// Инструмент `start_indexing` (фоновая индексация корней из конфига).
///
/// Прогон идёт в потоке этого процесса, а не демоном `hds watch` — как раньше.
pub fn start_indexing(full: bool) -> String {
    let svc = match index_service() {
        Ok(s) => s,
        Err(e) => return format!("Ошибка конфигурации: {e}"),
    };
    match svc.start(full) {
        Ok(StartOutcome::AlreadyRunning) => {
            "Индексация уже идёт. Проверьте инструментом index_status.".to_string()
        }
        Ok(StartOutcome::Started) => format!(
            "Фоновая индексация запущена ({}). Прогресс — через index_status. Остановка — \
             инструментом stop_indexing.",
            if full {
                "полная"
            } else {
                "инкрементальная"
            }
        ),
        Err(e) => format!("Ошибка запуска индексации: {}", e.message()),
    }
}

/// Инструмент `stop_indexing` (создать `index.stop`).
///
/// Остановка не должна зависеть от конфига: если процессный контекст не
/// собрался (битый `config.yaml`), файл-сигнал ставим напрямую.
pub fn stop_indexing() -> String {
    match index_service() {
        Ok(svc) => {
            let _ = svc.stop();
        }
        Err(_) => {
            let _ = std::fs::write(project_root().join("index.stop"), b"");
        }
    }
    "Сигнал остановки отправлен. Индексатор завершит текущий файл и остановится; \
     проверьте завершение через index_status."
        .to_string()
}

/// Инструмент `reindex_path` (переиндексация файла/папки).
pub fn reindex_path(path: &str) -> String {
    let svc = match index_service() {
        Ok(s) => s,
        Err(e) => return format!("Ошибка конфигурации: {e}"),
    };
    match svc.reindex_path(path) {
        Ok(out) => format!("Переиндексация {}: {}", out.path.display(), out.counters),
        Err(ReindexError::Db(e)) => format!("База данных недоступна: {}", e.message()),
        Err(ReindexError::Worker(e)) => format!("Воркер извлечения/лемматизации: {}", e.message()),
        Err(ReindexError::Run {
            path: failed,
            error,
        }) => format!(
            "Ошибка переиндексации {}: {}",
            failed.display(),
            error.message()
        ),
    }
}
