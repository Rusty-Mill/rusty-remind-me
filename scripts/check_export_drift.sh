#!/usr/bin/env bash
# Report generated decision and question files that are behind the remind-me
# log (Mill Board #1712, pack-switch-plan §4.3). Runs on the store's host, as
# a daily timer beside `dialogs check`; CI can't reach the store.
#
# Usage: check_export_drift.sh [WORKDIR]
# Clones each repo below (shallow, default branch), reads its pack map, and
# for each of its own rows runs `export --check` through the running daemon
# in the store container. Prints `ok REPO PATH` or `stale: REPO PATH` per row;
# exits 1 when any row is stale or a check could not run. Read-only: the
# export writes nothing, and the clones are deleted on exit.
#
# Environment: CONTAINER (default remind-me-daemon), PODMAN (default podman).
set -euo pipefail

container="${CONTAINER:-remind-me-daemon}"
podman="${PODMAN:-podman}"
work="${1:-$(mktemp -d)}"
trap 'rm -rf "$work"' EXIT

# repo name, clone URL, pack map path in that repo
repos=(
  "rusty-remind-me https://github.com/Rusty-Mill/rusty-remind-me docs/handoff/packs.tsv"
  "rusty_mill https://github.com/Rusty-Mill/rusty_mill docs/projects/packs.tsv"
)

failed=0
"$podman" exec "$container" mkdir -p /tmp/drift

check_row() {
  local repo="$1" dir="$2" path="$3" project="$4" template="$5" filter="$6" n="$7"
  local inside="/tmp/drift/$n.md"
  if [ ! -f "$dir/$path" ]; then
    echo "stale: $repo $path (missing)"; return 1
  fi
  "$podman" cp "$dir/$path" "$container:$inside"
  # The filter is two plain words (`--only tag:default`): split on purpose.
  # shellcheck disable=SC2086
  if "$podman" exec "$container" rusty-remind-me export --template "$template" \
      --project "$project" $filter --out "$inside" --check >/dev/null; then
    echo "ok $repo $path"
  else
    echo "stale: $repo $path"; return 1
  fi
}

n=0
for entry in "${repos[@]}"; do
  read -r repo url map <<< "$entry"
  dir="$work/$repo"
  if ! git clone -q --depth 1 "$url" "$dir"; then
    echo "error: cannot clone $repo" >&2; failed=1; continue
  fi
  if [ ! -r "$dir/$map" ]; then
    echo "error: $repo has no $map" >&2; failed=1; continue
  fi
  while IFS=$'\t' read -r row_repo path project template filter; do
    [ "$row_repo" = "$repo" ] || continue
    n=$((n + 1))
    check_row "$repo" "$dir" "$path" "$project" "$template" "${filter:-}" "$n" || failed=1
  done < <(tail -n +2 "$dir/$map")
done

"$podman" exec "$container" rm -rf /tmp/drift
if [ "$n" -eq 0 ]; then
  echo "error: no pack rows found" >&2; failed=1
fi
exit "$failed"
