# Карта проекта hermes-disk-search — после архитектурного рефакторинга

> **Что это.** То же, что [`PROJECT_MAP.md`](PROJECT_MAP.md), но снятое **после**
> выполнения [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md)
> (шаги 1–15): дерево файлов и модулей, публичные интерфейсы, схемы БД,
> API-контракты и граф зависимостей с проверкой слоёв §2.2 плана.
>
> **Как получено.** Разделы 3, 4.1, 4.2, 5.4 сгенерированы
> `tools/gen_project_map.ps1` (доккомментарии файлов, `pub`-объявления,
> `use crate::`/`use super::`, `[dependencies]` из `Cargo.toml`). Отличие от
> штатного прогона: список файлов берётся как
> `git ls-files --cached --others --exclude-standard`, иначе в карту не попали бы
> **незакоммиченные** результаты рефакторинга (`hds-app`, `mirror/`, `config/`,
> `diag/`, `host/`, `results/`, `routes/`, `middleware/`). Прочие разделы
> написаны по коду вручную.
>
> **Границы.** Только то, что лежит в рабочем дереве и не в `.gitignore`
> (портативные `sidecar\node`, `sidecar\python`, `target`, `.venv`,
> `tools/parity/out` исключены). Python-API — по диспетчерам воркеров,
> TypeScript-воркер агента — по протоколу.
>
> **Предыдущая карта.** [`PROJECT_MAP.md`](PROJECT_MAP.md) описывает состояние
> **до** рефакторинга и оставлена как есть (исторический срез). Числа портативных
> рантаймов (141 690 файлов, ~96,6 ГБ) не пересчитывались — см. §1.4.

---

## 0. Краткая сводка (после рефакторинга)

| Показатель | Значение |
|---|---|
| Языки | Rust (ядро, CLI, UI, MCP, движок), Python (sidecar-воркеры), TypeScript (воркер агента), PowerShell (установка/обслуживание) |
| Крейтов Rust | **15** (`crates/*`): 14 библиотечных (включая новый `hds-app`) + `hds-cli` (бинарь) |
| Файлов в рабочем дереве | **897**: `.rs` **302**, `.py`/`.ts` **131**, скриптов **55**, `.md` **192** (счёт включает и эту карту) |
| Бинари | `hds.exe` (`hds-cli`), `hds_mcp.exe`, `llm_host.exe` (`hds-llama`) |
| Циклов в модульном графе | **0** (было 1: `hds-mcp::server ↔ hds-mcp::schema`) |
| God-object из шагов 4 и 10–14 | **6 разрезаны** (`diag`, `host`, `results`, `mirror`, `config` + `hds-mcp`); `hds-ui::lib` **3093 → 2640** — вынесены `routes/`, `middleware/`, маршруты агента, но файл остаётся > 1500 (см. §6.2) |
| Файлов > 1500 LOC | **6**: `hds-ui::agent` 2672, `hds-ui::lib` 2640, `hds-agent::mirror/mod` 1952 (1225 — тесты), `hds-ui::agent_session` 1869, `hds-index::autotranscribe` 1575, `hds-llama::facade` 1521 — подробно §6.2 |
| Модульных рёбер (`use crate::`/`use super::`) | **239** уникальных (было 174) |
| Реэкспортов `pub use` | **114** (было 97) |
| Слоёв по §2.2 плана | 4: presentation (`hds-ui`, `hds-mcp`, `hds-cli`), application (`hds-app`), domain (`hds-core`, `hds-index`, `hds-search`, `hds-agent`, …), infrastructure (`hds-extract`, `hds-llama`, `hds-clip`, `hds-ort`, …) |
| Состояние | `index.db`, `data/anonymize.db`, `data/agent/registry/<P>.db`, `data/access.yaml`, `data/agent/{projects,secrets}.json` — без изменений |

**Что появилось:** крейт `crates/hds-app` (`AppContext`, `SearchService`,
`sidecar_pool`, `shared`), модули `hds-mcp::scope`, `hds-ui::routes/*`,
`hds-ui::middleware/*`, каталоги `hds-agent::mirror/`, `hds-agent::results/`,
`hds-core::config/`, `hds-index::diag/`, `hds-llama::{config,host}/`.

---

## 1. Обзор: процессы, порты, файлы состояния

### 1.1 Процессы

| Процесс | Порт/транспорт | Роль | Код |
|---|---|---|---|
| `hds ui` | `127.0.0.1:8765` (HTTP) | страница управления: настройки, индексация, анонимизация, транскрибация, вкладка «Агент» | `crates/hds-ui` (`routes/`, `middleware/`, `lib.rs`) |
| `hds mcp-http` | `127.0.0.1:8787`, `/mcp` и `/mcp/agent/<P>` | MCP-сервер для ассистентов (Cline/Hermes), проектный маршрут агента | `crates/hds-mcp` (`server.rs`, `schema.rs`, `scope.rs`, `tools.rs`) |
| `llm_host` | `8010` чат (+ фасад), `8011` эмбеддинги, `8012` реранк, `/internal/*` | резидент: роли LLM/ASR/диаризации, диспетчер VRAM, аренда GPU для анонимизации | `crates/hds-llama/src/bin/llm_host*.rs` |
| `hds watch` | без порта (файлы `watch.lock`, `index.stop`) | демон слежения и дозаписи индекса | `crates/hds-index/src/watch.rs` |
| `hds agent sync --all` | без порта (`<P>\agent-state\sync.lock`) | демон-зеркало «папка проекта ↔ workspace» | `crates/hds-cli/src/cmd/agent_sync.rs`, `crates/hds-agent/src/mirror/` |
| `hds transcribe-watch` | `transcribe.lock`, `transcribe.stop` | конвейер «входящие → расшифровка» | `crates/hds-index/src/autotranscribe.rs` |
| sidecar-воркеры | stdio, JSON-RPC 2.0 NDJSON | извлечение текста, анонимизация, транскрибация | `sidecar/hds_extract`, `sidecar/hds_anonymize`, `sidecar/hds_transcribe` |
| Node-воркер агента | stdio, NDJSON | ядро `@cline/sdk` внутри анонимной зоны | `sidecar/hds_agent` |

**Новое после рефакторинга:** воркеры извлечения/лемматизации больше не
запускаются «на запрос» — их держит пул процесса (`hds-app::sidecar_pool`:
до 4 процессов, простаивающих — до 2, `acquire`/`release` + RAII
`PooledSidecar`). Idle-timeout 60 с (`hds-index::Sidecar`) и остановка по EOF
stdin сохранены.

### 1.2 Файлы состояния

| Файл | Что внутри | Владелец |
|---|---|---|
| `config.yaml` | все настройки (секции `index`, `anonymize`, `agent`, `transcribe`, `auto_transcribe`, `llm_server`, `gpu`, …) | человек/UI; шаблон рендерится `hds config init --profile desktop\|server` |
| `index.db` (`db_path`) | `files`, `chunks`, FTS5, `chunks_vec`, `images_vec`, `meta` | `hds-index` |
| `data/anonymize.db` | база меток v2 (сущности, метки проектов) | Python-воркер `hds_anonymize` (только он) |
| `data/agent/registry/<P>.db` | реестр артефактов проекта «оригинал ↔ образ» | `hds-agent::registry_db` |
| `data/agent/projects.json` | реестр проектов зоны (`id`, `name`, `path`, провайдер, модель) | `hds-agent::projects` |
| `data/agent/secrets.json` | ключи провайдеров, `mcp.servers`, токены `/mcp/agent/<P>` | `hds-agent::secrets`, `hds-mcp::agent` |
| `data/access.yaml` | пользователи и токены (server-профиль, `access.enabled`) | `hds-core::access` |
| `data/auto-transcribe-queue.jsonl`, `data/auto-transcribe/` | очередь и состояние конвейера расшифровки | `hds-index::autotranscribe` |
| `data/mcp-queue.json` | статистика очереди тяжёлых RAG | `hds-core::queue` |

### 1.3 Кто с кем говорит

```text
Cline / Hermes ──MCP(HTTP)──► hds mcp-http :8787 ──► hds-mcp::tools ──► hds_app::SearchService
                                      │                                   │
                                      │                                   └─► index.db (read-only) + пул sidecar
                                      └─ /mcp/agent/<P> (проектный токен, Scope)
браузер ──HTTP──► hds ui :8765 ──► routes/{search,status,agent} ──► hds_app::SearchService / hds-agent
                    │
                    ├── stdio ──► hds_anonymize (Python: NER, база меток, office)
                    ├── stdio ──► hds_agent (Node: @cline/sdk) ──HTTPS──► провайдер модели
                    │                                       └─ MCP: tavily, 1c-buddy, disk-search
                    └── HTTP ──► llm_host :8010/:8011/:8012 (чат, эмбеддинги, реранк, аренда GPU)
hds watch / agent sync / transcribe-watch ──► index.db, workspace/, llm_host /internal/transcribe
```

Ключевая разница с картой «до»: у MCP и UI **один** путь к поиску — через
`hds-app` (`SearchService` → `AppContext` → пул sidecar), а не три собственные
сборки (третья, CLI, осталась — долг `B-1`).

### 1.4 Портативные рантаймы и каталоги вне git

Не пересчитывались: числа и состав — из [`PROJECT_MAP.md`](PROJECT_MAP.md) §1.4
(`sidecar\node` 1985 файлов / 100,8 МБ, `sidecar\python` 6799 / 250,6 МБ,
`sidecar\venv-anonymize` 24 725 / 3,4 ГБ, `sidecar\venv-transcribe` 42 832 /
7,7 ГБ, `models` 989 МБ, `data` 452 МБ, `dist` 785 МБ, `target` ~74 ГБ,
`tools\parity\out` ~7 ГБ; всего 141 690 файлов, ~96,6 ГБ).

---

## 2. Слои и правила зависимостей (проверка §2.2 плана)

### 2.1 Крейт → слой

| Слой | Крейты | Что здесь живёт | Что запрещено |
|---|---|---|---|
| **Presentation** | `hds-ui`, `hds-mcp`, `hds-cli` | HTTP-роутер и страницы, MCP-транспорт и схемы инструментов, CLI-команды | зависеть от `hds-ui`/`hds-mcp`/`hds-cli` друг друга; тянуть `hds-index`/`hds-search`/`hds-agent` **новым** кодом |
| **Application** | `hds-app` (**новый**) | `AppContext` (конфиг, путь БД, эмбеддинги, пул sidecar), `SearchService` (поиск/RAG), `shared` (процессный кэш контекста), `sidecar_pool` | зависеть от `hds-ui`, `hds-mcp`, `hds-cli` |
| **Domain** | `hds-core`, `hds-index`, `hds-search`, `hds-agent` | конфиг/БД/доступ, конвейер индексации, гибридный поиск, анонимная зона агента | зависеть от application/presentation |
| **Infrastructure** | `hds-extract`, `hds-anonymize`, `hds-transcribe`, `hds-llama`, `hds-clip`, `hds-ort`, `hds-diarize` | клиенты sidecar-воркеров, движок LLM, ONNX/CLIP, диаризация (зависит только от `hds-ort`) | всё внутреннее, кроме `hds-core` |

### 2.2 Фактическая проверка правил

| Правило §2.2 | Факт (из `Cargo.toml`, §5.1) | Вердикт |
|---|---|---|
| `hds-app` не зависит от `hds-ui`/`hds-mcp`/`hds-cli` | зависимости `hds-app`: `hds-agent, hds-anonymize, hds-core, hds-extract, hds-index, hds-search` | ✅ |
| Presentation может использовать `hds-app` | `hds-mcp → hds-app` ✅, `hds-ui → hds-app` ✅, `hds-cli →` **нет** (`hds-cli` собирает поиск сам — долг `B-1`) | ⚠️ частично |
| Presentation не тянет domain **новым** кодом | UI/MCP по-прежнему компилируют `hds-index`/`hds-search`/`hds-agent` (существующие импорты — долг, не расширялись); новый код поиска идёт через `hds-app` | ⚠️ долг |
| `hds-core` не зависит ни от чего внутреннего | `hds-core: -` | ✅ |
| Нет циклов в модульном графе | §5.3: **0** (было 1) | ✅ |
| Профиль — архитектурная граница | агентские модули/маршруты `hds-ui` под `cfg(all(feature = "desktop", not(feature = "server")))`; в server-сборке `/api/agent/*` **отсутствуют** (не 403) | ✅ |

### 2.3 Что сделано по шагам 1–15 (факт и критерий)

| Шаг | Итог | Критерий (прогон) |
|---|---|---|
| 1 | `hds-mcp::Scope` вынесен в `scope.rs` — цикл разорван | `cargo test -p hds-mcp` |
| 2 | крейт `hds-app`: `AppContext` + процессный кэш | `cargo check -p hds-app` |
| 3 | `SearchService`: поиск/RAG, `parse_kinds`, `clamp_limit`, `format_results`, `lag_note` | `cargo test -p hds-app` |
| 4 | `hds-ui` — тонкий слой: `routes/{mod,search,status}.rs` | `cargo test -p hds-ui` |
| 5 | `hds-mcp` — тонкие инструменты над `hds-app` | `cargo test -p hds-mcp` |
| 6 | `hds-core::config/{mod,schema,desktop,server}.rs`, `TypedConfig`; `dig()` сохранён | `cargo test -p hds-core` |
| 7 | единый `config.example.yaml` + `hds config init --profile desktop\|server` | `cargo test -p hds-cli config_init` |
| 8 | `hds-ui::middleware/{auth,csrf}.rs`; гейты — одна точка | `cargo test -p hds-ui ui_auth` |
| 9 | features `desktop`/`server`; `routes/agent.rs`; агент вне server-сборки | `cargo build -p hds-ui --features desktop/server` |
| 10 | `hds-index::diag` 4789 → `diag/{mod,index,gpu,transcribe,anonymize,agent}.rs` (макс. 1239) | `cargo test -p hds-index diag` |
| 11 | `hds-llama::host` 4299 → `host/{mod,roles,facade,lifecycle}.rs` (макс. 1440) | `cargo test -p hds-llama host` |
| 12 | `hds-agent::results` 3106 → `results/{mod,decide,backup,journal}.rs` (макс. 1492) | `cargo test -p hds-agent results` |
| 13 | `hds-agent::mirror` 3024 → `mirror/{mod,forward,reverse,registry}.rs` (прод 726 + тесты 1225) | `cargo test -p hds-agent mirror` |
| 14 | `hds-llama::config` 1827 → `config/{mod,chat,roles,gpu,whisper}.rs` (макс. 572) | `cargo test -p hds-llama config` |
| 15 | `hds-app::sidecar_pool` — пул воркеров, RAII `PooledSidecar` | `cargo test -p hds-app` |

Отчёты по шагам: `ARCHITECTURE_REFACTOR_STEPS_{1_3,4_5,6_8,9,…,15}.md`;
решения и грабли — `ARCHITECTURE_REFACTOR_HANDOFF*.md`.

---

## 3. Дерево файлов и модулей

> Сгенерировано `tools/gen_project_map.ps1` по рабочему дереву (tracked +
> untracked). Колонки: `LOC` — строки файла, `pub` — число `pub`-объявлений,
> `Purpose` — первый абзац доккомментария. `LOC` генератора может отличаться от
> подсчёта редактора на ±1 (файл делится по `\n`), в ручных разделах числа —
> по `(Get-Content …).Count`. Оговорка генератора: спайки `tools/parity/**` он
> группирует как «crates/parity» — это не крейт.


### crates/hds-agent - 18846 lines, 32 files

Анонимная зона агента — фаза A3 (`PLAN_AGENT_PRIVACY_ZONE.md` §5.3, §5.5, §5.6).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-agent\src\deanon.rs` | 586 | 9 | Деанонимизация событий агента (TR-5.3). |
| `crates\hds-agent\src\env.rs` | 214 | 4 | Окружение дочернего процесса Node (TR-3.2, D15). |
| `crates\hds-agent\src\factory.rs` | 79 | 2 | Ленивые фабрики воркеров (A4.2 → A5.1): Python поднимается только тогда, когда он реально нужен, и переиспользуется между проходами. |
| `crates\hds-agent\src\filter.rs` | 887 | 18 | Словарный фильтр исходящего (TR-6.1…6.7). |
| `crates\hds-agent\src\gateway.rs` | 1112 | 31 | Шлюз реплик и событий — посредник между `hds` и Node-воркером (`PLAN_AGENT_PRIVACY_ZONE.md` §4.3, TR-5.1…TR-5.3, TR-6.4, TR-6.6). |
| `crates\hds-agent\src\history.rs` | 324 | 10 | «Очистить историю» (TR-6.6): переписать сохранённые файлы сессии SDK через словарь фильтра (значения → метки) с бэкапом. |
| `crates\hds-agent\src\labels.rs` | 303 | 11 | Панель «Метки проекта» (A5.5, TR-2.6): метки, где встречаются, склейки. |
| `crates\hds-agent\src\lib.rs` | 62 | 31 | Анонимная зона агента — фаза A3 (`PLAN_AGENT_PRIVACY_ZONE.md` §5.3, §5.5, §5.6). |
| `crates\hds-agent\src\mcp.rs` | 345 | 7 | `<P>\agent-config\.cline\data\settings\cline_mcp_settings.json` (TR-3.6). |
| `crates\hds-agent\src\mirror\forward.rs` | 622 | 4 | Прямой путь зеркала: папка проекта → workspace анонимной зоны (A4.2). |
| `crates\hds-agent\src\mirror\mod.rs` | 1952 | 28 | Зеркало проекта: папка проекта ↔ `<P>\workspace` (TR-7.1/TR-7.3, A4.2/A4.3). |
| `crates\hds-agent\src\mirror\registry.rs` | 86 | 3 | Адаптер реестра: связь записи `ArtifactRegistry` с раскладкой хранения. |
| `crates\hds-agent\src\mirror\reverse.rs` | 460 | 0 | Обратный путь зеркала: workspace анонимной зоны → папка проекта (A4.3). |
| `crates\hds-agent\src\paths.rs` | 266 | 6 | Матрица опасных путей (TR-3.4, TR-3.10 а). |
| `crates\hds-agent\src\projects.rs` | 290 | 15 | Реестр проектов анонимной зоны — `data\agent\projects.json` (TR-8.1). |
| `crates\hds-agent\src\protocol.rs` | 403 | 15 | NDJSON-протокол §4.3 между Rust-стороной (`hds`) и Node-воркером `sidecar/hds_agent/dist/worker.mjs`. |
| `crates\hds-agent\src\registry.rs` | 728 | 18 | Реестр живых процессов агента — жизненный цикл проекта (TR-3.9, В-16). |
| `crates\hds-agent\src\registry_db.rs` | 887 | 33 | Реестр артефактов зеркала — `data\agent\registry\<P>.db` (TR-7.2, фаза A4). |
| `crates\hds-agent\src\remove.rs` | 789 | 7 | A6.5 — удаление проекта из анонимной зоны (`hds agent project rm`, кнопка «Удалить…» во вкладке «Агент»). |
| `crates\hds-agent\src\results\backup.rs` | 689 | 7 | Копии прежних версий, откат, «Пересоздать образ» и relink. |
| `crates\hds-agent\src\results\decide.rs` | 694 | 11 | Решения по вариантам агента: «Принять», «Отклонить» и три исхода конфликта. |
| `crates\hds-agent\src\results\journal.rs` | 305 | 14 | Очередь сообщений агенту и журнал решений. |
| `crates\hds-agent\src\results\mod.rs` | 1493 | 17 | Результаты агентской работы: решения, копии и журнал. |
| `crates\hds-agent\src\rules.rs` | 121 | 5 | Правила агента (TR-3.8, TR-3.8a): `privacy.md` и `1c-domain.md`. |
| `crates\hds-agent\src\run.rs` | 664 | 24 | План хода агента: реестр проектов, секреты, каталоги, окружение процесса, MCP, словарь исходящего и клиент анонимизации (A5.2). |
| `crates\hds-agent\src\secrets.rs` | 833 | 27 | `data\agent\secrets.json` — единственное место, где живут ключи провайдеров, MCP и токены проекта (TR-8.3, TR-3.3, TR-3.6). |
| `crates\hds-agent\src\settings.rs` | 468 | 21 | Секция `agent:` конфига (TR-8.3) и производные пути проекта. |
| `crates\hds-agent\src\validator.rs` | 1126 | 17 | Валидатор результата агента (TR-7.8, A4.5). |
| `crates\hds-agent\src\worker.rs` | 597 | 17 | Процесс Node-воркера `sidecar/hds_agent/dist/worker.mjs` и двусторонний NDJSON-транспорт §4.3. |
| `crates\hds-agent\tests\gateway_worker.rs` | 636 | 0 | A3.2 — Rust ↔ **настоящий** Node-воркер (`sidecar/hds_agent/dist/worker.mjs`). |
| `crates\hds-agent\tests\lifecycle_worker.rs` | 705 | 0 | A3.4 — жизненный цикл (TR-3.9) на **настоящем** `dist/worker.mjs` с mock-провайдером. |
| `crates\hds-agent\tests\refresh.rs` | 120 | 0 | TR-6.5: снимок vault пересобирается по `vault_rev` перед каждым запросом. |

### crates/hds-anonymize - 2736 lines, 9 files

`hds-anonymize` — типизированный клиент Python-воркера анонимизации (`PLAN_ANONYMIZER_SIDECAR.md` §2.3).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-anonymize\src\client.rs` | 723 | 45 | Клиент воркера `sidecar/hds_anonymize/worker.py`. |
| `crates\hds-anonymize\src\error.rs` | 108 | 7 | Машинные коды ошибок воркера (`kind`, §3) и их тексты для UI/CLI. |
| `crates\hds-anonymize\src\folder.rs` | 59 | 1 | Пофайловый обход папки: только верхний уровень, форматы — из `hello.formats` (§2.4/§3). Прогресс и ошибки — пофайлово. |
| `crates\hds-anonymize\src\lease.rs` | 223 | 8 | P3 (§2.2): lease-клиент GPU-аренды у `llm_host`. |
| `crates\hds-anonymize\src\lib.rs` | 37 | 12 | `hds-anonymize` — типизированный клиент Python-воркера анонимизации (`PLAN_ANONYMIZER_SIDECAR.md` §2.3). |
| `crates\hds-anonymize\src\protocol.rs` | 684 | 39 | Доменные типы протокола анонимизации (§3 плана) и разбор ответов воркера. |
| `crates\hds-anonymize\src\settings.rs` | 350 | 13 | Чтение `anonymize.*` (§2.6) → аргументы воркера. |
| `crates\hds-anonymize\tests\client.rs` | 305 | 0 | Тест клиента на mock-воркере (stdlib-only) — изолирует транспорт, типизацию ответов и пропуск progress-нотификаций от реального Python. |
| `crates\hds-anonymize\tests\settings.rs` | 247 | 0 | Настройки `anonymize.*` → аргументы воркера (§2.6): дефолты, notices, абсолютные пути, профиль. |

### crates/hds-app - 1239 lines, 5 files

`hds-app` — прикладной слой (use cases) между интерфейсами и доменом (`ARCHITECTURE_REFACTOR_PLAN.md` §2.1).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-app\src\context.rs` | 309 | 13 | Единый контекст приложения: конфиг, БД, эмбеддинги и sidecar-воркер. |
| `crates\hds-app\src\lib.rs` | 30 | 8 | `hds-app` — прикладной слой (use cases) между интерфейсами и доменом (`ARCHITECTURE_REFACTOR_PLAN.md` §2.1). |
| `crates\hds-app\src\search_service.rs` | 300 | 13 | `SearchService` — единая логика поиска и RAG (`ARCHITECTURE_REFACTOR_PLAN.md` §2.3, паттерн 1). |
| `crates\hds-app\src\shared.rs` | 103 | 4 | Процессный контекст приложения: один `AppContext` на процесс. |
| `crates\hds-app\src\sidecar_pool.rs` | 497 | 15 | Пул общих sidecar-воркеров: переиспользование Python-процесса между запросами. |

### crates/hds-cli - 15288 lines, 49 files

`hds-cli` — CLI ядра индексации (`MIGRATION_PLAN_RUST.md` §2.4, §3.3; задача B7).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-cli\src\cmd\agent.rs` | 735 | 2 | `hds agent` — служебные команды анонимной зоны (фаза A2). |
| `crates\hds-cli\src\cmd\agent_result.rs` | 381 | 1 | `hds agent result` — решения по вариантам агента (TR-7.6, A4.4) и эксплуатационные операции A6.4. |
| `crates\hds-cli\src\cmd\agent_run.rs` | 811 | 6 | `hds agent project add|list`, `hds agent run` и `hds agent history clear` — точка входа анонимной зоны в CLI (A3.3, A5.2). |
| `crates\hds-cli\src\cmd\agent_sync.rs` | 1771 | 31 | `hds agent sync` — демон двустороннего зеркала папки проекта и `<P>\workspace` (фаза A4, TR-7.1…7.9). |
| `crates\hds-cli\src\cmd\anonymize.rs` | 804 | 2 | `hds anon` — отладочные команды анонимизации без UI (PLAN_ANONYMIZER_SIDECAR.md §2.4). |
| `crates\hds-cli\src\cmd\ask.rs` | 44 | 1 | `hds ask` — порт `hds/cli.py::cmd_ask`: RAG-ответ по локальным файлам (поиск + чат-роль). |
| `crates\hds-cli\src\cmd\auth.rs` | 549 | 3 | Команды управления доступом (M1 T5, `PLAN_M1_ACCESS_PROJECTS.md` §4): `hds user add|list|del|passwd|grant|revoke`, `hds token list|new|revoke`, |
| `crates\hds-cli\src\cmd\check.rs` | 89 | 1 | `hds check` — печать проверок окружения и итог (порт `hds/diag.py::run_checks`). |
| `crates\hds-cli\src\cmd\cline_sync.rs` | 103 | 1 | `hds cline-sync` — привести настройки Cline в соответствие с `config.yaml`: окна контекста моделей, MCP-сервер disk-search, правило и скилл. |
| `crates\hds-cli\src\cmd\clip_index.rs` | 68 | 1 | `hds clip-index` — порт `hds/cli.py::cmd_clip_index`: дозаполнение CLIP-векторов проиндексированных картинок (ONNX Runtime, §7 плана). |
| `crates\hds-cli\src\cmd\config.rs` | 645 | 14 | `hds config init` — единственный генератор `config.yaml` (desktop и server). |
| `crates\hds-cli\src\cmd\db_move.rs` | 330 | 4 | `hds db-move` — порт `hds/dbops.py::move_db`: остановить watcher/index, сделать консистентную копию БД, сверить счётчики, **текстово** поправить |
| `crates\hds-cli\src\cmd\forget.rs` | 47 | 3 | `hds forget <path>` — порт `hds/cli.py::cmd_forget` (`db.remove_path`). |
| `crates\hds-cli\src\cmd\index.rs` | 85 | 2 | `hds index` — порт `hds/cli.py::cmd_index` (обёртка над `pipeline::run_index`). |
| `crates\hds-cli\src\cmd\mcp.rs` | 22 | 1 | `hds mcp` — MCP-сервер (порт `python -m hds.mcp_server`). |
| `crates\hds-cli\src\cmd\mcp_http.rs` | 430 | 1 | `hds mcp-http` — менеджер streamable-http MCP-сервера (порт `hds/mcp_http.py`): ОДИН инстанс на машину. `check | start | stop | status | restart | run`. |
| `crates\hds-cli\src\cmd\mod.rs` | 31 | 27 | Подкоманды CLI. Каждая — тонкий порт соответствующей функции `hds/cli.py` (или `hds/dbops.py`/`hds/diag.py`); общие помощники — в [`crate::support`]. |
| `crates\hds-cli\src\cmd\reindex.rs` | 52 | 1 | `hds reindex <path>` — порт `hds/cli.py::cmd_reindex` (`pipeline::reindex_path`: файл или дерево, `force = !--no-force`). |
| `crates\hds-cli\src\cmd\reindex_fts.rs` | 173 | 2 | `hds reindex-fts` — порт `hds/cli.py::cmd_reindex_fts`: перестроить `chunks_fts` из `chunks.text` (лемматизация через воркер, `busy_timeout=600000`) и поставить |
| `crates\hds-cli\src\cmd\search.rs` | 69 | 1 | `hds search` — порт `hds/cli.py::cmd_search`: гибридный поиск (FTS+vec+CLIP). |
| `crates\hds-cli\src\cmd\service.rs` | 336 | 4 | `hds service` — службы Windows (SCM) и LaunchDaemon-хостинг macOS (M2 T4, `PLAN_M2_SERVER_PROFILE.md` §3.4). |
| `crates\hds-cli\src\cmd\status.rs` | 91 | 3 | `hds status` — порт `hds/cli.py::cmd_status` (`db::stats` теми же полями). |
| `crates\hds-cli\src\cmd\stop.rs` | 68 | 2 | `hds stop` — порт `hds/cli.py::cmd_stop`: создать `<root>/index.stop` (файл-сигнал аккуратной остановки индексации). |
| `crates\hds-cli\src\cmd\transcribe.rs` | 203 | 4 | `hds transcribe-watch` / `hds transcribe-once` / `hds transcribe-stop` — конвейер автотранскрибации (`PLAN_AUTO_TRANSCRIBE` §4, вариант A: демон — |
| `crates\hds-cli\src\cmd\transcribe_check.rs` | 849 | 5 | `hds transcribe-check` (alias `whisper-check`) — проверка стека транскрибации. |
| `crates\hds-cli\src\cmd\ui.rs` | 31 | 1 | `hds ui` — минимальный веб-интерфейс (статус/поиск/ask/индексация). |
| `crates\hds-cli\src\cmd\watch.rs` | 46 | 1 | `hds watch` — порт `hds/cli.py::cmd_watch`: наблюдатель ФС (B5, `run_watch`). |
| `crates\hds-cli\src\cmd\whisper_check.rs` | 10 | 1 | Устаревшее имя `hds whisper-check` — алиас `transcribe-check` (P1). |
| `crates\hds-cli\src\lib.rs` | 18 | 2 | `hds-cli` — CLI ядра индексации (`MIGRATION_PLAN_RUST.md` §2.4, §3.3; задача B7). |
| `crates\hds-cli\src\main.rs` | 282 | 0 | `hds` — бинарь CLI ядра (задача B7). Свой разбор argv (`clap` недоступен offline). |
| `crates\hds-cli\src\support.rs` | 109 | 10 | Общие помощники CLI: конфиг/БД, адресация ролей фасада, резолвинг `shared:<role>`, поиск бинарей в `PATH`, формат даты. |
| `crates\hds-cli\tests\agent_acceptance.rs` | 895 | 0 | A3.6 — приёмка A3 (e2e, mock-провайдер): агент читает образ через `office_read`, ищет через `disk-search` (живой `hds mcp --http`, маршрут |
| `crates\hds-cli\tests\agent_init.rs` | 231 | 0 | `hds agent init` / `hds agent token` (TR-4.2, TR-4.3): сброс индекса и токен проекта. Индексация в тесте не запускается (`--no-index`) — проверяется |
| `crates\hds-cli\tests\agent_project_rm.rs` | 333 | 0 | A6.5: `hds agent project rm` — удаление проекта из анонимной зоны. |
| `crates\hds-cli\tests\agent_result.rs` | 715 | 0 | A4.4: `hds agent result` — «Принять»/«Отклонить»/конфликт по варианту агента. |
| `crates\hds-cli\tests\agent_run.rs` | 957 | 0 | A3.3: `hds agent project add|list` и `hds agent run` на mock-провайдере. |
| `crates\hds-cli\tests\agent_sync.rs` | 983 | 0 | A4.1: `hds agent sync --once` и реестр артефактов `data\agent\registry\<P>.db`. |
| `crates\hds-cli\tests\auth_cmd.rs` | 175 | 0 | Тесты команд доступа (M1 T5): user add/list/grant/revoke/passwd/del, token list/revoke. Хранилище — временный файл (без HDS_ROOT). |
| `crates\hds-cli\tests\check_core.rs` | 51 | 0 | Тесты чистых частей `check` (без сети): БД и корни. |
| `crates\hds-cli\tests\common\mod.rs` | 44 | 4 | Общие помощники интеграционных тестов `hds-cli`: временный каталог с уборкой. |
| `crates\hds-cli\tests\config_init.rs` | 477 | 0 | `hds config init`: рендер конфига из **единого** шаблона `config.example.yaml`. |
| `crates\hds-cli\tests\db_move.rs` | 132 | 0 | Тесты `db-move`: перенос БД, сохранение комментариев `config.yaml`, отказы. |
| `crates\hds-cli\tests\forget_status.rs` | 63 | 0 | Тесты `forget` и `status`. |
| `crates\hds-cli\tests\install_server_parity.rs` | 602 | 0 | M8 T1/T2: unattended-параметры серверных установщиков (Windows/macOS) — паритет. |
| `crates\hds-cli\tests\mcp_http_pid.rs` | 69 | 0 | M2-F5 (T0 M4): `hds mcp-http stop` не должен убивать чужой процесс с переиспользованным PID. Регресс-защита: если проверка личности сломается, |
| `crates\hds-cli\tests\ort_env_singleton.rs` | 36 | 0 | F7 (ревью M4): в одном процессе CLIP и диаризация используют **одно** ONNX-окружение. |
| `crates\hds-cli\tests\reindex_fts.rs` | 67 | 0 | Тесты `reindex-fts`: `chunks_fts` перестроен, `meta.fts_normalized='1'`. |
| `crates\hds-cli\tests\support.rs` | 79 | 0 | Тесты помощников `support` (чистые функции, без сети). |
| `crates\hds-cli\tests\whisper_check.rs` | 97 | 0 | W3: тесты `hds whisper-check` — путь через стаб-владельца GPU (без движка). |

### crates/hds-clip - 630 lines, 8 files

`hds-clip` — CLIP на ONNX Runtime (`MIGRATION_PLAN_RUST.md` §7).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-clip\src\config.rs` | 91 | 3 | Разрешение путей к ONNX-моделям и токенайзеру (§7): конфиг → `tools/parity/out/clip_onnx`. |
| `crates\hds-clip\src\env.rs` | 20 | 1 | Единственное ONNX-окружение процесса (`ort::Environment`). |
| `crates\hds-clip\src\lib.rs` | 145 | 20 | `hds-clip` — CLIP на ONNX Runtime (`MIGRATION_PLAN_RUST.md` §7). |
| `crates\hds-clip\src\preprocess.rs` | 63 | 2 | Препроцессинг картинки — строго как `CLIPImageProcessor` (`openai/clip-vit-base-patch32`): resize по короткой стороне до 224 (bicubic), |
| `crates\hds-clip\src\text.rs` | 81 | 4 | Text-энкодер CLIP (мультиязычный) на ONNX Runtime: запрос → нормализованный вектор (dim 512). Токенайзер — `tokenizer.json` (`tokenizers`), pooling+Dense |
| `crates\hds-clip\src\vision.rs` | 63 | 5 | Vision-энкодер CLIP на ONNX Runtime: картинка → нормализованный вектор (dim 512). |
| `crates\hds-clip\tests\clip_core.rs` | 90 | 0 | Быстрые тесты CLIP без ONNX-моделей: препроцессинг, разбор конфига, деградация. |
| `crates\hds-clip\tests\clip_parity.rs` | 77 | 0 | W3/§7: паритет CLIP Rust ↔ sentence-transformers (golden `out/clip_parity.json`). |

### crates/hds-core - 8702 lines, 26 files

`hds-core` — общий слой ядра индексации (`MIGRATION_PLAN_RUST.md` §2.4, §3).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-core\src\access.rs` | 434 | 23 | Идентичность и доступ (M1, `PLAN_M1_ACCESS_PROJECTS.md` §3.2/§3.3): хранилище `data/access.yaml` (пользователи + авто-выданные токены), |
| `crates\hds-core\src\audit.rs` | 305 | 10 | Аудит событий доступа (M3 T2, `PLAN_M3_NETWORK_PERIMETER.md` §3.2). |
| `crates\hds-core\src\client.rs` | 363 | 22 | Тонкий клиент (M9): **версия продукта** и **клиентский пакет внутри поставки**. |
| `crates\hds-core\src\cline.rs` | 829 | 19 | Синхронизация настроек Cline (Desktop/CLI/IDE) с `config.yaml` проекта. |
| `crates\hds-core\src\config\desktop.rs` | 52 | 2 | Desktop-профиль: типизированный вид `config.yaml` (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6», §2.3 паттерн 2). |
| `crates\hds-core\src\config\mod.rs` | 836 | 43 | Порт `hds/config.py`: пути проекта, загрузка `config.yaml`, `dig`, `db_abs_path`, атомарная замена файла с ретраями. |
| `crates\hds-core\src\config\schema.rs` | 295 | 17 | Типизированные общие секции конфига (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6»). |
| `crates\hds-core\src\config\server.rs` | 52 | 2 | Server-профиль: типизированный вид `config.yaml` (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6», §2.3 паттерн 2). |
| `crates\hds-core\src\db.rs` | 683 | 28 | Порт `hds/db.py`: схема `index.db` **байт-в-байт**, `PRAGMA`, подключение `sqlite-vec` (vec0), `meta.vec_dim`, бэкфилл `indexed_at` и CRUD. |
| `crates\hds-core\src\error.rs` | 27 | 3 | Ошибки общего слоя (`hds-core`): БД, конфиг, файловые операции. |
| `crates\hds-core\src\http.rs` | 345 | 6 | Свой мини-HTTP-клиент (без внешних зависимостей): `crates.io` на машине заказчика недоступен (`tools/parity/README.md` §3, п. 13), поэтому HTTP-слой |
| `crates\hds-core\src\labels.rs` | 331 | 10 | Метки анонимной зоны: разбор (TR-1.4) и нормализация для FTS (TR-4.6). |
| `crates\hds-core\src\lib.rs` | 65 | 28 | `hds-core` — общий слой ядра индексации (`MIGRATION_PLAN_RUST.md` §2.4, §3). |
| `crates\hds-core\src\net.rs` | 161 | 6 | Сетевой периметр (M3 T1, `PLAN_M3_NETWORK_PERIMETER.md` §3.1): разбор заголовков reverse-proxy. |
| `crates\hds-core\src\queue.rs` | 1075 | 29 | Очередь тяжёлых RAG-запросов с fair-share по пользователю (M4 T3, `PLAN_M4_CONCURRENCY_SLA.md` §3.2). |
| `crates\hds-core\src\ratelimit.rs` | 436 | 13 | Rate-limit (M3 T3, `PLAN_M3_NETWORK_PERIMETER.md` §3.3): in-process token-bucket без новых крейтов. |
| `crates\hds-core\src\roots.rs` | 185 | 10 | Корни индексации → проекты (M1, `PLAN_M1_ACCESS_PROJECTS.md` §3.1). |
| `crates\hds-core\src\service.rs` | 1046 | 34 | Общий модуль управления OS-службами (M7 T1, `PLAN_M7_UI_CONTROL.md` §3.1). |
| `crates\hds-core\src\timefmt.rs` | 142 | 4 | Дата и время без внешних крейтов (перенесено из `hds_cli::support` в A4.4). |
| `crates\hds-core\src\tools.rs` | 177 | 2 | Внешние CLI-утилиты: поиск исполняемых файлов и `ffmpeg`. |
| `crates\hds-core\tests\agent_roots.rs` | 95 | 0 | Корни анонимной зоны (TR-4.1, D9): при `agent.enabled: true` эффективные корни — только `<agent.root>\P<NNNN>\workspace`, а `index.roots` игнорируется. |
| `crates\hds-core\tests\db_concurrency.rs` | 197 | 0 | M4 T1 (`PLAN_M4_CONCURRENCY_SLA.md` §3.4/§5): БД под конкурентность. |
| `crates\hds-core\tests\db_crud.rs` | 140 | 0 | CRUD-паритет `hds-core::db` с `hds/db.py`: upsert/rename/hash/moved, чанки + FTS + векторы, `finish_file`, `delete_file_data`, `remove_path`, `stats`. |
| `crates\hds-core\tests\db_project.rs` | 137 | 0 | Тесты БД для проектов (M1 T2): `files.project` хранится/обновляется, файл вне корней — NULL, старая схема (без `project`) дропается при `connect`. |
| `crates\hds-core\tests\db_schema.rs` | 193 | 0 | Тесты схемы/подключения `hds-core::db` — паритет с `hds/db.py` (§3.1 плана). |
| `crates\hds-core\tests\roots_projects.rs` | 101 | 0 | Тесты корней → проектов (M1 T2, `PLAN_M1_ACCESS_PROJECTS.md` §3.1): обе формы элементов, проект по умолчанию (включая корень диска `D:\` → `D:`), |

### crates/hds-diarize - 2458 lines, 10 files

`hds-diarize` — диаризация Nemotron-3 (Sortformer v3) и аудио-примитивы (`PLAN_DIARIZATION_NEMOTRON.md` W0/W3).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-diarize\src\bin\diar_nemotron.rs` | 161 | 0 | Проба W3: Nemotron-3 Diarization на WAV → turns (JSON в формате спайка). |
| `crates\hds-diarize\src\bin\diar_wav_probe.rs` | 201 | 0 | Проба W0: медиа → WAV 16 кГц mono, измерение ведущей тишины и доли речи. |
| `crates\hds-diarize\src\decode.rs` | 115 | 1 | Декодирование медиа в WAV 16 кГц mono через CLI `ffmpeg` — **вариант A** (`DIARIZATION_NEMOTRON_HANDOFF.md`, решение владельца №2): медиа декодируется |
| `crates\hds-diarize\src\lib.rs` | 72 | 16 | `hds-diarize` — диаризация Nemotron-3 (Sortformer v3) и аудио-примитивы (`PLAN_DIARIZATION_NEMOTRON.md` W0/W3). |
| `crates\hds-diarize\src\merge.rs` | 477 | 10 | Сшивка сегментов ASR с turns диаризации и форматирование `.md`/`.srt`. |
| `crates\hds-diarize\src\ort_env.rs` | 48 | 2 | Единственное ONNX-окружение процесса для диаризации. |
| `crates\hds-diarize\src\sortformer.rs` | 725 | 26 | Nemotron-3 Diarization (Sortformer v3) через `parakeet-rs` + ONNX Runtime. |
| `crates\hds-diarize\src\vad.rs` | 294 | 6 | Энергетический VAD на RMS-кадрах (без внешних зависимостей). |
| `crates\hds-diarize\src\wav.rs` | 298 | 10 | Чтение и запись WAV (RIFF/PCM 16-bit). |
| `crates\hds-diarize\tests\nemotron_live.rs` | 67 | 0 | W3: живой тест Nemotron-3 на `frag60` — эталон спайка (2 спикера, 5 сегментов). |

### crates/hds-extract - 1212 lines, 7 files

`hds-extract` — клиент Python-воркера извлечения/нормализации (`MIGRATION_PLAN_RUST.md` §5, задача B6).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-extract\src\lib.rs` | 20 | 4 | `hds-extract` — клиент Python-воркера извлечения/нормализации (`MIGRATION_PLAN_RUST.md` §5, задача B6). |
| `crates\hds-extract\src\protocol.rs` | 207 | 15 | Кадрирование и разбор JSON-RPC 2.0 (NDJSON) — контракт §5 плана. |
| `crates\hds-extract\src\worker.rs` | 614 | 18 | Клиент sidecar-воркера: запуск, `hello`, запросы, перезапуск, остановка. |
| `crates\hds-extract\tests\mock_worker.rs` | 49 | 0 | Тест клиента на mock-воркере (stdlib-only) — изолирует транспорт/жизненный цикл от реального Python-окружения (hds/pymupdf). |
| `crates\hds-extract\tests\protocol.rs` | 80 | 0 | Тесты кадрирования/разбора JSON-RPC 2.0 (контракт §5) — без процесса воркера. |
| `crates\hds-extract\tests\worker_autorestart.rs` | 115 | 0 | Тест авто-перезапуска: упавший воркер поднимается заново и запрос повторяется. |
| `crates\hds-extract\tests\worker_live.rs` | 127 | 0 | Live-тест клиента воркера: `hello`/`extract`/`normalize`/ошибка/перезапуск/ `shutdown` (реальный процесс `sidecar/hds_extract/worker.py`). |

### crates/hds-index - 14546 lines, 31 files

`hds-index` — ядро индексации (трек B плана `PLAN_W2_LLM_HOST.md`).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-index\src\autotranscribe.rs` | 1575 | 46 | Автотранскрибация + диаризация «входная папка → выходная» (`PLAN_AUTO_TRANSCRIBE`). |
| `crates\hds-index\src\chunker.rs` | 425 | 5 | Структурный чанкинг сегментов — дословный порт `hds/chunker.py` (`PLAN_W2_LLM_HOST.md` §5, задача B3). |
| `crates\hds-index\src\diag\agent.rs` | 1054 | 2 | Проверки зоны агента (`agent-*`, A6.1) — `hds check` и `hds agent check`. |
| `crates\hds-index\src\diag\anonymize.rs` | 115 | 0 | Проверка анонимизации (P6): sidecar, веса, БД токенов и GPU-lease. |
| `crates\hds-index\src\diag\gpu.rs` | 494 | 1 | Проверки GPU: наблюдаемость и карта ролей по устройствам. |
| `crates\hds-index\src\diag\index.rs` | 1240 | 18 | Проверки индекса, поиска и окружения LLM-ролей. |
| `crates\hds-index\src\diag\mod.rs` | 1027 | 12 | Диагностика окружения (порт `hds/diag.py::run_checks` «по смыслу») — общий код для `hds check` (CLI) и `/api/diagnostics` (веб-интерфейс). |
| `crates\hds-index\src\diag\transcribe.rs` | 1007 | 18 | Проверки транскрибации: ffmpeg, движок, диаризация, модели, демон. |
| `crates\hds-index\src\embed.rs` | 230 | 13 | Клиент эмбеддингов — порт `hds/embedder.py`, но **только через фасад** `llm-host` (`:8011`, `PLAN_W2_LLM_HOST.md` §5/B4): кросс-процессной адресации |
| `crates\hds-index\src\hash.rs` | 68 | 3 | `content_hash` — дословный порт `hds/indexer.py:content_hash` (MIGRATION_PLAN_RUST.md §3.1 п.2: паритет обязателен, иначе полная |
| `crates\hds-index\src\heartbeat.rs` | 157 | 14 | `index.heartbeat.json` — кросс-процессный статус индексации для UI/MCP (порт части `hds/indexer.py:run_index`) и **R30** (`PLAN_W2_LLM_HOST.md` §5/B4): |
| `crates\hds-index\src\kinds.rs` | 169 | 19 | Таблицы расширений → вид файла: дословный порт * `hds/extractors.py` (`TEXT_EXTS`/`PDF_EXTS`/`DOCX_EXTS`/`XLSX_EXTS`/`PPTX_EXTS`, |
| `crates\hds-index\src\lag.rs` | 181 | 5 | Отставание индекса по проекту анонимной зоны (TR-4.7, D9). |
| `crates\hds-index\src\lib.rs` | 52 | 27 | `hds-index` — ядро индексации (трек B плана `PLAN_W2_LLM_HOST.md`). |
| `crates\hds-index\src\pipeline.rs` | 941 | 28 | Конвейер индексации — дословный порт `hds/indexer.py` (`PLAN_W2_LLM_HOST.md` §5/B4). |
| `crates\hds-index\src\progress.rs` | 521 | 26 | Живой прогресс индексации — порт `hds/progress.py`. |
| `crates\hds-index\src\sidecar.rs` | 149 | 11 | Адаптер воркера `hds-extract` к трейтам конвейера (`Extractor`/`Lemmatizer`). |
| `crates\hds-index\src\transcribe.rs` | 1478 | 37 | W3: медиа-ветка конвейера — аудио/видео транскрибирует **владелец GPU** (`llm-host`, роль `whisper`), а конвейер индексации (`hds index`/`watch`) |
| `crates\hds-index\src\walk.rs` | 341 | 27 | Обход корней с исключениями и лимитами — порт `hds/indexer.py`: `iter_files` (обход и отсечение поддеревьев), `_norm_path`, |
| `crates\hds-index\src\watch.rs` | 661 | 21 | Наблюдатель файловой системы — порт `hds/watcher.py` (`PLAN_W2_LLM_HOST.md` §5/B5). |
| `crates\hds-index\tests\chunker_parity.rs` | 227 | 0 | Паритет чанкера с Python-версией (B3, `PLAN_W2_LLM_HOST.md` §5). |
| `crates\hds-index\tests\hash_parity.rs` | 175 | 0 | Паритет `content_hash` с Python-версией (B2, `PLAN_W2_LLM_HOST.md` §5). |
| `crates\hds-index\tests\heartbeat_progress.rs` | 122 | 0 | Тесты `heartbeat`/`progress` — R30 (`PLAN_W2_LLM_HOST.md` §5/B4): различать живой прогон, паузную и зависшую сессию по времени последнего прогресса, |
| `crates\hds-index\tests\pipeline_core.rs` | 329 | 0 | Тесты конвейера `process_file`/`run_index` без сети и Python: инкрементальность (`unchanged`/`moved`/`force`), изоляция ошибок, `prune`, |
| `crates\hds-index\tests\pipeline_incremental.rs` | 165 | 0 | Приёмка B4 №2: инкрементальный прогон на **копии** боевой БД — контрольная выборка чанков до/после совпадает, БД остаётся читаемой Python-версией. |
| `crates\hds-index\tests\pipeline_parity.rs` | 331 | 0 | Паритет конвейера B4 с golden (`tools/parity/golden`) — **строго** по сегментам/чанкам/FTS/хэшам (как `tools/parity/compare.py`). |
| `crates\hds-index\tests\transcribe_markdown.rs` | 99 | 0 | Golden `.md`: формат `### SPEAKER_NN [HH:MM:SS - HH:MM:SS]` и `UNASSIGNED` рендерит Rust (контракт §8), Python отдаёт структуру. |
| `crates\hds-index\tests\transcribe_media.rs` | 394 | 0 | W3: тесты медиа-ветки `hds-index` — маршрутизация вида `media` на владельца GPU (`/internal/transcribe`) и деградация без владельца (файл не падает). |
| `crates\hds-index\tests\walk_parity.rs` | 303 | 0 | Паритет обхода и предполётных проверок с Python-версией (B1). |
| `crates\hds-index\tests\watch_core.rs` | 321 | 0 | Тесты наблюдателя (`hds/watcher.py`): разбор `ReadDirectoryChangesW`, `watch.lock`, `wait_stable`, обработка событий (без реальных событий ОС). |
| `crates\hds-index\tests\watch_live.rs` | 195 | 0 | Live-тест наблюдателя B5: реальные события ОС (`ReadDirectoryChangesW`) → `handle_event` → БД. Шесть сценариев: create, modify, rename, delete, |

### crates/hds-llama - 26146 lines, 57 files

`hds-llama` — хост LLM/эмбеддингов (трек A плана W2).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-llama\src\asr_filter.rs` | 210 | 5 | Постфильтр сегментов ASR по энергии звука (W1, `PLAN_DIARIZATION_NEMOTRON.md` §3.4 п. 5). |
| `crates\hds-llama\src\bin\a1_device_probe.rs` | 635 | 0 | A1: первый тест выбора устройства (`PLAN_W2_LLM_HOST.md` §4 A1, §9 «осталось выяснить» п.1; факт W0 — `tools/parity/SPIKES.md` §14.3). |
| `crates\hds-llama\src\bin\a3_instance_probe.rs` | 223 | 0 | A3: проверка кросс-процессной адресации инстансов (`PLAN_W2_LLM_HOST.md` §4 A3). |
| `crates\hds-llama\src\bin\a7_multiinstance_probe.rs` | 605 | 0 | M6-T0 спайк «CUDA + Vulkan в одном `llm-host`» (`PLAN_M6_GPU_MULTIVENDOR.md` §4 T0). |
| `crates\hds-llama\src\bin\asr_lang_probe.rs` | 316 | 0 | Проба W1: язык ASR + обрезка ведущей тишины + постфильтр «реплик из тишины». |
| `crates\hds-llama\src\bin\audio_probe.rs` | 90 | 0 | W3: probe транскрибации (bridge-API движка, `mode: subtitle` → сегменты с таймкодами). |
| `crates\hds-llama\src\bin\chat_probe.rs` | 352 | 0 | A5 (шаг 0): разведка контракта чата у cluster API — **замером**, а не по догадкам. |
| `crates\hds-llama\src\bin\diar_probe.rs` | 182 | 0 | T0.1 (PLAN_AUTO_TRANSCRIBE): спайк офлайн-диаризации движка. |
| `crates\hds-llama\src\bin\gguf_dump.rs` | 284 | 0 | Аудит метаданных GGUF: полный дамп KV-пар модели + сводка по KV-кэшу. |
| `crates\hds-llama\src\bin\kv_probe.rs` | 504 | 0 | Замер **фактического** KV-кэша движка (решение заказчика 30.09.2026 по `llm.chat.n_ctx`): грузим модель кластерным инстансом и мерим рост занятой |
| `crates\hds-llama\src\bin\llm_host.rs` | 510 | 0 | A6: `llm-host` — резидентный владелец GPU и его CLI. |
| `crates\hds-llama\src\bin\llm_host_dispatch.rs` | 409 | 0 | A4 (шаг 2): прогон решения диспетчера VRAM на живом движке. |
| `crates\hds-llama\src\bin\llm_host_facade.rs` | 151 | 0 | A5/A6: фасад `:8010–8012` — тонкий бинарь над `hds_llama::host::Host`. |
| `crates\hds-llama\src\bin\llm_host_plan.rs` | 261 | 0 | A2: план инстансов `llm-host` по конфигу — без загрузки моделей. |
| `crates\hds-llama\src\bin\llm_host_status.rs` | 102 | 0 | A4 (шаг 2) → A6: `llm_host_status` — состояние ролей, VRAM и паузы. |
| `crates\hds-llama\src\bin\vram_budget.rs` | 245 | 0 | A4 (шаг 1): бюджет VRAM по ролям — «модель + KV» против реальной свободной памяти (NVML), без загрузки моделей и без авто-деградации. |
| `crates\hds-llama\src\bridge_audio.rs` | 347 | 10 | W3: bridge API движка (`llama-server-bridge.dll`) — direct-model путь для batch-транскрибации (`llama_server_bridge_audio_transcriptions_raw`). |
| `crates\hds-llama\src\budget.rs` | 232 | 9 | Бюджет VRAM (A4, `PLAN_W2_LLM_HOST.md` §A4): оценка потребности модели «модель + KV» и сверка с реальной свободной памятью. |
| `crates\hds-llama\src\cluster.rs` | 566 | 30 | Безопасная обёртка над cluster API: устройства, инстансы, инференс. |
| `crates\hds-llama\src\config\chat.rs` | 71 | 3 | Параметры чата: режим LLM и то, что определяет слоты и провайдера. |
| `crates\hds-llama\src\config\gpu.rs` | 573 | 20 | `gpu.*`: бюджет VRAM, политика вытеснения и раскладка ролей по картам. |
| `crates\hds-llama\src\config\mod.rs` | 841 | 17 | Чтение `config.yaml` для `llm-host` (A2): маппинг `llm_server.*` / `llm.*` / `gpu.*` → параметры инстансов. |
| `crates\hds-llama\src\config\roles.rs` | 433 | 4 | Роли `llm-host`: параметры инстансов и разбор `llm_server.<role>.*`. |
| `crates\hds-llama\src\config\whisper.rs` | 43 | 1 | Транскрибация в конфиге: автотранскрибация и ASR-роль. |
| `crates\hds-llama\src\device.rs` | 151 | 11 | Выбор устройства для инстанса: правила движка (§11.3) + наш конфиг `gpu.device_index`. |
| `crates\hds-llama\src\diar.rs` | 811 | 24 | W4: настройки диаризации `llm_host` (`diarization.*`) и служебные функции nemotron3-ветки. |
| `crates\hds-llama\src\dispatch.rs` | 1178 | 41 | Диспетчер VRAM (A4, шаг 2): вытеснение по `gpu.priorities`, пауза индексации и отчёт о нехватке памяти — **без авто-деградации** (§8.6.2 основного плана, |
| `crates\hds-llama\src\engine.rs` | 437 | 21 | Загрузка движка и безопасная обёртка над cluster API. |
| `crates\hds-llama\src\engine_dir.rs` | 152 | 13 | Поиск каталога и библиотеки движка (`PLAN_W2_LLM_HOST.md` §A1): `index.whisper_engine_dir` → `%APPDATA%\OpenResearchTools\TranscribeOffline\Engine` |
| `crates\hds-llama\src\error.rs` | 65 | 2 | Ошибки обвязки движка `openresearchtools/engine`. |
| `crates\hds-llama\src\facade.rs` | 1521 | 40 | A5 — фасад OpenAI-совместимого HTTP `:8010–8012` (ядро без сети: маршрутизация, сборка запроса к cluster API, ответы и режимы размышлений). |
| `crates\hds-llama\src\ffi.rs` | 230 | 32 | Сырой FFI-слой cluster API движка — точное соответствие `bridge/llama_server_cluster.h` из `github.com/openresearchtools/engine` |
| `crates\hds-llama\src\gate.rs` | 561 | 12 | Шлюз доступа к движку: «кто держит движок и с какого времени» + ожидание с бюджетом. |
| `crates\hds-llama\src\gguf.rs` | 741 | 21 | Минимальное чтение метаданных GGUF — нужны только параметры модели для оценки потребности в VRAM (A4, `PLAN_W2_LLM_HOST.md` §A4). |
| `crates\hds-llama\src\gpuattr.rs` | 384 | 9 | Атрибуция VRAM по процессам (L1, `tools/parity/W4_REPORT.md` §15): **кто держит память GPU**. |
| `crates\hds-llama\src\host\facade.rs` | 1066 | 0 | HTTP-фасад хоста: реализация [`Backend`] для [`ClusterBackend`] (чат, эмбеддинги, реранк, `/props`, проксирование) и внутренний API `/internal/*` |
| `crates\hds-llama\src\host\lifecycle.rs` | 777 | 2 | Жизненный цикл резидента: `Host::start` (лог → pid → движок → инстансы → фасад), `Host::stop` (порядок уборки продиктован реальными граблями) и |
| `crates\hds-llama\src\host\mod.rs` | 1144 | 44 | A6 — резидентный `llm-host`: единственный владелец GPU + фасад `:8010–8012`. |
| `crates\hds-llama\src\host\roles.rs` | 1440 | 26 | Роли и VRAM: шлюз к движку, оценки «модель + KV», выбор карты и реплики, диспетчер вытеснения, арбитр и heartbeat. |
| `crates\hds-llama\src\http.rs` | 422 | 10 | Минимальный HTTP/1.1-сервер для локального фасада `:8010–8012`. |
| `crates\hds-llama\src\lib.rs` | 77 | 47 | `hds-llama` — хост LLM/эмбеддингов (трек A плана W2). |
| `crates\hds-llama\src\pause.rs` | 283 | 22 | Пауза индексации (`index.pause`) — механизм ARB-1/ARB-2 (§8.6.2 основного плана). |
| `crates\hds-llama\src\registry.rs` | 305 | 8 | Реестр инстансов (A2): конфиг + устройства → план `InstanceSpec` для `llm-host`. |
| `crates\hds-llama\src\resident.rs` | 482 | 40 | A6 — резидентность `llm-host`: pid-файл, лог-файл, защита от второго экземпляра. |
| `crates\hds-llama\src\runtime.rs` | 211 | 16 | Общий llama-рантайм машины — порт путей и разрешения моделей из `hds/llama_runtime.py` (файл помечен `SYNC-COPY`, поэтому пути обязаны |
| `crates\hds-llama\src\status.rs` | 568 | 10 | Наблюдаемость `hdsw llm-host status` (A4 шаг 2 → A6). |
| `crates\hds-llama\src\vram.rs` | 640 | 26 | Бюджет VRAM: **NVML — источник истины** (R29), `memory_free` движка — только контрольная точка. Замеры W0: `list_devices()` сообщал +10 325 МиБ при занятой |
| `crates\hds-llama\src\whisper.rs` | 520 | 13 | W3: высокоуровневый транскрибатор поверх bridge-API: файл → сегменты с таймкодами. |
| `crates\hds-llama\tests\anon_lease.rs` | 94 | 0 | P3 (PLAN_ANONYMIZER_SIDECAR.md §2.2): план входа в lease анонимизации — `index.pause`, вытеснение всех незанятых инстансов (включая idle-chat), |
| `crates\hds-llama\tests\arbiter.rs` | 671 | 0 | A4 шаг 2: решения диспетчера VRAM — порядок вытеснения по `gpu.priorities`, пауза индексации, отчёт о нехватке **без авто-деградации** (§8.6.2, ARB-1…ARB-5). |
| `crates\hds-llama\tests\budget_calibration.rs` | 118 | 0 | Калибровка оценки VRAM против фактических замеров (A4, `PLAN_W2_LLM_HOST.md` §A4). |
| `crates\hds-llama\tests\facade_core.rs` | 428 | 0 | A5 — ядро фасада `:8010–8012`: маршрутизация, сборка запроса, ответы, thinking. |
| `crates\hds-llama\tests\facade_http.rs` | 595 | 0 | A5 — HTTP-часть фасада: реальные сокеты, поддельный backend (без движка). |
| `crates\hds-llama\tests\host_resident.rs` | 767 | 0 | A6 — резидентный `llm-host`: pid-файл, лог, внутренний API и режимы. |
| `crates\hds-llama\tests\pause_gate.rs` | 191 | 0 | A4 шаг 2: шлюз паузы `index.pause` и чтение heartbeat. |
| `crates\hds-llama\tests\registry_plan.rs` | 639 | 0 | A2: план инстансов по конфигу — паритет с поведением Python-версии. |
| `crates\hds-llama\tests\status_report.rs` | 292 | 0 | A4 шаг 2: отчёт `llm-host status` — роли/состояния, бюджет VRAM, пауза, «NVML − baseline» и машинночитаемый JSON (поля из §A4, их читает UI). |

### crates/hds-mcp - 4841 lines, 19 files

`hds-mcp` — MCP-сервер disk-search (`MIGRATION_PLAN_RUST.md` §4.1 W1, порт `hds/mcp_server.py`): инструменты поиска/RAG/индексации и stdio-транспорт.

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-mcp\src\agent.rs` | 336 | 9 | Маршрут агента `POST <mcp-path>/agent/<P>` (TR-4.3, TR-4.4, D9). |
| `crates\hds-mcp\src\auth.rs` | 129 | 10 | Авторизация MCP (M1 T4, `PLAN_M1_ACCESS_PROJECTS.md` §3.3): `POST /auth/login`, проверка `Authorization: Bearer`, admin-гейтинг управляющих инструментов, |
| `crates\hds-mcp\src\bin\hds_mcp.rs` | 7 | 0 | Бинарь MCP-сервера disk-search (stdio) — клиенты (Cline/Hermes) запускают его и общаются по JSON-RPC 2.0 (NDJSON). Эквивалент `python -m hds.mcp_server`. |
| `crates\hds-mcp\src\http.rs` | 1306 | 11 | MCP streamable-http (W1): минимальный HTTP/1.1-сервер с маршрутами `/health` (опознание «наш» инстанс для менеджера `hds mcp-http`) и `<path>` (JSON-RPC 2.0, |
| `crates\hds-mcp\src\lib.rs` | 23 | 12 | `hds-mcp` — MCP-сервер disk-search (`MIGRATION_PLAN_RUST.md` §4.1 W1, порт `hds/mcp_server.py`): инструменты поиска/RAG/индексации и stdio-транспорт. |
| `crates\hds-mcp\src\schema.rs` | 166 | 5 | Описания MCP-инструментов (`tools/list`) и диспетчер вызовов (`tools/call`) — имена, описания и схемы как в `hds/mcp_server.py`. |
| `crates\hds-mcp\src\scope.rs` | 55 | 4 | Область инструментов маршрута MCP (TR-4.4). |
| `crates\hds-mcp\src\server.rs` | 167 | 7 | MCP-транспорт stdio: NDJSON JSON-RPC 2.0 (`initialize`, `tools/list`, `tools/call`, `ping`). Порт поведения `hds/mcp_server.py` (`mcp.run(stdio)`). |
| `crates\hds-mcp\src\tools.rs` | 354 | 7 | MCP-инструменты disk-search — порт `hds/mcp_server.py`: поиск, RAG, статус, индексация. Возвращают готовые строки (как Python-инструменты). |
| `crates\hds-mcp\tests\agent_route.rs` | 349 | 0 | Сокет-тесты маршрута агента `POST <mcp>/agent/<P>` (TR-4.3, TR-4.4, TR-4.7). |
| `crates\hds-mcp\tests\audit.rs` | 196 | 0 | Аудит MCP-событий (M3 T2, `PLAN_M3_NETWORK_PERIMETER.md` §3.2): `login_ok`/`login_fail`, `unauthorized`, `tool_call` (кто/что/проекты). |
| `crates\hds-mcp\tests\auth_gating.rs` | 136 | 0 | Admin-гейтинг и фильтр проектов (M1 T4): индексацией занимается только админ; project_filter — единая точка (admin → без фильтра, пусто → ничего). |
| `crates\hds-mcp\tests\auth_http.rs` | 141 | 0 | Тесты авторизации HTTP-MCP (M1 T4, приёмка §5): /health публичный, без/с неверным токеном — 401, /auth/login выдаёт токен, десктоп не ломаем. |
| `crates\hds-mcp\tests\client_package.rs` | 287 | 0 | Логистика тонкого клиента (M9/W7): клиентский пакет скачивается **с сервера** (`<mcp-path>/client-package.zip`), а `/health` публикует версию продукта — |
| `crates\hds-mcp\tests\http_route.rs` | 94 | 0 | Тесты streamable-http маршрутов (чистая `route()`): /health, /mcp, 404. Десктоп-поведение (access.enabled=false) — как раньше, без токена. |
| `crates\hds-mcp\tests\http_socket.rs` | 181 | 0 | Сокет-тесты hardening M3 T4 / F4 (T0 M4): `413` (тело сверх лимита) и `503` (сверх `http.max_conns`) должны **доходить до клиента**, а не превращаться в |
| `crates\hds-mcp\tests\protocol.rs` | 111 | 0 | Тесты MCP-протокола (stdio JSON-RPC 2.0) без БД/сети: initialize, tools/list, tools/call (валидация аргументов), ошибки, ping, notifications. |
| `crates\hds-mcp\tests\queue_socket.rs` | 435 | 0 | Сокет-тесты очереди тяжёлых RAG (M4 T3, `PLAN_M4_CONCURRENCY_SLA.md` §3.2/§4): коды отказа должны **доходить до клиента** (не `connection reset`, |
| `crates\hds-mcp\tests\quota_socket.rs` | 368 | 0 | Сокет-тесты квот и приоритетов (M4 T4, `PLAN_M4_CONCURRENCY_SLA.md` §3.3/§4): ключ лимитов — **пользователь**, пер-пользовательский предел |

### crates/hds-ort - 63 lines, 1 files

Единственное ONNX-окружение процесса (`F7`, ревью `M4`).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-ort\src\lib.rs` | 63 | 2 | Единственное ONNX-окружение процесса (`F7`, ревью `M4`). |

### crates/hds-search - 1975 lines, 12 files

`hds-search` — гибридный поиск (`MIGRATION_PLAN_RUST.md` §4.1 W1): порт `hds/search.py`. FTS5 (BM25) + `chunks_vec` (семантика) + CLIP по картинкам,

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-search\src\fts.rs` | 173 | 6 | FTS-ветка поиска — порт `hds/search.py`: токены запроса, лемматизация тем же способом, что и `chunks_fts` (через `Lemmatizer`), AND→OR с префиксом хвоста. |
| `crates\hds-search\src\lib.rs` | 381 | 13 | `hds-search` — гибридный поиск (`MIGRATION_PLAN_RUST.md` §4.1 W1): порт `hds/search.py`. FTS5 (BM25) + `chunks_vec` (семантика) + CLIP по картинкам, |
| `crates\hds-search\src\rag.rs` | 308 | 4 | RAG-ответ на свободный вопрос — порт `hds/rag.py`: поиск → контекст → чат-роль (`chat.base_url`, `/chat/completions`). Чат-роль — только генератор (инструменты |
| `crates\hds-search\src\rerank.rs` | 120 | 1 | Клиент реранкера — порт `hds/rerank.py` (роль rerank, `/v1/rerank`). |
| `crates\hds-search\src\snippet.rs` | 119 | 2 | Сниппет и локация результата — порт `hds/search.py::make_snippet`/`format_location`. |
| `crates\hds-search\tests\labels.rs` | 144 | 0 | Метки анонимной зоны в FTS (TR-4.6): `[PERSON_3]` ищется как одно слово. |
| `crates\hds-search\tests\project_leak.rs` | 168 | 0 | Тесты на утечку между проектами (M1 T3, приёмка §5): при `projects=["Sales"]` выдача НЕ содержит файлов других проектов — во всех ветках (FTS/vec/CLIP) |
| `crates\hds-search\tests\project_leak_empty.rs` | 57 | 0 | Some(пусто) = ничего не выдать (M1 T4): пользователь без проектов в server-режиме не должен видеть НИЧЕГО (это защита, а не «без фильтра»). |
| `crates\hds-search\tests\project_leak_vec.rs` | 135 | 0 | Векторные ветки фильтра проектов (M1 T3): `vec_search_ids` (chunks_vec) и `clip_search_ids` (images_vec, rowid = files.id). Фикстура — как в |
| `crates\hds-search\tests\real_db_parity.rs` | 147 | 0 | Паритет Rust-поиска на БОЕВОЙ БД по контрольным запросам заказчика (`tools/parity/golden/real_db_queries.json`, W0 §12.3). Требует: |
| `crates\hds-search\tests\search_core.rs` | 66 | 0 | Чистые тесты ядра поиска (без БД/сети/воркера): токены, RRF-запрос, сниппет, локация. |
| `crates\hds-search\tests\search_parity.rs` | 157 | 0 | Паритет порта поиска с golden `search_*.json` (W1). Требует: * `.venv` (Python-воркер лемматизации); |

### crates/hds-transcribe - 1925 lines, 5 files

`hds-transcribe` — типизированный клиент Python-воркера транскрибации (PLAN_PYTHON_SIDECAR_TRANSCRIBE.md §5.4).

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-transcribe\src\client.rs` | 171 | 13 | Клиент воркера `sidecar/hds_transcribe/worker.py`. |
| `crates\hds-transcribe\src\error.rs` | 146 | 8 | Машинные коды ошибок воркера и их превращение в ошибку ядра. |
| `crates\hds-transcribe\src\lib.rs` | 23 | 8 | `hds-transcribe` — типизированный клиент Python-воркера транскрибации (PLAN_PYTHON_SIDECAR_TRANSCRIBE.md §5.4). |
| `crates\hds-transcribe\src\params.rs` | 498 | 16 | Типы запроса/ответа воркера транскрибации (§5.2). |
| `crates\hds-transcribe\src\settings.rs` | 1087 | 13 | Чтение `transcribe.*` (с маппингом старых ключей) → параметры воркера. |

### crates/hds-ui - 18548 lines, 27 files

`hds-ui` — минимальный веб-интерфейс на Rust (`MIGRATION_PLAN_RUST.md` §4.1 W1): **администрирование**: статус (индекс + роли `llm-host`), управление индексацией,

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `crates\hds-ui\src\agent.rs` | 2672 | 47 | Вкладка «Агент» (A5.1): проекты, состояние зеркала и файлы реестра. |
| `crates\hds-ui\src\agent_session.rs` | 1869 | 52 | Состояние вкладки «Агент» (A5.2): реплика, предпросмотр, сессии и кольцевой буфер событий. |
| `crates\hds-ui\src\anonymize.rs` | 983 | 9 | Карточка UI «Анонимизация» (`PLAN_ANONYMIZER_SIDECAR.md` §2.5, фаза P5). |
| `crates\hds-ui\src\bin\hds_ui.rs` | 44 | 0 | Бинарь веб-интерфейса disk-search. |
| `crates\hds-ui\src\config_edit.rs` | 630 | 7 | Редактирование `config.yaml` из UI с сохранением комментариев — порт `hds/ui_server.py::_set_roots`/`_set_exclude_paths` (строчный редактор, без regex: |
| `crates\hds-ui\src\lib.rs` | 2641 | 39 | `hds-ui` — минимальный веб-интерфейс на Rust (`MIGRATION_PLAN_RUST.md` §4.1 W1): **администрирование**: статус (индекс + роли `llm-host`), управление индексацией, |
| `crates\hds-ui\src\middleware\auth.rs` | 264 | 3 | Гейты доступа UI: `access.enabled`, Bearer-токен, роли «админ» / «любой валидный», аудит отказов. |
| `crates\hds-ui\src\middleware\csrf.rs` | 104 | 1 | CSRF-защита POST-маршрутов UI. |
| `crates\hds-ui\src\middleware\mod.rs` | 15 | 2 | Middleware UI-слоя: гейты доступа и CSRF-защита POST-маршрутов. |
| `crates\hds-ui\src\page.rs` | 2277 | 2 | Встроенная страница Rust-UI (одна HTML, без внешних ресурсов). Перепроектирована под Rust-стек: статус, администрирование (индексация, резидент `llm-host`, модель |
| `crates\hds-ui\src\routes\agent.rs` | 181 | 2 | Маршруты вкладки «Агент» (`/api/agent/*`, A5.x) — только desktop-сборка. |
| `crates\hds-ui\src\routes\mod.rs` | 21 | 4 | Маршруты веб-интерфейса — тонкий слой над прикладным (`hds-app`). |
| `crates\hds-ui\src\routes\search.rs` | 42 | 3 | `/api/search` и `/api/ask` — тонкие обёртки над `hds_app::SearchService`. |
| `crates\hds-ui\src\routes\status.rs` | 89 | 2 | `/api/status` — состояние индекса и роли `llm-host`. |
| `crates\hds-ui\src\transcribe.rs` | 895 | 13 | Задача UI «Транскрибация» (`PLAN_AUTO_TRANSCRIBE` §8): список файлов `out_dir`, чтение превью, детект меток спикеров и **подстановка имён** на месте (+`.bak`). |
| `crates\hds-ui\src\tree.rs` | 385 | 1 | Дерево папок индексации — порт `hds/ui_server.py::_build_trees`: статус каталога `done`/`partial`/`none` (свёртка по потомкам), глубина ≤ 4, лимит детей 40. |
| `crates\hds-ui\src\user.rs` | 130 | 4 | Пользовательский (не админский) UI (R4, `PLAN_TRANSCRIBE_SERVICE.md`): кто я и установка тонкого клиента. Доступен `POST /api/auth/login` → `hds login`. |
| `crates\hds-ui\tests\agent_api.rs` | 491 | 0 | A5.1: маршруты вкладки «Агент» — проекты, состояние зеркала, файлы реестра. |
| `crates\hds-ui\tests\agent_chat.rs` | 1046 | 0 | A5.2: реплика вкладки «Агент» на живом стеке — предпросмотр, метки, вложения, отправка хода и события. |
| `crates\hds-ui\tests\agent_labels.rs` | 515 | 0 | A5.5: панель «Метки проекта» на живом стеке — `labels`, `merge`, `unmerge`. |
| `crates\hds-ui\tests\agent_results.rs` | 922 | 0 | A5.4: панель «Результаты» на живом стеке — `pending`, `compare`, `decision`. |
| `crates\hds-ui\tests\agent_settings.rs` | 598 | 0 | A5.6: панель «Настройки агента» и «Очистить историю» на живом стеке. |
| `crates\hds-ui\tests\server_routes.rs` | 52 | 0 | Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3, метрика §4): в **серверной сборке** маршрутов вкладки «Агент» нет вовсе — `/api/agent/*` отвечает `404`, а не |
| `crates\hds-ui\tests\state_dir_parity.rs` | 16 | 0 | M2-F6 (T0 M4): `system_state_dir` продублирован в `hds-core::config` и `hds-llama::host` (у `hds-llama` нет зависимости на `hds-core`, поэтому |
| `crates\hds-ui\tests\ui_auth.rs` | 454 | 0 | Тесты гейта UI (M1 T5): десктоп — без токена; server-режим (access.enabled) — только с админ-токеном; API доступа работает под админ-токеном. |
| `crates\hds-ui\tests\ui_core.rs` | 817 | 0 | Чистые тесты веб-интерфейса: страница, 404, валидация, query-параметры (без БД/сети/файловых операций). |
| `crates\hds-ui\tests\ui_user.rs` | 395 | 0 | Тесты пользовательского UI (R4, `PLAN_TRANSCRIBE_SERVICE.md`): вход по логину/паролю, разделение гейтов (user vs admin), `403` не-админу на |

### crates/parity - 226 lines, 4 files

-

| File (from repo root) | LOC | pub | Purpose |
|---|---|---|---|
| `tools\parity\spikes\src\bin\dll_probe.rs` | 40 | 0 | Спайк 6(а, частично) (W0 §4 п.8): загрузка DLL движка openresearchtools/engine через libloading и поиск экспортов cluster API. |
| `tools\parity\spikes\src\bin\hash_parity.rs` | 50 | 0 | Спайк 2 (W0 §4 п.4): паритет content_hash Rust vs Python. |
| `tools\parity\spikes\src\lib.rs` | 38 | 1 | Спайки W0: общая библиотека (content_hash на Rust для спайка 2). |
| `tools\parity\spikes\tests\spike1_db.rs` | 98 | 0 | Спайк 1 (W0 §4 п.3): чтение реальной index.db из Rust — FTS5 + KNN + sqlite-vec. |

### sidecar (Python / TypeScript)

| File (from repo root) | LOC | Purpose |
|---|---|---|
| `crates\hds-anonymize\tests\mock_worker.py` | 424 | Mock-воркер hds_anonymize (stdlib-only) — как mock_worker.py в hds-extract: |
| `crates\hds-extract\tests\mock_worker.py` | 54 | Mock-воркер для теста клиента (stdlib-only, без hds). |
| `crates\hds-extract\tests\mock_worker_crashy.py` | 68 | Mock-воркер, который падает на первом `extract` (тест авто-перезапуска клиента). |
| `crates\hds-extract\tests\mock_worker_dead.py` | 11 | Заглушка воркера, который падает сразу при старте. |
| `crates\hds-ui\tests\fixtures\mock_anon.py` | 281 | Mock-воркер анонимизации для тестов вкладки «Агент» (A5.2…A5.4). |
| `hds\__init__.py` | 33 | - |
| `hds\config.py` | 235 | Загрузка конфигурации config.yaml (кодировка UTF-8, BOM допускается). |
| `hds\extract_av.py` | 393 | Аудио/видео: ffprobe-метаданные + транскрипция faster-whisper с таймкодами. |
| `hds\extract_static.py` | 123 | MS Project (.mpp, через mpxj/Java) и картинки (EXIF + OCR). |
| `hds\extractors.py` | 295 | Извлечение текста: txt/md/код, PDF, DOCX, XLSX, PPTX (OCR пустых страниц PDF). |
| `hds\lemmatizer.py` | 63 | Лемматизация текста для FTS-индекса и запросов (pymorphy3, русская морфология). |
| `hds\whisper_cpp.py` | 281 | Бэкенд whisper.cpp (внешний CLI) для транскрипции — путь GPU-ускорения |
| `installers\cline_mcp_merge.py` | 133 | Регистрация MCP-сервера disk-search в настройках Cline (Desktop / CLI). |
| `installers\configure_ocr.py` | 320 | OCR (Tesseract) после установки: путь к бинарю + языковые пакеты rus/eng. |
| `sidecar\hds_agent\src\egress.ts` | 78 | egressFetch — единственный сетевой выход SDK (TR-6.1, TR-6.5). |
| `sidecar\hds_agent\src\events.ts` | 124 | Преобразование событий SDK в компактные события протокола §4.3. |
| `sidecar\hds_agent\src\guard.ts` | 128 | hds-guard — проверка путей и политика инструментов (TR-3.4, TR-3.5, TR-3.10 а/б). |
| `sidecar\hds_agent\src\hooks.ts` | 171 | Хуки сессии: hds-guard (beforeTool, TR-3.4/3.5) и фильтр MCP (mcp_out / mcp_in, TR-6.1). Хуки НИКОГДА не бросают: исключение в хуке валит весь |
| `sidecar\hds_agent\src\rpc.ts` | 166 | NDJSON-канал §4.3 поверх stdio (зеркало crates/hds-agent/src/protocol.rs). |
| `sidecar\hds_agent\src\session.ts` | 157 | Сессия агента поверх @cline/sdk (TR-3.2…TR-3.9). |
| `sidecar\hds_agent\src\tools.ts` | 128 | Собственные инструменты воркера (TR-3.5, П-4): office_read / office_edit / office_create и ask_user. Выполнение — только через host_call: файлы Office |
| `sidecar\hds_agent\src\worker.ts` | 266 | hds_agent worker — точка входа (dist/worker.mjs). |
| `sidecar\hds_anonymize\__init__.py` | 8 | Sidecar-воркер анонимизации/деанонимизации документов (P1). |
| `sidecar\hds_anonymize\file_parser.py` | 2082 | Парсеры файлов для извлечения текста |
| `sidecar\hds_anonymize\gliner_engine.py` | 509 | GLiNER NER-движок — in-process NER без внешнего сервера. |
| `sidecar\hds_anonymize\handlers.py` | 1023 | Оркестрация файловых актов анонимизации/деанонимизации (P1). |
| `sidecar\hds_anonymize\morph.py` | 649 | Морфология базы меток v2: склейка словоформ, падежи, суффикс метки. |
| `sidecar\hds_anonymize\name_fixer.py` | 82 | Исправление «слипшихся» ФИО перед анонимизацией (pre-NER). |
| `sidecar\hds_anonymize\natasha_engine.py` | 197 | Natasha/Slovnet NER-движок — специализированный детектор русского текста. |
| `sidecar\hds_anonymize\ner_service.py` | 852 | NER-сервис для извлечения именованных сущностей. |
| `sidecar\hds_anonymize\office_ops.py` | 492 | Операции с документами Office для агента (TR-3.5). |
| `sidecar\hds_anonymize\replacer.py` | 385 | Модуль замены сущностей на токены и обратной де-анонимизации |
| `sidecar\hds_anonymize\schemas.py` | 35 | Схемы данных sidecar-анонимизатора. |
| `sidecar\hds_anonymize\settings.py` | 151 | Настройки sidecar-анонимизатора — замена `anonymizer_proxy/config.py`. |
| `sidecar\hds_anonymize\text_image.py` | 228 | Текстовые образы `pdf`/`pptx`/`mpp` для анонимной зоны (D18). |
| `sidecar\hds_anonymize\vault.py` | 1189 | База меток v2 — единственный модуль доступа к `anonymize.db` (TR-1.1). |
| `sidecar\hds_anonymize\worker.py` | 514 | Sidecar-воркер анонимизации/деанонимизации документов (P1). |
| `sidecar\hds_extract\worker.py` | 208 | Автономный sidecar-воркер извлечения/нормализации (B6, контракт §5 плана). |
| `sidecar\hds_sidecar\__init__.py` | 6 | - |
| `sidecar\hds_sidecar\config.py` | 99 | Пути и конфиг, общие для воркеров (извлечение; транскрибация конфиг не читает). |
| `sidecar\hds_sidecar\fs.py` | 99 | Файловые помощники sidecar: temp, безопасные пути, long-path (Windows). |
| `sidecar\hds_sidecar\progress.py` | 52 | Прогресс и журнал sidecar-воркера — **только в stderr**. |
| `sidecar\hds_sidecar\runtime.py` | 93 | Цикл обслуживания sidecar-воркера: читатель в потоке, idle-timeout, EOF. |
| `sidecar\hds_sidecar\stdio.py` | 98 | Транспорт sidecar-воркера: stdin/stdout, NDJSON, JSON-RPC 2.0. |
| `sidecar\hds_transcribe\align.py` | 291 | Alignment: `native` (word_timestamps GigaAM), `whisperx` и `hybrid` (P2). |
| `sidecar\hds_transcribe\asr_gigaam.py` | 257 | GigaAM-v3 (`e2e_rnnt`) на PyTorch: fp16 CUDA / fp32 CPU + Silero VAD-чанки. |
| `sidecar\hds_transcribe\asr_onnx.py` | 175 | GigaAM ONNX через onnxruntime: EP `cuda|dml|cpu` (DML-safe SessionOptions). |
| `sidecar\hds_transcribe\cache.py` | 107 | Кэш артефактов: `transcript.json` и `diarization.json` (§4.4, §5.2). |
| `sidecar\hds_transcribe\decode.py` | 239 | Декодирование медиа: ffprobe каналов, ffmpeg → float32 16 кГц, `channels`. |
| `sidecar\hds_transcribe\diarize_pyannote.py` | 519 | Диаризация pyannote community-1: exclusive + regular, блоки 15–30 мин, кэш. |
| `sidecar\hds_transcribe\errors.py` | 57 | Структурированные ошибки воркера: `{code, message, hint}` (§5.2). |
| `sidecar\hds_transcribe\fs_compat.py` | 26 | Реэкспорт файловых помощников общего пакета (транскрибация >1 уровня вложенности). |
| `sidecar\hds_transcribe\glossary.py` | 647 | Глоссарий: загрузка `data/glossary.yaml` и детерминированные замены (P3.1/P3.2). |
| `sidecar\hds_transcribe\llm_patch.py` | 1121 | LLM-постобработка (P4.1–P4.4): кандидаты → `llm_host` → валидатор → правки. |
| `sidecar\hds_transcribe\merge.py` | 414 | Word-level merge: слова ASR × turns диаризации → блоки реплик (§4.5). |
| `sidecar\hds_transcribe\models.py` | 218 | Пути моделей, HF-токен и ранняя проверка gated-моделей (§7.3). |
| `sidecar\hds_transcribe\params.py` | 371 | Параметры `transcribe`/`postprocess` — датаклассы, приходят **из Rust**. |
| `sidecar\hds_transcribe\quality.py` | 233 | Флаги качества слов и сводка `alignment_quality` (DoD §16 п. 4). |
| `sidecar\hds_transcribe\spoken.py` | 229 | «Произнесённая форма» текста для CTC-aligner'а (WhisperX + wav2vec2). |
| `sidecar\hds_transcribe\worker.py` | 1125 | Sidecar-воркер транскрибации/диаризации (P1, контракт §5.2). |
| `sidecar\tests\__init__.py` | 1 | - |
| `sidecar\tests\conftest.py` | 16 | pytest/unittest: делаем импортируемыми `hds_sidecar` и `hds_transcribe`. |
| `sidecar\tests\echo_worker.py` | 63 | Минимальный воркер для теста протокола: hello/echo/boom/shutdown. |
| `sidecar\tests\test_align.py` | 159 | Alignment P2.2: сопоставление слов, hybrid-правило, fallback без whisperx. |
| `sidecar\tests\test_anonymize_agent_mode.py` | 435 | Режим `mode: "agent"` в файловых актах (TR-7.4). |
| `sidecar\tests\test_anonymize_morphology.py` | 289 | Морфология (TR-2.1…TR-2.4, правки П-2/П-12) на фикстурах спайка A0. |
| `sidecar\tests\test_anonymize_name_fixer.py` | 160 | Fix «слипшихся» ФИО перед анонимизацией: «ВолодинВ.В.» → «Володин В. В.». |
| `sidecar\tests\test_anonymize_office.py` | 190 | Office-операции агента (TR-3.5): чтение, правка, создание. |
| `sidecar\tests\test_anonymize_optional_categories.py` | 197 | Опциональные категории скрытия (--hide-dates/--hide-numbers/--hide-software/ |
| `sidecar\tests\test_anonymize_path.py` | 105 | `anonymize_path` (TR-7.1, A4.2): имена файлов и папок без PII и без `|`. |
| `sidecar\tests\test_anonymize_reverse.py` | 235 | Обратный путь (TR-7.5/7.7, A4.3): маркер, деанонимизация имён и файла. |
| `sidecar\tests\test_anonymize_roundtrip.py` | 322 | Round-trip по форматам (P1): TXT/MD — байт-в-байт после «анон → деан»; |
| `sidecar\tests\test_anonymize_text_image.py` | 109 | Текстовые образы pdf/pptx/mpp (D18): маркер, разметка, извлечение. |
| `sidecar\tests\test_anonymize_vault.py` | 542 | База меток v2 (TR-1.1…TR-1.6, D3/D4/D19): схема, два уровня, снимок, |
| `sidecar\tests\test_anonymize_worker.py` | 198 | End-to-end тест воркера hds_anonymize (P1): протокол по stdio, |
| `sidecar\tests\test_anonymize_xml.py` | 114 | P1b: XML (MS Project) — приёмка по §5 плана: текст и структура тегов |
| `sidecar\tests\test_cache.py` | 64 | Артефакты кэша: коллизии стемов не перезаписывают чужие transcript/diarization. |
| `sidecar\tests\test_decode.py` | 103 | Каналы: корреляция L/R (auto → downmix/split), решение `auto_channel_decision`. |
| `sidecar\tests\test_diar_blocks.py` | 31 | Блоки диаризации (15–30 мин) и сшивка меток между блоками (§4.4). |
| `sidecar\tests\test_glossary.py` | 293 | Глоссарий (P3.1/P3.2): нормализация, контекст, приоритеты, forbid, замены. |
| `sidecar\tests\test_llm_patch.py` | 661 | P4.7: LLM-патчи без настоящей модели — фейковый OpenAI-совместимый сервер. |
| `sidecar\tests\test_merge.py` | 323 | Unit-тесты merge (§4.5) — без моделей и аудио. |
| `sidecar\tests\test_models.py` | 113 | Пути моделей: закрепление весов GigaAM и HF-кэш рядом с поставкой. |
| `sidecar\tests\test_params.py` | 110 | Разбор параметров задания: параметры приходят из Rust (§5.2). |
| `sidecar\tests\test_postprocess.py` | 181 | `postprocess` (P3.2): замены по словам, edits.json, идемпотентность, лимиты. |
| `sidecar\tests\test_protocol.py` | 122 | Протокол common-пакета: NDJSON, ошибки, изоляция одного запроса, EOF, idle. |
| `sidecar\tests\test_quality.py` | 183 | Флаги слов и `alignment_quality` (DoD §16 п. 4). |
| `sidecar\tests\test_spoken.py` | 43 | «Произнесённая форма» для CTC-aligner'а (P2.2): чистые функции, без моделей. |
| `test_mcp.py` | 29 | Smoke-тест MCP-сервера: подключение клиентом, список инструментов, вызов поиска. |
| `tools\_dbg_vec.py` | 37 | - |
| `tools\bench_paths.py` | 131 | Бенчмарк индексации по продакшн-пути проекта (никаких самодельных пайплайнов). |
| `tools\count_loc.py` | 107 | Подсчёт строк в репозитории по расширениям (только отслеживаемые git файлы). |
| `tools\diag_a1_tokens.py` | 66 | Фаза A1: сколько токенов реально в наших чанках (токенизатор bge-m3). |
| `tools\diag_a2_truncation.py` | 123 | Фаза A2: что происходит с текстом длиннее контекста модели. |
| `tools\diag_a23_engine.py` | 150 | Фаза A2+A3: усечение по контексту и сверка LM Studio против сырого llama.cpp. |
| `tools\diag_a3b_reference.py` | 79 | Фаза A3b (эталон): совпадают ли векторы LM Studio с PyTorch-референсом bge-m3. |
| `tools\diag_index_speed.py` | 164 | Диагностика медленной индексации на второй машине (AMD/Vulkan без CUDA). |
| `tools\docs\check_readme.py` | 185 | Проверка одного источника правды и перекрёстных ссылок документации. |
| `tools\eval_retrieval.py` | 303 | Фаза 0: eval-набор и замер качества поиска (recall@k, MRR, латентность). |
| `tools\make_icon.py` | 68 | Генерация иконки hermes-disk-search: диск/документ + лупа. |
| `tools\parity\agent_a0_gen_project.py` | 519 | Генератор вымышленного проекта внедрения 1С:ERP для спайка A0(10) и приёмки §7. |
| `tools\parity\agent_a0_rag_eval.py` | 195 | Оценка поиска по анонимным образам (S10, первая ступень методики «Оценка RAG»). |
| `tools\parity\agent_a1_stand.py` | 223 | A1 — приёмочный стенд: переанонимизация S10 базой меток v2 (режим agent). |
| `tools\parity\agent_rag_eval.py` | 521 | K1 (A6.8): сравнение агента (А) с `disk-search` и (Б) без него. |
| `tools\parity\arb_scenarios.py` | 628 | ARB-1...6: живая проверка диспетчера VRAM и фасада на реальном `llm-host`. |
| `tools\parity\clip_onnx_w3.py` | 108 | W3/§7: CLIP — экспорт text-ONNX (pooling+Dense) и golden-векторы для паритета Rust. |
| `tools\parity\compare.py` | 110 | Сравнение реализаций с золотыми файлами (W0/§12.1 плана MIGRATION_PLAN_RUST.md). |
| `tools\parity\gen_fixtures.py` | 346 | Генератор фикстур паритет-harness (W0, §4 п.2, §12.1 плана MIGRATION_PLAN_RUST.md). |
| `tools\parity\lemma_baseline.py` | 83 | Корпус и эталон лемматизации для паритет-теста (риск R2, §6 плана). |
| `tools\parity\load5.py` | 592 | M4 T5: load acceptance - N x ask_my_files through MCP /mcp (real RAG). |
| `tools\parity\measure_live.py` | 82 | Серия замеров текущего состояния (2 минуты) в трёх метриках + VRAM. |
| `tools\parity\measure_run.py` | 299 | Замеры памяти W0 (§13.1): сценарии A–D на ИЗОЛИРОВАННОЙ БД. |
| `tools\parity\measure_tree.py` | 164 | Замер памяти сценариев индексации/простоя на ДЕРЕВЕ процесса (W2, задача B-4). |
| `tools\parity\pe_exports.py` | 67 | Список экспортов PE-файла (чистый stdlib) — разведка C-API движка. |
| `tools\parity\pilot_parity.py` | 87 | Пилот паритета индексации B-2 (10 000 файлов): генератор дерева и дифф двух БД. |
| `tools\parity\probe_engine.py` | 51 | Спайк-разведка движка openresearchtools/engine через официальный example-cli (W0 §4 п.8). |
| `tools\parity\probe_engine_args.py` | 61 | Эмпирический подбор аргументов подкоманд example-cli (спайки 5–6 W0). |
| `tools\parity\probe6_devices.py` | 86 | Спайк 6(б): сверка memory_free движка с nvidia-smi в один момент времени. |
| `tools\parity\slim_golden.py` | 44 | Сжатие гигантских золотых файлов (W0 §2): 28 МБ → ~2 МБ для коммита в git. |
| `tools\parity\spike3_sidecar.py` | 206 | Спайк 3 (W0 §4 п.5): портативный sidecar-воркер через uv + антивирус. |
| `tools\parity\spike3_worker.py` | 86 | Пробный sidecar-воркер извлечения (спайк 3, W0 §4 п.5). |
| `tools\parity\spike4_clip_onnx.py` | 177 | Спайк 4 (W0 §4 п.6): CLIP в ONNX Runtime — экспорт и численный паритет. |
| `tools\parity\spike5_compare.py` | 147 | Спайк 5 (продолжение): паритет «движок vs faster-whisper» + VRAM. |
| `tools\parity\spike5_russian.py` | 103 | Спайк 5 (русский паритет): движок против текущего транскрипта из БД (W0 §4 п.7). |
| `tools\parity\spike5_threeway.py` | 80 | Решающий тест спайка 5: три текста на ОДНОМ клипе (движок / faster-whisper / БД). |
| `tools\parity\spike5_whisper.py` | 92 | Спайк 5 (W0 §4 п.7): транскрибация через движок openresearchtools/engine. |
| `tools\parity\spike6_gpu.py` | 133 | Решающий тест для W2: использует ли движок GPU при явном n_gpu_layers? |
| `tools\parity\spike6_gpu_diag.py` | 107 | Диагностика GPU-пути движка (спайк 6в для W2): почему инференс идёт на CPU. |
| `tools\parity\spike6_parity.py` | 194 | Спайк 6(г): численный паритет движка и текущего llama-server (W0 §4 п.8). |
| `tools\parity\spike6_vram.py` | 196 | Спайк 6(в) и спайк 5 (GPU): VRAM при загрузке/выгрузке моделей движком. |
| `tools\parity\spike7_diarization.py` | 113 | Спайк 7 (PLAN_AUTO_TRANSCRIBE, задача T0.1): офлайн-диаризация движка. |

### Installer, launcher and tool scripts

| File (from repo root) | LOC | Purpose |
|---|---|---|
| `hds_bin.ps1` | 46 | Shared binary resolver for the launcher / installer scripts. |
| `install_autostart.ps1` | 92 | Logon autostart for the Rust stack: file watcher + one shared MCP server + the auto-transcription daemon (PLAN_AUTO_TRANSCRIBE). |
| `install_cline.ps1` | 118 | Connect disk-search to Cline Desktop / Cline CLI - can be run at ANY time: before Cline is installed (re-run later) or after. One call of `hds cline-sync` (the same |
| `install_hermes.ps1` | 191 | Connect disk-search to Hermes Desktop - can be run at ANY time:   - before Hermes is installed (just re-run later); |
| `install_privacy_zone.cmd` | 35 | - |
| `install_privacy_zone.ps1` | 350 | install_privacy_zone.ps1 - prepare the anonymous zone of the AI agent (desktop). |
| `installers\build_agent_sidecar.ps1` | 339 | build_agent_sidecar.ps1 - assemble the Node agent sidecar (A3.5, TR-3.1). |
| `installers\build_anonymize_sidecar.ps1` | 181 | build_anonymize_sidecar.ps1 - assemble the anonymization sidecar venv (P6). |
| `installers\build_client_release.ps1` | 100 | Build the THIN CLIENT distribution (M9 / Э9 / W7). |
| `installers\build_rust_release.ps1` | 259 | Build the Rust release binaries and stage a Windows x64 distribution folder (W4). |
| `installers\build_sidecar.ps1` | 122 | build_sidecar.ps1 - assemble a self-contained Python sidecar tree (W4). |
| `installers\build_transcribe_sidecar.ps1` | 120 | build_transcribe_sidecar.ps1 - assemble the transcription sidecar tree (P5.1). |
| `installers\client-install.ps1` | 96 | client-install.ps1 - ONE-COMMAND thin CLIENT installer for Windows (M9). |
| `installers\export_gigaam_onnx.ps1` | 191 | export_gigaam_onnx.ps1 - export GigaAM-v3 to ONNX for the DML/CPU profile (P5.2). |
| `installers\fetch_anonymize_models.ps1` | 279 | fetch_anonymize_models.ps1 - pre-fetch the anonymization models (P6). |
| `installers\fetch_clip_models.ps1` | 67 | fetch_clip_models.ps1 - download the CLIP ONNX models (W4). |
| `installers\fetch_diarization_model.ps1` | 70 | fetch_diarization_model.ps1 - download the Sortformer diarization model (T5). |
| `installers\fetch_engine_runtime.ps1` | 271 | fetch_engine_runtime.ps1 - download/unpack the Openresearchtools engine runtime (W4). |
| `installers\fetch_llm_models.ps1` | 101 | fetch_llm_models.ps1 - download the GGUF models of the shared llama runtime (W4). |
| `installers\fetch_nemotron3_model.ps1` | 136 | fetch_nemotron3_model.ps1 - download the Nemotron-3 diarization model (W6). |
| `installers\fetch_transcribe_models.ps1` | 231 | fetch_transcribe_models.ps1 - pre-fetch the transcription models (P5.3). |
| `installers\fetch_whisper_model.ps1` | 61 | fetch_whisper_model.ps1 - download the whisper GGML model used by ASR (W4). |
| `installers\install_agent_sync_task.ps1` | 127 | install_agent_sync_task.ps1 - register the agent mirror daemon as a logon task (A6.2). |
| `installers\install_app_version.ps1` | 124 | install_app_version.ps1 - install a staged Rust build as a versioned app dir (W4 / MIGRATION_PLAN 10.6). |
| `installers\install_llm_host_task.ps1` | 167 | install_llm_host_task.ps1 -- register the resident `llm-host` as a logon task (A6). |
| `installers\install_server.ps1` | 593 | install_server.ps1 -- server-profile installer for hermes-disk-search (M2 T4, M8 T1). |
| `installers\install_ui_task.ps1` | 69 | install_ui_task.ps1 - register the web UI server as a logon task (W4, optional). |
| `installers\install_windows.ps1` | 9 | Historical entry point: all Windows installation lives in setup.ps1 (repo root). Kept for compatibility - this script just delegates to setup.ps1. |
| `installers\migrate_to_machine_root.ps1` | 287 | migrate_to_machine_root.ps1 - move an existing hermes-disk-search SERVER install from a per-user folder into a machine-wide location, and pull the model/engine |
| `installers\publish_clip_models.ps1` | 75 | publish_clip_models.ps1 - publish the local CLIP ONNX models as release assets (W4). |
| `installers\publish_engine_patch.ps1` | 75 | publish_engine_patch.ps1 - publish the HDS engine patch DLLs as release assets. |
| `installers\sidecar_common.ps1` | 328 | sidecar_common.ps1 - shared helpers for the Python sidecar installers (P5). |
| `installers\update.ps1` | 492 | update.ps1 - replace the installed version with a new one, safely (W4 / MIGRATION_PLAN 10.6). |
| `install-server.cmd` | 53 | - |
| `run_index.ps1` | 18 | Run a one-shot incremental indexing pass (Rust build). ASCII-only on purpose (Windows PowerShell 5.1 reads a BOM-less .ps1 as ANSI). |
| `run_ui.ps1` | 94 | Start the hermes-disk-search web UI (Rust build) and open the browser. Idempotent: if the UI server already answers on the port, the page is just opened. |
| `setup.cmd` | 43 | - |
| `setup.ps1` | 589 | hermes-disk-search - Windows installer for the Rust build (W4). |
| `setup-client.cmd` | 7 | - |
| `setup-client.ps1` | 107 | setup-client.ps1 - thin CLIENT installer for hermes-disk-search (M9 / Э9 / W7). |
| `shortcuts\windows\create_shortcut.ps1` | 22 | Создание ярлыка «Hermes Disk Search» (веб-интерфейс) на рабочем столе и в папке проекта |
| `tools\docs\build_readme.ps1` | 139 | ============================================================================= tools/docs/build_readme.ps1 - one source of truth, two shipped documents |
| `tools\gen_portable_map.ps1` | 268 | gen_portable_map.ps1 - describes everything outside git: portable Node/CPython, the two sidecar venvs, local models, runtime state, releases and build artifacts. |
| `tools\gen_project_map.ps1` | 402 | gen_project_map.ps1 - collects data for PROJECT_MAP.md (tree, public API, deps). |
| `tools\md2docx.ps1` | 192 | md2docx.ps1 - convert a Markdown document from the current folder into DOCX with pandoc (https://pandoc.org - a universal document converter that turns |
| `tools\measure_rss.ps1` | 102 | measure_rss.ps1 — замер резидентной памяти процессов hds (W0, §4 п.1, §12.3). |
| `tools\parity\agent_a0_sdk\s1_run.ps1` | 175 | - |
| `tools\parity\agent_a0_sdk\snapshot_profile.ps1` | 114 | - |
| `tools\parity\facade_smoke.ps1` | 106 | tools/parity/facade_smoke.ps1 -- live check of the llm-host facade (A5). |
| `tools\parity\proc_tree.ps1` | 39 | W0 spike 3: memory of a process TREE (uv venv python.exe is a trampoline). Usage: powershell -NoProfile -File proc_tree.ps1 -RootPid 1234 |
| `tools\parity\resident_smoke.ps1` | 127 | resident_smoke.ps1 -- live check of the resident llm-host (A6). |
| `tools\parity\sample_procs.ps1` | 43 | W0 measurement: one sample of hds processes (WS + PrivateWS + PrivateBytes + VRAM). ASCII-only: PowerShell reads .ps1 without BOM as ANSI, so Cyrillic breaks parsing. |
| `tools\parity\sample_procs_light.ps1` | 35 | W0 measurement (light): быстрый снимок процессов hds — только Get-Process/Win32_Process. Тяжёлый вариант (WorkingSetPrivate через Win32_PerfFormattedData) есть в sample_procs.ps1; |
| `tools\parity\sample_tree.ps1` | 40 | W2 B-4 measurement: memory of a process TREE by root pid. Metrics match W0 (measure_run.py / sample_procs_light.ps1): |
| `update.cmd` | 85 | - |

### Documentation (grouped)

| Group (name regex) | Files | What |
|---|---|---|
| `^PLAN_` | 22 | Plans and accepted decisions (do not rewrite) |
| `^M[0-9]+_` | 26 | Rust-migration stage reports/prompts (M1..M9) |
| `^AGENT_A` | 30 | Agent phases reports, stages and prompts (A0..A6) |
| `^RELEASE_NOTES` | 49 | Release notes |
| `^(DIARIZATION|PYTHON_SIDECAR|TRANSCRIBE_SERVICE|ANONYMIZER_SIDECAR|DOCS_UNIFIED)` | 16 | Subsystem prompts/reports |
| `^README` | 3 | Guides (unified README + pointers) |
| `^(RELEASING|STATUS|NOTICE|MIGRATION_PLAN_RUST)` | 4 | Release process, status, licenses, migration plan |
| `^(cline-rules|hermes-skill)[\\/]` | 5 | Assistant rules and the Hermes skill |
| `^(installers|sidecar|engine-patch|tools)[\\/].*\.md$` | 19 | Local READMEs: installers, sidecar, engine patch, benches |

Files scanned: 897; .rs: 302, .py: 131, scripts: 55, .md: 192.

---

## 4. Публичные интерфейсы и сигнатуры

### 4.1 Типы `struct` / `enum` / `trait`

> Сгенерировано: все `pub struct|enum|trait` в `crates/**` (тесты исключены),
> ключ — путь модуля. Новое после рефакторинга: `hds-app::*`, `hds-mcp::scope`-
> типы, `hds-ui::routes/middleware`, разнесённые подмодули `hds-llama::config`,
> `hds-agent::mirror`/`results`, `hds-index::diag`, `hds-core::config`.

#### Public types (generated)

| Module | Kind | Name |
|---|---|---|
| hds-agent::deanon | struct | DeAnonText |
| hds-agent::deanon | struct | DeAnonymizer |
| hds-agent::env | struct | ChildEnv |
| hds-agent::filter | trait | Labeler |
| hds-agent::filter | struct | NoLabeler |
| hds-agent::filter | struct | Filter |
| hds-agent::filter | enum | Point |
| hds-agent::filter | enum | Source |
| hds-agent::filter | struct | Hit |
| hds-agent::filter | struct | FilterOutcome |
| hds-agent::filter | enum | FilterError |
| hds-agent::gateway | enum | GatewayError |
| hds-agent::gateway | struct | GatewayHost |
| hds-agent::gateway | struct | RefreshState |
| hds-agent::gateway | trait | AskUser |
| hds-agent::gateway | struct | Gateway |
| hds-agent::gateway | struct | NoAskUser |
| hds-agent::gateway | enum | GatewayEvent |
| hds-agent::history | struct | HistoryOutcome |
| hds-agent::history | enum | HistoryError |
| hds-agent::labels | struct | LabelOccurrence |
| hds-agent::labels | struct | LabelRow |
| hds-agent::labels | struct | LabelsReport |
| hds-agent::labels | enum | LabelsError |
| hds-agent::mcp | struct | McpSpec |
| hds-agent::mirror::forward | struct | ScannedFile |
| hds-agent::mirror::forward | enum | Stable |
| hds-agent::mirror | trait | Anonymizer |
| hds-agent::mirror | trait | TextExtractor |
| hds-agent::mirror | struct | LazyAnonymizer |
| hds-agent::mirror | struct | LazyExtractor |
| hds-agent::mirror | enum | MirrorError |
| hds-agent::mirror | struct | SyncReport |
| hds-agent::mirror | struct | Mirror |
| hds-agent::paths | enum | GuardError |
| hds-agent::projects | struct | Project |
| hds-agent::projects | struct | Projects |
| hds-agent::protocol | enum | Up |
| hds-agent::protocol | enum | EgressPoint |
| hds-agent::protocol | enum | HostCall |
| hds-agent::protocol | struct | Provider |
| hds-agent::protocol | enum | Down |
| hds-agent::registry | struct | AgentRegistry |
| hds-agent::registry_db | struct | Artifact |
| hds-agent::registry_db | enum | RegistryError |
| hds-agent::registry_db | struct | ArtifactRegistry |
| hds-agent::registry_db | enum | Kind |
| hds-agent::registry_db | enum | Status |
| hds-agent::remove | struct | RemoveOptions |
| hds-agent::remove | struct | RemoveReport |
| hds-agent::remove | enum | RemoveError |
| hds-agent::results::backup | struct | BackupCopy |
| hds-agent::results::decide | struct | DecisionReport |
| hds-agent::results::decide | enum | ResultsError |
| hds-agent::results::decide | enum | ConflictChoice |
| hds-agent::results::decide | enum | Decision |
| hds-agent::results::journal | struct | DecisionEntry |
| hds-agent::results::journal | enum | MessageKind |
| hds-agent::results::journal | struct | Message |
| hds-agent::results | struct | RefreshReport |
| hds-agent::results | struct | FileInfo |
| hds-agent::results | struct | CompareReport |
| hds-agent::results | struct | VariantPaths |
| hds-agent::results | struct | RebuiltImage |
| hds-agent::run | struct | TurnReport |
| hds-agent::run | struct | RunOptions |
| hds-agent::run | struct | RunPlan |
| hds-agent::secrets | struct | ProviderCreds |
| hds-agent::secrets | enum | SecretsError |
| hds-agent::secrets | struct | Secrets |
| hds-agent::settings | enum | UnknownPolicy |
| hds-agent::settings | struct | SyncSettings |
| hds-agent::settings | struct | AgentSettings |
| hds-agent::validator | struct | Report |
| hds-agent::validator | struct | Inputs |
| hds-agent::validator | struct | Outcome |
| hds-agent::validator | enum | Verdict |
| hds-agent::validator | struct | Check |
| hds-agent::worker | struct | Worker |
| hds-agent::worker | struct | WorkerSpec |
| hds-agent::worker | trait | HostHandler |
| hds-agent::worker | struct | NoHost |
| hds-agent::worker | enum | WorkerError |
| hds-anonymize::client | enum | GpuMode |
| hds-anonymize::client | struct | ClientConfig |
| hds-anonymize::client | struct | MarkerInfo |
| hds-anonymize::client | struct | DeanonymizedPath |
| hds-anonymize::client | struct | Client |
| hds-anonymize::error | struct | AnonymizeError |
| hds-anonymize::error | enum | ErrorKind |
| hds-anonymize::lease | struct | LeaseGuard |
| hds-anonymize::lease | struct | LeaseGrant |
| hds-anonymize::lease | enum | LeaseError |
| hds-anonymize::protocol | struct | TokenCount |
| hds-anonymize::protocol | enum | Mode |
| hds-anonymize::protocol | struct | WarmupResult |
| hds-anonymize::protocol | struct | AnonymizeResult |
| hds-anonymize::protocol | struct | DeanonymizeResult |
| hds-anonymize::protocol | struct | Placeholder |
| hds-anonymize::protocol | struct | Resolved |
| hds-anonymize::protocol | struct | InspectResult |
| hds-anonymize::protocol | struct | SnapshotForm |
| hds-anonymize::protocol | struct | SnapshotLabel |
| hds-anonymize::protocol | struct | Snapshot |
| hds-anonymize::protocol | struct | ProjectLabel |
| hds-anonymize::protocol | struct | MergeRecord |
| hds-anonymize::protocol | struct | ProjectLabels |
| hds-anonymize::protocol | struct | MergeOutcome |
| hds-anonymize::protocol | struct | UnmergeOutcome |
| hds-anonymize::protocol | struct | TextResult |
| hds-anonymize::protocol | struct | LabelForValue |
| hds-anonymize::protocol | struct | TextImageResult |
| hds-anonymize::protocol | struct | OfficeResult |
| hds-anonymize::protocol | struct | HelloInfo |
| hds-anonymize::settings | struct | Settings |
| hds-app::context | struct | AppContext |
| hds-app::search_service | struct | SearchService |
| hds-app::sidecar_pool | struct | PooledSidecar |
| hds-app::sidecar_pool | trait | PoolWorker |
| hds-app::sidecar_pool | struct | SidecarPool |
| hds-cli::cmd::agent_sync | enum | StopReason |
| hds-cli::cmd::agent_sync | struct | StopSignal |
| hds-cli::cmd::agent_sync | enum | PassResult |
| hds-cli::cmd::agent_sync | struct | LoopSummary |
| hds-cli::cmd::agent_sync | struct | SyncLog |
| hds-cli::cmd::agent_sync | struct | SyncArgs |
| hds-cli::cmd::agent_sync | struct | LiveConfig |
| hds-cli::cmd::config | enum | MergeOutcome |
| hds-cli::cmd::config | struct | InitOpts |
| hds-cli::cmd::db_move | struct | MoveDbArgs |
| hds-cli::cmd::db_move | struct | MoveResult |
| hds-cli::cmd::index | struct | IndexOpts |
| hds-cli::cmd::transcribe_check | struct | TranscriptSummary |
| hds-cli::common | struct | TempDir |
| hds-clip::config | struct | ClipConfig |
| hds-clip::lib::lib | struct | Clip |
| hds-clip::text | struct | TextEncoder |
| hds-clip::vision | struct | VisionEncoder |
| hds-core::access | struct | Access |
| hds-core::access | struct | User |
| hds-core::access | struct | Token |
| hds-core::access | struct | AuthCtx |
| hds-core::audit | struct | Audit |
| hds-core::audit | struct | AuditEvent |
| hds-core::cline | struct | ClientTarget |
| hds-core::cline | struct | Step |
| hds-core::cline | struct | Report |
| hds-core::config::desktop | struct | DesktopConfig |
| hds-core::config | enum | Profile |
| hds-core::config | enum | TypedConfig |
| hds-core::config::schema | struct | DbConfig |
| hds-core::config::schema | struct | ChatConfig |
| hds-core::config::schema | struct | SearchConfig |
| hds-core::config::schema | struct | UiConfig |
| hds-core::config::schema | struct | AccessConfig |
| hds-core::config::schema | struct | AgentConfig |
| hds-core::config::schema | enum | RootEntry |
| hds-core::config::schema | struct | IndexConfig |
| hds-core::config::schema | struct | EmbeddingConfig |
| hds-core::config::server | struct | ServerConfig |
| hds-core::db | struct | DbOptions |
| hds-core::db | struct | FileRow |
| hds-core::db | struct | Stats |
| hds-core::error | enum | CoreError |
| hds-core::http | struct | Response |
| hds-core::queue | enum | QueueReject |
| hds-core::queue | struct | HeavyQueue |
| hds-core::queue | struct | QueueTicket |
| hds-core::queue | struct | QueueStats |
| hds-core::queue | struct | UserStat |
| hds-core::queue | enum | QueuePolicy |
| hds-core::queue | struct | QueueConfig |
| hds-core::ratelimit | struct | Limiter |
| hds-core::ratelimit | struct | RateLimit |
| hds-core::roots | struct | Root |
| hds-core::service | struct | ServiceStatus |
| hds-core::service | struct | ControlResult |
| hds-diarize::lib::lib | enum | DiarizeError |
| hds-diarize::merge | struct | AsrSpan |
| hds-diarize::merge | struct | Block |
| hds-diarize::sortformer | struct | Diarizer |
| hds-diarize::sortformer | struct | Turn |
| hds-diarize::sortformer | enum | Device |
| hds-diarize::sortformer | struct | NemotronConfig |
| hds-diarize::vad | struct | TrimConfig |
| hds-diarize::vad | struct | SpeechStats |
| hds-diarize::wav | struct | Wav |
| hds-extract::protocol | struct | Segment |
| hds-extract::protocol | struct | ExtractResult |
| hds-extract::protocol | struct | Capabilities |
| hds-extract::protocol | struct | RpcError |
| hds-extract::worker | struct | Worker |
| hds-extract::worker | struct | WorkerConfig |
| hds-index::autotranscribe | enum | SkipReason |
| hds-index::autotranscribe | enum | Decision |
| hds-index::autotranscribe | struct | ManifestEntry |
| hds-index::autotranscribe | struct | Manifest |
| hds-index::autotranscribe | struct | QJob |
| hds-index::autotranscribe | struct | AutoTranscribeConfig |
| hds-index::autotranscribe | enum | Disposal |
| hds-index::autotranscribe | struct | FileMeta |
| hds-index::chunker | struct | Segment |
| hds-index::chunker | struct | Chunk |
| hds-index::diag::index | enum | Probe |
| hds-index::diag | struct | Check |
| hds-index::diag::transcribe | enum | DiarBackend |
| hds-index::diag::transcribe | enum | NemotronCheck |
| hds-index::diag::transcribe | struct | DiarSummary |
| hds-index::diag::transcribe | struct | TranscribeSummary |
| hds-index::embed | struct | Embedder |
| hds-index::heartbeat | struct | HeartbeatFile |
| hds-index::heartbeat | enum | SessionState |
| hds-index::lag | struct | ProjectLag |
| hds-index::pipeline | enum | ExtractOutcome |
| hds-index::pipeline | struct | RunIndexArgs |
| hds-index::progress | struct | ProgressReporter |
| hds-index::progress | struct | Event |
| hds-index::progress | struct | Inner |
| hds-index::sidecar | trait | Extractor |
| hds-index::sidecar | trait | Lemmatizer |
| hds-index::sidecar | struct | TokenLemmatizer |
| hds-index::sidecar | struct | Sidecar |
| hds-index::transcribe | struct | TranscribeConfig |
| hds-index::transcribe | struct | MediaRouter |
| hds-index::transcribe | struct | TranscribeClient |
| hds-index::transcribe | struct | DiarizationSettings |
| hds-index::transcribe | struct | TranscribeOutcome |
| hds-index::walk | struct | Excludes |
| hds-index::walk | enum | WalkEvent |
| hds-index::walk | struct | WalkOptions |
| hds-index::walk | enum | PreCheck |
| hds-index::walk | struct | IndexLimits |
| hds-index::walk | struct | FileFilter |
| hds-index::watch | struct | WatchLock |
| hds-index::watch | enum | WatchEvent |
| hds-index::watch | struct | WatchState |
| hds-llama::asr_filter | struct | FilterConfig |
| hds-llama::asr_filter | struct | FilterOutcome |
| hds-llama::bridge_audio | struct | BridgeParamsRaw |
| hds-llama::bridge_audio | struct | Bridge |
| hds-llama::bridge_audio | struct | BridgeAudioRawRequestRaw |
| hds-llama::bridge_audio | struct | BridgeJsonResultRaw |
| hds-llama::bridge_audio | struct | BridgeOutcome |
| hds-llama::bridge_audio | struct | BridgeAudio |
| hds-llama::budget | enum | Fit |
| hds-llama::cluster | struct | JsonOutcome |
| hds-llama::cluster | struct | ChatOutcome |
| hds-llama::cluster | struct | InstanceSpec |
| hds-llama::cluster | struct | Device |
| hds-llama::cluster | struct | Cluster |
| hds-llama::cluster | struct | Instance |
| hds-llama::cluster | struct | Metrics |
| hds-llama::config::chat | enum | Mode |
| hds-llama::config::gpu | struct | AccelFacts |
| hds-llama::config::gpu | enum | GpuPolicy |
| hds-llama::config::gpu | struct | GpuConfig |
| hds-llama::config::gpu | struct | GpuDeviceAssignment |
| hds-llama::config::gpu | enum | GpuPreset |
| hds-llama::config | struct | LlmHostConfig |
| hds-llama::config::roles | struct | RoleConfig |
| hds-llama::config::roles | struct | ExtraArgs |
| hds-llama::device | enum | DeviceSelection |
| hds-llama::diar | struct | AsrSettings |
| hds-llama::diar | struct | DiarSettings |
| hds-llama::diar | struct | NemotronTimings |
| hds-llama::diar | struct | NemotronStats |
| hds-llama::diar | enum | Backend |
| hds-llama::diar | struct | TempDir |
| hds-llama::diar | struct | NemotronSettings |
| hds-llama::dispatch | struct | Demand |
| hds-llama::dispatch | struct | InstanceUse |
| hds-llama::dispatch | enum | Action |
| hds-llama::dispatch | enum | Verdict |
| hds-llama::dispatch | struct | Plan |
| hds-llama::engine | struct | Engine |
| hds-llama::engine | struct | ClusterApi |
| hds-llama::engine | struct | EngineCwd |
| hds-llama::error | enum | EngineError |
| hds-llama::facade | trait | Backend |
| hds-llama::facade | struct | ServerConfig |
| hds-llama::facade | enum | Thinking |
| hds-llama::facade | struct | ChatRequest |
| hds-llama::facade | enum | Route |
| hds-llama::facade | struct | Usage |
| hds-llama::ffi | struct | InstanceInfoRaw |
| hds-llama::ffi | struct | InferenceMetricsRaw |
| hds-llama::ffi | struct | ClusterRaw |
| hds-llama::ffi | struct | EmbeddingsRequestRaw |
| hds-llama::ffi | struct | RerankRequestRaw |
| hds-llama::ffi | struct | AudioRawRequestRaw |
| hds-llama::ffi | struct | JsonResultRaw |
| hds-llama::ffi | struct | ChatRequestRaw |
| hds-llama::ffi | struct | ChatResultRaw |
| hds-llama::ffi | struct | DeviceInfoRaw |
| hds-llama::ffi | struct | InstanceParamsRaw |
| hds-llama::gate | struct | Busy |
| hds-llama::gate | struct | Gate |
| hds-llama::gguf | struct | GgufMeta |
| hds-llama::gguf | enum | GgufValue |
| hds-llama::gguf | struct | GgufKv |
| hds-llama::gguf | enum | KvBits |
| hds-llama::gpuattr | struct | VramAttribution |
| hds-llama::host | struct | HostConfig |
| hds-llama::host | struct | LocalStatusArgs |
| hds-llama::host | struct | LocalStatus |
| hds-llama::host | struct | Host |
| hds-llama::host::roles | struct | ClusterShared |
| hds-llama::host::roles | struct | ClusterBackend |
| hds-llama::http | struct | Request |
| hds-llama::http | struct | Response |
| hds-llama::pause | struct | PauseLease |
| hds-llama::pause | struct | HeartbeatState |
| hds-llama::pause | struct | IndexPause |
| hds-llama::registry | struct | PlannedInstance |
| hds-llama::registry | enum | RolePlan |
| hds-llama::resident | struct | PidFile |
| hds-llama::resident | struct | Log |
| hds-llama::resident | struct | Heartbeat |
| hds-llama::runtime | struct | RuntimePaths |
| hds-llama::status | struct | StatusReport |
| hds-llama::status | struct | RoleStatus |
| hds-llama::status | struct | StatusInput |
| hds-llama::vram | struct | VramSnapshot |
| hds-llama::vram | enum | VramSource |
| hds-llama::vram | struct | NvmlProbe |
| hds-llama::vram | struct | EngineDeviceProbe |
| hds-llama::vram | struct | VramSampler |
| hds-llama::vram | trait | VramProbe |
| hds-llama::whisper | struct | Whisper |
| hds-llama::whisper | struct | WhisperSegment |
| hds-llama::whisper | struct | Transcript |
| hds-llama::whisper | struct | DiarizationParams |
| hds-mcp::agent | struct | AgentToken |
| hds-mcp::agent | struct | AgentSecrets |
| hds-mcp::auth | struct | AuthEnv |
| hds-mcp::scope | struct | Scope |
| hds-search::lib::lib | struct | SearchResult |
| hds-search::rag | struct | Answer |
| hds-transcribe::client | struct | ClientConfig |
| hds-transcribe::client | struct | Client |
| hds-transcribe::error | struct | TranscribeError |
| hds-transcribe::error | enum | ErrorKind |
| hds-transcribe::params | struct | AlignParams |
| hds-transcribe::params | struct | DecodeParams |
| hds-transcribe::params | struct | AsrParams |
| hds-transcribe::params | struct | DiarizationParams |
| hds-transcribe::params | struct | MergeParams |
| hds-transcribe::params | struct | TranscribeParams |
| hds-transcribe::params | struct | GlossaryParams |
| hds-transcribe::params | struct | HotwordsParams |
| hds-transcribe::params | struct | LlmParams |
| hds-transcribe::params | struct | PostprocessParams |
| hds-transcribe::params | struct | HelloResult |
| hds-transcribe::params | struct | Word |
| hds-transcribe::params | struct | Block |
| hds-transcribe::params | struct | TranscribeResult |
| hds-transcribe::params | struct | PostprocessResult |
| hds-transcribe::params | struct | AlignQuality |
| hds-transcribe::settings | struct | Settings |
| hds-ui::agent_session | struct | Turn |
| hds-ui::agent_session | enum | AskError |
| hds-ui::agent_session | struct | AskState |
| hds-ui::agent_session | struct | UiAskUser |
| hds-ui::agent_session | struct | AgentApi |
| hds-ui::agent_session | struct | ApiError |
| hds-ui::agent_session | struct | Item |
| hds-ui::anonymize | enum | Action |
| hds-ui::lib::lib | struct | ReqHeaders |
| hds-ui::middleware::auth | enum | GateScope |

### 4.2 Реэкспорты крейтов (`pub use`) — фактическая публичная поверхность

> Сгенерировано: все `pub use` по крейтам. Именно этот слой держит API при
> разрезании модулей (шаги 10–14): внутренние файлы переезжали, `lib.rs`/`mod.rs`
> продолжали реэкспортировать те же имена.

#### Re-exports (generated)

* [hds-agent] `pub use filter::{Filter, FilterError, FilterOutcome, Point, Source};`

* [hds-agent] `pub use gateway::{Gateway, GatewayEvent};`

* [hds-agent] `pub use projects::{Project, Projects};`

* [hds-agent] `pub use registry::AgentRegistry;`

* [hds-agent] `pub use registry_db::{Artifact, ArtifactRegistry, RegistryError};`

* [hds-agent] `pub use remove::{remove_project, RemoveError, RemoveOptions, RemoveReport};`

* [hds-agent] `pub use results::{`

* [hds-agent] `pub use settings::{AgentSettings, SyncSettings, UnknownPolicy};`

* [hds-agent] `pub use worker::{HostHandler, Worker, WorkerEvent, WorkerSpec};`

* [hds-agent] `pub use forward::{wait_stable_at, walk_files, ScannedFile, Stable};`

* [hds-agent] `pub use registry::kind_for;`

* [hds-agent] `pub use backup::{backup_stamp, BackupCopy};`

* [hds-agent] `pub use decide::{normalize_rel, ConflictChoice, Decision, DecisionReport, ResultsError};`

* [hds-agent] `pub use journal::{`

* [hds-agent] `pub use crate::projects::{DEFAULT_MODEL, DEFAULT_PROVIDER};`

* [hds-agent] `pub use crate::protocol::Up as WorkerEvent;`

* [hds-anonymize] `pub use client::{discover_python, Client, ClientConfig, DeanonymizedPath, GpuMode, MarkerInfo};`

* [hds-anonymize] `pub use error::{AnonymizeError, ErrorKind};`

* [hds-anonymize] `pub use folder::list_files;`

* [hds-anonymize] `pub use lease::{LeaseError, LeaseGrant, LeaseGuard};`

* [hds-anonymize] `pub use protocol::{`

* [hds-anonymize] `pub use settings::Settings;`

* [hds-anonymize] `pub use hds_core::labels::LABEL_PATTERN;`

* [hds-anonymize] `pub use hds_core::labels::is_label;`

* [hds-anonymize] `pub use hds_core::labels::label_parts;`

* [hds-app] `pub use context::AppContext;`

* [hds-app] `pub use search_service::{`

* [hds-app] `pub use shared::{app_context, config_fingerprint, fingerprint_of, search_service};`

* [hds-app] `pub use sidecar_pool::{PooledSidecar, SidecarPool, MAX_IDLE, MAX_LIVE};`

* [hds-cli] `pub use hds_agent::run::{`

* [hds-cli] `pub use hds_agent::projects::{DEFAULT_MODEL, DEFAULT_PROVIDER};`

* [hds-cli] `pub use hds_core::service::{daemon_label, daemon_plist, parse_role, service_name, ROLES};`

* [hds-cli] `pub use super::transcribe_check::{`

* [hds-cli] `pub use hds_core::timefmt::{fmt_local_datetime, now_epoch};`

* [hds-cli] `pub use hds_index::diag::{`

* [hds-clip] `pub use config::ClipConfig;`

* [hds-clip] `pub use preprocess::preprocess_image;`

* [hds-clip] `pub use text::TextEncoder;`

* [hds-clip] `pub use vision::VisionEncoder;`

* [hds-core] `pub use desktop::DesktopConfig;`

* [hds-core] `pub use schema::{`

* [hds-core] `pub use server::ServerConfig;`

* [hds-core] `pub use access::{`

* [hds-core] `pub use audit::{Audit, AuditEvent};`

* [hds-core] `pub use cline::{cline_dir, mcp_entry, mcp_url, role_ctx_tokens, sync, Report, Step};`

* [hds-core] `pub use config::{`

* [hds-core] `pub use db::{connect, has_vec, vec_ok, DbError, FileRow, Stats};`

* [hds-core] `pub use error::{CoreError, Result};`

* [hds-core] `pub use labels::{fts_token, is_label, label_parts, normalize_labels, split_labels, LABEL_PATTERN};`

* [hds-core] `pub use net::{real_client_ip, request_scheme, trusted_proxy};`

* [hds-core] `pub use queue::{HeavyQueue, QueueConfig, QueuePolicy, QueueReject, QueueStats, QueueTicket};`

* [hds-core] `pub use roots::{`

* [hds-core] `pub use timefmt::{civil_from_epoch, fmt_local_datetime, now_epoch, stamp_local};`

* [hds-core] `pub use tools::{find_ffmpeg, which};`

* [hds-diarize] `pub use decode::decode_to_wav;`

* [hds-diarize] `pub use merge::{`

* [hds-diarize] `pub use ort_env::{ort_env, ort_env_clone};`

* [hds-diarize] `pub use sortformer::{`

* [hds-diarize] `pub use vad::{leading_silence_samples, speech_stats, SpeechStats, TrimConfig};`

* [hds-diarize] `pub use wav::{`

* [hds-extract] `pub use protocol::{Capabilities, ExtractResult, RpcError, Segment, PROTOCOL_VERSION};`

* [hds-extract] `pub use worker::{discover_python, discover_python_with, Worker, WorkerConfig};`

* [hds-index] `pub use hds_core::tools::which;`

* [hds-index] `pub use agent::{check_agent, check_agent_for};`

* [hds-index] `pub use gpu::check_gpu_observability;`

* [hds-index] `pub use index::{`

* [hds-index] `pub use transcribe::{`

* [hds-index] `pub use autotranscribe::{`

* [hds-index] `pub use chunker::{make_chunks, Chunk, Segment, DEFAULT_OVERLAP, DEFAULT_SIZE};`

* [hds-index] `pub use embed::{vector_blob, Embedder};`

* [hds-index] `pub use hash::{content_hash, hash_of_parts, HASH_WINDOW};`

* [hds-index] `pub use heartbeat::{index_running, session_state, HeartbeatFile, SessionState};`

* [hds-index] `pub use kinds::{kind_of, Kind, MEDIA_KINDS};`

* [hds-index] `pub use lag::{project_lag, ProjectLag, PENDING_PATHS_LIMIT};`

* [hds-index] `pub use pipeline::{process_file, run_index, RunIndexArgs};`

* [hds-index] `pub use progress::ProgressReporter;`

* [hds-index] `pub use sidecar::{Extractor, Lemmatizer, Sidecar, TokenLemmatizer};`

* [hds-index] `pub use transcribe::{`

* [hds-index] `pub use walk::{walk_files, Excludes, FileFilter, IndexLimits, PreCheck, WalkEvent, WalkOptions};`

* [hds-index] `pub use watch::{run_watch, WatchEvent, WatchLock, WatchState};`

* [hds-llama] `pub use chat::Mode;`

* [hds-llama] `pub use gpu::{AccelFacts, GpuConfig, GpuDeviceAssignment, GpuPolicy, GpuPreset};`

* [hds-llama] `pub use roles::{parse_extra_args, parse_kv_type, ExtraArgs, RoleConfig};`

* [hds-llama] `pub use whisper::TRANSCRIBE_ROLE;`

* [hds-llama] `pub use roles::{`

* [hds-llama] `pub use asr_filter::{drop_silent_segments, FilterConfig, FilterOutcome};`

* [hds-llama] `pub use bridge_audio::{BridgeAudio, BridgeOutcome};`

* [hds-llama] `pub use budget::{check_fit, estimate_need_mib, kv_cache_mib, Fit};`

* [hds-llama] `pub use cluster::{ChatOutcome, Cluster, Device, Instance, InstanceSpec, JsonOutcome, Metrics};`

* [hds-llama] `pub use config::{GpuConfig, GpuPolicy, LlmHostConfig, Mode, RoleConfig};`

* [hds-llama] `pub use device::{selection_from_config_index, DeviceSelection};`

* [hds-llama] `pub use diar::{Backend as DiarBackend, DiarSettings};`

* [hds-llama] `pub use dispatch::{plan_indexing, plan_query, Action, Demand, InstanceUse, Plan, Verdict};`

* [hds-llama] `pub use engine::{ClusterApi, Engine};`

* [hds-llama] `pub use engine_dir::{find_engine_dir, ENGINE_LIB};`

* [hds-llama] `pub use error::{EngineError, Result};`

* [hds-llama] `pub use facade::{route, ChatRequest, Route, Thinking, Usage};`

* [hds-llama] `pub use gguf::{read_meta, GgufMeta, KvBits};`

* [hds-llama] `pub use host::{Host, HostConfig, LocalStatus, LocalStatusArgs};`

* [hds-llama] `pub use http::client_json;`

* [hds-llama] `pub use pause::{read_heartbeat, IndexPause, PauseLease};`

* [hds-llama] `pub use registry::{plan, plan_strict, PlannedInstance, RolePlan};`

* [hds-llama] `pub use resident::{Log, PidFile};`

* [hds-llama] `pub use runtime::{read_current, resolve_model, runtime_dir, RuntimePaths};`

* [hds-llama] `pub use status::StatusReport;`

* [hds-llama] `pub use vram::{NvmlProbe, VramProbe, VramSampler, VramSnapshot, VramSource};`

* [hds-llama] `pub use whisper::{parse_srt, Transcript, Whisper, WhisperSegment};`

* [hds-mcp] `pub use agent::{AgentSecrets, AgentToken};`

* [hds-mcp] `pub use auth::{resolve_bearer, AuthEnv};`

* [hds-mcp] `pub use http::{is_heavy_request, run_http, run_http_listener};`

* [hds-mcp] `pub use scope::Scope;`

* [hds-mcp] `pub use server::{handle, handle_line, handle_scoped, run_stdio, AGENT_INSTRUCTIONS};`

* [hds-search] `pub use fts::{find_tokens, fts_query, fts_search_ids, fts_tokens, lemmatize_token};`

* [hds-search] `pub use rag::{ask, build_context, Answer};`

* [hds-search] `pub use snippet::{format_location, make_snippet};`

* [hds-transcribe] `pub use client::{discover_python, Client, ClientConfig};`

* [hds-transcribe] `pub use error::{ErrorKind, TranscribeError};`

* [hds-transcribe] `pub use params::{`

* [hds-transcribe] `pub use settings::Settings;`

* [hds-ui] `pub use hds_app::{app_context, config_fingerprint, search_service};`

### 4.3 Схемы БД

Схемы рефакторинг не менял (перенос кода без изменения SQL).

#### `index.db` — база поиска (`crates/hds-core/src/db.rs`, константа `SCHEMA`)

```sql
CREATE TABLE files(
  id INTEGER PRIMARY KEY, path TEXT UNIQUE NOT NULL, ext TEXT, kind TEXT,
  size INTEGER, mtime REAL, content_hash TEXT, status TEXT DEFAULT 'new',
  error TEXT, chunk_count INTEGER DEFAULT 0, indexed_at REAL, project TEXT);
CREATE INDEX idx_files_kind / idx_files_hash / idx_files_status / idx_files_project;

CREATE TABLE chunks(
  id INTEGER PRIMARY KEY,
  file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  ord INTEGER, page INTEGER, t_start REAL, t_end REAL, text TEXT NOT NULL);
CREATE INDEX idx_chunks_file ON chunks(file_id);

CREATE VIRTUAL TABLE chunks_fts USING fts5(text);
CREATE VIRTUAL TABLE chunks_vec USING vec0(embedding float[{dim}]);   -- dim = embedding.dim (bge-m3 = 1024)
CREATE VIRTUAL TABLE images_vec USING vec0(embedding float[512]);      -- CLIP_DIM
CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
```

#### `data/anonymize.db` — база меток v2 (`sidecar/hds_anonymize/vault.py`, TR-1.2)

```sql
meta(key PK, value NOT NULL)                       -- schema_version=2, rev
-- уровень 0: сущности (исходные значения живут только здесь)
entities(id PK AUTOINCREMENT, type, n, norm_key, ts,
         UNIQUE(type,n), UNIQUE(type,norm_key))
forms(id PK AUTOINCREMENT, entity_id -> entities(id), value, gram NULL,
      origin CHECK IN ('seen','derived'), UNIQUE(entity_id,value))
global_counters(type PK, last DEFAULT 0)
-- уровень 1: метки проектов, связанные с глобальными
projects(id TEXT PK, ts)
labels(project_id, entity_id -> entities(id), type, n, ts,
       PRIMARY KEY(project_id,entity_id), UNIQUE(project_id,type,n))
counters(project_id, type, last, PRIMARY KEY(project_id,type))
aliases(project_id NULL, type, n, entity_id)       -- след «Объединить метки»
merge_log(id PK AUTOINCREMENT, project_id, ts, keep_type, keep_n, keep_entity,
          dropped, forms_before)                   -- журнал склеек («Разъединить»)
keep_terms(value TEXT PRIMARY KEY)                 -- «не анонимизировать» (D19)
```

#### `data/agent/registry/<P>.db` — реестр артефактов (`crates/hds-agent/src/registry_db.rs`, `SCHEMA_VERSION = 1`)

```sql
CREATE TABLE artifacts(
  id INTEGER PRIMARY KEY, orig_rel TEXT NOT NULL UNIQUE, anon_rel TEXT NOT NULL,
  kind TEXT NOT NULL,                 -- image | text_image | agent_new | attachment | unknown
  orig_sha256 TEXT, anon_sha256_issued TEXT, anon_sha256_seen TEXT,
  status TEXT NOT NULL,               -- synced | pending_accept | orphan | error | too_big | unsupported
  ts REAL NOT NULL);
CREATE INDEX artifacts_anon / artifacts_status;
```

### 4.4 API-контракты

#### 4.4.1 MCP (`crates/hds-mcp/src/schema.rs`, фильтрация — `scope.rs`)

| Инструмент | Вход | Выход | Маршрут |
|---|---|---|---|
| `search_local_files` | `query: string`, `limit: int = 8`, `kinds: string = ""` | фрагменты с путями, страницами, таймкодами | `/mcp` и `/mcp/agent/<P>` |
| `ask_my_files` | `question: string`, `limit: int = 8` | ответ локальной модели со ссылками `[N]` | только `/mcp` |
| `index_status` | — | файлы, ошибки, идёт ли индексация | оба |
| `start_indexing` | `full: bool = false` | запуск индексации в фоне | только `/mcp` (admin) |
| `stop_indexing` | — | мягкая остановка | только `/mcp` (admin) |
| `reindex_path` | `path: string` | переиндексация файла/папки | только `/mcp` (admin) |

`AGENT_TOOLS = ["search_local_files", "index_status"]`. Схемы инструментов и
`limit 1…30` — контракт, рефакторинг их не менял; `Scope` вынесен в отдельный
модуль (`hds-mcp::scope`), поэтому `schema` больше не зависит от `server`.

#### 4.4.2 HTTP страницы управления (`crates/hds-ui/src/routes/*`)

| Группа | Маршруты | Файл |
|---|---|---|
| Состояние/настройки | `GET /api/status`, `GET /api/config`, `GET /api/diagnostics`, `POST /api/roots/save`, `POST /api/config/{excludes,anonymize-dirs,transcribe-dirs}`, `POST /api/chat-model[/set]`, `POST /api/cline/sync` | `routes/status.rs` |
| Индексация | `POST /api/index/{start,stop,pause,resume}`, `POST /api/watch/daemon` | `lib.rs` |
| Поиск/ответы | `GET/POST /api/search`, `POST /api/ask`, `GET /api/tree` | `routes/search.rs` |
| Анонимизация | `GET /api/anonymize/{ls,browse,status}`, `POST /api/anonymize/run` | `anonymize.rs` |
| Транскрибация | `GET /api/transcribe/{list,file,speakers}`, `POST /api/transcribe/{apply,daemon}` | `transcribe.rs` |
| MCP / llm-host | `POST /api/mcp`, `POST /api/mcp-http`, `POST /api/llm-host/{job,restart}` | `lib.rs` |
| Агент (только desktop) | `/api/agent/*` (projects, state, files, events, settings, pending, compare, backups, labels, preview, decision, restore, rebuild, relink, project/rm, …) | `routes/agent.rs` |
| Доступ (server) | `POST /api/auth/login`, `GET /api/user/{me,client}`, `GET /api/access/users`, `POST /api/access/user/{add,del,passwd,grant}`, `POST /api/access/token/{new,revoke}` | `user.rs` |

Гейты: одна точка — `middleware::auth::auth_gate(GateScope::{Admin,User})`
(loopback + Bearer + аудит отказов) и `middleware::csrf::csrf_ok` на всех POST,
кроме `/api/auth/login`. В server-сборке маршруты агента **не компилируются**
(`cfg(all(feature = "desktop", not(feature = "server")))`), т.е. 404, а не 403.

#### 4.4.3 `llm_host` (`crates/hds-llama`)

| Группа | Маршруты |
|---|---|
| OpenAI-совместимые | `POST /v1/chat/completions`, `POST /v1/embeddings`, `POST /v1/rerank`, `POST /v1/audio/transcriptions`, `GET /v1/models`, `GET /v1/health`, `GET /v1/props` |
| Внутренние (loopback) | `POST /internal/{status,load,unload,stop,devices,transcribe,anon/enter,anon/exit}` |

`/internal/anon/enter|exit` — аренда GPU для анонимизации: `{granted, gpu_mem_limit_mb}`,
занято → `503 gpu_busy`. Конфиг (`llm_server.*`/`llm.*`/`gpu.*`) разбирается
`hds-llama::config` (`chat`, `roles`, `gpu`, `whisper` + общая сборка в `mod`).

#### 4.4.4 Sidecar-воркеры (JSON-RPC 2.0, NDJSON, `PROTOCOL 1`)

| Воркер | Методы |
|---|---|
| `hds_extract` | `hello`, `extract` (клиент — `hds-extract`; в `hds` держится пулом `hds-app::sidecar_pool`) |
| `hds_anonymize` | `hello`, `warmup`, `inspect`, `anonymize`, `anonymize_values`, `anonymize_text`, `anonymize_path`, `deanonymize`, `deanonymize_values`, `deanonymize_path`, `text_image`, `read_marker`, `image_map`, `label_for_value`, `vault_snapshot`, `vault_rev`, `vault_project_labels`, `vault_drop_project`, `vault_stats`, `merge_entities`, `unmerge_entities`, `keep_terms_list`, `keep_term_add`, `office_read`, `office_edit`, `office_create`, `shutdown` |
| `hds_transcribe` | `hello`, `probe`, `transcribe`, `shutdown` |
| `hds_agent` (Node) | hds → агент: `hello`, `start`, `send`, `abort`, `stop`, `shutdown`; агент → hds: нотификация `event` и встречные `host_call`: `egress_check`, `office_read`, `office_edit`, `office_create`, `ask_user` |

#### 4.4.5 CLI (`crates/hds-cli/src/main.rs`)

```text
index | watch | status | search | ask | check | stop | reindex | reindex-fts | forget | clip-index
transcribe-check (= whisper-check) | transcribe-watch | transcribe-once | transcribe-stop
mcp | mcp-http {check|start|stop|status|restart|run} | ui | cline-sync | db-move
anon {anonymize|values|deanon|deanon-values|inspect|warmup|check|agent|text-image|snapshot|keep|merge}
agent {init|token|check|project add|list|rm|run|history clear|sync
       |result accept|reject|conflict|restore|rebuild|relink}
user | token | login | service {run|install|uninstall|start|stop|status|root} | config init
```

`hds search`/`hds ask` пока собирают поиск сами (`cmd/search.rs`, `cmd/ask.rs`) —
это единственное оставшееся место дублирования, долг `B-1`.

---

## 5. Граф зависимостей

Три уровня: (а) крейты по `Cargo.toml`; (б) модули по `use crate::`/`use super::`
— **239** уникальных рёбер; (в) кандидаты в God Objects по метрике
`LOC/100 + pub + 3·fan-in + 2·fan-out`.

Крейтовый граф ацикличен (этого требует Rust). Направление зависимостей после
рефакторинга: `hds-core` — база; `hds-extract`/`hds-anonymize`/`hds-transcribe`/
`hds-clip`/`hds-ort` — инфраструктура; `hds-index`/`hds-search`/`hds-agent`/
`hds-diarize` — домен; `hds-app` — прикладной слой поверх них; `hds-ui`/`hds-mcp`/
`hds-cli` — интерфейсы.

### 5.1 Crate level (Cargo.toml)

| Crate | Internal crates it depends on |
|---|---|
| hds-agent | hds-anonymize, hds-core, hds-extract |
| hds-anonymize | hds-core, hds-extract |
| hds-app | hds-agent, hds-anonymize, hds-core, hds-extract, hds-index, hds-search |
| hds-cli | hds-agent, hds-anonymize, hds-clip, hds-core, hds-diarize, hds-extract, hds-index, hds-mcp, hds-search, hds-transcribe, hds-ui |
| hds-clip | hds-core, hds-ort |
| hds-core | - |
| hds-diarize | hds-ort |
| hds-extract | hds-core |
| hds-index | hds-agent, hds-anonymize, hds-clip, hds-core, hds-diarize, hds-extract, hds-transcribe |
| hds-llama | hds-diarize |
| hds-mcp | hds-app, hds-core, hds-extract, hds-index, hds-search |
| hds-ort | - |
| hds-search | hds-clip, hds-core, hds-index |
| hds-transcribe | hds-core, hds-extract |
| hds-ui | hds-agent, hds-anonymize, hds-app, hds-core, hds-extract, hds-index, hds-llama, hds-search |
| parity | - |

### 5.2 Module edges (`use crate::...` / `use super::...`)

An edge = one module uses another. Unique edges: 239.

| Module (from) | Uses (to) |
|---|---|
| hds-agent::deanon | hds-agent::registry_db |
| hds-agent::factory | hds-agent::mirror |
| hds-agent::gateway | hds-agent::deanon, hds-agent::filter, hds-agent::history, hds-agent::paths, hds-agent::protocol, hds-agent::worker |
| hds-agent::history | hds-agent::filter |
| hds-agent::labels | hds-agent::mirror, hds-agent::registry_db, hds-agent::validator |
| hds-agent::mcp | hds-agent::secrets |
| hds-agent::mirror | hds-agent::registry_db, hds-agent::settings |
| hds-agent::mirror::forward | hds-agent::mirror::registry, hds-agent::registry_db, hds-agent::settings |
| hds-agent::mirror::registry | hds-agent::registry_db |
| hds-agent::mirror::reverse | hds-agent::mirror, hds-agent::mirror::forward, hds-agent::registry_db |
| hds-agent::projects | hds-agent::settings |
| hds-agent::registry | hds-agent::deanon, hds-agent::env, hds-agent::filter, hds-agent::gateway, hds-agent::protocol, hds-agent::settings, hds-agent::worker |
| hds-agent::remove | hds-agent::secrets |
| hds-agent::results | hds-agent::mirror, hds-agent::registry_db |
| hds-agent::results::backup | hds-agent::mirror, hds-agent::registry_db, hds-agent::results::decide |
| hds-agent::results::decide | hds-agent::mirror, hds-agent::registry_db, hds-agent::results::backup |
| hds-agent::results::journal | hds-agent::mirror, hds-agent::registry_db, hds-agent::results::backup, hds-agent::results::decide |
| hds-agent::run | hds-agent::env, hds-agent::filter, hds-agent::history, hds-agent::mcp, hds-agent::projects, hds-agent::protocol, hds-agent::rules, hds-agent::secrets, hds-agent::settings, hds-agent::worker |
| hds-agent::validator | hds-agent::mirror, hds-agent::registry_db |
| hds-agent::worker | hds-agent::protocol |
| hds-anonymize::client | hds-anonymize::error, hds-anonymize::lease, hds-anonymize::protocol, hds-anonymize::settings |
| hds-anonymize::lease | hds-anonymize::error |
| hds-app::context | hds-app::sidecar_pool |
| hds-app::search_service | hds-app::context |
| hds-app::shared | hds-app::context, hds-app::search_service |
| hds-cli::cmd::agent | hds-cli::support |
| hds-cli::cmd::agent_result | hds-cli::cmd::agent_sync |
| hds-cli::cmd::agent_sync | hds-cli::cmd |
| hds-cli::cmd::ask | hds-cli::support |
| hds-cli::cmd::clip_index | hds-cli::support |
| hds-cli::cmd::forget | hds-cli::support |
| hds-cli::cmd::index | hds-cli::support |
| hds-cli::cmd::reindex | hds-cli::support |
| hds-cli::cmd::reindex_fts | hds-cli::support |
| hds-cli::cmd::search | hds-cli::support |
| hds-cli::cmd::status | hds-cli::support |
| hds-cli::cmd::transcribe | hds-cli::cmd |
| hds-cli::cmd::watch | hds-cli::support |
| hds-clip::vision | hds-clip::preprocess |
| hds-core::access | hds-core::config, hds-core::error |
| hds-core::audit | hds-core::config |
| hds-core::client | hds-core::config |
| hds-core::cline | hds-core::config |
| hds-core::config | hds-core::error |
| hds-core::config::desktop | hds-core::config, hds-core::config::schema |
| hds-core::config::server | hds-core::config, hds-core::config::schema |
| hds-core::db | hds-core::error |
| hds-core::http | hds-core::error |
| hds-core::net | hds-core::config |
| hds-core::queue | hds-core::config |
| hds-core::ratelimit | hds-core::config |
| hds-core::roots | hds-core::config |
| hds-core::tools | hds-core::config |
| hds-extract::worker | hds-extract::protocol |
| hds-index::autotranscribe | hds-index::kinds, hds-index::transcribe, hds-index::watch |
| hds-index::diag::agent | hds-index::diag::index |
| hds-index::diag::gpu | hds-index::diag |
| hds-index::diag::index | hds-index::Sidecar |
| hds-index::lag | hds-index::hash, hds-index::heartbeat, hds-index::kinds, hds-index::pipeline, hds-index::walk |
| hds-index::pipeline | hds-index::chunker, hds-index::embed, hds-index::hash, hds-index::heartbeat, hds-index::kinds, hds-index::progress, hds-index::sidecar, hds-index::walk |
| hds-index::sidecar | hds-index::chunker |
| hds-index::transcribe | hds-index::chunker, hds-index::embed, hds-index::kinds, hds-index::sidecar |
| hds-index::walk | hds-index::kinds |
| hds-index::watch | hds-index::embed, hds-index::pipeline, hds-index::sidecar |
| hds-llama::asr_filter | hds-llama::whisper |
| hds-llama::bridge_audio | hds-llama::engine_dir, hds-llama::error |
| hds-llama::budget | hds-llama::gguf |
| hds-llama::cluster | hds-llama::engine, hds-llama::error, hds-llama::ffi |
| hds-llama::config | hds-llama::error, hds-llama::ffi |
| hds-llama::config::gpu | hds-llama::cluster, hds-llama::config::whisper, hds-llama::device, hds-llama::vram |
| hds-llama::config::roles | hds-llama::config::gpu, hds-llama::config::whisper, hds-llama::ffi |
| hds-llama::device | hds-llama::cluster, hds-llama::error |
| hds-llama::diar | hds-llama::asr_filter, hds-llama::whisper |
| hds-llama::dispatch | hds-llama::cluster, hds-llama::config, hds-llama::ffi, hds-llama::pause |
| hds-llama::engine | hds-llama::engine_dir, hds-llama::error, hds-llama::ffi |
| hds-llama::engine_dir | hds-llama::error |
| hds-llama::facade | hds-llama::error, hds-llama::http |
| hds-llama::gguf | hds-llama::error |
| hds-llama::host | hds-llama::cluster, hds-llama::config, hds-llama::dispatch, hds-llama::error, hds-llama::facade, hds-llama::gate, hds-llama::pause, hds-llama::registry, hds-llama::resident, hds-llama::runtime, hds-llama::status, hds-llama::vram |
| hds-llama::host::facade | hds-llama::asr_filter, hds-llama::config, hds-llama::diar, hds-llama::dispatch, hds-llama::error, hds-llama::facade, hds-llama::host, hds-llama::host::roles, hds-llama::pause, hds-llama::status, hds-llama::whisper |
| hds-llama::host::lifecycle | hds-llama::budget, hds-llama::cluster, hds-llama::config, hds-llama::device, hds-llama::diar, hds-llama::Engine, hds-llama::error, hds-llama::facade, hds-llama::gguf, hds-llama::host::roles, hds-llama::pause, hds-llama::registry, hds-llama::resident, hds-llama::runtime, hds-llama::vram |
| hds-llama::host::roles | hds-llama::budget, hds-llama::cluster, hds-llama::config, hds-llama::diar, hds-llama::dispatch, hds-llama::error, hds-llama::facade, hds-llama::gguf, hds-llama::pause, hds-llama::registry, hds-llama::resident, hds-llama::vram |
| hds-llama::http | hds-llama::error |
| hds-llama::registry | hds-llama::cluster, hds-llama::config, hds-llama::device, hds-llama::error, hds-llama::runtime |
| hds-llama::resident | hds-llama::error |
| hds-llama::runtime | hds-llama::error |
| hds-llama::status | hds-llama::cluster, hds-llama::config, hds-llama::dispatch, hds-llama::ffi, hds-llama::pause, hds-llama::registry, hds-llama::vram |
| hds-llama::vram | hds-llama::cluster, hds-llama::error |
| hds-llama::whisper | hds-llama::bridge_audio, hds-llama::error |
| hds-mcp::http | hds-mcp::auth, hds-mcp::server |
| hds-mcp::schema | hds-mcp::auth, hds-mcp::scope, hds-mcp::tools |
| hds-mcp::server | hds-mcp::schema, hds-mcp::scope |
| hds-search::rag | hds-search::snippet |
| hds-search::snippet | hds-search::fts |
| hds-transcribe::client | hds-transcribe::error, hds-transcribe::params |
| hds-transcribe::settings | hds-transcribe::params |
| hds-ui::agent | hds-ui::agent_session |
| hds-ui::routes::agent | hds-ui::agent |

### 5.3 Циклы

**Циклов нет.** Единственный, что был до рефакторинга
(`hds-mcp::server → schema → server::Scope`), разорван на шаге 1:

```text
до:   hds-mcp::server ──► hds-mcp::schema ──► hds-mcp::server   (цикл)
после: hds-mcp::server ──► hds-mcp::schema ──► hds-mcp::scope
              └──────────► hds-mcp::scope            ▲
                                                     └── hds-mcp::auth
```

Проверка по рёбрам §5.2: `hds-mcp::schema` использует `auth`, `scope`, `tools`
(и **не** использует `server`); `hds-mcp::server` использует `schema`, `scope`.
Остальные крейты — дерево без обратных рёбер (см. §5.1).

### 5.4 God-object кандидаты

| Модуль | LOC | pub | fan-in | fan-out |
|---|---|---|---|---|
| hds-core::config (`crates\hds-core\src\config\mod.rs`) | 836 | 43 | 11 | 1 |
| hds-llama::host (`crates\hds-llama\src\host\mod.rs`) | 1144 | 44 | 1 | 12 |
| hds-ui::agent (`crates\hds-ui\src\agent.rs`) | 2672 | 47 | 1 | 1 |
| hds-agent::mirror (`crates\hds-agent\src\mirror\mod.rs`) | 1952 | 28 | 8 | 2 |
| hds-agent::registry_db (`crates\hds-agent\src\registry_db.rs`) | 887 | 33 | 11 | 0 |
| hds-ui::agent_session (`crates\hds-ui\src\agent_session.rs`) | 1869 | 52 | 1 | 0 |
| hds-llama::dispatch (`crates\hds-llama\src\dispatch.rs`) | 1178 | 41 | 4 | 4 |
| hds-llama::facade (`crates\hds-llama\src\facade.rs`) | 1521 | 40 | 4 | 2 |
| hds-llama::host::roles (`crates\hds-llama\src\host\roles.rs`) | 1440 | 26 | 2 | 12 |
| hds-llama::cluster (`crates\hds-llama\src\cluster.rs`) | 566 | 30 | 9 | 3 |
| hds-index::autotranscribe (`crates\hds-index\src\autotranscribe.rs`) | 1575 | 46 | 0 | 3 |
| hds-ui::lib::lib (`crates\hds-ui\src\lib.rs`) | 2641 | 39 | 0 | 0 |
| hds-index::transcribe (`crates\hds-index\src\transcribe.rs`) | 1478 | 37 | 1 | 4 |
| hds-anonymize::client (`crates\hds-anonymize\src\client.rs`) | 723 | 45 | 0 | 4 |
| hds-index::pipeline (`crates\hds-index\src\pipeline.rs`) | 941 | 28 | 2 | 8 |
| hds-agent::gateway (`crates\hds-agent\src\gateway.rs`) | 1112 | 31 | 1 | 6 |
| hds-llama::error (`crates\hds-llama\src\error.rs`) | 65 | 2 | 18 | 0 |
| hds-llama::resident (`crates\hds-llama\src\resident.rs`) | 482 | 40 | 3 | 1 |
| hds-cli::cmd::agent_sync (`crates\hds-cli\src\cmd\agent_sync.rs`) | 1771 | 31 | 1 | 1 |
| hds-llama::ffi (`crates\hds-llama\src\ffi.rs`) | 230 | 32 | 6 | 0 |
| hds-llama::vram (`crates\hds-llama\src\vram.rs`) | 640 | 26 | 5 | 2 |
| hds-agent::run (`crates\hds-agent\src\run.rs`) | 664 | 24 | 0 | 10 |
| hds-llama::config (`crates\hds-llama\src\config\mod.rs`) | 841 | 17 | 7 | 2 |
| hds-anonymize::protocol (`crates\hds-anonymize\src\protocol.rs`) | 684 | 39 | 1 | 0 |
| hds-llama::lib::lib (`crates\hds-llama\src\lib.rs`) | 77 | 47 | 0 | 0 |

Score = LOC/100 + pub + 3*fan-in + 2*fan-out. Порог внимания прежний:
файл > 1500 LOC **и** `pub` > 30, либо `fan-in` ≥ 4 при `pub` > 25.

---

## 6. Выводы

### 6.1 Что дал рефакторинг (метрики §4 плана)

| Метрика | До (PROJECT_MAP.md) | После | Чем подтверждено |
|---|---|---|---|
| Циклические зависимости | 1 (`hds-mcp::server ↔ schema`) | **0** | §5.3 (рёбра модулей) |
| God objects из списка плана | 7 | **6 разрезаны**: `diag` 4789 → max 1026, `host` 4299 → max 1440, `results` 3106 → 1492, `mirror` 3024 → прод 726 (+тесты 1225), `config` 1827 → max 572, `hds-mcp::tools` 462 → 353; `hds-ui::lib` 3093 → **2640** (шаг 4: `routes/{search,status,agent}`, `middleware/{auth,csrf}`, маршруты агента вне server) | §5.4, §6.2 |
| Дублирование поиска | 3 места (UI, MCP, CLI) | **1 место** (`hds_app::SearchService`); CLI — долг `B-1` | §2.2, §5.1 (`hds-ui → hds-app`, `hds-mcp → hds-app`) |
| Типизация конфига | `serde_yaml::Value` + `dig()` | `DesktopConfig`/`ServerConfig`/`ConfigSchema` + `TypedConfig`, `dig()` сохранён | §4.1 (`hds-core::config::*`), §4.2 |
| Маршруты агента в server-сборке | присутствуют, отдают 403 | **отсутствуют** (compile-time) | §2.2, §4.4.2 |
| Sidecar на запрос | запуск/остановка воркера | **пул** (`acquire`/`release`, RAII) | §1.3, §4.1 (`hds-app::sidecar_pool`) |
| Единый шаблон конфига | два файла (`config.example.yaml`, `server_config.example.yaml`) | один + `hds config init --profile` | §4.4.5 |

### 6.2 Файлы > 1500 LOC и почему это не регресс

| Файл | LOC | Почему остаётся |
|---|---|---|
| `hds-ui/src/agent.rs` | 2672 | вне плана (карточка агента, шаги 1–15 её не касались) — кандидат на `agent/` подмодули |
| `hds-ui/src/lib.rs` | 2640 | после шагов 4/8/9 из него вынесены `routes/`, `middleware/` и маршруты агента; остаток — обработчики карточек, HTML-страница (`page.rs`) и роутер. Дальше — `B-3` (вкладка агента) |
| `hds-agent/src/mirror/mod.rs` | 1951 | **1225 строк — тесты**; прод-код 726 (решение владельца шага 13 — тесты рядом с кодом) |
| `hds-ui/src/agent_session.rs` | 1869 | вне плана (сессия агента, SSE и мост к Node-воркеру) |
| `hds-index/src/autotranscribe.rs` | 1575 | вне плана (конвейер «входящие → расшифровка»), в карте «до» отмечен как кандидат |
| `hds-llama/src/facade.rs` | 1521 | HTTP-машина движка, в плане не резалась (`host/facade.rs` = 4-я часть `host`) |

Из этого списка к плану относится только `hds-ui/src/lib.rs` (остаток шага 4 —
вынесены `routes/`, `middleware/`, маршруты агента; строка осталась из-за
обработчиков карточек и HTML). Остальные пять файлов в план не входили и
относительно состояния «до» не выросли.

### 6.3 Что осталось (вне плана)

* **`B-1`** — свести `hds search`/`hds ask` на `hds_app::SearchService`
  (последнее место дублирования; формат вывода CLI — контракт, нужны снимки).
* **`B-2`** — документация: `server_config.example.yaml` больше нет, README
  ссылается на удалённый файл; `PROJECT_MAP.md` устарел (эта карта — его срез).
* **`B-3`** — вкладка «Агент» в `page::PAGE` серверной сборки (маршруты уже
  вырезаны, HTML/JS остаются).
* **`B-4`** — проброс фич `desktop`/`server` в `hds-cli` и установщики.
* **`B-5`** — `optional`-зависимости `hds-agent`/`hds-anonymize` в `hds-ui`.
* **`D-1`** — флак `agent_chat::abort_cancels_pending_ask` (гонка `abort`/`busy`
  в агентской ветке; не связан с рефакторингом).

### 6.4 Как пересобрать эту карту

```powershell
# 1) штатный генератор (берёт только git-индекс)
powershell -NoProfile -ExecutionPolicy Bypass -File tools\gen_project_map.ps1 -OutDir $env:TEMP\hds-map

# 2) после рефакторинга нужны и незакоммиченные файлы (индекс НЕ менять):
#    'git ... ls-files'            -> 'git ... ls-files --cached --others --exclude-standard'
#    'git ... grep -n -E "..."'    -> 'git ... grep -n -E --untracked "..."'
#    (без второго патча в types.md/uses.md не попадут hds-app, scope.rs,
#     config/desktop.rs и прочие новые модули)

# 3) подставить сгенерированные части в плейсхолдеры:
#    <!--GEN:TREE-->          <- tree.md
#    <!--GEN:TYPES-->         <- types.md
#    <!--GEN:USES-->          <- uses.md
#    <!--GEN:DEPS_CRATES-->   <- deps.md §4.1 (без заголовка)
#    <!--GEN:DEPS_MODULES-->  <- deps.md §4.2 (без заголовка)
#    <!--GEN:GOD-->           <- deps.md §4.3 таблица (без заголовка и без шапки таблицы)
```

Разделы 0–2, 4.3–4.4 и 6 — ручные: они описывают решения и контракты, а не
структуру файлов, и меняются вместе с кодом осознанно.

