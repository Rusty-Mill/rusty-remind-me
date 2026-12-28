//! Record the commit being built, and link `liblzma` when the `stack-dumps`
//! feature is on.
//!
//! The linking exists because of a genuinely confusing failure. `rstack-self` links
//! `libunwind-ptrace`, whose Ubuntu build carries undefined references to
//! `lzma_*` (it reads XZ-compressed debug sections). Whether the link
//! *succeeds* then depends on something neither this crate nor `rstack-self`
//! controls: some builds of `libunwind.so` declare `DT_NEEDED` on
//! `liblzma.so.5`, which lets the linker resolve those symbols by accident,
//! and some do not.
//!
//! That difference is invisible until it bites. The feature built and its
//! tests passed on a machine whose `libunwind.so` declared the dependency, and
//! failed on a CI runner whose did not, with:
//!
//! ```text
//! rust-lld: error: undefined reference: lzma_stream_buffer_decode
//!   >>> referenced by /usr/lib/x86_64-linux-gnu/libunwind-ptrace.so
//!       (disallowed by --no-allow-shlib-undefined)
//! ```
//!
//! Asking for `lzma` explicitly makes the requirement real rather than
//! incidental, so the link behaves the same on both. The alternative --
//! `--allow-shlib-undefined` -- would silence the error and leave the symbols
//! genuinely unresolved, turning a build failure into a crash the first time a
//! dump touches a compressed debug section. Worse, and later.
//!
//! `liblzma-dev` (for the `liblzma.so` symlink) is therefore part of what the
//! `stack-dumps` feature needs, alongside `libunwind-dev`. Both are listed in
//! the feature's comment in `Cargo.toml` and installed by the CI step.

fn main() {
    // Cargo re-runs a build script on any change by default, which would
    // invalidate the whole crate's cache constantly. This one depends on
    // nothing but its own source.
    println!("cargo:rerun-if-changed=build.rs");
    record_commit();

    let stack_dumps = std::env::var_os("CARGO_FEATURE_STACK_DUMPS").is_some();
    let linux = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux");
    if stack_dumps && linux {
        println!("cargo:rustc-link-lib=lzma");
    }
}

/// Set `REMIND_ME_COMMIT` to the checkout's short commit, or `unknown` for a
/// build outside a git checkout (a source tarball, a vendored copy).
fn record_commit() {
    let commit = git(&["rev-parse", "--short=9", "HEAD"]);
    println!(
        "cargo:rustc-env=REMIND_ME_COMMIT={}",
        commit.as_deref().unwrap_or("unknown")
    );
    // `logs/HEAD` grows on every commit and checkout; a missing path would
    // make Cargo rerun this on every build.
    for name in ["HEAD", "logs/HEAD"] {
        let path = git(&["rev-parse", "--git-path", name]);
        if let Some(path) = path.filter(|p| std::path::Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

/// The trimmed output of a git command, or `None` if it failed.
fn git(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    Some(text.trim().to_string()).filter(|t| out.status.success() && !t.is_empty())
}
