//! `hds-app` — прикладной слой (use cases) между интерфейсами и доменом
//! (`ARCHITECTURE_REFACTOR_PLAN.md` §2.1).
//!
//! Задача слоя — собрать в одном месте то, что интерфейсы раньше делали
//! копипастой: загрузку конфига, подключение к БД, клиент эмбеддингов, запуск
//! sidecar-воркера и (начиная с шага 3 плана) саму логику поиска/RAG.
//!
//! Состав:
//! * [`context`] — [`AppContext`]: конфиг, путь БД, эмбеддинги, ленивый sidecar,
//!   фильтр проектов токена;
//! * [`search_service`] — [`SearchService`]: поиск, RAG-ответ и общие
//!   преобразования выдачи (разбор `kinds`, текст фрагментов, предупреждение об
//!   отставании индекса);
//! * [`shared`] — процессный контекст: один `AppContext` (и один пул
//!   sidecar-воркеров) на процесс для `hds-ui` и `hds-mcp`;
//! * [`sidecar_pool`] — пул общих Python-воркеров: `acquire`/`release`,
//!   RAII-обёртка `PooledSidecar`, лимиты живых и простаивающих процессов.

pub mod context;
pub mod search_service;
pub mod shared;
pub mod sidecar_pool;

pub use context::AppContext;
pub use search_service::{
    clamp_limit, format_results, lag_note, parse_kinds, SearchService, MAX_LIMIT,
};
pub use shared::{app_context, config_fingerprint, fingerprint_of, search_service};
pub use sidecar_pool::{PooledSidecar, SidecarPool, MAX_IDLE, MAX_LIVE};
