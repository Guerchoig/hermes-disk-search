//! Сборка `prompt` из OpenAI-сообщений: [`ChatRequest`], [`build_prompt`],
//! [`build_prompt_tools`] (агентный вызов с `tools`) и терпимый разбор блоков
//! `<tool_call>` из ответа модели.
//!
//! Вынесено из `facade.rs` (E, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-28).

use serde_json::{json, Value};

use super::thinking::{reasoning_flags, thinking_for, Thinking};
use crate::error::{EngineError, Result};

/// Готовый запрос к cluster `chat_complete`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// Текст запроса **без** маркеров шаблона: движок применяет шаблон чата сам
    /// (факт замера `hds-llama-tools/src/bin/chat_probe`: +20 токенов шаблона к плоскому тексту).
    pub prompt: String,
    pub n_predict: i32,
    pub temperature: f32,
    pub thinking: Thinking,
    /// Алиас модели из запроса (для ответа) — фасад роль не различает, она одна.
    pub model: String,
    /// В запросе были `tools` (агентный вызов) → ответ собираем с `tool_calls`.
    pub tools_enabled: bool,
}

impl ChatRequest {
    /// Флаги размышлений для движка.
    pub fn reasoning(&self) -> Option<(&'static str, i32, Option<&'static str>)> {
        reasoning_flags(self.thinking)
    }
}

/// Текст одного сообщения: строка или массив частей (vision-стиль OpenAI).
fn message_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Собрать `prompt` из OpenAI-сообщений.
///
/// Правило фасада (см. модуль): маркеры шаблона не ставим, а сводим диалог в один
/// текст — system первым абзацем, предыдущие реплики как «Пользователь:/Ассистент:»,
/// последняя реплика как есть. Для пары system+user это ровно тот же вход, что
/// Python-версия отправляла в RAG (`SYSTEM\n\nВопрос…`).
pub fn build_prompt(messages: &[Value]) -> Result<String> {
    let mut system_parts: Vec<String> = Vec::new();
    let mut turns: Vec<(String, String)> = Vec::new(); // (роль, текст)
    for m in messages {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("user");
        let text = message_text(m.get("content").unwrap_or(&Value::Null));
        if text.trim().is_empty() {
            continue;
        }
        match role {
            "system" | "developer" => system_parts.push(text.trim().to_string()),
            "assistant" => turns.push(("assistant".to_string(), text)),
            _ => turns.push(("user".to_string(), text)),
        }
    }
    if turns.is_empty() {
        return Err(EngineError::Other(
            "в запросе нет ни одного пользовательского сообщения (messages[].content)".to_string(),
        ));
    }
    let mut prompt = String::new();
    if !system_parts.is_empty() {
        prompt.push_str(&system_parts.join("\n\n"));
        prompt.push_str("\n\n");
    }
    let last = turns.len() - 1;
    for (i, (role, text)) in turns.iter().enumerate() {
        if i == last && role == "user" {
            prompt.push_str(text);
        } else if role == "assistant" {
            prompt.push_str("Ассистент: ");
            prompt.push_str(text.trim());
            prompt.push('\n');
        } else {
            prompt.push_str("Пользователь: ");
            prompt.push_str(text.trim());
            prompt.push('\n');
        }
    }
    Ok(prompt)
}

/// Угловая обёртка тега без литеральных `<>` (как `think_markers` — чтобы маркеры
/// не «съедал» инструментарий).
fn angle(tag: &str) -> String {
    format!("{}{}{}", '\u{3c}', tag, '\u{3e}')
}

/// Маркеры блока вызова инструмента.
fn tool_markers() -> (String, String) {
    (angle("tool_call"), angle("/tool_call"))
}

/// Блок с описанием доступных функций (формат Qwen `<tool_call>`). Добавляется в
/// промпт ТОЛЬКО когда в запросе есть `tools` (агентный вызов): MCP/RAG `tools`
/// не передают, поэтому обычный чат остаётся прежним текстовым.
fn tools_section(tools: &[Value]) -> String {
    let open_tools = angle("tools");
    let close_tools = angle("/tools");
    let (tc_open, tc_close) = tool_markers();
    let mut s = String::new();
    s.push_str("# Tools\n\n");
    s.push_str("You may call one or more functions to assist with the user query.\n\n");
    s.push_str(&format!(
        "You are provided with function signatures within {open_tools}{close_tools} XML tags:\n{open_tools}\n"
    ));
    for t in tools {
        let f = t.get("function").unwrap_or(t);
        s.push_str(&serde_json::to_string(f).unwrap_or_default());
        s.push('\n');
    }
    s.push_str(&format!("{close_tools}\n\n"));
    s.push_str(&format!(
        "For each function call, return a json object with the function name and arguments within {tc_open}{tc_close} XML tags:\n"
    ));
    s.push_str(&format!(
        "{tc_open}\n{{\"name\": <function-name>, \"arguments\": <args-json-object>}}\n{tc_close}\n"
    ));
    s
}

/// Собрать `prompt` из сообщений, добавив описание инструментов и свернув историю
/// (в т.ч. прошлые `tool_calls` и результаты роли `tool`) в тот же плоский текст.
pub fn build_prompt_tools(messages: &[Value], tools: &[Value]) -> Result<String> {
    let (tc_open, tc_close) = tool_markers();
    let tr_open = angle("tool_response");
    let tr_close = angle("/tool_response");
    let mut system_parts: Vec<String> = Vec::new();
    let mut turns: Vec<(String, String)> = Vec::new(); // (роль, текст)
    for m in messages {
        let role = m.get("role").and_then(|r| r.as_str()).unwrap_or("user");
        let text = message_text(m.get("content").unwrap_or(&Value::Null));
        match role {
            "system" | "developer" => {
                if !text.trim().is_empty() {
                    system_parts.push(text.trim().to_string());
                }
            }
            "assistant" => {
                let mut t = text.trim().to_string();
                if let Some(calls) = m.get("tool_calls").and_then(|v| v.as_array()) {
                    for c in calls {
                        if let Some(f) = c.get("function") {
                            let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("");
                            let args = f.get("arguments").cloned().unwrap_or_else(|| json!({}));
                            let args = match args {
                                Value::String(s) => {
                                    serde_json::from_str::<Value>(&s).unwrap_or_else(|_| json!({}))
                                }
                                other => other,
                            };
                            if !name.is_empty() {
                                t.push_str(&format!(
                                    "\n{tc_open}\n{{\"name\": \"{name}\", \"arguments\": {args}}}\n{tc_close}"
                                ));
                            }
                        }
                    }
                }
                turns.push(("assistant".to_string(), t));
            }
            "tool" => turns.push(("tool".to_string(), text.trim().to_string())),
            _ => turns.push(("user".to_string(), text)),
        }
    }
    if !turns.iter().any(|(r, _)| r == "user") {
        return Err(EngineError::Other(
            "в запросе нет ни одного пользовательского сообщения (messages[].content)".to_string(),
        ));
    }
    let mut prompt = String::new();
    if !system_parts.is_empty() {
        prompt.push_str(&system_parts.join("\n\n"));
        prompt.push_str("\n\n");
    }
    prompt.push_str(&tools_section(tools));
    prompt.push('\n');
    let last = turns.len() - 1;
    for (i, (role, text)) in turns.iter().enumerate() {
        match role.as_str() {
            "tool" => {
                prompt.push_str(&format!("\n{tr_open}\n{}\n{tr_close}\n", text.trim()));
            }
            "assistant" => {
                prompt.push_str("Ассистент: ");
                prompt.push_str(text.trim());
                prompt.push('\n');
            }
            _ => {
                if i == last {
                    prompt.push_str(text);
                } else {
                    prompt.push_str("Пользователь: ");
                    prompt.push_str(text.trim());
                    prompt.push('\n');
                }
            }
        }
    }
    Ok(prompt)
}

/// Извлечь из ответа модели блоки `<tool_call>{json}</tool_call>` (формат Qwen) и
/// вернуть `(текст без блоков, tool_calls в форме OpenAI)`.
///
/// Разбор ТЕРПИМ к «почти-JSON» локальной модели (см. [`parse_tool_payload`]):
/// раньше строгий `serde_json` на таком блоке падал, блок оставался ТЕКСТОМ, агент
/// не получал `tool_calls` и молча завершал ход — наблюдалось 03.10.2026:
/// `{"name": disk-search__ask_my_files", "arguments": {...}}` (потеряна открывающая
/// кавычка значения имени). Закрывающий тег тоже может отсутствовать — тогда блок
/// читаем до следующего `<tool_call>` или до конца ответа.
pub fn parse_tool_calls(text: &str) -> (String, Vec<Value>) {
    let (open, close) = tool_markers();
    let mut content = String::new();
    let mut calls: Vec<Value> = Vec::new();
    let mut rest = text;
    loop {
        let i = match rest.find(&open) {
            Some(i) => i,
            None => {
                content.push_str(rest);
                break;
            }
        };
        content.push_str(&rest[..i]);
        let after = &rest[i + open.len()..];
        let (inner_end, consumed) = match after.find(&close) {
            Some(j) => (j, j + close.len()),
            None => match after.find(&open) {
                Some(j) => (j, j), // модель забыла закрыть тег
                None => (after.len(), after.len()),
            },
        };
        match parse_tool_payload(after[..inner_end].trim()) {
            Some((name, args)) => calls.push(json!({
                "id": format!("call_{}", calls.len() + 1),
                "type": "function",
                "function": { "name": name, "arguments": args }
            })),
            // не разобрали — оставляем как есть (не глотаем текст молча)
            None => content.push_str(&after[..consumed]),
        }
        rest = &after[consumed..];
    }
    (content.trim().to_string(), calls)
}

/// Разобрать тело блока вызова: `{"name":…,"arguments":…}` (или `{"function":{…}}`).
///
/// Порядок попыток: строгий JSON → починка типовых сбоев → ручное извлечение имени
/// и аргументов (даже если объект целиком битый). `arguments` возвращаем СТРОКОЙ —
/// так требует форма OpenAI (`function.arguments` — JSON-текст).
fn parse_tool_payload(inner: &str) -> Option<(String, String)> {
    if let Ok(v) = serde_json::from_str::<Value>(inner) {
        if let Some(p) = payload_from_value(&v) {
            return Some(p);
        }
    }
    let fixed = repair_json(inner);
    if let Ok(v) = serde_json::from_str::<Value>(&fixed) {
        if let Some(p) = payload_from_value(&v) {
            return Some(p);
        }
    }
    let name = extract_value_after(inner, "\"name\"")?;
    if is_placeholder(&name) {
        return None;
    }
    let args = extract_object_after(inner, "\"arguments\"")
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| match v {
            Value::String(s) => s,
            other => other.to_string(),
        })
        .unwrap_or_else(|| "{}".to_string());
    Some((name, args))
}

/// `(имя, аргументы-строкой)` из разобранного значения (принимаем и обёртку
/// `{"function": {...}}`, как в OpenAI-форме).
fn payload_from_value(v: &Value) -> Option<(String, String)> {
    let f = v.get("function").unwrap_or(v);
    let name = f.get("name")?.as_str()?.trim().to_string();
    if name.is_empty() || is_placeholder(&name) {
        return None;
    }
    let args = match f.get("arguments") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => "{}".to_string(),
    };
    Some((name, args))
}

/// Модель может скопировать плейсхолдеры из промпта (`<function-name>`) — не вызов.
fn is_placeholder(name: &str) -> bool {
    name.contains('<') || name.contains('>')
}

/// Починить типовые сбои JSON от локальной модели: висячие запятые и «голые»
/// строковые значения (`"name": foo"` → `"name": "foo"`).
fn repair_json(s: &str) -> String {
    let mut out = s.to_string();
    for (a, b) in [(", }", "}"), (",}", "}"), (", ]", "]"), (",]", "]")] {
        out = out.replace(a, b);
    }
    quote_bare_values(&out)
}

/// Обернуть «голые» строковые значения в кавычки. Действуем только на `:` ВНЕ строк
/// (иначе `:` в тексте вопроса испортил бы значение) и не трогаем числа и литералы.
fn quote_bare_values(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len() + 16);
    let mut i = 0usize;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        out.push(c);
        i += 1;
        if c == b'\\' && in_str {
            if i < b.len() {
                out.push(b[i]);
                i += 1;
            }
            continue;
        }
        if c == b'"' {
            in_str = !in_str;
            continue;
        }
        if in_str || c != b':' {
            continue;
        }
        let mut j = i;
        while j < b.len() && (b[j] as char).is_whitespace() {
            j += 1;
        }
        if j >= b.len() {
            break;
        }
        let first = b[j];
        if first == b'"' || first == b'{' || first == b'[' {
            continue;
        }
        let rest = &s[j..];
        if first.is_ascii_digit()
            || first == b'-'
            || rest.starts_with("true")
            || rest.starts_with("false")
            || rest.starts_with("null")
        {
            continue;
        }
        let end = rest.find([',', '}', ']', '\n']).unwrap_or(rest.len());
        let mut val = rest[..end].trim();
        if let Some(v) = val.strip_suffix('"') {
            val = v.trim_end();
        }
        if val.is_empty() {
            continue;
        }
        out.extend_from_slice(&b[i..j]);
        out.push(b'"');
        out.extend_from_slice(val.as_bytes());
        out.push(b'"');
        i = j + end;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Значение-слово после ключа (`"name": disk-search__ask_my_files"` → `disk-search__ask_my_files`).
fn extract_value_after(s: &str, key: &str) -> Option<String> {
    let at = s.find(key)? + key.len();
    let after = s[at..].trim_start().strip_prefix(':')?.trim_start();
    let val: String = after
        .trim_start_matches('"')
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/'))
        .collect();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

/// Первый JSON-объект после ключа (баланс скобок с учётом строк).
fn extract_object_after(s: &str, key: &str) -> Option<String> {
    let at = s.find(key)? + key.len();
    let after = s[at..].trim_start().strip_prefix(':')?.trim_start();
    let start = after.find('{')?;
    let b = after.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut i = start;
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'{' if !in_str => depth += 1,
            b'}' if !in_str => {
                depth -= 1;
                if depth == 0 {
                    return Some(after[start..=i].to_string());
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Собрать запрос чата из тела `/v1/chat/completions`.
///
/// `default_thinking` — из конфига (`chat.thinking`), `default_max_tokens` — из
/// `chat.max_tokens` (в Python-версии 600: длинные ответы не влезают в таймаут клиента),
/// `default_temperature` — из `chat.temperature`.
pub fn build_chat_request(
    body: &Value,
    default_thinking: Thinking,
    default_max_tokens: i32,
    default_temperature: f32,
) -> Result<ChatRequest> {
    let messages = body
        .get("messages")
        .and_then(|m| m.as_array())
        .ok_or_else(|| EngineError::Other("в теле нет массива messages".to_string()))?;
    let prompt = build_prompt(messages)?;
    // `tools` есть → агентный вызов: собираем промпт с описанием функций и ждём
    // `<tool_call>`. MCP/RAG `tools` не передают — обычный текстовый промпт.
    let tools = body
        .get("tools")
        .and_then(|t| t.as_array())
        .filter(|a| !a.is_empty());
    let (prompt, tools_enabled) = match tools {
        Some(tools) => (build_prompt_tools(messages, tools)?, true),
        None => (prompt, false),
    };
    let n_predict = body
        .get("max_tokens")
        .or_else(|| body.get("n_predict"))
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .unwrap_or(default_max_tokens)
        .max(1);
    let temperature = body
        .get("temperature")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(default_temperature);
    let model = body
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("chat")
        .to_string();
    let thinking = thinking_for(&model, body, default_thinking);
    Ok(ChatRequest {
        prompt,
        n_predict,
        temperature,
        thinking,
        model,
        tools_enabled,
    })
}
