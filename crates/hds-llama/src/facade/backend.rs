//! Трейт [`Backend`] — единственная точка, через которую фасад говорит с движком:
//! реальный кластер `llm-host` или подделка в тестах (поэтому формат ответов
//! проверяется без GPU).
//!
//! Вынесено из `facade.rs` (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-29).

use serde_json::Value;

use super::prompt::ChatRequest;
use super::response::Usage;
use crate::error::Result;

/// Источник инференса для фасада: реальный кластер (`llm-host`) или подделка в тестах.
///
/// Фасад знает про роли, а не про инстансы: он лишь превращает HTTP-запрос в вызов
/// роли и обратно — это и позволяет проверять формат ответов без движка.
pub trait Backend: Send + Sync {
    /// Чат: `(текст, usage)`.
    fn chat(&self, req: &ChatRequest) -> Result<(String, Usage)>;
    /// Эмбеддинги: JSON движка (фасад проверяет `data[].embedding`).
    fn embeddings(&self, body_json: &str) -> Result<String>;
    /// Реранк: JSON движка (фасад проверяет `results[]`).
    fn rerank(&self, body_json: &str) -> Result<String>;
    /// Факты об инстансе роли для `/props` (`None` — роль не поднята).
    fn props(&self, role: &str) -> Option<Value>;

    // --- A6: внутренний API управления (`/internal/*`) ---
    //
    // Методы с реализацией по умолчанию: подделки в тестах и будущие чужие
    // бэкенды не обязаны их поддерживать — тогда фасад честно отвечает 501.

    /// Готовый `StatusReport` (роли/бюджет/пауза/прогноз) + человеческие строки.
    fn internal_status(&self) -> Result<Value> {
        Err(crate::error::EngineError::Other(
            "внутренний status недоступен: backend не умеет отчёт (режим без кластера)".to_string(),
        ))
    }

    /// Загрузить роль (`/internal/load`, тело `{"role": "chat"}`).
    fn internal_load(&self, role: &str) -> Result<Value> {
        Err(crate::error::EngineError::Other(format!(
            "внутренний load недоступен для роли '{role}'"
        )))
    }

    /// Выгрузить роль (`/internal/unload`).
    fn internal_unload(&self, role: &str) -> Result<Value> {
        Err(crate::error::EngineError::Other(format!(
            "внутренний unload недоступен для роли '{role}'"
        )))
    }

    /// Устройства движка (`/internal/devices`).
    fn internal_devices(&self) -> Result<Value> {
        Err(crate::error::EngineError::Other(
            "внутренний devices недоступен: движок не загружен".to_string(),
        ))
    }

    /// Попросить хост завершиться (`/internal/stop`).
    fn internal_stop(&self) -> Result<Value> {
        Err(crate::error::EngineError::Other(
            "внутренний stop недоступен".to_string(),
        ))
    }

    /// W3: транскрибация аудио/видео через владельца GPU (`/internal/transcribe`).
    ///
    /// Тело: `{"path": "...", "mode": "subtitle|speech", "custom": "4.5", "gpu": 0}`.
    /// Ответ: `{"segments":[{"text,t_start,t_end}], "stats": …}`.
    fn internal_transcribe(&self, body: &Value) -> Result<Value> {
        let _ = body;
        Err(crate::error::EngineError::Other(
            "внутренняя транскрибация недоступна: владелец не умеет whisper".to_string(),
        ))
    }

    /// P3: lease анонимизации — вход (роль `anon`, §2.2).
    fn internal_anon_enter(&self, body: &Value) -> Result<Value> {
        let _ = body;
        Err(crate::error::EngineError::Other(
            "lease анонимизации недоступен: владелец GPU не умеет роль 'anon'".to_string(),
        ))
    }

    /// P3: lease анонимизации — выход (идемпотентный).
    fn internal_anon_exit(&self) -> Result<Value> {
        Err(crate::error::EngineError::Other(
            "lease анонимизации недоступен: владелец GPU не умеет роль 'anon'".to_string(),
        ))
    }

    /// Базовый URL внешнего владельца для режима `llm_server.mode: facade`
    /// (`http://host:port/v1`). `None` — режим `embedded` (работаем через кластер).
    ///
    /// Если URL задан, фасад **проксирует** запрос роли как есть: это позволяет
    /// держать на боевых портах OpenAI-совместимый поверх без собственных
    /// инстансов (GPU принадлежит другому процессу).
    fn upstream(&self, role: &str) -> Option<String> {
        let _ = role;
        None
    }
}
