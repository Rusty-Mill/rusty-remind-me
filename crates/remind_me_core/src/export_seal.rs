//! The seal on a generated decisions or questions file (card #1712, plan
//! §4.3 of `docs/design/pack-switch-plan.md`).
//!
//! The file's last line holds the SHA-256 of every byte before it. CI can't
//! reach the store, so it can't run `export --check`; it can recompute the
//! seal with `sed '$d' FILE | sha256sum` and so catch a hand edit without
//! a remind-me binary. Drift from the log is `--check`'s job, on the host.

/// What the seal line starts with.
pub const PREFIX: &str = "<!-- remind-me sha256:";

/// `body` with its seal line appended. A body without a final newline gets
/// one first, so `sed '$d'` reproduces exactly the bytes that were hashed.
pub fn seal(body: &str) -> String {
    let mut out = body.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let hash = sha256::digest(out.as_str());
    out.push_str(&format!(
        "{PREFIX}{hash}; verify: sed '$d' FILE | sha256sum -->\n"
    ));
    out
}

/// Why a file's seal does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealError {
    /// The last line is not a seal: not a generated file, or the seal was
    /// edited away.
    Missing,
    /// The body was changed after it was generated.
    Mismatch { sealed: String, actual: String },
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => write!(f, "no remind-me seal on the last line"),
            Self::Mismatch { sealed, actual } => write!(
                f,
                "edited after generation: sealed sha256 {sealed}, body is {actual}"
            ),
        }
    }
}

impl std::error::Error for SealError {}

/// Whether `text` is a sealed file whose body is unchanged. Store-free.
pub fn verify(text: &str) -> Result<(), SealError> {
    let without_newline = text.strip_suffix('\n').ok_or(SealError::Missing)?;
    let start = without_newline.rfind('\n').map_or(0, |i| i + 1);
    let (body, last) = text.split_at(start);
    let sealed = last
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.split(';').next())
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(SealError::Missing)?;
    let actual = sha256::digest(body);
    if actual.eq_ignore_ascii_case(sealed) {
        return Ok(());
    }
    Err(SealError::Mismatch {
        sealed: sealed.to_string(),
        actual,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_body_verifies_and_the_seal_is_the_last_line() {
        let sealed = seal("# Decisions: mill\n\n| D1 | x |\n");
        assert!(sealed.starts_with("# Decisions: mill\n\n| D1 | x |\n<!-- remind-me sha256:"));
        assert!(sealed.ends_with("; verify: sed '$d' FILE | sha256sum -->\n"));
        assert_eq!(verify(&sealed), Ok(()));
    }

    #[test]
    fn the_hash_is_sha256_of_every_byte_before_the_seal_line() {
        // sha256 of "a\n", as `printf 'a\n' | sha256sum` prints it.
        let sealed = seal("a");
        assert_eq!(
            sealed,
            "a\n<!-- remind-me sha256:\
             87428fc522803d31065e7bce3cf03fe475096631e5e07bbd7a0fde60c4cf25c7; \
             verify: sed '$d' FILE | sha256sum -->\n"
        );
    }

    #[test]
    fn sealing_is_byte_stable() {
        assert_eq!(seal("x\n"), seal("x\n"));
    }

    #[test]
    fn an_edited_body_is_a_mismatch() {
        let sealed = seal("| D1 | keep |\n");
        let edited = sealed.replace("keep", "kept");
        assert!(matches!(verify(&edited), Err(SealError::Mismatch { .. })));
    }

    #[test]
    fn a_file_without_a_seal_is_missing() {
        for text in [
            "",
            "no newline",
            "# Decisions\n| D1 |\n",
            "<!-- remind-me sha256:abc -->\n",
        ] {
            assert_eq!(verify(text), Err(SealError::Missing), "{text:?}");
        }
    }

    #[test]
    fn a_seal_with_no_body_hashes_the_empty_string() {
        let only = seal("");
        assert_eq!(verify(&only), Ok(()));
        assert!(only.starts_with('\n'));
    }
}
