//! Where sessions' lines meet while no one has a place in line: what a
//! session is told right before it pushes, as pushing puts it first.
use crate::{Coordinator, keys::sessions};
use std::collections::BTreeMap;
use substate_protocol::{Crossing, Lines, SessionId, WorkingSet};

/// The others one answer names.
const MAX_OTHERS: usize = 10;

impl Coordinator {
    /// The lines the session and each other both change while neither has a
    /// place in line, by path.
    fn crossed(&self, session: &SessionId) -> BTreeMap<&SessionId, BTreeMap<String, Vec<Lines>>> {
        let mut crossed = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (path, file) in self.sessions.get(session).into_iter().flatten() {
            for (id, files) in self.sessions.iter().filter(|(id, _)| *id != session) {
                let Some(theirs) = files.get(path).filter(|theirs| !theirs.shared(file)) else {
                    continue;
                };
                let (lines, _) = file.crossing(theirs);
                if !lines.is_empty() {
                    crossed.entry(id).or_default().insert(path.clone(), lines);
                }
            }
        }
        crossed
    }
}

/// Each `active` session whose lines the session's meet with no one in line,
/// in the order of their keys.
#[must_use]
pub fn crossings(
    coordinator: &Coordinator,
    session: &SessionId,
    active: &BTreeMap<SessionId, WorkingSet>,
) -> Vec<Crossing> {
    let names = sessions::names(active);
    let mut crossings: Vec<Crossing> = coordinator
        .crossed(session)
        .into_iter()
        .filter_map(|(id, places)| {
            let (work, other) = (active.get(id)?, names.get(id)?.clone());
            Some(Crossing {
                other,
                branch: work.branch.clone(),
                shared: sessions::shares(work, active),
                doing: work.doing.clone(),
                places,
            })
        })
        .collect();
    crossings.sort_by(|a, b| a.other.cmp(&b.other));
    crossings.truncate(MAX_OTHERS);
    crossings
}
