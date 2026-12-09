# Отчёт: шаг 13 — разрезание `hds-agent::mirror` (3024 LOC)

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 13», §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–13 выполнены и проверены; шаги 14–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_12.md`](ARCHITECTURE_REFACTOR_STEPS_12.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| `hds-agent::mirror` (3025 LOC) → `mirror/{mod,forward,reverse,registry}.rs` | `git mv mirror.rs mirror/mod.rs`, затем механический перенос по назначению: прямой путь → `forward.rs`, обратный → `reverse.rs`, связь реестра с раскладкой хранения → `registry.rs`; в `mod.rs` — общие типы, трейты воркеров с ленивыми обёртками, утилиты имён/путей/хешей, сборка прохода и тесты | `cargo test -p hds-agent mirror` | ✅ **33 passed, 0 failed** (`exit=0`); базовая линия до правок — те же 33; публичный API и тексты ошибок не изменились |

Файл был **3024** строки в одном файле. После разрезания: `mod.rs` **1951**
(из них **1225** — тесты `mirror::tests`; прод-код ≈ 726), `forward.rs` **621**,
`reverse.rs` **459**, `registry.rs` **85**. Исполняемый (не тестовый) god-object
устранён; тесты по решению владельца шага оставлены в `mod.rs` (как и в
`results/mod.rs` шага 12), поэтому пофайловая метрика §4 «>1500 LOC» в этом
крейте читается как «прод-код 726 / тесты 1225».

---

## 2. Что сделано

### 2.1 Карта файлов

| Файл | Строк | Что внутри |
|---|---|---|
| `mirror/mod.rs` | **1951** | `MAX_NAME_LEN`, `is_service_dir`, `is_service_file`, `split_path`, `fit_component`, `split_name`, `unique_name`, `sha256_hex`, `sha256_file`, `canonical_clean`, `rel_to_path`, `safe_components`, `copy_file`; трейты `Anonymizer` (9 методов) и `TextExtractor` + их реализации для `hds_anonymize::Client`/`hds_extract::Worker`, `join_segments`; `LazyAnonymizer`/`LazyExtractor` (+`Drop`, +реализации трейтов); `MirrorError` (+`Display`/`Error`/`From`), `SyncReport` (+`changes`); `struct Mirror<'a>`; `impl Mirror` — `new`, `from_config`, `set_sync_settings`, `set_max_file_mb`, `sync_once`, `sync_once_cancellable`; `tests` (1225) |
| `mirror/forward.rs` | **621** | `ScannedFile`, `walk_files`/`walk_dir` (AG-11: junction/симлинк не обходятся, служебные имена пропускаются), `Stable`/`wait_stable_at`, `MissingAction`, `is_forward_managed`; `impl Mirror` — `max_bytes`, `sync_forward`, `mark_status`, `publish`, `write_image`, `plan_anon_rel`, `remove_missing` |
| `mirror/reverse.rs` | **459** | `move_file`; `impl Mirror` — `rename`, `sync_reverse`, `consider_new_file`, `make_variant`, `validate_variant`, `emit_agent_new`, `free_project_name` |
| `mirror/registry.rs` | **85** | `kind_for` (TR-7.3), `has_image`; `impl Mirror` — `base_path`, `pending_path`, `tmp_root`, `tmp_path`, `image_map_path`, `prune_empty_dirs` |

Удалённых/временных файлов не осталось: `crates/hds-agent/src/mirror.rs`
исчез (`git mv`), `PLACEHOLDER` нет, BOM в новых файлах нет.


### 2.2 Как переносилось

Файл резался **по именам элементов и методов**, а не диапазонами строк:
в исходнике один `impl<'a> Mirror<'a>` с 26 методами, и соседние методы в нём
принадлежат разным темам (`rename` стоит между `plan_anon_rel` и
`remove_missing`, `base_path`/`pending_path`/`tmp_*` — в хвосте `impl`).
Скрипт (по рецепту HANDOFF §5) разобрал файл на элементы верхнего уровня и на
методы внутри `impl`, разложил их по карте «имя → файл» и собрал в каждом файле
свой `impl<'a> Mirror<'a> { … }` (несколько inherent-impl одного типа в разных
модулях — законно, как в шагах 11–12).

Распределение методов: `mod` 6 + `forward` 7 + `reverse` 7 + `registry` 6 = **26**,
ни один не потерян и не продублирован (`Mirror`-методы встречаются ровно по разу).

Валидация переноса:

* **покрытие** — каждая непустая строка исходника, кроме шапки `use`, попала в
  элемент; вывод скрипта — `GAPS: 0` (`use`-шапка и обёртки `impl`/`}` после
  разрезания генерируются заново);
* **сверка «мешков»** — посимвольное сравнение исходника (без шапки `//!`,
  `use`, `mod`, обёрток `impl`/`}`) и суммы четырёх новых файлов: уменьшений нет
  ни по одному символу;
* **построчная сверка** — из исходника «не нашлось» ровно **6** строк, и все 6 —
  это сигнатуры, получившие префикс видимости (`fn sync_forward(` →
  `pub(super) fn sync_forward(` и т.п.); больше отличий нет.

Видимость (единственные правки видимости, все — расширение для соседних модулей):

| Что | Было | Стало | Зачем |
|---|---|---|---|
| `Mirror::sync_forward`, `Mirror::sync_reverse` | приватные | `pub(super)` | их зовёт `sync_once_cancellable` в `mod.rs` |
| `Mirror::rename` | приватный | `pub(super)` | зовёт `sync_forward` (прямой путь, переименование оригинала) |
| `Mirror::tmp_path`, `Mirror::prune_empty_dirs` | приватные | `pub(super)` | `tmp_path` — `emit_agent_new`; `prune_empty_dirs` — `mark_status`/`remove_missing`/`rename` |
| `has_image` | приватная | `pub(super)` | зовёт `sync_forward` |
| `kind_for`, `walk_files`, `wait_stable_at`, `ScannedFile`, `Stable` | `pub` | `pub` + реэкспорт из `mod.rs` | публичный API `hds_agent::mirror::…` не изменился |

Trait-impl (`Drop`, `Display`, `Error`, `From`) не тронуты — квалификаторы
видимости в них не добавлялись (грабля шага 11, E0449).

### 2.3 Публичный API — без изменений

`mod.rs` реэкспортирует всё, что было `pub`:

```rust
pub use forward::{wait_stable_at, walk_files, ScannedFile, Stable};
pub use registry::kind_for;
```

| Потребитель | Что использует | Проверка |
|---|---|---|
| `hds-cli` (`cmd/agent_sync.rs`, `cmd/agent_result.rs`) | `mirror::{LazyAnonymizer, LazyExtractor, Mirror, SyncReport}` | `cargo check --workspace` |
| `hds-agent::results` (`mod`, `backup`, `decide`) | `mirror::{copy_file, kind_for, rel_to_path, sha256_file, split_name, split_path, walk_files, ScannedFile, Mirror, MirrorError}` | `cargo test -p hds-agent --lib` (186) |
| `hds-agent::{labels, validator, factory}` | `mirror::{Anonymizer, TextExtractor, Mirror, MirrorError, rel_to_path}` | там же |

---

## 3. Что сохранено дословно (контракт)

* **Публичный API** `hds_agent::mirror::…` — те же имена и пути (реэкспорт);
* **тексты ошибок** `MirrorError` (`обход …`, `анонимизация: …`, `извлечение
  текста: …`, `…: <io>`) и тексты `SyncReport::problems` — не менялись, их печатают
  `hds agent sync` и журнал `sync.log`;
* **порядок операций прохода**: первый цикл (статусы/`unsupported`/`too_big`/
  `wait_stable`/хеши) → кандидаты на переименование → публикация → удаление
  исчезнувших → обратный путь; отмена (AG6-02) по-прежнему проверяется только
  между файлами, текущий файл дорабатывается целиком;
* **решения по статусам**: `is_forward_managed`, `has_image`, `MissingAction`
  (`deleted`/`orphan`/`kept`), конфликт TR-7.6 (образ агента не перезаписывается),
  `agent_changed`, `orphan` при исчезнувшем образе — та же логика и тот же порядок
  ветвей;
* **форматы**: имена образов (`fit_component`, `unique_name`, ` (2)`, ` (3)`,
  суффикс `.md` у текстового образа), ` (агент)`/` (агент N)` при выпуске в
  проект, маркер `<!-- hds-agent/<P>/<id> -->`, `.hds-agent\{base,pending,tmp}`,
  `<rel>.images.json`;
* **тесты** (1225 строк) — перенесены без изменения логики; добавлены только
  импорты, которые раньше приходили из общего файла:
  `use std::time::{Duration, SystemTime};` и
  `use crate::registry_db::{Kind, Status};` под `#[cfg(test)]`.

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-agent mirror`** (критерий) | `TEST_EXIT=0`: **33 passed**, 0 failed (перепроверено после `cargo fmt`) |
| — базовая линия **до** правок | 33 passed, 0 failed (тот же набор) |
| `cargo test -p hds-agent --lib` | `LIB_EXIT=0`: **186 passed**, 0 failed |
| `cargo check -p hds-agent --all-targets` | 0 ошибок, 0 предупреждений |
| `cargo check --workspace` | `WS_EXIT=0` |
| `cargo clippy -p hds-agent --all-targets` | `CLIP_EXIT=0`, замечаний нет |
| `cargo fmt --check -p hds-agent` | `FMT_EXIT=0` (после `cargo fmt -p hds-agent`; `--check` до форматирования показывал diff **только** в новых `mirror/*.rs`) |

Живые прогоны с воркерами (Python/Node) не выполнялись сверх обычного:
шаг — механический перенос, поведение покрыто тестами `mirror`/`results`,
которые работают на поддельных воркерах (`FakeAnon`, `FakeExtractor`).

---

## 5. Состояние git (после шага 13)

```
RM crates/hds-agent/src/mirror.rs -> crates/hds-agent/src/mirror/mod.rs   (1951)
?? crates/hds-agent/src/mirror/forward.rs                                  (621)
?? crates/hds-agent/src/mirror/registry.rs                                 (85)
?? crates/hds-agent/src/mirror/reverse.rs                                  (459)
?? ARCHITECTURE_REFACTOR_STEPS_13.md                                       (этот отчёт)
```

Остальное рабочее дерево — из шагов 1–12 (`results/`, `config/`, `diag/`,
`host/`, `hds-app`, `hds-ui`-маршруты и т.д.). Ничего не закоммичено;
боевые `PLAN_*.md`, `RELEASE_NOTES_*`, `*_HANDOFF*.md` не тронуты.

---

## 6. Отличия от ориентира HANDOFF §7 (осознанные)

1. **`consider_new_file`/`make_variant`/`validate_variant`/`emit_agent_new`** —
   в HANDOFF §7 они перечислены в `forward.rs`, но по §3 плана `forward` — это
   «папка проекта → workspace», а все четыре работают с образом в workspace и
   пишут в папку проекта. Поэтому они в `reverse.rs`; `forward.rs` содержит
   ровно прямой путь.
2. **`move_file`** — перенесён в `reverse.rs` (единственный вызов —
   `emit_agent_new`), а не оставлен в общих утилитах.
3. **`base_path`/`pending_path`/`tmp_*`/`image_map_path`/`prune_empty_dirs`** —
   в `registry.rs` (адаптер реестра), а не в `reverse.rs`: ими пользуются оба
   направления, а «где лежит запись реестра на диске» — ответственность
   `registry`.
4. **Тесты** — остались в `mod.rs` (решение владельца шага), см. §1.

---

## 7. Замечания на будущее (шаги 14–15)

1. **Проверка полноты «по символам» дешевле, чем по диапазонам.** После
   `cargo fmt` построчная сверка даёт ложные «пропажи» (перенос строк), а
   посимвольная (с вычетом шапки `use`/`//!`/обёрток `impl`) — нет; затем
   построчная сверка показывает уже только настоящие правки. Скрипты —
   `%TEMP%\charcheck.ps1`, `%TEMP%\linecheck.ps1` (по образцу шагов 10–12).
2. **`impl<'a> Mirror<'a>` пришлось резать по методам** (шаг 12, п.1): в одном
   блоке соседствуют методы прямого и обратного пути, поэтому «диапазон → файл»
   дал бы файл с чужими обязанностями.
3. **Доккомментарии методов попадают в `IMPL GAP` скрипта**, потому что
   внешний цикл видит `///` раньше, чем `fn`; это не потеря — метод забирает
   свой докблок при обходе назад. Проверять по отчёту `METHODS`, а не по `GAP`.
4. **Тесты соседних модулей завязаны на `mirror::tests`** (`results`, `labels`,
   `validator`): при следующем разрезании такую зависимость ломать нельзя —
   иначе придётся править четыре файла тестов.
5. **`hds-llama::config` (шаг 14)** — в плане назван `ChatConfig`, которого в
   коде нет (см. HANDOFF §7): решение о границе `chat.rs` принимать до правок,
   публичный API `hds_llama::config::*` и парсинг `config.example.yaml` — контракт.

---

## 8. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 14 | `hds-llama::config` (1827 LOC) → `config/{mod,chat,roles,gpu,whisper}.rs` | `cargo test -p hds-llama config` |
| 15 | sidecar pooling в `hds-app` (`sidecar_pool.rs`, правка `context.rs`) | `cargo test -p hds-app` |

| тесты `results`/`labels`/`validator` | `mirror::tests::{fast, FakeAnon, FakeExtractor, Stand, tmpdir}` | там же |
