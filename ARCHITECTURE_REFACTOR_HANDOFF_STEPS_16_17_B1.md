# Передача: шаги 16–17 и B-1 (после шага 15)

> **Что это.** Контекст для продолжения работ в новом чате: что сделано, где
> что лежит, какие контракты держать, как проверять и что осталось.
> Родительские документы: [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md),
> [`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`](ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md)
> (план + отметки «Выполнено»), [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md),
> [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md).
>
> **Состояние:** всё в рабочем дереве, **не закоммичено** — коммит за владельцем.
> Ветка `agent-privacy-zone`, HEAD `e41a7dca` («refactor(arch): слои
> app/ui/mcp… шаги 1–15»).

---

## 1. Что изменено в дереве

| Категория | Файлы |
|---|---|
| **Новые (hds-app)** | `src/process.rs` (155), `src/index_service.rs` (787), `src/domain.rs` (26), `src/agent_service.rs` (2491), `src/agent_session.rs` (1868), `src/config_edit.rs` (629) |
| **Перенесённые (git mv)** | `hds-ui/src/{agent,agent_session,config_edit}.rs` → `hds-app/src/{agent_service,agent_session,config_edit}.rs` |
| **Фасады в hds-ui** | `src/agent.rs` (211 — SSE + реэкспорт), `src/agent_session.rs` (7), `src/config_edit.rs` (7) |
| **Правленые** | `hds-app/src/{lib,search_service,sidecar_pool}.rs`, `hds-mcp/src/tools.rs`, `hds-ui/src/{lib,transcribe,tree,routes/status}.rs`, три `Cargo.toml`, `Cargo.lock` |
| **Документы** | `ARCHITECTURE_REFACTOR_PLAN.md` (§4 метрика), `…_PLAN_STEPS_16_17.md` (новый), `…_BACKLOG.md` (B-1 сделан, B-5 частично), `…_STEPS_6_8/9/10/11/12/14/15.md` (склейка хвостов + §7) |

**EOL:** `.gitattributes` требует `*.rs|*.ps1|*.cmd eol=crlf`, `*.md|*.toml|*.lock` — через `* text=auto`
(в этом репозитории фактически CRLF). Правки редактором/`Set-Content` дают LF — после них
нормализуйте:
```powershell
$t=[IO.File]::ReadAllText($p); $n=($t -replace "`r`n","`n") -replace "`n","`r`n"
[IO.File]::WriteAllText($p,$n,(New-Object System.Text.UTF8Encoding($false)))
```

---

## 2. Что сделано

### 2.1 Шаг 16 — `IndexService` (подшаги 16.1–16.7)

* **`hds-app::process`** — `find_exe`, `hds_exe`, `spawn_detached`, `wait_file`
  (+ `daemon_alive(lock) = !lock_is_stale`), перенесены 1:1 из `hds-ui::lib`.
  `hds-ui` держит `pub(crate) use hds_app::process::{…}`, поэтому `transcribe.rs`
  и перезапуск `llm_host` не правились.
* **`hds-app::index_service`** — `IndexService`: `process_flag/running`, `start`
  (`StartOutcome::{Started,AlreadyRunning}`), `stop`, `set_paused`,
  `reindex_path` (`ReindexOutcome{path,counters}` + `ReindexError::{Db,Worker,Run}`),
  `snapshot` (`IndexSnapshot{running,heartbeat,stats}`), `project_status`
  (`ProjectStatusError::{Db,Query}`), `watch`/`watch_timeout`/`watch_status`
  (`WatchAction`, `WatchMessage`, `WatchOutcome`, `WatchSnapshot`),
  `heartbeat_running(root)`, `watch_snapshot(cfg,root,indexing)`.
  Константы: `HEARTBEAT_MAX_AGE=30`, `START_LOCK_WAIT_SECS=15`,
  `DEFAULT_STOP_WAIT_SECS=15`, `RESTART_STOP_WAIT_SECS=45`.
* **`hds-mcp/src/tools.rs`** — на сервис; удалены локальные `INDEXING`, `connect`,
  `connect_ro`, `sidecar`, `run_indexing`; прямые зависимости `hds-index` и
  `hds-extract` сняты (**W1 закрыт**).
* **`hds-ui/src/lib.rs`** — `index_action`/`index_running`/`watch_status`/`watch_json`
  на сервис (статус при нечитаемом конфиге деградирует как раньше — пустые корни);
  удалены `static INDEXING`, `sidecar()`, `run_index_bg()`, `stop_watch()`.
* **16b (W2):** `hds-app::domain` — тонкий фасад (`run_checks`, `split_base`,
  `kind_of`/`kind_of_path`, `implicit_excludes`, очередь автотранскрибации,
  `detect_speaker_slots`, `lock_is_stale`); `hds-ui` переведён на него, прямые
  `hds-index`/`hds-extract` убраны.

### 2.2 Шаг 17 — `AgentService`

* `agent.rs` → **`hds-app::agent_service`**: use case-ы вкладки (проекты, зеркало,
  состояния/файлы, pending/compare/backups, метки, настройки, решения,
  restore/rebuild/relink/reveal, rm, история, `events_json`). Ответ —
  `hds_app::agent_service::Reply = (u16, &'static str, String)` (алиас
  `ServiceReply`): tuple сохранён, чтобы не переписывать 69 мест сборки ответа.
* `agent_session.rs` → **`hds-app::agent_session`** (`AgentApi`, `Turn`, кольцо
  событий, чат, `ApiError`), без изменений.
* `config_edit.rs` → **`hds-app::config_edit`** (правка `config.yaml` из UI — это
  use case; агент звал `looks_abs`/`set_agent_values`).
* **В UI остались только транспорт и фасады:** `agent.rs` — SSE (`wants_stream`,
  `sse_frame`, `sse_state_frame`, `stream_after`, `stream_events(TcpStream,…)`,
  `SSE_*`) + `pub use hds_app::agent_service::*`; `agent_session.rs`/`config_edit.rs`
  — реэкспорт. `hds_ui::agent::gate()` и `hds_ui::agent_session::*` — публичные
  пути, на них стоят интеграционные тесты.
* `Reply` у `hds-ui` — `pub use hds_app::agent_service::ServiceReply as Reply;`.
* Зависимости: `hds-agent` у `hds-ui` переведён в **dev-dependencies** (стенды
  тестов) — **B-5 п.1 закрыт**; `hds-anonymize` остался (карточка «Анонимизация»).
  `hds-app`: `hds-agent`/`hds-anonymize` теперь используются, `serde_yaml` —
  обычная зависимость (нужен `config_edit`).

### 2.3 B-1 — CLI на `SearchService`

* `hds-app::search_service`: `LimitPolicy::{Clamp, AsIs}` + `search_with`,
  `search_in_with`, `ask_with`, `ask_in_with`. Старые методы делегируют `Clamp`
  (поведение UI/MCP не изменилось), CLI передаёт `AsIs` — `--limit 100` не обрезается.
* `hds-cli/src/cmd/search.rs`/`ask.rs`: `AppContext` + `SearchService`, соединение
  открывает сам CLI (`ctx.connect()`), чтобы сохранить разные тексты «База данных
  недоступна» и «Воркер извлечения/лемматизации». Рендер вынесен в
  `render_text`/`render_json` (+`snippet`) и закреплён юнит-тестами;
  `hds_search::search|ask` из CLI больше не вызываются.
* `hds-cli/Cargo.toml` += `hds-app`. Хелперы `support::{build_embedder,
  build_sidecar, open_conn_ro}` остались — нужны `agent`, `index`, `reindex`,
  `reindex_fts`, `watch`, `status`.

---

## 3. Текущая архитектура (карта после шагов 16–17)

```
hds-core ─┬─ hds-index ─┬─ hds-app ─┬─ hds-mcp
          │              │           ├─ hds-ui   (desktop: agent UI, server: без него)
hds-search┘              │           └─ hds-cli
hds-extract ─────────────┘
hds-agent / hds-anonymize ┘            (agent_service/agent_session/config_edit в app)
```

| Крейт | Модули слоя | Прямые доменные зависимости |
|---|---|---|
| `hds-app` | `context` 308, `search_service` 361, `index_service` 787, `process` 155, `domain` 26, `shared` 102, `sidecar_pool` 500, `agent_service` 2491, `agent_session` 1868, `config_edit` 629 | core, index, search, extract, agent, anonymize |
| `hds-ui` | `lib` 2567, `agent` 211 (SSE+фасад), `agent_session`/`config_edit` — фасады, `page`, `transcribe` 896, `anonymize` 982, `tree`, `user`, `middleware/*`, `routes/*` | **app, core, search, anonymize, llama** (`hds-agent` — только dev) |
| `hds-mcp` | `tools` 352 | **app, core, search** |
| `hds-cli` | `cmd/*`, `support` | core, index, extract, search, **app**, mcp, ui, agent, anonymize, transcribe, clip |

Правила §2.2 соблюдены: у Presentation нет прямых `hds-index`/`hds-extract`,
Application не зависит от интерфейсов.

---

## 4. Контракты и осознанные отличия

**Сохранено дословно:** тексты всех MCP-инструментов (`index_status`,
`index_status_for`, `start/stop_indexing`, `reindex_path`), JSON-ключи UI
(`/api/status`, `/api/index`, `/api/watch/daemon`), тексты сообщений демона
индексации (12 веток `WatchMessage` → `watch_message_text`), вывод и коды выхода
`hds search`/`hds ask`, ответы `/api/agent/*`, порядок CSRF → маршрут → аудит.

**Осознанные отличия (три):**
1. `start_indexing` и `index_action("start")` при **нечитаемом** `config.yaml`
   отвечают ошибкой конфигурации вместо прежнего «запущено» (раньше поток молча
   падал, а инструмент сообщал успех).
2. CLI при отсутствии Python-воркера печатает тело ошибки из `hds-app`
   («не найден интерпретатор воркера в <root>») вместо перечисления путей;
   префикс «Воркер извлечения/лемматизации:» сохранён.
3. `Reply` вкладки «Агент» — **tuple-алиас**, а не структура `{status, body}`
   (поведение идентично; в плане §5.2 была идея структуры, от неё отказались
   ради 69 мест сборки ответа и сохранения HTTP/SSE в интерфейсе).

**SSE:** `stream_events` (запись в `TcpStream`), кадры и `Accept`/`Last-Event-ID`
живут в `hds-ui::agent`; сервис отдаёт данные (`events_json`, `api.existing_turn`).

---

## 5. Проверки (последний фактический прогон)

| Команда | Результат |
|---|---|
| `cargo test -p hds-app` | **57 passed**, 1 ignored |
| `cargo test -p hds-mcp` | все наборы зелёные (10/2/3/3/4/6/6/4/7/3/3) |
| `cargo test -p hds-ui --lib` | **24 passed** (агентские юнит-тесты уехали в app) |
| `cargo test -p hds-ui --test ui_core --test ui_user --test ui_auth --test agent_api --test agent_labels --test agent_results --test agent_settings --test server_routes` | 11/6/37/5/2/8/3/6 — всё зелёное |
| `cargo test -p hds-ui --test agent_chat` | 8 passed, **1 failed = D-1** (флак; изолированный повтор проходит) |
| `cargo test -p hds-cli --lib` | **31 passed** (+5 тестов рендера поиска/RAG) |
| `cargo test -p hds-cli --test config_init` | 14 passed |
| `cargo clippy -p hds-app -p hds-mcp -p hds-ui -p hds-cli --all-targets -- -D warnings` | 0 замечаний |
| `cargo fmt --check -p hds-app -p hds-mcp -p hds-ui -p hds-cli` | чисто |
| `cargo check --workspace` | 0 |
| `cargo build -p hds-ui --no-default-features --features server` | 0 (шаг 9 жив) |
| `cargo tree -p hds-mcp --depth 1` | hds-app, core, search — прямых index/extract нет |
| `cargo tree -p hds-ui --depth 1 -e normal` | anonymize, app, core, llama, search — `hds-agent` нет |

Вертикальный smoke (не автоматизирован, стоит прогнать руками на dev-машине):
`hds ui` → вкладка «Индексация» (старт/пауза/стоп, статус «идёт»), `hds watch`
start→status→stop, `hds search "тз" --limit 5`, `GET /api/agent/projects`
(desktop 200 / чистая server-сборка 404).

---

## 6. Что осталось (открытые задачи)

| ID | Задача | Где описано | Оценка |
|---|---|---|---|
| **B-2** | Документация под единый шаблон конфига: README/README_SERVER_MULTILUSER/release-notes ещё ссылаются на удалённый `server_config.example.yaml` | BACKLOG §B-2 | 0,5–1 ч, P3 |
| **B-3** | Убрать вкладку «Агент» из `page::PAGE` при `feature = "server"` (маршрутов уже нет — 404, но HTML/JS остаётся) | BACKLOG §B-3 | 1–2 ч, P3 |
| **B-4** | Проброс фич `desktop`/`server` в `hds-cli` и установщики (`hds-cli` берёт `hds-ui` с default-фичами). **Риск:** фичи неаддитивны (`cfg(all(desktop, not(server)))`) — объединение выключит агента в desktop; smoke `GET /api/agent/projects` обязателен | BACKLOG §B-4 | 1–2 ч, P2 |
| **B-5 (остаток)** | `hds-anonymize` → `optional` в `hds-ui` **только** после решения о судьбе карточки «Анонимизация» (сейчас она компилируется всегда); `hds-agent` уже только dev-зависимость | BACKLOG §B-5 | 0,5–1 ч, P3 |
| **Шаг 6 (продолжение)** | `dig()` → `TypedConfig` по модулям: `hds-core` (новые секции `mcp_http`, `index.max_file_mb`, аксессоры) → `hds-app/context.rs` → `hds-ui/middleware/auth.rs` (с fail-closed) → `routes/status`, `lib.rs` → `tree/user` → `hds-mcp` → `hds-cli` → `transcribe.rs`. Таблица ключей — в плане §6.2 | PLAN_STEPS_16_17 §6 | 1–1,5 дня |
| **D-1** | `abort_cancels_pending_ask` — известный флак (снятый вопрос → новая итерация → `busy` не снят). Симптом и разбор — DEFECTS §D-1.1 | DEFECTS | — |

Дополнительно (не бэклог, а напоминание): в `hds-ui/src/transcribe.rs` остался
доменный код (894 LOC) — правильный следующий шаг — `TranscribeService` в `hds-app`
(§4.2 плана), но это отдельный заход.

---

## 7. Грабли, уже поймано (не повторять)

1. **Удаление строк по индексам** — одним проходом с `HashSet` (или снизу вверх с
   пересчётом). Последовательные `Drop(1623,1735)` + `Drop(36,43)` съезжают и
   портят файл; лечится `git checkout -- <file>` (файл был staged после `git mv`).
2. **`cargo tree -i hds-index`** показывает и транзитивную зависимость
   (`hds-app → hds-index`) — критерий «прямой зависимости нет» это
   `cargo tree -p X --depth 1` (+ `-e normal` для прода).
3. **`pub use` не вызывает `unused_imports`** — `#[allow(unused_imports)]` на
   реэкспортах не нужен.
4. **clippy `collapsible_str_replace`** ловит последовательные `.replace("a","")`;
   для двух символов — `.replace(['\n',' '], "")`.
5. **EOL.** Редактор/`Set-Content` пишут LF; для `*.rs/*.toml/*.md/*.lock`
   нормализуйте в CRLF (см. §1), иначе git предупреждает LF→CRLF.
6. **Публичные пути тестов.** `hds_ui::agent::gate()` и
   `hds_ui::agent_session::{AgentApi, global, install_global, MAX_TEXT}` нужны
   интеграционным тестам — поэтому в UI оставлены фасады (`pub use`), а не удаление
   модулей.
7. **Перенос больших файлов** — только `git mv` + точечные правки: переписывание
   2671 строк через редактор рвёт CRLF и историю.
8. **`hds-agent` у `hds-ui`** нужен `dev-dependencies` (стенды тестов) даже после
   переноса агента — иначе падают `agent_api/labels/results/settings`.
9. **`agent_chat`** идёт 2 минуты и содержит D-1: одиночный перезапуск теста
   отличает флак от регресса.
10. **dev-машина:** `llm_host`, `hds watch`, `hds mcp-http`, `hds ui` можно
    останавливать/перезапускать; релизные `target\release\*.exe` бывают заняты —
    собирать в другой `--target-dir`.

---

## 8. Быстрый старт проверки в новом чате

```powershell
cargo test -p hds-app
cargo test -p hds-mcp
cargo test -p hds-ui --lib --test ui_core --test ui_user --test ui_auth --test agent_api --test agent_labels --test agent_results --test agent_settings --test server_routes
cargo test -p hds-cli --lib --test config_init
cargo clippy -p hds-app -p hds-mcp -p hds-ui -p hds-cli --all-targets -- -D warnings
cargo fmt --check -p hds-app -p hds-mcp -p hds-ui -p hds-cli
cargo check --workspace
cargo build -p hds-ui --no-default-features --features server
cargo tree -p hds-mcp --depth 1 ; cargo tree -p hds-ui --depth 1 -e normal
```

---

## 9. Промт для нового чата

> Ты продолжаешь рефакторинг `hermes-disk-search` (ветка `agent-privacy-zone`,
> Windows, PowerShell). Сначала прочитай
> `ARCHITECTURE_REFACTOR_HANDOFF_STEPS_16_17_B1.md`, затем
> `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` (там план и отметки «Выполнено»),
> `ARCHITECTURE_REFACTOR_BACKLOG.md` и `ARCHITECTURE_REFACTOR_DEFECTS.md`.
>
> Сделано: шаги 16 (16.1–16.7) и 16b — индексация/демон/диагностика переехали в
> `hds-app` (`IndexService`, `process`, `domain`), из `hds-mcp` и `hds-ui` убраны
> прямые `hds-index`/`hds-extract` (W1/W2); шаг 17 — вкладка «Агент»
> (`agent_service`, `agent_session`, `config_edit`) в `hds-app`, в UI остались
> фасады и SSE; B-1 — `hds search`/`hds ask` на `hds_app::SearchService`
> (`LimitPolicy::AsIs`). Изменения **не закоммичены**.
>
> Дальше по выбору владельца: B-2 (документация конфига), B-3 (вкладка «Агент» в
> HTML серверной сборки), B-4 (фичи `desktop`/`server` в `hds-cli` и установщики —
> помнить, что фичи неаддитивны, нужен smoke `/api/agent/projects`), остаток B-5
> (`hds-anonymize` optional после решения о карточке) или продолжение шага 6
> (`dig()` → `TypedConfig`, порядок в §6.2 плана).
>
> Правила: (1) поведение и тексты ответов не менять — единственные допустимые
> отличия перечислены в §4 handoff; (2) точки правки, а не переписывание файлов;
> (3) `git mv` для переносов, CRLF по `.gitattributes`; (4) после каждого этапа —
> пакет проверок из §8 и **остановка с отчётом** (что сделано, фактические прогоны,
> что дальше); (5) боевые `PLAN_*.md` и чужие незакоммиченные правки не трогать;
> (6) `cargo tree -i` не использовать как критерий прямой зависимости.
