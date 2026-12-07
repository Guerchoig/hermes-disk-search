# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза C: конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза C (V2-12…V2-14).
> База: `HEAD f5282eef` (после фаз A и B). Все факты ниже **проверены на этой машине** (чтение кода, `git grep`,
> `cargo tree`). Номера строк — на `f5282eef`; функцию искать по имени.

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| V2-12 (`Embedder` + `Lemmatizer` → `hds-core`) | **выполнимо** | `crates/hds-index/src/embed.rs` (241 строка) импортирует **только** `hds_core::{config, error, http, dig}` и `std` — перенос = замена `hds_core::` на `crate::`. Трейт `Lemmatizer` (`sidecar.rs:36-38`) зависит единственно от `hds_core::error::Result`. `hds-core` новых внешних крейтов не получает (всё уже его). |
| V2-13 (`hds-search` без `hds-index`) | **выполнимо** | В `crates/hds-search/src` ровно 5 обращений к `hds_index`: `lib.rs:18` (`vector_blob, Embedder, Lemmatizer`), `fts.rs:9` и `snippet.rs:6` (`Lemmatizer`), `rag.rs:7` (`Embedder, Lemmatizer`), `rerank.rs:59` (`embed::split_base`) + doc-комментарий `lib.rs:7`. В тестах (6 файлов) — `Lemmatizer`, `Embedder`, `Sidecar`: `Sidecar` остаётся в `hds-index`, поэтому крейт переезжает в `[dev-dependencies]`, а не удаляется. |
| V2-14 (крейт `hds-diag`) | **выполнимо**, 3 уточнения (§2) | `crates/hds-index/src/diag` = 6 файлов, 5 001 строка (`mod.rs` 1026, `index.rs` 1302, `agent.rs` 1060, `transcribe.rs` 1006, `gpu.rs` 493, `anonymize.rs` 114). `crate::`-обращений ровно 9, все — к `pub` API: `watch::{lock_is_stale, pid_alive}`, `Sidecar`, `autotranscribe::{nemotron_model_for, diarization_model_for}`, `transcribe::TranscribeConfig`, `embed::split_base`. `pub(crate)` в `diag` **нет ни одного** — видимость поднимать не придётся. Вне `diag` обращений к `hds_agent`/`hds_anonymize` нет — зависимости `hds-index` действительно освобождаются. |

**Затруднений, блокирующих фазу, нет.** Порядок внутри фазы жёсткий: V2-12 → V2-13 (поиск переключается на
`hds-core`), V2-14 — после V2-12 (в диагностике есть `embed::split_base`, который к тому моменту живёт в ядре).

---

## 2. Уточнения к плану V2 и принятые решения

1. **`hds-clip` в `hds-diag` не нужен.** План §V2-14 перечисляет `hds-clip` в зависимостях, но в `diag` нет ни
   одного обращения (`git grep -i clip -- crates/hds-index/src/diag` пуст); `hds_clip` встречается только в
   `crates/hds-index/src/pipeline.rs:523,545` (вне диагностики) и остаётся зависимостью `hds-index`. В `hds-diag`
   не добавляем.
2. **`hds-llama` в `hds-diag` не нужен.** Единственное упоминание — комментарий `diag/transcribe.rs:210`
   («как `hds_llama::diar::Backend::parse`»). Крейт не добавляем.
3. **`embed::split_base` → `hds_core::embed::split_base`** (а не `hds_index::embed::…`): после V2-12 реализации в
   `hds-index` нет, там только `pub use hds_core::embed::*`. Это 10-е `crate::`-обращение, которого нет в списке
   плана §V2-14.
4. **`pub(crate)` поднимать не нужно** — в `diag` их нет (grep пуст), всё нужное уже `pub`.
5. **Потребитель, не указанный в плане:** `crates/hds-cli/tests/check_core.rs:9`
   (`use hds_index::diag::{check_db, check_roots};`) — переключить на `hds_diag`.
6. **`hds-ui` и `hds-mcp` диагностику напрямую не зовут** (только `hds_app::domain::run_checks`), поэтому их
   файлы не меняются — меняются только `Cargo.toml`, где появится `hds-diag` транзитивно через `hds-app`.
7. **`hds-check`-паритет — обязательный критерий.** Формат `hds check` и `hds check --json` не должен измениться
   ни на байт (`PLAN_V2` §7.3): вывод строится в `hds-cli/src/cmd/check.rs`, а данные приходят из
   `hds_diag::run_checks`; перенос файлов не меняет ни порядок проверок, ни тексты.

---

## 3. Порядок и коммиты

```text
refactor(core,index): V2-12 — Embedder и Lemmatizer в hds-core
refactor(search):     V2-13 — hds-search без hds-index
refactor(diag):       V2-14 — новый крейт hds-diag
```

Каждый шаг — отдельный коммит, следующий только на зелёной БП (см. §5).

---

## 4. Шаги

### V2-12. `Embedder` и трейт `Lemmatizer` переезжают в `hds-core`

**Цель:** убрать единственную содержательную причину зависимости `hds-search → hds-index`.

**Файлы:** создать `crates/hds-core/src/embed.rs` (перенос `crates/hds-index/src/embed.rs`),
`crates/hds-core/src/ports.rs` (трейт); изменить `crates/hds-core/src/lib.rs`,
`crates/hds-index/src/embed.rs`, `crates/hds-index/src/sidecar.rs`.

1. **`git mv crates/hds-index/src/embed.rs crates/hds-core/src/embed.rs`**, затем в перенесённом файле —
   только замена префиксов (4 импорта, `embed.rs:16-20`):

```rust
use crate::config::{Config, TypedConfig};
use crate::error::{CoreError, Result};
use crate::http;

use crate::dig;
```

   Тело `Embedder`, `split_base`, `vector_blob`, `DEFAULT_BATCH`, `DEFAULT_TIMEOUT_SECS` — **без изменений**
   (перенос «вырезать/вставить», тексты ошибок и ретраи сохраняются побайтно; файл на `hds_core` не завязан ничем,
   кроме этих импортов).

2. **`crates/hds-core/src/ports.rs`** — новый файл, трейт дословно из `hds-index/src/sidecar.rs:35-38`:

```rust
//! Порты воркеров, которые нужны и ядру (поиск), и индексному слою (V2-12):
//! реализации (`TokenLemmatizer`, `Sidecar`) живут в `hds-index`, здесь — только трейт.

use crate::error::Result;

/// Трейт лемматизации: тексты чанков → текст для `chunks_fts`.
pub trait Lemmatizer: Send + Sync {
    fn normalize_many(&self, texts: &[String]) -> Result<Vec<String>>;
}
```

3. **`crates/hds-index/src/embed.rs`** — становится реэкспортом (файл остаётся, чтобы `hds_index::embed::…`
   и `hds-index/src/lib.rs:38` (`pub use embed::{vector_blob, Embedder};`) работали без правок):

```rust
//! Клиент эмбеддингов — переехал в `hds_core::embed` (V2-12): единственная причина
//! зависимости `hds-search → hds-index` и сам `Embedder` жили здесь.
//! Реэкспорт сохраняет прежние пути `hds_index::embed::…` и `hds_index::{Embedder, vector_blob}`.

pub use hds_core::embed::*;
```

4. **`crates/hds-index/src/sidecar.rs`** — удалить `pub trait Lemmatizer` (строки 35-38) и оставить реэкспорт
   рядом с `TokenLemmatizer`/`tokens_joined`/`Sidecar`/`Extractor`:

```rust
//! ... (шапка файла, дополнить строкой о V2-12)

use hds_core::error::Result;

/// Трейт лемматизации переехал в `hds_core::ports` (V2-12); прежний путь
/// `hds_index::Lemmatizer`/`hds_index::sidecar::Lemmatizer` сохранён реэкспортом.
pub use hds_core::ports::Lemmatizer;

/// Заглушка лемматизации без pymorphy3: токены `[\\w]{2,}` через пробел
/// (деградация без падения, как `hds/lemmatizer.py` при отсутствии словаря).
pub struct TokenLemmatizer;
```

   `impl Lemmatizer for TokenLemmatizer` и `impl Lemmatizer for Sidecar` не меняются (трейт в области видимости).

5. **`crates/hds-core/src/lib.rs`** — модули и реэкспорт (рядом с `pub mod error;`, алфавитно):

```rust
pub mod embed;
pub mod ports;

pub use embed::{split_base, vector_blob, Embedder};
pub use ports::Lemmatizer;
```

**Приёмка:** БП; `cargo test -p hds-core -p hds-index -p hds-search`;
`git grep -n 'pub struct Embedder' -- crates` → только `hds-core`;
`git grep -n 'trait Lemmatizer' -- crates` → только `hds-core` (в `hds-index` — `pub use`);
`cargo tree -p hds-core -e normal --prefix none` → новых внешних крейтов нет.

---

### V2-13. `hds-search` не зависит от `hds-index`

**Файлы:** `crates/hds-search/Cargo.toml`, `src/{lib,fts,rag,rerank,snippet}.rs`.

1. Точечные замены импортов (все — на `hds_core`, который уже в зависимостях):

| Файл | Было | Стало |
|---|---|---|
| `src/lib.rs:18` | `use hds_index::{vector_blob, Embedder, Lemmatizer};` | `use hds_core::{vector_blob, Embedder, Lemmatizer};` |
| `src/fts.rs:9` | `use hds_index::Lemmatizer;` | `use hds_core::Lemmatizer;` |
| `src/snippet.rs:6` | `use hds_index::Lemmatizer;` | `use hds_core::Lemmatizer;` |
| `src/rag.rs:7` | `use hds_index::{Embedder, Lemmatizer};` | `use hds_core::{Embedder, Lemmatizer};` |
| `src/rerank.rs:59` | `hds_index::embed::split_base(&base)` | `hds_core::embed::split_base(&base)` |

   В `src/lib.rs:7` поправить doc-комментарий (`hds_index::Lemmatizer` → `hds_core::Lemmatizer`).

2. **`crates/hds-search/Cargo.toml`:** `hds-index` из `[dependencies]` в `[dev-dependencies]` с комментарием:

```toml
[dev-dependencies]
# Тесты паритета (`real_db_parity`, `search_parity`) поднимают реальный `Sidecar`
# воркера `hds-extract` — он остался в `hds-index` (V2-13: в `src` обращений нет).
hds-index = { path = "../hds-index" }
serde_yaml.workspace = true
```

3. Тесты **не меняются** — `hds_index::{Embedder, Lemmatizer, Sidecar}` продолжают работать через dev-зависимость
   (реэкспорты из V2-12).

**Приёмка:** БП; `cargo test -p hds-search`;
`cargo tree -p hds-search -e normal --prefix none | Select-String 'hds-(index|agent|anonymize|diarize|transcribe|extract)'` → **пусто**
(`hds-clip` остаётся: это объявленный домен поиска);
`cargo tree -p hds-mcp -e normal --prefix none | Select-String 'hds-(agent|anonymize|diarize|transcribe|extract)'` → пусто
(эффект по цепочке `hds-mcp → hds-search`).

---



### V2-14. Новый крейт `hds-diag` (диагностика из `hds-index`)

**Цель:** убрать `hds-index → hds-agent`, `hds-index → hds-anonymize` — единственную причину этих зависимостей.

**Файлы:** перенос `crates/hds-index/src/diag` → `crates/hds-diag/src`; новый `crates/hds-diag/Cargo.toml`;
корневой `Cargo.toml`; `crates/hds-index/{Cargo.toml,src/lib.rs}`; потребители (§ п.8).

1. **Перенос:**

```powershell
git mv crates/hds-index/src/diag crates/hds-diag/src
git mv crates/hds-diag/src/mod.rs crates/hds-diag/src/lib.rs
```

   Пять подмодулей (`agent.rs`, `anonymize.rs`, `gpu.rs`, `index.rs`, `transcribe.rs`) не переименовываются;
   `pub mod …` в `lib.rs` остаются как есть (uniform paths: `use agent::check_agent;` работает в корне крейта).

2. **`crates/hds-diag/Cargo.toml`:**

```toml
# hds-diag — диагностика окружения (`hds check`, `/api/diagnostics`). Вынесена из
# `hds-index` (V2-14): индексный слой не должен зависеть от `hds-agent`/`hds-anonymize`
# только ради диагностики.
[package]
name = "hds-diag"
description = "Диагностика окружения: БД, корни, роли LLM/GPU, транскрибация, анонимизация, зона агента"
version.workspace = true
edition.workspace = true
rust-version.workspace = true

[dependencies]
hds-core = { path = "../hds-core" }
hds-index = { path = "../hds-index" }
hds-agent = { path = "../hds-agent" }
hds-anonymize = { path = "../hds-anonymize" }
hds-transcribe = { path = "../hds-transcribe" }
hds-diarize = { path = "../hds-diarize" }
hds-extract = { path = "../hds-extract" }
serde_json.workspace = true
serde_yaml.workspace = true
rusqlite.workspace = true
```

   Состав — по факту (`git grep`): `hds_core` 53, `hds_diarize` 12, `hds_transcribe` 6, `hds_anonymize` 5,
   `hds_agent` 1, `hds_extract` 1; `serde_json` (gpu/index/mod/transcribe), `serde_yaml` (agent/mod),
   `rusqlite` (agent). **`hds-clip` и `hds-llama` не нужны** (§2 п.1-2), `walkdir`/`blake2`/`hex`/`directories` — тоже.

3. **Замены путей внутри `hds-diag/src`** — 9 мест `crate::` + одно `embed::split_base` (все адресаты `pub`):

| Файл:строка | Было | Стало |
|---|---|---|
| `agent.rs:772` | `crate::watch::lock_is_stale(&lock)` | `hds_index::watch::lock_is_stale(&lock)` |
| `index.rs:19` | `use crate::Sidecar;` | `use hds_index::Sidecar;` |
| `index.rs:707` | `crate::embed::split_base(&url)` | `hds_core::embed::split_base(&url)` |
| `transcribe.rs:228,361` | `crate::autotranscribe::nemotron_model_for(cfg)` | `hds_index::autotranscribe::nemotron_model_for(cfg)` |
| `transcribe.rs:306,362` | `crate::autotranscribe::diarization_model_for(cfg)` | `hds_index::autotranscribe::diarization_model_for(cfg)` |
| `transcribe.rs:350` (doc), `466` | `crate::transcribe::TranscribeConfig` | `hds_index::transcribe::TranscribeConfig` |
| `transcribe.rs:915` | `crate::watch::pid_alive(p)` | `hds_index::watch::pid_alive(p)` |

   Проверено: `Sidecar::spawn_with` — `sidecar.rs:95` `pub`; `TranscribeConfig` — `transcribe.rs:112` `pub`;
   `nemotron_model_for`/`diarization_model_for` — `autotranscribe.rs:722,694` `pub`; `lock_is_stale`/`pid_alive` —
   `watch.rs:179,99` `pub`. **Видимость поднимать не нужно** (`pub(crate)` в `diag` нет).

4. **Шапка `crates/hds-diag/src/lib.rs`** (бывш. `mod.rs`): заменить абзацы «перенесён в `hds-index`» и «пути
   `hds_index::diag::…` работают» на: «V2-14: вынесен из `hds-index` в отдельный крейт `hds-diag`; прежний путь
   `hds_index::diag::…` упразднён — потребители зовут `hds_diag::…`; `hds-index` освобождён от `hds-agent`/
   `hds-anonymize`». Список покрытия и `PROBE_TIMEOUT` не меняются.

5. **`crates/hds-index/src/lib.rs`:** удалить `pub mod diag;` (строка 19). Больше в `hds-index` ничего не меняется.

6. **`crates/hds-index/Cargo.toml`:** удалить `hds-agent` (19-23) и `hds-anonymize` (15-17) с комментариями.
   `hds-diarize`, `hds-extract`, `hds-transcribe`, `hds-clip` остаются (`autotranscribe.rs`, `transcribe.rs`,
   `pipeline.rs`).

7. **Корневой `Cargo.toml`:** `"crates/hds-diag"` в `members`.


8. **Потребители** — изменение пути на файл:

| Файл | Было | Стало |
|---|---|---|
| `crates/hds-app/src/domain.rs:19` | `pub use hds_index::diag::{run_checks, Check};` | `pub use hds_diag::{run_checks, Check};` |
| `crates/hds-app/src/domain.rs:20` | `pub use hds_index::embed::split_base;` | `pub use hds_core::embed::split_base;` (файл правится всё равно) |
| `crates/hds-app/Cargo.toml` | — | `hds-diag = { path = "../hds-diag" }` |
| `crates/hds-cli/src/cmd/check.rs:3,4` (doc) | `hds_index::diag::run_checks` | `hds_diag::run_checks` |
| `crates/hds-cli/src/cmd/check.rs:26` | `hds_index::diag::run_checks(&cfg)` | `hds_diag::run_checks(&cfg)` |
| `crates/hds-cli/src/cmd/check.rs:58,79` | `&[hds_index::diag::Check]` | `&[hds_diag::Check]` |
| `crates/hds-cli/src/cmd/agent.rs:612` | `hds_index::diag::check_agent_for(…)` | `hds_diag::check_agent_for(…)` |
| `crates/hds-cli/src/cmd/transcribe.rs:85,86,99` | `hds_index::diag::{check_auto_transcribe_dirs, check_diarization, requested_backend_check}` | `hds_diag::{…}` |
| `crates/hds-cli/src/support.rs:21-25` | `pub use hds_index::diag::{norm_path, …}` | `pub use hds_diag::{norm_path, …}` (комментарий «переехали в `hds-index::diag`» поправить) |
| `crates/hds-cli/tests/check_core.rs:9` | `use hds_index::diag::{check_db, check_roots};` | `use hds_diag::{check_db, check_roots};` |
| `crates/hds-cli/Cargo.toml` | — | `hds-diag = { path = "../hds-diag" }` |

   **Чего не делать:** не переключать `hds-app`/`hds-cli` целиком на `hds-diag` — от `hds-index` они **не
   освобождаются**: `hds-app` берёт `Embedder`, `Sidecar`, `heartbeat`, `lag`, `pipeline`, `watch`;
   `hds-cli` — `Sidecar` (`support.rs:15`) и `watch::pid_alive` (`db_move`). `hds-ui`/`hds-mcp` файлы не меняются
   (диагностику зовут через `hds_app::domain::run_checks`).

**Приёмка:** БП; `cargo test -p hds-diag -p hds-index -p hds-app -p hds-cli`;
`cargo tree -p hds-index -e normal --prefix none | Select-String 'hds-(agent|anonymize)'` → **пусто**;
`git grep -n 'hds_index::diag' -- crates` → **пусто**; `(Get-ChildItem crates/hds-diag/src -File).Count` → 6;

## 5. Приёмка фазы C целиком

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-core -p hds-index -p hds-search -p hds-diag -p hds-app -p hds-cli -p hds-mcp -p hds-ui
cargo check -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo test -p hds-ui --no-default-features --features server --test server_routes
```

Структурные критерии (ожидаемый результат в комментарии):

```powershell
cargo tree -p hds-search -e normal --prefix none | Select-String 'hds-(index|agent|anonymize|diarize|transcribe|extract)'  # пусто
cargo tree -p hds-index  -e normal --prefix none | Select-String 'hds-(agent|anonymize)'                                  # пусто
git grep -n 'hds_index::diag' -- crates         # пусто
git grep -n 'pub mod diag' -- crates/hds-index   # пусто
git grep -n 'trait Lemmatizer' -- crates         # только hds-core
git grep -n 'pub struct Embedder' -- crates      # только hds-core
(Get-ChildItem crates/hds-diag/src -File).Count  # 6
```

**Смоук `hds check` (обязателен — формат ответа контракт установщиков):**

```powershell
# ДО шага V2-14 (ветка после V2-13) сохранить:
cargo run -q -p hds-cli -- check        > $env:TEMP\check-before.txt
cargo run -q -p hds-cli -- check --json > $env:TEMP\check-before.json
# ПОСЛЕ V2-14 — то же и сравнить:
cargo run -q -p hds-cli -- check        > $env:TEMP\check-after.txt
cargo run -q -p hds-cli -- check --json > $env:TEMP\check-after.json
Compare-Object (Get-Content $env:TEMP\check-before.txt) (Get-Content $env:TEMP\check-after.txt)  # пусто
```

Ожидаемые различия — только `pid`/время в строках состояния; чтобы это доказать, снять `hds check` дважды
подряд **до** шага: если и там строки «плавают», сравнение после шага делается с учётом ровно этих строк.
Состав проверок, порядок строк и тексты — байт-в-байт.

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| `hds-diag` тянет `hds-index`, который тянет… цикл | `cargo metadata` падает / ошибка цикла | цикла нет по построению: `hds-index` не зависит от `hds-diag`; если появился — остановиться, это находка |
| Потеря `pub` при переносе `diag` | ошибки `private` в `hds-diag` | `pub(crate)` в `diag` нет (проверено); если всплывёт — поднять до `pub` точечно |
| Расхождение путей в потребителях | `unresolved import` в `hds-cli`/`hds-app` | полный список мест — §4 п.8; искать `git grep -n 'hds_index::diag'` |
| Изменился формат `hds check` | смоук §5 даёт diff | тексты не трогаем; правится только путь импорта |
| `hds-search` всё ещё тянет `hds-index` | `cargo tree` не пуст | остались `hds_index::` в `src`: `git grep -n hds_index -- crates/hds-search/src` |
| Тесты `hds-search` не собираются | `unresolved import hds_index` в `tests/` | `hds-index` должен быть в `[dev-dependencies]`, не удалён |
| `impl Lemmatizer for Sidecar` не видит трейт | ошибка в `sidecar.rs` | `pub use hds_core::ports::Lemmatizer;` в `sidecar.rs` |

---

## 7. Чего в фазе C делать нельзя

* Менять поведение `hds check` (тексты, порядок, состав проверок) и `--json` — это контракт установщиков.
* Трогать `hds-llama` (фаза E), `agent_*`/`agent_sync` (фаза F), `sidecar/*` (фаза G).
* Перекомпоновывать `hds-ui`/`hds-app` (фазы D/F): в `domain.rs` меняется только путь реэкспорта.
* Вводить новые внешние crates (`Cargo.lock` — только path-записи), ослаблять `#![forbid(unsafe_code)]`.
* Менять состав подмодулей `diag` (6 файлов) и их публичный API — только пути.
* Править `ARCHITECTURE_REFACTOR_PLAN.md` (v1), `PLAN_*.md`, `PROJECT_MAP.md`.

---

## 8. Вопросы владельцу

**Блокирующих нет.** Решения, принятые по фактам (скажите, если нужно иначе):

1. Имя крейта — `hds-diag`; модули остаются (`agent`, `anonymize`, `gpu`, `index`, `transcribe`), `mod.rs` → `lib.rs`.
2. `hds-clip` из зависимостей `hds-diag` **исключён** (в `diag` обращений нет) — расхождение с §V2-14 плана V2.
3. `hds-app`/`hds-cli` продолжают зависеть от `hds-index` (он нужен не только ради диагностики).
4. `pub use` в `hds-index` (`hds_index::Embedder`, `hds_index::Lemmatizer`, `hds_index::embed::*`) сохраняются —
   чтобы V2-12 не тянул за собой правки в `hds-app`/`hds-cli`.

