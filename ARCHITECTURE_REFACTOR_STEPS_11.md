# Отчёт: шаг 11 — разрезание `hds-llama::host` (4299 LOC)

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 11», §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–11 выполнены и проверены; шаги 12–15 не начинались
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_10.md`](ARCHITECTURE_REFACTOR_STEPS_10.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| `hds-llama::host` (4300 LOC) → `host/{mod,lifecycle,roles,facade}.rs` | `git mv host.rs host/mod.rs`, затем механический перенос: старт/стоп/`Drop` → `lifecycle.rs`, роли и VRAM → `roles.rs`, реализация `Backend` и `/internal/*` → `facade.rs`; в `mod.rs` — `Host`/`HostConfig`/`LocalStatus`, утилиты и тесты | `cargo test -p hds-llama host` | ✅ **13 passed, 0 failed** (`test_exit=0`); публичный API и тексты не изменились |

Метрика §4 «God objects (>1500 LOC)»: `host` был **4299** строк в одном файле,
теперь максимум — `host/roles.rs` **1439**.

---

## 2. Что сделано

### 2.1 Карта файлов

| Файл | Строк | Что внутри |
|---|---|---|
| `host/roles.rs` | **1439** | `ClusterShared` (шлюз к кластеру), бюджеты (`OBSERVE_BUDGET`, `SLOW_CALL_MS`, `LOAD_STEP_BUDGET`, `DISPATCH_BUDGET`, `ARBITER_BUDGET`), `ClusterBackend` + его role-методы (`ensure_loaded`, `prepare`, `uses`, `pick_chat_role`, `free_for_role`, `whisper_idle_evict`, `spawn_arbiter`, `arbiter_tick`), `role_needs`, `instance_uses`, модели ролей (whisper/диаризация), `pick_replica`, `names_match`, `bind_device_probes` |
| `host/mod.rs` | **1143** | `Host` + аксессоры, `HostConfig`, `LocalStatusArgs`/`LocalStatus` + `local_status`, утилиты путей (`repo_root`, `system_state_dir`, `resident_data_root`, `absolutize`, `clean_path`), порты (`port_roles`, `client_ports`), `dig*`, `upstream_map`, `cards_lines`, `layout_line`, `describe_upstream`, `write_json_file`, `whisper_device_tests` |
| `host/facade.rs` | **1065** | `impl Backend for ClusterBackend` (chat/embeddings/rerank/props/upstream), внутренний API `/internal/*` (status, devices, load, unload, stop, transcribe, anon), диаризация в фасаде (`pick_diar_backend`, `resolved_diar_backend`, `run_nemotron`, `transcribe_nemotron3`), `effective_mode` |
| `host/lifecycle.rs` | **776** | `Host::start` (лог → pid → движок → инстансы → фасад), `Host::stop`, `Host::wait`, `impl Drop for Host`, `apply_ngl_override` |

Удалённые файлы/дубликаты: `host.rs` исчез (`git mv` → `host/mod.rs`), временных
файлов не осталось.

### 2.2 Как переносилось

Файл почти сгруппирован по ответственности, но не полностью: `struct Host` и
`HostConfig` стоят в середине, `check`-методы фасада разбросаны по трём
`impl`-блокам. Границы определялись скриптом по элементам верхнего уровня
(с балансом скобок), карта сверена валидатором: **4299 строк, покрытие полное,
"висячих" doc-комментариев нет** (единственный пропуск — строка 1182, закрывающая
`}` функции `pick_replica`, — добавлен в диапазон).

Видимость:

* `struct ClusterBackend` — все поля стали `pub(super)`: их читают методы
  `impl Backend` в `facade.rs` (соседний модуль, а не потомок `roles`);
* приватные методы `impl ClusterBackend` и приватные функции `roles.rs` —
  `pub(super)` (их зовут `facade`/`lifecycle`/тесты);
* `WhisperCell` — tuple-структура, поле открыто `pub(super)` (создаётся в `facade`);
* в `impl Drop for TranscribeGuard`/`for Host` видимость **не** добавлялась
  (в trait-impl квалификаторы запрещены);
* `internal_status` — метод трейта `Backend`: `Host::status` зовёт его, поэтому в
  `mod.rs` добавлен `use crate::facade::Backend`.

Локальный модуль `mod facade` затеняет `crate::facade` в `mod.rs` — единственное

---

## 3. Что сохранено дословно (контракт)

* **Публичный API** `hds_llama::host::…` — реэкспорт из модулей: `Host`,
  `HostConfig`, `LocalStatus`, `LocalStatusArgs`, `local_status`, `ClusterShared`,
  `ClusterBackend`, `pick_replica`, `role_needs`, `instance_uses`, `names_match`,
  `bind_device_probes`, `repo_root`, `system_state_dir`, `resident_data_root`,
  `absolutize`, `clean_path`, `port_roles`, `client_ports`, `dig`, `dig_str`,
  `dig_i64`, `dig_f64`, `cards_lines`, `layout_line`, `write_json_file`,
  `OBSERVE_BUDGET`, `SLOW_CALL_MS`, `LOAD_STEP_BUDGET`, `DISPATCH_BUDGET`,
  `ARBITER_BUDGET`. Внешний тест `crates/hds-llama/tests/host_resident.rs`
  (`host::{port_roles, client_ports, repo_root, resident_data_root, role_needs,
  system_state_dir}`, `Host::start`) компилируется без правок;
* **`hds_llama::facade` не тронут** — HTTP-машина, `route`, `handle`, `serve`,
  `default_port` живут там же, где были;
* **порядок `Host::start`/`stop`** и тексты сообщений (лог, `cleanup`, ошибки
  конфига/движка) — перенесены как есть;
* **решения диспетчера** (`prepare`, `ensure_loaded`, `uses`, арбитр) — та же
  логика, те же бюджеты и тот же порядок;
* **тесты** `whisper_device_tests` — в `mod.rs` без правок логики; импорты
  приватных помощников (`whisper_device`, `pick_replica`, `strip_index_self_pause`,
  `pick_required`, `abandoned_request_guard`, `names_match`) идут из `roles`/
  `facade` под `#[cfg(test)]`.

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-llama host`** (критерий) | `test_exit=0`: **11** lib-тестов `host::whisper_device_tests::*` + **2** интеграционных (`host_config_defaults_point_to_project_data`, `host_off_mode_serves_status_without_engine`) — всего **13 passed**, 0 failed |
| `cargo test -p hds-llama --test host_resident` | `res_exit=0`: **14 passed**, 0 failed (pid-файл, лог, `/internal/*`, режимы, `Host::start`/`stop`) |
| `cargo test -p hds-llama --lib` | `lib_exit=0`: **82 passed**, 2 ignored |
| `cargo check -p hds-llama --all-targets` | 0 ошибок, 0 предупреждений |
| `cargo check --workspace` | `ws_exit=0` |
| `cargo clippy -p hds-llama --all-targets` | `clippy_exit=0`, замечаний нет |
| `cargo fmt --check -p hds-llama` | `fmt_exit=0` (после `cargo fmt -p hds-llama`; diff был только в новых `host/*.rs`) |

Живые прогоны с движком (`resident_smoke.ps1`, GPU) не выполнялись: шаг —
механический перенос, поведение проверено тестами без GPU.

---

## 5. Состояние git (после шага 11)

```
RM crates/hds-llama/src/host.rs -> crates/hds-llama/src/host/mod.rs
?? crates/hds-llama/src/host/facade.rs     (1065)
?? crates/hds-llama/src/host/lifecycle.rs  (776)
?? crates/hds-llama/src/host/roles.rs      (1439)
?? ARCHITECTURE_REFACTOR_STEPS_11.md       (этот отчёт)
```

BOM в новых файлах нет, `PLACEHOLDER` не осталось, `host.rs` удалён. Ничего не
закоммичено.

---

## 6. Замечания на будущее (шаги 12–14)

1. **Режем `impl`-блоки по методам.** В `host` три `impl Host` и три
   `impl ClusterBackend`, а `impl Backend for ClusterBackend` вообще нельзя
   разрывать по одному методу в разные файлы — резать нужно целыми блоками или
   группами методов с повторным `impl X { … }`. Скрипт разбора по балансу
   скобок из шага 10 сработал, но границы проверять обязательно (нашлась одна
   «потерянная» `}`).
2. **Поля структур для соседних модулей.** `pub(super)` нужен и полям
   (`ClusterBackend`), и tuple-полям (`WhisperCell`) — иначе сосед не соберёт
   литерал структуры.
3. **Trait-impl — без квалификаторов видимости.** Массовая замена `^    fn` →
   `pub(super) fn` ломает `impl Drop`/`impl Backend` (E0449): после скрипта
   такие блоки надо просматривать руками.
4. **Затенение имён.** Локальный `mod facade` перекрывает `crate::facade`:
   обращения к внешнему модулю из `mod.rs` требуют полного пути.
5. **Импорты в подмодулях.** `use super::*` в подмодулях невозможен, если
   `mod.rs` реэкспортирует их же имена (E0255) — только явные списки; полный
   набор импортов + чистка по `unused` заняла 4 итерации `cargo check`.

---

## 7. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 12 | `hds-agent::results` (3107 LOC) → `results/{mod,decide,backup,journal}.rs` | `cargo test -p hds-agent results` |
| 13 | `hds-agent::mirror` (3025 LOC) → `mirror/{mod,forward,reverse,registry}.rs` | `cargo test -p hds-agent mirror` |

место, где это важно: `facade::default_port` заменён на `crate::facade::default_port`.
