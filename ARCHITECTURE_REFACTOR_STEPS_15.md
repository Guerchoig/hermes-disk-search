# Отчёт: шаг 15 — sidecar pooling в `hds-app`

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 15», §1.2 (проблема 3), §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–15 выполнены и проверены — **план §3 закрыт целиком**
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_14.md`](ARCHITECTURE_REFACTOR_STEPS_14.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| Пул sidecar-воркеров: `acquire()`/`release()`, переиспользование между запросами | Новый модуль `crates/hds-app/src/sidecar_pool.rs`: `SidecarPool` (+`PooledSidecar` — RAII), учёт `idle`/`live`, лимиты `MAX_LIVE`/`MAX_IDLE`, ожидание на `Condvar` при исчерпании лимита; `AppContext` держит `Arc<SidecarPool>` вместо слота `Arc<Mutex<Option<Arc<Sidecar>>>>`; `SearchService::search_in`/`ask_in` берут воркера из пула | `cargo test -p hds-app` | ✅ **22 passed, 0 failed, 1 ignored** (`TEST_EXIT=0`); было 15 тестов — добавлено 7 unit + 1 живая (ignored) проба; живая проба переиспользования настоящего Python-воркера — `ok` |

Метрика §4 «Sidecar на запрос → Pool»: **выполнена** — процесс переиспользуется
между запросами, параллельные запросы идут до `MAX_LIVE` процессов вместо
очереди к одному.

---

## 2. Что сделано

### 2.1 Карта файлов

| Файл | Строк | Что внутри |
|---|---|---|
| `crates/hds-app/src/sidecar_pool.rs` | **496** (прод 270 + тесты 226) | `MAX_LIVE = 4`, `MAX_IDLE = 2`; трейт `PoolWorker` (+`impl for Sidecar`); `Inner { idle, live }`; `SidecarPool::{new, with_spawn, with_limits, max_live, max_idle, live, idle, acquire, release, lock_inner}`; `PooledSidecar` (+`Deref`, +`Drop` → `release`); `spawn_sidecar` (тот же текст ошибки, что был в `AppContext`); 7 unit-тестов на поддельном воркере + 1 `#[ignore]` живая проба |
| `crates/hds-app/src/context.rs` | 308 (было 320) | поле `sidecar: Arc<SidecarPool>`; `from_config` собирает пул; `with_filter` делит **тот же** пул (`Arc::clone`); `sidecar() -> Result<PooledSidecar>` = `pool.acquire()`; доккомментарии про шаг 15 |
| `crates/hds-app/src/search_service.rs` | 299 | `search_in`/`ask_in`: `let side = self.ctx.sidecar()?;` → `hds_search::…(…, side.worker(), …)`; **сигнатуры не менялись** |
| `crates/hds-app/src/lib.rs` | 29 | `pub mod sidecar_pool;`, `pub use sidecar_pool::{PooledSidecar, SidecarPool, MAX_IDLE, MAX_LIVE};` |

### 2.2 Как устроен пул

```rust
pub struct SidecarPool<W: PoolWorker = Sidecar> {
    spawn: Box<dyn Fn() -> Result<W> + Send + Sync>,
    max_live: usize, max_idle: usize,
    inner: Mutex<Inner<W>>,   // idle: Vec<W>, live: usize
    ready: Condvar,
}
```

* **`acquire()`** — снимает свободного воркера; мёртвых из `idle` выбрасывает
  (idle-timeout 60 с / падение); если `live < max_live` — поднимает нового
  (блокировку на время спавна отпускает); иначе ждёт на `Condvar` (прежнее
  поведение «очередь к воркеру» сохраняется, но с параллелизмом до `max_live`).
  Сбой запуска слот не занимает — следующий вызов пробует снова.
* **`release(worker)`** — возвращает в `idle`, только если процесс жив и
  простаивающих меньше `max_idle`; иначе закрывает (`shutdown` → EOF stdin) и
  уменьшает `live`. Отравленную блокировку обрабатывает без паники.
* **`PooledSidecar`** — `Deref` до воркера и `Drop` → `release`: воркер
  возвращается даже при ошибке/панике в вызывающем коде.
* **`PoolWorker`** — трейт (`is_alive`/`shutdown`), чтобы тесты пула не
  поднимали Python (тот же приём, что `Anonymizer`/`TextExtractor` в шаге 13).

### 2.3 Что сохранено (обязательные условия HANDOFF §7)

| Условие | Как выполнено |
|---|---|
| `AppContext: Send + Sync` | компиляционный тест `context_is_send_and_sync` зелёный; пул `Send + Sync` закреплён тестом `pool_is_send_and_sync` |
| `with_filter` делит **пул**, а не создаёт воркера | `Arc<SidecarPool>` клонируется; тест `with_filter_shares_sidecar_slot_and_paths` (`Arc::ptr_eq`) |
| idle-timeout воркера (60 с) и закрытие по EOF stdin | `Sidecar::spawn` не менялся; простаивающий процесс выходит сам, пул выбрасывает мёртвых при выдаче — процесс не живёт дольше прежнего |
| сигнатуры `search_in`/`ask_in`, `routes::search_service`, MCP `tools::service` | не менялись (правка только внутри `search_in`/`ask_in`) |
| 15 тестов `hds-app` зелёные | 22 passed (15 прежних + 7 новых), 1 ignored |

---

## 3. Что сохранено дословно (контракт)

* **текст ошибки** «не найден интерпретатор воркера в `<root>`» — переехал в
  `sidecar_pool::spawn_sidecar` без изменений (его показывают UI/MCP/CLI);
* **текст** «sidecar: блокировка отравлена» — тот же (теперь в `lock_inner`);
* **поведение при первом запросе**: Python не поднимается ни в конструкторе
  контекста, ни в `AppContext::new` — только в `sidecar()`/`acquire()`;
* **поведение выдачи**: воркер, вышедший по idle-таймауту или упавший,
  заменяется свежим в том же вызове;
* **соединения с БД**: по-прежнему открываются на операцию
  (`AppContext::connect`), контекст не держит `Connection`;
* **фильтр проектов**: `with_filter` — копия контекста с чужим фильтром и общим
  пулом; `Some(&[])` = «не видно ничего»;
* **публичный API `hds-app`**: `AppContext::{new, with_projects, from_config,
  with_filter, connect, connect_rw, root, db_path, read_only, project_filter,
  sidecar}` — на месте; изменился только тип возврата `sidecar()`
  (`Arc<Sidecar>` → `PooledSidecar`), а им пользуется лишь `search_service`
  внутри крейта (проверено поиском по всему репозиторию).

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-app`** (критерий) | `TEST_EXIT=0`: **22 passed**, 0 failed, **1 ignored** (перепроверено после `cargo fmt`) |
| — базовая линия до правок | 15 passed (тесты `context` 8, `search_service` 6, `shared` 1) |
| `cargo test -p hds-app live_pool_reuses_python -- --ignored` | `LIVE_EXIT=0`: **1 passed** (0.45 с) — настоящий Python-воркер `hds-extract` поднят пулом, возвращён и переиспользован с тем же PID |
| `cargo check -p hds-app --all-targets` | 0 ошибок, 0 предупреждений |
| `cargo check --workspace` | `WS_EXIT=0` |
| `cargo clippy -p hds-app --all-targets` | `CLIP=0`, замечаний нет |
| `cargo fmt --check -p hds-app` | `FMT2=0` (до форматирования diff был только в `sidecar_pool.rs`) |
| `cargo test -p hds-mcp` | `MCP_EXIT=0`: все наборы зелёные (10 + 2 + 3 + 3 + 4 + 6 + 6 + 4 + 7 + 3 + 3) |
| `cargo test -p hds-ui --lib` | `UI_EXIT=0`: **46 passed** (как в HANDOFF §8) |

---

## 5. Состояние git (после шага 15)

```
?? crates/hds-app/src/sidecar_pool.rs   (496)   — новый модуль пула
 M crates/hds-app/src/context.rs        (308)   — поле-pool, sidecar() → PooledSidecar
 M crates/hds-app/src/search_service.rs (299)   — side.worker() в search_in/ask_in
 M crates/hds-app/src/lib.rs            (29)    — pub mod/реэкспорт
?? ARCHITECTURE_REFACTOR_STEPS_15.md            — этот отчёт
```

(крейт `crates/hds-app/` целиком ещё untracked — он появился на шаге 2).
Ничего не закоммичено; боевые `PLAN_*.md`, `RELEASE_NOTES_*`, `*_HANDOFF*.md`
не тронуты, правки шагов 1–14 не затронуты.

---

## 6. Решения, которые стоит знать

1. **Лимиты — константы, а не конфиг.** `MAX_LIVE = 4`, `MAX_IDLE = 2`:
   каждый воркер — отдельный Python (~100 МиБ). Конфиг-ключ не заводил: это
   шаг «убрать запуск на запрос», а не новая политика; при необходимости
   лимиты меняются в одном месте (`SidecarPool::with_limits`).
2. **Ожидание вместо ошибки на лимите.** Старое поведение — очередь к одному
   воркеру (внутри `Sidecar` `Mutex<Worker>`); на лимите пул ждёт на `Condvar`,
   поэтому запросы не падают, а идут по мере освобождения процессов.
3. **Трейт `PoolWorker` вместо конкретного `Sidecar`.** Иначе unit-тесты пула
   требовали бы Python/NER — на этой машине и в CI это хрупко (см. D-1 про
   машинозависимые тесты). Живая проба вынесена в `#[ignore]` и запускается явно.
4. **`#[ignore]`-проба остаётся в коде.** Она полезна при разборе инцидентов
   («пул реально переиспользует процесс?») и ничего не стоит в обычном прогоне.

---

## 7. Итог по плану §3 (шаги 1–15)

| Метрика §4 | До | После |
|---|---|---|
| Циклические зависимости | 1 (`hds-mcp::server ↔ schema`) | **0** (шаг 1) |
| God objects (>1500 LOC **продового** кода, тесты не считаются) | 7 | **не закрыто** (метрика «0» неверна): проходят — `diag` max 1239, `host` 1439, `results` 27 прод (1465 тестов), `mirror` 725 прод (1226 тестов), `config` max 840, `hds-mcp::tools` 353; **не закрыт** `hds-ui::lib` 2640; вне плана — `hds-ui::agent` 2384 прод |
| Правила зависимостей §2.2 | нарушены (интерфейсы импортируют домен) | **не выполнены для индексации/диагностики/watch**: `hds-ui`, `hds-mcp` → `hds-index` напрямую |
| Дублирование поиска | 3 места (UI, MCP, CLI) | **1 место** — `hds_app::SearchService` (UI и MCP); CLI — долг `B-1` |
| Типизация конфига | `Value` | `DesktopConfig`/`ServerConfig` + `TypedConfig` (шаг 6), `dig()` сохранён |
| Маршруты агента в server | 403 (runtime) | **отсутствуют** (compile-time, шаг 9) |
| Sidecar на запрос | запуск/остановка | **пул** с переиспользованием (шаг 15) |

Помимо двух незакрытых строк таблицы остаются добровольные улучшения из
[`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md)
(`B-1`…`B-5`) и дефект `D-1` (флак агентского теста) из
[`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md).
Коммит серии — решение владельца.

