# Отчёт: шаг 12 — разрезание `hds-agent::results` (3106 LOC)

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 12», §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–12 выполнены и проверены; шаги 13–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_11.md`](ARCHITECTURE_REFACTOR_STEPS_11.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| `hds-agent::results` (3107 LOC) → `results/{mod,decide,backup,journal}.rs` | `git mv results.rs results/mod.rs`, затем перенос по назначению: решения → `decide.rs`, копии/откат/образы → `backup.rs`, очередь сообщений и журнал → `journal.rs`; в `mod.rs` — общие типы результатов, пути `.hds-agent`, лимиты diff и тесты | `cargo test -p hds-agent results` | ✅ **28 passed, 0 failed** (`exit=0`); публичный API и тексты ошибок не изменились |

Метрика §4 «God objects (>1500 LOC)»: `results` был **3106** строк в одном файле,
теперь максимум — `results/mod.rs` **1492** (1215 из них — тесты).

---

## 2. Что сделано

### 2.1 Карта файлов

| Файл | Строк | Что внутри |
|---|---|---|
| `results/mod.rs` | **1492** | константы путей и лимитов (`SERVICE_DIR`, `BACKUP_SUBDIR`, `CONFLICTS_DIR`, `CONFLICT_SUFFIX`, `DIFF_*`), `VariantPaths`/`variant_paths`, `RefreshReport`, `RebuiltImage`, `FileInfo`, `CompareReport`, `file_info`, `diff_lines`, `clip_chars`, `line_diff`, `mentions_any` + `tests` (1215) |
| `results/decide.rs` | **691** | `Decision`, `ConflictChoice`, `DecisionReport`, `ResultsError` (+`Display`/`Error`/`From`), `normalize_rel`, `require_status`/`require_replaceable`/`failure_reason`, методы `decide`, `accept_variant`, `reject_variant`, `resolve_conflict`, `replace_with_variant`, `cleanup_decision`, `copy_variant_to_conflicts`, `compare` |
| `results/backup.rs` | **686** | `BackupCopy`, `backup_stamp`, `valid_stamp`, `mtime_of`, `restore_tmp_path`, `acquire_file_lock`/`FileLock` (+`Drop`), `rollback_backup`, `prune_under`, методы `rebuild_image`, `refresh_label_images`, `backup_path`, `rollback_accept`, `backups`, `restore`, `rebuild`, `relink` |
| `results/journal.rs` | **304** | `MessageKind`, `Message`, `DecisionEntry`, `MESSAGES_FILE`/`DELIVERED_FILE`/`DECISIONS_FILE`/`DECISIONS_ROTATE_BYTES`, `read_queue`, `mark_delivered`, `queue_prompt`, `append_message`, `append_decision`, методы `journal`, `note_failed`, `notify` |

### 2.2 Как переносилось

Файл резался **по именам элементов и методов** (а не по непрерывным диапазонам):
в исходнике четыре `impl<'a> Mirror<'a>`, и методы одного блока принадлежат разным
темам (например, в блоке 835–1265 рядом `decide`, `journal`, `rebuild_image`,
`backup_path`, `rollback_accept`, `notify`). Скрипт разобрал файл на элементы
верхнего уровня и на методы внутри `impl`, разложил их по карте «имя → файл» и
собрал в каждом файле свой `impl<'a> Mirror<'a> { … }` (несколько inherent-impl
одного типа в разных модулях — законно).

Валидатор покрытия: **3106 строк, все непустые строки вне шапки попали в
элементы**; вне переноса остались только `use`-шапка (46–61) и обёртки
`impl`/`}` — они генерируются заново.

Публичный API (`hds_agent::results::…`) сохранён реэкспортом из `mod.rs`:
`Decision`, `ConflictChoice`, `DecisionReport`, `ResultsError`, `BackupCopy`,
`Message`, `MessageKind`, `DecisionEntry`, `VariantPaths`, `RefreshReport`,
`RebuiltImage`, `FileInfo`, `CompareReport`, `normalize_rel`, `variant_paths`,
`read_queue`, `queue_prompt`, `mark_delivered`, `append_message`,
`append_decision`, `backup_stamp`, все константы.

Видимость: приватные методы `impl<'a> Mirror<'a>` и приватные функции стали
`pub(super)`; trait-impl (`Display`, `Error`, `From`, `Drop for FileLock`)
не тронуты; `FileLock` открыт как `pub(super) struct` (его возвращает

---

## 3. Что сохранено дословно (контракт)

* **Тексты ошибок** `ResultsError` (`Display`) — не менялись: CLI (`hds agent
  result`) и UI (вкладка «Результаты») печатают их как раньше, включая подсказки
  про `hds agent sync` и `conflict --choice`;
* **формат записей**: `messages.jsonl` (метки, путь, вид — без значений, I8),
  `decisions.jsonl` с ротацией `DECISIONS_ROTATE_BYTES`, штампы копий
  `YYYYMMDD-HHMMSS` (+`-2`, `-3` при совпадении), `_conflicts` с суффиксом;
* **порядок операций решения**: backup → атомарная замена → образ → очистка →
  сообщение; откат при сбое образа (AG-23) — как было;
* **разбор решений**: `accept` / `reject` / `conflict:<choice>`, `MessageKind::parse`;
* **публичный API**: `hds_ui::agent` (`variant_paths`, `ConflictChoice`,
  `Decision`, `RebuiltImage`, `Message`), `hds_cli::cmd::agent_result`
  (`BackupCopy`, `DecisionReport`, `ResultsError`), `agent_session`/`agent_run`
  (`read_queue`, `queue_prompt`, `mark_delivered`), тесты UI/CLI
  (`MESSAGES_FILE`, `variant_paths`) — компилируются и проходят без правок;
* **тесты** (`tests` 1215 строк) — перенесены в `mod.rs` без изменения логики.

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-agent results`** (критерий) | `exit=0`: **28 passed**, 0 failed (перепроверено после `cargo fmt`) |
| `cargo test -p hds-agent --lib` | `lib_exit=0`: **186 passed**, 0 failed |
| `cargo test -p hds-cli --test agent_result` | `cli_exit=0`: **6 passed** (41.8 с — живой агент) |
| `cargo test -p hds-ui --test agent_results` | `ui_exit=0`: **8 passed** |
| `cargo check -p hds-agent --all-targets` | 0 ошибок, 0 предупреждений |
| `cargo check --workspace` | `ws_exit=0` |
| `cargo clippy -p hds-agent --all-targets` | `clippy_exit=0`, замечаний нет |
| `cargo fmt --check -p hds-agent` | `fmt_exit=0` (после `cargo fmt -p hds-agent`; diff был только в новых `results/*.rs`) |

---

## 5. Состояние git (после шага 12)

```
RM crates/hds-agent/src/results.rs -> crates/hds-agent/src/results/mod.rs
?? crates/hds-agent/src/results/backup.rs   (686)
?? crates/hds-agent/src/results/decide.rs   (691)
?? crates/hds-agent/src/results/journal.rs  (304)
?? ARCHITECTURE_REFACTOR_STEPS_12.md        (этот отчёт)
```

BOM в новых файлах нет, `PLACEHOLDER` не осталось, `results.rs` удалён. Ничего
не закоммичено.

---

## 6. Замечания на будущее (шаги 13–14)

1. **Резать по именам, а не по диапазонам.** В `results` методы одной темы
   разбросаны по четырём `impl`-блокам; диапазонный подход («строки 835–1265 →
   файл») дал бы файл с чужими обязанностями. Скрипт из шага 12 (элементы +
   методы + карта «имя → файл») — рабочий шаблон.
2. **`Balance-End` должен ждать открывающую `{`.** Иначе многострочные сигнатуры
   (`pub fn append_message(\n  project_root: &Path, …`) обрываются на первой же
   строке без скобок — в шаге 11 это не проявлялось, здесь поймало `append_message`
   и `decide`.
3. **`-match 'Mirror'` ловит `MirrorError`.** Для «это impl Mirror?» нужен
   префиксный regex `^impl(<[^>]*>)?\s+Mirror`, иначе `impl From<MirrorError>`
   считается блоком методов и теряется.
4. **`$Matches[N]` считается по скобкам.** В regex `^(pub(\(crate\))? )?(fn|…)`
   вид элемента — **третья** группа (первая — весь префикс, вторая — `(crate)`);
   ошибка «Kind пустой» тихо превращает все элементы в `skip`.
5. **`Measure-Object -Line` не считает пустые строки** (напоминание из
   шага 10): для «сколько строк» — `(Get-Content …).Count`.

---

## 7. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 13 | `hds-agent::mirror` (3024 LOC) → `mirror/{mod,forward,reverse,registry}.rs` | `cargo test -p hds-agent mirror` |
| 14 | `hds-llama::config` (1827 LOC) → `config/{mod,chat,roles,gpu,whisper}.rs` | `cargo test -p hds-llama config` |

`acquire_file_lock`, который зовёт `journal`).
