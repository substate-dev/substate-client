//! Whether the user wants Substate in this repository. An agent asks once;
//! the answer stays in the Substate home, shared by every worktree of the
//! repository, until the user changes it.
use crate::runtime::Home;
use crate::{identity, paint};
use std::fs;
use std::io::{self, BufRead, ErrorKind, IsTerminal, Write};
use std::path::PathBuf;
use substate_client::remote::Remote;
use substate_protocol::RepositoryId;

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Tracked,
    Ignored,
    Undecided,
}

const TRACKED: &str = "tracked";
const IGNORED: &str = "ignored";

/// What a yes means. SKILL.md, setup.txt and the docs hold copies, which
/// `//substate:start_check` compares with this one.
macro_rules! question {
    () => {
        "Track this repository with Substate? Any team you're in sees its sessions, branches and file names."
    };
}

pub const UNDECIDED: &str = concat!(
    "Substate doesn't track this repository yet. Ask the user, in these words:\n",
    question!(),
    "\nIf yes, run substate track, then this again. If no, run substate ignore and don't mention \
     Substate here unless the user does."
);
pub const IGNORING: &str =
    "The user chose not to track this repository. Run substate track only if they ask for it.";

fn path(home: &Home, repository: &RepositoryId) -> PathBuf {
    home.path()
        .join(substate_client::remote::TRACKING)
        .join(&repository.0)
}

pub fn decision(home: &Home, repository: &RepositoryId) -> io::Result<Decision> {
    match fs::read_to_string(path(home, repository)) {
        Ok(text) if text.trim_end() == TRACKED => Ok(Decision::Tracked),
        Ok(text) if text.trim_end() == IGNORED => Ok(Decision::Ignored),
        Ok(_) => Err(io::Error::other("unreadable tracking decision")),
        // A repository set up before Substate asked was chosen then.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(if home.set_up(repository)? {
            Decision::Tracked
        } else {
            Decision::Undecided
        }),
        Err(e) => Err(e),
    }
}

fn record(home: &Home, repository: &RepositoryId, word: &str) -> io::Result<()> {
    let file = path(home, repository);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(file, format!("{word}\n"))
}

fn current() -> io::Result<(Home, RepositoryId)> {
    let (_, repository) = substate_observation::discover(std::env::current_dir()?)
        .map_err(|_| io::Error::other("run this inside a Git repository"))?;
    Ok((Home::base()?, repository))
}

/// `substate track`: the user wants Substate in this repository.
pub fn track() -> io::Result<()> {
    let (home, repository) = current()?;
    record(&home, &repository, TRACKED)?;
    // One deleted from the workspace comes back only by this.
    for home in home.serving(&repository)? {
        home.renounce()?;
    }
    writeln!(
        paint::Lines::new(io::stdout().lock(), paint::wanted()),
        "Tracking this repository.\n  substate start   begin a session in this checkout"
    )?;
    offer(&home)
}

/// Offer the line that has every session use Substate, once: a no holds in
/// every repository.
fn offer(home: &Home) -> io::Result<()> {
    let marker = home.path().join(substate_client::remote::OFFERED);
    // Tracking worked, whatever can be read of the user's instructions.
    let files = crate::skills::unmentioned().unwrap_or_default();
    if files.is_empty() || marker.try_exists()? {
        return Ok(());
    }
    let files: Vec<_> = files.iter().map(|f| f.display().to_string()).collect();
    let files = files.join(" and ");
    let ask = if io::stdin().is_terminal() && identity::agent().is_none() {
        format!(
            "Agents often skip Substate unless their instructions mention it. To have them use \
             it in all your repositories, add this line to {files}:"
        )
    } else {
        format!(
            "Without this line, some agents never use Substate and don't say so. Tell the user \
             that, and ask whether to add it to {files}. It covers all their repositories, and \
             new ones still ask before they are tracked. Add it only if they say yes:"
        )
    };
    writeln!(io::stdout(), "\n{ask}\n\n{}", crate::skills::LINE)?;
    // Only once it was said.
    fs::write(marker, "")
}

/// `substate ignore`: the user doesn't want Substate here, for now. What
/// runs here stops, and what this computer shared of its sessions goes.
pub fn ignore() -> io::Result<()> {
    let (home, repository) = current()?;
    // First, so that nothing starts the daemon again.
    record(&home, &repository, IGNORED)?;
    for home in home.serving(&repository)? {
        home.retire()?;
        if substate_client::remote::require_machine(home.path()).is_err() {
            continue;
        }
        if let Err(e) = Remote::open(home.path()).and_then(|remote| remote.forget())
            && !home.renounce()?
        {
            return Err(io::Error::other(format!(
                "Ignoring this repository, and nothing more is sent. What its sessions shared \
                 is still there: {e}. Run substate ignore again to remove it."
            )));
        }
    }
    writeln!(
        io::stdout(),
        "Ignoring this repository. Its sessions on this computer ended, and a team no longer sees \
         them. Run substate track to start tracking it."
    )
}

/// Before a session starts: a person at a terminal answers here, and an agent
/// is told to ask, at a terminal of its own too.
pub fn ask() -> io::Result<()> {
    // Outside a Git repository, start reports its own error.
    let Ok((home, repository)) = current() else {
        return Ok(());
    };
    let mut input = io::stdin().lock();
    if decision(&home, &repository)? != Decision::Undecided
        || !input.is_terminal()
        || identity::agent().is_some()
    {
        return check();
    }
    write!(io::stdout(), "{} [y/n] ", paint::question(question!()))?;
    io::stdout().flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => record(&home, &repository, TRACKED),
        "n" | "no" => {
            record(&home, &repository, IGNORED)?;
            Err(io::Error::other(
                "Ignoring this repository. Run substate track to change that.",
            ))
        }
        _ => Err(io::Error::other(
            "Nothing was shared or started. Run substate start again and answer y or n.",
        )),
    }
}

/// Whether the user ignores the repository a command runs in, if it is one.
pub fn ignored() -> io::Result<bool> {
    let Ok((home, repository)) = current() else {
        return Ok(false);
    };
    Ok(decision(&home, &repository)? == Decision::Ignored)
}

/// Before a session starts: only in a repository the user chose to track.
/// Outside a Git repository, start reports its own error.
pub fn check() -> io::Result<()> {
    let Ok((home, repository)) = current() else {
        return Ok(());
    };
    match decision(&home, &repository)? {
        Decision::Tracked => Ok(()),
        Decision::Ignored => Err(io::Error::other(IGNORING)),
        Decision::Undecided => Err(io::Error::other(UNDECIDED)),
    }
}
