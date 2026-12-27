//! Whether others work on the same issue, said when a session starts: before
//! either has changed a file, no overlap can say it.
use substate_client::output;
use substate_protocol::keys::{SESSIONS, built_in_key};

pub(crate) fn others(name: &str) -> Option<String> {
    crate::git_setup::checkout().ok()?;
    let reader = crate::watch::Reader::open(name).ok()?;
    let read = |name: &str| reader.status(&built_in_key(SESSIONS, name)).ok()??.value;
    let value = read(reader.session.short())?;
    // Two IDs can start alike, and the key is one of theirs.
    if value["id"] != *reader.session.0 {
        return None;
    }
    let others = value["same_issue"].as_array()?;
    let ids: Vec<&str> = others.iter().filter_map(|id| id.as_str()).collect();
    let shown = ids.iter().map(|&id| {
        let theirs = read(id);
        let branch = theirs.as_ref().and_then(|value| value["branch"].as_str());
        let who = output::Who {
            branch,
            id: Some(id),
            ..output::Who::default()
        };
        who.to_string()
    });
    let shown: Vec<String> = shown.collect();
    Some(output::same_issue(
        value["issue"].as_str()?,
        ids.first()?,
        &shown,
    ))
}
