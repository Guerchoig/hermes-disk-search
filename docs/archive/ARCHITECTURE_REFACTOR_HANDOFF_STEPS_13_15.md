# Передача контекста: рефакторинг, шаги 13–15

> **Для кого.** Новый чат/агент, который продолжит выполнение
> [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) с **шага 13**.
> **Дата:** 2026-12-03 · ветка `agent-privacy-zone` · правки **не закоммичены**.
> **Предыдущая передача:** [`ARCHITECTURE_REFACTOR_HANDOFF.md`](ARCHITECTURE_REFACTOR_HANDOFF.md)
> (шаги 8–15; этот файл его заменяет — состояние обновилось).

---

## 1. Что прочитать в первую очередь

| Файл | Зачем |
|---|---|
| `ARCHITECTURE_REFACTOR_PLAN.md` | сам план: §2 целевая архитектура, §3 шаги 13–15, §4 метрики, §5 риски |
| `ARCHITECTURE_REFACTOR_STEPS_10.md` | рецепт разрезания god-object (`diag` 4789 → 6 файлов) — рабочий шаблон |
| `ARCHITECTURE_REFACTOR_STEPS_11.md` | `host` 4299 → 4 файла; ловушки `impl`/trait-impl/`pub(super)` |
| `ARCHITECTURE_REFACTOR_STEPS_12.md` | `results` 3106 → 4 файла; резка **по именам**, а не диапазонами |
| `ARCHITECTURE_REFACTOR_DEFECTS.md` | `D-1`: флак `agent_chat::abort_cancels_pending_ask` (не ваша регрессия) |
| `ARCHITECTURE_REFACTOR_BACKLOG.md` | `B-1`…`B-5` (вне плана; без просьбы не делать) |

---

## 2. Состояние: шаги 1–12 выполнены, 13–15 — нет

| Шаг | Итог | Отчёт |
|---|---|---|
| 1 | `hds-mcp::Scope` вынесен в `scope.rs` — цикл `server ↔ schema` разорван | `STEPS_1_3` |
| 2 | крейт `crates/hds-app`: `AppContext` (320) + тесты | `STEPS_1_3` |
| 3 | `SearchService` (299): поиск/RAG, `parse_kinds`, `clamp_limit`, `format_results`, `lag_note` | `STEPS_1_3` |
| 4 | `hds-ui` — тонкий слой: `routes/{mod,search,status}.rs`; `lib.rs` 3093 → 2981 | `STEPS_4_5` |
| 5 | `hds-mcp` — тонкие инструменты (`tools.rs` 442 → 353); процессный контекст в `hds-app/src/shared.rs` | `STEPS_4_5` |
| 6 | `hds-core/src/config/` (`mod`, `schema`, `desktop`, `server`), `TypedConfig`; `dig()` сохранён | `STEPS_6_8` |
| 7 | единый `config.example.yaml` (815), `hds config init --profile desktop\|server`, установщики | `STEPS_6_8` |
| 8 | `hds-ui/src/middleware/{mod,auth,csrf}.rs`; `auth_gate(GateScope, …)`; `lib.rs` 2863 → 2653 | `STEPS_6_8` |
| 9 | features `desktop`/`server`; `routes/agent.rs`; агент не собирается в server; `lib.rs` → 2533 | `STEPS_9` |
| 10 | `hds-index::diag` 4789 → `diag/{mod,index,gpu,transcribe,anonymize,agent}.rs` (макс. 1239) | `STEPS_10` |
| 11 | `hds-llama::host` 4299 → `host/{mod,roles,facade,lifecycle}.rs` (макс. 1439) | `STEPS_11` |
| 12 | `hds-agent::results` 3106 → `results/{mod,decide,backup,journal}.rs` (макс. 1492) | `STEPS_12` |

**Осталось:** 13 (`hds-agent::mirror` 3024), 14 (`hds-llama::config` 1827),
15 (sidecar pooling — новая функциональность, не разрезание).

---

## 3. Ключевые решения, которые нельзя ломать

1. **`AppContext` не хранит `Connection`** (`rusqlite::Connection` не `Sync`):
   соединение открывается методом `connect()` на операцию; контекст `Send + Sync`
   закреплён тестом `context_is_send_and_sync`.
2. **Sidecar — ленивый и общий на процесс**: `AppContext::sidecar()` в
   `Arc<Mutex<Option<Arc<Sidecar>>>>`; `with_filter(projects)` даёт копию
   контекста с чужим фильтром, но **тот же** воркер. Шаг 15 меняет именно это
   место — аккуратно, не заводя «воркер на запрос».
3. **Процессный контекст** — `hds_app::shared::{app_context, search_service}`
   (кэш по отпечатку `config.yaml`: путь + размер + mtime). Им пользуются UI и
   MCP. **Третьей копии кэша не заводить.**
4. **Конфиг — единый шаблон с маркерами** (`desktop`, `server`), рендер в
   `crates/hds-cli/src/cmd/config.rs`; установщики вызывают `hds config init`.
5. **`Config = serde_yaml::Value` и `dig()` сохранены**; `#[deprecated]` не
   ставить (~200 вызовов уронят `clippy -D warnings`). Новый код — `TypedConfig`.
6. **Форматы ответов — контракт**: тексты ошибок MCP (`Ошибка конфигурации: …`,
   `База данных недоступна: …`, `Воркер извлечения/лемматизации: …`), `limit`
   1…30, схемы инструментов, поля JSON UI, тексты `ResultsError` (их печатают
   `hds agent result` и вкладка «Результаты»), тексты пунктов `hds check`.
7. **Зависимости §2.2**: `hds-app` не зависит от `hds-ui`/`hds-mcp`/`hds-cli`;
   presentation-крейты не тянут `hds-index`/`hds-search`/`hds-agent` **новым**
   кодом (существующие импорты — долг, не расширять).
8. **Профили сборки `hds-ui`**: `default = ["desktop"]`, `server` сильнее
   `desktop`; агентские модули/маршруты под
   `cfg(all(feature = "desktop", not(feature = "server")))`.
9. **CLI пока со своей сборкой поиска** (`cmd/search.rs`, `cmd/ask.rs`) — долг
   `B-1`, не «исправлять» попутно: вывод CLI — контракт.
10. **Гейты UI** — одна точка `middleware::auth::auth_gate(GateScope::{Admin,User})`;
    CSRF — `middleware::csrf::csrf_ok`; аудит отказов внутри гейта.

---

## 4. Правила работы (соблюдались на шагах 1–12)

1. **Один шаг плана = один заход.** Сделал → проверил ровно критерий плана +
   `cargo check --workspace` + `cargo clippy -p <крейт> --all-targets` +
   `cargo fmt --check -p <крейт>` → короткий отчёт → стоп и ждать «продолжай».
2. **Ничего не коммитить**: правки остаются в рабочем дереве.
3. **Не трогать** боевые `PLAN_*.md`, исторические `RELEASE_NOTES_*`,
   `*_HANDOFF*.md` (только добавлять новые) и чужие незакоммиченные изменения.
4. **Новый код — по-русски в доккомментариях**, со ссылкой на пункт плана;
   тесты — рядом с кодом.
5. **Отчёт** — отдельным файлом `ARCHITECTURE_REFACTOR_STEPS_*.md`.
6. **Если тест падает** — сначала проверить, не `D-1` (флак агентского теста);
   доказательство «не моя регрессия»: `git stash -u` → прогон на HEAD → `git stash pop`.

---

## 5. Рецепт разрезания god-object (проверен на шагах 10–12)

```powershell
# 1) копия исходника в TEMP (читаем ЕЁ, а не рабочий файл — после mv он станет mod.rs)
Copy-Item crates\<крейт>\src\<файл>.rs $env:TEMP\orig.rs -Force
# 2) создать каталог и переименовать (git сохранит историю: статус R)
New-Item -ItemType Directory -Force crates\<крейт>\src\<файл> | Out-Null
git mv crates/<крейт>/src/<файл>.rs crates/<крейт>/src/<файл>/mod.rs
# 3) скрипт разбора (TEMP\split.ps1): элементы верхнего уровня + методы impl,
#    карта «имя -> файл», генерация файлов через
#    [System.IO.File]::WriteAllLines($p, $out, (New-Object System.Text.UTF8Encoding($false)))
powershell -NoProfile -ExecutionPolicy Bypass -File $env:TEMP\split.ps1
# 4) шапки модулей и видимость — editor'ом (не скриптом), затем итерации:
cargo check -p <крейт> --all-targets --message-format short
```

**Обязательные ловушки (из шагов 10–12):**

| Ловушка | Как обойти |
|---|---|
| `git show \| Set-Content` портит UTF-8 (кириллица → `╨║╨╛╨┤`) | исходник — из рабочего дерева (`Copy-Item`), запись — `[IO.File]::WriteAllLines` + `UTF8Encoding($false)`; после генерации проверить кириллицу чтением файла |
| `Get-Content \| Measure-Object -Line` не считает пустые строки | для «сколько строк» — `(Get-Content …).Count` |
| `@(@(a,b))` в PowerShell разворачивается в плоский массив | карту диапазонов задавать строками: `'72-84,85-232'` |
| `$Matches[2]` в regex `^(pub(\(crate\))? )?(fn\|…)` — это `(crate)` | вид элемента — **`$Matches[3]`**; ошибка тихо превращает все элементы в `skip` |
| `Balance-End` на многострочных сигнатурах обрывается на первой строке без `{` | ждать открывающую `{` (`$opened`), иначе `append_message`/`decide` режутся |
| `-match 'Mirror'` ловит `MirrorError` | для «это impl Mirror?» — `^impl(<[^>]*>)?\s+Mirror` |
| `use super::*;` в подмодулях при реэкспорте их имён в `mod.rs` | E0255 — только явные `use super::{…}` |
| `pub(super)` в trait-impl (`Drop`, `Display`, `From`, `Backend`) | E0449 — нельзя; массовую замену `^    fn` просматривать руками |
| поля структур нужны соседнему модулю | `pub(super)` и на поля, включая tuple-поля (`WhisperCell(pub(super) …)`) |
| локальный `mod facade` затеняет `crate::facade` | обращения к внешнему — полным путём |
| `cargo fmt` по крейту | сначала `--check` и убедиться, что diff **только** в новых файлах; иначе он переформатирует чужое |

**Проверка полноты переноса:** скрипт-валидатор «покрытие» — каждая непустая
строка исходника (кроме шапки `use` и обёрток `impl`/`}`) должна попасть в
элемент; вывод — список `GAP`/`SKIP`. На шаге 11 так нашлась потерянная `}`,
на шаге 12 — обрыв `append_message`.


---

## 6. Особенности этой машины

| Особенность | Что делать |
|---|---|
| **Терминал подставляет лишний символ** (`сcargo`, `с#`) и команда падает | начать команду с `#` и перевода строки: `"#\n<команда>"`; ошибку «Имя "с#" не распознано» не считать результатом |
| Терминал иногда **«сходит с ума»**: вставляет команду по символу, теряет вывод | повторять команду; результат писать в файл (`*> $env:TEMP\x.txt`) и читать через `Select-String`/`Get-Content` (PS `*>` пишет UTF-16 — `read_files` на такой файл не годится) |
| Вывод консоли искажает кириллицу | судить о содержимом через `read_files` |
| `git status` иногда отвечает минутами | не блокироваться: работать через `read_files`/`search_codebase` |
| PowerShell 5.1 читает `.ps1` без BOM как ANSI | в `.ps1` — только ASCII (или файл с BOM) |
| Диск уже очищен (~75 ГБ) | первый прогон тестов дольше (перелинковка); при «отказано в доступе» на `target\release\*.exe` — снять занятые процессы |
| Машина **разработческая** | `llm_host`, `hds watch`, `hds mcp-http`, `hds ui` можно останавливать/запускать; `config.yaml`, `data/`, `index.db` — перезаписываемы |
| Агентские e2e-тесты требуют Node + `sidecar/hds_agent/dist/worker.mjs` | `agent_chat`/`agent_results` идут 2–130 с и содержат флак `D-1` |

---

## 7. Что осталось: шаги 13–15

### Шаг 13 — `hds-agent::mirror` (3024 LOC) → `mirror/{mod,forward,reverse,registry}.rs`

Критерий: `cargo test -p hds-agent mirror`.

Карта `crates/hds-agent/src/mirror.rs` (номера строк — до разрезания):

| Строки | Что |
|---|---|
| 53–149 | утилиты: `MAX_NAME_LEN`, `is_service_dir`, `is_service_file`, `kind_for`, `split_path`, `fit_component`, `split_name`, `unique_name`, `sha256_hex`, `sha256_file`, `canonical_clean` |
| 176–247 | `ScannedFile`, `walk_files`, `walk_dir` |
| 248–301 | `Stable`, `wait_stable_at` |
| 302–451 | трейты `Anonymizer` (8 методов) и `TextExtractor` + реализации для `hds_anonymize::Client`/`hds_extract::Worker`, `join_segments` |
| 471–615 | `LazyAnonymizer`, `LazyExtractor` (+`Drop`, +реализации трейтов) |
| 616–691 | `MirrorError` (+`Display`/`Error`/`From<RegistryError>`), `SyncReport` (+`changes`) |
| 692–1710 | `struct Mirror<'a>` — поля (часть `pub(crate)`) |
| 1711–1799 | `MissingAction`, `is_forward_managed`, `rel_to_path`, `safe_components`, `copy_file`, `move_file`, `has_image` |
| 706–1696 | `impl Mirror`: `new`, `from_config`, `set_sync_settings`, `set_max_file_mb`, `sync_once{,_cancellable}`, `sync_forward`, `mark_status`, `publish`, `write_image`, `plan_anon_rel`, `rename`, `remove_missing`, `sync_reverse`, `consider_new_file`, `make_variant`, `validate_variant`, `emit_agent_new`, `free_project_name`, `base_path`, `pending_path`, `tmp_root`, `tmp_path`, `image_map_path`, `prune_empty_dirs` |
| 1812–3024 | тесты (≈35) |

Ориентир: `forward.rs` — `walk_*`, `sync_forward`, `publish`/`write_image`,
`consider_new_file`/`make_variant`/`validate_variant`/`emit_agent_new`,
`remove_missing`; `reverse.rs` — `sync_reverse`, `rename`, `prune_empty_dirs`,
`tmp_*`; `registry.rs` — `base_path`, `pending_path`, `image_map_path`,
`kind_for`, `has_image`; `mod.rs` — `Mirror`, `MirrorError`, `SyncReport`,
трейты + `Lazy*`, утилиты, тесты.

**Ловушки.** `impl<'a> Mirror<'a>` в файле один — его методы придётся резать по
именам (шаг 12). `Mirror` держит `&'a mut dyn Anonymizer`/`&'a mut dyn
TextExtractor`: методы, которые их зовут, должны остаться в модулях, видящих
поля (они `pub(crate)`). Тесты (≈850 строк) используют приватные помощники —
импортировать под `#[cfg(test)]`.


### Шаг 14 — `hds-llama::config` (1827 LOC) → `config/{mod,chat,roles,gpu,whisper}.rs`

Критерий: `cargo test -p hds-llama config`.

Карта `crates/hds-llama/src/config.rs` (до разрезания): `ROLES` (28),
`SINGLE_INSTANCE_ROLES` (32), `numbered_base`/`role_base`/`replica_index`/
`is_replica`/`single_instance_violation` (36–91), `TRANSCRIBE_ROLE` (92),
`Mode` (96), `GpuPolicy` (127), `GpuDeviceAssignment` (166), `GpuPreset` (179),
`AccelFacts` (325), `GpuConfig` + `Default` (355–545), `RoleConfig` (547),
`LlmHostConfig` + `contract_note` (580–632), `load` (633), `dig*` (648–669),
`build` (671–862), `config_role_names` (863), `check_unique_ports` (917),
`role_defaults` (939), `build_role` (960–1158), `ExtraArgs` (1159),
`parse_kv_type` (1176), `parse_extra_args` (1189).

**Важно.** В плане для `chat.rs` назван `ChatConfig`, но такого типа в коде
**нет**: чат-специфика живёт внутри `role_defaults`/`build_role`. Решение за
вами — либо `chat.rs` получает `Mode`/`LlmHostConfig`/`load`/`dig*`/`build`
(общая сборка), либо `build_role` делится на чат-часть и части остальных ролей.
**Публичный API (`hds_llama::config::*` и реэкспорты в `lib.rs`) не менять**;
`config.example.yaml` и его парсинг — контракт (шаг 7).

### Шаг 15 — sidecar pooling

Критерий: `cargo test -p hds-app`.

Файлы: новый `crates/hds-app/src/sidecar_pool.rs`; правка
`crates/hds-app/src/context.rs` (320 строк). Сейчас `sidecar()` —
`Arc<Mutex<Option<Arc<Sidecar>>>>` с заменой мёртвого воркера, `with_filter`
делит **слот** между копиями контекста. Нужно: пул с `acquire()`/`release()` и
RAII (`PooledSidecar`), переиспользование между запросами. Обязательно
сохранить:

* `AppContext: Send + Sync` (компиляционный тест `context_is_send_and_sync`);
* `with_filter` делит пул (иначе «воркер на запрос» — регресс проблемы 3 плана);
* idle-timeout воркера (60 с в `hds-index::Sidecar`) и закрытие по EOF stdin —
  пул не держит процесс дольше прежнего;
* сигнатуры `search_in`/`ask_in`, `routes::search_service`, MCP `tools::service`;
* 15 тестов `hds-app` зелёные.

---

## 8. Базовые цифры тестов (для сравнения после правок)

```powershell
cargo test  -p hds-agent --lib                 # 186 passed
cargo test  -p hds-agent results               # 28 passed
cargo test  -p hds-llama --lib                 # 82 passed, 2 ignored
cargo test  -p hds-llama host                  # 13 passed (11 lib + 2 интеграционных)
cargo test  -p hds-llama --test host_resident  # 14 passed
cargo test  -p hds-index --lib                 # 51 passed (26 — diag)
cargo test  -p hds-ui --lib --test ui_core --test ui_user --test ui_auth  # 46+37+5+6
cargo test  -p hds-cli --test config_init      # 14 passed
cargo test  -p hds-cli --test agent_result     # 6 passed (~42 с, живой агент)
cargo check --workspace                        # exit 0
```

---

## 9. Незакоммиченное состояние (на момент передачи)

```
 M Cargo.lock, Cargo.toml, config.example.yaml
 RM crates/hds-agent/src/results.rs  -> results/mod.rs
 RM crates/hds-core/src/config.rs    -> config/mod.rs
 RM crates/hds-index/src/diag.rs     -> diag/mod.rs
 RM crates/hds-llama/src/host.rs     -> host/mod.rs
 M crates/hds-cli/src/{cmd/config.rs, main.rs}
 M crates/hds-cli/tests/{config_init.rs, install_server_parity.rs}
 M crates/hds-mcp/{Cargo.toml, src/{http,lib,schema,server,tools}.rs}
 M crates/hds-ui/{Cargo.toml, src/{lib,page,user}.rs,
                  tests/agent_{api,chat,labels,results,settings}.rs}
 M installers/{build_rust_release.ps1, install_macos.command,
               install_server.command, install_server.ps1}
 M setup.ps1
 D server_config.example.yaml
?? crates/hds-app/                         (context, search_service, shared, lib)
?? crates/hds-agent/src/results/{backup,decide,journal}.rs
?? crates/hds-core/src/config/{desktop,schema,server}.rs
?? crates/hds-index/src/diag/{agent,anonymize,gpu,index,transcribe}.rs
?? crates/hds-llama/src/host/{facade,lifecycle,roles}.rs
?? crates/hds-mcp/src/scope.rs
?? crates/hds-ui/src/{middleware,routes}/, tests/server_routes.rs
?? ARCHITECTURE_REFACTOR_{PLAN, HANDOFF, HANDOFF_STEPS_13_15, STEPS_1_3, STEPS_4_5,
                          STEPS_6_8, STEPS_9, STEPS_10, STEPS_11, STEPS_12,
                          DEFECTS, BACKLOG}.md
?? tools/count_loc.py
```

`ARCHITECTURE_REFACTOR_PLAN.md` и `tools/count_loc.py` появились до начала работ.


---

## 10. Готовый промт для нового чата

Скопировать целиком в первое сообщение нового чата:

```text
Ты — разработчик проекта hermes-disk-search (Rust + Python/Node sidecar), продолжаешь
архитектурный рефакторинг по плану ARCHITECTURE_REFACTOR_PLAN.md. Шаги 1–12 выполнены
и проверены; правки НЕ закоммичены (рабочее дерево, ветка agent-privacy-zone).

СНАЧАЛА прочитай файлы (в этом порядке):
1) ARCHITECTURE_REFACTOR_HANDOFF_STEPS_13_15.md — передача контекста: состояние,
   решения, правила, рецепт разрезания, ловушки, что осталось (шаги 13–15).
2) ARCHITECTURE_REFACTOR_PLAN.md — план (§2 целевая архитектура, §3 шаги 13–15, §4
   метрики, §5 риски).
3) ARCHITECTURE_REFACTOR_STEPS_12.md, _11.md, _10.md — как резали god-object раньше
   (рабочий шаблон и грабли).
4) ARCHITECTURE_REFACTOR_DEFECTS.md — дефект D-1 (флак агентского теста).
5) ARCHITECTURE_REFACTOR_BACKLOG.md — B-1…B-5 (вне плана, без просьбы не делать).

ЗАДАЧА: выполнять шаги плана по одному, начиная с ШАГА 13:
crates/hds-agent/src/mirror.rs (3024 строки) → crates/hds-agent/src/mirror/
{mod,forward,reverse,registry}.rs; критерий `cargo test -p hds-agent mirror`.
Карта файла и ориентиры по файлам — в HANDOFF §7 (шаг 13).

ПРАВИЛА:
- Один шаг за заход: сделал → проверил ровно критерий плана + `cargo check
  --workspace` + `cargo clippy -p <крейт> --all-targets` + `cargo fmt --check -p
  <крейт>` → короткий отчёт (что сделано, файлы/LOC, что сохранено дословно,
  проверки, git status) → остановился и ждёшь «продолжай».
- Ничего не коммитить. Не переписывать боевые PLAN_*.md и исторические
  RELEASE_NOTES_*, *_HANDOFF*.md.
- Сохранять контракты: тексты ошибок (MCP/UI/CLI, ResultsError), поля JSON,
  форматы вывода, имена инструментов и схемы, коды выхода, тексты пунктов hds check.
- Зависимости §2.2: hds-app не зависит от hds-ui/hds-mcp/hds-cli; presentation-крейты
  не тянут hds-index/hds-search/hds-agent новым кодом.
- Новый код — по-русски в доккомментариях со ссылкой на пункт плана; тесты рядом
  с кодом. Отчёт — отдельным файлом ARCHITECTURE_REFACTOR_STEPS_13.md.
- Резать «по именам элементов и методов», а не диапазонами строк (см. HANDOFF §5).
- Если тест падает — проверь, не D-1; доказательство «не моя регрессия»:
  git stash -u → прогон на HEAD → git stash pop.

ОСОБЕННОСТИ МАШИНЫ (HANDOFF §6): терминал иногда подставляет символ («сcargo») —
начинай команду с "#\n"; вывод пиши в файл и читай через Select-String/Get-Content
(PS *> даёт UTF-16); кириллицу в консоли не читать — судить по файлам; .ps1 без BOM —
только ASCII; исходник для разрезания копировать Copy-Item (git show через пайплайн
портит UTF-8), писать файлы через [IO.File]::WriteAllLines + UTF8Encoding($false).
Диск уже очищен (~75 ГБ); агентские e2e-тесты требуют Node и содержат флак D-1.

Начни с чтения HANDOFF и плана, затем кратко подтверди понимание шага 13 и задай
единственный вопрос, если что-то неоднозначно. Не начинай правки, пока не прочитаешь
crates/hds-agent/src/mirror.rs (структуру, трейты Anonymizer/TextExtractor, impl Mirror)
и критерий шага — тесты в этом же файле (mirror::tests).
```

---

## 11. Куда идти дальше после шага 15

После закрытия шага 15 план (§3) выполнен целиком. Остаются добровольные
улучшения из [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md):
`B-1` (CLI на `SearchService`), `B-2` (документация под единый шаблон),
`B-3`…`B-5` (замечания шага 9). Коммит всей серии — решение владельца.

