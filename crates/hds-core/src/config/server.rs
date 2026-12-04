//! Server-профиль: типизированный вид `config.yaml`
//! (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6», §2.3 паттерн 2).
//!
//! Общие секции плюс то, что принадлежит **только server**: доступ (`access`),
//! аудит (`audit`), очередь тяжёлых RAG (`queue`) и rate-limit.
//! `agent` и `anonymize` здесь отсутствуют осознанно: анонимная зона — desktop-
//! функциональность, а её появление в server-конфиге не должно ломать разбор
//! (незнакомые ключи serde игнорирует).

use serde::Deserialize;
use serde_yaml::Value;

use super::schema::{
    AccessConfig, AgentConfig, ChatConfig, ChunkConfig, DbConfig, EmbeddingConfig, HttpConfig,
    IndexConfig, McpHttpConfig, RerankConfig, SearchConfig, UiConfig, WatchConfig,
};
use super::Profile;

/// Конфиг server-профиля (службы, системный каталог состояния, headless-UI).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct ServerConfig {
    /// `db_path` (ключ верхнего уровня) — абсолютный или относительно `state_dir`.
    pub db_path: Option<String>,
    /// `index:` — корни, исключения, CLIP, пределы размера и чанков, OCR.
    pub index: IndexConfig,
    /// `chunk:` — размер чанка и перекрытие.
    pub chunk: ChunkConfig,
    /// `watch:` — демон `hds watch` (debounce, сверка при старте).
    pub watch: WatchConfig,
    /// `db:` — параметры подключения.
    pub db: DbConfig,
    /// `embedding:` — клиент фасада `:8011`.
    pub embedding: EmbeddingConfig,
    /// `search:` — RRF и сниппеты.
    pub search: SearchConfig,
    /// `chat:` — чат-роль.
    pub chat: ChatConfig,
    /// `ui:` — адрес веб-интерфейса (за reverse-proxy).
    pub ui: UiConfig,
    /// `mcp_http:` — общий MCP-сервер disk-search.
    pub mcp_http: McpHttpConfig,
    /// `http:` — пределы HTTP-сервера UI/MCP (тело, соединения, таймаут чтения).
    pub http: HttpConfig,
    /// `trusted_proxy` — доверять `X-Forwarded-For`/`Proto` (дефолт `false`).
    pub trusted_proxy: bool,
    /// `rerank:` — реранкер `ask_my_files` (домен `hds-search`).
    pub rerank: RerankConfig,
    /// `access:` — **только server**: пользователи и токены (M1).
    pub access: AccessConfig,
    /// `agent:` — анонимная зона. Сама зона — desktop-функциональность, но ключ
    /// `agent.enabled` читается независимо от профиля (`hds-mcp::agent`), поэтому
    /// поле разбирается и здесь — иначе типизированный вид разошёлся бы с `dig`.
    pub agent: Option<AgentConfig>,
    /// `audit:` — разбор в `hds_core::audit` (M3).
    pub audit: Option<Value>,
    /// `queue:` — разбор в `hds_core::queue` (M4).
    pub queue: Option<Value>,
    /// `rate_limit:` — разбор в `hds_core::ratelimit` (M3).
    pub rate_limit: Option<Value>,
}

impl ServerConfig {
    /// Профиль этого вида.
    pub fn profile(&self) -> Profile {
        Profile::Server
    }
}
