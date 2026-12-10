#!/usr/bin/env python3
"""Проверка одного источника правды и перекрёстных ссылок документации.

Что проверяется:

1. ``README.md`` содержит ровно одну пару маркеров ``docs:server`` и ``docs:client``,
   и оба блока не пусты (иначе сборка артефакта ничего не даст).
2. Ссылки вида ``README §19.3`` / ``§12`` / ``приложение Б`` указывают на существующие
   главы, подглавы и приложения ``README.md``.
3. Упоминания документов (``README_SERVER_MULTIUSER.md``, ``installers/client_readme.md``,
   ``PLAN_*.md`` и т.п.) указывают на существующие файлы.

Исторические документы (``AGENT_*``, ``*_HANDOFF_PROMPT.md``, ``*_CODE_REVIEW*``,
``RELEASE_NOTES_*``, ``PLAN_*``, ``STATUS.md``) не проверяются: они фиксируют состояние на
дату и не переписываются.

Запуск: ``python tools/docs/check_readme.py``. Код возврата 1 — есть проблемы.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# Windows-раннеры и консоли по умолчанию не используют UTF-8 (cp1252/cp866), а вывод
# здесь — кириллица: без этой настройки `print` падает UnicodeEncodeError в CI (джоба
# docs, прогон 48547788522, 10.12.2026). Переключение стримов в UTF-8 — на любой
# платформе; на системах с «честным» UTF-8 это no-op.
if hasattr(sys.stdout, "reconfigure"):
    try:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    except (AttributeError, OSError, ValueError):
        pass

BEGIN = re.compile(r"^\s*<!--\s*docs:(server|client):begin\s*-->\s*$", re.M)
END = re.compile(r"^\s*<!--\s*docs:(server|client):end\s*-->\s*$", re.M)

# «README §12», «README §19.3», «README, приложение Б»
REF_README = re.compile(r"README\s*,?\s*§\s*(\d+)(?:\.(\d+))?")
# Голые «§12» / «§19.3» / «приложение Б» — это самоссылки мастера и его артефактов;
# в коде и сценариях «§4.3» обычно означает раздел плана, поэтому там не проверяются.
REF_BARE = re.compile(r"§\s*(\d+)(?:\.(\d+))?")
REF_APPENDIX = re.compile(r"приложени[еяюи]\s+([А-ЯA-Z])")
SELF_REF_FILES = {"README.md", "README_SERVER_MULTIUSER.md", "client_readme.md"}

DOC_FILE = re.compile(
    r"`((?:[A-Za-z0-9_./\\-]*/)?"
    r"(?:README(?:_[A-Z_]+)?|NOTICE|RELEASING|STATUS|client_readme|MIGRATION_PLAN_RUST|PLAN_[A-Z0-9_]+)\.md)`"
)

# Что проверяем: только сам продукт и его поставка. Исторические документы (AGENT_*,
# *_HANDOFF_PROMPT.md, *_CODE_REVIEW*, RELEASE_NOTES_*, PLAN_*, STATUS.md) фиксируют
# состояние на дату и не переписываются — они в проверку не входят по построению.
TARGET_GLOBS = (
    "README.md",
    "README_SERVER_MULTIUSER.md",
    "NOTICE.md",
    "RELEASING.md",
    "setup.ps1",
    "update.ps1",
    "installers/*.ps1",
    "installers/*.md",
    "installers/*.cmd",
    "installers/*.sh",
    "crates/**/*.rs",
    ".github/workflows/*.yml",
    "tools/docs/*.py",
    "tools/docs/*.ps1",
)


def is_historical(path: Path) -> bool:
    return any(p.search(path.name) for p in SKIP_NAMES)


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8-sig")


def main() -> int:
    root = Path(__file__).resolve().parents[2]
    readme_path = root / "README.md"
    if not readme_path.is_file():
        print(f"[err] нет мастера: {readme_path}")
        return 1
    readme = read_text(readme_path)

    problems: list[str] = []
    collect_markers(readme, problems)
    chapters, subsections, appendices = collect_structure(readme)
    if not chapters:
        problems.append("README.md: не найдено ни одной главы вида «## N.»")

    checked = 0
    for path in iter_targets(root):
        if path.name == "check_readme.py":
            continue
        rel = path.relative_to(root).as_posix()
        try:
            text = read_text(path)
        except (UnicodeDecodeError, OSError):
            continue
        checked += 1
        for lineno, line in enumerate(text.splitlines(), 1):
            # «§2.2» в строке про RELEASING.md/PLAN_*.md адресует чужой документ
            foreign = any(tag in line for tag in ("RELEASING.md", "NOTICE.md", "PLAN_"))
            patterns = [REF_README]
            if path.name in SELF_REF_FILES and not foreign:
                patterns.append(REF_BARE)
            for pattern in patterns:
                for m in pattern.finditer(line):
                    chapter = int(m.group(1))
                    sub = int(m.group(2)) if m.group(2) else None
                    if chapter not in chapters:
                        problems.append(
                            f"{rel}:{lineno}: ссылка «{m.group(0)}» — главы {chapter} в README.md нет"
                        )
                    elif sub is not None and (chapter, sub) not in subsections:
                        problems.append(
                            f"{rel}:{lineno}: ссылка «{m.group(0)}» — подглавы "
                            f"{chapter}.{sub} в README.md нет"
                        )
            if path.name in SELF_REF_FILES:
                for m in REF_APPENDIX.finditer(line):
                    if m.group(1) not in appendices:
                        problems.append(
                            f"{rel}:{lineno}: ссылка «{m.group(0)}» — приложения "
                            f"{m.group(1)} в README.md нет"
                        )
        for m in DOC_FILE.finditer(text):
            name = m.group(1).replace("\\", "/").strip("/")
            if not (root / name).exists():
                problems.append(f"{rel}: упомянут отсутствующий файл «{name}»")

    print(f"[i] проверено файлов: {checked}; глав: {len(chapters)}; приложений: {len(appendices)}")
    if problems:
        print(f"[err] проблем: {len(problems)}")
        for p in problems:
            print("  " + p)
        return 1
    print("[ok] маркеры и перекрёстные ссылки в порядке")
    return 0


def collect_markers(readme: str, problems: list[str]) -> None:
    begins = BEGIN.findall(readme)
    ends = END.findall(readme)
    for kind in ("server", "client"):
        if begins.count(kind) != 1 or ends.count(kind) != 1:
            problems.append(
                f"README.md: маркер docs:{kind} должен встречаться ровно один раз "
                f"(begin={begins.count(kind)}, end={ends.count(kind)})"
            )
            continue
        body = readme.split(f"<!-- docs:{kind}:begin -->", 1)[1].split(
            f"<!-- docs:{kind}:end -->", 1
        )[0]
        meaningful = [
            line
            for line in body.splitlines()
            if line.strip() and not line.strip().startswith("<!--")
        ]
        if not meaningful:
            problems.append(f"README.md: блок docs:{kind} пуст — артефакт не собрать")


def collect_structure(readme: str) -> tuple[set[int], set[tuple[int, int]], set[str]]:
    chapters: set[int] = set()
    subsections: set[tuple[int, int]] = set()
    appendices: set[str] = set()
    for line in readme.splitlines():
        m = re.match(r"^## (\d+)\.", line)
        if m:
            chapters.add(int(m.group(1)))
        m = re.match(r"^### (\d+)\.(\d+)\.?", line)
        if m:
            subsections.add((int(m.group(1)), int(m.group(2))))
        m = re.match(r"^## Приложение ([А-ЯA-Z])\.", line)
        if m:
            appendices.add(m.group(1))
    return chapters, subsections, appendices


def iter_targets(root: Path):
    for pattern in TARGET_GLOBS:
        for path in sorted(root.glob(pattern)):
            if path.is_file():
                yield path


if __name__ == "__main__":
    sys.exit(main())

