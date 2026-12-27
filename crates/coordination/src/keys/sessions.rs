//! What each active session's key holds. A session reads or watches
//! `substate/sessions/NAME` to learn who else is working and where they meet.
use std::collections::BTreeMap;
use substate_protocol::issues::{self, Prefixes};
use substate_protocol::keys::{BuiltIn, Json};
use substate_protocol::{SessionId, WorkingSet};

/// A value stays far below the 16 KiB limit however large a change is.
const MAX_FILES: usize = 100;
const MAX_OVERLAPS: usize = 50;

fn object(fields: impl IntoIterator<Item = (&'static str, Json)>) -> Json {
    fields
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// A reported session name as it appears in keys and advice.
pub(crate) fn word(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// One key word per session: its handle, lower-cased. A second session with the same name gets `-2`, in ID order.
pub(crate) fn names(active: &BTreeMap<SessionId, WorkingSet>) -> BTreeMap<&SessionId, String> {
    let mut wanted: Vec<_> = active
        .iter()
        // An actor with no base is the dashboard itself, not a worktree.
        .filter(|(_, work)| !work.base.is_empty())
        .map(|(id, work)| (word(&work.handle(id)), id))
        .collect();
    wanted.sort();
    let mut taken: BTreeMap<String, usize> = BTreeMap::new();
    wanted
        .into_iter()
        .map(|(name, id)| {
            let count = taken.entry(name.clone()).or_default();
            *count += 1;
            let unique = if *count == 1 {
                name
            } else {
                format!("{name}-{count}")
            };
            (id, unique)
        })
        .collect()
}

/// Whether a session's branch doesn't say which one it is: another active one
/// is on it too, or it is the default branch.
pub(crate) fn shares(work: &WorkingSet, active: &BTreeMap<SessionId, WorkingSet>) -> bool {
    let on = |other: &&WorkingSet| other.branch.is_some() && other.branch == work.branch;
    work.on_default() || active.values().filter(on).nth(1).is_some()
}

/// The active session `to` means: the one with that key, or else the one on
/// that branch.
pub(crate) fn find<'a>(
    names: &BTreeMap<&'a SessionId, String>,
    active: &BTreeMap<SessionId, WorkingSet>,
    to: &str,
) -> Result<(&'a SessionId, String), &'static str> {
    let named = names.iter().find(|(_, name)| **name == word(to));
    let mut on = names
        .iter()
        .filter(|(id, _)| active[**id].branch.as_deref() == Some(to));
    let (id, name) = match (named, on.next(), on.next()) {
        (Some(one), ..) | (None, Some(one), None) => one,
        (None, None, _) => return Err("no active session is on that branch"),
        (None, Some(_), Some(_)) => {
            return Err(
                "several sessions are on that branch. Name one by its key: substate keys 'substate/sessions/*'",
            );
        }
    };
    Ok((id, name.clone()))
}

#[must_use]
pub fn project(
    active: &BTreeMap<SessionId, WorkingSet>,
    prefixes: &Prefixes,
) -> BTreeMap<String, BuiltIn> {
    let names = names(active);
    let issues: BTreeMap<&SessionId, String> = names
        .keys()
        .filter_map(|id| Some((*id, issues::of(&active[*id], prefixes)?)))
        .collect();
    let mut editors: BTreeMap<&str, Vec<&SessionId>> = BTreeMap::new();
    for id in names.keys() {
        for path in active[*id].files.keys() {
            editors.entry(path).or_default().push(id);
        }
    }
    names
        .iter()
        .map(|(id, name)| {
            let work = &active[*id];
            // Sessions in one checkout report the same edits, whoever made them.
            let elsewhere = |other: &SessionId| {
                work.checkout.is_none() || active[other].checkout != work.checkout
            };
            let overlaps: Vec<Json> = work
                .files
                .keys()
                .filter_map(|path| {
                    let with: Vec<Json> = editors[path.as_str()]
                        .iter()
                        .filter(|other| *other != id && elsewhere(other))
                        .map(|other| names[*other].clone().into())
                        .collect();
                    (!with.is_empty())
                        .then(|| object([("path", path.clone().into()), ("with", with.into())]))
                })
                .take(MAX_OVERLAPS)
                .collect();
            let files: Vec<Json> = work
                .files
                .keys()
                .take(MAX_FILES)
                .map(|path| path.clone().into())
                .collect();
            let mut value = object([
                ("branch", work.branch.clone().into()),
                ("id", id.0.clone().into()),
                ("title", work.task_title.clone().into()),
                ("files", files.into()),
                (
                    "more_files",
                    work.files.len().saturating_sub(MAX_FILES).into(),
                ),
                ("overlaps", overlaps.into()),
            ]);
            // Only a session with an issue says so, and who else has it.
            if let Some(issue) = issues.get(*id) {
                value["issue"] = issue.clone().into();
                let shared: Vec<Json> = issues
                    .iter()
                    .filter(|(other, theirs)| *other != id && *theirs == issue && elsewhere(other))
                    .take(MAX_OVERLAPS)
                    .map(|(other, _)| names[*other].clone().into())
                    .collect();
                if !shared.is_empty() {
                    value["same_issue"] = shared.into();
                }
            }
            (
                name.clone(),
                BuiltIn {
                    value,
                    ..Default::default()
                },
            )
        })
        .collect()
}
