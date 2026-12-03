//! `hds search` — порт `hds/cli.py::cmd_search`: гибридный поиск (FTS+vec+CLIP).
//!
//! Логика — `hds_app::SearchService` (B-1): CLI не собирает конфиг, БД и
//! Python-воркер само. Лимит передаётся **как есть** (`LimitPolicy::AsIs`):
//! `hds search --limit 100` исторически возвращал 100, контракт `1..=30` —
//! у инструментов UI/MCP. Формат вывода — как Python (`[N] location (score)` +
//! сниппет), коды выхода прежние.

use hds_app::{LimitPolicy, SearchService};
use hds_search::SearchResult;

/// Предел сниппета в текстовом выводе (прежнее зашитое значение `cmd_search`).
const SNIPPET_CHARS: usize = 600;

/// `cmd_search`: 0 — успех (в т.ч. когда ничего не найдено — как Python: 1);
/// возвращает 1 при пустой выдаче, 1 при ошибке конфигурации/воркера.
pub fn cmd_search(query: String, kinds: Option<String>, limit: usize, json: bool) -> i32 {
    let ctx = match hds_app::AppContext::new() {
        Ok(c) => std::sync::Arc::new(c),
        Err(e) => {
            eprintln!("конфиг: {}", e.message());
            return 1;
        }
    };
    let svc = SearchService::new(std::sync::Arc::clone(&ctx));
    // Соединение открываем отдельно: у CLI разные тексты для «нет БД» и «нет
    // воркера», а сервис возвращает обе ошибки одним типом.
    let conn = match svc.ctx().connect() {
        Ok(c) => c,
        Err(e) => {
            println!("База данных недоступна: {}", e.message());
            return 1;
        }
    };
    let kinds_v = kinds.and_then(|k| hds_app::parse_kinds(&k));
    let kinds_slice = kinds_v.as_deref().filter(|k| !k.is_empty());
    let res = match svc.search_in_with(&conn, &query, limit, kinds_slice, LimitPolicy::AsIs) {
        Ok(r) => r,
        Err(e) => {
            println!("Воркер извлечения/лемматизации: {}", e.message());
            return 1;
        }
    };

    if json {
        println!("{}", render_json(&res));
        return 0;
    }
    if res.is_empty() {
        println!("Ничего не найдено.");
        return 1;
    }
    println!("{}", render_text(&res));
    0
}

/// Текстовая выдача — дословно прежний формат: блоки `\n[N] location  (score X)`
/// и строка сниппета с отступом; печать — `println!` вокруг целого текста.
pub fn render_text(results: &[SearchResult]) -> String {
    results
        .iter()
        .enumerate()
        .map(|(i, r)| {
            format!(
                "\n[{}] {}  (score {:.4})\n    {}",
                i + 1,
                r.location(),
                r.score,
                snippet(r)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// JSON-выдача: массив результатов (как Python `--json`).
pub fn render_json(results: &[SearchResult]) -> String {
    let arr: Vec<serde_json::Value> = results.iter().map(|r| r.to_json()).collect();
    serde_json::to_string_pretty(&serde_json::Value::Array(arr)).unwrap_or_default()
}

/// Сниппет для одной строки: переводы строк схлопнуты, длина ограничена.
fn snippet(r: &SearchResult) -> String {
    r.snippet
        .replace('\n', " ")
        .chars()
        .take(SNIPPET_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(path: &str, score: f64, snippet: &str) -> SearchResult {
        SearchResult {
            path: path.to_string(),
            ext: "md".into(),
            kind: "text".into(),
            page: None,
            t_start: None,
            t_end: None,
            text: "полный текст".into(),
            snippet: snippet.to_string(),
            score,
        }
    }

    /// Формат не изменился: пустая строка перед блоком, две шпации перед
    /// `(score)`, четыре пробела в отступе сниппета, пустая строка между блоками.
    #[test]
    fn text_format_matches_legacy() {
        let text = render_text(&[
            sample("D:/docs/a.md", 0.5, "первая\nстрока"),
            sample("D:/docs/b.pdf", 0.25, "вторая"),
        ]);
        assert_eq!(
            text,
            "\n[1] D:/docs/a.md  (score 0.5000)\n    первая строка\
             \n\n[2] D:/docs/b.pdf  (score 0.2500)\n    вторая"
        );
    }

    /// Сниппет схлопывается в одну строку и обрезается до 600 символов.
    #[test]
    fn snippet_is_flattened_and_truncated() {
        let long = format!("{}\n{}", "x".repeat(300), "y".repeat(400));
        let text = render_text(&[sample("D:/c.txt", 1.0, &long)]);
        let line = text.lines().last().expect("сниппет");
        assert_eq!(line.trim_start().chars().count(), SNIPPET_CHARS);
        assert!(!line.contains('\n'));
    }

    /// `--json` — массив результатов с путём и счётом (как раньше).
    #[test]
    fn json_is_array_of_results() {
        let json = render_json(&[sample("D:/docs/a.md", 0.5, "s")]);
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(parsed.as_array().map(Vec::len), Some(1));
        assert_eq!(parsed[0]["path"], "D:/docs/a.md");
        assert_eq!(parsed[0]["score"], 0.5);
    }

    /// Пустая выдача — пустой массив в JSON (код возврата решает `cmd_search`).
    #[test]
    fn empty_results_render_empty_json_array() {
        assert_eq!(render_json(&[]).replace(['\n', ' '], ""), "[]");
        assert!(render_text(&[]).is_empty());
    }
}
