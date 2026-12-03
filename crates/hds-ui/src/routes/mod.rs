//! Маршруты веб-интерфейса — тонкий слой над прикладным (`hds-app`).
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 4»: `lib.rs` оставляет себе транспорт
//! (чтение запроса, гейты, роутер), а бизнес-логика маршрутов ложится сюда и
//! дальше — в `hds-app`. Сейчас вынесены поиск/RAG (`search`) и статус
//! (`status`).
//!
//! Процессный контекст (`AppContext` и один sidecar-воркер на процесс) живёт в
//! [`hds_app::shared`] — им пользуется и `hds-mcp` (шаг 5 плана), поэтому кэш и
//! сверка с отпечатком `config.yaml` там, а не здесь.

// Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3): маршруты вкладки «Агент» есть
// только в desktop-сборке. `server` сильнее `desktop` — в серверной поставке
// этих путей нет (404 вместо прежнего 403 в runtime, см. §4 плана).
#[cfg(all(feature = "desktop", not(feature = "server")))]
pub mod agent;
pub mod search;
pub mod status;

pub use hds_app::{app_context, config_fingerprint, search_service};
