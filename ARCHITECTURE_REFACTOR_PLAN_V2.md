# ARCHITECTURE_REFACTOR_PLAN_V2 — второй проход архитектурного аудита

> База аудита: `HEAD 0240df7d` (ветка `agent-privacy-zone`). Номера строк ниже — на этот коммит;
> перед правкой исполнитель сверяет их `Select-String` по имени функции (строки могут «плыть»).
>
> Предыдущий план (`ARCHITECTURE_REFACTOR_PLAN.md`, шаги 1–17 + backlog B-1…B-5) **выполнен и здесь
> не переписывается**: на него ссылаются комментарии в коде и другие документы. Этот файл — следующий
> проход по остаткам. Нумерация шагов здесь — **V2-1 … V2-N**, чтобы не путать со старой.
>
> **Метод и границы аудита.** Читались: `PROJECT_MAP.md`, `ARCHITECTURE_REFACTOR_{PLAN,BACKLOG,DEFECTS}.md`,
> манифесты всех 15 крейтов, CI (`rust.yml`, `release.yml`), точки входа (`hds-cli/src/main.rs`,
> `hds-ui/src/lib.rs`, `hds-mcp/src/http.rs`), `hds-app/src/{lib,context,domain,process}.rs`,
> `hds-core/src/config/mod.rs`. Остальное — только сигнатуры/импорты/счётчики (`Select-String`, `cargo tree`).
> **Не проверялось:** сборка и тесты (в этом проходе не запускались), Node-сайдкар `sidecar/hds_agent`
> (только список тестов), `installers/*` (только grep). Утверждения, помеченные «**проверить**», — гипотезы:
> исполнитель подтверждает их первым действием шага.

---

## 0. Что уже сделано предыдущим планом (проверено по коду)

* Создан `hds-app` (12 модулей: `agent_service`, `agent_session`, `config_edit`, `context`, `domain`,
  `index_service`, `process`, `search_service`, `service_control`, `shared`, `sidecar_pool`, `transcribe_service`).
* Фичи `desktop` / `server` / `anonymize` в `hds-ui` и `hds-cli` (`default = ["desktop","anonymize"]`).
* `TypedConfig` (`hds-core/src/config/{mod,schema,desktop,server}.rs`, 14 секций); `Config = serde_yaml::Value` и `dig()` сохранены.
* Агент и транскрибация вынесены из `hds-ui` в `hds-app`.

---

## 1. Текущая архитектура и диагноз (As-Is)

### 1.1 Размеры (все `*.rs` крейта, включая тесты)

| Крейт | LOC | `#[test]` | Роль |
|---|---:|---:|---|
| hds-llama | 26 089 | 173 | GPU-хост LLM/ASR, фасад `:8010–8012`, **15 бинарей** |
| hds-agent | 18 814 | 192 | агент: проекты, зеркало, результаты, Node-сайдкар |
| hds-cli | 15 471 | 134 | бинарь `hds` (композиционный корень) |
| hds-index | 14 641 | 101 | индексация, watch, транскрибация, **диагностика** |
| hds-ui | 12 948 | 106 | веб-UI (HTTP-сервер + роутер + страница) |
| hds-core | 9 514 | 124 | конфиг, SQLite, access, queue, service, cline |
| hds-app | 8 370 | 65 | прикладной слой |
| hds-mcp | 4 781 | 52 | MCP (stdio/HTTP) |
| прочие (anonymize, diarize, search, transcribe, extract, clip, ort) | ≈11 000 | ≈130 | движки/адаптеры воркеров |

Плюс Python-сайдкар (`sidecar/hds_anonymize/file_parser.py` — 2 081 строка) и Node-сайдкар `sidecar/hds_agent`.

### 1.2 Слои и зависимости (по `Cargo.toml`)

```text
hds-cli ──► всё (core,index,extract,transcribe,anonymize,agent,clip,search,app,mcp,ui,diarize)
hds-ui  ──► core, search, app, llama, anonymize(opt)           dev: agent
hds-mcp ──► core, search, app
hds-app ──► core, index, search, extract, agent, anonymize
hds-search ► core, index, clip                                  ← тянет index → agent/anonymize/diarize/transcribe
hds-index ─► core, extract, transcribe, anonymize, clip, agent, diarize   ← agent/anonymize нужны ТОЛЬКО diag/
hds-agent ─► core, anonymize, extract
hds-llama ─► diarize (hds-core НЕ используется: свой dig/http/system_state_dir)
hds-core  ─► (лист)
```

`cargo tree -p hds-search -e normal` показывает в графе поиска `hds-agent`, `hds-anonymize`, `hds-diarize`,
`hds-transcribe`, `hds-extract` — поиск «не должен знать» ни об одном из них.

### 1.3 Потоки данных

* **Индексация:** `hds watch|index` → `hds-index::pipeline` (walk → `Extractor` = Python-воркер через `hds-extract` →
  `chunker` → `Embedder` (HTTP `:8011`) → `hds-core::db`, SQLite FTS5 + sqlite-vec).
* **Поиск/ask:** UI / MCP / CLI → `hds-search` (FTS + vec + rerank `:8012` + RAG → chat `:8010`) → `db`.
* **LLM-хост:** `llm_host` (`hds-llama`) — фасад OpenAI-совместимого HTTP над движком (`libloading`).
* **Агент:** UI → `hds-app::agent_service/agent_session` → `hds-agent` (+ Node-сайдкар, зеркало, анонимайзер).
* **Службы:** UI/CLI → `hds-core::service` (SCM/launchd) и detached-процессы (`watch`, `mcp-http`, `llm_host`).

---

### 1.4 Топ-5 критических проблем

**П1. `hds-ui/src/lib.rs` (2 582 LOC) — god-модуль без слоя под ним.**
Один файл содержит: HTTP-сервер (`read_request`/`write_reply`/`run_http_listener`, стр. ~1914–2237), роутер
(`route_full`, 25 веток, ~1423–1804), управление процессами `llm_host` (`resident_owner_pid`, `process_alive`,
`terminate_process`, 394–447), фоновое задание перезапуска с глобалом `LLM_JOB` (571–780), смену модели чата через
`hds_llama::{runtime,gguf}` (790–980), управление `watch`/`mcp-http` (449–570, 1014–1178), службы (1179–1360),
логин (`ui_login`, 1805–1913) и администрирование доступа (`access_*`, 2238–2537). `load()` конфига вызывается
**21 раз** прямо в обработчиках — контекст не внедряется. Из-за этого `hds-ui` зависит от GPU-крейта `hds-llama`
(13 обращений `hds_llama::`, все — в `lib.rs`).

**П2. Параллельные копии инфраструктуры (одна логика — 2–5 раз).**

| Что | Где копии |
|---|---|
| «PID жив / убить процесс» | `hds-index/src/watch.rs:99–145` (FFI `OpenProcess`), `hds-llama/src/resident.rs:336–415` (FFI), `hds-ui/src/lib.rs:403–447` (`tasklist`/`taskkill`; вне Windows `process_alive` **всегда `true`**), `hds-cli/src/cmd/mcp_http.rs:176–237` (`tasklist`/`kill`) |
| каталоги моделей `models_roots` | `hds-diarize/src/sortformer.rs:178`, `hds-llama/src/host/roles.rs:523` (та же логика), обёртка `hds-index/src/autotranscribe.rs:655` |
| `system_state_dir` | `hds-core/src/config/mod.rs` и `hds-llama/src/host/mod.rs` — расхождение «страхует» тест `hds-ui/tests/state_dir_parity.rs` |
| HTTP-сервер (`ReadOutcome`, `drain_body` с `CAP = 8 MiB`, `write_reply`, `ConnGuard`, accept-цикл) | `hds-ui/src/lib.rs:1914–2237` и `hds-mcp/src/http.rs:379–520, 869–1000`; третий слой — `hds-llama/src/http.rs` |
| логин / выдача токена / user-CRUD | `hds-ui/src/lib.rs:1805, 2238–2537`, `hds-mcp/src/http.rs:311` + `auth::login`, `hds-cli/src/cmd/auth.rs:92–440` |
| `project_filter(AuthCtx)` | `hds-mcp/src/auth.rs:118`, `hds-ui/src/lib.rs:1362` (тело идентично) |
| UTC-дата | `hds-ui/src/lib.rs:984–1012` (`iso_now`/`civil_from_days`) vs `hds-core::timefmt::civil_from_epoch` |

**П3. `hds-index` перегружен, зависимость `search → index` инвертирована.**
`hds-index/src` ≈ 12 000 LOC, из них `diag/` ≈ 5 000 (`index.rs` 1302, `agent.rs` 1060, `mod.rs` 1026,
`transcribe.rs` 1006, `gpu.rs` 493, `anonymize.rs` 114). Диагностика — единственная причина зависимостей
`hds-index → hds-agent` и `→ hds-anonymize` (вне `diag/` обращений к ним нет — проверено grep). `hds-search`
берёт из `hds-index` только `Lemmatizer`, `Embedder`, `vector_blob`, `embed::split_base` (6 вхождений в `src`),
но через это весь граф `index` попадает в поиск и MCP.

**П4. Прикладная логика в презентационном слое; прикладной слой говорит на HTTP.**
* `hds-cli/src/cmd/agent_sync.rs` (1 775 LOC, ~1 450 прод.): `Supervisor`, `run_loop`, `SyncLog`, `StopSignal`,
  `LiveConfig` — демон зеркала внутри CLI, тестируется только оттуда.
* `hds-cli/src/cmd/agent.rs` (734): `cmd_init` (~200 строк), `stop_watch`/`stop_mirror_daemons`/`remove_path`;
  `agent_run.rs:391/486` (`project_add`/`project_rm`) и `hds-app/src/agent_service.rs:153/306`
  (`project_add_json`/`project_rm_json`) — два входа в один сценарий (**проверить**, есть ли расхождение логики).
* `hds-app/src/agent_service.rs` (2 491) и `agent_session.rs` (1 916) — god-модули; `ServiceReply` — HTTP-кортеж
  `(status, content_type, body)`: слой приложения знает про коды ответа (в этом проходе **не** меняем — см. §4).

**П5. `hds-llama` — продуктовый крейт с ~4 300 LOC инструментов и собственной инфраструктурой.**
15 `[[bin]]`; в поставку (`build_rust_release.ps1`, цикл `hds, hds_mcp, llm_host`) входит один `llm_host`, а
`cargo build --release -p hds-llama` (`rust.yml:136`, `build_rust_release.ps1:61,65`) собирает все 15: 10 проб
(`a1_device_probe` 634, `a7_multiinstance_probe` 604, `kv_probe` 503, `chat_probe` 351, `asr_lang_probe` 315,
`gguf_dump` 283, `vram_budget` 244, `a3_instance_probe` 222, `diar_probe` 181, `audio_probe` 89 ≈ 3 400 LOC) и
4 вспомогательных `llm_host_{facade,plan,dispatch,status}` (≈ 920 LOC); из `installers/`, `.github/`, `setup.ps1`
на них ссылок нет (grep; единственное упоминание — комментарий об `audio_probe` в `fetch_whisper_model.ps1`).
Плюс `facade.rs` — 1 520 LOC в одном файле (маршруты, thinking, сборка промпта, разбор tool-calls, SSE, `Backend`,
сервер) и собственные `dig*` (`config/mod.rs:180`, `host/mod.rs:603–625`; независимость от `hds-core` — осознанная).

### 1.5 Дополнительные находки (вне топ-5)

* **Слепое пятно CI.** grep по `.github/` на `--features|--no-default-features|--all-features` — **пусто**. Серверная
  поставка собирается как `hds-cli --no-default-features --features server,anonymize` (`build_rust_release.ps1:59`),
  но CI её не собирает; тест `hds-ui/tests/server_routes.rs` («в серверной сборке `/api/agent/*` = 404») компилируется
  только при `server` без `desktop` и **в CI не исполняется**.
* **Конфиг:** ~356 вызовов `dig*(` (core 101, index 96, llama 75, search 21, transcribe 17, ui 14, app 10, …).
  Типизированной секции для `auto_transcribe.*` (28 ключей, в `hds-index` свои `dig_str/dig_scalar`) и `transcribe.*`
  (≈50 ключей, `hds-transcribe/src/settings.rs`) нет; в `hds-ui` 8 мест с двойным путём `typed(cfg)` → `dig`.
* **Глобальное состояние:** `static` с `OnceLock/Mutex/Atomic` — `hds-ui` (`LLM_JOB`, `ANON_JOB`, `ANON_FORMATS`,
  `TREE_CACHE`, `PINNED`), `hds-app` (`GLOBAL` AgentApi, `APP` CachedContext, `INDEXING`); в тестах 194 вхождения
  `ENV_LOCK`/`set_var` — изоляция через переменные окружения.
* **Python:** `file_parser.py` — 2 081 строка (DOCX/XLSX: парсинг, очистка метаданных, вырезание/возврат картинок,
  `FileParser`, `FileAssembler`); импортируют `handlers.py` и 4 теста.
* **Корень репозитория:** 171 отслеживаемый `*.md` (handoff-промпты, code-review, отчёты этапов) — шум для навигации.
* `Result<_, String>` в публичных функциях: agent 10, mcp 7, app 6, cli 4, ui 2 (низкий приоритет).
* `hds-core` — широкий (`service.rs` 1 045, `queue.rs` 1 074, `cline.rs` 843). **Не трогаем**: выгода низкая,
  радиус поражения — весь workspace.

---

## 2. Целевая архитектура (To-Be)

### 2.1 Структура крейтов

```text
crates/
  hds-platform/   НОВЫЙ, лист. Единственное место с FFI процессов и путей ОС:
                  paths::{STATE_DIR_NAME, system_state_dir, models_roots}, process::{pid_alive, terminate}
  hds-core/       конфиг, db, access (+project_filter), http (клиент) + НОВЫЙ http_server (общий
                  разбор/запись HTTP-запроса, ConnGuard), embed (Embedder, split_base, vector_blob),
                  ports (трейт Lemmatizer), timefmt (+ISO-UTC)
  hds-extract / hds-transcribe / hds-anonymize / hds-clip / hds-diarize / hds-ort   — адаптеры воркеров (как сейчас)
  hds-index/      ТОЛЬКО индексация: walk, chunker, pipeline, watch, heartbeat, lag, sidecar, transcribe(+auto)
  hds-diag/       НОВЫЙ: бывший hds-index/src/diag/* (hds check, диагностика, `/api/diagnostics`)
  hds-agent/      как сейчас
  hds-search/     зависит от core+clip; hds-index — только dev-dependency (тесты)
  hds-app/        agent_service/ — каталог модулей вместо god-файла; agent_session/ — то же; agent_sync (V2-30) — движок
                  демона зеркала из hds-cli
  hds-ui/         тонкий HTTP-адаптер: server.rs, router.rs, routes/*, + llm_host.rs (ЕДИНСТВЕННАЯ точка, где
                  разрешён hds-llama; второй — chat_model.rs), daemons.rs, services.rs, access_routes.rs;
                  lib.rs 379 LOC — факт после фазы D (типы Reply/ReqHeaders, фасад pub use)
  hds-mcp/        тонкий MCP-адаптер на core::http_server
  hds-cli/        композиционный корень: разбор argv + печать; без демонов и без бизнес-логики
  hds-llama/      хост LLM: lib + 1 бинарь `llm_host`; facade/ — каталог модулей
  hds-llama-tools/ НОВЫЙ (не поставляется): 12 бинарей проб/диагностики (по уточнению фазы E)
```

### 2.2 Правила зависимостей (допустимо / запрещено)

| Слой | Крейты | Может зависеть от | **Запрещено** |
|---|---|---|---|
| 0 платформа | `hds-platform`, `hds-ort` | только внешние crates | любых `hds-*` |
| 1 ядро | `hds-core` | `hds-platform` | воркеры, index, agent, app, adapters |
| 2 адаптеры воркеров | `extract, transcribe, anonymize, clip, diarize` | core, platform, ort, (anonymize→extract) | index, app, ui, mcp, cli |
| 3 домен | `hds-index`, `hds-agent`, `hds-search` | слои 0–2 | `index → agent/anonymize/diag/search`; `search → index` (кроме `[dev-dependencies]`); `agent → index` |
| 3b диагностика | `hds-diag` | слои 0–3 | app, ui, mcp, cli |
| 4 приложение | `hds-app` | слои 0–3b | ui, mcp, cli; HTTP-типы в **новых** публичных API |
| 5 адаптеры | `hds-ui`, `hds-mcp` | слои 0–4 (`hds-ui` → `hds-llama` только в `src/llm_host.rs` и `src/chat_model.rs`) | `ui ↔ mcp`; бизнес-логика; `load()` внутри обработчика |
| 6 корень | `hds-cli` | всё | — |
| инфраструктура GPU | `hds-llama` | `hds-diarize`, `hds-platform` | `hds-core` (осознанно: лёгкий бинарь резидента) |

Сквозные правила:

1. `unsafe` и FFI — только `hds-platform`, `hds-llama`, `hds-ort`. `hds-ui`/`hds-mcp`/`hds-clip` сохраняют `#![forbid(unsafe_code)]`.
2. Адаптеры загружают конфиг **один раз на запрос** (в роутере) и передают `&Config`; `load()` в обработчиках — запрещён.
3. Новый HTTP-код не пишется «с нуля»: разбор/запись — `hds_core::http_server`.
4. Проверка паролей/токенов — только `hds_core::access` (`authenticate`, `new_token`, `resolve_token`, …); адаптеры
   (`hds-ui`, `hds-mcp`, `hds-cli`) не реализуют их сами, аудит-события пишет адаптер (у него свой путь/IP).
   Отдельный `access_service` в `hds-app` **не вводим**: общая часть уже в `hds-core`, остальное — формат ответа адаптера.
5. Любой процесс-хелпер (`alive`, `terminate`, `spawn_detached`) — только `hds-platform::process` / `hds_app::process`.

### 2.3 Ключевые паттерны и интерфейсы

* **`hds_platform::process::{pid_alive(pid)->bool, terminate(pid)->bool}`** — перенос **как есть** из
  `hds-llama/src/resident.rs:336–415` (Windows — `OpenProcess + GetExitCodeProcess(STILL_ACTIVE)` + `taskkill /T /F`;
  Unix — `kill(pid,0)==0` + `kill -9`; прочие ОС — «жив» / «не умеем»). Семантику не «улучшаем».
  **Зависимости:** `hds-platform` — лист графа и остаётся без внешних зависимостей (кроме `directories` в V2-8):
  kernel32 объявляется через `extern "system"`, как сейчас, `windows-sys` не подключается. Это выбор ради лёгкого
  листа, а не сетевое ограничение: `crates.io` доступен (`STATUS.md:843`, проверено 01.10.2026), а сборка из
  исходников на оффлайн-машине заказчика не планируется (подтверждено владельцем) — `cargo vendor` не нужен.
* **`hds_core::http_server`** — `read_request(&mut TcpStream, max_body) -> Result<RawRequest, ReadError{TooLarge,Closed}>`,
  `drain_body`, `write_reply_with(stream, status, ctype, body, extra_headers)`, `ConnGuard`. Адаптеры сами
  превращают `RawRequest.headers` в свой `ReqHeaders`/`ReqHead` (их поля различаются — не унифицируем).
* **`AuthCtx::project_filter(&self) -> Option<Vec<String>>`** (admin → `None`) — единственная реализация.
* **`hds_app::agent_sync`** — `run_loop`, `Supervisor`, `SyncLog`, `StopSignal`, `LiveConfig` без `println!`/кодов возврата;
  CLI оборачивает в `i32`.
* **Фасад-реэкспорт при переносе:** каждый перенос оставляет в старом месте `pub use` (кроме шагов, где это
  невозможно из-за цикла — они явно помечены), чтобы потребители менялись отдельным шагом.

---

## 3. Атомарный план миграции (Roadmap V2)

### 3.0 Правила для исполнителя (действуют для каждого шага)

* Один шаг = один коммит `refactor(<крейт>): V2-<N> …`. Следующий шаг начинать только при зелёной **БП**.
* **БП (базовая проверка):**
  ```powershell
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo check --workspace --all-targets
  cargo test -p <затронутые крейты>
  ```
  Для шагов, помеченных **[S]**, дополнительно: `cargo check -p hds-ui --no-default-features --features server`.
* Номера строк — ориентир; искать по имени функции. «Перенос» = `git mv`/вырезать-вставить **без** изменения
  тела; поведение и тексты ошибок/ответов сохранять побайтно (на них завязаны тесты).
* При переносе оставлять в старом месте `pub use` / `pub(crate) use`, если иное не сказано.
* Внешние зависимости в этом проходе не добавляются: рефакторинг не требует новых crates, шаги обходятся `path`-
  зависимостями между крейтами workspace. Если исполнителю кажется, что нужен новый crate, — остановиться и спросить
  (ограничения сети нет, но каждая новая зависимость меняет `Cargo.lock` и релизные бинарники).
* `#![forbid(unsafe_code)]` в `hds-ui`/`hds-mcp`/`hds-clip` не ослаблять.
* **Профили поставки не меняются** (см. §7): фичи `desktop`/`server`/`anonymize`, условные модули
  (`agent`, `agent_session`, `routes::agent` — `#[cfg(all(feature = "desktop", not(feature = "server")))]`;
  `anonymize` — `#[cfg(feature = "anonymize")]`) и `#[cfg(windows)]`/`#[cfg(not(windows))]`-пары переезжают вместе
  с кодом **с их атрибутами**. Любой шаг, меняющий `hds-ui` или `hds-cli`, обязан быть зелёным в двух профилях:
  `cargo check -p hds-cli --no-default-features --features server,anonymize` и `cargo check -p hds-cli`.

* Dev-машина (`.cline/rules/dev-machine`): процессы `llm_host/hds watch/mcp-http/ui` можно останавливать, если
  `cargo build --release` падает с «отказано в доступе»; после — вернуть резидента.
* Чужие незакоммиченные правки не откатывать; `PLAN_*.md` и `ARCHITECTURE_REFACTOR_PLAN.md` (v1) не править.
* Если проверка гипотезы («проверить») не подтвердилась — остановиться и записать в `ARCHITECTURE_REFACTOR_DEFECTS.md`.

### Фаза A — страховка и устранение мелких дублей

> **Выполнимость проверена, детальные инструкции — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md).**
> Там же два уточнения: `cargo check` серверного профиля ставится в оба CI-джоба, тест `server_routes` — в windows-джоб;
> V2-8 сведён к вызову `hds_diarize::models_roots` (платформа без внешних зависимостей).

#### V2-1. CI: сборка и тесты server-профиля
* **Цель:** закрыть слепое пятно CI (§1.5).
* **Файлы:** изменить `.github/workflows/rust.yml`.
* **Инструкции:** в job `test-rust` (ubuntu, после шага «Compile all targets») добавить шаги:
  `cargo check -p hds-cli --no-default-features --features server,anonymize` и
  `cargo test -p hds-ui --no-default-features --features server --test server_routes`. Дополнительно в job
  `test-rust-windows` перед «Rust tests (Windows)» — тот же `cargo check ... server,anonymize` (профиль поставки
  собирается на Windows). Остальное не менять.
* **Проверка:** локально обе команды зелёные; `git diff` затрагивает только `rust.yml`. Этот шаг — «страховка» для
  всей фазы D: он ловит потерю `cfg`-атрибутов при разрезании `hds-ui`.

#### V2-2. Единый `project_filter`
* **Цель:** убрать дубль из `hds-mcp/src/auth.rs:118` и `hds-ui/src/lib.rs:1362`.
* **Файлы:** `crates/hds-core/src/access.rs`, `crates/hds-mcp/src/auth.rs`, `crates/hds-ui/src/lib.rs`.
* **Инструкции:** в `access.rs` добавить `pub fn project_filter(auth: Option<&AuthCtx>) -> Option<Vec<String>>`
  (тело — как в `auth.rs:118–124`: `None`→`None`; admin→`None`; иначе `Some(projects.clone())`) + unit-тест на 3 ветки.
  В `hds-mcp::auth::project_filter` оставить тонкую обёртку-реэкспорт (`pub use hds_core::access::project_filter;`),
  в `hds-ui` удалить локальную функцию и вызывать `hds_core::access::project_filter`.
* **Проверка:** БП; `cargo test -p hds-core access`; `cargo test -p hds-mcp -p hds-ui`.

#### V2-3. `iso_now` через `hds-core::timefmt`
* **Цель:** убрать собственный алгоритм дат (`hds-ui/src/lib.rs:984–1012`).
* **Файлы:** `crates/hds-core/src/timefmt.rs`, `crates/hds-ui/src/lib.rs`.
* **Инструкции:** в `timefmt.rs` добавить `pub fn iso_utc(secs: u64) -> String` (формат `YYYY-MM-DDTHH:MM:SSZ`) на базе
  существующей `civil_from_epoch(i64)` + тест на `0 → 1970-01-01T00:00:00Z` и `1_700_000_000 → 2023-11-14T22:13:20Z`.
  В `hds-ui` `iso_now()` = `hds_core::timefmt::iso_utc(<now secs>)`; удалить `civil_from_days`.
* **Проверка:** БП; `cargo test -p hds-core timefmt`; `cargo test -p hds-ui --lib` (тесты `chat_model_tests`).

#### V2-4. Новый крейт `hds-platform`: процессы
* **Цель:** единственное место FFI «жив ли PID / завершить».
* **Файлы:** создать `crates/hds-platform/Cargo.toml`, `crates/hds-platform/src/lib.rs`,
  `crates/hds-platform/src/process.rs`; изменить корневой `Cargo.toml` (members).
* **Инструкции:** `Cargo.toml` крейта — по образцу `hds-core` (`version/edition/rust-version.workspace = true`),
  зависимостей нет. В `process.rs` перенести **как есть** `mod platform` из `hds-llama/src/resident.rs:336–415`
  (3 `cfg`-ветки) и открыть `pub fn pid_alive(pid: u32) -> bool` и `pub fn terminate(pid: u32) -> bool`.
  Тесты: `pid_alive(std::process::id())==true`, `pid_alive(0)==false`.
* **Проверка:** БП; `cargo test -p hds-platform`.

#### V2-5. `hds-llama` и `hds-index` на `hds-platform::process`
* **Цель:** убрать две FFI-копии.
* **Файлы:** `crates/hds-llama/Cargo.toml`, `crates/hds-llama/src/resident.rs`, `crates/hds-index/Cargo.toml`,
  `crates/hds-index/src/watch.rs`.
* **Инструкции:** добавить `hds-platform = { path = "../hds-platform" }`. В `resident.rs` удалить `mod platform`,
  `pub fn terminate`/`alive` вызывают `hds_platform::process::*` (сигнатуры и `owner_pid` не менять). В `watch.rs`
  удалить `mod platform` (стр. 99–~150) — `pub fn pid_alive` вызывает `hds_platform::process::pid_alive`.
* **Проверка:** БП; `cargo test -p hds-llama --test host_resident`; `cargo test -p hds-index watch`.

#### V2-6. `hds-ui` и `hds-cli` на `hds-platform::process`
* **Цель:** убрать `tasklist/taskkill`-копии.
* **Файлы:** `crates/hds-ui/Cargo.toml`, `crates/hds-ui/src/lib.rs` (стр. 394–447), `crates/hds-cli/Cargo.toml`,
  `crates/hds-cli/src/cmd/mcp_http.rs` (стр. 176–237).
* **Инструкции:** `process_alive`/`terminate_process` в UI → вызовы `hds_platform::process`; `resident_owner_pid`
  оставить (читает pid-файл). В `mcp_http.rs` `pid_alive`/`kill_pid` → вызовы платформы; `pid_image_name`/`pid_is_ours`
  (защита от переиспользованного PID) **не трогать**. Осознанное изменение: вне Windows UI больше не считает любой
  PID живым — зафиксировать в сообщении коммита. **Влияние на поставки:** Windows-сервер не затрагивается; на macOS
  кнопка «Перезапустить llm-host» начинает видеть реальное состояние pid-файла вместо «всегда жив» (в лучшую
  сторону, но CI macOS нет — проверить вручную по §7).
* **Проверка:** БП; `cargo test -p hds-ui -p hds-cli`; `cargo check -p hds-cli --no-default-features --features server,anonymize`.

#### V2-7. `hds-platform::paths`: `system_state_dir`
* **Цель:** убрать дубль `system_state_dir`.
* **Файлы:** `crates/hds-platform/src/paths.rs` (+`lib.rs`), `crates/hds-core/Cargo.toml`,
  `crates/hds-core/src/config/mod.rs`, `crates/hds-llama/src/host/mod.rs`.
* **Инструкции:** в `paths.rs`: `pub const STATE_DIR_NAME: &str = "hermes-disk-search";` и
  `pub fn system_state_dir() -> Option<PathBuf>` (тело — из `hds-core/src/config/mod.rs`, с `cfg(windows|macos|прочие)`).
  В `hds-core` и `hds-llama` оставить `pub use`/`pub fn` с тем же именем и путём (`hds_core::config::system_state_dir`,
  `hds_llama::host::system_state_dir`), делегирующие в платформу. Тест `hds-ui/tests/state_dir_parity.rs` оставить.
* **Проверка:** БП; `cargo test -p hds-ui --test state_dir_parity`; `cargo test -p hds-core config`.

#### V2-8. `models_roots` — одна реализация (уточнено в фазе A)
* **Цель:** убрать копию в `hds-llama`; канонический дом — `hds_diarize::models_roots` (`sortformer.rs:178`,
  комментарий W5 в `hds-index/src/autotranscribe.rs:653`), платформа остаётся без внешних зависимостей.
* **Файлы:** `crates/hds-llama/src/host/roles.rs` (единственный).
* **Инструкции:** тело `models_roots()` (523–540) заменить вызовом `hds_diarize::models_roots()` (у `hds-llama` эта
  зависимость уже есть), doc-комментарий сохранить. `hds-platform` не меняется, `Cargo.toml` — тоже.
* **Проверка:** БП; `cargo test -p hds-llama`; `git grep -n 'fn models_roots' -- crates` → только `hds-diarize`.

### Фаза B — общий HTTP-сервер
> **Исполнена (декабрь 2026). Детали, факты и отклонения — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md).**


#### V2-9. `hds_core::http_server` (без потребителей)
* **Цель:** общий разбор/запись HTTP-запроса.
* **Файлы:** создать `crates/hds-core/src/http_server.rs`; изменить `crates/hds-core/src/lib.rs`.
* **Инструкции:** вынести из `hds-ui/src/lib.rs:1914–2053` и `hds-mcp/src/http.rs:398–519`:
  `pub fn drain_body`, `pub struct RawRequest { method, path, query, headers: Vec<(String,String)> /*ключи в lower-case*/, body }`,
  `pub enum ReadError { TooLarge, Closed }`, `pub fn read_request(&mut TcpStream, max_body) -> Result<RawRequest, ReadError>`,
  `pub fn write_reply_with(stream, status, ctype, body, extra)`. Различия, которые надо сохранить: заголовок
  `reason` для 202 есть только у MCP — включить в общий список; значения заголовков НЕ приводить к lower-case
  (в MCP сейчас приводятся — это делает адаптер при разборе, см. V2-10). Unit-тесты на `UnixStream`-эквивалент
  не нужны — использовать `TcpListener` на `127.0.0.1:0`.
* **Проверка:** БП; `cargo test -p hds-core http_server`.

#### V2-10. `hds-mcp` на общий сервер
* **Файлы:** `crates/hds-mcp/src/http.rs`.
* **Инструкции:** заменить `ReadOutcome/drain_body/read_request/write_reply*` на вызовы `hds_core::http_server`;
  `ReqHead` строится из `RawRequest.headers` (поля: authorization, x-forwarded-for, x-forwarded-proto, user-agent).
  **Внимание:** прежний код брал значения из `to_ascii_lowercase()` строки (токен приходил в нижнем регистре!) —
  проверить по `hds-mcp/tests`, как это влияло на Bearer; если токены сравнивались регистронезависимо через sha256
  от нижнего регистра, сохранить это поведение явным `.to_ascii_lowercase()` в адаптере.
* **Проверка:** БП; `cargo test -p hds-mcp` (включая сокет-тесты `agent_route`, `http_*`).

#### V2-11. `hds-ui` на общий сервер
* **Файлы:** `crates/hds-ui/src/lib.rs` (стр. 1914–2053 и вызовы).
* **Инструкции:** то же для UI; `ReqHeaders` заполнять из `RawRequest.headers` (origin, content-type, x-hds-ui,
  authorization, x-forwarded-for/proto, accept, last-event-id). Значения — как есть (без lower-case).
* **Проверка:** БП [S]; `cargo test -p hds-ui`.

### Фаза C — разрыв зависимостей `search → index` и выделение диагностики
> **Исполнена (декабрь 2026). Детали, факты и отклонения — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md).**


#### V2-12. `Embedder` и трейт `Lemmatizer` переезжают в `hds-core`
* **Цель:** убрать причину зависимости `hds-search → hds-index`.
* **Файлы:** создать `crates/hds-core/src/embed.rs` и `crates/hds-core/src/ports.rs`; изменить
  `crates/hds-core/src/lib.rs`, `crates/hds-index/src/embed.rs`, `crates/hds-index/src/sidecar.rs`.
* **Инструкции:** перенести код `crates/hds-index/src/embed.rs` в `hds-core/src/embed.rs` (он использует только
  `hds_core::{config,error,http,dig}` — заменить на `crate::…`). В `ports.rs` — `pub trait Lemmatizer` (из
  `sidecar.rs`, только трейт). В `hds-index/src/embed.rs` оставить `pub use hds_core::embed::*;`, в `sidecar.rs` —
  `pub use hds_core::ports::Lemmatizer;` (`TokenLemmatizer`, `tokens_joined`, `Sidecar` остаются в index). В
  `hds-core/src/lib.rs` реэкспортировать `Embedder`, `vector_blob`, `Lemmatizer`.
* **Проверка:** БП; `cargo test -p hds-core -p hds-index -p hds-search`.

#### V2-13. `hds-search` не зависит от `hds-index`
* **Файлы:** `crates/hds-search/Cargo.toml`, `src/{lib,fts,rag,rerank,snippet}.rs`.
* **Инструкции:** `hds_index::{Embedder, Lemmatizer, vector_blob}` → `hds_core::{…}`, `hds_index::embed::split_base` →
  `hds_core::embed::split_base`. В `Cargo.toml` перенести `hds-index` из `[dependencies]` в `[dev-dependencies]`
  (тесты `real_db_parity`, `search_parity` используют `Sidecar`). **Проверить:** не берёт ли `src` ещё что-то
  (`TokenLemmatizer`?) — если да, перенести и это в `ports.rs`.
* **Проверка:** БП; `cargo tree -p hds-search -e normal --prefix none | Select-String 'hds-(index|agent|anonymize|diarize|transcribe)'` → пусто.

#### V2-14. Новый крейт `hds-diag` (диагностика из `hds-index`)
* **Цель:** убрать `hds-index → hds-agent`, `→ hds-anonymize`.
* **Файлы:** `git mv crates/hds-index/src/diag crates/hds-diag/src` (`mod.rs` → `lib.rs`; `agent.rs`, `anonymize.rs`,
  `gpu.rs`, `index.rs`, `transcribe.rs`); создать `crates/hds-diag/Cargo.toml`; изменить корневой `Cargo.toml`,
  `crates/hds-index/{Cargo.toml,src/lib.rs}`. Потребители (правка одной строки `use`/пути на файл):
  `crates/hds-app/{Cargo.toml,src/domain.rs:19}`,
  `crates/hds-cli/{Cargo.toml,src/support.rs:23,src/cmd/check.rs,src/cmd/agent.rs:612,src/cmd/transcribe.rs:85-99}`.
* **Инструкции:** зависимости `hds-diag`: `hds-core, hds-index, hds-agent, hds-anonymize, hds-transcribe, hds-diarize,
  hds-extract, hds-clip` + те же `serde*`, что в `hds-index` (уточнять по ошибкам компиляции). Пути `crate::X` в
  диагностике → `hds_index::X` (известные: `Sidecar`, `autotranscribe::{nemotron_model_for,diarization_model_for}`,
  `transcribe::TranscribeConfig`, `watch::{lock_is_stale,pid_alive}` — все `pub`) и `crate::embed::split_base` →
  `hds_core::embed::split_base`. Из `hds-index/Cargo.toml` удалить `hds-agent` и `hds-anonymize` (если `cargo check`
  покажет другие обращения — остановиться, это находка). `pub mod diag;` из `hds-index/src/lib.rs` убрать; в
  потребителях `hds_index::diag` → `hds_diag`. Мешающую `pub(crate)`-видимость поднимать до `pub` точечно.
* **Проверка:** БП; `cargo test -p hds-diag -p hds-index -p hds-app -p hds-cli`;
  `cargo tree -p hds-index -e normal --prefix none | Select-String 'hds-(agent|anonymize)'` → пусто.

### Фаза D — декомпозиция `hds-ui/src/lib.rs`
> **Исполнена и принята архитектором (08.12.2026): `lib.rs` 2428 → 379 строк, 7 модулей. Детали, отклонения и контроль — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md) (§4, §9).**
> Строки «`\bload\(\)` ≤ 5» в V2-25 и «`lib.rs` ≤ 400» в §2.1 заменены фактом: критерий «обработчики не читают конфиг сами» по файлам (§5.3 файла фазы D, 27 → 19 чтений).


> Общий приём для V2-15…V2-25: создать `crates/hds-ui/src/<модуль>.rs`, вырезать указанные функции (имя функции —
> главный ориентир), в `lib.rs` добавить `mod <модуль>;` и `pub use`/`use crate::<модуль>::{…}` для всего, что
> вызывается из `route_full` или из `tests/`. `pub fn` с внешними потребителями сохраняют путь `hds_ui::<имя>` через
> `pub use`. Вспомогательные функции (`typed`, `json_ok`, `qp`, `Reply`, `ReqHeaders`) остаются в `lib.rs` как
> `pub(crate)`/`pub`; модуль берёт их через `use crate::{…}`.

#### V2-15. `llm_host.rs`: процессы резидента
* **Файлы:** создать `crates/hds-ui/src/llm_host.rs`; изменить `lib.rs`.
* **Инструкции:** перенести `llm_host_addr`, `llm_host_healthy`, `llm_host_exe`, `resident_owner_pid`, `process_alive`,
  `terminate_process` (стр. 346–447). Реэкспорты `find_exe/hds_exe/spawn_detached` и `control_reply/…` оставить в `lib.rs`.
* **Проверка:** БП [S]; `cargo test -p hds-ui`.

#### V2-16. `llm_host.rs`: фоновое задание перезапуска
* **Файлы:** `crates/hds-ui/src/llm_host.rs`, `lib.rs`.
* **Инструкции:** перенести `LlmJob`, `LLM_JOB`, `llm_job_start`, `llm_progress`, `llm_job_finish`, `llm_job_json`,
  `llm_host_restart` (стр. 571–780). `pub use llm_host::{llm_job_json, llm_host_restart};` в `lib.rs`.
* **Проверка:** БП [S]; `cargo test -p hds-ui`.

#### V2-17. `chat_model.rs`
* **Файлы:** создать `crates/hds-ui/src/chat_model.rs`; изменить `lib.rs`.
* **Инструкции:** перенести `chat_model_spec`, `chat_model_json`, `chat_model_set_json`, `iso_now` (стр. 790–1012, если
  V2-3 выполнен — `iso_now` уже тонкая обёртка) и `mod chat_model_tests` (стр. 2538–2582).
* **Проверка:** БП [S]; `cargo test -p hds-ui chat_model`; `hds_llama` встречается в `hds-ui/src` только в
  `llm_host.rs` и `chat_model.rs`.

#### V2-18. `daemons.rs`
* **Файлы:** создать `crates/hds-ui/src/daemons.rs`; изменить `lib.rs`.
* **Инструкции:** перенести блок «Демон индексации» (`watch_status`, `watch_snapshot_json`, `watch_outcome_json`,
  `watch_message_text`, `watch_json`, стр. 449–570), блок MCP (`mcp_probe_cfg`, `mcp_http_status`, `mcp_http_action`,
  стр. 1014–1178) и `cline_sync_json` (782–788).
* **Проверка:** БП [S]; `cargo test -p hds-ui`.

#### V2-19. `services.rs`
* **Файлы:** создать `crates/hds-ui/src/services.rs`; изменить `lib.rs`.
* **Инструкции:** перенести `SERVICE_ACTIONS`, `services_json_profile`, `services_json`, `services_action_json`,
  `services_action_profile`, `services_restart`, обе платформенные версии `services_restart_ui`
  (`#[cfg(windows)]` / `#[cfg(not(windows))]`) и `spawn_deferred_restart` — **вместе с их атрибутами** (стр. 1179–1360).
  `pub use` для функций, которые зовут `tests/`. Карточка «Сервисы» есть в обоих профилях — не гейтить.
* **Проверка:** БП [S]; `cargo test -p hds-ui`; `cargo check -p hds-cli --no-default-features --features server,anonymize`.

#### V2-20. `access.rs`: администрирование доступа
* **Файлы:** создать `crates/hds-ui/src/access.rs`; изменить `lib.rs`, `src/middleware/auth.rs`.
* **Инструкции:** перенести `access_now_unix`, `access_load`, `access_save`, `body_str`, `body_err`, `access_users_json`,
  `access_projects_json`, `access_user_add/del/passwd/grant`, `access_token_revoke`, `access_token_new` (стр. 2238–2537).
  `pub use access::access_token_new;` (зовёт `tests/ui_core.rs:676`). `middleware/auth.rs:123`:
  `crate::access_now_unix` → `crate::access::access_now_unix`. **Это сетевой доступ сервера:** регистрация
  `/api/access/*` в роутере и гейт `middleware::auth` не меняются — маршруты обязаны остаться в обоих профилях.
* **Проверка:** БП [S]; `cargo test -p hds-ui --test ui_core --test ui_auth`.

#### V2-21. `access.rs`: логин
* **Файлы:** `crates/hds-ui/src/access.rs`, `lib.rs`.
* **Инструкции:** перенести `ui_login` (стр. 1805–1913) без изменений; вызов в `route_full` → `access::ui_login`.
* **Проверка:** БП [S]; `cargo test -p hds-ui --test ui_auth`.

#### V2-22. `server.rs`
* **Файлы:** создать `crates/hds-ui/src/server.rs`; изменить `lib.rs`.
* **Инструкции:** перенести `run_http`, `run_http_listener`, `ConnGuard` и остатки после V2-11 (стр. ~1914–2237).
  `pub use server::{run_http, run_http_listener};` — потребитель `hds-cli` (`hds_ui::run_http`); это же тело
  обслуживает роль `ui` службы (`hds service run ui`) и сетевой доступ к веб-интерфейсу, поэтому сигнатура
  `pub fn run_http(host: &str, port: u16)` и поведение accept-цикла не меняются.
* **Проверка:** БП [S]; `cargo test -p hds-ui`; `cargo build -p hds-cli`; `cargo check -p hds-cli --no-default-features --features server,anonymize`.

#### V2-23. `router.rs`
* **Файлы:** создать `crates/hds-ui/src/router.rs`; изменить `lib.rs`.
* **Инструкции:** перенести `route`, `route_with_access`, `route_full`, `ui_strip_prefix`, `is_user_route`
  (стр. 1373–1804). `pub use router::{route, route_with_access, route_full};` — их зовут `tests/*.rs`.
  **Обязательно сохранить условную компиляцию ветвей:** вызовы `routes::agent::*` — под
  `#[cfg(all(feature = "desktop", not(feature = "server")))]`, ветки `/api/anonymize/*` — под
  `#[cfg(feature = "anonymize")]` (сейчас стр. 1515–1527, 1740–1742); порядок гейтов в `route_full`
  (CSRF → auth → маршрут) не меняется.
  Итог: `lib.rs` ≤ 500 строк.
* **Проверка:** БП [S]; `cargo test -p hds-ui` (все файлы `tests/`), включая
  `cargo test -p hds-ui --no-default-features --features server --test server_routes` (`/api/agent/*` = 404 в серверной
  сборке) и `cargo check -p hds-ui --no-default-features --features anonymize`.

#### V2-24. Конфиг один раз на запрос (часть 1)
* **Цель:** убрать `load()` из обработчиков `chat_model` и роутера.
* **Файлы:** `crates/hds-ui/src/{router,chat_model}.rs`.
* **Инструкции:** `route_full` читает `load()` один раз и передаёт `&Config` в `chat_model_json(cfg)`,
  `chat_model_set_json(cfg, file)`. Сигнатуры, которые зовут тесты (`route*`, `access_token_new`), не менять;
  поведение при нечитаемом `config.yaml` сохранить (сейчас — `unwrap_or(Config::Null)` либо отдельная ветка).
* **Проверка:** БП [S]; `cargo test -p hds-ui`.

#### V2-25. Конфиг один раз на запрос (часть 2)
* **Файлы:** `crates/hds-ui/src/{daemons,services,llm_host,router}.rs`.
* **Инструкции:** то же для `watch_*`, `mcp_http_*`, `services_*`, `llm_host_restart`. **Особый случай:**
  `mcp_http_status`/`services_json` документированы как работоспособные при нечитаемом `config.yaml` (CI, «страница
  без конфига») — сохранить это поведение (усечённый ответ вместо 500), иначе серверный UI потеряет карточку при
  битом конфиге.
* **Проверка:** БП [S]; число `\bload\(\)` в `hds-ui/src` ≤ 5 (допустимо: `router.rs`, `server.rs`,
  `access.rs::ui_login`, `middleware/auth.rs`); `cargo test -p hds-ui`.

### Фаза E — `hds-llama`
> **План уточнён по коду — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md); при расхождении с этим разделом верен детальный файл.**
> Главные поправки: бинареев **15** (3 необъявлены — нужен `git mv`); в `hds-llama-tools` **12**, не 14 (`llm_host_status` и `llm_host_facade` удаляются); ссылки на пробы есть; границы `facade.rs` уточнены (`Usage`, `unix_now`); добавлен шаг **E0** (пин путей).


#### V2-26. Пробы → `hds-llama-tools`
* **Цель:** убрать 10 проб из дефолтной сборки `-p hds-llama` и из поставки.
* **Файлы:** создать `crates/hds-llama-tools/Cargo.toml`; `git mv` в `crates/hds-llama-tools/src/bin/` файлов
  `a1_device_probe, a3_instance_probe, a7_multiinstance_probe, asr_lang_probe, audio_probe, chat_probe, diar_probe,
  gguf_dump, kv_probe, vram_budget` (`.rs`); изменить `crates/hds-llama/Cargo.toml` и корневой `Cargo.toml`.
* **Инструкции:** удалить из `hds-llama/Cargo.toml` соответствующие `[[bin]]` (остаются `llm_host`, `llm_host_facade`,
  `llm_host_plan`, `llm_host_dispatch`, `llm_host_status`). В `hds-llama-tools` — `[[bin]]` с теми же именами и
  зависимости: `hds-llama = { path = "../hds-llama" }`, `hds-diarize` (`diar_probe`, `audio_probe` его используют),
  `serde_json.workspace = true`. Бины используют только публичный API `hds_llama::…` (grep: `use crate::` отсутствует;
  если при сборке всплывёт `pub(crate)` — поднять видимость до `pub`). В doc-комментариях бинов `-p hds-llama` →
  `-p hds-llama-tools`. Крейт не добавлять в релизные команды установщиков.
* **Проверка:** БП; `cargo build -p hds-llama-tools --bins`; `cargo build -p hds-llama` собирает 5 бинарей.

#### V2-27. Вспомогательные `llm_host_*` бинари — решение
* **Цель:** убрать неиспользуемые бинари или подтвердить, что они нужны.
* **Файлы:** `crates/hds-llama/Cargo.toml`, `crates/hds-llama/src/bin/llm_host_{facade,plan,dispatch,status}.rs`.
* **Инструкции:** **проверить**: `git grep -n -E 'llm_host_(facade|plan|dispatch|status)' -- '*.ps1' '*.cmd' '*.yml' '*.py' installers tools`
  → кроме комментариев пусто. `llm_host_status` дублирует подкоманду `llm_host status` (`bin/llm_host.rs:84`) — удалить.
  `llm_host_plan`, `llm_host_dispatch`, `llm_host_facade` — перенести в `hds-llama-tools` (диагностика). Если grep
  нашёл живое использование — шаг остановить и записать в DEFECTS.
* **Проверка:** БП; `cargo build -p hds-llama` даёт только `llm_host`; `cargo build -p hds-llama-tools --bins`.

#### V2-28. `facade.rs` → каталог модулей (часть 1: чистые функции)
* **Файлы:** `git mv crates/hds-llama/src/facade.rs crates/hds-llama/src/facade/mod.rs`; создать
  `facade/route.rs`, `facade/thinking.rs`, `facade/prompt.rs`.
* **Инструкции:** `route.rs` — `PORTS`, `default_port`, `Route`, `route` (стр. 34–158); `thinking.rs` — `Thinking`,
  `split_reasoning`, `strip_think`, `thinking_for`, `reasoning_flags`, `think_markers` (160–287); `prompt.rs` —
  `ChatRequest`, `message_text`, `build_prompt`, `tool*`-функции, `parse_tool_calls`, `repair_json`,
  `build_chat_request` (289–757). В `mod.rs`: `mod …; pub use route::*; pub use thinking::*; pub use prompt::*;` —
  пути `hds_llama::facade::X` не меняются.
* **Проверка:** БП; `cargo test -p hds-llama --test facade_core --test facade_http`.

#### V2-29. `facade.rs` → каталог модулей (часть 2: ответы и сервер)
* **Файлы:** создать `facade/response.rs`, `facade/backend.rs`, `facade/server.rs`; изменить `facade/mod.rs`.
* **Инструкции:** `response.rs` — `Usage`, `*_json`, `chat_response_json*`, `chat_sse`, `validate_*` (759–1030);
  `backend.rs` — `trait Backend` + `unix_now` (1031–1131); `server.rs` — `ServerConfig`, `props_role`,
  `handle_internal`, `internal_role`, `proxy`, `handle`, `serve` (1133–1520). `mod.rs` ≤ 60 строк (docs + `pub use`).
* **Проверка:** БП; `cargo test -p hds-llama` (все 9 файлов `tests/`).

### Фаза F — `hds-cli` и `hds-app`
> **Детальный план с проверкой выполнимости по коду — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md); при расхождении с этим разделом верен детальный файл.**
> Главные находки: `agent_sync.rs` не использует `crate::` вовсе; `pub(crate) use` factories обязан стать `pub use`; входы `project add/rm` в CLI и UI расходятся (в DEFECTS, не унифицируем); внешний потребитель `hds-app::agent_service`/`agent_session` — один glob в `hds-ui`.

#### V2-30. `agent_sync` → библиотечный модуль
* **Цель:** демон зеркала доступен без CLI (UI/службы/тесты).
* **Файлы:** `git mv crates/hds-cli/src/cmd/agent_sync.rs crates/hds-app/src/agent_sync.rs`; изменить
  `crates/hds-app/src/lib.rs`, `crates/hds-cli/src/cmd/{mod,agent,agent_result}.rs`.
* **Инструкции:** **проверить**: файл не использует `crate::cmd::…` кроме `agent::{has, flag_val}`
  (`pub(crate)`, `agent.rs:119–124`) — если использует, скопировать эти две мелкие функции внутрь. Зависимости модуля
  (`hds-agent`, `hds-core`, `hds-index::watch::WatchLock`) у `hds-app` уже есть. `println!/eprintln!` и коды `i32`
  в `cmd_sync` оставить (вынос ввода-вывода — вне этого прохода). В `hds-cli/src/cmd/agent_sync.rs` оставить
  файл-реэкспорт `pub use hds_app::agent_sync::*;`, чтобы `crate::cmd::agent_sync::{cmd_sync, anonymizer_factory,
  extractor_factory}` (`agent.rs:53`, `agent_result.rs:34`) работали без правок.
* **Проверка:** БП; `cargo test -p hds-app -p hds-cli` (включая `agent_run`, `agent_acceptance`).

#### V2-31. `project_add/rm`: сверка двух реализаций
* **Цель:** убедиться, что CLI (`agent_run.rs:391/486`) и UI (`agent_service.rs:153/306`) делают одно и то же, и вынести
  общий кусок в `hds-agent`.
* **Файлы:** `crates/hds-cli/src/cmd/agent_run.rs`, `crates/hds-app/src/agent_service.rs`, `crates/hds-agent/src/projects.rs`.
* **Инструкции:** (1) выписать в тело коммита различия: валидация пути, генерация id (`next_id`), права на файл
  секретов, вызов `remove::…`/`vault_drop_project`; (2) общий кусок (создание записи проекта по `(name, path)` с выбором
  id) вынести в `hds_agent::projects::create(...)`; оба входа вызывают её, тексты сообщений каждого входа не менять.
  Если реализации расходятся по поведению — НЕ унифицировать, записать расхождение в DEFECTS и закончить шаг.
* **Проверка:** БП; `cargo test -p hds-agent -p hds-app`; `cargo test -p hds-cli --test agent_project_rm --test agent_run`.

#### V2-32. `agent_service.rs` → каталог (часть 1)
* **Файлы:** `git mv crates/hds-app/src/agent_service.rs crates/hds-app/src/agent_service/mod.rs`; создать
  `agent_service/{projects,labels}.rs`.
* **Инструкции:** `projects.rs` — `projects_json … project_rm_json`, `remove_*`, `project_item`, `registry_counts`,
  `is_project_id`, `next_id` (стр. 62–390); `labels.rs` — `labels_*`, `merge_*`, `label_key`, `rebuilt_json`,
  `agent_message_json`, `joined_or_dash` (772–1170). Общие `ok`, `err`, `body_str`, `api_err`, `Reply` остаются в
  `mod.rs` как `pub(super)`; `pub use` сохраняет внешние пути `hds_app::agent_service::X`.
* **Проверка:** БП; `cargo test -p hds-app`; `cargo test -p hds-ui --test agent_api --test agent_labels`.

#### V2-33. `agent_service.rs` → каталог (часть 2)
* **Файлы:** создать `agent_service/{results,settings}.rs`; изменить `agent_service/mod.rs`.
* **Инструкции:** `results.rs` — `state_json`, `files_json`, `pending_json`, `compare_json`, `decision_*`, `backups_json`,
  `restore/rebuild/relink/reveal`, `events_json`, `with_mirror*`, `results_err` (391–670, 1175–1640);
  `settings.rs` — блок «Настройки агента» (1641–2491, включая `SettingsRequest`). В `mod.rs` остаются `use`, `ok/err`, `pub use`.
* **Проверка:** БП; `cargo test -p hds-app`; `cargo test -p hds-ui --test agent_results --test agent_settings --test agent_chat`.

#### V2-34. `agent_session.rs` → каталог
* **Файлы:** `git mv crates/hds-app/src/agent_session.rs crates/hds-app/src/agent_session/mod.rs`; создать
  `agent_session/{turn,ask}.rs`.
* **Инструкции:** `turn.rs` — `Item`, `Turn` (стр. 76–258) и `pump_loop` (1634–1710); `ask.rs` — `AskInner`, `AskError`,
  `AskWait`, `AskState`, `UiAskUser` (259–431). `AgentApi` (432–1633) остаётся в `mod.rs`; глобал `GLOBAL`/`global()` — там же.
* **Проверка:** БП; `cargo test -p hds-app`; `cargo test -p hds-ui --test agent_chat --test agent_api`.

### Фаза G — гигиена
> **Детальный план с проверкой выполнимости по коду — [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md); при расхождении с этим разделом верен детальный файл.**
> **Исполнена и принята (08.12.2026): `file_parser` — пакет из 5 модулей (2081 → 852/646/494/159/25 строк), 91 служебный `*.md` в `docs/archive/` (корень 180 → 90), `PROJECT_MAP.md` перегенерирован (18 крейтов, 277 рёбер). Приёмка: Python 335 OK, Rust 1076/0/14, `check_readme.py` ok. Отчёт — §9 файла фазы.**
> Главные поправки: файлов к переносу **91**, а не ~150 (`RELEASE_NOTES_*` и `PLAN_*` остаются); `from .cells import *` в V2-35 не работает — нужны явные импорты; `check_readme.py` править не требуется; `ParsedContent` и `ANON_MARKER`/`PARSER_VERSION` уезжают в `models.py`; `MIGRATION_PLAN_RUST.md` остаётся в корне.

#### V2-35. `file_parser.py` → пакет (часть 1)
* **Файлы:** `git mv sidecar/hds_anonymize/file_parser.py sidecar/hds_anonymize/file_parser/__init__.py`;
  создать `file_parser/cells.py`.
* **Инструкции:** в `cells.py` — `_normalize_line … _rows_to_markdown` (стр. 36–187: ячейки, форматы чисел); в
  `__init__.py` — `from .cells import *` + явные имена, которые импортируют тесты и `handlers.py`
  (`FileParser`, `FileAssembler`, `read_anon_marker`, `image_map_for_path`, `strip_body_images`, `restore_*`, `ParsedContent`).
* **Проверка:** `python -m unittest discover sidecar/tests -v` (25 файлов `test_*.py`).

#### V2-36. `file_parser.py` → пакет (часть 2)
* **Файлы:** создать `file_parser/{docx_xml,images}.py`; изменить `__init__.py`.
* **Инструкции:** `docx_xml.py` — `_scrub_docx_metadata … _scrub_hyperlink_targets` (196–673); `images.py` —
  `_strip_*`, `_write_xlsx_image_labels`, `strip_body_images`, `image_map*`, `restore_*`, `_rewrite_zip` (1116–1745).
  `FileParser` (674–1115) и `FileAssembler` (1746–) остаются в `__init__.py`. Циклы импорта — локальными `import` внутри функций.
* **Проверка:** `python -m unittest discover sidecar/tests -v`; `from hds_anonymize.file_parser import FileParser` работает.

#### V2-37. Корень репозитория: архив служебных `*.md`
* **Файлы:** `git mv` ~150 файлов `AGENT_*`, `*_HANDOFF*`, `*_CODE_REVIEW*`, `*_STAGES.md`, `*_REPORT.md`,
  `ARCHITECTURE_REFACTOR_{HANDOFF,STEPS}_*.md` → `docs/archive/`; изменить `tools/docs/check_readme.py`.
* **Инструкции:** в корне оставить `README*.md`, `PROJECT_MAP.md`, `ARCHITECTURE_REFACTOR_{PLAN,PLAN_V2,BACKLOG,DEFECTS}.md`,
  `PLAN_*.md`, `STATUS.md`, `RELEASING.md`, `NOTICE*`, `RELEASE_NOTES_*`. Перед переносом
  `git grep -n -E '(AGENT_|HANDOFF|CODE_REVIEW)\w*\.md'` по `*.rs *.py *.ps1 *.yml *.md` — ссылки обновить (или оставить
  файл на месте, если на него ссылается код). Убедиться, что `check_readme.py` не требует эти файлы в корне.
* **Проверка:** `python tools/docs/check_readme.py`; `cargo check --workspace` (на случай `include_str!`).

#### V2-38. Обновить `PROJECT_MAP.md` и закрыть план
* **Файлы:** `PROJECT_MAP.md`, `ARCHITECTURE_REFACTOR_BACKLOG.md`.
* **Инструкции:** обновить разделы про крейты (`hds-platform`, `hds-diag`, `hds-llama-tools`, новые модули `hds-ui`,
  `hds-app`), граф зависимостей (`cargo tree`), LOC; в BACKLOG добавить «не вошедшее» (§4).
* **Проверка:** `git diff --stat` — только `.md`; пути из карты существуют (`Test-Path`).

---

## 4. Что сознательно НЕ входит в план

* `ServiceReply` как HTTP-кортеж в `hds-app` — смена на доменные типы затрагивает все `hds-ui/tests` (10 файлов) и
  `hds-mcp::agent`; отдельный проход после V2-23.
* `TypedConfig` для `auto_transcribe.*`/`transcribe.*` и миграция ~356 `dig*` — нужна отдельная схема и сверка ~80 ключей
  с `config.example.yaml`; кандидат на следующий проход.
* Разрезание `hds-core` (`service`, `queue`, `cline`), `hds-agent` (18 814 LOC), `hds-cli/src/cmd/agent.rs::cmd_init`.
* Собственный HTTP в `hds-llama/src/http.rs` (крейт сознательно не зависит от `hds-core`).
* Замена статиков (`LLM_JOB`, `ANON_JOB`, `GLOBAL`) и `ENV_LOCK`-изоляции тестов на внедряемый контекст.
* `Result<_, String>` → типизированные ошибки (29 мест).

## 5. Порядок и зависимости шагов

| Фаза | Шаги | Зависимость |
|---|---|---|
| A | V2-1 … V2-8 | независимы, кроме V2-5/6/7/8 → после V2-4; V2-17 использует V2-3 |
| B | V2-9 … V2-11 | V2-10, V2-11 → после V2-9 |
| C | V2-12 … V2-14 | последовательно |
| D | V2-15 … V2-25 | V2-22 → после V2-11; V2-24/25 → после V2-23 |
| E | V2-26 … V2-29 | V2-27 → после V2-26; V2-28 → V2-29 |
| F | V2-30 … V2-34 | V2-32 → V2-33; прочие независимы |
| G | V2-35 … V2-38 | V2-38 — последним |

Фазы A/C/E/G можно вести параллельно (непересекающиеся файлы); D — строго одним исполнителем.

## 6. Метрики приёмки прохода

```powershell
(Get-Content crates/hds-ui/src/lib.rs).Count                                   # ≤ 500 (было 2582)
cargo tree -p hds-search -e normal --prefix none | Select-String 'hds-(index|agent|anonymize|diarize)'   # пусто
cargo tree -p hds-index  -e normal --prefix none | Select-String 'hds-(agent|anonymize)'                  # пусто
git grep -n 'hds_llama' -- crates/hds-ui/src                                   # только llm_host.rs, chat_model.rs
git grep -n -E 'OpenProcess|taskkill|tasklist' -- crates                       # hds-platform, hds-llama (terminate — в платформе), mcp_http.rs::pid_image_name
(Get-ChildItem crates/hds-llama/src/bin).Count                                 # 1
cargo test --workspace; cargo test -p hds-ui --no-default-features --features server
```

## 7. Совместимость поставок: desktop и server с сетевыми клиентами

### 7.1 Что считается поставкой (по коду, на момент аудита)

| | desktop | server |
|---|---|---|
| Профиль конфига | `profile: desktop` (дефолт) | `profile: server` — state dir `%ProgramData%\hermes-disk-search` (`hds_core::config::system_state_dir`) |
| Фичи сборки | `default = ["desktop","anonymize"]` | `--no-default-features --features server,anonymize` (`installers/build_rust_release.ps1:59`) |
| Установка | `setup.ps1`, `install_macos.command` | `install_server.ps1` / `install_server.command`: роли `watch, mcp-http, ui, llm-host, transcribe` (`hds_core::service::ROLES`) как службы SCM/launchd |
| Сеть | локально (`127.0.0.1`) | `-McpHost/-McpPort` (по умолчанию `:8787`), `-UiHost/-UiPort` (`:8765`), `access.enabled` + `access.yaml` (токены, проекты, админ), `queue`/`rate_limit` (в `hds-core`) |
| Пакет | `bin\hds.exe`, `bin\hds_mcp.exe`, `bin\llm_host.exe` + сайдкары | те же три бинаря (`build_rust_release.ps1:78`) + встроенный клиентский архив (`release.yml`); клиентский пакет — только `hds.exe` (`build_client_release.ps1:70`) |

Отличия профилей в коде — ровно три места: `#[cfg(all(feature = "desktop", not(feature = "server")))]` на
`hds-ui::{agent, agent_session, routes::agent}`; `#[cfg(feature = "anonymize")]` на карточке/маршрутах
`/api/anonymize/*`; профиль-зависимая логика в `hds-core::config` (+ `profile(cfg)` в роутере). **План ни одного
из этих мест не отменяет**: шаги только переносят код между файлами.

### 7.2 Почему обе поставки сохраняются

1. Фичи `desktop`/`server`/`anonymize`, `ROLES` служб, `installers/*`, `setup.ps1`, `release.yml` планом не меняются
   (единственное касание — V2-1: **добавление** шагов CI; V2-26/27 — состав `hds-llama`, где `llm_host` остаётся).
2. Сетевой доступ идёт через `hds-mcp` (`hds mcp-http`, `:8787`) и `hds-ui` (`run_http`, `:8765`) — шаги V2-9…V2-11,
   V2-22 переносят транспорт «как есть», сохраняя сигнатуры `pub fn run_http(host, port)` /
   `run_http_listener(listener)`, которые зовёт `hds-cli` (роли служб `ui`/`mcp-http`).
3. Токены/проекты/аудит живут в `hds-core` и не перемещаются; V2-2 и V2-20 только убирают дубликаты.

### 7.3 Где поставка может пострадать — и что требует исполнитель

| Шаг | Риск | Обязательное действие |
|---|---|---|
| V2-6 | macOS: `process_alive` перестаёт быть «всегда `true`» → кнопка перезапуска `llm-host` меняет поведение | Windows-сервер не затронут; macOS проверить вручную (CI macOS нет) |
| V2-9…V2-11 | Разбор запроса: у MCP значения заголовков приводились к нижнему регистру, у UI — нет; у UI есть разбор `query`, у MCP — нет | Сохранить оба поведения: `RawRequest.query` + приведение к нижнему регистру **только** в MCP-адаптере (иначе Bearer-токен в верхнем регистре перестанет приниматься) |
| V2-14 | `hds check` (диагностика) зовут установщики (`install_macos.command:115,251`); переезд в `hds-diag` не должен менять вывод | Формат `hds check` (текст и `--json`) — побайтно прежний; проверить в обеих сборках |
| V2-19…V2-23 | Потеря `cfg`-атрибутов при разрезании `hds-ui` → в серверной сборке всплывут `/api/agent/*` или пропадёт карточка/маршруты `/api/anonymize/*`, `/api/services`, `/api/access/*` | `cargo test -p hds-ui --no-default-features --features server --test server_routes`; `cargo check` без `anonymize` и с `server,anonymize` |
| V2-24/25 | Единая загрузка конфига может превратить «деградированный ответ» в 500 при нечитаемом `config.yaml` | Сохранить текущее поведение `mcp_http_status`/`services_json` (карточка работает без конфига) |
| V2-26/27 | Из `hds-llama` уходят бинари — в поставке обязан остаться `llm_host` | После шага: `cargo build --release -p hds-llama` даёт `llm_host.exe`; `build_rust_release.ps1` собирает пакет |
| V2-30…V2-34 | `hds-app` общий для UI, MCP и CLI — его правки влияют на оба профиля | Каждый шаг: БП + `cargo check -p hds-cli --no-default-features --features server,anonymize` |

### 7.4 Приёмка профилей (после каждой фазы, затрагивающей адаптеры: A, B, D, F)

```powershell
# 1) обе сборки компилируются
cargo check -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
# 2) профильные тесты
cargo test -p hds-ui                                                   # desktop (+anonymize)
cargo test -p hds-ui --no-default-features --features server --test server_routes
# 3) маршруты/зависимости профилей
cargo tree -p hds-ui --no-default-features --features server -e normal | Select-String 'hds-anonymize'  # с ,anonymize — есть; без неё — пусто
# 4) состав поставки (после V2-26/27 и «релизных» шагов)
cargo build --release -p hds-cli -p hds-mcp -p hds-llama
Get-ChildItem 'target\release' -Filter *.exe | Where-Object Name -in 'hds.exe','hds_mcp.exe','llm_host.exe'   # все три
```

Смоук (dev-машина, правила `.cline/rules/dev-machine` разрешают запускать/останавливать процессы):

1. **desktop:** `hds check` → `hds ui` → `GET /api/services`, `/api/agent/projects` (200), `/api/anonymize/status` (200).
2. **server:** сборка `server,anonymize` → `hds ui` → `/api/agent/projects` **404**, `/api/anonymize/status` 200,
   `/api/access/users` 200 при `access.enabled: true`.
3. **сеть:** `hds mcp-http start` (host/port из конфига) → `hds user add` + `hds token new` → с другой машины запрос
   к MCP с этим Bearer-токеном; при `access.enabled: false` — доступ без токена (как сейчас).
4. **пакет:** `installers\build_rust_release.ps1 -Profile server -Version 0.0.0-test` → в `dist\...\bin` три бинаря,
   в архиве — встроенный клиентский пакет (`release.yml`).


