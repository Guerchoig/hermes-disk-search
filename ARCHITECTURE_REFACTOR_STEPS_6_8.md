# Отчёт: шаги 6–8 рефакторинга hermes-disk-search

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3, шаги 6–8
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–8 выполнены и проверены; шаги 9–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_4_5.md`](ARCHITECTURE_REFACTOR_STEPS_4_5.md)

---

## 1. Сводка

| Шаг | Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|---|
| 6 | Типизация конфига | `hds-core/src/config.rs` → `config/mod.rs`; добавлены `schema.rs`, `desktop.rs`, `server.rs`, `TypedConfig`; `Config = Value` и `dig()` сохранены | `cargo test -p hds-core` | ✅ выполнено в предыдущем заходе (см. §2) |
| 7 | Единый шаблон конфига | `config.example.yaml` с блоками `# === DESKTOP ONLY ===` / `# === SERVER ONLY ===`; `server_config.example.yaml` удалён; `hds config init --profile desktop\|server` | `cargo test -p hds-cli config_init` | ✅ выполнено в предыдущем заходе (см. §2) |
| **8** | **Middleware UI-гейтов** | Новый модуль `crates/hds-ui/src/middleware/{mod,auth,csrf}.rs`; `ui_auth_gate`/`ui_user_gate` заменены единой точкой `middleware::auth::auth_gate(scope, …)` | `cargo test -p hds-ui ui_auth` | ✅ 2 passed, 0 failed; регрессий нет (см. §3) |

Шаги 6–7 в этом заходе только зафиксированы по передаче
([`ARCHITECTURE_REFACTOR_HANDOFF.md`](ARCHITECTURE_REFACTOR_HANDOFF.md) §2) — код
и проверки делались раньше; заново не прогонялись, чтобы не смешивать заходы.
Шаг 8 выполнен и проверен сейчас.

---

## 2. Шаги 6–7 — состояние по передаче (не переделывалось)

| Что | Итог |
|---|---|
| `crates/hds-core/src/config/mod.rs` | бывший `config.rs`; `Config = serde_yaml::Value`, `dig()`, `load()`, `load_cached_at()` сохранены |
| `crates/hds-core/src/config/schema.rs` (294 LOC) | схема/дефолты/валидация |
| `crates/hds-core/src/config/desktop.rs` (51), `server.rs` (51) | `DesktopConfig` / `ServerConfig` |
| `config.example.yaml` (815 LOC) | один шаблон с маркерами профилей; `server_config.example.yaml` удалён |
| `hds config init --profile desktop\|server` | рендер шаблона в `crates/hds-cli/src/cmd/config.rs`; установщики вызывают его |

Ключевое ограничение (сохранено): `Config` остаётся `Value`, атрибут
`#[deprecated]` у `dig()` **не ставился** — иначе ~200 вызовов дают
предупреждения и падает блокирующий `clippy -D warnings`. Новый код идёт через
`TypedConfig`.

---

## 3. Шаг 8 — middleware UI-гейтов

### 3.1 Что было

В `crates/hds-ui/src/lib.rs` жили две почти одинаковые функции и семь хелперов
вокруг них:

| Функция | Строк | Назначение |
|---|---|---|
| `csrf_ok` | 29 | CSRF-проверка POST (`Origin` / `Content-Type` / `X-HDS-UI`) |
| `ui_gate_config` | 33 | конфиг для гейтов; fail-closed при нечитаемом конфиге в server-профиле |
| `gate_config_path` | 10 | закрепление пути `config.yaml` за процессом |
| `ui_access_enabled` | 6 | `access.enabled` |
| `ui_plain_token` | 15 | токен из `Authorization: Bearer`, иначе `?token=` |
| `ui_token_ctx` | 15 | `AuthCtx` по plain-токену (срок/отзыв/disabled) |
| `ui_audit_denied` | 28 | аудит отказов (`unauthorized` / `forbidden`) |
| `ui_unauthorized` / `ui_forbidden` | 9 + 19 | ответы 401 / 403 |
| `ui_auth_gate` / `ui_user_gate` | 27 + 25 | админский и пользовательский гейты |

### 3.2 Что стало

| Файл | LOC | Содержимое |
|---|---|---|
| `crates/hds-ui/src/middleware/mod.rs` | 13 | объявление модулей + ссылка на §2.3 «Паттерн 3» / §3 «Шаг 8» |
| `crates/hds-ui/src/middleware/auth.rs` | 246 | `GateScope { Admin, User }`, `auth_gate(scope, h, access_path, method, path, query)`, `access_enabled(cfg)`, приватные `gate_config`, `gate_config_path`, `plain_token`, `token_ctx`, `audit_denied`, `unauthorized`, `forbidden` + 2 unit-теста |
| `crates/hds-ui/src/middleware/csrf.rs` | 97 | `csrf_ok(h, server_mode)` (код перенесён дословно) + 2 unit-теста |
| `crates/hds-ui/src/lib.rs` | **2863 → 2653** (−210) | остался транспорт и роутер; гейты вызываются как `middleware::auth::auth_gate(...)` |

Как считается роль: вместо двух функций — одна с аргументом `GateScope`
(`Admin` / `User`); различие внутри — ровно то, что было: `Admin` требует
`ctx.admin`, иначе `403`; `User` пускает любой валидный токен. Одинаковая для
обоих часть (`access.enabled`, разбор токена, аудит) теперь существует в одном
экземпляре.

Точки вызова после шага:

| Место | Вызов |
|---|---|
| `route_full` (маршрут `/ui/user/` и «безопасные» API) | `auth_gate(GateScope::User, …)` |
| `route_full` (остальной UI и `/api/*`) | `auth_gate(GateScope::Admin, …)` |
| `run_http_listener`, поток SSE `/api/agent/events` (мимо `route_full`) | `auth_gate(GateScope::Admin, …)` — как было |
| `route_full`, POST | `middleware::csrf::csrf_ok(h, server_mode)` |
| `ui_login` | `middleware::auth::access_enabled(&cfg)` |

### 3.3 Что сохранено дословно (контракт)


---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-ui ui_auth`** (критерий шага) | **2 passed** (`ui_auth_gate_and_access_api`, `ui_auth_socket_parses_authorization`), 0 failed. Базовая линия до правок — те же 2 passed |
| `cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth` | `test_exit=0`: 46 + 6 + 37 + 5 passed, 0 failed |
| `cargo test -p hds-ui --test agent_api requires_csrf` | `agent_exit=0`: `agent_post_requires_csrf`, `agent_project_rm_requires_csrf` — passed (CSRF через реальные маршруты) |
| `cargo check --workspace` | `check_exit=0` |
| `cargo clippy -p hds-ui --all-targets` | `clippy_exit=0`, 0 предупреждений |
| `cargo fmt --check -p hds-ui` | `fmt_exit=0` (после `cargo fmt -p hds-ui`) |

Агентские e2e-наборы (`agent_chat`, `agent_results`) не прогонялись: шаг их не
касается, они требуют Node-воркера, идут 80–130 с и содержат известный флак
**D-1** ([`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md)).

---

## 5. Состояние git (после шага 8)

```
 M crates/hds-ui/src/lib.rs         (гейты → middleware, −210 LOC)
 M crates/hds-ui/src/page.rs        (доккомментарий PAGE_USER: имя гейта)
 M crates/hds-ui/src/user.rs        (доккомментарий модуля: имя гейта)
?? crates/hds-ui/src/middleware/    (mod 13, auth 246, csrf 97)
?? ARCHITECTURE_REFACTOR_STEPS_6_8.md (этот отчёт)
```

Остальное рабочее дерево — из шагов 1–7 (`crates/hds-app/`,
`crates/hds-mcp/src/scope.rs`, `crates/hds-core/src/config/*`,
`crates/hds-ui/src/routes/`, `config.example.yaml`, установщики,
`Cargo.toml`/`Cargo.lock`) плюс документы `ARCHITECTURE_REFACTOR_*.md`
и `tools/count_loc.py`. Ничего не закоммичено — коммит за владельцем.

---

## 6. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 9 | Разделение маршрутов desktop/server через features (`default = ["desktop"]`, `server`); `/api/agent/*` только при `desktop` | `cargo build -p hds-ui --features desktop` и `--features server` |
| 10 | `hds-index::diag` (4790 LOC) → `diag/{mod,index,gpu,anonymize,agent,transcribe}.rs` | `cargo test -p hds-index diag` |

Замечание к шагу 9: ветки `/api/agent/*` в `route_full` сейчас вызывают
`agent::gate()` (в server-профиле — 403). Их вынос под
`#[cfg(feature = "desktop")]` не меняет контракт десктопа; в server-сборке эти
пути перестанут существовать (404 вместо 403) — это и есть цель шага, и это
надо явно отразить в отчёте шага 9.

* **Тексты отказов и подсказок** — без изменений:
  `{"error":"unauthorized","hint":"UI: Bearer admin token (?token=...)"}`,
  `"UI: нужен валидный токен (вход по логину/паролю или ?token=...)"`,
  `{"error":"forbidden","hint":"нужны права администратора (этот раздел — только для админа)","user":…}`,
  сообщение fail-closed `"UI: config unreadable in server profile — fix config.yaml"`
  и строка в stderr `ui: config.yaml не читается при profile: server — fail-closed (401)`;
* **Коды и семантика**: десктоп — вход свободный (`Ok(None)`), server без
  токена — 401, валидный не-админ на админском маршруте — 403, кабинет
  `/ui/user/` и «безопасные» API — 200;
* **Аудит** (`unauthorized` / `forbidden`) с реальными `method`/`path` (T0 F3) и
  только при включённом `audit`;
* **`?token=` в query** открывает страницу (навигация браузера без заголовка),
  `Authorization` имеет приоритет (F10/T0 M2);
* **CSRF-правила**: десктоп — loopback `Origin` **и** (`application/json` или
  `X-HDS-UI: 1`); server — `Origin` не проверяется (запрос уже под Bearer);
* **Закрепление пути конфига** за процессом (`HDS_CONFIG` уважается) — инцидент
  0.20.1 не воспроизводится.

### 3.4 Тесты (рядом с кодом)

`middleware/auth.rs`: `plain_token_prefers_bearer_header_over_query`,
`plain_token_falls_back_to_query_and_ignores_other_schemes`.
`middleware/csrf.rs`: `desktop_csrf_requires_loopback_origin_and_json_or_marker`,
`server_csrf_skips_origin_check`.

Lib-тестов `hds-ui` стало **42 → 46** (новые 4 — эти).
