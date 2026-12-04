# Передача: B-3, B-4, B-5, продолжение шага 6 и `TranscribeService`

> **Что это.** Контекст для продолжения работ в новом чате: что сделано, где что
> лежит, какие контракты держать, как проверять и что осталось. Родительские
> документы: [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md),
> [`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`](ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md)
> (там план и отметки «Выполнено»), [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md),
> [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md).
> Предыдущая передача: [`ARCHITECTURE_REFACTOR_HANDOFF_STEPS_16_17_B1.md`](ARCHITECTURE_REFACTOR_HANDOFF_STEPS_16_17_B1.md).
>
> **Состояние:** всё в рабочем дереве, **не закоммичено** — коммит за владельцем.
> Ветка `agent-privacy-zone`, HEAD `e29b6c3e`. Изменено **33 файла**
> (31 изменён + 2 новых, один из них — `git mv`), по отслеживаемым +1104/−316.

---

## 1. Что изменено в дереве (эта сессия)

| Этап | Файлы |
|---|---|
| **B-3** (вкладка «Агент» в HTML) | `hds-ui/src/page.rs` (сегменты `PAGE_*`), `hds-ui/src/lib.rs` (`page::page()`), `tests/ui_user.rs`, `tests/server_routes.rs` |
| **B-4** (фичи `desktop`/`server` в CLI) | `hds-cli/Cargo.toml`, `installers/build_rust_release.ps1` (`-Profile`), `installers/install_server.ps1`, `installers/install_server.command` |
| **B-5** (`hds-anonymize` optional) | `hds-ui/Cargo.toml` (фича `anonymize`), `hds-ui/src/lib.rs` (`#[cfg]` на модуль и маршруты), `hds-ui/src/page.rs` (cfg-сегменты карточки), тесты |
| **Шаг 6 (продолжение)** | `hds-core/src/config/{schema,desktop,server,mod}.rs`, `hds-app/src/context.rs`, `hds-mcp/src/{auth,agent}.rs`, `hds-cli/src/{support.rs,cmd/agent_sync.rs,cmd/mcp_http.rs}`, `hds-ui/src/{middleware/auth,routes/status,lib,tree,user}.rs` |
| **`TranscribeService`** | `git mv hds-ui/src/transcribe.rs → hds-app/src/transcribe_service.rs`; новый `hds-app/src/service_control.rs`; фасад `hds-ui/src/transcribe.rs` (`pub use hds_app::transcribe_service::*;`); `hds-app/{Cargo.toml,lib.rs}` (+`walkdir`) |
| **Документы** | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` (§4.2, §6, §7 — статусы), `ARCHITECTURE_REFACTOR_BACKLOG.md` (B-3/B-4/B-5), `ARCHITECTURE_REFACTOR_DEFECTS.md` («Замечено попутно»: объектные корни не видны в дереве UI), этот handoff |

Артефакты проверок (gitignored, `tools/parity/out/`): `snap_page.ps1`,
`normalize_eol.ps1`, `smoke_ui.ps1`, `smoke_page_bytes.ps1`, `smoke_step6.ps1`,
`smoke_transcribe.ps1` + `tr_expect.json`, `page_before.html`, `page_after.html`.

---

## 2. Что сделано по этапам

### B-3 — вкладка «Агент» убрана из HTML серверной сборки
`page.rs` собран из **сегментов**: `PAGE_HEAD`, `PAGE_NAV_ANON`, `PAGE_NAV_AGENT`,
`PAGE_MAIN`, `PAGE_TAB_ANON`, `PAGE_TAB_AGENT`, `PAGE_SCRIPT`, `PAGE_AGENT_JS`,
`PAGE_TR_HEADER`, `PAGE_SHOWTAB_{HEAD,TAB_ANON,TAB_AGENT,BODY,ANON,AGENT,TAIL}`,
`PAGE_JS_HEAD`, `PAGE_ANON_JS`, `PAGE_JS_INIT`. Сборка — `pub fn page()`; предикат
`AGENT_UI = cfg!(all(feature = "desktop", not(feature = "server")))` (как у маршрутов
`/api/agent/*`). Агентские сегменты в server пусты; `showTab` есть в двух вариантах
без дублирования функции. `pub const PAGE` **заменён на `pub fn page()`**;
`PAGE_USER` не тронут.

### B-4 — фичи `desktop`/`server` в `hds-cli` и установщиках
`hds-ui` подключён с `default-features = false`; `[features] default = ["desktop","anonymize"]`,
`desktop = ["hds-ui/desktop"]`, `server = ["hds-ui/server"]`, `anonymize = ["hds-ui/anonymize"]`.
`build_rust_release.ps1` получил `-Profile desktop|server` (серверный профиль собирает
`hds-cli` отдельным вызовом `--no-default-features --features server,anonymize`, чтобы
desktop-UI не попал в граф) и пишет `profile.txt` в корень архива;
`install_server.ps1`/`install_server.command` его читают и **предупреждают** (не
прерывая установку), если ставят desktop-сборку.

### B-5 — `hds-anonymize` стал необязательным (аддитивная фича)
Крейт `optional` под фичей `anonymize` (в `default`). Под ней — модуль
`hds_ui::anonymize`, маршруты `/api/anonymize/{ls,browse,status,run}`,
`/api/config/anonymize-dirs` и сегменты карточки. **Решение:** фича **аддитивна** и
**не** привязана к `desktop`, потому что `PLAN_ANONYMIZER_SIDECAR.md` описывает
карточку и для server-профиля; поэтому поставка собирается как `server,anonymize`
(поведение прежнее), а урезанная сборка — `--features server` (маршруты → 404).

### Шаг 6 (продолжение) — `TypedConfig` стал продовым
* `hds-core`: новая секция `McpHttpConfig { host, port, path, start_timeout }`
  (дефолты `127.0.0.1`/`8787`/`/mcp`/`30`), поле `IndexConfig.max_file_mb` (200),
  аксессоры `TypedConfig::{embedding, search, chat, ui, mcp_http, access, agent}`.
  `access` разбирается и в desktop-виде, `agent` — и в server-виде: оба ключа
  читаются **независимо от профиля** (`middleware::auth`, `hds-mcp::auth`/`agent`),
  иначе типизированный вид разошёлся бы с `dig` (гейт «сам себя открыл» бы).
* Переведены 14 точек: `hds-app/context.rs`, `hds-ui` (`middleware/auth.rs` —
  **fail-closed**, `routes/status.rs`, `lib.rs`, `tree.rs`, `user.rs`), `hds-mcp`
  (`auth.rs`, `agent.rs`), `hds-cli` (`support.rs`, `cmd/agent_sync.rs`,
  `cmd/mcp_http.rs`). Шаблон: значение из `TypedConfig`, при ошибке разбора — прежний
  `dig`.
* **Осталось на `dig` осознанно** (§6.4): `hds-app/config_edit.rs` (правка `Value`),
  `llm_server.*` в `hds-ui/lib.rs` (домен `hds-llama`) и парсеры самих доменов
  (`hds-core`, `hds-index`, `hds-search`, `hds-llama`, `hds-clip`).

### `TranscribeService` — перенос вкладки «Транскрибация» в `hds-app`
`hds-ui/src/transcribe.rs` (894 LOC) → **`hds-app::transcribe_service`** (`git mv`);
в UI остался фасад. Хелперы управления ролями служб (`service_state_json`,
`control_out`, `control_hint`, `control_reply`, `RESTART_STOP_TIMEOUT`,
`RESTART_POLL_STEP`, `wait_stopped`) вынесены в **`hds-app::service_control`** —
их делят вкладка «Сервисы» UI и демон транскрибации. **Остаток `dig` по
`auto_transcribe.*` закрыт**: источник — доменный вид `AutoTranscribeConfig`
(`out_dir`, `state_dir`) и его `transcribe` (`out_format`, `unassigned_label`),
собирается **один раз на операцию** (`Cfg::of`), нормализация значений прежняя.


---

## 3. Карта архитектуры и проверенные границы

```
hds-core ─┬─ hds-index ─┬─ hds-app ─┬─ hds-mcp
          │              │           ├─ hds-ui   (desktop: agent UI, server: без него)
hds-search┘              │           └─ hds-cli
hds-extract ─────────────┘
hds-agent / hds-anonymize ┘            (agent_service/agent_session/config_edit/
                                        transcribe_service/service_control в app)
```

| Крейт | Модули слоя | Прямые доменные зависимости (проверено) |
|---|---|---|
| `hds-app` | `context`, `search_service`, `index_service`, `process`, `domain`, `shared`, `sidecar_pool`, `agent_service`, `agent_session`, `config_edit`, **`transcribe_service`**, **`service_control`** | core, index, search, extract, agent, anonymize, walkdir |
| `hds-ui` | `lib` (транспорт + SSE), фасады `agent`/`agent_session`/`config_edit`/`transcribe`, `page`, `anonymize`, `tree`, `user`, `middleware/*`, `routes/*` | **app, core, search, anonymize, llama**; `hds-agent` — только dev |
| `hds-mcp` | `tools`, `http`, `auth`, `agent`, `scope` | **app, core, search** |
| `hds-cli` | `cmd/*`, `support` | core, index, extract, search, **app**, mcp, ui, agent, anonymize, transcribe, clip |

`cargo tree -p hds-ui --depth 1 -e normal` → из домена только `hds-anonymize`
(под фичей); `hds-agent` — только dev. `cargo tree -p hds-mcp --depth 1` → ни
`hds-index`, ни `hds-extract`. **W1 и W2 закрыты полностью.**

---

## 4. Контракты (не менять)

| Контракт | Где зафиксировано |
|---|---|
| Тексты и коды ответов MCP-инструментов, `/api/*`, `hds search`/`hds ask` | тесты `hds-mcp`, `ui_core`, `ui_user`, `ui_auth`, `agent_*`, `config_init` |
| **desktop-страница побайтово та же**: 118 474 Б, SHA-256 `3f3a9571…f11354` | `smoke_page_bytes.ps1`, снимок `page_before.html` |
| server-страница — без `agtab`/`agmsg`/`loadAgentProjects`; с фичей `anonymize` — с карточкой | `smoke_ui.ps1` (`-Anonize on` / `off`), `server_routes` |
| Гейты: `ui_user_gate` (любой валидный токен), `ui_auth_gate` (админ); не-админ → 403, без токена → 401; fail-closed на битом конфиге | `ui_auth.rs` |
| Порядок POST: CSRF → маршрут → аудит; SSE — только в UI | `ui_auth.rs`, `agent_api.rs` |
| `hds anon` и прямые `dig`-парсеры домена (`access/audit/cline/net/queue/ratelimit/roots/tools`) | не трогали, вне шага 6 |
| Фичи `desktop`/`server` **неаддитивны**; `anonymize` аддитивна | `Cargo.toml`, `build_rust_release.ps1` |
| `.ps1` — **только ASCII**, CRLF (кроме `.command` — LF) | `.gitattributes`, §7 этого файла |


---

## 5. Проверки (последний фактический прогон)

| Команда | Результат |
|---|---|
| `cargo test -p hds-core` | **95 passed** (+ интеграционные наборы зелёные) |
| `cargo test -p hds-app` | **63 passed**, 1 ignored |
| `cargo test -p hds-mcp` | все наборы зелёные |
| `cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api --test agent_labels --test agent_results --test agent_settings` | 20 / 37 / 5 / 6 / 11 / 2 / 8 / 3 |
| `cargo test -p hds-ui --no-default-features --features server --lib --test server_routes` | 9 + 1 |
| `cargo test -p hds-cli --lib --test config_init` | 31 + 14 |
| `cargo clippy --workspace --all-targets -- -D warnings` | **0** |
| `cargo fmt --check --all` / `cargo check --workspace --all-targets` | 0 / 0 |
| `cargo build -p hds-cli` / `… --no-default-features --features server,anonymize` | 0 / 0 |
| `cargo tree -p hds-ui --depth 1 -e normal` | `hds-index`/`hds-extract` — нет; `hds-agent` — нет; остался `hds-anonymize` (под фичей) |
| `cargo tree -p hds-mcp --depth 1` | `hds-index`/`hds-extract` — нет |
| **smoke desktop** (`smoke_ui.ps1 -ExpectAgent`) | страница 104 187 симв., вкладка + JS есть, `/api/agent/projects` → 200 |
| **smoke `server,anonymize`** | 47 055 симв. (как до B-5), агент 404, карточка 200 |
| **smoke `server`** (урезанная) | 33 559 симв., агент 404, карточка 404 |
| **байты desktop-страницы** (`smoke_page_bytes.ps1`) | 118 474 Б, SHA-256 `3f3a9571…f11354` — **идентично** снимку |
| **smoke шага 6** (`smoke_step6.ps1`) | `/api/status`, `/api/tree`, `/api/mcp-http`, `/api/user/client`, `/api/config` → 200; `hds mcp-http status` → `url: http://127.0.0.1:9101/api/mcp` |
| **smoke транскрибации** (`smoke_transcribe.ps1`) | list/file/speakers/daemon/apply → 200; `replaced:1`, `### Ivan` в `.md`, `.bak` + sidecar в `state_dir`, `../evil.md` отклонён |

---

## 6. Что осталось (открытые задачи)

| ID | Задача | Где описано | Оценка | Приоритет |
|---|---|---|---|---|
| **B-2** | документация под единый `config.example.yaml`: `README.md`, `README_SERVER_MULTIUSER.md`, release-notes ещё ссылаются на удалённый `server_config.example.yaml`; `PROJECT_MAP.md` — пересобрать генератором | BACKLOG §B-2 | 0,5–1 ч | P3 |
| **D-1** | флак `abort`/`busy` в агентской ветке (`agent_chat::abort_cancels_pending_ask`) | DEFECTS §D-1 | — | средняя |
| **Шаг 6, домен `hds-llama`** | `llm_server.*`/`gpu.*` в `hds-ui/lib.rs` читать через `hds_llama::config` вместо `dig` | PLAN_STEPS_16_17 §6.4 | 0,5 дня | P3 |
| **Шаг 6, парсеры доменов** | `dig` в `hds-index`/`hds-search`/`hds-core`/`hds-clip` — «свой домен», трогать только при решении унифицировать | §6.4 | 1–2 дня | P4 |
| **`hds anon`** | `hds-cli` зависит от `hds-anonymize` напрямую ⇒ крейт остаётся в серверном **бинаре**; убрать — значит решить судьбу команды (контракт CLI) | BACKLOG §B-5 | — | решение владельца |
| **Приёмка SCM** | службы `hermes-disk-search-*` на стенде (перезагрузка без входа, порядок VRAM) | PLAN_TRANSCRIBE_SERVICE §5 п.3 | — | нужна админ-сессия |
| **Дерево UI и объектные корни** | `/api/tree` не показывает записи `{path, project}` (поведение сохранено намеренно) | DEFECTS «Замечено попутно» | — | P4 |


---

## 7. Грабли, уже поймано (не повторять)

1. **`.ps1` — только ASCII.** PowerShell 5.1 читает BOM-less `.ps1` как ANSI:
   кириллица ломает парсинг («Непредвиденная лексема»). Русские ожидания для smoke —
   в UTF-8 JSON (`tools/parity/out/tr_expect.json`), сам скрипт — ASCII.
2. **rustc нормализует CRLF→LF внутри строковых литералов.** Снимок страницы
   сравнивается в LF-виде (исходник `.rs` при этом CRLF) — иначе разница ровно в
   числе строк (~2018 Б).
3. **Ответы UI без `charset`** PS 5.1 декодирует как latin1 — для сравнения
   кириллических текстов перекодировать в UTF-8 (см. `Get-Text` в
   `smoke_transcribe.ps1`).
4. **`HDS_CONFIG` утекает из smoke-скриптов в shell**: следующий `cargo test`
   получает путь к удалённому файлу, гейт fail-closed отдаёт 401 — 30+ ложных
   падений. Скрипты восстанавливают env в `finally`; после ручного smoke проверяйте
   `$env:HDS_CONFIG`.
5. **Параллельные `cargo` в одном терминале** дерутся за блокировку каталога сборки
   («Blocking waiting for file lock») — запускать последовательно (`;`).
6. **Критерий прямой зависимости — `cargo tree -p X --depth 1`** (не `cargo tree -i`:
   он показывает и транзитивные).
7. **Перенос файлов — `git mv` + точечные правки.** Редактор сохраняет CRLF,
   `cargo fmt` пишет LF — после форматирования нормализовать
   (`tools/parity/out/normalize_eol.ps1`).
8. **Удаление строк по индексам** — одним проходом с `HashSet` или снизу вверх,
   иначе индексы съезжают и файл портится.
9. **D-1** — известный флак `agent_chat` (2 минуты, чувствителен к нагрузке):
   одиночный перезапуск отличает флак от регресса.
10. **dev-машина:** `llm_host`, `hds watch`, `hds mcp-http`, `hds ui` можно
    останавливать/перезапускать; релизные `target\release\*.exe` бывают заняты —
    собирать в другой `--target-dir`.
11. **`Get-Content` в PS 5.1 портит UTF-8-без-BOM.** Прочитать `config.yaml` через
    `Get-Content` (он декодирует как ANSI), а записать через
    `[System.IO.File]::WriteAllText(..., UTF8)` — двойная перекодировка: кириллица
    в комментариях превращается в мусор (поймано на конфиге стенда: 4626 → 5933 Б).
    Править такие файлы только парой `[System.IO.File]::ReadAllText` /
    `WriteAllText` с явным `UTF8Encoding($false)`, держать `.bak` и сверять размер
    и содержимое чтением после записи.
12. **`Get-CimInstance Win32_Process` отдаёт `CreationDate` как `DateTime`**, а не
    DMTF-строку: `[Management.ManagementDateTimeConverter]::ToDateTime(...)` на нём
    падает («аргумент вне диапазона»). Принимать оба вида (`-isnot [datetime]`).
13. **Терминал этой сессии изредка подставляет лишний символ в начало команды**
    (`сpowershell …`, `с$env:…`): команда не выполняется, а вывод похож на ошибку
    скрипта. Признак — кириллический символ перед именем команды. Лечение: повторить
    команду; результат сверять по файлам и логам, а не по консоли.
14. **Процессы служб под `LocalSystem` видны только из админ-сессии:** в неадминском
    процессе `Win32_Process.CommandLine` для них `null`, поэтому список PID пуст.
    Состояние служб брать `Get-Service`/`sc query` (работают и без админа), а PID и
    командную строку — только под админом.
15. **`hds <команда> --help` у команд с собственным разбором argv не печатает
    справку, а запускает команду** (`hds ui --help` поднял UI на `127.0.0.1:8765` и
    держал терминал >300 с). Справка — `hds --help` / `hds help`.
16. **Приёмка SCM требует админ-сессии** (`sc.exe start/stop` без неё недоступны).
    Скрипты: `tools/parity/out/scm_probe.ps1` (read-only срез),
    `scm_accept.ps1` (`dryrun|start|media|stop|boot`), `scm_roots.ps1`
    (`narrow|restore|status`); логи — `tools/parity/out/scm/`. Фаза `boot`
    сравнивает `CreationDate` процессов с `LastBootUpTime` — без этого «перезагрузку»
    легко принять без перезагрузки (поймано: те же PID спустя 3 минуты).
17. **`watch` + `index.roots: D:\` — старт службы запускает `reconcile_on_start` по
    всему диску** (на стенде 17 ГБ индекса). На приёмке сужать корни
    (`scm_roots.ps1 -Phase narrow`, бэкап + `-Phase restore`); после восстановления
    конфига **сначала остановить `watch`**, иначе он может начать сверку по `D:\`.
18. **`hds anon` / `hds agent*` и «урезанная» серверная сборка.** Команды гейтятся
    фичей `anonymize` (B-5), но крейты `hds-anonymize`/`hds-agent` из бинаря так не
    уходят: они приходят транзитивно через `hds-index` (`hds check`: пункты
    `anonymize`, `agent-*`) и `hds-app`. Проверять граф —
    `cargo tree -p hds-cli --no-default-features --features server --depth 2`.

---

## 8. Быстрый старт проверки в новом чате

```powershell
cargo test -p hds-core ; cargo test -p hds-app ; cargo test -p hds-mcp
cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api --test agent_labels --test agent_results --test agent_settings
cargo test -p hds-ui --no-default-features --features server --lib --test server_routes
cargo test -p hds-cli --lib --test config_init
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check --all
cargo check --workspace --all-targets
cargo tree -p hds-ui --depth 1 -e normal | findstr hds-index   # пусто
cargo tree -p hds-mcp --depth 1 | findstr hds-index            # пусто
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\smoke_ui.ps1 -Port 8801 -ExpectAgent
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\smoke_transcribe.ps1 -Port 8808
```

Живые проверки (если нужны): `hds ui` → вкладки «Главная», «Транскрибация»,
«Анонимизация», «Агент» (desktop) / без «Агент» (server); `hds search "тз" --limit 5`;
`GET /api/agent/projects` → 200 desktop / 404 server.

> Проверки в одном терминале запускать последовательно: параллельные `cargo`
> блокируют каталог сборки.


---

## 9. Промт для нового чата

> Ты продолжаешь рефакторинг `hermes-disk-search` (ветка `agent-privacy-zone`,
> Windows, PowerShell). Сначала прочитай
> `ARCHITECTURE_REFACTOR_HANDOFF_B3_B5_STEP6.md`, затем
> `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` (там план и отметки «Выполнено»),
> `ARCHITECTURE_REFACTOR_BACKLOG.md` и `ARCHITECTURE_REFACTOR_DEFECTS.md`.
>
> Сделано (не закоммичено, HEAD `e29b6c3e`): **B-3** — вкладка «Агент» убрана из HTML
> серверной сборки (`page::page()` из сегментов, desktop побайтово тот же); **B-4** —
> фичи `desktop`/`server` проброшены в `hds-cli` и установщики (`-Profile`,
> `profile.txt`); **B-5** — `hds-anonymize` стал `optional` под аддитивной фичей
> `anonymize`; **шаг 6 (продолжение)** — `TypedConfig` стал продовым (`McpHttpConfig`,
> `index.max_file_mb`, 14 точек, `dig` — только фолбэк); **`TranscribeService`** —
> `hds-ui/src/transcribe.rs` (894 LOC) переехал в `hds-app`, `dig` по
> `auto_transcribe.*` закрыт, хелперы служб — в `hds-app::service_control`.
> **W1 и W2 закрыты** (`hds-ui`/`hds-mcp` не зависят от `hds-index`/`hds-extract`).
>
> **Начни с вопроса владельцу, что делать дальше** — не начинай работу без ответа.
> Варианты (предложи их списком, с оценкой и риском):
> 1. **B-2** — документация под единый `config.example.yaml` + пересборка
>    `PROJECT_MAP.md` (P3, 0,5–1 ч, только текст, риска нет);
> 2. **D-1** — известный флак `abort`/`busy` в агентской ветке (средняя серьёзность,
>    нужен прогон `agent_chat` на настоящем Node-воркере);
> 3. **Остаток шага 6 в домене `hds-llama`** — `llm_server.*`/`gpu.*` читать через
>    `hds_llama::config` вместо `dig` (P3, ~0,5 дня, риск: домен чужой);
> 4. **Унификация парсеров доменов** — `dig` в `hds-index`/`hds-search`/`hds-core`/
>    `hds-clip` (P4, 1–2 дня, самый большой объём);
> 5. **Судьба `hds anon`** — иначе `hds-anonymize` остаётся в серверном бинаре
>    (решение владельца, меняет контракт CLI);
> 6. **Приёмка SCM-служб** на стенде (нужна администраторская сессия).
>
> Правила: (1) поведение и тексты ответов не менять — допустимые отличия перечислены
> в §4 handoff; (2) точки правки, а не переписывание файлов; (3) `git mv` для
> переносов, CRLF по `.gitattributes`, `.ps1` — только ASCII; (4) после каждого этапа —
> пакет проверок из §8 и **остановка с отчётом** (что сделано, фактические прогоны,
> что дальше); (5) боевые `PLAN_*.md` и чужие незакоммиченные правки не трогать;
> (6) `cargo tree -i` не использовать как критерий прямой зависимости.

