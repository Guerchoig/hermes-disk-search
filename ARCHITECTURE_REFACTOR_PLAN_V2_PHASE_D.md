# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза D: конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза D (V2-15…V2-25).
> База: `HEAD 3eff1134` (после фаз A, B, C; `lib.rs` с тех пор не менялся). Все факты ниже **проверены на этой
> машине** (чтение кода, `Select-String`, `cargo tree`, живой запуск `hds ui`). Номера строк — на `3eff1134`;
> функцию искать по имени.
>
> **Ревизия 2.** Первая редакция (`f6151b9c`) содержала ошибки в части «конфиг один раз» (V2-24/25) и в
> нескольких счётчиках; они исправлены по результатам перепроверки кода и семантической проверки фаз A–C (§0).
> Фаза **разделена**: D0 (страховочные тесты) → D1 (V2-15…V2-23, механические переносы) → D2 (V2-24/25,
> смысловые правки). **Все три исполнены:** D0 `9d257807`, D1 `f461aec9`…`300b5b42`, D2 `24667ee4`,
> `a9cc6c34`. Итог: `lib.rs` 2428 → 379 строк, чтений конфига 27 → 19, смоук живого UI совпадает с эталоном.
> **Контроль архитектора (08.12.2026) — §9:** найдено и исправлено 4 замечания (`cf77c82d`, `2db20bbb`,
> `da556aad`, `9a85b356`), вопросы §8 п. 4–6 закрыты.

---

## 0. Семантическая проверка фаз A–C (что реально сделано)

Проверялись не наличие файлов, а **сохранение поведения**: диффы коммитов сверены построчно со старым кодом.

| Шаг | Итог | Что сверено |
|---|---|---|
| V2-1 (CI) | ✅ | `rust.yml`: ubuntu — `cargo check -p hds-cli … server,anonymize`; windows — тот же check + `server_routes`. Шаги стоят в нужных джобах. |
| V2-2 (`project_filter`) | ✅ | Тело дословно прежнее; тест на 4 ветки (None/admin/user/пустой список); `hds_mcp::auth::project_filter` сохранён реэкспортом. |
| V2-3 (`iso_utc`) | ✅ | `civil_from_epoch` — тот же алгоритм Хиннанта, что удалённый `civil_from_days`; тест на 0 и 1 700 000 000. |
| V2-4/5 (`hds-platform`) | ✅ | FFI `OpenProcess/GetExitCodeProcess/taskkill/kill` перенесён дословно; `hds-platform` — лист без зависимостей (`cargo tree` пуст). |
| V2-6 (UI/CLI на платформу) | ✅ с **осознанным** изменением | Windows: `tasklist`-подстрока заменена точным `OpenProcess`; `/F /T`→`/T /F` (эквивалентно). Вне Windows UI больше не считает любой pid живым (зафиксировано в коммите). `pid_image_name`/`pid_is_ours` не тронуты. |
| V2-7 (`system_state_dir`) | ✅ | Тело перенесено дословно, пути `hds_core::config::…` и `hds_llama::host::…` сохранены. **Побочный эффект:** `tests/state_dir_parity.rs` стал тавтологией (обе функции — обёртки одной) → в бэклог не заведено (вопрос владельцу, §8 п. 4). |
| V2-8 (`models_roots`) | ✅ | Обёртки над `hds_diarize::models_roots` по логике идентичны удалённой копии (порядок env → ProgramData → OpenResearchTools). Обёртки остались — **B-7**. |
| V2-9…V2-11 (общий HTTP) | ✅ с **одним решённым** изменением | `read_request`/`drain_body`/`write_reply_with` дословно; MCP по-прежнему понижает регистр значений (`head_from`), UI теперь понижает только `Authorization` (решение владельца 07.12.2026, закреплено тестом `30845444`). Статус-строка прежняя: фразы только для 9 кодов, остальные — `OK` (поведение до рефакторинга то же; в бэклог не заведено, §8 п. 4). |
| V2-12 (`Embedder`/`Lemmatizer`) | ✅ | `diff` старого и нового `embed.rs`: различаются только 4 строки `use`. Реэкспорты сохраняют пути `hds_index::…`. |
| V2-13 (`hds-search`) | ✅ | `cargo tree -p hds-search`: `hds-clip, hds-core` — индекса нет. |
| V2-14 (`hds-diag`) | ✅ | `diff` шести файлов: только префиксы путей и шапка; тесты не потеряны (26 в `hds-diag` + 25 в `hds-index` = прежние 51). `hds-index` больше не зависит от `hds-agent`/`hds-anonymize`. |

**Вывод для фазы D.** Поведенческих регрессий в A–C нет. Но проверка выявила три обстоятельства, которые первая
редакция плана D не учитывала:

1. **Эта машина (и любая с установленным сервером) имеет `%ProgramData%\hermes-disk-search\config.yaml` с
   `profile: server`.** Гейт `middleware::auth::gate_config` при нечитаемом конфиге проверяет именно его и
   отвечает **401 fail-closed** (`auth.rs:37–62`). Проверено живым запуском: `hds ui` с битым `HDS_CONFIG` отдаёт
   401 на все `/api/*`. Значит тесты «битый конфиг» через `route()` будут **зависеть от машины** (200 на CI, 401
   у разработчика) — их нужно писать на **прямых вызовах** `hds_ui::chat_model_json()` и т. п. (D0, §4).
2. **Контракты ответов при битом конфиге сегодня не защищены тестами.** `ui_core.rs:296` (`mcp_http`), `:409`
   (`chat-model`), `:647` (`services`) проверяют лишь наличие ключей и **пропускают** ветку ошибки
   (`if v.get("error").is_some() { return; }`). Рефакторинг V2-24/25 без D0 сломал бы ответ незаметно.
3. **Гейт уже решает «один конфиг» по-своему:** закреплённый путь + кэш по mtime (`load_cached_at`,
   защита от инцидента 0.20.1). Объединять его с остальным нельзя; «один конфиг на запрос» в буквальном смысле
   недостижим, достижимо — «обработчики не читают конфиг сами» (§2 п.7).

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| **D0** (страховка) | **обязателен перед D1/D2** | Ветки «конфиг не читается» у `chat_model_json` (786), `mcp_http_status` (1013–1021), `cline_sync_json` (754), `mcp_http_action` (1056), `llm_host_restart` (631), `diagnostics_json` (226) тестами не покрыты: `ui_core.rs:296/409/647` проверяют только ключи и **пропускают** ошибочную ветку (`if v.get("error").is_some() { return; }`). Все эти функции — `pub fn` без аргументов → тест зовёт их напрямую, минуя гейт (§0 п.1). |
| V2-15 (`llm_host.rs`: процессы) | выполнимо | `llm_host_addr` (345–358), `llm_host_healthy` (360–365), `llm_host_exe` (376–385), `resident_owner_pid` (387–400), `process_alive` (402–409), `terminate_process` (411–416). Зависят от `typed` (корень), `hds_app::domain::split_base`, `find_exe` (реэкспорт 369), `hds_platform::process`. Новых зависимостей нет. |
| V2-16 (`llm_host.rs`: задание) | выполнимо | `LlmJob` (544), `LLM_JOB` (552), `llm_job_start` (556), `llm_progress` (578), `llm_job_finish` (590), `llm_job_json` (600), `llm_host_restart` (628–744). Перезапуск зовёт только функции V2-15 и `spawn_detached` (715) → порядок V2-15 → V2-16 обязателен. |
| V2-17 (`chat_model.rs`) | выполнимо | `chat_model_spec` (759–779), `chat_model_json` (781–885), `chat_model_set_json` (887–949), `iso_now` (953–964), `mod chat_model_tests` (2383–2428). `chat_model_set_json` **не читает конфиг**; зовёт `llm_job_start`/`llm_host_restart`/`llm_job_finish` (928, 934, 945). |
| V2-18 (`daemons.rs`) | выполнимо | `watch_status` (425), `watch_snapshot_json` (437), `watch_outcome_json` (453), `watch_message_text` (466), `watch_json` (513–543), `cline_sync_json` (751–757), `mcp_probe_cfg` (966), `mcp_http_status` (1010), `mcp_http_action` (1046–1124). `mcp_http_status` зовёт `process_alive` (1027). |
| V2-19 (`services.rs`) | выполнимо | `SERVICE_ACTIONS` (1129), `services_json_profile` (1135), `services_json` (1151), `services_action_json` (1160), `services_action_profile` (1198), `services_restart` (1233), `services_restart_ui` ×2 (1255 `#[cfg(windows)]`, 1275 `#[cfg(not(windows))]`), `spawn_deferred_restart` (1288 `#[cfg(windows)]`). Три атрибута `#[cfg…]`. |
| V2-20 (`access.rs`: админка) | выполнимо | `access_now_unix` (2090), `access_load` (2097), `access_save` (2105), `body_str` (2116), `body_err` (2123), `access_users_json` (2128), `access_projects_json` (2156), `access_user_add/del/passwd/grant` (2170/2216/2238/2270), `access_token_revoke` (2302), `access_token_new` (2342–2381). **`access_now_unix` зовёт ещё и `ui_login`** (1816) — связь, которой нет в плане V2. Из других модулей — только `middleware/auth.rs:123`. |
| V2-21 (`access.rs`: логин) | выполнимо | `ui_login` (1743–1848), один вызов — `route_full` (1509). Использует `access_now_unix` (1816), `middleware::auth::access_enabled`, `load()` (1744). |
| V2-22 (`server.rs`) | выполнимо | `headers_from` (1856), `write_reply` (1879), `write_reply_with` (1889), `run_http` (1895), `run_http_listener` (1903–2074), `ConnGuard` (2076–2087). Внутри — `#[cfg(all(feature="desktop", not(feature="server")))]` ×2 (1995, 1997); зовёт `route_full` (2062) и `ui_strip_prefix` (1996) — **оба** остаются в `lib.rs` до V2-23. |
| V2-23 (`router.rs`) | выполнимо | `route` (1310), `route_with_access` (1315), `ui_strip_prefix` (1328), `is_user_route` (1343), `route_full` (1360–1736). **Семь** `#[cfg]` в `route_full`: 2 desktop (1413, 1522) + 5 anonymize (1452, 1458, 1463, 1678, 1680). Сигнатуру `route_full` менять нельзя (`tests/ui_user.rs`: 16 вызовов с 7 аргументами). |
| V2-24/V2-25 (конфиг) | выполнимо, **объём сужен** | Реальных чтений конфига в `hds-ui/src` — **27** (20 в `lib.rs` + `anonymize.rs` 4 + `tree.rs`/`user.rs`/`bin/hds_ui.rs` по 1); ещё один `load()` (2100) — это `hds_core::access::load()` (хранилище доступа), к конфигу не относится. Часть обработчиков конфиг сама не читает, а берёт через контекст `hds-app` (`index_service()`, `status_json()`, `watch_*`) → до фазы F недосягаемы. Подробно — §2 п.7 и §4. |

**Блокирующих препятствий нет.** Все переносы V2-15…V2-23 механические (вырезать/вставить без изменения тел);
V2-24/25 — смысловые правки, поэтому вынесены в отдельный этап D2 и стартуют только после D0 и зелёного D1.
Объём: `lib.rs` 2428 строк → **379** (факт после V2-23; прогноз 380–400 подтвердился).

---

## 2. Решения и уточнения к плану V2

1. **Три этапа вместо одного.** D0 — страховочный тест (§4), D1 — механические переносы V2-15…V2-23, D2 —
   V2-24/25 (смысловые правки). Причина: переносы не меняют ни байта поведения и проверяются существующими
   тестами; «один конфиг» меняет сигнатуры и порядок чтения, а ответы при битом конфиге сегодня тестами не
   закреплены (§0 п.2).
2. **Приватность: корень крейта виден всем дочерним модулям.** Приватные `fn json_ok`, `body_list`, `typed`,
   `connect`, `connect_ro`, `index_service`, `pct_decode`, `config_path_str` остаются в `lib.rs` и доступны
   модулям как `crate::…` без повышения видимости (так `tree.rs:99`, `user.rs:40` уже работают). `pub(crate)`
   нужен только функциям, которые **переезжают в модуль и вызываются из соседнего** (таблица в п.4).
3. **Публичный API крейта не сужается.** Каждая `pub fn`, переезжающая в модуль, получает `pub use` в `lib.rs`
   — тогда пути `hds_ui::…` (тесты, `hds-cli`, внешние потребители) не меняются. Модули объявляются обычным
   `mod x;` (приватным).
4. **Связи между переносимыми частями, которых нет в плане V2** (все найдены анализом графа вызовов):

   | Связь | Строки | Что сделать |
   |---|---|---|
   | `process_alive`: `daemons` ← `llm_host` | 1027 | V2-15: `pub(crate) fn process_alive` |
   | `llm_job_start`, `llm_job_finish`: `chat_model` ← `llm_host` | 928, 945 | V2-16: `pub(crate)` |
   | `llm_job_start`, `llm_job_finish`, `llm_host_restart`, `llm_job_json`: `route_full` ← `llm_host` | 1437, 1564, 1576, 1581 | `use crate::llm_host::…` в `lib.rs`, затем в `router.rs` |
   | `access_now_unix`: `ui_login` ← `access` | 1816 | V2-20: в `lib.rs` временный `use crate::access::access_now_unix;`; V2-21 уносит `ui_login` и этот `use` |
   | `access_now_unix`: `middleware/auth.rs` ← `access` | 123 | `crate::access::access_now_unix()` (`pub(crate)`) |
   | `ui_strip_prefix`: `server` ← `lib.rs`/`router` | 1996 | V2-22: берётся как `crate::ui_strip_prefix`; V2-23: `pub(crate)` + `use crate::router::ui_strip_prefix;` |
   | `route_full`: `server` ← `lib.rs`/`router` | 2062 | менять не нужно: путь `crate::route_full` остаётся валидным за счёт `pub use router::route_full` |

5. **Промежуточные `use` и чистка.** Пока `route_full` в `lib.rs`, он зовёт перенесённые функции через
   `use crate::<модуль>::{…}` в `lib.rs`; на V2-23 эти `use` переезжают в `router.rs`. **Каждый шаг обязан
   удалить из `lib.rs` импорты, ставшие неиспользуемыми** (`Mutex`, `OnceLock`, `TcpListener`, `TcpStream`,
   `http`, `WatchSnapshot`, … — `clippy -D warnings` падает на `unused_imports`).
6. **`#[cfg]`-гейты не плодятся.** Элементы под `cfg` в переносимом коде вызываются полным путём
   (`crate::agent::gate()`, `crate::routes::agent::get_route`), а не через `use` — иначе в `router.rs` и
   `server.rs` появятся лишние атрибуты и критерии §5 (7 и 2) разойдутся.
7. **Что считать «конфигом».** Реальных чтений конфига в `hds-ui/src` — 27: `lib.rs` 20, `anonymize.rs` 4,
   `tree.rs` 1, `user.rs` 1, `bin/hds_ui.rs` 1. Ещё `lib.rs:2100` (`hds_core::access::load()`) — это
   хранилище доступа, в счёт не входит. Гейт (`middleware/auth.rs`) читает конфиг **по закреплённому пути с кэшем
   по mtime** (`load_cached_at`) — защита от инцидента 0.20.1; его с остальным не объединяем. Поэтому
   формулировка цели: **не «один `load()` на запрос», а «обработчик не читает конфиг сам — получает его
   параметром; в `route_full` конфиг читается лениво, не более одного раза».**
8. **Сигнатуры, которые менять нельзя:** `route`, `route_with_access`, `route_full`, `run_http`,
   `run_http_listener`, `bind_from_config`, `qp`, `services_json_profile`, `services_action_profile`,
   `services_action_json`, `access_token_new`, `chat_model_json`, `mcp_http_status`, `watch_status`, … (все
   `pub fn` без явного разрешения в D2). Нужный параметр `&Result<Config>` вводится парными функциями
   `<имя>_with(…, cfg)`; прежняя `pub fn` остаётся тонкой обёрткой `<имя>_with(…, &load())` (§4, V2-24).
9. **Не входят:** `page.rs`, `anonymize.rs`, `tree.rs`, `user.rs`, `routes/*`, `middleware/*` (кроме одной
   строки `auth.rs:123`), `watch_*` (читают контекст `hds-app` через `index_service()` — до фазы F), B-3, B-5,
   `hds-ui/Cargo.toml`, `Cargo.lock`.

---

## 3. Порядок и коммиты

```text
test(ui):     D0 — закрепить ответы обработчиков при нечитаемом config.yaml
refactor(ui): V2-15 — llm_host.rs: процессы резидента
refactor(ui): V2-16 — llm_host.rs: фоновое задание перезапуска
refactor(ui): V2-17 — chat_model.rs
refactor(ui): V2-18 — daemons.rs (watch, MCP, cline-sync)
refactor(ui): V2-19 — services.rs (карточка «Сервисы»)
refactor(ui): V2-20 — access.rs: администрирование доступа
refactor(ui): V2-21 — access.rs: логин
refactor(ui): V2-22 — server.rs (accept-цикл)
refactor(ui): V2-23 — router.rs (маршрутизация)
refactor(ui): V2-24 — конфиг параметром: _with-функции и accept-цикл
refactor(ui): V2-25 — route_full: ленивый конфиг на запрос
```

Жёсткий порядок: **D0 → D1 → D2**; внутри D1 — **V2-15 → V2-16 → V2-17** (перезапуск зовёт функции V2-15,
`chat_model_set_json` — V2-16) и **V2-18…V2-22 → V2-23** (роутер зовёт функции этих модулей). Между D1 и D2 —
повторить живой смоук (§5) и сравнить с эталоном D0.

---

## 4. Шаги

### D0. Страховочный тест: ответы при нечитаемом `config.yaml` (**сделан**)

**Файл:** `crates/hds-ui/tests/broken_config.rs` (новый, один `#[test]`, код `src` не меняется).

**Зачем.** `ui_core.rs:296/409/647` пропускают ветку ошибки (`if v.get("error").is_some() { return; }`), а
через `route()` проверить её нельзя (§0 п.1: гейт отвечает 401 по `%ProgramData%`-конфигу машины). Тест
пишет битый YAML во временный каталог, выставляет `HDS_CONFIG`/`HDS_ROOT`, **проверяет предусловие**
(`hds_core::config::load().is_err()`) и зовёт обработчики напрямую:

| Вызов | Что закреплено |
|---|---|
| `chat_model_json()` | ключи ровно `["error"]` — **без** `ok` |
| `mcp_http_status()` | ключи `error,pid,state,url,version`; `state:"down"`, `url:"http://127.0.0.1:8787/mcp"`, `pid/version: null` |
| `mcp_http_action("bogus")` / `("start")` | `ok:false`; первое — «неизвестное действие» (имя проверяется до конфига), второе — ключи `msg,ok` |
| `cline_sync_json()` | ключи `error,ok`, `ok:false` |
| `services_json()` | `profile:"desktop"`, пустой `services`, **нет** `error` |
| `diagnostics_json()` | `ok:false`, одна проверка `config` со статусом `fail`, есть `config` |
| `llm_host_restart()` | ключи `msg,ok`, `ok:false` |

**Проверено мутацией:** вставка `"ok": false` в ветку `chat_model_json` роняет тест на первой же проверке
(после отката `lib.rs` без diff, тест зелёный). `cargo fmt`/`clippy -D warnings` чисты.

**Приёмка:** `cargo test -p hds-ui --test broken_config` → 1 passed. Дальше тест обязан оставаться
зелёным на **каждом** шаге D1/D2 — это и есть страховка.

**Статус:** сделан, коммит `9d257807`.

---

### D1 исполнен: статус шагов V2-15…V2-23

| Шаг | Коммит | Отклонения от плана (все — к минимуму правок) |
|---|---|---|
| V2-15 `llm_host.rs` (процессы) | `f461aec9` | шесть функций на шаг объявлены `pub(crate)`: их пока зовёт `llm_host_restart`, остававшийся в `lib.rs` |
| V2-16 `llm_host.rs` (задание) | `744a00ca` | `llm_host_addr/healthy/exe`, `resident_owner_pid`, `terminate_process` вернулись к приватности; `process_alive` — `pub(crate)` |
| V2-17 `chat_model.rs` | `9a646ce7` | тест-модуль `chat_model_tests` переехал вместе с кодом (`super::chat_model_spec`) |
| V2-18 `daemons.rs` | `bd4a5ef0` | `index_running` пришлось взять из корня крейта (в плане не указано) |
| V2-19 `services.rs` | `c2652e76` | — (3 атрибута `cfg` перенесены как есть) |
| V2-20 `access.rs` (админка) | `cc4ecbe3` | временный `use crate::access::access_now_unix` в `lib.rs` — ровно как предписано |
| V2-21 `access.rs` (логин) | `fad44e21` | `ui_login` — `pub(crate)`, зовёт `access_now_unix` как сосед по модулю |
| V2-22 `server.rs` | `d1c5226e` | `agent`, `middleware`, `qp`, `router::ui_strip_prefix` — **один** `cfg(desktop)`-импорт (иначе серверная сборка ругалась `unused_imports`) |
| V2-23 `router.rs` | `300b5b42` | `routes` — под `cfg(desktop)` (в серверной сборке не используется), `ui_strip_prefix` → `pub(crate)` |

Модули объявлены приватно (`mod x;`), а не `pub(crate) mod x;`: внешний API крейта держится на `pub use`,
так что `hds_ui::…` не менялся. `lib.rs`: 1037 → **379** строк.

**Смоук живого UI после V2-23 совпал с эталоном D0 полностью** — ни одного различия, включая hash тел `/`
и всех `/api/*` (снимался на `HDS_CONFIG` с `{}`).

**Блок приёмки после D1 (всё зелено):** `fmt`, `clippy --workspace --all-targets -D warnings`,
`check --workspace --all-targets`, `test -p hds-ui` (11 файлов, включая `broken_config`),
`test -p hds-ui --no-default-features --features server --test server_routes`,
`clippy`/`check` в профилях `server` и `anonymize`, `check -p hds-cli` (+ `server,anonymize`),
`test -p hds-cli -p hds-mcp -p hds-app`.

---

### V2-15. `llm_host.rs`: процессы резидента

**Файлы:** создать `crates/hds-ui/src/llm_host.rs`; изменить `lib.rs`.

**Перенести (вырезать/вставить без правки тел, вместе с doc-комментариями):**

| Функция | Строки на `3eff1134` | Видимость после переноса |
|---|---|---|
| `llm_host_addr` | 345–358 | `fn` (зовёт только `llm_host_restart`) |
| `llm_host_healthy` | 360–365 | `fn` (то же) |
| `llm_host_exe` | 376–385 | `fn` (то же) |
| `resident_owner_pid` | 387–400 | `fn` (то же) |
| `process_alive` | 402–409 | **`pub(crate)`** — зовёт `mcp_http_status` (1027) |
| `terminate_process` | 411–416 | `fn` (зовёт `llm_host_restart`) |

**Скелет файла:**

```rust
//! Резидент `llm-host`: адрес фасада, живость, pid-файл (V2-15) и фоновое задание
//! перезапуска (V2-16). Перенесено из `lib.rs` без изменения поведения.

use hds_core::config::{dig, Config};
use hds_core::http;

use crate::{find_exe, typed};
```

`hds_app::domain::split_base` и `hds_platform::process::{pid_alive, terminate}` зовутся по полному пути —
`use` для них не нужен (так же, как сейчас). Реэкспорты `crate::{find_exe, hds_exe, spawn_detached}` и
`crate::{control_reply, …}` (строки 367–374) **остаются в `lib.rs`** — их берут и другие модули.

**В `lib.rs`:** `pub(crate) mod llm_host;`. Реэкспортов на этом шаге не нужно (внешних вызовов у этих шести
функций нет).

**Приёмка:** БП [S]; `cargo test -p hds-ui`;
`git grep -n 'fn process_alive' -- crates/hds-ui/src` → ровно одно вхождение, в `llm_host.rs`.

---

### V2-16. `llm_host.rs`: фоновое задание перезапуска

**Файлы:** `crates/hds-ui/src/llm_host.rs`, `lib.rs`.

**Перенести:** `struct LlmJob` (544–551), `static LLM_JOB` (552–555), `llm_job_start` (556–577),
`llm_progress` (578–589), `llm_job_finish` (590–599), `llm_job_json` (600–627), `llm_host_restart` (628–744).

**Видимость:**

| Функция | После переноса | Кто зовёт |
|---|---|---|
| `llm_job_start` | **`pub(crate)`** | `chat_model_set_json` (928), `route_full` (1564) |
| `llm_job_finish` | **`pub(crate)`** | `chat_model_set_json` (945), `route_full` (1581) |
| `llm_job_json` | `pub` + `pub use llm_host::llm_job_json;` в `lib.rs` | `route_full` (1437), тест `ui_core.rs:338` через `route` |
| `llm_host_restart` | `pub` + `pub use llm_host::llm_host_restart;` | `chat_model_set_json` (934), `route_full` (1576) |
| `llm_progress`, `LlmJob`, `LLM_JOB` | `fn` / приватные | только внутри модуля |

`llm_progress` объявлен как `fn llm_progress(stage: &str, detail: impl Into<String>)` — при переносе
сохранить дженерик дословно (иначе разъедется `format!`-вызов на 669).

**Приёмка:** БП [S]; `cargo test -p hds-ui`; `git grep -n 'static LLM_JOB' -- crates/hds-ui/src` → только
`llm_host.rs`.

---

### V2-17. `chat_model.rs`

**Файлы:** создать `crates/hds-ui/src/chat_model.rs`; изменить `lib.rs`.

**Перенести:** `chat_model_spec` (759–779), `chat_model_json` (781–885), `chat_model_set_json` (887–951),
`iso_now` (953–964) и `#[cfg(test)] mod chat_model_tests` (2383–2427).

**Новые связи (в плане V2 не указаны):** `chat_model_set_json` зовёт `llm_job_start` (928),
`llm_host_restart` (934), `llm_job_finish` (945) → `use crate::llm_host::{llm_job_finish, llm_job_start,
llm_host_restart};` (все — `pub(crate)`/`pub` после V2-16).

**Видимость:** `chat_model_json` и `chat_model_set_json` — `pub` + `pub use chat_model::{chat_model_json,
chat_model_set_json};` в `lib.rs` (их зовёт `route_full`, 1434 и 1595). `chat_model_spec` и `iso_now` — `fn`
(внутри модуля; тест-модуль видит их через `super::`).

**Тест-модуль:** переносится целиком, `use super::chat_model_spec;` остаётся дословно (модуль верхнего
уровня → `super` = сам `chat_model`).

**Приёмка:** БП [S]; `cargo test -p hds-ui chat_model`;
`git grep -n 'hds_llama' -- crates/hds-ui/src` → только `llm_host.rs` (doc, 389) и `chat_model.rs`.

---

### V2-18. `daemons.rs` (демон индексации, MCP, cline-sync)

**Файлы:** создать `crates/hds-ui/src/daemons.rs`; изменить `lib.rs`.

**Перенести три блока** (разделители-комментарии `// --- …` тоже переносятся):

| Блок | Функции | Строки |
|---|---|---|
| демон индексации | `watch_status` (425), `watch_snapshot_json` (437), `watch_outcome_json` (453), `watch_message_text` (466), `watch_json` (513–543) | 418–543 |
| cline-sync | `cline_sync_json` | 746–757 |
| MCP | `mcp_probe_cfg` (966), `mcp_http_status` (1010), `mcp_http_action` (1046–1124) | 966–1124 |

**Новые связи:** `mcp_http_status` использует `process_alive` (1027) → `use crate::llm_host::process_alive;`
(`pub(crate)` с V2-15). `watch_status` использует `index_service()` (корень `lib.rs` — приватный, но виден
дочернему модулю), `mcp_http_status`/`mcp_http_action` — `hds_exe` (реэкспорт 369) и `typed`/`dig`.

**Видимость:** все `watch_*`, `mcp_http_*`, `cline_sync_json` объявлены `pub` и реэкспортируются из `lib.rs`
(`pub use daemons::{cline_sync_json, mcp_http_action, mcp_http_status, watch_json, watch_status};`) — их зовёт
`route_full` (1433, 1435, 1604, 1606, 1651). `watch_snapshot_json`, `watch_outcome_json`,
`watch_message_text`, `mcp_probe_cfg` — приватные внутри модуля.

**Приёмка:** БП [S]; `cargo test -p hds-ui`;
`git grep -n 'fn watch_status\|fn mcp_http_status' -- crates/hds-ui/src` → только `daemons.rs`.

---

### V2-19. `services.rs` (карточка «Сервисы»)

**Файлы:** создать `crates/hds-ui/src/services.rs`; изменить `lib.rs`.

**Перенести (1126–1305) вместе с атрибутами:**

| Элемент | Строки | Атрибут |
|---|---|---|
| `const SERVICE_ACTIONS` | 1129 | — |
| `services_json_profile` | 1135–1148 | — |
| `services_json` | 1151–1154 | — |
| `services_action_json` | 1160–1192 | — |
| `services_action_profile` | 1198–1226 | — |
| `services_restart` | 1233–1250 | — |
| `services_restart_ui` | 1255–1270 | **`#[cfg(windows)]`** |
| `services_restart_ui` | 1275–1282 | **`#[cfg(not(windows))]`** |
| `spawn_deferred_restart` | 1288–1305 | **`#[cfg(windows)]`** (внутри — `use std::os::windows::process::CommandExt;`) |

Атрибуты `#[cfg]` переезжают **вместе с функциями** — иначе платформенные версии разъедутся и на не-Windows
сборке появится неиспользуемая функция (или ошибка компиляции на `CommandExt`). Карточка «Сервисы» есть в
обоих профилях (desktop/server) — **не гейтить** фичами.

**Новые связи:** `hds_exe`, `control_reply`, `service_state_json`, `wait_stopped`, `RESTART_STOP_TIMEOUT`
(реэкспорты 369/372–374) → `use crate::{hds_exe, control_reply, service_state_json, wait_stopped,
RESTART_STOP_TIMEOUT};`. `json_ok` — из корня крейта.

**Видимость:** `services_json_profile`, `services_action_profile`, `services_action_json` — `pub` + `pub use
services::{services_action_json, services_action_profile, services_json_profile};` (тесты `ui_core.rs:591,
599, 612, 632, 638`). `services_json` — `pub use` (зовёт `route_full`, 1436). `services_restart`,
`services_restart_ui`, `spawn_deferred_restart`, `SERVICE_ACTIONS` — приватные.

**Приёмка:** БП [S]; `cargo test -p hds-ui`;
`cargo check -p hds-ui --no-default-features --features server`;
`git grep -n -E '#\[cfg\((windows|not\(windows\))\)\]' -- crates/hds-ui/src/services.rs` → **3** атрибута
(`#[cfg(windows)]` ×2: `services_restart_ui`, `spawn_deferred_restart`; `#[cfg(not(windows))]` ×1).

---

### V2-20. `access.rs`: администрирование доступа

**Файлы:** создать `crates/hds-ui/src/access.rs`; изменить `lib.rs`, `src/middleware/auth.rs`.

**Перенести (2089–2381):** `access_now_unix` (2090), `access_load` (2097), `access_save` (2105),
`body_str` (2116), `body_err` (2123), `access_users_json` (2128), `access_projects_json` (2156),
`access_user_add` (2170), `access_user_del` (2216), `access_user_passwd` (2238), `access_user_grant` (2270),
`access_token_revoke` (2302), `access_token_new` (2342–2381).

**Правка потребителя:** `middleware/auth.rs:123` — `crate::access_now_unix()` → `crate::access::access_now_unix()`
(это **единственное** обращение к переносимому коду из другого модуля; проверено `Select-String 'crate::'`).

**Связь с `ui_login`:** `access_now_unix` зовёт ещё и `ui_login` (1816), который уедет только на V2-21. Чтобы
V2-20 собирался, в `lib.rs` добавляется временный `use crate::access::access_now_unix;` (он уйдёт вместе с
`ui_login` на V2-21). Без него — `error[E0425]`.

**Видимость:** `access_token_new` — `pub` + `pub use access::access_token_new;` (тест `ui_core.rs:676, 694`).
Остальные — `pub(crate)`: их зовёт `route_full` (1466, 1467, 1527–1532), `access_now_unix` — ещё и
`middleware/auth.rs`.
`access_load`/`access_save`/`body_str`/`body_err` — приватные (внутри модуля; `ui_login` их не использует —
проверено: все вызовы лежат в диапазоне 2129–2377).

**Это сетевой доступ сервера:** регистрация `/api/access/*` в `route_full` и гейт `middleware::auth`
**не меняются** — маршруты обязаны остаться в обоих профилях (desktop и server).

**Приёмка:** БП [S]; `cargo test -p hds-ui --test ui_core --test ui_auth`;
`git grep -n 'access_now_unix' -- crates/hds-ui/src` → определение и вызовы в `access.rs`, один вызов в
`middleware/auth.rs`, временный `use` в `lib.rs` (до V2-21).

---

### V2-21. `access.rs`: логин

**Файлы:** `crates/hds-ui/src/access.rs`, `lib.rs`.

**Перенести:** `ui_login` (1743–1848) — дословно, вместе с doc-комментарием R4.1/R4.7 (1737–1742).

**Связи:** `ui_login` зовёт `access_now_unix` (1816) → `use crate::access::access_now_unix` не нужен: функция
уже в том же модуле `access.rs`. Временный `use` в `lib.rs` (V2-20) удаляется. Также `ui_login` использует
`middleware::auth::access_enabled`, `load` и `Config` — их `use` берутся в шапку `access.rs`.

**Видимость:** `pub(crate) fn ui_login` — зовёт `route_full` (1509). Пока `route_full` в `lib.rs`, добавить
`use crate::access::ui_login;`; на V2-23 он переедет в `router.rs`.

**Приёмка:** БП [S]; `cargo test -p hds-ui --test ui_auth`;
`git grep -n 'fn ui_login' -- crates/hds-ui/src` → только `access.rs`.

---

### V2-22. `server.rs` (accept-цикл)

**Файлы:** создать `crates/hds-ui/src/server.rs`; изменить `lib.rs`.

**Перенести:** `headers_from` (1856–1877), `write_reply` (1879–1882), `write_reply_with` (1884–1892),
`run_http` (1895–1899), `run_http_listener` (1903–2074), `struct ConnGuard` (2076) + `impl Drop` (2078–2087).

**Что важно не потерять внутри `run_http_listener`:**

| Что | Строки | Требование |
|---|---|---|
| пять `load()` в начале | 1906, 1910, 1913, 1915, 1919 | переносятся как есть; их сокращение — V2-24 |
| `max_conns` → 503 + `Retry-After: 2` | 1932–1946 | поведение и текст `{"error":"overloaded",…}` без изменений |
| SSE-ветка агента | 1995–2031 | **`#[cfg(all(feature = "desktop", not(feature = "server")))]`** на `let sse_path`/`if` — переносится дословно, иначе в серверной сборке не соберётся (`agent` — cfg-модуль) |
| гейт `auth_gate(Admin)` в SSE-ветке | 2002–2012 | без изменений (D20: иначе поток отдал бы данные без 403) |

**Видимость:** `run_http` и `run_http_listener` — `pub` + `pub use server::{run_http, run_http_listener};`
(внешний потребитель `hds-cli/src/cmd/ui.rs:23`, тесты `agent_chat.rs:325`, `ui_auth.rs:270,400`).
`headers_from`, `write_reply`, `write_reply_with`, `ConnGuard` — приватные внутри модуля.

**Скелет (шапка модуля):**

```rust
//! HTTP-транспорт UI: accept-цикл, лимиты соединений, SSE-ветка вкладки «Агент» (V2-22).
//! Перенесено из `lib.rs` без изменения порядка гейтов и текстов ответов.

use std::net::{TcpListener, TcpStream};

use hds_core::config::load;
use serde_json::json;

use crate::middleware::auth;               // auth_gate в SSE-ветке
use crate::{qp, Reply};                    // qp(query,"project"), тип ответа

#[cfg(all(feature = "desktop", not(feature = "server")))]
use crate::agent;                          // agent::gate / stream_events / events_json

// до V2-23 функции `ui_strip_prefix` и `route_full` берутся из корня: crate::ui_strip_prefix,
// crate::route_full (оба остаются в lib.rs). На V2-23 переключить ОБА имени на
// crate::router::{ui_strip_prefix, route_full}.
```

`write_reply`/`write_reply_with` объявляются в самом модуле и внутри зовут
`hds_core::http_server::write_reply_with` по полному пути — имя не конфликтует.


**Приёмка:** БП [S]; `cargo test -p hds-ui`; `cargo build -p hds-cli`;
`cargo check -p hds-cli --no-default-features --features server,anonymize`;
`cargo check -p hds-ui --no-default-features --features server`.

---

### V2-23. `router.rs` (маршрутизация)

**Файлы:** создать `crates/hds-ui/src/router.rs`; изменить `lib.rs` **и** `server.rs`.

**Перенести:** `route` (1310–1312), `route_with_access` (1315–1324), `ui_strip_prefix` (1328–1336),
`is_user_route` (1343–1353), `route_full` (1360–1736).

**Обязательно сохранить условную компиляцию** (переносить блоки целиком, атрибуты не «оптимизировать»):

| Место в `route_full` | Строки | Атрибут |
|---|---|---|
| GET-ветка `routes::agent::get_route` | 1413 | `#[cfg(all(feature = "desktop", not(feature = "server")))]` |
| POST-ветка `routes::agent::post_route` (после CSRF) | 1522 | `#[cfg(all(feature = "desktop", not(feature = "server")))]` |
| обзор входа и акт анонимизации (GET) | 1452, 1458, 1463 | `#[cfg(feature = "anonymize")]` ×3 |
| `/api/anonymize/run`, `/api/config/anonymize-dirs` (POST) | 1678, 1680 | `#[cfg(feature = "anonymize")]` ×2 |

Итого **7** атрибутов `#[cfg]` в `route_full` (2 desktop + 5 anonymize); критерий §5 проверяет это числом.

Порядок гейтов не меняется: `login` → `auth_gate(User|Admin)` → (детерминированный) CSRF → маршрут → аудит.

**Правка `server.rs` (следствие):** `server.rs` зовёт **два** имени, переезжающих в `router.rs`:
`ui_strip_prefix` (1996, SSE-ветка) и `route_full` (2062, обработчик запроса). Оба переключить:
`use crate::router::{route_full, ui_strip_prefix};` (`ui_strip_prefix` — `pub(crate)`). Забыть одно — значит
получить `error[E0425]` только на этом шаге.

**Видимость:** `route`, `route_with_access`, `route_full` — `pub` + `pub use router::{route,
route_full, route_with_access};` (тесты: `agent_api.rs:14`, `agent_chat.rs:684,983`, `server_routes.rs:13`,
`ui_auth.rs:8`, `ui_core.rs:4`, `ui_user.rs:10`). `ui_strip_prefix`, `is_user_route` — `pub(crate)`
(`ui_strip_prefix` нужна `server.rs`).

**Чем `route_full` пользуется после переноса** (всё — через `crate::…`, никаких `use` из `lib.rs` не
требуется, кроме перечисленного): `json_ok`, `body_list`, `qp` (корень), `status_json`, `diagnostics_json`,
`search_json`, `ask_json`, `index_action` (корень), `daemons::{watch_status, watch_json, mcp_http_status,
mcp_http_action, cline_sync_json}`, `services::{services_json, services_action_json}`,
`chat_model::{chat_model_json, chat_model_set_json}`, `llm_host::{llm_job_json, llm_job_start,
llm_job_finish, llm_host_restart}`, `access::{ui_login, access_users_json, access_projects_json,
access_user_add, access_user_del, access_user_passwd, access_user_grant, access_token_revoke,
access_token_new}`, `page`, `user`, `tree`, `transcribe`, `config_edit`, `routes::{agent(cfg), status,
search}`, `middleware::{auth, csrf}`.

**Итог шага:** `lib.rs` ≤ 500 строк (фактически ≈ 400–430).

**Приёмка:** БП [S]; `cargo test -p hds-ui` (все 11 файлов `tests/`);
`cargo test -p hds-ui --no-default-features --features server --test server_routes`;
`cargo check -p hds-ui --no-default-features --features anonymize`;
`(Get-Content crates/hds-ui/src/lib.rs).Count` ≤ 500.

---

### V2-24. Конфиг параметром: `_with`-функции и accept-цикл (D2, часть 1) — **сделан** (`24667ee4`)

**Файлы:** `crates/hds-ui/src/{server,chat_model,daemons,services,llm_host}.rs` (+ `lib.rs` для `diagnostics_json`).
**Стартует только после** зелёного D1 и повторного смоука.

**Принцип.** Прежняя `pub fn` сохраняется как **тонкая обёртка** с прежней сигнатурой и прежним поведением;
вся логика уходит в `<имя>_with(…, cfg: &Result<Config>)`. Так сигнатуры (§2 п.8) не меняются, а
`route_full` вызывает `_with`. Тип — именно `&Result<Config>` (`hds_core::error::Result`), **не** `Config::Null`:
ветки ошибки у обработчиков разные и должны остаться дословными.

| Функция | Ветка при `Err(e)` — **не менять** | Было |
|---|---|---|
| `chat_model_json` | `json!({ "error": e.message() })` — **без** `"ok"` (`lib.rs:786`) | `load()` (784) |
| `cline_sync_json` | `json!({ "ok": false, "error": e.message() })` (754) | `load()` (752) |
| `mcp_http_status` | готовый JSON `state:"down"`, `url:"http://127.0.0.1:8787/mcp"`, `pid/version: null`, `error` (1013–1021) | `load()` (1011) |
| `mcp_http_action` | `json!({ "ok": false, "msg": e.message() })` после проверки имени действия (1054–1057) | `load()` (1054) |
| `diagnostics_json` | одна проверка `config` со статусом `fail` и `config_path_str()` (226–232) | `load()` (224) |

`_with`-функции — `pub(crate)` (их зовёт `route_full` и своя обёртка; мёртвого кода для `clippy -D warnings`
нет). Тело каждой: `let cfg = match cfg { Ok(c) => c, Err(e) => <прежняя ветка> };` — остальное дословно. Для
`mcp_http_action` порядок «сначала `match action`, потом конфиг» сохраняется (тест D0 это проверяет).

**`run_http_listener`:** пять `load()` (1906–1919) → **один** `let cfg = load();` и
`cfg.as_ref().map(…).unwrap_or(<прежний дефолт>)`: `false`, `512 * 1024`, `32`, `30`, а `limits` —
`cfg.as_ref().ok().and_then(…)`. Дефолты те же, что сейчас. Это чтение «раз на процесс», до цикла accept.

**Не трогать на этом шаге:** `llm_host_restart` (остаётся со своими двумя `load()`: 629 — гейт «конфиг не
читается», 646 — **свежий** конфиг за минуты перезапуска; передача снимка от начала запроса дала бы устаревший
`state_dir`); `ui_login` (1744: `load().unwrap_or(Config::Null)` ради аудита входа — зовётся до гейта, до
появления конфига запроса); `watch_*` (см. §2 п.9).

**Приёмка:** БП [S]; `cargo test -p hds-ui` (в т. ч. `broken_config`);
`Get-ChildItem crates/hds-ui/src -Recurse -Filter *.rs | Select-String '\bload\(\)' | Group-Object Filename`
→ таблица §5 после V2-24.

---

### V2-25. `route_full`: ленивый конфиг на запрос (D2, часть 2) — **сделан** (`a9cc6c34`)

**Файлы:** `crates/hds-ui/src/{router,access,services}.rs`.

**Что сделать:**

1. В `route_full` — **ленивое** чтение: `let cfg = std::cell::OnceCell::new();` и замыкание
   `let cfg = || cfg.get_or_init(load);`. Конфиг читается не более одного раза за запрос и **только если нужен**
   маршруту (иначе каждый `GET /` платил бы за чтение YAML).
2. **Аудит (1706) читает конфиг заново, не из кэша запроса:** POST-маршруты (`/api/config/*`, `/api/roots/save`)
   могут менять `config.yaml`; запись аудита должна идти по **новому** содержимому, как сейчас. Это единственное
   место, где второй `load()` в `route_full` намеренный (комментарий в коде обязателен).
3. `/api/roots/save` (1547): `cfg().as_ref().ok().is_some_and(|c| hds_core::roots::agent_enabled(c))` —
   семантика `.map(..).unwrap_or(false)` та же.
4. GET-маршруты передают `cfg()` в `_with`-функции V2-24: `chat_model_json_with`, `cline_sync_json_with`,
   `mcp_http_status_with`, `mcp_http_action_with`, `diagnostics_json_with`.
5. **Сужение объёма (по решению §8 п.1):** дополнительно только `access_users_json`, `access_projects_json`
   (читают конфиг ради корней, 2142/2157) — они приватные, внешних вызовов нет, меняются свободно.
   `access_token_new` (тест `ui_core.rs:676,694`) и `services_action_json` (`:632,638`) **сигнатуру не меняют**:
   добавляются `_with`-варианты, публичные функции остаются обёртками (`access_token_new_with(…, ttl_default)` и
   `services_action_json_with(…, profile)`).
6. `services_json`: профиль берётся из конфига с `unwrap_or(Config::Null)` — **это прежняя семантика**
   (профиль desktop при битом конфиге, D0 это закрепляет); `_with` принимает `&Result<Config>` и делает ту же
   подстановку **внутри**, а не снаружи. Аналогично `mcp_http_status`: никакой подмены на `Config::Null` в
   `route_full` — иначе `error`-ответ превратился бы в нормальный, а `ui_core.rs:296` этого не заметит.

**Что остаётся с собственным `load()` и почему:** гейт `middleware::auth` (закреплённый путь + кэш mtime,
инцидент 0.20.1), `llm_host_restart` (свежесть), `ui_login` (до гейта), аудит (свежесть), `anonymize.rs`,
`tree.rs`, `user.rs`, `bin/hds_ui.rs` (вне фазы).

**Приёмка:** БП [S]; `cargo test -p hds-ui`; смоук §5 до/после; в `router.rs` `\bload\(\)` → **1** (аудит) и
`get_or_init(load)` → **1**; критерий — таблица §5.

---

## 5. Приёмка

### 5.1. Блок приёмки (после **каждого** шага D1/D2 и в конце)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-ui                                             # desktop + anonymize, 11 файлов tests/ (с broken_config)
cargo test -p hds-ui --no-default-features --features server --test server_routes
cargo check -p hds-ui --no-default-features --features server
cargo check -p hds-ui --no-default-features --features anonymize
cargo check -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo test -p hds-cli -p hds-mcp -p hds-app                      # потребители не задеты
```

Порядок важен: `--features server` без `--no-default-features` оставляет `desktop` включённой и **не**
проверяет серверную сборку (`hds-ui/Cargo.toml:47–49`). Внутри шага достаточно сокращённого блока `[S]`:
`fmt`, `clippy -p hds-ui --all-targets`, `cargo test -p hds-ui`, сборка `server` без `desktop`.

### 5.2. Структурные критерии (после V2-23)

```powershell
(Get-Content crates/hds-ui/src/lib.rs).Count                                  # 379 (критерий <= 500) ✅
Get-ChildItem crates/hds-ui/src -Filter *.rs | Select-Object -Expand Name     # + llm_host, chat_model, daemons, services, access, server, router ✅
git grep -n 'hds_llama' -- crates/hds-ui/src                                  # chat_model.rs (11) + llm_host.rs:49 (doc)
git grep -n 'static LLM_JOB' -- crates/hds-ui/src                             # llm_host.rs:90
git grep -n 'fn process_alive' -- crates/hds-ui/src                           # llm_host.rs:67
git grep -n 'fn ui_login' -- crates/hds-ui/src                                # access.rs:319
git grep -n 'fn route_full' -- crates/hds-ui/src                              # router.rs:75
git grep -n 'access_now_unix' -- crates/hds-ui/src                            # access.rs (определение + 2 вызова) + middleware/auth.rs:123
Select-String -Path crates/hds-ui/src/router.rs -Pattern '#\[cfg'             # 9 = 7 в route_full + 2 на импортах (routes, anonymize)
Select-String -Path crates/hds-ui/src/server.rs -Pattern '#\[cfg'             # 3 = 1 на импорте (desktop) + 2 в SSE-ветке
Select-String -Path crates/hds-ui/src/services.rs -Pattern '#\[cfg\((windows|not\(windows\))\)\]'   # 3
```

Атрибуты на импортах (router ×2, server ×1) — вынужденные: без них серверная сборка падала на
`unused_imports` при `-D warnings`. Это единственное расхождение с исходными числами плана (7/2/3 → 9/3/3).

### 5.3. Критерий «обработчики не читают конфиг сами» — по файлам

Считается `\bload\(\)` (чтение `config.yaml`). **Не считается** `hds_core::access::load()` — хранилище доступа
(после V2-20 живёт в `access.rs`): другая сущность. Всего чтений конфига **27** и после D1 (переносов)
оно не изменилось — это ожидаемо: D1 не менял логику. Раскладка на `300b5b42`: `lib.rs` 1, `llm_host.rs` 2,
`chat_model.rs` 1, `daemons.rs` 3, `services.rs` 2, `access.rs` 4, `router.rs` 2, `server.rs` 5,
`anonymize.rs` 4, `tree.rs` 1, `user.rs` 1, `bin/hds_ui.rs` 1. Сырой `Select-String '\bload\(\)'` даёт **28**:
плюс `access::load()` в `access.rs`.

Двадцать исходных сайтов `lib.rs` (на `3eff1134`): 224 (`diagnostics_json`), 629 и 646 (`llm_host_restart`),
752 (`cline_sync_json`), 784 (`chat_model_json`), 1011, 1054 (`mcp_http_*`), 1152, 1190 (`services_*`),
1547 и 1706 (`route_full`), 1744 (`ui_login`), 1906/1910/1913/1915/1919 (`run_http_listener`),
2142, 2157 (`access_users/projects_json`), 2353 (`access_token_new`).

| Файл | После D1 (факт, `300b5b42`) | После D2 (факт, `a9cc6c34`) | Что остаётся и почему |
|---|---|---|---|
| `lib.rs` | **1** | **1** | `diagnostics_json` — обёртка над `diagnostics_json_with` |
| `llm_host.rs` | **2** | **1** (контроль §9.2 п. 2) | `llm_host_restart`: один `load()` — «конфиг не читается» |
| `chat_model.rs` | **1** | **1** | обёртка `chat_model_json` |
| `daemons.rs` | **3** | **3** | обёртки `cline_sync_json`, `mcp_http_status`, `mcp_http_action` |
| `services.rs` | **2** | **2** | обёртки `services_json`, `services_action_json` |
| `access.rs` | **4** | **2** (+1 `access::load()`) | `ui_login` (до гейта) и обёртка `access_token_new`; `users/projects` получают `&Result<Config>` |
| `server.rs` | **5** | **1** | один `load()` в начале `run_http_listener` |
| `router.rs` | **2** | **2** | аудит читает заново (POST мог изменить конфиг) + ленивое чтение запроса `get_or_init(load)` (по regex `\bload\(\)` второе **не видно** — это ссылка на функцию, а не вызов) |
| вне фазы D | **7** | **7** | `anonymize.rs` 4, `tree.rs` 1, `user.rs` 1, `bin/hds_ui.rs` 1 |
| **Итого** | **27** | **19** | чтений конфига; сырой `\bload\(\)` показывает на 1 больше (`hds_core::access::load()` в `access.rs:28` — это хранилище доступа) |

Честно: общее число чтений падает с 27 до **19** (факт `9a85b356`; на `a9cc6c34` было 20 — в таблице D2
ошибочно стояло «21», это сырой счёт с `access::load()`) — за счёт `run_http_listener` (−4),
`access_users/projects_json` (−2), `llm_host_restart` (−1, контроль). Ленивое чтение запроса
(`get_or_init(load)`) по regex не видно — это ссылка на функцию, а не вызов. Остальные
«сайты» стали тонкими обёртками, которые читают конфиг сами (`route_full` их не зовёт — он зовёт `*_with`
и передаёт конфиг запроса). Цель D2 — **не число**, а то, что в пути запроса `route_full` → обработчик конфиг
читается **один раз** лениво, а не по разу на обработчик: это выполнено.

**Итог D2 (проверено):** `cargo test -p hds-ui` — 11 наборов зелёные, включая `broken_config` (все ветки
«конфиг не читается» сохранили прежние тела); смоук живого UI после V2-25 **идентичен эталону** (ни одного
различия); `clippy`/`check` чисты в обоих профилях, `server_routes` зелёный, потребители (`hds-cli`,
`hds-mcp`, `hds-app`) тоже.

```powershell
Get-ChildItem crates/hds-ui/src -Recurse -Filter *.rs | Select-String '\bload\(\)' |
  Group-Object Filename | ForEach-Object { "$($_.Name): $($_.Count)" }     # учесть access::load() (+1 в access.rs)
```

### 5.4. Смоук живого UI (обязателен: меняется транспорт и роутер)

Снять **до D1** (эталон), **после V2-23** и **после V2-25**. Эталон — на читаемом пустом `HDS_CONFIG`:

```powershell
cargo build -q -p hds-cli
$tmp = Join-Path $env:TEMP 'hds-ui-smoke'; New-Item -ItemType Directory -Force $tmp | Out-Null
Set-Content (Join-Path $tmp 'config.yaml') '{}' -Encoding UTF8
$env:HDS_CONFIG = Join-Path $tmp 'config.yaml'; $env:HDS_ROOT = $tmp
$p = 8781
$srv = Start-Process -FilePath 'target\debug\hds.exe' -ArgumentList 'ui','--port',"$p" -PassThru -WindowStyle Hidden
Start-Sleep -Seconds 3
$paths = '/','/api/status','/api/services','/api/watch/daemon','/api/chat-model','/api/mcp-http','/api/llm-host/job','/nope'
$out = foreach ($u in $paths) {
  try {
    $r = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$p$u" -TimeoutSec 30
    $keys = try { (($r.Content | ConvertFrom-Json).PSObject.Properties.Name | Sort-Object) -join ',' } catch { '-' }
    $hash = (Get-FileHash -InputStream ([IO.MemoryStream]::new([Text.Encoding]::UTF8.GetBytes($r.Content))) -Algorithm SHA256).Hash
    "$u`t$($r.StatusCode)`t$($r.Content.Length)`t$keys`t$hash"
  } catch { "$u`t$($_.Exception.Response.StatusCode.value__)`t-" }
}
$out | Set-Content $env:TEMP\ui-after.txt     # для эталона — ui-before.txt
Stop-Process -Id $srv.Id -Force
Remove-Item Env:HDS_CONFIG, Env:HDS_ROOT
```

Сравнение: `Compare-Object (Get-Content $env:TEMP\ui-before.txt) (Get-Content $env:TEMP\ui-after.txt)`.

**Оговорка про эту машину.** Если есть `%ProgramData%\hermes-disk-search\config.yaml` с `profile: server`,
гейт при **нечитаемом** конфиге отвечает 401. С читаемым `{}` в `HDS_CONFIG` этого нет — поэтому эталон снимается
так, а проверка «битый конфиг» живёт в `broken_config.rs`, а не в смоуке.

**Ожидаемые различия:** только длина/hash у JSON с pid/временем (`/api/status`, `/api/watch/daemon`,
`/api/mcp-http`, `/api/llm-host/job`). **Обязаны совпасть:** статусы всех путей, набор ключей JSON, hash тела
`/` (HTML собирает `page.rs`) и `/nope` (`404 {"error":"not found"}`).

`/api/diagnostics` в набор **не входит** (это `hds check` целиком, сетевые пробы, ~30 с); отдельно —
`cargo run -q -p hds-cli -- check` (сравнить с эталоном фазы C: те же 43 строки, различие только в
`heartbeat N с назад`).

> Эталон снят на выполнимом состоянии (`9d257807`, до V2-15) и повторён после V2-23 (`300b5b42`):
> **различий нет ни в статусах, ни в ключах, ни в hash тел.** Перед D2 смоук повторяется ещё раз.

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Потерян `#[cfg]` при переносе блока | `error[E0433]` на `agent::…` в серверной сборке | вернуть атрибут по §4 (V2-22 — 2, V2-23 — 7); `cargo check -p hds-ui --no-default-features --features server` |
| Разъехались платформенные версии `services_restart_ui` | на Windows компилируется `not(windows)`-вариант → «перезапуск не поддержан» | обе версии и `spawn_deferred_restart` переносятся вместе с атрибутами (V2-19) |
| Изменился ответ при нечитаемом конфиге | падает `broken_config.rs` | в `_with`-функциях ветки `Err(e) => …` не переписывать; `&Result<Config>`, не `Config::Null` |
| `chat_model_json` получил `"ok"` | `broken_config.rs:37` (проверено мутацией) | вернуть `json!({ "error": e.message() })` |
| `route_full` потеряла гейт | `ui_auth.rs` красный (401/403), `server_routes.rs` даёт 200 вместо 404 | порядок `login → auth_gate → csrf → маршрут → аудит` переносится дословно (V2-23) |
| Аудит стал читать конфиг из кэша запроса | тестами **не ловится**: `admin_op` пишется по старому `audit.path` после POST, меняющего конфиг | аудит — отдельный `load()` с комментарием (§4 V2-25 п.2) |
| Забыт `pub(crate)` | `error[E0603]: function … is private` | обязательны: `process_alive`, `llm_job_start`, `llm_job_finish`, `ui_strip_prefix`, `ui_login`, `access_*` (кроме `access_token_new`) |
| Забыт `use` / мёртвый импорт | `unused_imports` или `E0425` | чистить импорты `lib.rs` на каждом шаге (§2 п.5); связи `ui_login`↔`access_now_unix` (V2-20/21) и два имени в `server.rs` (V2-23) |
| Тесты не собираются после смены сигнатур | `ui_core.rs`/`ui_user.rs` — число аргументов | сигнатуры не менять (§2 п.8); добавлять `*_with` |
| Тест «битый конфиг» пишут через `route()` | 200 на CI, 401 у разработчика | только прямые вызовы `hds_ui::…` (§0 п.1) |
| Флейк `agent_chat::abort_cancels_pending_ask` | таймаут `busy` | это **D-1** (`FIXED`, V3); повторить прогон, регрессией не считать |
| `cargo test -p hds-ui` требует Node/sidecar | падают `prerequisites` в `agent_*` | предусловия тестов: `sidecar/hds_agent/dist/worker.mjs` |
| `lib.rs` не уложился в 500 | критерий V2-23 красный | проверить остатки `route_full`/`run_http_listener`; при 500–600 — вынести `index_action` (не в плане, спросить) |

---

## 7. Чего в фазе D делать нельзя

* Менять поведение маршрутов: состав, коды, тела ответов, порядок гейтов (контракт `page.rs` и тестов).
* Менять сигнатуры публичных функций (§2 п.8): `route`, `route_with_access`, `route_full`, `run_http`,
  `run_http_listener`, `bind_from_config`, `qp`, `services_*`, `access_token_new`, `chat_model_json`,
  `mcp_http_*`, `cline_sync_json`, `llm_host_restart`, `diagnostics_json`. Новое — только парными `*_with`.
* Подменять нечитаемый конфиг на `Config::Null` там, где у обработчика есть своя ветка ошибки.
* Объединять гейт `middleware::auth` (`load_cached_at`) с остальным чтением конфига.
* Трогать `page.rs`, `anonymize.rs`, `tree.rs`, `user.rs`, `routes/*`, `middleware/*` — кроме одной строки
  `middleware/auth.rs:123` в V2-20.
* Менять фичи `desktop`/`server`/`anonymize`, `hds-ui/Cargo.toml`, `Cargo.lock`, установщики, `release.yml`.
* Ослаблять `#![forbid(unsafe_code)]` (`lib.rs:12`).
* Заниматься B-3 и B-5 — это бэклог.
* Править `ARCHITECTURE_REFACTOR_PLAN.md` (v1), `PLAN_*.md`, `PROJECT_MAP.md`.
* Начинать D2 до зелёного D1 и повторного смоука.

---

## 8. Вопросы владельцу

**Закрыты 08.12.2026.** Владелец подтвердил п.1–3, после чего D1 исполнен (см. таблицу в §4).

1. ~~**Объём V2-25.**~~ **Подтверждено.** Сужаем: `access_users_json`, `access_projects_json` (приватные) +
   `diagnostics_json` (как `_with`). `access_token_new` и `services_action_json` сигнатуры не меняют (тесты
   `ui_core.rs:632,638,676,694`) — остаются обёртками.
2. ~~**Критерий `load()`.**~~ **Подтверждено:** считаем «по файлам» (§5.3, 27 → 19), а не «≤ 5 на весь `src`».
3. ~~**Разделение D0 / D1 / D2.**~~ **Подтверждено и исполнено полностью:** D0 — `9d257807`, D1 — девять
   коммитов `f461aec9`…`300b5b42`, D2 — `24667ee4` (V2-24) и `a9cc6c34` (V2-25). Фаза D закрыта.

4. ~~**Находки A–C: B-15 / B-16.**~~ **Решено и исполнено, в бэклог не заводятся** (§9.2 п. 4–5):
   (а) `tests/state_dir_parity.rs` — тавтология после V2-7 → **удалён** (`2db20bbb`), комментарии в
   `hds-platform/src/paths.rs` и `hds-core/src/config/mod.rs` поправлены; (б) статус-строка HTTP: фразы
   были только для 9 кодов, остальные — `OK`; UI и MCP **реально** отдают 403 (гейты), 409 (`roots/save`),
   500 → клиент видел `HTTP/1.1 403 OK`. Добавлены `Forbidden`, `Conflict`, `Internal Server Error` + тест
   (`2db20bbb`). Это осознанное исправление поведения (клиенты и тесты проверяют только код/префикс).
5. ~~**`llm_host_restart` с двумя `load()`.**~~ **Нет — достаточно одного.** Аргумент «свежий `state_dir` после
   минут перезапуска» в плане был **неверен**: оба чтения стояли подряд в начале функции, до первой паузы
   (`llm_host.rs:167` и `:184`). Второе заменено на уже прочитанный `cfg` (`cf77c82d`). «Свежесть» защищает
   только аудит в `route_full` — он остаётся отдельным чтением (§9.2 п. 3).
6. ~~**`mod x;` или `pub(crate) mod x;`.**~~ **Оставить `mod x;`.** В библиотечном крейте приватный `mod` корня
   виден всему крейту, а внешний API держится на `pub use`; `pub(crate)` ничего не добавляет и не защищает
   от большего.

---

## 9. Контроль архитектора (08.12.2026)

Проверялось не наличие файлов, а **сохранение поведения и соответствие плану**: построчная сверка диффа
`3eff1134..a9cc6c34` по `hds-ui/src` (уникальные удалённые строки → найдены ли они в новых), счётчики,
профили, живой смоук, полный `cargo test --workspace`.

### 9.1 Что подтверждено

| Проверка | Результат |
|---|---|
| Сохранение кода | из 1250 уникальных удалённых строк «потерянных» 17 — все объяснены: изменения сигнатур `fn` → `pub(crate) fn`, переписанные `use`, заголовок-комментарий |
| Публичный API `hds_ui::…` | все 27 `pub fn` старого `lib.rs` определены и достижимы теми же путями; потребители (`hds-cli`, тесты) не менялись |
| Новые зависимости | `Cargo.toml`/`Cargo.lock`/`hds-ui/Cargo.toml` — **не менялись** |
| Тесты `hds-ui` | `#[test]`: было 106, стало 108 (+2 `broken_config`); два теста `lib.rs` переехали с `chat_model_tests` |
| `lib.rs` | 379 строк (критерий ≤ 500) |
| `hds_llama` в `hds-ui/src` | только `chat_model.rs`, `llm_host.rs` — как в §2.2 плана V2 |
| Профили | `clippy -D warnings` и `check`: desktop, `server`, `server,anonymize`, `anonymize`; `server_routes` зелёный |
| `cfg(not(windows))` | в `hds-ui` такие ветки: `services.rs:181`, `anonymize.rs:481`. `hds-platform` проверен кросс-таргетом `x86_64-unknown-linux-gnu`. **`hds-ui` на Linux здесь не собирается** (нужен C-компилятор для `ring`/`libsqlite3-sys`) — проверку даёт ubuntu-джоб CI (`cargo check --workspace`) |
| Полный прогон | `cargo test --workspace --no-fail-fast`: **136 наборов, 1074 passed, 0 failed, 14 ignored** |
| Смоук | `hds ui`, 8 путей — идентичен эталону (D2); `hds-llama` не затрагивалась |

### 9.2 Замечания и что сделано

1. **Остаточные временные `use` в `lib.rs`** (`cf77c82d`). После V2-23 в `lib.rs` остались импорты
   `crate::access::{…, ui_login}` и `llm_job_{start,finish}` с комментарием «пока `route_full` в `lib.rs`» — уже
   неверным. Роутер брал их из корня крейта. Теперь `router.rs` импортирует из модулей напрямую, зависимости
   роутера видны в одном месте, комментарий убран.
2. **Лишнее чтение конфига в `llm_host_restart`** (`cf77c82d`) — см. §8 п. 5. 20 → 19 чтений.
3. **Аудит в `route_full` читает конфиг заново — это правильно**, но тестом не закреплено (`ui_auth.rs:322`
   проверяет статус и поля события, а не источник конфига). Оставлено как есть; риск описан в §6. Закрывать
   тестом не стали: нужен сценарий «POST меняет `audit.path` и тут же пишется событие», он требует отдельной
   фикстуры; кандидат в бэклог, если аудит будут трогать.
4. **Фразы HTTP-статуса** (`2db20bbb`) — см. §8 п. 4. Исходная причина — V2-9 объединил два списка фраз и
   взял **объединение 9 кодов**, а не коды, которые приложения реально отдают.
5. **`state_dir_parity`** (`2db20bbb`) — тавтология; удалён вместе с устаревшими комментариями.
6. **Тест D0 неполон** (`da556aad`): правило «роль/действие `services` проверяются до чтения конфига»
   стояло в комментарии V2-25, но тестом закреплено не было. Добавлены два вызова (`400` на неизвестную
   роль и на неизвестное действие при битом YAML).
7. **Критерий §5.3 в таблице D2 был завышен на единицу**: «21» — это сырой счёт `\bload\(\)`, включавший
   `hds_core::access::load()` (хранилище доступа). Исправлено: на `a9cc6c34` было 20 чтений конфига, после
   контроля — **19**.

### 9.3 Не дефекты фазы D, но замечено

* **Флейк `hds-cli::agent_acceptance`** (`acceptance_a3_end_to_end`) в полном `cargo test --workspace`: тест
  снимает слепок реального `%USERPROFILE%\.cline` до/после и падает, когда IDE-Cline (она запущена на этой
  машине) пишет туда в момент прогона. Одиночный прогон — зелёный, повторный полный `--no-fail-fast` —
  зелёный. Ранее фигурировал как AG-7 («закрыт»); заведён как **D-3** в `ARCHITECTURE_REFACTOR_DEFECTS.md`.
* **B-12** (`hds-mcp → hds-app` тянет весь домен) — по-прежнему открыт; решение вынесено в фазу F.

### 9.4 Итог

Фаза D **принята**. Структурные цели выполнены (`lib.rs` 379 строк, 7 модулей, `hds-ui` не зависит от
`hds-llama` вне двух файлов), поведение сохранено, найденные отклонения исправлены отдельными коммитами,
открытых вопросов по фазе нет.
