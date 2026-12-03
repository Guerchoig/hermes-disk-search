//! Транскрибация в конфиге: автотранскрибация и ASR-роль.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 14»: часть бывшего `config.rs` —
//! псевдо-роль автотранскрибации [`TRANSCRIBE_ROLE`] (свой приоритет вытеснения,
//! своего инстанса нет), признак Python-движка [`python_engine`] (P6.3:
//! `transcribe.engine: python` — whisper-роль llm_host не планируется) и путь
//! модели whisper из legacy-ключа [`model_path`] (`index.whisper_model_path`).
//! Логика не менялась.

use serde_yaml::Value;

use super::{dig, dig_str};

/// Псевдо-роль автотранскрибации (`PLAN_AUTO_TRANSCRIBE` §10 T1.4).
///
/// Своего инстанса движка у неё нет — демон `hds transcribe-watch` ходит в bridge
/// роли `whisper`. Но приоритет вытеснения у неё **свой**: выше индексации и всех
/// вспомогательных ролей, ниже поиска/чата (порядок ролей по ТЗ:
/// 1) поиск и чат → 2) автотранскрибация → 3) индексация).
pub const TRANSCRIBE_ROLE: &str = "transcribe";

/// Транскрибацию делает Python-sidecar (P6.3: `transcribe.engine: python`).
pub(super) fn python_engine(root: &Value) -> bool {
    // P6.3: при `transcribe.engine: python` ASR делает Python-sidecar (GigaAM),
    // поэтому whisper-роль llm_host не планируется вовсе: ни базовой, ни
    // репликами из `llm.whisper*`/`gpu.devices[].roles`. Старые ключи
    // `index.whisper_*` остаются в конфиге для отката на `engine: legacy`.
    dig(root, "transcribe.engine")
        .and_then(|v| v.as_str())
        .map(|v| v.trim().eq_ignore_ascii_case("python"))
        .unwrap_or(false)
}

/// Умолчания whisper-роли: не HTTP-роль — ASR-инстанс поднимается в W3 (порт 0).
pub(super) fn defaults() -> (u16, i32, &'static str) {
    (0, 0, "")
}

/// Путь модели whisper из legacy-ключа `index.whisper_model_path`.
pub(super) fn model_path(root: &Value) -> Option<String> {
    dig_str(root, "index.whisper_model_path")
}
