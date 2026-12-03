# Отчёт о выполнении шагов 1–3 рефакторинга hermes-disk-search

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3, шаги 1–3
> **Ветка:** `agent-privacy-zone` @ `97ff27c` (правки не закоммичены)
> **Состояние:** шаги 1, 2, 3 выполнены и проверены; шаги 4–15 не начинались
> **Следующий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_4_5.md`](ARCHITECTURE_REFACTOR_STEPS_4_5.md)

---

## 1. Сводка

| Шаг | Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|---|
| 1 | Разрыв цикла `hds-mcp::server ↔ hds-mcp::schema` | `Scope` вынесен в новый модуль `crates/hds-mcp/src/scope.rs` | `cargo test -p hds-mcp` | ✅ циклов 0, тесты зелёные |
| 2 | Единый `AppContext` для UI/MCP/CLI | Новый крейт `hds-app` + `context.rs` | `cargo build -p hds-app` | ✅ собирается, 7 тестов |
| 3 | Единая логика поиска/RAG | `search_service.rs` (`SearchService`) | `cargo test -p hds-app` | ✅ 13 тестов пакета |

Интерфейсы (`hds-ui`, `hds-mcp`, `hds-cli`) **ещё не переключены** на `hds-app` — это
шаги 4–5 плана. Поэтому дублирование кода поиска пока физически сохраняется
(см. §6, метрика «дублирование»).

---

## 2. Шаг 1 — разрыв цикла `server ↔ schema`

### 2.1 Что было

`server.rs` вызывал `schema::tool_list_scoped` / `schema::call_scoped`, а
`schema.rs` использовал `server::Scope` — модули ссылались друг на друга, тип
`Scope` принадлежал одной из конфликтующих сторон.

### 2.2 Что стало

```
было:   server → schema → server        (цикл)
стало:  server → schema → scope
        server → scope                  (scope не зависит ни от кого)
```

### 2.3 Изменения по файлам

| Файл | LOC | Изменение |
|---|---|---|
| `crates/hds-mcp/src/scope.rs` | 54 | **новый**: `Scope` (`agent_project`, `global()`, `agent()`, `is_agent()`) + 2 юнит-теста |
| `crates/hds-mcp/src/server.rs` | −40 | удалены `struct Scope` и `impl Scope`; добавлено `use crate::scope::Scope;` |
| `crates/hds-mcp/src/schema.rs` | 1 | `use crate::server::Scope` → `use crate::scope::Scope` |
| `crates/hds-mcp/src/tools.rs` | 1 | сигнатура: `&crate::server::Scope` → `&crate::scope::Scope` |
| `crates/hds-mcp/src/http.rs` | 1 | `server::Scope::agent(..)` → `crate::scope::Scope::agent(..)` |
| `crates/hds-mcp/src/lib.rs` | 2 | `pub mod scope;` + `pub use scope::Scope;`; `Scope` убран из реэкспорта `server::{…}` |

### 2.4 Обратная совместимость

* `hds_mcp::Scope` работает как раньше (реэкспорт из `scope`, а не из `server`);
* `hds_mcp::server::INSTRUCTIONS` не тронут — его использует тест
  `crates/hds-mcp/tests/protocol.rs:32`;
* сигнатуры `handle`, `handle_scoped`, `handle_line`, `schema::call_scoped`,
  `tools::search_local_files` не изменились — поменялся только путь типа.

---

## 3. Шаг 2 — крейт `hds-app` и `AppContext`

### 3.1 Состав крейта

`crates/hds-app/Cargo.toml` (новый member в корневом `Cargo.toml`,
`Cargo.lock` обновился). Зависимости — по §3 «Шаг 2» плана: `hds-core`,
`hds-index`, `hds-search`, `hds-extract`, `hds-agent`, `hds-anonymize`
(+ `rusqlite`; dev — `serde_yaml`). Правило §2.2 соблюдено: интерфейсных
крейтов в зависимостях нет.

`hds-agent` и `hds-anonymize` пока не используются в коде — это задел на шаги
12–13 (`agent_service`); предупреждений сборка не даёт.

### 3.2 `crates/hds-app/src/context.rs` (282 LOC)

| Член | Назначение |
|---|---|
| `pub cfg: Config` | разобранный `config.yaml` |
| `pub embedder: Embedder` | клиент эмбеддингов (фасад `:8011`) |
| `pub projects: Option<Vec<String>>` | фильтр проектов токена (M1 T4): `None` ≠ `Some([])` |
| `root`, `db_path`, `read_only` | производные пути и режим соединений (`db_abs_path`, `db.read_only_conns`) |
| `sidecar: Mutex<Option<Arc<Sidecar>>>` | ленивый общий Python-воркер |

| Метод | Назначение |
|---|---|
| `new()` / `with_projects(Option<Vec<String>>)` | как в плане |
| `from_config(cfg, projects)` | конструктор с явным конфигом (тесты, вызывающие с готовым `cfg`) |
| `root()`, `db_path()`, `read_only()`, `project_filter()` | доступ к производным значениям |
| `connect()` | соединение **читателя** (`open_ro` при `db.read_only_conns`, иначе прежнее rw) |
| `connect_rw()` | соединение **писателя**: создаёт БД и применяет схему |
| `sidecar()` | ленивый воркер; `is_alive()` → мёртвый заменяется свежим |

### 3.3 Два осознанных отклонения от эскиза §3 «Шаг 2»

Эскиз плана предлагал `db: Connection` и `sidecar: Sidecar`. Реализовано иначе, с
обоснованием в доккомментарии модуля:

1. **Соединение не хранится**, а открывается методом `connect()` на операцию.
   `rusqlite::Connection` не `Sync` → `Arc<AppContext>` нельзя было бы передавать
   между потоками, а `hds ui` (`crates/hds-ui/src/lib.rs:2688`) и `hds mcp-http`
   (`crates/hds-mcp/src/http.rs:949`) обслуживают запросы потоками. Вариант
   `Mutex<Connection>` сериализовал бы поиск на время HTTP-запросов эмбеддингов
   и RPC воркера. Поведение сохранено прежним: соединение на запрос.
2. **Sidecar поднимается лениво**, а не в конструкторе: запуск Python в `new()`
   означал бы «воркер на контекст», то есть ровно ту проблему 3 плана, от
   которой уже уходили в `hds-mcp` (статический воркер + idle-таймаут 60 с).
   Логика живости перенесена из `shared_sidecar` (`hds-mcp/src/tools.rs:64-82`),
   чтобы не появилось третьей копии.

`Send + Sync` зафиксирован компиляционным тестом `context_is_send_and_sync`: если
в контекст добавят `!Sync` член, тест перестанет собираться.

### 3.4 Тесты `context.rs` (7)

`context_is_send_and_sync`, `db_path_is_resolved_from_config`,
`projects_filter_is_kept`, `empty_projects_filter_is_not_none`,
`no_projects_filter_by_default`, `read_only_reader_refuses_missing_db`,
`writer_creates_db_with_schema` (пишет только во временный каталог `%TEMP%`,
уборка в `Drop`; репозиторий не трогается).

---

## 4. Шаг 3 — `SearchService`

### 4.1 Файл `crates/hds-app/src/search_service.rs` (299 LOC)

| API | Назначение |
|---|---|
| `SearchService::new(Arc<AppContext>)`, `ctx()` | сервис над контекстом |
| `search(query, limit, kinds) -> Result<Vec<SearchResult>>` | гибридный поиск (FTS + векторы + CLIP) |
| `search_in(&conn, …)` | то же по открытому соединению (MCP делает ещё запросы по той же БД) |
| `ask(question, limit) -> Result<Answer>` / `ask_in(…)` | RAG: поиск → контекст → чат-роль |
| `lag_note(project) -> String` | предупреждение об отставании индекса проекта (TR-4.7) |
| `clamp_limit(n)`, `MAX_LIMIT = 30` | контракт «1…30» в одном месте |
| `parse_kinds("a, b")` | разбор `kinds` из строки (единая точка) |
| `format_results(&[SearchResult])` | текстовая выдача `[N] путь (стр. P)` + сниппет |
| `lag_note(conn, cfg, project)` | порт `hds-mcp::tools::lag_note` (текст не изменён) |

### 4.2 Откуда перенесено

| Источник | Что перенесено |
|---|---|
| `crates/hds-ui/src/lib.rs:318-367` (`search_json`) | открытие БД/эмбеддера/sidecar, разбор `kinds`, `limit.clamp(1,30)`, вызов `hds_search::search` |
| `crates/hds-ui/src/lib.rs:369-387` (`ask_json`) | то же для `hds_search::ask` |
| `crates/hds-mcp/src/tools.rs:119-187` (`search_local_files`) | фильтр проектов, `MAX_LIMIT`, подсказка о `capped` |
| `crates/hds-mcp/src/tools.rs:222-276` (`ask_my_files`) | RAG-вызов с `projects` и `limit` |
| `crates/hds-mcp/src/tools.rs:85-97` (`format_results`) | `format_results` |
| `crates/hds-mcp/src/tools.rs:100-111` (`parse_kinds`) | `parse_kinds` |
| `crates/hds-mcp/src/tools.rs:189-220` (`lag_note`) | `lag_note` (TR-4.7) |

### 4.3 Сохранённая семантика

* пустая выдача — `Ok(vec![])` («ничего не найдено»), а не ошибка;
* инфраструктурные сбои (нет БД, нет интерпретатора воркера, отравленный
  мьютекс) — `Err(CoreError)`, чтобы интерфейс показал причину
  (`"Ошибка конфигурации: …"`, `"База данных недоступна: …"` — как раньше);
* порядок операций: сначала соединение, потом sidecar (тест
  `search_reports_db_error` это фиксирует — Python не запускается, если БД нет).

### 4.4 Тесты `search_service.rs` (6)

`parse_kinds_trims_and_drops_empties`, `parse_kinds_empty_is_none`,
`clamp_limit_keeps_contract_range`,
`format_results_numbers_sources_and_flattens_snippets` (сверено с
`hds_search::format_location`), `search_reports_db_error` (и `search`, и `ask`),
`service_keeps_project_filter`.

---

## 5. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| `cargo test -p hds-mcp` | все наборы зелёные: lib 4, далее 6, 6, 4, 7, 4 (3 passed + 1 ignored), 3; **0 failed** |
| `cargo build -p hds-app` | OK, предупреждений нет |
| `cargo test -p hds-app` | **13 passed; 0 failed**, `test_exit=0` |
| `cargo check --workspace` | `check_exit=0` (остальные крейты не сломаны) |
| `cargo clippy -p hds-app --all-targets` | замечаний нет |
| `cargo fmt --check -p hds-app` | `fmt_exit=0` |

Отдельно проверено, что ссылок на удалённый `server::Scope` в репозитории не
осталось, а `hds_mcp::Scope` продолжает работать как публичный реэкспорт.

---

## 6. Метрики плана (§4) — состояние после шагов 1–3

| Метрика | До | Сейчас | Когда закроется |
|---|---|---|---|
| Циклические зависимости | 1 (`server ↔ schema`) | **0** | закрыто шагом 1 |
| God objects (>1500 LOC) | 7 | 7 — без изменений (топ-5 по `PROJECT_MAP.md` §0: `hds-index::diag` 4790, `hds-llama::host` 4300, `hds-agent::results` 3107, `hds-agent::mirror` 3025, `hds-ui::lib` 3093) | шаги 10–14 |
| Дублирование поиска | 3 места | 3 места в интерфейсах + 1 общая реализация в `hds-app` | шаг 5 (MCP), шаг 4 (UI) |
| Типизация конфига | `Value` | `Value` | шаг 6 |
| Маршруты агента в server | 403 в runtime | без изменений | шаг 9 |
| Sidecar на запрос | запуск/остановка | `AppContext` умеет держать один воркер на контекст; pooling — шаг 15 | шаг 15 |

---

## 7. Состояние git

```
 M Cargo.lock
 M Cargo.toml
 M crates/hds-mcp/src/http.rs
 M crates/hds-mcp/src/lib.rs
 M crates/hds-mcp/src/schema.rs
 M crates/hds-mcp/src/server.rs
 M crates/hds-mcp/src/tools.rs
?? crates/hds-app/
?? crates/hds-mcp/src/scope.rs
?? ARCHITECTURE_REFACTOR_STEPS_1_3.md     (этот отчёт)
?? ARCHITECTURE_REFACTOR_PLAN.md          (был до начала работ)
?? tools/count_loc.py                     (был до начала работ)
```

Ничего не закоммичено: коммит — решение владельца. Файлы, пришедшие до начала
правок (`ARCHITECTURE_REFACTOR_PLAN.md`, `tools/count_loc.py`), не трогались.

---

## 8. Риски и замечания к следующим шагам

1. **Жизненный цикл sidecar в UI (шаг 4).** Сейчас `search_json`/`ask_json`
   делают `sidecar()` + `sidecar.shutdown()` на каждый запрос
   (`hds-ui/src/lib.rs:330-357`). Через `AppContext` воркер живёт в контексте,
   поэтому UI должен держать **один `Arc<AppContext>` на процесс** (как это уже
   делает MCP статическим воркером). Иначе каждый запрос будет оставлять
   Python-процесс до idle-таймаута 60 с. Поведение меняется осознанно (это и есть
   проблема 3 плана), но должно быть проверено на живом стенде.
2. **Неиспользуемые зависимости `hds-agent` / `hds-anonymize`** в `hds-app`
   добавлены по §3 «Шаг 2» под шаги 12–13; если решено иначе — их надо убрать,
   чтобы не тянуть лишнее в сборку интерфейсов.
3. **Паритет поиска.** `hds-search` не изменялся, паритет-тесты
   (`tools/parity/golden`, `hds-index/tests/pipeline_parity.rs`) не запускались:
   шаги 1–3 не меняют ни алгоритмов, ни схемы БД — только размещение кода.
   После шагов 4–5 (переключение интерфейсов на сервис) прогон паритета обязателен.
4. **`PROJECT_MAP.md` устарел** по факту: появился модуль `hds-mcp::scope` и
   крейт `crates/hds-app`. Пересобрать карту после серии шагов:
   `powershell -NoProfile -ExecutionPolicy Bypass -File tools\gen_project_map.ps1 -OutDir $env:TEMP\hds-map`.
5. **Дефекты, найденные попутно**, ведутся отдельно —
   [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md): `D-1`
   (флакующая гонка `abort`/`busy` в агентской ветке, `hds-ui::agent_session`).
   К шагам 1–3 отношения не имеет, подтверждено на чистой базовой линии.
6. **Рекомендуемые доработки сверх плана** — в
   [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md):
   `B-1` — свести `hds search`/`hds ask` на `hds_app::SearchService` (после шага 5
   на сервисе работают UI и MCP, CLI остался третьим местом сборки).

---

## 9. Что дальше (по плану)

| Шаг | Содержание | Критерий |
|---|---|---|
| 4 | `hds-ui`: тонкий роутер, `routes/{mod,search,status}.rs`, зависимость `hds-app` | `cargo test -p hds-ui` |
| 5 | `hds-mcp`: `tools.rs` — тонкие обёртки над `SearchService` | `cargo test -p hds-mcp` |
| 6 | Типизация конфига (`config/{mod,schema,desktop,server}.rs`) | `cargo test -p hds-core` |
