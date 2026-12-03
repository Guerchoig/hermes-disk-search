# Отчёт о выполнении шагов 4–5 рефакторинга hermes-disk-search

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3, шаги 4–5
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–5 выполнены и проверены; шаги 6–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_1_3.md`](ARCHITECTURE_REFACTOR_STEPS_1_3.md)

---

## 1. Сводка

| Шаг | Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|---|
| 4 | `hds-ui` — тонкий роутер, бизнес-логика в `hds-app` | `routes/{mod,search,status}.rs`; `lib.rs` — только транспорт и гейты | `cargo test -p hds-ui` | ✅ весь набор зелёный (`exit=0`), 1 флак (см. §2.5 — дефект `D-1`, к шагу не относится) |
| 5 | `hds-mcp` — тонкие инструменты над `hds-app` | `tools.rs` вызывает `SearchService`; процессный контекст переехал в `hds_app::shared` | `cargo test -p hds-mcp` | ✅ `exit=0`; e2e `agent_acceptance` (живой MCP) — passed |

### 1.1 Что изменилось в объёме

`git diff --stat` по отслеживаемым файлам (шаги 1–5 суммарно):

```
 Cargo.lock                   |  17 +++++
 Cargo.toml                   |   2 +-
 crates/hds-mcp/Cargo.toml    |   3 +
 crates/hds-mcp/src/http.rs   |   2 +-
 crates/hds-mcp/src/lib.rs    |   4 +-
 crates/hds-mcp/src/schema.rs |   2 +-
 crates/hds-mcp/src/server.rs |  31 +-------
 crates/hds-mcp/src/tools.rs  | 168 +++++++++-------------------------
 crates/hds-ui/Cargo.toml     |   3 +
 crates/hds-ui/src/lib.rs     | 153 ++++++----------------------------
 10 files changed, 81 insertions(+), 304 deletions(-)
```

Плюс новые (untracked) файлы, которых в диффе нет:

| Файл | LOC | Шаг |
|---|---|---|
| `crates/hds-mcp/src/scope.rs` | 54 | 1 |
| `crates/hds-app/src/context.rs` | 320 | 2 (+`with_filter` на шаге 4) |
| `crates/hds-app/src/search_service.rs` | 299 | 3 |
| `crates/hds-app/src/shared.rs` | 102 | 5 |
| `crates/hds-app/src/lib.rs` | 25 | 2–5 |
| `crates/hds-ui/src/routes/mod.rs` | 15 | 4 (сжат на шаге 5) |
| `crates/hds-ui/src/routes/search.rs` | 41 | 4 |
| `crates/hds-ui/src/routes/status.rs` | 88 | 4 |

Ключевые «похудевшие» файлы: `hds-ui/src/lib.rs` **3093 → 2981**,
`hds-mcp/src/tools.rs` **442 → 353**.

---

## 2. Шаг 4 — `hds-ui`: тонкий роутер

### 2.1 Новые файлы

| Файл | LOC | Содержимое |
|---|---|---|
| `crates/hds-ui/src/routes/mod.rs` | 15 (после шага 5) | объявление модулей и реэкспорт процессного контекста из `hds_app` |
| `crates/hds-ui/src/routes/search.rs` | 41 | `search_json(svc, query, limit, kinds)` → массив с `location`; `ask_json(svc, question)` → `{answer, sources[]}`; `ASK_LIMIT = 8` |
| `crates/hds-ui/src/routes/status.rs` | 88 | `status_json(ctx, running)` → `{index, llm_host}`; `llm_host_status(cfg)` (перенесена из `lib.rs`, использовалась ещё и `/api/diagnostics`) |

### 2.2 Что осталось в `lib.rs`

Три публичные функции стали обёртками (было ≈26 + 48 + 19 строк, стало по 5–6):

```rust
pub fn status_json() -> Value {                    // /api/status
    match routes::app_context() {
        Ok(ctx) => routes::status::status_json(&ctx, index_running()),
        Err(e) => json!({ "error": e }),
    }
}
pub fn search_json(query, limit, kinds, projects) -> Value {   // /api/search
    match routes::search_service(projects.map(|p| p.to_vec())) {
        Ok(svc) => routes::search::search_json(&svc, query, limit, kinds),
        Err(e) => json!({ "error": e }),
    }
}
pub fn ask_json(question) -> Value {               // /api/ask
    match routes::search_service(None) {
        Ok(svc) => routes::search::ask_json(&svc, question),
        Err(e) => json!({ "error": e }),
    }
}
```

`/api/diagnostics` и `/api/chat-model` теперь берут состояние хоста через
`routes::status::llm_host_status` — второй копии HTTP-опроса `/internal/status`
в `lib.rs` больше нет.

Импорты `Embedder`/`Sidecar` в `lib.rs` остались нужны только `run_index_bg`
(пакетная индексация), `connect_ro` — `tree.rs`.

### 2.3 Фильтр проектов и sidecar: как удалось совместить

`AppContext` научился `with_filter(projects)` (`crates/hds-app/src/context.rs`):
конфиг, пути и **слот sidecar** общие (`Arc`), отличается только фильтр
проектов. Следствия:

* **один Python-воркер на процесс** UI (как раньше в MCP статическим
  `SIDECAR`), а не `spawn` + `shutdown` на каждый запрос;
* **фильтр проектов токена — свой на запрос** (копия контекста);
* контекст кэшируется, но инвалидируется по отпечатку `config.yaml`
  (путь + размер + mtime) — правка конфига в UI применяется без перезапуска.

Защита от регресса: тест `with_filter_shares_sidecar_slot_and_paths`
(`Arc::ptr_eq` на слот) + компиляционный `context_is_send_and_sync`.

### 2.4 Проверки шага 4

| Команда | Результат |
|---|---|
| `cargo test -p hds-ui` | `exit=0`: 43 (lib) + 11 + 9 (`agent_chat`) + 2 + 8 + 3 + 1 + 6 + 37 (`ui_core`) + 5 |
| `cargo test -p hds-app` | 14 (на момент шага 4) |
| `cargo clippy` / `cargo fmt --check` (`hds-ui`, `hds-app`) | замечаний нет / `fmt_exit=0` |
| `cargo check --workspace` | `check_exit=0` |

### 2.5 Про падавший тест `agent_chat::abort_cancels_pending_ask`

Первое падение: первый прогон дал 1 failed. Проверка на чистой базовой линии
(`git stash -u`, 4 прогона на `HEAD`) дала **passed, FAILED, passed, passed** —
гонка существует до рефакторинга. Заведён дефект **D-1** в
[`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md)
(область: `hds-ui::agent_session` + `hds-agent::gateway`, A5.3), статус `OPEN`.
Повторное падение после шага 5 описано в §3.4 — там же прогон `--no-fail-fast`,
где этот тест проходит.

---

## 3. Шаг 5 — `hds-mcp`: тонкие инструменты

### 3.1 Процессный контекст переехал в `hds-app` (`shared.rs`, 102 LOC)

| Функция | Назначение |
|---|---|
| `fingerprint_of(path)` / `config_fingerprint()` | отпечаток конфига (путь + размер + mtime), есть тест |
| `app_context() -> Result<Arc<AppContext>, String>` | один контекст (и один sidecar) на процесс, пересборка при правке конфига |
| `search_service(projects)` | сервис с фильтром проектов токена |

Причина переноса: такой кэш нужен **и UI, и MCP**. Оставить его в UI и завести
второй в MCP — это ровно та копипаста, с которой борется план. Поэтому кэш
живёт в прикладном слое, а `crates/hds-ui/src/routes/mod.rs` стал реэкспортом:

```rust
pub mod search;
pub mod status;

pub use hds_app::{app_context, config_fingerprint, search_service};
```

### 3.2 `hds-mcp/src/tools.rs`: что заменено

| Было (своя сборка) | Стало |
|---|---|
| `load()` → `connect_ro` → `Embedder::from_config` → `shared_sidecar` → `hds_search::search` | `service(projects)` → `svc.ctx().connect()` → `svc.search_in(...)` |
| то же для `hds_search::ask` | `svc.ask_in(...)` |

**Удалено из MCP (перенесено в `hds-app`, шаг 3):** статический `SIDECAR` +
`shared_sidecar` (~30 строк), `format_results`, `parse_kinds`, `lag_note`
(~66 строк суммарно). Пачечная индексация (`start_indexing`, `reindex_path`)
осталась на локальном `sidecar()` с `shutdown()` — это не RAG-путь.

### 3.3 Что сохранено дословно

* **тексты ошибок** — за счёт разделения шагов: контекст → `"Ошибка
  конфигурации: …"`, соединение → `"База данных недоступна: …"`, воркер
  (`search_in`/`ask_in` падают только на sidecar) → `"Воркер извлечения/лемматизации: …"`;
* **тексты выдачи**: `Найдено N фрагментов:` + подсказка при `capped`, `next`
  (агент/обычный маршрут), предупреждение об отставании индекса **только** на
  маршруте агента (TR-4.7);
* `limit` 1…30, разбор `kinds`, фильтр проектов токена (M1 T4);
* имена и схемы инструментов (`schema.rs`) не менялись.

### 3.4 Проверки шага 5

| Команда | Результат |
|---|---|
| **`cargo test -p hds-mcp`** (критерий шага) | **`exit=0`**: 10, 0, 2, 3 (24 с), 3 (24 с), 4, 6, 6, 4, 7, 3 (+1 ignored), 3, 0 |
| `cargo test -p hds-cli --test agent_acceptance` | **1 passed**, 48.8 с — e2e: агент ищет через живой `hds mcp --http`, маршрут `/mcp/agent/P0001` |
| `cargo test -p hds-app` | 15 passed (14 + тест отпечатка конфига) |
| `cargo test -p hds-ui --lib --test ui_core` | 42 + 37 passed |
| `cargo build -p hds-mcp` / `-p hds-ui` | без предупреждений |
| `cargo clippy -p hds-mcp -p hds-app -p hds-ui --all-targets` | замечаний нет |
| `cargo fmt --check` (те же три крейта) | `fmt_exit=0` |
| `cargo check --workspace` | `check_exit=0` |

Замечание: число lib-тестов `hds-ui` уменьшилось 43 → 42 — тест отпечатка
конфига переехал вместе с кодом в `hds-app` (там теперь 15 тестов).

Повторный полный прогон `hds-ui` уже после шага 5 снова попал в гонку **D-1**
(`agent_chat::abort_cancels_pending_ask`, 188 с). Прогон с `--no-fail-fast`
подтвердил, что всё остальное зелёное, а сам тест в этом же прогоне прошёл:

```
42 ok | 0 ok | 11 ok | 9 ok (agent_chat, 63 с) | 2 ok | 8 ok | 3 ok | 1 ok
| 6 ok | 37 ok | 5 ok | 0 ok        — ни одного FAILED
```

---

## 4. Метрики плана (§4) после шагов 4–5

| Метрика | До плана | Сейчас | Когда закроется |
|---|---|---|---|
| Циклические зависимости | 1 | **0** | закрыто (шаг 1) |
| God objects (>1500 LOC) | 7 | 7 — без изменений; `hds-ui::lib` **3093 → 2981** (ещё >1500, но близко) | шаги 10–14 |
| Дублирование поиска | 3 места | **1 место** — `hds-cli` (`hds search`, `hds ask`); UI и MCP на `SearchService` | вне плана: доработка **B-1** |
| Типизация конфига | `Value` | `Value` | шаг 6 |
| Маршруты агента в server | 403 в runtime | без изменений | шаг 9 |
| Sidecar на запрос | запуск/остановка | **один воркер на процесс** (`hds_app::shared`), пул — шаг 15 | шаг 15 |

Рекомендация «свести CLI на `SearchService`» зафиксирована как **B-1** в
[`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md) — с
контрактом вывода, рисками и критериями приёмки.

---

## 5. Состояние git

```
 M Cargo.lock
 M Cargo.toml
 M crates/hds-mcp/Cargo.toml
 M crates/hds-mcp/src/{http,lib,schema,server,tools}.rs
 M crates/hds-ui/Cargo.toml
 M crates/hds-ui/src/lib.rs
?? crates/hds-app/                      (context, search_service, shared, lib + 15 тестов)
?? crates/hds-mcp/src/scope.rs
?? crates/hds-ui/src/routes/            (mod, search, status)
?? ARCHITECTURE_REFACTOR_PLAN.md        (был до начала работ)
?? ARCHITECTURE_REFACTOR_STEPS_1_3.md
?? ARCHITECTURE_REFACTOR_STEPS_4_5.md   (этот отчёт)
?? ARCHITECTURE_REFACTOR_DEFECTS.md     (D-1)
?? ARCHITECTURE_REFACTOR_BACKLOG.md     (B-1)
?? tools/count_loc.py                   (был до начала работ)
```

Ничего не закоммичено — коммит за владельцем. Файлы, пришедшие до начала работ
(`ARCHITECTURE_REFACTOR_PLAN.md`, `tools/count_loc.py`), не трогались.

---

## 6. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 6 | Типизация конфига: `crates/hds-core/src/config/{mod,schema,desktop,server}.rs`, `dig()` — как deprecated | `cargo test -p hds-core` |
| 7 | Единый шаблон конфига (`config.example.yaml`), рендер по профилю | `cargo test -p hds-cli config_init` |
| 8 | Middleware UI-гейтов (`middleware/{auth,csrf}.rs`) | `cargo test -p hds-ui ui_auth` |

Связанные записи: дефект **D-1** (журнал дефектов) и доработка **B-1**
(бэклог) — обе вне рамок шагов 4–5 и не блокируют шаг 6.
