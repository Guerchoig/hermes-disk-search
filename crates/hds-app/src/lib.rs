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
//!   RAII-обёртка `PooledSidecar`, лимиты живых и простаивающих процессов;
//! * [`process`] — поиск и запуск исполняемых файлов (`find_exe`, `hds_exe`,
//!   `spawn_detached`, `wait_file`): общий код демонов и перезапуска резидента;
//! * [`index_service`] — [`IndexService`]: запуск/остановка/пауза индексации,
//!   снимок состояния, отставание проекта, переиндексация пути;
//! * [`domain`] — тонкий фасад доменных точек для интерфейсов (`run_checks`,
//!   `split_base`, `kind_of`, `lock_is_stale`, очередь автотранскрибации);
//! * [`agent_service`] — use case-ы вкладки «Агент» (проекты, зеркало, решения,
//!   метки, настройки, события): ответ — [`agent_service::Reply`], HTTP/SSE
//!   остаётся у интерфейса (шаг 17 плана);
//! * [`agent_session`] — состояние вкладки «Агент»: ходы, кольцо событий, чат;
//! * [`agent_sync`] — демон двустороннего зеркала папки проекта и `<P>\workspace`
//!   (бывший `hds-cli/src/cmd/agent_sync.rs`, V2-30): проходы, `--all`,
//!   супервизор, `sync.lock` и `sync.log`; CLI-обёртка осталась в `hds-cli`;
//! * [`service_control`] — управление ролями служб пакета: тело ответа и подсказки
//!   (`control_reply`), ожидание останова (`wait_stopped`, `RESTART_STOP_TIMEOUT`);
//! * [`transcribe_service`] — вкладка «Транскрибация» (список `out_dir`, превью,
//!   метки спикеров, подстановка имён с `.bak`/sidecar, демон `transcribe-watch`):
//!   перенесена из `hds-ui` (шаг 6 плана, продолжение); транспорт/HTTP остаётся
//!   у интерфейса;
//! * [`config_edit`] — правка `config.yaml` из UI (корни, транскрибация, агент).

pub mod agent_service;
pub mod agent_session;
pub mod agent_sync;
pub mod config_edit;
pub mod context;
pub mod domain;
pub mod index_service;
pub mod process;
pub mod search_service;
pub mod service_control;
pub mod shared;
pub mod sidecar_pool;
pub mod transcribe_service;

pub use agent_service::{Reply, ServiceReply};
pub use context::AppContext;
pub use index_service::{
    heartbeat_running, watch_snapshot, IndexService, IndexSnapshot, ProjectStatusError,
    ReindexError, ReindexOutcome, StartOutcome, WatchAction, WatchMessage, WatchOutcome,
    WatchSnapshot, DEFAULT_STOP_WAIT_SECS, HEARTBEAT_MAX_AGE, RESTART_STOP_WAIT_SECS,
    START_LOCK_WAIT_SECS,
};
pub use process::{daemon_alive, find_exe, hds_exe, spawn_detached, wait_file};
pub use search_service::{
    clamp_limit, format_results, lag_note, parse_kinds, LimitPolicy, SearchService, MAX_LIMIT,
};
pub use shared::{app_context, config_fingerprint, fingerprint_of, search_service};
pub use sidecar_pool::{spawn_sidecar, PooledSidecar, SidecarPool, MAX_IDLE, MAX_LIVE};
