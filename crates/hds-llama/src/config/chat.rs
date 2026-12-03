//! Параметры чата: режим LLM и то, что определяет слоты и провайдера.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 14»: часть бывшего `config.rs` —
//! [`Mode`] (`llm_server.mode`, §8.7) и чат-специфика общей сборки: число
//! слотов чата [`parallel`] (M4 §3.1: дефолт по профилю, явное
//! `llm_server.parallel` сильнее) и признак внешнего провайдера [`remote`]
//! (M5 §3.2: `chat.provider: remote` — chat-роль в llm-host не поднимается).
//! Параметры самой роли (`llm.chat.*`, `llm_server.chat.*`, дефолты порта и
//! контекста) разбирает [`super::roles`]. Логика и тексты не менялись.

use serde_yaml::Value;

use super::{dig_i64, dig_str};

/// Режим работы LLM (`llm_server.mode`, §8.7 плана).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Встроенный рантайм (движок) — цель W2.
    Embedded,
    /// Фасад совместимости поверх внешнего владельца.
    Facade,
    /// LLM выключен (только FTS) — аварийный режим.
    Off,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Embedded => "embedded",
            Mode::Facade => "facade",
            Mode::Off => "off",
        }
    }

    /// Разбор значения ключа (неизвестное ⇒ `Embedded`, как было по умолчанию).
    pub fn parse(s: &str) -> Mode {
        match s.trim().to_lowercase().as_str() {
            "facade" => Mode::Facade,
            "off" | "none" | "disabled" => Mode::Off,
            _ => Mode::Embedded,
        }
    }
}

/// Число слотов чата (M4 §3.1): дефолт по профилю, явное `llm_server.parallel`
/// сильнее.
pub(super) fn parallel(root: &Value) -> i32 {
    // Слоты чата (M4 §3.1): дефолт по профилю — `server` → 5, иначе (desktop/
    // без профиля) 1 — прежнее поведение. Явное `llm_server.parallel` всегда
    // сильнее дефолта. Профиль читаем из того же YAML (`profile: server`).
    let default_parallel = if dig_str(root, "profile").as_deref() == Some("server") {
        5
    } else {
        1
    };
    dig_i64(root, "llm_server.parallel")
        .unwrap_or(default_parallel)
        .max(1) as i32
}

/// Внешний провайдер чата (M5 §3.2): при `chat.provider: remote` chat-роль в
/// llm-host не поднимается.
pub(super) fn remote(root: &Value) -> bool {
    // M5 §3.2 (PLAN_M5_EXTERNAL_CHAT.md): `chat.provider: remote` — llm-host
    // НЕ держит chat-роль в VRAM (RAG идёт во внешний API `chat.base_url`);
    // embedding/rerank поднимаются как раньше. Это и есть «рычаг SLA».
    dig_str(root, "chat.provider")
        .map(|v| v.trim().eq_ignore_ascii_case("remote"))
        .unwrap_or(false)
}
