# План доработок после шага 15 — конкретизация (шаги 16, 16b, 17, шаг 6, B-1)

> **Статус.** Это **план**, а не отчёт: код не менялся, шаги не выполнялись.
> Документ конкретизирует «§5. Корректировка плана» архитектора: что именно
> переносить, куда, в каком порядке, что обязано остаться без изменений и как
> проверять. Родительские документы:
> [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) (§2.2, §4),
> [`ARCHITECTURE_REFACTOR_STEPS_15.md`](ARCHITECTURE_REFACTOR_STEPS_15.md) (§7),
> [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md) (B-1…B-5).
>
> **Дата замера:** 2026-12-03, ветка `agent-privacy-zone`, HEAD `e41a7dca`
> (+ незакоммиченные точечные правки ревьювера: `clamp_limit`/`MAX_LIMIT`/`spawn_sidecar`).
> Номера строк ниже — на этот срез; при расхождении ориентироваться на имена функций.

---

## 1. Исходные данные (замеры, на которые опирается план)

### 1.1 Где сейчас живёт «индексация/диагностика/watch»

| Файл | Строк | Что держит |
|---|---|---|
| `crates/hds-ui/src/lib.rs` | **2640** (прод 2640, тестов 0) | `index_action` (255), `run_index_bg` (285), `diagnostics_json` (200), `watch_status` (480), `stop_watch` (520), `watch_json` (553), `index_running` (158), `connect`/`connect_ro`/`sidecar` (124/138/150), хелперы `spawn_detached` (420), `wait_file` (448), `hds_exe` (460), `find_exe` (324) |
| `crates/hds-mcp/src/tools.rs` | **352** | `INDEXING` (15), `connect` (18), `connect_ro` (32), `sidecar` (48), `index_status` (170), `index_status_for` (244), `start_indexing` (270), `stop_indexing` (292), `reindex_path` (301), `run_indexing` (333) |
| `crates/hds-app/src/` | `context` 308, `search_service` 288, `shared` 102, `sidecar_pool` 500 | контекст, поиск/RAG, пул воркеров; **индексации нет** |
| `crates/hds-index/src/` | `pipeline` 940, `watch` 660, `diag/*` 4931, `lag` 180, `heartbeat` 156, `kinds`, `embed` | домен: `run_index`, `RunIndexArgs`, `run_watch`, `lock_is_stale`, `project_lag`, `HeartbeatFile`, `run_checks` |

### 1.2 Фактические точки импорта `hds-index` из интерфейсов

`hds-mcp` — **все пять** в `tools.rs`:
`heartbeat` (11), `Embedder`/`RunIndexArgs`/`Sidecar` (12), `lag::project_lag` (253),
`pipeline::run_index` (324, 349).

`hds-ui` — тринадцать мест:

| Файл | Строки | Что импортирует |
|---|---|---|
| `lib.rs` | 37, 38, 212, 294, 300, 310, 483 | `heartbeat`, `Embedder`, `Sidecar`, `diag::run_checks`, `RunIndexArgs`, `pipeline::run_index`, `embed::split_base`, `watch::lock_is_stale` |
| `transcribe.rs` | 22, 23, 481, 584 | `autotranscribe::{…}`, `transcribe::{detect_speaker_slots,…}`, `kinds::kind_of_path`, `watch::lock_is_stale` |
| `agent.rs` | 343, 380, 410 | `watch::lock_is_stale` (живость daemon-локов) |
| `config_edit.rs` | 28, 121 | `pipeline::implicit_excludes`, `autotranscribe::AutoTranscribeConfig::from_config().validate()` |
| `tree.rs` | 72 | `kinds::kind_of` |
| `routes/status.rs` | 50 | `embed::split_base` |

### 1.3 God objects — по продовому коду и по файлу целиком

| Файл | Всего | Прод | Тесты | Вердикт по метрике «>1500 прод» |
|---|---|---|---|---|
| `hds-agent/src/mirror/mod.rs` | 1951 | **725** | 1226 | проходит (спорность снимается) |
| `hds-agent/src/results/mod.rs` | 1492 | **27** | 1465 | проходит |
| `hds-llama/src/host/mod.rs` | 1143 | 61 | 1082 | проходит |
| `hds-llama/src/host/roles.rs` | 1439 | 1439 | 0 | проходит |
| `hds-llama/src/config/mod.rs` | 840 | 249 | 591 | проходит |
| `hds-index/src/diag/index.rs` | 1239 | 1239 | 0 | проходит |
| `hds-index/src/diag/agent.rs` | 1053 | 854 | 199 | проходит |
| `hds-ui/src/lib.rs` | 2640 | **2640** | 0 | **не проходит** (не закрыт) |
| `hds-ui/src/agent.rs` | 2671 | **2384** | 287 | **не проходит** (в план god-objects не входил — кандидат шага 17) |
| `hds-mcp/src/tools.rs` | 352 | 352 | 0 | проходит |

### 1.4 Зависимости `hds-app`

`crates/hds-app/Cargo.toml` объявляет `hds-agent` и `hds-anonymize` «в задел на шаги 12–13»,
но в коде `crates/hds-app/src/*.rs` **ноль** вхождений `hds_agent`/`hds_anonymize`:
зависимости пока не оправданы ничем (см. §5.4–5.5).

---

## 2. W1 и W2 — что это и когда закрываются

Термины в корректировке архитектора означают две оставшиеся строки нарушения
правил зависимостей §2.2 плана (та же формулировка теперь в
[`ARCHITECTURE_REFACTOR_STEPS_15.md`](ARCHITECTURE_REFACTOR_STEPS_15.md) §7):

* **W1** — `hds-mcp → hds-index` напрямую (все 5 мест в `tools.rs`);
  Presentation-слою по §2.2 разрешены только `hds-app` и `hds-core`.
* **W2** — `hds-ui → hds-index` напрямую (13 мест из §1.2, из них
  индексация/диагностика/watch — 8 в `lib.rs`).

**Условие закрытия W1:** в `crates/hds-mcp` не остаётся ни одного `hds_index::`
и строка `hds-index` удалена из `[dependencies]`; `cargo test -p hds-mcp` зелёный.

**Условие закрытия W2:** то же для `crates/hds-ui`. Важно: **шаг 16 сам по себе
закрывает W2 только частично** — он снимает 8 мест в `lib.rs`, но оставляет 5
мест в `transcribe.rs`/`agent.rs`/`config_edit.rs`/`tree.rs`/`routes/status.rs`
(§4). Поэтому в плане отдельный подшаг **16b**; без него зависимость `hds-index`
у `hds-ui` убрать нельзя и W2 остаётся открытым.

---

## 3. Шаг 16 — `IndexService` в `hds-app`

### 3.1 Границы

`IndexService` = **все** use case-ы индексации и демона индексации:
`start` (фоновый прогон в процессе), `stop`, `pause`/`resume`, `status`
(состояние индекса и heartbeat), `project_status` (отставание проекта, TR-4.7),
`reindex_path` (одиночный путь), `watch` (демон `hds watch`: status/start/stop/restart).

Что **не** входит: `diag::run_checks` (диагностика — отдельный `DiagnosticsService`,
§4.2), `autotranscribe` (демон транскрибации — своё), `kinds`/`embed::split_base`
(тонкие доменные утилиты, §4.3).

### 3.2 Публичный API (эскиз, имена фиксируются этим планом)

```rust
// crates/hds-app/src/index_service.rs
pub struct IndexService { ctx: Arc<AppContext> }

pub enum StartOutcome { Started, AlreadyRunning }

/// Снимок «индексация идёт» — для `/api/status` и MCP `index_status`.
pub struct IndexSnapshot {
    pub running: bool,                        // флаг процесса || heartbeat(30 c)
    pub heartbeat: Option<serde_json::Value>, // seen/processed/errors/path/phase
    pub stats: hds_core::db::Stats,           // by_kind/by_status/chunks/errors
}

/// Снимок демона `hds watch` — ровно ключи нынешнего `watch_status()`.
pub struct WatchSnapshot {
    pub running: bool, pub stale: bool, pub pid: Option<u32>, pub lock: String,
    pub stop_requested: bool, pub paused: bool, pub indexing: bool,
    pub roots: Vec<String>, pub agent_roots: bool, pub agent_root: Option<String>,
}

pub enum WatchAction { Status, Start, Stop, Restart }

/// Результат действия над демоном. Тексты сообщений остаются у интерфейсов:
/// сервис отдаёт данные (`ok/pending` + причина), а не русские строки.
pub struct WatchOutcome {
    pub ok: bool, pub pending: bool,
    pub message: WatchMessage,      // enum: NotRunning | Stopped | StopPending{indexing} | …
    pub status: Option<WatchSnapshot>,
}

impl IndexService {
    pub fn new(ctx: Arc<AppContext>) -> Self;

    /// Только флаг этого процесса (для `/api/status`, без heartbeat).
    pub fn process_flag(&self) -> bool;
    /// Индексация идёт: флаг процесса или heartbeat ≤ 30 c.
    pub fn running(&self) -> bool;

    pub fn start(&self, full: bool) -> Result<StartOutcome>;    // spawn поток + флаг
    pub fn stop(&self) -> Result<()>;                           // index.stop
    pub fn set_paused(&self, paused: bool) -> Result<()>;       // index.pause
    pub fn reindex_path(&self, path: &str) -> Result<Counters>; // run_index(single_paths, full)

    pub fn snapshot(&self) -> Result<IndexSnapshot>;            // connect_ro + heartbeat
    pub fn project_status(&self, project: &str) -> Result<hds_index::lag::ProjectLag>;
    pub fn watch(&self, action: WatchAction) -> Result<WatchOutcome>;
}
```

Реэкспорт в `hds-app/src/lib.rs` рядом с `SearchService`:
`pub use index_service::{IndexService, IndexSnapshot, StartOutcome, WatchAction, WatchMessage, WatchOutcome, WatchSnapshot};`

### 3.3 Что и куда переводится

**`hds-mcp/src/tools.rs`** (все 5 точек `hds-index` уходят):

| Сейчас | Станет |
|---|---|
| `static INDEXING` + `fn connect` + `fn connect_ro` + `fn sidecar` (15–50) | удаляются: писатель/читатель — `ctx.connect_rw()`/`ctx.connect()`, воркер — `ctx.sidecar()` |
| `index_status()` (170) — текст из `db::stats` + heartbeat | `IndexService::snapshot()` + **тот же** рендер текста в `tools.rs` |
| `index_status_for(project)` (244) — JSON из `lag::project_lag` | `IndexService::project_status()` + тот же `serde_json::json!` |
| `start_indexing(full)` (270) | `IndexService::start(full)` + прежние тексты «Фоновая индексация запущена…»/«Индексация уже идёт…» |
| `stop_indexing()` (292) | `IndexService::stop()` + прежний текст |
| `reindex_path(path)` (301) + `run_indexing` (333) | `IndexService::reindex_path()` + прежний текст «Переиндексация {path}: {counters}» |

**`hds-ui/src/lib.rs`** (8 точек):

| Сейчас | Станет |
|---|---|
| `index_running()` (158) | `IndexService::running()` (один и тот же флаг процесса) |
| `index_action()` (255) — JSON `{ok,msg}` | `IndexService::{start,stop,set_paused}` + **прежние** `msg` в UI |
| `run_index_bg()` (285) | удаляется (внутри `IndexService::start`) |
| `watch_status()` (480) → `Value` | `IndexService::watch(Status)` → `WatchSnapshot` → `json!` в UI |
| `stop_watch()` (520) | `IndexService::watch(Stop)` (`15`/`45` c — параметр вызова) |
| `watch_json()` (553) | `IndexService::watch(action)` + прежние тексты `msg` |

### 3.4 Инфраструктура демона: `hds-app::process`

`watch` требует запуска detached-процесса `<hds> watch`. Сейчас хелперы лежат в
`hds-ui/src/lib.rs` и **уже переиспользуются** демоном автотранскрибации
(`transcribe.rs:628–714`) и перезапуском `llm-host` (`lib.rs:786`).

Решение: перенести в `crates/hds-app/src/process.rs` **как есть**
(`find_exe`, `hds_exe`, `spawn_detached`, `wait_file`; сигнатуры и поведение не
меняются) и в `hds-ui/src/lib.rs` оставить
`pub(crate) use hds_app::process::{find_exe, hds_exe, spawn_detached, wait_file};`
— тогда `transcribe.rs` и `llm_host_restart` не правятся вовсе.

### 3.5 Порядок подшагов (каждый — отдельная проверяемая правка)

1. **16.1** `hds-app/src/process.rs` (перенос 1:1) + реэкспорт; `cargo test -p hds-app`.
2. **16.2** `hds-app/src/index_service.rs`: флаг процесса, `running`, `start/stop/set_paused`,
   `reindex_path`, `snapshot`, `project_status` + юнит-тесты на флаг, `index.pause`,
   «already running», `project_status` на пустой БД.
3. **16.3** `watch`: `WatchSnapshot`/`WatchOutcome`/`watch(action)` поверх `process` и
   `hds_index::watch::lock_is_stale`; тесты «не запущен», «stale lock», «нет roots».
4. **16.4** `hds-mcp/tools.rs` на `IndexService`; удалить локальные
   `connect/connect_ro/sidecar/INDEXING`; `cargo test -p hds-mcp` + сверка текстов всех пяти инструментов.
5. **16.5** `hds-ui/lib.rs` (`index_action`, `watch_*`, `index_running`) на `IndexService`;
   `cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api`.
6. **16.6** удалить `hds-index` из `[dependencies]` **hds-mcp** (W1) — только после 16.4;
   `cargo tree -p hds-mcp --depth 1` без строки `hds-index` (прямая зависимость
   снята; транзитивно через `hds-app` она остаётся — это нормально и не нарушает §2.2).
7. **16.7** (16b) — §4, затем то же для `hds-ui` (W2).

### 3.6 Что обязано остаться без изменений (контракт)

| Контракт | Проверка |
|---|---|
| тексты MCP-инструментов (`index_status`, `start/stop_indexing`, `reindex_path`, `index_status_for`) | diff не должен содержать изменений строк-ответов; `cargo test -p hds-mcp` |
| ключи JSON `/api/index`, `/api/watch/daemon`, `/api/status` (`running`, `stale`, `pid`, `lock`, `stop_requested`, `paused`, `indexing`, `roots`, `agent_roots`, `agent_root`) | тесты `ui_core`/`ui_user` + ручной smoke |
| `index.pause` / `index.stop` / `watch.lock` — те же файлы в корне проекта | smoke: start → status → stop |
| порядок проверок POST (`CSRF` → маршрут → аудит) и гейты | `agent_api` / `ui_auth` |
| SSE-поток `/api/agent/events` не затрагивается | не входит в шаг |
| `hds watch` (CLI) продолжает работать напрямую через `hds_index::watch::run_watch` | `cargo build -p hds-cli`, smoke `hds watch` |

### 3.7 Критерии приёмки шага 16 / 16b

```powershell
cargo test -p hds-app
cargo test -p hds-mcp
cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api
cargo clippy -p hds-app -p hds-mcp -p hds-ui --all-targets -- -D warnings
cargo fmt --check -p hds-app -p hds-mcp -p hds-ui
cargo build -p hds-ui --no-default-features --features server   # шаг 9 не сломан
cargo tree -p hds-mcp --depth 1 | findstr hds-index   # нет прямых (W1)
cargo tree -p hds-ui  --depth 1 | findstr hds-index   # нет прямых после 16b (W2)
```

### 3.8 Риски

| Риск | Митигация |
|---|---|
| флаг `INDEXING` станет один на процесс и «протечёт» между тестами | приватный статик модуля + `#[cfg(test)]`-сброс в тестах; наружу — только `running()` |
| русские тексты уедут в `hds-app` (слой без локализации) | сервис отдаёт данные/enum-причины, тексты остаются в интерфейсах (§3.2) |
| UI-`index_action("start")` спавнит поток **в процессе UI**, MCP — в процессе MCP | поведение сохранить: `start` = поток вызывающего процесса, не daemon; `watch` = detached |
| `watch_status` читает `load()` и при ошибке берёт `Config::Null` | сохранить дословно (иначе пропадут `agent_roots` при битом конфиге) |

**Оценка:** 0,5–1 день на 16.1–16.6 (механический перенос + два теста), ещё
0,5 дня на 16b.

---

## 4. Шаг 16b — снять `hds-index` с `hds-ui` (обязательное условие W2)

Шаг 16 переносит только индексацию/watch/статус. После него в `hds-ui` остаются
пять мест, и удалить зависимость нельзя:

| Файл | Что | Вариант решения |
|---|---|---|
| `lib.rs:212` `diagnostics_json` | `hds_index::diag::run_checks(&cfg)` | **4.2** `hds-app::DiagnosticsService::run_checks()` |
| `transcribe.rs:22,23,481` | `autotranscribe::{…}`, `transcribe::{detect_speaker_slots, DEFAULT_*}` | остаётся доменом; в UI — либо через `TranscribeService` (вне шага), либо зависимость сохраняется |
| `transcribe.rs:584`, `agent.rs:343,380,410` | `watch::lock_is_stale` (живость daemon-локов) | **4.1** `IndexService::daemon_alive(lock_path) -> bool` |
| `config_edit.rs:28,121` | `pipeline::implicit_excludes`, `AutoTranscribeConfig::from_config().validate()` | **4.3** `hds-app::config_view::{implicit_excludes, autotranscribe_validate}` |
| `tree.rs:72` | `kinds::kind_of(&ext)` | **4.3** `hds-app::kinds::kind_of` (реэкспорт домена) |
| `routes/status.rs:50`, `lib.rs:310` | `embed::split_base(base)` | **4.3** `hds-app::embed_addr::split_base` |

### 4.1 Минимальный набор (закрывает W2 без новых сервисов)

1. `IndexService::daemon_alive(&self, lock: &Path) -> bool` — `!lock_is_stale`.
2. `DiagnosticsService` — `run_checks(&cfg)` (перенос вызова из `lib.rs:212`,
   JSON-рендер остаётся в UI, типы `Check` уже публичные).
3. Три тонких реэкспорта домена через `hds-app` (`kinds`, `embed::split_base`,
   `pipeline::implicit_excludes` + `AutoTranscribeConfig::validate`) — по одной
   функции на вызов, без копирования логики.

### 4.2 Граница с `hds-transcribe`

`transcribe.rs` (894 LOC) — отдельная вкладка и отдельный сервис
(`TranscribeService`), в этот план **не входит**. Если решено не делать его,
у `hds-ui` остаётся `hds-index` до шага транскрибации, и **W2 закрывается
частично** (индексация/диагностика/watch — да, транскрибация — нет). Это надо
явно писать в отчёте шага, а не выдавать за полное закрытие.

> **Выполнено (16b):** выбран вариант «тонкий фасад» — `hds-app::domain`
> переэкспортирует ровно те доменные точки, которые нужны интерфейсам
> (`run_checks`, `split_base`, `kind_of`/`kind_of_path`, `implicit_excludes`,
> очередь автотранскрибации, `detect_speaker_slots`), а живость daemon-локов
> вынесена в `hds_app::process::daemon_alive`. W2 **закрыт** (`hds-index` и
> `hds-extract` убраны из `hds-ui`), `TranscribeService` остаётся следующим шагом.

> **Выполнено (TranscribeService).** `crates/hds-ui/src/transcribe.rs` (894 LOC)
> переехал в **`hds-app::transcribe_service`** (`git mv`), в UI остался фасад
> (`pub use hds_app::transcribe_service::*;`), поэтому `hds_ui::transcribe::{list_json,
> file_json, speakers_json, apply_json, daemon_status, daemon_json}` работают как
> раньше. Хелперы управления ролями служб (`service_state_json`, `control_out`,
> `control_hint`, `control_reply`, `RESTART_STOP_TIMEOUT`, `RESTART_POLL_STEP`,
> `wait_stopped`) вынесены в **`hds-app::service_control`** — их делят вкладка
> «Сервисы» UI и демон транскрибации; UI держит `pub(crate) use`.
>
> **Остаток `dig` по `auto_transcribe.*` закрыт (4 вызова).** Источник — уже
> существующий типизированный вид домена: [`AutoTranscribeConfig`] (`out_dir`,
> `state_dir`) и его `transcribe` ([[`TranscribeConfig`]]: `out_format`,
> `unassigned_label`) — те же ключи, что разбирает демон
> (`hds-index::autotranscribe`), новых полей в `hds_transcribe::Settings` не
> понадобилось. Вид собирается **один раз на операцию** (`Cfg::of`) и передаётся в
> хелперы: сборка резолвит пути моделей (файловый ввод-вывод), в цикле по файлам
> `out_dir` её повторять нельзя. Нормализация значений — прежняя (`trim`, формат без
> ведущей точки, пустое → дефолт, относительные пути от корня проекта).
>
> **Проверено:** `cargo test -p hds-app` — 63 (6 тестов переехали вместе с кодом:
> path-safety, «только заголовки», `.bak`/sidecar, BOM); `-p hds-ui --lib` 20 (было
> 26) + `ui_core` 37 + `ui_auth` 6 + `ui_user` 5; серверный профиль — 9 + 1;
> `-p hds-mcp` все наборы; `-p hds-cli --lib --test config_init` 31 + 14;
> `cargo clippy --workspace --all-targets -- -D warnings` — 0; `cargo fmt --check
> --all` — чисто; `cargo check --workspace --all-targets` — 0. Живой smoke
> (`tools/parity/out/smoke_transcribe.ps1`, ASCII-only): `GET /api/transcribe/list`
> (файл, `format`, `unassigned_label`), `GET /api/transcribe/file` (метки), `POST
> /api/transcribe/speakers` → `replaced:1`, `### Ivan` в `.md`, `.bak` и
> `clip.speakers.json` в `state_dir`, `GET /api/transcribe/daemon` (`form`),
> `POST /api/transcribe/apply` — тот же текст ошибки, `../evil.md` отклонён.
> `dig` в `hds-ui` по `auto_transcribe.*` больше нет (остался только в
> `hds-app/config_edit.rs` — путь записи, §6.4).

### 4.3 Критерии 16b

```powershell
cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api
cargo test -p hds-ui --test agent_labels --test agent_results --test agent_settings
cargo tree -p hds-ui --depth 1 | findstr hds-index   # нет прямых
cargo build -p hds-ui --no-default-features --features server
```

**Оценка:** 0,5–1 день (при отказе от `TranscribeService` — см. §4.2).

---

## 5. Шаг 17 — `AgentService` в `hds-app`

### 5.1 Состав переноса

> **Выполнено (шаг 17).** `agent.rs` → `hds-app/src/agent_service.rs`,
> `agent_session.rs` → `hds-app/src/agent_session.rs`, а также `config_edit.rs` →
> `hds-app/src/config_edit.rs` (правка `config.yaml` из вкладки — use case;
> `agent.rs` звал её `looks_abs`/`set_agent_values`). В UI остались фасады
> (`agent.rs` — SSE-обвязка + реэкспорт, `agent_session.rs`/`config_edit.rs` —
> реэкспорт), поэтому `hds_ui::agent::…` и `hds_ui::agent_session::…` в
> интеграционных тестах работают без правок. `Reply` остался **tuple-алиасом**
> (`ServiceReply`) вместо структуры — так 69 мест сборки ответа не переписывались,
> а HTTP-детали (`Reply`-запись, кадры SSE, `Accept`/`Last-Event-ID`) не уехали
> в прикладной слой. `hds-agent` убран из прод-зависимостей `hds-ui`
> (остался в `dev-dependencies` для стендов тестов), `hds-anonymize` остался.

| Файл | Строк | Что |
|---|---|---|
| `hds-ui/src/routes/agent.rs` | 180 | 26 маршрутов `/api/agent/*` (projects, state, files, pending, compare, backups, labels, settings, events, preview, label, keep, attach, message, abort, stop, answer, decision, restore, rebuild, relink, reveal, labels/merge, labels/unmerge, history/clear, project/rm) |
| `hds-ui/src/agent.rs` | 2671 (прод 2384) | 30 `pub fn`-обработчиков (`projects_json` … `history_clear_json`), `gate()`/`available()`, SSE (`stream_events`, `sse_frame`, `wants_stream`) |
| `hds-ui/src/agent_session.rs` | 1868 | `AgentApi`, `Turn`, `Item`, `AskState`, pump чата, `ApiError`, `check_text` |

`hds-ui/src/user.rs` (129) и `anonymize.rs` (982, P5-карточка) **не входят**:
первый — кабинет пользователя, второй — отдельная вкладка на `hds-anonymize`.

### 5.2 API (эскиз)

```rust
// crates/hds-app/src/agent_service.rs
pub struct AgentService { cfg: Config }          // + общий AgentApi процесса

/// Тип ответа сервиса: статус + тело, без HTTP-деталей.
pub struct ServiceReply { pub status: u16, pub body: serde_json::Value }

impl AgentService {
    pub fn new(cfg: Config) -> Self;

    pub fn available(&self) -> bool;                       // был agent::available
    pub fn gate(&self) -> Result<&Config, ServiceReply>;   // 400/403/500 — как сейчас

    pub fn projects(&self) -> ServiceReply;
    pub fn state(&self, project: &str) -> ServiceReply;
    pub fn files(&self, project: &str) -> ServiceReply;
    pub fn pending(&self, project: &str) -> ServiceReply;
    pub fn compare(&self, project: &str, rel: &str) -> ServiceReply;
    pub fn backups(&self, project: &str, path: &str) -> ServiceReply;
    pub fn labels(&self, project: &str) -> ServiceReply;
    pub fn settings(&self, project: &str) -> ServiceReply;
    pub fn events(&self, project: &str, after: Option<u64>, limit: Option<usize>) -> ServiceReply;
    // … по одному методу на pub fn из `agent.rs`

    /// POST-обработчики принимают уже разобранное тело, не `&str`.
    pub fn decision(&self, body: Value) -> ServiceReply;
    pub fn project_rm(&self, body: Value) -> ServiceReply;
    pub fn settings_save(&self, body: Value) -> ServiceReply;
    pub fn history_clear(&self, body: Value) -> ServiceReply;
}
```

### 5.3 Контракты и типы

* **`Reply` — HTTP-тип `hds-ui`** (`lib.rs`), его в `hds-app` тащить нельзя.
  Поэтому: `Reply` заменяется на `ServiceReply { status, body }` **внутри**
  сервиса; `routes/agent.rs` делает один маппинг `ServiceReply → Reply`
  (заголовки, SSE — остаются в UI).
* **Тексты и коды** (`{"error": …}`, 400/403/404/409/500, подсказки) — дословно.
  Проверяется тестами `agent_api`, `agent_labels`, `agent_results`,
  `agent_settings`, `server_routes`.
* **Порядок POST**: CSRF-гейт и аудит остаются в UI-роутере (до вызова сервиса).
* **SSE** (`stream_events`, `sse_frame`, `wants_stream`, `stream_after`) —
  сервис отдаёт поток **данных**, кадры формирует UI: переносится только сбор
  событий, а не запись в `TcpStream`.
* **`AgentApi`** (глобальный на процесс, `global`/`install_global`) переносится
  в `hds-app` вместе с `agent_session.rs`; `hds_agent::*` в UI после шага 17
  не остаётся ни в одном файле.

### 5.4 Зависимости

* `hds-app` уже объявляет `hds-agent` и `hds-anonymize` — **после шага 17 это
  оправдано** (`agent.rs` использует `hds_agent` 29 раз, `agent_session.rs` — 14,
  там же 1 обращение к `hds_anonymize`).
* `hds-ui` после шага 17 может убрать `hds-agent` из зависимостей, но
  **`hds-anonymize` остаётся** (вкладка «Анонимизация», `anonymize.rs`, 11 мест).
  Это частично закрывает **B-5** — прямо указать в отчёте.

### 5.5 Если шаг 17 не планируется

Тогда обязательна обратная правка: **удалить `hds-agent` и `hds-anonymize` из
`crates/hds-app/Cargo.toml`** (сейчас в коде `hds-app` ноль вхождений, §1.4) и
снять комментарий «задел на шаги 12–13». Иначе §2.2 соблюдается формально, а
зависимости висят без использования.

### 5.6 Критерии приёмки шага 17

```powershell
cargo test -p hds-app
cargo test -p hds-ui --lib --test agent_api --test agent_labels --test agent_results --test agent_settings
cargo test -p hds-ui --no-default-features --features server --test server_routes   # 404
cargo test -p hds-ui --test agent_chat        # живой Node-воркер, 80–130 с, флак D-1
cargo build -p hds-ui --features desktop ; cargo build -p hds-ui --features server
# smoke: GET /api/agent/projects → 200 (desktop) / 404 (server, чистая сборка)
cargo tree -p hds-ui -i hds-agent             # пусто
```

### 5.7 Риски

| Риск | Митигация |
|---|---|
| SSE-поток и порядок аудита легко «сдвинуть» | кадры и гейты не трогать, переносить только сбор данных; `agent_api`/`agent_chat` |
| `Reply` проникает в `hds-app` и тянет HTTP | `ServiceReply` (статус+JSON), маппинг в одном месте (`routes/agent.rs`) |
| «Последний шаг» растягивается: 2671 + 1868 + 180 строк | резать по группам: проекты/файлы → результаты/метки → настройки/SSE → чат; после каждой группы зелёные тесты |
| флак **D-1** маскирует регресс | прогонять `agent_chat` дважды, падение сверять с описанием D-1 |

**Оценка:** 2–3 дня (три файла, 26 маршрутов, SSE и чат), с промежуточными
коммитами по группам.

---

## 6. Шаг 6 — продолжить перевод `dig()` на `TypedConfig`

> **Выполнено (продолжение шага 6).** `TypedConfig` стал продовым: точки из §6.2
> переведены на него (14 файлов), `dig()` оставлен фолбэком там, где этого требует
> контракт (§6.4).
>
> * **`hds-core`**: новая секция `McpHttpConfig { host, port, path, start_timeout }`
>   (дефолты `127.0.0.1` / `8787` / `/mcp` / `30` — ровно прежние фолбэки), поле
>   `IndexConfig.max_file_mb` (200 МБ), аксессоры
>   `TypedConfig::{embedding, search, chat, ui, mcp_http, access, agent}`.
>   `access` разбирается и в desktop-виде, `agent` — и в server-виде: оба ключа
>   читаются **независимо от профиля** (`middleware::auth`, `hds-mcp::auth`/`agent`),
>   и без этого типизированный вид разошёлся бы с `dig` — гейт доступа «сам себя
>   открыл» бы, а `agent_mode` в server-конфиге вернул бы `false`.
> * **Переведены**: `hds-app/context.rs` (`embedding.dim` — первый продовый
>   потребитель), `hds-ui`: `middleware/auth.rs` (fail-closed), `routes/status.rs`
>   (`chat.base_url`), `lib.rs` (`ui.*`, `embedding.dim`, `chat.base_url`,
>   `mcp_http.*`), `tree.rs` (`index.*`), `user.rs` (`mcp_http.*`); `hds-mcp`:
>   `auth.rs`, `agent.rs`; `hds-cli`: `support.rs`, `cmd/agent_sync.rs`,
>   `cmd/mcp_http.rs`. Шаблон один: значение из `TypedConfig`, при ошибке разбора —
>   прежний `dig` (на битом конфиге поведение не меняется).
> * **Осознанно осталось на `dig`** (§6.4): `hds-app/config_edit.rs` (конфиг
>   редактируется как `Value`), `hds-ui/transcribe.rs` (`auto_transcribe.*` —
>   разбор `hds-transcribe`), `llm_server.chat.model` в `lib.rs` (домен `hds-llama`),
>   и парсеры самого `hds-core` (`access.rs`, `audit.rs`, `cline.rs`, `net.rs`,
>   `queue.rs`, `ratelimit.rs`, `roots.rs`, `tools.rs`) — они читают свой домен, а не
>   общие секции.
> * **Найдено попутно (поведение сохранено, шаг 6 контракт не меняет):** `tree.rs`
>   собирает корни только строковой формы — объектные записи `{path, project}` в
>   дереве UI не показываются, хотя `roots::roots_from_cfg` их разбирает (см.
>   [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md),
>   «Замечено попутно»).
>
> **Проверки:** `cargo test -p hds-core` — 95 (включая новый
> `typed_mcp_http_and_gates_match_dig`: паритет с `dig` для `mcp_http.*`,
> `max_file_mb`, `access`/`agent` вне «своего» профиля); `-p hds-app` 57;
> `-p hds-mcp` все наборы; `-p hds-ui --lib --test ui_core --test ui_user --test
> ui_auth` — 26 / 37 / 5 / 6; серверный профиль (`--no-default-features --features
> server`) — 15 + `server_routes` 1; `-p hds-cli --lib --test config_init` — 31 + 14;
> `cargo clippy --workspace --all-targets -- -D warnings` — 0; `cargo fmt --check
> --all` — чисто; `cargo check --workspace --all-targets` — 0.
> Runtime-smoke (`hds ui` на временном конфиге): `/api/status`, `/api/tree`,
> `/api/mcp-http`, `/api/user/client`, `/api/config` → 200; `hds mcp-http status` с
> `path: api/mcp` печатает `url: http://127.0.0.1:9101/api/mcp` — нормализация пути
> прежняя.

### 6.1 Текущее состояние

`TypedConfig` (шаг 6) написан, но **нигде не используется в проде**: `DesktopConfig`/
`ServerConfig` живут только в собственных тестах `hds-core/src/config/mod.rs`
(`TypedConfig::from_value` вызывается лишь в `tests`). Весь продолжает читать
конфиг строками через `dig(cfg, "…")`.

Аксессоры `TypedConfig` сейчас: `profile()`, `db_path()`, `index()`, `db()`.
В структурах уже есть `embedding`, `search`, `chat`, `ui`
(+ `agent`/`anonymize`/`transcribe` у desktop, `access`/`audit`/`queue`/`rate_limit`
у server) — их и надо открыть аксессорами.

### 6.2 Фактические точки `dig()` (замер 2026-12-03)

| Файл | Ключи | Куда переводить |
|---|---|---|
| `hds-app/src/context.rs` (1) | `embedding.dim` | `typed.embedding().dim` |
| `hds-ui/src/middleware/auth.rs` (1) | `access.enabled` | `typed.access()` — **но** гейт обязан работать и при битом конфиге (fail-closed), см. 6.4 |
| `hds-ui/src/routes/status.rs` (1) | `chat.base_url` | `typed.chat().base_url` |
| `hds-ui/src/lib.rs` (7) | `ui.host`, `ui.port`, `embedding.dim`, `chat.base_url`, `llm_server.chat.model`, `mcp_http.host`, `mcp_http.port` | `ui()`/`embedding()`/`chat()`; `llm_server.chat.model` — через `hds_llama::config`; `mcp_http.*` — нужна новая секция (6.3) |
| `hds-ui/src/transcribe.rs` (4) | `auto_transcribe.out_dir/out_format/unassigned_label/state_dir` | `hds_transcribe::Settings` (свой парсер) |
| `hds-ui/src/tree.rs` (2) | `index.exclude_dirs`, `index.roots` | `typed.index()` |
| `hds-ui/src/user.rs` (3) | `mcp_http.path/host/port` | новая секция `mcp_http` (6.3) |
| `hds-ui/src/config_edit.rs` (9) | `auto_transcribe.enabled`, `agent.filter.unknown`, `agent.ask_timeout_sec`, `agent.egress_log` | **остаётся `dig`** (путь записи: редактируется `Value`) |
| `hds-mcp/src/tools.rs` (1) | `embedding.dim` | уходит вместе с `connect` (§3.3) |
| `hds-mcp/src/auth.rs` (1), `agent.rs` (1) | `access.enabled`, `agent.enabled` | `typed.access()`/`typed.agent()` — с оговоркой 6.4 |
| `hds-cli/src/support.rs` (1), `cmd/agent_sync.rs` (1), `cmd/mcp_http.rs` (4) | `embedding.dim`, `index.max_file_mb`, `mcp_http.*` | `embedding()`/`index()`/новая секция `mcp_http` |

### 6.3 Чего не хватает в типизированном виде

1. `McpHttpConfig { host, port, path, start_timeout }` в `hds-core/src/config/schema.rs`
   + поле в `DesktopConfig`/`ServerConfig` + аксессор `TypedConfig::mcp_http()`
   — иначе **7 вызовов** (`lib.rs`, `user.rs`, `cmd/mcp_http.rs`) останутся на `dig`.
2. `IndexConfig.max_file_mb` (сейчас есть только `roots`/`exclude_dirs`/`exclude_paths`/`clip`).
3. `AgentConfig`: `filter.unknown`, `ask_timeout_sec`, `egress_log` — **не добавлять**:
   это путь редактирования `config_edit` (§6.4), дублировать парсер незачем.
4. Аксессоры: `embedding()`, `search()`, `chat()`, `ui()`, `agent()` (desktop),
   `access()` (server), `mcp_http()`.

### 6.4 Правило: где `dig()` остаётся

`dig()` — часть контракта (`config.example.yaml` и `hds check` парсятся тестами)
и **не удаляется**. Остаётся там, где:

* конфиг **редактируется** как `Value` (`config_edit.rs` — 9 вызовов);
* нужен «мягкий» доступ **до** успешного разбора (fail-closed гейты:
  `middleware/auth.rs`, `hds-mcp/src/auth.rs` — при ошибке `TypedConfig::from_value`
  поведение обязано остаться прежним: 401, а не 500);
* ключ принадлежит своему домену (`transcribe.*`, `anonymize.*`, `llm_server.*`,
  `gpu.*`) — разбирается в `hds-transcribe`/`hds-anonymize`/`hds-llama`.

> **Выполнено (парсеры доменов, этап 1 — домен поиска).** `hds-search`
> (`Rrf`, `rag::chat_payload`, `rerank`), `hds-clip` (`index.clip`) и
> `hds-index::embed` (`embedding.*`) читают конфиг из `TypedConfig`, а `dig`
> остался **только фолбэком** на случай ошибки разбора — поведение на битом
> конфиге прежнее (установленный в шаге 6 шаблон).
> * В `schema.rs` добавлены секция `RerankConfig` (`enabled`/`url`/`model`/
>   `timeout`/`max_latency`) и бюджетные ключи `ChatConfig` (`model`,
>   `temperature`, `max_tokens`, `rag_max_tokens`, `thinking`, `timeout`).
>   Бюджеты — `Option`: исторические фолбэки у потребителей **разные**
>   (`chat.model` — `qwen3.5-9b` в RAG и `?` в диагностике), и типизированный
>   вид их не уравнивает (`ChatConfig::model_or`).
> * Паритет с `dig` закреплён на **реальном** `config.example.yaml` (desktop-
>   половина до `# === SERVER ONLY ===`): `typed_search_rerank_chat_match_dig_on_example`,
>   `typed_rerank_and_chat_match_dig_on_example`; плюс дефолты на пустом конфиге
>   (`typed_domain_defaults_match_legacy_fallbacks`) и приоритет
>   `rag_max_tokens` над `max_tokens` (`typed_rag_budget_prefers_rag_max_tokens`).
> * Стоимость одного разбора — 3,3 мкс (debug, замер на шаблоне), т.е. на пути
>   запроса (`search`/`ask`) незаметна.
> * **Осталось осознанно (свой домен, §6.4):** `hds-core` — `audit.*`, `queue.*`,
>   `rate_limit.*` (их `from_config` и есть единственный парсер домена; в
>   типизированном виде они — `Option<Value>`, дублировать парсер незачем),
>   `llm_server.*`/`llm.*` (`llm_parallel`, `role_ctx_tokens` — домен `hds-llama`),
>   `cline.slow_machine` (свой ключ синхронизации Cline) и `profile()` (сам разбор
>   профиля — вход `TypedConfig::from_value`); `hds-index` — `diag` по чужим
>   доменам (`llm_server.*`, `gpu.*`, `diarization.*`, `auto_transcribe.*`),
>   `transcribe`/`autotranscribe` (свой домен, `hds-transcribe`), `string_list`
>   (generic-утилита над `Value`).

> **Выполнено (парсеры доменов, этап 2 — `hds-index`).** Общие секции в
> `hds-index` читаются через `TypedConfig`: `index.max_file_mb`/`max_media_mb`/
> `max_chunks`/`clip`/`transcribe`/`ocr_*`, `chunk.size`/`overlap`,
> `watch.*`, `embedding.dim`/`model`, `chat.model`, `rerank.enabled`/`url`,
> `access.enabled`, `ui.host`, `mcp_http.host` (≈24 точки: `pipeline`, `watch`,
> `transcribe`, `diag::{index,agent}`). В `schema.rs` появились поля
> `IndexConfig::{max_media_mb, max_chunks, transcribe, ocr_tesseract_cmd,
> ocr_lang, ocr_tessdata}` и секции `ChunkConfig`/`WatchConfig`
> (+`TypedConfig::{chunk, watch}`);
> паритет с `dig` закреплён тестом `typed_index_chunk_watch_match_dig_on_example`
> на реальном шаблоне и расширенным `typed_domain_defaults_match_legacy_fallbacks`.
> `index.transcribe` и `ocr_tesseract_cmd`/`ocr_tessdata` — `Option`: у
> `TranscribeConfig` историческое умолчание `true`, у конвейера и диагностики —
> `false`, а OCR-пути различают «ключа нет» и «пустая строка».
> **Осталось на `dig` осознанно:** `embedding.batch_size` в `pipeline`
> (умолчание **32**, а в `EmbeddingConfig` — 64), `chat.base_url` в диагностике
> (фолбэк — пустая строка), секция `ui` в `check_profile` (проверяется
> **наличие**, а типизированный вид заполнил бы её дефолтами), `rate_limit.*`
> (server-секция своего домена) и чужие домены `llm_server.*`/`gpu.*`/
> `llm.*`/`diarization.*`/`auto_transcribe.*`/`anonymize.*`.
> Проверено: `cargo test -p hds-core` — 100, `-p hds-index --lib`/`--tests` — 51
> и все интеграционные наборы; живой `hds check` — тексты и значения прежние
> (в т.ч. `rerank.enabled`, perimeter, `index.transcribe`).

> **Выполнено (парсеры доменов, этап 3 — `hds-core` + `hds-clip`).** Все
> **общие** секции в `hds-core` читаются через `TypedConfig` (≈18 точек):
> * `roots` — `index.roots` (типизированный `Vec<RootEntry>` вместо ручного
>   разбора `Value`; паритет обеих форм закреплён тестом) и `agent.enabled`/`agent.root`;
> * `net` — `trusted_proxy` и `http.max_body_kb`/`max_conns`/`read_timeout_sec`
>   (новая секция `HttpConfig`, дефолты 512 КиБ / 32 / 30 с);
> * `tools` — `index.ffmpeg_cmd`; `access` — `access.token_ttl_days`
>   (поле `AccessConfig::token_ttl_days: Option<u64>`);
> * `cline` — `mcp_http.*` (`mcp_url`) и `chat.base_url` (окна моделей Cline);
> * хелперы `config/mod.rs` — `db_path`, `db_busy_timeout_ms`,
>   `db_read_only_conns`, `db_journal_mode`, `chat_provider`, `chat_api_key`;
> * `hds-clip` — `index.clip_vision_model`/`clip_text_model`/`clip_tokenizer`
>   (`IndexConfig` += `ffmpeg_cmd`, `clip_*`: `Option<String>`).
>
> Паритет с `dig` закреплён тестом `typed_http_trusted_proxy_and_paths_match_dig`
> (шаблон + явные значения) и существующим
> `typed_roots_parse_both_forms_and_match_legacy`.
> **Формы, где `dig` остаётся механикой домена** (а не «размазанным парсером»):
> `audit`/`queue`/`ratelimit` (их `from_config` — единственный парсер), `profile`
> (вход `TypedConfig::from_value`), `llm_parallel`/`role_ctx_tokens`
> (`hds-llama`), `cline.slow_machine`.
> Проверено: `cargo test -p hds-core` — 101, `-p hds-clip`; `clippy -D warnings`
> и `fmt --check --all` — 0; живой `hds check` — корни, ffmpeg, tesseract,
> perimeter и реранк печатаются как раньше.

> **Выполнено (остаток шага 6 — домен `hds-llama`).** В `hds-ui`
> (`GET /api/chat-model`) спецификатор модели роли chat берётся у **доменного**
> парсера: `hds_llama::config::build(…)` → `RoleConfig::model_spec`
> (`llm.chat.model` → `llm_server.chat.model` → `shared:chat`), а не строкой
> `dig(cfg, "llm_server.chat.model")`. Хелпер `chat_model_spec` и два
> юнит-теста (`chat_model_spec_follows_domain_parser`,
> `chat_model_spec_falls_back_for_remote_provider`) закрепляют:
> * `chat.provider: remote` — llm-host не поднимает chat-роль, роль в
>   `LlmHostConfig` отсутствует, поэтому остаётся прежний `dig`-фолбэк
>   (поведение не меняется);
> * при заданном `llm.chat.model` предупреждение теперь идёт за движком (он
>   читает этот ключ первым) — единственное осознанное отличие, и оно в пользу
>   истины домена;
> * живой `GET /api/chat-model` на боевом `config.yaml` (`llm_server.chat.model:
>   "shared:chat"`) вернул `"warn": null` — как и до правки.
>
> **Структурный предел (не дефект).** Остальные `llm_server.*`/`gpu.*` через
> `dig` живут в `hds-core` (`llm_parallel`, `role_ctx_tokens`) и `hds-index`
> (`diag/gpu`, `diag/index`, `transcribe`): `hds-core` — зависимость
> `hds-llama`, обратный импорт невозможен; `hds-index` намеренно не зависит от
> `hds-llama` («общение только по HTTP», `transcribe.rs`). Доменным парсером их
> может читать только интерфейсный слой — он и читает.

### 6.5 Порядок

1. `hds-core`: `McpHttpConfig`, `max_file_mb`, аксессоры `TypedConfig` + тесты
   (`from_value` на `config.example.yaml` — уже есть, расширить).
2. `hds-app/context.rs` (1 вызов) — **первый** продовый потребитель `TypedConfig`;
   `embedding.dim` берётся из `DesktopConfig`, `dig` остаётся фолбэком при ошибке разбора.
3. `hds-ui/middleware/auth.rs` — с сохранением fail-closed.
4. `routes/status.rs`, `lib.rs` (`ui`, `embedding`, `chat`, `mcp_http`).
5. `tree.rs`, `user.rs`, затем `hds-mcp` (`auth.rs`, `agent.rs`).
6. `hds-cli` (`support.rs`, `cmd/agent_sync.rs`, `cmd/mcp_http.rs`).
7. `transcribe.rs` — отдельной правкой, если появится `hds_transcribe::Settings`
   (сейчас 4 ключа, риск минимальный — оставить на конец).

### 6.6 Критерии

```powershell
cargo test -p hds-core
cargo test -p hds-app ; cargo test -p hds-ui --lib ; cargo test -p hds-mcp ; cargo test -p hds-cli --test config_init
cargo clippy --workspace --all-targets -- -D warnings
```

Плюс: `cargo test -p hds-core config` — разбор `config.example.yaml` остаётся
зелёным, и `hds check` печатает те же пункты.

**Оценка:** 1–1,5 дня (по файлу за проход, каждый — отдельный коммит).

---

## 7. B-1 — поднять до P1 и конкретизировать

> **Выполнено.** `cmd_search`/`cmd_ask` собирают `AppContext` + `SearchService`
> и вызывают `search_in_with`/`ask_in_with` с `LimitPolicy::AsIs`; лимит
> `--limit 100` не обрезается. Соединение CLI открывает сам (`ctx.connect()`),
> чтобы сохранить разные тексты «База данных недоступна» и «Воркер
> извлечения/лемматизации». Рендер вынесен в `render_text`/`render_json` и
> закреплён юнит-тестами (БД и Python не нужны). Хелперы `support::{build_embedder,
> build_sidecar, open_conn_ro}` остались у других команд (`agent`, `index`,
> `reindex`, `watch`, `status`) — их B-1 не касается.

### 7.1 Почему P1

B-1 — третье (и последнее) место, где поиск собирается собственной копией кода:
`hds-cli/src/cmd/search.rs` (68 строк) и `ask.rs` (43) повторяют
`load → open_conn_ro → build_embedder → build_sidecar → hds_search::search|ask →
shutdown → рендер`; хелперы — `hds-cli/src/support.rs`. После шагов 3 и 16
`hds-app` — единственное место, где живут use case-ы, а метрика §4 («3 места → 1»)
без B-1 **не достигается**. Плюс любая правка `hds_search`/пула воркеров
по-прежнему требует синхронной правки CLI.

### 7.2 Что сделать

1. CLI собирает `AppContext` (`hds_app::AppContext::new()`) и `SearchService`
   вместо `support::{build_embedder, build_sidecar, open_conn_ro}`.
2. `cmd_search`: `svc.search(...)`; рендер **не меняется** — `[N] location (score)`
   + сниппет 600 символов, пустая выдача → `Ничего не найдено.` и код 1,
   `--json` → массив `r.to_json()`.
3. `cmd_ask`: `svc.ask(...)`; печать `answer` (или JSON `{answer, sources}`).
4. Хелперы `support::{build_embedder, build_sidecar, open_conn_ro}` удалить,
   если после B-1 их не использует ни одна команда (проверить `grep`).

### 7.3 Главный риск: лимит

`SearchService::search_in` **приводит `limit` к `1..=MAX_LIMIT (30)`**
(`hds_app::clamp_limit`), а `hds search --limit N` сейчас передаёт `N` как есть:
`hds search --limit 100` вернёт 100 фрагментов. Перевод «в лоб» молча обрежет
выдачу до 30 — это изменение контракта CLI.

Решение (в рамках B-1): добавить в сервис явную политику лимита, например
`search_with(query, limit, kinds, LimitPolicy::{Clamp, AsIs})`, и в CLI передавать
`AsIs`; UI/MCP продолжают `Clamp`. Альтернатива — осознанно принять обрезку и
отразить в release notes (хуже: контракт для скриптов).

### 7.4 Критерии

```powershell
cargo test -p hds-cli --test search_cli   # снимки: текст, JSON, код выхода, пустая выдача
cargo test -p hds-cli --test config_init
hds search "тз" --limit 5 ; hds ask "о чём документ"
```

Плюс снимок вывода до/после на одном и том же индексе (текст и JSON) —
`tools/parity/out/` (гитигнорится).

**Оценка:** 0,5–1 день + снимки.

---

## 8. Правки в существующих документах

Внесены вместе с этим планом (текст, без кода):

### 8.1 `ARCHITECTURE_REFACTOR_PLAN.md` §4 — уточнение метрики

| Было | Стало |
|---|---|
| `God Objects (>1500 LOC)` — 7 → 0 | `God Objects (>1500 LOC продового кода, тесты не считаются)` — 7 → 1: `hds-ui::lib` 2640 (не закрыт); `mirror/mod.rs` 725 прод и `results/mod.rs` 27 прод — проходят |

Причина: файл `mirror/mod.rs` — 1951 строк, из них **1226 тестов**; `results/mod.rs` —
1492 строки, из них **1465 тестов**. Без оговорки «тесты не считаются» метрика
спорна и её невозможно проверить (см. §1.3).

### 8.2 `ARCHITECTURE_REFACTOR_BACKLOG.md` — B-1 `P2 → P1`

Изменено в сводке (`P1`), плюс в §B-1 добавлены абзац «Приоритет: P1» и риск
«`SearchService` обрезает `limit` до 30» (B-1.5).

### 8.3 `ARCHITECTURE_REFACTOR_STEPS_15.md` §7 — строка God objects

Приведена к той же метрике: `mirror/mod.rs` 725 прод (проходит), `hds-ui::lib`
2640 (не закрыт), `hds-ui::agent` 2384 — вне плана. Метрика «0» в отчёте шага 15
признана неверной.

---

## 9. Порядок и зависимости

| # | Работа | Зависит от | Почему |
|---|---|---|---|
| 1 | 16.1 `hds-app::process` | — | самостоятельный перенос хелперов |
| 2 | 16.2–16.3 `IndexService` | 16.1 | нужен запуск демона |
| 3 | 16.4 MCP на сервис + 16.6 снять `hds-index` (**W1**) | 16.2–16.3 | удаление зависимости — последним |
| 4 | 16.5 UI `index_action`/`watch_*` | 16.2–16.3 | те же функции, другой рендер |
| 5 | 16b UI: `daemon_alive`, `DiagnosticsService`, реэкспорты (**W2**) | 16.5 | последние 5 мест `hds-index` |
| 6 | 17 `AgentService` | 16.5 (общий `lib.rs`), 16b (если нужен `hds-agent` в UI-графе) | меньше конфликтов по `route_full` |
| 7 | шаг 6 (`TypedConfig`) | 16.2 (в `context.rs` уже новый код) | не пересекаться по `context.rs` |
| 8 | B-1 (**P1**) | — (можно параллельно) | другой крейт (`hds-cli`) |

Правило: **одна работа — один коммит**, после каждого — прогон пакета из §3.7
для затронутого крейта. Зависимости снимаются **только** после того, как
последний `use hds_index::` исчез (не «заодно»).

---

## 10. Итоговый чек-лист (после каждого шага)

```powershell
cargo test -p hds-app ; cargo test -p hds-mcp ; cargo test -p hds-cli
cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api
cargo test -p hds-index --lib
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check --all
cargo build -p hds-ui --no-default-features --features server
cargo tree -p hds-mcp --depth 1 | findstr hds-index   # после 16.6 — нет прямых
cargo tree -p hds-ui  --depth 1 | findstr hds-index   # после 16b — нет прямых
```

Живые проверки (обязательны для шага 16/17, не заменяются юнит-тестами):

* `hds ui` → вкладка «Индексация»: старт/пауза/резюм/стоп, статус «идёт/не идёт»;
* `hds watch` из UI и из CLI: `start` → `status` (pid, lock) → `stop` (pending при
  занятом watcher'е);
* MCP: `index_status`, `start_indexing`, `stop_indexing`, `reindex_path` — тексты
  дословно те же;
* `GET /api/agent/projects`: desktop — 200, чистая server-сборка — 404.

---

## 11. Что этот план **не** делает

* не выполняет шаги (код не менялся) — это карта работ;
* не трогает `hds-ui/src/transcribe.rs` (894 LOC) и вкладку «Анонимизация»
  (`anonymize.rs`, 982) — это отдельные сервисы;
* не переписывает `PLAN_*.md` (`PLAN_W2_LLM_HOST.md`, `PLAN_AUTO_TRANSCRIBE.md`,
  `PLAN_ANONYMIZER_SIDECAR.md`) — их решения остаются в силе;
* не закрывает дефект **D-1** (флак `agent_chat`) — он только упомянут в рисках.








