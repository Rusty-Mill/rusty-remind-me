#!/usr/bin/env bash
# Disposable-fixture tests for check_export_drift.sh's row validation: a bad
# pack-map row is refused before anything is copied into the container.
# No store, network or container needed: podman is a logging fake.
set -euo pipefail

here="$(CDPATH= cd -- "$(dirname -- "$0")" > /dev/null && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# A checkout with one good file, a symlinked file, a symlinked dir and a file
# outside the checkout.
dir="$tmp/repo"
mkdir -p "$dir/docs/handoff" "$tmp/outside"
echo good > "$dir/docs/handoff/DECISIONS.md"
echo secret > "$tmp/outside/secret.md"
mkdir -p "$dir/docs/adr" "$dir/docs/adr-linked"
echo adr > "$dir/docs/adr/0001-a.md"
echo adr > "$dir/docs/adr-linked/0001-a.md"
ln -s "$tmp/outside/secret.md" "$dir/docs/adr-linked/0002-b.md"
ln -s "$tmp/outside/secret.md" "$dir/docs/handoff/link.md"
ln -s "$tmp/outside" "$dir/docs/escape"

log="$tmp/podman.log"
cat > "$tmp/podman" <<EOF
#!/usr/bin/env bash
echo "\$*" >> "$log"
EOF
chmod +x "$tmp/podman"

DRIFT_LIB=1
# shellcheck source=check_export_drift.sh
. "$here/check_export_drift.sh"
podman="$tmp/podman" container=c inbox=/tmp/drift-test

fail=0
expect_refused() {
  : > "$log"
  if check_row r "$dir" "$1" p decisions "${2:-}" 1 2>/dev/null; then
    echo "FAIL: accepted $1 ${2:-}"; fail=1
  elif [ -s "$log" ]; then
    echo "FAIL: copied before refusing $1"; fail=1
  fi
}
expect_checked() {
  : > "$log"
  check_row r "$dir" "$1" p decisions "${2:-}" 1 > /dev/null || true
  grep -q "^cp $dir/$1 " "$log" || { echo "FAIL: did not stage $1"; fail=1; }
}

expect_refused ../outside/secret.md
expect_refused /etc/passwd
expect_refused docs/handoff/link.md
expect_refused docs/escape/secret.md
expect_refused docs/./handoff/DECISIONS.md
expect_refused docs/handoff/missing.md
expect_refused docs/handoff
expect_refused 'docs/handoff/DECISIONS.md;x'
expect_refused docs/handoff/DECISIONS.md '--only tag:default --out /etc/x'
expect_refused docs/handoff/DECISIONS.md '--verify x'
expect_refused docs/handoff/DECISIONS.md "--only 'ref:gui design'"
if check_row r "$dir" docs/handoff/DECISIONS.md 'p q' decisions '' 1 2>/dev/null; then
  echo "FAIL: accepted a project with a space"; fail=1
fi
if check_row r "$dir" docs/handoff/DECISIONS.md p roadmap '' 1 2>/dev/null; then
  echo "FAIL: accepted an unknown template"; fail=1
fi

expect_checked docs/handoff/DECISIONS.md
expect_checked docs/handoff/DECISIONS.md '--only tag:default'
grep -q -- '--only tag:default --out' "$log" || { echo "FAIL: filter not passed"; fail=1; }

# An adr row names a directory: staged whole, and refused when it is a file,
# missing, or holds a symlink.
: > "$log"
check_row r "$dir" docs/adr p adr '' 1 > /dev/null || true
grep -q "^cp $dir/docs/adr/. " "$log" || { echo "FAIL: did not stage the adr directory"; fail=1; }
grep -q -- '--template adr --project p --out' "$log" || { echo "FAIL: adr export not run"; fail=1; }
for bad in docs/handoff/DECISIONS.md docs/adr-linked docs/nope; do
  : > "$log"
  if check_row r "$dir" "$bad" p adr '' 1 2>/dev/null; then
    echo "FAIL: accepted adr row $bad"; fail=1
  elif [ -s "$log" ]; then
    echo "FAIL: copied before refusing adr row $bad"; fail=1
  fi
done

[ "$fail" -eq 0 ] && echo "ok: drift-check row validation"
exit "$fail"
