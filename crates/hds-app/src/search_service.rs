//! `SearchService` — единая логика поиска и RAG (`ARCHITECTURE_REFACTOR_PLAN.md`
//! §2.3, паттерн 1).
//!
//! Раньше `search`/`ask` были написаны трижды: в `hds-ui` (`search_json`,
//! `ask_json`), в `hds-mcp` (`search_local_files`, `ask_my_files`) и в
//! `hds-cli`. Здесь одна реализация: конфиг, соединение, эмбеддинги, sidecar и
//! фильтр проектов берутся из [`AppContext`], а интерфейсы только рендерят
//! результат в свой формат (JSON для UI, текст для MCP, таблица для CLI).

use std::sync::Arc;

use hds_core::error::Result;
use hds_search::{Answer, SearchResult};
use rusqlite::Connection;

use crate::context::AppContext;

/// Верхняя граница `limit` во всех интерфейсах (контракт инструментов MCP).
pub const MAX_LIMIT: usize = 30;

/// Сервис поиска и RAG поверх [`AppContext`].
pub struct SearchService {
    ctx: Arc<AppContext>,
}

impl SearchService {
    /// Сервис поверх готового контекста (контекст делят все сервисы процесса).
    pub fn new(ctx: Arc<AppContext>) -> Self {
        SearchService { ctx }
    }

    /// Контекст, из которого собран сервис (нужен соседним сервисам).
    pub fn ctx(&self) -> &AppContext {
        &self.ctx
    }

    /// Гибридный поиск (FTS + векторы + CLIP) — порт `hds/search.py::search`.
    ///
    /// `limit` приводится к диапазону `1..=MAX_LIMIT`; `kinds` — фильтр видов
    /// (`None` — без фильтра). Ошибки — только инфраструктурные (нет БД, нет
    /// воркера): пустая выдача — это `Ok(vec![])`, как в интерфейсах.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        kinds: Option<&[String]>,
    ) -> Result<Vec<SearchResult>> {
        self.search_with(query, limit, kinds, LimitPolicy::Clamp)
    }

    /// То же с явной политикой лимита (CLI передаёт `--limit` как есть).
    pub fn search_with(
        &self,
        query: &str,
        limit: usize,
        kinds: Option<&[String]>,
        policy: LimitPolicy,
    ) -> Result<Vec<SearchResult>> {
        let conn = self.ctx.connect()?;
        self.search_in_with(&conn, query, limit, kinds, policy)
    }

    /// То же по уже открытому соединению (когда вызывающему нужна та же БД для
    /// дополнительных запросов, например предупреждения об отставании индекса).
    pub fn search_in(
        &self,
        conn: &Connection,
        query: &str,
        limit: usize,
        kinds: Option<&[String]>,
    ) -> Result<Vec<SearchResult>> {
        self.search_in_with(conn, query, limit, kinds, LimitPolicy::Clamp)
    }

    /// Поиск по открытому соединению с политикой лимита.
    ///
    /// `AsIs` нужен CLI: `hds search --limit 100` исторически возвращал 100
    /// фрагментов, а контракт инструментов (UI/MCP) — `1..=MAX_LIMIT`.
    pub fn search_in_with(
        &self,
        conn: &Connection,
        query: &str,
        limit: usize,
        kinds: Option<&[String]>,
        policy: LimitPolicy,
    ) -> Result<Vec<SearchResult>> {
        let side = self.ctx.sidecar()?;
        Ok(hds_search::search(
            conn,
            Some(&self.ctx.embedder),
            side.worker(),
            &self.ctx.cfg,
            query,
            kinds,
            self.ctx.project_filter(),
            policy.apply(limit),
        ))
    }

    /// RAG-ответ по содержимому файлов (поиск → контекст → чат-роль).
    pub fn ask(&self, question: &str, limit: usize) -> Result<Answer> {
        self.ask_with(question, limit, LimitPolicy::Clamp)
    }

    /// То же с явной политикой лимита.
    pub fn ask_with(&self, question: &str, limit: usize, policy: LimitPolicy) -> Result<Answer> {
        let conn = self.ctx.connect()?;
        self.ask_in_with(&conn, question, limit, policy)
    }

    /// То же по уже открытому соединению.
    pub fn ask_in(&self, conn: &Connection, question: &str, limit: usize) -> Result<Answer> {
        self.ask_in_with(conn, question, limit, LimitPolicy::Clamp)
    }

    /// RAG-ответ по открытому соединению с политикой лимита.
    pub fn ask_in_with(
        &self,
        conn: &Connection,
        question: &str,
        limit: usize,
        policy: LimitPolicy,
    ) -> Result<Answer> {
        let side = self.ctx.sidecar()?;
        Ok(hds_search::ask(
            conn,
            Some(&self.ctx.embedder),
            side.worker(),
            &self.ctx.cfg,
            question,
            self.ctx.project_filter(),
            policy.apply(limit),
        ))
    }
}

/// Политика приведения `limit` при вызове сервиса.
///
/// * [`LimitPolicy::Clamp`] — контракт инструментов UI/MCP: `1..=MAX_LIMIT`;
/// * [`LimitPolicy::AsIs`] — CLI: `hds search --limit N` передавал `N` как есть
///   и до перевода на сервис; сохраняем это поведение (B-1 §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitPolicy {
    /// Обрезать до `1..=MAX_LIMIT`.
    Clamp,
    /// Передать лимит без изменений.
    AsIs,
}

impl LimitPolicy {
    fn apply(self, limit: usize) -> usize {
        match self {
            LimitPolicy::Clamp => clamp_limit(limit),
            LimitPolicy::AsIs => limit,
        }
    }
}

/// Привести `limit` интерфейса к диапазону `1..=MAX_LIMIT`.
pub fn clamp_limit(limit: usize) -> usize {
    limit.clamp(1, MAX_LIMIT)
}

/// `kinds` из строки `a,b` (`""` и одни запятые → `None`).
///
/// Единая точка разбора: UI (`/api/search?kinds=`), MCP (`search_local_files`)
/// и CLI разбирали её каждый по-своему.
pub fn parse_kinds(kinds: &str) -> Option<Vec<String>> {
    let v: Vec<String> = kinds
        .split(',')
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

/// Текстовая выдача фрагментов (порт `_format_results` из `hds/mcp_server.py`).
pub fn format_results(results: &[SearchResult]) -> String {
    let mut lines = Vec::new();
    for (i, r) in results.iter().enumerate() {
        lines.push(format!(
            "[{}] {}",
            i + 1,
            hds_search::format_location(&r.path, r.page, r.t_start)
        ));
        let snip: String = r.snippet.replace('\n', " ").chars().take(800).collect();
        lines.push(format!("    {snip}"));
    }
    lines.join("\n")
}

/// Предупреждение об отставании индекса проекта (TR-4.7 п.3).
///
/// Перенесено из `hds-mcp::tools::lag_note` без изменения текста: агент видит
/// предупреждение и не считает выдачу полной, пока часть образов в очереди.
pub fn lag_note(conn: &Connection, cfg: &hds_core::config::Config, project: &str) -> String {
    let Ok(lag) = hds_index::lag::project_lag_cached(conn, cfg, project) else {
        return String::new();
    };
    if lag.pending == 0 {
        return String::new();
    }
    let shown: Vec<String> = lag
        .pending_paths
        .iter()
        .map(|p| {
            std::path::Path::new(p)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.clone())
        })
        .collect();
    format!(
        "\n\n⚠ {} файлов проекта ещё не проиндексированы (в т.ч. недавно изменённые: {}); \
         для них используйте search_codebase или чтение файла.",
        lag.pending,
        if shown.is_empty() {
            "(список недоступен)".to_string()
        } else {
            shown.join(", ")
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Временный каталог с уборкой (тесты не пишут в репозиторий).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let p = std::env::temp_dir().join(format!("hds-app-svc-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("temp dir");
            TempDir(p)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample(path: &str, page: Option<i64>, snippet: &str) -> SearchResult {
        SearchResult {
            path: path.to_string(),
            ext: "pdf".into(),
            kind: "pdf".into(),
            page,
            t_start: None,
            t_end: None,
            text: "полный текст".into(),
            snippet: snippet.to_string(),
            score: 0.5,
        }
    }

    #[test]
    fn parse_kinds_trims_and_drops_empties() {
        assert_eq!(
            parse_kinds(" pdf, docx ,, text "),
            Some(vec![
                "pdf".to_string(),
                "docx".to_string(),
                "text".to_string()
            ])
        );
    }

    #[test]
    fn parse_kinds_empty_is_none() {
        assert_eq!(parse_kinds(""), None);
        assert_eq!(parse_kinds(" , ,"), None);
    }

    #[test]
    fn clamp_limit_keeps_contract_range() {
        assert_eq!(clamp_limit(0), 1);
        assert_eq!(clamp_limit(1), 1);
        assert_eq!(clamp_limit(8), 8);
        assert_eq!(clamp_limit(MAX_LIMIT), MAX_LIMIT);
        assert_eq!(clamp_limit(1000), MAX_LIMIT);
    }

    /// Политика лимита (B-1): UI/MCP обрезают до `MAX_LIMIT`, CLI — как есть.
    #[test]
    fn limit_policy_clamps_only_interfaces() {
        assert_eq!(LimitPolicy::Clamp.apply(100), MAX_LIMIT);
        assert_eq!(LimitPolicy::Clamp.apply(0), 1);
        assert_eq!(LimitPolicy::AsIs.apply(100), 100);
        assert_eq!(LimitPolicy::AsIs.apply(0), 0);
    }

    #[test]
    fn format_results_numbers_sources_and_flattens_snippets() {
        let results = vec![
            sample("D:/docs/a.pdf", Some(3), "первая\nстрока"),
            sample("D:/docs/b.docx", None, "вторая"),
        ];
        let text = format_results(&results);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "[1] D:/docs/a.pdf (стр. 3)");
        assert_eq!(lines[1], "    первая строка");
        assert_eq!(lines[2], "[2] D:/docs/b.docx");
        assert_eq!(lines[3], "    вторая");
    }

    /// Ошибка инфраструктуры доходит до вызывающего, а не превращается в
    /// «ничего не найдено»: так интерфейс может показать причину.
    #[test]
    fn search_reports_db_error() {
        let dir = TempDir::new("db-error");
        let cfg: hds_core::config::Config = serde_yaml::from_str(&format!(
            "db_path: '{}'\ndb:\n  read_only_conns: true\n",
            dir.path().join("missing.db").display()
        ))
        .expect("yaml");
        let ctx = std::sync::Arc::new(AppContext::from_config(cfg, None).expect("ctx"));
        let svc = SearchService::new(std::sync::Arc::clone(&ctx));
        let err = svc.search("тз", 8, None).expect_err("нет БД");
        assert!(
            err.message().contains("read-only"),
            "ожидалась ошибка read-only, получено: {}",
            err.message()
        );
        let err = svc.ask("о чём документ", 8).expect_err("нет БД");
        assert!(err.message().contains("read-only"), "{}", err.message());
    }

    /// Фильтр проектов токена доезжает до сервиса (M1 T4): пустой список —
    /// «не видно ничего», а не «без фильтра».
    #[test]
    fn service_keeps_project_filter() {
        let dir = TempDir::new("filter");
        let cfg: hds_core::config::Config = serde_yaml::from_str(&format!(
            "db_path: '{}'\n",
            dir.path().join("index.db").display()
        ))
        .expect("yaml");
        let ctx = std::sync::Arc::new(
            AppContext::from_config(cfg, Some(vec!["P0001".into()])).expect("ctx"),
        );
        let svc = SearchService::new(std::sync::Arc::clone(&ctx));
        assert_eq!(
            svc.ctx().project_filter(),
            Some(["P0001".to_string()].as_slice())
        );
    }
}
