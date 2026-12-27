//! Record links (card #1910, `docs/design/record-links.md`): the relation
//! vocabulary and who may see a link. Storage is [`crate::db::links`].
//!
//! A link is shown only when **both** endpoints are visible to the caller,
//! in every direction and filter, so that no id, number, title, note,
//! existence flag or count reveals a hidden record.

use crate::db::links::Link;

/// What a link says about its `from` end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rel {
    /// The record came from this dialog.
    FromDialog,
    /// The decision answers this question.
    Answers,
    /// The record replaces this same-kind record.
    Supersedes,
    /// The record was distilled from this one.
    DerivedFrom,
    /// A loose association.
    RelatesTo,
}

impl Rel {
    pub const ALL: [Rel; 5] = [
        Rel::FromDialog,
        Rel::Answers,
        Rel::Supersedes,
        Rel::DerivedFrom,
        Rel::RelatesTo,
    ];

    /// The stored name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Rel::FromDialog => "from_dialog",
            Rel::Answers => "answers",
            Rel::Supersedes => "supersedes",
            Rel::DerivedFrom => "derived_from",
            Rel::RelatesTo => "relates_to",
        }
    }

    /// How the link reads from the `to` end. Shown, never stored.
    #[must_use]
    pub const fn reverse(self) -> &'static str {
        match self {
            Rel::FromDialog => "dialog_of",
            Rel::Answers => "answered_by",
            Rel::Supersedes => "superseded_by",
            Rel::DerivedFrom => "source_of",
            Rel::RelatesTo => "relates_to",
        }
    }

    /// The relation named `name`, or `None`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Rel> {
        Rel::ALL.into_iter().find(|r| r.as_str() == name)
    }
}

/// Why a link cannot be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    UnknownRel(String),
    EmptyEnd,
    SelfLink,
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Invalid::UnknownRel(r) => write!(f, "unknown link relation {r:?}"),
            Invalid::EmptyEnd => f.write_str("a link needs both ends"),
            Invalid::SelfLink => f.write_str("a record cannot link to itself"),
        }
    }
}

impl std::error::Error for Invalid {}

/// Check a link's ends and relation before it is stored.
///
/// # Errors
///
/// [`Invalid`] naming the first problem.
pub fn validate(from: &str, rel: &str, to: &str) -> Result<Rel, Invalid> {
    let rel = Rel::parse(rel).ok_or_else(|| Invalid::UnknownRel(rel.to_string()))?;
    if from.trim().is_empty() || to.trim().is_empty() {
        return Err(Invalid::EmptyEnd);
    }
    if from == to {
        return Err(Invalid::SelfLink);
    }
    Ok(rel)
}

/// The links a caller may see: those whose two ends `visible` accepts.
/// Hidden links are omitted, not masked, so a count of the result reveals
/// nothing about them.
pub fn visible_links(links: Vec<Link>, visible: impl Fn(&str) -> bool) -> Vec<Link> {
    links
        .into_iter()
        .filter(|l| visible(&l.from_id) && visible(&l.to_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(from: &str, to: &str) -> Link {
        Link {
            id: 1,
            from_id: from.into(),
            rel: Rel::Answers.as_str().into(),
            to_id: to.into(),
            created_at: "2026-12-27T00:00:00+00:00".into(),
            written_by: "test".into(),
            note: Some(format!("{from} to {to}")),
        }
    }

    #[test]
    fn every_rel_round_trips_by_name() {
        for rel in Rel::ALL {
            assert_eq!(Rel::parse(rel.as_str()), Some(rel));
        }
        assert_eq!(
            Rel::parse("superseded_by"),
            None,
            "a reverse name is not stored"
        );
    }

    #[test]
    fn validate_refuses_unknown_empty_and_self_links() {
        assert_eq!(validate("d1", "answers", "q1"), Ok(Rel::Answers));
        assert_eq!(
            validate("d1", "likes", "q1"),
            Err(Invalid::UnknownRel("likes".into()))
        );
        assert_eq!(validate(" ", "answers", "q1"), Err(Invalid::EmptyEnd));
        assert_eq!(validate("d1", "answers", ""), Err(Invalid::EmptyEnd));
        assert_eq!(validate("d1", "answers", "d1"), Err(Invalid::SelfLink));
    }

    #[test]
    fn a_link_is_shown_only_when_both_ends_are_visible() {
        let all = vec![link("d1", "q1"), link("d2", "q1"), link("d1", "q2")];
        // d2 is sensitive: its link to the visible q1 must not appear from q1's side.
        let seen = visible_links(all.clone(), |id| id != "d2");
        assert_eq!(
            seen.iter()
                .map(|l| (&*l.from_id, &*l.to_id))
                .collect::<Vec<_>>(),
            [("d1", "q1"), ("d1", "q2")]
        );
        assert!(visible_links(all, |_| false).is_empty());
    }
}
