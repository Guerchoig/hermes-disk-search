//! Маршрутизация фасада: порты ролей по умолчанию и разбор `(метод, путь)` в [`Route`].
//!
//! Вынесено из `facade.rs` (E, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-28).
//! Своих зависимостей у модуля нет: ни `serde_json`, ни `error` — это и есть признак
//! того, что граница проведена по телам, а не по номерам строк.

/// Порты по умолчанию — как у `llama-server` (совместимость клиентов сохраняем).
pub const PORTS: [(&str, u16); 3] = [("chat", 8010), ("embedding", 8011), ("rerank", 8012)];

/// Порт роли по умолчанию (`0` — роли нет в фасаде).
pub fn default_port(role: &str) -> u16 {
    PORTS
        .iter()
        .find(|(r, _)| *r == role)
        .map(|(_, p)| *p)
        .unwrap_or(0)
}

/// Маршрут запроса (по методу и пути без query-строки).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Health,
    Props,
    Models,
    Chat,
    Embeddings,
    Rerank,
    /// A6: внутренний API управления (`/internal/*`) — для CLI `llm-host`.
    InternalStatus,
    InternalLoad,
    InternalUnload,
    InternalDevices,
    InternalStop,
    /// W3: транскрибация через владельца GPU (роль whisper).
    InternalTranscribe,
    /// P3: lease анонимизации (роль `anon`) — вход.
    InternalAnonEnter,
    /// P3: lease анонимизации — выход (идемпотентный).
    InternalAnonExit,
    /// Не нашли — 404 с понятным текстом.
    NotFound,
}

impl Route {
    /// Роль инстанса, которого требует маршрут (`None` — общая информация).
    pub fn role(&self) -> Option<&'static str> {
        match self {
            Route::Chat => Some("chat"),
            Route::Embeddings => Some("embedding"),
            Route::Rerank => Some("rerank"),
            _ => None,
        }
    }

    /// Нужен ли телу запроса JSON.
    pub fn needs_body(&self) -> bool {
        matches!(
            self,
            Route::Chat
                | Route::Embeddings
                | Route::Rerank
                | Route::InternalLoad
                | Route::InternalUnload
                | Route::InternalTranscribe
                | Route::InternalAnonEnter
        )
    }

    /// Внутренний маршрут управления (не для внешних клиентов).
    ///
    /// Их обслуживает **только** фасад на loopback: снаружи они позволяют
    /// выгрузить чужие роли и остановить хост, поэтому при
    /// `ServerConfig.internal = false` отвечаем `403`.
    pub fn is_internal(&self) -> bool {
        matches!(
            self,
            Route::InternalStatus
                | Route::InternalLoad
                | Route::InternalUnload
                | Route::InternalDevices
                | Route::InternalStop
                | Route::InternalTranscribe
                | Route::InternalAnonEnter
                | Route::InternalAnonExit
        )
    }

    /// Путь апстрима для режима `llm_server.mode: facade` (без `/v1`).
    pub fn upstream_path(&self) -> Option<&'static str> {
        match self {
            Route::Chat => Some("chat/completions"),
            Route::Embeddings => Some("embeddings"),
            Route::Rerank => Some("rerank"),
            _ => None,
        }
    }
}

/// Разбор маршрута: пути с `/v1` и без него (клиенты ходят и так, и так).
pub fn route(method: &str, path: &str) -> Route {
    let p = path.split('?').next().unwrap_or("").trim_end_matches('/');
    let m = method.to_ascii_uppercase();
    match (m.as_str(), p) {
        (_, "/health") | (_, "/v1/health") => Route::Health,
        ("GET", "/props") | ("GET", "/v1/props") => Route::Props,
        ("GET", "/models") | ("GET", "/v1/models") => Route::Models,
        ("POST", "/chat/completions") | ("POST", "/v1/chat/completions") => Route::Chat,
        ("POST", "/embeddings") | ("POST", "/v1/embeddings") => Route::Embeddings,
        ("POST", "/rerank") | ("POST", "/v1/rerank") | ("POST", "/v1/rerank/rerank") => {
            Route::Rerank
        }
        ("GET", "/internal/status") | ("GET", "/v1/internal/status") => Route::InternalStatus,
        ("GET", "/internal/devices") | ("GET", "/v1/internal/devices") => Route::InternalDevices,
        ("POST", "/internal/load") | ("POST", "/v1/internal/load") => Route::InternalLoad,
        ("POST", "/internal/unload") | ("POST", "/v1/internal/unload") => Route::InternalUnload,
        ("POST", "/internal/stop") | ("POST", "/v1/internal/stop") => Route::InternalStop,
        ("POST", "/internal/transcribe") | ("POST", "/v1/internal/transcribe") => {
            Route::InternalTranscribe
        }
        ("POST", "/internal/anon/enter") | ("POST", "/v1/internal/anon/enter") => {
            Route::InternalAnonEnter
        }
        ("POST", "/internal/anon/exit") | ("POST", "/v1/internal/anon/exit") => {
            Route::InternalAnonExit
        }
        _ => Route::NotFound,
    }
}
