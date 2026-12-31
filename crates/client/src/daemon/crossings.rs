//! Warns a session right before it pushes that others change its lines and
//! haven't pushed either. Until then only the one that came second was woken.
use crate::state::Session;
use substate_client::output::crossings as output;
use substate_observation::unpushed;
use substate_protocol::{Crossing, Registration, Service};

/// What a read says of crossings, and what of them is said once printed: the
/// other session's name and the path.
#[derive(Default)]
pub(super) struct News {
    pub text: String,
    pub said: Vec<(String, String)>,
}

impl News {
    /// Add the warning to what else a read says, a line apart.
    pub fn append(&self, text: &mut String) {
        if !self.text.is_empty() && !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&self.text);
    }
}

/// Ask, for a session about to push: one with a commit it hasn't pushed. A
/// service that can't say, as an older one, warns of nothing.
pub(super) fn ask(
    service: &mut dyn Service,
    actor: &Registration,
    root: Option<&std::path::Path>,
) -> Vec<Crossing> {
    if root.is_some_and(unpushed) {
        service.crossings(actor).unwrap_or_default()
    } else {
        vec![]
    }
}

/// What of `crossings` the session has yet to be told.
pub(super) fn news(session: &Session, mut crossings: Vec<Crossing>) -> News {
    let mut said = Vec::new();
    for crossing in &mut crossings {
        let other = &crossing.other;
        crossing
            .places
            .retain(|path, _| !session.warned.contains(&(other.clone(), path.clone())));
        let places = crossing.places.keys();
        said.extend(places.map(|path| (other.clone(), path.clone())));
    }
    crossings.retain(|crossing| !crossing.places.is_empty());
    if crossings.is_empty() {
        return News::default();
    }
    News {
        text: output::warning(&crossings),
        said,
    }
}
