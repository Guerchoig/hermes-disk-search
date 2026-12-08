//! Ответы фасада: JSON в форме, которую ждут клиенты (`llama-server` и Python-версия),
//! SSE-поток чата и проверка ответов движка для `/v1/embeddings` и `/v1/rerank`.
//!
//! Вынесено из `facade.rs` (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-29).
//! Своего `unix_now` нет — берётся из `crate::resident` (§2 п.11: тело идентично).

use serde_json::{json, Value};

use super::prompt::parse_tool_calls;
use super::thinking::{split_reasoning, strip_think, Thinking};
use crate::error::{EngineError, Result};
use crate::resident::unix_now;

/// Токены для блока `usage` (из метрик движка).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
}

impl Usage {
    pub fn total(&self) -> i32 {
        self.prompt_tokens + self.completion_tokens
    }

    pub fn to_json(&self) -> Value {
        json!({
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "total_tokens": self.total(),
        })
    }
}

/// `GET /health` — как у `llama-server`: `{"status":"ok"}` (Python-версия проверяет
/// только 2xx-код, но формат полезен и UI).
pub fn health_json() -> Value {
    json!({ "status": "ok" })
}

/// `GET /props` — то, по чему Python-версия (`hds/llama_server.py::probe`) узнаёт
/// «свой» инстанс: `total_slots >= 1`, `model_path` (сверяется с ожидаемым GGUF) и
/// `n_ctx`/`default_generation_settings.n_ctx` (для `ctx_actual` в UI).
pub fn props_json(role: &str, model_path: &str, n_ctx: i32, n_parallel: i32, alias: &str) -> Value {
    json!({
        "role": role,
        "model_path": model_path,
        "model": model_path,
        "alias": alias,
        "total_slots": n_parallel.max(1),
        "n_ctx": n_ctx,
        "default_generation_settings": { "n_ctx": n_ctx, "n_parallel": n_parallel.max(1) },
        "facade": "hds-llm-host",
    })
}

/// `GET /v1/models` — алиасы ролей (`chat`, `chat-think`, `embedding`, `rerank`).
pub fn models_json(aliases: &[String], created: i64) -> Value {
    json!({
        "object": "list",
        "data": aliases.iter().map(|a| json!({
            "id": a, "object": "model", "created": created, "owned_by": "hds",
        })).collect::<Vec<_>>(),
    })
}

/// Ошибка в форме OpenAI (её же отдаёт `llama-server`).
pub fn error_json(message: &str, kind: &str) -> Value {
    json!({ "error": { "message": message, "type": kind, "code": Value::Null } })
}

/// 404 с подсказкой, какие пути поддержаны.
pub fn not_found_json(path: &str) -> Value {
    error_json(
        &format!(
            "неизвестный путь {path}; поддержаны /health, /props, /v1/models, \
             /v1/chat/completions, /v1/embeddings, /v1/rerank"
        ),
        "invalid_request_error",
    )
}

/// Ответ `/v1/chat/completions`.
///
/// * `thinking = off` → из `content` вырезаются inline-размышления (`strip_think`,
///   как в Python-версии: при `auto` сервер иногда оставляет их в тексте);
/// * `thinking = on` → текст отдаём как есть (размышления видны — это и есть
///   `chat-think`), в `reasoning_content` дублируем их отдельно, чтобы клиенты,
///   умеющие показывать размышления, могли это делать.
pub fn chat_response_json(model: &str, text: &str, thinking: Thinking, usage: Usage) -> Value {
    let (reasoning, content) = split_reasoning(text);
    let mut message = json!({ "role": "assistant", "content": content });
    if thinking == Thinking::On {
        if let Some(r) = reasoning {
            if !r.is_empty() {
                message["reasoning_content"] = json!(r);
            }
        }
    }
    json!({
        "id": "chatcmpl-hds",
        "object": "chat.completion",
        "created": unix_now(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": "stop",
        }],
        "usage": usage.to_json(),
    })
}

/// Ответ `/v1/chat/completions` с поддержкой `tool_calls` (агентный вызов).
///
/// Если в запросе были `tools` и модель выдала блоки `<tool_call>`, возвращаем
/// `message.tool_calls` и `finish_reason = "tool_calls"` (размышления из `content`
/// вырезаются). Иначе — обычный ответ (`chat_response_json`).
pub fn chat_response_json_tools(
    model: &str,
    text: &str,
    thinking: Thinking,
    usage: Usage,
    tools_enabled: bool,
) -> Value {
    if !tools_enabled {
        return chat_response_json(model, text, thinking, usage);
    }
    let (content, calls) = parse_tool_calls(&strip_think(text));
    if calls.is_empty() {
        return chat_response_json(model, text, thinking, usage);
    }
    let content = if content.is_empty() {
        Value::Null
    } else {
        json!(content)
    };
    let message = json!({ "role": "assistant", "content": content, "tool_calls": calls });
    json!({
        "id": "chatcmpl-hds",
        "object": "chat.completion",
        "created": unix_now(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": "tool_calls",
        }],
        "usage": usage.to_json(),
    })
}

/// SSE-поток `/v1/chat/completions` в формате OpenAI.
///
/// Движок отдаёт ответ целиком (стриминга в C-API нет), поэтому «стримим» его
/// несколькими чанками: роль+контент → `tool_calls` (если есть) → финальный
/// `finish_reason` → `usage` → `[DONE]`. Клиенту (Cline и др.) важен формат SSE,
/// а не покадровая генерация.
pub fn chat_sse(
    model: &str,
    text: &str,
    thinking: Thinking,
    usage: Usage,
    tools_enabled: bool,
) -> String {
    fn chunk(out: &mut String, model: &str, delta: Value, finish: Value) {
        let v = json!({
            "id": "chatcmpl-hds",
            "object": "chat.completion.chunk",
            "created": unix_now(),
            "model": model,
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
        });
        out.push_str("data: ");
        out.push_str(&v.to_string());
        out.push_str("\n\n");
    }

    let (reasoning, answer) = split_reasoning(text);
    let (content, calls) = if tools_enabled {
        let (c, calls) = parse_tool_calls(&answer);
        if calls.is_empty() {
            (answer, Vec::new())
        } else {
            (c, calls)
        }
    } else {
        (answer, Vec::new())
    };

    let mut out = String::new();
    if thinking == Thinking::On {
        if let Some(r) = &reasoning {
            if !r.is_empty() {
                chunk(
                    &mut out,
                    model,
                    json!({ "reasoning_content": r }),
                    Value::Null,
                );
            }
        }
    }
    chunk(
        &mut out,
        model,
        json!({ "role": "assistant", "content": content }),
        Value::Null,
    );
    if !calls.is_empty() {
        let tc: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                json!({
                    "index": i,
                    "id": c.get("id").cloned().unwrap_or(Value::Null),
                    "type": "function",
                    "function": {
                        "name": c["function"]["name"].clone(),
                        "arguments": c["function"]["arguments"].clone(),
                    }
                })
            })
            .collect();
        chunk(&mut out, model, json!({ "tool_calls": tc }), Value::Null);
    }
    let finish = if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    chunk(&mut out, model, json!({}), json!(finish));
    // usage-чанк (клиенты с stream_options.include_usage его читают)
    let u = json!({
        "id": "chatcmpl-hds",
        "object": "chat.completion.chunk",
        "created": unix_now(),
        "model": model,
        "choices": [],
        "usage": usage.to_json(),
    });
    out.push_str("data: ");
    out.push_str(&u.to_string());
    out.push_str("\n\n");
    out.push_str("data: [DONE]\n\n");
    out
}

/// Проверить и вернуть JSON эмбеддингов от движка.
///
/// Контракт (как у `llama-server`, и что читает `hds/embedder.py`): `data[i].embedding`
/// — массив чисел; при отсутствии — понятная ошибка вместо тихого «пустого» ответа.
pub fn validate_embeddings(engine_json: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(engine_json).map_err(|e| {
        EngineError::Other(format!("ответ эмбеддингов не JSON ({e}): {engine_json}"))
    })?;
    let data = v.get("data").and_then(|d| d.as_array()).ok_or_else(|| {
        EngineError::Other(format!(
            "в ответе эмбеддингов нет массива data: {engine_json}"
        ))
    })?;
    let with_vec = data
        .iter()
        .filter(|d| d.get("embedding").map(|e| e.is_array()).unwrap_or(false))
        .count();
    if with_vec == 0 {
        return Err(EngineError::Other(format!(
            "в ответе эмбеддингов нет ни одного data[].embedding: {engine_json}"
        )));
    }
    Ok(v)
}

/// Проверить и вернуть JSON реранка (`results[]`, как у `llama-server`).
pub fn validate_rerank(engine_json: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(engine_json)
        .map_err(|e| EngineError::Other(format!("ответ реранка не JSON ({e}): {engine_json}")))?;
    if v.get("results").and_then(|r| r.as_array()).is_none() {
        return Err(EngineError::Other(format!(
            "в ответе реранка нет массива results: {engine_json}"
        )));
    }
    Ok(v)
}
