# Архитектурный аудит и план рефакторинга hermes-disk-search

> **Дата:** 2026-12-03  
> **Аудитор:** Principal Software Architect  
> **Объём:** ~130 000 LOC (Rust 267 файлов, Python 122, TypeScript, PowerShell)  
> **Ветка:** `agent-privacy-zone` @ `97ff27c`

---

## 1. Текущая архитектура и диагноз (As-Is)

### 1.1 Слои и потоки данных

```
┌─────────────────────────────────────────────────────────────────────────┐
│                         ИНТЕРФЕЙСЫ (Presentation)                       │
│  hds-ui (HTTP :8765)  hds-cli (CLI)  hds-mcp (MCP :8787)  llm_host     │
│  (:8010-8012)                                                          │
└─────────────────────────────────────────────────────────────────────────┘
                                    │
┌─────────────────────────────────────────────────────────────────────────┐
│                      БИЗНЕС-ЛОГИКА (Application)                        │
│  hds-index (pipeline, watch, transcribe)  hds-search (FTS+vec+CLIP)    │
│  hds-agent (privacy zone, mirror, results)  hds-anonymize (client)     │
└─────────────────────────────────────────────────────────────────────────┘
                                    │
┌─────────────────────────────────────────────────────────────────────────┐
│                         ДАННЫЕ (Infrastructure)                         │
│  hds-core (config, db, access, roots)  hds-extract (sidecar client)    │
│  hds-llama (engine FFI, facade)  hds-clip (ONNX)  hds-diarize          │
└─────────────────────────────────────────────────────────────────────────┘
                                    │
┌─────────────────────────────────────────────────────────────────────────┐
│                      ВНЕШНИЕ ПРОЦЕССЫ (Sidecars)                        │
│  Python: hds_extract, hds_anonymize, hds_transcribe                    │
│  Node: hds_agent (Cline SDK)                                           │
└─────────────────────────────────────────────────────────────────────────┘
```

### 1.2 Топ-5 критических архитектурных проблем

#### Проблема 1: **Смешение desktop и server профилей в одном коде без чётких границ**

**Файлы:**
- `crates/hds-ui/src/lib.rs` (3093 LOC) — роутер содержит и desktop, и server маршруты
- `crates/hds-core/src/config.rs` (604 LOC) — `Profile::Desktop` vs `Profile::Server` размазан по всему коду
- `crates/hds-mcp/src/http.rs` (1306 LOC) — `access.enabled` проверяется в каждом маршруте

**Суть:** Профиль (`desktop`/`server`) — это **runtime-флаг**, а не **архитектурная граница**. Код проверяет `profile.is_server()` в десятках мест, но нет чёткого разделения: какие модули/маршруты/функции принадлежат только desktop, только server, или общие.

**Примеры:**
- `hds-ui/src/lib.rs:1939-2169` — маршруты агента (`/api/agent/*`) проверяют `agent::gate()` → `available()` → `profile != Server`. Но эти маршруты **физически присутствуют** в server-бинаре, просто возвращают 403.
- `hds-core/src/config.rs:228-240` — `state_dir()` ветвится по профилю, но `project_root()` всегда доступен, и код может случайно использовать его вместо `state_dir()`.
- `hds-mcp/src/http.rs:74-126` — `access.enabled` проверяется в каждом маршруте отдельно, нет единого middleware.

**Последствия:**
- Server-поставка содержит desktop-код (агент, анонимизация), который «отключён» только флагом — это attack surface.
- Desktop-поставка содержит server-код (access, audit, rate-limit), который не нужен.
- Невозможно собрать «чистый» desktop или «чистый» server бинарь.

---

#### Проблема 2: **God Object `hds-ui/src/lib.rs` — 3093 LOC, 37 pub, роутер + бизнес-логика + инфраструктура**

**Файл:** `crates/hds-ui/src/lib.rs`

**Суть:** Один файл содержит:
- HTTP-роутер (`route_full`, 1885-2367) — 482 строки
- Гейты доступа (`ui_auth_gate`, `ui_user_gate`, `ui_gate_config`) — 200 строк
- Бизнес-логика (`status_json`, `search_json`, `ask_json`, `index_action`, `watch_json`, `llm_host_restart`, `chat_model_json`, `mcp_http_action`, `services_json`) — 1500+ строк
- Инфраструктура (`read_request`, `write_reply`, `spawn_detached`, `process_alive`) — 300 строк
- Утилиты (`pct_decode`, `qp`, `body_list`, `civil_from_days`) — 100 строк

**Последствия:**
- Невозможно тестировать бизнес-логику без HTTP-стека.
- Невозможно переиспользовать логику в CLI или MCP без копипасты.
- Изменение одного маршрута требует перекомпиляции всего крейта.

---

#### Проблема 3: **Дублирование логики «поиск + RAG» в UI, MCP и CLI**

**Файлы:**
- `crates/hds-ui/src/lib.rs:320-387` — `search_json`, `ask_json`
- `crates/hds-mcp/src/tools.rs` (462 LOC) — `search_local_files`, `ask_my_files`
- `crates/hds-cli/src/cmd/search.rs`, `ask.rs` — CLI-обёртки

**Суть:** Все три интерфейса делают одно и то же:
1. Загружают конфиг (`load()`)
2. Открывают БД (`connect_ro`)
3. Создают `Embedder` и `Sidecar`
4. Вызывают `hds_search::search` / `hds_search::ask`
5. Сериализуют результат

**Последствия:**
- Изменение логики поиска требует правок в 3 местах.
- Нет единой точки для rate-limiting, кэширования, метрик.
- Sidecar запускается/останавливается на каждый запрос (нет pooling).

---

#### Проблема 4: **Циклическая зависимость `hds-mcp::server ↔ hds-mcp::schema`**

**Файлы:**
- `crates/hds-mcp/src/server.rs` — `use crate::schema`
- `crates/hds-mcp/src/schema.rs` — `use crate::server::Scope`

**Суть:** `server.rs` вызывает `schema::tool_list_scoped()` и `schema::call_scoped()`, а `schema.rs` использует `server::Scope` для фильтрации инструментов.

**Последствия:**
- Невозможно тестировать `schema` без `server`.
- Невозможно вынести `Scope` в отдельный модуль без рефакторинга.

---

#### Проблема 5: **Конфигурация — «мешок ключей» без типизации и валидации**

**Файлы:**
- `config.yaml` (14878 байт) — 200+ строк, 15+ секций
- `server_config.example.yaml` (6106 байт) — отдельный шаблон для server
- `config.example.yaml` (58459 байт) — desktop-шаблон
- `crates/hds-core/src/config.rs` — `Config = serde_yaml::Value` (нет типизации)
- `crates/hds-llama/src/config.rs` (1828 LOC) — отдельный парсер для llm-host
- `crates/hds-anonymize/src/settings.rs` (350 LOC) — отдельный парсер для anonymize
- `crates/hds-transcribe/src/settings.rs` (1087 LOC) — отдельный парсер для transcribe

**Суть:** 
- `Config` — это `serde_yaml::Value`, доступ через `dig(cfg, "index.roots")` — строковые ключи, нет типизации.
- Каждый подпроект парсит конфиг самостоятельно: `hds-llama::config`, `hds-anonymize::settings`, `hds-transcribe::settings`.
- Два шаблона (`config.example.yaml` и `server_config.example.yaml`) — источник рассинхрона (инцидент 0.20.5: server не наследовал `exclude_dirs`).

**Последствия:**
- Опечатка в ключе (`index.root` вместо `index.roots`) обнаруживается только в runtime.
- Нет единой схемы конфига — невозможно сгенерировать документацию или валидировать.
- Desktop и server конфиги расходятся.

---

## 2. Целевая архитектура (To-Be)

### 2.1 Структура директорий

```
crates/
├── hds-core/                 # Общее ядро (без изменений по составу)
│   ├── src/
│   │   ├── config/           # Типизированный конфиг (новое)
│   │   │   ├── mod.rs        # Config, Profile, load, load_cached
│   │   │   ├── schema.rs     # ConfigSchema (валидация, дефолты)
│   │   │   ├── desktop.rs    # DesktopConfig (типизированный)
│   │   │   └── server.rs     # ServerConfig (типизированный)
│   │   ├── db.rs             # БД (без изменений)
│   │   ├── access.rs         # Доступ (без изменений)
│   │   ├── roots.rs          # Корни (без изменений)
│   │   └── ...
│
├── hds-search/               # Поиск (без изменений)
├── hds-index/                # Индексация (без изменений)
│
├── hds-app/                  # НОВЫЙ: Application Services (use cases)
│   ├── src/
│   │   ├── lib.rs
│   │   ├── search_service.rs # SearchService: search, ask (единая логика)
│   │   ├── index_service.rs  # IndexService: start, stop, status
│   │   ├── agent_service.rs  # AgentService: projects, mirror, results
│   │   └── context.rs        # AppContext: cfg, db, embedder, sidecar pool
│
├── hds-ui/                   # HTTP UI (тонкий слой)
│   ├── src/
│   │   ├── lib.rs            # Только сборка роутера
│   │   ├── routes/           # Маршруты (тонкие обёртки над hds-app)
│   │   │   ├── mod.rs
│   │   │   ├── status.rs
│   │   │   ├── search.rs
│   │   │   ├── agent.rs
│   │   │   └── ...
│   │   ├── middleware/       # Гейты, CSRF, аудит
│   │   │   ├── mod.rs
│   │   │   ├── auth.rs
│   │   │   └── csrf.rs
│   │   └── page.rs           # HTML (без изменений)
│
├── hds-mcp/                  # MCP (тонкий слой)
│   ├── src/
│   │   ├── lib.rs
│   │   ├── server.rs         # Транспорт (без schema)
│   │   ├── schema.rs         # Схемы инструментов (без server)
│   │   ├── scope.rs          # НОВЫЙ: Scope (разрыв цикла)
│   │   └── tools.rs          # Тонкие обёртки над hds-app
│
├── hds-cli/                  # CLI (тонкий слой)
│   └── src/cmd/              # Тонкие обёртки над hds-app
│
└── hds-llama/                # LLM host (без изменений)
```

### 2.2 Правила зависимостей

```
┌─────────────────────────────────────────────────────────────┐
│  Presentation (hds-ui, hds-mcp, hds-cli)                    │
│  - Может: hds-app, hds-core                                 │
│  - Запрещено: hds-index, hds-search, hds-agent напрямую     │
└─────────────────────────────────────────────────────────────┘
                            │
┌─────────────────────────────────────────────────────────────┐
│  Application (hds-app)                                      │
│  - Может: hds-core, hds-index, hds-search, hds-agent, ...   │
│  - Запрещено: hds-ui, hds-mcp, hds-cli                      │
└─────────────────────────────────────────────────────────────┘
                            │
┌─────────────────────────────────────────────────────────────┐
│  Domain (hds-core, hds-index, hds-search, hds-agent, ...)   │
│  - Может: hds-core (и другие domain-крейты)                 │
│  - Запрещено: hds-app, hds-ui, hds-mcp, hds-cli             │
└─────────────────────────────────────────────────────────────┘
                            │
┌─────────────────────────────────────────────────────────────┐
│  Infrastructure (hds-core, hds-extract, hds-llama, ...)     │
│  - Может: только внешние крейты                             │
│  - Запрещено: всё внутреннее, кроме hds-core                │
└─────────────────────────────────────────────────────────────┘
```

### 2.3 Ключевые паттерны

#### Паттерн 1: **Application Service (Use Case)**

Вся бизнес-логика — в `hds-app`, интерфейсы — тонкие обёртки.

```rust
// hds-app/src/search_service.rs
pub struct SearchService {
    ctx: Arc<AppContext>,
}

impl SearchService {
    pub fn search(&self, query: &str, opts: SearchOpts) -> Result<SearchResult> {
        // Единая логика: конфиг, БД, embedder, sidecar, поиск
    }
    
    pub fn ask(&self, question: &str, opts: AskOpts) -> Result<Answer> {
        // Единая логика RAG
    }
}

// hds-ui/src/routes/search.rs
pub fn search_json(svc: &SearchService, query: &str) -> Value {
    svc.search(query, SearchOpts::default()).to_json()
}

// hds-mcp/src/tools.rs
pub fn search_local_files(svc: &SearchService, query: &str) -> String {
    svc.search(query, SearchOpts::default()).to_text()
}
```

#### Паттерн 2: **Profile как тип, а не флаг**

```rust
// hds-core/src/config/mod.rs
pub enum Config {
    Desktop(DesktopConfig),
    Server(ServerConfig),
}

// hds-core/src/config/desktop.rs
pub struct DesktopConfig {
    pub index: IndexConfig,
    pub agent: AgentConfig,  // Только desktop
    pub anonymize: AnonymizeConfig,  // Только desktop
    // ...
}

// hds-core/src/config/server.rs
pub struct ServerConfig {
    pub index: IndexConfig,
    pub access: AccessConfig,  // Только server
    pub audit: AuditConfig,    // Только server
    // ...
}
```

#### Паттерн 3: **Middleware для гейтов**

```rust
// hds-ui/src/middleware/auth.rs
pub fn auth_middleware(req: &Request) -> Result<AuthCtx, Reply> {
    // Единая точка: access.enabled, Bearer, admin/user
}

// hds-ui/src/routes/mod.rs
pub fn route(req: Request) -> Reply {
    let ctx = auth_middleware(&req)?;
    match req.path {
        "/api/search" => search_route(ctx, req),
        "/api/agent/*" => agent_route(ctx, req),  // Только desktop
        // ...
    }
}
```

---

## 3. Атомарный план миграции (Step-by-Step Roadmap)

### Шаг 1: Разрыв цикла `hds-mcp::server ↔ hds-mcp::schema`

**Цель:** Устранить циклическую зависимость, вынеся `Scope` в отдельный модуль.

**Файлы:**
- Создать: `crates/hds-mcp/src/scope.rs`
- Изменить: `crates/hds-mcp/src/server.rs`, `crates/hds-mcp/src/schema.rs`, `crates/hds-mcp/src/lib.rs`

**Инструкции:**
1. Создать `scope.rs` с `pub struct Scope` (перенести из `server.rs`).
2. В `server.rs`: удалить `Scope`, добавить `use crate::scope::Scope`.
3. В `schema.rs`: заменить `use crate::server::Scope` на `use crate::scope::Scope`.
4. В `lib.rs`: добавить `pub mod scope;` и `pub use scope::Scope;`.

**Критерий проверки:**
```powershell
cargo test -p hds-mcp
```

---

### Шаг 2: Выделение `AppContext` — единый контекст приложения

**Цель:** Создать единый контекст (конфиг, БД, embedder, sidecar) для переиспользования в UI/MCP/CLI.

**Файлы:**
- Создать: `crates/hds-app/src/lib.rs`, `crates/hds-app/src/context.rs`
- Изменить: `Cargo.toml` (workspace), `crates/hds-app/Cargo.toml`

**Инструкции:**
1. Создать крейт `hds-app` с зависимостями: `hds-core`, `hds-index`, `hds-search`, `hds-agent`, `hds-anonymize`, `hds-extract`.
2. В `context.rs`:
   ```rust
   pub struct AppContext {
       pub cfg: Config,
       pub db: Connection,  // read-only для читателей
       pub embedder: Embedder,
       pub sidecar: Sidecar,
   }
   
   impl AppContext {
       pub fn new() -> Result<Self> { ... }
       pub fn with_projects(projects: Option<Vec<String>>) -> Result<Self> { ... }
   }
   ```
3. Добавить `hds-app` в workspace `Cargo.toml`.

**Критерий проверки:**
```powershell
cargo build -p hds-app
```

---

### Шаг 3: Выделение `SearchService` — единая логика поиска

**Цель:** Перенести логику поиска из UI/MCP в `hds-app`.

**Файлы:**
- Создать: `crates/hds-app/src/search_service.rs`
- Изменить: `crates/hds-app/src/lib.rs`

**Инструкции:**
1. В `search_service.rs`:
   ```rust
   pub struct SearchService { ctx: Arc<AppContext> }
   
   impl SearchService {
       pub fn search(&self, query: &str, limit: usize, kinds: Option<&[String]>) -> Result<Vec<SearchResult>>;
       pub fn ask(&self, question: &str, limit: usize) -> Result<Answer>;
   }
   ```
2. Перенести логику из `hds-ui/src/lib.rs:320-387` и `hds-mcp/src/tools.rs`.
3. Экспортировать в `lib.rs`.

**Критерий проверки:**
```powershell
cargo test -p hds-app
```

---

### Шаг 4: Рефакторинг `hds-ui` — тонкий роутер

**Цель:** `hds-ui/src/lib.rs` — только роутер, бизнес-логика — в `hds-app`.

**Файлы:**
- Создать: `crates/hds-ui/src/routes/mod.rs`, `crates/hds-ui/src/routes/search.rs`, `crates/hds-ui/src/routes/status.rs`
- Изменить: `crates/hds-ui/src/lib.rs`, `crates/hds-ui/Cargo.toml`

**Инструкции:**
1. Добавить зависимость `hds-app` в `hds-ui/Cargo.toml`.
2. Создать `routes/search.rs`:
   ```rust
   pub fn search_json(svc: &SearchService, query: &str, limit: i64, kinds: &str) -> Value {
       svc.search(query, limit, kinds).to_json()
   }
   ```
3. В `lib.rs`: заменить тело `search_json` на вызов `routes::search::search_json`.
4. Аналогично для `status_json`, `ask_json`.

**Критерий проверки:**
```powershell
cargo test -p hds-ui
```

---

### Шаг 5: Рефакторинг `hds-mcp` — тонкие инструменты

**Цель:** `hds-mcp/src/tools.rs` — тонкие обёртки над `hds-app`.

**Файлы:**
- Изменить: `crates/hds-mcp/src/tools.rs`, `crates/hds-mcp/Cargo.toml`

**Инструкции:**
1. Добавить зависимость `hds-app`.
2. Заменить тело `search_local_files` и `ask_my_files` на вызовы `SearchService`.

**Критерий проверки:**
```powershell
cargo test -p hds-mcp
```

---

### Шаг 6: Типизация конфига — `DesktopConfig` и `ServerConfig`

**Цель:** Разделить конфиг на типизированные структуры для desktop и server.

**Файлы:**
- Создать: `crates/hds-core/src/config/desktop.rs`, `crates/hds-core/src/config/server.rs`, `crates/hds-core/src/config/schema.rs`
- Изменить: `crates/hds-core/src/config.rs` → `crates/hds-core/src/config/mod.rs`

**Инструкции:**
1. Создать `config/` директорию, перенести `config.rs` в `config/mod.rs`.
2. В `desktop.rs`:
   ```rust
   #[derive(Deserialize)]
   pub struct DesktopConfig {
       pub index: IndexConfig,
       pub agent: Option<AgentConfig>,
       pub anonymize: Option<AnonymizeConfig>,
       // ...
   }
   ```
3. В `server.rs`:
   ```rust
   #[derive(Deserialize)]
   pub struct ServerConfig {
       pub index: IndexConfig,
       pub access: AccessConfig,
       pub audit: Option<AuditConfig>,
       // ...
   }
   ```
4. В `mod.rs`:
   ```rust
   pub enum Config {
       Desktop(DesktopConfig),
       Server(ServerConfig),
   }
   ```
5. Сохранить `dig()` для обратной совместимости (deprecated).

**Критерий проверки:**
```powershell
cargo test -p hds-core
```

---

### Шаг 7: Единый шаблон конфига

**Цель:** Один `config.example.yaml` с секциями для desktop и server.

**Файлы:**
- Изменить: `config.example.yaml`, `server_config.example.yaml` (удалить), `crates/hds-cli/src/cmd/config.rs`

**Инструкции:**
1. Объединить `config.example.yaml` и `server_config.example.yaml` в один файл с комментариями:
   ```yaml
   # === DESKTOP ONLY ===
   agent:
     enabled: false
   
   # === SERVER ONLY ===
   access:
     enabled: false
   ```
2. В `config.rs`: рендер по профилю (desktop/server) — выбирать секции.

**Критерий проверки:**
```powershell
cargo test -p hds-cli config_init
```

---

### Шаг 8: Middleware для UI-гейтов

**Цель:** Единая точка для `access.enabled`, Bearer, admin/user.

**Файлы:**
- Создать: `crates/hds-ui/src/middleware/mod.rs`, `crates/hds-ui/src/middleware/auth.rs`, `crates/hds-ui/src/middleware/csrf.rs`
- Изменить: `crates/hds-ui/src/lib.rs`

**Инструкции:**
1. В `middleware/auth.rs`:
   ```rust
   pub fn auth_gate(h: &ReqHeaders, cfg: &Config) -> Result<AuthCtx, Reply> {
       // Единая логика: access.enabled, Bearer, admin/user
   }
   ```
2. В `lib.rs`: заменить `ui_auth_gate` и `ui_user_gate` на вызовы `middleware::auth::auth_gate`.

**Критерий проверки:**
```powershell
cargo test -p hds-ui ui_auth
```

---

### Шаг 9: Разделение маршрутов desktop/server

**Цель:** Маршруты агента — только в desktop-сборке (feature flag).

**Файлы:**
- Изменить: `crates/hds-ui/Cargo.toml`, `crates/hds-ui/src/lib.rs`, `crates/hds-ui/src/routes/agent.rs`

**Инструкции:**
1. В `Cargo.toml`:
   ```toml
   [features]
   default = ["desktop"]
   desktop = []
   server = []
   ```
2. В `lib.rs`:
   ```rust
   #[cfg(feature = "desktop")]
   mod agent_routes;
   ```
3. Маршруты `/api/agent/*` — только при `feature = "desktop"`.

**Критерий проверки:**
```powershell
cargo build -p hds-ui --features desktop
cargo build -p hds-ui --features server
```

---

### Шаг 10: Разрезание `hds-index::diag` (4790 LOC)

**Цель:** Разделить диагностику по подсистемам.

**Файлы:**
- Создать: `crates/hds-index/src/diag/mod.rs`, `diag/index.rs`, `diag/gpu.rs`, `diag/anonymize.rs`, `diag/agent.rs`, `diag/transcribe.rs`
- Изменить: `crates/hds-index/src/diag.rs` → удалить

**Инструкции:**
1. Создать `diag/` директорию.
2. Перенести функции по подсистемам: `check_index_*` → `index.rs`, `check_gpu_*` → `gpu.rs`, etc.
3. В `mod.rs`: `pub use` всех публичных функций.

**Критерий проверки:**
```powershell
cargo test -p hds-index diag
```

---

### Шаг 11: Разрезание `hds-llama::host` (4300 LOC)

**Цель:** Оставить жизненный цикл, детали ролей — в отдельные модули.

**Файлы:**
- Создать: `crates/hds-llama/src/host/mod.rs`, `host/lifecycle.rs`, `host/roles.rs`, `host/facade.rs`
- Изменить: `crates/hds-llama/src/host.rs` → удалить

**Инструкции:**
1. `lifecycle.rs`: `Host::start`, `Host::stop`, `Host::restart`.
2. `roles.rs`: управление ролями (chat, embedding, rerank).
3. `facade.rs`: HTTP-фасад `:8010-8012`.

**Критерий проверки:**
```powershell
cargo test -p hds-llama host
```

---

### Шаг 12: Разрезание `hds-agent::results` (3107 LOC)

**Цель:** Разделить решения, бэкапы, журнал.

**Файлы:**
- Создать: `crates/hds-agent/src/results/mod.rs`, `results/decide.rs`, `results/backup.rs`, `results/journal.rs`
- Изменить: `crates/hds-agent/src/results.rs` → удалить

**Инструкции:**
1. `decide.rs`: `Decision`, `decide`, `accept`, `reject`.
2. `backup.rs`: `BackupCopy`, `restore`, `rebuild`.
3. `journal.rs`: `Message`, `append_message`, `MessageKind`.

**Критерий проверки:**
```powershell
cargo test -p hds-agent results
```

---

### Шаг 13: Разрезание `hds-agent::mirror` (3025 LOC)

**Цель:** Разделить прямой/обратный путь и адаптер реестра.

**Файлы:**
- Создать: `crates/hds-agent/src/mirror/mod.rs`, `mirror/forward.rs`, `mirror/reverse.rs`, `mirror/registry.rs`
- Изменить: `crates/hds-agent/src/mirror.rs` → удалить

**Инструкции:**
1. `forward.rs`: папка проекта → workspace (анонимизация).
2. `reverse.rs`: workspace → папка проекта (деанонимизация).
3. `registry.rs`: адаптер `ArtifactRegistry`.

**Критерий проверки:**
```powershell
cargo test -p hds-agent mirror
```

---

### Шаг 14: Разрезание `hds-llama::config` (1828 LOC)

**Цель:** Разделить разбор секций конфига.

**Файлы:**
- Создать: `crates/hds-llama/src/config/mod.rs`, `config/chat.rs`, `config/roles.rs`, `config/gpu.rs`, `config/whisper.rs`
- Изменить: `crates/hds-llama/src/config.rs` → удалить

**Инструкции:**
1. `chat.rs`: `ChatConfig`, разбор `llm.chat.*`.
2. `roles.rs`: `RoleConfig`, разбор `llm_server.*`.
3. `gpu.rs`: `GpuConfig`, разбор `gpu.*`.

**Критерий проверки:**
```powershell
cargo test -p hds-llama config
```

---

### Шаг 15: Sidecar pooling

**Цель:** Переиспользование sidecar-процессов между запросами.

**Файлы:**
- Создать: `crates/hds-app/src/sidecar_pool.rs`
- Изменить: `crates/hds-app/src/context.rs`

**Инструкции:**
1. В `sidecar_pool.rs`:
   ```rust
   pub struct SidecarPool {
       pool: Mutex<Vec<Sidecar>>,
   }
   
   impl SidecarPool {
       pub fn acquire(&self) -> Result<PooledSidecar>;
       pub fn release(&self, sidecar: Sidecar);
   }
   ```
2. В `AppContext`: заменить `sidecar: Sidecar` на `sidecar_pool: SidecarPool`.

**Критерий проверки:**
```powershell
cargo test -p hds-app
```

---

## 4. Метрики успеха

| Метрика | До | После |
|---------|----|----|
| Циклические зависимости | 1 | 0 |
| God Objects (>1500 LOC **продового** кода, тесты не считаются) | 7 | 1: `hds-ui::lib` 2640 (не закрыт); `mirror/mod.rs` 725 прод и `results/mod.rs` 27 прод — проходят |
| Дублирование поиска | 3 места | 1 место |
| Типизация конфига | `Value` | `DesktopConfig`/`ServerConfig` |
| Маршруты агента в server | 403 (runtime) | Отсутствуют (compile-time) |
| Sidecar на запрос | Запуск/остановка | Pool |

---

## 5. Риски и митигация

| Риск | Вероятность | Митигация |
|------|-------------|-----------|
| Поломка обратной совместимости конфига | Высокая | Сохранить `dig()` как deprecated |
| Регрессии в поиске | Средняя | Паритет-тесты (`search_parity.rs`) |
| Увеличение времени сборки | Низкая | Инкрементальная компиляция |
| Сложность code review | Средняя | Атомарные шаги (2-4 файла) |
