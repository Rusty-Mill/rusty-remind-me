#!/usr/bin/env bash
# Check the seal on generated decision and question files (Mill Board #1712, D249).
# Usage: check_export_seals.sh REPO [MAP]
# Reads MAP (default docs/handoff/packs.tsv: repo, path, project, template) and,
# for each row of REPO, recomputes the SHA-256 of every byte before the last
# line and compares it with the hash that line holds. No remind-me binary needed.
set -euo pipefail

repo="${1:?usage: check_export_seals.sh REPO [MAP]}"
map="${2:-docs/handoff/packs.tsv}"
prefix='<!-- remind-me sha256:'
failed=0

while IFS=$'\t' read -r row_repo path _project _template; do
  [ "$row_repo" = "$repo" ] || continue
  if [ ! -f "$path" ]; then
    echo "$path: missing" >&2; failed=1; continue
  fi
  last="$(tail -n 1 "$path")"
  case "$last" in
    "$prefix"*) ;;
    *) echo "$path: no seal on the last line" >&2; failed=1; continue ;;
  esac
  sealed="${last#"$prefix"}"
  sealed="${sealed%%;*}"
  actual="$(sed '$d' "$path" | sha256sum | cut -d' ' -f1)"
  if [ "$sealed" != "$actual" ]; then
    echo "$path: edited after generation; regenerate it from remind-me" >&2; failed=1
  fi
done < <(tail -n +2 "$map")

exit "$failed"
