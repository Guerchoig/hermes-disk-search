//! Режимы размышлений: [`Thinking`], разделение вывода на размышления и ответ,
//! приоритет полей запроса (`chat_template_kwargs`, `reasoning`, алиас `-think`).
//!
//! Вынесено из `facade.rs` (E, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-28).

use serde_json::Value;

/// Режим размышлений (план §11.4): `off` → движок форсирует `reasoning_budget = 0`,
/// `on` → `reasoning_budget = -1` и видимый формат (`reasoning_format = none`),
/// `auto` → решение за шаблоном модели (флаги не отправляем).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thinking {
    Off,
    On,
    Auto,
}

impl Thinking {
    pub fn as_str(&self) -> &'static str {
        match self {
            Thinking::Off => "off",
            Thinking::On => "on",
            Thinking::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> Thinking {
        match s.trim().to_lowercase().as_str() {
            "on" | "true" | "yes" | "1" => Thinking::On,
            "auto" => Thinking::Auto,
            _ => Thinking::Off,
        }
    }
}

impl Default for Thinking {
    /// Как в `chat.thinking` Python-версии: по умолчанию размышления выключены
    /// (быстрые RAG-ответы в таймаут клиента).
    fn default() -> Self {
        Thinking::Off
    }
}

/// Маркеры размышлений собираем из кодов: литеральные угловые скобки с `think`
/// внутри «съедаются» частью инструментов (в Python то же решение — `hds/rag.py`).
fn think_markers() -> (String, String) {
    let lt = '\u{3c}';
    let gt = '\u{3e}';
    (format!("{lt}think{gt}"), format!("{lt}/think{gt}"))
}

/// Разделить вывод модели на размышления и ответ по маркерам ``…`` .
///
/// Движок при `reasoning=on` отдаёт закрывающий маркер `</think>` даже **без**
/// открывающего (открывающий добавляет шаблон модели): поэтому всё до последнего
/// `</think>` — размышления, а после — ответ (порт `hds/rag.py::_strip_think`;
/// его regex тоже резал вывод до закрывающего маркера).
pub fn split_reasoning(text: &str) -> (Option<String>, String) {
    let (open, close) = think_markers();
    if let Some(j) = text.rfind(&close) {
        let before = &text[..j];
        let start = before.rfind(&open).map(|i| i + open.len()).unwrap_or(0);
        let reasoning = before[start..].trim().to_string();
        let answer = text[j + close.len()..].trim().to_string();
        return (Some(reasoning), answer);
    }
    if let Some(i) = text.find(&open) {
        // открыли, не закрыли: до маркера — ответ, после — обрыв размышлений
        return (
            Some(text[i + open.len()..].trim().to_string()),
            text[..i].trim().to_string(),
        );
    }
    (None, text.trim().to_string())
}

/// Порт `hds/rag.py::_strip_think`: убрать inline-размышления из `content`
/// (бывает при `thinking = auto`/`on`, когда сервер оставил их прямо в тексте).
pub fn strip_think(text: &str) -> String {
    split_reasoning(text).1
}

/// Решение о режиме размышлений по телу запроса и алиасу модели.
///
/// Приоритет (от старшего к младшему):
/// 1. `chat_template_kwargs.enable_thinking` — так отключает размышления Python-версия
///    (`hds/rag.py`, `thinking: off`);
/// 2. `reasoning` (`off`/`on`/`auto`) — llama-server-совместимое поле;
/// 3. алиас модели: `chat-think` → `on`, иначе значение по умолчанию из конфига.
pub fn thinking_for(model_alias: &str, body: &Value, default: Thinking) -> Thinking {
    if let Some(v) = body
        .get("chat_template_kwargs")
        .and_then(|k| k.get("enable_thinking"))
        .and_then(|v| v.as_bool())
    {
        return if v { Thinking::On } else { Thinking::Off };
    }
    if let Some(s) = body.get("reasoning").and_then(|v| v.as_str()) {
        return Thinking::parse(s);
    }
    // `reasoning_effort` (OpenAI-совместимые агенты, в т.ч. Cline) и `reasoning: {effort|enabled}` —
    // включённые размышления. Явное `none`/`off` — выключаем.
    if let Some(e) = body.get("reasoning_effort").and_then(|v| v.as_str()) {
        let e = e.trim().to_lowercase();
        return if !e.is_empty() && e != "none" && e != "off" {
            Thinking::On
        } else {
            Thinking::Off
        };
    }
    if let Some(obj) = body.get("reasoning").and_then(|v| v.as_object()) {
        if let Some(e) = obj.get("effort").and_then(|v| v.as_str()) {
            let e = e.trim().to_lowercase();
            return if !e.is_empty() && e != "none" && e != "off" {
                Thinking::On
            } else {
                Thinking::Off
            };
        }
        if obj.get("enabled").and_then(|v| v.as_bool()) == Some(true) {
            return Thinking::On;
        }
    }
    if model_alias.trim().to_lowercase().ends_with("-think") {
        return Thinking::On;
    }
    default
}

/// Флаги `(reasoning, reasoning_budget, reasoning_format)` для cluster API.
pub fn reasoning_flags(t: Thinking) -> Option<(&'static str, i32, Option<&'static str>)> {
    match t {
        Thinking::Off => Some(("off", 0, None)),
        Thinking::On => Some(("on", -1, Some("none"))),
        Thinking::Auto => None,
    }
}
