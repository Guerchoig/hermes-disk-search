# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза G: гигиена, конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза G (V2-35…V2-38).
> База: **`HEAD b8ee0896`** (ветка `agent-privacy-zone`, после фаз A–F; отчёт и приёмка F —
> [`…_PHASE_F.md`](ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md) §9).
> Все факты ниже **проверены на этой машине**: чтение кода, AST-разбор `file_parser.py` (граф имён и импортов),
> прогон Python-набора двумя интерпретаторами, `git ls-files`, запуск `tools/gen_project_map.ps1`,
> `tools/docs/check_readme.py` (разбор исходника), `installers/*.ps1` (как копируется пакет сайдкара).
> Номера строк — на `b8ee0896`; функцию искать по имени.
> Автор — архитектор. Исполнитель идёт по §4 пошагово, расхождения с кодом фиксирует в §9 (по образцу фаз E/F).
>
> **Статус: исполнена и принята (08.12.2026).** Шаги и коммиты — §9; приёмка фазы — §9.1.
> Итог: `sidecar/hds_anonymize/file_parser/` — пакет из 5 модулей, 91 служебный `*.md` в `docs/archive/`,
> `PROJECT_MAP.md` перегенерирован (18 крейтов, 277 рёбер), `BACKLOG.md` пополнен «не вошедшим» и
> B-15…B-17. Python 335 OK (skipped=2); Rust 1076 passed / 0 failed / 14 ignored (без изменений к фазе F).

---

## 0. Что принято из фаз A–F и как это влияет на фазу G

| Итог A–F | Что значит для G |
|---|---|
| Фазы A–E закрыты, F закрыта (`bdb9c9f6`, приёмка — 1076 passed / 0 failed / 14 ignored) | Фаза G — **последняя** в V2. Rust-код она не меняет: ни одного `.rs` не редактируется, `Cargo.toml`/`Cargo.lock` не трогаются |
| Появились крейты `hds-platform` (V2-6), `hds-diag` (V2-14), `hds-llama-tools` (V2-26) | `PROJECT_MAP.md` описывает граф **до** этих фаз: 15 крейтов, `hds-search → hds-index`, `hds-index → agent/anonymize`, а раздел называется `crates/parity`, хотя описывает `tools/parity/spikes` → V2-38 обязателен, а не «косметика» |
| Фазы A–F дописали в корень ~10 новых `*.md` (планы фаз, отчёты) | Корень вырос до **180** `*.md` — V2-37 закрывает именно это |
| Фаза D: `hds-ui/src/lib.rs` 2428 → 379 строк; V2-30: `agent_sync` в `hds-app` | В `PROJECT_MAP.md` остались прежние пути (`crates/hds-cli/src/cmd/agent_sync.rs`, строки 50, 362, 395, 1866) — правит V2-38 |
| Фаза B: `hds_core::http_server`; G — не про HTTP | Никаких `Reply`/`ServiceReply` G не касается |
| Dev-машина: процессы `llm_host`/`hds watch`/`mcp-http`/`ui` можно останавливать | Для G не требуется: релиз не собирается, Python-набор идёт без моделей |

**Порядок внутри фазы G:** V2-35 → V2-36 (пакет `file_parser`), V2-37 → V2-38 (документация).
Ветки файлов не пересекаются: 35/36 — `sidecar/`, 37/38 — корень и `docs/`. Один исполнитель, последовательно.

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| **V2-35** (`file_parser.py` → пакет, `models.py`, `cells.py`) | **выполнимо, с двумя поправками к тексту V2** | `file_parser.py` — 2081 строка, UTF-8 **с BOM** (учесть при чтении/записи); блок ячеек — ровно 10 имён на строках 36–186 (`_normalize_line` 36, `_cell_to_line` 42, `_restore_cell_value` 49, `_fmt_cell_value` 77, `_CURRENCY_IN_FORMAT_RE` 102, `_currency_from_format` 110, `_group_digits` 120, `_render_numeric_cell` 130, `_xlsx_cell_text` 164, `_rows_to_markdown` 175). **Внешних ссылок у блока нет ни одной** (AST), т.е. `cells.py` — чистый лист. **Поправки:** (1) `from .cells import *` из V2-35 не сработает — **все** имена блока начинаются с `_`; (2) `from .settings` в подпакете указывает на несуществующий `file_parser.settings` — нужен `from ..settings` (проверено сухим прогоном, §11.1 п. 13) |
| **V2-36** (`docx_xml.py`, `images.py`) | **выполнимо, границы подтверждены** | Граф зависимостей (AST): `docx_xml → cells` (`_normalize_line`, `_rows_to_markdown`); `images → docx_xml` (`_PIC_TAG`, `_BLIP_TAG`, `_IMAGEDATA_TAG`, `_drop_orphan_media`) и **больше ничего**; `FileParser` (674–1113) и `FileAssembler` (1746–2081) — на `cells` + `docx_xml` + `ParsedContent`. Циклов не возникает: `cells` — лист, `docx_xml` не импортирует пакет, `settings.py` не импортирует `file_parser` (`logging/os/sys/pathlib` только) |
| **V2-37** (архив служебных `*.md`) | **выполнимо, но объём другой** | К переносу **91** файл, а не «~150»: `RELEASE_NOTES_*` (49) и `PLAN_*` (22) по самому плану остаются. Корень на `b8ee0896` — 180 `*.md`; файл этого плана добавляет 181-й и сам попадает в keep-набор. Кода-ссылок на переносимые имена **нет** (`git grep` по `*.rs *.py *.ps1 *.yml *.cmd *.sh *.toml *.spec *.json` — пусто), `include_str!` на `*.md` — нет. `check_readme.py` правок **не требует** (см. §2 п. 6). Установщики и CI от корневых `*.md` не зависят |
| **V2-38** (`PROJECT_MAP.md`, `BACKLOG.md`) | **выполнимо** | `tools/gen_project_map.ps1` отрабатывает за ~1 мин и пишет **5** файлов (`tree.md`, `types.md`, `uses.md`, `deps.md`, `portable.md`) — шапка скрипта обещает 3 из них; на `b8ee0896` он видит 944 файла, 18 крейтов. Устаревшие места карты перечислены в §2 п. 10 |

**Блокирующих препятствий нет.** Отклонения от буквы V2 — в §2; каждое либо упрощает шаг, либо закрывает
найденную ловушку.

---

## 2. Расхождения плана V2 с кодом и принятые решения

1. **`from .cells import *` (V2-35) не работает.** Все 10 имён блока начинаются с `_`, а `import *` без
   `__all__` экспортирует только имена без подчёркивания. Решение: **явный список** импортов в `__init__.py`
   (§4, V2-35 п. 4); `__all__` не заводим — пакет внутренний.

2. **`ParsedContent` и версия парсера переезжают в `models.py`.** `ParsedContent` — стр. 27–33 (декоратор
   `@dataclass` на 27, класс 28–33), а
   `PARSER_VERSION` / `ANON_MARKER_PREFIX` / `ANON_MARKER` — стр. 662–671 (лежат в середине файла, между
   `_scrub_hyperlink_targets` и `FileParser`; в тексте V2-35/36 они не упомянуты). Если оставить класс в
   `__init__.py`, он обязан быть определён **до** импорта подмодулей, иначе при импорте пакета получим либо
   `NameError`, либо цикл `__init__ → docx_xml → …`. Дешевле и чище — лист `models.py` без зависимостей;
   `__init__` реэкспортирует все четыре имени, публичная поверхность не меняется.

3. **Точные границы, снятые AST** (резать по ним, а не по «примерным» диапазонам V2):
   - `models.py` ← 27–33 (`@dataclass` + `ParsedContent`) + 662–671 (комментарий + `PARSER_VERSION`,
     `ANON_MARKER_PREFIX`, `ANON_MARKER`).
   - `cells.py` ← 36–186: 10 имён (перечислены в §1).
   - `docx_xml.py` ← 189–660: `_nearest_txbx` (189) … `_scrub_hyperlink_targets` (617–660) + константы
     `_W15_NS` (321), `_PIC_TAG` (447), `_BLIP_TAG` (448), `_IMAGEDATA_TAG` (449), `REMOVE_HF_IMAGES` (453–455).
     `_nearest_txbx` **обязан** ехать сюда — его зовёт `_docx_hf_objects`.
   - `images.py` ← 1116–1742: `_paragraph_image_nodes` … `restore_images` + константы `_XDR_NS`, `_A_NS`,
     `_R_NS`, `_XLSX_MAIN_NS`, `_XDR_ANCHORS` (1180–1188), `_IMAGE_LABEL_RE`, `_MARKER_LINE_RE`,
     `_DOCPROPS_PARTS`, `_MARKER_IN_XML_RE` (1525–1531).
   - `__init__.py` ← остаток: `FileParser` (674–1113) + `FileAssembler` (1746–2081) + шапка/импорты/реэкспорты.

4. **Импорты будущих модулей — готовый список** (посчитан по фактическому использованию, не «на глаз»):

   | Модуль | Импорты (кроме внутренних `from .…`) |
   |---|---|
   | `models.py` | `from dataclasses import dataclass, field` |
   | `cells.py` | `re`, `from datetime import date, datetime`, `from typing import Optional` |
   | `docx_xml.py` | `io, os, re, zipfile, posixpath`, `xml.etree.ElementTree as ET`, `from pathlib import Path`, `from typing import Optional`, `from lxml import etree as _lxml`, `from docx import Document`, `from docx.oxml.ns import qn`, `from openpyxl import load_workbook`, `from ..settings import logger` |
   | `images.py` | `io, re, zipfile, posixpath`, `from pathlib import Path`, `from typing import Optional`, `from lxml import etree as _lxml`, `from docx import Document`, `from docx.oxml.ns import qn`, `from openpyxl import load_workbook`, `from ..settings import logger` |
   | `__init__.py` | из шапки остаются: `import io`, `xml.etree.ElementTree as ET`, `from pathlib import Path`, `from typing import Optional`, `from docx import Document`, `from docx.oxml.ns import qn`, `from docx.table import Table`, `from docx.text.paragraph import Paragraph`, `from openpyxl import load_workbook`, `from ..settings import logger` |

   Минимальность проверить компилятором: неиспользуемый импорт в новом модуле — замечание от `ruff`/`flake8`
   в чужих руках, а в этом проходе Python-линтера нет.

5. **`ANON_MARKER` нужен снаружи.** `handlers.py:22–31` импортирует `ANON_MARKER`, `FileAssembler`, `FileParser`,
   `image_map_for_path`, `read_anon_marker`, `restore_doc_props`, `restore_images`, `strip_body_images`;
   тесты — `read_anon_marker`, `FileParser`, `ANON_MARKER`, `image_map_for_path`
   (`test_anonymize_agent_mode.py:23`, `test_anonymize_roundtrip.py:23`, `test_anonymize_xml.py:20`), а
   `test_anonymize_reverse.py:28` берёт пакет как модуль (`from hds_anonymize import file_parser`).
   Всё это обязано остаться доступным по прежним путям — через реэкспорт в `__init__.py`.

6. **`check_readme.py` менять не нужно** (V2-37 предполагал правку). По исходнику: проверяются только
   `TARGET_GLOBS` (`README*.md`, `NOTICE.md`, `RELEASING.md`, `setup.ps1`, `update.ps1`, `installers/*`,
   `crates/**/*.rs`, `.github/workflows/*.yml`, `tools/docs/*`), а упоминания документов ловятся регуляркой
   `DOC_FILE`, в которую входят `README*`, `NOTICE`, `RELEASING`, `STATUS`, `client_readme`,
   `MIGRATION_PLAN_RUST`, `PLAN_*`. Переносимые имена (`AGENT_*`, `M*_*`, `DIARIZATION_*`,
   `PYTHON_SIDECAR_*`, `ARCHITECTURE_REFACTOR_{HANDOFF,STEPS}*`, `PHASE_*_HANDOFF_PROMPT`) под неё **не
   попадают** → CI промолчит. Следствие, обратное: `MIGRATION_PLAN_RUST.md` переносить **нельзя** (он в
   `DOC_FILE` и упомянут в README) — в keep-наборе §4 V2-37 его не было, добавляем.
   Плюс одна строка в докстринг `check_readme.py` («служебные документы — `docs/archive/`») — по желанию.


7. **Установщики копируют пакет рекурсивно — подкаталог попадёт в поставку.**
   `installers/build_sidecar.ps1:75–83` и `installers/build_anonymize_sidecar.ps1:68–75` делают
   `Copy-Item (Join-Path $src "*") $dst -Recurse -Force`; `installers/sidecar_common.ps1:238–256`
   (`Copy-SidecarTree`) — то же для `hds_sidecar`/`hds_transcribe`. **Встроенная проверка уже есть:**
   `build_sidecar.ps1:110–120` (`-SelfTest`) импортирует `hds_anonymize.worker` → `handlers` → `file_parser`
   и падает, если подкаталог забыт.

8. **`release.yml` smoke перечисляет только `worker.py`/`requirements.lock`**
   (`.github/workflows/release.yml:189–200`) — пакет целиком он не проверяет. Одна строка
   `sidecar\hds_anonymize\file_parser\__init__.py` в этом списке — дешёвая страховка. Шаг V2 CI не трогает →
   вынесено в §8 (вопрос владельцу); без решения — не делать.

9. **Python-набор на этой машине:** системный `python` (3.14.6) даёт **5 падений / 14 skipped** из 335 — нет
   `pymorphy2` (морфология agent-режима). `sidecar/venv-anonymize/Scripts/python.exe` (3.12.14, тот же, что в
   CI-джобе `test-python`) — **335 OK, skipped=2**. Приёмка V2-35/36 — по venv-интерпретатору; системный
   прогон фиксируется как окружение, не регрессия.

10. **`PROJECT_MAP.md` устарел в конкретных местах** (не править целиком вручную — генерировать):
    - §0, стр. 30: «Крейтов Rust — 15» → **18**; стр. 31: «907 файлов» → **944** (`rs` 335, `py` 123,
      `md` 203, `ps1` 50).
    - §1.1, стр. 50: демон зеркала — уже `crates/hds-app/src/agent_sync.rs` (V2-30), не `hds-cli/src/cmd/`.
    - §2: нет разделов `hds-platform`, `hds-diag`, `hds-llama-tools`; раздел называется `crates/parity`, хотя
      описывает `tools/parity/spikes` (4 файла, 226 строк; вне воркспейса — `exclude = ["tools/parity/spikes"]`
      в корневом `Cargo.toml`) — **переименовать раздел**, не удалять.
    - §4.1: генератор берёт и `[dev-dependencies]`, поэтому `hds-search | … hds-index` — формально верно, но
      подать надо как «`hds-index` только в `[dev-dependencies]` (V2-13)», иначе карта противоречит §2.2 плана.
    - §2, стр. 362, 395, 1866: пути `crates\hds-cli\src\cmd\agent_sync.rs` и `tests\agent_sync.rs` — сверить.
    - §4.1 (стр. 1734 и рядом): граф до фаз A–E — `hds-search → hds-index`, `hds-index → hds-agent/anonymize`,
      `hds-ui → hds-agent/hds-search`, строка `parity`.
    - §4.3/§5.2 god-objects: по генератору сейчас `hds-agent::mirror` (1952), `hds-index::autotranscribe`
      (1575), `hds-app::agent_session` (1491), `hds-llama::host::roles` (1426), `hds-core::config` (1325).

11. **`gen_project_map.ps1` пишет 5 файлов, а в шапке обещано 3** (стр. 3–7 скрипта): `tree.md`, `types.md`,
    `uses.md`, `deps.md`, `portable.md`. Исполнитель V2-38 ищет `api.md`, которого нет: `types.md` —
    публичные типы, `uses.md` — `pub use`, `deps.md` — граф. Поправить шапку (4 строки комментария, код не
    меняется) — часть V2-38.

12. **Кириллическое имя в переносе.** `Анализ_рефакторинга_анонимизации.md` есть в списке к переносу, но
    `git ls-files` по умолчанию отдаёт его как `"\320\220…"` (`core.quotepath=true`) — с таким значением
    `git mv` создаст мусорное имя. Все команды §4 (V2-37) используют `git -c core.quotepath=false`.

13. **`from .settings import logger` внутри подпакета не работает — нужен `from ..settings`.** Пока
    `file_parser` был модулем, `.settings` означал `hds_anonymize.settings`. В подпакете та же строка
    разрешается как `hds_anonymize.file_parser.settings` → `ModuleNotFoundError`. Найдено сухим прогоном
    (§11.1 п. 13): в `models/cells/docx_xml/images/__init__` — **две точки**, `from ..settings import logger`.
    Прочие относительные импорты правильные: внутри подпакета `from .cells …`, `from .docx_xml …`,
    `from .models …` — одна точка.

---

## 3. Порядок и коммиты

```text
refactor(sidecar): V2-35 — file_parser: пакет, models.py, cells.py
refactor(sidecar): V2-36 — file_parser: docx_xml.py, images.py
docs(repo):        V2-37 — служебные *.md в docs/archive/ (91 файл)
docs(plan):        V2-38 — PROJECT_MAP и BACKLOG под фактическое состояние
```

Жёстко: **V2-35 → V2-36** (один пакет) и **V2-37 → V2-38** (BACKLOG правится в обоих шагах).
Ветки 35/36 (`sidecar/`) и 37/38 (корень, `docs/`) не пересекаются ни одним файлом.

**Приёмка на каждом шаге:**

```powershell
# V2-35, V2-36 (Python; интерпретатор — venv 3.12, как в CI)
$env:PYTHONPATH = (Resolve-Path 'sidecar').Path
& sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests      # 335 OK (skipped=2)
& sidecar\venv-anonymize\Scripts\python.exe -m compileall -q sidecar\hds_anonymize\file_parser
# V2-37, V2-38 (документация; Rust не менялся)
python tools/docs/check_readme.py                                                  # exit 0
powershell -NoProfile -ExecutionPolicy Bypass -File tools/docs/build_readme.ps1
git diff --exit-code -- README_SERVER_MULTIUSER.md installers/client_readme.md      # пусто
cargo check --workspace                                                             # регрессия include_str!
```

Полный БП из V2 §3.0 (`fmt`/`clippy`/`test`) — **один раз в конце фазы**: G не меняет ни строки Rust,
`cargo test --workspace` обязан остаться на базовой линии фазы F (**1076 passed / 0 failed / 14 ignored**).

---


## 4. Шаги

### V2-35. `file_parser.py` → пакет: `models.py` + `cells.py`

**Файлы:** `git mv sidecar/hds_anonymize/file_parser.py sidecar/hds_anonymize/file_parser/__init__.py`;
создать `sidecar/hds_anonymize/file_parser/models.py`, `…/cells.py`. `handlers.py`, `worker.py`, тесты и
`installers/*` **не правятся** (пути импорта те же). `requirements.lock` не меняется.

**1. Подготовка.** Удалить неотслеживаемый байткод старого модуля, иначе трейсбеки после переноса будут
показывать старый путь:

```powershell
Remove-Item -Recurse -Force sidecar\hds_anonymize\__pycache__ -ErrorAction SilentlyContinue
# git mv не создаёт каталог назначения («fatal: destination directory does not exist») — создать заранее
New-Item -ItemType Directory -Force sidecar\hds_anonymize\file_parser | Out-Null
git mv sidecar/hds_anonymize/file_parser.py sidecar/hds_anonymize/file_parser/__init__.py
Get-ChildItem sidecar\hds_anonymize\file_parser            # ожидается один __init__.py
```

**2. `models.py`** — новый файл, перенос 1:1 (файл-источник — UTF-8 с BOM; писать новый тоже в UTF-8):

```python
"""Модель результата парсинга и версия маркера (V2-35, PHASE_G).

Маркер пишется в свойства анонимизированной копии (DOCX: docProps/core.xml ->
comments; XLSX: keywords). Повторная анонимизация неизменённого исходника
переиспользует копию ТОЛЬКО при совпадении версии.
"""
from dataclasses import dataclass, field


@dataclass
class ParsedContent:
    ...                      # перенос стр. 27–33 без изменений (с декоратором)


# Версия экстрактора/сборщика (перенос стр. 662–671 без изменений).
PARSER_VERSION = "3"
ANON_MARKER_PREFIX = "anonymizer_proxy/parser:"
ANON_MARKER = ANON_MARKER_PREFIX + PARSER_VERSION
```

**3. `cells.py`** — перенос стр. 36–186 целиком (10 имён: `_normalize_line`, `_cell_to_line`,
`_restore_cell_value`, `_fmt_cell_value`, `_CURRENCY_IN_FORMAT_RE`, `_currency_from_format`, `_group_digits`,
`_render_numeric_cell`, `_xlsx_cell_text`, `_rows_to_markdown`). Импорты — ровно три: `import re`,
`from datetime import date, datetime`, `from typing import Optional`. Тела не менять; порядок объявлений —
исходный (нижние функции зовут верхние).

**4. `__init__.py`** — шапку заменить на блок ниже и вырезать переехавшее. `FileParser` (бывш. 674–1113) и
`FileAssembler` (бывш. 1746–2081) остаются здесь, тела — без правок (V2-35/36):

```python
"""Парсеры файлов для извлечения текста (пакет: V2-35/V2-36).

Раскладка: `models` — ParsedContent и версия маркера, `cells` — ячейки XLSX,
`docx_xml` — DOCX/XML: метаданные, комментарии, колонтитулы, вложенные таблицы,
`images` — картинки и их возврат. Здесь — FileParser и FileAssembler.
"""
import io
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Optional

from docx import Document
from docx.oxml.ns import qn
from docx.table import Table
from docx.text.paragraph import Paragraph
from openpyxl import load_workbook

from ..settings import logger

from .models import ANON_MARKER, ANON_MARKER_PREFIX, PARSER_VERSION, ParsedContent
from .cells import (
    _fmt_cell_value,
    _normalize_line,
    _restore_cell_value,
    _rows_to_markdown,
    _xlsx_cell_text,
)
```

`_cell_to_line`, `_currency_from_format`, `_group_digits`, `_render_numeric_cell`, `_CURRENCY_IN_FORMAT_RE`
в `__init__.py` **не импортируются** — их никто, кроме `cells.py`, не зовёт (проверено AST).
`from dataclasses import dataclass, field` из шапки уходит (переехал в `models.py`).

**Приёмка:**

```powershell
$env:PYTHONPATH = (Resolve-Path 'sidecar').Path
& sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests     # 335 OK (skipped=2)
& sidecar\venv-anonymize\Scripts\python.exe -m compileall -q sidecar\hds_anonymize\file_parser
& sidecar\venv-anonymize\Scripts\python.exe -c "from hds_anonymize.file_parser import ANON_MARKER, PARSER_VERSION, ParsedContent, FileParser, FileAssembler, read_anon_marker, image_map_for_path, strip_body_images, restore_images, restore_doc_props; print('ok', ANON_MARKER, PARSER_VERSION)"
& sidecar\venv-anonymize\Scripts\python.exe -c "import hds_anonymize.worker; print('worker ok')"
Get-ChildItem sidecar\hds_anonymize\file_parser -Filter *.py | % Name              # __init__, models, cells
git status --short                                                                 # только sidecar/
```

Прогон системным `python` 3.14 даст 5 падений по морфологии (§2 п. 9) — это не регрессия; в отчёте
указать оба результата.

---


### V2-36. `file_parser` → `docx_xml.py` и `images.py`

**Файлы:** создать `sidecar/hds_anonymize/file_parser/docx_xml.py`, `…/images.py`; изменить `…/__init__.py`.
`FileParser` и `FileAssembler` остаются в `__init__.py`.

**1. `docx_xml.py` — перенос стр. 189–660** (`_nearest_txbx` … `_scrub_hyperlink_targets`) **вместе с
константами**: `_W15_NS` (321), `_PIC_TAG` (447), `_BLIP_TAG` (448), `_IMAGEDATA_TAG` (449),
`REMOVE_HF_IMAGES` (453–455). Импорты:

```python
import io
import os
import posixpath
import re
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path
from typing import Optional

from docx import Document
from docx.oxml.ns import qn
from lxml import etree as _lxml
from openpyxl import load_workbook

from ..settings import logger
from .cells import _normalize_line, _rows_to_markdown
```

Порядок переноса — исходный: `_nearest_txbx` → `_scrub_docx_metadata` → … → `_strip_hf_images` →
`_drop_orphan_media` → `_scrub_hyperlink_targets`. `_nearest_txbx` обязана остаться здесь: её зовёт
`_docx_hf_objects` (та же «сильная» группа).

**2. `images.py` — перенос стр. 1116–1742** (`_paragraph_image_nodes` … `restore_images`) вместе с
константами `_XDR_NS`, `_A_NS`, `_R_NS`, `_XLSX_MAIN_NS`, `_XDR_ANCHORS` (1180–1188), `_IMAGE_LABEL_RE`,
`_MARKER_LINE_RE`, `_DOCPROPS_PARTS`, `_MARKER_IN_XML_RE` (1525–1531). Импорты:

```python
import io
import posixpath
import re
import zipfile
from pathlib import Path
from typing import Optional

from docx import Document
from docx.oxml.ns import qn
from lxml import etree as _lxml
from openpyxl import load_workbook

from ..settings import logger
from .docx_xml import _BLIP_TAG, _IMAGEDATA_TAG, _PIC_TAG, _drop_orphan_media
```

Больше из `docx_xml` модулю ничего не нужно (AST: ровно эти четыре имени); `cells` ему не нужны вовсе.

**3. `__init__.py`** — добавить импорт перенесённого и объявить публичную поверхность пакета. Блок импортов
после `from .cells import (…)`:

```python
from .docx_xml import (
    REMOVE_HF_IMAGES,
    _comments_element,
    _docx_hf_objects,
    _drop_orphan_media,
    _emit_nested_cell_paras,
    _p_element_text,
    _resolve_nested_cell,
    _scrub_docx_metadata,
    _scrub_hyperlink_targets,
    _scrub_people_xml,
    _set_paragraph_text,
    _strip_hf_images,
    _table_to_markdown_deep,
    _txbx_para_elements,
    read_anon_marker,
)
from .images import (
    image_map,
    image_map_for_path,
    restore_doc_props,
    restore_docx_images,
    restore_images,
    restore_xlsx_images,
    strip_body_images,
)

# Публичная поверхность пакета: по этим именам импортируют handlers.py и sidecar/tests.
__all__ = [
    "ANON_MARKER", "ANON_MARKER_PREFIX", "PARSER_VERSION", "ParsedContent",
    "FileParser", "FileAssembler", "read_anon_marker",
    "image_map", "image_map_for_path", "strip_body_images",
    "restore_doc_props", "restore_docx_images", "restore_xlsx_images", "restore_images",
]
```

`__all__` здесь не для `import *`, а чтобы реэкспорты были явными (Python-линтера в проекте нет — `pyproject.toml`
отсутствует, `ruff`/`flake8` не настроены) и чтобы случайно не потерять имя при следующей правке.

**4. Что менять нельзя:** `ANON_MARKER` остаётся в `models.py` (его пишет `FileAssembler`, а не DOCX-чистка);
`PARSER_VERSION` не инкрементировать — версия маркера входит в имена файлов копий и в проверки переиспользования.

**Приёмка:**

```powershell
$env:PYTHONPATH = (Resolve-Path 'sidecar').Path
& sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests     # 335 OK (skipped=2)
& sidecar\venv-anonymize\Scripts\python.exe -m compileall -q sidecar\hds_anonymize\file_parser
& sidecar\venv-anonymize\Scripts\python.exe -c "from hds_anonymize.file_parser import *; print(len(__all__) if '__all__' in dir() else 'no __all__')"
& sidecar\venv-anonymize\Scripts\python.exe -c "import hds_anonymize.worker; print('worker ok')"
Get-ChildItem sidecar\hds_anonymize\file_parser -Filter *.py | % Name
# __init__, models, cells, docx_xml, images (5 файлов)
(Get-Content sidecar\hds_anonymize\file_parser\__init__.py).Count                     # ~800 (FileParser + FileAssembler)
git --no-pager grep -n 'file_parser.py' -- 'sidecar' '*.md'                           # только исторические упоминания
```

Проверка «пакет собран правильно» без прогона тестов (быстро, ловит забытый реэкспорт):

```powershell
& sidecar\venv-anonymize\Scripts\python.exe -c "import sys; sys.path.insert(0,'sidecar'); import hds_anonymize.handlers as h; print('handlers ok', h.FileParser.__module__)"
```

Ожидается `handlers ok hds_anonymize.file_parser` — т.е. класс пришёл из пакета, а не из старого модуля.

---


### V2-37. Служебные `*.md` → `docs/archive/`

**Файлы:** `git mv` 91 документа из корня в `docs/archive/` (каталог новый); создать `docs/archive/README.md`
(индекс архива); изменить `README.md`, `PROJECT_MAP.md`, `ARCHITECTURE_REFACTOR_BACKLOG.md`.
`tools/docs/check_readme.py` — **не требуется** (§2 п. 6).

**1. Список к переносу получается из правил, а не из памяти** (полный список на `b8ee0896` — Приложение А):

```powershell
# core.quotepath=false обязателен: иначе кириллическое имя придёт как "\320\220…" (§2 п. 12)
$all  = git -c core.quotepath=false ls-files -- '*.md' | Where-Object { $_ -notmatch '/' }
$keep = $all | Where-Object {
    $_ -match '^(README|PROJECT_MAP|STATUS|RELEASING|NOTICE|RELEASE_NOTES_|PLAN_|MIGRATION_PLAN_RUST|ARCHITECTURE_REFACTOR_PLAN\.md$|ARCHITECTURE_REFACTOR_PLAN_V2|ARCHITECTURE_REFACTOR_BACKLOG|ARCHITECTURE_REFACTOR_DEFECTS)'
}
$move = $all | Where-Object { $keep -notcontains $_ }
$all.Count      # 181 после коммита этого плана (180 на b8ee0896)
$keep.Count     # 90 (89, если файл плана ещё не в git)
$move.Count     # 91 — от плана не зависит
if ($move.Count -ne 91) { throw "список изменился: сверить с Приложением А" }
New-Item -ItemType Directory -Force docs\archive | Out-Null
foreach ($f in $move) { git mv -- $f "docs/archive/$f" }
git status --short | Select-String '^R' | Measure-Object -Line      # 91 переименование
```

Если `git mv` на кириллическом имени всё же спотыкается — выполнить этот один файл в Git Bash
(`git mv "Анализ_рефакторинга_анонимизации.md" docs/archive/`) и вернуться в PowerShell. Переименовывать
файлы при переносе **нельзя**: имена — это и есть ссылки из замороженных документов.

**2. Что переносится (91, категории не пересекаются):**

| Категория | Файлов | Пример |
|---|---:|---|
| `AGENT_*` — фазы A0…A6 агентской ветки | 30 | `AGENT_A5_REPORT.md`, `AGENT_A6_STAGES.md` |
| `M[1-9]_*` — HANDOFF/CODE_REVIEW этапов M1…M9 | 26 | `M4_CODE_REVIEW.md`, `M8_HANDOFF_PROMPT_3.md` |
| `ARCHITECTURE_REFACTOR_{HANDOFF,STEPS,PLAN_STEPS}_*` — журналы прохода v1 | 16 | `ARCHITECTURE_REFACTOR_STEPS_9.md` |
| `PYTHON_SIDECAR_TRANSCRIBE_*` | 7 | `PYTHON_SIDECAR_TRANSCRIBE_P4_HANDOFF_PROMPT.md` |
| `DIARIZATION_NEMOTRON_*` | 5 | `DIARIZATION_NEMOTRON_HANDOFF.md` |
| `TRANSCRIBE_SERVICE_HANDOFF_PROMPT*` | 2 | `TRANSCRIBE_SERVICE_HANDOFF_PROMPT_2.md` |
| `PHASE_{A,C}_HANDOFF_PROMPT.md` | 2 | `PHASE_C_HANDOFF_PROMPT.md` |
| `ANONYMIZER_SIDECAR_HANDOFF_PROMPT.md`, `DOCS_UNIFIED_README_HANDOFF_PROMPT.md` | 2 | — |
| `Анализ_рефакторинга_анонимизации.md` (кириллица) | 1 | — |

**3. Что остаётся в корне (90):** `README.md`, `README_ANONYMIZATION.md`, `README_SERVER_MULTIUSER.md`,
`PROJECT_MAP.md`, `STATUS.md`, `RELEASING.md`, `NOTICE.md`, `MIGRATION_PLAN_RUST.md`,
`ARCHITECTURE_REFACTOR_PLAN.md` (v1), `ARCHITECTURE_REFACTOR_PLAN_V2.md` + планы фаз `…_PHASE_A…G.md`,
`ARCHITECTURE_REFACTOR_BACKLOG.md`, `ARCHITECTURE_REFACTOR_DEFECTS.md`, `PLAN_*.md` (22),
`RELEASE_NOTES_*` (49). `MIGRATION_PLAN_RUST.md` — **в корне**, иначе `check_readme.py` покраснеет (§2 п. 6).

---


**4. `docs/archive/README.md`** (новый, ~30 строк; сам в архив не переносится):

```markdown
# Архив служебных документов

Сюда перенесены handoff-промты, code-review и журналы этапов (V2-37,
`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`). Корень репозитория держим под
рабочие документы: карту, статус, планы, релиз-ноты.

**Правило:** файлы архива фиксируют состояние на дату и не переписываются.
Имена при переносе не менялись — старая ссылка из `STATUS.md`,
`RELEASE_NOTES_*` или `PLAN_M*.md` ищется здесь по тому же имени.

Поиск: `Get-ChildItem docs\archive -Filter 'AGENT_*'`.
```

Плюс таблица «префикс → что внутри» по категориям из п. 2 и строка «перенесено: `<коммит>` (база `b8ee0896`)».

**5. Правки ссылок** — только в трёх документах, которые остаются живыми:

| Файл | Строки (на `b8ee0896`) | Что делать |
|---|---|---|
| `README.md` | 2311, 2344, 2346, 2624 | `AGENT_A5_REPORT.md` / `AGENT_A5_STAGES.md` / `AGENT_A6_REPORT.md` → `docs/archive/…`; в 2311 убрать «в корне репозитория» |
| `README.md` | 4136–4156 (таблица документов), 4157–4159 (абзац «Инженерные документы фиксируют…»), 4185–4186 | добавить строку `docs/archive/` в таблицу; в абзаце разделить: `AGENT_*`, `*_HANDOFF_PROMPT.md`, `*_CODE_REVIEW*.md`, `*_REPORT.md` — в `docs/archive/`; `PLAN_*.md`, `STATUS.md`, `RELEASE_NOTES_*` — в корне |
| `PROJECT_MAP.md` | 344, 465, 1893 | `ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`, `DIARIZATION_NEMOTRON_HANDOFF.md` → `docs/archive/…` (остальное перепишет V2-38) |
| `ARCHITECTURE_REFACTOR_BACKLOG.md` | 15, 149, 218, 285, 314, 413, 420, 433, 766 | `ARCHITECTURE_REFACTOR_{STEPS,PLAN_STEPS,HANDOFF}*` → `docs/archive/…` |

Правки в `README.md` — **строго вне** блоков-маркеров (`docs:server` 2646–3868, `docs:client` 4203–4406):
внутри них текст уходит в `README_SERVER_MULTIUSER.md` и `installers/client_readme.md`, а CI-джоба `docs`
сравнивает артефакты (`git diff --exit-code`).

**6. Что НЕ правится** (замороженные документы; их ссылки останутся «мёртвыми» — осознанное решение, имена
в архиве те же): `STATUS.md` (13 имён), `RELEASE_NOTES_0.25.0/0.26.0/0.27.0.md` (4 имени),
`PLAN_M1…M9`, `PLAN_SERVER_MULTIUSER.md`, `PLAN_DIARIZATION_NEMOTRON*.md`, `PLAN_TRANSCRIBE_SERVICE.md`
(17 имён). Перечень — в §9 отчёта.

**Приёмка:**

```powershell
(Get-ChildItem -LiteralPath 'docs/archive' -Filter '*.md' -File).Count     # 92 (91 + индекс архива)
(Get-ChildItem -Filter '*.md' -File).Count                                 # 90
python tools/docs/check_readme.py                                          # exit 0
powershell -NoProfile -ExecutionPolicy Bypass -File tools/docs/build_readme.ps1
git diff --exit-code -- README_SERVER_MULTIUSER.md installers/client_readme.md   # пусто — маркеры не тронуты
cargo check --workspace                                                    # include_str! и прочие пути живы
git --no-pager grep -n -E 'AGENT_|HANDOFF_PROMPT|CODE_REVIEW' -- 'crates' 'installers' '.github' 'sidecar' 'tools'   # пусто
git status --short | Select-String '^R' | Measure-Object -Line             # 91
```

---


### V2-38. `PROJECT_MAP.md` и `BACKLOG.md` под фактическое состояние

**Файлы:** `PROJECT_MAP.md`, `ARCHITECTURE_REFACTOR_BACKLOG.md`, шапка `tools/gen_project_map.ps1`
(только комментарии).

**1. Данные — генератором, руками — только смысл.** Карта не пишется с нуля:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\gen_project_map.ps1      # %TEMP%\hds-map
Get-ChildItem (Join-Path $env:TEMP 'hds-map') | % Name
# tree.md types.md uses.md deps.md portable.md  (5 файлов; в шапке скрипта обещано 3 — поправить шапку)
```

`tree.md` — дерево, LOC и назначение по первой строке doc-комментария; `types.md` — публичные типы;
`uses.md` — `pub use` (165 строк); `deps.md` — крейтовый граф, модульные рёбра и god-objects;
`portable.md` — рантаймы/каталоги вне git (§1.4 карты).

**2. §0 «Краткая сводка» — цифры на `b8ee0896`** (стр. 30–35):

| Показатель | Было в карте | Факт |
|---|---|---|
| Крейтов Rust | 15 | **18** (`crates/*` + `hds-llama-tools`; `crates/parity` — не крейт, см. п. 3) |
| Файлов в git | 907 | **944**: `.rs` 335, `.py` 123, `.md` 203, `.ps1` 50 |
| God-objects (топ-5) | `hds-core::config`, `hds-llama::host`, `hds-agent::mirror`, `hds-agent::registry_db`, `hds-app::agent_session` | из `deps.md` §4.3: `hds-agent::mirror` (1952), `hds-index::autotranscribe` (1575), `hds-app::agent_session` (1491), `hds-llama::host::roles` (1426), `hds-core::config` (1325) |
| Циклов в модульном графе | 0 | 0 (перепроверить по `deps.md`) |

**3. §1–§2 «Обзор» и «Дерево файлов»:**
- стр. 50 (`hds agent sync --all`): путь демона — `crates/hds-app/src/agent_sync.rs` (V2-30), не `hds-cli/src/cmd/`;
- стр. 362, 395, 1866: те же пути в таблицах файлов и в god-objects — сверить с `tree.md`;
- добавить разделы `crates/hds-platform`, `crates/hds-diag`, `crates/hds-llama-tools` (по `tree.md`);
- раздел `### crates/parity - 226 lines, 4 files` переименовать в `### tools/parity/spikes (вне воркспейса)` —
  содержимое (4 файла, 226 строк) верно, неверно только название;
- LOC по крейтам на `b8ee0896` (строки всех `*.rs`, включая тесты — как считает `tree.md`):

| Крейт | LOC | файлов |
|---|---:|---:|
| hds-agent | 18 877 | 32 |
| hds-anonymize | 2 727 | 9 |
| hds-app | 10 293 | 20 |
| hds-cli | 13 666 | 49 |
| hds-clip | 641 | 8 |
| hds-core | 10 144 | 29 |
| hds-diag | 5 004 | 6 |
| hds-diarize | 2 448 | 10 |
| hds-extract | 1 205 | 7 |
| hds-index | 9 357 | 25 |
| hds-llama | 21 728 | 50 |
| hds-llama-tools | 4 094 | 12 |
| hds-mcp | 4 702 | 19 |
| hds-ort | 62 | 1 |
| hds-platform | 161 | 3 |
| hds-search | 2 043 | 12 |
| hds-transcribe | 1 920 | 5 |
| hds-ui | 13 092 | 34 |

Цифры зависят от того, считает ли инструмент финальный перевод строки — расхождение ±1 на файл нормально;
исполнитель берёт значения из свежего `tree.md`, таблица выше — для сверки порядка величин.

---


**4. §4.1 «Crate level» — таблица из `deps.md`** (18 строк; `hds-search` подать с оговоркой про dev-dependency):

| Crate | Internal crates in `Cargo.toml` |
|---|---|
| hds-agent | hds-anonymize, hds-core, hds-extract |
| hds-anonymize | hds-core, hds-extract |
| hds-app | hds-agent, hds-anonymize, hds-core, hds-diag, hds-extract, hds-index, hds-search |
| hds-cli | hds-agent, hds-anonymize, hds-app, hds-clip, hds-core, hds-diag, hds-diarize, hds-extract, hds-index, hds-mcp, hds-platform, hds-search, hds-transcribe, hds-ui |
| hds-clip | hds-core, hds-ort |
| hds-core | hds-platform |
| hds-diag | hds-agent, hds-anonymize, hds-core, hds-diarize, hds-extract, hds-index, hds-transcribe |
| hds-diarize | hds-ort |
| hds-extract | hds-core |
| hds-index | hds-clip, hds-core, hds-diarize, hds-extract, hds-platform, hds-transcribe |
| hds-llama | hds-diarize, hds-platform |
| hds-llama-tools | hds-diarize, hds-llama |
| hds-mcp | hds-app, hds-core, hds-search |
| hds-ort | — |
| hds-platform | — |
| hds-search | hds-clip, hds-core (+ `hds-index` **только** `[dev-dependencies]`, V2-13) |
| hds-transcribe | hds-core, hds-extract |
| hds-ui | hds-agent, hds-anonymize, hds-app, hds-core, hds-llama, hds-platform, hds-search |

Инварианты §2.2 плана карта обязана подтверждать (эти же команды — критерий):

```powershell
cargo tree -p hds-search -e normal --prefix none | Select-String 'hds-(index|agent|anonymize|diarize|transcribe)'  # пусто
cargo tree -p hds-index  -e normal --prefix none | Select-String 'hds-(agent|anonymize)'                             # пусто
cargo tree -p hds-platform -e normal --prefix none | Select-String 'hds-'                                          # пусто (лист)
```

**5. §4.2 `Module edges`, §4.3 `God-objects`, §5.1/§5.2 — перегенерировать целиком** из `deps.md`:
рёбер на `b8ee0896` — **277** (в карте 242), появились `hds-agent::mirror::{forward,reverse,registry}`,
`hds-app::agent_session::{turn,ask}`, `hds-llama::facade::*`, `hds-ui::{router,access,daemons,services,…}`.
§5.1 («цикл `hds-mcp` закрыт») оставить как есть — вывод не изменился.

**6. `BACKLOG.md` — раздел «Не вошло в проход V2»** (по §4 плана V2, дословно по смыслу, без новых решений):

1. `ServiceReply` как HTTP-кортеж в `hds-app` → доменные типы (затрагивает 10 файлов `hds-ui/tests` и `hds-mcp::agent`).
2. `TypedConfig` для `auto_transcribe.*` / `transcribe.*` и миграция ~356 `dig*` — нужна отдельная схема и сверка ~80 ключей.
3. Разрезание `hds-core` (`service`, `queue`, `cline`), `hds-agent` (18 877 LOC), `hds-cli/src/cmd/agent.rs::cmd_init`.
4. Собственный HTTP в `hds-llama/src/http.rs` (крейт сознательно не зависит от `hds-core`).
5. Замена статиков (`LLM_JOB`, `ANON_JOB`, `GLOBAL`) и `ENV_LOCK`-изоляции тестов внедряемым контекстом.
6. `Result<_, String>` → типизированные ошибки (29 мест).

Плюс одна запись от фазы G (**B-15**, P3): «ссылки на перенесённые в `docs/archive/` документы остались
мёртвыми в замороженных `STATUS.md`, `RELEASE_NOTES_*`, `PLAN_M*`, `PLAN_DIARIZATION_*`,
`PLAN_TRANSCRIBE_SERVICE.md`, `PLAN_SERVER_MULTIUSER.md`; имена файлов не менялись, поиск — в архиве.
Править только если владелец разрешит трогать замороженные документы» — чтобы долг был видим.

**7. Шапка `tools/gen_project_map.ps1`** (стр. 3–7): перечислить фактические выходы
(`tree.md`, `types.md`, `uses.md`, `deps.md`, `portable.md`) вместо `tree/api/deps`.

**Приёмка:**

```powershell
git diff --stat                                                                    # только *.md + комментарии .ps1
python tools/docs/check_readme.py                                                  # exit 0
Select-String PROJECT_MAP.md -Pattern 'crates/parity'                              # пусто (раздел переименован)
Select-String PROJECT_MAP.md -Pattern 'cmd\\agent_sync'                            # пусто
Select-String PROJECT_MAP.md -Pattern 'hds-platform|hds-diag|hds-llama-tools'      # есть в §2 и §4.1
Select-String ARCHITECTURE_REFACTOR_BACKLOG.md -Pattern 'B-15'                      # запись есть
# пути из карты существуют (грубая проверка §2):
Select-String PROJECT_MAP.md -Pattern 'crates\\[a-z0-9_]+\\src\\[a-z0-9_/]+\\.rs' -AllMatches |
  ForEach-Object { $_.Matches.Value } | Sort-Object -Unique |
  ForEach-Object { if (-not (Test-Path ($_ -replace '\\\\','\'))) { "НЕТ: $_" } }
```

Последняя команда — дешёвый способ поймать «карта ссылается на переехавший файл»: после фаз C–F таких
ссылок было три (`crates\hds-cli\src\cmd\agent_sync.rs` и дважды `hds-index\src\diag\*`).

---


## 5. Приёмка фазы G целиком

### 5.1 Блок приёмки (после **каждого** шага и в конце фазы)

```powershell
# Python (V2-35, V2-36; интерпретатор 3.12 из venv — как в CI)
$env:PYTHONPATH = (Resolve-Path 'sidecar').Path
& sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests     # 335 OK (skipped=2)

# документация (V2-37, V2-38)
python tools/docs/check_readme.py                                                  # exit 0
powershell -NoProfile -ExecutionPolicy Bypass -File tools/docs/build_readme.ps1
git diff --exit-code -- README_SERVER_MULTIUSER.md installers/client_readme.md      # пусто

# Rust — регрессии быть не должно (G не меняет .rs)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast                                              # 1076 passed / 0 failed / 14 ignored
```

### 5.2 Структурные критерии

```powershell
Get-ChildItem sidecar\hds_anonymize\file_parser -Filter *.py | % Name    # __init__, models, cells, docx_xml, images
Test-Path sidecar\hds_anonymize\file_parser.py                           # False (модуль стал пакетом)
(Get-Content sidecar\hds_anonymize\file_parser\__init__.py).Count        # ~800 (FileParser + FileAssembler)
(Get-ChildItem docs\archive -Filter *.md -File).Count                    # 92 (91 перенесён + индекс)
(Get-ChildItem -Filter *.md -File).Count                                 # 90
Test-Path docs\archive\AGENT_A5_REPORT.md                                # True
Test-Path AGENT_A5_REPORT.md                                             # False
git --no-pager grep -n 'file_parser\.py' -- 'sidecar/hds_anonymize'      # только комментарий в worker.py
```

### 5.3 Базовая линия Python (зафиксировать в отчёте ДО первого шага)

| Интерпретатор | Тесты | Результат на `b8ee0896` |
|---|---:|---|
| `sidecar/venv-anonymize/Scripts/python.exe` (3.12.14) | 335 | **OK, skipped=2** |
| системный `python` (3.14.6), без `pymorphy2` | 335 | 5 failed / 14 skipped (`test_anonymize_agent_mode`, `test_anonymize_vault` — морфология) |

После V2-35 и V2-36 числа обязаны совпасть **с точностью до имени теста**: перенос не меняет поведение.
Новое падение — это реэкспорт/импорт, а не «флейк».

### 5.4 Поставка (G меняет только Python-исходники и документацию)

```powershell
# пакет сайдкара собирается с подкаталогом (копирование рекурсивное, §2 п. 7)
powershell -NoProfile -ExecutionPolicy Bypass -File installers\build_sidecar.ps1 -SelfTest
# ожидается 'sidecar-ok': self-test импортирует hds_anonymize.worker -> handlers -> file_parser
```

Полный релиз (`build_rust_release.ps1`, `cargo build --release`) в фазе G **не нужен**: `.rs` не менялись,
состав бинарей тот же. Если всё же собирать — правило dev-машины: занятые `target\release\*.exe` освободить,
потом вернуть резидента `llm_host`.

### 5.5 Смоук

1. `hds ui` не поднимаем: HTTP-код не менялся, профильные тесты `hds-ui` входят в общий прогон (5.1).
2. Живой прогон сайдкара на документах — тесты `test_anonymize_roundtrip` (DOCX/XLSX, маркер, обратная
   сборка) и `test_anonymize_reverse` (`image_map_for_path`), они уже в наборе 5.1.
3. Собранное дерево: `installers\build_sidecar.ps1 -SelfTest` (5.4) — единственная проверка, что в поставке
   есть `file_parser\`.

---


## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Забытый реэкспорт в `__init__.py` | `ImportError: cannot import name 'X' from 'hds_anonymize.file_parser'` в `handlers.py`/тестах | сверить список §4 (V2-36 п. 3) с `handlers.py:22–31` и импортами тестов (§2 п. 5) |
| Приватное имя не уехало в `cells`/`docx_xml`/`images` | `NameError` в рантайме, набор «зеленеет» не полностью | список кросс-ссылок в §2 п. 3 полный (AST) — сверить построчно |
| `import *` вместо явного списка | `NameError: _xlsx_cell_text` при вызове `FileParser` | §2 п. 1: только явные импорты |
| Цикл импорта `__init__ → docx_xml → __init__` | `ImportError: partially initialized module` | подмодули не импортируют пакет: только `from .cells …`, `from .docx_xml …`, `from ..settings …`; `ParsedContent` — в `models.py` |
| Относительный импорт на уровень глубже | `ModuleNotFoundError: No module named 'hds_anonymize.file_parser.settings'` | в подпакете `settings` — это `from ..settings import logger` (§2 п. 13) |
| Старый `__pycache__` путает трейсбеки | в стеке путь `file_parser.py`, которого нет | `Remove-Item -Recurse -Force sidecar\hds_anonymize\__pycache__` |
| Подкаталог потерян в поставке | `build_sidecar.ps1 -SelfTest` падает на `import hds_anonymize.worker` | копирование рекурсивное (§2 п. 7); проверить `file_parser\` в `$OutDir` |
| Испорченная кодировка (файл был с BOM) | `SyntaxError: invalid non-printable character U+FEFF`, «кракозябры» | писать UTF-8, BOM сохранять как в исходнике |
| `git mv` на кириллице создал мусорное имя | в `git status` путь вида `"\320\220…"` | откатить, повторить с `-c core.quotepath=false` (§2 п. 12) |
| Правка `README.md` внутри блока `docs:*` | CI `docs` красный на `git diff --exit-code` | править только вне 2646–3868 и 4203–4406 |
| Соблазн «почистить» замороженные документы | diff трогает `STATUS.md`/`PLAN_M*`/`RELEASE_NOTES_*` | нельзя (§7); долг виден как **B-15** |
| Кто-то дописал `*_HANDOFF_PROMPT.md` до исполнения | `$move.Count -ne 91` | остановиться, сверить с Приложением А и дополнить список осознанно |
| `cargo check --workspace` красный после V2-37 | `include_str!`/`env!` на `.md` | найти `git grep -n 'include_str!'`, вернуть файл в корень, записать в DEFECTS |

---

## 7. Чего в фазе G делать нельзя

* Менять **содержимое** переносимых документов (кроме путей в ссылках трёх живых файлов) и переименовывать
  их при переносе.
* Править замороженные документы: `STATUS.md`, `RELEASE_NOTES_*`, `PLAN_*`, `ARCHITECTURE_REFACTOR_PLAN.md`
  (v1), `ARCHITECTURE_REFACTOR_*_STEPS/HANDOFF*`.
* Переносить в архив: `README*`, `PROJECT_MAP.md`, `STATUS.md`, `RELEASING.md`, `NOTICE.md`,
  `RELEASE_NOTES_*`, `PLAN_*.md`, `MIGRATION_PLAN_RUST.md`,
  `ARCHITECTURE_REFACTOR_{PLAN,PLAN_V2,BACKLOG,DEFECTS}.md`, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_*.md`.
* Трогать Python-код вне `sidecar/hds_anonymize/file_parser/`: `handlers.py`, `worker.py`, `settings.py`,
  `replacer.py`, `vault.py`, `requirements.lock`, `sidecar/tests/*`.
* Инкрементировать `PARSER_VERSION` и менять текст `ANON_MARKER` (ломает переиспользование копий и тесты
  `test_anonymize_roundtrip`).
* Менять `[dependencies]`, `[features]`, CI-джобы, установщики, состав поставки (кроме §8-вопроса про smoke —
  и только после ответа владельца).
* Править решения в `ARCHITECTURE_REFACTOR_PLAN_V2.md` — кроме одной строки-ссылки на этот файл в §3 (фаза G),
  как это сделано для фаз A–F.

---


## 8. Вопросы владельцу

1. **`release.yml`: добавить `sidecar\hds_anonymize\file_parser\__init__.py` в smoke-список** (одна строка,
   §2 п. 8)? Сейчас от «архива без подкаталога» страхует только `build_sidecar.ps1 -SelfTest`, который
   запускается не в каждом релизном прогоне. Не блокирует V2-35/36.
2. **Ссылки в замороженных документах.** Решение по умолчанию: не правим, имена не менялись, поиск — в
   `docs/archive/` (долг записан как B-15). Если нужно «ноль мёртвых ссылок» — разрешить точечные правки
   только путей в `STATUS.md`, `RELEASE_NOTES_*` и `PLAN_M*` (≈34 строки, содержание не меняется).
3. **`RELEASE_NOTES_*` (49 файлов) следующим проходом** — в `docs/releases/`? Сейчас остаются в корне по
   плану V2 (`RELEASING.md` на них ссылается).
4. **`FileParser`/`FileAssembler` остаются в `__init__.py`** (как предписывает V2-36) → файл ~800 строк.
   Альтернатива следующего прохода: `parser.py` + `assembler.py`, `__init__` ~60 строк. В этой фазе —
   **не делаем**, чтобы не смешивать два переноса в одном шаге.

---

## 9. Отчёт исполнителя (заполняется по ходу)

Для каждого шага: коммит, отклонения от §4, результаты проверок (команда → результат), ссылки на записи в
`ARCHITECTURE_REFACTOR_DEFECTS.md` / `BACKLOG.md`, если нашлось.

| Шаг | Коммит | Отклонения / что обнаружено | Проверка |
|---|---|---|---|
| V2-35 | `d4b1595a` | Отклонений от §4 по сути нет; два уточнения, оба уже были в §2: (1) блок `models.py` — строки **27–33** вместе с декоратором `@dataclass` (иначе `TypeError: ParsedContent() takes no arguments`); (2) в подпакете относительный импорт стал `from ..settings import logger` (§2 п. 13). Тела перенесены **байт-в-байт**: программная сверка блоков 27–33, 36–186, 662–671, 189–660, 674–1113, 1116–1742, 1746–2081 — каждый найден ровно один раз в своём файле (IDENTICAL). Файлы: `__init__.py` 1915 строк (остались `FileParser`, DOCX/XML и картинки до V2-36), `cells.py` 159, `models.py` 25. `from datetime import date, datetime` в шапке `__init__` пока оставлен (уйдёт при обрезке шапки в V2-36) — осознанно, чтобы не смешивать перенос и чистку | `unittest discover sidecar/tests` (venv 3.12.14) → **335 OK (skipped=2)**, exit 0 — совпадает с базовой линией §5.3; `compileall -q file_parser` → exit 0; `from hds_anonymize.file_parser import ANON_MARKER, PARSER_VERSION, ParsedContent, FileParser, FileAssembler, read_anon_marker, image_map_for_path, strip_body_images, restore_images, restore_doc_props` → `import ok anonymizer_proxy/parser:3 3`; `import hds_anonymize.worker` → `worker ok`; `Get-ChildItem file_parser` → `__init__, cells, models` |
| V2-36 | `1095bf1e` | По §4: `docx_xml.py` (494 строки) и `images.py` (646), шапка `__init__.py` обрезана до финального списка (10 импортов + `..settings` + `models`/`cells`/`docx_xml`/`images`), добавлен `__all__` из 14 имён. Тела перенесены байт-в-байт (сверка блоков 38–510, 952–1579, 511–951, 1580–1915 — по одному вхождению, IDENTICAL). Итог пакета: `__init__` **852** строки (план §2.1 ждал ~800), `docx_xml` 494, `images` 646, `cells` 159, `models` 25. Замечание: `re`/`os`/`zipfile`/`posixpath`/`lxml`/`date` ушли вместе с блоками — в `__init__` остались только импорты для `FileParser`/`FileAssembler` (как в §4) | `unittest discover sidecar/tests` → **335 OK (skipped=2)**, exit 0 (без изменений к V2-35); `compileall -q file_parser` → 0; `import hds_anonymize.file_parser as fp` → `public 14`, `FileParser from hds_anonymize.file_parser`, `Assembler from hds_anonymize.file_parser`, `marker anonymizer_proxy/parser:3`; `from hds_anonymize.file_parser import *` → 14 имён; `import hds_anonymize.handlers` → `handlers ok hds_anonymize.file_parser`; `git grep file_parser.py -- sidecar` → только комментарий `worker.py:48`; в пакете 5 файлов |
| V2-37 | `c4aac893` | Перенесён **91** файл + индекс `docs/archive/README.md`; корень: 181 → **90** `*.md`, архив 92 (91 + индекс). Ссылки обновлены: `README.md` (4 упоминания AGENT-отчётов, новая строка таблицы документов, переписан абзац «Инженерные документы…», `M*_CODE_REVIEW`/`M*_HANDOFF_PROMPT` → `docs/archive/`), `PROJECT_MAP.md` (3), `ARCHITECTURE_REFACTOR_BACKLOG.md` (9). **Уточнение к §11.1 п. 5:** упоминания архивных имён в коде есть — ровно **18**, все в комментариях (`//!`/`///` в 12 `*.rs`, 3 `Cargo.toml`, 1 `.ps1`), функциональных ссылок нет (`include_str!`/`env!` на `*.md` — 0). Решение: код не правим (имена документов в комментариях остаются валидными как имена, путь ищется в архиве), долг записан в `docs/archive/README.md` и уйдёт в BACKLOG как B-15/B-16 шагом V2-38. Замороженные `STATUS.md`/`RELEASE_NOTES_*`/`PLAN_*` не тронуты | `python tools/docs/check_readme.py` → exit 0 (373 файла, 36 глав); `build_readme.ps1` → «без изменений» + `git diff --exit-code` по артефактам → 0; `cargo check --workspace --all-targets` → `Finished` (Rust не менялся); `git status` до коммита: 91 `R` + 1 `A` + 3 `M`; корень 90 / архив 92; все реальные ссылки `docs/archive/…` резолвятся (скрипт: неразрешённых 0, кроме шаблонов `M*_…` и примеров вида `docs/archive/$f` в тексте плана) |
| V2-38 | `e4d5481f` | Данные — из генератора (`tree.md` 681 строка, `deps.md` 170, `portable.md` 152). Обновлено: **§0** (18 крейтов; 950 файлов: `.rs` 335, `.py` 127, `.md` 206, скриптов 68; портативные рантаймы 82 975 файлов / 15,7 ГиБ вместо устаревших 166 818 / 85,4; god-objects по §4.3); **§1.1** (демон зеркала → `crates/hds-app/src/agent_sync.rs`, `hds-agent/src/mirror/mod.rs`); **§2** целиком перегенерирован (22 раздела, добавлены `hds-platform`, `hds-diag`, `hds-llama-tools`, `crates/parity` → `tools/parity/spikes (вне воркспейса)`, в группировку документации добавлена строка `^docs/archive/` = 92); **§1.4** целиком из `portable.md` (§1.4.1–1.4.9); **§4** из `deps.md` (4.1 — 18 крейтов + `tools/parity/spikes`, у `hds-search` помечена dev-зависимость `hds-index`; 4.2 — 277 рёбер вместо 242; 4.3 — god-objects); **§5.2/§5.3** (`hds-app::agent_sync`, 1128/1325 LOC, `hds-core → hds-platform`, 165 реэкспортов). `BACKLOG.md`: раздел «Не вошло в проход V2» (6 пунктов §4 плана V2) + **B-15/B-16/B-17** + строки в сводке и в шапке. `gen_project_map.ps1`: шапка 3 → 5 выходных файлов. Побочная находка: счётчики генератора по расширениям не сходятся с `git ls-files` (`.py` 135 против 127) — записано как B-17 | `python tools/docs/check_readme.py` → `[ok]` (373 файла); `git diff --stat` → только `PROJECT_MAP.md`, `BACKLOG.md`, `gen_project_map.ps1`; проверка путей карты (473 `crates/sidecar/docs`-пути) → отсутствующих 0; `cargo test --workspace --no-fail-fast` → **1076 passed / 0 failed / 14 ignored** (135 целей, базовая линия фазы F); `cargo fmt --check` → 0; `cargo clippy -D warnings` → Finished, 0 замечаний |

### 9.1 Приёмка фазы целиком

| Проверка (§5) | Команда | Результат |
|---|---|---|
| 5.1 Python | `python -m unittest discover sidecar/tests` (venv 3.12) | **335 OK (skipped=2)**, exit 0 — совпадает с базовой линией |
| 5.1 docs | `python tools/docs/check_readme.py` | `[ok]`: 373 файла, 36 глав, 8 приложений |
| 5.1 артефакты README | `git diff --exit-code -- README_SERVER_MULTIUSER.md installers/client_readme.md` | пусто (сборка: «1241 строк, без изменений» / «206 строк, без изменений») |
| 5.1 Rust | `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace --no-fail-fast` | clippy `Finished` 12,1 с, 0 замечаний; тесты **1076 passed / 0 failed / 14 ignored**, 135 целей — ровно базовая линия фазы F (Rust не менялся) |
| 5.2 структура | `Get-ChildItem sidecar\hds_anonymize\file_parser` / `docs\archive` | 5 модулей (`__init__` 852, `docx_xml` 494, `images` 646, `cells` 159, `models` 25); корень 90 `*.md`, архив 92 |
| 5.4 поставка | `installers\build_sidecar.ps1 -SelfTest` | **не запускался**: требует `uv`, портируемый CPython и несколько минут; косвенная проверка — копирование `-Recurse` в трёх скриптах (§2 п. 7) и импорт `hds_anonymize.handlers` из пакета |
| мёртвые ссылки | замороженные документы + комментарии кода | STATUS 13 имён + 3 `RELEASE_NOTES_*` + 17 `PLAN_*` → **B-15**; 18 комментариев в коде → **B-16**; функциональных (`include_str!`/`env!`) нет |

---

## 10. Приложение А. Полный список файлов к переносу (91, на `b8ee0896`)

Список для сверки; **источник истины** — команда §4 (V2-37 п. 1). Порядок алфавитный (кириллица первой).

```text
Анализ_рефакторинга_анонимизации.md
AGENT_A0_A3_CODE_REVIEW.md
AGENT_A0_HANDOFF_PROMPT.md
AGENT_A1_HANDOFF_PROMPT.md
AGENT_A2_HANDOFF_PROMPT.md
AGENT_A3_HANDOFF_PROMPT.md
AGENT_A3_STAGES.md
AGENT_A4_5_HANDOFF_PROMPT.md
AGENT_A4_6_HANDOFF_PROMPT.md
AGENT_A4_A5_CODE_REVIEW.md
AGENT_A4_A5_CODE_REVIEW_PROMPT.md
AGENT_A4_HANDOFF_PROMPT.md
AGENT_A4_REPORT.md
AGENT_A4_STAGES.md
AGENT_A5_2_HANDOFF_PROMPT.md
AGENT_A5_3_HANDOFF_PROMPT.md
AGENT_A5_4_HANDOFF_PROMPT.md
AGENT_A5_5_HANDOFF_PROMPT.md
AGENT_A5_6_HANDOFF_PROMPT.md
AGENT_A5_7_HANDOFF_PROMPT.md
AGENT_A5_REPORT.md
AGENT_A5_STAGES.md
AGENT_A6_4_HANDOFF_PROMPT.md
AGENT_A6_5_HANDOFF_PROMPT.md
AGENT_A6_7_HANDOFF_PROMPT.md
AGENT_A6_8_HANDOFF_PROMPT.md
AGENT_A6_CODE_REVIEW.md
AGENT_A6_CODE_REVIEW_PROMPT.md
AGENT_A6_FIXES_HANDOFF_PROMPT.md
AGENT_A6_REPORT.md
AGENT_A6_STAGES.md
ANONYMIZER_SIDECAR_HANDOFF_PROMPT.md
ARCHITECTURE_REFACTOR_HANDOFF.md
ARCHITECTURE_REFACTOR_HANDOFF_B3_B5_STEP6.md
ARCHITECTURE_REFACTOR_HANDOFF_B5_SCM.md
ARCHITECTURE_REFACTOR_HANDOFF_STEPS_13_15.md
ARCHITECTURE_REFACTOR_HANDOFF_STEPS_16_17_B1.md
ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md
ARCHITECTURE_REFACTOR_STEPS_1_3.md
ARCHITECTURE_REFACTOR_STEPS_4_5.md
ARCHITECTURE_REFACTOR_STEPS_6_8.md
ARCHITECTURE_REFACTOR_STEPS_9.md
ARCHITECTURE_REFACTOR_STEPS_10.md
ARCHITECTURE_REFACTOR_STEPS_11.md
ARCHITECTURE_REFACTOR_STEPS_12.md
ARCHITECTURE_REFACTOR_STEPS_13.md
ARCHITECTURE_REFACTOR_STEPS_14.md
ARCHITECTURE_REFACTOR_STEPS_15.md
DIARIZATION_NEMOTRON_CODE_REVIEW.md
DIARIZATION_NEMOTRON_FIXES_HANDOFF_PROMPT.md
DIARIZATION_NEMOTRON_HANDOFF.md
DIARIZATION_NEMOTRON_W3_HANDOFF.md
DIARIZATION_NEMOTRON_W4_HANDOFF.md
DOCS_UNIFIED_README_HANDOFF_PROMPT.md
M1_HANDOFF_PROMPT.md
M2_CODE_REVIEW.md
M2_HANDOFF_PROMPT.md
M3_CODE_REVIEW.md
M3_HANDOFF_PROMPT.md
M4_CODE_REVIEW.md
M4_HANDOFF_PROMPT.md
M4_HANDOFF_PROMPT_2.md
M4_HANDOFF_PROMPT_3.md
M4_HANDOFF_PROMPT_4.md
M4_HANDOFF_PROMPT_5.md
M5_CODE_REVIEW.md
M5_HANDOFF_PROMPT.md
M5_HANDOFF_PROMPT_2.md
M6_CODE_REVIEW.md
M6_HANDOFF_PROMPT.md
M6_HANDOFF_PROMPT_2.md
M6_HANDOFF_PROMPT_3.md
M6_HANDOFF_PROMPT_4.md
M7_CODE_REVIEW.md
M7_CODE_REVIEW_PROMPT.md
M7_HANDOFF_PROMPT.md
M8_HANDOFF_PROMPT.md
M8_HANDOFF_PROMPT_2.md
M8_HANDOFF_PROMPT_3.md
M9_HANDOFF_PROMPT.md
PHASE_A_HANDOFF_PROMPT.md
PHASE_C_HANDOFF_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_HANDOFF_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_P1_HANDOFF_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_P2_HANDOFF_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_P3_HANDOFF_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_P4_HANDOFF_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_P4_P6_CODE_REVIEW_PROMPT.md
PYTHON_SIDECAR_TRANSCRIBE_P5_HANDOFF_PROMPT.md
TRANSCRIBE_SERVICE_HANDOFF_PROMPT.md
TRANSCRIBE_SERVICE_HANDOFF_PROMPT_2.md
```

---


## 11. Проверка плана (что архитектор реально прогнал)

Раздел для ревьюера: чем подтверждён каждый факт §0–§4 и какие проверки **не** выполнялись.

### 11.1 Выполненные проверки

| # | Что проверялось | Чем | Результат |
|---|---|---|---|
| 1 | Границы разрезания `file_parser.py` и кросс-зависимости | AST-разбор файла: 70 top-level узлов (52 функции/класса + 18 констант), для каждого — внешние `Name`-ссылки; группировка по планируемым модулям | 10 имён в `cells`, 0 внешних ссылок; `docx_xml → cells` (2 имени); `images → docx_xml` (4 имени); `FileParser`/`FileAssembler` → `cells` + `docx_xml` + `ParsedContent`. Точные строки — §2 п. 3 |
| 2 | Импорты, которые реально нужны каждому модулю | тот же разбор: какие импортируемые имена встречаются в каждой группе | таблица §2 п. 4 (3 / 13 / 11 импортов + остаток шапки) |
| 3 | `import *` в V2-35 не сработает | правила Python: `import *` без `__all__` пропускает имена с `_`; все 10 имён блока — с `_` | §2 п. 1 |
| 4 | Полнота списка к переносу | `git -c core.quotepath=false ls-files -- '*.md'` + keep-регулярка | 180 корневых `*.md` → **91** переносимых / 89 остаётся; Приложение А сверено с этим списком программно — совпадение по множеству |
| 5 | Ссылки на переносимые имена из кода и CI | `git grep` **по каталогам** (`crates installers tools sidecar .github`), плюс отдельный поиск по всем 91 имени | функциональных ссылок нет (`include_str!`/`env!` на `*.md` — 0), но **18 упоминаний в комментариях** (`//!`/`///`, `Cargo.toml`, `.ps1`). Первый прогон с pathspec `'*.rs'` давал ложный «пусто» (glob не заходит в подкаталоги) — исправлено при исполнении V2-37, см. §9 |
| 6 | `check_readme.py` не требует правок | чтение исходника: `TARGET_GLOBS` + `DOC_FILE` | переносимые имена вне `DOC_FILE`; `MIGRATION_PLAN_RUST.md` в него входит → остаётся в корне |
| 7 | Копирование пакета в поставку | чтение `build_sidecar.ps1`, `build_anonymize_sidecar.ps1`, `sidecar_common.ps1` | везде `Copy-Item … -Recurse`; self-test импортирует `hds_anonymize.worker` |
| 8 | Базовая линия Python | прогон `python -m unittest discover sidecar/tests` двумя интерпретаторами | venv 3.12.14 → **335 OK (skipped=2)**, exit 0; системный 3.14.6 → 5 failed / 14 skipped, список падений — §2 п. 9 |
| 9 | `gen_project_map.ps1` работает и что выдаёт | фактический запуск (`-OutDir %TEMP%\hds-map-probe`) | 5 файлов, «files found: 944», 18 крейтов; §4.1/§4.3 взяты из его `deps.md` |
| 10 | Номера строк-якорей в чужих файлах | программная сверка 54 пар «файл:строка → подстрока» (README, PROJECT_MAP, BACKLOG, `file_parser.py`, `handlers.py`, тесты, installers, release.yml) | все 54 совпали |
| 11 | Счётчики, которые цитирует план | `git ls-files`, `Get-Content … .Count`, `(Get-ChildItem crates -Directory).Count` | 944 файла, `.rs` 335, `.py` 123, `.md` 203; `file_parser.py` 2081 строка; 25 тестовых файлов; 18 крейтов; рёбер в графе 277 |
| 12 | Внутренняя согласованность плана | сверка §1↔§2↔§4↔Приложение А, отсутствие заглушек (`TODO`/`TBD`/`??`); таблицы Markdown — на одинаковое число колонок | расхождений нет после правок |
| 13 | **Сухой прогон V2-35/36** — разрез выполнен по §2 п. 3 и §4 в копии `%TEMP%` (репозиторий не тронут), пакет собран, набор прогнан | скрипт-копия: 5 файлов пакета, `unittest discover` интерпретатором `venv-anonymize` (3.12.14) | `import ok`; `FileParser.__module__ = hds_anonymize.file_parser`; `ANON_MARKER = anonymizer_proxy/parser:3`; `__all__` = 14; **335 тестов OK (skipped=5)**. Прогон нашёл две ошибки плана — исправлены: `from ..settings` (§2 п. 13) и `@dataclass` = стр. 27 (блок 27–33) |

Воспроизвести ключевое (без записи в репозиторий):

```powershell
# 91 файл (не переносит, только считает)
$all  = git -c core.quotepath=false ls-files -- '*.md' | ? { $_ -notmatch '/' }
$keep = $all | ? { $_ -match '^(README|PROJECT_MAP|STATUS|RELEASING|NOTICE|RELEASE_NOTES_|PLAN_|MIGRATION_PLAN_RUST|ARCHITECTURE_REFACTOR_PLAN\.md$|ARCHITECTURE_REFACTOR_PLAN_V2|ARCHITECTURE_REFACTOR_BACKLOG|ARCHITECTURE_REFACTOR_DEFECTS)' }
($all | ? { $keep -notcontains $_ }).Count

# базовая линия Python
$env:PYTHONPATH = (Resolve-Path 'sidecar').Path
& sidecar\venv-anonymize\Scripts\python.exe -m unittest discover sidecar\tests

# генератор карты (пишет в %TEMP%, репозиторий не трогает)
powershell -NoProfile -ExecutionPolicy Bypass -File tools\gen_project_map.ps1

# документация
python tools/docs/check_readme.py
```

### 11.2 Что НЕ проверялось (границы достоверности)

1. **Разрез выполнен только в копии `%TEMP%`, не в репозитории.** Ни `git mv`, ни правок `sidecar/` в рабочем
   дереве не было; пакет собирался скриптом по §2 п. 3. Отличие копии от поставки: рядом лежали скопированные
   `hds_sidecar`/`hds_extract`/`hds_transcribe` и тесты (иначе 167 из 335 тестов не импортируются), поэтому
   в копии `skipped=5`, а в репозитории `skipped=2` — набор тестов тот же, число скипов зависит от окружения.
2. **`installers\build_sidecar.ps1 -SelfTest` не запускался**: ему нужны `uv`, портируемый CPython и
   несколько минут. Утверждение «подкаталог попадёт в поставку» опирается на чтение скриптов (`-Recurse`).
3. **`cargo test --workspace` в этой сессии не прогонялся** — базовая линия 1076/0/14 взята из отчёта фазы F
   (`…_PHASE_F.md` §9.1). Для фазы G это допустимо: `.rs` не меняются, а исполнитель всё равно обязан
   прогнать БП (§5.1).
4. **`README.md` читался выборочно** (432 КБ, 36 глав): проверены абзацы документации (2311–2624, 4136–4186) и
   маркеры `docs:*`. Остальные главы на противоречия с фазой G не сверялись.
5. **Причина 5 падений на Python 3.14** установлена косвенно: `import pymorphy2` падает
   (`ModuleNotFoundError`), а на venv с `pymorphy2` набор зелёный. Полный разбор каждого падения не делался.
6. **CI-джоба `test-python` (Ubuntu, CPython 3.12 + `pymorphy2==0.9.1`)** локально не воспроизводилась —
   локальный аналог: `sidecar/venv-anonymize` (3.12.14).
7. **Состояние чужих незакоммиченных правок** не инспектировалось глубже `git status`: план исходит из
   `HEAD b8ee0896` (`git log`).

---

