# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза D: конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза D (V2-15…V2-25).
> База: `HEAD 3eff1134` (после фаз A, B, C). Все факты ниже **проверены на этой машине** (чтение кода,
> `Select-String`, `cargo tree`). Номера строк — на `3eff1134`; функцию искать по имени.

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| V2-15 (`llm_host.rs`: процессы) | **выполнимо** | `llm_host_addr` (345–358), `llm_host_healthy` (360–365), `llm_host_exe` (376–385), `resident_owner_pid` (387–400), `process_alive` (402–409), `terminate_process` (411–416) — все на месте, тела зависят только от `typed` (корень крейта), `hds_app::domain::split_base`, `hds_app::process::find_exe` (реэкспорт 369) и `hds_platform::process`. Новых внешних зависимостей нет. |
| V2-16 (`llm_host.rs`: задание) | **выполнимо** | `LlmJob` (544), `LLM_JOB` (552), `llm_job_start` (556), `llm_progress` (578), `llm_job_finish` (590), `llm_job_json` (600), `llm_host_restart` (628–744). `llm_host_restart` зовёт **только** функции V2-15 (633, 637, 654, 678, 688, 697) и `spawn_detached` (715) — значит порядок V2-15 → V2-16 обязателен. |
| V2-17 (`chat_model.rs`) | **выполнимо** | `chat_model_spec` (759–779), `chat_model_json` (781–885), `chat_model_set_json` (887–951), `iso_now` (953–964), `mod chat_model_tests` (2383–2427, внутри `use super::chat_model_spec` — путь остаётся верным). После V2-15/V2-17 `hds_llama` встречается в `hds-ui/src` только в `llm_host.rs` (doc-комментарий 389) и `chat_model.rs` (768, 788–921) — критерий плана достижим. |
| V2-18 (`daemons.rs`) | **выполнимо** | `watch_status` (425), `watch_snapshot_json` (437), `watch_outcome_json` (453), `watch_message_text` (466), `watch_json` (513–543), `cline_sync_json` (751–757), `mcp_probe_cfg` (966), `mcp_http_status` (1010), `mcp_http_action` (1046–1124). Внутренние зависимости: `index_service` (корень), `hds_exe` (реэкспорт 369; 1058), `process_alive` (1027 → из `llm_host.rs`, V2-15). |
| V2-19 (`services.rs`) | **выполнимо** | `SERVICE_ACTIONS` (1129), `services_json_profile` (1135), `services_json` (1151), `services_action_json` (1160), `services_action_profile` (1198), `services_restart` (1233), `services_restart_ui` обе версии (1255 `#[cfg(windows)]` / 1275 `#[cfg(not(windows))]`), `spawn_deferred_restart` (1288 `#[cfg(windows)]`). Тесты зовут `services_json_profile` (`ui_core.rs:591,612`), `services_action_profile` (`:599`), `services_action_json` (`:632,638`). |
| V2-20 (`access.rs`: админка) | **выполнимо** | `access_now_unix` (2090), `access_load` (2097), `access_save` (2105), `body_str` (2116), `body_err` (2123), `access_users_json` (2128), `access_projects_json` (2156), `access_user_add/del/passwd/grant` (2170/2216/2238/2270), `access_token_revoke` (2302), `access_token_new` (2342–2381). Единственное обращение извне `lib.rs` — `middleware/auth.rs:123` (`crate::access_now_unix`). |
| V2-21 (`access.rs`: логин) | **выполнимо** | `ui_login` (1743–1848), вызывается ровно один раз — `route_full` (1509). Внутри `access_load`/`body_str`/`body_err` не используются → переезд независим от V2-20 (порядок «после V2-20» удобен: один и тот же файл). |
| V2-22 (`server.rs`) | **выполнимо** | `headers_from` (1856), `write_reply` (1879), `write_reply_with` (1889), `run_http` (1895), `run_http_listener` (1903–2074), `ConnGuard` (2076–2087). Внутри — SSE-ветка под `#[cfg(all(feature="desktop", not(feature="server")))]` (1995–2031), зовёт `agent::*`, `ui_strip_prefix` (1996), `qp`, `write_reply`. |
| V2-23 (`router.rs`) | **выполнимо**, 2 уточнения | `route` (1310), `route_with_access` (1315), `ui_strip_prefix` (1328), `is_user_route` (1343), `route_full` (1360–1736). Сигнатуру `route_full` менять **нельзя** (`tests/ui_user.rs` зовёт её с 7 аргументами, 16 мест). `ui_strip_prefix` нужен `server.rs` (1996) → `pub(crate)` + правка импорта в `server.rs` на этом же шаге. |
| V2-24 (конфиг, ч.1) | **выполнимо** с уточнением | В `route_full` два `load()`: 1547 (`/api/roots/save` — проверка `agent.enabled`) и 1706 (аудит `admin_op`/`user_op`). `chat_model_json` (784) и `cline_sync_json` (752) имеют ветку «конфиг не читается» с `error: e.message()` → вниз передаётся `&Result<Config>`, иначе текст ответа изменится (§2 п.1). |
| V2-25 (конфиг, ч.2) | **выполнимо**, критерий **пересчитать** | Сейчас `\bload\(\)`: 21 в `lib.rs`, 4 в `anonymize.rs`, по 1 в `tree.rs`, `user.rs`, `bin/hds_ui.rs` (всего 28). `anonymize.rs` (982 строки), `tree.rs`, `user.rs` в фазу D не входят → «≤ 5 на весь `hds-ui/src`» недостижимо. Пересчёт — §2 п.5 и §5. |

**Блокирующих препятствий нет.** Все 11 шагов механические (вырезать/вставить без изменения тел) плюс два
осмысленных шага (V2-24/V2-25 — протаскивание `&Config`). Объём: `lib.rs` 2428 строк → ≈ 400–430
(считано по фактическим границам функций, §4).

---

## 2. Уточнения к плану V2 и принятые решения

1. **`route_full` не меняет сигнатуру.** `tests/ui_user.rs` зовёт её с 7 аргументами (16 вызовов), поэтому
   V2-24 читает конфиг **внутри** `route_full` (`let cfg = load();`) и передаёт вниз ссылку на результат.
   Тип — `&Result<Config>` (`hds_core::error::Result<Config>`), а не `Config::Null`: у `chat_model_json` и
   `cline_sync_json` есть ветка «конфиг не читается», и они обязаны вернуть **тот же**
   `{"ok": false, "error": "<e.message()>"}`, а не деградированный ответ.
2. **Приватность: корень крейта уже «виден» всем модулям.** Элемент, объявленный приватно в корне крейта
   (`fn json_ok`, `fn body_list`, `fn typed`, `fn connect`, `fn connect_ro`, `fn index_service`,
   `fn pct_decode`, `fn config_path_str`), виден во всех дочерних модулях — именно поэтому `tree.rs:99` и
   `user.rs:40` сегодня зовут `crate::connect_ro`/`crate::typed` без `pub(crate)`. Значит **поднимать
   видимость у функций, остающихся в `lib.rs`, не нужно**; `pub(crate)` требуется только тем функциям,
   которые переезжают **в модуль** и вызываются из **соседнего** модуля (список — §4, блок «новые связи»
   каждого шага). Реэкспорты `pub(crate) use hds_app::process::{…}` / `service_control::{…}` (367–374)
   остаются в `lib.rs`, модули зовут их как `crate::{find_exe, hds_exe, spawn_detached, control_reply,
   service_state_json, wait_stopped, RESTART_STOP_TIMEOUT}`.
3. **`process_alive` нужен не только `llm_host.rs`.** `mcp_http_status` (1027, уезжает в `daemons.rs` на
   V2-18) фильтрует pid-ы через `process_alive`. В плане V2 этой связи нет → в V2-15 функция объявляется
   `pub(crate) fn process_alive`, а `daemons.rs` берёт `use crate::llm_host::process_alive;`.
4. **`llm_job_start` / `llm_job_finish` нужны трём модулям.** Их зовут `chat_model_set_json` (928, 945 →
   V2-17) и `route_full` (1564, 1581 → V2-23). Значит в `llm_host.rs` они `pub(crate)`, а не приватные.
5. **Критерий `load()` пересчитан.** После V2-24/V2-25 по файлам фазы: `router.rs` — 1 (в начале
   `route_full`), `server.rs` — 1 (в начале `run_http_listener`, было 5), `access.rs` — 1 (`ui_login`),
   `daemons.rs`/`services.rs`/`llm_host.rs`/`chat_model.rs` — 0. Вне фазы D остаётся 7 (`anonymize.rs` 4,
   `tree.rs` 1, `user.rs` 1, `bin/hds_ui.rs` 1) плюс `diagnostics_json` в `lib.rs` (1). Поэтому критерий
   приёмки (§5) сформулирован **по файлам фазы**, а не «≤ 5 на весь `src`» — иначе он ложный.
6. **Расширение объёма V2-25 (предложение).** Чтобы «один конфиг на запрос» стал буквальным, в V2-25
   добавляются ещё три сайта: `access_users_json`, `access_projects_json`, `access_token_new`
   (2142/2157/2353 — читают конфиг ради корней и `access.token_ttl_days`), а также `diagnostics_json` и
   `cline_sync_json`: конфиг приходит сверху. Это +5 правок в `route_full` и снимает 5 из 8 оставшихся
   `load()`. Без расширения поведение тоже не страдает — просто критерий мягче.
7. **Модули объявляются как `pub(crate) mod …;`.** Публичный фасад крейта сохраняется только там, где есть
   внешние потребители: `hds-cli` зовёт `hds_ui::{bind_from_config, run_http}`; тесты —
   `route`, `route_with_access`, `route_full`, `ReqHeaders`, `qp`, `bind_from_config`,
   `services_json_profile`, `services_action_profile`, `services_action_json`, `access_token_new`,
   `run_http_listener`, `page`, `agent`, `agent_session::*` (последние два — только desktop). Всё это
   остаётся в `lib.rs` как `pub use`; остальное живёт внутри крейта.
8. **`page.rs` (2505 строк) и `anonymize.rs` (982 строки) в фазе D не двигаются.** `hds-ui/Cargo.toml` не
   меняется вовсе — новых зависимостей нет, `Cargo.lock` тоже не меняется.
9. **B-3 (вкладка «Агент» в server-HTML) и B-5 (optional-зависимости) в фазу D не входят** — их проверки
   (`tests/server_routes.rs:55–67`) должны остаться зелёными, но правок не требуют.

---

## 3. Порядок и коммиты

```text
refactor(ui): V2-15 — llm_host.rs: процессы резидента
refactor(ui): V2-16 — llm_host.rs: фоновое задание перезапуска
refactor(ui): V2-17 — chat_model.rs
refactor(ui): V2-18 — daemons.rs (watch, MCP, cline-sync)
refactor(ui): V2-19 — services.rs (карточка «Сервисы»)
refactor(ui): V2-20 — access.rs: администрирование доступа
refactor(ui): V2-21 — access.rs: логин
refactor(ui): V2-22 — server.rs (accept-цикл)
refactor(ui): V2-23 — router.rs (маршрутизация)
refactor(ui): V2-24 — конфиг один раз на запрос, часть 1
refactor(ui): V2-25 — конфиг один раз на запрос, часть 2
```

Порядок жёсткий в двух местах: **V2-15 → V2-16** (перезапуск зовёт функции V2-15) и **V2-18…V2-21 → V2-23**
(роутер зовёт функции этих модулей). V2-22 идёт до V2-23 по плану; на V2-23 придётся поправить один импорт в
`server.rs` (`crate::ui_strip_prefix` → `crate::router::ui_strip_prefix`) — это отмечено в шаге.

---

## 4. Шаги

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
`git grep -n 'cfg(windows)' -- crates/hds-ui/src/services.rs` → 3 вхождения (два варианта + deferred).

---

### V2-20. `access.rs`: администрирование доступа

**Файлы:** создать `crates/hds-ui/src/access.rs`; изменить `lib.rs`, `src/middleware/auth.rs`.

**Перенести (2089–2381):** `access_now_unix` (2090), `access_load` (2097), `access_save` (2105),
`body_str` (2116), `body_err` (2123), `access_users_json` (2128), `access_projects_json` (2156),
`access_user_add` (2170), `access_user_del` (2216), `access_user_passwd` (2238), `access_user_grant` (2270),
`access_token_revoke` (2302), `access_token_new` (2342–2381).

**Правка потребителя:** `middleware/auth.rs:123` — `crate::access_now_unix()` → `crate::access::access_now_unix()`
(это **единственное** обращение к переносимому коду из другого модуля; проверено `Select-String 'crate::'`).

**Видимость:** `access_token_new` — `pub` + `pub use access::access_token_new;` (тест `ui_core.rs:676, 694`).
Остальные — `pub(crate)`: их зовёт `route_full` (1466, 1467, 1527–1532).
`access_load`/`access_save`/`body_str`/`body_err` — приватные (внутри модуля; `ui_login` их не использует —
проверено: все вызовы лежат в диапазоне 2129–2377).

**Это сетевой доступ сервера:** регистрация `/api/access/*` в `route_full` и гейт `middleware::auth`
**не меняются** — маршруты обязаны остаться в обоих профилях (desktop и server).

**Приёмка:** БП [S]; `cargo test -p hds-ui --test ui_core --test ui_auth`;
`git grep -n 'access_now_unix' -- crates/hds-ui/src` → определение в `access.rs`, один вызов в
`middleware/auth.rs`.

---

### V2-21. `access.rs`: логин

**Файлы:** `crates/hds-ui/src/access.rs`, `lib.rs`.

**Перенести:** `ui_login` (1743–1848) — дословно, вместе с doc-комментарием R4.1/R4.7 (1737–1742).

**Видимость:** `pub(crate) fn ui_login` — зовёт `route_full` (1509). В `lib.rs` после переноса —
`use crate::access::ui_login;` не нужен: `route_full` вызывает её полным путём `access::ui_login(...)`.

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
| пять `load()` в начале | 1906, 1910, 1913, 1915, 1919 | переносятся как есть; их сокращение — V2-25 |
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

// на V2-23 добавится: use crate::router::ui_strip_prefix;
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
| GET-ветка `routes::agent::get_route` | 1413–1418 | `#[cfg(all(feature = "desktop", not(feature = "server")))]` |
| обзор входа и акт анонимизации | 1452, 1458, 1463 | `#[cfg(feature = "anonymize")]` |
| POST-ветка `routes::agent::post_route` (после CSRF) | 1522–1525 | `#[cfg(all(feature = "desktop", not(feature = "server")))]` |
| `/api/anonymize/run`, `/api/config/anonymize-dirs` | 1678–1689 | `#[cfg(feature = "anonymize")]` |

Порядок гейтов не меняется: `login` → `auth_gate(User|Admin)` → (детерминированный) CSRF → маршрут → аудит.

**Правка `server.rs` (следствие):** SSE-ветка зовёт `ui_strip_prefix` (1996), которая теперь живёт в
`router.rs` → в `server.rs` добавить `use crate::router::ui_strip_prefix;` (функция — `pub(crate)`).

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

**Приёмка:** БП [S]; `cargo test -p hds-ui` (все 10 файлов `tests/`);
`cargo test -p hds-ui --no-default-features --features server --test server_routes`;
`cargo check -p hds-ui --no-default-features --features anonymize`;
`(Get-Content crates/hds-ui/src/lib.rs).Count` ≤ 500.

---

### V2-24. Конфиг один раз на запрос (часть 1)

**Файлы:** `crates/hds-ui/src/{router,chat_model}.rs`.

**Факты (уточняют план):** `chat_model_set_json` **не читает конфиг** (887–951: проверка имени, манифест
`current.json`, фоновый перезапуск) — в плане V2 он указан ошибочно, править его не нужно. Реальные сайты:
`chat_model_json` (784) и два `load()` внутри `route_full` (1547 — `/api/roots/save` + `agent.enabled`,
1706 — аудит `admin_op`/`user_op`).

**Что сделать:**

1. В начале `route_full` (после `let stripped = …`, до гейтов — конфиг нужен обоим): `let cfg = load();`
   (`hds_core::error::Result<Config>`).
2. `chat_model_json(cfg: &Result<Config>) -> Value`: первая строка тела —
   `let cfg = match cfg { Ok(c) => c, Err(e) => return json!({ "ok": false, "error": e.message() }) };`
   **текст ветки не меняется** (сейчас 785–787).
3. `route_full`: `chat_model_json()` (1434) → `chat_model::chat_model_json(&cfg)`.
4. Внутри `route_full` заменить два прямых `load()`:
   * 1547: `if cfg.as_ref().ok().map(|c| hds_core::roots::agent_enabled(c)).unwrap_or(false) { … }`;
   * 1706: `if let Some(a) = cfg.as_ref().ok().and_then(|c| hds_core::audit::Audit::from_config(c)) { … }`.
5. Параметр `&Result<Config>` — не `Config::Null`: иначе при нечитаемом `config.yaml` ответ
   `/api/chat-model` изменится с `{"ok":false,"error":"…"}` на деградированный.

**Приёмка:** БП [S]; `cargo test -p hds-ui` (в частности `ui_core.rs:409` — `GET /api/chat-model`);
`git grep -c 'load()' -- crates/hds-ui/src/router.rs` → 1.

---

### V2-25. Конфиг один раз на запрос (часть 2)

**Файлы:** `crates/hds-ui/src/{router,daemons,services,llm_host}.rs` (+ `access.rs`, `lib.rs` при расширении).

**Что сделать — принимают `&Result<Config>` и больше не читают конфиг сами:**

| Функция | Где | Сайты `load()` сейчас |
|---|---|---|
| `chat_model_json` | `chat_model.rs` | 784 (сделано в V2-24) |
| `watch_status`, `watch_snapshot_json` | `daemons.rs` | своего `load()` нет — читает конфиг через `index_service()`; при расширении получает `&Config` и отдаёт его в `hds_app::watch_snapshot` вместо `Config::Null` (429) |
| `watch_json` | `daemons.rs` | 513–543 (читает через `watch_status`) |
| `mcp_http_status` | `daemons.rs` | 1011 |
| `mcp_http_action` | `daemons.rs` | 1054 |
| `cline_sync_json` | `daemons.rs` | 752 |
| `services_json` | `services.rs` | 1152 |
| `services_action_json` | `services.rs` | 1190 |
| `ui_login` | `access.rs` | 1744 |
| `run_http_listener` | `server.rs` | 1906, 1910, 1913, 1915, 1919 → **один** `let cfg = load();` в начале, дальше `cfg.as_ref().ok()` |

**Особый случай — `llm_host_restart` его `load()` не убираем:** функция зовётся из фонового потока
(`chat_model_set_json:933–945`), где заимствовать `&Config` из запроса нельзя. Она остаётся с собственными
двумя `load()` (629, 646) — это фон, не обработчик запроса. В таблицу критерия он входит отдельной строкой.

**Расширение (по §2 п.6):** `diagnostics_json` (`lib.rs`, 224), `access_users_json` (2142),
`access_projects_json` (2157), `access_token_new` (2353) тоже начинают принимать `&Result<Config>`;
`route_full` передаёт уже загруженный. Без расширения эти четыре остаются с `load()` — тоже допустимо.

**Поведение, которое обязано сохраниться (PLAN_V2 §7.3):** `mcp_http_status` и `services_json`
документированы как работоспособные при **нечитаемом** `config.yaml` (страница/карточка без конфига, CI).
Они получают `Config::Null`-эквивалент (`cfg.as_ref().ok().unwrap_or(&Config::Null)`) и отдают усечённый
ответ, а **не** 500. Проверяется `ui_core.rs:296` (`GET /api/mcp-http`), `:647` (`GET /api/services`).

**Приёмка:** БП [S]; `cargo test -p hds-ui`; критерий — таблица §5 (`load()` по файлам).

---

## 5. Приёмка фазы D целиком

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-ui                                             # desktop + anonymize, 10 файлов tests/
cargo test -p hds-ui --no-default-features --features server --test server_routes
cargo check -p hds-ui --no-default-features --features server
cargo check -p hds-ui --no-default-features --features anonymize
cargo check -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo test -p hds-cli -p hds-mcp -p hds-app                      # потребители не задеты
```

Порядок важен: `--features server` без `--no-default-features` оставляет `desktop` включённой и **не**
проверяет серверную сборку (см. `hds-ui/Cargo.toml:47–49`).

### Структурные критерии (ожидаемый результат в комментарии)

```powershell
(Get-Content crates/hds-ui/src/lib.rs).Count                                  # <= 500
Get-ChildItem crates/hds-ui/src -Filter *.rs | Select-Object -Expand Name     # + llm_host, chat_model, daemons, services, access, server, router
git grep -n 'hds_llama' -- crates/hds-ui/src                                  # llm_host.rs, chat_model.rs
git grep -n 'static LLM_JOB' -- crates/hds-ui/src                             # llm_host.rs
git grep -n 'fn process_alive' -- crates/hds-ui/src                           # llm_host.rs
git grep -n 'fn ui_login' -- crates/hds-ui/src                                # access.rs
git grep -n 'fn route_full' -- crates/hds-ui/src                              # router.rs
git grep -n 'access_now_unix' -- crates/hds-ui/src                            # access.rs + middleware/auth.rs
git grep -n '#\[cfg' -- crates/hds-ui/src/router.rs                           # 6 гейтов (2 desktop + 4 anonymize)
git grep -n '#\[cfg' -- crates/hds-ui/src/server.rs                           # 2 desktop
git grep -n '#\[cfg(windows)\]' -- crates/hds-ui/src/services.rs              # 2 (restart_ui + deferred)
```

### Критерий «конфиг один раз на запрос» — по файлам (заменяет «≤ 5 на весь src»)

| Файл | `\bload\(\)` после V2-25 | Комментарий |
|---|---|---|
| `router.rs` | **1** | начало `route_full` |
| `server.rs` | **1** | начало `run_http_listener` (было 5) |
| `access.rs` | **1** (0 при расширении) | `ui_login` |
| `chat_model.rs` | **0** | конфиг приходит сверху |
| `daemons.rs` | **0** | то же |
| `services.rs` | **0** | то же |
| `llm_host.rs` | **2** | `llm_host_restart` — фон, не обработчик (§4 V2-25) |
| `lib.rs` | 1 → **0** при расширении | `diagnostics_json` |
| вне фазы D | 7 | `anonymize.rs` 4, `tree.rs` 1, `user.rs` 1, `bin/hds_ui.rs` 1 |

Команда: `Get-ChildItem crates/hds-ui/src -Recurse -Filter *.rs | Select-String '\bload\(\)' |
Group-Object Filename | ForEach-Object { "$($_.Name): $($_.Count)" }`.

### Смоук живого UI (обязателен: меняется транспорт и роутер)

Снять **до** V2-23 и **после** V2-23 (или до/после каждого крупного шага):

```powershell
cargo build -q -p hds-cli
$p = 8781
$srv = Start-Process -FilePath 'target\debug\hds.exe' -ArgumentList 'ui','--port',"$p" -PassThru
Start-Sleep -Seconds 2
$paths = '/','/api/status','/api/services','/api/watch/daemon','/api/chat-model','/api/mcp-http','/api/llm-host/job','/nope'
$out = foreach ($u in $paths) {
  try {
    $r = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$p$u" -TimeoutSec 30
    $keys = try { (($r.Content | ConvertFrom-Json).PSObject.Properties.Name | Sort-Object) -join ',' } catch { '-' }
    $hash = (Get-FileHash -InputStream ([IO.MemoryStream]::new([Text.Encoding]::UTF8.GetBytes($r.Content))) -Algorithm SHA256).Hash
    "$u`t$($r.StatusCode)`t$($r.Content.Length)`t$keys`t$hash"
  } catch { "$u`t$($_.Exception.Response.StatusCode.value__)`t-" }
}
$out | Set-Content $env:TEMP\ui-after.txt
Stop-Process -Id $srv.Id -Force
```

Сравнение: `Compare-Object (Get-Content $env:TEMP\ui-before.txt) (Get-Content $env:TEMP\ui-after.txt)`.

**Ожидаемые различия:** только длина/hash у JSON-ответов с pid/временем (`/api/status`,
`/api/watch/daemon`, `/api/mcp-http`, `/api/llm-host/job`) — тот же класс, что «плавающий» `heartbeat` в
смоуке фазы C. **Обязаны совпасть:** статусы всех путей, набор ключей JSON, hash тела `/` (HTML собирает
`page.rs`, он не меняется) и `/nope` (`404 {"error":"not found"}`).

`/api/diagnostics` в набор **не входит** намеренно: это `hds check` целиком (сетевые пробы, ~30 с), его
контракт фазой D не затрагивается; отдельно — `cargo run -q -p hds-cli -- check` (сравнить с эталоном
фазы C: те же 43 строки, различие только в `heartbeat N с назад`).

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Потерян `#[cfg]` при переносе блока | `error[E0433]` на `agent::…` в серверной сборке | вернуть атрибут по таблицам §4 (V2-22 SSE, V2-23 четыре места); проверка `cargo check -p hds-ui --no-default-features --features server` |
| Разъехались платформенные версии `services_restart_ui` | на Windows компилируется `#[cfg(not(windows))]`-вариант → «перезапуск не поддержан» | обе версии и `spawn_deferred_restart` переносятся вместе с атрибутами (V2-19) |
| Изменился текст ответа при нечитаемом конфиге | падают `ui_core.rs:296/409/647`; разошёлся смоук `/api/mcp-http`, `/api/chat-model` | конфиг передаётся как `&Result<Config>`; ветки `Err(e) => … e.message()` не переписывать |
| `route_full` потеряла гейт | `ui_auth.rs` краснеет (401/403), `server_routes.rs` даёт 200 вместо 404 | порядок `login → auth_gate → csrf → маршрут → аудит` переносится дословно (V2-23) |
| Забыт `pub(crate)` у переносимой функции | `error[E0603]: function … is private` в соседнем модуле | обязательны: `process_alive`, `llm_job_start`, `llm_job_finish`, `ui_strip_prefix`, `ui_login`, `access_*` (кроме `access_token_new`) |
| Тесты не собираются после смены сигнатур | `ui_core.rs`/`ui_user.rs` — несовпадение числа аргументов | менять только сигнатуры, разрешённые §4 V2-24/25; `route*`, `services_*_profile`, `access_token_new`, `qp`, `bind_from_config` — не трогать |
| Флейк `agent_chat::abort_cancels_pending_ask` | тест падает на таймауте `busy` | это **D-1** (`FIXED`, V3); повторить прогон, регрессией фазы D не считать |
| `cargo test -p hds-ui` требует Node/sidecar | падают `prerequisites` в `agent_chat`/`agent_*` | предусловия тестов, а не ошибка переноса: проверить `sidecar/hds_agent/dist/worker.mjs` |
| `lib.rs` не уложился в 500 | критерий V2-23 красный | проверить, не остались ли в `lib.rs` тела `route_full`/`run_http_listener`; при остатке 500–600 — вынести `index_action` отдельным шагом (не входит в план, спросить) |

---

## 7. Чего в фазе D делать нельзя

* Менять поведение маршрутов: состав, коды, тела ответов, порядок гейтов (контракт `page.rs` и тестов).
* Менять сигнатуры, которые зовут интеграционные тесты и `hds-cli`: `route`, `route_with_access`,
  `route_full`, `run_http`, `run_http_listener`, `bind_from_config`, `qp`, `services_json_profile`,
  `services_action_profile`, `services_action_json`, `access_token_new`.
* Трогать `page.rs`, `anonymize.rs`, `tree.rs`, `user.rs`, `routes/*`, `middleware/*` — единственное
  исключение: одна строка `middleware/auth.rs:123` в V2-20.
* Менять фичи `desktop`/`server`/`anonymize`, `hds-ui/Cargo.toml`, установщики, `release.yml`.
* Ослаблять `#![forbid(unsafe_code)]` (`lib.rs:12`) — она остаётся в корне крейта.
* Заниматься B-3 (вкладка «Агент» в HTML серверной сборки) и B-5 (`optional`-зависимости) — это бэклог.
* Править `ARCHITECTURE_REFACTOR_PLAN.md` (v1), `PLAN_*.md`, `PROJECT_MAP.md`.

---

## 8. Вопросы владельцу

1. **Расширять ли V2-25** на `access_users_json`/`access_projects_json`/`access_token_new` +
   `diagnostics_json` (снимает 5 `load()` из 8 оставшихся внутри фазы)? Рекомендация — да: иначе «один конфиг
   на запрос» выполняется не буквально, и критерий приходится формулировать по файлам (§2 п.5–6).
2. **Принять пересчёт критерия `load()`**: «≤ 5 на весь `hds-ui/src`» недостижим из-за `anonymize.rs` (4) и
   `tree.rs`/`user.rs`/`bin/hds_ui.rs` (по 1) — они в фазу D не входят. Предлагается таблица §5.
3. **`chat_model_set_json` в плане V2 указан ошибочно** — конфиг он не читает (887–951), поэтому в V2-24 не
   входит. Подтвердите объём V2-24: `chat_model_json` + два `load()` внутри `route_full`.
4. **`llm_host_restart` остаётся с собственным `load()`** (зовётся из фонового потока, `&Config` туда не
   передать) — в критерии он учтён отдельной строкой (2 вызова, фон).
5. **Порядок V2-22 → V2-23** с правкой одного импорта в `server.rs` (`crate::router::ui_strip_prefix`)
   устраивает — или перенести `ui_strip_prefix` в шаг `server.rs`?
