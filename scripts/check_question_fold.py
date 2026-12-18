#!/usr/bin/env python3
"""Check that a generated question list keeps every open hand-written question.

Usage: check_question_fold.py OLD NEW DECISIONS [--allow-closed REF ...]

OLD is the hand-written OPEN_QUESTIONS.md before a pack switch (Mill Board
#1712); NEW is the generated questions export; DECISIONS is the generated
decisions export of the same project. For every open question in OLD
(`- [ ] Q<n> (<date>, <blocking>): ...`, or a Markdown table row whose first
cell is a ref with a digit, `| PT5 | question | ... |`, as Wheelhouse wrote
them; a table row carries no blocking flag or condition):

- NEW lists the same ref;
- if NEW still lists it open, its blocking flag equals OLD's (the leading y or
  n of OLD's note), and a conditional note ("n for the fix; y before X") appears
  word for word on the line; the export renders a `blocking_until` condition
  as `(<date>, n until <text>)` (D1180);
- if NEW lists it closed (`- [x] Q6 → D34`), that is a status change a person
  must confirm: it is reported unless REF is passed with `--allow-closed`
  after checking that the decision really answers it, and even then every
  target must be a decision ref in DECISIONS. A known decision id is not
  proof of closure (a decision can cite a question it leaves open).

A ref that OLD or NEW lists more than once is reported: the check matches by
ref, so a repeat would let one question hide the loss of another. An OLD
with no open question at all is reported too: a format the parser misses must
not pass as "nothing lost". On success it prints the count it checked to
stderr, so a clean run shows its inventory.

Offline: reads only the three files. Prints each loss and exits 1.
"""
from __future__ import annotations

import re
import sys
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

REF = r"(?P<ref>[A-Za-z][\w-]*)"
OLD_OPEN = re.compile(rf"^- \[ \] {REF} \(")
OLD_ROW = re.compile(r"^\| (?P<ref>[A-Za-z][\w-]*\d[\w-]*) \|")
NEW_OPEN = re.compile(rf"^- \[ \] {REF} \((?:[^,)]*, )?(?P<flag>[yn])(?:\)| until )")
NEW_CLOSED = re.compile(rf"^- \[x\] {REF} → (?P<targets>.+)$")
DECISION_ROW = re.compile(r"^\| (?P<ref>[^|\s][^|]*?) \|")


@dataclass(frozen=True)
class Asked:
    """An open hand-written question: its blocking flag and any condition."""

    flag: str
    condition: str


@dataclass(frozen=True)
class Listed:
    """How the export lists a ref: open with a flag, or closed with targets."""

    flag: str | None
    targets: tuple[str, ...]
    line: str
    until: str | None = None


DATE = re.compile(r"^\d{4}-\d{2}-\d{2},\s*")
FLAG_START = re.compile(r"^[yn](?:$|[\s;])")


def without_date(cell: str) -> str:
    """A blocking cell without its leading "when" part (a date, or "scheduled").

    The cell is "<when>, <blocking>" or just "<blocking>"; the first part is
    dropped only when what follows it starts with a y or n flag, so commas
    inside a dateless condition survive.
    """
    if DATE.match(cell):
        return DATE.sub("", cell, count=1).strip()
    head, sep, rest = cell.partition(", ")
    return rest.strip() if sep and FLAG_START.match(rest.strip()) else cell.strip()


def balanced(line: str, start: int) -> str | None:
    """The text from `start` up to the ")" that closes the "(" before it.

    Nested parentheses are counted, so a condition such as
    "n until Phase 3 (QA): sign-off" stays whole. None if it never closes.
    """
    depth = 1
    for index in range(start, len(line)):
        depth += {"(": 1, ")": -1}.get(line[index], 0)
        if depth == 0:
            return line[start:index]
    return None


def asked(text: str) -> dict[str, Asked]:
    """Open questions of a hand-written file, by ref."""
    found: dict[str, Asked] = {}
    for line in text.splitlines():
        if row := OLD_ROW.match(line):
            found[row["ref"]] = Asked("", "")
            continue
        match = OLD_OPEN.match(line)
        if not match:
            continue
        note = balanced(line, match.end())
        if note is None:
            continue
        note = without_date(note)
        flag = note[:1] if note[:1] in {"y", "n"} else ""
        found[match["ref"]] = Asked(flag, "" if note in {"y", "n"} else note)
    return found


def unclosed(text: str) -> list[str]:
    """Refs of open questions whose "(" cell never closes, so none is skipped."""
    return [
        m["ref"]
        for line in text.splitlines()
        if (m := OLD_OPEN.match(line)) and balanced(line, m.end()) is None
    ]


def rendered_until(line: str) -> str | None:
    """The "n until <text>" part of an export line's cell, if it has one."""
    match = OLD_OPEN.match(line)
    cell = balanced(line, match.end()) if match else None
    if cell is None:
        return None
    note = without_date(cell)
    return note if " until " in note else None


def listed(text: str) -> dict[str, Listed]:
    """Every ref the export lists, open or closed."""
    found: dict[str, Listed] = {}
    for line in text.splitlines():
        if match := NEW_OPEN.match(line):
            found.setdefault(match["ref"], Listed(match["flag"], (), line, rendered_until(line)))
        elif match := NEW_CLOSED.match(line):
            targets = tuple(t.strip() for t in match["targets"].split(","))
            found.setdefault(match["ref"], Listed(None, targets, line))
    return found


def repeated(text: str, *patterns: re.Pattern[str]) -> list[str]:
    """Refs that more than one line of `text` matching `patterns` lists."""
    counts = Counter(
        m["ref"] for line in text.splitlines() for pat in patterns if (m := pat.match(line))
    )
    return sorted(ref for ref, n in counts.items() if n > 1)


def decision_refs(text: str) -> set[str]:
    """The refs in the first column of a decisions export's table."""
    refs = {m["ref"].strip() for line in text.splitlines() if (m := DECISION_ROW.match(line))}
    return refs - {"D", "—", "---"}


def losses(old: str, new: str, decisions: str, allow_closed: frozenset[str] = frozenset()) -> list[str]:
    """Every open question of `old` that `new` drops, changes or closes wrongly."""
    known = decision_refs(decisions)
    exported = listed(new)
    questions = asked(old)
    if not questions:
        return ["OLD: no open question found; check its format"]
    problems = [f"{ref}: listed more than once in OLD" for ref in repeated(old, OLD_OPEN, OLD_ROW)]
    problems += [f"{ref}: blocking cell in OLD never closes" for ref in unclosed(old)]
    problems += [
        f"{ref}: listed more than once in NEW" for ref in repeated(new, NEW_OPEN, NEW_CLOSED)
    ]
    for ref, question in questions.items():
        entry = exported.get(ref)
        if entry is None:
            problems.append(f"{ref}: missing")
            continue
        if entry.flag is None:
            if ref not in allow_closed:
                problems.append(
                    f"{ref}: closed in the export (→ {', '.join(entry.targets)}); "
                    "confirm the decision answers it, then pass --allow-closed"
                )
                continue
            bad = [t for t in entry.targets if t not in known]
            if bad:
                problems.append(f"{ref}: closed without a known decision: {', '.join(bad)}")
            continue
        if question.flag and entry.flag != question.flag:
            problems.append(f"{ref}: blocking flag {question.flag} became {entry.flag}")
        if entry.until is not None and question.condition:
            # A rendered condition (blocking_until) must match the cell itself,
            # so text copied into the question cannot hide a shortened cell.
            if entry.until != question.condition:
                problems.append(f"{ref}: blocking condition lost: {question.condition!r}")
        elif question.condition and question.condition not in entry.line:
            problems.append(f"{ref}: blocking condition lost: {question.condition!r}")
    return problems


def main(argv: list[str]) -> int:
    paths, allowed = argv[1:4], argv[4:]
    if len(paths) != 3 or len(allowed) % 2 or any(f != "--allow-closed" for f in allowed[::2]):
        print("Usage: check_question_fold.py OLD NEW DECISIONS [--allow-closed REF ...]", file=sys.stderr)
        return 2
    old, new, decisions = (Path(p).read_text(encoding="utf-8") for p in paths)
    problems = losses(old, new, decisions, frozenset(allowed[1::2]))
    for problem in problems:
        print(problem)
    if not problems:
        print(f"ok: {len(asked(old))} open questions in OLD, each accounted for", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
