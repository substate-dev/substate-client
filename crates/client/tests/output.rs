use substate_client::output::crossings::warning;
use substate_client::output::{Who, for_worktree, hints, news, state, wake, wake_with};
use substate_protocol::{
    Advice, Batch, BuildOn, Crossing, Doing, ReportId, SessionId, Signal, Told,
    github::{Kind, Notice},
    keys,
};
use substate_testkit::lines;

fn notice(kind: Kind) -> Notice {
    Notice {
        position: 11,
        kind,
        branch: "main".into(),
        head: "abcdef123456".into(),
        path: None,
        lines: None,
    }
}

fn signal(advice: Advice) -> Signal {
    Signal {
        position: 10,
        report: ReportId("private".into()),
        advice,
        path: "src/lib.rs".into(),
        lines: Some(lines(3..=5)),
        other: None,
        branch: None,
        repeat: false,
        rebase: false,
        pushed: false,
        waiting: false,
        early: false,
        title: None,
        shared: false,
        issue: None,
        build_on: None,
    }
}

/// Advice about another session's branch.
fn about(branch: &str, session: &str) -> Signal {
    Signal {
        other: Some(session.into()),
        branch: Some(branch.into()),
        ..signal(Advice::Yield)
    }
}

fn bob() -> Signal {
    about("bob/pinned", "auto-31c3")
}

fn carol() -> Signal {
    about("carol/series", "auto-77aa")
}

// What a session was told arrives in its advice and notes keys.
fn told(position: u64, notices: Vec<Notice>, signals: &[Signal]) -> Batch {
    let told = notices
        .into_iter()
        .map(Told::GitHub)
        .chain(signals.iter().cloned().map(Told::Advice))
        .collect();
    Batch::told("me", position, told)
}

/// A change to a key.
fn key(key: &str, status: &str) -> keys::Notice {
    keys::Notice {
        position: 5,
        key: key.into(),
        status: status.into(),
        kind: keys::Kind::Changed,
        commit: None,
        told: vec![],
        messages: vec![],
        deploy: None,
        standing: false,
        no_deploy: false,
        detail: None,
        link: None,
    }
}

fn batch(keys: Vec<keys::Notice>) -> Batch {
    Batch {
        failures: vec![],
        position: 5,
        keys,
    }
}

fn text(batch: Batch) -> String {
    wake(batch, false).unwrap().0
}

fn advised(signals: &[Signal]) -> String {
    text(told(11, vec![], signals))
}

fn shown(batch: &Batch) -> Vec<Signal> {
    batch.signals().cloned().collect()
}

/// A landing that changed the lines of `signal` and some around them.
fn landed() -> Notice {
    Notice {
        path: Some("src/lib.rs".into()),
        lines: Some(lines(2..=6)),
        ..notice(Kind::Landed)
    }
}

/// The first is on lines the landing changed, the rest are not.
fn clearances() -> [Signal; 4] {
    let resume = |path: &str, range| Signal {
        path: path.into(),
        lines: Some(lines(range)),
        ..signal(Advice::Resume)
    };
    [
        resume("src/lib.rs", 1..=4),
        resume("other", 3..=5),
        resume("src/lib.rs", 7..=9),
        signal(Advice::Yield),
    ]
}

#[test]
fn a_landing_replaces_the_resume_on_the_lines_it_changed() {
    let cleared = told(15, vec![landed()], &[signal(Advice::Resume)]);
    let (text, display) = wake(cleared, false).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("abcdef1 landed on main and changed src/lib.rs lines 2–5"));
    assert!(text.contains("Review"));
    assert!(shown(&display).is_empty());
    assert_eq!(display.position, 15);
}

#[test]
fn a_landing_leaves_the_clearances_elsewhere_on_one_line() {
    let signals = clearances();
    let (text, display) = wake(told(15, vec![landed()], &signals), false).unwrap();
    assert_eq!(text.matches("resume").count(), 1, "{text}");
    assert!(text.contains("now on other lines 3–4; src/lib.rs lines 7–8."));
    assert_eq!(shown(&display), signals[1..]);
}

#[test]
fn a_note_about_the_branchs_checks_replaces_no_resume() {
    let green = Notice {
        kind: Kind::Green,
        ..landed()
    };
    let signals = clearances();
    let (text, display) = wake(told(15, vec![green], &signals), false).unwrap();
    assert_eq!(shown(&display), signals);
    assert!(text.lines().last().unwrap().contains("green again"));
}

#[test]
fn neither_notes_nor_going_first_wake_anyone() {
    let notes = vec![notice(Kind::Green), notice(Kind::Red)];
    assert!(wake(told(17, notes, &[signal(Advice::Note)]), false).is_none());
    assert!(wake(told(17, vec![], &[signal(Advice::Continue)]), false).is_none());
}

#[test]
fn notes_and_going_first_follow_what_woke_the_session() {
    let notices = [Kind::Landed, Kind::Green, Kind::Red].map(notice).into();
    let batch = told(17, notices, &[Advice::Note, Advice::Continue].map(signal));
    let (text, display) = wake(batch.clone(), false).unwrap();
    // A note on lines asks nothing: it is taken as read without a line.
    let order = [
        "abcdef1 landed on main",
        "green again",
        "fixer role",
        "Continue",
    ];
    assert_eq!(text.lines().count(), order.len(), "{text}");
    assert!(
        text.lines()
            .zip(order)
            .all(|(line, says)| line.contains(says))
    );
    assert!(!text.contains("Carry on"), "{text}");
    assert_eq!(display, batch);
}

/// Control characters and far too much text, wherever a wake takes any.
/// Seven sessions, so seven lines: one session's places share a line.
fn hostile() -> (Notice, Vec<Signal>) {
    let text = format!("\\\n\x1b\u{202e}\u{2028}\r{}", "界".repeat(300));
    let at = Some(lines(u32::MAX..=u32::MAX));
    let landed = Notice {
        path: Some(text.clone()),
        branch: text.clone(),
        head: text.clone(),
        lines: at,
        ..notice(Kind::Landed)
    };
    let warning = |i| Signal {
        path: format!("{i}{text}"),
        lines: at,
        other: Some(format!("s{i}")),
        ..signal(Advice::Yield)
    };
    (landed, (0..7).map(warning).collect())
}

#[test]
fn hostile_data_stays_within_the_wake_budget() {
    let (landed, signals) = hostile();
    let (text, display) = wake(told(50, vec![landed], &signals), false).unwrap();
    let unsafe_ = |c: char| c.is_control() || matches!(c, '\u{202e}' | '\u{2028}');
    assert_eq!(shown(&display).len(), 7);
    assert_eq!(text.lines().count(), 8);
    assert!(!text.contains("more."));
    assert!(text.lines().all(|line| line.chars().count() <= 400));
    assert!(!text.lines().any(|line| line.contains(unsafe_)));
}

#[test]
fn a_replay_over_the_budget_says_how_much_it_leaves_out() {
    let (landed, signals) = hostile();
    let green = Notice {
        kind: Kind::Green,
        ..landed.clone()
    };
    let batch = told(50, vec![landed, green], &signals);
    let (text, display) = wake(batch, true).unwrap();
    let said = [
        text.lines().count(),
        shown(&display).len(),
        display.notices().count(),
    ];
    assert_eq!((said, display.position), ([8, 5, 1], 50));
    assert!(text.starts_with("Replaying an unconfirmed wake.\n"));
    assert!(text.contains("\n3 more. Use substate keys"));
}

/// How a key that CI set to `red` is listed.
fn listed(commit: Option<&str>) -> String {
    printed(red(commit), true)
}

fn printed(record: keys::Record, read: bool) -> String {
    state(&[record], &SessionId("mine".into()), read)
}

fn red(commit: Option<&str>) -> keys::Record {
    keys::Record {
        value: None,
        key: "deploy/site".into(),
        status: "red".into(),
        commit: commit.map(Into::into),
        version: 1,
        position: 13,
        source: keys::Source {
            kind: keys::Writer::Webhook,
            id: "ci".into(),
            at: 100,
        },
        detail: None,
        link: None,
        expires_at: None,
    }
}

/// A key whose value is too long for a listing, and has a control in it.
fn long(read: bool) -> String {
    let record = keys::Record {
        status: "Look f…".into(),
        value: Some(
            format!(
                "Look for what is there already. {}\u{202e}",
                "x".repeat(900)
            )
            .into(),
        ),
        ..red(None)
    };
    printed(record, read)
}

#[test]
fn a_long_value_is_whole_when_its_key_is_read() {
    let text = long(true);
    assert!(text.contains(&"x".repeat(900)), "{text}");
    assert!(!text.contains('\u{202e}'));
}

#[test]
fn a_long_value_stays_short_in_a_listing() {
    assert_eq!(long(false).lines().count(), 1);
}

#[test]
fn a_reported_status_is_listed_without_githubs_advice() {
    let want = "deploy/site  red  version=1  source=webhook/ci  at=1970-01-01T00:01:40Z\n";
    assert_eq!(listed(None), want);
}

#[test]
fn a_reported_commit_is_listed_short_and_whole() {
    for id in ["ABcd".repeat(10), "F0".repeat(32)] {
        let text = listed(Some(&id));
        assert!(text.contains(&format!("red at {}", &id[..7])), "{text}");
        assert!(text.contains(&format!("commit={id}\n")), "{text}");
        assert!(!text.contains("GitHub") && !text.contains("fix"), "{text}");
    }
}

#[test]
fn a_hostile_commit_adds_no_line_and_no_control_character() {
    let text = listed(Some("a\n\x1b\u{202e}🔑abcd"));
    assert_eq!(text.lines().count(), 2);
    assert!(!text.contains(['\x1b', '\u{202e}']));
}

/// The advice about these lines.
fn at(from: u32, to: u32, signal: Signal) -> Signal {
    Signal {
        lines: Some(lines(from..=to)),
        ..signal
    }
}

#[test]
fn one_instruction_per_file_keeps_exact_ranges_and_distinct_actions() {
    let signals = [
        signal(Advice::Yield),
        at(9, 12, signal(Advice::Yield)),
        signal(Advice::Yield),
        at(20, 21, signal(Advice::Continue)),
    ];
    let batch = told(11, vec![], &signals);
    let (text, display) = wake(batch.clone(), true).unwrap();
    assert_eq!(text.lines().count(), 3);
    assert!(text.contains("is ahead of you in line on src/lib.rs lines 3–4, 9–11."));
    assert!(text.contains("line 20 first"));
    assert_eq!(display, batch);
}

/// Lines another session changes too, before either has pushed.
fn met(branch: &str, session: &str) -> Signal {
    Signal {
        advice: Advice::Note,
        early: true,
        ..about(branch, session)
    }
}

#[test]
fn lines_met_before_a_push_wake_and_say_to_carry_on() {
    let text = advised(&[Signal {
        issue: Some("ENG-57".into()),
        title: Some("Fix login bug".into()),
        ..at(44, 47, met("fix-login", "login"))
    }]);
    assert_eq!(
        text.lines().next().unwrap(),
        "ENG-57 on fix-login (\"Fix login bug\") is changing src/lib.rs lines 44–46 too. No one has pushed yet. \
         Carry on: the first to push goes first. If your part stands alone, push it now. If you're \
         solving the same thing, or the order matters because one of you is rewriting this code, \
         agree it now: substate tell fix-login \"one line\"."
    );
}

#[test]
fn several_met_before_a_push_share_one_line_that_names_each() {
    let text = advised(&[
        at(3, 5, met("fix-login", "login")),
        at(8, 9, met("fix-login", "login")),
        at(20, 21, met("expiry", "expiry")),
    ]);
    let line = text.lines().next().unwrap();
    assert!(line.contains("lines 3–4, 8; expiry"), "{line}");
    assert!(line.contains("substate tell OTHER"), "{line}");
}

#[test]
fn what_to_do_about_lines_met_is_whole_however_long_the_places() {
    let long = Signal {
        path: "界/".repeat(300),
        ..met(&"b".repeat(200), "login")
    };
    let many: Vec<_> = (0..9)
        .map(|i| Signal {
            other: Some(format!("session-{i}")),
            ..long.clone()
        })
        .collect();
    for signals in [&many[..1], &many] {
        let text = advised(signals);
        let line = text.lines().next().unwrap();
        assert!(line.chars().count() <= 400, "{line}");
        assert!(line.ends_with("\"one line\"."), "{line}");
    }
}

fn crossing(branch: &str, says: Option<Doing>) -> Crossing {
    Crossing {
        other: "7f3a".into(),
        branch: Some(branch.into()),
        shared: false,
        doing: says,
        places: [("src/billing/invoice.js".into(), vec![lines(21..=23)])].into(),
    }
}

fn doing(text: &str, needs_you: bool) -> Doing {
    Doing {
        text: text.into(),
        at: 1,
        needs_you,
        past: false,
    }
}

#[test]
fn a_warning_before_a_push_says_who_and_the_three_ways_on() {
    let says = doing("Splitting invoice into functions", false);
    assert_eq!(
        warning(&[crossing("add-vat", Some(says))]),
        "add-vat is changing src/billing/invoice.js lines 21–22 too, and hasn't pushed. It says it is: \"Splitting invoice into functions\"\n\n\
         If the changes can't all be right, ask your user before you push: substate start --needs-you \"the choice\"\n\
         If it should go first, settle it: substate tell add-vat \"one line\"\n\
         Otherwise push now: you go first.\n\n\
         Said once. This command failed so that nothing after it ran.\n"
    );
}

/// What a warning of this session says of what it does.
fn told_of(says: Doing) -> String {
    let text = warning(&[crossing("add-vat", Some(says))]);
    let (_, said) = text.lines().next().unwrap().split_once("pushed. ").unwrap();
    said.into()
}

#[test]
fn a_warning_quotes_what_the_other_waits_for_and_what_is_old() {
    let old = Doing {
        past: true,
        ..doing("Adding VAT", false)
    };
    assert_eq!(told_of(old), "It last said: \"Adding VAT\"");
    assert_eq!(
        told_of(doing("Choose the\u{202e} rounding", true)),
        "It is waiting for its user: \"Choose the\u{fffd} rounding\""
    );
}

#[test]
fn a_warning_of_several_names_three_and_addresses_none() {
    let text = warning(&["a", "b", "c", "d"].map(|branch| crossing(branch, None)));
    assert!(text.contains("1 more session is changing lines of yours too."));
    assert!(text.contains("If one of them should go first, settle it: substate tell OTHER"));
}

/// A yield to a session whose branch isn't known.
fn behind(session: &str) -> Signal {
    Signal {
        other: Some(session.into()),
        ..signal(Advice::Yield)
    }
}

#[test]
fn yields_to_different_sessions_never_merge_into_one_line() {
    let text = advised(&[
        at(3, 4, behind("expiry")),
        at(9, 10, behind("login")),
        signal(Advice::Yield),
    ]);
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.contains("expiry is ahead of you in line on src/lib.rs line 3."));
    assert!(text.contains("login is ahead of you in line on src/lib.rs line 9."));
    assert!(text.contains("Another session is ahead of you in line on src/lib.rs lines 3–4."));
}

#[test]
fn one_sessions_places_share_one_line_and_one_instruction() {
    let elsewhere = Signal {
        path: "src/api.rs".into(),
        ..at(20, 21, behind("expiry"))
    };
    let text = advised(&[at(3, 4, behind("expiry")), elsewhere]);
    let places = "src/lib.rs line 3; src/api.rs line 20.";
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains(&format!("expiry is ahead of you in line on {places}")));
    assert_eq!(text.matches("push now to go first").count(), 1, "{text}");
}

#[test]
fn a_review_and_a_failed_check_say_where_to_look() {
    for (name, status, detail, want) in [
        (
            "substate/reviews/topic/login/casey",
            "changes requested",
            None,
            "casey requested changes to topic/login. Read the review and address it. \
             https://github.com/o/r/pull/12",
        ),
        (
            "substate/reviews/topic/login/casey/comments",
            "commented",
            None,
            "casey commented on topic/login.",
        ),
        (
            "substate/merge-queue/topic",
            "left",
            Some("ci failure"),
            "topic fell out of the merge queue. GitHub's reason: ci failure.",
        ),
        (
            "land/topic",
            "closed",
            None,
            "The pull request for topic was closed without merging. Find out why before \
             you go on with it. https://github.com/o/r/pull/12",
        ),
        (
            "substate/pull-requests/topic",
            "closed",
            None,
            "The pull request for topic was closed without merging. Find out why before \
             you go on with it. https://github.com/o/r/pull/12",
        ),
        (
            "substate/health/topic",
            "red",
            Some("src/app.rs line 42"),
            "on topic, first at src/app.rs line 42.",
        ),
    ] {
        let text = text(batch(vec![keys::Notice {
            commit: Some("a".repeat(40)),
            detail: detail.map(Into::into),
            link: Some("https://github.com/o/r/pull/12".into()),
            ..key(name, status)
        }]));
        assert!(text.lines().next().unwrap().contains(want), "{text}");
    }
}

fn noted() -> keys::Notice {
    keys::Notice {
        kind: keys::Kind::Noted,
        ..key("deploy/web", "ready")
    }
}

#[test]
fn a_noted_key_wakes_no_one() {
    assert!(wake(batch(vec![noted()]), false).is_none());
}

#[test]
fn a_noted_key_rides_along_after_what_woke_the_session() {
    let batch = batch(vec![noted(), key("test/login", "ready")]);
    let (text, display) = wake(batch.clone(), false).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert!(lines[0].contains("test/login changed to ready"));
    assert!(lines[1].contains("deploy/web changed to ready"));
    assert_eq!(display, batch);
}

#[test]
fn what_a_key_held_when_the_watch_began_is_no_change() {
    let text = text(batch(vec![keys::Notice {
        standing: true,
        ..key("test/login", "ready")
    }]));
    assert!(text.contains("test/login is ready."), "{text}");
    assert!(!text.contains("watch no deploy"), "{text}");
}

#[test]
fn landed_work_says_when_no_deploy_will_wake_its_session() {
    let text = text(batch(vec![keys::Notice {
        no_deploy: true,
        ..key("test/login", "ready")
    }]));
    assert!(text.starts_with("test/login"), "{text}");
    assert!(text.contains("You watch no deploy, so none will wake you"));
}

/// The health of a branch's checks.
fn health(branch: &str, status: &str) -> Batch {
    batch(vec![keys::Notice {
        commit: Some("abcdef123456".into()),
        ..key(&format!("substate/health/{branch}"), status)
    }])
}

#[test]
fn a_branch_health_wake_says_what_its_checks_did() {
    for (status, says) in [
        ("red", "Checks failed for abcdef1 on login."),
        ("green", "Checks passed for abcdef1 on login."),
        ("pending", "substate/health/login changed to pending."),
    ] {
        let text = text(health("login", status));
        assert!(text.starts_with(says), "{text}");
    }
}

#[test]
fn a_repositorys_hint_follows_the_facts() {
    let hint = |event: hints::Event, values: &[(&str, &str)]| {
        assert_eq!(event.id, "ci-failed");
        hints::expand("Inspect {{branch}} at {{commit}}.", values).ok()
    };
    let (text, shown) = wake_with(health("main", "red"), true, false, true, &hint).unwrap();
    assert!(text.starts_with("Replaying an unconfirmed wake.\nChecks failed for abcdef1 on main."));
    assert!(text.contains("Repository hint: Inspect main at abcdef123456."));
    assert_eq!(shown.position, 5);
}

#[test]
fn a_hint_that_is_too_long_is_left_out_whole() {
    let long = |_: hints::Event, _: &[(&str, &str)]| Some("x".repeat(400));
    let (hinted, _) = wake_with(health("main", "red"), false, false, true, &long).unwrap();
    assert_eq!(hinted, text(health("main", "red")));
}

#[test]
fn another_session_is_shown_by_what_tells_it_apart() {
    let (branch, title, id) = (Some("fix-login"), Some("Fix login bug"), Some("3e0cfe72"));
    for (branch, title, id, shared, shown) in [
        (branch, title, id, false, "fix-login (\"Fix login bug\")"),
        (branch, title, id, true, "fix-login (\"Fix login bug\")"),
        (branch, None, id, false, "fix-login"),
        (branch, None, id, true, "fix-login (session 3e0cfe72)"),
        (None, title, id, false, "\"Fix login bug\""),
        (None, None, id, false, "session 3e0cfe72"),
        (None, None, None, false, "Another session"),
    ] {
        let who = Who {
            branch,
            title,
            id,
            shared,
        };
        assert_eq!(who.to_string(), shown);
    }
}

#[test]
fn a_title_is_one_quoted_line_whatever_it_holds() {
    let said = Signal {
        title: Some(format!("a\nb\u{1b}[2J{}", "x".repeat(400))),
        ..bob()
    };
    let text = advised(&[at(7, 7, said)]);
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(
        !text.contains('\u{1b}') && text.contains("in line on"),
        "{text}"
    );
}

#[test]
fn a_session_is_told_by_its_branch_only_where_that_is_safe_and_its_own() {
    let to = |branch: &str, shared| {
        let text = advised(&[Signal {
            shared,
            ..at(3, 5, met(branch, "3e0cfe72"))
        }]);
        let (_, to) = text.split_once("substate tell ").unwrap();
        to.split(' ').next().unwrap().to_owned()
    };
    assert_eq!(to("alice/fix-login", false), "alice/fix-login");
    assert_eq!(to("alice/fix-login", true), "3e0cfe72");
    for unsafe_in_a_shell in ["a;reboot", "$(reboot)", "a`b`", "a'b", "-rf"] {
        assert_eq!(to(unsafe_in_a_shell, false), "3e0cfe72");
    }
}

#[test]
fn a_long_branch_leaves_the_instruction_whole() {
    let text = advised(&[about(&"b".repeat(200), &"0123456789".repeat(4))]);
    assert!(text.contains("and can build on it."), "{text}");
}

#[test]
fn a_branch_built_on_one_that_changed_is_told_to_rebase() {
    let text = advised(&[Signal {
        rebase: true,
        ..bob()
    }]);
    assert!(text.contains("bob/pinned changed since you built on it"));
    assert!(text.contains("Rebase onto its branch as it is now"));
}

#[test]
fn a_repeat_alone_wakes_no_one() {
    let repeat = Signal {
        repeat: true,
        ..bob()
    };
    assert!(wake(told(11, vec![], &[repeat]), false).is_none());
}

#[test]
fn a_repeat_on_another_wake_is_taken_as_read_unsaid() {
    let repeat = Signal {
        repeat: true,
        ..bob()
    };
    let batch = told(11, vec![], &[repeat, carol()]);
    let (text, display) = wake(batch.clone(), false).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("carol/series is ahead"));
    assert_eq!(display, batch);
}

#[test]
fn a_yield_to_an_unpushed_branch_says_finished_work_can_go_first() {
    let text = advised(&[signal(Advice::Yield)]);
    let says = "isn't pushed. If yours is tested and no pushed branch is ahead of you, \
                push now to go first.";
    assert!(text.contains(says), "{text}");
    assert!(!text.contains("only after it lands"), "{text}");
}

#[test]
fn a_yield_to_a_pushed_branch_says_to_build_on_it() {
    let text = advised(&[Signal {
        pushed: true,
        ..bob()
    }]);
    let says = "bob/pinned is ahead of you in line on src/lib.rs lines 3–4, \
                and its branch is pushed. If your CI can land a branch on top of another, \
                build on it now";
    assert!(text.contains(says), "{text}");
}

#[test]
fn where_nothing_can_be_pushed_no_branch_is_said_to_be() {
    for (build_on, after) in [
        (None, "merge yours after it: once it"),
        (
            Some(BuildOn::Other("carol/series".into())),
            "merge yours after carol/series: once carol/series",
        ),
    ] {
        let signal = Signal {
            pushed: true,
            build_on,
            ..bob()
        };
        let batch = told(11, vec![], &[signal]);
        let (text, _) = wake_with(batch, false, false, false, &|_, _| None).unwrap();
        assert!(
            text.contains("bob/pinned is ahead of you in line"),
            "{text}"
        );
        assert!(text.contains(after) && !text.contains("push"), "{text}");
    }
}

#[test]
fn of_several_pushed_branches_a_yield_says_which_to_build_on() {
    for (build_on, says) in [
        (
            BuildOn::This,
            "is pushed and holds the other pushed branches ahead of you. If your CI can land \
             a branch on top of another, build on it now",
        ),
        (
            BuildOn::Other("carol/series".into()),
            "but carol/series, pushed too, holds it. If your CI can land a branch on top of \
             another, build on carol/series now",
        ),
        (
            BuildOn::Other("carol/series".into()),
            "Otherwise push yours only after carol/series lands.",
        ),
        (
            BuildOn::Neither,
            "none holds all the rest. Push yours only after all but one of them land, then \
             build on that one.",
        ),
    ] {
        let text = advised(&[Signal {
            pushed: true,
            build_on: Some(build_on),
            ..bob()
        }]);
        assert!(text.contains(says), "{text}");
    }
}

/// What a session that already waits is told: another is ahead of it, and
/// one of its files is free.
fn waiting() -> [Signal; 2] {
    let ahead = Signal {
        waiting: true,
        ..carol()
    };
    let freed = Signal {
        path: "src/main.rs".into(),
        waiting: true,
        ..signal(Advice::Resume)
    };
    [ahead, freed]
}

#[test]
fn a_session_already_waiting_is_not_woken_to_wait_on() {
    assert!(wake(told(11, vec![], &waiting()), false).is_none());
}

#[test]
fn a_session_already_waiting_reads_who_else_is_ahead() {
    let batch = told(11, vec![], &waiting());
    let (read, _) = wake_with(batch, false, true, true, &|_, _| None).unwrap();
    assert!(read.contains("carol/series is ahead"));
}

#[test]
fn the_wake_that_frees_a_waiting_session_says_the_rest_too() {
    let [ahead, freed] = waiting();
    let last = Signal {
        path: "src/web.rs".into(),
        position: 12,
        ..signal(Advice::Resume)
    };
    let text = text(told(12, vec![], &[ahead, freed, last]));
    assert!(text.contains("carol/series is ahead"));
    assert!(text.contains("src/main.rs") && text.contains("src/web.rs"));
}

#[test]
fn one_listener_prints_a_message_to_two_of_its_sessions_once() {
    let mut printed = vec![];
    let told = "carol tells you: limits are 10 a day\n";
    let ahead = "carol/series is ahead of you\n";
    let mut say = |to: &str, text: &str| news(&for_worktree(Some(to), to, text), &mut printed);
    assert!(say("alice/a", told));
    assert!(!say("alice/b", told));
    // Advice is each session's own to act on, even when it reads the same.
    assert!(say("alice/a", ahead));
    assert!(say("alice/b", ahead));
}

#[test]
fn a_message_from_another_session_is_shown_as_said() {
    let said = keys::Message {
        position: 5,
        from: "carol".into(),
        branch: Some("carol/reactions".into()),
        title: Some("Add reactions".into()),
        shared: false,
        text: "I push the Reaction type first; build on it".into(),
    };
    let batch = batch(vec![keys::Notice {
        messages: vec![said.clone()],
        ..key("substate/sessions/bob/messages", "message")
    }]);
    let (text, display) = wake(batch.clone(), false).unwrap();
    let says = format!(
        "carol/reactions (\"Add reactions\") tells you: {}",
        said.text
    );
    assert!(text.contains(&says), "{text}");
    assert_eq!(display, batch);
}

#[test]
fn advice_names_the_issue_before_the_branch() {
    let named = Signal {
        issue: Some("ENG-57".into()),
        ..bob()
    };
    let text = advised(&[at(7, 7, named)]);
    let says = "ENG-57 on bob/pinned is ahead of you in line on src/lib.rs line 7.";
    assert!(text.starts_with(says), "{text}");
}

#[test]
fn an_issue_leaves_the_instruction_whole() {
    let long = Signal {
        issue: Some("ABCDEFGHIJ-1234567".into()),
        ..about(&"b".repeat(64), &format!("auto-{}", "0123456789".repeat(4)))
    };
    let text = advised(&[at(7, 7, long)]);
    assert!(text.contains("and can build on it."), "{text}");
}

#[test]
fn one_on_an_issue_others_have_is_told_who() {
    let line =
        substate_client::output::same_issue("ENG-42", "3e0cfe72", &["bob".into(), "carol".into()]);
    assert!(
        line.starts_with("Also working on ENG-42: bob and carol."),
        "{line}"
    );
    assert!(
        line.ends_with("substate read substate/sessions/3e0cfe72"),
        "{line}"
    );
}

#[test]
fn a_possible_overlap_says_to_carry_on_like_any_other() {
    let text = advised(&[Signal {
        advice: Advice::Possible,
        ..about("fix-login", "login")
    }]);
    let line = text.lines().next().unwrap();
    assert!(
        line.ends_with("Carry on: the first to push goes first."),
        "{line}"
    );
}
