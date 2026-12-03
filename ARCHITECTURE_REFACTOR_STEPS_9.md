# Отчёт: шаг 9 — разделение маршрутов desktop/server

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 9», §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–9 выполнены и проверены; шаги 10–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_6_8.md`](ARCHITECTURE_REFACTOR_STEPS_6_8.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| Маршруты агента — только в desktop-сборке (feature flag) | `[features] default = ["desktop"] / desktop / server`; маршруты `/api/agent/*` вынесены в `crates/hds-ui/src/routes/agent.rs` и подключаются под `cfg(all(feature = "desktop", not(feature = "server")))`; вместе с ними под тем же условием — модули `agent`/`agent_session` и SSE-поток | `cargo build -p hds-ui --features desktop` и `cargo build -p hds-ui --features server` | ✅ оба `exit=0`, без предупреждений; метрика §4 закрыта: в серверной сборке `/api/agent/*` → **404** (было 403 в runtime) |

---

## 2. Что сделано

### 2.1 `crates/hds-ui/Cargo.toml` — профили сборки

```toml
[features]
default = ["desktop"]
desktop = []
server = []
```

Семантика (доккомментарий в файле): `desktop` — вкладка «Агент» компилируется;
`server` — серверная поставка без агентских маршрутов. **`server` сильнее
`desktop`**: план требует, чтобы `cargo build -p hds-ui --features server`
собирался, но Cargo оставляет default-фичу включённой — поэтому недостаточно
`#[cfg(feature = "desktop")]`, нужен предикат
`all(feature = "desktop", not(feature = "server"))`. Чистая серверная сборка —
`--no-default-features --features server` (проверена отдельно, §4).

### 2.2 Новый файл `crates/hds-ui/src/routes/agent.rs` (177 LOC)

Перенесены **все** агентские маршруты из `lib.rs` — код один к одному, вместе с
комментариями A5.x/A6.x:

| Функция | Маршруты |
|---|---|
| `get_route(path, query) -> Option<Reply>` | `projects`, `state`, `files`, `pending`, `compare`, `backups`, `labels`, `settings`, `events` (9) |
| `post_route(path, body) -> Option<Reply>` | `projects`, `preview`, `label`, `keep`, `attach`, `message`, `abort`, `stop`, `answer`, `decision`, `restore`, `rebuild`, `relink`, `reveal`, `labels/merge`, `labels/unmerge`, `settings`, `history/clear`, `project/rm` (19) |

`None` — путь не агентский, роутер продолжает как раньше. Каждый обработчик
по-прежнему начинается с `agent::gate()` (в server-профиле — 403, D20).

### 2.3 `crates/hds-ui/src/lib.rs` — 2653 → **2533** (−120)

* `pub mod agent;` и `pub mod agent_session;` — под
  `cfg(all(feature = "desktop", not(feature = "server")))`: в серверной сборке
  ~4300 строк агентского UI-кода не компилируются вовсе;
* в замыкании `route_full` — один перехват перед `match`:
  `if method == "GET" { if let Some(reply) = routes::agent::get_route(...) { return reply } }`;
* в ветке `("POST", _)` — перехват **после** CSRF-проверки:
  `if let Some(reply) = routes::agent::post_route(p, body) { return reply }`;

---

## 3. Что сохранено дословно (контракт)

* **Код обработчиков** — тела перенесены без правок: те же функции `agent::*`,
  те же `qp(query, …)`, те же тексты ошибок (`agent::gate` → 403 «в серверном
  профиле», 500 без конфига);
* **Порядок проверок POST**: CSRF (`middleware::csrf::csrf_ok`) → маршрут →
  аудит с фактическим статусом. Агентские POST не «обошли» CSRF-гейт — перехват
  стоит ниже него (тесты `agent_post_requires_csrf`,
  `agent_project_rm_requires_csrf`, `decision_requires_csrf_and_desktop_profile`,
  `labels_routes_validate_body_and_require_csrf` зелёные);
* **Гейт доступа UI** (шаг 8) не затронут: `/api/agent/*` по-прежнему под
  админским гейтом (в `route_full` он вызывается раньше перехвата);
* **Поведение desktop-сборки**: `/api/agent/*` отвечает ровно как раньше,
  включая **403 в server-профиле** (`agent_gate_is_forbidden_in_server_profile`)
  — runtime-проверка профиля сохранена для desktop-поставки, которая может
  работать в обоих профилях;
* **SSE**: заголовки, кадры, `retry`, проверка `auth_gate` и `agent::gate()`
  не менялись — изменён только признак сборки.

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo build -p hds-ui --features desktop`** (критерий) | `exit=0`, предупреждений нет |
| **`cargo build -p hds-ui --features server`** (критерий) | `exit=0`, предупреждений нет |
| `cargo build -p hds-ui --no-default-features --features server` (чистая серверная) | `exit=0`, предупреждений нет |
| `cargo test -p hds-ui --no-default-features --features server --test server_routes` | `exit=0`, 1 passed: агентские GET и POST → 404 |
| `cargo test -p hds-ui --test agent_api` | `exit=0`, **11 passed** (в т.ч. 403 в server-профиле, CSRF, rm/state/files) |
| `cargo test -p hds-ui --test agent_labels --test agent_results --test agent_settings` | `exit=0`: 2 + 8 + 3 passed (метки, решения, backups/restore/rebuild/relink, настройки, очистка истории) |
| `cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth` | `exit=0`: 46 + 6 + 37 + 5 passed |
| `cargo check -p hds-ui --all-targets` | `exit=0`, 0 предупреждений |
| `cargo check --workspace` | `ws_exit=0` |
| `cargo clippy -p hds-ui --all-targets` | `exit=0`, 0 предупреждений |
| `cargo clippy -p hds-ui --no-default-features --features server --all-targets` | `exit=0`, 0 предупреждений |
| `cargo fmt --check -p hds-ui` | `fmt_exit=0` |

`agent_chat` (A5.2–A5.3, живой Node-воркер) не прогонялся: код маршрутов не
менялся (только место), а набор содержит известный флак **D-1**
([`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md)) и идёт
80–130 с. Его POST-маршруты покрыты `agent_results`/`agent_labels`/`agent_settings`.

---

## 5. Состояние git (после шага 9)

```
 M crates/hds-ui/Cargo.toml              (+[features] desktop/server)
 M crates/hds-ui/src/lib.rs              (2653 → 2533; cfg на модули, перехваты, SSE)
 M crates/hds-ui/tests/agent_{api,chat,labels,results,settings}.rs   (#![cfg(...)])
?? crates/hds-ui/src/routes/            (mod 18, agent 177; search/status — шаг 4)
?? crates/hds-ui/tests/server_routes.rs (45)
?? ARCHITECTURE_REFACTOR_STEPS_9.md     (этот отчёт)
```

Остальное — из шагов 1–8 (`crates/hds-app/`, `hds-mcp/src/scope.rs`,
`hds-core/src/config/*`, `crates/hds-ui/src/{middleware,routes}/`,
`config.example.yaml`, установщики, `Cargo.toml`/`Cargo.lock`, документы
`ARCHITECTURE_REFACTOR_*.md`, `tools/count_loc.py`). Ничего не закоммичено.

---

## 6. Замечания (что шаг 9 осознанно не делает)

Все три пункта заведены в бэклог: **B-3**, **B-4**, **B-5** в
[`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md)
(что сделать, риски, критерии приёмки).

1. **`page::PAGE`** по-прежнему содержит разметку и JS вкладки «Агент»: в
   серверной сборке вкладка отрисуется, но её запросы получат 404. Убрать
   вкладку из HTML — отдельная правка `page.rs` (огромная строка-шаблон), в
   шаг 9 не входит — **B-3**.
2. **`hds-cli` берёт `hds-ui` с default-фичами** (desktop). Для серверной
   поставки бинаря нужен проброс:
   `hds-ui = { path = "../hds-ui", default-features = false, features = ["server"] }`
   (или фичи в `hds-cli`). Плана шага 9 это не требует — критерий проверяет
   сам крейт; правка затронет установщики и заслуживает отдельного захода — **B-4**.
3. **`agent`/`agent_session` под cfg**, но зависимости `hds-agent`,
   `hds-anonymize` в `Cargo.toml` остаются неопциональными — в серверной сборке
   они всё ещё компилируются как транзитивные крейты. Сделать `optional = true`
   + `desktop = ["dep:hds-agent", …]` — следующий логичный шаг (вне плана) — **B-5**.

---

## 7. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 10 | `hds-index::diag` (4790 LOC) → `diag/{mod,index,gpu,anonymize,agent,transcribe}.rs` | `cargo test -p hds-index diag` |
| 11 | `hds-llama::host` (4300 LOC) → `host/{mod,lifecycle,roles,facade}.rs` | `cargo test -p hds-llama host` |

* SSE-поток `/api/agent/events` в `run_http_listener` (`let sse_path` + `if m == "GET" …`)
  закрыт тем же `cfg` — в серверной сборке запрос уходит в `route_full` и получает 404.

Оба перехвата стоят **внутри** замыкания `let reply = (|| -> Reply { … })()`,
поэтому аудит `admin_op`/`user_op` (M3 T2/F2) продолжает писаться с фактическим
статусом — как и до шага.

### 2.4 `routes/mod.rs` и тесты

* `#[cfg(all(feature = "desktop", not(feature = "server")))] pub mod agent;`
* пять агентских наборов тестов (`agent_api`, `agent_chat`, `agent_labels`,
  `agent_results`, `agent_settings`) получили
  `#![cfg(all(feature = "desktop", not(feature = "server")))]` — в серверной
  сборке они не компилируются (иначе `--features server` падал бы на
  `hds_ui::agent_session`);
* новый `crates/hds-ui/tests/server_routes.rs` (45 LOC) —
  `#![cfg(all(feature = "server", not(feature = "desktop")))]`, проверяет
  runtime-следствие шага: в чистой серверной сборке `/api/agent/{projects,state,events,settings}`
  и `POST /api/agent/decision` отвечают **404**, тело `not found`.
