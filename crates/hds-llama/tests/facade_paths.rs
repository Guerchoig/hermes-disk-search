//! E0 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md`): публичные пути фасада.
//! Страховка разреза `facade.rs` (V2-28/29): падает на КОМПИЛЯЦИИ, если реэкспорт потерян.
#![allow(unused_imports)]

use hds_llama::facade::{
    build_chat_request, build_prompt, build_prompt_tools, chat_response_json,
    chat_response_json_tools, chat_sse, default_port, error_json, handle, health_json, models_json,
    not_found_json, parse_tool_calls, props_json, reasoning_flags, route, serve, split_reasoning,
    strip_think, thinking_for, validate_embeddings, validate_rerank, Backend, ChatRequest, Route,
    ServerConfig, Thinking, Usage, PORTS,
};
// корневые реэкспорты крейта (`lib.rs:66`) тоже обязаны остаться
use hds_llama::{
    route as route_root, ChatRequest as ChatRequestRoot, Route as RouteRoot,
    Thinking as ThinkingRoot, Usage as UsageRoot,
};

#[test]
fn facade_public_paths_resolve() {
    assert_eq!(PORTS.len(), 3); // порты — контракт для UI, MCP и внешних агентов
    assert_eq!(default_port("chat"), 8010);
}
