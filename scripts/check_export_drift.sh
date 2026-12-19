#!/usr/bin/env bash
# Report generated decision and question files that are behind the remind-me
# log (Mill Board #1712, pack-switch-plan §4.3). Runs on the store's host, as
# a daily timer beside `dialogs check`; CI can't reach the store.
#
# Usage: check_export_drift.sh
# A row with template adr names a directory (card #1882); it is staged whole.
# Clones each repo below (shallow, default branch), reads its pack map, and
# for each of its own rows runs `export --check` through the running daemon
# in the store container. Prints `ok REPO PATH` or `stale: REPO PATH` per row;
# exits 1 when any row is stale, invalid or could not be checked. Read-only:
# the export writes nothing, and the clones are deleted on exit.
#
# The maps come from the clones, so every row is validated before anything is
# copied: the path must name a regular file inside that checkout (no absolute
# path, no `..`, no symlink anywhere on it), and the template, project and
# filter must have their expected shapes.
#
# Environment: CONTAINER (default remind-me-daemon), PODMAN (default podman).
# DRIFT_LIB=1 only defines the functions (for scripts/test_check_export_drift.sh).
set -euo pipefail

# Why ROW (dir, path, project, template, filter) is refused, or nothing.
row_problem() {
  local dir="$1" path="$2" project="$3" template="$4" filter="$5"
  case "$template" in
    decisions | questions | decisions_jsonl | adr) ;;
    *) echo "unknown template '$template'"; return ;;
  esac
  [[ "$project" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "bad project '$project'"; return; }
  if [ -n "$filter" ] && ! [[ "$filter" =~ ^--(only|except)\ (tag|ref):[A-Za-z0-9._-]+$ ]]; then
    echo "bad filter '$filter'"; return
  fi
  [[ "$path" =~ ^[A-Za-z0-9._/-]+$ ]] || { echo "bad path characters"; return; }
  case "/$path/" in
    //* | */../* | */./*) echo "path not relative and normal"; return ;;
  esac
  local part="$dir" segment
  local IFS=/
  for segment in $path; do
    part="$part/$segment"
    [ -L "$part" ] && { echo "symlink at $segment"; return; }
  done
  if [ "$template" = adr ]; then
    # An adr row names a directory of generated files, none of them a symlink.
    [ -d "$dir/$path" ] || { echo "not a directory"; return; }
    [ -z "$(find "$dir/$path" -type l -print -quit)" ] || { echo "symlink inside"; return; }
  else
    [ -f "$dir/$path" ] || { echo "not a regular file"; return; }
  fi
  local real root
  real="$(realpath -e -- "$dir/$path")" || { echo "cannot resolve"; return; }
  root="$(realpath -e -- "$dir")"
  case "$real" in
    "$root"/*) ;;
    *) echo "outside the checkout"; return ;;
  esac
}

# Check one validated row: stage the file in the container, run the export.
check_row() {
  local repo="$1" dir="$2" path="$3" project="$4" template="$5" filter="$6" n="$7"
  local problem
  problem="$(row_problem "$dir" "$path" "$project" "$template" "$filter")"
  if [ -n "$problem" ]; then
    echo "error: $repo pack map row $path: $problem" >&2; return 1
  fi
  local inside="$inbox/$n.md"
  local -a args=(--template "$template" --project "$project")
  if [ -n "$filter" ]; then
    args+=("${filter%% *}" "${filter#* }")
  fi
  if [ "$template" = adr ]; then
    # `cp DIR/. C:DEST` copies the contents into DEST, so DEST must exist.
    "$podman" exec "$container" mkdir -p "$inside" &&
      "$podman" cp "$dir/$path/." "$container:$inside" || {
      echo "error: cannot stage $repo $path" >&2; return 1
    }
  elif ! "$podman" cp "$dir/$path" "$container:$inside"; then
    echo "error: cannot stage $repo $path" >&2; return 1
  fi
  if "$podman" exec "$container" rusty-remind-me export "${args[@]}" \
      --out "$inside" --check >/dev/null; then
    echo "ok $repo $path"
  else
    echo "stale: $repo $path"; return 1
  fi
}

if [ "${DRIFT_LIB:-}" = 1 ]; then
  return 0 2>/dev/null || exit 0
fi

container="${CONTAINER:-remind-me-daemon}"
podman="${PODMAN:-podman}"
work="$(mktemp -d)"
inbox="/tmp/drift-$$"
trap 'rm -rf "$work"; "$podman" exec "$container" rm -rf "$inbox" || true' EXIT

# repo name, clone URL, pack map path in that repo
repos=(
  "rusty-remind-me https://github.com/Rusty-Mill/rusty-remind-me docs/handoff/packs.tsv"
  "rusty_mill https://github.com/Rusty-Mill/rusty_mill docs/projects/packs.tsv"
  "Expert-Agents https://github.com/baileyrd/Expert-Agents docs/handoff/packs.tsv"
)

failed=0
"$podman" exec "$container" mkdir -p "$inbox"

n=0
for entry in "${repos[@]}"; do
  read -r repo url map <<< "$entry"
  dir="$work/$repo"
  if ! git clone -q --depth 1 "$url" "$dir"; then
    echo "error: cannot clone $repo" >&2; failed=1; continue
  fi
  if [ -L "$dir/$map" ] || [ ! -f "$dir/$map" ]; then
    echo "error: $repo has no regular $map" >&2; failed=1; continue
  fi
  while IFS=$'\t' read -r row_repo path project template filter; do
    [ "$row_repo" = "$repo" ] || continue
    n=$((n + 1))
    check_row "$repo" "$dir" "$path" "$project" "$template" "${filter:-}" "$n" || failed=1
  done < <(tail -n +2 "$dir/$map")
done

if [ "$n" -eq 0 ]; then
  echo "error: no pack rows found" >&2; failed=1
fi
exit "$failed"
