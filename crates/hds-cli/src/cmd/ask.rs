//! `hds ask` — порт `hds/cli.py::cmd_ask`: RAG-ответ по локальным файлам
//! (поиск + чат-роль).
//!
//! Логика — `hds_app::SearchService` (B-1); лимит — как есть
//! (`LimitPolicy::AsIs`), как и до перевода на сервис.

use hds_app::{LimitPolicy, SearchService};
use hds_search::Answer;

/// `cmd_ask`: печатает `answer` (или JSON `{answer, sources}`); 0 — как Python.
pub fn cmd_ask(question: String, limit: usize, json: bool) -> i32 {
    let ctx = match hds_app::AppContext::new() {
        Ok(c) => std::sync::Arc::new(c),
        Err(e) => {
            eprintln!("конфиг: {}", e.message());
            return 1;
        }
    };
    let svc = SearchService::new(std::sync::Arc::clone(&ctx));
    // Как и в `hds search`: тексты «нет БД» и «нет воркера» у CLI разные.
    let conn = match svc.ctx().connect() {
        Ok(c) => c,
        Err(e) => {
            println!("База данных недоступна: {}", e.message());
            return 1;
        }
    };
    let out = match svc.ask_in_with(&conn, &question, limit, LimitPolicy::AsIs) {
        Ok(a) => a,
        Err(e) => {
            println!("Воркер извлечения/лемматизации: {}", e.message());
            return 1;
        }
    };
    if json {
        println!("{}", render_json(&out));
    } else {
        println!("{}", out.answer);
    }
    0
}

/// JSON-ответ: `{answer, sources[]}` (pretty, как раньше).
pub fn render_json(out: &Answer) -> String {
    serde_json::to_string_pretty(&out.to_json()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hds_search::SearchResult;

    fn source(path: &str) -> SearchResult {
        SearchResult {
            path: path.to_string(),
            ext: "md".into(),
            kind: "text".into(),
            page: None,
            t_start: None,
            t_end: None,
            text: "текст".into(),
            snippet: "сниппет".into(),
            score: 0.5,
        }
    }

    /// `--json` остаётся `{answer, sources[]}` с путями источников.
    #[test]
    fn json_has_answer_and_sources() {
        let out = Answer {
            answer: "ответ".into(),
            sources: vec![source("D:/docs/a.md")],
        };
        let parsed: serde_json::Value = serde_json::from_str(&render_json(&out)).expect("json");
        assert_eq!(parsed["answer"], "ответ");
        assert_eq!(parsed["sources"][0]["path"], "D:/docs/a.md");
    }

    /// Без источников — пустой массив (формат не менялся).
    #[test]
    fn empty_sources_render_as_empty_array() {
        let out = Answer {
            answer: "пусто".into(),
            sources: Vec::new(),
        };
        let parsed: serde_json::Value = serde_json::from_str(&render_json(&out)).expect("json");
        assert_eq!(parsed["sources"].as_array().map(Vec::len), Some(0));
    }
}
