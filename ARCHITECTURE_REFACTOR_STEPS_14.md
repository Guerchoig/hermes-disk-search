# Отчёт: шаг 14 — разрезание `hds-llama::config` (1827 LOC)

> **Дата:** 2026-12-03
> **Источник:** [`ARCHITECTURE_REFACTOR_PLAN.md`](ARCHITECTURE_REFACTOR_PLAN.md) §3 «Шаг 14», §4 (метрика)
> **Ветка:** `agent-privacy-zone` (правки не закоммичены)
> **Состояние:** шаги 1–14 выполнены и проверены; шаг 15 (sidecar pooling) не начат
> **Предыдущий отчёт:** [`ARCHITECTURE_REFACTOR_STEPS_13.md`](ARCHITECTURE_REFACTOR_STEPS_13.md)

---

## 1. Сводка

| Цель плана | Что сделано | Критерий плана | Результат |
|---|---|---|---|
| `hds-llama::config` (1828 LOC) → `config/{mod,chat,roles,gpu,whisper}.rs` | `git mv config.rs config/mod.rs`, затем перенос по секциям конфига: `gpu.*` → `gpu.rs`, роли и `extra_args` → `roles.rs`, режим и чат-специфика → `chat.rs`, транскрибация → `whisper.rs`; в `mod.rs` — имена ролей, `LlmHostConfig`, чтение YAML, `build` и тесты | `cargo test -p hds-llama config` | ✅ **21 lib + 5 интеграционных = 26 passed, 0 failed** (`EXIT=0`); базовая линия до правок — те же 26; публичный API и тексты предупреждений не изменились |

Было **1827** строк в одном файле. Стало: `gpu.rs` **572**, `roles.rs` **432**,
`mod.rs` **840** (из них **590** — тесты `config::tests`, прод ≈ 250),
`chat.rs` **70**, `whisper.rs` **42**. Ни одного файла > 1500 строк — метрика §4
выполняется без оговорок.

---

## 2. Что сделано

### 2.1 Карта файлов

| Файл | Строк | Что внутри |
|---|---|---|
| `config/gpu.rs` | **572** | `GpuPolicy` (+`as_str`/`parse`), `GpuDeviceAssignment`, `GpuPreset` (+`parse`/`as_str`/`required_vendor`/`autodetect`/`layout`), `AccelFacts` (+`from_devices`/`unique_vendors`), `GpuConfig` + `Default` (приоритеты chat 100 / transcribe 60 / embedding 40 / rerank 30 / whisper 20) + `effective_free_mib`, `priority_of`, `role_assignments`, `effective_layout`, `preset_note`, `budget_note`; `parse_gpu(root, warnings)` — разбор всей секции `gpu.*` |
| `config/roles.rs` | **432** | `RoleConfig`; `role_defaults` (порт/контекст/`extra_args` по базовой роли, whisper — через [`whisper`]); `build_role` (`llm.<role>.*` поверх `llm_server.<role>.*`: модель, порт, `n_ctx = parallel * ctx_per_slot`, retention, `grace_seconds`, `model_kind`, батчи/потоки, KV-кэш, карта, `notes`); `config_role_names` (базовые роли + явные реплики, реплики индексных ролей — ошибка §3.5); `check_unique_ports`; `ExtraArgs`, `parse_kv_type`, `parse_extra_args` |
| `config/chat.rs` | **70** | `Mode` (+`as_str`/`parse`); `parallel(root)` — слоты чата (M4 §3.1: дефолт по профилю, явное `llm_server.parallel` сильнее); `remote(root)` — `chat.provider: remote` (M5 §3.2) |
| `config/whisper.rs` | **42** | `TRANSCRIBE_ROLE`; `python_engine(root)` — P6.3 (`transcribe.engine: python`); `defaults()` — умолчания whisper-роли (порт 0); `model_path(root)` — legacy `index.whisper_model_path` |
| `config/mod.rs` | **840** | `ROLES`, `SINGLE_INSTANCE_ROLES`, `numbered_base`, `role_base`, `replica_index`, `is_replica`, `single_instance_violation`; `LlmHostConfig` (+`role`/`replicas_of`/`contract_note`); `load`, `dig`, `dig_str`/`dig_i64`/`dig_bool`; `build`; реэкспорты; `tests` (590) |

### 2.2 Как переносилось

1. **Разбор по элементам верхнего уровня** (тот же скрипт, что в шагах 10–13):
   38 элементов, карта «имя → файл», покрытие — `GAPS: 0`.
2. **Пять извлечений из тел функций** (диапазоны проверялись по якорям, копирование
   построчное через `[IO.File]::WriteAllLines` + `UTF8Encoding($false)`):
   `build` → `gpu::parse_gpu` (весь блок `gpu.*`, 125 строк дословно) и
   `chat::parallel`/`chat::remote`; `config_role_names` → `whisper::python_engine`;
   `role_defaults` → `whisper::defaults`; `build_role` → `whisper::model_path`.
   Оригинальные комментарии перенесены вместе с кодом (проверено построчной
   сверкой), вызовы в `build`/`roles.rs` заменены на `gpu::`/`chat::`/`whisper::`.

Валидация переноса:

* **покрытие** — `GAPS: 0` (шапка `use` и обёртки генерируются заново);
* **посимвольная сверка** исходника и суммы пяти файлов: ни по одному символу
  нет уменьшения, кроме намеренных правок (список ниже);
* **построчная сверка** — «не нашлось» ровно **15** строк, и все они объяснимы:

| Что | Было → стало |
|---|---|
| видимость для соседних модулей | `fn build_role(` / `fn config_role_names(` / `fn check_unique_ports(` / `fn dig_str|dig_i64|dig_bool(` → `pub(super) fn …` |
| вызовы из `build` | `config_role_names(…)`, `build_role(…)`, `check_unique_ports(…)` → `roles::…` |
| умолчания whisper | `_ => (0, 0, ""),` → `_ => whisper::defaults(),` |
| вынесенные функции (выражение вместо `let`) | `let parallel = dig_i64(…);` → `dig_i64(…).max(1) as i32`; `let chat_remote = dig_str(…);` → `dig_str(…)`; `let python_transcribe = dig(…);` → `whisper::python_engine(root)` (три `;` и два `.unwrap_or(false);`) |

Публичный API сохранён реэкспортом из `mod.rs`:
`Mode`, `AccelFacts`, `GpuConfig`, `GpuDeviceAssignment`, `GpuPolicy`, `GpuPreset`,
`parse_extra_args`, `parse_kv_type`, `ExtraArgs`, `RoleConfig`, `TRANSCRIBE_ROLE`;
`LlmHostConfig`, `load`, `dig`, `build`, `ROLES`, `role_base`, `replica_index`,
`is_replica`, `single_instance_violation` остались в `mod.rs`.
`lib.rs: pub use config::{GpuConfig, GpuPolicy, LlmHostConfig, Mode, RoleConfig};`

---

## 3. Что сохранено дословно (контракт)

* **Публичный API** `hds_llama::config::…` и реэкспорт в `lib.rs` — те же имена,
  `lib.rs` не менялся;
  внутренние потребители (`host/{mod,lifecycle,roles,facade}.rs`, `registry.rs`,
  `status.rs`, `dispatch.rs`, `bin/*`) компилируются без правок;
* **тексты предупреждений и ошибок** — не менялись (их печатают `hdsw check`,
  `llm_host_plan`, `Host::start`): `gpu.devices[i]: неизвестная роль «…»`,
  `gpu.preset: неизвестное значение «…»`, `gpu.vram_source: engine — цифры
  list_devices недостоверны (R29)`, `роль «…»: «…» существует ровно в одном
  экземпляре на машину (§3.5)`, `порт N занят двумя ролями: …`, `конфиг нарушает
  правила раскладки ролей (§3.5) — N ошибка(и)`;
* **дефолты**: `device_index = 1`, `reserve_mb = 1024`, `evict_idle_sec = 600`,
  `policy = query_priority`, `pause_index_on_query = true`, `vram_source = nvml`,
  `abandoned_request_sec = 900`, приоритеты вытеснения, `retention` по профилю,
  порты 8010/8011/8012 (реплика чата — `8010+N`), `n_ctx = parallel *
  ctx_per_slot`, `grace_seconds = 300`, `start_timeout = 300`, слоты 5/1 по профилю;
* **порядок разбора** `build`: `gpu.*` → слоты → `chat.provider` → роли →
  проверка портов — сохранён (важен порядок строк в `warnings`/`errors`);
* **ключи конфига**: `parse_gpu` читает ровно те же `gpu.*`-ключи, а `build_role`
  — те же `llm.<role>.*` / `llm_server.<role>.*` / `index.whisper_model_path`
  (парсинг `config.example.yaml`, шаг 7, — контракт: он не менялся);
* **тесты** (590 строк) — перенесены в `mod.rs` без изменения логики; добавлен
  только импорт `use crate::ffi::{model_kind, retention};` под `#[cfg(test)]`
  (раньше приходил из общей шапки файла).

---

## 4. Проверки (фактические прогоны)

| Команда | Результат |
|---|---|
| **`cargo test -p hds-llama config`** (критерий) | `TEST_EXIT=0`: **21 lib + 5 интеграционных = 26 passed**, 0 failed (перепроверено после `cargo fmt`) |
| — базовая линия **до** правок | те же 26 passed, `EXIT=0` |
| `cargo test -p hds-llama --lib` | `LIB_EXIT=0`: **82 passed**, 2 ignored (как в HANDOFF §8) |
| `cargo test -p hds-llama --test host_resident --test registry_plan --test arbiter --test anon_lease --test status_report` | `INT_EXIT=0`: 14 + 14 + 27 + 5 + 2 passed (публичный API конфига в живых сценариях) |
| `cargo check -p hds-llama --all-targets` | 0 ошибок, 0 предупреждений |
| `cargo check --workspace` | `WS_EXIT=0` |
| `cargo clippy -p hds-llama --all-targets` | `CLIP_EXIT=0`, замечаний нет |
| `cargo fmt --check -p hds-llama` | `FMT_EXIT=0` (до форматирования diff был только в `config/{chat,mod,whisper}.rs`) |

Живые прогоны с движком (GPU, `resident_smoke.ps1`) не выполнялись: шаг —
механический перенос разбора конфига, поведение покрыто юнит- и
интеграционными тестами.


---

## 5. Состояние git (после шага 14)

```
RM crates/hds-llama/src/config.rs -> crates/hds-llama/src/config/mod.rs   (840)
?? crates/hds-llama/src/config/chat.rs                                    (70)
?? crates/hds-llama/src/config/gpu.rs                                     (572)
?? crates/hds-llama/src/config/roles.rs                                   (432)
?? crates/hds-llama/src/config/whisper.rs                                 (42)
?? ARCHITECTURE_REFACTOR_STEPS_14.md                                      (этот отчёт)
```

Остальное рабочее дерево — из шагов 1–13. Ничего не закоммичено; боевые
`PLAN_*.md`, `RELEASE_NOTES_*`, `*_HANDOFF*.md` не тронуты, `host/*` шага 11 —
без правок (`cargo fmt` их не задел).

---

## 6. Решение по неоднозначности HANDOFF §7 (`ChatConfig`)

В плане для `chat.rs` назван `ChatConfig`, которого в коде **нет**. Из двух
вариантов, разрешённых HANDOFF, выбран второй — с настоящим содержимым в каждом
модуле, а не «чат = вся общая сборка»:

* `chat.rs` получил `Mode` + **две вынесенные из `build` чат-специфики**
  (`parallel` — слоты, `remote` — `chat.provider`), то есть именно то, что план
  называет «разбор `llm.chat.*`»: обе настройки читаются из чат-секции;
* `whisper.rs` (в плане без инструкций) получил транскрибацию: псевдо-роль
  `TRANSCRIBE_ROLE`, `python_engine` (P6.3), `defaults` (порт 0) и `model_path`;
* `roles.rs` — всё про параметры ролей (включая дефолты и `extra_args`);
  `gpu.rs` — вся секция `gpu.*` целиком (разбор вынесен из `build` одной
  функцией `parse_gpu`).

Плюсы: `build` стал читаемым (≈ 100 строк вместо 185), каждая секция конфига
разбирается в своём модуле, `parse_gpu` можно тестировать отдельно.
Минус: пять мелких извлечений вместо чистого копирования — все перечислены в
§2.2 и покрыты существующими тестами
(`gpu_devices_layout_parsed_with_warnings`, `parallel_defaults_by_profile`,
`python_engine_drops_whisper_role`, `role_device_key_parsed`,
`gpu_preset_layout_and_override`, `retention_defaults_by_profile`).

---

## 7. Замечания на будущее (шаг 15)

1. **Якоря по номерам строк брать из исходника, а не из уже разрезанного
   файла.** Первая попытка выноса `parse_gpu` упала именно так (номера были из
   `mod.rs`, а резался `orig14.rs`); теперь скрипт проверяет якоря и падает
   **до** записи файла.
2. **`cargo fmt` после склейки обязателен**: `pub(super) fn config_role_names(`
   пришлось разложить по строкам, иначе `fmt --check` красный.
3. **`clippy` ловит `let_and_return`**: при выносе кода в функцию нельзя
   оставлять `let x = …; x` — `parallel`/`remote`/`python_engine` возвращают
   выражение напрямую (поведение то же).
4. **Оригинальные комментарии — часть кода при переносе.** Первая версия
   `chat.rs`/`whisper.rs` заменила их своими формулировками, и построчная сверка
   показала 10 «потерянных» строк; вернул дословно — эти комментарии объясняют
   ключи и решения, их читают при разборе инцидентов.
5. **Шаг 15 (sidecar pooling)** — единственный шаг плана, который **добавляет
   функциональность**, а не режет файл: критерий `cargo test -p hds-app`;
   обязательно сохранить `AppContext: Send + Sync`, общий пул для
   `with_filter`, idle-timeout воркера и 15 тестов `hds-app` (HANDOFF §7).

---

## 8. Что дальше

| Шаг | Содержание | Критерий |
|---|---|---|
| 15 | sidecar pooling: `crates/hds-app/src/sidecar_pool.rs` + правка `context.rs` | `cargo test -p hds-app` |

После шага 15 план §3 закрыт целиком; дальше — только бэклог
([`ARCHITECTURE_REFACTOR_BACKLOG.md`](ARCHITECTURE_REFACTOR_BACKLOG.md), `B-1`…`B-5`).
