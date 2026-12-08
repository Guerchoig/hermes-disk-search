# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза E: `hds-llama`, конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза E (V2-26…V2-29).
> База: `HEAD 44008248` (после фаз A–D и контроля фазы D, [`…_PHASE_D.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md) §9).
> Все факты ниже **проверены на этой машине** (чтение кода, `cargo metadata`, `cargo check` пробного крейта,
> запуск бинарей, `Select-String`). Номера строк — на `44008248`; функцию искать по имени.
> Автор — архитектор. Исполнитель идёт по §4 пошагово, расхождения с кодом фиксирует в §9 (по образцу фазы D).

---

## 0. Что принято из фазы D и как это влияет на фазу E

| Итог фазы D | Что значит для E |
|---|---|
| `hds-ui` берёт `hds_llama` только в `llm_host.rs` и `chat_model.rs` | Библиотечный API `hds-llama`, который использует UI (`runtime`, `gguf`, `config`), **не трогаем**: E меняет состав **бинарей** и внутренности `facade`, не фасад крейта |
| Полный `cargo test --workspace --no-fail-fast`: 1074 passed / 0 failed / 14 ignored | **Эталон** для E: число passed не падает; для `hds-llama` — **170 passed / 2 ignored** (lib 82 + 88 в `tests/`) |
| Приём фазы D: сначала страховочный тест (D0), потом переносы | В E то же: **E0** — пин путей `hds_llama::facade::*` перед разрезанием |
| Контроль нашёл `HTTP/1.1 403 OK` в `hds_core::http_server` | Фасад `hds-llama` пишет ответы **своим** `hds-llama/src/http.rs` (`Response::reason`) — его не смешивать с `hds-core` и не менять (PLAN_V2 §4) |

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| **E0** (страховка `facade`) | **обязателен перед V2-28** | `facade.rs` — 1520 строк, **ни одного `#[test]` внутри**; пути держат только `tests/facade_core.rs` (13 тестов) и `facade_http.rs` (5). Пин-тест из 29 публичных имён (все `pub` в `facade.rs`) собран и прошёл на текущем коде |
| V2-26 (пробы → `hds-llama-tools`) | **выполнимо, объём шире плана** | В `hds-llama` **15** бинарей, не 14: в `Cargo.toml` объявлено 12 `[[bin]]`, ещё **3** (`a7_multiinstance_probe`, `asr_lang_probe`, `diar_probe`) подхватывает автообнаружение. Бинари берут только `hds_llama::…`, `serde`, `serde_json`, `directories`, `hds_diarize` (последний — только `asr_lang_probe`). Пробный крейт с этими зависимостями собрал 13 бинарей (12 переносимых + `llm_host_facade`) **без единой правки кода** (`cargo check --bins`, exit 0) |
| V2-27 (`llm_host_*`) | **выполнимо, решение другое, чем в плане** | План: «`facade/plan/dispatch` — в tools, `status` — удалить, ссылок нет». Факт: ссылки **есть** (`tools/parity/facade_smoke.ps1`, `spike7_diarization.py`, документация); `llm_host_facade` — **дубль** `llm_host run`; `llm_host_status` — дубль **почти**: у `llm_host status --local` нет флага `--nvml-index` |
| V2-28 (`facade/` часть 1) | **выполнимо, границы плана неточны** | `Usage` (стр. 757–777) план относит к `prompt`, а нужен он в `response`; приватных функций, вызываемых между секциями, нет, кроме `unix_now`. Реэкспорт `pub use route::*` из `facade/mod.rs` проверен на пробном крейте |
| V2-29 (`facade/` часть 2) | **выполнимо, `unix_now` не в `backend`** | План кладёт `unix_now` (1031–1036) в `backend.rs`; на деле её зовут `response` (4 раза) и `server` (1 раз). Её копия `resident::unix_now` имеет идентичное тело → дубль убираем |

**Блокирующих препятствий нет.** Порядок: E0 → V2-26 → V2-27 → V2-28 → V2-29.

Объём: `crates/hds-llama/src/bin` 15 файлов → **1** (`llm_host.rs`); `facade.rs` 1520 строк → 6 модулей + `mod.rs` ≤ 60.

---

## 2. Расхождения плана V2 с кодом и принятые решения

1. **Бинарей 15, а не 14, и три из них не объявлены.** Удаление `[[bin]]` из `hds-llama/Cargo.toml` оставит
   `a7_multiinstance_probe`, `asr_lang_probe`, `diar_probe` в `cargo build -p hds-llama` (автообнаружение
   `src/bin/*.rs`). Поэтому перенос — **`git mv` файлов**, а не правка манифеста. Критерий: в
   `crates/hds-llama/src/bin` остаётся **1** файл.
2. **В `hds-llama-tools` — 12 бинарей, не 14.** 10 проб (`a1_device_probe`, `a3_instance_probe`,
   `a7_multiinstance_probe`, `asr_lang_probe`, `audio_probe`, `chat_probe`, `diar_probe`, `gguf_dump`, `kv_probe`,
   `vram_budget`) + `llm_host_plan` + `llm_host_dispatch`. `llm_host_facade` и `llm_host_status` удаляются (п. 3–5).
3. **`llm_host_facade` — удалить, не переносить.** Он делает `Host::start → wait → stop` и пишет JSON — это и есть
   `llm_host run --hold N --json F`. Различаются умолчания: у бинаря резидентность (pid + лог) выключена, у
   `llm_host run` включена — снимается `--no-residency --no-log`. Из 16 флагов бинаря в `llm_host` есть 14; нет
   `--residency` (не нужен: это умолчание `llm_host run`) и `--no-internal` (п. 4).
4. **Дефект, который закрывает V2-27: `--no-internal` объявлен, но не работает.** Строка справки `llm_host`
   (`bin/llm_host.rs:66`) содержит `[--no-internal]`, а разбор аргументов его **не знает** — проверено запуском:
   `llm_host status --local --no-internal` → `exit 2: неизвестный аргумент: --no-internal`. Поле
   `HostConfig.internal` существует, бинарь `llm_host_facade` его выставляет (`host.internal = false`).
   Решение: в `llm_host` добавить `"--no-internal" => host.internal = false` — справка станет правдой, и
   исчезает последнее функциональное отличие от `llm_host_facade`. Умолчание (`internal: true`) не меняется.
5. **`llm_host_status` — удалить, предварительно добавив `--nvml-index N` в `llm_host`.** Сверка на этой
   машине: `llm_host_status --no-engine` и `llm_host status --local --no-engine` дают **построчно одинаковый**
   вывод (23 строки на боевом конфиге, 19 на `{}`), код возврата 0 у обоих, `Compare-Object` пуст. Единственное
   отличие — флаг `--nvml-index`: у бинаря есть (`llm_host_status.rs:47`), у `llm_host` нет, хотя
   `HostConfig.nvml_index` уже существует и используется (`host/mod.rs:220`, `lifecycle.rs:192`). Дописывается
   разбор флага (4 строки, по образцу `--baseline-used-mib`) и строка в `usage()`.
6. **Живые ссылки на переезжающие бинари — обновить** (в тех же коммитах, что и перенос):

   | Файл | Что |
   |---|---|
   | `tools/parity/facade_smoke.ps1:3,31–32` | `… --bin llm_host_facade -- --port-base … --ngl 0 --hold … --json …` → `… --bin llm_host -- run --no-residency --no-log --port-base … --ngl 0 --hold … --json …` (смоук читает только порты и HTTP, JSON не разбирает) |
   | `tools/parity/spike7_diarization.py:16,92–93,100` | сборка `-p hds-llama … --bin diar_probe` → `-p hds-llama-tools`; путь `target\release\diar_probe.exe` **не меняется** (общий `target/`) |
   | `tools/parity/README.md:11,137–150` | 10 команд `cargo run -p hds-llama … --bin <проба>` → `-p hds-llama-tools` |
   | `engine-patch/README.md:148,163`, `tools/parity/SPIKES.md:354` | `diar_probe`, `kv_probe` |
   | `installers/fetch_whisper_model.ps1:7` | комментарий-путь `crates/hds-llama/src/bin/audio_probe.rs` |
   | doc-комментарии `hds-llama/src` (**21** место) | `bin/chat_probe`, `bin/gguf_dump`, `llm_host_status`, `llm_host_facade`… (список — V2-27 п. 6) |

   Исторические записи **не правятся**: `tools/parity/W2_REPORT.md` (65 упоминаний), `W3/W4_REPORT.md`, `M6_*`,
   `PLAN_*`, `STATUS.md`. `PROJECT_MAP.md` (21 упоминание) пересобирается `tools/gen_project_map.ps1` в V2-38.
   Корневой `README.md` проб **не упоминает** (проверено), его мастер-разметка (`docs:server`/`docs:client`)
   фазой E не затрагивается.
7. **Релизный состав не меняется.** `cargo build --release -p hds-llama` (`rust.yml:154`,
   `build_rust_release.ps1:61,65`, `build_rust_release_macos.sh:20`) теперь собирает **один** `llm_host` — команды
   **не правятся**; в поставке по-прежнему `hds.exe`, `hds_mcp.exe`, `llm_host.exe` (`build_rust_release.ps1:78`).
   `hds-llama-tools` в релизные команды не добавляется.

8. **`hds-llama-tools` — член workspace, не `exclude`.** Пробы должны попадать под `fmt`, `clippy -D warnings` и
   `cargo check --workspace --all-targets`, иначе они гниют (как `tools/parity/spikes`). Цена: в `Cargo.lock`
   появляется один блок `[[package]] name = "hds-llama-tools"`; внешних зависимостей **не добавляется** (все —
   из `[workspace.dependencies]`).
9. **Зависимости `hds-llama` не меняются.** `serde`, `directories`, `hds-diarize` нужны и библиотеке
   (`cluster.rs`, `engine_dir.rs`, `diar.rs`, `asr_filter.rs`), из манифеста их убирать нельзя.
10. **`CARGO_MANIFEST_DIR/../..` в пробах остаётся верным:** `crates/hds-llama-tools` — на том же уровне
    вложенности, что `crates/hds-llama` (9 бинарей строят корень репозитория этим приёмом, правки путей не нужны).
11. **`unix_now` — одна.** Копия `facade::unix_now` удаляется, `response.rs` зовёт `crate::resident::unix_now`
    (тело идентично: `SystemTime::now().duration_since(UNIX_EPOCH).map(as_secs).unwrap_or(0)`, `u64`).
12. **Видимость внутри `facade/`.** Приватных функций, вызываемых из соседней секции, нет (проверено скриптом
    по телам функций: кросс-секционный вызов — только `unix_now`). Поэтому `pub(super)` не нужен нигде. Упоминание
    `ServerConfig` в `route.rs` (стр. 99) — комментарий, на код не влияет.
13. **Тесты `hds-llama`:** внутри `facade.rs` их нет; перенос не затрагивает ни одного `#[test]`. 88
    интеграционных тестов (`tests/`) обращаются к `hds_llama::facade::{…}` только по путям верхнего уровня —
    реэкспорт их сохраняет. Бинари тестов не содержат (`running 0 tests` у всех 15).

---

## 3. Порядок и коммиты

```text
test(llama):     E0 — пин публичных путей hds_llama::facade::*
refactor(llama): V2-26 — пробы -> крейт hds-llama-tools (git mv 12 бинарей, ссылки)
refactor(llama): V2-27 — llm_host: --nvml-index, --no-internal; удалить llm_host_status и llm_host_facade
refactor(llama): V2-28 — facade/: route, thinking, prompt
refactor(llama): V2-29 — facade/: response, backend, server; mod.rs <= 60
```

Жёстко: **E0 → V2-28** (страховка раньше разреза); **V2-26 → V2-27** (V2-27 переносит `llm_host_plan` и
`llm_host_dispatch` в уже созданный крейт); **V2-28 → V2-29** (общие `use super::…`). V2-26/27 и V2-28/29 по файлам
не пересекаются, но идут последовательно (один исполнитель, один `Cargo.lock`).

**БП на каждом шаге** — блок из §5.1 фазы D + `cargo test -p hds-llama` (**170 passed / 2 ignored**: lib 82 +
9 файлов `tests/` 88). `cargo fmt` + `clippy` — по workspace, т.к. шаги V2-26/27 меняют состав членов.

---

## 4. Шаги

### E0. Страховка: пин публичных путей `hds_llama::facade::*` (**сделан архитектором**, тест в репозитории)

**Файл:** `crates/hds-llama/tests/facade_paths.rs` (новый, код `src` не меняется).

**Зачем.** `facade.rs` режется на 6 модулей с `pub use`. Забытый реэкспорт одного имени ломает потребителей
избирательно: `tests/facade_core.rs`/`facade_http.rs` берут одни имена, `host/*.rs` и бинари — другие, а часть
(`PORTS`, `serve`, `split_reasoning`, `props_json`) не используется ни тестами, ни бинарями. Один файл с полным
списком даёт **одну** понятную ошибку компиляции вместо россыпи.

**Содержимое** (**29** публичных элементов — все `pub` в `facade.rs`; на `44008248` проверено — компилируется и проходит):

```rust
//! E0 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md`): публичные пути фасада.
//! Страховка разреза `facade.rs` (V2-28/29): падает на КОМПИЛЯЦИИ, если реэкспорт потерян.
#![allow(unused_imports)]

use hds_llama::facade::{
    build_chat_request, build_prompt, build_prompt_tools, chat_response_json,
    chat_response_json_tools, chat_sse, default_port, error_json, handle, health_json,
    models_json, not_found_json, parse_tool_calls, props_json, reasoning_flags, route, serve,
    split_reasoning, strip_think, thinking_for, validate_embeddings, validate_rerank, Backend,
    ChatRequest, Route, ServerConfig, Thinking, Usage, PORTS,
};
// корневые реэкспорты крейта (`lib.rs:66`) тоже обязаны остаться
use hds_llama::{route as route_root, ChatRequest as ChatRequestRoot, Route as RouteRoot,
    Thinking as ThinkingRoot, Usage as UsageRoot};

#[test]
fn facade_public_paths_resolve() {
    assert_eq!(PORTS.len(), 3); // порты — контракт для UI, MCP и внешних агентов
    assert_eq!(default_port("chat"), 8010);
}
```

**Приёмка:** `cargo test -p hds-llama --test facade_paths` → 1 passed; `fmt`/`clippy -D warnings` чисты.
**Мутация (как в D0):** временно добавить в `use` несуществующее имя → файл **не компилируется** (доказывает,
что тест ловит пропажу); откатить.

---

### V2-26. Пробы → крейт `hds-llama-tools`

**Файлы:** создать `crates/hds-llama-tools/Cargo.toml`; `git mv` 10 файлов в `crates/hds-llama-tools/src/bin/`;
изменить `crates/hds-llama/Cargo.toml` (удалить 7 `[[bin]]`), корневой `Cargo.toml` (`members`); `Cargo.lock` —
автоматически; ссылки (§2 п. 6).

**Переносим на этом шаге (10):** `a1_device_probe`, `a3_instance_probe`, `a7_multiinstance_probe`,
`asr_lang_probe`, `audio_probe`, `chat_probe`, `diar_probe`, `gguf_dump`, `kv_probe`, `vram_budget`.
(`llm_host_plan` и `llm_host_dispatch` — V2-27, чтобы шаг оставался про «пробы».)

**1. `crates/hds-llama-tools/Cargo.toml`** (проверено пробным крейтом: все бинари собираются без правок кода,
**в том числе без `lib.rs`** — чисто бинарный пакет допустим):

```toml
# hds-llama-tools — диагностические бинари хоста LLM (пробы, дамп GGUF, планировщик).
# НЕ поставляется: build_rust_release.ps1 собирает только hds / hds_mcp / llm_host.
# Живёт в workspace, чтобы подпадать под fmt / clippy / check (иначе пробы гниют).
[package]
name = "hds-llama-tools"
description = "Диагностика hds-llama: пробы устройств/VRAM/KV/ASR, дамп GGUF (не поставляется)"
version.workspace = true
edition.workspace = true
rust-version.workspace = true

[dependencies]
hds-llama = { path = "../hds-llama" }
hds-diarize = { path = "../hds-diarize" }   # только asr_lang_probe
serde.workspace = true                      # a1_device_probe, a7_multiinstance_probe
serde_json.workspace = true
directories.workspace = true                # BaseDirs в 6 пробах
```

Секции `[[bin]]` не нужны: автообнаружение `src/bin/*.rs` (имена совпадают с прежними). `lib.rs` не создавать.

**2. Перенос:** `git mv crates/hds-llama/src/bin/<имя>.rs crates/hds-llama-tools/src/bin/<имя>.rs` — 10 раз,
тела **не править**. Правятся только doc-комментарии с командой запуска: `-p hds-llama` → `-p hds-llama-tools`
(`a1_device_probe.rs:17`, `a3_instance_probe.rs:12–15`, `audio_probe.rs:4`, `chat_probe.rs:16`, `diar_probe.rs:9`,
`gguf_dump.rs:10,13`, `kv_probe.rs:18,20`, `vram_budget.rs:14`; у `a7`/`asr_lang_probe` — по факту).

**3. `crates/hds-llama/Cargo.toml`:** удалить блоки `[[bin]]` для `a1_device_probe`, `a3_instance_probe`,
`vram_budget`, `gguf_dump`, `kv_probe`, `chat_probe`, `audio_probe` (7 из 12; остаются `llm_host`, `llm_host_plan`,
`llm_host_status`, `llm_host_dispatch`, `llm_host_facade` — их судьба в V2-27). У `a7`, `asr_lang_probe`,
`diar_probe` блоков **нет** — достаточно `git mv`. Секцию `[dependencies]` не менять (§2 п. 9).

**4. Корневой `Cargo.toml`:** в `members` добавить `"crates/hds-llama-tools"` после `"crates/hds-llama"`.

**5. Ссылки (§2 п. 6):** `tools/parity/spike7_diarization.py` (3 места), `tools/parity/README.md` (10 команд и
шапка), `engine-patch/README.md:148,163`, `tools/parity/SPIKES.md:354`, `installers/fetch_whisper_model.ps1:7`,
doc-комментарии `hds-llama/src` про `bin/chat_probe`, `bin/gguf_dump`, `audio_probe`
(`facade.rs:12,291`, `gguf.rs:251,394`, `budget.rs:24`, `bridge_audio.rs:6`, `status.rs:55`): `bin/<проба>` →
`hds-llama-tools/src/bin/<проба>`. Не менять EOL вручную (`.gitattributes`: `*.rs`, `*.ps1` — CRLF); `.ps1` —
только ASCII.

**Приёмка:**

```powershell
cargo build -p hds-llama-tools --bins                     # 10 бинарей
cargo build -p hds-llama                                  # llm_host + 4 вспомогательных (до V2-27)
(Get-ChildItem crates/hds-llama/src/bin).Count            # 5
(Get-ChildItem crates/hds-llama-tools/src/bin).Count      # 10
git diff --stat -- Cargo.lock                             # один новый пакет, остальное без изменений
python tools/parity/spike7_diarization.py --help          # не падает на пути/импорте (если скрипт принимает --help)
target\debug\a1_device_probe.exe --help                   # справка/ошибка «нет движка» — как до переноса
```

Полный БП + `cargo test -p hds-llama` (**170 passed / 2 ignored**). Прогон проб на GPU **не требуется**.

---

### V2-27. Вспомогательные `llm_host_*` бинари

**Файлы:** `crates/hds-llama/src/bin/llm_host.rs`; `git mv` `llm_host_plan.rs`, `llm_host_dispatch.rs` →
`crates/hds-llama-tools/src/bin/`; `git rm` `llm_host_status.rs`, `llm_host_facade.rs`;
`crates/hds-llama/Cargo.toml`; ссылки. `crates/hds-llama-tools/Cargo.toml` **не меняется** (зависимости обоих
переносимых бинарей — `hds_llama` и `serde_json` — уже есть, проверено).

**1. Три флага в `llm_host`** (по образцу соседних веток `parse_args`):

* `--nvml-index N` — `args.host.nvml_index` уже существует и в `cmd_status` передаётся (`nvml_index:
  args.host.nvml_index`, стр. 336). Добавить ветку и строку в `usage()`:

  ```rust
  "--nvml-index" => {
      host.nvml_index = take("--nvml-index")?
          .parse()
          .map_err(|e| format!("--nvml-index: {e}"))?
  }
  ```

* `--no-internal` — `"--no-internal" => host.internal = false,` (в справке уже есть; §2 п. 4).
* `--residency` — **не добавлять** (это умолчание `llm_host run`; §2 п. 3).

Умолчания не меняются: `internal: true`, `nvml_index: 0`.

**2. Эквивалентность до удаления (обязательна; результат записать в §9):**

```powershell
cargo build -p hds-llama --bins
$cfg = "$env:TEMP\hds-llama-chk\config.yaml"; Set-Content $cfg '{}' -Encoding UTF8
$a = & target\debug\llm_host_status.exe --config $cfg --no-engine --nvml-index 0; $ea = $LASTEXITCODE
$b = & target\debug\llm_host.exe status --local --no-engine --nvml-index 0 --config $cfg; $eb = $LASTEXITCODE
Compare-Object $a $b      # пусто
"$ea $eb"                 # 0 0
```

Тот же прогон без `--config` (боевой конфиг машины) — **пусто**. Различие → шаг остановить, записать в DEFECTS.
Для `--no-internal`: `llm_host status --local --no-engine --no-internal` → код 0 (раньше был 2).

**3. Удаление и перенос:**

* `git rm crates/hds-llama/src/bin/llm_host_status.rs crates/hds-llama/src/bin/llm_host_facade.rs`;
* `git mv crates/hds-llama/src/bin/llm_host_plan.rs crates/hds-llama/src/bin/llm_host_dispatch.rs
  crates/hds-llama-tools/src/bin/`; в их doc-комментариях `-p hds-llama` → `-p hds-llama-tools`;
* `crates/hds-llama/Cargo.toml`: остаётся **один** `[[bin]] name = "llm_host"`; удалить блоки `llm_host_plan`,
  `llm_host_status`, `llm_host_dispatch`, `llm_host_facade`.

**4. Ссылки:**

* `tools/parity/facade_smoke.ps1:3,31–32`: `--bin llm_host_facade -- --port-base …` → `--bin llm_host -- run
  --no-residency --no-log --port-base …` (прочие флаги: `--ngl 0 --hold … --json …` — те же); комментарий
  строки 3 — `llm_host run`.
* doc-комментарии `hds-llama/src`: `status.rs:13,523`, `host/mod.rs:12,30–31,185,299,339`, `host/facade.rs:174`,
  `host/roles.rs:368`, `config/gpu.rs:386,444`, `config/mod.rs:127`, `facade.rs:25`. Правило: инструкция («запустите
  `llm_host_status`») → новая команда (`llm_host status --local`, `llm_host run`); историческая ремарка («перенесено
  из бинаря `llm_host_facade`») — оставить, это факт истории. `llm_host_plan` в `config/*` — заменить на
  `hds-llama-tools: llm_host_plan`.

**5. Смоук (по возможности):** `llm_host run --no-residency --no-log --port-base 8020 --ngl 0 --hold 3 --no-internal`
стартует, пишет `[facade] <роль>: http://127.0.0.1:802x` (или честное «нет ролей»), завершается кодом 0 за
`--hold`; `pid`-файл и лог **не** создаются (проверить `data\llm-host.pid`). Если нет движка/модели —
зафиксировать «не проверено, нет движка» в §9, шаг не блокируется.

**Приёмка:**

```powershell
cargo build --release -p hds-llama                        # собирает ровно llm_host
(Get-ChildItem crates/hds-llama/src/bin).Count            # 1
(Get-ChildItem crates/hds-llama-tools/src/bin).Count      # 12
cargo build -p hds-llama-tools --bins
git grep -n -E 'llm_host_(status|facade)' -- crates tools installers ':!tools/parity/W*_REPORT.md'   # только исторические ремарки
```

Полный БП; `cargo test -p hds-llama` (170 passed / 2 ignored). Релиз: `cargo build --release -p hds-cli -p hds-mcp
-p hds-llama` по-прежнему даёт `hds.exe`, `hds_mcp.exe`, `llm_host.exe` — цикл `foreach ("hds","hds_mcp","llm_host")`
в `build_rust_release.ps1:78` находит три файла.

---

### V2-28. `facade.rs` → `facade/`: `route`, `thinking`, `prompt`

**Файлы:** `git mv crates/hds-llama/src/facade.rs crates/hds-llama/src/facade/mod.rs`; создать `facade/route.rs`,
`facade/thinking.rs`, `facade/prompt.rs`. `lib.rs` (`pub mod facade;`, `pub use facade::{route, ChatRequest, Route,
Thinking, Usage};`) **не меняется** — `facade/mod.rs` заменяет `facade.rs` под тем же именем модуля.

> Не путать: в `host/mod.rs:33` объявлен свой `mod facade;` (**`host::facade`**). Пути `crate::facade::…` в
> `host/{mod,lifecycle,roles,facade}.rs` указывают на верхний `facade` и остаются как есть (`STEPS_11.md`: локальный
> модуль «затеняет» имя только внутри `host/mod.rs`, где уже стоит `use crate::facade::…`). Эти строки не трогать.

**Границы — по телам, а не по плану V2** (номера на `44008248`):

| Модуль | Строки | Содержимое |
|---|---|---|
| `route.rs` | 33–155 | `PORTS`, `default_port`, `enum Route` + `impl Route` (`is_internal` и др.), `route()` |
| `thinking.rs` | 156–286 | `enum Thinking` + `impl` + `Default`, `think_markers`, `split_reasoning`, `strip_think`, `thinking_for`, `reasoning_flags` |
| `prompt.rs` | 287–756 | `ChatRequest` + `impl`, `message_text`, `build_prompt`, `angle`, `tool_markers`, `tools_section`, `build_prompt_tools`, `parse_tool_calls`, `parse_tool_payload`, `payload_from_value`, `is_placeholder`, `repair_json`, `quote_bare_values`, `extract_value_after`, `extract_object_after`, `build_chat_request` |

`Usage` (757–777) **не** в `prompt.rs` (план V2 ошибочно относит его туда) — уедет в `response.rs` (V2-29).
Шапка (строки 1–32: `//!`-описание, `use serde_json`, `use crate::error`) остаётся в `facade/mod.rs`.

**Граф зависимостей** (скрипт по телам функций, комментарии исключены):

```text
route.rs      — ни от кого; Value/json!/EngineError/Result не использует
thinking.rs   — ни от кого; использует Value, НЕ использует json!/EngineError/Result
prompt.rs     — thinking::{Thinking, thinking_for, reasoning_flags}; json!, Value, EngineError, Result
```

**`use` в новых файлах:**

```rust
// route.rs — без use
// thinking.rs
use serde_json::Value;
// prompt.rs
use serde_json::{json, Value};
use super::thinking::{reasoning_flags, thinking_for, Thinking};
use crate::error::{EngineError, Result};
```

**`facade/mod.rs` после шага:** прежняя шапка + объявления модулей + реэкспорт **явным списком** (не `pub use x::*`:
виден публичный контур, приватные `think_markers`, `angle`, `repair_json`… остаются внутри модуля) + оставшийся код
(`Usage`…`serve` — пока на месте):

```rust
mod prompt;
mod route;
mod thinking;

pub use prompt::{build_chat_request, build_prompt, build_prompt_tools, parse_tool_calls, ChatRequest};
pub use route::{default_port, route, Route, PORTS};
pub use thinking::{reasoning_flags, split_reasoning, strip_think, thinking_for, Thinking};
```

В оставшемся `mod.rs` код `Usage`/`server` обращается к `Thinking`, `Route`, `route`, `PORTS`,
`build_chat_request`, `parse_tool_calls`, `strip_think`, `split_reasoning`, `ChatRequest` как к **локальным**
именам — реэкспорт `pub use` вводит их в область видимости `mod.rs`, дополнительных `use` не нужно.

**Видимость.** Приватные функции `prompt.rs`/`thinking.rs` вызываются только внутри своего модуля (проверено), поэтому
`pub(super)` **не нужен**. Если компилятор потребует `pub(super)` — это сигнал, что граница проведена неверно:
остановиться и сверить с таблицей.

**Приёмка:** БП; `cargo test -p hds-llama --test facade_paths --test facade_core --test facade_http` (1 + 13 + 5);
`cargo test -p hds-llama` (170 passed / 2 ignored); `git grep -n 'crate::facade::' -- crates/hds-llama/src/host` —
те же 4 файла, без изменений.

---

### V2-29. `facade/`: `response`, `backend`, `server`; `mod.rs` ≤ 60 строк

**Файлы:** создать `facade/response.rs`, `facade/backend.rs`, `facade/server.rs`; изменить `facade/mod.rs`.

| Модуль | Строки | Содержимое |
|---|---|---|
| `response.rs` | 757–1029 | `Usage` + `impl`, `health_json`, `props_json`, `models_json`, `error_json`, `not_found_json`, `chat_response_json`, `chat_response_json_tools`, `chat_sse`, `validate_embeddings`, `validate_rerank` |
| `backend.rs` | 1038–1128 | `trait Backend` с doc-комментарием (1038–1041); **13** методов: `chat`, `embeddings`, `rerank`, `props`, `internal_status`, `internal_load`, `internal_unload`, `internal_devices`, `internal_stop`, `internal_transcribe`, `internal_anon_enter`, `internal_anon_exit`, `upstream` |
| `server.rs` | 1130–1520 | `ServerConfig` + `Default` + `impl`, `props_role`, `handle_internal`, `internal_role`, `proxy`, `handle`, `serve` |

**`unix_now` (1030–1036) удаляется** (§2 п. 11): 4 вызова в `response` (`846, 885, 913, 981`) и 1 в `server`
(`1380`: `unix_now() as i64`) заменить на `crate::resident::unix_now()` (идентичное тело, `u64`); `as i64` в вызове
`models_json(&cfg.aliases, unix_now() as i64)` сохранить.

**Граф зависимостей:**

```text
response.rs  — thinking::{Thinking, split_reasoning, strip_think}, prompt::parse_tool_calls; resident::unix_now
backend.rs   — prompt::ChatRequest, response::Usage; только Value (EngineError — полным путём crate::error::…)
server.rs    — backend::Backend; prompt::build_chat_request; route::{PORTS, route}; thinking::Thinking;
               response::{Usage, health_json, props_json, models_json, not_found_json, chat_response_json_tools,
               chat_sse, validate_embeddings, validate_rerank}; resident::unix_now; json! НЕ используется
```

**`use` в новых файлах** (по подсчёту упоминаний в телах):

```rust
// response.rs
use serde_json::{json, Value};
use super::prompt::parse_tool_calls;
use super::thinking::{split_reasoning, strip_think, Thinking};
use crate::error::{EngineError, Result};
use crate::resident::unix_now;
// backend.rs
use serde_json::Value;
use super::prompt::ChatRequest;
use super::response::Usage;
use crate::error::Result;
// server.rs
use std::sync::Arc;        // `std::sync::Arc` в телах пишется и полным путём — оставить как есть
use serde_json::Value;
use super::backend::Backend;
use super::prompt::build_chat_request;
use super::response::{
    chat_response_json_tools, chat_sse, health_json, models_json, not_found_json, props_json,
    validate_embeddings, validate_rerank, Usage,
};
use super::route::{route, PORTS};
use super::thinking::Thinking;
use crate::error::{EngineError, Result};
use crate::resident::unix_now;
```

`crate::error::EngineError::Other(…)` в дефолтных методах трейта (строки 1059–1098) пишется **полным путём** —
оставить дословно (в `backend.rs` голого `EngineError` нет, поэтому `use` не нужен). Точный набор `use` уточняет
компилятор: **лишние `use` убрать** (`clippy -D warnings`, `unused_imports`), недостающие — добавить; ориентир —
граф выше.

**`facade/mod.rs` итог (≤ 60 строк):** документация (строки 1–27 прежнего файла сжать до 20–25 строк: зачем фасад,
что внутри, ссылка на модули) + `mod`-объявления + полный реэкспорт **29 имён** из E0:

```rust
mod backend;
mod prompt;
mod response;
mod route;
mod server;
mod thinking;

pub use backend::Backend;
pub use prompt::{build_chat_request, build_prompt, build_prompt_tools, parse_tool_calls, ChatRequest};
pub use response::{
    chat_response_json, chat_response_json_tools, chat_sse, error_json, health_json, models_json,
    not_found_json, props_json, validate_embeddings, validate_rerank, Usage,
};
pub use route::{default_port, route, Route, PORTS};
pub use server::{handle, serve, ServerConfig};
pub use thinking::{reasoning_flags, split_reasoning, strip_think, thinking_for, Thinking};
```

**Видимость:** кроме `unix_now` приватных кросс-модульных вызовов нет (§2 п. 12); `ServerConfig::clone` в `serve`
(`..ServerConfig::clone(cfg)`) — derive, остаётся.

**Приёмка:**

```powershell
(Get-Content crates/hds-llama/src/facade/mod.rs).Count    # <= 60
Get-ChildItem crates/hds-llama/src/facade -Filter *.rs | % { "$($_.Name) $((Get-Content $_.FullName).Count)" }
git grep -n 'fn unix_now' -- crates/hds-llama/src         # только resident.rs
```

БП; `cargo test -p hds-llama` — lib + 9 файлов `tests/` + `facade_paths` (**171 passed / 2 ignored**);
`cargo build --release -p hds-llama`. Смоук (при наличии движка): `llm_host run --no-residency --no-log
--port-base 8020 --ngl 0 --hold 5` → `GET /health` → `{"status":"ok"}`, `GET /v1/models` → `created` — число > 0.

---

## 5. Приёмка фазы E целиком

### 5.1 Блок приёмки (после **каждого** шага и в конце)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-llama                                          # lib 82 + 9 файлов tests/ 88 (+1 facade_paths); 2 ignored
cargo test -p hds-ui -p hds-cli -p hds-mcp -p hds-app           # потребители hds-llama не задеты
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo build -p hds-llama-tools --bins                            # после V2-26
```

Раз за фазу — полный `cargo test --workspace --no-fail-fast`: эталон `1074 passed / 0 failed / 14 ignored`, после E
ожидается **1075** (+1 `facade_paths`); `passed` не падает. Флейк `hds-cli::agent_acceptance` (D-3) при падении
перезапускается отдельно, регрессией E не считается.

### 5.2 Структурные критерии

```powershell
(Get-ChildItem crates/hds-llama/src/bin).Count                          # 1   (было 15)
(Get-ChildItem crates/hds-llama-tools/src/bin).Count                    # 12
(Get-Content crates/hds-llama/src/facade/mod.rs).Count                  # <= 60 (было 1520 строк в facade.rs)
Get-ChildItem crates/hds-llama/src/facade -Filter *.rs | % Name         # mod, route, thinking, prompt, response, backend, server
git grep -n 'fn unix_now' -- crates/hds-llama/src                       # только resident.rs
cargo metadata --no-deps --format-version 1 | ConvertFrom-Json | % packages |
  ? name -eq hds-llama | % targets | ? { $_.kind -contains 'bin' } | % name   # llm_host
git diff --stat 44008248 -- Cargo.lock                                  # только блок hds-llama-tools
git grep -n -E 'llm_host_(status|facade)' -- crates tools installers .github ':!tools/parity/W*_REPORT.md'   # исторические ремарки
```

### 5.3 Профили и поставка (PLAN_V2 §7.4)

```powershell
cargo check -p hds-cli                                                  # desktop
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo build --release -p hds-cli -p hds-mcp -p hds-llama               # как в rust.yml:154 / build_rust_release.ps1:65
Get-ChildItem target\release -Filter *.exe | ? Name -in 'hds.exe','hds_mcp.exe','llm_host.exe' | % Name   # все три
```

`installers\build_rust_release.ps1 -Profile server -Version 0.0.0-test` — **по возможности**: в `dist\…\bin` ровно три
бинаря. Скрипт и CI-команды сборки **не правятся**.

### 5.4 Смоук резидента (dev-машина; правила `.cline/rules/dev-machine` разрешают)

1. `llm_host status --local --no-engine` — вывод **до** и **после** фазы совпадает построчно. Эталон снят в
   контроле фазы D на этой машине (`$env:TEMP\llm-status-before.txt`, 19 строк на `{}`-конфиге; 23 на боевом) —
   **если файла нет, снять заново первым действием V2-26** (до любых правок).
2. `llm_host_plan` (после V2-27 — из `hds-llama-tools`) на `{}`-конфиге совпадает с `llm-plan-before.txt`
   (эталон снимается там же и тем же способом: `& target\debug\llm_host_plan.exe --config <{}> | Select -First 60`).
3. Если есть модель chat и движок: `tools\parity\facade_smoke.ps1` — `/health`, `/props`, `/v1/models`,
   `/v1/chat/completions` отвечают как раньше. Нет модели — зафиксировать «не проверено» в §9.
4. Резидента, запущенного на этой машине (`llm_host`, pid-файл в `data\`), **не останавливать без нужды**: для
   `cargo build --release` он держит `target\release\llm_host.exe` (os error 5) — тогда `llm_host stop`, сборка,
   вернуть `llm_host run` (или задачу Планировщика `installers/install_llm_host_task.ps1`).

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Остался необъявленный бинарь в `hds-llama/src/bin` | `cargo build -p hds-llama` собирает больше одного `.exe` | `git mv` **всех** файлов, а не правка манифеста (§2 п. 1); `(Get-ChildItem …/bin).Count` → 1 |
| `hds-llama-tools` не собрался | `unresolved import` / `E0433` в бине | зависимость из таблицы (§4 V2-26 п. 1): `hds-diarize` для `asr_lang_probe`, `serde` для `a1`/`a7`; новых внешних крейтов нет |
| Пути `CARGO_MANIFEST_DIR/../..` разошлись | проба не находит `config.yaml`/`data` | `crates/hds-llama-tools` — на том же уровне, что `hds-llama` (§2 п. 10); не вкладывать глубже |
| Потерян реэкспорт имени `facade::X` | `E0432` в `tests/facade_paths.rs` (E0), в `host/*.rs` или бинарях | вернуть имя в `pub use`; сверить с 29 именами E0 |
| Реэкспорт `pub use x::*` вместо списка | наружу утекли приватные хелперы модуля | только явный список (§4 V2-28) |
| `crate::facade::…` в `host/*.rs` разошёлся с `host::facade` | `E0433` / «ambiguous» | пути `host/*.rs` **не менять**; `mod facade;` в `host/mod.rs:33` — другой модуль |
| `unix_now` вызывается с разными типами | `E0308` | `facade` ждёт `u64`, `as i64` — только в `models_json`; оба совпадают с `resident::unix_now() -> u64` (§2 п. 11) |
| `--nvml-index` меняет умолчание | вывод `status --local` разошёлся с эталоном | умолчание `0` (как `HostConfig::default`); эквивалентность проверяется в V2-27 п. 2 |
| `--no-internal` стал поведением по умолчанию | `/internal/*` вернуло `403` | флаг **только выключает** (`host.internal = false`); без флага `internal: true` |
| Правка `README.md` ломает артефакты | CI `docs` красный | фаза E `README.md` **не меняет**; `engine-patch/README.md`, `tools/parity/*` — не мастер и не артефакты |
| `.ps1` с не-ASCII без BOM | PowerShell 5.1 читает ANSI | в `.ps1` — только ASCII (`facade_smoke.ps1`, `fetch_whisper_model.ps1`) |
| Задет `hds-llama/src/http.rs` | расхождение фраз статуса с `hds-core` | не трогать: собственный клиент/сервер крейта (PLAN_V2 §4) |
| Резидент держит `target\release\llm_host.exe` | `cargo build --release`: `os error 5` | dev-машина: `llm_host stop` → сборка → вернуть резидента |
| Флейк `agent_acceptance` (D-3) | полный прогон красный на `профиль .cline изменился` | перезапустить `-p hds-cli --test agent_acceptance`; не регрессия |

---

## 7. Чего в фазе E делать нельзя

* Менять поведение `llm_host`: тексты, коды возврата, формат `status`/`devices`/`load`/`stop`, формат pid и лога
  (на них завязаны `install_llm_host_task.ps1`, служба `llm-host`, `hds check`). Допустимо **только добавление**
  флагов `--nvml-index` и `--no-internal`.
* Менять публичные пути `hds_llama::*` и `hds_llama::facade::*` (29 имён E0).
* Править `hds-llama/src/http.rs`, `host/*` (кроме doc-комментариев), `dispatch.rs`, `registry.rs`, `vram.rs`.
* Добавлять внешние зависимости; менять `[dependencies]` крейта `hds-llama`.
* Включать `hds-llama-tools` в релиз, установщики, `release.yml`; править `build_rust_release.ps1`,
  `build_rust_release_macos.sh`, `rust.yml:154` (состав релиза не меняется).
* Править исторические отчёты (`W2/W3/W4_REPORT.md`, `M6_*`, `PLAN_*`, `STATUS.md`), `PROJECT_MAP.md`, корневой
  `README.md`, `ARCHITECTURE_REFACTOR_PLAN.md` (v1).
* Переименовывать бинари проб: `target\release\diar_probe.exe` читает `spike7_diarization.py`.
* Вести фазу параллельно с F, если F правит `hds-app`/`hds-cli`: файлы не пересекаются, но `Cargo.lock` один.

---

## 8. Вопросы владельцу

**Закрыты 08.12.2026: владелец подтвердил все три решения. Фаза E готова к исполнению, блокирующих вопросов нет.**

1. ~~**Удалить `llm_host_status` и `llm_host_facade`**~~ **Подтверждено** (§2 п. 3–5). Основание —
   эквивалентность вывода проверена на этой машине; цена — обновить `facade_smoke.ps1` и 21 doc-комментарий.
   Не переносить в `hds-llama-tools`.
2. ~~**Починить `--no-internal`**~~ **Подтверждено** (объявлен в справке `llm_host`, разбора нет) — добавить флаг.
   Это единственное **осознанное изменение поведения** фазы: раньше `exit 2`, теперь работает.
3. ~~**`hds-llama-tools` — в `members` workspace**~~ **Подтверждено** (§2 п. 8): пробы попадают в
   `clippy -D warnings` и `cargo check --workspace`; цена — блок в `Cargo.lock` и +12 бинарей в
   `cargo build --workspace`.

---

## 9. Отчёт исполнителя (заполняется по ходу)

Для каждого шага: коммит, отклонения от §4, результаты проверок (команда → результат), ссылки на записи в
`ARCHITECTURE_REFACTOR_DEFECTS.md`/`BACKLOG.md`, если нашлось. Образец — `…_PHASE_D.md` §4 («исполнен») и §9.

| Шаг | Коммит | Отклонения / что обнаружено | Проверка |
|---|---|---|---|
| E0 | в коммите плана | Тест `crates/hds-llama/tests/facade_paths.rs` написан архитектором вместе с планом, исполнителю не переделывать | `cargo test -p hds-llama --test facade_paths` → 1 passed; мутация (несуществующее имя) → `E0432`, после отката → passed; `fmt`, `clippy -D warnings` чисты |
| V2-26 | `fc614f1b` (refactor(llama)) | **Отклонений от §4 по существу нет**, уточнения: <br>1. `ignored` в `cargo test -p hds-llama` = **3**, а не 2: `facade_http::debug_keepalive_raw` + два `#[ignore]` в lib. Цифра «2 ignored» в §0/§3 считала только lib; `passed` совпадает (170 → 171 после E0), регрессии нет. <br>2. Обновлены **сверх** списка §4 п.5: таблица `tools/parity/README.md` (6 строк `crates/hds-llama` (`bin/…`)) и doc-комментарий `a1_device_probe.rs:78` («крейт лежит в `crates/hds-llama`») — это живые ссылки на переехавшие файлы. <br>3. «10 команд» в §4 п.5 делятся по шагам: в V2-26 — 7 (`a1`, `a3`, `vram_budget`, `gguf_dump`, `kv_probe`, `chat_probe`, `audio_probe`); `llm_host_plan`/`llm_host_dispatch`×2/`llm_host_status` — V2-27. <br>4. `spike7_diarization.py --help` не существует (скрипт — обычный `main()` без argparse); проверен импорт/синтаксис через `python -m py_compile` → OK. <br>5. `crates/hds-llama/Cargo.toml`: удалено ровно 7 блоков `[[bin]]`; `a7`/`asr_lang_probe`/`diar_probe` блоков не имели — ушли автообнаружением вместе с файлами (гипотеза §2 п.1 подтвердилась). <br>6. Переименования в git: `R096`–`R100` (тела не правились, только doc-комментарии). | `cargo build -p hds-llama-tools --bins` → 10 бинарей, exit 0; `cargo build -p hds-llama` → exit 0; `crates/hds-llama/src/bin` → 5 файлов, `hds-llama-tools/src/bin` → 10; `cargo metadata` → `hds-llama`: llm_host + 4 вспом.; `hds-llama-tools`: 10 проб; `git diff --stat -- Cargo.lock` → ровно `[[package]] hds-llama-tools` (+11 строк, внешних зависимостей нет); `cargo fmt --all -- --check` → 0; `cargo clippy --workspace --all-targets -- -D warnings` → 0; `cargo check --workspace --all-targets` → 0; `cargo test -p hds-llama` → **171 passed / 3 ignored** (lib 82 + `anon_lease` 5 + `arbiter` 27 + `budget_calibration` 2 + `facade_core` 13 + `facade_http` 5 + `facade_paths` 1 + `host_resident` 14 + `pause_gate` 6 + `registry_plan` 14 + `status_report` 2); `cargo test -p hds-ui -p hds-cli -p hds-mcp -p hds-app` → 0; `cargo check -p hds-cli --no-default-features --features server,anonymize` → 0; `target\debug\a1_device_probe.exe --help` → справка + exit 2 (как до переноса); `python -m py_compile tools/parity/spike7_diarization.py` → OK; `llm_host status --local --no-engine --config {}` vs `llm-status-before.txt` → 19/19 строк, различаются **только** живые счётчики NVML (5415 vs 540 МиБ занято чужой нагрузкой), остальное построчно совпадает |
| V2-27 | `b3a23b0e` (refactor(llama)) | **Порядок §4 соблюдён**: флаги → сборка → проверка эквивалентности → удаление (`llm_host_status` жил до подтверждения «пусто»). Уточнения: <br>1. **Эквивалентность подтверждена дважды**: пустой конфиг `{}` — 19/19 строк, exit `0/0`, `Compare-Object` пуст; боевой конфиг машины — 23/23, exit `0/0`, пусто. Файлы-эталоны `llm-status-before.txt` (19) и боевой прогон различаются только живыми счётчиками NVML. <br>2. `--no-internal` теперь даёт `exit 0` (было `2`) — единственное осознанное изменение поведения (§8 п.2); умолчание `internal: true` не тронуто. `--nvml-index 0` добавлен, умолчание `0` совпадает с `HostConfig::default`. <br>3. **Смоук выполнен с двумя защитными флагами сверх §4 п.5**: `--dispatcher off` и `--pause-dir $env:TEMP\hds-llama-chk\pause`. Причина — на машине лежал `data/llm-host.pid` (18328; процесс уже мёртв, файл устаревший): без `--dispatcher off` разовый инстанс с включённым диспетчером мог вытеснять роли. Проверяемое поведение не изменилось: фасад поднялся на 8020/8021/8022, `готово: chat:8020, embedding:8021, rerank:8022 (разовый прогон (pid-файл не занимается))`, инстансы сняты, `остановлен (проработал 8 с)`. <br>4. **Наблюдение (не регрессия)**: `Host::start` пишет `llm-host.heartbeat.json` независимо от `--no-residency` (в `%ProgramData%\hermes-disk-search\data`, свежая метка 08.12). Так же вёл себя прежний `llm_host_facade` — общий код. `llm-host.pid` (07.12) и `logs\llm-host.log` (07.12) **не тронуты**, `index.pause` не создан. <br>5. Удалены устаревшие `target\{debug,release}\llm_host_{plan,status,dispatch,facade}.exe` (артефакты 01.12) — иначе критерий «релиз = один exe» был бы ложным; после удаления `cargo build --release -p hds-llama` создал **только** `llm_host.exe`. <br>6. Эталон `llm-plan-before.txt` снят без разделения потоков (в нём 6 строк stderr движка: `build:`, `ggml_*`, `load_backend:`) и содержит живой `free=`; сравнение после фильтра stderr и нормализации `free=`/`нужно` — 17/17 identical. <br>7. Doc-комментарии `facade.rs:25–27` (утверждали «следующий шаг A5», устарело) и `host/mod.rs:30–31` (перечисляли три бинаря) переписаны по факту; исторические ремарки `host/mod.rs:12,185`, `host/roles.rs:368` оставлены как есть. <br>8. Переносы `llm_host_plan`/`llm_host_dispatch` — `R098`, тела не правились. | `cargo build -p hds-llama --bins` → 0; `cargo build -p hds-llama-tools --bins` → 0 (12 бинарей); `crates/hds-llama/src/bin` → **1** файл, `hds-llama-tools/src/bin` → **12**; `cargo metadata` → `hds-llama`: только `llm_host`; `cargo build --release -p hds-llama` → 0, в `target\release` ровно `llm_host.exe`; `cargo fmt --all -- --check` → 0; `cargo clippy --workspace --all-targets -- -D warnings` → 0; `cargo check --workspace --all-targets` → 0; `cargo test -p hds-llama` → **171 passed / 3 ignored** (без изменений: тестов не добавляли и не теряли); `cargo test -p hds-ui -p hds-cli -p hds-mcp -p hds-app` → 0; `cargo check -p hds-cli --no-default-features --features server,anonymize` → 0; `llm_host status --local --no-engine --no-internal` → exit 0; `llm_host --help` → печатает `[--nvml-index N] ... [--no-internal]`; `llm_host status --local --no-engine` vs `llm-status-before.txt` → 19/19, различаются только живые счётчики NVML; `llm_host_plan` (из `hds-llama-tools`) vs `llm-plan-before.txt` → 17/17 identical после нормализации; смоук фасада → 8020–8022, pid/лог не созданы |
| V2-28 | `42f41412` (refactor(llama)) | **Границы совпали с §4 по существу**, номера уточнены по факту (`}`-границы на `b3a23b0e`, а не на `44008248`): <br>1. `route.rs` — строки **32–153** (план: 33–155), 128 строк файла; `thinking.rs` — **155–284** (план: 156–286), 137 строк; `prompt.rs` — **286–754** (план: 287–756), 480 строк. Сдвиг на 1–2 строки дали правки V2-26/27 (`facade.rs:12`, `25–27`, `291`). <br>2. **`pub(super)` не понадобился нигде** — сборка прошла с первого раза без ошибок и предупреждений; это подтверждает граф из §4 (кросс-секционных приватных вызовов нет). <br>3. Приватные `think_markers`, `angle`, `tool_markers`, `tools_section`, `parse_tool_payload`, `payload_from_value`, `is_placeholder`, `repair_json`, `quote_bare_values`, `extract_value_after`, `extract_object_after`, `message_text` остались непубличными — контур E0 (29 имён) не расширился. <br>4. Граф `use` совпал с §4 дословно: `route.rs` — **без `use` вообще**; `thinking.rs` — только `serde_json::Value`; `prompt.rs` — `json!`/`Value`, `super::thinking::{reasoning_flags, thinking_for, Thinking}`, `crate::error::{EngineError, Result}`. <br>5. `git mv` дал `54%` rename вместо прежних `R096+`: из файла вырезано 723 строки — ожидаемо, история файла сохранена. <br>6. Единственная правка `cargo fmt`: длинный `pub use prompt::{…}` развёрнут на 3 строки. <br>7. `lib.rs` не менялся (`pub mod facade;`, `pub use facade::{route, ChatRequest, Route, Thinking, Usage};`) — модуль заменил файл под тем же именем. | `cargo build -p hds-llama` → 0, **без единого warning**; `cargo test -p hds-llama --test facade_paths --test facade_core --test facade_http` → 1 + 13 + 5 (1 ignored), exit 0; `cargo test -p hds-llama` → **171 passed / 3 ignored** (как до шага); `cargo fmt --all -- --check` → 0; `cargo clippy --workspace --all-targets -- -D warnings` → 0; `cargo check --workspace --all-targets` → 0; `cargo test -p hds-ui -p hds-cli -p hds-mcp -p hds-app` → 0; `cargo check -p hds-cli --no-default-features --features server,anonymize` → 0; пути `crate::facade::` в `host/{facade,lifecycle,mod,roles}.rs` — те же 4 файла и те же строки |
| V2-29 | `52e0f524` (refactor(llama)) | **Границы по телам** (номера на `eb82643e`): `response.rs` — 42–313, `backend.rs` — 323–413, `server.rs` — 415–805, `unix_now` (315–321) удалён. Уточнения: <br>1. §2 п.11 подтверждён: тело `facade::unix_now` идентично `resident::unix_now` (`u64`), 5 вызовов (`response` ×4, `server` ×1) разрешились через `use crate::resident::unix_now;` — ни один вызов не пришлось переписывать; `fn unix_now` осталось только в `resident.rs` (`pause::unix_now_secs` — другое имя, не трогали). <br>2. **Компилятор уточнил `use`, как и предупреждал §4**: в `server.rs` понадобился `Route` (в списке плана его не было — там `route::{route, PORTS}`), а `std::sync::Arc` и `Usage` оказались неиспользуемыми (тела пишут `std::sync::Arc` полным путём, `Usage` выводится) — убраны. Остальной граф совпал с §4. <br>3. `mod.rs` — **45 строк** (план: ≤ 60; было 1520 в `facade.rs`). <br>4. `cargo fmt` после разреза не изменил ни строки — файлы записаны уже в формате rustfmt. <br>5. `pub(super)` не понадобился и на этом шаге. <br>6. Смоук — на портах **8030–8032** с `--dispatcher off`/`--pause-dir` в temp: на машине живой **боевой резидент** (pid 5180, порты 8010–8012, pid-файл в `%ProgramData%`), его не трогали. `/v1/models` вернул `created=1796733640` — заодно доказывает, что `resident::unix_now` реально работает, а не отдаёт `0`. <br>7. Поставка собрана через `build_rust_release.ps1 -Profile server -Version 0.0.0-test **-SkipBuild -SkipZip -AgentSidecar none**` (резидент держит `llm_host.exe`, а релизная тройка уже собрана отдельной командой): в `dist\hds-0.0.0-test-windows-x64\bin` ровно `hds.exe`, `hds_mcp.exe`, `llm_host.exe`, `profile.txt` = `server`. Staging-каталог после проверки удалён (`dist/` в `.gitignore`, но мусор не оставляем). | `cargo build -p hds-llama` → 0, без предупреждений; `cargo test -p hds-llama --test facade_paths --test facade_core --test facade_http` → 1 + 13 + 5 (1 ignored); `cargo test -p hds-llama` → **171 passed / 3 ignored**; **полный `cargo test --workspace --no-fail-fast` → 1075 passed / 0 failed / 14 ignored** (эталон 1074 + `facade_paths`); `cargo fmt --all -- --check` → 0; `cargo clippy --workspace --all-targets -- -D warnings` → 0; `cargo check --workspace --all-targets` → 0; `cargo check -p hds-cli` (desktop) → 0; `cargo check -p hds-cli --no-default-features --features server,anonymize` → 0; `cargo build -p hds-llama-tools --bins` → 0; `cargo build --release -p hds-cli -p hds-mcp -p hds-llama` → 0, `hds.exe`/`hds_mcp.exe`/`llm_host.exe` с обновлёнными метками; `llm_host run --no-residency --no-log --port-base 8030 --ngl 0 --hold 12` → `готово: chat:8030, embedding:8031, rerank:8032`, `GET /health` → `{"status":"ok"}`, `GET /v1/models` → 4 записи, `created` > 0, инстансы сняты, `index.pause` нет |

### Итог фазы E (контроль исполнителя, `52e0f524`)

**Состав бинарей и модулей — по плану:**

| Критерий §5.2 | Ожидалось | Факт |
|---|---|---|
| `crates/hds-llama/src/bin` | 1 (было 15) | **1** (`llm_host.rs`) |
| `crates/hds-llama-tools/src/bin` | 12 | **12** |
| `crates/hds-llama/src/facade/mod.rs` | ≤ 60 (было 1520 в `facade.rs`) | **45** |
| файлы `facade/*.rs` | mod, route, thinking, prompt, response, backend, server | **7 файлов, ровно эти** |
| `fn unix_now` по `crates/hds-llama/src` | только `resident.rs` | так и есть (`pause::unix_now_secs` — другое имя, не дубль) |
| `cargo metadata` → `hds-llama` → `bin` | `llm_host` | `llm_host` |
| `git diff --stat 44008248 -- Cargo.lock` | только блок `hds-llama-tools` | **+11 строк, один `[[package]]`** |
| `llm_host_(status\|facade)` в `crates`/`tools`/`installers`/`.github` | только исторические ремарки | так и есть: 5 исторических ремарок + пояснения в `tools/parity/README.md`; в `hds-ui` — одноимённая Rust-функция (`routes::status::llm_host_status`), к бинарю отношения не имеет |

**Полный прогон (§5.1): `cargo test --workspace --no-fail-fast` → 1075 passed / 0 failed / 14 ignored.**
Эталон фазы D — 1074; ровно +1 даёт `tests/facade_paths.rs` (E0). Флейк `agent_acceptance` (D-3) не проявился.

**Поставка (§5.3):** `cargo build --release -p hds-cli -p hds-mcp -p hds-llama` → `hds.exe`, `hds_mcp.exe`, `llm_host.exe`;
staging `-Profile server` → в `dist\…\bin` ровно три бинаря, `profile.txt = server`. Команды сборки и CI **не правились**.

**Смоук резидента (§5.4):** `llm_host status --local --no-engine` на `{}`-конфиге — 19/19 строк совпадают с эталоном
(различия только в живых счётчиках NVML); `llm_host_plan` из `hds-llama-tools` — 17/17 (после нормализации `free=`/`нужно`);
`llm_host run` — `/health` = `{"status":"ok"}`, `/v1/models` = 4 записи с `created > 0`. Боевой резидент машины
(pid 5180, порты 8010–8012) не останавливался и не пострадал.

**Общее отклонение по фазе:** эталон «170 passed / 2 ignored» в §0/§3/§4 считал `ignored` только по lib — фактически их
**3** (`+ facade_http::debug_keepalive_raw`), и было 3 ещё до фазы E; `passed` совпадает с планом на каждом шаге
(170 до E0 → 171 после). Иных расхождений с §4 нет: порядок E0 → V2-26 → V2-27 → V2-28 → V2-29 соблюдён.

