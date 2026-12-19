#!/usr/bin/env bash
# Check the seal on generated decision and question files (Mill Board #1712, D249).
# Usage: check_export_seals.sh REPO [MAP]
# Reads MAP (default docs/handoff/packs.tsv: repo, path, project, template and
# an optional last column, filter, the exact --only/--except flag, D1155) and,
# for each row of REPO, recomputes the SHA-256 of every byte before the last
# line and compares it with the hash that line holds, and checks that the
# file's header names the row's template, project and filter, so one valid export
# copied over another fails. A missing map, or one with no row for REPO,
# fails too. A row with template adr names a directory: every *.md in it is
# checked for its seal (card #1882). No remind-me binary needed.
set -euo pipefail

repo="${1:?usage: check_export_seals.sh REPO [MAP]}"
map="${2:-docs/handoff/packs.tsv}"
prefix='<!-- remind-me sha256:'
failed=0
rows=0

# Whether adr directory DIR is a sealed export of PROJECT: every file seals,
# the index names this template and project, and the index and the directory
# hold the same files (a deleted or extra ADR file fails).
adr_dir_holds() {
  local dir="$1" project="$2" ok=0 file header listed present
  if [ ! -f "$dir/README.md" ]; then
    echo "$dir/README.md: missing" >&2; return 1
  fi
  for file in "$dir"/*.md; do
    seal_holds "$file" || ok=1
  done
  header="$(sed -n 3p "$dir/README.md")"
  case "$header" in
    *"--template adr --project $project\`"* | *"--template adr --project '$project'\`"*) ;;
    *) echo "$dir/README.md: header is not the adr export of $project" >&2; ok=1 ;;
  esac
  listed="$(grep -o '](\([0-9]\{4\}-[a-z0-9-]*\.md\))' "$dir/README.md" | sed 's/^](//; s/)$//' | sort)"
  present="$(cd "$dir" && ls -1 [0-9][0-9][0-9][0-9]-*.md 2> /dev/null | sort)"
  if [ "$listed" != "$present" ]; then
    echo "$dir: files differ from the index (missing or extra ADR file)" >&2; ok=1
  fi
  return "$ok"
}

# Whether FILE ends in a seal that matches the bytes before it; says why not.
seal_holds() {
  local file="$1" last sealed actual
  last="$(tail -n 1 "$file")"
  case "$last" in
    "$prefix"*) ;;
    *) echo "$file: no seal on the last line" >&2; return 1 ;;
  esac
  sealed="${last#"$prefix"}"
  sealed="${sealed%%;*}"
  actual="$(sed '$d' "$file" | sha256sum | cut -d' ' -f1)"
  if [ "$sealed" != "$actual" ]; then
    echo "$file: edited after generation; regenerate it from remind-me" >&2; return 1
  fi
}

if [ ! -r "$map" ]; then
  echo "$map: cannot read the pack map" >&2; exit 1
fi
body="$(tail -n +2 "$map")"

while IFS=$'\t' read -r row_repo path project template filter; do
  [ "$row_repo" = "$repo" ] || continue
  rows=$((rows + 1))
  if [ "$template" = adr ]; then
    # An adr row names a directory: every file in it is a sealed export.
    if [ ! -d "$path" ]; then
      echo "$path: missing" >&2; failed=1; continue
    fi
    adr_dir_holds "$path" "$project" || failed=1
    continue
  fi
  if [ ! -f "$path" ]; then
    echo "$path: missing" >&2; failed=1; continue
  fi
  seal_holds "$path" || { failed=1; continue; }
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
