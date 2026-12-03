//! `hds-mcp` — MCP-сервер disk-search (`MIGRATION_PLAN_RUST.md` §4.1 W1, порт
//! `hds/mcp_server.py`): инструменты поиска/RAG/индексации и stdio-транспорт.
//!
//! Инструменты (`tools.rs`) возвращают готовые строки, как Python; описания и схемы
//! (`schema.rs`) совпадают с `mcp_server.py`; транспорт (`server.rs`) — NDJSON
//! JSON-RPC 2.0. Streamable-http (`mcp_http.py`) — следующий шаг W1.

#![forbid(unsafe_code)]

pub mod agent;
pub mod auth;
pub mod http;
pub mod schema;
pub mod scope;
pub mod server;
pub mod tools;

pub use agent::{AgentSecrets, AgentToken};
pub use auth::{resolve_bearer, AuthEnv};
pub use http::{is_heavy_request, run_http, run_http_listener};
pub use scope::Scope;
pub use server::{handle, handle_line, handle_scoped, run_stdio, AGENT_INSTRUCTIONS};
