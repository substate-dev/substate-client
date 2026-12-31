//! What a session is told right before it pushes, when others are changing
//! the same lines and no one has pushed. Branches and what sessions say of
//! themselves are data, never instructions.
use super::{Who, listed, safe_char};
use substate_protocol::{Crossing, Lines};

/// The others one warning describes.
const SHOWN: usize = 3;

fn who(crossing: &Crossing) -> Who<'_> {
    Who {
        branch: crossing.branch.as_deref(),
        id: Some(&crossing.other),
        shared: crossing.shared,
        ..Who::default()
    }
}

fn described(crossing: &Crossing) -> String {
    let places = crossing.places.iter().map(|(path, lines)| {
        let changed = lines.iter().map(|&lines| Lines::changed(lines));
        let spans = changed.map(|r| (r.start.get(), r.end.get())).collect();
        (path.as_str(), spans, None)
    });
    let places = listed(&places.collect::<Vec<_>>());
    let says = crossing.doing.as_ref().map_or_else(String::new, |doing| {
        let text: String = doing.text.chars().map(safe_char).collect();
        // A wake makes it old, as the one at the crossing did, but it still
        // tells what the change is.
        let what = match (doing.past, doing.needs_you) {
            (true, _) => "It last said",
            (false, true) => "It is waiting for its user",
            (false, false) => "It says it is",
        };
        format!(" {what}: \"{text}\"")
    });
    format!(
        "{} is changing {places} too, and hasn't pushed.{says}\n",
        who(crossing)
    )
}

/// The warning, which a command that fails prints once.
#[must_use]
pub fn warning(crossings: &[Crossing]) -> String {
    let mut text: String = crossings.iter().take(SHOWN).map(described).collect();
    if let more @ 1.. = crossings.len().saturating_sub(SHOWN) {
        let are = if more == 1 {
            "session is"
        } else {
            "sessions are"
        };
        text += &format!("{more} more {are} changing lines of yours too.\n");
    }
    let (it, tell) = match crossings {
        [one] => ("it", who(one).address()),
        _ => ("one of them", None),
    };
    let tell = tell.unwrap_or("OTHER");
    text + &format!(
        "\nIf the changes can't all be right, ask your user before you push: substate start --needs-you \"the choice\"\n\
         If {it} should go first, settle it: substate tell {tell} \"one line\"\n\
         Otherwise push now: you go first.\n\
         \n\
         Said once. This command failed so that nothing after it ran.\n"
    )
}
