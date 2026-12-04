//! Типизированные общие секции конфига (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6»).
//!
//! До этого шага конфиг был «мешком ключей»: `Config = serde_yaml::Value`, доступ
//! через `dig(cfg, "index.roots")`, дефолты размазаны по вызывающим местам, а
//! опечатка в имени сечения (`indx:` вместо `index:`) обнаруживалась только в
//! runtime по «необъяснимому» поведению.
//!
//! Здесь — **типизированный слой поверх того же YAML**: структуры с дефолтами,
//! совпадающими с историческими фолбэками `dig(...)` (это проверяется тестами),
//! и проверка ключей верхнего уровня. `dig()` и `Config = Value` пока остаются
//! (план §5: «сохранить как deprecated»), поэтому 100+ вызовов в других крейтах
//! не ломаются — переход идёт по шагам.
//!
//! Секции, у которых есть собственный разбор в своём крейте
//! (`anonymize.*` — `hds-anonymize::settings`, `transcribe.*` —
//! `hds-transcribe::settings`, `llm_server.*` / `gpu.*` — `hds-llama::config`),
//! здесь намеренно **не дублируются**: они описаны как `Option<serde_yaml::Value>`
//! в `desktop.rs` / `server.rs`.

use serde::Deserialize;

use super::{db_busy_timeout_default, db_read_only_conns_default, Config, Profile};

/// Элемент `index.roots`: строка (проект по умолчанию) или объект `{path, project}`.
///
/// Контракт — `crates/hds-core/src/roots.rs` (M1 §3.1). Разбор в типизированном
/// виде обязан совпадать с [`crate::roots::roots_from_cfg`] — это проверяет тест.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum RootEntry {
    /// `- "D:\\Work"` — проект по умолчанию (имя младшей папки).
    Path(String),
    /// `- { path: "D:\\Work", project: "Sales" }`.
    Entry {
        path: String,
        #[serde(default)]
        project: Option<String>,
    },
}

impl RootEntry {
    /// Путь корня как он записан в конфиге.
    pub fn path(&self) -> &str {
        match self {
            RootEntry::Path(p) => p,
            RootEntry::Entry { path, .. } => path,
        }
    }

    /// Явный проект (`None` — по умолчанию из пути).
    pub fn project(&self) -> Option<&str> {
        match self {
            RootEntry::Path(_) => None,
            RootEntry::Entry { project, .. } => project.as_deref(),
        }
    }
}

/// Секция `index:` — что индексируем.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct IndexConfig {
    /// `index.roots` — корни с проектами.
    pub roots: Vec<RootEntry>,
    /// `index.exclude_dirs` — имена каталогов, которые не обходим.
    pub exclude_dirs: Vec<String>,
    /// `index.exclude_paths` — исключения по пути.
    pub exclude_paths: Vec<String>,
    /// `index.clip` — контентный поиск по картинкам (дефолт `true`, как `hds-search`).
    pub clip: bool,
    /// `index.max_file_mb` — предел размера файла для зеркала агента
    /// (`hds agent sync`, В-3) и обхода конвейера (дефолт 200 МБ — прежний `dig`-фолбэк).
    pub max_file_mb: u64,
    /// `index.max_media_mb` — предел размера медиа при обходе (дефолт 2500 МБ).
    pub max_media_mb: u64,
    /// `index.max_chunks` — лимит чанков на файл (дефолт 3000; `0` — без лимита).
    pub max_chunks: u64,
    /// `index.transcribe` — **устаревший** ключ ASR в индексации. `None` — ключа нет,
    /// поэтому умолчание задаёт потребитель: конвейер и диагностика считают его
    /// выключенным (`false`), а `TranscribeConfig` — включённым (`true`). Как `Option`,
    /// он не «уравнивает» исторически разные фолбэки.
    pub transcribe: Option<bool>,
    /// `index.ocr_tesseract_cmd` — путь к `tesseract` (`None` — искать в `PATH`).
    pub ocr_tesseract_cmd: Option<String>,
    /// `index.ocr_lang` — языки OCR через `+` (дефолт `rus+eng`).
    pub ocr_lang: String,
    /// `index.ocr_tessdata` — каталог `tessdata` (`None` — стандартные каталоги).
    pub ocr_tessdata: Option<String>,
    /// `index.ffmpeg_cmd` — путь к `ffmpeg` (`None` — искать в `PATH`).
    pub ffmpeg_cmd: Option<String>,
    /// `index.clip_vision_model` — vision-ONNX CLIP (`None` — каталог экспорта).
    pub clip_vision_model: Option<String>,
    /// `index.clip_text_model` — text-ONNX CLIP (`None` — каталог экспорта).
    pub clip_text_model: Option<String>,
    /// `index.clip_tokenizer` — `tokenizer.json` (`None` — поиск рядом/в HF-кэше).
    pub clip_tokenizer: Option<String>,
}

impl Default for IndexConfig {
    fn default() -> Self {
        IndexConfig {
            roots: Vec::new(),
            exclude_dirs: Vec::new(),
            exclude_paths: Vec::new(),
            clip: true,
            max_file_mb: 200,
            max_media_mb: 2500,
            max_chunks: 3000,
            transcribe: None,
            ocr_tesseract_cmd: None,
            ocr_lang: "rus+eng".to_string(),
            ocr_tessdata: None,
            ffmpeg_cmd: None,
            clip_vision_model: None,
            clip_text_model: None,
            clip_tokenizer: None,
        }
    }
}

/// Секция `chunk:` — нарезка текста на чанки (порт `hds/chunker.py`).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ChunkConfig {
    /// `chunk.size` — размер чанка в символах (дефолт 800).
    pub size: u64,
    /// `chunk.overlap` — перекрытие соседних чанков (дефолт 120).
    pub overlap: i64,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        ChunkConfig {
            size: 800,
            overlap: 120,
        }
    }
}

/// Секция `watch:` — демон `hds watch` (наблюдение за корнями).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WatchConfig {
    /// `watch.debounce_seconds` — пауза «файл успокоился», с (дефолт 8).
    pub debounce_seconds: u64,
    /// `watch.max_stable_wait` — предел ожидания стабильности файла, с (дефолт 120).
    pub max_stable_wait: u64,
    /// `watch.reconcile_on_start` — сверка индекса с дисками при старте (дефолт `true`).
    pub reconcile_on_start: bool,
}

impl Default for WatchConfig {
    fn default() -> Self {
        WatchConfig {
            debounce_seconds: 8,
            max_stable_wait: 120,
            reconcile_on_start: true,
        }
    }
}

/// Секция `embedding:` — клиент эмбеддингов (фасад `:8011`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct EmbeddingConfig {
    /// `embedding.dim` — размер вектора (дефолт 1024).
    pub dim: i64,
    /// `embedding.base_url` — OpenAI-совместимый адрес.
    pub base_url: String,
    /// `embedding.model`.
    pub model: String,
    /// `embedding.batch_size` (дефолт 64 — `hds_index::embed::DEFAULT_BATCH`).
    pub batch_size: i64,
}

impl Default for EmbeddingConfig {
    fn default() -> Self {
        EmbeddingConfig {
            dim: 1024,
            base_url: "http://127.0.0.1:8011/v1".to_string(),
            model: "text-embedding-bge-m3".to_string(),
            batch_size: 64,
        }
    }
}

/// Секция `db:` — параметры подключения к `index.db` (M4 T1).
///
/// `db_path` — **ключ верхнего уровня**, а не поле этой секции; он вынесен в
/// `DesktopConfig::db_path` / `ServerConfig::db_path`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct DbConfig {
    /// `db.busy_timeout_ms`; `None` — дефолт профиля (`db_busy_timeout_default`).
    pub busy_timeout_ms: Option<i64>,
    /// `db.journal_mode`; `None` — `wal`.
    pub journal_mode: Option<String>,
    /// `db.read_only_conns`; `None` — дефолт профиля (server — true, desktop — false).
    pub read_only_conns: Option<bool>,
}

impl DbConfig {
    /// Разрешённое значение `db.busy_timeout_ms` — ровно как `db_busy_timeout_ms(cfg)`.
    pub fn busy_timeout_ms(&self, profile: Profile) -> i64 {
        self.busy_timeout_ms
            .unwrap_or_else(|| db_busy_timeout_default(profile))
            .max(0)
    }

    /// Разрешённый `db.journal_mode` — ровно как `db_journal_mode(cfg)`.
    pub fn journal_mode(&self) -> String {
        self.journal_mode
            .clone()
            .unwrap_or_else(|| "wal".to_string())
    }

    /// Разрешённый `db.read_only_conns` — ровно как `db_read_only_conns(cfg)`.
    pub fn read_only_conns(&self, profile: Profile) -> bool {
        self.read_only_conns
            .unwrap_or_else(|| db_read_only_conns_default(profile))
    }
}

/// Секция `chat:` — чат-роль (локальный `llm-host` или внешний API, M5).
///
/// Ключи бюджетов ответа (`model`, `temperature`, `max_tokens`, `rag_max_tokens`,
/// `thinking`, `timeout`) разбирает домен поиска (`hds-search::rag`); они описаны
/// здесь, чтобы у домена был **один** разбор вместо `dig` по месту. Умолчания
/// хранятся как `Option`: исторические фолбэки у потребителей разные
/// (`chat.model` — `qwen3.5-9b` в RAG и `?` в диагностике), и типизированный вид
/// не должен их «уравнивать».
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChatConfig {
    /// `chat.provider`: `local` | `remote`; неизвестное → `local` (см. [`ChatConfig::provider`]).
    pub provider: String,
    /// `chat.base_url` — фасад чата (`:8010`).
    pub base_url: String,
    /// `chat.max_context_chars` — лимит контекста RAG (дефолт 14000).
    pub max_context_chars: i64,
    /// `chat.api_key` — Bearer внешнего API. Секрет: в логи и отчёты не печатать.
    pub api_key: Option<String>,
    /// `chat.model` — имя модели в теле запроса; `None` — умолчание потребителя.
    pub model: Option<String>,
    /// `chat.temperature` — температура ответа (`None` — 0.2, фолбэк RAG).
    pub temperature: Option<f64>,
    /// `chat.max_tokens` — потолок вывода роли chat (длинные ответы агентам).
    pub max_tokens: Option<i64>,
    /// `chat.rag_max_tokens` — бюджет ответа RAG; сильнее `chat.max_tokens`.
    pub rag_max_tokens: Option<i64>,
    /// `chat.thinking`: `off` → шаблонно выключить размышления (`None` — `off`).
    pub thinking: Option<String>,
    /// `chat.timeout`, с — таймаут RAG-запроса (`None` — 240).
    pub timeout: Option<i64>,
}

impl Default for ChatConfig {
    fn default() -> Self {
        ChatConfig {
            provider: "local".to_string(),
            base_url: "http://127.0.0.1:8010/v1".to_string(),
            max_context_chars: 14_000,
            api_key: None,
            model: None,
            temperature: None,
            max_tokens: None,
            rag_max_tokens: None,
            thinking: None,
            timeout: None,
        }
    }
}

impl ChatConfig {
    /// Нормализованный провайдер: `remote` или `local` (как `chat_provider(cfg)`).
    pub fn provider(&self) -> &'static str {
        if self.provider.trim().eq_ignore_ascii_case("remote") {
            "remote"
        } else {
            "local"
        }
    }

    /// Бюджет ответа RAG: `chat.rag_max_tokens`, иначе `chat.max_tokens`, иначе 600.
    ///
    /// Ровно как прежний фолбэк `hds-search::rag::chat_payload`.
    pub fn rag_max_tokens(&self) -> i64 {
        self.rag_max_tokens.or(self.max_tokens).unwrap_or(600)
    }

    /// `chat.model` с умолчанием потребителя (`None` — ключа нет).
    pub fn model_or<'a>(&'a self, default: &'a str) -> &'a str {
        self.model.as_deref().unwrap_or(default)
    }

    /// `chat.temperature` (дефолт 0.2 — как фолбэк RAG).
    pub fn temperature(&self) -> f64 {
        self.temperature.unwrap_or(0.2)
    }

    /// `chat.thinking` (дефолт `off`).
    pub fn thinking(&self) -> &str {
        self.thinking.as_deref().unwrap_or("off")
    }

    /// `chat.timeout`, с; не меньше 1 (дефолт 240 — фолбэк RAG).
    pub fn timeout_secs(&self) -> u64 {
        self.timeout.unwrap_or(240).max(1) as u64
    }
}

/// Секция `rerank:` — клиент реранкера `ask_my_files` (роль rerank, `/v1/rerank`).
///
/// По умолчанию выключен (`enabled: false`); при недоступности или превышении
/// `max_latency` — деградация без падения (порядок поиска сохраняется).
/// Дефолты — прежние фолбэки `dig` из `hds-search::{rerank,rag}` и диагностики.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct RerankConfig {
    /// `rerank.enabled` — включён ли реранк (дефолт `false`).
    pub enabled: bool,
    /// `rerank.url` — базовый адрес роли (`http://localhost:8012/v1`).
    pub url: String,
    /// `rerank.model` — имя модели в теле `/v1/rerank`.
    pub model: String,
    /// `rerank.timeout` — таймаут запроса, с (дефолт 30).
    pub timeout: i64,
    /// `rerank.max_latency` — предел латентности, с; выше — авто-отключение (15).
    pub max_latency: f64,
}

impl Default for RerankConfig {
    fn default() -> Self {
        RerankConfig {
            enabled: false,
            url: "http://localhost:8012/v1".to_string(),
            model: "bge-reranker-v2-m3".to_string(),
            timeout: 30,
            max_latency: 15.0,
        }
    }
}

impl RerankConfig {
    /// Базовый адрес без хвостового `/` (как прежний `.trim_end_matches('/')`).
    pub fn base_url(&self) -> &str {
        self.url.trim_end_matches('/')
    }

    /// Таймаут запроса, с; не меньше 1 (как прежний `.max(1)`).
    pub fn timeout_secs(&self) -> u64 {
        self.timeout.max(1) as u64
    }
}

/// Секция `search:` — параметры RRF и сниппетов (порт `hds/search.py`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct SearchConfig {
    pub vec_k: usize,
    pub fts_k: usize,
    pub rrf_k: i64,
    pub fts_weight: f64,
    pub vec_weight: f64,
    pub clip_weight: f64,
    pub snippet_chars: usize,
}

impl Default for SearchConfig {
    fn default() -> Self {
        SearchConfig {
            vec_k: 40,
            fts_k: 40,
            rrf_k: 60,
            fts_weight: 1.0,
            vec_weight: 1.0,
            clip_weight: 1.0,
            snippet_chars: 500,
        }
    }
}

/// Секция `ui:` — адрес веб-интерфейса (M2 T3).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UiConfig {
    pub host: String,
    pub port: u16,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig {
            host: "127.0.0.1".to_string(),
            port: 8765,
        }
    }
}

/// Секция `access:` — авторизация (M1).
///
/// Профиль её **не** включает и не выключает: гейт решает только `access.enabled`
/// (`PLAN_SERVER_MULTILUSER.md`, решения 07.10.2026). Поэтому секция разбирается и в
/// desktop-виде — конфиг без `profile:` с `access.enabled: true` обязан включать
/// гейт ровно как раньше (`middleware::auth`, `hds-mcp::auth`).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct AccessConfig {
    /// `access.enabled` — включён ли гейт доступа. **Не** включается профилем:
    /// решает только это значение (`PLAN_SERVER_MULTILUSER.md`, решения 07.10.2026).
    pub enabled: bool,
    /// `access.token_ttl_days` — TTL авто-выданных токенов, дни (`None` — 90).
    pub token_ttl_days: Option<u64>,
}

/// Секция `mcp_http:` — общий MCP-сервер disk-search (streamable-http).
///
/// Один инстанс на машину. Ключи читают UI (`/api/mcp-http`, установка клиента) и
/// `hds mcp-http` (check/start/stop/status). Значения хранятся **как записаны**:
/// нормализацию пути (`/mcp`, срезание `/`) каждый потребитель делает сам — шаг 6
/// плана переносит чтение на типизированный вид без изменения поведения.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct McpHttpConfig {
    /// `mcp_http.host` (дефолт `127.0.0.1`).
    pub host: String,
    /// `mcp_http.port` (дефолт 8787).
    pub port: u16,
    /// `mcp_http.path` — путь эндпоинта (дефолт `/mcp`).
    pub path: String,
    /// `mcp_http.start_timeout` — ожидание старта, с (дефолт 30).
    pub start_timeout: u64,
}

impl Default for McpHttpConfig {
    fn default() -> Self {
        McpHttpConfig {
            host: "127.0.0.1".to_string(),
            port: 8787,
            path: "/mcp".to_string(),
            start_timeout: 30,
        }
    }
}

/// Секция `http:` — пределы HTTP-сервера UI/MCP (M3 T4, F8).
///
/// Читается обоими интерфейсами через `hds_core::net`; дефолты — прежние
/// `dig`-фолбэки: тело 512 КиБ, 32 соединения, таймаут чтения 30 с.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HttpConfig {
    /// `http.max_body_kb` — лимит тела запроса, КиБ (`0` — без лимита).
    pub max_body_kb: u64,
    /// `http.max_conns` — предел одновременных соединений (`0` — без предела).
    pub max_conns: u64,
    /// `http.read_timeout_sec` — таймаут чтения запроса, с (`0` — без таймаута).
    pub read_timeout_sec: u64,
}

impl Default for HttpConfig {
    fn default() -> Self {
        HttpConfig {
            max_body_kb: 512,
            max_conns: 32,
            read_timeout_sec: 30,
        }
    }
}

/// Секция `agent:` — анонимная зона (TR-6.x, TR-8.3). Функциональность desktop-профиля,
/// но **ключ** читается независимо от профиля (`hds-mcp::agent` спрашивает
/// `agent.enabled` до всякой проверки профиля), поэтому поле есть в обеих структурах:
/// разбор обязан давать то же значение, что прежний `dig`.
///
/// Здесь только ключи, которые читает `hds-core` (`roots::agent_enabled`,
/// `agent_root`); полный разбор — `hds-agent::settings`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct AgentConfig {
    pub enabled: bool,
    pub root: Option<String>,
}

/// Известные секции (и ключи) верхнего уровня.
///
/// Список собран по факту: `dig(cfg, "<секция>.*")` во всех крейтах плюс
/// `config.example.yaml` / `server_config.example.yaml`. Он намеренно **шире**
/// типизированных структур: задача проверки — поймать опечатку в имени секции,
/// а не запретить незнакомое.
pub const KNOWN_TOP_LEVEL: &[&str] = &[
    "access",
    "agent",
    "anonymize",
    "audit",
    "auto_transcribe",
    "chat",
    "chunk",
    "cline",
    "db",
    "db_path",
    "diarization",
    "embedding",
    "gpu",
    "http",
    "index",
    "llm",
    "llm_server",
    "mcp_http",
    "profile",
    "queue",
    "rate_limit",
    "rerank",
    "search",
    "transcribe",
    "trusted_proxy",
    "ui",
    "watch",
];

/// Неизвестные ключи верхнего уровня — кандидаты в опечатки (`indx:` вместо `index:`).
///
/// Возвращает имена в порядке появления в файле; пусто — всё известно.
pub fn unknown_top_level(cfg: &Config) -> Vec<String> {
    let Some(map) = cfg.as_mapping() else {
        return Vec::new();
    };
    map.keys()
        .filter_map(|k| k.as_str())
        .filter(|k| !KNOWN_TOP_LEVEL.contains(k))
        .map(|k| k.to_string())
        .collect()
}
