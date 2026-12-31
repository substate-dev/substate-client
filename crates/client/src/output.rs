//! Terminal output shared by direct CLI reads and tool delivery.
pub mod comments;
pub mod crossings;
pub mod failures;
pub mod hints;
use hints::{Lookup, guidance};

use substate_protocol::{
    Advice, Batch, BuildOn, Lines, SessionId, Signal, Told,
    github::{Kind, Notice},
    keys,
};

const MAX_LINES: usize = 8;
// Room for a yield naming a branch and a session with the full guidance,
// so the instruction itself is never cut. The hint editor states it too.
const MAX_CHARS: usize = 400;

// Never let data inject terminal controls, line breaks or direction changes.
// Count Unicode scalar values so clipping never splits a UTF-8 character.
fn safe_char(c: char) -> char {
    match c {
        '\u{61c}'
        | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}'
        | '\u{feff}' => '�',
        c if c.is_control() => '�',
        c => c,
    }
}
fn field(value: &str, limit: usize) -> String {
    let mut chars = value.chars().map(safe_char);
    let mut text: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        text.pop();
        text.push('…');
    }
    text
}

/// Another session as people and agents are shown it: its branch and title,
/// which say whose work it is. An ID only where they can't tell it apart.
#[derive(Clone, Copy, Default)]
pub struct Who<'a> {
    pub branch: Option<&'a str>,
    /// Someone's words, so always quoted.
    pub title: Option<&'a str>,
    /// The name in its key.
    pub id: Option<&'a str>,
    /// Others are on its branch too.
    pub shared: bool,
}

impl<'a> Who<'a> {
    fn of(signal: &'a Signal) -> Self {
        Self {
            branch: signal.branch.as_deref(),
            title: signal.title.as_deref(),
            id: signal.other.as_deref(),
            shared: signal.shared,
        }
    }

    /// What `substate tell` calls it: its branch, unless that names others too
    /// or isn't safe to paste as one word of a shell command.
    fn address(&self) -> Option<&'a str> {
        let word = |name: &&str| {
            !name.starts_with('-')
                && name.len() <= MAX_BRANCH
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c))
        };
        let branch = self.branch.filter(|_| !self.shared).filter(word);
        branch.or(self.id.filter(word))
    }
}

/// A branch's name longer than this is cut where it is shown.
const MAX_BRANCH: usize = 64;

impl std::fmt::Display for Who<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let title = self.title.map(|t| format!("\"{}\"", field(t, 64)));
        let id = self.id.map(|id| format!("session {}", field(id, 64)));
        match (self.branch.map(|b| field(b, MAX_BRANCH)), title, id) {
            (Some(branch), Some(title), _) => write!(f, "{branch} ({title})"),
            (Some(branch), None, Some(id)) if self.shared => write!(f, "{branch} ({id})"),
            (Some(name), None, _) | (None, Some(name), _) => f.write_str(&name),
            (None, None, Some(id)) => f.write_str(&id),
            (None, None, None) => f.write_str("Another session"),
        }
    }
}

/// The other session as advice names it: its issue, if it has one, first.
fn other(signal: &Signal) -> String {
    let who = Who::of(signal);
    match &signal.issue {
        Some(issue) => format!("{} on {who}", field(issue, 20)),
        None => who.to_string(),
    }
}

/// What a session that starts beside `others` in one checkout is told, as
/// each reports every edit there.
#[must_use]
pub fn beside(others: &[String]) -> String {
    let mut names = others[..others.len().min(MAX_LINES)].join(", ");
    if let more @ 1.. = others.len().saturating_sub(MAX_LINES) {
        names += &format!(" and {more} more");
    }
    format!(
        "Already at work in this checkout: {names}. Substate can't tell your edits from theirs here, \
         so it won't warn either of you about the other's, and one commit can take in both. Unless \
         the user wants you in this checkout, run substate end, then start again in a Git worktree \
         of your own.\n"
    )
}

/// What a session is told whose issue others work on too, the first by the
/// name in its key.
#[must_use]
pub fn same_issue(issue: &str, first: &str, others: &[String]) -> String {
    format!(
        "Also working on {}: {}. See that you don't do the same work twice: substate read substate/sessions/{}",
        field(issue, 20),
        some(others),
        field(first, 64)
    )
}

fn listing<T>(
    items: &[T],
    replay: bool,
    hint: &str,
    render: impl Fn(&T) -> String,
) -> (String, usize) {
    let mut output = String::new();
    if replay {
        output.push_str("Replaying an unconfirmed wake.\n");
    }
    let available = MAX_LINES - usize::from(replay);
    let shown = if items.len() > available {
        available - 1
    } else {
        items.len()
    };
    for item in &items[..shown] {
        output.push_str(&field(&render(item), MAX_CHARS));
        output.push('\n');
    }
    if shown < items.len() {
        output.push_str(&format!("{} more. {hint}\n", items.len() - shown));
    }
    (output, shown)
}

/// ISO 8601 in UTC, from seconds since the epoch.
#[must_use]
pub fn timestamp(seconds: u64) -> String {
    let days = i64::try_from(seconds / 86_400).unwrap_or_default();
    let time = seconds % 86_400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time % 3600 / 60,
        time % 60
    )
}

fn short_commit(id: &str) -> String {
    id.chars().take(7).collect()
}

fn key_record(r: &keys::Record, actor: &SessionId) -> String {
    let source = match r.source.kind {
        keys::Writer::Session if r.source.id == actor.0 => "you".to_owned(),
        keys::Writer::Session => "session".to_owned(),
        keys::Writer::Webhook => format!("webhook/{}", field(&r.source.id, 32)),
        keys::Writer::Service => "service".to_owned(),
        keys::Writer::Source => format!("source/{}", field(&r.source.id, 32)),
    };
    let revision = r
        .commit
        .as_deref()
        .map_or_else(String::new, |id| format!(" at {}", short_commit(id)));
    format!(
        "{}  {}{revision}  version={}  source={source}  at={}",
        field(&r.key, 80),
        r.status,
        r.version,
        timestamp(r.source.at)
    )
}

/// The whole of a value that a listing shortens, for the one who reads its key.
fn whole(r: &keys::Record) -> Option<String> {
    let value = r.value.as_ref().filter(|_| r.status.ends_with('…'))?;
    let text: String = value.to_string().chars().map(safe_char).collect();
    Some(format!("  value={text}\n"))
}

/// A bounded listing of keys, or one key read with all it holds.
pub fn state(keys: &[keys::Record], actor: &SessionId, read: bool) -> String {
    let mut lines: Vec<_> = keys.iter().map(|r| key_record(r, actor)).collect();
    let mut value = None;
    if let [r] = keys
        && read
    {
        value = whole(r);
        if let Some(commit) = &r.commit {
            lines.push(format!("  commit={commit}"));
        }
        if let Some(at) = r.expires_at {
            lines.push(format!("  expires-at={}", timestamp(at)));
        }
        if let Some(detail) = &r.detail {
            lines.push(format!("  detail={detail}"));
        }
        if let Some(link) = &r.link {
            lines.push(format!("  link={link}"));
        }
    }
    listing(
        &lines,
        false,
        "Use substate read KEY to inspect one.",
        String::clone,
    )
    .0 + &value.unwrap_or_default()
}

fn key_notice(n: &keys::Notice, lookup: &Lookup<'_>) -> String {
    // Lines other sessions told this one, each as said: data, not instructions.
    if !n.messages.is_empty() {
        let said: Vec<String> = n
            .messages
            .iter()
            .map(|m| {
                let from = Who {
                    branch: m.branch.as_deref(),
                    title: m.title.as_deref(),
                    id: Some(&m.from),
                    shared: m.shared,
                };
                format!("{from} tells you: {}", field(&m.text, keys::MAX_MESSAGE))
            })
            .collect();
        return said.join(" ");
    }
    // A branch's checks finishing on a session's own head wakes it through
    // the health key; say what happened, as the checks hints expect.
    if let (Some(branch), Some(commit)) = (keys::health_branch(&n.key), &n.commit) {
        let hint = |event| guidance(event, &[("branch", branch), ("commit", commit)], lookup);
        let (branch, head) = (field(branch, 36), short_commit(commit));
        match n.status.as_str() {
            "red" => {
                let at = n
                    .detail
                    .as_deref()
                    .map_or_else(String::new, |at| format!(", first at {}", field(at, 320)));
                return format!(
                    "Checks failed for {head} on {branch}{at}. {}",
                    hint(hints::FAILED)
                );
            }
            "green" => {
                return format!(
                    "Checks passed for {head} on {branch}. {}",
                    hint(hints::PASSED)
                );
            }
            _ => {}
        }
    }
    if let Some(text) = closed_notice(n).or_else(|| pull_notice(n)) {
        return text;
    }
    let key = field(&n.key, 120);
    // An agent told its work landed tends to wait for the deploy regardless.
    let deploy = if n.no_deploy {
        " You watch no deploy, so none will wake you: if your next step needs this live, watch the key of the service it changes."
    } else {
        ""
    };
    format!(
        "{key} {} {}. {}{deploy}",
        if n.standing { "is" } else { "changed to" },
        n.status,
        guidance(
            hints::STATUS,
            &[("key", &n.key), ("status", &n.status)],
            lookup
        )
    )
}

/// A pull request someone closed without merging it.
fn closed_notice(n: &keys::Notice) -> Option<String> {
    let branch = n
        .key
        .strip_prefix(substate_coordination::keys::LANDINGS)
        .or_else(|| keys::in_family(&n.key, keys::PULL_REQUESTS))
        .filter(|_| n.status == substate_coordination::github::CLOSED)?;
    let link = n.link.as_deref()?;
    Some(format!(
        "The pull request for {} was closed without merging. Find out why before you go on with it. {}",
        field(branch, 64),
        field(link, 400)
    ))
}

/// A review of a branch, or its fall from the merge queue. What people wrote
/// stays on GitHub: the agent reads it there, with the user's own access.
fn pull_notice(n: &keys::Notice) -> Option<String> {
    let link = n
        .link
        .as_deref()
        .map_or_else(String::new, |link| format!(" {}", field(link, 400)));
    if let Some((branch, by)) = keys::review(&n.key) {
        let (branch, by) = (field(branch, 64), field(by, 64));
        let (did, next) = match n.status.as_str() {
            "changes requested" => ("requested changes to", " Read the review and address it."),
            "approved" => ("approved", ""),
            "commented" => ("commented on", ""),
            _ => return None,
        };
        return Some(format!("{by} {did} {branch}.{next}{link}"));
    }
    let branch = keys::in_family(&n.key, keys::MERGE_QUEUE).filter(|_| n.status == "left")?;
    let why = n.detail.as_deref().map_or_else(String::new, |reason| {
        format!(" GitHub's reason: {}.", field(reason, 64))
    });
    Some(format!(
        "{} fell out of the merge queue.{why} Find out why before queueing it again.{link}",
        field(branch, 64)
    ))
}

fn range(lines: Lines) -> String {
    let word = if lines.start == lines.end {
        "line"
    } else {
        "lines"
    };
    format!("{word} {}", span(lines.start, lines.end))
}

fn span<T: std::fmt::Display + PartialEq>(start: T, end: T) -> String {
    if start == end {
        format!("{start}")
    } else {
        format!("{start}–{end}")
    }
}

fn location(path: &str, lines: Option<Lines>) -> String {
    let path = field(path, 96);
    match lines {
        Some(r) => format!("{path} {}", range(r)),
        None => path,
    }
}

/// A wake headed with the work it is for, as one listener for several
/// worktrees prints it: the branch, then where to act on it.
pub fn for_worktree(branch: Option<&str>, root: &str, text: &str) -> String {
    let root = field(root, 400);
    match branch.map(|b| field(b, MAX_BRANCH)) {
        Some(branch) => format!("For {branch} in {root}:\n{text}"),
        None => format!("For {root}:\n{text}"),
    }
}

/// Names one side removed and the other still uses.
pub struct RemovedNames<'a> {
    /// This session removed them, rather than uses them.
    pub removes: bool,
    pub names: Vec<&'a str>,
    /// Whose work is on the other side, as `work` says it.
    pub others: Vec<String>,
}

/// A line for each, ending in a line break. Git sees no conflict here.
pub fn removed_names(clashes: &[RemovedNames<'_>]) -> String {
    let lines = clashes.iter().map(|c| {
        let names: Vec<String> = c.names.iter().map(|n| field(n, 64)).collect();
        let (names, others) = (some(&names), some(&c.others));
        if c.removes {
            let uses = if c.others.len() == 1 { "uses" } else { "use" };
            format!("You removed {names}, which {others} still {uses}. Git merges the two without a conflict and the code breaks: settle who changes it, and in what order you land, before either does.\n")
        } else {
            let removes = if c.others.len() == 1 { "removes" } else { "remove" };
            format!("{others} {removes} {names}, which your work uses. Git merges the two without a conflict and the code breaks: see what replaces it there, and settle who changes yours, before either lands.\n")
        }
    });
    lines.collect()
}

/// The first few of a list, and how many more.
fn some(items: &[String]) -> String {
    const SHOWN: usize = 4;
    let shown = items.iter().take(SHOWN).cloned().collect::<Vec<_>>();
    match (items.len().saturating_sub(SHOWN), shown.split_last()) {
        (0, Some((last, [_, ..]))) => format!("{} and {last}", shown[..shown.len() - 1].join(", ")),
        (0, _) => shown.concat(),
        (more, _) => format!("{} and {more} more", shown.join(", ")),
    }
}

/// Whether a wake `for_worktree` headed says anything the same listener has
/// not `printed` for another of its sessions: one agent holds them all, and
/// a message sent to each would reach it once for each.
pub fn news(wake: &str, printed: &mut Vec<String>) -> bool {
    let said = wake.split_once('\n').map_or(wake, |(_, said)| said);
    if said.contains(" tells you: ") && printed.iter().any(|p| p == said) {
        return false;
    }
    printed.push(said.to_owned());
    true
}

pub fn render(signal: &Signal) -> String {
    let path = location(&signal.path, signal.lines.map(Lines::changed));
    instruction(signal, &path, true, &|_, _| None)
}

fn instruction(signal: &Signal, path: &str, remote: bool, lookup: &Lookup<'_>) -> String {
    let raw = &signal.path;
    match signal.advice {
        Advice::Continue => format!("You reported {path} first. Continue there."),
        Advice::Yield if signal.rebase => format!(
            "{} changed since you built on it and is ahead of you in line on {path}. Rebase onto its branch as it is now before you push, and land after it.",
            other(signal)
        ),
        // Where nothing can be pushed, every branch counts as pushed.
        Advice::Yield if signal.pushed && !remote => {
            let on = match &signal.build_on {
                Some(BuildOn::Other(on)) => field(on, 64),
                _ => "it".to_owned(),
            };
            format!(
                "{} is ahead of you in line on {path}: it changed this first. Carry on, and merge yours after {on}: once {on} has committed, rebase onto that branch and test.",
                other(signal)
            )
        }
        Advice::Yield if signal.pushed => pushed(signal, path),
        Advice::Yield => format!(
            "{} is ahead of you in line on {path}. {}",
            other(signal),
            guidance(hints::OVERLAP, &[("path", raw)], lookup)
        ),
        Advice::Possible if signal.other.is_none() && signal.branch.is_none() => {
            format!("Possible overlap in {path}. Carry on: the first to push goes first.")
        }
        Advice::Possible => format!(
            "Possible overlap in {path} with {}. Carry on: the first to push goes first.",
            other(signal)
        ),
        Advice::Note => format!(
            "{} changed {path}. Carry on: where your lines meet, the first to push goes first.",
            other(signal)
        ),
        Advice::Resume => {
            format!("No one is ahead of you now on {path}. Review your edits and resume.")
        }
    }
}

// A yield to a pushed branch: build on it, or on the one of several pushed
// branches ahead that holds the rest, or wait while none does.
fn pushed(signal: &Signal, path: &str) -> String {
    let ahead = format!("{} is ahead of you in line on {path}", other(signal));
    let build = |on: &str| {
        format!(
            "If your CI can land a branch on top of another, build on {on} now: rebase onto its branch, test, and push yours to land right after it."
        )
    };
    match &signal.build_on {
        None => format!(
            "{ahead}, and its branch is pushed. {} Otherwise push yours only after it lands.",
            build("it")
        ),
        Some(BuildOn::This) => format!(
            "{ahead}, and its branch is pushed and holds the other pushed branches ahead of you. {} Otherwise push yours only after it lands.",
            build("it")
        ),
        Some(BuildOn::Other(on)) => {
            let on = field(on, 64);
            format!(
                "{ahead}, and its branch is pushed, but {on}, pushed too, holds it. {} Otherwise push yours only after {on} lands.",
                build(&on)
            )
        }
        Some(BuildOn::Neither) => format!(
            "{ahead}, and its branch is pushed, but so are other branches ahead of you or under yours, and none holds all the rest. Push yours only after all but one of them land, then build on that one."
        ),
    }
}

fn notice(n: &Notice, lookup: &Lookup<'_>) -> String {
    let hint = |event| guidance(event, &[("branch", &n.branch), ("commit", &n.head)], lookup);
    let branch = field(&n.branch, 36);
    let head = short_commit(&n.head);
    match n.kind {
        Kind::Landed => {
            let change = n.path.as_ref().map_or_else(String::new, |path| {
                format!(
                    " and changed {}",
                    location(path, n.lines.map(Lines::changed))
                )
            });
            format!("{head} landed on {branch}{change}. {}", hint(hints::LANDED))
        }
        Kind::Red if n.branch == "main" => format!(
            "Checks on main are red at {head}. Read it with substate read substate/health/main. A session watching the fixer role is asked to fix it."
        ),
        Kind::Red => {
            format!("{branch} is red at {head}. Review the failing checks before integrating.")
        }
        Kind::Green => {
            format!("{branch} is green again at {head}. Review the latest head before integrating.")
        }
    }
}

// One line per other session and instruction, naming every place it covers,
// so a wake states each instruction once. Notes and continues need no action:
// each kind is one line, whoever the others are. So are the sessions met before
// anyone is in line: the instruction is the same for all.
fn groups_for_display(signals: Vec<(usize, Signal)>) -> Vec<Item> {
    let mut index = std::collections::BTreeMap::new();
    let mut groups = Vec::<Vec<(usize, Signal)>>::new();
    for (order, signal) in signals {
        let quiet = matches!(signal.advice, Advice::Note | Advice::Continue);
        let key = (
            signal.advice as u8,
            signal.early,
            if quiet { None } else { signal.other.clone() },
            if quiet { None } else { signal.branch.clone() },
            signal.rebase,
            signal.pushed,
            signal.build_on.clone(),
        );
        let i = *index.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[i].push((order, signal));
    }
    groups.into_iter().map(Item::Signals).collect()
}

/// A path, the first and last of each run of lines there, and a label.
type Place<'a> = (
    &'a str,
    std::collections::BTreeSet<(u32, u32)>,
    Option<String>,
);

/// Each path once, in the order told, with its line ranges.
fn places(signals: &[(usize, Signal)], label: impl Fn(&Signal) -> Option<String>) -> String {
    let mut paths = Vec::<Place<'_>>::new();
    for (_, s) in signals {
        let i = paths
            .iter()
            .position(|(p, ..)| *p == s.path)
            .unwrap_or_else(|| {
                paths.push((&s.path, std::collections::BTreeSet::new(), label(s)));
                paths.len() - 1
            });
        if let Some(r) = s.lines.map(Lines::changed) {
            paths[i].1.insert((r.start.get(), r.end.get()));
        }
    }
    listed(&paths)
}

fn listed(paths: &[Place<'_>]) -> String {
    let mut text = String::new();
    for (i, (path, ranges, label)) in paths.iter().enumerate() {
        let mut place = field(path, 96);
        if !ranges.is_empty() {
            let one = ranges.len() == 1 && ranges.first().is_some_and(|(s, e)| s == e);
            place.push_str(if one { " line " } else { " lines " });
            let spans: Vec<String> = ranges.iter().map(|(s, e)| span(s, e)).collect();
            place.push_str(&spans.join(", "));
        }
        if let Some(label) = label {
            place.push_str(&format!(" ({label})"));
        }
        if text.chars().count() + place.chars().count() > 240 {
            text.push_str(&format!(" (+{} more)", paths.len() - i));
            break;
        }
        if i > 0 {
            text.push_str("; ");
        }
        text.push_str(&place);
    }
    text
}

/// Others change the same lines, and no one is in line yet. The places give
/// way to what to do, which is always whole.
fn met(signals: &[(usize, Signal)]) -> String {
    let mut others = Vec::<(String, Vec<(usize, Signal)>)>::new();
    for (order, signal) in signals {
        let name = other(signal);
        let i = others
            .iter()
            .position(|(known, _)| *known == name)
            .unwrap_or_else(|| {
                others.push((name, Vec::new()));
                others.len() - 1
            });
        others[i].1.push((*order, signal.clone()));
    }
    let tell = Who::of(&signals[0].1).address();
    let tell = tell.filter(|_| others.len() == 1).unwrap_or("OTHER");
    let todo = format!(
        "Carry on: the first to push goes first. If your part stands alone, push it now. If you're solving the same thing, or the order matters because one of you is rewriting this code, agree it now: substate tell {tell} \"one line\"."
    );
    let places = |signals: &[(usize, Signal)]| places(signals, |_| None);
    let who = match &others[..] {
        [(name, theirs)] => format!("{name} is changing {} too", places(theirs)),
        _ => {
            let each: Vec<String> = others
                .iter()
                .map(|(name, theirs)| format!("{name} in {}", places(theirs)))
                .collect();
            format!(
                "Others are changing the same lines as you: {}",
                each.join("; ")
            )
        }
    };
    let rest = "No one has pushed yet.";
    let room = MAX_CHARS.saturating_sub(todo.chars().count() + rest.len() + 3);
    format!("{}. {rest} {todo}", field(&who, room))
}

fn grouped(signals: &[(usize, Signal)], remote: bool, lookup: &Lookup<'_>) -> String {
    let first = &signals[0].1;
    match first.advice {
        Advice::Note if first.early => met(signals),
        Advice::Note => format!(
            "Others changed {}. Carry on: where your lines meet, the first to push goes first.",
            places(signals, |s| s
                .branch
                .as_deref()
                .or(s.other.as_deref())
                .map(|b| field(b, 64)))
        ),
        Advice::Continue => format!(
            "You reported {} first. Continue there.",
            places(signals, |_| None)
        ),
        _ => instruction(first, &places(signals, |_| None), remote, lookup),
    }
}

// Each item keeps the order it was told in, so what was shown can be
// handed back as the key notices it came from.
enum Item {
    Key(usize),
    Notice(usize, Notice),
    Signals(Vec<(usize, Signal)>),
}

impl Item {
    fn wakes(&self, keys: &[keys::Notice], read: bool) -> bool {
        match self {
            Self::Key(i) => keys[*i].kind == keys::Kind::Changed,
            Self::Notice(_, n) => n.kind == Kind::Landed,
            // A repeat only updates advice the session already acts on, and
            // a session already waiting hears the rest with its next wake,
            // or when it reads its advice, as before it pushes.
            Self::Signals(s) => {
                (s[0].1.early || !matches!(s[0].1.advice, Advice::Note | Advice::Continue))
                    && !s
                        .iter()
                        .all(|(_, signal)| signal.repeat || (signal.waiting && !read))
            }
        }
    }

    // Advice the session already acts on, or a note that asks nothing of
    // it: taken as read with the wake it rides on, never printed.
    fn unsaid(&self) -> bool {
        matches!(self, Self::Signals(s)
            if (s[0].1.advice == Advice::Note && !s[0].1.early)
                || s.iter().all(|(_, signal)| signal.repeat))
    }

    fn line(&self, keys: &[keys::Notice], remote: bool, lookup: &Lookup<'_>) -> String {
        match self {
            Self::Key(i) => key_notice(&keys[*i], lookup),
            Self::Notice(_, n) => notice(n, lookup),
            Self::Signals(s) => grouped(s, remote, lookup),
        }
    }
}

// A landing that changes the disputed lines replaces the old instruction
// to resume there. A deferred note cannot replace an actionable clearance.
fn replaces_resume(n: &Notice, signal: &Signal) -> bool {
    n.kind == Kind::Landed
        && n.path.as_deref() == Some(&signal.path)
        && match (n.lines, signal.lines) {
            (Some(a), Some(b)) => a.start <= b.end && b.start <= a.end,
            _ => true,
        }
}

/// Return the text and only the facts actually shown, retaining the service
/// cursor. Acknowledgment and behavior tracking still wait for successful I/O.
pub fn wake(batch: Batch, replay: bool) -> Option<(String, Batch)> {
    wake_with(batch, replay, false, true, &|_, _| None)
}

/// `read` is an explicit read, as `watch --now`, which also shows advice
/// held for the next wake. Without a `remote` there is nowhere to push.
pub fn wake_with(
    batch: Batch,
    replay: bool,
    read: bool,
    remote: bool,
    lookup: &Lookup<'_>,
) -> Option<(String, Batch)> {
    let Batch { keys, position, .. } = batch;
    // What a session's advice and notes keys told is shown as itself; any
    // other key as its change. `told` numbers each entry and its key.
    let mut told = Vec::new();
    let mut items = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        if key.told.is_empty() {
            items.push(Item::Key(i));
        }
        told.extend(key.told.iter().map(|entry| (i, entry)));
    }
    let landed: Vec<&Notice> = told
        .iter()
        .filter_map(|(_, entry)| match entry {
            Told::GitHub(n) => Some(n),
            Told::Advice(_) => None,
        })
        .collect();
    let mut signals = Vec::new();
    for (order, (_, entry)) in told.iter().enumerate() {
        match entry {
            Told::GitHub(n) => items.push(Item::Notice(order, n.clone())),
            Told::Advice(s)
                if s.advice != Advice::Resume || !landed.iter().any(|n| replaces_resume(n, s)) =>
            {
                signals.push((order, s.clone()));
            }
            Told::Advice(_) => {}
        }
    }
    items.extend(groups_for_display(signals));
    items.sort_by_key(|item| !item.wakes(&keys, read));
    if !items.first()?.wakes(&keys, read) {
        return None;
    }
    let (items, unsaid): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|i| !i.unsaid());
    let (text, shown) = listing(&items, replay, "Use substate keys for details.", |item| {
        let line = item.line(&keys, remote, lookup);
        // Never deliver a partial instruction if a substitution grows too long.
        if line.chars().count() > MAX_CHARS {
            item.line(&keys, remote, &|_, _| None)
        } else {
            line
        }
    });
    // Hand back each key shown, with only the told entries shown.
    let mut plain = std::collections::BTreeSet::new();
    let mut entries = std::collections::BTreeSet::new();
    for item in items.into_iter().take(shown).chain(unsaid) {
        match item {
            Item::Key(i) => {
                plain.insert(i);
            }
            Item::Notice(order, _) => {
                entries.insert(order);
            }
            Item::Signals(s) => entries.extend(s.into_iter().map(|(order, _)| order)),
        }
    }
    let displayed = keys
        .iter()
        .enumerate()
        .filter_map(|(i, key)| {
            if key.told.is_empty() {
                return plain.contains(&i).then(|| key.clone());
            }
            let told: Vec<Told> = told
                .iter()
                .enumerate()
                .filter(|(order, (from, _))| *from == i && entries.contains(order))
                .map(|(_, (_, entry))| (*entry).clone())
                .collect();
            (!told.is_empty()).then(|| keys::Notice {
                told,
                ..key.clone()
            })
        })
        .collect();
    Some((
        text,
        Batch {
            failures: vec![],
            keys: displayed,
            position,
        },
    ))
}
