//! Процессный контекст приложения: один `AppContext` на процесс.
//!
//! Зачем кэш: контекст держит sidecar-воркер (Python), поэтому собирать его на
//! каждый HTTP-запрос нельзя — это возвращает «воркер на запрос» (проблема 3
//! плана). Один контекст на процесс делят `hds-ui` (`hds ui`) и `hds-mcp`
//! (`hds mcp`, `hds mcp-http`); фильтр проектов токена накладывается копией
//! контекста ([`AppContext::with_filter`]) — сам воркер при этом общий.
//!
//! Правка `config.yaml` должна применяться без перезапуска процесса, поэтому
//! кэш сверяется с отпечатком файла конфига (путь + размер + mtime): изменился
//! отпечаток — собирается новый контекст.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use crate::context::AppContext;
use crate::search_service::SearchService;

/// `(отпечаток конфига, контекст)`.
type CachedContext = (String, Arc<AppContext>);

/// Кэш базового контекста: один на процесс.
static APP: OnceLock<Mutex<Option<CachedContext>>> = OnceLock::new();

/// Отпечаток файла конфига (`путь|размер|mtime`); нет файла — `|missing`.
///
/// Чистая функция от пути (есть тест): кэш узнаёт о правке конфига без чтения и
/// разбора YAML.
pub fn fingerprint_of(path: &Path) -> String {
    let stamp = match std::fs::metadata(path) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("{}|{mtime}", m.len())
        }
        Err(_) => "missing".to_string(),
    };
    format!("{}|{stamp}", path.display())
}

/// Отпечаток боевого конфига (`config_path()`).
pub fn config_fingerprint() -> String {
    fingerprint_of(&hds_core::config::config_path())
}

/// Базовый контекст процесса (без фильтра проектов).
///
/// Пересобирается только при изменении файла конфига; sidecar-воркер старого
/// контекста завершается по своему idle-таймауту.
pub fn app_context() -> Result<Arc<AppContext>, String> {
    let slot = APP.get_or_init(|| Mutex::new(None));
    let key = config_fingerprint();
    let mut guard = slot
        .lock()
        .map_err(|_| "контекст приложения: блокировка отравлена".to_string())?;
    if let Some((cached_key, ctx)) = guard.as_ref() {
        if *cached_key == key {
            return Ok(Arc::clone(ctx));
        }
    }
    let ctx = Arc::new(AppContext::new().map_err(|e| e.message())?);
    *guard = Some((key, Arc::clone(&ctx)));
    Ok(ctx)
}

/// Сервис поиска/RAG с фильтром проектов токена (M1 T4).
///
/// `None` — без фильтра (админ/десктоп), `Some(список)` — только эти проекты,
/// пустой список — «не видно ничего». Воркер общий: контексты делят слот
/// sidecar.
pub fn search_service(projects: Option<Vec<String>>) -> Result<SearchService, String> {
    let base = app_context()?;
    Ok(SearchService::new(Arc::new(base.with_filter(projects))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_reacts_to_file_changes() {
        let p = std::env::temp_dir().join(format!("hds-app-fp-{}.yaml", std::process::id()));
        let _ = std::fs::remove_file(&p);

        let missing = fingerprint_of(&p);
        assert!(missing.ends_with("|missing"), "{missing}");

        std::fs::write(&p, "index:\n  roots: []\n").expect("write");
        let first = fingerprint_of(&p);
        assert_ne!(first, missing, "появившийся конфиг меняет отпечаток");

        std::fs::write(&p, "index:\n  roots: []\ndb:\n  journal_mode: WAL\n").expect("write");
        let second = fingerprint_of(&p);
        assert_ne!(second, first, "правка конфига меняет отпечаток");

        let _ = std::fs::remove_file(&p);
    }
}
