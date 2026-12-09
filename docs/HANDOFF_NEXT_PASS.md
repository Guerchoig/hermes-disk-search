# HANDOFF: продолжение работ после закрытия прохода V2

> **Дата:** 08.12.2026 · **ветка** `agent-privacy-zone` · **HEAD** `66f0bde8`
> **Машина:** dev (правила `.cline/rules/dev-machine`: процессы `llm_host`/`hds watch`/`mcp-http`/`ui`
> можно останавливать, `config.yaml`/`data/`/`index.db` — перезаписывать; чужие незакоммиченные правки
> не откатывать; боевые `PLAN_*.md` не переписывать).
> Файл временный: после старта следующего прохода перенести в `docs/archive/` или удалить.

---

## 1. Что сделано (проход V2 закрыт полностью)

Проход `ARCHITECTURE_REFACTOR_PLAN_V2.md` (фазы A–G) **выполнен и принят**. Итоговое состояние:

| Фаза | Результат | Ключевые коммиты |
|---|---|---|
| A | CI собирает server-профиль; `hds-platform` (FFI процессов/путей); дубли `project_filter`, UTC-даты, `models_roots` убраны | до `b8ee0896` |
| B | общий `hds_core::http_server`; `hds-ui`/`hds-mcp` на нём | до `b8ee0896` |
| C | `hds-search` не зависит от `hds-index` (dev-dep); новый крейт `hds-diag` (5 010 LOC) | до `b8ee0896` |
| D | `hds-ui/src/lib.rs` 2428 → **379** строк, 7 модулей (`router`, `server`, `llm_host`, `chat_model`, `daemons`, `services`, `access`) | до `b8ee0896` |
| E | `hds-llama`: только `llm_host`; пробы → `hds-llama-tools`; `facade/` — 7 модулей | до `b8ee0896` |
| F | `hds-app`: `agent_sync` (из CLI), `agent_service/` и `agent_session/` — каталоги | `553b4e0a`…`bdb9c9f6` |
| G | `file_parser` → пакет из 5 модулей; 91 служебный `*.md` → `docs/archive/`; `PROJECT_MAP` перегенерирован; BACKLOG + B-15…B-17 | `d4b1595a`…`66f0bde8` |

**Замеры на закрытии** (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md` §9.1):

* Rust: `cargo test --workspace --no-fail-fast` → **1076 passed / 0 failed / 14 ignored**, 135 целей;
  `cargo fmt --check` и `cargo clippy -D warnings` — 0 замечаний.
* Python: `unittest discover sidecar/tests` интерпретатором `sidecar/venv-anonymize/Scripts/python.exe`
  (3.12.14) → **335 OK (skipped=2)**. Системный `python` 3.14 без `pymorphy2` даёт 5 падений по морфологии —
  это окружение, не регрессия.
* `python tools/docs/check_readme.py` → `[ok]` (373 файла, 36 глав).
* 18 крейтов, 950 отслеживаемых файлов; корневых `*.md` — 90, в `docs/archive/` — 92.

---

## 2. Что читать (в этом порядке, не больше)

1. [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) — §3 (все фазы с пометками
   «исполнено»), §4 «что сознательно НЕ входит», §7 (совместимость поставок desktop/server).
2. [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md) — §9 отчёт
   исполнителя, §11 «границы достоверности» (что реально проверялось, что нет).
3. [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md) — B-1…B-17 и раздел
   «Не вошло в проход V2»; [`ARCHITECTURE_REFACTOR_DEFECTS.md`](ARCHITECTURE_REFACTOR_DEFECTS.md) — D-1…D-4.
4. [`PROJECT_MAP.md`](PROJECT_MAP.md) — §0 сводка, §2 дерево (генерируется), §4 граф (277 рёбер).
5. [`docs/archive/README.md`](docs/archive/README.md) — как искать исторические handoff/отчёты.

Не читать целиком: `README.md` (432 КБ, пользовательский справочник) и `STATUS.md` (журнал, заморожен).

---

## 3. Факты о коде (на `66f0bde8`)

```
crates/ (18): hds-platform, hds-core, hds-extract, hds-transcribe, hds-anonymize, hds-index,
              hds-diag, hds-llama, hds-llama-tools, hds-cli, hds-clip, hds-diarize, hds-ort,
              hds-search, hds-mcp, hds-ui, hds-agent, hds-app
```

* Зависимости: `hds-core → hds-platform`; `hds-index` без `agent`/`anonymize`; `hds-search → core+clip`
  (`hds-index` только dev); `hds-diag` — отдельный слой; `hds-ui → hds-llama` только в `llm_host.rs`
  и `chat_model.rs`.
* `sidecar/hds_anonymize/file_parser/` — `__init__` 852 (FileParser + FileAssembler), `docx_xml` 494,
  `images` 646, `cells` 159, `models` 25; публичных имён (реэкспорт) — 14, `ANON_MARKER` версии 3.
* Поставка не менялась: `desktop = ["desktop","anonymize"]`, server — `--no-default-features
  --features server,anonymize`; бинари `hds.exe`, `hds_mcp.exe`, `llm_host.exe`.

---

## 4. Что делать дальше

**Сначала статусы.** В бэклоге **B-1…B-5 уже закрыты** («Статус: сделано»): `search`/`ask` на
`SearchService`, документация под единый шаблон, вкладка «Агент» вне серверной сборки, профили в
`hds-cli`/установщиках, optional-зависимости `hds-ui`. **Открыты B-6…B-17.**

| Приоритет | Пункт | Суть | Объём |
|---|---|---|---|
| **P2** | **B-12** | `hds-mcp → hds-app` тянет весь домен: критерий §4 V2-13 недостижим. Нужно решение владельца — снять критерий или ввести фасадный слой | 2–3 ч **или** 0,25 ч (снять критерий) |
| P3 | **B-6** | `db_move` / `service` → `hds_platform::process` (пятая копия `terminate`, свой `taskkill`) | 1–2 ч |
| P3 | **B-7** | убрать обёртки `models_roots` (две обёртки над `hds_diarize::models_roots`) | 0,5 ч |
| P3 | **B-8** | `resident_owner_pid` в `hds-ui` — дубль `hds_llama::resident` | 0,5–1 ч |
| P3 | **B-9** | `ProgramData`-каталоги моделей в одно место (пять независимых чтений) | 2–3 ч |
| P3 | **B-10** | `write_head` для потоковых ответов (SSE, отдача файла) | 0,5–1 ч |
| P3 | **B-11** | сборка запроса в `hds_core::http` (клиент) | 0,5–1 ч |
| P3 | **B-13** | реэкспорт `hds_core::embed` в `hds-index` держится ради тестов | 0,5 ч |
| P3 | **B-14** | устаревшие doc-ссылки после V2-12/V2-14 (`schema.rs:172`, `diag/transcribe.rs:210`) | 0,25 ч |
| P3 | **B-15** | ссылки на `docs/archive/` в замороженных документах (**нужно разрешение владельца**) | 0,25 ч |
| P3 | **B-16** | имена архивных документов в 18 комментариях кода | 0,5 ч |
| P3 | **B-17** | генератор карты: счётчики по расширениям и группировка `docs/archive` | 0,5–1 ч |
| крупное | — | `ServiceReply` → доменные типы; `TypedConfig` для `auto_transcribe.*`/`transcribe.*` + 356 `dig*`; разрезание `hds-core`/`hds-agent`/`cmd_init`; `Result<_,String>` (29 мест); замена статиков (`LLM_JOB`, `GLOBAL`) | PLAN_V2 §4, дни |
| по мере нужды | **D-2**, **D-3** | флейки `queue::tests::grant_order` и `agent_acceptance` | — |

**Рекомендация.** Двумя заходами:

1. **Пакет гигиены P3** — `B-13`, `B-14`, `B-15`(если владелец разрешит), `B-16`, `B-17`: суммарно
   ~2 ч, риск нулевой (комментарии, пути, инструмент), каждый пункт проверяется одной командой.
   Заодно разминочный прогон процесса «план → шаг → отчёт».
2. **B-12** — единственный открытый P2: сначала вопрос владельцу (снять критерий §4 V2-13 или вводить
   фасад `hds_mcp::domain`), потом шаг. Дальше — крупный проход (самое дорогое — `TypedConfig` + `dig*`).



---

## 5. Процесс работы (по образцу фаз A–G — он себя оправдал)

1. **Выбрать один предмет** (не «рефакторинг вообще») и написать детальный план
   `<ТЕМА>_PLAN.md` в стиле файлов фаз: §0 «что принято», §1 «итог проверки выполнимости» таблицей,
   §2 «расхождения плана с кодом и решения», §3 «порядок и коммиты», §4 шаги (файлы → инструкции →
   приёмка), §5 приёмка целиком, §6 риски, §7 «чего делать нельзя», §8 вопросы владельцу,
   §9 отчёт исполнителя (заполняется по ходу), §10 приложение со списками.
2. **Проверить план на коде до исполнения**: AST/`Select-String` для границ функций и импортов,
   `git -c core.quotepath=false ls-files` для списков файлов, прогон генератора, `cargo tree`.
   Номера строк фиксировать на конкретный коммит и писать «искать по имени функции».
   Проверять **свои** grep-паттерны: `git grep PATTERN -- '*.rs'` не заходит в подкаталоги — указывать
   каталог (`-- crates`), иначе получите ложное «пусто» (так было в фазе G, см. её §11.1 п. 5).
3. **Шаги атомарные**, один шаг = один коммит `refactor(<крейт>): <шаг> — <что>`. После каждого:
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo check --workspace --all-targets
   cargo test -p <затронутые крейты>
   # для hds-ui/hds-cli обязательны оба профиля:
   cargo check -p hds-cli --no-default-features --features server,anonymize
   cargo check -p hds-cli
   cargo test -p hds-ui --no-default-features --features server --test server_routes
   ```
   Для Python: `$env:PYTHONPATH='sidecar'; & sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests`.
   Для документации: `python tools/docs/check_readme.py` + `tools\docs\build_readme.ps1` и
   `git diff --exit-code -- README_SERVER_MULTIUSER.md installers/client_readme.md`.
4. **Отчёт в §9 плана**: коммит / отклонения от инструкций / «команда → результат». Находки вне
   предмета — в `BACKLOG.md` (B-N) или `DEFECTS.md` (D-N), не «попутно исправить».
5. **Правила, которые не обсуждаются**: не править замороженные документы (`STATUS.md`,
   `RELEASE_NOTES_*`, `PLAN_*.md`, `docs/archive/*`), не откатывать чужие правки, не добавлять внешние
   зависимости и не менять состав поставки без согласования, `#![forbid(unsafe_code)]` в
   `hds-ui`/`hds-mcp`/`hds-clip` не ослаблять, тексты сообщений и коды возврата не менять.

---

## 6. Быстрая проверка «всё ли на месте»

```powershell
git status --short                        # должно быть пусто
git log --oneline -3                      # ожидается 66f0bde8 (или новее)
(Get-ChildItem -Filter '*.md' -File).Count                 # 90 (корень; этот handoff лежит в docs/)
(Get-ChildItem docs\archive -Filter '*.md' -File).Count    # 92
(Get-ChildItem crates -Directory).Count                    # 18
Get-ChildItem sidecar\hds_anonymize\file_parser -Filter *.py | % Name
# 5 файлов: __init__, cells, docx_xml, images, models
$env:PYTHONPATH = (Resolve-Path 'sidecar').Path
& sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests   # 335 OK (skipped=2)
python tools/docs/check_readme.py                                                # [ok]
```

---

## 7. Готовый промт для нового чата (скопировать целиком)

```text
Ты — инженер-исполнитель в репозитории c:\Users\Sasha\hermes-disk-search (ветка agent-privacy-zone,
база: коммит 66f0bde8). Проход архитектурного рефакторинга V2 (фазы A–G) закрыт и принят.

Прочитай в этом порядке:
1) docs/HANDOFF_NEXT_PASS.md — состояние, факты, процесс, приоритеты;
2) ARCHITECTURE_REFACTOR_BACKLOG.md — пункты B-13, B-14, B-16, B-17 (и B-15);
3) ARCHITECTURE_REFACTOR_PLAN_V2.md §3–§4 — что уже сделано, чтобы не переделывать;
4) ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md §9 и §11 — образец отчёта и границ проверки.

Важно: B-1…B-5 в бэклоге помечены «Статус: сделано» — не брать их повторно. Работать только с
открытыми B-6…B-17.

Задача: пакет гигиены — закрыть B-13, B-14, B-16, B-17. По B-15 сначала спроси меня: его текст требует
разрешения на правку замороженных документов (STATUS.md, RELEASE_NOTES_*, PLAN_*).

Действуй по процессу §5 хендоффа:
- сначала напиши детальный план G2_PLAN.md по образцу файлов фаз (проверка выполнимости по коду:
  точные файлы и строки на 66f0bde8, шаги, приёмка, риски, «чего нельзя», §9 отчёт);
- проверь план на коде (grep по каталогам, а не по '*.rs'; при необходимости AST);
- один пункт бэклога = один шаг = один коммит refactor(...)/docs(...): … — …; после каждого шага
  fmt/clippy/check/test + оба профиля hds-cli + server_routes + check_readme.py; результаты — в §9;
- после каждого шага останавливайся и показывай отчёт, прежде чем идти дальше.

Ограничения: не править STATUS.md, RELEASE_NOTES_*, PLAN_*.md и docs/archive/* (кроме случая, когда я
явно разрешу B-15); не откатывать чужие правки; новых внешних зависимостей и изменений состава поставки
не делать; тексты сообщений, форматы вывода и коды возврата не менять — на них завязаны тесты.
```
