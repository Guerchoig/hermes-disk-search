# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза A: конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза A (V2-1…V2-8).
> База: `HEAD 0240df7d`, ветка `agent-privacy-zone`. Все факты ниже **проверены на этой машине** (чтение кода +
> `cargo check`/`cargo test`); в отличие от основного плана здесь нет гипотез «проверить».
> Файл самодостаточен: исполнителю фазы A не нужно читать остальные 700 строк плана.

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| V2-1 (CI: server-профиль) | **выполнимо** | `cargo check -p hds-cli --no-default-features --features server,anonymize` → `Finished dev profile in 2.32s`; `cargo test -p hds-ui --no-default-features --features server --test server_routes` → `1 passed`. В `.github/workflows/rust.yml` серверного профиля нет (grep по `--features` пуст). |
| V2-2 (`project_filter`) | **выполнимо** | Тела совпадают дословно: `hds-mcp/src/auth.rs:118-124` и `hds-ui/src/lib.rs:1362-1368`. В `hds-ui` она зовётся в одном месте (`lib.rs:1543`). Тесты `hds-mcp/tests/auth_gating.rs:5,108-134` импортируют `hds_mcp::auth::project_filter` → **реэкспорт обязателен**. |
| V2-3 (`iso_now` → `timefmt`) | **выполнимо** | `hds_core::timefmt::civil_from_epoch(secs: i64) -> (i64,u32,u32,u32,u32,u32)` уже UTC-чистая (тест `epoch_zero_is_1970`, `1_795_178_096 → 2026-11-20 12:34:56 UTC`). `hds-ui::iso_now` пишет единственное поле `current.json.switched_at` (`lib.rs:953`), читатель `hds_llama::runtime::read_current` берёт **только** `.get("file")` → формат даты не валидируется. |
| V2-4 (крейт `hds-platform`) | **выполнимо** | `members` в корневом `Cargo.toml:8` — явный список; `[workspace.dependencies]` есть. Крейту нужны только `std`: FFI-код (`hds-llama/src/resident.rs:336-415`) и `system_state_dir` внешних crates не требуют. |
| V2-5 (llama+index → платформа) | **выполнимо** | `resident::terminate` зовут `bin/llm_host.rs:385` и `host/mod.rs` (через `resident::{…}`); тесты используют только `read_pid`/`owner_pid` (`host_resident.rs:120-152`) → обёртки сохраняют API. `hds_index::watch::pid_alive` зовут `cmd/db_move.rs:265`, `diag/transcribe.rs:915`, `lock_is_stale` (`watch.rs:232`) → обёртка `pub fn pid_alive` остаётся. |
| V2-6 (ui+cli → платформа) | **выполнимо** | `mcp_http::pid_alive` — 3 вызова (`mcp_http.rs:202,354,391`), `pid_image_name` (Windows `tasklist` / `/proc`) не трогаем. Регресс-тест `hds-cli/tests/mcp_http_pid.rs::stop_does_not_kill_foreign_pid` опирается на «PID нашего процесса жив» — `OpenProcess` это подтверждает. |
| V2-7 (`system_state_dir`) | **выполнимо** | Две копии (`hds-core/src/config/mod.rs:215-241` с `STATE_DIR_NAME`, `hds-llama/src/host/mod.rs:95-113`), 8 использований внутри `hds-core` + внешние (`hds-ui/src/middleware/auth.rs`, `hds-index/src/diag/index.rs`, тесты) — все через `hds_core::config::system_state_dir`, поэтому достаточны обёртки-реэкспорты. |
| V2-8 (`models_roots`) | **выполнимо, но упрощено** (§2) | Канонический дом уже `hds_diarize::models_roots` (`sortformer.rs:178`; комментарий W5 в `hds-index/src/autotranscribe.rs:653`), а `hds-llama` **уже** зависит от `hds-diarize`. Копию в `hds-llama/src/host/roles.rs:523` достаточно заменить вызовом. |

**Затруднений, блокирующих фазу, нет.** Два уточнения и три решения «по умолчанию» — §2.

---

## 2. Уточнения к основному плану

1. **V2-1: раскладка по джобам.** `cargo check` серверного профиля — в **оба** джоба (`test-rust` ubuntu и
   `test-rust-windows`), тест `server_routes` — в **windows**-джоб: продукт поставляется только под Windows
   (`rust.yml:5`), и локально тест проверен именно там.
2. **V2-8: `models_roots` не переезжает в `hds-platform`.** Платформа остаётся крейтом **без единой внешней
   зависимости** (иначе ей нужен `directories`). Вместо переноса — удаление копии в `hds-llama` и вызов
   `hds_diarize::models_roots()`.

Решения, принятые без вопроса (скажите, если нужно иначе):

* имя крейта — `hds-platform`, модули `paths` и `process`;
* семантика «жив ли PID» берётся из `hds-llama/src/resident.rs` (Windows `OpenProcess` + `GetExitCodeProcess`,
  Unix `kill(pid,0)`, прочие ОС — «жив»); вариант из `hds-ui` («вне Windows всегда `true`») отбрасывается —
  macOS не поставляется с 22.11.2026;
* `hds-platform` — **без** `#![forbid(unsafe_code)]` (в нём FFI); у потребителей запрет не ослабляется.

---

## 3. Порядок и коммиты

```text
ci(ci): V2-1 — серверный профиль в CI
refactor(core): V2-2 — единый project_filter в hds_core::access
refactor(core): V2-3 — iso_utc в hds_core::timefmt
feat(platform): V2-4 — новый крейт hds-platform (процессы)
refactor(llama,index): V2-5 — процессы через hds-platform
refactor(ui,cli): V2-6 — процессы через hds-platform
refactor(core,llama): V2-7 — system_state_dir в hds-platform
refactor(llama): V2-8 — models_roots из hds_diarize
```

---

## 4. Шаги

### V2-1. Серверный профиль в CI

**Файл:** `.github/workflows/rust.yml`.

1. В джобе `test-rust` (ubuntu) после шага `Compile all targets (cross-platform check, no run)`:

```yaml
      - name: Server profile check (no desktop features)
        run: cargo check -p hds-cli --no-default-features --features server,anonymize
```

2. В джобе `test-rust-windows` перед шагом `Rust tests (Windows)`:

```yaml
      - name: Server profile check (no desktop features)
        run: cargo check -p hds-cli --no-default-features --features server,anonymize

      - name: Server-only routes (agent absent)
        run: cargo test -p hds-ui --no-default-features --features server --test server_routes
```

**Приёмка:** `git diff` — только `rust.yml`; локально обе команды зелёные (проверено на `HEAD`).

### V2-2. Единый `project_filter`

**Файлы:** `crates/hds-core/src/access.rs`, `crates/hds-mcp/src/auth.rs`, `crates/hds-ui/src/lib.rs`.

1. `hds-core/src/access.rs` — рядом с `resolve_token`/`authenticate` добавить:

```rust
/// Фильтр проектов из токена: админ и desktop (нет авторизации) — без фильтра;
/// обычный пользователь — только его проекты (пустой список = не видит ничего).
pub fn project_filter(auth: Option<&AuthCtx>) -> Option<Vec<String>> {
    match auth {
        None => None,
        Some(a) if a.admin => None,
        Some(a) => Some(a.projects.clone()),
    }
}
```

+ тест в существующий `mod tests` файла (собрать `AuthCtx` так, как это делают соседние тесты `access.rs`:
`None`, `admin = true`, `projects = ["P0001"]`, `projects = []`).

2. `crates/hds-mcp/src/auth.rs` — тело функции (строки 118–124) заменить реэкспортом, doc-комментарий сохранить:

```rust
/// Фильтр проектов из токена (единая реализация — `hds_core::access`).
pub use hds_core::access::project_filter;
```

3. `crates/hds-ui/src/lib.rs` — удалить локальную `fn project_filter` (1360–1368); в строке 1543
   `project_filter(ctx.as_ref())` → `hds_core::access::project_filter(ctx.as_ref())`.

**Приёмка:** `cargo test -p hds-core access`; `cargo test -p hds-mcp --test auth_gating`;
`cargo test -p hds-ui --test ui_auth`; `git grep -n 'fn project_filter' -- crates` → только `hds-core`.

### V2-3. `iso_utc` в `hds_core::timefmt`

**Файлы:** `crates/hds-core/src/timefmt.rs`, `crates/hds-ui/src/lib.rs`.

1. В `timefmt.rs` после `stamp_local`:

```rust
/// UTC-метка ISO-8601 `YYYY-MM-DDTHH:MM:SSZ` (порт `hds-ui::iso_now`): потребитель —
/// `current.json.switched_at` (читается только человеком, формат нигде не парсится).
pub fn iso_utc(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = civil_from_epoch(secs as i64);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}
```

2. Тест в `mod tests`:

```rust
#[test]
fn iso_utc_is_utc_with_z() {
    assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_utc(1_700_000_000), "2023-11-14T22:13:20Z");
}
```

3. `hds-ui/src/lib.rs`: тело `iso_now` (984–998) заменить, `civil_from_days` (1000–1012) удалить:

```rust
/// Метка времени смены модели (`current.json.switched_at`) — UTC ISO-8601.
fn iso_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    hds_core::timefmt::iso_utc(secs)
}
```

**Приёмка:** `cargo test -p hds-core timefmt`; `cargo test -p hds-ui --lib`;

### V2-4. Крейт `hds-platform` (процессы)

**Файлы:** `crates/hds-platform/Cargo.toml`, `crates/hds-platform/src/lib.rs`,
`crates/hds-platform/src/process.rs`; корневой `Cargo.toml` (members).

`Cargo.toml`:

```toml
# hds-platform — платформенный лист: каталог состояния ОС и процессы (FFI).
# Зависимостей нет намеренно: крейт нужен и hds-core, и hds-llama
# (последний сознательно не зависит от hds-core).
[package]
name = "hds-platform"
description = "Платформенный лист: каталог состояния ОС, живость и завершение процессов"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
```

`src/lib.rs`:

```rust
//! `hds-platform` — лист графа зависимостей: то, что нужно и ядру, и GPU-хосту,
//! но не тянет за собой `hds-core` (rusqlite, sqlite-vec и т.п.).
//! `unsafe` workspace'а, кроме `hds-llama`/`hds-ort`, живёт здесь.

pub mod paths;
pub mod process;

pub use paths::{system_state_dir, STATE_DIR_NAME};
pub use process::{pid_alive, terminate};
```

`src/process.rs` — перенести **дословно** `mod platform` из `crates/hds-llama/src/resident.rs:336-415`
(три `cfg`-ветки: windows / unix / прочие) и добавить над ним обёртки:

```rust
//! Живость и завершение процесса — минимальным FFI, без внешних крейтов.
//! Перенесено из `hds-llama/src/resident.rs` (там же — почему kernel32 объявляется
//! напрямую: `windows-sys` не подключаем, крейт должен остаться листом).

/// Жив ли процесс с таким pid.
pub fn pid_alive(pid: u32) -> bool {
    platform::alive(pid)
}

/// Завершить процесс (Windows — вместе с потомками: `taskkill /T /F`).
pub fn terminate(pid: u32) -> bool {
    platform::terminate(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_pid_is_alive() {
        assert!(pid_alive(std::process::id()));
    }

    #[test]
    fn zero_pid_is_not_alive() {
        assert!(!pid_alive(0));
    }
}
```

Корневой `Cargo.toml`: добавить `"crates/hds-platform"` в `members`.

**Приёмка:** `cargo test -p hds-platform`; `cargo tree -p hds-platform -e normal --prefix none` → пусто
(никаких зависимостей); `git grep -n 'OpenProcess' -- crates` → `hds-platform` и `hds-llama` (переключится в V2-5).

### V2-5. `hds-llama` и `hds-index` на платформу

**Файлы:** `crates/hds-llama/Cargo.toml`, `crates/hds-llama/src/resident.rs`,
`crates/hds-index/Cargo.toml`, `crates/hds-index/src/watch.rs`.

1. Обоим крейтам — `hds-platform = { path = "../hds-platform" }` в `[dependencies]`.
2. `hds-llama/src/resident.rs`: удалить `mod platform` (336–415) целиком. Публичный API модуля **не меняется**:
   `pub fn terminate(pid)` (170–172) — тело → `hds_platform::process::terminate(pid)`;
   `pub fn owner_pid(path)` (178–185) — внутренний вызов `platform::alive(pid)` → `hds_platform::process::pid_alive(pid)`.
   Публичной `alive` у модуля нет и заводить её **не нужно**.
3. `hds-index/src/watch.rs`: удалить `mod platform` (99–~150); `pub fn pid_alive(pid: u32) -> bool` (95–97) →
   `hds_platform::process::pid_alive(pid)`. Комментарий-обоснование (про `os.kill(0)` в Python) сохранить.

**Приёмка:** `cargo test -p hds-llama --test host_resident`; `cargo test -p hds-index`;
`git grep -n 'OpenProcess' -- crates` → только `hds-platform`.

### V2-6. `hds-ui` и `hds-cli` на платформу

**Файлы:** `crates/hds-ui/Cargo.toml`, `crates/hds-ui/src/lib.rs`,
`crates/hds-cli/Cargo.toml`, `crates/hds-cli/src/cmd/mcp_http.rs`.

1. Обоим — `hds-platform = { path = "../hds-platform" }`.
2. `hds-ui/src/lib.rs`: `process_alive` (403–422) → `hds_platform::process::pid_alive`;
   `terminate_process` (427–447) → `hds_platform::process::terminate`; обе `cfg`-версии `process_alive` удаляются.
   `resident_owner_pid` (читает pid-файл) — не трогать.
3. `hds-cli/src/cmd/mcp_http.rs`: `pid_alive` (176–196) → `hds_platform::process::pid_alive`;
   `kill_pid` (222–237) → `hds_platform::process::terminate`. **Не трогать** `pid_image_name` (130–162) и
   `pid_is_ours` (164–174) — защита от переиспользованного PID.

**Приёмка:** `cargo test -p hds-cli --test mcp_http_pid` (чужой PID не убит); `cargo test -p hds-ui`;
`cargo check -p hds-cli --no-default-features --features server,anonymize`;
`git grep -n -E 'tasklist|taskkill' -- crates` → только `hds-platform` и `mcp_http.rs::pid_image_name`.


### V2-7. `system_state_dir` → `hds-platform::paths`

**Файлы:** `crates/hds-platform/src/paths.rs` (создать), `crates/hds-platform/src/lib.rs` (модуль уже объявлен в
V2-4), `crates/hds-core/src/config/mod.rs`, `crates/hds-core/Cargo.toml`, `crates/hds-llama/src/host/mod.rs`.

`paths.rs` — перенести **дословно** из `hds-core/src/config/mod.rs:215-241` (константа + функция с тремя
`cfg`-ветками). Зависимостей нет, только `std`:

```rust
//! Системный каталог состояния для server-профиля (`PLAN_M2_SERVER_PROFILE.md` §3.2).

use std::path::PathBuf;

/// Имя системного каталога состояния.
pub const STATE_DIR_NAME: &str = "hermes-disk-search";

/// Windows — `%ProgramData%\hermes-disk-search`, macOS — `/Library/Application Support/…`,
/// прочие — `None` (desktop-поведение).
pub fn system_state_dir() -> Option<PathBuf> {
    // тело без изменений (STD-пути из hds-core::config)
}
```

В `hds-core/src/config/mod.rs` — тела заменяются обёртками, публичный путь
`hds_core::config::{system_state_dir, STATE_DIR_NAME}` не меняется:

```rust
pub use hds_platform::paths::STATE_DIR_NAME;

/// Системный каталог состояния server-профиля (единая реализация — `hds-platform`).
pub fn system_state_dir() -> Option<PathBuf> {
    hds_platform::paths::system_state_dir()
}
```

В `hds-llama/src/host/mod.rs` — та же обёртка `pub fn system_state_dir()`, **без** зависимости от `hds-core`.

**Приёмка:** `cargo test -p hds-ui --test state_dir_parity` (дубликаты совпадают);
`cargo test -p hds-core config`; `git grep -n 'ProgramData' -- crates` → только `hds-platform`.

### V2-8. `models_roots` из `hds_diarize`

**Файл:** `crates/hds-llama/src/host/roles.rs` (единственный).

Удалить тело локальной `pub(super) fn models_roots()` (523–540) вместе с её doc-комментарием и заменить обёрткой,
чтобы не трогать места вызова (`roles.rs:546,583` и др.):

```rust
/// R3.4/W5: порядок каталогов моделей один на весь проект — `hds_diarize::models_roots`
/// (там же, где поиск модели Nemotron-3: `hds check` и `llm_host` не расходятся).
pub(super) fn models_roots() -> Vec<PathBuf> {
    hds_diarize::models_roots()
}
```

`hds-llama/Cargo.toml` менять не нужно: `hds-diarize` там уже есть.

**Приёмка:** `cargo test -p hds-llama`; `git grep -n 'fn models_roots' -- crates` → только `hds-diarize`;
`git grep -n 'OpenResearchTools' -- crates/hds-llama` → пусто.

---

## 5. Приёмка фазы A целиком

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-platform -p hds-core -p hds-diarize -p hds-index -p hds-llama -p hds-mcp -p hds-ui -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo test -p hds-ui --no-default-features --features server --test server_routes
```

Структурные критерии (каждый — `git grep`/`cargo tree`, ожидаемый результат в комментарии):

```powershell
cargo tree -p hds-platform -e normal --prefix none     # пусто: зависимостей нет
git grep -n 'OpenProcess' -- crates                    # только hds-platform
git grep -n -E 'tasklist|taskkill' -- crates           # hds-platform (+ mcp_http::pid_image_name)
git grep -n 'fn models_roots' -- crates                # только hds-diarize
git grep -n 'fn system_state_dir' -- crates            # hds-platform + 2 обёртки (core, llama)
git grep -n 'fn project_filter' -- crates              # только hds-core
git grep -n 'civil_from_days' -- crates                # пусто
```

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| `hds-platform` тянет `hds-core` (или наоборот) | цикл в `cargo metadata` / ошибка сборки | крейт остаётся без зависимостей: `paths.rs` — только `std` |
| Реэкспорт в `hds-mcp` ломает тесты `auth_gating` | ошибка `unresolved import` | оставить именно `pub use hds_core::access::project_filter;` **вместо** функции, doc-комментарий — над ним |
| `clippy -D warnings` ругается на `dead_code` обёрток в `resident`/`watch` | предупреждение `dead_code` | не удалять: это публичный API крейтов (`host/mod.rs`, `cmd/db_move.rs`, `diag/transcribe.rs`); проверить `cargo check -p hds-llama --all-targets` и `-p hds-index --all-targets` |
| Серверный профиль перестал собираться | `cargo check ... server,anonymize` красный | откатить шаг: фаза A не меняет фичи и `cfg` |
| Поведение `hds mcp-http stop` изменилось | `mcp_http_pid` зелёный, но ручной `stop` ведёт себя иначе | `OpenProcess` строже `tasklist` (нет ложных совпадений PID в чужих полях `tasklist`) — это исправление; зафиксировать в сообщении коммита |

---

## 7. Чего в фазе A делать нельзя

* Менять компоновку файлов `hds-ui` (перенос функций в модули — фаза D), трогать `route_full` и `load()`
  в обработчиках.
* Трогать зависимости `hds-search` (фаза C), бинари `hds-llama` (фаза E), `agent_*`/`agent_sync` (фаза F),
  `sidecar/*` (фаза G).
* Вводить новые внешние crates (в `Cargo.lock` не должно появиться ни одной новой записи; допустимы только
  `path`-записи workspace-крейтов).
* Править `ARCHITECTURE_REFACTOR_PLAN.md` (v1), `PLAN_*.md`, `PROJECT_MAP.md`.
* Ослаблять `#![forbid(unsafe_code)]` в `hds-ui`/`hds-mcp`/`hds-clip`.

`git grep -n 'civil_from_days' -- crates` → пусто.
