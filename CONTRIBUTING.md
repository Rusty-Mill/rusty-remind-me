# Contributing Guidelines

Thank you for contributing to `rusty_remind_me`! This document outlines our development workflows, coding standards, and testing procedures.

---

## 1. Development Setup

### Prerequisites
- **Rust Toolchain**: pinned in `rust-toolchain.toml` (kept in step with rusty_mill's, whose crates this builds against); `rust-version` 1.89 is the declared floor. Use 1.98.1 to match CI.

### Local Workspace Setup
Run cargo from the repository root; `--workspace` is this product's five crates (`remind_me_core`, `remind_me_mcp`, `remind_me_api`, `remind_me_remote`, and the `rusty-remind-me` CLI in `crates/remind_me_cli`). Monorepo crates (`rusty_mcp_server`, `rusty_tokio`, …) are git dependencies on `Rusty-Mill/rusty_mill`, all pinned to one `libs-*` tag in the root `Cargo.toml`. To move to a newer tag, change it there, run `cargo update`, and open a PR; a fix needed in one of those crates lands in rusty_mill first (its ADR-0013).

```bash
# Clone the repository
git clone https://github.com/Rusty-Mill/rusty-remind-me
cd rusty-remind-me

# Validate cargo dependencies and path resolution
cargo check --workspace

# Run tests
cargo test --workspace
```

---

## 2. Code Quality & Standards

We enforce strict Rust idiom code quality across the workspace:

### Formatting & Linting
Run the following commands before submitting code:

```bash
# Format code according to Rust standard style
cargo fmt --all

# Run Clippy lints
cargo clippy --workspace --all-targets -- -D warnings
```

### Key Coding Conventions
1. **Zero Warnings**: All code should compile cleanly without warnings.
2. **Error Handling**: Use explicit `thiserror` and `Result<T, E>` types instead of `.unwrap()` or `.expect()` in non-test code.
3. **Thread safety**. Keep the handle from `Database::store()` scoped to the operation. Pass it into helpers to avoid relocking. See [concurrency](ARCHITECTURE.md#6-concurrency) for background access.
4. **Preserve Comments & Docstrings**: Maintain architectural comments explaining mathematical formulas (e.g. ACT-R decay and RRF scoring).

---

## 3. Testing Standards

Every feature or bug fix must be accompanied by automated unit or integration tests.

### Running Test Suites
```bash
# Run unit tests across all five crates
cargo test --workspace

# Run a specific test by name
cargo test test_database_creation_and_add_memory

# Run tests with output printed
cargo test -p remind_me_core -- --nocapture
```

### Test Locations
- **Unit Tests**: Placed inside module files within `src/` (e.g., `vitality.rs`, `retrieval.rs`) under `#[cfg(test)]`.
- **Integration Tests**: Placed in crate `tests/` directories (e.g., `crates/remind_me_core/tests/db_test.rs`).

### Changing environment variables in tests
Use `crate::test_env::set_var` / `remove_var` (`crates/remind_me_core/src/test_env.rs`), never `std::env::set_var` / `remove_var`; `clippy.toml` rejects the `std` pair. Tests run on parallel threads, and a raw write can segfault the whole test binary if it lands while SQLite is reading the environment during its first-connection setup. The helper finishes that setup before writing. An integration test binary declares the helper with `#[path = "../src/test_env.rs"] mod test_env;` (`../../remind_me_core/src/test_env.rs` from another crate). A test that depends on a variable's *value* still holds its file's env lock.

---

## 4. Rusty Mill dependencies

**Do not add a `rusty_*` crate speculatively.** If a real call site
needs a capability one of them provides, add it to the root
`[workspace.dependencies]` with the same `git` URL and `tag` as the others
(rusty_mill ADR-0013) and use it via `crate.workspace = true`. The layer rule
still holds: this is an app, so it may use rusty_mill's `foundation/`,
`platform/` and `libs/` crates, and nothing there may depend on it.

---

## 5. Pull Request Checklist

Before submitting a Pull Request:
- [ ] `cargo check --workspace` compiles cleanly.
- [ ] `cargo test --workspace` passes all unit and integration tests.
- [ ] `cargo fmt --all` formats all code files.
- [ ] The relevant [documentation](docs/README.md) is updated if API signatures or CLI subcommands changed.
