# PHASE_A_HANDOFF_PROMPT — исполнение фазы A рефакторинга V2

> Промт для нового чата. Скопировать целиком в первое сообщение. Ничего не додумывать: все решения уже приняты,
> неясности — уточнять у владельца, а не выбирать самому.

---

## Промт

Ты — исполнитель рефакторинга в репозитории `c:\Users\Sasha\hermes-disk-search` (Rust workspace, 15 крейтов,
Windows — единственная поставляемая платформа). Ветка: `agent-privacy-zone`, база — `HEAD 0240df7d`.

**Задача:** выполнить **фазу A** плана `ARCHITECTURE_REFACTOR_PLAN_V2.md` — шаги **V2-1 … V2-8**. Это только
устранение дублей инфраструктуры и «страховка CI»; перекомпоновки `hds-ui`, изменения зависимостей `hds-search`,
бинарей `hds-llama` и кода агента в этой фазе **нет**.

### Читать в таком порядке (и только это)

1. `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md` — **основной документ задачи**: там проверка выполнимости, точные
   инструкции, скелеты кода, критерии приёмки и список «чего нельзя».
2. `ARCHITECTURE_REFACTOR_PLAN_V2.md` §2.2 (правила зависимостей) и §7 (совместимость поставок) — чтобы понимать,
   почему нельзя менять фичи и `cfg`.
3. Файлы, которые будешь править (по списку из каждого шага). Соседние модули не читать без необходимости:
   проект ~130 000 строк.

### Жёсткие правила

* Один шаг = один коммит (`ci(ci): V2-1 …`, `refactor(core): V2-2 …` и т.д. — точные сообщения в §3 файла фазы).
  Следующий шаг — только на зелёной проверке.
* После каждого шага: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo check --workspace --all-targets`, `cargo test -p <затронутые крейты>`.
* `hds-ui`/`hds-cli` дополнительно в двух профилях:
  `cargo check -p hds-cli` и `cargo check -p hds-cli --no-default-features --features server,anonymize`.
* Никаких новых внешних crates (`Cargo.lock` не должен получить новых записей; допустимы только `path`-крейты).
* `#![forbid(unsafe_code)]` в `hds-ui`/`hds-mcp`/`hds-clip` не ослаблять — `unsafe` живёт только в `hds-platform`.
* Поведение и тексты ошибок/ответов сохранять побайтно: перенос — это вырезать/вставить, а не «улучшить».
* Не править: `ARCHITECTURE_REFACTOR_PLAN.md` (v1), `PLAN_*.md`, `PROJECT_MAP.md`, чужие незакоммиченные правки.
* Dev-машина: процессы `llm_host.exe`, `hds watch`, `hds mcp-http`, `hds ui` можно останавливать, если
  `cargo build --release` падает с «отказано в доступе»; после работ вернуть резидента (`llm_host run`).
* Нашёл расхождение с планом (строка не та, функция переименована, гипотеза не подтвердилась) — **не изобретай
  обходной путь**: зафиксируй факт и задай вопрос владельцу.

### Порядок шагов

| № | Шаг | Суть | Файлы |
|---|---|---|---|
| 1 | V2-1 | серверный профиль в CI (check в оба джоба, `server_routes` — в windows) | `.github/workflows/rust.yml` |
| 2 | V2-2 | `project_filter` → `hds_core::access` (+ реэкспорт в `hds-mcp`) | `hds-core/src/access.rs`, `hds-mcp/src/auth.rs`, `hds-ui/src/lib.rs` |
| 3 | V2-3 | `iso_utc` в `hds_core::timefmt`, удалить `civil_from_days` | `hds-core/src/timefmt.rs`, `hds-ui/src/lib.rs` |
| 4 | V2-4 | новый лист-крейт `hds-platform` (`process`), без зависимостей | `crates/hds-platform/*`, корневой `Cargo.toml` |
| 5 | V2-5 | `hds-llama`, `hds-index` → `hds_platform::process` (обёртки сохранить) | `hds-llama/{Cargo.toml,src/resident.rs}`, `hds-index/{Cargo.toml,src/watch.rs}` |
| 6 | V2-6 | `hds-ui`, `hds-cli` → `hds_platform::process`; `pid_image_name`/`pid_is_ours` не трогать | `hds-ui/{Cargo.toml,src/lib.rs}`, `hds-cli/{Cargo.toml,src/cmd/mcp_http.rs}` |
| 7 | V2-7 | `system_state_dir`(+`STATE_DIR_NAME`) → `hds-platform::paths`, обёртки в `hds-core`/`hds-llama` | `hds-platform/src/paths.rs`, `hds-core/src/config/mod.rs`, `hds-llama/src/host/mod.rs` |
| 8 | V2-8 | `models_roots` в `hds-llama` → вызов `hds_diarize::models_roots` | `hds-llama/src/host/roles.rs` |

Детали каждого шага (что именно вырезать, скелеты новых файлов, тесты) — в `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md` §4.

### Приёмка фазы (в конце, до отчёта)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-platform -p hds-core -p hds-diarize -p hds-index -p hds-llama -p hds-mcp -p hds-ui -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo test -p hds-ui --no-default-features --features server --test server_routes
```

Плюс структурные критерии из §5 файла фазы (`cargo tree -p hds-platform` пуст; `OpenProcess`/`tasklist` только
в ожидаемых местах; `fn models_roots` только в `hds-diarize`; `civil_from_days` отсутствует).

### Что прислать в ответе

1. Список коммитов (хеш + сообщение) и `git diff --stat` по фазе.
2. Результаты команд приёмки (по одной строке на команду: ok/ошибка + ключевой вывод).
3. Что пришлось отклонить от документа и почему (если ничего — так и написать).
4. Замеченные, но не исправленные проблемы (одной строкой каждая, с путём и строкой) — для бэклога.

### Границы фазы (не делать)

* Не переносить функции `hds-ui` в модули и не трогать `route_full`/`load()` (это фаза D).
* Не менять зависимости `hds-search` (`hds-index` → dev) — фаза C.
* Не трогать бинари `hds-llama` (пробы) — фаза E; `agent_*`, `agent_sync` — фаза F; `sidecar/*` — фаза G.
* Не менять фичи `desktop`/`server`/`anonymize`, `installers/*`, `setup.ps1`, `release.yml`.
