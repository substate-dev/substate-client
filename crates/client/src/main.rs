//! Single Unix client and on-demand daemon.
mod args;
mod base;
mod caller;
mod cli;
mod cloud;
mod codex;
mod comments;
mod daemon;
mod discovery;
mod failures;
mod git_setup;
mod groups;
mod guide;
mod hints;
mod identity;
mod listener;
mod live;
mod mcp;
mod paint;
mod registration;
mod roles;
mod runtime;
mod same_issue;
mod skills;
mod state;
mod titles;
mod trace;
mod tracking;
mod update;
mod watch;

use caller::tended;
use live::Line;
use runtime::Home;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use substate_client::{fixture::Scenario, report::Report};
use substate_protocol::analytics::{Command, Completion};
use substate_protocol::{SessionId, diagnostics::Event, keys};

/// What a refused command line says. clap has checked the shape already, so
/// this is for a combination only a handler can see is wrong.
const HELP: &str = "unexpected arguments. See substate help";

// Private socket commands. Registration and advice stay in the shared types.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
enum Action {
    Start,
    StartWith(args::Labels),
    Wait,
    Read,
    Codex,
    End,
    Keys(keys::Operation),
}

#[derive(Serialize, Deserialize)]
enum Request {
    Observe {
        graph: bool,
        id: SessionId,
        guard: SessionId,
        checkout: (PathBuf, substate_protocol::RepositoryId),
    },
    LocalStatus {
        id: SessionId,
        guard: SessionId,
        checkout: (PathBuf, substate_protocol::RepositoryId),
        key: String,
    },
    FileView {
        id: SessionId,
        checkout: (PathBuf, substate_protocol::RepositoryId),
        guard: SessionId,
        path: String,
    },
    WatchStatus(SessionId),
    // The wire name predates the command it once served.
    #[serde(rename = "PublicRegistration")]
    Registration {
        id: SessionId,
        checkout: (PathBuf, substate_protocol::RepositoryId),
    },
    /// The one session of a worktree, as text, or nothing.
    OnlySession {
        checkout: (PathBuf, substate_protocol::RepositoryId),
    },
    /// The session a command that names none means, as text: the checkout's
    /// or, when another agent works as that one, the agent's own.
    Own {
        checkout: SessionId,
        own: SessionId,
        agent: String,
    },
    Session {
        #[serde(default)]
        guard: Option<SessionId>,
        fixture: bool,
        action: Action,
        id: SessionId,
        dir: PathBuf,
        /// Answer a wake as the keys that changed, for `watch --json`.
        #[serde(default)]
        json: bool,
        /// Head a wake with the branch it is for, when one listener waits
        /// for several sessions.
        #[serde(default)]
        labelled: bool,
        /// Add the named keys to the listener the session has, if it has
        /// one, instead of taking over from it.
        #[serde(default)]
        joins: bool,
        #[serde(flatten)]
        said: Box<live::Said>,
    },
    /// Titles were turned off: no session here has one of its tool's, or
    /// says what it is doing.
    ForgetTitles,
    Reminder {
        id: SessionId,
        position: u64,
        event: Event,
    },
    Printed,
    Advance,
    Compatibility,
    Status,
    Stop,
    Diagnostics,
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FileView {
    ranges: Vec<Vec<[u32; 2]>>,
    unplaced: usize,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    FileView(FileView),
    Done,
    Text(String),
    /// A newer listener now waits for this session: this wait ends.
    Replaced,
    /// The session this wait listens for was ended.
    Ended,
    /// Nothing has happened for so long that the daemon stops.
    Quiet,
    /// The listener the session has now watches the named keys too.
    Added,
    Advice(Option<u64>),
    Wake(String),
    /// A wake for `watch --json`: the keys to print, and whether the text
    /// says anything more.
    Changed {
        keys: Vec<String>,
        other: bool,
        text: String,
    },
    /// The reply it holds, after which the command fails: what the caller
    /// chained to it, such as a push, must not run yet.
    Stop(Box<Reply>),
    Error(String),
}

fn send(mut stream: &UnixStream, value: &impl Serialize) -> io::Result<()> {
    let mut frame = serde_json::to_vec(value)?;
    frame.push(b'\n');
    stream.write_all(&frame)
}

fn read_reply(reader: &mut impl BufRead) -> io::Result<Reply> {
    let mut frame = vec![];
    reader.take(1024 * 1024).read_until(b'\n', &mut frame)?;
    if !frame.ends_with(b"\n") {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "daemon disconnected before completing the request",
        ));
    }
    Ok(serde_json::from_slice(&frame)?)
}

fn exchange(stream: UnixStream, request: Request, out: impl Write) -> io::Result<()> {
    communicate(stream, request, None, out)
}

/// Wait until there is something to read. A tool can disappear without
/// killing its wait subprocess: end on reparenting, even if no wake ever arrives.
fn readable(stream: &UnixStream) -> io::Result<()> {
    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    let timeout = Timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    loop {
        let ready = poll(&mut fds, Some(&timeout))?;
        tended()?;
        if ready != 0 {
            return Ok(());
        }
    }
}

fn communicate(
    stream: UnixStream,
    request: Request,
    home: Option<&Home>,
    mut out: impl Write,
) -> io::Result<()> {
    let (name, dir) = match &request {
        Request::Session { id, dir, .. } => (Some(id.0.clone()), Some(dir.display().to_string())),
        _ => (None, None),
    };
    let mut replies = listener::Replies::open(stream, request, home)?;
    loop {
        if replies.blocking && !replies.buffered() {
            readable(replies.stream())?;
        }
        let Some(reply) = replies.next()? else {
            continue;
        };
        let reply = match reply {
            Reply::Stop(reply) => {
                STOPS.store(true, Ordering::Relaxed);
                *reply
            }
            reply => reply,
        };
        match reply {
            Reply::Stop(_) => return Err(io::Error::other("unexpected reply")),
            Reply::FileView(_) => return Err(io::Error::other("unexpected file view")),
            Reply::Advice(_) => return Err(io::Error::other("unexpected advice position")),
            Reply::Done => return Ok(()),
            Reply::Error(message) => return Err(io::Error::other(message)),
            Reply::Text(text) => return out.write_all(text.as_bytes()),
            Reply::Replaced => {
                gone().extend(dir.map(Gone::Taken));
                return Ok(());
            }
            Reply::Ended => {
                gone().extend(dir.map(Gone::Ended));
                return Ok(());
            }
            Reply::Quiet => {
                gone().extend(dir.map(Gone::Quiet));
                return Ok(());
            }
            Reply::Added => {
                ADDED.store(true, Ordering::Relaxed);
                return writeln!(
                    out,
                    "Added to this session's running listener. It goes on listening: nothing to rearm."
                );
            }
            Reply::Wake(text) => {
                out.write_all(text.as_bytes())?;
                out.flush()?;
                replies.printed()?;
            }
            Reply::Changed { keys, other, text } => {
                let name = name.as_deref().ok_or_else(|| io::Error::other(HELP))?;
                watch::changed(name, &keys, other.then_some(&text), &mut out)?;
                replies.printed()?;
            }
        }
    }
}

/// Called by a local tool adapter with what became of its notification.
/// Losing this diagnostic must not turn a successful enqueue into a retry.
fn reminder(name: &str, position: u64, event: Event) -> io::Result<()> {
    if let Some(stream) = Home::private()?.client(false)? {
        exchange(
            stream,
            Request::Reminder {
                id: SessionId(name.to_owned()),
                position,
                event,
            },
            io::sink(),
        )?;
    }
    Ok(())
}

fn fixture_mode() -> io::Result<bool> {
    match std::env::var("SUBSTATE_FIXTURE") {
        Ok(value) if value == "login" => Ok(true),
        Err(std::env::VarError::NotPresent) => Ok(false),
        _ => Err(io::Error::other("expected SUBSTATE_FIXTURE=login")),
    }
}

/// Read files only. A stopped daemon or service still has a report.
fn report(files: &[&str]) -> io::Result<()> {
    let mut report = Report::default();
    if files.is_empty() {
        let home = Home::private()?;
        // Each timeline segment before the one that continues it.
        for name in [
            "timeline.previous.jsonl",
            "timeline.jsonl",
            "service-totals.previous.json",
            "service-totals.json",
        ] {
            match std::fs::read_to_string(home.path().join(name)) {
                Ok(text) => report.add(&text),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    for file in files {
        report.add(&std::fs::read_to_string(file)?);
    }
    write!(io::stdout(), "{report}")
}

fn login(words: &[&str]) -> io::Result<()> {
    let local = match words {
        [] => None,
        ["--local", port, "--cert", path] => Some((
            port.parse::<u16>()
                .ok()
                .filter(|n| *n != 0)
                .ok_or_else(|| io::Error::other("expected a local port from 1 to 65535"))?,
            std::path::Path::new(path),
        )),
        _ => {
            return Err(io::Error::other(
                "usage: substate login [--local PORT --cert FILE]",
            ));
        }
    };
    if fixture_mode()? {
        return Err(io::Error::other("login requires a live worktree"));
    }
    let home = Home::base()?;
    if let Ok((root, _)) = git_setup::checkout() {
        home.outside(&root)?;
    }
    let mut out = paint::Lines::new(io::stdout().lock(), paint::wanted());
    if home.stands()? {
        connect(None)?;
        return writeln!(
            out,
            "This computer is already signed in.\n  substate start   begin a session in this checkout"
        );
    }
    let mut held = None;
    let ready = || home.take().map(|taken| held = Some(taken));
    substate_client::remote::pair(home.path(), local, ready, &mut out)?;
    // The page that approved this shows the repository. If this fails, the
    // first start asks again and says why.
    let _ = connect(None);
    writeln!(
        out,
        "Signed in. This covers every repository you track on this computer.\n  \
         substate start   share a checkout's branch, file names and changed line ranges, never code"
    )?;
    if held.is_some_and(|(_, ended)| ended) {
        writeln!(
            out,
            "The sessions you had on this computer ended. Start each again in its own worktree."
        )?;
    }
    Ok(())
}

fn watch_command(args: &[&str]) -> io::Result<()> {
    match args {
        ["watch-file", path, "--json"] => watch::file(path, &identity::default_session()?.0),
        _ => Err(io::Error::other(
            "usage: substate watch-file RELPATH --json",
        )),
    }
}

/// `joins` has a watch that names keys add them to the session's running
/// listener. Only a program that needs the wakes itself takes over. `line`
/// is what a start or watch says of its session, the first if of several.
fn run(args: &[&str], joins: bool, line: Option<Line>) -> io::Result<()> {
    let line = titles::line(line)?;
    // `watch --json` is the same listener. It prints what changed as JSON.
    let json = args.first() == Some(&"watch") && args.contains(&"--json");
    let plain: Vec<&str> = args
        .iter()
        .copied()
        .filter(|arg| *arg != "--json")
        .collect();
    let args = if json { &plain[..] } else { args };
    if !json && codex::intercept(args, line.clone())? {
        return Ok(());
    }
    if args.first() == Some(&"start") {
        cloud::join()?;
    }
    let session = || Ok::<_, io::Error>(identity::default_session()?.0);
    let mut request = match args {
        ["hints", words @ ..] => return hints::run(words),
        ["watch", "--role", name] => return roles::watch(name, None, &session()?, line),
        ["watch", "--role", name, "--told", told] => {
            return roles::watch(name, Some(told), &session()?, line);
        }
        ["watch", "--role", name, "--release"] => {
            return roles::release(name, &session()?, line);
        }
        ["guide", words @ ..] => return guide::run(words),
        ["prompt", role] => return roles::prompt(role, &session()?),
        ["comment", words @ ..] => return comments::comment(words, &session()?),
        ["comments", words @ ..] => return comments::list(words, &session()?),
        ["fails", words @ ..] => return failures::run(words, &session()?),
        ["discover", options @ ..] => return discovery::run(options),
        ["update"] => return update::run(),
        ["update", "--auto", words @ ..] => return update::choose(words),
        ["skills", words @ ..] => return skills::run(words),
        ["login", words @ ..] => return login(words),
        ["report", files @ ..] => return report(files),
        ["track"] => return tracking::track(),
        ["ignore"] => return tracking::ignore(),
        ["titles", words @ ..] => return titles::run(words),
        ["read", key, "--json"] => return watch::read(key, &session()?),
        [words @ .., "--json"] if words.first() == Some(&"set") => {
            return watch::set(words, &session()?);
        }
        ["watch-file", ..] => return watch_command(args),
        ["mcp"] => return mcp::serve(identity::default_session()?),
        ["watch", rest @ ..] if rest.contains(&WORKTREE) => {
            let (keys, dirs) = worktrees(rest);
            let action = Action::parse(&[&["watch"], keys].concat())?;
            return watch_worktrees(action, line, &dirs);
        }
        [
            "start" | "end" | "watch" | "unwatch" | "set" | "read" | "keys" | "tell" | "rule",
            ..,
        ] => session_request(args, json)?,
        ["fixture", "advance"] if fixture_mode()? => Request::Advance,
        ["daemon", "status" | "restart"] => Request::Status,
        ["daemon", "stop"] => Request::Stop,
        ["daemon", "diagnostics"] => Request::Diagnostics,
        _ => return Err(io::Error::other(HELP)),
    };
    if let Request::Session {
        joins: asked, said, ..
    } = &mut request
    {
        *asked = joins && !json;
        said.says(line);
    }
    let out = paint::Lines::new(io::stdout().lock(), paint::wanted());
    send_request(args, request, out)
}

/// A session command's request, as the command line sends it.
fn session_request(args: &[&str], json: bool) -> io::Result<Request> {
    request_for(&std::env::current_dir()?, Action::of(args)?, json, false)
}

/// What the command line sends for the session of the checkout at `dir`: in
/// the fixture, for one of its actors. `labelled` says in each wake which work
/// it is for, for one listener of several sessions.
fn request_for(dir: &Path, action: Action, json: bool, labelled: bool) -> io::Result<Request> {
    let id = identity::session_in(dir)?;
    let fixture = fixture_mode()?;
    if action.starts() && !fixture {
        tracking::ask()?;
    }
    if fixture {
        Scenario::login().actor(&id).map_err(io::Error::other)?;
    }
    let named = action.starts() || action.waits() || action == Action::Read;
    let title = if named && !fixture {
        titles::current()?
    } else {
        None
    };
    let acts = (action.starts() || action.waits()) && !fixture;
    let agent = acts.then(identity::agent).flatten();
    Ok(Request::Session {
        guard: None,
        fixture,
        action,
        id,
        dir: dir.to_owned(),
        json,
        labelled,
        joins: false,
        said: Box::new(live::Said {
            title,
            surface: agent.as_ref().and_then(|_| identity::surface()),
            remote: agent.as_ref().and_then(|_| identity::remote()),
            agent,
            marked: acts.then(identity::marked).flatten(),
            ..live::Said::default()
        }),
    })
}

/// Send a session command as the command line does, its output to `out`.
fn session_command(args: &[&str], json: bool, out: impl Write) -> io::Result<()> {
    send_request(args, session_request(args, json)?, out)
}

/// What names a worktree to listen for.
const WORKTREE: &str = "--worktree";

/// The keys a watch names, and the worktrees it listens for.
fn worktrees<'a, 'w>(rest: &'a [&'w str]) -> (&'a [&'w str], Vec<&'w str>) {
    let at = rest.iter().position(|word| *word == WORKTREE);
    let (keys, named) = rest.split_at(at.unwrap_or(rest.len()));
    (keys, named.iter().skip(1).step_by(2).copied().collect())
}

/// The words with each worktree's whole path: the command to rearm is run
/// from wherever its reader then is.
fn whole_paths(mut words: Vec<String>) -> io::Result<Vec<String>> {
    if words.first().is_none_or(|word| word != "watch") {
        return Ok(words);
    }
    for at in 1..words.len() {
        if words[at - 1] == WORKTREE {
            let whole = std::fs::canonicalize(&words[at])
                .map_err(|_| io::Error::other(format!("no worktree at {}", words[at])))?;
            words[at] = whole.display().to_string();
        }
    }
    Ok(words)
}

/// One listener for several sessions, each in its own checkout. The first
/// does `first`, which may name keys, says a line, and the rest only listen. It ends
/// with the first wake for any of them, as a watch of one does. A wake that
/// arrives as it ends is never printed, so it comes again.
fn watch_worktrees(first: Action, mut says: Option<Line>, dirs: &[&str]) -> io::Result<()> {
    static PRINTING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);
    /// Takes the right to print at its first whole wake and keeps it.
    #[derive(Default)]
    struct Held {
        wake: Vec<u8>,
        printed: Option<std::sync::MutexGuard<'static, Vec<String>>>,
    }
    impl Write for Held {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.wake.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.wake.is_empty() {
                return Ok(());
            }
            let printed = self.printed.get_or_insert_with(|| {
                PRINTING
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            });
            let wake = std::mem::take(&mut self.wake);
            if substate_client::output::news(&String::from_utf8_lossy(&wake), printed) {
                io::stdout().write_all(&wake)?;
            }
            io::stdout().flush()
        }
    }
    let home = std::sync::Arc::new(Home::select(false)?);
    let (done, ended) = std::sync::mpsc::channel();
    let mut waiting = 0;
    let mut first = Some(first);
    for &dir in dirs {
        waiting += 1;
        let action = first.take().unwrap_or(Action::Wait);
        let mut request = request_for(Path::new(dir), action, false, true)?;
        if let Request::Session { said, .. } = &mut request {
            said.says(says.take());
        }
        let stream = home
            .client(true)?
            .ok_or_else(|| io::Error::other("daemon stopped"))?;
        let (home, done, dir) = (home.clone(), done.clone(), dir.to_owned());
        std::thread::spawn(move || {
            let out = paint::Lines::new(Held::default(), paint::wanted());
            let _ = done.send((dir, communicate(stream, request, Some(&home), out)));
        });
    }
    // A session that ended, or that a newer listener took over, leaves this
    // one waiting for the rest. The others still wait when one wakes; leaving ends them.
    loop {
        let (dir, result) = ended.recv().map_err(io::Error::other)?;
        waiting -= 1;
        if waiting == 0 || result.is_err() || !gone().iter().any(|g| g.dir() == dir) {
            return result;
        }
    }
}

/// A session this listener no longer waits for, by the directory it is in.
#[derive(Clone)]
enum Gone {
    /// A newer listener waits for it now.
    Taken(String),
    /// It was ended.
    Ended(String),
    /// Nothing happened for so long that its daemon stopped.
    Quiet(String),
}

impl Gone {
    fn dir(&self) -> &str {
        match self {
            Self::Taken(dir) | Self::Ended(dir) | Self::Quiet(dir) => dir,
        }
    }
}

/// Why this listener no longer waits for `gone`.
fn why(gone: &[Gone]) -> String {
    let names = |of: fn(&Gone) -> bool| {
        let dirs = gone.iter().filter(|g| of(g)).map(Gone::dir);
        dirs.collect::<Vec<_>>().join(", ")
    };
    let taken = names(|g| matches!(g, Gone::Taken(_)));
    let ended = names(|g| matches!(g, Gone::Ended(_)));
    let quiet = names(|g| matches!(g, Gone::Quiet(_)));
    let mut said = vec![];
    if !taken.is_empty() {
        said.push(format!("A newer listener now waits for {taken}."));
    }
    if !ended.is_empty() {
        said.push(format!("Ended: {ended}."));
    }
    if !quiet.is_empty() {
        said.push(format!(
            "Nothing happened for 14 days, so Substate stopped listening for {quiet}."
        ));
    }
    said.join(" ")
}

/// The sessions this listener stopped waiting for while it ran.
fn gone() -> std::sync::MutexGuard<'static, Vec<Gone>> {
    static GONE: std::sync::Mutex<Vec<Gone>> = std::sync::Mutex::new(Vec::new());
    GONE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether this watch only added its keys to a running listener.
static ADDED: AtomicBool = AtomicBool::new(false);

/// Whether what was printed makes this command fail.
static STOPS: AtomicBool = AtomicBool::new(false);

fn send_request(args: &[&str], request: Request, out: impl Write) -> io::Result<()> {
    let starts = args.first() == Some(&"start");
    if starts && let Request::Session { action, .. } = &request {
        connect(match action {
            Action::StartWith(labels) => labels.repository_name.clone(),
            _ => None,
        })?;
    }
    let home = Home::select(starts)?;
    // Commands act as the checkout's session, which only a start begins.
    let checkout_command = !starts && matches!(request, Request::Session { fixture: false, .. });
    if checkout_command && !home.is_embedded() && !substate_client::remote::configured(home.path())?
    {
        return Err(io::Error::other(
            "run substate start in this checkout first",
        ));
    }
    let start = !matches!(
        request,
        Request::Status | Request::Stop | Request::Diagnostics
    );
    let command = match &request {
        Request::Session {
            fixture: false,
            action,
            ..
        } => match action {
            Action::Start | Action::StartWith(_) => Some(Command::Start),
            Action::End => Some(Command::End),
            _ => None,
        },
        _ => None,
    };
    let client = if args == ["daemon", "restart"] {
        home.restart()?
    } else if args == ["daemon", "stop"] {
        home.stop()?
    } else {
        home.client(start && !(checkout_command && home.is_embedded()))?
    };
    match client {
        Some(stream) => {
            // One that only says what it is doing has read this before.
            let first = matches!(&request, Request::Session { said, fixture: false, .. } if said.doing.is_none())
                && args == ["start"];
            let result = communicate(stream, request, Some(&home), out);
            if !home.is_embedded()
                && let Some(command) = command
            {
                substate_client::remote::record_usage(
                    home.path(),
                    Completion {
                        command,
                        success: result.is_ok(),
                        install: None,
                    },
                );
            }
            result?;
            if first {
                started(&home)?;
            }
            if starts
                && home.is_embedded()
                && let Some(notice) = substate_client::remote::count_local(Home::base()?.path())
            {
                writeln!(io::stdout(), "\n{notice}")?;
            }
            Ok(())
        }
        None if checkout_command => Err(io::Error::other(
            "run substate start in this checkout first",
        )),
        None => {
            let why = home
                .failure()
                .filter(|_| matches!(request, Request::Status));
            let why = why.map_or_else(String::new, |why| format!(" after an error: {why}"));
            writeln!(io::stdout(), "stopped{why}")
        }
    }
}

/// Once signed in, and before a session starts: get this computer access to
/// the repository here if its user tracks it, without asking anyone. A label
/// the session was given goes before the name of the Git remote.
fn connect(label: Option<String>) -> io::Result<()> {
    if fixture_mode()? {
        return Ok(());
    }
    let Ok((root, repository)) = git_setup::checkout() else {
        return Ok(());
    };
    let home = Home::base()?;
    if tracking::decision(&home, &repository)? != tracking::Decision::Tracked {
        return Ok(());
    }
    home.outside(&root)?;
    let name = label.filter(|label| !label.is_empty());
    let name = name.or_else(|| substate_observation::repository_name(&root));
    home.gain_access(repository, name)
}

fn started(home: &Home) -> io::Result<()> {
    let mut out = paint::Lines::new(io::stdout().lock(), paint::wanted());
    let (mode, login) = if home.is_embedded() {
        (
            "Its session stays on this computer.",
            "  substate login   see your sessions on a dashboard\n",
        )
    } else {
        (
            "Your dashboard shows its title, branch, file names and changed line ranges, never code.",
            "",
        )
    };
    writeln!(
        out,
        "Watching this checkout. {mode}\n\n  \
         substate start   in another worktree, to catch overlapping edits\n  \
         substate watch   hear about them\n{login}  \
         substate end     when you finish"
    )?;
    if let Ok((root, _)) = git_setup::checkout()
        && let Some(suggestion) = discovery::suggestion(&root)
    {
        writeln!(out, "\n{suggestion}")?;
    }
    Ok(())
}

/// Run the daemon, which has nowhere to print an error: leave it in the home
/// for `daemon status`.
fn served(home: Home) -> io::Result<()> {
    let left = Home::open(home.path().to_owned())?;
    daemon::run(home).inspect_err(|error| left.failed(error))
}

/// What the daemon and the updater run, never a person: kept out of help.
fn internal(args: &[OsString]) -> Option<io::Result<()>> {
    if let [flag, target @ ..] = args
        && flag == update::AUTO
    {
        return Some(update::auto(target.first().and_then(|t| t.to_str())));
    }
    let [only] = args else { return None };
    Some(match only.to_str()? {
        update::SETTLE => update::settle(),
        "--update-protocol" => writeln!(io::stdout(), "{}", update::PROTOCOL),
        "--serve-local" => (|| {
            rustix::process::setsid()?;
            let home = Home::base()?.embedded();
            let _guard = home.local_guard()?;
            served(home)
        })(),
        "--serve" => (|| {
            rustix::process::setsid()?;
            served(Home::base()?)
        })(),
        _ => return None,
    })
}

fn dispatch() -> io::Result<i32> {
    caller::caller();
    // Pass the original argv through after `run`'s delimiter, including
    // non-UTF-8 paths, flags and empty strings.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(result) = internal(&args) {
        return result.map(|()| 0);
    }
    // Before parsing, so a refused command line's error follows it too.
    paint::choose(cli::color(&args));
    let cli = match <cli::Cli as clap::Parser>::try_parse_from(
        std::iter::once(OsString::from("substate")).chain(args),
    ) {
        Ok(cli) => cli,
        Err(e) => return Ok(refused(&e)),
    };
    let (words, command) = match cli.parsed() {
        cli::Parsed::Help(text) => {
            write!(io::stdout(), "{text}")?;
            return Ok(0);
        }
        cli::Parsed::Words(words, command) => (words, command),
    };
    let words = whole_paths(words)?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // What a session is doing now is never part of the command to run again.
    let (words, says) = match words.as_slice() {
        [
            "start" | "watch",
            ..,
            flag @ ("--doing" | "--needs-you"),
            text,
        ] => {
            let line = Line {
                text: (*text).to_owned(),
                needs_you: *flag == "--needs-you",
            };
            (words[..words.len() - 2].to_vec(), Some(line))
        }
        _ => (words, None),
    };
    if let ["run", flags @ ..] = words.as_slice() {
        let _job = update::job()?;
        return groups::run(flags, &command);
    }
    if let ["watch", "--follow", rest @ ..] = words.as_slice() {
        return follow(rest, says);
    }
    let silent = says.is_none();
    if let Err(e) = run(&words, true, says) {
        if words.first() == Some(&"watch") && listen_again(&e, &words) {
            return Ok(1);
        }
        return Err(e);
    }
    if words.first() == Some(&"start") {
        update::started();
        if let Some(line) = own_session().and_then(|id| same_issue::others(&id)) {
            eprintln!("{}", paint::warning(&line));
        }
    }
    if STOPS.load(Ordering::Relaxed) {
        return Ok(1);
    }
    if ADDED.load(Ordering::Relaxed) {
        return Ok(0);
    }
    if let Some(line) = moved(&words) {
        eprintln!("{}", paint::warning(&line));
    }
    let again = rearm(&roles::again(&words), &gone());
    if again.is_none() {
        remind(&words, silent);
    }
    if let Some(line) = again {
        // Agents act on a wake and forget the listener; say it where they look.
        eprintln!("{line}");
        if without_worktrees(&words, &gone()).is_some()
            && let Some(ask) = titles::ask()
        {
            eprintln!("{ask}");
        }
    }
    Ok(0)
}

/// After `daemon stop`, say how to listen again with `command`, and
/// whether this was that. Not a rearm line: listening again would start the
/// daemon again.
fn listen_again(error: &io::Error, command: &[&str]) -> bool {
    if !listener::stopped(error) {
        return false;
    }
    let line = format!("{error}. Listen again with: substate {}", command.join(" "));
    eprintln!("{}", paint::error(&line));
    true
}

/// `watch --follow`: one watch after another, each wake printed whole as it
/// comes, for a tool that turns printed lines into messages. It ends only on
/// an error, or once every session it waits for ended or was taken over.
fn follow(rest: &[&str], mut says: Option<Line>) -> io::Result<i32> {
    let mut words = vec!["watch"];
    words.extend(rest);
    let mut told_moved = None;
    loop {
        let began = std::time::Instant::now();
        if let Err(e) = run(&words, false, says.take()) {
            let mut again = vec!["watch", "--follow"];
            again.extend(&words[1..]);
            if listen_again(&e, &again) {
                return Ok(1);
            }
            return Err(e);
        }
        let moved = moved(&words);
        if moved.is_some() && moved != told_moved {
            println!("{}", moved.as_deref().unwrap_or_default());
        }
        told_moved = moved;
        io::stdout().flush()?;
        // Listen on for the sessions neither ended nor taken over, and stop
        // once none is left.
        let left = gone().clone();
        if !left.is_empty() {
            let Some(kept) = without_worktrees(&words, &left) else {
                println!("{} This one has stopped.", why(&left));
                return Ok(0);
            };
            words = kept;
            gone().clear();
        }
        // A wait that ends at once, without a wake, is never retried in a spin.
        if began.elapsed() < std::time::Duration::from_secs(1) {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

/// `words` without the worktrees in `gone`: run with them, a watch would take
/// their sessions back or fail. `None` once all of them are.
fn without_worktrees<'a>(words: &[&'a str], gone: &[Gone]) -> Option<Vec<&'a str>> {
    let mut kept = Vec::with_capacity(words.len());
    let mut iter = words.iter();
    while let Some(&word) = iter.next() {
        if word != WORKTREE {
            kept.push(word);
        } else if let Some(&dir) = iter.next()
            && !gone.iter().any(|g| g.dir() == dir)
        {
            kept.extend([WORKTREE, dir]);
        }
    }
    (gone.is_empty() || kept.contains(&WORKTREE)).then_some(kept)
}

/// After a session starts or a watch ends, whether the default branch has
/// moved past this checkout. `watch --now` is for scripts, and says nothing.
fn moved(words: &[&str]) -> Option<String> {
    if !matches!(words.first(), Some(&("start" | "watch"))) || words.contains(&"--now") {
        return None;
    }
    base::moved(&own_session()?)
}

/// What start says when nothing would wake the agent, with how to listen where
/// its tool needs more than a background command.
fn unheard() -> String {
    let how = if identity::in_opencode() {
        "Run substate watch with the shell tool's background option set to true, not with &, and leave it running when you finish: OpenCode starts a new turn when it ends."
    } else {
        "Run substate watch in the background."
    };
    format!("Nothing is listening for this session. {how}")
}

/// The session of this checkout.
fn own_session() -> Option<String> {
    Some(identity::default_session().ok()?.0)
}

/// Tell an agent that what it last said it is doing is old, on a command it
/// runs anyway, unless that command said it anew. A watch asks for the next
/// line itself. Start also says when nothing would wake the agent. The command
/// is done: whatever goes wrong here is left unsaid.
fn remind(words: &[&str], silent: bool) {
    const ACT: [&str; 12] = [
        "start", "watch", "unwatch", "set", "read", "keys", "tell", "rule", "prompt", "comment",
        "comments", "fails",
    ];
    let starts = words.first() == Some(&"start");
    let acts = words.first().is_some_and(|command| ACT.contains(command));
    if !starts && !(silent && acts) {
        return;
    }
    let status = || listener::prompt_status(&Home::select(false).ok()?, &own_session()?).ok()?;
    let Some(status) = status() else { return };
    if let Some(line) = status.old_line.filter(|_| silent) {
        eprintln!("{}", paint::warning(&titles::old(&line)));
    }
    if starts && status.listening == Some(false) {
        eprintln!("{}", paint::warning(&unheard()));
    }
}

/// Said to whoever still names a session, as every command once took one.
const NO_NAMES: &str = "Sessions no longer have names, so there is no --session: run the command in the session's worktree. To listen for several, name each: substate watch --worktree PATH --worktree PATH";

/// A command line clap refused, or its help or version, as clap says it:
/// painted where a terminal reads it.
fn refused(e: &clap::Error) -> i32 {
    use clap::error::ErrorKind;
    let shown = e.render();
    if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        print!("{}", paint::help(&shown));
        return 0;
    }
    let named = e.get(clap::error::ContextKind::InvalidArg).is_some_and(
        |flag| matches!(flag, clap::error::ContextValue::String(flag) if flag == "--session"),
    );
    if named {
        eprintln!("{}", paint::error(NO_NAMES));
        return e.exit_code();
    }
    eprint!("{}", paint::clap(&shown, paint::wanted_on_stderr()));
    e.exit_code()
}

/// What a watch that just exited says last: the same command, to run again
/// in the background. `watch --now` and `watch-file` don't listen.
fn rearm(words: &[&str], gone: &[Gone]) -> Option<String> {
    let ["watch", rest @ ..] = words else {
        return None;
    };
    if rest.first() == Some(&"--now") {
        return None;
    }
    if let ["--role", role, "--release", session @ ..] = rest {
        let plain = [&["watch", "--role", role], session].concat().join(" ");
        return Some(format!(
            "To take the role's work again, listen in the background: substate {plain}"
        ));
    }
    // A key's watch ends with its wake, so naming it again is a choice.
    let rest = rest.strip_prefix(&["--once"]).unwrap_or(rest);
    let named = rest.iter().take_while(|w| !w.starts_with("--")).count();
    if named > 0 {
        let plain = [&["watch"], &rest[named..]].concat();
        // Nothing to hear of a key either, for a session that is gone.
        if without_worktrees(&plain, gone).is_none() {
            return Some(rearm_without(&plain, gone));
        }
        let line = rearm_without(&plain, gone);
        return Some(format!(
            "{line}\nThe wake ended the watch of each key it names. To hear the next change too, name the key again."
        ));
    }
    Some(rearm_without(words, gone))
}

/// The rearm line, leaving out worktrees in `gone`. With none left, say so.
fn rearm_without(words: &[&str], gone: &[Gone]) -> String {
    match without_worktrees(words, gone) {
        Some(kept) => format!(
            "This watch has ended. Act on it, then rearm it in the background: substate {}",
            kept.iter()
                .map(|word| pasted(word))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        None => format!("{} Don't rearm this one.", why(gone)),
    }
}

/// A word as a shell reads it back: a worktree's path may hold a space.
fn pasted(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./:@+,=".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.into();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

fn main() -> ExitCode {
    match dispatch() {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(e) => {
            eprintln!("{}", paint::error(&e.to_string()));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_listening_watch_names_itself_to_rearm() {
        let words = ["watch", "--role", "fixer"];
        let line = super::rearm(&words, &[]).unwrap();
        assert!(line.ends_with("substate watch --role fixer"));
    }

    #[test]
    fn a_listener_says_why_it_waits_no_more() {
        use super::Gone::{Ended, Quiet, Taken};
        let gone = [Quiet("a".into()), Ended("b".into()), Taken("c".into())];
        assert_eq!(
            super::why(&gone),
            "A newer listener now waits for c. Ended: b. \
             Nothing happened for 14 days, so Substate stopped listening for a."
        );
    }

    #[test]
    fn a_path_to_rearm_is_one_word_of_a_shell() {
        let words = [
            "watch",
            "--worktree",
            "/tmp/my app",
            "--worktree",
            "/tmp/b's",
        ];
        let line = super::rearm(&words, &[]).unwrap();
        let end = r"substate watch --worktree '/tmp/my app' --worktree '/tmp/b'\''s'";
        assert!(line.ends_with(end), "{line}");
    }

    #[test]
    fn work_handed_back_is_not_handed_back_again() {
        let words = ["watch", "--role", "fixer", "--release"];
        let line = super::rearm(&words, &[]).unwrap();
        assert!(!line.contains("Act on it"), "{line}");
        assert!(line.ends_with("substate watch --role fixer"));
    }

    #[test]
    fn a_read_has_nothing_to_rearm() {
        assert!(super::rearm(&["watch", "--now"], &[]).is_none());
        assert!(super::rearm(&["watch-file", "src/a.rs", "--json"], &[]).is_none());
    }

    #[test]
    fn a_named_key_is_left_out_of_what_to_rearm() {
        for named in [&["deploy/web", "ci/*"][..], &["--once", "deploy/web"]] {
            let words = [&["watch"], named].concat();
            let line = super::rearm(&words, &[]).unwrap();
            assert!(line.contains("substate watch\n"), "{line}");
            assert!(line.ends_with("name the key again."), "{line}");
        }
    }

    const BOTH: [&str; 5] = ["watch", "--worktree", "a", "--worktree", "b"];

    #[test]
    fn a_watch_a_newer_listener_took_over_rearms_only_what_it_kept() {
        use super::Gone::{Ended, Taken};
        for (words, gone, kept) in [
            (&BOTH[..], &[Ended("a".into())][..], " --worktree b"),
            (&BOTH, &[Taken("a".into())], " --worktree b"),
            (&["watch"], &[], ""),
        ] {
            let line = super::rearm_without(words, gone);
            let expected = format!("in the background: substate watch{kept}");
            assert!(line.ends_with(&expected), "{line}");
        }
    }

    #[test]
    fn a_watch_with_nothing_left_says_who_waits_now() {
        use super::Gone::{Ended, Taken};
        let taken = || Taken("b".into());
        for (gone, expected) in [
            (
                [Ended("a".into()), taken()],
                "A newer listener now waits for b. Ended: a. Don't rearm this one.",
            ),
            (
                [Taken("a".into()), taken()],
                "A newer listener now waits for a, b. Don't rearm this one.",
            ),
        ] {
            assert_eq!(super::rearm_without(&BOTH, &gone), expected);
        }
    }

    #[test]
    fn a_watch_of_the_checkouts_session_ends_once_that_is_taken() {
        let line = super::rearm_without(&["watch"], &[super::Gone::Taken("a".into())]);
        assert!(line.starts_with("A newer listener"), "{line}");
    }
}
