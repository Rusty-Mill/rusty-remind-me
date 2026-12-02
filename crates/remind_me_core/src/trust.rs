//! Writer trust tiers (card #1442, D201, D202).
//!
//! How far to trust a memory by the *channel* that wrote it, never by its
//! content: content-based poisoning detection is out of scope. The tier comes
//! from what the server stamped, so a caller cannot raise its own:
//!
//! 1. `client`: the D67 capture-only credential (`remind-me-capture-token`,
//!    compared on the name part before `/`, exactly as D68) is
//!    [`Tier::Untrusted`], because its token sits readable in every hosted
//!    container;
//! 2. otherwise `written_by` by prefix: `human` > `model`/`model:*` > `hook`
//!    > `importer:*`;
//! 3. an unset `written_by` (rows older than the column) reads as
//!    [`Tier::Model`], so old rows are not demoted; a non-empty value nothing
//!    here recognises is [`Tier::Untrusted`].
//!
//! A tier's [`TrustWeights`] factor is a ranking multiplier, applied the way
//! `confidence` is (ADR-0026 §6). The defaults are small on purpose (1.00
//! down to 0.85) and every one is tunable.
//!
//! Search multiplies each hit's score by its tier's factor, in
//! [`crate::retrieval::apply_validity`]. The factors come from `trust.json`
//! beside the store ([`TrustConfig`]), re-read on every search like
//! `clients.json`; with no file, or one that does not parse, the defaults
//! apply and `remind_me_server_status` says which.
//!
//! The quarantine flag that rides on top of the tiers is
//! [`crate::quarantine`].

use crate::clients::CAPTURE_CLIENT;
use crate::models::Memory;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Overrides where `trust.json` is read from.
pub const TRUST_FILE_ENV: &str = "REMIND_ME_TRUST_FILE";
/// The weights file's name, beside the store.
pub const TRUST_FILE_NAME: &str = "trust.json";

/// How far a writer's channel is trusted, lowest first, so `Ord` ranks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// The capture-only credential, or a `written_by` nothing recognises.
    Untrusted,
    /// A bulk importer (`importer:<name>`).
    Importer,
    /// A lifecycle hook capturing without a person composing it.
    Hook,
    /// A model writing through a tool call.
    Model,
    /// A person.
    Human,
}

impl Tier {
    /// The tier of a memory stamped with `written_by` and `client`.
    #[must_use]
    pub fn of(written_by: Option<&str>, client: Option<&str>) -> Self {
        if client.is_some_and(is_capture_client) {
            return Self::Untrusted;
        }
        let Some(writer) = written_by.map(str::trim).filter(|w| !w.is_empty()) else {
            return Self::Model;
        };
        match writer.split_once(':') {
            None if writer == "human" => Self::Human,
            None if writer == "model" => Self::Model,
            None if writer == "hook" => Self::Hook,
            Some(("model", id)) if !id.is_empty() => Self::Model,
            Some(("importer", name)) if !name.is_empty() => Self::Importer,
            _ => Self::Untrusted,
        }
    }
}

impl Tier {
    /// The tier of a stored memory.
    #[must_use]
    pub fn of_memory(memory: &Memory) -> Self {
        Self::of(Some(&memory.written_by), memory.client.as_deref())
    }
}

/// Whether `client` is the capture-only credential's pinned name.
pub fn is_capture_client(client: &str) -> bool {
    client.split('/').next() == Some(CAPTURE_CLIENT)
}

/// The ranking factor for each tier.
///
/// Every factor is finite and in `(0, 1]`, and a higher tier never weighs
/// less than a lower one. Every way in enforces that: [`TrustWeights::from_json`]
/// and any `Deserialize`, direct or nested, go through the same check, and
/// the fields are private, so no invalid value can be built.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "RawWeights")]
pub struct TrustWeights {
    human: f64,
    model: f64,
    hook: f64,
    importer: f64,
    untrusted: f64,
}

/// The unchecked shape `TrustWeights` is read through; a key left out keeps
/// its default.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawWeights {
    human: f64,
    model: f64,
    hook: f64,
    importer: f64,
    untrusted: f64,
}

impl Default for RawWeights {
    fn default() -> Self {
        let TrustWeights {
            human,
            model,
            hook,
            importer,
            untrusted,
        } = TrustWeights::default();
        Self {
            human,
            model,
            hook,
            importer,
            untrusted,
        }
    }
}

impl TryFrom<RawWeights> for TrustWeights {
    type Error = String;

    fn try_from(raw: RawWeights) -> Result<Self, String> {
        let weights = Self {
            human: raw.human,
            model: raw.model,
            hook: raw.hook,
            importer: raw.importer,
            untrusted: raw.untrusted,
        };
        weights.validate()?;
        Ok(weights)
    }
}

impl Default for TrustWeights {
    fn default() -> Self {
        Self {
            human: 1.0,
            model: 0.95,
            hook: 0.90,
            importer: 0.85,
            untrusted: 0.85,
        }
    }
}

impl TrustWeights {
    /// Weights from JSON; a key left out keeps its default.
    ///
    /// # Errors
    /// A message naming the problem: bad JSON, an unknown key, a factor
    /// outside `(0, 1]`, or a lower tier weighted above a higher one.
    pub fn from_json(raw: &str) -> Result<Self, String> {
        serde_json::from_str(raw).map_err(|e| format!("trust weights: {e}"))
    }

    /// The factor for `tier`.
    #[must_use]
    pub fn weight(&self, tier: Tier) -> f64 {
        match tier {
            Tier::Human => self.human,
            Tier::Model => self.model,
            Tier::Hook => self.hook,
            Tier::Importer => self.importer,
            Tier::Untrusted => self.untrusted,
        }
    }

    /// The factor for `memory`'s tier.
    #[must_use]
    pub fn weight_of(&self, memory: &Memory) -> f64 {
        self.weight(Tier::of_memory(memory))
    }

    fn validate(&self) -> Result<(), String> {
        let ladder = [
            (Tier::Untrusted, "untrusted"),
            (Tier::Importer, "importer"),
            (Tier::Hook, "hook"),
            (Tier::Model, "model"),
            (Tier::Human, "human"),
        ];
        for (tier, name) in ladder {
            let w = self.weight(tier);
            if !(w.is_finite() && w > 0.0 && w <= 1.0) {
                return Err(format!("trust weights: {name} must be in (0, 1], got {w}"));
            }
        }
        for pair in ladder.windows(2) {
            let [(low, low_name), (high, high_name)] = pair else {
                continue;
            };
            if self.weight(*low) > self.weight(*high) {
                return Err(format!(
                    "trust weights: {low_name} ({}) must not exceed {high_name} ({})",
                    self.weight(*low),
                    self.weight(*high)
                ));
            }
        }
        Ok(())
    }
}

/// `trust.json`, in one of three states, as `clients.json` is (D106): a
/// file that feeds ranking is never silently defaulted without saying so.
#[derive(Debug, Clone, PartialEq)]
pub enum TrustConfig {
    /// No file: the default weights.
    Off { path: PathBuf },
    /// A file that cannot be read or does not validate: the default weights,
    /// and `remind_me_server_status` names the reason.
    Unusable { path: PathBuf, reason: String },
    /// The file's weights.
    Ready {
        path: PathBuf,
        weights: TrustWeights,
    },
}

impl TrustConfig {
    /// The config at [`path`].
    #[must_use]
    pub fn load() -> Self {
        Self::load_from(&path())
    }

    /// The config at `path`.
    #[must_use]
    pub fn load_from(path: &Path) -> Self {
        let path = path.to_path_buf();
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::Off { path },
            Err(e) => {
                let reason = format!("cannot read: {e}");
                return Self::Unusable { path, reason };
            }
        };
        match TrustWeights::from_json(&raw) {
            Ok(weights) => Self::Ready { path, weights },
            Err(reason) => Self::Unusable { path, reason },
        }
    }

    /// The weights ranking uses: the file's when ready, else the defaults.
    #[must_use]
    pub fn weights(&self) -> TrustWeights {
        match self {
            Self::Ready { weights, .. } => *weights,
            Self::Off { .. } | Self::Unusable { .. } => TrustWeights::default(),
        }
    }

    /// This config as `remind_me_server_status` reports it.
    #[must_use]
    pub fn status(&self) -> TrustStatus {
        let (state, path, reason) = match self {
            Self::Off { path } => ("off", path, None),
            Self::Unusable { path, reason } => ("unusable", path, Some(reason.clone())),
            Self::Ready { path, .. } => ("ready", path, None),
        };
        TrustStatus {
            config: state.to_string(),
            path: path.display().to_string(),
            reason,
            weights: self.weights(),
        }
    }
}

/// Where `trust.json` is read from: [`TRUST_FILE_ENV`], else
/// [`TRUST_FILE_NAME`] beside the store.
#[must_use]
pub fn path() -> PathBuf {
    std::env::var(TRUST_FILE_ENV)
        .ok()
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::db::resolve_memory_dir_child(TRUST_FILE_NAME))
}

/// The trust config in `remind_me_server_status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrustStatus {
    /// `off`, `unusable` or `ready`.
    pub config: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The weights in force.
    pub weights: TrustWeights,
}

/// The current config's [`TrustStatus`].
#[must_use]
pub fn status() -> TrustStatus {
    TrustConfig::load().status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_order_human_model_hook_importer_untrusted() {
        assert!(Tier::Human > Tier::Model);
        assert!(Tier::Model > Tier::Hook);
        assert!(Tier::Hook > Tier::Importer);
        assert!(Tier::Importer > Tier::Untrusted);
    }

    #[test]
    fn written_by_maps_by_prefix() {
        let of = |w| Tier::of(Some(w), None);
        assert_eq!(of("human"), Tier::Human);
        assert_eq!(of("model"), Tier::Model);
        assert_eq!(of("model:opus"), Tier::Model);
        assert_eq!(of("hook"), Tier::Hook);
        assert_eq!(of("importer:webhook"), Tier::Importer);
    }

    #[test]
    fn unset_writer_is_model_and_unrecognised_is_untrusted() {
        assert_eq!(Tier::of(None, None), Tier::Model);
        assert_eq!(Tier::of(Some("  "), None), Tier::Model);
        for odd in ["bogus", "importer:", "model:", "human:x", "Human", "hook:x"] {
            assert_eq!(Tier::of(Some(odd), None), Tier::Untrusted, "{odd}");
        }
    }

    #[test]
    fn capture_token_client_is_untrusted_whatever_the_writer() {
        let pin = Some("remind-me-capture-token/0");
        assert_eq!(Tier::of(Some("human"), pin), Tier::Untrusted);
        assert_eq!(
            Tier::of(None, Some("remind-me-capture-token")),
            Tier::Untrusted
        );
        // Exact name part only, as D68: no prefix match.
        let lookalike = Some("remind-me-capture-token-x/0");
        assert_eq!(Tier::of(Some("human"), lookalike), Tier::Human);
        assert_eq!(Tier::of(Some("hook"), Some("claude-code/2.1")), Tier::Hook);
    }

    #[test]
    fn default_weights_follow_the_tiers() {
        let w = TrustWeights::default();
        assert!((w.weight(Tier::Human) - 1.0).abs() < f64::EPSILON);
        assert!(w.weight(Tier::Model) < w.weight(Tier::Human));
        assert!(w.weight(Tier::Untrusted) <= w.weight(Tier::Importer));
        assert_eq!(w.validate(), Ok(()));
    }

    #[test]
    fn json_overrides_only_the_keys_given() {
        let w = TrustWeights::from_json(r#"{"model": 0.9}"#).unwrap();
        assert!((w.weight(Tier::Model) - 0.9).abs() < f64::EPSILON);
        assert!((w.weight(Tier::Hook) - 0.9).abs() < f64::EPSILON);
        assert_eq!(TrustWeights::from_json("{}"), Ok(TrustWeights::default()));
    }

    /// Fixtures only: the derived `Deserialize` must not be a way around
    /// the checks, whether read directly or nested in another config.
    #[test]
    fn direct_and_nested_deserialization_enforce_the_same_checks() {
        #[derive(Debug, Deserialize)]
        struct Outer {
            #[allow(dead_code)]
            trust: TrustWeights,
        }
        for bad in [
            r#"{"human": 0}"#,
            r#"{"untrusted": 1}"#,
            r#"{"model": 1.5}"#,
            r#"{"hook": -0.5}"#,
            r#"{"tier": 1}"#,
        ] {
            assert!(
                serde_json::from_str::<TrustWeights>(bad).is_err(),
                "direct {bad}"
            );
            let nested = format!(r#"{{"trust": {bad}}}"#);
            assert!(
                serde_json::from_str::<Outer>(&nested).is_err(),
                "nested {bad}"
            );
        }
        let ok: TrustWeights =
            serde_json::from_str(r#"{"importer": 0.8, "untrusted": 0.8}"#).unwrap();
        assert!((ok.weight(Tier::Importer) - 0.8).abs() < f64::EPSILON);
        assert!(serde_json::from_str::<Outer>(r#"{"trust": {}}"#).is_ok());
    }

    #[test]
    fn config_reports_each_state_and_falls_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("rrm_trust_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(TRUST_FILE_NAME);

        let off = TrustConfig::load_from(&file);
        assert!(matches!(off, TrustConfig::Off { .. }));
        assert_eq!(off.weights(), TrustWeights::default());
        assert_eq!(off.status().config, "off");

        std::fs::write(&file, r#"{"hook": 2}"#).unwrap();
        let bad = TrustConfig::load_from(&file);
        assert!(matches!(bad, TrustConfig::Unusable { .. }));
        assert_eq!(bad.weights(), TrustWeights::default());
        let status = bad.status();
        assert_eq!(status.config, "unusable");
        assert!(status.reason.unwrap().contains("hook"));

        std::fs::write(&file, r#"{"importer": 0.5, "untrusted": 0.4}"#).unwrap();
        let ready = TrustConfig::load_from(&file);
        assert_eq!(ready.status().config, "ready");
        assert!((ready.weights().weight(Tier::Untrusted) - 0.4).abs() < f64::EPSILON);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn json_refuses_bad_weights() {
        for bad in [
            r#"{"human": 0}"#,
            r#"{"human": 1.5}"#,
            r#"{"untrusted": -0.1}"#,
            r#"{"hook": 1.0}"#,
            r#"{"tier": 1}"#,
            "not json",
        ] {
            assert!(TrustWeights::from_json(bad).is_err(), "{bad}");
        }
    }
}
