"""Подсчёт строк в репозитории по расширениям (только отслеживаемые git файлы).

Запуск: python tools/count_loc.py
Бинарные и lock-файлы исключаются, чтобы в «строки кода» не попали чужие зависимости.
"""
from __future__ import annotations

import collections
import subprocess
import sys
from pathlib import Path

CODE_EXT = {
    ".rs": "Rust",
    ".py": "Python",
    ".ts": "TypeScript",
    ".mjs": "JS/ESM",
    ".js": "JS/ESM",
    ".ps1": "PowerShell",
    ".sh": "Shell",
    ".cmd": "Batch",
    ".command": "Shell",
    ".vbs": "VBScript",
}
MARKUP_EXT = {
    ".toml": "TOML",
    ".yaml": "YAML",
    ".yml": "YAML",
    ".json": "JSON",
    ".xml": "XML",
    ".html": "HTML",
    ".conf": "conf",
    ".lst": "list",
}
DOC_EXT = {".md": "Markdown", ".txt": "Text"}
SKIP_NAMES = {
    "Cargo.lock",
    "package-lock.json",
    "requirements.lock",
}
SKIP_SUFFIX = {".png", ".ico", ".icns", ".lnk", ".gz", ".patch", ".db", ".plist"}


def main() -> int:
    root = Path(__file__).resolve().parents[1]
    out = subprocess.run(
        ["git", "ls-files"], cwd=root, capture_output=True, text=True, check=True
    )
    files = [line.strip() for line in out.stdout.splitlines() if line.strip()]

    groups: dict[str, list[int]] = collections.defaultdict(lambda: [0, 0])
    listing: list[tuple[int, str, str]] = []

    for rel in files:
        path = root / rel
        name = path.name
        ext = path.suffix.lower()
        if name in SKIP_NAMES or ext in SKIP_SUFFIX:
            continue
        if ext in CODE_EXT:
            group = "code/" + CODE_EXT[ext]
        elif ext in MARKUP_EXT:
            group = "data/" + MARKUP_EXT[ext]
        elif ext in DOC_EXT:
            group = "docs/" + DOC_EXT[ext]
        else:
            continue
        try:
            data = path.read_bytes()
        except OSError as exc:  # noqa: PERF203
            print(f"! {rel}: {exc}", file=sys.stderr)
            continue
        lines = data.count(b"\n") + (0 if data.endswith(b"\n") or not data else 1)
        groups[group][0] += 1
        groups[group][1] += lines
        listing.append((lines, group, rel))

    buckets = collections.defaultdict(lambda: [0, 0])
    for group, (cnt, lines) in groups.items():
        family = group.split("/", 1)[0]
        buckets[family][0] += cnt
        buckets[family][1] += lines

    print(f"{'группа':<22}{'файлов':>8}{'строк':>12}")
    print("-" * 42)
    for group in sorted(groups):
        cnt, lines = groups[group]
        print(f"{group:<22}{cnt:>8}{lines:>12}")
    print("-" * 42)
    for family in ("code", "data", "docs"):
        if family in buckets:
            cnt, lines = buckets[family]
            print(f"{family.upper():<22}{cnt:>8}{lines:>12}")
    total_files = sum(v[0] for v in buckets.values())
    total_lines = sum(v[1] for v in buckets.values())
    print("-" * 42)
    print(f"{'ВСЕГО':<22}{total_files:>8}{total_lines:>12}")

    print("\nТоп-20 самых крупных файлов:")
    for lines, _group, rel in sorted(listing, reverse=True)[:20]:
        print(f"{lines:>7}  {rel}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
