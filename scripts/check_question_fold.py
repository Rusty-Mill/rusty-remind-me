#!/usr/bin/env python3
"""Check that a generated question list keeps every open hand-written question.

Usage: check_question_fold.py OLD NEW

OLD is the hand-written OPEN_QUESTIONS.md before a pack switch (Mill Board
#1712); NEW is the generated export. For every open question in OLD
(`- [ ] Q<n> (<date>, <blocking>): ...`), NEW must list the same ref, and when
OLD's blocking note is more than a bare y or n (for example "n for the #528
restore fix; y before the host is anything but Linux"), that wording must
appear on the ref's line in NEW. Offline: reads only the two files.
Exits 1 and prints each loss.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

OPEN = re.compile(r"^- \[ \] (?P<ref>[A-Za-z][\w-]*) \((?P<note>[^)]*)\)")
LISTED = re.compile(r"^- \[[ x]\] (?P<ref>[A-Za-z][\w-]*)\b")


def open_questions(text: str) -> dict[str, str]:
    """Map each open question's ref to its blocking condition ('' when bare)."""
    found: dict[str, str] = {}
    for line in text.splitlines():
        match = OPEN.match(line)
        if not match:
            continue
        parts = [p.strip() for p in match["note"].split(",", 1)]
        condition = parts[1] if len(parts) == 2 else ""
        found[match["ref"]] = "" if condition in {"y", "n"} else condition
    return found


def listed_lines(text: str) -> dict[str, str]:
    """Map each listed ref (open or ticked) to its full line."""
    lines: dict[str, str] = {}
    for line in text.splitlines():
        match = LISTED.match(line)
        if match:
            lines.setdefault(match["ref"], line)
    return lines


def losses(old: str, new: str) -> list[str]:
    """Every open question of `old` that `new` drops or loses wording of."""
    new_lines = listed_lines(new)
    problems: list[str] = []
    for ref, condition in open_questions(old).items():
        line = new_lines.get(ref)
        if line is None:
            problems.append(f"{ref}: missing")
        elif condition and condition not in line:
            problems.append(f"{ref}: blocking condition lost: {condition!r}")
    return problems


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__.strip().splitlines()[2], file=sys.stderr)
        return 2
    old, new = (Path(p).read_text(encoding="utf-8") for p in argv[1:])
    problems = losses(old, new)
    for problem in problems:
        print(problem)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
