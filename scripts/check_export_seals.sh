#!/usr/bin/env bash
# Check the seal on generated decision and question files (Mill Board #1712, D249).
# Usage: check_export_seals.sh REPO [MAP]
# Reads MAP (default docs/handoff/packs.tsv: repo, path, project, template and
# an optional last column, filter, the exact --only/--except flag, D1155) and,
# for each row of REPO, recomputes the SHA-256 of every byte before the last
# line and compares it with the hash that line holds, and checks that the
# file's header names the row's template, project and filter, so one valid export
# copied over another fails. A missing map, or one with no row for REPO,
# fails too. No remind-me binary needed.
set -euo pipefail

repo="${1:?usage: check_export_seals.sh REPO [MAP]}"
map="${2:-docs/handoff/packs.tsv}"
prefix='<!-- remind-me sha256:'
failed=0
rows=0

if [ ! -r "$map" ]; then
  echo "$map: cannot read the pack map" >&2; exit 1
fi
body="$(tail -n +2 "$map")"

while IFS=$'\t' read -r row_repo path project template filter; do
  [ "$row_repo" = "$repo" ] || continue
  rows=$((rows + 1))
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
  header="$(sed -n 3p "$path")"
  tail_args="${filter:+ $filter}"
  case "$header" in
    *"--template $template --project $project$tail_args\`"* | *"--template $template --project '$project'$tail_args\`"*) ;;
    *) echo "$path: header is not the $template export of $project${filter:+ ($filter)}" >&2; failed=1 ;;
  esac
done <<< "$body"

if [ "$rows" -eq 0 ]; then
  echo "$map: no row for $repo" >&2; failed=1
fi
exit "$failed"
