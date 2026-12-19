#!/usr/bin/env bash
# Disposable-fixture test for check_export_seals.sh's adr rows (card #1882):
# a directory of sealed files passes; an edited, unsealed or missing one fails.
set -euo pipefail

here="$(CDPATH= cd -- "$(dirname -- "$0")" > /dev/null && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"

# FILE with body $2 and a seal line, as `export --template adr` writes them.
seal() {
  printf '%s\n' "$2" > "$1"
  printf '<!-- remind-me sha256:%s; verify: sed '"'"'$d'"'"' FILE | sha256sum -->\n' \
    "$(sha256sum < "$1" | cut -d' ' -f1)" >> "$1"
}
fresh() {
  rm -rf docs
  mkdir -p docs/adr
  seal docs/adr/0001-a.md '# ADR-0001: A'
  seal docs/adr/README.md "# ADRs: p

Generated from remind-me by \`rusty-remind-me export --template adr --project p\`; do not hand-edit.

| [ADR-0001](0001-a.md) | A |"
}
printf 'repo\tpath\tproject\ttemplate\tfilter\nr\tdocs/adr\tp\tadr\n' > packs.tsv

fail=0
expect() { # expect ok|fail DESCRIPTION
  if "$here/check_export_seals.sh" r packs.tsv > /dev/null 2>&1; then got=ok; else got=fail; fi
  [ "$got" = "$1" ] || { echo "FAIL: $2 (wanted $1)"; fail=1; }
}

fresh; expect ok "sealed directory"
fresh; echo hand >> docs/adr/0001-a.md; expect fail "edited file"
fresh; printf '# ADR-0001: A\n' > docs/adr/0001-a.md; expect fail "unsealed file"
fresh; rm docs/adr/README.md; expect fail "missing index"
fresh; rm docs/adr/0001-a.md; expect fail "deleted ADR file still in the index"
fresh; seal docs/adr/0002-b.md '# ADR-0002: B'; expect fail "extra ADR file not in the index"
fresh; sed -i 's/^r\tdocs\/adr\tp/r\tdocs\/adr\tother/' packs.tsv; expect fail "export of another project"
printf 'repo\tpath\tproject\ttemplate\tfilter\nr\tdocs/adr\tp\tadr\n' > packs.tsv
fresh; rm docs/adr/0001-a.md docs/adr/README.md; expect fail "no files"
rm -rf docs; expect fail "missing directory"

[ "$fail" -eq 0 ] && echo "ok: seal check adr rows"
exit "$fail"
