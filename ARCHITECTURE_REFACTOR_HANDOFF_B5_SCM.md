# Передача: B-5 (вариант B), приёмка SCM, B-2, парсеры доменов

> **Что это.** Контекст для продолжения в новом чате: что закоммичено, какие решения
> приняты, что осталось и на чём легко споткнуться. Родительские документы:
> [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md),
> [`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`](ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md),
> [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md),
> [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md),
> [`ARCHITECTURE_REFACTOR_HANDOFF_B3_B5_STEP6.md`](ARCHITECTURE_REFACTOR_HANDOFF_B3_B5_STEP6.md)
> (там же §7 «Грабли» — теперь пункты 1–18).
>
> **Состояние:** ветка `agent-privacy-zone`, **HEAD `ec7ee2f1`**, рабочее дерево **чистое**,
> ветка **впереди `origin/agent-privacy-zone` на 22 коммита**.

---

## 1. Что закоммичено в этой сессии

| Коммит | Содержание |
|---|---|
| `cb19e211` | парсеры **домена поиска** на `TypedConfig` (`hds-search`, `hds-clip`, `hds-index::embed`); `RerankConfig`, бюджеты `chat.*` как `Option`; тесты паритета на реальном `config.example.yaml` |
| `7adfa400` | парсеры **`hds-index`**: `index.max_*`, `chunk.*`, `watch.*`, `index.clip`/`transcribe`/`ocr_*`, `embedding.*`, `chat.model`, `rerank.*`, `access.enabled`, `ui.host`, `mcp_http.host`; новые `ChunkConfig`/`WatchConfig` |
| `4a4e4366` | парсеры **`hds-core` + `hds-clip`**: `index.roots`, `agent.*`, `trusted_proxy`, новая `HttpConfig`, `index.ffmpeg_cmd`/`clip_*`, `access.token_ttl_days`, `mcp_http.*`, `chat.base_url`, хелперы `db_*`/`chat_*` |
| `07ed1cda` | **остаток шага 6**: спецификатор модели chat в UI берётся у доменного парсера `hds_llama::config::build(…)` → `RoleConfig::model_spec`; хелпер `chat_model_spec` + 2 теста |
| `cf62d0c7` | **B-2**: README/README_SERVER_MULTIUSER/RELEASING под единый `config.example.yaml`; `PROJECT_MAP.md` пересобран (1745 → 1909 строк); исправлен заголовок §4.3 генератора; опечатка `PLAN_SERVER_MULTILUSER.md` |
| `b73a7375` | **B-5, вариант B**: `hds anon` под аддитивной фичей `anonymize` (`#[cfg]` на модуле, диспетчере и строке помощи); README §19.4 + BACKLOG §B-5 |
| `ec7ee2f1` | **приёмка SCM**: галочка §5 `PLAN_TRANSCRIBE_SERVICE.md` с фактами; §7 handoff дополнен пунктами 11–18 |

---

## 2. Принятые решения (не переигрывать без владельца)

1. **B-5, вариант B** — `hds anon` живёт под той же аддитивной фичей `anonymize`, что и
   карточка «Анонимизация». Штатные поставки (desktop и `server,anonymize`, её собирает
   `build_rust_release.ps1`) **не изменились**; урезанная `--features server` команды не
   содержит (ответ `anon: команда недоступна в этой сборке (нет фичи anonymize)`, код 2).
2. **B-5b (убрать из урезанной сборки и сами крейты) — НЕ выполнено, и гейтом CLI
   невыполнимо.** Владелец дал «да», но премисса оказалась ложной: `hds-anonymize` и
   `hds-agent` приходят в граф `hds-cli` **транзитивно** — через `hds-index`
   (пункты `hds check`: `anonymize`, `agent-*`) и `hds-app`. Проверено:
   `cargo tree -p hds-cli --no-default-features --features server --depth 2` показывает
   оба крейта. Варианты для владельца:
   * **(a)** гейтить только команды `hds agent*` (крейты остаются — в бинаре ноль выигрыша,
     зато «урезанная сборка» перестаёт содержать агентские команды);
   * **(b)** вынести диагностику `anonymize`/`agent-*` из `hds-index` под отдельную фичу
     (например `hds-index/agent-diag`), тогда урезанная сборка действительно теряет крейты —
     это отдельный этап в домене `hds-index`, ~0,5–1 дня;
   * **(c)** закрыть B-5 с оговоркой, ничего не меняя.
3. **Шаг 6 закрыт** по всем «общим» секциям четырёх крейтов; на `dig` осознанно остались
   только свои домены (`audit`/`queue`/`rate_limit` их `from_config`, `profile`,
   `llm_server`/`llm` — домен `hds-llama`, `cli`-синхронизация, `string_list`).
4. **Приёмка SCM** пройдена (см. §4), кроме фактического вытеснения VRAM.

---

## 3. Факты о стенде (эта машина) — важно перед любыми запусками

* Службы `hermes-disk-search-{watch,mcp-http,ui,llm-host,transcribe}` **установлены**
  (`C:\Program Files\hermes-disk-search\app\current`, версия **0.23.0**), `Automatic`;
  сейчас все **Stopped** (как и были до приёмки).
* Конфиг стенда `C:\ProgramData\hermes-disk-search\config.yaml` (4626 Б):
  `profile: server`, `access.enabled: true`, `ui`/`mcp_http` на `0.0.0.0`,
  `auto_transcribe` → `D:\media_in` / `D:\media_out`, `source_disposal: delete`,
  **`index.roots: ['D:\']`**.
* Индекс: `index.db` **17,3 ГБ**, 172 329 файлов, 2 733 716 чанков, последняя индексация
  **16.11.2026** (после приёмки не менялся).
* **`watch` без сужения корней запускать нельзя** — `reconcile_on_start` пойдёт по всему
  `D:\`. Штатный приём идёт через `tools/parity/out/scm_roots.ps1 -Phase narrow` (бэкап
  `config.yaml.scm-bak` + `-Phase restore`).
* Корневой `config.yaml` в репозитории **перекрывает** конфиг каталога состояния —
  `hds check` предупреждает об этом отдельным пунктом (так и должно быть на dev-машине,
  но для проверок стенда задавайте `HDS_CONFIG`).

---

## 4. Проверки (последний фактический прогон)

| Команда | Результат |
|---|---|
| `cargo test -p hds-core` | **101 passed** |
| `cargo test -p hds-index --lib` | 51 passed |
| `cargo test -p hds-app` | 63 passed (+1 ignored) |
| `cargo test -p hds-cli` | все наборы зелёные (`--lib` 31, `--bin hds` 2 — `usage_tests`, интеграционные 19/17/14/7/6/5/4/4/4/3/2/2/1) |
| `cargo test -p hds-cli --no-default-features --features server --bin hds` | 2 passed |
| `cargo test -p hds-ui --lib` | 22 passed; `ui_core` 37, `ui_auth` 6, `ui_user` 5 |
| `cargo test -p hds-ui --no-default-features --features server …` | 9 + 1 |
| `cargo clippy --workspace --all-targets -- -D warnings` | **0** (плюс отдельно `-p hds-cli` в default и `server`) |
| `cargo fmt --check --all`, `cargo check --workspace --all-targets` | 0 / 0 |
| `python tools/docs/check_readme.py` | **exit 0** |
| поведение `hds anon` по профилям | desktop: в `--help`, rc 0; `server`: строки нет, rc 2; `server,anonymize`: rc 0 |
| **приёмка SCM** (`tools/parity/out/scm_accept.ps1`) | `boot` — **OK**: 5/5 `Running`, процессы 13:37:59 при загрузке 13:37:29; `media` — `.md` с `SPEAKER_00`; `stop` — без локов, один демон |

**Не доказано:** фактическое вытеснение VRAM «поиск/чат → transcribe → индексация»
(политика в логе есть, вытеснений не было — свободно 6423 МиБ). Нужен стенд под нагрузкой.

---

## 5. Что осталось

| ID | Задача | Приоритет | Замечание |
|---|---|---|---|
| **B-5b** | убрать `hds-anonymize`/`hds-agent` из урезанной сборки | P3 | см. §2 п.2: только варианты (a)/(b)/(c), гейт CLI сам по себе не работает |
| **D-1** | флак `abort`/`busy` в агентской ветке | средняя | нужен прогон `agent_chat` на живом Node-воркере (80–130 с), меняет поведение остановки агента |
| **VRAM-порядок** | приёмка под нагрузкой | — | стенд, где VRAM реально не хватает |
| **Дерево UI** | не показывает объектные корни `{path, project}` | P4 | поведение сохранено намеренно, запись в `DEFECTS` |

Закрыто в этой сессии: **B-2**, **B-5 (вариант B)**, **приёмка SCM (п.3 §5)**, остаток шага 6,
унификация парсеров доменов по всем общим секциям.

---

## 6. Быстрый старт проверки в новом чате

```powershell
cargo test -p hds-core ; cargo test -p hds-index --lib ; cargo test -p hds-app
cargo test -p hds-cli                                   # включает --bin hds (usage_tests)
cargo test -p hds-cli --no-default-features --features server --bin hds
cargo test -p hds-ui --lib --test ui_core --test ui_auth --test ui_user
cargo test -p hds-ui --no-default-features --features server --test server_routes
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check --all ; cargo check --workspace --all-targets
python tools/docs/check_readme.py
```

Поведение `hds anon` по профилям (быстрая сверка, если трогали гейты):

```powershell
cargo build -p hds-cli
cargo build -p hds-cli --no-default-features --features server --target-dir target/chk-server
cargo build -p hds-cli --no-default-features --features server,anonymize --target-dir target/chk-ship
target\debug\hds.exe --help                        # строка `anon` есть
target\chk-server\debug\hds.exe --help             # строки нет; `anon --help` -> rc 2
target\chk-ship\debug\hds.exe --help               # есть (поставка не менялась)
```

Приёмка SCM (только из **админ-сессии**, логи в `tools/parity/out/scm/`):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_probe.ps1           # read-only срез
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_roots.ps1 -Phase narrow -Root D:\scm-test
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_accept.ps1 -Phase start -WithWatch
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_accept.ps1 -Phase media -Media <копия аудио с речью>
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_accept.ps1 -Phase stop
# перезагрузка БЕЗ входа пользователя, затем:
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_accept.ps1 -Phase boot
powershell -NoProfile -ExecutionPolicy Bypass -File tools\parity\out\scm_roots.ps1 -Phase restore
# и сразу после restore — остановить watch, иначе он начнёт сверку всего D:\
```

---

## 7. Промт для нового чата

> Ты продолжаешь рефакторинг `hermes-disk-search` (ветка `agent-privacy-zone`, Windows,
> PowerShell, VS Code — для приёмки служб нужен **админ-режим**). Сначала прочитай
> `ARCHITECTURE_REFACTOR_HANDOFF_B5_SCM.md` (этот файл), затем
> `ARCHITECTURE_REFACTOR_HANDOFF_B3_B5_STEP6.md` (там §7 — грабли, пункты 1–18),
> `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`, `ARCHITECTURE_REFACTOR_BACKLOG.md` и
> `ARCHITECTURE_REFACTOR_DEFECTS.md`.
>
> Состояние: **HEAD `ec7ee2f1`**, дерево чистое, ветка впереди origin на 22 коммита.
> Закрыто: B-2 (документация + `PROJECT_MAP.md`), B-5 вариант B (`hds anon` под фичей
> `anonymize`), приёмка SCM (п.3 §5 `PLAN_TRANSCRIBE_SERVICE.md` — `boot` OK, конвейер
> `inbox → .md` со `SPEAKER_00`, `stop/restart` без локов), остаток шага 6 (домен
> `hds-llama`), унификация парсеров доменов по всем общим секциям `hds-search`/`hds-clip`/
> `hds-index`/`hds-core`.
>
> **Начни с вопроса владельцу про B-5b.** Премисса «`hds anon` — единственная причина
> зависимости» оказалась ложной: `hds-anonymize`/`hds-agent` приходят в `hds-cli`
> транзитивно через `hds-index` (`hds check`: `anonymize`, `agent-*`) и `hds-app`, поэтому
> гейт CLI крейты из урезанной сборки не убирает (проверено
> `cargo tree -p hds-cli --no-default-features --features server --depth 2`). Варианты:
> 1. **(a)** гейтить только команды `hds agent*` фичей `anonymize` — контракт урезанной
>    сборки меняется, крейты остаются (в бинаре выигрыша нет);
> 2. **(b)** вынести диагностику `anonymize`/`agent-*` из `hds-index` под отдельную фичу
>    (например `hds-index/agent-diag`), тогда урезанная сборка реально теряет крейты —
>    отдельный этап в домене `hds-index`, ~0,5–1 дня;
> 3. **(c)** ничего не менять, закрыть B-5 с оговоркой.
> Оценку и риск по каждому — в вопросе; работу не начинай до ответа.
>
> Остальные открытые задачи: **D-1** (флак `abort`/`busy`, нужен прогон `agent_chat` на
> живом Node-воркере, меняет поведение остановки агента), **VRAM-порядок** (приёмка под
> нагрузкой на стенде, где VRAM реально не хватает), **дерево UI и объектные корни** (P4,
> поведение сохранено намеренно).
>
> Правила: (1) поведение и тексты ответов не менять — допустимые отличия перечислены в §4
> handoff `…_B3_B5_STEP6.md`; (2) точки правки, а не переписывание файлов; (3) `git mv` для
> переносов, CRLF по `.gitattributes`, `.ps1` — **только ASCII**, правка UTF-8-без-BOM
> файлов — только через `[System.IO.File]::ReadAllText/WriteAllText` (см. §7 п.11); (4) после
> каждого этапа — пакет проверок из §6 и **остановка с отчётом**; (5) боевые `PLAN_*.md` и
> чужие незакоммиченные правки не трогать (в §5 `PLAN_TRANSCRIBE_SERVICE.md` галочка уже
> поставлена, решения §8 не менялись); (6) `cargo tree -i` не использовать как критерий
> прямой зависимости — только `cargo tree -p X --depth 1`; (7) **на этой машине нельзя
> запускать службу `watch` при `index.roots: ['D:\']`** — она запустит сверку всего диска;
> (8) перезагрузку машины выполняет владелец, агент её не запускает.

---

## 8. Контракты, которые эти коммиты **не** меняли

| Контракт | Где зафиксировано |
|---|---|
| тексты и коды ответов MCP/`/api/*`/`hds search`/`hds ask` | тесты `hds-mcp`, `ui_core`, `ui_user`, `ui_auth`, `agent_*`, `config_init` |
| desktop-страница побайтово та же (118 474 Б, SHA-256 `3f3a9571…f11354`) | `smoke_page_bytes.ps1` |
| `hds anon` в штатных поставках (desktop, `server,anonymize`) | `usage_tests`, README §19.4 |
| паритет `TypedConfig` с `dig` на реальном `config.example.yaml` | тесты `typed_*_match_dig*` в `hds-core` |
| `build_rust_release.ps1 -Profile server` собирает `server,anonymize` | `tools/docs/check_readme.py`, install_server_parity |


