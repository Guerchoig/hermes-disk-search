//! Desktop-профиль: типизированный вид `config.yaml`
//! (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6», §2.3 паттерн 2).
//!
//! Здесь собраны общие секции плюс то, что принадлежит **только desktop**:
//! анонимная зона (`agent`) и анонимизация. Секции, у которых есть собственный
//! разбор в своём крейте (`anonymize.*` — `hds-anonymize::settings`,
//! `transcribe.*` — `hds-transcribe::settings`, `llm_server.*` / `gpu.*` —
//! `hds-llama::config`), остаются как `serde_yaml::Value`: дублировать их
//! парсеры на шаге 6 незачем, а «мешок ключей» они уже не образуют.

use serde::Deserialize;
use serde_yaml::Value;

use super::schema::{
    AccessConfig, AgentConfig, ChatConfig, ChunkConfig, DbConfig, EmbeddingConfig, HttpConfig,
    IndexConfig, McpHttpConfig, RerankConfig, SearchConfig, UiConfig, WatchConfig,
};
use super::Profile;

/// Конфиг desktop-профиля (одиночная машина, состояние рядом с программой).
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct DesktopConfig {
    /// `db_path` (ключ верхнего уровня) — абсолютный или относительно `state_dir`.
    pub db_path: Option<String>,
    /// `index:` — корни, исключения, CLIP, пределы размера и чанков, OCR.
    pub index: IndexConfig,
    /// `chunk:` — размер чанка и перекрытие.
    pub chunk: ChunkConfig,
    /// `watch:` — демон `hds watch` (debounce, сверка при старте).
    pub watch: WatchConfig,
    /// `db:` — параметры подключения (busy timeout, journal, read-only).
    pub db: DbConfig,
    /// `embedding:` — клиент фасада `:8011`.
    pub embedding: EmbeddingConfig,
    /// `search:` — RRF и сниппеты.
    pub search: SearchConfig,
    /// `chat:` — чат-роль.
    pub chat: ChatConfig,
    /// `ui:` — адрес веб-интерфейса.
    pub ui: UiConfig,
    /// `mcp_http:` — общий MCP-сервер disk-search.
    pub mcp_http: McpHttpConfig,
    /// `http:` — пределы HTTP-сервера UI/MCP (тело, соединения, таймаут чтения).
    pub http: HttpConfig,
    /// `trusted_proxy` — доверять `X-Forwarded-For`/`Proto` (дефолт `false`).
    pub trusted_proxy: bool,
    /// `rerank:` — реранкер `ask_my_files` (домен `hds-search`).
    pub rerank: RerankConfig,
    /// `access:` — гейт доступа. Секция есть и в desktop-профиле: включение гейта
    /// решает только `access.enabled` (`PLAN_SERVER_MULTILUSER.md`), профиль — нет.
    pub access: Option<AccessConfig>,
    /// `agent:` — анонимная зона. **Только desktop**; полный разбор —
    /// `hds-agent::settings`.
    pub agent: Option<AgentConfig>,
    /// `anonymize:` — разбор в `hds-anonymize::settings`.
    pub anonymize: Option<Value>,
    /// `transcribe:` — разбор в `hds-transcribe::settings`.
    pub transcribe: Option<Value>,
}

impl DesktopConfig {
    /// Профиль этого вида.
    pub fn profile(&self) -> Profile {
        Profile::Desktop
    }
}
