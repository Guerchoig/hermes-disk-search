//! A5 — фасад OpenAI-совместимого HTTP `:8010–8012` (ядро без сети: маршрутизация,
//! сборка запроса к cluster API, ответы и режимы размышлений).
//!
//! Зачем фасад: замер A3 показал, что **кросс-процессной адресации инстансов нет** —
//! другие процессы (`index`/`watch`, `mcp-http`, `ui`, внешние агенты) не видят
//! инстансы `llm-host`, поэтому единственный гарантированный способ обращаться к
//! чату/эмбеддингам — HTTP-фасад на тех же портах, что были у `llama-server`.
//!
//! Что здесь есть (проверяется тестами без движка — см. `tests/facade_core.rs`):
//! * маршрутизация как у `llama-server` (`/health`, `/props`, `/v1/models`,
//!   `/v1/chat/completions`, `/v1/embeddings`, `/v1/rerank`);
//! * сборка `prompt` из OpenAI-сообщений. **Факт замера (`hds-llama-tools/src/bin/chat_probe`):**
//!   cluster `chat_complete` принимает готовый `prompt`, но движок **сам применяет
//!   шаблон чата модели** (плоский текст на ~100 символов дал 56 токенов входа,
//!   ChatML-маркеры добавили ещё 12 — значит шаблон накладывается поверх).
//!   Отсюда правило фасада: маркеры шаблона не ставим, история сводится в один
//!   текст (system → первым абзацем), как это делала Python-версия в RAG-запросах;
//! * режимы размышлений (`chat` → `reasoning=off`, `chat-think` → `on` + видимый
//!   формат, `chat_template_kwargs.enable_thinking`/`reasoning` в теле — приоритетнее);
//! * ответы в форме, которую ждут клиенты (в т.ч. Python-версия): `choices[0].message.content`,
//!   `usage`, а также `reasoning_content`, если размышления включены;
//! * `strip_think` — дословный порт `hds/rag.py::_strip_think` (бывает `thinking=auto`,
//!   когда сервер оставляет размышления прямо в `content`).
//!
//! Чего здесь нет: HTTP-сервер и живая машина живут в `host/` (бинарь `llm_host`
//! только разбирает argv), поэтому решения проверяются тестами без сокетов.

use serde_json::{json, Value};

use crate::error::{EngineError, Result};

mod prompt;
mod route;
mod thinking;

pub use prompt::{
    build_chat_request, build_prompt, build_prompt_tools, parse_tool_calls, ChatRequest,
};
pub use route::{default_port, route, Route, PORTS};
pub use thinking::{reasoning_flags, split_reasoning, strip_think, thinking_for, Thinking};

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

/// Секунды от Unix epoch (для `created` в ответах).
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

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

/// Настройки фасада (из конфига: порты ролей, `chat.thinking`, `chat.max_tokens`,
/// `chat.temperature`, `llm_server.host`).
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    /// Порты по ролям (`chat`/`embedding`/`rerank`).
    pub ports: Vec<(String, u16)>,
    /// Алиасы для `/v1/models` (например `chat`, `chat-think`).
    pub aliases: Vec<String>,
    pub thinking: Thinking,
    pub max_tokens: i32,
    pub temperature: f32,
    /// Обслуживать `/internal/*` (CLI `llm-host`). `false` — отвечаем `403`:
    /// эти маршруты управляют ролями и остановкой процесса, поэтому их нельзя
    /// выставлять наружу (фасад слушает loopback, но лишняя страховка бесплатна).
    pub internal: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            host: "127.0.0.1".to_string(),
            ports: PORTS.iter().map(|(r, p)| (r.to_string(), *p)).collect(),
            aliases: vec![
                "chat".to_string(),
                "chat-think".to_string(),
                "embedding".to_string(),
                "rerank".to_string(),
            ],
            thinking: Thinking::Off,
            max_tokens: 600,
            temperature: 0.2,
            internal: true,
        }
    }
}

impl ServerConfig {
    pub fn port_of(&self, role: &str) -> Option<u16> {
        self.ports.iter().find(|(r, _)| r == role).map(|(_, p)| *p)
    }

    /// Алиасы роли (у чата их два: `chat` и `chat-think`).
    pub fn aliases_of(&self, role: &str) -> Vec<String> {
        self.aliases
            .iter()
            .filter(|a| a.as_str() == role || a.starts_with(&format!("{role}-")))
            .cloned()
            .collect()
    }
}

/// Роль для `/props`: первая поднятая (обычно чат).
fn props_role(cfg: &ServerConfig, backend: &dyn Backend) -> Option<(String, Value)> {
    for (role, _) in &cfg.ports {
        if let Some(props) = backend.props(role) {
            return Some((role.clone(), props));
        }
    }
    None
}

/// Внутренний API управления (`/internal/*`) — для CLI `llm-host` (A6).
///
/// Отдельная ветка, потому что это не инференс: ответы — машинные отчёты
/// (готовый `StatusReport`, список устройств, результат load/unload), а не
/// OpenAI-совместимые формы, и доступны они только при `cfg.internal`.
fn handle_internal(
    req: &crate::http::Request,
    cfg: &ServerConfig,
    backend: &dyn Backend,
    r: Route,
) -> crate::http::Response {
    use crate::http::Response;
    if !cfg.internal {
        return Response::error(
            403,
            "внутренний API выключен (ServerConfig.internal = false): он управляет \
             ролями и остановкой llm-host",
            "forbidden",
        );
    }
    match r {
        Route::InternalStatus => match backend.internal_status() {
            Ok(v) => Response::ok(v),
            Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
        },
        Route::InternalDevices => match backend.internal_devices() {
            Ok(v) => Response::ok(v),
            Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
        },
        Route::InternalStop => match backend.internal_stop() {
            Ok(v) => Response::ok(v),
            Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
        },
        Route::InternalLoad | Route::InternalUnload => {
            let role = match internal_role(req) {
                Ok(r) => r,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            let res = if r == Route::InternalLoad {
                backend.internal_load(&role)
            } else {
                backend.internal_unload(&role)
            };
            match res {
                Ok(v) => Response::ok(v),
                // роль не найдена / состояние не позволяет — это не «не реализовано»
                Err(e) => Response::error(409, &e.to_string(), "server_error"),
            }
        }
        Route::InternalTranscribe => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.internal_transcribe(&body) {
                Ok(v) => Response::ok(v),
                Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
            }
        }
        Route::InternalAnonEnter => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.internal_anon_enter(&body) {
                Ok(v) => Response::ok(v),
                // Владелец не умеет роль — не реализовано; занятый GPU — gpu_busy
                // (машина-код для lease-клиента: повторить позже).
                Err(e) => {
                    if e.to_string().contains("не умеет роль 'anon'") {
                        Response::error(501, &e.to_string(), "not_implemented")
                    } else {
                        Response::error(503, &e.to_string(), "gpu_busy")
                    }
                }
            }
        }
        Route::InternalAnonExit => match backend.internal_anon_exit() {
            Ok(v) => Response::ok(v),
            Err(e) => {
                if e.to_string().contains("не умеет роль 'anon'") {
                    Response::error(501, &e.to_string(), "not_implemented")
                } else {
                    Response::error(409, &e.to_string(), "server_error")
                }
            }
        },
        _ => Response::error(
            400,
            "маршрут не является внутренним",
            "invalid_request_error",
        ),
    }
}

/// Роль из тела внутреннего запроса (`{"role": "chat"}`); пустое тело — `chat`
/// (так `llm-host load` без аргумента работает с чатом, как `llama_server status`).
fn internal_role(req: &crate::http::Request) -> Result<String> {
    if req.body.trim().is_empty() {
        return Ok("chat".to_string());
    }
    let v = crate::http::parse_body(req)?;
    v.get("role")
        .and_then(|r| r.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| crate::error::EngineError::Other("в теле запроса нет поля role".to_string()))
}

/// Ответ внешнего владельца **как есть** (режим `llm_server.mode: facade`).
///
/// Ничего не пересобираем: апстрим — уже OpenAI-совместимый сервер, а любая
/// нормализация потеряла бы его поля (`reasoning_content`, `usage` и пр.).
fn proxy(req: &crate::http::Request, base: &str, r: Route) -> crate::http::Response {
    use crate::http::Response;
    let Some(path) = r.upstream_path() else {
        return Response::error(400, "маршрут не проксируется", "invalid_request_error");
    };
    let url = format!("{}/{}", base.trim_end_matches('/'), path);
    // чат отвечает минутами (RAG-контекст), остальные роли — заметно быстрее
    let timeout = if r == Route::Chat {
        std::time::Duration::from_secs(600)
    } else {
        std::time::Duration::from_secs(120)
    };
    match crate::http::client_json(&req.method, &url, Some(&req.body), timeout) {
        Ok((status, json)) if (200..300).contains(&status) => Response {
            status: 200,
            json,
            sse: None,
        },
        Ok((status, json)) => {
            let msg = json
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("upstream {url} ответил статусом {status}"));
            Response::error(
                if status == 404 { 502 } else { status },
                &msg,
                "server_error",
            )
        }
        Err(e) => Response::error(
            503,
            &format!("upstream {url} недоступен: {e}"),
            "server_error",
        ),
    }
}

/// Обработать HTTP-запрос фасада (без сокетов — тестируется напрямую с подделкой backend).
pub fn handle(
    req: &crate::http::Request,
    cfg: &ServerConfig,
    backend: &dyn Backend,
) -> crate::http::Response {
    use crate::http::Response;
    let r = route(&req.method, &req.path);
    if r.is_internal() {
        return handle_internal(req, cfg, backend, r);
    }
    // режим `llm_server.mode: facade`: роли держит внешний процесс — проксируем как есть
    if let Some(base) = r.role().and_then(|role| backend.upstream(role)) {
        return proxy(req, &base, r);
    }
    match r {
        Route::NotFound => Response {
            status: 404,
            json: not_found_json(&req.path),
            sse: None,
        },
        // внутренние маршруты разобраны выше (`handle_internal`); эта ветка —
        // страховка на случай, если `Route` расширят и забудут обработку
        Route::InternalStatus
        | Route::InternalLoad
        | Route::InternalUnload
        | Route::InternalDevices
        | Route::InternalStop
        | Route::InternalTranscribe
        | Route::InternalAnonEnter
        | Route::InternalAnonExit => Response::error(
            400,
            "внутренний маршрут не обслуживается здесь",
            "invalid_request_error",
        ),
        Route::Health => Response::ok(health_json()),
        Route::Models => Response::ok(models_json(&cfg.aliases, unix_now() as i64)),
        Route::Props => match props_role(cfg, backend) {
            Some((role, props)) => {
                let mut body = props_json(
                    &role,
                    props
                        .get("model_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                    props.get("n_ctx").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    props
                        .get("total_slots")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(1) as i32,
                    &cfg.aliases_of(&role)
                        .first()
                        .cloned()
                        .unwrap_or_else(|| role.clone()),
                );
                // L1 (`W4_REPORT.md` §15): наблюдаемость роли сквозь штатный `/props` —
                // состояние инстанса и занятость движка («кто держит и сколько»), если
                // бэкенд их знает (резидентный `llm-host` знает; режим `facade` — нет).
                if let Value::Object(map) = &mut body {
                    for key in ["state", "busy"] {
                        if let Some(v) = props.get(key) {
                            map.insert(key.to_string(), v.clone());
                        }
                    }
                }
                Response::ok(body)
            }
            None => Response::error(
                503,
                "ни один инстанс фасада не поднят (инстансы стартуют вместе с llm-host)",
                "server_error",
            ),
        },
        Route::Chat => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            let want_stream = body
                .get("stream")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let cr = match build_chat_request(&body, cfg.thinking, cfg.max_tokens, cfg.temperature)
            {
                Ok(r) => r,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.chat(&cr) {
                Ok((text, usage)) => {
                    if want_stream {
                        Response::sse(chat_sse(
                            &cr.model,
                            &text,
                            cr.thinking,
                            usage,
                            cr.tools_enabled,
                        ))
                    } else {
                        Response::ok(chat_response_json_tools(
                            &cr.model,
                            &text,
                            cr.thinking,
                            usage,
                            cr.tools_enabled,
                        ))
                    }
                }
                Err(e) => Response::error(503, &e.to_string(), "server_error"),
            }
        }
        Route::Embeddings => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.embeddings(&body.to_string()) {
                Ok(engine_json) => match validate_embeddings(&engine_json) {
                    Ok(v) => Response::ok(v),
                    Err(e) => Response::error(502, &e.to_string(), "server_error"),
                },
                Err(e) => Response::error(503, &e.to_string(), "server_error"),
            }
        }
        Route::Rerank => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.rerank(&body.to_string()) {
                Ok(engine_json) => match validate_rerank(&engine_json) {
                    Ok(v) => Response::ok(v),
                    Err(e) => Response::error(502, &e.to_string(), "server_error"),
                },
                Err(e) => Response::error(503, &e.to_string(), "server_error"),
            }
        }
    }
}

/// Поднять фасад на портах ролей: поток на порт, общий обработчик.
///
/// `stop` создаёт **владелец** (резидентный `llm-host`): флаг нужен не только
/// `Host::stop`, но и маршруту `/internal/stop` — CLI просит хост завершиться
/// через тот же фасад, без сигналов и отдельного канала.
pub fn serve(
    cfg: &ServerConfig,
    backend: std::sync::Arc<dyn Backend>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Vec<std::thread::JoinHandle<()>>> {
    use std::sync::Arc;
    let mut handles = Vec::new();
    // порты — своя копия: поток должен владеть и конфигом, и строкой роли
    for (role, port) in cfg.ports.clone() {
        let addr = format!("{}:{}", cfg.host, port);
        let listener = std::net::TcpListener::bind(&addr).map_err(|e| {
            EngineError::Other(format!(
                "порт {port} ({role}) не занялся: {e} — возможно, там ещё слушает llama-server \
                 (остановите старые роли или смените порт)"
            ))
        })?;
        let cfg_thread = ServerConfig {
            ports: vec![(role.clone(), port)],
            ..ServerConfig::clone(cfg)
        };
        let backend_thread = Arc::clone(&backend);
        let stop_thread = Arc::clone(&stop);
        println!("[facade] {role}: http://{addr} (эндпоинты /v1/... как у llama-server)");
        handles.push(std::thread::spawn(move || {
            let handler =
                move |req: &crate::http::Request| handle(req, &cfg_thread, &*backend_thread);
            if let Err(e) = crate::http::serve(listener, stop_thread, handler) {
                eprintln!("[facade] сервер роли '{role}' остановлен: {e}");
            }
        }));
    }
    Ok(handles)
}
