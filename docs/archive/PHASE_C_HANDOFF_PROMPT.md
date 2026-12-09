# PHASE_C_HANDOFF_PROMPT — исполнение фазы C рефакторинга V2

> Промт для нового чата. Скопировать целиком в первое сообщение. Ничего не додумывать: все решения приняты
> и проверены по коду; неясности — уточнять у владельца, а не выбирать самому.

---

## 1. Где мы находимся (контекст, чтобы не переспрашивать)

Репозиторий `c:\Users\Sasha\hermes-disk-search`, Rust workspace (16 крейтов), Windows — единственная
поставляемая платформа. Ветка `agent-privacy-zone`.

**Уже сделано (не переделывать):**

* **Фаза A** (V2-1…V2-8): CI собирает серверный профиль; `project_filter` → `hds_core::access`; `iso_utc` →
  `hds_core::timefmt`; новый лист-крейт **`hds-platform`** (`process`, `paths`), на него переведены
  `hds-llama`, `hds-index`, `hds-ui`, `hds-cli`; `system_state_dir` — одна реализация в `hds-platform::paths`;
  `models_roots` — из `hds_diarize`. Документ: `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md`.
* **Фаза B** (V2-9…V2-11): новый модуль **`hds_core::http_server`** (`RawRequest`, `ReadError`, `read_request`,
  `drain_body`, `write_reply_with`); `hds-mcp` и `hds-ui` переведены на него, локальные копии удалены.
  Сознательное изменение поведения: **значение `Authorization` понижается к нижнему регистру в обоих
  серверах** (токен регистронезависим; решение владельца 07.12.2026). Документ:
  `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_B.md` (§8 — решение, §9 — итог исполнения).
* Журналы: `ARCHITECTURE_REFACTOR_DEFECTS.md` (D-1 FIXED, D-2 OPEN — флейк `hds-core::queue`),
  `ARCHITECTURE_REFACTOR_BACKLOG.md` (B-1…B-11, все P3).
* Планы: `ARCHITECTURE_REFACTOR_PLAN_V2.md` (весь проход V2). Фазы D–G **не начаты**.

**Что важно помнить про текущее состояние кода:**

* `hds_platform` — лист без внешних зависимостей; `unsafe` только там, в `hds-llama` и `hds-ort`.
* `hds_core::http_server` — единственный серверный разбор/запись HTTP; у `hds-llama/src/http.rs` свой
  клиент+сервер (вне плана, §4 плана V2).
* `hds-index/src/watch.rs::pid_alive` и `hds-llama/src/resident.rs` — обёртки над `hds_platform::process`.
* `hds-ui/src/lib.rs` ≈ 2428 строк (фаза D ещё не начиналась).

---

## 2. Промт

Ты — исполнитель рефакторинга в репозитории `c:\Users\Sasha\hermes-disk-search` (Rust workspace, 16 крейтов,
Windows — единственная поставляемая платформа). Ветка: `agent-privacy-zone`. База — текущий `HEAD`
(`git log --oneline -1`); фазы A и B уже закоммичены.

**Задача:** выполнить **фазу C** плана `ARCHITECTURE_REFACTOR_PLAN_V2.md` — шаги **V2-12, V2-13, V2-14**.
Это разрыв зависимости `hds-search → hds-index` и выделение диагностики в отдельный крейт. Перекомпоновки
`hds-ui` (фаза D), бинарей `hds-llama` (фаза E), кода агента (F) и `sidecar/*` (G) в этой фазе **нет**.

### Читать в таком порядке (и только это)

1. `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md` — **основной документ задачи**: проверка выполнимости, точные
   инструкции, скелеты, критерии приёмки, «чего нельзя».
2. `ARCHITECTURE_REFACTOR_PLAN_V2.md` §2.2 (правила зависимостей) и §7 (совместимость поставок).
3. `ARCHITECTURE_REFACTOR_DEFECTS.md` §D-2 (флейк `hds-core::queue::tests::grant_order`: если полный прогон
   покраснеет на нём — это **не** твоя регрессия, тест флейкует под нагрузкой, изолированно зелёный) и
   `ARCHITECTURE_REFACTOR_BACKLOG.md` (B-6…B-11 — в фазу C не входят, не делай их).
4. Файлы, которые будешь править (по списку из каждого шага). Соседние модули не читать без необходимости:
   проект ~130 000 строк.

### Жёсткие правила

* Один шаг = один коммит: `refactor(core,index): V2-12 …`, `refactor(search): V2-13 …`,
  `refactor(diag): V2-14 …` (точные тексты — §3 файла фазы). Следующий шаг — только на зелёной проверке.
* После каждого шага: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo check --workspace --all-targets`, `cargo test -p <затронутые крейты>`.
* `hds-ui`/`hds-cli` дополнительно в двух профилях: `cargo check -p hds-cli` и
  `cargo check -p hds-cli --no-default-features --features server,anonymize`.
* Никаких новых внешних crates (`Cargo.lock` — только path-записи workspace-крейтов).
  `#![forbid(unsafe_code)]` в `hds-ui`/`hds-mcp`/`hds-clip` не ослаблять.
* **Поведение и тексты сохранять побайтно**, особенно `hds check` (`hds check` и `hds check --json` — контракт
  установщиков): смоук из §5 файла фазы обязателен.
* Не править: `ARCHITECTURE_REFACTOR_PLAN.md` (v1), `PLAN_*.md`, `PROJECT_MAP.md`, чужие незакоммиченные правки.
* Dev-машина: процессы `llm_host.exe`, `hds watch`, `hds mcp-http`, `hds ui` можно останавливать, если
  `cargo build --release` падает с «отказано в доступе»; после работ вернуть резидента (`llm_host run`).
  Если линковка падает `LNK1318`/`LNK1140` — почти всегда кончилось место: почистить
  `target\debug\deps\*.pdb` (артефакты сборки), исходники не трогая.
* Нашёл расхождение с планом (строка не та, функция переименована, гипотеза не подтвердилась) — не изобретай
  обходной путь: зафиксируй факт и задай вопрос владельцу.

### Порядок шагов

| № | Шаг | Суть | Файлы |
|---|---|---|---|
| 1 | V2-12 | `Embedder` (перенос `embed.rs`) и трейт `Lemmatizer` → `hds-core`; в `hds-index` — реэкспорты | `hds-core/src/{embed.rs,ports.rs,lib.rs}`, `hds-index/src/{embed.rs,sidecar.rs}` |
| 2 | V2-13 | `hds-search` берёт `Embedder`/`Lemmatizer`/`vector_blob`/`split_base` из `hds-core`; `hds-index` → `[dev-dependencies]` | `hds-search/Cargo.toml`, `src/{lib,fts,rag,rerank,snippet}.rs` |
| 3 | V2-14 | `git mv` диагностики в новый крейт `hds-diag`; `hds-index` теряет `hds-agent`/`hds-anonymize` | `crates/hds-diag/*`, корневой `Cargo.toml`, `hds-index/{Cargo.toml,src/lib.rs}`, потребители (§4 п.8) |

Детали каждого шага — в `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_C.md` §4 (там же скелеты и таблица всех замен
`crate::` → `hds_index::` в диагностике).


### Ключевые факты, уже проверенные (не перепроверяй, но и не противоречь)

* `hds-clip` в `hds-diag` **не нужен** (в `diag` нет обращений); `hds-llama` — тоже (только комментарий).
* `pub(crate)` в `crates/hds-index/src/diag` **нет** — видимость поднимать не нужно.
* В `hds-search/src` ровно 5 обращений к `hds_index` (таблица §4 V2-13); в `tests/` — `Sidecar`, поэтому
  зависимость остаётся, но в `[dev-dependencies]`.
* Потребитель, которого нет в плане V2: `crates/hds-cli/tests/check_core.rs:9`.
* `hds-ui` и `hds-mcp` диагностику напрямую не зовут (`hds_app::domain::run_checks`) — их файлы не меняются.
* `hds-app`/`hds-cli` от `hds-index` **не освобождаются** (Embedder/Sidecar/heartbeat/lag/pipeline/watch).

### Границы фазы (не делать)

Не переносить функции `hds-ui` в модули и не трогать `route_full`/`load()` (фаза D). Не менять зависимости
`hds-llama` и состав его бинарей (фаза E). Не трогать `agent_*`/`agent_sync` (F) и `sidecar/*` (G).
Не менять фичи `desktop`/`server`/`anonymize`, `installers/*`, `setup.ps1`, `release.yml`.

### Что прислать в ответе

1. Список коммитов (хеш + сообщение) и `git diff --stat` по фазе.
2. Результаты команд приёмки (по одной строке на команду: ok/ошибка + ключевой вывод), включая смоук
   `hds check` (сравнение «до/после» с объяснением любых различий).
3. Что пришлось отклонить от документа и почему (если ничего — так и написать).
4. Замеченные, но не исправленные проблемы (одной строкой каждая, с путём и строкой) — для бэклога.

---

## 3. Быстрый старт (чтобы не терять первый час)

```powershell
cd c:\Users\Sasha\hermes-disk-search
git --no-pager log --oneline -8          # ожидаемо: f5282eef (бэклог B-10/B-11) и ниже — фазы A/B
git --no-pager status --short            # ожидаемо: чисто

# исходное состояние графа (до фазы C) — записать для отчёта:
cargo tree -p hds-search -e normal --prefix none | Select-String 'hds-'
cargo tree -p hds-index  -e normal --prefix none | Select-String 'hds-(agent|anonymize)'

# базовый прогон перед первым шагом:
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
```

Ожидаемый результат фазы C: `hds-search` тянет только `hds-core` и `hds-clip`; `hds-index` — без
`hds-agent`/`hds-anonymize`; появился крейт `hds-diag` (6 файлов), а `hds check` отвечает побайтно как раньше.

