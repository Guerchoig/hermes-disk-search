# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза F: `hds-cli`/`hds-app`, конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза F (V2-30…V2-34).
> База: `HEAD 7354a833` (после фаз A–E; контроль фазы E — в [`…_PHASE_E.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md) §9).
> Все факты ниже **проверены на этой машине** (чтение кода, `Select-String`, `cargo metadata`). Номера строк — на
> `7354a833`; функцию искать по имени.
> Автор — архитектор. Исполнитель идёт по §4 пошагово, расхождения с кодом фиксирует в §9 (по образцу фазы E).

---

## 0. Что принято из фаз A–E и как это влияет на фазу F

| Итог A–E | Что значит для F |
|---|---|
| `hds-llama` = lib + 1 бинарь `llm_host`; пробы в `hds-llama-tools`; `facade/` — 7 модулей | Файлы фазы F с фазой E **не пересекаются**; общий только `Cargo.lock` — один исполнитель, шаги последовательно |
| Фаза D: `hds-ui` разобран; `hds-ui/src/agent.rs:19` — **`pub use hds_app::agent_service::*;`** (glob), `hds-ui/src/agent_session.rs:7` — `pub use hds_app::agent_session::*;`; `hds-ui/src/lib.rs:68` — `pub use hds_app::agent_service::ServiceReply as Reply;` | При разрезании `agent_service.rs`/`agent_session.rs` на каталоги **все публичные пути обязаны сохраниться** через `pub use` в новом `mod.rs` — glob-переэкспорты в `hds-ui` не трогаем |
| Фаза C: `hds-diag` выделен; `hds-index` не зависит от `hds-agent`/`hds-anonymize` | `agent_sync.rs` импортирует `hds_index::watch::WatchLock` — зависимость `hds-app → hds-index` уже есть и легальна |
| Фаза B: общий `hds_core::http_server` | Фаза F **не пишет HTTP**: `Reply`/`ServiceReply` остаются кортежем (план V2 §4 «не входит») |
| Фаза A: `hds-platform::process` — единственные FFI процессов | Фаза F не добавляет FFI и `unsafe` |
| `hds-app` без `[features]` (проверено манифестом) | Внутри `hds-app` нет `cfg(feature)`; но потребители (`hds-ui`, `hds-cli`) проверяются в обоих профилях |

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| **V2-30** (`agent_sync` → `hds-app`) | **выполнимо, проще плана** | `agent_sync.rs` (1775 строк) **вообще не использует `crate::`** — ни `agent::{has, flag_val}`, ни чего-либо ещё; импорты только `hds_agent`, `hds_core`, `hds_index::watch`, а все три зависимости у `hds-app` уже есть. `hds-cli` уже зависит от `hds-app`. Тесты `hds-cli/tests/agent_sync.rs` ходят через `cmd_agent_cfg`. Единственная правка тела: `pub(crate) use hds_agent::factory::{…}` (стр. 1012) → `pub use` |
| **V2-31** (`project_add/rm`) | **выполнимо частично — реализации расходятся** | CLI `agent_run.rs:391/486` и UI `agent_service.rs:153/306` зовут общий `projects::add`, но различаются входом (id: позиционный аргумент vs JSON/`next_id`) и побочными действиями при rm (UI останавливает ход и чистит кэш реестра). По плану: вынести только общий кусок, расхождение записать в DEFECTS |
| **V2-32/33** (`agent_service` → каталог) | **выполнимо, границы подтверждены** | Список функций снят `Select-String` (§4); внешний потребитель ровно один — glob `pub use hds_app::agent_service::*` в `hds-ui/src/agent.rs:19`, плюс `ServiceReply` в `hds-ui/src/lib.rs:68` |
| **V2-34** (`agent_session` → каталог) | **выполнимо, границы подтверждены** | Внешние имена `agent_session::{AgentApi, global, install_global, RING, MAX_TEXT}` уходят через glob `hds-ui/src/agent_session.rs:7` |

**Блокирующих препятствий нет.** Порядок: V2-30 → V2-31 → V2-32 → V2-33 → V2-34 (V2-32 → V2-33 жёстко, остальные — один `Cargo.lock`).

## 2. Расхождения плана V2 с кодом и принятые решения

1. **V2-30: копировать `agent::{has, flag_val}` в модуль не надо** — план предполагал, что `agent_sync.rs` использует `crate::cmd::agent::{has, flag_val}` (`agent.rs:119–127`, `pub(crate)`); по факту не использует **ничего** из `crate::`. Shim в `hds-cli` — просто `pub use hds_app::agent_sync::*;`.
2. **V2-30: `pub(crate) use hds_agent::factory::{anonymizer_factory, extractor_factory};` (стр. 1012) обязан стать `pub use`** — иначе `hds-cli/src/cmd/agent_result.rs:34` не увидит их через shim.
3. **V2-30: потребителей shim три**: `cmd/mod.rs:7` (`pub mod agent_sync;` — остаётся), `agent.rs:53` (`crate::cmd::agent_sync::cmd_sync`), `agent_result.rs:34`. Правок в них не требуется.
4. **V2-30: ссылки на путь `cmd/agent_sync.rs` есть только в исторических `AGENT_*`-документах** (не правятся, как и W-отчёты). Внутри самого файла путь `cmd/agent_result.rs` (стр. 9) — другой файл, не трогаем.
5. **V2-31: расхождение двух входов `project add/rm` подтверждено** и будет записано в `ARCHITECTURE_REFACTOR_DEFECTS.md` (§4 V2-31, п. 2): не унифицируем, выносим только сборку записи `Project`.
6. **V2-32/33: границы по факту** (`agent_service.rs`, 2491 строка): projects 62–388, results 391–770 и 1175–1642, labels 772–1173, settings 1644–2268 + `mod tests` 2269–2491. Общие хелперы (`ok`, `err`, `body_str` 512, `api_err` 520, `field_str`/`field_bool`/`field_u64` 1663–1700) остаются в `mod.rs` как `pub(super)` — точный набор уточняет компилятор.
7. **V2-32: чатовые ручки `preview/label/keep/attach/message/abort/stop/answer_json` (525–633)** попадают в `results.rs` по плану (они про ход/зеркало); если компилятор потребует хелпер из другого модуля — хелпер в `mod.rs`.
8. **V2-34: границы по факту** (`agent_session.rs`, 1916 строк): consts 48–55, `ApiError` 59–74, `Item`/`Turn` 76–257, `Ask*` 259–431, `AgentApi` + `global`/`install_global` + хелперы 432–1633, `pump_loop` 1634–1710, `mod tests` 1711–1916.
9. **`hds-app` не имеет `[features]`** — внутри фазы F не нужно сохранять `cfg`-атрибуты; но шаги, трогающие `hds-cli`, обязаны быть зелёны в обоих профилях (§5.3).
10. **`ServiceReply` обязан остаться `pub` в новом `agent_service/mod.rs`** — его забирает `hds-ui/src/lib.rs:68` как `Reply`.

## 3. Порядок и коммиты

```text
refactor(app):  V2-30 — agent_sync -> hds-app (демон зеркала библиотекой, shim в hds-cli)
refactor(agent): V2-31 — projects::create: общий кусок project add (расхождение в DEFECTS)
refactor(app):  V2-32 — agent_service/: projects, labels
refactor(app):  V2-33 — agent_service/: results, settings
refactor(app):  V2-34 — agent_session/: turn, ask
```

Жёстко: **V2-32 → V2-33** (общие хелперы в `mod.rs`). V2-30/31 и V2-32…34 по файлам не пересекаются, но идут
последовательно (один исполнитель, один `Cargo.lock`).

**БП на каждом шаге** — блок §5.1 + тесты затронутых крейтов + оба профиля `hds-cli` + `server_routes` (§5.3).
`cargo fmt` + `clippy` — по workspace, т.к. шаги меняют состав модулей `hds-app`/`hds-cli`.

---

## 4. Шаги

### V2-30. `agent_sync` → библиотечный модуль `hds_app::agent_sync`

**Файлы:** `git mv crates/hds-cli/src/cmd/agent_sync.rs crates/hds-app/src/agent_sync.rs`; создать shim
`crates/hds-cli/src/cmd/agent_sync.rs`; изменить `crates/hds-app/src/lib.rs`. `Cargo.toml` обоих крейтов **не менять**
(зависимости `hds-agent`, `hds-core`, `hds-index` у `hds-app` есть; `hds-app` у `hds-cli` есть).

**1. Перенос:** `git mv`; тело не править, кроме одной строки — `pub(crate) use hds_agent::factory::{…}` (бывшая
стр. 1012) → `pub use hds_agent::factory::{anonymizer_factory, extractor_factory};`. Doc-комментарий модуля
дополнить одной строкой: «Перенесено из `hds-cli` (V2-30); CLI-обёртка — `hds_cli::cmd::agent_sync`».
`println!`/`eprintln!` и коды `i32` **оставить** (вынос ввода-вывода — вне прохода, план V2 §4).

**2. Shim** `crates/hds-cli/src/cmd/agent_sync.rs` (новый файл поверх перенесённого):

```rust
//! V2-30 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md`): демон зеркала переехал в
//! `hds_app::agent_sync`; здесь — реэкспорт, чтобы прежние пути
//! `crate::cmd::agent_sync::{cmd_sync, anonymizer_factory, extractor_factory}`
//! (`agent.rs:53`, `agent_result.rs:34`) работали без правок.
pub use hds_app::agent_sync::*;
```

`cmd/mod.rs:7` (`pub mod agent_sync;`) не менять.

**3. `hds-app/src/lib.rs`:** добавить `pub mod agent_sync;` (в алфавитном порядке после `agent_service`) и строку в
док «Состав»: «`agent_sync` — демон двустороннего зеркала (бывший `hds-cli/src/cmd/agent_sync.rs`, V2-30)…”.

**Приёмка:**

```powershell
cargo build -p hds-app -p hds-cli
Select-String -Path crates/hds-app/src/agent_sync.rs -Pattern 'crate::cmd::'   # пусто
cargo test -p hds-app -p hds-cli --test agent_sync --test agent_run --test agent_result --test agent_acceptance
cargo test -p hds-cli --test agent_project_rm --test agent_init
cargo tree -p hds-cli -e normal --prefix none | Select-String 'hds-app'    # есть (было и раньше)
```

БП + профили (§5.1, §5.3). Смоук: `target\debug\hds.exe agent sync` (без аргументов) печатает прежний `usage` и даёт
прежний код возврата 2 — сравнить с `git show 7354a833:crates/hds-cli/src/cmd/agent_sync.rs` (стр. 1427 `usage()`).

---

### V2-31. `project_add/rm`: общий кусок в `hds_agent::projects::create`

**Файлы:** `crates/hds-agent/src/projects.rs`, `crates/hds-cli/src/cmd/agent_run.rs`, `crates/hds-app/src/agent_service.rs`,
`ARCHITECTURE_REFACTOR_DEFECTS.md` (новая запись).

**1. Сверка (уже выполнена архитектором, исполнитель перепроверяет глазами diff):** CLI `project_add`
(`agent_run.rs:391`) — id позиционным аргументом, path из `--path`, валидации входа нет (есть только
`projects::add` → `validate`: D21, absolute, вне `agent.root`, дубликат id с другим path); UI `project_add_json`
(`agent_service.rs:153`) — path из JSON + доп. проверки (absolute, `is_dir`, вне zone) и 409 на дубликат, id из JSON
или `next_id`. При rm UI дополнительно останавливает ход (`api.stop`), выгружает шлюз (`api.unload`), сбрасывает кэш
реестра (`drop_registry`) и делает purge общим клиентом воркера; CLI печатает план удаления и ждёт `--yes`.
**Решение (по плану): не унифицировать**, записать расхождение в DEFECTS.

**2. Общий кусок:** в `projects.rs` добавить

```rust
/// Сборка записи проекта: имя по умолчанию — из папки (или id), провайдер/модель —
/// `DEFAULT_PROVIDER`/`DEFAULT_MODEL`, `created` — сейчас. Единый кусок для CLI
/// (`hds agent project add`) и UI (`POST /api/agent/projects`), V2-31.
pub fn create(id: &str, path: &str, name: Option<&str>, provider: Option<&str>, model: Option<&str>) -> Project
```

с телом: name = name(непустой) → `Path::new(path).file_name()` → id; provider/model = значению или DEFAULT; created =
`hds_core::timefmt::now_epoch() as i64`. Юнит-тест: дефолты и fallback имени.
Оба входа вызывают `projects::create(...)` вместо ручной сборки `Project { … }`; **тексты сообщений и коды ответов
каждого входа не менять**.

**3. DEFECTS:** новая запись «V2-31: CLI и UI `project add/rm` различаются входом и побочными действиями (см. выше);
не унифицировано по плану; общий вынесен только `projects::create`».

**Приёмка:** БП; `cargo test -p hds-agent projects`; `cargo test -p hds-app`; `cargo test -p hds-cli --test agent_project_rm --test agent_run`;
`cargo test -p hds-ui --test agent_api`.

---

### V2-32. `agent_service.rs` → каталог (часть 1: `projects`, `labels`)

**Файлы:** `git mv crates/hds-app/src/agent_service.rs crates/hds-app/src/agent_service/mod.rs`; создать
`agent_service/projects.rs`, `agent_service/labels.rs`; изменить `mod.rs`.

**Границы (на `7354a833`, 2491 строка):**

| Модуль | Строки | Содержимое |
|---|---|---|
| `projects.rs` | 62–388 | `available`, `gate`, `projects_json`, `project_item`, `registry_counts`, `is_project_id`, `next_id`, `project_add_json`, `remove_request`, `remove_body`, `remove_err`, `project_rm_json` |
| `labels.rs` | 772–1173 | `labels_err`, `labels_body`, `labels_json`, `label_key`, `merge_request`, `merge_id_of`, `labels_merge_json`, `joined_or_dash`, `rebuilt_json`, `agent_message_json`, `labels_unmerge_json` |
| `mod.rs` (остаток) | 1–60 + 389–771 + 1174–2491 (пока) | шапка/`use`, `Reply`/`ServiceReply`, `JOURNAL_*`, `DEFAULT_*`, `ok`, `err`, `body_str`, `api_err`, `field_*` — общие хелперы `pub(super)`; модули `results`/`settings` объявляются в V2-33 |

**В `mod.rs`:** `mod labels; mod projects;` + `pub use` **явным списком** всех `pub`-имён обоих модулей, чтобы
`hds_app::agent_service::*` (glob в `hds-ui/src/agent.rs:19`) не изменился. `ServiceReply` обязан остаться `pub`
(§2 п. 10). Общие хелперы, которые зовут оба модуля, — в `mod.rs` как `pub(super)`; если компилятор потребует
`pub(crate)`/`pub` — поднять точечно.

**Приёмка:** БП + профили; `cargo test -p hds-app`; `cargo test -p hds-ui --test agent_api --test agent_labels`.

---

### V2-33. `agent_service/`: `results`, `settings`

**Файлы:** создать `agent_service/results.rs`, `agent_service/settings.rs`; изменить `agent_service/mod.rs`.

| Модуль | Строки | Содержимое |
|---|---|---|
| `results.rs` | 391–770 и 1175–1642 | `state_json`, `history_state`, `files_json`, чатовые ручки `preview/label/keep/attach/message/abort/stop/answer_json` (525–633), `results_err`, `with_mirror`, `with_client_mirror`; далее `pending_json`, `compare_json`, `decision_notice`, `decision_json`, `backups_json`, `action_body`, `result_body`, `finish_operation`, `restore_json`, `rebuild_json`, `relink_json`, `reveal_json`, `reveal_target`, `events_json` |
| `settings.rs` | 1644–2268 + `mod tests` 2269–2491 | `SETTINGS_*` константы, `yaml_str`, `yaml_bool`, `check_provider`, `check_line`, `SettingsRequest` + impl, `settings_request`, `settings_body`, `settings_json`, `settings_save_json`, `history_request`, `history_err`, `history_clear_json`, `tail_lines`, юнит-тесты |

`field_str`/`field_bool`/`field_u64` (1663–1700) зовут и `remove_request` (projects), и `merge_request` (labels), и
`settings_request` — остаются в `mod.rs` `pub(super)`. `mod tests` едет вместе с settings-блоком; если часть тестов
покрывает projects/labels — разбить по модулям. В `mod.rs` добавляются `mod results; mod settings;` и `pub use`
их `pub`-имён.

**Приёмка:** БП + профили; `cargo test -p hds-app`; `cargo test -p hds-ui --test agent_results --test agent_settings --test agent_chat`.

---

### V2-34. `agent_session.rs` → каталог

**Файлы:** `git mv crates/hds-app/src/agent_session.rs crates/hds-app/src/agent_session/mod.rs`; создать
`agent_session/turn.rs`, `agent_session/ask.rs`; изменить `mod.rs`.

| Модуль | Строки | Содержимое |
|---|---|---|
| `turn.rs` | 76–257 и 1634–1710 | `Item` + impl, `now_ts`, `Turn` + impl; `pump_loop` |
| `ask.rs` | 259–431 | `AskInner`, `AskError`, `AskWait`, `AskState` + impl, `UiAskUser` + impls |
| `mod.rs` | 1–74 + 432–1633 + 1711–1916 | шапка/`use`, consts `RING`/`POLL`/`MAX_TEXT`/`EVENTS_DEFAULT`, `ApiError` + impl; `AgentApi`, `CachedRegistry`, `registry_stamp`, `global`, `install_global`, все `impl AgentApi` и хелперы (`zone`, `require_project`, `check_text`, `relative_to`, `image_of`, `egress_preview`, `PreviewLabeler`, `image_paths`, `open_session`, `plan_error`); `mod tests` |

В `mod.rs`: `mod ask; mod turn;` + `pub use` явным списком (`AgentApi`, `global`, `install_global`, `ApiError`,
`Item`, `Turn`, `AskState`, `AskError`, `UiAskUser`, consts) — glob `hds-ui/src/agent_session.rs:7` не должен
увидеть разницы. Глобал `GLOBAL`/`global()` остаётся в `mod.rs` (план V2 §4 «не входит» — замена статиков отдельным проходом).

**Приёмка:** БП + профили; `cargo test -p hds-app`; `cargo test -p hds-ui --test agent_chat --test agent_api`;
`Select-String -Path crates/hds-ui/src -Pattern 'agent_session::' → AgentApi, global, install_global, MAX_TEXT, RING`.

## 5. Приёмка фазы F целиком

### 5.1 Блок приёмки (после **каждого** шага и в конце фазы)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-app -p hds-cli -p hds-agent -p hds-ui -p hds-mcp
```

### 5.2 Структурные критерии

```powershell
Test-Path crates/hds-app/src/agent_sync.rs                                   # True (был в hds-cli)
(Get-Content crates/hds-cli/src/cmd/agent_sync.rs).Count                    # ~6 (shim pub use)
Select-String -Path crates/hds-app/src/agent_sync.rs -Pattern 'crate::'      # пусто (кроме doc-комментариев)
Get-ChildItem crates/hds-app/src/agent_service -Filter *.rs | % Name         # mod, projects, labels, results, settings
Get-ChildItem crates/hds-app/src/agent_session -Filter *.rs | % Name         # mod, turn, ask
Select-String -Path crates/hds-ui/src -Pattern 'hds_app::agent_service::'   # только glob + ServiceReply (lib.rs:68)
```

### 5.3 Профили и поставка (V2 §7.4; фаза F трогает `hds-cli` и общий для UI/MCP `hds-app`)

```powershell
cargo check -p hds-cli                                                            # desktop
cargo check -p hds-cli --no-default-features --features server,anonymize          # server
cargo test -p hds-ui --no-default-features --features server --test server_routes # /api/agent/* = 404
cargo build --release -p hds-cli -p hds-mcp -p hds-llama
Get-ChildItem target\release -Filter *.exe | ? Name -in 'hds.exe','hds_mcp.exe','llm_host.exe' | % Name   # все три
```

Раз за фазу — полный `cargo test --workspace --no-fail-fast`: эталон после фазы E — **1075 passed / 0 failed /
14 ignored**; ожидается без изменений (фаза F только переносит код). Флейк `hds-cli::agent_acceptance` (D-3) при
падении перезапускается отдельно.

### 5.4 Смоук (dev-машина; правила `.cline/rules/dev-machine`)

1. `cargo build -p hds-cli` → `target\debug\hds.exe agent sync` (без аргументов) печатает прежний `usage`,
   код возврата 2; `hds.exe agent project list` на пустом тестовом конфиге (`HDS_CONFIG` → `{}`) — «проектов нет», код 0.
2. `hds.exe agent sync --once` на пустом конфиге — предсказуемая ошибка «agent.root не задан», без паники.
3. Роуты UI покрываются тестами `hds-ui/tests/agent_*.rs` (5 файлов) — отдельный живой `hds ui` не поднимаем.
4. Релизный состав не меняется: три бинаря (§5.3). Резидент `llm_host` (pid-файл в `%ProgramData%`) не трогаем.

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Потерян `pub`-путь `hds_app::agent_service::X` / `agent_session::X` | `E0432` в `hds-ui` (glob) или тестах | вернуть имя в `pub use` mod.rs; сверить со списком `pub fn` исходника |
| Общий хелпер понадобился двум модулям | `E0603`/`E0425` после разреза | хелпер (не ручку) перенести в `mod.rs` как `pub(super)` |
| `pub(crate) use` factories не поднят до `pub` | `E0365`/`E0432` в `agent_result.rs:34` | `pub use` в `hds-app/src/agent_sync.rs` (§2 п. 2) |
| Shim сломал путь `crate::cmd::agent_sync::cmd_sync` | компиляция `hds-cli` падает | shim = `pub use hds_app::agent_sync::*;`, `cmd/mod.rs` не трогать |
| V2-31: соблазн «улучшить» один из входов | diff поведения CLI/UI | НЕ унифицировать; расхождение уже в DEFECTS |
| Потеряны `cfg`-атрибуты в `hds-cli` | `cargo check` server-профиля красный | атрибуты едут вместе с кодом; в `cmd/mod.rs` есть `#[cfg(feature = "anonymize")]` — не трогать |
| `ServiceReply` исчез из `agent_service` | `E0432` в `hds-ui/src/lib.rs:68` | оставить `pub type ServiceReply = Reply;` в mod.rs |
| `mod tests` не скомпилировался в новом модуле | `cargo test -p hds-app` падает | разбить тесты по модулям, `use super::*` поправить |
| Резидент держит `target\release\*.exe` | `cargo build --release`: os error 5 | dev-машина: остановить, собрать, вернуть (§5.4 п. 4) |
| Флейк `agent_acceptance` (D-3) | полный прогон красный на «профиль .cline изменился» | перезапустить `-p hds-cli --test agent_acceptance`; не регрессия F |

---

## 7. Чего в фазе F делать нельзя

* Менять `Reply`/`ServiceReply` с HTTP-кортежа на доменные типы (план V2 §4 — отдельный проход после V2-23).
* Менять публичные пути `hds_app::agent_service::*`, `hds_app::agent_session::*`, `hds_cli::cmd::agent_sync::*`.
* Выносить `println!`/`eprintln!`/коды `i32` из `agent_sync` (ввод-вывод — вне прохода).
* Править `hds-ui` и `hds-mcp` (при аварийном `E0432` — только вернуть `pub use` в `hds-app`, не код UI).
* Менять тексты ответов/сообщений и коды возврата CLI/UI (на них завязаны `hds-ui/tests/agent_*` и `hds-cli/tests/agent_*`).
* Добавлять внешние зависимости или новые крейты; менять `[dependencies]`/`[features]` манифестов.
* Править исторические отчёты (`AGENT_*`, `W*_REPORT.md`, `*_STAGES.md`, `*_CODE_REVIEW*`, `PLAN_*`, `STATUS.md`), корневой `README.md`, `ARCHITECTURE_REFACTOR_PLAN.md` (v1) и тексты шагов в `ARCHITECTURE_REFACTOR_PLAN_V2.md` (кроме одной ссылки на этот файл в §3, фаза F).
* Трогать глобалы `GLOBAL`/`APP`/`LLM_JOB` (замена статиков — отдельный проход, план V2 §4).
* Менять состав релизной поставки и команды сборки CI/установщиков.

---

## 8. Вопросы владельцу

1. **V2-31:** расхождение CLI/UI в `project add/rm` (входные данные, доп. валидация UI, побочные действия при rm)
   подтверждено по коду и будет записано в `ARCHITECTURE_REFACTOR_DEFECTS.md` без унификации — как предписывает план.
   Нужно ли владельцу отдельное решение «свести входы к одному» в следующих проходах? (Вопрос учётный, шаг не блокирует.)
2. **V2-30:** `println!`/`eprintln!` и `i32` остаются внутри `hds_app::agent_sync` (план V2 §4). Подтверждено, что
   вынос ввода-вывода — отдельный проход, не эта фаза.

---

## 9. Отчёт исполнителя (заполняется по ходу)

Для каждого шага: коммит, отклонения от §4, результаты проверок (команда → результат), ссылки на записи в
`ARCHITECTURE_REFACTOR_DEFECTS.md`/`BACKLOG.md`, если нашлось.

| Шаг | Коммит | Отклонения / что обнаружено | Проверка |
|---|---|---|---|
| V2-30 | `553b4e0a` | Как в §4, без правок тела: `git mv` + один `pub(crate) use` → `pub use` + shim `pub use hds_app::agent_sync::*;` (5 строк). Подтверждено: `agent_sync.rs` не использует `crate::` вовсе; `Cargo.toml` обоих крейтов не менялись. Смоук §5.4 п.2 дал не тот текст, что ждали: `agent sync --once` **без** `--project/--all` печатает `usage` и код 2 (флаг обязателен по разбору аргументов); «зона не настроена» видна только на `--all --once` → `анонимная зона выключена (agent.enabled: false)`, код 1; `--project P0001 --once` → `проект P0001 не зарегистрирован`, код 2. Падений/паник нет — расхождение только в формулировке плана | `cargo build -p hds-app -p hds-cli` ok; `Select-String -Path crates/hds-app/src/agent_sync.rs -Pattern 'crate::cmd::'` → пусто; `cargo test -p hds-app -p hds-cli --test agent_sync --test agent_run --test agent_result --test agent_acceptance` → 1+6+7+17 passed; `cargo test -p hds-cli --test agent_project_rm --test agent_init` → 4+5 passed; `cargo tree -p hds-cli -e normal` → `hds-app` есть (было и раньше); `hds.exe agent sync` → `usage`, код 2 (как на `7354a833`) |
| V2-31 | `3258fee4` | Общий кусок вынесен как в §4 — `projects::create(id, path, name, provider, model)`. Уточнение: `create` **не** фильтрует пустые `provider`/`model` (`unwrap_or(DEFAULT_*)`), потому что фильтрация входа у CLI и UI разная (`--provider ""` у CLI исторически сохраняется, UI отбрасывает пустое и подставляет DEFAULT); так поведение обоих входов осталось байт-в-байт прежним. Имя фильтруется по непустоте, как в §4. В `agent_run.rs` снят ставший ненужным `Project` из импорта (`use hds_agent::projects;`). Unit-тест `projects::tests::create_fills_defaults_and_name_fallback` (+1 к счётчику workspace-тестов). Расхождение CLI/UI записано в `ARCHITECTURE_REFACTOR_DEFECTS.md` как **D-4** (статус `WONTFIX` в фазе F) | `cargo test -p hds-agent projects` → 7 passed; `cargo test -p hds-app` → 74 passed/1 ignored; `cargo test -p hds-cli --test agent_project_rm --test agent_run` → 5+7 passed; `cargo test -p hds-ui --test agent_api` → 11 passed |
| V2-32 | `bb30d659` | **Отклонение от §4** (компилятор, E0255): `mod projects;`/`mod settings;` конфликтуют с `use hds_agent::{projects, settings};` — одно имя не может быть дважды в модуле. Решение: в `mod.rs` реестр и настройки зоны подключены псевдонимами `use hds_agent::{projects as agent_projects, settings as agent_settings};` (30+30 вхождений переписаны внутри `mod.rs`), а подмодули импортируют `hds_agent::{projects, settings}` напрямую — внутри них конфликта нет. `use hds_agent::labels::{…}` из `mod.rs` удалён (переехал в `labels.rs`). `registry_counts` поднят до `pub(super)` — его зовёт `/state`, оставшийся в `mod.rs`. Тесты `merge_request_*`/`merge_id_of` (60 строк) уехали в `labels.rs` по §4 («разбить по модулям») | `cargo check -p hds-app -p hds-ui -p hds-cli -p hds-mcp --all-targets` ok, 0 warnings; `cargo test -p hds-app` → 74 passed; `cargo test -p hds-ui --test agent_api --test agent_labels` → 11+2 passed; `Get-ChildItem crates/hds-app/src/agent_service` → `mod, projects, labels`; публичных имён `agent_service` — 41, `Compare-Object` с `7354a833` пуст |
| V2-33 | `a9a422a4` | Границы §4 соблюдены (`results` = 75–926 и 1150–1621 бывш. нумерации, `settings` — остальное). Уточнения по видимости (иначе E0616/E0624): `results_err`, `api_err`, `with_mirror`, `with_client_mirror` → `pub(super)` в `results.rs` (их зовут `labels`/`projects`; `labels.rs` импортирует через `super::results::{…}`); `tail_lines` → `pub(super)` в `settings.rs` (его зовёт `history_state` из `results.rs`); `const JOURNAL_MAX_BYTES` переехал в `settings.rs` (использует только `tail_lines`), `pub const JOURNAL_TAIL` остался в `mod.rs`. `field_str`/`field_bool`/`field_u64` остались в `mod.rs` **приватными** — поднимать до `pub(super)` не потребовалось (дети видят приватные имена родителя), `pub(super)` добавлен только там, где он нужен по факту. Тесты разложены: `project_ids_follow_d21`/`next_id_takes_first_free` → `projects.rs`, `results_errors_map_to_http_codes` → `results.rs`, `tail_lines`/`settings_request`/`history_request` → `settings.rs`; в `mod.rs` тестов не осталось | `cargo check -p hds-ui -p hds-cli -p hds-mcp --all-targets` ok, 0 warnings; `cargo test -p hds-app` → 74 passed/1 ignored (прежнее число — тесты не потеряны); `cargo test -p hds-ui --test agent_results --test agent_settings` → 8+3 passed; `cargo test -p hds-ui --test agent_chat` → 9 passed; набор из 41 публичного имени совпадает с `7354a833` |
| V2-34 | `bdb9c9f6` | Границы §4 соблюдены. Видимость (E0616/E0624 — теперь родитель читает поля ребёнка): у `Turn` подняты до `pub(super)` поля `busy`, `opened`, `stop`, `aborted`, `events`, `session`, `pump` и методы `new`, `push`, `ask_state` (+ `Item::to_json`), `pump_loop` → `pub(super)`; у `AskState` — `post`/`wait` → `pub(super)`. `AskWait` остался непубличным (`pub(super)`), в тестах `mod.rs` обращение стало `ask::AskWait::…` — публичный API не расширен. Импорты `mod.rs` сокращены (`VecDeque`, `AtomicBool`, `Condvar`, `JoinHandle`, `SystemTime`, `GatewayEvent` ушли с кодом) | `cargo check -p hds-ui -p hds-cli -p hds-mcp --all-targets` ok, 0 warnings; `cargo test -p hds-app` → 74 passed; `cargo test -p hds-ui --test agent_api` → 11 passed; `cargo test -p hds-ui --test agent_chat` → 9 passed; `Get-ChildItem crates/hds-app/src/agent_session` → `mod, turn, ask`; публичных имён `agent_session` — 15, `Compare-Object` с `7354a833` пуст; `Select-String` по `hds-ui/src` даёт только `AgentApi`, `global`, `RING`, glob-реэкспорт |

### 9.1 Приёмка фазы целиком

| Проверка (§5) | Команда | Результат |
|---|---|---|
| 5.1 формат | `cargo fmt --all -- --check` | чисто (exit 0) |
| 5.1 clippy | `cargo clippy --workspace --all-targets -- -D warnings` | `Finished`, 0 замечаний |
| 5.1 check | `cargo check --workspace --all-targets` | `Finished`, 0 warnings |
| 5.1 тесты пяти крейтов | `cargo test -p hds-app -p hds-cli -p hds-agent -p hds-ui -p hds-mcp` | зелено (входит в полный прогон строкой ниже) |
| 5.1/5.3 полный прогон | `cargo test --workspace --no-fail-fast` | **1076 passed / 0 failed / 14 ignored**, 135 целей. Базовая линия после фазы E — 1075/0/14; +1 — новый юнит-тест `projects::create` (V2-31). Флейк `agent_acceptance` (D-3) не проявился |
| 5.2 структура | `Test-Path crates/hds-app/src/agent_sync.rs` → `True`; `(Get-Content crates/hds-cli/src/cmd/agent_sync.rs).Count` → 5 (shim); `Select-String agent_sync.rs 'crate::'` → пусто; `agent_service/` → `mod, projects, labels, results, settings`; `agent_session/` → `mod, turn, ask` | совпадает с ожиданием |
| 5.2 пути UI | `Select-String crates/hds-ui/src 'hds_app::agent_service::'` | только glob `agent.rs:19` + `ServiceReply` (`lib.rs:68`) |
| 5.3 профили | `cargo check -p hds-cli` (desktop) и `cargo check -p hds-cli --no-default-features --features server,anonymize` | оба `Finished`, 0 warnings |
| 5.3 серверные роуты | `cargo test -p hds-ui --no-default-features --features server --test server_routes` | 1 passed (`/api/agent/*` = 404) |
| 5.3 релиз | `cargo build --release -p hds-cli -p hds-mcp -p hds-llama` | `Finished` за 19.5 с; в `target\release` три бинаря: `hds.exe`, `hds_mcp.exe`, `llm_host.exe`. Резидент не был запущен — освобождать `target\release` не пришлось |
| 5.4 смоук | `hds.exe agent sync` (без аргументов) → прежний `usage`, код 2; `hds.exe agent project list` на `HDS_CONFIG={}` → «проектов нет…», код 0; `agent sync --all --once` → «анонимная зона выключена (agent.enabled: false)», код 1 (без паники) | совпадает (с уточнением по тексту из строки V2-30) |
| живые роуты UI | не поднимались (§5.4 п.3): покрыты пятью файлами `hds-ui/tests/agent_*` (`agent_api`, `agent_labels`, `agent_results`, `agent_settings`, `agent_chat`) | 11+2+8+3+9 passed |

Записи в журнале дефектов: **D-4** (V2-31, расхождение CLI/UI `project add/rm`, `WONTFIX` в фазе F). Новых записей в `BACKLOG.md` фаза не потребовала.
