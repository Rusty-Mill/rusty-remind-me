# Releases

## Releases and versioning

`.github/workflows/release.yml` watches
every push to `main` that touches one of this product's crate manifests.
When their `version` has moved past the last published version
(checked against existing `vX.Y.Z` tags — nothing
hand-maintains a changelog of already-shipped versions), it:

1. Builds `rusty-remind-me` in release mode,
   natively, for `x86_64-unknown-linux-gnu`, `x86_64-apple-darwin`,
   `aarch64-apple-darwin`, and `x86_64-pc-windows-msvc` — one job per
   platform, no cross-compilation, matching the "no system binary at build
   time" convention the optional feature flags already follow (see
   `crates/remind_me_core/Cargo.toml`).
2. Packages the Claude Code plugin surface (`.claude-plugin/`, `commands/`,
   `hooks/`, `.mcp.json`) into its own archive.
3. Publishes a GitHub Release tagged `vX.Y.Z` with all of the
   above attached as downloadable assets.

Bumping the version is therefore the entire release process — there is no
separate "cut a release" step, and nothing here pushes a tag by hand; the
release action creates it from the version it read.

The five crates each carry their own literal `version`, and must be bumped together
with `.claude-plugin/plugin.json`'s `"version"`.
`scripts/get_workspace_version.sh` fails if the five disagree, and
`scripts/check_plugin_version.sh` fails if the plugin manifest differs from
them; both run on every PR touching this directory (the
`plugin-version` job in `.github/workflows/ci.yml`, covered by its
`required-gate`), so a bump that
misses one never merges — the release's plugin archive is never a version
behind the binaries it ships alongside.
