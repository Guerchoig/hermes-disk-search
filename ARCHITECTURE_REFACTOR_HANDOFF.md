# Передача контекста: продолжение рефакторинга (шаги 8–15)

> **Для кого.** Новый чат/агент, который продолжит выполнение
> [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) с **шага 8**.
> **Дата:** 2026-12-03 · ветка `agent-privacy-zone` · правки **не закоммичены**.

---

## 1. Что прочитать в первую очередь

| Файл | Зачем |
|---|---|
| `ARCHITECTURE_REFACTOR_PLAN.md` | сам план: §2 целевая архитектура, §3 шаги 8–15 с критериями, §5 риски |
| `ARCHITECTURE_REFACTOR_STEPS_1_3.md` | что именно сделано в шагах 1–3 и как проверялось |
| `ARCHITECTURE_REFACTOR_STEPS_4_5.md` | шаги 4–5: UI/MCP на сервисе, метрики, флак D-1 |
| `ARCHITECTURE_REFACTOR_DEFECTS.md` | `D-1`: флакующая гонка `abort`/`busy` (к рефакторингу отношения не имеет) |
| `ARCHITECTURE_REFACTOR_BACKLOG.md` | `B-1` (CLI на `SearchService`), `B-2` (документация шаблона) |
| `PROJECT_MAP.md` | карта репозитория (устарела в части новых модулей — пересборка описана как `B-2` в бэклоге) |

---

## 2. Состояние: шаги 1–7 выполнены, 8–15 — нет

| Шаг | Итог |
|---|---|
| 1 | Цикл `hds-mcp::server ↔ schema` разорван: `Scope` живёт в `crates/hds-mcp/src/scope.rs` |
| 2 | Новый крейт `crates/hds-app`: `AppContext` (`context.rs`, 320 строк) + 15 тестов |
| 3 | `SearchService` (`search_service.rs`, 299 строк): поиск/RAG, `parse_kinds`, `clamp_limit`, `format_results`, `lag_note` |
| 4 | `hds-ui` — тонкий слой: `crates/hds-ui/src/routes/{mod,search,status}.rs`; `lib.rs` 3093 → 2981 |
| 5 | `hds-mcp` — тонкие инструменты: `tools.rs` 442 → 353; процессный контекст переехал в `hds-app/src/shared.rs` (102 строки) |
| 6 | `hds-core/src/config.rs` → `config/mod.rs`; добавлены `schema.rs` (294), `desktop.rs` (51), `server.rs` (51); `TypedConfig`; `dig()`/`Config=Value` сохранены |
| 7 | Единый `config.example.yaml` (815 строк, блоки `# === DESKTOP ONLY ===` / `# === SERVER ONLY ===`); `server_config.example.yaml` удалён; `hds config init --profile desktop|server`; установщики рендерят конфиг |

**Текущие базовые цифры тестов** (для сравнения после своих правок):

```powershell
cargo test  -p hds-core                          # lib 94 + интеграционные
cargo test  -p hds-app                           # 15
cargo test  -p hds-mcp                           # exit=0, все наборы
cargo test  -p hds-ui --lib --test ui_core       # 42 + 37
cargo test  -p hds-cli --test config_init        # 14
cargo check --workspace                          # exit=0
```

---

## 3. Ключевые решения, которые нельзя ломать

1. **`AppContext` не хранит `Connection`** (`rusqlite::Connection` не `Sync`):
   соединение открывается методом `connect()` на операцию. Контекст `Send + Sync`
   — это закреплено компиляционным тестом `context_is_send_and_sync`.
2. **Sidecar — ленивый и общий на процесс**: `AppContext::sidecar()` в
   `Arc<Mutex<Option<Arc<Sidecar>>>>`; `AppContext::with_filter(projects)` даёт
   копию контекста с чужим фильтром проектов, но **тот же** воркер.
3. **Процессный контекст** — `hds_app::shared::{app_context, search_service}`:
   кэш по отпечатку `config.yaml` (путь + размер + mtime). Им пользуются UI
   (`routes::app_context`) и MCP (`tools::service`). **Не заводите третью копию кэша.**
4. **Конфиг — единый шаблон с маркерами.** Правила рендера в
   `crates/hds-cli/src/cmd/config.rs`: блоки чужого профиля отбрасываются,
   `${NAME}` подставляется, пустой параметр удаляет строку, строка `#!` —
   заметка шаблона (в результат не попадает), итог валидируется как YAML.
   Desktop- и серверный установщики вызывают `hds config init` — **копировать
   шаблон в `config.yaml` больше нельзя**.
5. **`Config = serde_yaml::Value` и `dig()` сохранены** (план §5). Атрибут
   `#[deprecated]` не ставить: ~200 вызовов дадут предупреждения и уронят
   блокирующий `clippy -D warnings`. Новый код — через `TypedConfig`
   (`hds_core::config::{DesktopConfig, ServerConfig, schema::*}`).
6. **Форматы ответов интерфейсов — контракт**: тексты ошибок MCP
   (`Ошибка конфигурации: …`, `База данных недоступна: …`,
   `Воркер извлечения/лемматизации: …`), тексты выдачи, `limit` 1…30,
   схемы инструментов (`hds-mcp/src/schema.rs`), поля JSON UI — не менять.

7. **`hds-app` не должен зависеть от интерфейсов** (`hds-ui`, `hds-mcp`,
   `hds-cli`) — правило §2.2 плана. Обратное направление разрешено:
   UI/MCP/CLI зависят от `hds-app`.
8. **CLI пока со своей сборкой поиска** (`cmd/search.rs`, `cmd/ask.rs`) — это
   осознанный долг `B-1`, а не ошибка: не «исправляйте» попутно, вывод CLI —
   контракт (`[N] location (score X.XXXX)`, коды 0/1, поток ошибок).

---

## 4. Правила работы (соблюдались на шагах 1–7)

1. **Один шаг плана = один заход.** Выполнил — проверил критерий — остановился
   и отчитался. Не начинать следующий шаг без «продолжай».
2. **Ничего не коммитить**: правки остаются в рабочем дереве, коммит — решение
   владельца.
3. **Не трогать** боевые `PLAN_*.md`, решения в них и чужие незакоммиченные
   изменения. Не переписывать исторические документы (`RELEASE_NOTES_*`,
   `*_HANDOFF*.md`) — только добавлять новые.
4. **Проверять критерий плана** ровно той командой, что указана, плюс
   `cargo check --workspace`, `cargo clippy -p <крейт> --all-targets`,
   `cargo fmt --check -p <крейт>`.
5. **Документировать**: доккомментарии в стиле репозитория (по-русски, с
   ссылкой на пункт плана), тесты — рядом с кодом (`#[cfg(test)] mod tests`) или
   в `crates/<крейт>/tests/`.
6. **Отчёт после шага**: что сделано, какие файлы/LOC, что сохранено
   дословно, результаты проверок, состояние git. Документы — отдельными
   файлами `ARCHITECTURE_REFACTOR_*.md`.

---

## 5. Особенности этой машины (важно, иначе потеряете время)

| Особенность | Что делать |
|---|---|
| **Терминал иногда подставляет лишний символ** (`сcargo`, `сgit`) и команда не выполняется | Повторить команду; если повторяется — начать с `#` и перевода строки: `"#\n<команда>"` (лишний символ попадёт в комментарий). Ошибку «Имя "сcargo" не распознано» не считать результатом проверки |
| Вывод консоли Windows искажает кириллицу | Судить о содержимом файлов через `read_files`, а не по `Get-Content` в консоли |
| PowerShell 5.1 читает `.ps1` без BOM как ANSI | В `.ps1` — **только ASCII** (или файл с BOM). В `.command`/`.sh` BOM недопустим (ломает `#!`) |
| Диск C: был заполнен (0,9 ГБ) — падала линковка (`link.exe` 1140/1318) | Уже очищено: удалены `.pdb`/`.exe` в `target\debug\deps`, `dist`, логи, бенч-БД. Свободно **~75 ГБ**. Первый прогон тестов после этого дольше (перелинковка, без перекомпиляции крейтов) |
| `git status` иногда отвечает минутами | Не блокироваться: работать через `read_files`/`search_codebase` |
| Фоновые процессы (`llm_host`, `hds watch`, node/python воркеры) | Машина разработческая: можно останавливать/запускать; GPU освобождать при нужде |

---

## 6. Что осталось: шаги 8–15

| Шаг | Задача | Критерий |
|---|---|---|
| **8** | Middleware UI-гейтов: `crates/hds-ui/src/middleware/{mod,auth,csrf}.rs`; заменить `ui_auth_gate`/`ui_user_gate` на `middleware::auth::auth_gate` | `cargo test -p hds-ui ui_auth` |
| 9 | Разделение маршрутов desktop/server через features (`default = ["desktop"]`, `server`); `/api/agent/*` только при `desktop` | `cargo build -p hds-ui --features desktop` и `--features server` |
| 10 | `hds-index::diag` (4790 LOC) → `diag/{mod,index,gpu,anonymize,agent,transcribe}.rs` | `cargo test -p hds-index diag` |
| 11 | `hds-llama::host` (4300 LOC) → `host/{mod,lifecycle,roles,facade}.rs` | `cargo test -p hds-llama host` |
| 12 | `hds-agent::results` (3107 LOC) → `results/{mod,decide,backup,journal}.rs` | `cargo test -p hds-agent results` |
| 13 | `hds-agent::mirror` (3025 LOC) → `mirror/{mod,forward,reverse,registry}.rs` | `cargo test -p hds-agent mirror` |
| 14 | `hds-llama::config` (1828 LOC) → `config/{mod,chat,roles,gpu,whisper}.rs` | `cargo test -p hds-llama config` |
| 15 | Sidecar pooling: `hds-app/src/sidecar_pool.rs`, `AppContext` переходит на пул | `cargo test -p hds-app` |

**Совет по шагам 10–14 (разрезание god-objects):** это механические переносы.
Рабочий приём, проверенный на шаге 6/7: `git mv <file>.rs <dir>/mod.rs`, затем
`pub mod …; pub use …;` в `mod.rs` и перенос функций в новые файлы блоками
(файлы >6000 символов за один вызов `editor` не влезают), после каждого блока —
`cargo check -p <крейт>`. Публичные API не меняются — только путь модуля,
поэтому внешние вызовы остаются рабочими.

---

## 7. Незакоммиченное состояние (на момент передачи)

```
 M Cargo.lock, Cargo.toml, config.example.yaml
 M crates/hds-cli/src/{cmd/config.rs, main.rs}
 M crates/hds-cli/tests/{config_init.rs, install_server_parity.rs}
RM crates/hds-core/src/config.rs -> crates/hds-core/src/config/mod.rs
 M crates/hds-mcp/{Cargo.toml, src/{http,lib,schema,server,tools}.rs}
 M crates/hds-ui/{Cargo.toml, src/lib.rs}
 M installers/{build_rust_release.ps1, install_macos.command,
              install_server.command, install_server.ps1}
 M setup.ps1
 D server_config.example.yaml
?? crates/hds-app/                (context, search_service, shared, lib + 15 тестов)
?? crates/hds-core/src/config/{desktop,schema,server}.rs
?? crates/hds-mcp/src/scope.rs
?? crates/hds-ui/src/routes/      (mod, search, status)
?? ARCHITECTURE_REFACTOR_{PLAN, STEPS_1_3, STEPS_4_5, DEFECTS, BACKLOG, HANDOFF}.md
?? tools/count_loc.py             (был до начала работ)
```

`ARCHITECTURE_REFACTOR_PLAN.md` и `tools/count_loc.py` появились **до** начала
работ — их не трогали.

---

## 8. Готовый промт для нового чата

Скопировать целиком в первое сообщение нового чата:

```text
Ты — разработчик проекта hermes-disk-search (Rust + Python/Node sidecar), продолжаешь
архитектурный рефакторинг по плану ARCHITECTURE_REFACTOR_PLAN.md. Шаги 1–7 уже выполнены
и проверены; правки НЕ закоммичены (рабочее дерево на ветке agent-privacy-zone).

СНАЧАЛА прочитай файлы (в этом порядке):
1) ARCHITECTURE_REFACTOR_HANDOFF.md  — передача контекста: состояния, решения, правила,
   особенности машины, что осталось (шаги 8–15). Это главный документ.
2) ARCHITECTURE_REFACTOR_PLAN.md     — сам план (§2 целевая архитектура, §3 шаги 8–15,
   критерии приёмки, §5 риски).
3) ARCHITECTURE_REFACTOR_STEPS_1_3.md и ARCHITECTURE_REFACTOR_STEPS_4_5.md — что сделано.
4) ARCHITECTURE_REFACTOR_DEFECTS.md  — известный дефект D-1 (флак агентского теста).
5) ARCHITECTURE_REFACTOR_BACKLOG.md  — B-1/B-2 (вне плана, не делать без просьбы).

ЗАДАЧА: выполнять шаги плана по одному, начиная с ШАГА 8 (middleware UI-гейтов:
crates/hds-ui/src/middleware/{mod,auth,csrf}.rs, критерий `cargo test -p hds-ui ui_auth`).

ПРАВИЛА:
- Один шаг за заход: сделал → проверил ровно критерий плана + `cargo check --workspace`
  + `cargo clippy -p <крейт> --all-targets` + `cargo fmt --check -p <крейт>` → короткий
  отчёт (что сделано, файлы/LOC, что сохранено дословно, результаты проверок, git status)
  → остановился и ждёшь «продолжай».
- Ничего не коммитить. Не переписывать боевые PLAN_*.md и исторические RELEASE_NOTES_*.
- Сохранять контракты поведения: тексты ошибок MCP/UI/CLI, поля JSON, форматы вывода,
  имена инструментов и их схемы, коды выхода.
- Соблюдать правила зависимостей §2.2: hds-app не зависит от hds-ui/hds-mcp/hds-cli;
  presentation-крейты не тянут hds-index/hds-search/hds-agent напрямую (только через hds-app).
- Новый код — по-русски в доккомментариях, со ссылкой на пункт плана; тесты рядом с кодом.
- Если тест падает: сначала проверь, не известный ли это флак (D-1 в журнале дефектов).
  Для доказательства «не моя регрессия» можно отложить правки (`git stash -u`), прогнать
  тест на HEAD, затем вернуть (`git stash pop`) — так делали на шаге 4.

ОСОБЕННОСТИ МАШИНЫ (см. §5 HANDOFF): терминал иногда подставляет лишний символ
(«сcargo») — команда не выполнилась, повтори или начни с "#\n<команда>"; кириллицу в
консоли не читать — судить по файлам; .ps1 без BOM — только ASCII; диск уже очищен
(~75 ГБ свободно), первый прогон тестов после очистки дольше (перелинковка).

Начни с чтения HANDOFF и плана, затем кратко подтверди понимание шага 8 и задай
единственный вопрос, если что-то в нём неоднозначно. Не начинай правки, пока не
прочитаешь crates/hds-ui/src/lib.rs (гейты ui_auth_gate/ui_user_gate) и
crates/hds-ui/tests/ui_auth.rs — это контракт шага 8.
```

