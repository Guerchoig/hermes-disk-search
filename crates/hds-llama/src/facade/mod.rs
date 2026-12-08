//! A5 — фасад OpenAI-совместимого HTTP `:8010–8012` (ядро без сети: маршрутизация,
//! сборка запроса к cluster API, ответы и режимы размышлений).
//!
//! Зачем фасад: замер A3 показал, что **кросс-процессной адресации инстансов нет** —
//! другие процессы (`index`/`watch`, `mcp-http`, `ui`, внешние агенты) не видят
//! инстансы `llm-host`, поэтому единственный гарантированный способ обращаться к
//! чату/эмбеддингам — HTTP-фасад на тех же портах, что были у `llama-server`.
//!
//! Что внутри (проверяется тестами без движка — см. `tests/facade_core.rs`):
//! * `route` — маршрутизация как у `llama-server` (`/health`, `/props`, `/v1/models`,
//!   `/v1/chat/completions`, `/v1/embeddings`, `/v1/rerank`) и порты ролей;
//! * `prompt` — сборка `prompt` из OpenAI-сообщений: маркеры шаблона не ставим, история
//!   сводится в один текст (движок применяет шаблон чата сам — факт замера
//!   `hds-llama-tools/src/bin/chat_probe`), плюс разбор `<tool_call>` из ответа модели;
//! * `thinking` — режимы размышлений (`chat` → `reasoning=off`, `chat-think` → `on` с
//!   видимым форматом; `chat_template_kwargs`/`reasoning` в теле приоритетнее алиаса);
//! * `response` — ответы в форме, которую ждут клиенты, SSE-поток и проверки движка;
//! * `backend` — трейт источника инференса (реальный кластер или подделка в тестах);
//! * `server` — HTTP-сервер, внутренний API `/internal/*` и режим `llm_server.mode: facade`.
//!
//! Чего здесь нет: сама живая машина живёт в `host/` (бинарь `llm_host` только разбирает
//! argv), поэтому решения проверяются тестами без сокетов.
//!
//! E (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-28/29): прежний монолит
//! `facade.rs` (1520 строк) разрезан на эти шесть модулей; публичный контур
//! (`hds_llama::facade::*`, 29 имён) держит `tests/facade_paths.rs`.

mod backend;
mod prompt;
mod response;
mod route;
mod server;
mod thinking;

pub use backend::Backend;
pub use prompt::{
    build_chat_request, build_prompt, build_prompt_tools, parse_tool_calls, ChatRequest,
};
pub use response::{
    chat_response_json, chat_response_json_tools, chat_sse, error_json, health_json, models_json,
    not_found_json, props_json, validate_embeddings, validate_rerank, Usage,
};
pub use route::{default_port, route, Route, PORTS};
pub use server::{handle, serve, ServerConfig};
pub use thinking::{reasoning_flags, split_reasoning, strip_think, thinking_for, Thinking};
