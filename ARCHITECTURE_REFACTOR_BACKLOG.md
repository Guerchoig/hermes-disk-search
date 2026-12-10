# Рекомендуемые доработки после плана рефакторинга

> **Что это.** Бэклог улучшений, которые **не входят** в
> [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md), но логично
> продолжают его: убирают оставшееся дублирование, доводят начатое до конца.
> Сюда же попадают находки, для которых нужен отдельный заход с проверкой
> поведения (формат вывода, контракты).
>
> **С чем не путать.** Дефекты (сломанное поведение) ведутся отдельно —
> [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md).
> Здесь — только добровольные улучшения, ничего не сломано.
>
> **Дата:** 2026-12-03 · ветка `agent-privacy-zone` · после шагов 1–5 плана;
> дополнено после шага 9 (B-3…B-5 — замечания из
> [`ARCHITECTURE_REFACTOR_STEPS_9.md`](docs/archive/ARCHITECTURE_REFACTOR_STEPS_9.md) §6);
> дополнено 2026-12-07 после фазы A плана V2 (B-6…B-9 — находки при исполнении
> [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md));
> дополнено 2026-12-07 после фазы B плана V2 (B-10…B-11 — остатки ручной сборки
> HTTP, найденные при исполнении
> [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md));
> дополнено 2026-12-07 после фазы C плана V2 (B-12…B-14 — находки при исполнении
> [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md));
> дополнено 2026-12-08 после фазы G плана V2 (B-15…B-17 — находки при исполнении
> [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md); сюда же
> вынесено «не вошло в проход V2» из §4 плана)

## Сводка

| ID | Тема | Зачем | Риск | Оценка | Приоритет |
|---|---|---|---|---|---|
| [B-1](#b-1--свести-hds-cli-search-и-hds-cli-ask-на-appsearchservice) | `hds search` / `hds ask` → `hds_app::SearchService` | закрыть третье место дублирования поиска (метрика §4 плана: «3 места → 1») | средний: текстовый вывод CLI — контракт для скриптов | 0,5–1 ч + снимки | P1 |
| [B-2](#b-2--обновить-документацию-под-единый-шаблон-конфига) | Документация: `server_config.example.yaml` больше нет | после шага 7 README/README_SERVER_MULTIUSER/release-notes ссылаются на удалённый файл и на «скопируйте example» | низкий: только текст | 0,5–1 ч | P3 |
| [B-3](#b-3--убрать-вкладку-агент-из-html-серверной-сборки) | Вкладка «Агент» в `page::PAGE` при `feature = "server"` | шаг 9 убрал маршруты и модули агента, но HTML с вкладкой и её JS остаётся в серверной сборке | средний: `page::PAGE` — публичная константа и контракт UI-тестов | 1–2 ч | P3 |
| [B-4](#b-4--проброс-фич-desktop-и-server-в-hds-cli-и-установщики) | Проброс `desktop`/`server` в `hds-cli` и установщики | `hds-cli` берёт `hds-ui` с default-фичами: серверный бинарь всё ещё тянет desktop-UI | средний: релизные установщики и `.ps1` (только ASCII) | 1–2 ч | P2 |
| [B-5](#b-5--необязательные-desktop-зависимости-hds-ui) | `hds-agent` (и позже `hds-anonymize`) — optional в `hds-ui` | без этого серверная поставка всё равно компилирует агентские крейты как транзитивные | низкий: чистый `Cargo.toml`, поведение не меняется | 0,5–1 ч | P3 |
| [B-6](#b-6--db_moveservice-завершение-процесса-через-hds_platform) | `db_move` / `service` → `hds_platform::process` | после фазы A (V2-5/V2-6) остались пятая FFI-копия `terminate` и прямой `taskkill` вне листа | средний: у `db-move` мягкое завершение (SIGTERM) — контракт освобождения БД | 1–2 ч | P3 |
| [B-7](#b-7--обёртки-models_roots) | Убрать обёртки `models_roots` | реализации две обёртки над `hds_diarize::models_roots`; критерий V2-8 «одна реализация» станет буквальным | низкий: 3 места вызова, поведение не меняется | 0,5 ч | P3 |
| [B-8](#b-8--resident_owner_pid-в-hds-ui) | `resident_owner_pid` в `hds-ui` — дубль `hds_llama::resident` | после V2-6 живость общая, но чтение pid-файла осталось скопированным | низкий: 12 строк механики; вынос в `hds-platform` расширяет зону листа | 0,5–1 ч | P3 |
| [B-9](#b-9--programdata-каталоги-моделей) | `ProgramData`-каталоги моделей в одно место | пять независимых чтений `ProgramData` для «машинного» каталога моделей — расхождение уже возможно | средний: у `hds-anonymize`/`diag` свои приоритеты поиска | 2–3 ч | P3 |
| [B-10](#b-10--write_head-для-потоковых-ответов-sse-файл) | `write_head` для потоковых ответов (SSE, файл) | после фазы B транспорт один, но status-line и заголовки для SSE и отдачи файла собираются руками | низкий: два места, оба — потоки; `write_reply_with` их не заменяет | 0,5–1 ч | P3 |
| [B-11](#b-11--сборка-запроса-в-hds_corehttp-клиент) | Сборка запроса в `hds_core::http` (клиент) | `Connection: close`/`Host`/`Content-Length` собираются строкой в единственном клиенте | низкий: один файл, поведение задаётся тестами `request_url` | 0,5–1 ч | P3 |
| [B-12](#b-12--hds-mcp-тянет-весь-домен-через-hds-app) | `hds-mcp` → `hds-app` тянет весь домен | критерий §4 V2-13 (`cargo tree -p hds-mcp` → пусто) недостижим: MCP видит `hds-index`/`hds-agent`/`hds-anonymize`/`hds-transcribe`/`hds-diarize`/`hds-extract` | средний: `hds-app` общий для UI/MCP/CLI, нужны проверки обоих профилей | 2–3 ч (или 0,25 ч — снять критерий из плана) | P2 |
| [B-13](#b-13--реэкспорт-hds_coreembed-в-hds-index-ради-тестов) | Реэкспорт `hds_core::embed` в `hds-index` | после V2-13 файл держится только ради 5 интеграционных тестов `hds-index` и старых путей `hds_index::Embedder` в `hds-app`/`hds-cli` | низкий: только пути импортов, поведение не меняется | 0,5 ч | P3 |
| [B-14](#b-14--устаревшие-doc-ссылки-после-переносов-v2-12v2-14) | Устаревшие doc-ссылки после V2-12/V2-14 | `config/schema.rs:172` ссылается на `hds_index::embed`, `hds-diag/src/transcribe.rs:210` — на `hds_llama` (из-за этого план V2 числил `hds-llama` в зависимостях `hds-diag`) | нулевой: только комментарии | 0,25 ч | P3 |
| [B-15](#b-15--ссылки-на-архивные-документы-в-замороженных-файлах) | Ссылки на `docs/archive/` в замороженных документах | V2-37 перенёс 91 файл: в `STATUS.md`, `RELEASE_NOTES_*`, `PLAN_M*` остались прежние пути | нулевой: только текст замороженных отчётов | 0,25 ч | P3 |
| [B-16](#b-16--имена-архивных-документов-в-комментариях-кода) | Имена архивных документов в комментариях кода | 18 упоминаний (`//!`/`///`, `Cargo.toml`, `.ps1`) без пути — читатель ищет файл в корне | нулевой: только комментарии | 0,5 ч | P3 |
| [B-17](#b-17--генератор-карты-счётчики-и-группировка-docsarchive) | Генератор карты: счётчики и группировка `docs/archive` | `gen_project_map.ps1` пишет `.py: 135` при 127 фактических и не группирует архив | низкий: инструмент, не поставка | 0,5–1 ч | P3 |
| [B-18](#b-18--ссылки-на-архивные-документы-в-прочих-plan_md-остаток-b-15) | Ссылки на `docs/archive/` в прочих `PLAN_*.md` | B-15 закрыл пути по списку фазы G; в остальных корневых `PLAN_*.md` голые имена остались | нулевой: только пути, тот же приём, что B-15 | 0,25 ч | P3 |

---

## B-1 — свести `hds-cli search` и `hds-cli ask` на `app::SearchService`

> **Статус: сделано.** `cmd_search`/`cmd_ask` собирают `hds_app::AppContext` +
> `SearchService` (`search_in_with`/`ask_in_with` с политикой лимита), хелперы
> `support::{build_embedder, build_sidecar, open_conn_ro}` для этих двух команд
> больше не нужны (остальные команды — `agent`, `index`, `reindex`, `watch`,
> `status` — их по-прежнему используют). Лимит CLI передаётся как есть:
> в сервис добавлен `LimitPolicy::{Clamp, AsIs}` (UI/MCP — `Clamp`, CLI — `AsIs`),
> поэтому `hds search --limit 100` не обрезается. Тексты и коды выхода прежние;
> формат вывода закреплён юнит-тестами `render_text`/`render_json` в
> `cmd/search.rs` и `cmd/ask.rs` (отдельный `tests/search_cli.rs` не понадобился —
> рендер отделён от ввода-вывода, БД и Python для него не нужны).

### B-1.1 Зачем

План (§1.2 п.3, §4) считает дублирование поиска по трём интерфейсам: UI, MCP,
CLI. Шаги 4 и 5 перевели на `SearchService` **UI** и **MCP**; осталась третья
(из исходных трёх) сборка — в CLI:

| Интерфейс | Где | Сейчас |
|---|---|---|
| UI | `crates/hds-ui/src/routes/search.rs` | `SearchService` (шаг 4) |
| MCP | `crates/hds-mcp/src/tools.rs` | `SearchService` (шаг 5) |
| **CLI** | `crates/hds-cli/src/cmd/search.rs` (69 строк) | **своя сборка**: `load` → `open_conn_ro` → `build_embedder` → `build_sidecar` → `hds_search::search` → `sidecar.shutdown()` |
| **CLI** | `crates/hds-cli/src/cmd/ask.rs` (44 строки) | то же для `hds_search::ask` |

Пока CLI собирает зависимости сам, любое изменение поведения поиска (лимиты,
фильтры, деградация ветвей, порядок ошибок) придётся вносить в четвёртое место.

### B-1.2 Что сделать

1. `crates/hds-cli/Cargo.toml` — добавить `hds-app = { path = "../hds-app" }`.
   Цикла нет: `hds-app` не зависит от `hds-cli`.
2. `crates/hds-cli/src/cmd/search.rs` — собрать сервис и вызвать его:

   ```rust
   let svc = match hds_app::search_service(None) { … };   // CLI без фильтра проектов
   let conn = match svc.ctx().connect() { … };            // читатель, db.read_only_conns
   let kinds_v = kinds.as_deref().and_then(hds_app::parse_kinds);
   let res = svc.search_in(&conn, &query, limit, kinds_v.as_deref())?;
   ```

3. `crates/hds-cli/src/cmd/ask.rs` — так же, `svc.ask_in(&conn, &question, limit)`.
4. **Печать оставить в CLI**: сервис отдаёт данные (`Vec<SearchResult>` /
   `Answer`), формат — за командой (это и есть граница слоёв).

### B-1.3 Что обязано остаться без изменений (контракт)

| Контракт | Текущее поведение | Где зафиксировано |
|---|---|---|
| Текстовый вывод `hds search` | `\n[N] <location>  (score X.XXXX)` + сниппет одной строкой ≤ 600 символов | `cmd/search.rs:62-66`, доккомментарий файла («формат вывода — как Python») |
| JSON `hds search --json` | `serde_json::to_string_pretty` массива `SearchResult::to_json()` (без `location`) | `cmd/search.rs:50-57` |
| `hds ask` | печатает `answer`; `--json` — `{answer, sources[]}` | `cmd/ask.rs:34-41` |
| Коды выхода `search` | `0` — есть выдача; `1` — пусто или ошибка конфига/БД/воркера | `cmd/search.rs:10-12,58-61` |
| Коды выхода `ask` | `0` после успешного вызова, `1` — ошибки конфига/БД/воркера | `cmd/ask.rs:7-8` |
| **Потоки вывода** | ошибка конфига — в **stderr** (`eprintln!`), ошибки БД и воркера — в **stdout** (`println!`) | `cmd/search.rs:16,23,32`, `cmd/ask.rs:11,19,28` — унаследовано от порта Python |
| `--kinds` | `a,b` с обрезкой пробелов, пустые элементы отбрасываются, `""` → без фильтра | `support::parse_kinds`; `hds_app::parse_kinds` ведёт себя так же (тест `parse_kinds_trims_and_drops_empties`) |
| Фильтр проектов | у CLI его нет (`None` — без фильтра) | `hds_search::search(..., None, ...)` |

Смешение stdout/stderr — самая скользкая часть: если унифицировать потоки
«заодно», у пользователей сломаются скрипты, которые парсят `2>/dev/null`.
Поэтому в рамках B-1 потоки **сохраняются как есть**; отдельная задача на
осознанную унификацию — не входит.

### B-1.4 Что НЕ надо трогать

* `crates/hds-cli/src/support.rs` **остаётся**: `build_embedder` используют
  `agent`, `index`, `reindex`, `watch`; `build_sidecar` — `agent`, `index`,
  `reindex`, `reindex-fts`, `watch`; `open_conn_ro` — `status`; `parse_kinds` —
  `index`. После B-1 у `search`/`ask` эти хелперы просто перестанут вызываться.
* `sidecar.shutdown()` убирается вместе со своей сборкой: CLI — одноразовый
  процесс, воркер закрывается по EOF stdin при выходе. Проверить, что после
  `hds search` не остаётся висящего `python.exe`.

### B-1.5 Риски и как их снять

| Риск | Митигация |
|---|---|
| Разъедется текстовый формат (пробелы, порядок, обрезка сниппета) | снять **golden-снимки** до и после: `hds search "запрос" > out/before.txt`, `--json > out/before.json`, затем сравнить (`tools/parity/out/` в `.gitignore`); то же для `hds ask` |
| Изменится поведение на пустой выдаче (`Ничего не найдено.`, код 1) | явный тест-снимок пустого результата (запрос, которого нет в индексе) |
| Ошибки поменяют поток/текст | снимок с несуществующим `HDS_CONFIG` (stderr `конфиг: …`) и с отсутствующей БД (stdout `База данных недоступна: …`) |
| Прямых тестов на `search`/`ask` сейчас нет | добавить `crates/hds-cli/tests/search_cli.rs`: text/JSON-формат на подготовленной БД (как `forget_status.rs` — временный каталог) |
| `SearchService` **обрезает `limit` до 30** (`hds_app::clamp_limit`), а `hds search --limit N` сейчас передаёт `N` как есть | явная политика лимита в сервисе (`LimitPolicy::{Clamp, AsIs}`) либо осознанное изменение контракта с записью в release notes; снимок `--limit 100` до/после |

### B-1.6 Критерии приёмки

```powershell
cargo test -p hds-cli          # все наборы
cargo check --workspace
cargo clippy -p hds-cli --all-targets
cargo fmt --check -p hds-cli
```
плюс сравнение golden-снимков `before`/`after` (text и JSON) для `search` и
`ask`, и проверка кодов выхода на трёх сценариях: есть выдача, пусто, ошибка.

### B-1.7 Что это даёт по метрике плана

| Метрика §4 | До плана | После шагов 1–5 | После B-1 |
|---|---|---|---|
| Дублирование поиска | 3 места | 1 место: CLI (UI и MCP уже на сервисе) | **0 своих сборок** — все три на `SearchService` |

**Приоритет: P1** (поднят с P2 после шага 15). После шага 16 `hds-app` —
единственное место use case-ов, а B-1 — последняя копия сборки поиска: без неё
метрика §4 «3 места → 1» не достигается. Конкретизация работ и риск с `limit` —
[`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`](docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md) §7.

---

## B-2 — обновить документацию под единый шаблон конфига

**Откуда.** Шаг 7 плана объединил `config.example.yaml` и
`server_config.example.yaml` в один файл с маркерами профилей и удалил второй.
Код, установщики и тесты обновлены, а **тексты** — нет.

> **Статус: сделано.** `README.md` — 8 мест переписаны под единый шаблон: §12 («файл настроек
> собирается из того же `config.example.yaml` командой `hds config init --profile server`, секции
> размечены маркерами»), §27 (шаги установки сервера), §33 (образец — один шаблон), таблица команд
> (`hds config init [--profile desktop|server] … [--template <шаблон>]`), приложение Б и таблица
> поставляемых документов. `README_SERVER_MULTIUSER.md` **руками не правился** — пересобран
> `tools/docs/build_readme.ps1` (мастер — `README.md`, CI проверяет `git diff --exit-code`);
> `installers/client_readme.md` — без изменений. `RELEASING.md` — состав архива: один шаблон.
> `PROJECT_MAP.md` пересобран: `tools/gen_project_map.ps1` перезапущен, сгенерированные блоки
> (разделы 2, 3.1, 3.2, 4 и §1.4) заменены свежими (1745 → 1909 строк); ручные разделы приведены
> к фактам — §0 (15 крейтов, 907 файлов, 154 963 файла / ~78,3 ГиБ, **0** циклов, топ-5
> God-objects), §3.1 (385 строк), §4 (98 пар модулей), §5.1 (цикл `hds-mcp` закрыт выносом
> `Scope` в `scope.rs`), §5.2 (ссылка на §4.3 + пояснение «LOC включает тесты»), §5.3 (135
> реэкспортов); блок §1.4.8 `dist` — ручной, сохранён. Попутно: в `tools/gen_project_map.ps1`
> исправлен лживый заголовок §4.3 (печатал таблицу God-objects как «Module cycles»; детект циклов
> в скрипте не реализован), в `hds-core` исправлена опечатка `PLAN_SERVER_MULTILUSER.md` (3
> ссылки) — из-за неё падал `tools/docs/check_readme.py`, теперь exit 0. Исторические
> `RELEASE_NOTES_*`, `PLAN_*`, `ARCHITECTURE_*`, handoff-документы и `STATUS.md` **не
> переписывались** (это летопись).

**Что поправить (по факту `grep server_config.example`):**

| Файл | Что сказано сейчас | Как должно быть |
|---|---|---|
| `README.md` (§12, §15, §33, §описание поставки, таблица команд) | «серверный шаблон `server_config.example.yaml`, из него `hds config init` собирает файл»; «`config.example.yaml` копируется установщиком» | один шаблон `config.example.yaml` с блоками `# === DESKTOP ONLY ===` / `# === SERVER ONLY ===`; профиль задаёт `hds config init --profile desktop|server` |
| `README_SERVER_MULTIUSER.md` | те же абзацы | то же |
| `PROJECT_MAP.md` | карта файлов | пересобрать генератором (см. §8 отчёта о шагах 1–3) |
| `RELEASE_NOTES_v0.20.6.md`, `v0.21.0`, `v0.22.0`, `v0.23.0` | состав поставки с двумя шаблонами | **не переписывать** (исторические релизы), но в новом релизе — строка «шаблон один» |
| `PLAN_*`, `*_HANDOFF*.md` | упоминания шаблона | исторические документы, не трогать |

**Критерий готовности:** `grep -r "server_config.example.yaml" README*.md`
не находит ничего (кроме исторических release-notes), а описание `hds config init`
говорит про два профиля.

**Почему не сделано в шаге 7.** Шаг менял код и установщики (они реально ломались
без этого); тексты README — отдельная редакторская работа на ~700 строк прозы,
её нельзя делать «попутно» в том же атомарном шаге.

---

## B-3 — убрать вкладку «Агент» из HTML серверной сборки

> **Статус: сделано.** `crates/hds-ui/src/page.rs` разбит на сегменты (`PAGE_HEAD`,
> `PAGE_NAV_AGENT`, `PAGE_MAIN`, `PAGE_TAB_AGENT`, `PAGE_SCRIPT`, `PAGE_AGENT_JS`,
> `PAGE_TR_HEADER`, `PAGE_SHOWTAB`, `PAGE_TAIL`), сборка — `page::page()` под тем же
> предикатом, что и маршруты шага 9:
> `AGENT_UI = cfg!(all(feature = "desktop", not(feature = "server")))`; в серверной
> сборке агентские сегменты пустые. `showTab` имеет два варианта: в серверном списке
> вкладок нет `agent` и нет вызовов `loadAgentProjects`/`agentStreamClose` (иначе
> любое переключение вкладки бросало бы `ReferenceError`). `pub const PAGE` заменён
> на `pub fn page()`: собрать прежнюю константу из сегментов без дублирования ~2 000
> строк нельзя, а `PAGE_USER`, `bind_from_config` и остальной публичный API не
> менялись. Desktop-страница **побайтово та же** — HTTP-тело `GET /` совпало со
> снимком до правки (118 474 Б, SHA-256 `3f3a9571…f11354`), серверная — 47 055 Б без
> `agtab`/`agmsg`/`loadAgentProjects`. Тесты: `page::tests::server_page_has_no_agent_tab`
> (только серверная сборка), `page_is_whole_document` (оба профиля),
> `tests/server_routes.rs` — `GET /` без разметки агента и 404 на `/api/agent/projects`.
> Замечание на будущее: rustc нормализует CRLF→LF **внутри строковых литералов**,
> поэтому снимок страницы сравнивается в LF-виде (в исходнике файл остаётся CRLF).

**Откуда.** Шаг 9 плана ([`ARCHITECTURE_REFACTOR_STEPS_9.md`](docs/archive/ARCHITECTURE_REFACTOR_STEPS_9.md) §6 п.1):
маршруты `/api/agent/*` и модули `agent`/`agent_session` теперь компилируются только
при `feature = "desktop"` без `server`, но страница `page::PAGE`
(`crates/hds-ui/src/page.rs`, одна константа-шаблон с разметкой и JS) по-прежнему
содержит вкладку «Агент» в любой сборке.

**Что сейчас.** В серверной сборке вкладка отрисовывается, а её запросы получают
404 — пользователь видит мёртвый раздел; кроме того, в поставке остаётся большой
блок JS-кода агента, который в этом профиле недостижим.

**Что сделать.**

1. Разбить шаблон на сегменты: общая часть + `PAGE_AGENT_TAB` (разметка вкладки) +
   `PAGE_AGENT_JS` (скрипт вкладки и SSE-клиент). Сборка — функцией
   `page::page()`, либо `concat!` с `cfg` на этапе компиляции.
2. В серверной сборке (предикат `cfg(all(feature = "desktop", not(feature = "server")))`
   ложен) вкладку и её JS не включать; `GET /` отдаёт страницу без `agtab`/`agmsg`.
3. `pub const PAGE` и `pub const PAGE_USER` **сохранить**: их используют тесты
   (`crates/hds-ui/tests/ui_user.rs` — `use hds_ui::{page, route_full, …}`), это
   публичный API крейта. `PAGE` остаётся desktop-вариантом страницы.

**Что обязано остаться без изменений (контракт).**

| Контракт | Проверка |
|---|---|
| desktop-страница | побайтово та же (снимок `GET /` до и после, `tools/parity/out/` в `.gitignore`) |
| `page::PAGE` / `page::PAGE_USER` | те же имена и доступность; тесты `ui_core`, `ui_user` |
| server-страница | нет вкладки «Агент»; остальные разделы (статус, диагностика, MCP, транскрибация, анонимизация) на месте |

**Риски.** `page.rs` — один огромный raw-string: разрезание легко сдвигает переводы
строк. Поэтому снимок страницы обязателен; делать отдельным заходом, чтобы diff не
смешивался с миграцией маршрутов шага 9.

**Критерии приёмки.**

```powershell
cargo build -p hds-ui --no-default-features --features server
cargo test  -p hds-ui --no-default-features --features server --test server_routes
cargo test  -p hds-ui --lib --test ui_core --test ui_user
```
плюс проверка в `tests/server_routes.rs`: `GET /` в серверной сборке не содержит
`agtab`/`agmsg`, а в desktop-сборке содержит.

**Оценка:** 1–2 ч, **P3** — после шага 9 это последний «след» desktop-поставки в
серверном бинаре, кроме зависимостей (см. B-5).

---

## B-4 — проброс фич desktop и server в `hds-cli` и установщики

> **Статус: сделано.** `crates/hds-cli/Cargo.toml`: `hds-ui` подключён с
> `default-features = false`, добавлены `[features] default = ["desktop"]`,
> `desktop = ["hds-ui/desktop"]`, `server = ["hds-ui/server"]` (имена фич совпадают с
> `hds-ui`, профиль выбирается ровно один — фичи неаддитивны).
> `installers/build_rust_release.ps1` получил `-Profile desktop|server`: серверный
> профиль собирает `hds-cli` отдельным вызовом
> (`--no-default-features --features server`), а `hds-mcp`/`hds-llama` — вторым, чтобы
> desktop-UI не попал в граф зависимостей; профиль пишется в `profile.txt` в корне
> архива. `install_server.ps1` и `install_server.command` читают `profile.txt` и
> предупреждают (не прерывая установку), если устанавливается desktop-сборка.
> Проверено: `cargo build -p hds-cli` и
> `cargo build -p hds-cli --no-default-features --features server` — обе `exit=0`;
> smoke на собранных бинарях: `GET /api/agent/projects` → **200** (desktop) и **404**
> (server), страница — с вкладкой «Агент» и без неё. Оговорка: `--no-default-features`
> без явной фичи даёт UI без профиля (поведение как у серверной сборки) — профиль
> всегда указывается намеренно, дефолт `cargo build -p hds-cli` остался desktop.

**Откуда.** Шаг 9 плана ([`ARCHITECTURE_REFACTOR_STEPS_9.md`](docs/archive/ARCHITECTURE_REFACTOR_STEPS_9.md) §6 п.2).
`crates/hds-cli/Cargo.toml` объявляет `hds-ui = { path = "../hds-ui" }` — то есть с
default-фичами (`desktop`). Критерий шага 9 проверяет сам крейт `hds-ui`; серверный
**бинарь** `hds` собирается установщиками и по-прежнему тянет desktop-UI.

**Что сделать.**

1. `crates/hds-cli/Cargo.toml`:

   ```toml
   [features]
   default = ["desktop"]
   desktop = ["hds-ui/desktop"]
   server  = ["hds-ui/server"]
   ```
   либо `hds-ui = { path = "../hds-ui", default-features = false }` + явные фичи —
   главное, чтобы выбор профиля был один и тот же в CLI и UI.
2. `installers/build_rust_release.ps1` — параметр профиля (`-Profile desktop|server`);
   для серверного: `cargo build --release -p hds-cli --no-default-features --features server`.
3. `installers/install_server.ps1` / `install_server.command` — берут серверный
   артефакт (после появления параметра); desktop-установщики не меняются.

**Что обязано остаться без изменений (контракт).**

| Контракт | Где зафиксировано |
|---|---|
| имена, флаги, коды выхода команд CLI | `crates/hds-cli/src/cmd/*` |
| вывод `hds search` / `hds ask` (текст и JSON) | этот файл, B-1 §B-1.3 |
| поведение desktop-релиза | сборка без `--features` даёт то же, что сейчас |
| `.ps1` без BOM — только ASCII | §5 `docs/archive/ARCHITECTURE_REFACTOR_HANDOFF.md` (PowerShell 5.1 читает ANSI) |

**Риски.** Установщики общие для двух профилей: неверный default (например
`default-features = false` без `features = ["desktop"]`) молча соберёт серверный
бинарь в desktop-релизе. Защита — smoke после сборки: в серверном бинаре
`GET /api/agent/projects` → 404, в desktop → не 404.

Фичи `desktop`/`server` **неаддитивны**: агентские модули и маршруты живут под
`cfg(all(feature = "desktop", not(feature = "server")))`, поэтому объединение фич
Cargo в общей сборке (явный `--features desktop,server` или транзитивное
включение `server` где-то в графе зависимостей) **выключит агента в
desktop-бинаре**. Такую сборку нельзя считать эквивалентной `desktop` —
smoke `GET /api/agent/projects` (в desktop — не 404) обязателен на обоих профилях.

**Критерии приёмки.**

```powershell
cargo build -p hds-cli --no-default-features --features server
cargo build -p hds-cli --features desktop
cargo test  -p hds-cli --test config_init
```
плюс сборка релиза обоих профилей установщиком и smoke на `/api/agent/projects`.

**Оценка:** 1–2 ч, **P2** — без этого шаг 9 даёт выигрыш только на уровне крейта,
а состав поставки остаётся прежним.

---

## B-5 — необязательные desktop-зависимости `hds-ui`

> **Статус: сделано (остаток).** Крейт `hds-anonymize` у `hds-ui` стал
> **необязательным**: `optional = true` + фича `anonymize = ["dep:hds-anonymize"]`,
> включённая в `default`. Под фичей живут модуль `hds_ui::anonymize`, маршруты
> `/api/anonymize/{ls,browse,status,run}` и `/api/config/anonymize-dirs`, а также
> сегменты страницы (`PAGE_NAV_ANON`, `PAGE_TAB_ANON`, `PAGE_ANON_JS`, ветка
> `showTab`); без фичи `/api/anonymize/*` отвечает 404, а карточки и её JS в HTML нет.
> `showTab` при этом разложен на части (`PAGE_SHOWTAB_*`), поэтому вторая условная
> вкладка не потребовала дублирования функции.
>
> **Почему фича, а не «только desktop».** `PLAN_ANONYMIZER_SIDECAR.md` описывает
> работу карточки в server-профиле (обзор каталогов, аудит `admin_op`, доступность
> путей сервисному аккаунту), поэтому привязка к `desktop` отменила бы решение
> боевого плана. Фича `anonymize` **аддитивна**: `--features server,anonymize` —
> корректная сборка, и именно её собирает `installers/build_rust_release.ps1`
> (`-Profile server`), так что поставка ведёт себя как раньше; урезанная серверная
> сборка делается без фичи.
>
> **Проверено:** `cargo tree -p hds-ui --no-default-features --features server -e
> normal` — `hds-anonymize` нет (с `,anonymize` — есть); страница сборки по
> умолчанию **побайтово та же** (118 474 Б, SHA-256 `3f3a9571…f11354`, сверка по
> HTTP); smoke на бинарях: desktop — вкладка+карточка, `/api/agent/projects` 200,
> `/api/anonymize/status` 200; `server,anonymize` — страница 47 055 симв. (как до
> B-5), агент 404, карточка 200; `server` — 33 559 симв., оба маршрута 404. Тесты
> `page_anonymize_tab_follows_feature` (оба профиля), `server_routes` (сверка с
> `cfg!(feature = "anonymize")`), `ui_core` — P5-тесты под фичей.
>
> **Остаток закрыт (решение владельца — вариант B).** `hds anon` теперь под той же
> аддитивной фичей `anonymize`: `#[cfg(feature = "anonymize")]` стоит на модуле
> `crates/hds-cli/src/cmd/anonymize.rs`, на ветке диспетчера и на строке помощи
> (`usage()` собирается из полного текста, в урезанной сборке строка вырезается).
> В урезанной сборке (`cargo build -p hds-cli --no-default-features --features server`)
> команда отвечает `anon: команда недоступна в этой сборке (нет фичи anonymize)` с
> кодом 2. Штатные поставки — desktop и `server,anonymize` (её собирает
> `build_rust_release.ps1`) — не изменились: проверено живыми бинарями трёх профилей
> (`anon_in_help` 1 / 0 / 1, `hds anon --help` → rc 0 / 2 / 0). Тесты `usage_tests`
> (в `main.rs`, два `cfg`-варианта) закрепляют обе стороны гейта; оговорка добавлена в
> README §19.4.
>
> **Уточнение к прежней формулировке (важно).** Причина зависимости `hds-cli →
> hds-anonymize` — не только `hds anon`: крейт нужен и агентской ветке —
> `cmd/agent.rs` (каталог анонимизированных копий через
> `Settings::from_config(…).output_dir_abs`) и `cmd/agent_run.rs` (`Client` для
> деанонимизации). Поэтому **сам крейт из бинаря не уходит**: чтобы убрать и его, нужно
> отдельное решение — гейтить `hds agent*` (это desktop-функциональность) под `desktop`,
> но тогда изменится уже штатная серверная поставка (в ней `hds agent` сейчас есть),
> поэтому без отдельного «да» это не делалось.

> **B-5 закрыт окончательно (решение владельца 04.12.2026 — вариант (c), B-5b не делаем).**
> Премисса «убрать крейты фичей» проверена по графу и не подтвердилась — путей в
> урезанную сборку **два**, а не один:
> * `hds-index` — `diag/agent.rs` и `diag/anonymize.rs` (вызовы в `diag/mod.rs:130,134`),
>   `[features]` у крейта нет;
> * `hds-app` — `agent_service.rs` (29 вхождений `hds_agent::`) и `agent_session.rs`
>   (14 `hds_anonymize::`); оба крейта объявлены **безусловно**, `[features]` нет.
> Плюс `hds-cli` тянет `hds-agent` **напрямую** — четырьмя командами `hds agent*`
> (41 вхождение в 5 файлах: `agent.rs`, `agent_run.rs`, `agent_sync.rs`,
> `agent_result.rs`, `anonymize.rs`).
>
> Поэтому вариант (b) в прежней формулировке («только `hds-index` под фичу») крейты из
> бинаря **не убирает**. Полный вариант — это (a) + фичи в двух крейтах: 1,5–2 дня,
> правка публичного API `hds-app` (три интерфейса: `hds-ui`, `hds-mcp`, `hds-cli`),
> матрица фич 2×2 и изменение пунктов `hds check` в урезанной сборке.
>
> Выигрыш при этом нулевой для поставок: релиз собирается как `server,anonymize`
> (`installers/build_rust_release.ps1`), а урезанная `--features server` нигде не
> поставляется. Итог: `hds-anonymize`/`hds-agent` остаются в графе `hds-cli` во всех
> профилях — **осознанно**; гейт CLI из B-5 сохранён (`hds anon` без фичи — rc 2,
> `/api/anonymize/*` — 404), переделывать его под (a) без выигрыша не будем.

**Откуда.** Шаг 9 плана ([`ARCHITECTURE_REFACTOR_STEPS_9.md`](docs/archive/ARCHITECTURE_REFACTOR_STEPS_9.md) §6 п.3):
модули `agent`/`agent_session` под cfg, а зависимости `hds-agent`/`hds-anonymize` в
`crates/hds-ui/Cargo.toml` остаются безусловными — транзитивные крейты компилируются
и в серверной сборке.

**Что сейчас (проверено по коду).**

> **Обновлено шагом 17** ([`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`](docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md) §5):
> `agent.rs`/`agent_session.rs` переехали в `hds-app`, поэтому `hds-agent` у `hds-ui`
> теперь **только dev-dependency** (стенды интеграционных тестов) — пункт 1 ниже
> закрыт. `hds-anonymize` тогда остался в проде: карточка «Анонимизация»
> компилировалась всегда.
>
> **Обновлено B-5** (см. статус выше): `hds-anonymize` сделан `optional` под фичей
> `anonymize` — карточка и её маршруты изолированы, но остаются доступными в
> server-профиле (`--features server,anonymize`).
>
> **Обновлено (TranscribeService)**: `crates/hds-ui/src/transcribe.rs` (894 LOC)
> переехал в `hds-app::transcribe_service`, в UI остался фасад — доменного кода в
> `hds-ui` больше нет ни по индексации, ни по агенту, ни по транскрибации; `dig` по
> `auto_transcribe.*` в интерфейсе закрыт (см. `docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`
> §4.2).

| Крейт | Кто использует в `hds-ui` | Условие компиляции |
|---|---|---|
| `hds-agent` | `src/agent.rs`, `src/agent_session.rs` | уже под `cfg(all(desktop, not(server)))` |
| `hds-anonymize` | `src/agent_session.rs` **и** `src/anonymize.rs` | первый под cfg, **второй — всегда** (карточка «Анонимизация», маршруты `/api/anonymize/*`) |
| `hds-extract`, `hds-index`, `hds-llama` | `lib.rs`, `transcribe.rs`, `tree.rs`, `config_edit.rs`, `status.rs` | всегда — к этому пункту не относятся |

**Что сделать.**

1. `hds-agent = { path = "../hds-agent", optional = true }`, фича
   `desktop = ["dep:hds-agent"]`.
2. `hds-anonymize` — **только после решения о судьбе карточки «Анонимизация»**: если
   она тоже desktop-only (по смыслу P5 — да), её модуль и маршруты уходят под тот же
   `cfg`, и тогда `hds-anonymize` тоже становится `optional` в `desktop`. Пока
   карточка компилируется всегда, делать крейт optional нельзя.

**Критерии приёмки.**

```powershell
cargo build -p hds-ui --no-default-features --features server
cargo build -p hds-ui --features desktop
cargo tree  -p hds-ui --no-default-features --features server -e normal | Select-String 'hds-agent'  # пусто
cargo test  -p hds-ui --lib --test ui_core --test ui_user --test ui_auth
```

**Риски.** `optional`-зависимость без `dep:`-синтаксиса создаёт одноимённую неявную
фичу (`hds-agent`) — опираться на неё нельзя: фича должна называться `desktop`,
иначе `--features server` её не выключит.

**Оценка:** 0,5–1 ч (только `hds-agent`) + отдельная задача на карточку
анонимизации, **P3**.

---

## B-6 — `db_move`/`service`: завершение процесса через `hds_platform`

**Зачем.** Фаза A плана V2 (V2-5, V2-6) свела «жив ли PID / убить процесс» в
`hds_platform::process`, но `git grep -n -E 'OpenProcess|taskkill'` показывает
ещё два исполняемых места вне листа — то есть дублирование закрыто не до конца,
а §2.2 плана V2 требует «любой процесс-хелпер — только `hds-platform::process`».

**Где.**

| Файл | Строки | Что там |
|---|---|---|
| `crates/hds-cli/src/cmd/db_move.rs` | 275–302 | own FFI `terminate`: `OpenProcess(PROCESS_TERMINATE)` + `TerminateProcess`; POSIX — `kill(SIGTERM)` |
| `crates/hds-cli/src/cmd/service.rs` | 270 | прямой `taskkill /PID … /T` для дочернего процесса службы |

**Что учесть (до правки решить по семантике).** `hds_platform::process::terminate`
— это `taskkill /T /F` / `kill -9` (жёстко, с деревом). `db_move` завершает
`watch`, держащий БД, **мягким** `SIGTERM` и дерево не убивает; `service.rs` —
`/T` **без** `/F`. Слепой перенос изменит поведение (`db-move` может не дать
watcher'у снять lock). Варианты:

1. добавить в `hds-platform` второй вход `terminate_soft(pid)` (`taskkill /T` без
   `/F`; POSIX `SIGTERM`) и звать его из обоих мест;
2. оставить как есть и записать в §2.2 плана V2 исключение — не рекомендуется,
   лист перестанет быть единственной точкой.

**Риски.** `db-move` — операция над боевой БД: тест `mcp_http_pid` её не покрывает,
нужен ручной прогон `hds db-move` при живом `hds watch`.

**Оценка:** 1–2 ч, **P3**.

---

## B-7 — обёртки `models_roots`

**Зачем.** V2-8 свёл `models_roots` к `hds_diarize::models_roots`, но по скелету
шага обёртки остались — теперь их две, и критерий §5 фазы A («`fn models_roots`
только в `hds-diarize`») не выполняется буквально.

**Где.**

| Файл | Строка | Что там |
|---|---|---|
| `crates/hds-llama/src/host/roles.rs` | 524 | `pub(super) fn models_roots() -> Vec<PathBuf>` — обёртка (оставлена намеренно, чтобы не трогать вызовы 546/583) |
| `crates/hds-index/src/autotranscribe.rs` | 655 | `fn models_roots()` — обёртка с W5 |

**Что сделать.** Удалить обе обёртки, в местах вызова звать `hds_diarize::models_roots()`
(`llama`: `default_whisper_model`, `default_diarization_model`; `index`:
`default_diarization_model`). Перед правкой проверить `grep 'models_roots'` по
тестам обоих крейтов — публичность `pub(super)` могла использоваться тестами
модуля `host::roles`.

**Риски.** Нулевые при зелёных тестах: единственное изменение — минус два
прослоя, поведение то же (это уже доказано в V2-8).

**Оценка:** 0,5 ч, **P3**. Критерий приёмки: `git grep -n 'fn models_roots' -- crates`
даёт ровно одну строку (`crates/hds-diarize/src/sortformer.rs`).

---

## B-8 — `resident_owner_pid` в `hds-ui`

**Зачем.** V2-6 свёл живость процесса (`process_alive`) к
`hds_platform::process::pid_alive`, но обёртка «pid-файл + проверка живости»
осталась скопированной: `hds-ui` держит свою копию `hds_llama::resident::owner_pid`.

**Где.**

| Файл | Строки | Что там |
|---|---|---|
| `crates/hds-ui/src/lib.rs` | 390–401 | `resident_owner_pid(path)`: 12 строк (чтение, `parse()`, `pid != 0`, `pid_alive`) |
| `crates/hds-llama/src/resident.rs` | 158–185 | эталон: `read_pid` + `owner_pid` |

**Что сделать.** Вариант (а), предпочтительный: вынести `read_pid`/`owner_pid` в
`hds_platform` (чистая механика: файл + `pid_alive`, зависимостей не требует) и
сделать обёртками оба потребителя. Вариант (б) — оставить копию и записать
обоснование в комментарии: `hds-ui` не должен зависеть от `hds-llama` (§2.2
разрешает `hds-ui → hds-llama` только в `src/llm_host.rs` и `src/chat_model.rs`),
поэтому «просто позвать `hds_llama::resident`» нельзя.

**Риски.** В варианте (а) `hds-platform` получит файловые операции — границы листа
расширяются; это решение владельца (сейчас там только `paths` и `process`).

**Оценка:** 0,5–1 ч, **P3**.

---

## B-9 — `ProgramData`-каталоги моделей

**Зачем.** «Машинный» каталог `%ProgramData%\hermes-disk-search\models` собирается
независимо в пяти местах. После фазы A `system_state_dir` живёт в
`hds_platform::paths`, а эта его производная — ещё нет: расхождение порядка
поиска моделей возможно и не будет поймано ни одним тестом (кроме
`state_dir_parity`, который проверяет только `system_state_dir`).

**Где (чтения `ProgramData` в коде, не в комментариях).**

| Файл | Строка |
|---|---|
| `crates/hds-core/src/tools.rs` | 56 |
| `crates/hds-diarize/src/sortformer.rs` | 186 (`models_roots` — эталон) |
| `crates/hds-index/src/diag/transcribe.rs` | 511 |
| `crates/hds-llama/src/diar.rs` | 436 |
| `crates/hds-anonymize/src/settings.rs` | 42–100 (`machine_models_dir` и приоритет) |

**Что сделать.** `hds_platform::paths::{machine_models_dir, models_roots}` (только
`std`: `var_os("ProgramData")`, `STATE_DIR_NAME`, `/Library/Application Support`);
`hds_diarize::models_roots` становится обёрткой над платформой; `hds-core/tools.rs`,
`hds-index/diag/transcribe.rs`, `hds-llama/diar.rs`, `hds-anonymize/settings.rs`
зовут её. Порядок поиска и состав кандидатов не менять — только источник.

**Риски.** Средние: у `hds-anonymize` и `diag` свои приоритеты (venv, engine dir,
`HDS_MODELS_DIR`) — трогаем **только** каталог моделей; контракты держат
`hds-anonymize/tests/settings.rs:177` и `hds-cli/tests/install_server_parity.rs:306`.

**Оценка:** 2–3 ч, **P3**.

---

## B-10 — `write_head` для потоковых ответов (SSE, файл)

**Зачем.** Фаза B свела обычный HTTP-ответ в `hds_core::http_server::write_reply_with`, но два
ответа **потоковые** — через него они не проходят: у каждого свой набор заголовков и запись
кусками. Status-line и заголовки собираются строками в двух местах, поэтому расхождение
(например, забыть `X-Accel-Buffering: no` или `Content-Disposition`) ловится только живым
браузером/клиентом.

**Где.**

| Файл | Строки | Что там |
|---|---|---|
| `crates/hds-ui/src/agent.rs` | 73–84 (`let head` — 76) | `stream_events`: `HTTP/1.1 200 OK` + `text/event-stream; charset=utf-8`, `Cache-Control: no-cache`, `Connection: close`, `X-Accel-Buffering: no`, затем `retry:` и поток событий |
| `crates/hds-mcp/src/http.rs` | 458–495 (`let mut head` — 474) | `serve_file_bytes`: `HTTP/1.1 200 OK` + `Content-Type`, `Content-Length`, опционально `Content-Disposition: attachment`, затем файл блоками по 64 КБ |

**Что сделать.** `hds_core::http_server::write_head<W: std::io::Write>(w: &mut W, (status, ctype): (u16, &str), extra: &[(&str, String)]) -> std::io::Result<()>`
— только status-line и заголовки, без тела и без автоматического `Content-Length`
(его добавляет вызывающий, если он нужен). `write_reply_with` выражается через `write_head`
плюс тело. Наборы заголовков и их порядок не меняются.

**Не входит.** Тестовые фейк-серверы, которые пишут ответы руками намеренно:
`crates/hds-core/src/http.rs` (тест `request_url_posts_json_and_parses_reply`, стр. 318–323),
`crates/hds-anonymize/src/lease.rs` (тест `acquire`, стр. 166), `hds-mcp/tests/*`,
`hds-ui/tests/*` — их не трогаем.

**Риски.** Низкие: два места, оба покрыты тестами (`agent_chat`/`agent_labels` — SSE,
`client_package` — отдача файла). Ошибка направления записи видна сразу: поток перестанет
доходить до клиента.

**Оценка:** 0,5–1 ч, **P3**. Критерий: `git grep -n 'Connection: close' -- crates/hds-ui/src crates/hds-mcp/src`
не находит ручных сборок ответа (кроме комментариев); `cargo test -p hds-ui -p hds-mcp` зелёный.

---



## B-11 — Сборка запроса в `hds_core::http` (клиент)

**Зачем.** Серверный транспорт после фазы B один (`hds_core::http_server`), а клиентский
собирает запрос строкой: `Host`, произвольные заголовки, `Content-Length`, `Connection: close`.
Сейчас клиент единственный (пробы `hds mcp-http` уже ходят через `hds_core::http` — отдельного
дубля нет), но запись головы повторяет серверную логику и разъедется, как только появится
второй клиент.

**Где.**

| Файл | Строки | Что там |
|---|---|---|
| `crates/hds-core/src/http.rs` | 154–164 (в `request_stream`, зовут `request` 34 и `request_url` 105) | `{method} {path} HTTP/1.1`, `Host: {host}:{port}`, заголовки, `Content-Length`, `Connection: close`, тело |

**Что сделать.** `hds_core::http_server::write_request_head<W: std::io::Write>(w: &mut W, method: &str, path: &str, host: &str, headers: &[(&str, &str)], body_len: Option<usize>) -> std::io::Result<()>`
(дженерик по `Write` — в TLS-ветке пишут не в `TcpStream`, а в `tls_stream`), и `request_stream`
зовёт его. Крейт остаётся без новых зависимостей; заголовки и их порядок — как сейчас.

**Риски.** Средние: клиент обслуживает `chat.provider: remote` и `hds check`; контракт держат
тест `request_url_posts_json_and_parses_reply` и живые проверки remote-провайдера. Порядок
`Host` → пользовательские заголовки → `Content-Length` → `Connection` менять нельзя.

**Оценка:** 0,5–1 ч, **P3**. Критерий: в `crates/hds-core/src/http.rs` не остаётся
`format!("... HTTP/1.1")` в прод-коде (в тестовых фейках — остаётся).

---

## B-12 — `hds-mcp` тянет весь домен через `hds-app`

**Зачем.** Фаза C разорвала `hds-search → hds-index` (V2-13), но потребитель поиска
`hds-mcp` всё равно видит весь слой 3: в его зависимостях есть `hds-app`
(`crates/hds-mcp/Cargo.toml:16`), а `hds-app` берёт `hds-index`, `hds-search`,
`hds-extract`, `hds-agent`, `hds-anonymize`, и через `hds-index` — `hds-transcribe`,
`hds-diarize`, `hds-clip`. Из-за этого критерий приёмки §4 V2-13
(`cargo tree -p hds-mcp … | Select-String 'hds-(agent|anonymize|diarize|transcribe|extract)'`
→ пусто) недостижим ни на одном шаге фазы C: он выполняется только по `hds-search`,
а по `hds-mcp` — нет.

**Где.**

| Файл | Строки | Что там |
|---|---|---|
| `crates/hds-mcp/Cargo.toml` | 16 | `hds-app = { path = "../hds-app" }` — единственный путь к домену |
| `crates/hds-app/Cargo.toml` | 15–26 | `hds-core`, `hds-index`, `hds-diag`, `hds-search`, `hds-extract`, `hds-agent`, `hds-anonymize` |

**Что сделать.** Один из двух вариантов — решение за владельцем:

1. расщепить `hds-app` на «поиск/статус/диагностика» (нужно MCP) и
   «индексация/агент/транскрибация» (нужно UI и CLI) — тогда `hds-mcp` перестаёт
   видеть индексный слой транзитивно;
2. оставить как есть и записать в §2.2 плана V2 явное исключение: слою 5 разрешается
   транзитивно тянуть весь слой 3–3b через `hds-app`, а критерий по `hds-mcp` из §4
   V2-13 снять (иначе следующая фаза снова упрётся в невыполнимую проверку).

**Риски.** Средние: `hds-app` общий для UI, MCP и CLI, правка влияет на обе поставки —
каждый шаг требует `cargo check -p hds-cli`,
`cargo check -p hds-cli --no-default-features --features server,anonymize` и
`cargo test -p hds-ui --no-default-features --features server --test server_routes`.

**Оценка:** 2–3 ч для варианта 1, 0,25 ч для варианта 2 (только текст плана), **P2**.

---

## B-13 — реэкспорт `hds_core::embed` в `hds-index` держится ради тестов

> **Статус: сделано.** `crates/hds-index/src/embed.rs` удалён (файл был одной строкой
> `pub use hds_core::embed::*;`), вместе с ним ушли `pub mod embed;` и
> `pub use embed::{vector_blob, Embedder};` в `crates/hds-index/src/lib.rs`. Потребителей
> оказалось **тринадцать**, а не пять (бэклог называл только тесты `hds-index`):
> внутренние `crate::embed::` в `pipeline.rs`, `transcribe.rs` (плюс doc-строка),
> `watch.rs`; 5 тестов `hds-index`; 2 теста `hds-search` (`hds-index` там —
> dev-зависимость, V2-13); прод-код `hds-app/src/context.rs`, `hds-cli/src/support.rs`,
> `hds-cli/src/cmd/clip_index.rs`. Все переведены на путь модуля-источника
> `hds_core::embed::{Embedder, vector_blob, split_base}`; `Cargo.toml` не менялись
> (`hds-core` и так обычная зависимость этих крейтов). `Sidecar`/`Lemmatizer`/`Extractor`
> остались в `hds-index::sidecar` — это реализации, а не порты. Поведение не менялось:
> прогон `hds-index`/`hds-search`/`hds-app`/`hds-cli` — 285 passed / 0 failed,
> `cargo check --workspace --all-targets` и `clippy -D warnings` — чисто,
> `check_readme.py` — `[ok]` (372 файла: на один `.rs` меньше). Остаток:
> `PROJECT_MAP.md` §2 всё ещё перечисляет удалённый файл — карта перегенерируется
> отдельным docs-шагом (вопрос владельцу в `G2_PLAN.md` §8 п. 2).

**Зачем.** После V2-12/V2-13 `crates/hds-index/src/embed.rs` — одна строка
`pub use hds_core::embed::*;`. Прод-потребителей у прежнего пути нет: `hds-search`
переключён на `hds_core` (V2-13), а `hds-app`/`hds-cli` берут `Embedder` из
`hds_index` только потому, что там он исторически и лежал. Реэкспорт остался из-за
интеграционных тестов самого `hds-index`, то есть файл живёт ради тестов.

**Где.** `crates/hds-index/src/embed.rs` (весь файл, 5 строк),
`crates/hds-index/src/lib.rs:36` (`pub use embed::{vector_blob, Embedder};`),
тесты: `tests/pipeline_core.rs:14`, `tests/pipeline_incremental.rs:16`,
`tests/pipeline_parity.rs:21`, `tests/watch_core.rs:10`, `tests/watch_live.rs:19`
(`use hds_index::embed::Embedder;`).

**Что сделать.** Заменить в тестах `hds_index::embed::Embedder` на
`hds_core::embed::Embedder`; удалить `crates/hds-index/src/embed.rs` и строку
`pub use embed::{vector_blob, Embedder};`; заодно проверить `hds-app`/`hds-cli`
(`support.rs:15` — `use hds_index::{Embedder, Sidecar};`) и сократить путь до
`hds_core` там, где `Sidecar` не нужен. `Sidecar`/`Lemmatizer`/`Extractor` остаются:
они — реализации, а не порты.

**Риски.** Низкие: только пути импортов, поведение не меняется.

**Оценка:** 0,5 ч, **P3**. Критерий: `git grep -n 'hds_index::embed'` и
`git grep -n 'pub use embed' -- crates/hds-index` пусты; `cargo test -p hds-index
-p hds-search -p hds-app -p hds-cli` зелёный.

---

## B-14 — устаревшие doc-ссылки после переносов V2-12/V2-14

> **Статус: сделано.** В `crates/hds-core/src/config/schema.rs:172` путь
> `hds_index::embed::DEFAULT_BATCH` заменён на `hds_core::embed::DEFAULT_BATCH` (константа
> переехала туда ещё в V2-12). В `crates/hds-diag/src/transcribe.rs:210` из комментария убран
> путь `hds_llama::diar::Backend::parse` (крейта `hds-llama` в зависимостях `hds-diag` нет и не
> нужно) — оставлен смысл «разбор backend-строки в `llama`-слое». Проверено: `git grep 'hds_index' -- crates/hds-core` и `git grep 'hds_llama' -- crates/hds-diag` пусты; поведение и тексты не менялись.

**Зачем.** Два комментария ссылаются на пути, которых после фазы C больше нет:
читатель идёт по ссылке и не находит символ. Одна из этих ссылок уже стоила работы —
из-за упоминания `hds_llama` в `diag/transcribe.rs` план V2 числил `hds-llama` в
зависимостях `hds-diag`, хотя обращений к крейту нет (проверено `git grep`: единственное
совпадение — этот комментарий).

**Где.**

| Файл | Строка | Сейчас | После переноса |
|---|---|---|---|
| `crates/hds-core/src/config/schema.rs` | 172 | `hds_index::embed::DEFAULT_BATCH` | правильно — `hds_core::embed::DEFAULT_BATCH` (V2-12) |
| `crates/hds-diag/src/transcribe.rs` | 210 | «как `hds_llama::diar::Backend::parse`» | крейта в зависимостях `hds-diag` нет и не нужно — переформулировать без пути |

**Что сделать.** Поправить текст комментариев (в `schema.rs` — путь, в `transcribe.rs` —
убрать путь крейта, оставив смысл «разбор backend-строки как в `llama`-слое»).

**Риски.** Нулевые: только `//!`/`///`, код не меняется.

**Оценка:** 0,25 ч, **P3**. Критерий: `git grep -n 'hds_index::embed' -- crates/hds-core`
и `git grep -n 'hds_llama' -- crates/hds-diag` пусты.

---

## Не вошло в проход V2 (§4 плана)

Зафиксировано при закрытии фаз A–G ([`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §4).
Решения не меняются — это очередь на следующий проход.

1. **`ServiceReply` как HTTP-кортеж в `hds-app`.** Замена на доменные типы затрагивает 10 файлов
   `hds-ui/tests` и `hds-mcp::agent`.
2. **`TypedConfig` для `auto_transcribe.*` / `transcribe.*`** и миграция ~356 вызовов `dig*`: нужна
   отдельная схема и сверка ~80 ключей с `config.example.yaml`.
3. **Разрезание `hds-core`** (`service` 1046 LOC, `queue`, `cline`), `hds-agent` (18 909 LOC),
   `hds-cli/src/cmd/agent.rs::cmd_init`.
4. **Собственный HTTP в `hds-llama/src/http.rs`** — крейт сознательно не зависит от `hds-core`.
5. **Замена статиков** (`LLM_JOB`, `ANON_JOB`, `GLOBAL`) и `ENV_LOCK`-изоляции тестов внедряемым контекстом.
6. **`Result<_, String>` → типизированные ошибки** (29 мест).

---

## B-15 — ссылки на архивные документы в замороженных файлах

> **Статус: сделано (решение владельца 08.12.2026 — точечные правки путей разрешены).** В 17
> замороженных документах (`STATUS.md`, `RELEASE_NOTES_0.25.0/0.26.0/0.27.0.md`,
> `PLAN_M1…M9`, `PLAN_SERVER_MULTIUSER.md`, `PLAN_DIARIZATION_NEMOTRON.md`,
> `PLAN_DIARIZATION_NEMOTRON_FIXES.md`, `PLAN_TRANSCRIBE_SERVICE.md`) ссылки `X.md` → `docs/archive/X.md`
> заменены **только пути, содержание не менялось** — **80 строк, 17 файлов** (оценка «≈34 строки» из
> фазы G была заниженной: часть имён повторяется, часть ссылок в таблицах). Правило замены: имена из
> `docs/archive/` с границами слова; пути уже существующие (`tools/parity/…`, `engine-patch/…`,
> `PLAN_*.md`, `README.md` и т.п.) не тронуты. Программная сверка после правки: 0 неправильно
> префиксованных, 0 несуществующих `docs/archive/…`. Файлы были и остались LF в blob (автоконвертация
> git `core.autocrlf=true` не изменила дифф: ровно 80 вставок/удалений). Упоминания архивных имён
> в прочих `PLAN_*.md` (не вошедших в список фазы G: `PLAN_PYTHON_SIDECAR_TRANSCRIBE.md`,
> `PLAN_AGENT_PRIVACY_ZONE.md` и др.) — остаток, предложен как **B-18**.

**Зачем.** V2-37 перенёс 91 служебный документ в `docs/archive/`; имена не менялись, но пути в
замороженных документах указывают в корень — читатель идёт по ссылке и не находит файл.

**Где.** `STATUS.md` (13 имён), `RELEASE_NOTES_0.25.0/0.26.0/0.27.0.md` (4), `PLAN_M1…M9`,
`PLAN_SERVER_MULTIUSER.md`, `PLAN_DIARIZATION_NEMOTRON*.md`, `PLAN_TRANSCRIBE_SERVICE.md` (17 имён).
Перечень — §9 отчёта фазы G.

**Что сделать.** Пока действует правило «замороженные документы не переписываются» — ничего: индекс
архива объясняет, где искать. Если владелец разрешит точечные правки — заменить `X.md` →
`docs/archive/X.md` в перечисленных файлах, содержание не трогать.

**Оценка:** 0,25 ч, **P3**.

---

## B-16 — имена архивных документов в комментариях кода

> **Статус: сделано.** В 18 упоминаниях архивных документов в коде дописан префикс `docs/archive/`.
> Уточнение к бэклогу: `*.rs` — **14**, а не 12 (список — `G2_PLAN.md` §10.2): 14 `.rs` + 3 `Cargo.toml`
> (`hds-app`, `hds-mcp`, `hds-ui`) + 1 `.ps1` (`installers/install_agent_sync_task.ps1`, остался
> ASCII-only). Все — комментарии (`//!`/`///`/`#`); функциональных ссылок (`include_str!`/`env!`) нет.
> Осталось вне предмета: 4 упоминания в `tools/parity/AGENT_RAG_K1.md` — это документ стенда, не код.

**Зачем.** В коде 18 ссылок на архивные документы (`//!`/`///` в 12 `*.rs`, 3 `Cargo.toml`, 1 `.ps1`) —
все без пути, только имя (`AGENT_A4_STAGES.md`, `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`,
`DIARIZATION_NEMOTRON_HANDOFF.md`, `M4_CODE_REVIEW.md`, …).

**Что сделать (по желанию).** Оставить как есть (решение фазы G) или дописать `docs/archive/` в путь.
Функциональных ссылок нет: `include_str!`/`env!` на `*.md` отсутствуют, поведение не зависит.

**Оценка:** 0,5 ч, **P3**.

---

## B-17 — генератор карты: счётчики и группировка `docs/archive`

> **Статус: сделано.** `tools/gen_project_map.ps1`: счётчики в хвосте `tree.md` теперь считаются от
> **полной гистограммы `git ls-files`** (`[System.IO.Path]::GetExtension` по всем 951 файлам), а не от
> отфильтрованных массивов раскладки; печатаются бакеты `.rs/.py/.ts/.ps1/.cmd/.sh/.command/.md`
> + `other`, сумма равна общему числу файлов. Причины прежних расхождений устранены: `.py: 135` было
> 127 `.py` + 8 `.ts` (оба клались в `$pys`), `scripts: 55` — только `.ps1`+`.cmd`, а `.sh`/`.command`
> (13 файлов) вообще не попадали в `$textExt`. В `$groups` добавлено правило `^docs[\\/]archive[\\/]`
> (92 документа; раньше строка в `PROJECT_MAP.md` была добавлена вручную и при регенерации исчезала).
> Подпись прогресса `py=` → `py+ts=`; правки ASCII-only, без BOM. Проверено прогоном в `%TEMP%`:
> хвост `tree.md` совпадает с `git ls-files` по каждому расширению (на `HEAD` после G2: 951 всего,
> `.rs` 334 — минус `embed.rs` из B-13, `.md` 208 — плюс `G2_PLAN.md`). `PROJECT_MAP.md` в шаге не
> перегенерирован — отдельный docs-шаг (вопрос владельцу, `G2_PLAN.md` §8 п. 2).

**Зачем.** `tools/gen_project_map.ps1` печатает в хвосте `tree.md` `Files scanned: 950; .rs: 335,
.py: 135, scripts: 55, .md: 206`, тогда как `git ls-files` даёт `.py` **127**, скриптов **68**
(`.ps1` 50, `.cmd` 5, `.sh`/`.command` 13). Бакеты по расширениям расходятся с §0 карты; группировка
документации не знает про `docs/archive/` (строка добавлена в карту вручную шагом V2-38).

**Что сделать.** Считать бакеты от `[System.IO.Path]::GetExtension` по списку `git ls-files`, добавить
правило `^docs/archive/`, сверить шапку скрипта (5 выходных файлов вместо 3 — уже поправлена).

**Оценка:** 0,5–1 ч, **P3**. Критерий: хвост `tree.md` совпадает с `git ls-files` по каждому расширению.

---

## B-18 — ссылки на архивные документы в прочих `PLAN_*.md` (остаток B-15)

**Зачем.** B-15 (разрешён владельцем) правил пути в замороженных документах **по списку фазы G**
(`STATUS.md`, `RELEASE_NOTES_0.25–0.27`, `PLAN_M1…M9`, `PLAN_SERVER_MULTIUSER`,
`PLAN_DIARIZATION_NEMOTRON{,_FIXES}`, `PLAN_TRANSCRIBE_SERVICE`). Сухой прогон показал, что голые
имена архивных документов остались и в **прочих** корневых `PLAN_*.md` вне этого списка
(например, `PLAN_PYTHON_SIDECAR_TRANSCRIBE.md`, `PLAN_AGENT_PRIVACY_ZONE.md`, `PLAN_AUTO_TRANSCRIBE.md`
и др.) — та же проблема, что закрыл B-15.

**Что сделать.** Тем же правилом, что B-15 (`%TEMP%\b15_fix.py`, границы слова, только пути):
прогнать по всем корневым `PLAN_*.md` **вне** списка B-15 и заменить `X.md` → `docs/archive/X.md`.
Сверка: повторный dry-run → 0 кандидатов; все `docs/archive/…` существуют; `check_readme.py` — `[ok]`.

**Риски.** Нулевые: только пути, те же приёмы, что в B-15.

**Оценка:** 0,25 ч, **P3**.

---

## Связанные записи (не дублируются здесь)

* **Фаза B плана V2** ([`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md)):
  остатки ручной сборки HTTP, найденные при исполнении — **B-10** (потоковые ответы: SSE и файл)
  и **B-11** (клиент). Проверено и в бэклог **не** вошло: `hds-cli/src/cmd/mcp_http.rs` уже
  ходит через `hds_core::http` (отдельного клиента в пробах нет), `hds-llama/src/http.rs` —
  свой клиент+сервер, вынесен из плана (§4).
* **Фаза C плана V2** ([`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md)):
  находки при исполнении — **B-12** (транзитивный домен у `hds-mcp` и невыполнимый
  критерий §4 V2-13), **B-13** (реэкспорт `hds_core::embed` в `hds-index` держится ради
  тестов), **B-14** (устаревшие doc-ссылки). Проверено и в бэклог **не** вошло:
  `hds_clip` в `hds-index` — это домен индексации картинок (`pipeline.rs:523,545`), не дубль;
  `hds-diag` действительно требует `directories` (`crates/hds-diag/src/transcribe.rs:46`,
  `BaseDirs`) — расхождение с §2 п.1-2 файла фазы, но крейт уже в
  `[workspace.dependencies]`, новых внешних зависимостей нет; `crate::`-обращений в
  бывшем `diag` было **11**, а не 9 — в таблице §4 п.3 пропущено
  `use crate::{pipeline, walk};` (`transcribe.rs:17`).
* **Фаза A плана V2** ([`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md)):
  находки при исполнении — **B-6…B-9**; флейк `hds-core::queue::tests::grant_order`
  вынесен в дефекты — **D-2** в
  [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md).
  Сознательно не вошли отдельными записями: `crates/hds-llama/src/engine_dir.rs:13`
  (`ENGINE_DIR_PARTS` с `OpenResearchTools` — это каталог движка, не `models_roots`;
  сверить при фазе E, где меняется состав `hds-llama`) и
  `crates/hds-app/src/process.rs:11` (собственный слой «чужие процессы»: разобрать
  в фазе D, иначе рядом с `hds-platform` появится третий путь).
* **Замечания шага 9** ([`ARCHITECTURE_REFACTOR_STEPS_9.md`](docs/archive/ARCHITECTURE_REFACTOR_STEPS_9.md) §6,
  там же — проверки шага): вкладка «Агент» в HTML серверной сборки — **B-3**,
  проброс фич `desktop`/`server` в `hds-cli` и установщики — **B-4**,
  `optional`-зависимости desktop-части `hds-ui` — **B-5**.
* **D-1** в [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md) —
  флакующая гонка `abort`/`busy` в агентской ветке. Исправление потребует
  аккуратного захода (поведение остановки агента + детерминизация теста) и
  сюда не входит.
* **Наблюдения из отчёта о шагах 1–3** (§8):
  пересборка `PROJECT_MAP.md` (`tools/gen_project_map.ps1`),
  решение по неиспользуемым пока зависимостям `hds-agent` / `hds-anonymize`
  в `hds-app` (добавлены по §3 «Шаг 2» под шаги 12–13).
