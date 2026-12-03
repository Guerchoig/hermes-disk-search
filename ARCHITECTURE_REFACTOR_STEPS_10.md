# Отчёт: шаг 10 — разрезание `hds-index::diag` (4789 LOC)

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 10», §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–10 выполнены и проверены; шаги 11–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_9.md`](ARCHITECTURE_REFACTOR_STEPS_9.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| `hds-index::diag` (4790 LOC) → `diag/{mod,index,gpu,anonymize,agent,transcribe}.rs` | `git mv diag.rs diag/mod.rs`, затем механический перенос по подсистемам; в `mod.rs` остались `Check`, константы, `run_checks`, тесты и реэкспорт прежнего публичного API | `cargo test -p hds-index diag` | ✅ **26 passed, 0 failed** (`test_exit=0`); публичный API и тексты пунктов не изменились |

Метрика §4 «God objects (>1500 LOC)»: `diag` был **4789** строк в одном файле,
теперь максимум — `diag/index.rs` **1239**. Осталось 6 god-объектов плана
(`hds-llama::host`, `hds-agent::results`, `hds-agent::mirror`, `hds-llama::config`,
`hds-ui::lib` и др.) — шаги 11–14.

---

## 2. Что сделано

### 2.1 Карта файлов

| Файл | Строк | Что внутри |
|---|---|---|
| `diag/mod.rs` | 1026 | `Check` + `impl`, `PROBE_TIMEOUT`, `DIAG_WORKER_IDLE`, `run_checks`, тесты (845 строк), реэкспорт API |
| `diag/index.rs` | 1239 | БД и корни, OCR (tesseract, `missing_langs`), чат-роль/провайдер, embedding (+контекст), `worker_caps`, лемматизатор/MPP/реранк, профиль, аудит, периметр, очередь записи, `layout`, `which` |
| `diag/agent.rs` | 1053 | все `agent-*` (A6.1) + `agent_diag_tests` |
| `diag/transcribe.rs` | 1006 | ffmpeg (`ffmpeg_exe`/`engine_dir`/`ffmpeg_verdict`), диаризация (`DiarSummary`/`DiarBackend`/`NemotronCheck`), модели (`TranscribeSummary`), демон, автотранскрибация, легаси-путь через `llm_host` |
| `diag/gpu.rs` | 493 | `check_gpu_observability`, `gpu_layout_from_yaml`, `role_device_from_cfg`, `preset_hint_text`, `check_gpu_roles{,_live}` |
| `diag/anonymize.rs` | 114 | `has_gliner_onnx`, `check_anonymize` |

### 2.2 Как переносилось

Функции группировались по подсистемам, а не по порядку в файле (в исходнике они
перемешаны: например, `check_gpu_observability` стоит на 810-й строке, а остальной
GPU-код — на 1956–2350). Границы блоков (включая doc-комментарии и `#[cfg(...)]`)
определялись скриптом по элементам верхнего уровня; после сборки проверено, что
**ни одна непустая строка исходника не потеряна** (скрипт-валидатор: 4789 строк,
покрытие диапазонами полное, «висячих» doc-комментариев нет).

Видимость: внутренние функции, которые нужны соседнему модулю или тестам,
стали `pub(super)` (в исходнике они были приватными в одном файле); публичный
API остался `pub`.

### 2.3 Публичный API — без изменений

`diag/mod.rs` реэкспортирует всё, что было `pub` в `diag.rs`, поэтому внешние пути
не менялись:

| Потребитель | Что использует |
|---|---|
| `crates/hds-cli/src/support.rs` | `pub use hds_index::diag::{norm_path, probe_role, props_context, resolve_model, role_addr, runtime_dir, tesseract_ready, which, Probe, PROBE_TIMEOUT}` |
| `crates/hds-cli/src/cmd/check.rs` | `run_checks`, `Check` |
| `crates/hds-cli/src/cmd/agent.rs` | `check_agent_for` |
| `crates/hds-cli/src/cmd/transcribe.rs` | `check_auto_transcribe_dirs`, `check_diarization`, `requested_backend_check` |
| `crates/hds-ui/src/lib.rs` | `run_checks` (страница `/api/diagnostics`) |
| `crates/hds-cli/tests/check_core.rs` | `check_db`, `check_roots` |

Тексты пунктов, `id`, статусы, порядок `run_checks` и оба тестовых модуля

---

## 3. Что сохранено дословно (контракт)

* **Тексты и `id` всех пунктов** (`config`, `db`, `roots`, `chat`, `embedding`,
  `embedding-ctx`, `ocr`, `ffmpeg`, `lemmatizer`, `mpp`, `rerank`, `profile`,
  `audit`, `perimeter`, `queue`, `chat-provider`, `diarization`, `transcribe*`,
  `anonymize`, `agent-*`, `layout`, `gpu-observability`, `gpu-roles`, `gpu-manual`)
  — перенесены как есть, тесты сравнивают подстроки заголовков и `msg`;
* **Порядок пунктов в `run_checks`** — не менялся (важен для `hds check`:
  вывод читается людьми и парсится скриптами по порядку);
* **Поведение статусов**: `fail`/`warn`/`ok` и условия их выставления
  (например, `anonymize` — `warn`, а не `fail`; `diarization` без ffmpeg —
  `fail`) не менялись;
* **`hds-core` не тронут**: `Config`, `dig`, `db`, `http`, `tools`, `queue`,
  `roots`, `audit` используются теми же вызовами;
* **Тесты** — оба модуля (`tests` и `agent_diag_tests`) перенесены без правок
  логики; во втором изменено только имя (`mod tests` внутри `agent.rs`), т.к.
  он тестирует исключительно `agent-*`-функции и использует приватные
  помощники этого файла.

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-index diag`** (критерий) | `test_exit=0`: **26 passed**, 0 failed (21.75 с) |
| `cargo test -p hds-index --lib` | `lib_exit=0`: **51 passed**, 0 failed (26 diag + 25 остальных) |
| `cargo test -p hds-cli --test check_core` | `cc_exit=0`: 4 passed (`check_db_ok_on_temp_db`, `check_roots_*`) — публичный API `diag` из CLI работает |
| `cargo check -p hds-index --all-targets` | 0 ошибок, 0 предупреждений |
| `cargo check --workspace` | `ws_exit=0` |
| `cargo clippy -p hds-index --all-targets` | `clippy_exit=0`, замечаний нет |
| `cargo fmt --check -p hds-index` | `fmt_exit=0` (после `cargo fmt -p hds-index`; diff был только в новых файлах `diag/*.rs`) |

---

## 5. Состояние git (после шага 10)

```
RM crates/hds-index/src/diag.rs -> crates/hds-index/src/diag/mod.rs
?? crates/hds-index/src/diag/agent.rs       (1053)
?? crates/hds-index/src/diag/anonymize.rs   (114)
?? crates/hds-index/src/diag/gpu.rs         (493)
?? crates/hds-index/src/diag/index.rs       (1239)
?? crates/hds-index/src/diag/transcribe.rs  (1006)
?? ARCHITECTURE_REFACTOR_STEPS_10.md        (этот отчёт)
```

Остальное рабочее дерево — из шагов 1–9. Ничего не закоммичено.

---

## 6. Замечания на будущее (шаги 11–14 — та же операция)

1. **`git show` через пайплайн PowerShell портит UTF-8.** При разрезании
   `git --no-pager show HEAD:file | Set-Content -Encoding UTF8` превратил
   кириллицу в mojibake (`╨║╨╛╨┤`): `git show` пишет байты в консольную
   кодировку, а `Set-Content` сохраняет уже испорченные строки.
   **Рабочий приём:** брать исходник из рабочего дерева (`git checkout HEAD -- <file>`
   при необходимости) и писать файлы через
   `[System.IO.File]::WriteAllLines($path, $lines, (New-Object System.Text.UTF8Encoding($false)))`;
   после генерации — проверить кириллицу чтением файла.
2. **`Measure-Object -Line` не считает пустые строки.** Для сверки «сколько
   строк в файле» использовать `(Get-Content …).Count`; иначе файл 4789 строк
   «выглядит» как 4539 и кажется, что потеряны данные.
3. **`@(@(a,b))` в PowerShell разворачивается** в плоский массив — карта
   диапазонов должна быть строками (`'72-84,85-232'`), иначе одиночный диапазон
   молча не применяется (поймано на `anonymize`).
4. **Видимость.** Внутренние помощники стали `pub(super)`; при следующем
   разрезании не забывать про поля структур, которые трогают тесты
   (`RoleBin` пришлось открыть отдельно), и про импорты, нужные только тестам —
   их держим под `#[cfg(test)]`, иначе `cargo check` даёт `unused import`.
5. **Смешанные группы.** В `diag` почти все подсистемы шли непрерывными
   блоками; исключения — `ffmpeg` (стоял внутри index-части) и
   `check_gpu_observability` (в начале файла). При разрезании `hds-llama::host`
   и `hds-agent::*` ожидать того же: группировать по смыслу, а не по порядку.

---

## 7. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 11 | `hds-llama::host` (4300 LOC) → `host/{mod,lifecycle,roles,facade}.rs` | `cargo test -p hds-llama host` |
| 12 | `hds-agent::results` (3107 LOC) → `results/{mod,decide,backup,journal}.rs` | `cargo test -p hds-agent results` |

перенесены без изменений.
