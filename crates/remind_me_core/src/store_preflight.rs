//! `store preflight`: the read-only checks a copy passes before anything
//! starts on it (R4, card #1756, phases D and F).
//!
//! A normal open runs [`crate::vectors::reconcile_embedding_meta`], which
//! clears every vector when the recorded embedding identity differs from the
//! configured one, so an open is never the check. This reads both stores
//! without that step ([`crate::db::Database::open_unreconciled`]) and asks:
//! does every raw row match ([`crate::store_copy::parity`]), and would the
//! configured embedder keep the target's vectors or clear them?
//!
//! Config only, no network: whether the embedder answers is `available_embedder`'s
//! probe, and the host step checks it. Output names counts and settings, no ids.

use crate::db::vectors::Vectors;
use crate::db::{Result, Store};
use crate::embedder::{configured_embedder, ConfiguredEmbedder};
use crate::store_parity::NOT_COMPARED;
use crate::vectors::embedding_mismatch_info;
use serde::Serialize;

/// One check and how it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    /// `None` when it passed; why it did not otherwise.
    pub failure: Option<String>,
}

impl Check {
    fn of(name: &'static str, failure: Option<String>) -> Self {
        Self { name, failure }
    }
}

/// Run every check; a check that fails does not stop the others.
///
/// # Errors
///
/// A port's error while reading either side.
pub fn run(source: &Store<'_>, target: &Store<'_>) -> Result<Vec<Check>> {
    let differing = crate::store_copy::parity(source, target)?.0;
    Ok(vec![
        Check::of(
            "raw row parity",
            (!differing.is_empty()).then(|| format!("differs: {}", differing.join(", "))),
        ),
        Check::of(
            "table coverage",
            (!NOT_COMPARED.is_empty())
                .then(|| format!("not compared yet: {}", NOT_COMPARED.join(", "))),
        ),
        Check::of(
            "embedding identity",
            identity(target, configured_embedder())?,
        ),
    ])
}

/// Whether the configured embedder would keep `target`'s vectors.
fn identity(target: &Store<'_>, configured: ConfiguredEmbedder) -> Result<Option<String>> {
    let vectors = Vectors::new(target).count()?;
    Ok(match configured {
        ConfiguredEmbedder::Unusable { reason } => Some(reason),
        ConfiguredEmbedder::Off if vectors > 0 => Some(format!(
            "no embedding backend is configured, and the target holds {vectors} vectors \
             semantic search could not use"
        )),
        ConfiguredEmbedder::Off => None,
        ConfiguredEmbedder::Ready(embedder) => {
            embedding_mismatch_info(target, &embedder.identity())?.map(|m| {
                format!(
                    "the target's vectors were made by {:?}, the configured embedder is {:?}: \
                     a normal open would clear all {vectors}",
                    m.stored, m.current
                )
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::engine::EngineTables;
    use crate::db::sqlite::SqliteTables;
    use crate::db::Database;
    use crate::embedder::{EmbedError, EmbedRole, Embedder, EmbeddingIdentity};

    struct Fixed(&'static str);

    impl Embedder for Fixed {
        fn embed(
            &self,
            t: &[String],
            _: EmbedRole,
        ) -> std::result::Result<Vec<Vec<f32>>, EmbedError> {
            Ok(t.iter().map(|_| vec![1.0]).collect())
        }
        fn dim(&self) -> usize {
            1
        }
        fn identity(&self) -> EmbeddingIdentity {
            EmbeddingIdentity {
                backend: "test".into(),
                model: self.0.into(),
                dim: 1,
            }
        }
    }

    fn pair() -> (Database, Database) {
        (
            Database::open_unreconciled(Box::new(EngineTables::open_temporary().unwrap())),
            Database::open_unreconciled(Box::new(SqliteTables::open_in_memory().unwrap())),
        )
    }

    fn with_vector(db: &Database, model: &str) {
        let store = db.store();
        Vectors::new(&store).put("m", 0, &[0, 0, 128, 63]).unwrap();
        Vectors::new(&store)
            .set_meta("backend", "test", "t")
            .unwrap();
        Vectors::new(&store).set_meta("model", model, "t").unwrap();
        Vectors::new(&store).set_meta("dim", "1", "t").unwrap();
    }

    fn ready(model: &'static str) -> ConfiguredEmbedder {
        ConfiguredEmbedder::Ready(Box::new(Fixed(model)))
    }

    #[test]
    fn an_empty_pair_with_no_embedder_passes_every_check() {
        let (source, target) = pair();
        let checks = run(&source.store(), &target.store()).unwrap();
        let failed: Vec<_> = checks.iter().filter(|c| c.failure.is_some()).collect();
        assert_eq!(failed.len(), 1, "{checks:?}");
        assert_eq!(failed[0].name, "table coverage");
        assert_eq!(
            identity(&target.store(), ConfiguredEmbedder::Off).unwrap(),
            None
        );
    }

    #[test]
    fn a_row_that_differs_fails_raw_row_parity_and_names_the_table() {
        let (source, target) = pair();
        Vectors::new(&source.store())
            .put("m", 0, &[0, 0, 0, 0])
            .unwrap();
        let checks = run(&source.store(), &target.store()).unwrap();
        assert_eq!(checks[0].name, "raw row parity");
        assert!(checks[0].failure.as_deref().unwrap().contains("VecChunks"));
    }

    #[test]
    fn vectors_with_no_embedder_fail_and_are_kept() {
        let (_, target) = pair();
        with_vector(&target, "a");
        let why = identity(&target.store(), ConfiguredEmbedder::Off)
            .unwrap()
            .unwrap();
        assert!(why.contains("1 vectors"), "{why}");
        assert_eq!(Vectors::new(&target.store()).count().unwrap(), 1);
    }

    #[test]
    fn an_unusable_embedder_fails_with_its_reason() {
        let (_, target) = pair();
        let unusable = ConfiguredEmbedder::Unusable {
            reason: "model is blank".into(),
        };
        let why = identity(&target.store(), unusable).unwrap();
        assert_eq!(why.as_deref(), Some("model is blank"));
    }

    #[test]
    fn a_changed_model_fails_and_clears_nothing_but_the_same_model_passes() {
        let (_, target) = pair();
        with_vector(&target, "a");
        assert_eq!(identity(&target.store(), ready("a")).unwrap(), None);
        let why = identity(&target.store(), ready("b")).unwrap().unwrap();
        assert!(why.contains("would clear all 1"), "{why}");
        assert_eq!(Vectors::new(&target.store()).count().unwrap(), 1);
    }
}
