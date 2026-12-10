//! Тонкий фасад доменных точек, которые нужны интерфейсам (шаг 16b плана).
//!
//! После шага 16 индексация, демон и статусы переехали в [`crate::index_service`],
//! но у интерфейсов остались точечные обращения к домену: диагностика
//! (`run_checks`), адрес фасада эмбеддингов (`split_base`), вид файла
//! (`kind_of`/`kind_of_path`), список неявных исключений, очередь
//! автотранскрибации и рукописный сканер спикеров.
//!
//! По §2.2 плана Presentation не зависит от домена напрямую
//! (`hds-ui`, `hds-mcp` → `hds-app`), поэтому эти точки переэкспортируются
//! здесь — **без копирования логики**: сигнатуры и поведение домена.
//!
//! Это не сервис. `transcribe.rs` (894 LOC) остаётся доменной вкладкой UI, и
//! правильный следующий шаг — `TranscribeService` (§4.2
//! [`docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`]); пока фасад фиксирует ровно тот
//! минимум, который интерфейсам действительно нужен.

pub use hds_index::autotranscribe::{append_queue, job_for, AutoTranscribeConfig, FileMeta};
// V2-14: диагностика вынесена из `hds-index` в отдельный крейт `hds-diag`.
pub use hds_core::embed::split_base;
pub use hds_diag::{run_checks, Check};
pub use hds_index::kinds::{kind_of, kind_of_path};
pub use hds_index::pipeline::implicit_excludes;
pub use hds_index::transcribe::{
    detect_speaker_slots, DEFAULT_OUT_FORMAT, DEFAULT_UNASSIGNED_LABEL,
};
pub use hds_index::watch::lock_is_stale;
