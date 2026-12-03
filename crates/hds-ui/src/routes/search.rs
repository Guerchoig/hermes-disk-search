//! `/api/search` и `/api/ask` — тонкие обёртки над `hds_app::SearchService`.
//!
//! Логики здесь нет: разбор `kinds`, диапазон `limit`, открытие БД, эмбеддинги,
//! sidecar и фильтр проектов — в сервисе (`ARCHITECTURE_REFACTOR_PLAN.md` §2.3,
//! паттерн 1). Маршрут только рендерит результат в JSON UI.

use hds_app::SearchService;
use serde_json::{json, Value};

/// Сколько фрагментов идёт в контекст RAG по умолчанию (`/api/ask` без параметра).
pub const ASK_LIMIT: usize = 8;

/// `GET /api/search?q=&limit=&kinds=` → массив результатов.
///
/// В каждом элементе те же поля, что у словаря `search()`, плюс `location`
/// (путь + страница/таймкод) — как отдавал UI до выноса логики.
/// `projects` уже внутри сервиса: `None` — без фильтра, `Some(&[])` — ничего.
pub fn search_json(svc: &SearchService, query: &str, limit: i64, kinds: &str) -> Value {
    let kinds_v = hds_app::parse_kinds(kinds);
    let lim = limit.max(0) as usize;
    match svc.search(query, lim, kinds_v.as_deref()) {
        Ok(res) => Value::Array(
            res.iter()
                .map(|r| {
                    let mut v = r.to_json();
                    v["location"] = json!(r.location());
                    v
                })
                .collect(),
        ),
        Err(e) => json!({ "error": e.message() }),
    }
}

/// `GET /api/ask?q=` → `{answer, sources[]}`.
pub fn ask_json(svc: &SearchService, question: &str) -> Value {
    match svc.ask(question, ASK_LIMIT) {
        Ok(a) => a.to_json(),
        Err(e) => json!({ "error": e.message() }),
    }
}
