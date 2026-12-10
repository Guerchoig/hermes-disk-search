# ARCHITECTURE_REFACTOR_PLAN_V2 — Проход G2: пакет гигиены (B-13, B-14, B-16, B-17)

> Дополнение к [`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md): закрываются
> четыре открытых пункта P3 — **B-13**, **B-14**, **B-16**, **B-17**. **B-15** в этот проход не входит:
> его текст требует разрешения владельца на правку замороженных документов (§8, вопрос 1).
> База: **`HEAD 66f0bde8`** (`880f5af8` — только handoff-документ; код и `.ps1` не менялись).
> Ветка `agent-privacy-zone`. Проход V2 (фазы A–G) закрыт и принят — см.
> [`docs/HANDOFF_NEXT_PASS.md`](docs/HANDOFF_NEXT_PASS.md) §1 и
> [`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md) §9.1.
>
> Все факты ниже **проверены на этой машине** на `880f5af8`: `git grep` по каталогам (не по `'*.rs'` —
> см. §11.1 п. 5 файла фазы G), `git ls-files` + гистограмма расширений, фактический прогон
> `tools/gen_project_map.ps1` в `%TEMP%`, `python tools/docs/check_readme.py`. Номера строк — на
> `66f0bde8`; функцию искать по имени.
>
> **Процесс** (как в фазах A–G): один пункт бэклога = один шаг = один коммит; после каждого шага
> `fmt`/`clippy`/`check`/`test` + оба профиля `hds-cli` + `server_routes` + `check_readme.py`;
> результаты — в §9; остановка с отчётом перед следующим шагом.

---

## 0. Что принято из прохода V2 и что из этого следует

| Итог V2 | Что значит для G2 |
|---|---|
| Фазы A–G закрыты, `HEAD 66f0bde8`, приёмка — 1076 passed / 0 failed / 14 ignored | G2 — гигиенический пакет **после** прохода: ни одной новой абстракции, только пути, комментарии и инструмент |
| V2-12: `hds_core::embed` — единственная реализация клиента эмбеддингов | B-13 дочищает последний след: реэкспорт в `hds-index` живёт ради тестов |
| V2-13: `hds-search` не зависит от `hds-index` (`[dev-dependencies]` только) | поэтому тесты `hds-search` тоже держат `hds_index::{Embedder,…}` — в бэклоге этот потребитель не назван (§2 п. 1) |
| V2-14: `hds-diag` — отдельный крейт, `hds-llama` в его зависимостях нет | B-14 убирает единственный комментарий, из-за которого крейт числили зависимым |
| V2-37: 91 служебный документ в `docs/archive/` | B-16 дописывает `docs/archive/` в 18 комментариев кода; B-15 (замороженные документы) — отдельным разрешением |
| V2-38: `PROJECT_MAP.md` перегенерирован, `gen_project_map.ps1` правился (шапка) | B-17 — следующая правка инструмента: счётчики и правило `^docs/archive/` |
| `desktop = ["desktop","anonymize"]`, server — `--no-default-features --features server,anonymize` | G2 **не меняет** ни состав `Cargo.toml`, ни фичи, ни поставку |

**Файл этот — рабочий** (как `docs/HANDOFF_NEXT_PASS.md`): после закрытия прохода его место —
`docs/archive/`.

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| **B-13** (`hds-index`: убрать реэкспорт `hds_core::embed`) | **выполнимо; объём шире текста бэклога** | `crates/hds-index/src/embed.rs` — 5 строк (одна `pub use hds_core::embed::*;`), `lib.rs:17` (`pub mod embed;`) и `lib.rs:36` (`pub use embed::{vector_blob, Embedder};`). Потребителей **тринадцать**, а не пять (§2 п. 1): 5 тестов `hds-index`, 2 теста `hds-search`, 3 места прод-кода (`hds-app`, `hds-cli` ×2) и 3 внутренних `crate::embed::` (`pipeline.rs:28`, `transcribe.rs:34`, `watch.rs:32`) + doc-строка `transcribe.rs:11`. `hds-core` — обычная зависимость `hds-index`, `hds-app`, `hds-cli`, `hds-search`, поэтому новые импорты компилируются без правок `Cargo.toml` |
| **B-14** (две устаревшие doc-ссылки) | **выполнимо, ровно 2 строки** | `crates/hds-core/src/config/schema.rs:172` — единственное вхождение `hds_index` во всём `crates/hds-core` (`git grep` → 1 строка); `hds_core::embed::DEFAULT_BATCH` существует (`crates/hds-core/src/embed.rs:23`). `crates/hds-diag/src/transcribe.rs:210` — единственное вхождение `hds_llama` в `hds-diag` (`git grep` → 1 строка) |
| **B-15** (пути в замороженных документах) | **выполнимо; объём больше оценки «≈34 строки»** | Разрешено владельцем 08.12.2026. Файлы: `STATUS.md` + `RELEASE_NOTES_0.25/0.26/0.27` + `PLAN_M1…M9` + `PLAN_SERVER_MULTIUSER` + `PLAN_DIARIZATION_NEMOTRON{,_FIXES}` + `PLAN_TRANSCRIBE_SERVICE` — **17 файлов, 80 строк** (dry-run; часть имён повторяется, часть в таблицах). Правило: замена имён из `docs/archive/` с границами слова, существующие пути не трогать; после правки 0 «голых» имён и 0 несуществующих `docs/archive/…` |
| **B-16** (имена архивных документов в комментариях) | **выполнимо; в бэклоге счёт неточен** | 18 упоминаний: **14** `*.rs` + 3 `Cargo.toml` + 1 `.ps1` (бэклог говорит «12 `*.rs`», §2 п. 5). Все имена существуют в `docs/archive/` (сверено программно по списку `Get-ChildItem docs\archive`), все — комментарии, функциональных ссылок нет (`include_str!`/`env!` на `*.md` — 0) |
| **B-17** (счётчики и группировка архива) | **выполнимо; причина обеих цифр установлена** | Генератор прогнан фактически на `880f5af8`: `files found: 951`, `rust=335 py=135 scripts=55 docs=207`; хвост `tree.md` — `.py: 135, scripts: 55`; строки `^docs/archive/` в таблице нет. `git ls-files` + `GetExtension`: `.py` **127**, `.ts` 8, `.ps1` 50, `.cmd` 5, `.sh` 7, `.command` 6, `.md` 207 (§2 п. 8–9) |

**Блокирующих препятствий нет.** Каждый шаг проверяется одной командой (`git grep`/`git ls-files`/
прогон генератора) сверх общего блока приёмки §5.

---


## 2. Расхождения плана с кодом и принятые решения

1. **B-13: потребителей реэкспорта тринадцать, а не пять.** Бэклог называет 5 интеграционных тестов
   `hds-index`. Полный список (`§10.1`):

   | Место | Что | Почему в шаге |
   |---|---|---|
   | `crates/hds-index/src/pipeline.rs:28` | `use crate::embed::{vector_blob, Embedder};` | внутренний путь, исчезает вместе с файлом |
   | `crates/hds-index/src/transcribe.rs:34` (+ doc `:11`) | `use crate::embed::split_base;` | то же |
   | `crates/hds-index/src/watch.rs:32` | `use crate::embed::Embedder;` | то же |
   | `crates/hds-index/tests/pipeline_core.rs:14`, `pipeline_incremental.rs:16`, `pipeline_parity.rs:21`, `watch_core.rs:10`, `watch_live.rs:19` | `use hds_index::embed::Embedder;` | названы в бэклоге |
   | `crates/hds-search/tests/real_db_parity.rs:10`, `search_parity.rs:13` | `use hds_index::{Embedder, Lemmatizer, Sidecar};` | **не названы**: `hds-index` у `hds-search` — dev-зависимость (V2-13) |
   | `crates/hds-app/src/context.rs:30` | `use hds_index::Embedder;` | прод-код |
   | `crates/hds-cli/src/support.rs:15` | `use hds_index::{Embedder, Sidecar};` | прод-код |
   | `crates/hds-cli/src/cmd/clip_index.rs:12` | `use hds_index::vector_blob;` | прод-код |

   **Решение.** Меняем все тринадцать на путь `hds_core::embed::…` (`Embedder`, `vector_blob`,
   `split_base` живут в этом модуле; `hds_core` реэкспортирует их и в корне, но путь модуля
   однозначен и предсказуемо сортируется rustfmt). Поведение не меняется: те же типы, тот же код.

2. **`Sidecar`/`Lemmatizer`/`Extractor` остаются** — это реализации, а не порты (`hds-index::sidecar`).
   Поэтому в `support.rs` и тестах `hds-search` строка импорта **разбивается на две**, а не удаляется.

3. **После B-13 устаревает `PROJECT_MAP.md`**: строка 499 (`crates\hds-index\src\embed.rs`, 6 LOC),
   счётчик реэкспортов (`uses.md` 165 → 164). Карта генерируется — руками не правим, вопрос в §8 (п. 2).

4. **B-14 — обе ссылки единственные.** `git grep -n 'hds_index' -- crates/hds-core` → только
   `schema.rs:172`; `git grep -n 'hds_llama' -- crates/hds-diag` → только `transcribe.rs:210`.
   Правка: в `schema.rs` — путь на `hds_core::embed::DEFAULT_BATCH` (константа живёт там с V2-12);
   в `transcribe.rs` — убрать путь крейта, оставив смысл («разбор backend-строки в `llama`-слое»).

5. **B-16: в бэклоге «12 `*.rs`», фактически 14.** 18 упоминаний = 14 `*.rs` + 3 `Cargo.toml` +
   1 `.ps1`; список файлов и строк — §10.2. Оговорка: имя `REPORT.md` в
   `crates/hds-llama/src/whisper.rs:19` относится к спайку `tools/parity/`, а не к архиву — префикс
   получает только `DIARIZATION_NEMOTRON_HANDOFF.md`.

6. **B-16: одна ссылка в rustdoc-скобках** — `crates/hds-app/src/domain.rs:15`
   (`[`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`]`). Форму `[...]` сохраняем, добавляем префикс
   пути: внутридок-ссылка не резолвилась и раньше (это имя файла, а не элемент), `cargo doc` нет ни
   в приёмке, ни в CI (`.github/workflows/*.yml` — `cargo doc` не найден). Компиляция не зависит.

7. **B-16: 4 упоминания архивных имён в `tools/parity/AGENT_RAG_K1.md`** — это документ стенда, а не
   код. Вне предмета пункта; не правим, отмечаем в §9.

8. **B-17: причина `.py: 135` при 127 фактических.** В генераторе `$pys` собирает **и `.py`, и `.ts`**
   (стр. 157–158), таблица `tree.md` называется «sidecar (Python / TypeScript)» — смешение осознанное,
   а **счётчик** врёт: 127 + 8 = 135.

9. **B-17: причина `scripts: 55` при 68.** `$textExt` (стр. 23) содержит `.rs`, `.py`, `.ts`, `.ps1`,
   `.cmd`, `.md` — `.sh`/`.command` (7 + 6 = 13 файлов) вообще не попадают в раскладку; 50 + 5 = 55,
   по `git ls-files` — 68.

10. **B-17: правила `^docs/archive/` в генераторе нет** — строка в `PROJECT_MAP.md` (§2, 92 файла)
    добавлена вручную шагом V2-38, при регенерации она бы исчезла. Решение: правило в `$groups`
    (шаблон `^docs[\\/]archive[\\/]`, как у соседних правил — `Rel` на Windows с `\`), текст
    описания **на английском**: скрипт обязан остаться ASCII-only (PowerShell 5.1 + BOM-less `.ps1`).

11. **B-17: 951 файл и 207 `*.md`** (в handoff — 950/206): разница — `docs/HANDOFF_NEXT_PASS.md`,
    добавленный коммитом `880f5af8`. Ручной §0 карты («950 файлов, `.md` 206») в этом проходе
    **не переписываем** — он не часть генератора (§8, п. 2).

12. **B-17: счётчики — из полной гистограммы `git ls-files`, таблицы раскладки не расширяем.**
    Добавление `.sh`/`.command` в `$textExt` дало бы +13 строк в таблице `tree.md` — это уже не
    «счётчики», а изменение содержания карты; вынесено в вопрос §8 (п. 3).

---

## 3. Порядок и коммиты

```text
refactor(hds-index):     B-13 — Embedder/vector_blob из hds_core, embed.rs удалён
docs(hds-core,hds-diag): B-14 — устаревшие doc-ссылки после V2-12/V2-14
docs(repo):              B-15 — пути docs/archive/ в замороженных документах (80 строк)
docs(repo):              B-16 — пути docs/archive/ в комментариях кода (18)
chore(tools):            B-17 — генератор карты: счётчики по расширениям и группировка docs/archive
```

**Порядок жёсткий по одной причине:** `schema.rs:172` (B-14) ссылается на `hds_index::embed`,
который удаляет B-13; обратный порядок оставил бы между коммитами заведомо ложный критерий
`git grep 'hds_index::embed'` → пусто. Остальные шаги независимы (B-16 — `crates/` + `installers/`,
B-17 — `tools/`), но выполняются последовательно одним исполнителем.

`ARCHITECTURE_REFACTOR_BACKLOG.md` правится в **каждом** шаге (блок `> **Статус: сделано.**` над
соответствующим пунктом — как у B-1…B-5): иначе следующий проход снова возьмёт закрытый пункт.

**Приёмка после каждого шага** (§5.1) + критерий шага (§4). Отчёт — в §9 сразу после прогона.

---

## 4. Шаги

### B-13. `hds-index`: убрать реэкспорт `hds_core::embed`

**Файлы (13 правок + 1 удаление + `BACKLOG.md`):** `crates/hds-index/src/{lib.rs, pipeline.rs,
transcribe.rs, watch.rs}`, `crates/hds-index/tests/*.rs` (5), `crates/hds-search/tests/*.rs` (2),
`crates/hds-app/src/context.rs`, `crates/hds-cli/src/support.rs`,
`crates/hds-cli/src/cmd/clip_index.rs`; `git rm crates/hds-index/src/embed.rs`.

**1. Удалить реэкспорт и сам файл.**

```powershell
git rm crates/hds-index/src/embed.rs
```

В `crates/hds-index/src/lib.rs` убрать **две** строки: `pub mod embed;` (стр. 17) и
`pub use embed::{vector_blob, Embedder};` (стр. 36). Остальные реэкспорты блока (`chunker`, `hash`,
`heartbeat`, …) не трогать.

**2. Внутренние пути `hds-index` (3 файла + doc-строка).**

| Файл | Было | Стало |
|---|---|---|
| `src/pipeline.rs:28` | `use crate::embed::{vector_blob, Embedder};` | `use hds_core::embed::{vector_blob, Embedder};` |
| `src/transcribe.rs:34` | `use crate::embed::split_base;` | `use hds_core::embed::split_base;` |
| `src/transcribe.rs:11` (doc) | «как с эмбеддингами (`crate::embed`)» | «как с эмбеддингами (`hds_core::embed`)» |
| `src/watch.rs:32` | `use crate::embed::Embedder;` | `use hds_core::embed::Embedder;` |

Новые `use` встают в уже существующую группу `hds_core::…` в алфавитном порядке
(`config` < `db` < `embed` < `error`/`http`). Порядок проверяет `cargo fmt --check`; если rustfmt
переставит строку — это ожидаемо и принимается (см. п. 4).

**3. Внешние потребители (5 файлов).**

| Файл | Было | Стало |
|---|---|---|
| `crates/hds-index/tests/pipeline_core.rs:14`, `pipeline_incremental.rs:16`, `pipeline_parity.rs:21`, `watch_core.rs:10`, `watch_live.rs:19` | `use hds_index::embed::Embedder;` | `use hds_core::embed::Embedder;` |
| `crates/hds-search/tests/real_db_parity.rs:10`, `search_parity.rs:13` | `use hds_index::{Embedder, Lemmatizer, Sidecar};` | две строки: `use hds_core::embed::Embedder;` + `use hds_index::{Lemmatizer, Sidecar};` |
| `crates/hds-app/src/context.rs:30` | `use hds_index::Embedder;` | `use hds_core::embed::Embedder;` |
| `crates/hds-cli/src/support.rs:15` | `use hds_index::{Embedder, Sidecar};` | две строки: `use hds_core::embed::Embedder;` + `use hds_index::Sidecar;` |
| `crates/hds-cli/src/cmd/clip_index.rs:12` | `use hds_index::vector_blob;` | `use hds_core::embed::vector_blob;` |

**`Cargo.toml` не меняются:** `hds-core` — обычная зависимость всех четырёх крейтов; `hds-search`
видит `hds_core` и в интеграционных тестах. Новых внешних зависимостей нет.

**4. Форматирование.** После правок — `cargo fmt --all` (только перестановка `use`), затем
`cargo fmt --all -- --check` обязан быть пустым. Других файлов rustfmt не касается (дерево
отформатировано на базе).

**5. `ARCHITECTURE_REFACTOR_BACKLOG.md`:** над `## B-13 — …` — блок `> **Статус: сделано.**` с итогом
(что удалено, сколько импортов переведено, что осталось: `Sidecar`/`Lemmatizer`/`Extractor`).

**Приёмка шага.**

```powershell
git grep -n 'hds_index::embed' -- crates                    # пусто
git grep -n 'pub use embed' -- crates/hds-index             # пусто
git grep -n 'crate::embed' -- crates/hds-index              # пусто
Test-Path crates/hds-index/src/embed.rs                     # False
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-index -p hds-search -p hds-app -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo check -p hds-cli
cargo test -p hds-ui --no-default-features --features server --test server_routes
python tools/docs/check_readme.py
```

Ожидание: тесты `hds-index`/`hds-search` не меняют числа (правка — только пути импортов);
`server_routes` — 0 failed.

---

### B-14. Устаревшие doc-ссылки после V2-12/V2-14

**Файлы:** `crates/hds-core/src/config/schema.rs` (1 строка), `crates/hds-diag/src/transcribe.rs`
(1 строка), `ARCHITECTURE_REFACTOR_BACKLOG.md`.

**1. `crates/hds-core/src/config/schema.rs:172`** — докум-комментарий поля `batch_size`:

```text
/// `embedding.batch_size` (дефолт 64 — `hds_index::embed::DEFAULT_BATCH`).
                                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
                                        hds_core::embed::DEFAULT_BATCH
```

**2. `crates/hds-diag/src/transcribe.rs:210`** — комментарий в `diarization_summary`:

```text
// Список строгий, как `hds_llama::diar::Backend::parse`: неизвестное значение
// не роняет хост — backend выбирается автоматически (предупреждение ниже).
```

→ убрать путь крейта, смысл сохранить:

```text
// Список строгий, как разбор backend-строки в `llama`-слое: неизвестное значение
// не роняет хост — backend выбирается автоматически (предупреждение ниже).
```

**3. `BACKLOG.md`:** блок `> **Статус: сделано.**` над `## B-14 — …`.

**Приёмка шага.**

```powershell
git grep -n 'hds_index' -- crates/hds-core        # пусто
git grep -n 'hds_llama' -- crates/hds-diag        # пусто
git diff --stat                                   # только schema.rs, transcribe.rs, BACKLOG.md
cargo check -p hds-core -p hds-diag
python tools/docs/check_readme.py
```

плюс общий блок §5.1.

---


### B-15. Пути `docs/archive/` в замороженных документах (одобрено владельцем 08.12.2026)

**Файлы (17):** `STATUS.md`, `RELEASE_NOTES_0.25.0.md`, `RELEASE_NOTES_0.26.0.md`,
`RELEASE_NOTES_0.27.0.md`, `PLAN_M1_ACCESS_PROJECTS.md`, `PLAN_M2_SERVER_PROFILE.md`,
`PLAN_M3_NETWORK_PERIMETER.md`, `PLAN_M4_CONCURRENCY_SLA.md`, `PLAN_M5_EXTERNAL_CHAT.md`,
`PLAN_M6_GPU_MULTIVENDOR.md`, `PLAN_M7_UI_CONTROL.md`, `PLAN_M8_INSTALL_PACKAGES.md`,
`PLAN_M9_CLIENT_PACKAGE.md`, `PLAN_SERVER_MULTIUSER.md`, `PLAN_DIARIZATION_NEMOTRON.md`,
`PLAN_DIARIZATION_NEMOTRON_FIXES.md`, `PLAN_TRANSCRIBE_SERVICE.md`; плюс `BACKLOG.md`.

**Правило (только пути, содержание не менять).** Для каждой строки каждого файла — имена из
`docs/archive/` (исключая `README.md` — индекс архива) заменяются на `docs/archive/<имя>` при
условиях:
- перед именем **нет** `/`, `\`, `.`, букв/цифр/`_` (не часть более длинного имени или пути);
- после имени **нет** `_`, букв/цифр, `-` (не `…_2.md`-вариант при более коротком совпадении;
  обработка — от длинных имён к коротким).

Живые пути (`README.md`, `README_SERVER_MULTIUSER.md`, `STATUS.md`, `PLAN_*.md`, `RELEASING.md`,
`NOTICE.md`, `tools/parity/…`, `engine-patch/…`, `sidecar\…`) **не трогать** — их имён нет в архиве
или они уже префиксованы. BOM и переводы строк файлов сохранять; blob остаётся LF (как в истории).

**Исполнение** — скрипт `%TEMP%\b15_fix.py` (dry-run → ревью diff → `--apply`); тексты правок
сверяются в `git diff` перед коммитом.

**Приёмка шага.**

```powershell
python %TEMP%\b15_fix.py                      # повторный dry-run: total candidates: 0
git diff --stat                               # ровно 17 файлов, только +docs/archive/ префиксы
# все docs/archive/... в этих файлах существуют (скрипт-проверка) -> missing=0
python tools/docs/check_readme.py             # [ok] (замороженные файлы вне TARGET_GLOBS)
git --no-pager diff -U0 -- STATUS.md          # визуально: только пути, содержание без изменений
```

плюс общий блок §5.1 (для `.md`-шага достаточно `check_readme` + пустого диффа кода; `cargo` —
кэш).

---

### B-16. Пути `docs/archive/` в комментариях кода (18 упоминаний)

**Файлы (18 правок):** 14 `*.rs`, 3 `Cargo.toml`, 1 `.ps1` — точный список в §10.2, плюс `BACKLOG.md`.

**Правило правки.** Дописать префикс `docs/archive/` к имени документа **внутри обратных кавычек**
(как оформлено сейчас); сам комментарий, номер раздела, формулировку и переносы строк не менять.
Кириллица в комментариях остаётся; `.ps1` — только ASCII (файл `installers/install_agent_sync_task.ps1`,
строка на английском).

**Точные замены.**

| № | Файл:строка | Было (имя) | Стало |
|---|---|---|---|
| 1 | `crates/hds-agent/src/settings.rs:136` | `AGENT_A4_STAGES.md` | `docs/archive/AGENT_A4_STAGES.md` |
| 2 | `crates/hds-app/src/agent_session/mod.rs:4` | `AGENT_A5_2_HANDOFF_PROMPT.md` | `docs/archive/AGENT_A5_2_HANDOFF_PROMPT.md` |
| 3 | `crates/hds-app/Cargo.toml:22` | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` | + `docs/archive/` |
| 4 | `crates/hds-app/src/domain.rs:15` | `[`ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`]` | `[`docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`]` |
| 5 | `crates/hds-app/src/index_service.rs:2` | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` | + `docs/archive/` |
| 6 | `crates/hds-app/src/transcribe_service.rs:6` | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` | + `docs/archive/` |
| 7 | `crates/hds-mcp/Cargo.toml:13` | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` | + `docs/archive/` |
| 8 | `crates/hds-ui/Cargo.toml:14` | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` | + `docs/archive/` |
| 9 | `crates/hds-diarize/src/merge.rs:417` | `DIARIZATION_NEMOTRON_CODE_REVIEW.md` | + `docs/archive/` |
| 10 | `crates/hds-index/src/transcribe.rs:55` | `DIARIZATION_NEMOTRON_CODE_REVIEW.md` | + `docs/archive/` |
| 11 | `crates/hds-diarize/src/decode.rs:2` | `DIARIZATION_NEMOTRON_HANDOFF.md` | + `docs/archive/` |
| 12 | `crates/hds-diarize/src/sortformer.rs:31` | `DIARIZATION_NEMOTRON_HANDOFF.md` | + `docs/archive/` |
| 13 | `crates/hds-diarize/src/wav.rs:9` | `DIARIZATION_NEMOTRON_HANDOFF.md` | + `docs/archive/` |
| 14 | `crates/hds-llama/src/host/facade.rs:428` | `DIARIZATION_NEMOTRON_HANDOFF.md` | + `docs/archive/` |
| 15 | `crates/hds-llama/src/whisper.rs:19` | `DIARIZATION_NEMOTRON_HANDOFF.md` (спайк `REPORT.md` — **не** архив) | + `docs/archive/` только к `DIARIZATION_…` |
| 16 | `crates/hds-diag/src/transcribe.rs:315` | `DIARIZATION_NEMOTRON_W4_HANDOFF.md` | + `docs/archive/` |
| 17 | `crates/hds-mcp/tests/queue_socket.rs:363` | `M4_CODE_REVIEW.md` | + `docs/archive/` |
| 18 | `installers/install_agent_sync_task.ps1:5` | `AGENT_A6_STAGES.md` | `docs/archive/AGENT_A6_STAGES.md` (ASCII) |

**Проверка полноты (программная, до и после):**

```powershell
# все имена из архива, встречающиеся в коде, без префикса docs/archive/
$names = Get-ChildItem docs\archive -Filter *.md -File | ? { $_.Name -ne 'README.md' } | % Name
foreach ($n in $names) { git --no-pager grep -n -F $n -- crates installers tools }
# ожидание ПОСЛЕ шага: остались только 4 строки в tools/parity/AGENT_RAG_K1.md (§2 п. 7)
```

**`BACKLOG.md`:** блок `> **Статус: сделано.**` над `## B-16 — …` (в нём же — уточнение «14 `*.rs`»).

**Приёмка шага:** общий блок §5.1 + `python tools/docs/check_readme.py` (`.rs`-файлы входят в
`TARGET_GLOBS`; имена вида `AGENT_*`/`M4_*` под `DOC_FILE`-регекс не попадают — новых замечаний быть
не должно).

---


### B-17. Генератор карты: счётчики по расширениям и группировка `docs/archive`

**Файлы:** `tools/gen_project_map.ps1`, `ARCHITECTURE_REFACTOR_BACKLOG.md`.

**1. Гистограмма расширений (после строки 133 `$files = @(Get-TrackedFiles $root)`, до блочной
раскладки).** Считать по **полному** списку `git ls-files`, а не по отфильтрованным массивам:

```powershell
# Extension buckets come from the whole tracked list: `.ts` is rendered in the
# sidecar table and `.sh`/`.command` are outside $textExt, so per-table counts drift.
$extCount = @{}
foreach ($f in $files) {
    $e = [System.IO.Path]::GetExtension($f).ToLowerInvariant()
    if (-not $e) { $e = "(none)" }
    if ($extCount.ContainsKey($e)) { $extCount[$e]++ } else { $extCount[$e] = 1 }
}
```

**2. Подпись прогресса (стр. 164)** — `py=` переименовать в `py+ts=` (в `$pys` лежат оба, §2 п. 8):

```powershell
Write-Host "[..] rust=$($rust.Count) py+ts=$($pys.Count) scripts=$($scripts.Count) docs=$($docs.Count)"
```

**3. Хвостовая строка `tree.md` (стр. 240)** — бакеты по расширениям и остаток:

```powershell
$bucketOrder = @(".rs", ".py", ".ts", ".ps1", ".cmd", ".sh", ".command", ".md")
$bucketParts = @()
$bucketSum = 0
foreach ($e in $bucketOrder) {
    $n = 0
    if ($extCount.ContainsKey($e)) { $n = $extCount[$e] }
    $bucketSum += $n
    $bucketParts += ("{0}: {1}" -f $e, $n)
}
$otherCount = $files.Count - $bucketSum
[void]$tree.Add("Files scanned: $($files.Count); " + ($bucketParts -join ", ") + ", other: $otherCount.")
```

Ожидаемая строка на `880f5af8`: `Files scanned: 951; .rs: 335, .py: 127, .ts: 8, .ps1: 50, .cmd: 5,
.sh: 7, .command: 6, .md: 207, other: 206.`

**4. Правило группировки документации** — в `$groups` (стр. 224–234) добавить строку **перед**
`^(installers|sidecar|engine-patch|tools)`:

```powershell
    "^docs[\\/]archive[\\/]" = "Archived service documents of past passes (index: docs/archive/README.md)"
```

Порядок важен только для читаемости: `archive`-правило и правило `tools[\\/]` не пересекаются.

**5. ASCII и кодировка.** Правки — только ASCII (Windows PowerShell 5.1 читает BOM-less `.ps1` как
ANSI); файл сохранять **без BOM**. Проверка:

```powershell
$b = [System.IO.File]::ReadAllBytes("tools\gen_project_map.ps1")
"bom=$($b[0] -eq 0xEF -and $b[1] -eq 0xBB -and $b[2] -eq 0xBF) nonascii=$(@($b | ? { $_ -gt 127 }).Count)"
# ожидание: bom=False nonascii=0
```

**`BACKLOG.md`:** блок `> **Статус: сделано.**` над `## B-17 — …`.

**Приёмка шага.**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\gen_project_map.ps1 -OutDir $env:TEMP\hds-map-after
Get-Content $env:TEMP\hds-map-after\tree.md | Select-Object -Last 1         # счётчики по расширениям
Get-Content $env:TEMP\hds-map-after\tree.md | Select-String 'docs.*archive' # строка группы, 92
$f = git -c core.quotepath=false ls-files
$f | Group-Object { [System.IO.Path]::GetExtension($_).ToLowerInvariant() } |
    Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Count)" }
```

Сверка `tree.md` ↔ `git ls-files` должна совпасть **по каждому** из 8 бакетов; `other` =
`$files.Count − сумма бакетов`; правило `^docs[\\/]archive[\\/]` в таблице даёт **92**.

`PROJECT_MAP.md` в этом шаге **не перегенерируется** (§8 п. 2): карта — отдельный docs-шаг, иначе
в один коммит попадут и правка инструмента, и сотни строк регенерированного текста.

---


## 5. Приёмка пакета целиком

### 5.1 Блок приёмки (после **каждого** шага и в конце пакета)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast          # базовая линия V2: 1076 passed / 0 failed / 14 ignored
# оба профиля CLI и серверный UI (правило §5 хендоффа)
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo check -p hds-cli
cargo test -p hds-ui --no-default-features --features server --test server_routes
# документация
python tools/docs/check_readme.py              # [ok], 373 файла, 36 глав
```

Для B-13/B-14/B-16 дополнительно точечно: `cargo test -p hds-index -p hds-search -p hds-app -p hds-cli`.

### 5.2 Структурные критерии

```powershell
git grep -n 'hds_index::embed' -- crates        # пусто (B-13)
git grep -n 'pub use embed' -- crates/hds-index # пусто (B-13)
Test-Path crates/hds-index/src/embed.rs         # False (B-13)
git grep -n 'hds_index' -- crates/hds-core      # пусто (B-14)
git grep -n 'hds_llama' -- crates/hds-diag      # пусто (B-14)
# B-16: из 22 строк с архивными именами остаются 4 в tools/parity/AGENT_RAG_K1.md (§2 п. 7)
(Get-ChildItem -Filter '*.md' -File).Count      # 91 (базовые 90 + G2_PLAN.md)
(Get-ChildItem docs\archive -Filter '*.md' -File).Count   # 92 (не менялось)
(Get-ChildItem crates -Directory).Count         # 18 (не менялось)
```

### 5.3 Поставка

G2 не меняет состав `Cargo.toml`, фичи и установщики (единственный `.ps1` —
`installers/install_agent_sync_task.ps1`, только комментарий). Релизная сборка в пакете **не
требуется**; профили проверяются `cargo check` (5.1).

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Забыт потребитель `hds_index::Embedder`/`vector_blob` | `error[E0432]: unresolved import` при `cargo check --workspace --all-targets` | `git grep -n 'hds_index::' -- crates` и сверить с §10.1; добавить пропущенное место |
| Порядок `use` не совпал с rustfmt | `cargo fmt --check` показывает diff | `cargo fmt --all`, повторный `--check`; перестановку импортов принять |
| Тест `hds-search` не видит `hds_core` | ошибка в `crates/hds-search/tests/*` | `hds-core` — обычная зависимость `hds-search`; проверить `crates/hds-search/Cargo.toml` (V2-13) |
| B-14/B-16 меняют код, а не комментарий | `cargo test` падает, diff в теле функции | откатить строку, повторить правку только в `///`/`//!`/`#`-комментарии |
| `.ps1` получил не-ASCII или BOM | `nonascii>0`/`bom=True` из проверки §4 (B-17); сломанный установщик на PS 5.1 | перезаписать ASCII без BOM (`UTF8Encoding($false)`) |
| Генератор упал после правки | ошибка в консоли, `tree.md` не создан | `$ErrorActionPreference = "Stop"` печатает стек; откатить правку блоками 1–4 |
| Счётчики не сходятся после правки | `tree.md` ≠ `git ls-files` | пересчитать гистограмму командой §5.2; чаще всего — забытый `.command` |
| `check_readme.py` красный после B-16 | `[err] проблем: N` | имена `AGENT_*`/`M4_*`/`DIARIZATION_*` вне `DOC_FILE`; найти строку и откатить |
| Соблазн «почистить» замороженные документы | diff трогает `STATUS.md`/`PLAN_*`/`RELEASE_NOTES_*` | **нельзя** (§7); это B-15 — только по разрешению §8 п. 1 |

---

## 7. Чего делать нельзя

* Править `STATUS.md`, `RELEASE_NOTES_*`, `PLAN_*.md`, `docs/archive/*` (B-15 — отдельно и только с
  разрешения владельца), `ARCHITECTURE_REFACTOR_PLAN_V2*.md`.
* Менять `[dependencies]`/`[features]`, состав поставки, установщики (кроме одного комментария в
  `install_agent_sync_task.ps1`), CI.
* Менять тексты сообщений, формат вывода CLI/UI/MCP и коды возврата — на них завязаны тесты.
* Трогать `hds-index::sidecar` (`Sidecar`/`Lemmatizer`/`Extractor` — реализации, не порты) и
  `hds-app::domain` (публичный фасад интерфейсов).
* «Попутно» перегенерировать `PROJECT_MAP.md`, чинить B-6…B-12/B-15 или дефекты D-1…D-4 в тех же
  коммитах — находки идут в `BACKLOG.md`/`DEFECTS.md` отдельными пунктами.
* Откатывать чужие незакоммиченные правки; переформатировать файлы, которых шаг не касается.

---

## 8. Вопросы владельцу

1. **B-15** — **решено (08.12.2026): точечные правки путей разрешены**, выполнены в шаге B-15
   (17 файлов, 80 строк, только пути). Остаток — прочие `PLAN_*.md` вне списка фазы G
   (`PLAN_PYTHON_SIDECAR_TRANSCRIBE.md`, `PLAN_AGENT_PRIVACY_ZONE.md` и др.) — предложен как **B-18**.
2. **`PROJECT_MAP.md` после G2** — перегенерировать отдельным docs-коммитом (`docs(map): PROJECT_MAP
   после G2`)? Иначе после B-13 в §2 остаётся строка про удалённый `crates/hds-index/src/embed.rs`,
   а после B-17 карта не содержит новых счётчиков. Это пятый коммит сверх четырёх шагов.
3. **`.sh`/`.command` в таблице скриптов** (B-17) — добавить 13 лаунчеров в `$textExt`, чтобы они
   попадали в `tree.md`? В этот пакет не входит: это изменение содержания карты, а не счётчиков.

---


## 9. Отчёт исполнителя (заполняется по ходу)

Для каждого шага: коммит, отклонения от §4, результаты проверок (команда → результат), ссылки на
новые записи в `BACKLOG.md`/`DEFECTS.md`, если нашлось.

| Шаг | Коммит | Отклонения / что обнаружено | Проверка |
|---|---|---|---|
| B-13 | `f369fda7` | Отклонений от §4 нет; подтвердилось расширение объёма: потребителей **13**, а не 5 (внутренние `crate::embed` в `pipeline.rs`, `transcribe.rs` + doc-строка, `watch.rs`; 5 тестов `hds-index`; 2 теста `hds-search`; `hds-app/src/context.rs`, `hds-cli/src/support.rs`, `hds-cli/src/cmd/clip_index.rs`). Импорты разложены сразу в алфавитном порядке, поэтому `cargo fmt --all` ничего не переставил (`git diff --stat` — ровно ожидаемые строки). `Cargo.toml` не трогались. `backlog` — блок «Статус: сделано» с уточнением про 13 потребителей и остатком про `PROJECT_MAP.md` | `git grep 'hds_index::embed' -- crates` → осталась одна строка `hds-core/src/config/schema.rs:172` (это B-14, следующий шаг), в коде — 0; `git grep 'pub use embed' -- crates/hds-index` → пусто; `git grep 'crate::embed' -- crates/hds-index` → пусто; `Test-Path crates/hds-index/src/embed.rs` → False; `cargo fmt --all -- --check` → exit 0; `cargo clippy --workspace --all-targets -- -D warnings` → `Finished` 4,36 с, 0 замечаний; `cargo check --workspace --all-targets` → `Finished`; `cargo test -p hds-index -p hds-search -p hds-app -p hds-cli` → 44 набора, **285 passed / 0 failed**; `cargo check -p hds-cli --no-default-features --features server,anonymize` → `Finished` 2,05 с и `cargo check -p hds-cli` → `Finished` 2,01 с; `cargo test -p hds-ui --no-default-features --features server --test server_routes` → **1 passed / 0 failed**; `python tools/docs/check_readme.py` → `[ok]`, 372 файла (было 373 — минус `embed.rs`), 36 глав |
| B-14 | `d86db870` | Отклонений от §4 нет: ровно 2 строки. `schema.rs:172` — путь на `hds_core::embed::DEFAULT_BATCH` (константа существует, `crates/hds-core/src/embed.rs:23`); `diag/transcribe.rs:210` — убран путь крейта, смысл сохранён. В бэклог записан блок «Статус: сделано» | `git grep 'hds_index' -- crates/hds-core` → пусто; `git grep 'hds_llama' -- crates/hds-diag` → пусто; `cargo fmt --all -- --check` → exit 0; `cargo clippy --workspace --all-targets -- -D warnings` → `Finished` 32,10 с, 0 замечаний; `cargo check --workspace --all-targets` → `Finished` 10,53 с; `cargo test -p hds-core -p hds-diag` → **158 passed / 0 failed**; оба профиля `hds-cli` → `Finished` 1,96/1,95 с; `server_routes` → **1 passed / 0 failed**; `check_readme.py` → `[ok]` 372 файла |
| B-15 | `d41963dc` | Объём оказался **80 строк в 17 файлах** (не «≈34»): часть имён повторяется, часть ссылок в таблицах; оценка фазы G занижена — зафиксировано в бэклоге. Правило с границами слова сработало точно: повторный dry-run — **0** кандидатов, все `docs/archive/…` существуют (`missing=0`). BOM/переводы строк сохранены (blob LF, как в истории; предупреждение git про CRLF — штатное при `core.autocrlf=true`, дифф ровно 80 вставок/удалений). Остаток — `PLAN_PYTHON_SIDECAR_TRANSCRIBE.md`, `PLAN_AGENT_PRIVACY_ZONE.md` и др. вне списка фазы G → предложен как **B-18** | `python %TEMP%\b15_fix.py` (dry-run) → `total candidates: 0`; `git diff --stat` → **17 файлов, 80 insertions / 80 deletions**; проверка существования всех `docs/archive/…` → `missing=0`; `python tools/docs/check_readme.py` → `[ok]` 372 файла; `cargo`-проверки — кэш (`.md` код не трогают) |
| B-16 | `85ac4415` | Отклонений от §4 нет: ровно 18 строк, все по таблице §10.2. Уточнение к бэклогу: `*.rs` — **14** (а не 12); список файлов — §10.2. Оставшиеся «голые» имена — только 4 строки в `tools/parity/AGENT_RAG_K1.md` (документ стенда, вне предмета). `.ps1` после правки: `bom=False nonascii=0` | повторный прогон поиска архивных имён по `crates installers tools` → **22** строки: 18 с префиксом `docs/archive/` + 4 в `tools/parity/AGENT_RAG_K1.md`; `install_agent_sync_task.ps1` → `bom=False nonascii=0`; `cargo fmt --all -- --check` → exit 0; `cargo clippy --workspace --all-targets -- -D warnings` → `Finished`, 0 замечаний; `cargo check --workspace --all-targets` → `Finished`; `cargo test -p hds-index -p hds-search -p hds-app -p hds-cli` → 285 passed / 0 failed; оба профиля `hds-cli` → `Finished`; `server_routes` → 1 passed / 0 failed; `check_readme.py` → `[ok]` |
| B-17 | `e1353433` | Отклонений от §4 нет; две детали против §10.3 (снимок был на `880f5af8`): на `HEAD` после G2 `.rs` = **334** (минус `embed.rs` из B-13) и `.md` = **208** (плюс `G2_PLAN.md`), итого 951 — генератор теперь совпадает с `git ls-files` по каждому расширению (главный критерий). `portable.md` пересчитался 152 → 138 строк: отражает текущее состояние портативных рантаймов на диске, не регрессия. `PROJECT_MAP.md` не перегенерирован (вопрос §8 п. 2) | прогон генератора в `%TEMP%\hds-map-after` → `bom=False nonascii=0`; хвост `tree.md`: `Files scanned: 951; .rs: 334, .py: 127, .ts: 8, .ps1: 50, .cmd: 5, .sh: 7, .command: 6, .md: 208, other: 206.`; правило `^docs[\\/]archive[\\/]` → **92**; сверка с `git ls-files` (951: 334/127/8/50/5/7/6/208) → совпадает по каждому бакету; `other` = 951 − 745 = 206; `cargo`-проверки — без изменений (`.ps1`/`tools` не входят в воркспейс) |

### 9.1 Приёмка пакета целиком

| Проверка (§5) | Команда | Результат |
|---|---|---|
| 5.1 Rust | `cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace --no-fail-fast` | fmt — exit 0; clippy — `Finished`, 0 замечаний; тесты — **1076 passed / 0 failed / 14 ignored** — ровно базовая линия V2 (`66f0bde8`) |
| 5.1 профили | `cargo check -p hds-cli` (desktop) / `--no-default-features --features server,anonymize` / `cargo test -p hds-ui --no-default-features --features server --test server_routes` | `Finished` / `Finished` / **1 passed / 0 failed** (после каждого шага) |
| 5.1 docs | `python tools/docs/check_readme.py` | `[ok]`: 372 файла (было 373 — минус `embed.rs`), 36 глав, 8 приложений |
| 5.2 структура | критерии §5.2 | `hds_index::embed`/`pub use embed`/`crate::embed` — пусто; `embed.rs` — нет; `hds_index` в `hds-core`, `hds_llama` в `hds-diag` — пусто; корень `*.md` — **91** (90 + `G2_PLAN.md`), архив — **92**, крейтов — **18**; «голых» архивных имён в коде — 0 (кроме 4 строк `tools/parity/AGENT_RAG_K1.md`) |
| B-17 сверка | генератор в `%TEMP%` vs `git ls-files` | хвост `tree.md` = `Files scanned: 951; .rs: 334, .py: 127, .ts: 8, .ps1: 50, .cmd: 5, .sh: 7, .command: 6, .md: 208, other: 206.` — совпадает по каждому бакету; правило `^docs[\\/]archive[\\/]` → **92** |

---

## 10. Приложение А. Точные списки

### 10.1 B-13 — тринадцать правок

```text
crates/hds-index/src/lib.rs:17                 - pub mod embed;
crates/hds-index/src/lib.rs:36                 - pub use embed::{vector_blob, Embedder};
crates/hds-index/src/embed.rs                  - файл удалён (git rm)
crates/hds-index/src/pipeline.rs:28            crate::embed  -> hds_core::embed
crates/hds-index/src/transcribe.rs:11 (doc)    crate::embed  -> hds_core::embed
crates/hds-index/src/transcribe.rs:34          crate::embed  -> hds_core::embed
crates/hds-index/src/watch.rs:32               crate::embed  -> hds_core::embed
crates/hds-index/tests/pipeline_core.rs:14     hds_index::embed -> hds_core::embed
crates/hds-index/tests/pipeline_incremental.rs:16   то же
crates/hds-index/tests/pipeline_parity.rs:21        то же
crates/hds-index/tests/watch_core.rs:10             то же
crates/hds-index/tests/watch_live.rs:19             то же
crates/hds-search/tests/real_db_parity.rs:10   hds_index::{Embedder,..} -> hds_core::embed::Embedder + hds_index::{Lemmatizer, Sidecar}
crates/hds-search/tests/search_parity.rs:13    то же
crates/hds-app/src/context.rs:30               hds_index::Embedder -> hds_core::embed::Embedder
crates/hds-cli/src/support.rs:15               hds_index::{Embedder, Sidecar} -> hds_core::embed::Embedder + hds_index::Sidecar
crates/hds-cli/src/cmd/clip_index.rs:12        hds_index::vector_blob -> hds_core::embed::vector_blob
```

### 10.2 B-16 — восемнадцать упоминаний (14 `*.rs` + 3 `Cargo.toml` + 1 `.ps1`)

```text
crates/hds-agent/src/settings.rs:136                AGENT_A4_STAGES.md
crates/hds-app/src/agent_session/mod.rs:4           AGENT_A5_2_HANDOFF_PROMPT.md
crates/hds-app/Cargo.toml:22                        ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
crates/hds-app/src/domain.rs:15                     ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
crates/hds-app/src/index_service.rs:2               ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
crates/hds-app/src/transcribe_service.rs:6          ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
crates/hds-mcp/Cargo.toml:13                        ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
crates/hds-ui/Cargo.toml:14                         ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
crates/hds-diarize/src/merge.rs:417                 DIARIZATION_NEMOTRON_CODE_REVIEW.md
crates/hds-index/src/transcribe.rs:55               DIARIZATION_NEMOTRON_CODE_REVIEW.md
crates/hds-diarize/src/decode.rs:2                  DIARIZATION_NEMOTRON_HANDOFF.md
crates/hds-diarize/src/sortformer.rs:31             DIARIZATION_NEMOTRON_HANDOFF.md
crates/hds-diarize/src/wav.rs:9                     DIARIZATION_NEMOTRON_HANDOFF.md
crates/hds-llama/src/host/facade.rs:428             DIARIZATION_NEMOTRON_HANDOFF.md
crates/hds-llama/src/whisper.rs:19                  DIARIZATION_NEMOTRON_HANDOFF.md
crates/hds-diag/src/transcribe.rs:315               DIARIZATION_NEMOTRON_W4_HANDOFF.md
crates/hds-mcp/tests/queue_socket.rs:363            M4_CODE_REVIEW.md
installers/install_agent_sync_task.ps1:5            AGENT_A6_STAGES.md
```

Вне предмета (документ стенда, не код): `tools/parity/AGENT_RAG_K1.md:6, 172, 256, 270`.

### 10.3 B-17 — базовые и ожидаемые числа на `880f5af8`

| Бакет | `git ls-files` | Генератор **до** | Генератор **после** |
|---|---:|---:|---:|
| всего файлов | 951 | 951 | 951 |
| `.rs` | 335 | 335 | 335 |
| `.py` | 127 | **135** (127 + 8 `.ts`) | 127 |
| `.ts` | 8 | — (внутри `py`) | 8 |
| `.ps1` | 50 | 55 (`scripts`) | 50 |
| `.cmd` | 5 | — | 5 |
| `.sh` | 7 | не считается | 7 |
| `.command` | 6 | не считается | 6 |
| `.md` | 207 | 207 | 207 |
| `other` | 206 | не печатается | 206 |
| группа `^docs[\\/]archive[\\/]` | 92 | строки нет | 92 |

