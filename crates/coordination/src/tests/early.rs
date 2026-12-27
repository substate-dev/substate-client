//! Sessions whose lines meet before either has pushed: the one that came
//! second wakes, once for each file, and both carry on.
use super::*;
use substate_protocol::{Lines, WorkingSet};
use substate_testkit::{FILE, Spans, Unknown, Work, lines, work};

/// Whom each early wake of a session names, and where.
type Met = Vec<(String, Lines)>;

fn met(name: &str, range: std::ops::RangeInclusive<u32>) -> (String, Lines) {
    (name.into(), lines(range))
}

/// What the last step woke a session for before anyone was in line.
fn woken(team: &Team, name: &str) -> Met {
    let early = team.heard(name).into_iter().filter(|signal| signal.early);
    early
        .map(|signal| {
            assert_eq!(signal.advice, Note, "older clients read a quiet note");
            (signal.other.unwrap(), signal.lines.unwrap())
        })
        .collect()
}

/// A session of this name edits these lines, on a branch not pushed yet.
fn editing(name: &str, spans: impl Spans) -> WorkingSet {
    work().and(FILE, spans).named(name)
}

impl Team {
    /// It edits these lines of the file alone, and others know its name.
    fn types(self, name: &str, spans: impl Spans) -> Self {
        self.reports(name, editing(name, spans))
    }
}

/// `b` came to lines 5–8 after `a`.
fn second() -> Team {
    team().types("a", 1..=10).types("b", 5..=8)
}

#[test]
fn the_second_on_the_lines_wakes_and_the_first_is_only_noted() {
    assert_eq!(
        second().told(),
        [on("a", Note, 5..=8), on("b", Note, 5..=8)]
    );
    assert_eq!(woken(&second(), "b"), [met("a", 5..=8)]);
    assert_eq!(woken(&second(), "a"), []);
}

#[test]
fn separate_lines_wake_no_one() {
    let team = team().types("a", 1..=4).types("b", 6..=8);
    assert_eq!(team.told(), pair(Note));
    assert_eq!(woken(&team, "b"), []);
}

#[test]
fn drifting_onto_the_same_lines_later_wakes_the_one_that_drifted() {
    let apart = team().types("a", 1..=4).types("b", 6..=8);
    let team = apart.types("a", 1..=7);
    assert_eq!(woken(&team, "a"), [met("b", 6..=7)]);
    assert_eq!(woken(&team, "b"), []);
}

#[test]
fn a_session_does_not_wake_again_as_the_shared_lines_grow() {
    assert_eq!(second().types("b", 4..=9).told(), []);
}

#[test]
fn a_session_does_not_wake_again_on_returning_to_the_lines_within_a_file() {
    let left = second().types("b", 20..=21);
    assert_eq!(left.types("b", 5..=8).told(), []);
}

#[test]
fn leaving_the_file_and_coming_back_wakes_again() {
    let back = second().lands("b").types("b", 5..=8);
    assert_eq!(woken(&back, "b"), [met("a", 5..=8)]);
}

#[test]
fn meeting_several_at_once_names_them_all() {
    let two = team().types("a", 1..=4).types("c", 6..=9);
    let team = two.types("b", 3..=7);
    let both = [met("a", 3..=4), met("c", 6..=7)];
    let unread = team.unread("b");
    assert_eq!(woken(&team, "b"), both);
    // One wake, not one each: the server gives both at one position.
    assert_eq!(unread.len(), 2, "{unread:?}");
}

#[test]
fn a_third_wakes_and_neither_of_the_first_two_again() {
    let team = second().types("c", 6..=7);
    assert_eq!(woken(&team, "c"), [met("a", 6..=7), met("b", 6..=7)]);
    assert_eq!((woken(&team, "a"), woken(&team, "b")), (vec![], vec![]));
}

#[test]
fn the_first_to_push_still_goes_first_whoever_came_second() {
    let team = second().reports(
        "b",
        WorkingSet {
            pushed: true,
            ..editing("b", 5..=8)
        },
    );
    let told = [on("a", Yield, 5..=8), on("b", Continue, 5..=8)];
    assert_eq!(team.told(), told);
    // `a`, told of the push, has nothing left of the note to hear.
    assert!(!team.heard("a").iter().any(|signal| signal.early));
}

#[test]
fn a_push_before_the_wake_is_read_replaces_it() {
    let pushed = WorkingSet {
        pushed: true,
        ..editing("a", 1..=10)
    };
    let team = second().reports("a", pushed);
    let unread = team.unread("b");
    assert_eq!(unread, [(3, Yield, Some(lines(5..=8)))]);
}

#[test]
fn a_session_that_must_wait_in_the_file_wakes_for_that_alone() {
    let ahead = WorkingSet {
        pushed: true,
        ..editing("a", 1..=4)
    };
    let team = team()
        .reports("a", ahead)
        .types("c", 6..=9)
        .types("b", 3..=7);
    assert!(team.heard("b").iter().any(|signal| signal.advice == Yield));
    assert_eq!(woken(&team, "b"), []);
}

/// No one in the team woke.
fn quiet(team: &Team) -> bool {
    woken(team, "a").is_empty() && woken(team, "b").is_empty()
}

#[test]
fn a_generated_file_wakes_no_one() {
    let lockfile = |name: &str| work().and("Cargo.lock", 1..=9).named(name);
    let generated = team_on("Cargo.lock")
        .reports("a", lockfile("a"))
        .reports("b", lockfile("b"));
    assert!(quiet(&generated));
}

#[test]
fn lines_that_cannot_be_compared_wake_no_one() {
    let binary = team().types("a", Unknown).types("b", Unknown);
    let bases = team()
        .types("a", 1..=9)
        .reports("b", editing("b", 1..=9).on("other"));
    assert!(quiet(&binary) && quiet(&bases));
}

#[test]
fn the_same_work_seen_twice_wakes_no_one() {
    let copy = |name| editing(name, 1..=9).committed('c');
    let copies = team().reports("a", copy("a")).reports("b", copy("b"));
    let together = |name| WorkingSet {
        checkout: Some("c".repeat(32)),
        ..editing(name, 1..=9)
    };
    let checkout = team()
        .reports("a", together("a"))
        .reports("b", together("b"));
    assert!(quiet(&copies) && quiet(&checkout));
}

#[test]
fn a_repeated_report_wakes_no_one_again() {
    assert_eq!(second().types("b", 5..=8).told(), []);
}
