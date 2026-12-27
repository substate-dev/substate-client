//! The issue a session works on, by its tracker's own identifier, such as
//! `ENG-42`. Only that identifier is ever kept or shown, never text someone
//! wrote in the tracker. Nothing here asks a tracker anything.
use crate::{WorkingSet, keys::Json};
use serde::{Deserialize, Serialize};

/// The built-in key people set to the prefixes of this repository's issues,
/// such as `["ENG"]`. Only these are read from a branch's name, as `utf-8`
/// and `release-2` look like issues too.
pub const PREFIXES: &str = "substate/issues";

const MAX_PREFIXES: usize = 50;
const MAX_PREFIX: usize = 10;
const MAX_DIGITS: usize = 7;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Prefixes(Vec<String>);

impl Prefixes {
    /// What the key's value lists. Anything else lists none.
    #[must_use]
    pub fn of(value: Option<&Json>) -> Self {
        let listed = value.and_then(|value| Self::deserialize(value).ok());
        listed.unwrap_or_default()
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let prefix = |p: &String| p.to_ascii_uppercase() == *p && prefix(p);
        if self.0.is_empty() || self.0.len() > MAX_PREFIXES || !self.0.iter().all(prefix) {
            return Err("issue prefixes are a list such as [\"ENG\"], in capitals");
        }
        Ok(())
    }

    /// The issue a branch's name starts with, or a part of it after a slash.
    fn issue(&self, branch: &str) -> Option<String> {
        branch.split('/').find_map(|part| {
            let (prefix, rest) = part.split_once('-')?;
            let number = rest.split(['-', '_']).next()?;
            let issue = parse(&format!("{prefix}-{number}"))?;
            let listed = |p: &String| p.eq_ignore_ascii_case(prefix);
            self.0.iter().any(listed).then_some(issue)
        })
    }
}

fn prefix(text: &str) -> bool {
    text.len() <= MAX_PREFIX
        && text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// An identifier in capitals, or nothing if the text is anything else.
#[must_use]
pub fn parse(text: &str) -> Option<String> {
    let (name, number) = text.split_once('-')?;
    let numbered = (1..=MAX_DIGITS).contains(&number.len())
        && !number.starts_with('0')
        && number.bytes().all(|b| b.is_ascii_digit());
    (prefix(name) && numbered).then(|| text.to_ascii_uppercase())
}

/// The issue a session's work is for: the one it named, else its branch's.
#[must_use]
pub fn of(work: &WorkingSet, prefixes: &Prefixes) -> Option<String> {
    let named = work.issue.clone();
    named.or_else(|| prefixes.issue(work.branch.as_deref()?))
}

pub(crate) fn validate(issue: &str) -> Result<(), &'static str> {
    if parse(issue).is_some_and(|parsed| parsed == issue) {
        Ok(())
    } else {
        Err("expected an issue such as ENG-42")
    }
}

#[cfg(test)]
fn listed(prefixes: &[&str]) -> Prefixes {
    Prefixes(prefixes.iter().map(|&p| p.into()).collect())
}

#[test]
fn a_branch_names_an_issue_only_under_a_listed_prefix() {
    let prefixes = listed(&["ENG", "OPS2"]);
    for (branch, issue) in [
        ("eng-42", Some("ENG-42")),
        ("ENG-42-fix-login", Some("ENG-42")),
        ("sam/eng-42-fix-login", Some("ENG-42")),
        ("feature/ops2-7_retry", Some("OPS2-7")),
        ("fix-login", None),
        ("utf-8-names", None),
        ("sha-256", None),
        ("release-2", None),
        ("fix-eng-42", None),
        ("eng-42nd-street", None),
        ("eng-042", None),
        ("eng-", None),
        ("eng-99999999", None),
    ] {
        assert_eq!(prefixes.issue(branch).as_deref(), issue, "{branch}");
    }
    assert_eq!(Prefixes::default().issue("eng-42"), None);
}

#[test]
fn an_issue_is_an_identifier_and_no_other_text() {
    for bad in [
        "ENG",
        "42",
        "ENG-",
        "-42",
        "ENG-42 now",
        "ENG-42\n",
        "É-1",
        "A_B-1",
    ] {
        assert_eq!(parse(bad), None, "{bad:?}");
    }
    assert_eq!(parse("eng-42").as_deref(), Some("ENG-42"));
    assert_eq!(
        (validate("ENG-42"), validate("eng-42").is_err()),
        (Ok(()), true)
    );
}

#[test]
fn prefixes_are_a_list_in_capitals() {
    let valid = |value: Json| {
        let listed = Prefixes::deserialize(&value);
        listed.is_ok_and(|p| p.validate().is_ok())
    };
    use serde_json::json;
    assert!(valid(json!(["ENG", "OPS2"])));
    for bad in [
        json!([]),
        json!("ENG"),
        json!(["eng"]),
        json!(["ENG-"]),
        json!([""]),
        json!(["2A"]),
    ] {
        assert!(!valid(bad.clone()), "{bad}");
    }
    assert_eq!(Prefixes::of(Some(&json!("ENG"))), Prefixes::default());
}
