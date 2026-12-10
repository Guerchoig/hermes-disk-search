# Правила выпуска релиза (RELEASING.md)

> Канонический документ: **как выпускается релиз** `hermes-disk-search` — платформы,
> состав ассетов, версионирование, порядок шагов и грабли. Заменяет прежний
> `releasing.md` (Python-эпоха).
>
> Платформа продукта: ядро и резиденты — Rust (`crates/` → `bin\{hds,hds_mcp,llm_host}`).
> Python остался в извлечении/лемматизации (источники `hds/*.py`, воркер
> `sidecar/hds_extract/worker.py`), в **расшифровке** (`sidecar/hds_transcribe`) и в
> **анонимизации** (`sidecar/hds_anonymize`) + общий транспорт `sidecar/hds_sidecar`;
> в архив кладётся **собранный** self-contained sidecar (портативный CPython + **все
> воркеры** + копия модулей) — джобы `build-sidecar-*`. Venv профилей (расшифровка
> 1,5–7,4 ГБ, анонимизация 3–6 ГБ) в архив **не входят**: их собирает установщик на
> машине. Рантайм движка —
> отдельный скачиваемый ассет (`runtime-manifests/engine-manifest.json`); наш патч
> движка — тег `engine-patch-v2` (v1 остался в истории), ONNX-модели CLIP — тег
> `clip-onnx-v1`. **Зеркало рантайма:** upstream-ассеты `openresearchtools/engine`
> v1.15 с 22.11.2026 отдают 404, поэтому манифест указывает на наш релиз-зеркало
> `engine-runtime-v1.15` (те же архивы, sha256 закреплены в манифесте).

## 1. Когда выпускать релиз

- закрыт функциональный блок (этап `M*`) и/или исправлены существенные ошибки;
- Rust-проверки зелёные **локально и в CI** (`rust.yml`):
  `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`;
- **документация собрана из одного источника:** джоба `docs` (`rust.yml`) прогоняет
  `tools/docs/build_readme.ps1`, требует пустой `git diff` по `README_SERVER_MULTIUSER.md` и
  `installers/client_readme.md` и запускает `tools/docs/check_readme.py` (маркеры и перекрёстные
  ссылки). Правка артефакта руками или забытая пересборка = красная джоба;
- Python-проверки sidecar зелёные (`$env:PYTHONPATH='sidecar'; python -m unittest
  discover sidecar\tests`) — джоба `test-python` в `rust.yml` и `release.yml`;
  для набора анонимизации нужны `python-docx`, `openpyxl`, `lxml` (ставятся в джобе);
- `hds check` на реальной машине без критических замечаний. Пункт `anonymize` может быть
  `warn`, если стек анонимизации не установлен: это **опциональный** стек (в архив не входит),
  установка — `installers\build_anonymize_sidecar.ps1` + `installers\fetch_anonymize_models.ps1`;
  `fail` в нём означал бы ошибку кода, а не «не установлено»;
- ручная проверка сценария «спроси в чате → ответ со ссылками»;
- в рабочем дереве нет «выпавших» файлов. Архив релиза собирается из `HEAD`, а стейджинг
  копирует дерево, поэтому **случайно удалённый файл ломает выпуск**: пропавшие
  `hds/*.py` или `sidecar/*` роняют сборку sidecar и тест mock-воркера. Перед релизом
  смотреть `git status` и diff по релизным путям.

## 2. Платформы и состав ассетов

- **Windows 10/11 x64** — **единственная поставляемая платформа** и **блокирующая**:
  и приложение, и **оба** офлайн-рантайма движка (CUDA и Vulkan). Без её сборки релиз
  не выходит.
- **macOS не поставляется** (решение 22.11.2026): mac-джоб нет, mac-ассетов и
  mac-клиента нет, релиз под Mac не выпускается. Скрипты `installers/*_macos*`,
  `install_macos.command`, `*.command` остаются в дереве **только для разработчиков**
  и в релиз не входят; код под `#[cfg(not(windows))]` сохраняется, но официальной
  поддержки macOS нет.
- GPU не обязательна: без NVIDIA движок уходит на Vulkan/CPU. Поэтому публикуются
  **два** рантайма движка (NVIDIA → CUDA, AMD/Intel → Vulkan).

| Ассет | Блокирующий? | Что внутри |
|---|---|---|
| `hds-<ver>-windows-x64.zip` (+ `.sha256.txt`) | **да** | приложение: `bin\` (`hds.exe`, `hds_mcp.exe`, `llm_host.exe`), `installers\`, `runtime-manifests\`, `sidecar\` (портативный CPython + `hds_extract` + `hds_transcribe` + `hds_anonymize` + `hds_sidecar` + копия `hds\`; **venv профилей расшифровки и анонимизации не входят** — их собирает установщик), `assets\`, `cline-rules\`, `hermes-skill\`, `shortcuts\windows\`, скрипты установки (`setup.cmd/.ps1`, `install-server.cmd`, `update.cmd`, `install_*.ps1`, `run_*.ps1`), `config.example.yaml` (единственный шаблон для обоих профилей — `hds config init --profile desktop|server`), `profile.txt` (профиль UI поставки: `desktop`/`server`; его читают `install_server.ps1`/`.command` и предупреждают, когда в роли сервера ставят desktop-сборку), `README.md`, `README_SERVER_MULTIUSER.md`, `installers\client_readme.md` (памятка пользователя), `NOTICE.md`, `sha256.txt` |
| `hds-engine-runtime-windows-x64-cuda.zip` | **да** | рантайм движка (LLM + ASR) под NVIDIA/CUDA — для **офлайн-установки**; обычный установщик качает его сам по манифесту |
| `hds-engine-runtime-windows-x64-vulkan.zip` | **да** | тот же рантайм под Vulkan (AMD/Intel, машины без NVIDIA) — тоже для офлайн-установки |
| `hds-client-<ver>-windows-x64.zip` (+ `.sha256.txt`) | **да** | тонкий клиент (M9): `bin\hds.exe`, мастер `setup-client.*`, правило/скилл, `version.txt`, `sha256.txt`; тот же файл вложен в серверную поставку (`client/`) |
| `client-install.ps1` | **да** | скрипт-установщик Windows-клиента (токен — аргументом): скачивает пакет с сервера, распаковывает и запускает мастер. Сервер отдаёт тот же файл **публично** по `<mcp-path>/client-install.ps1`; `client-install.sh` остаётся legacy и в релиз не входит |
| `hermes-disk-search-<ver>-windows.zip` | нет | `git archive HEAD` — исходники Windows-сборки (для сборки из кода); имя берётся из тега (`hermes-disk-search-v0.27.0-windows.zip`), лишний `v` — не ошибка |

Модели (LLM/whisper/диаризация/CLIP ONNX, суммарно ≈11 ГБ), модели расшифровки
(GigaAM-v3 ~1 ГБ, wav2vec2-ru ~1,2 ГБ, pyannote community-1 + segmentation-3.0 ~1,2 ГБ)
и venv профиля расшифровки (1,5–7,4 ГБ) в архив **не входят**: sidecar собирается в
CI и кладётся внутрь, а модели/venv установщик готовит на машине (§2.1).

**Документы пользователей обязательны в поставке.** `README_SERVER_MULTIUSER.md` — то, по чему
администратор сервера ставит систему и ведёт её; `installers/client_readme.md` — **памятка
пользователя** (подключение клиентского ПК, кабинет и повседневная работа): в клиентском архиве тот
же файл лежит как `README.md`, в серверном — внутри `installers\`. Сборщик
(`installers/build_rust_release.ps1`) **падает**, если любого из этих документов нет в стейдже:
релиз без них не выходит. `installers/build_rust_release_macos.sh` — legacy для разработчиков,
в релизе не используется.

Отдельные теги (не часть версии продукта):

- `engine-patch-v2` — наш патч движка v1.15 (overlay; `installers/publish_engine_patch.ps1`,
  ставится `fetch_engine_runtime.ps1 -PatchEngine`);
- `clip-onnx-v1` — ONNX-модели CLIP (~850 МБ; `installers/publish_clip_models.ps1`).

**Тонкий клиент (M9) публикуется двумя каналами.** (1) Ассетами релиза —
`hds-client-<ver>-windows-x64.zip` (+ `.sha256.txt`) и скриптом `client-install.ps1`.
(2) Внутрь **серверной** поставки, в `<корень>/client/`, откуда сервер отдаёт их по
`<mcp-path>/…`: пакет — `client-package.zip` (Bearer-гейт как у `/mcp`; платформа выбирается
`?platform=` → `User-Agent` → платформа сервера), скрипт-установщик — **публично** (токен
пользователь передаёт аргументом). Поставляется только Windows-пакет; серверный код
`pick_package` сохраняет выбор платформы на будущее, но mac-пакета в релизе нет. Пакет
содержит только `bin\hds(.exe)` + правило/скилл + мастер + `version.txt`; версия объявляется
в `/health` и сверяется мастером (W7).

### 2.1 Стек расшифровки (Python-движок, `transcribe.engine: python`)

С 0.22.0 расшифровка идёт через `sidecar/hds_transcribe` (GigaAM-v3 + Silero VAD +
pyannote community-1); прежняя цепочка (`transcribe.engine: legacy` → `llm_host` +
whisper + Nemotron-3) сохранена на переходный релиз.

* **Код** едет в поставке (`sidecar\hds_transcribe`, `sidecar\hds_sidecar`), **venv — нет**:
  `setup.ps1` / `install_server.ps1 -Fetch` / `update.ps1` вызывают
  `installers\build_transcribe_sidecar.ps1 -Profile cuda|cpu|dml` (1,5–7,4 ГБ; CUDA —
  основной, `cpu` — встроенная AMD/Intel и fallback, `dml` заморожен как
  экспериментальный). Ровно один профиль на дерево; `-SkipTranscribeStack` отключает шаг.
* **Модели** — отдельно, в машинный каталог (`transcribe.models_dir` → `HDS_MODELS_DIR`
  → `%ProgramData%\hermes-disk-search\models`):
  `installers\fetch_transcribe_models.ps1 -ModelsDir <dir>` (пины ревизий/sha256);
  для `cpu/dml` дополнительно `installers\export_gigaam_onnx.ps1` (**только `e2e_rnnt`**:
  `ctc` пишется одним `<model>.onnx` и установщиком не поддерживается). Gated-модели
  pyannote требуют принятия лицензии и токена: `-HfToken`/`HF_TOKEN` нужны только на
  первую загрузку, в конфиг не пишутся; дальше рантайм работает офлайн
  (`HF_HUB_OFFLINE=1`).
* **Проверка на машине:** `hds transcribe-check` (алиас `whisper-check`) — движок,
  профиль, интерпретатор, EP, ffmpeg, наличие моделей/ONNX, счётчики LLM-патчей.
* **Откат:** `transcribe.engine: legacy` + перезапуск роли `transcribe`; схема БД и
  артефакты `.md/.orig.md/.speakers.json` не менялись. Legacy-диаризатор Nemotron-3 в
  default-пакете не поставляется (`bin\DirectML.dll` нет) — для переходного архива
  собирать `build_rust_release.ps1 -LegacyDiarizer`.
* **Лицензии** стека расшифровки (GigaAM MIT, pyannote MIT / community-1 CC BY 4.0,
  wav2vec2 Apache-2.0, Silero MIT, torch/ORT/transformers) — раздел в `NOTICE.md`.

### 2.2 Стек анонимизации (Python-движок, `hds_anonymize`)

С 0.23.0 есть анонимизация/деанонимизация документов (DOCX/XLSX/TXT/MD/XML): NER-модели
(GLiNER PII + Natasha/Slovnet) и база меток в Python-воркере, Rust — клиент, UI-карточка, CLI
`hds anon` и аренда видеопамяти у `llm_host`. Стек **опциональный** и в архив, как и
окружение расшифровки, **не входит**.

* **Код** едет в поставке (`sidecar\hds_anonymize` + `sidecar\hds_sidecar`), **venv — нет**:
  `installers\build_anonymize_sidecar.ps1 -Profile cpu|cuda` (3–6 ГБ; ровно один `onnxruntime`
  в venv: CPU-пин из lock фильтруется при `cuda`, ставится `onnxruntime-gpu`). Идемпотентность —
  маркер `.hds-anonymize-profile` (профиль + Python + sha256 lock), `-Force` пересобирает.
* **Модели** — `installers\fetch_anonymize_models.ps1 -ModelsDir <dir>`: GLiNER PII
  (`knowledgator/gliner-pii-large-v1.0`) в `<models>\anonymize\hf-home` (HF-кэш), navec и
  slovnet `.tar` рядом, манифест `<models>\anonymize-models.json` (ревизии + sha256). Модель
  **публичная**: HF-токен не требуется (`-HfToken` — только для лимитов, не сохраняется).
  `-Offline` работает по локальному кэшу.
* **Данные:** база меток `anonymize.db_path` (`data/anonymize.db`, SQLite WAL) — создаётся первым
  актом, живёт в воркере; выходной каталог `anonymize.output_dir` исключается из индексации
  неявно. Схема БД поиска не меняется — переиндексация не нужна.
* **Проверка на машине:** `hds anon check` (интерпретатор/модели/БД/адрес аренды) и пункт
  `anonymize` в `hds check` (`warn`, пока стек не установлен).
* **GPU:** `anonymize.gpu: auto` → аренда у `llm_host` (`/internal/anon/enter|exit`, роль `anon`);
  недоступный хост → процессор с предупреждением в отчёте, `503 gpu_busy` → акт отклоняется.
* **Откат:** кода в архиве нет изменений схемы поиска; достаточно не устанавливать стек
  (или удалить `sidecar\venv-anonymize` / модели) — остальные функции не затрагиваются.
* **Лицензии** стека (GLiNER, Natasha/navec/slovnet, pymorphy2, python-docx/openpyxl/lxml,
  onnxruntime, torch/transformers) — раздел в `NOTICE.md`; лицензию модели сверяйте по карточке
  на Hugging Face.

## 3. Версионирование

SemVer: тег `vMAJOR.MINOR.PATCH` — он же имя релиза.

- **PATCH** — исправления ошибок, не меняющие поведение;
- **MINOR** — новые функции;
- **MAJOR** — несовместимые изменения (схема БД без миграции, API MCP, требования
  окружения).

Единственный источник версии продукта — `__version__` в `hds/__init__.py`. Джоба
`check-version` в `release.yml` сверяет её с тегом (или с входом `version`) и **падает
при расхождении** — поэтому «забыли бампнуть версию» выясняется до сборки, а не после
публикации.

Релизы и теги **не удаляются** (история версий сохраняется). Повторный выпуск той же
версии — исключение, только вручную:
`gh release delete <тег> --yes --cleanup-tag` (после этого можно выпустить заново).

## 4. Порядок выпуска

1. **Рабочее дерево.** `git status` чист по релизным путям; ничего нужного не удалено
   (см. §1). Всё, на что ссылаются установщики, должно быть **закоммичено**: архив
   исходников собирается `git archive HEAD`.
2. **Локальные проверки** (то же, что делает блокирующая джоба `test-rust`):
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   $env:PYTHONPATH='sidecar'; python -m unittest discover sidecar\tests   # джоба test-python
   # точечно, если правили анонимизацию (модели NER не нужны):
   $env:PYTHONPATH='sidecar'; python -m unittest discover sidecar\tests -p 'test_anonymize_*.py'
   ```
   Мигающие тесты не «глушить» удлинением ожиданий, а чинить детерминированность
   (пример: `waited_ms` быстрого пути очереди — F11, 13.10.2026).
3. **Заметки и версия.** Написать `RELEASE_NOTES_<версия>.md` (с таблицей «что качать» —
   формат в §7) и бампнуть `__version__` в `hds/__init__.py`.
4. **Коммит и пуш ветки.** Убедиться, что `rust.yml` на этой ветке зелёный (ветка
   релиза должна быть в списке `on.push.branches`, сейчас там `agent-privacy-zone`,
   `server-multiuser`, `anonymizer-sidecar` и исторические).
5. **Тег и выпуск** — тег-пуш (канонический путь) или `workflow_dispatch`:
   ```powershell
   git tag v0.28.0
   git push origin v0.28.0            # release.yml сработает на push тега
   gh run watch                       # следить за прогоном

   # либо вручную с указанием ветки:
   gh workflow run release.yml --ref agent-privacy-zone -f version=v0.28.0
   ```
   Ветку указывать обязательно, если релиз делается не из `main`.
6. **Проверка релиза:** на странице релиза все ассеты на месте (Windows-приложение +
   Windows CUDA + Windows Vulkan + клиентский пакет + скрипт + исходники Windows),
   `.sha256.txt` рядом, заметки корректны. Mac-ассетов быть **не должно**. Если чего-то
   не хватает — прогон не «доделывать руками»: перезапустить workflow (см. §7 про
   идемпотентность).

## 5. Джобы `release.yml`

| Джоба | Раннер | Блокирует? | Что делает |
|---|---|---|---|
| `check-version` | ubuntu | да | версия тега/входа = `__version__` в `hds/__init__.py` |
| `test-rust` | ubuntu | да | `fmt --check`, `clippy -D warnings`, `cargo check --workspace --all-targets` (проверка не-Windows веток без запуска тестов). Server-профиль (`cargo check -p hds-cli --no-default-features --features server,anonymize`, V2-1) и джоба `docs` — в `rust.yml`, см. §1 |
| `test-rust-windows` | windows | да | сборка Node-воркера агента + `cargo test --workspace` на поставляемой платформе (Windows-only тесты путей `C:\…` на Linux падают). Server profile check и `server_routes` (в серверной сборке `/api/agent/*` = 404) тоже исполняются в `rust.yml` |
| `test-python` | ubuntu | да | `python -m unittest discover sidecar/tests` (`PYTHONPATH=sidecar`; numpy/PyYAML + python-docx/openpyxl/lxml для набора анонимизации) — извлечение, расшифровка, глоссарий, LLM-валидатор, анонимизация |
| `build-sidecar-windows` | windows | да | самодостаточный sidecar (портативный CPython + `hds_extract` + `hds_transcribe` + `hds_anonymize` + `hds_sidecar` + копия `hds`, `uv`) |
| `build-windows` | windows | да | релизные бинарники, стейджинг `dist\hds-<ver>-windows-x64`, вложенный клиентский пакет (`client/`) + `version.txt` + `profile.txt`, `zip` + `sha256`, smoke (`hds.exe --help`, наличие `client/`, наличие `sidecar\hds_transcribe|hds_sidecar`, каталог `sidecar` с `hds_anonymize` и `transcribe-check --json` → `engine=python`, `anon --help`); needs: test-rust, test-rust-windows, test-python, build-sidecar-windows |
| `fetch-engine-runtime-windows-cuda` | windows | да | рантайм движка по манифесту (sha256) под CUDA → `hds-engine-runtime-windows-x64-cuda.zip` |
| `fetch-engine-runtime-windows-vulkan` | windows | да | то же под Vulkan → `hds-engine-runtime-windows-x64-vulkan.zip` |
| `release` | windows | — | публикует релиз, если **Windows-джобы** успешны (`build-windows` + оба рантайма); здесь же — вложение Windows-клиентского пакета в серверный архив и пересчёт его sha256. Mac-джоб и mac-ассетов нет |

`release` идемпотентен: если релиз уже существует, ассеты перезаливаются
(`gh release upload --clobber`), новый тег не создаётся. При `workflow_dispatch` тег
прибивается к собранному коммиту (`--target $GITHUB_SHA`), а не к вершине default-ветки.

## 6. Ручной выпуск (fallback, без Actions)

Если CI недоступен — собрать локально и залить вручную:

```powershell
# Windows: приложение (sidecar — собранный: -WithSidecar, либо готовый каталог -SidecarDir)
# Профиль поставки — -Profile desktop (по умолчанию; агент и /api/agent/* в сборке) или
# server (--no-default-features --features server,anonymize; профиль пишется в profile.txt).
powershell -File installers\build_rust_release.ps1 -Version 0.28.0 -WithSidecar -Profile desktop

# офлайн-рантаймы движка (оба варианта)
powershell -File installers\fetch_engine_runtime.ps1 -EngineDir dist\engine-cuda   -Backend cuda
powershell -File installers\fetch_engine_runtime.ps1 -EngineDir dist\engine-vulkan -Backend vulkan

gh release create v0.28.0 --title "v0.28.0 - hermes-disk-search" --target <commit> `
  --notes-file RELEASE_NOTES_0.28.0.md dist\hds-0.28.0-windows-x64.zip `
  dist\hds-0.28.0-windows-x64.zip.sha256.txt <…остальные Windows-ассеты…>
```

macOS-сборка вручную не выпускается; `build_rust_release_macos.sh` — legacy.

Резидент держит `target\release\llm_host.exe` — перед релизной сборкой локально:
`llm_host stop` **и** `hds mcp-http stop` (или `-SkipBuild`, если бинарники уже свежие).

## 7. Грабли и запреты

- **«Отказано в доступе (os error 5)» при релизной сборке** — запущен резидент
  (`llm_host.exe`), его exe залочен. Остановить резидент/MCP или собирать `-SkipBuild`.
- **Пользовательские документы правятся только в `README.md`.** `README_SERVER_MULTIUSER.md`
  (блок `docs:server`, главы 23–36) и `installers/client_readme.md` (блок `docs:client`,
  приложение Е) — **генерируемые**: их собирает `tools/docs/build_readme.ps1`, а шапка файла
  говорит об этом читателю. Правка артефакта руками затирается следующей сборкой, а джоба
  `docs` в `rust.yml` падает на `git diff --exit-code`. Порядок: правим `README.md` →
  `powershell -NoProfile -ExecutionPolicy Bypass -File tools/docs/build_readme.ps1` →
  `python tools/docs/check_readme.py` → коммитим мастер и артефакты вместе.
  `README_ANONYMIZATION.md` — тонкая обёртка-указатель на главу 19; содержимое живёт в README.
- **`sidecar` собирается из `hds/*.py`** (`installers/build_sidecar.ps1`): нет модулей —
  сборка падает с «missing module». Локальный `-SidecarDir sidecar` кладёт в архив
  *исходники* воркера без портативного Python — годится только для отладки, для релиза
  нужен собранный sidecar (`-WithSidecar` или артефакт CI).
- **`.venv` без `pyvenv.cfg` — не интерпретатор** (лаунчер падает с «failed to locate
  pyvenv.cfg»): такой venv пропускается, тест mock-воркера скипается, sidecar в dev-режиме
  не поднимется. РЕГРЕССИЯ 13.10.2026 (см. `crates/hds-extract/src/worker.rs`).
- **Клиентский пакет собирается вместе с серверной поставкой** (`build_rust_release*`
  зовёт `build_client_release*` с `-SkipBuild`): он и ассет релиза, и содержимое
  `<корень>/client/` (раздача сервером по `<mcp-path>/client-package.zip`), туда же кладутся
  скрипт `client-install.ps1` (публичная раздача; `.sh` — legacy, в релиз не входит). Версию задаёт `-Version`/тег —
  держите её равной `__version__` (джоба `check-version`).
- **Обёртки серверной установки/обновления обязательны в архиве** (`install-server.cmd`,
  `update.cmd` — корень репозитория рядом с `setup.cmd`; macOS-обёртки `installers/*.command`
  остаются legacy и в релиз не входят). Они снимают MotW/карантин, находят корень установки
  через `bin\hds.exe service root` (корень читается из `binPath` SCM-службы; чистая логика —
  `hds_core::service::install_root_*` с тестами) и передают версию из `version.txt`, чтобы
  обновление было «распаковал → запустил один файл» (иначе `.ps1` из интернета блокируется
  политикой `RemoteSigned`). `build_rust_release.ps1` **падает**, если их нет в стейджинге.
- **Установка обязана оставаться пригодной к обновлению и откату.** Точки запуска (SCM
  `binPath`, задания Планировщика, ярлык на рабочем столе) хранят **абсолютный** путь, а
  обновление подменяет только каталог версии за указателем `app\current`. Поэтому:
  * `installers/install_server.ps1` при установке в корень, отличный от распакованного
    архива, укладывают поставку по версиям (`app\<ver>` + `app\current`) и регистрируют роли
    на `app\current\bin` (иначе первое обновление не сменило бы работающие файлы — инцидент
    16.10.2026, релиз 0.20.3);
  * `installers/update.ps1` перед запуском служб **перерегистрирует** точки запуска: службы —
    `sc config` через `<app\current>\bin\hds.exe service install` (+ повторный пин `HDS_CONFIG`),
    задания автозапуска и ярлык — пересоздаёт из `app\current`.
  Приёмка релиза: `hds check` — пункт `layout` без `warn`; `sc.exe qc hermes-disk-search-ui`
  показывает `app\current\bin\hds.exe`; статические тесты
  `crates/hds-cli/tests/install_server_parity.rs` (`update_ps1_repoints_launch_points`,
  `installers_lay_out_the_version`) и юниты `hds_core::service` (`exe_path_parsers…`,
  `task_xml_command_is_parsed`), `hds_index::diag::layout_check…`.
- **Клиентский пакет — только Windows** (`hds-client-<ver>-windows-x64.zip`): его собирает
  `build_client_release.ps1 -SkipBuild` внутри серверной сборки, а шаг
  «Embed the Windows client package into the server archive» в `release.yml` вкладывает его
  в `client/` и пересчитывает `sha256` архива. Для ручной проверки раздачи платформу можно
  указать явно (`…/mcp/client-package.zip?platform=windows-x64`), но другого пакета в релизе нет.
- **Рантайм движка собирается только с явным `-Backend`**: на раннере без NVIDIA режим
  `auto` выбирает Vulkan — так в v0.17.0 в `hds-engine-runtime-windows-x64-cuda.zip` лежал
  Vulkan-рантайм (~86 МБ вместо ~570 МБ). Джоба `fetch-engine-runtime-windows` идёт
  матрицей `cuda`/`vulkan` именно поэтому.
  **Если upstream-ассеты недоступны** (так случилось 22.11.2026: 404 на v1.15), манифест
  должен указывать на зеркало в нашем репозитории (`engine-runtime-v1.15`): обновлять
  URL и sha256 **вместе**, иначе установщик отвергнет архив по контрольной сумме.
  Ассеты рантайма в самом релизе продукта CI пакетирует заново (`Compress-Archive`),
  поэтому их sha256 **не равен** манифесту — сверять хеш нужно с зеркалом
  (`engine-runtime-v1.15`), а установщик всегда качает архив по манифесту.
- **Серверная поставка — отдельный профиль сборки (B-4, V2-1).** `build_rust_release.ps1`
  принимает `-Profile desktop|server`: `server` собирает `hds-cli` как
  `--no-default-features --features server,anonymize` (вкладка «Агент» и маршруты
  `/api/agent/*` компилируются из сборки), остальные бинари — отдельным вызовом `cargo`.
  Профиль пишется в `profile.txt` в корне архива; `install_server.ps1`/`.command` читают
  его и предупреждают, когда desktop-поставку ставят в роли сервера. Обычная поставка
  (релизный ассет) — `desktop`. Добавлять `--features desktop` в server-команду нельзя
  (фичи не аддитивны: `--no-default-features` их отключает).
- **Не выпускать с красными тестами** и не «глушить» мигающие тесты: `test-rust`
  блокирует выпуск, а мигание почти всегда означает гонку/тайминг в продукте.
- **Сборка релиза — только Windows, но код остаётся кросс-платформенным.** Блокирующая
  `test-rust` идёт на ubuntu (fmt/clippy/`cargo check --all-targets`) и компилирует
  не-Windows ветки; тесты воркспейса гоняет `test-rust-windows` на Windows. Mac-джобы нет.
  Платформенно-зависимую ветку (`#[cfg(windows)]`, `#[cfg(not(windows))]`) нельзя
  «проверить только на Windows»: вызов windows-only функции из общего кода (`E0425`) и
  перемещение значения в unix-ветке (`E0382`) вылезают именно на ubuntu-джобе. Не уверены —
  не гейтите вызов условной компиляцией, а дайте явную реализацию под `#[cfg(not(windows))]`.
  Официальной поддержки macOS нет: mac-код компилируется, но не поставляется и не тестируется
  на живой машине.
- **Тесты не должны опираться на блокировки внутри одного процесса**: SQLite в одном
  процессе отдаёт `SQLITE_BUSY` без вызова busy-handler (защита от deadlock) — тест,
  который «держит слот блокировкой БД», на Linux становится недетерминированным
  (пример: держатель вынесен в отдельный процесс, см. `queue_socket.rs`).
- **Идемпотентность**: ассеты не перезаписывать руками — у `release` есть
  `gh release upload --clobber`; повторный запуск workflow безопасен.
- **Заметки на русском**, разделы: новые функции, исправления, требования к обновлению
  (например «после смены модели запустите `index --full`»). Рядом со списком ассетов —
  таблица **«Файл / Нужен? / Что это»**:
  * обязателен только `hds-<ver>-windows-x64.zip`; проверка sha256 — по желанию;
  * `hds-engine-runtime-windows-x64-{cuda,vulkan}.zip` — только для **офлайн-установки**
    (обычный установщик качает рантайм движка сам по
    `runtime-manifests/engine-manifest.json`, выбирая CUDA или Vulkan по машине);
  * модели (LLM/whisper/CLIP ONNX) и sidecar в архив не входят — ставятся при установке;
  * архивы исходников рядовому пользователю не нужны.
  README остаётся каноническим источником этой таблицы; в заметках — та же таблица, чтобы
  не искать её по документации.
- **Workflow никогда не удаляет** прежние релизы и теги.
- **macOS-подписи и нотаризации нет** — релиз под Mac не выпускается. Legacy-скрипты
  (`install_macos.command`, `codesign`) остаются для разработчиков; в ассеты не попадают
  и в `RELEASE_NOTES` не упоминаются.
- **Откат**: `git revert` + повторный запуск workflow с новым PATCH.


