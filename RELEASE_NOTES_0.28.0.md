# hermes-disk-search 0.28.0 — инфраструктурный релиз: архитектура V2 и гигиена

**Дата:** 10.12.2026 · **База:** 0.27.1 · **Ветка:** `agent-privacy-zone`

> **Платформа — только Windows 10/11 x64.** Релизы для macOS не выпускаются с 0.27.0:
> mac-архивов, mac-рантайма и mac-клиента в ассетах нет; `installers/*_macos*`,
> `install_macos.command`, `*.command` остаются в исходниках только для разработчиков.
>
> **Это инфраструктурный релиз.** Проход `ARCHITECTURE_REFACTOR_PLAN_V2.md` (фазы A–G)
> и пакет гигиены G2 (B-13, B-14, B-16, B-17, B-18). Новой функциональности предметной
> области нет: **схема БД, состав полей индекса, API MCP, CLI-контракты, протоколы
> воркеров и формат журналов не менялись** — переиндексация не нужна, обновление
> заменяет каталог версии за `app\current` как обычно.

## Что качать (Windows)

| Файл | Нужен? | Что это |
|---|---|---|
| `hds-0.28.0-windows-x64.zip` (+ `.sha256.txt`) | **да** | приложение: `bin\`, `installers\`, `sidecar\`, `runtime-manifests\`, документы, скрипты установки |
| `hds-engine-runtime-windows-x64-cuda.zip` / `...-vulkan.zip` | по желанию | офлайн-рантайм движка (NVIDIA / AMD-Intel); обычный установщик скачивает его сам. Содержимое — из зеркала `engine-runtime-v1.15` (upstream v1.15 отдаёт 404). Эти два архива CI перепаковывает, поэтому их sha256 **не равен** манифесту: `sha256` в `runtime-manifests/engine-manifest.json` относится к архивам зеркала; установщик всегда качает и проверяет архив по манифесту |
| `hds-client-0.28.0-windows-x64.zip` (+ `.sha256.txt`) | по желанию | тонкий клиент для клиентского ПК (M9); тот же файл вложен в серверную поставку |
| `client-install.ps1` | по желанию | установщик клиента с сервера (токен — аргументом) |
| `hermes-disk-search-v0.28.0-windows.zip` | нет | исходники (для сборки из кода); имя берётся из тега, поэтому с `v` |

## Что нового

Внешних изменений нет: релиз держит поведение 0.27.1 при переносе кода
`ARCHITECTURE_REFACTOR_PLAN_V2.md` на новую структуру крейтов.

### Архитектура (проход V2, фазы A–G)

1. **`crates/hds-platform`** — FFI процессов/путей; дубли `project_filter`,
   UTC-даты, `models_roots` перенесены/упорядочены.
2. **Общий `hds_core::http_server`** — серверная обвязка для `hds-ui` и `hds-mcp`
   в одном месте (фазы A–B).
3. **`hds-search` перестал зависеть от `hds-index`** (зависимость только dev):
   слой поиска изолирован от индексатора (фаза C).
4. **Новый крейт `crates/hds-diag`** (~5 000 строк) — отдельный слой диагностики,
   `hds-llama` из его зависимостей убран.
5. **`hds-ui/src/lib.rs`: 2428 → 379 строк**, 7 модулей — `router`, `server`,
   `llm_host`, `chat_model`, `daemons`, `services`, `access` (фаза D).
6. **`hds-llama`: только `llm_host`**, пробы вынесены в новый крейт
   `crates/hds-llama-tools` (10 утилит для разработки; в поставку не входят, фаза E).
7. **`hds-app`: `agent_sync` вынесен из CLI**, появились каталоги
   `agent_service/` и `agent_session/` (фаза F).
8. **`file_parser` → пакет из пяти модулей** (`docx_xml.py`, `images.py`,
   `cells.py`, `models.py`, `__init__.py`; фаза G).
9. **91 служебный `*.md` уехал в `docs/archive/`**, `PROJECT_MAP.md`
   перегенерирован с новыми счётчиками и группой `^docs/archive/` (фаза G, B-17).

### Сборка, поставка и CI

10. **Серверная поставка — отдельный профиль.** `installers/build_rust_release.ps1`
    принимает `-Profile desktop|server`: `server` собирает `hds-cli` как
    `--no-default-features --features server,anonymize` (вкладка «Агент» и маршруты
    `/api/agent/*` компилируются из серверной сборки). Профиль записывается в
    `profile.txt` в корне архива; `install_server.ps1`/`.command` читают его и
    предупреждают, когда desktop-поставку ставят в роли сервера (B-4).
11. **CI теперь собирает server-профиль** (`cargo check -p hds-cli
    --no-default-features --features server,anonymize`) и прогоняет серверный
    тест `server_routes` на поставляемом Windows — cfg-ошибки серверной ветки
    ловятся в CI, а не руками (V2-1).
12. **Джоба `docs`:** `README_SERVER_MULTIUSER.md` и `installers/client_readme.md`
    — **генерируемые артефакты** `tools/docs/build_readme.ps1` из `README.md`.
    Джоба требует пустого `git diff` по ним и прогоняет `tools/docs/check_readme.py`.
    Правка артефакта руками — красная джоба (E1, E7).
13. **Один шаблон конфига.** `server_config.example.yaml` больше не существует:
    единственный шаблон — `config.example.yaml`, профиль задаётся
    `hds config init --profile desktop|server`. `installers/client_readme.md`
    (памятка пользователя, приложение Е) обновлена под это (E4).

### Гигиена (проход G2)

14. **B-13:** файл `crates/hds-index/src/embed.rs` удалён, `Embedder`/`vector_blob`/
    `split_base` импортируются из `hds_core::embed` (13 мест, поведение не менялось).
15. **B-14:** устаревшие doc-ссылки на `hds_index`/`hds_llama` в `hds-core` и
    `hds-diag` заменены (по 1 строке).
16. **B-16:** 18 упоминаний архивных документов в комментариях кода дополнены
    префиксом `docs/archive/`.
17. **B-18:** пути `docs/archive/` в замороженных документах фазы A (`PLAN_*.md`,
    `STATUS.md`, `RELEASE_NOTES_*`) поправлены точечно, с разрешения владельца;
    прочие `PLAN_*.md` перечислены в бэклоге (B-18 — остаток).
18. `installers/build_rust_release.ps1` перестал ссылаться на несуществующий
    `server_config.example.yaml`; памятка клиента собрана заново.

## Требования к обновлению

* **Переиндексация не нужна:** схема БД поиска, состав полей и протоколы не менялись.
* Обновление — как обычно: распаковать архив и запустить один файл; службы и задачи
  автозапуска перерегистрируются из `app\current`.
* Клиентский пакет, рантайм движка (CUDA/Vulkan), модели и sidecar — без изменений
  относительно 0.27.1.

## Проверки

Закрытие V2 (`66f0bde8`): `cargo test --workspace --no-fail-fast` → **1076 passed /
0 failed / 14 ignored** (135 целей); `cargo fmt --check` и
`cargo clippy --workspace --all-targets -- -D warnings` — 0 замечаний.
Python: `unittest discover sidecar/tests` интерпретатором `sidecar/venv-anonymize`
(3.12.14) → **335 OK (skipped=2)**. `python tools/docs/check_readme.py` → `[ok]`
(36 глав). 18 крейтов, 950 отслеживаемых файлов.

Фаза G2 (закрытие): fmt/clippy/check по каждому шагу — 0; оба профиля `hds-cli`
(desktop и server) компилируются; тест `server_routes` (в серверной сборке
`/api/agent/*` = 404) — 1 passed; `PROJECT_MAP`-генератор и `check_readme.py` — зелёные.

Перед выпуском 0.28.0 локально: `cargo fmt --all -- --check` — 0;
`cargo clippy --workspace --all-targets -- -D warnings` — 0; python 335 ran
(5 known failures только на системном Python 3.14 без `pymorphy2` — окружение
dev-машины, не регрессия; на 3.12 в CI — 335 OK).

## Что осталось

* Бэклог `ARCHITECTURE_REFACTOR_BACKLOG.md`: **B-12** (критерий зависимости
  `hds-mcp → hds-app`, решение владельца), B-6…B-11, B-15 (остаток), **B-18**
  (прочие `PLAN_*.md`), дефекты D-1…D-4.
* Из прохода V2 сознательно не входило: переписывание поведения, новые абстракции
  сверх вынесенных; см. `ARCHITECTURE_REFACTOR_PLAN_V2.md` §4.
* Предсуществующий флейк `agent_chat::abort_cancels_pending_ask` и зависимость теста
  `agent_acceptance::acceptance_a3_end_to_end` от активной сессии Cline на машине
  разработчика (к этому релизу не относятся).

