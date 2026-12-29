//! A role is a key in the store: `substate set substate/roles/NAME` defines
//! it and `substate watch --role` waits for its work. Instructions stay with
//! the agent.
use crate::{Home, live::Line, readable, registration, tended};
use rustix::process::{Pid, getppid};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use substate_client::prompts;
use substate_client::remote::{DOWN, EventStream, Remote};
use substate_protocol::{
    SessionId,
    roles::{Action, Evidence, Reply},
    routing::Operation,
};

/// Print the prompt an agent follows to be this role: the repository's own
/// version, else the original, else what any role it defined takes.
pub(super) fn prompt(name: &str, session: &str) -> io::Result<()> {
    let (remote, id) = connect(name, &Action::Watch, session)?;
    let text = chosen(name, |under| {
        let key = remote.status(&id, &format!("{under}/{name}"));
        Ok(key
            .map_err(io::Error::other)?
            .and_then(|key| key.value)
            .unwrap_or_default())
    })?;
    writeln!(io::stdout(), "{}", text.trim_end())
}

/// `held` is what the key for this role holds under a prefix.
fn chosen(name: &str, held: impl Fn(&str) -> io::Result<Value>) -> io::Result<String> {
    if let Some(own) = held("prompts")?.as_str()
        && !own.trim().is_empty()
    {
        return Ok(shown(own));
    }
    if let Some(text) = prompts::original(name) {
        return Ok(text);
    }
    if held("substate/roles")?.is_null() {
        return Err(io::Error::other(unknown(name)));
    }
    Ok(prompts::plain(name))
}

/// Someone else wrote it, so nothing in it may drive a terminal.
fn shown(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect()
}

fn unknown(name: &str) -> String {
    format!(
        "no role {name} here. The roles with a prompt: {}. substate keys 'substate/roles/*' lists this repository's own",
        prompts::NAMES.join(", ")
    )
}

/// Hand back the work this session holds for the role, and say what it
/// does next.
pub(super) fn release(name: &str, session: &str, line: Option<Line>) -> io::Result<()> {
    let (remote, id) = connect(name, &Action::Release, session)?;
    ask(&remote, &id, name, Action::Release)
        .map_err(|error| refused(error, name, &Action::Release))?;
    registration::say(&Home::private()?, session, &id, line)?;
    writeln!(io::stdout(), "released {name}")
}

fn ask(remote: &Remote, id: &SessionId, name: &str, action: Action) -> Result<Reply, &'static str> {
    let name = name.into();
    remote
        .routing(id, Operation::Role { name, action })?
        .role
        .ok_or("missing role reply")
}

fn refused(error: &str, name: &str, action: &Action) -> io::Error {
    io::Error::other(why(error, name, action))
}

/// The service refuses a role's request without a reason: say what it can be.
fn why(error: &str, name: &str, action: &Action) -> String {
    if error != substate_client::remote::CONFLICT {
        return error.into();
    }
    match action {
        Action::Release => {
            format!("nothing to hand back: this session holds no work for the role {name}")
        }
        Action::Watch => format!(
            "can't listen: this session has ended, or no role {name} is defined here. \
             substate keys 'substate/roles/*' lists them"
        ),
    }
}

fn connect(name: &str, action: &Action, session: &str) -> io::Result<(Remote, SessionId)> {
    action.validate(name).map_err(io::Error::other)?;
    registration::connect(session, "roles")
}

/// The work a watch printed, as `--told` names it to the next: its key, and
/// the change that made it work.
static TOLD: OnceLock<String> = OnceLock::new();

fn named(work: &Evidence) -> String {
    format!("{}@{}", work.key, work.position)
}

/// The words of a role's watch to run again. What it printed is told, so the
/// next waits for news. A watch without it still prints what the session holds.
pub(super) fn again<'a>(words: &[&'a str]) -> Vec<&'a str> {
    after(words, TOLD.get().map(String::as_str))
}

fn after<'a>(words: &[&'a str], told: Option<&'a str>) -> Vec<&'a str> {
    match (words, told) {
        (["watch", "--role", name] | ["watch", "--role", name, "--told", _], Some(told)) => {
            vec!["watch", "--role", name, "--told", told]
        }
        _ => words.to_vec(),
    }
}

/// Print this session's work for the role and exit, waiting until it has
/// some it was not `told` of. The server wakes it when the role's key changes. Nothing asks on a clock.
/// It outlives a lost connection, as when the computer sleeps: the service
/// keeps an offline session's place.
pub(super) fn watch(
    name: &str,
    told: Option<&str>,
    session: &str,
    line: Option<Line>,
) -> io::Result<()> {
    let caller = getppid();
    let (remote, id) = connect(name, &Action::Watch, session)?;
    registration::say(&Home::private()?, session, &id, line)?;
    let mut drops = 0;
    let e = loop {
        if let Some(work) = listen(&remote, &id, name, told, caller, &mut drops)? {
            break work;
        }
        std::thread::sleep(EventStream::delay(drops));
        tended(caller)?;
        drops += 1;
    };
    TOLD.get_or_init(|| named(&e));
    writeln!(
        io::stdout(),
        "{}",
        serde_json::json!({"role":name,"key":e.key,"value":e.value,"commit":e.commit})
    )
}

/// Wait on one connection for work. None means the connection dropped.
fn listen(
    remote: &Remote,
    id: &SessionId,
    name: &str,
    told: Option<&str>,
    caller: Option<Pid>,
    drops: &mut u32,
) -> io::Result<Option<Evidence>> {
    // Listen before asking, so work that appears in between still wakes it.
    let (mut reader, writer) = UnixStream::pair()?;
    let _stream = remote.subscribe(vec![id.clone()], writer, |_| ())?;
    loop {
        let work = match ask(remote, id, name, Action::Watch) {
            Err(DOWN) => return Ok(None),
            reply => reply.map_err(|error| refused(error, name, &Action::Watch))?,
        };
        if let Some(work) = work.assignment
            && told != Some(named(&work.evidence).as_str())
        {
            return Ok(Some(work.evidence));
        }
        readable(&reader, caller)?;
        let mut byte = [0];
        match reader.read(&mut byte)? {
            0 => return Ok(None),
            _ if byte[0] == EventStream::RESCAN => return Err(io::Error::other(STALE)),
            _ => *drops = 0,
        }
    }
}

const STALE: &str = "this session has ended; run substate start, then substate watch --role again";

#[cfg(test)]
mod tests {
    use super::*;

    /// The prompt of `name` where the repository holds only this key.
    fn told(name: &str, key: &str, value: &str) -> io::Result<String> {
        chosen(name, |under| {
            Ok(if format!("{under}/{name}") == key {
                value.into()
            } else {
                Value::Null
            })
        })
    }

    #[test]
    fn a_repositorys_own_prompt_comes_first() {
        assert_eq!(
            told("fixer", "prompts/fixer", "Fix it.\u{1b}[2J").unwrap(),
            "Fix it.[2J"
        );
    }

    #[test]
    fn a_role_without_its_own_prompt_has_the_original() {
        for value in ["", " \n"] {
            let text = told("fixer", "prompts/fixer", value).unwrap();
            assert_eq!(Some(text), prompts::original("fixer"));
        }
    }

    #[test]
    fn a_role_the_repository_defined_is_listened_for() {
        let text = told("tester", "substate/roles/tester", "defined").unwrap();
        assert!(text.contains("role tester here"), "{text}");
    }

    #[test]
    fn a_role_is_listened_for_again_with_what_it_was_told_last() {
        for words in ["watch --role fixer", "watch --role fixer --told ci/a@1"] {
            let words: Vec<&str> = words.split(' ').collect();
            let again = after(&words, Some("ci/b@2")).join(" ");
            assert_eq!(again, "watch --role fixer --told ci/b@2");
        }
    }

    #[test]
    fn a_refused_role_request_says_nothing_of_key_versions() {
        let refused = |action| why(substate_client::remote::CONFLICT, "fixer", &action);
        assert!(refused(Action::Release).contains("holds no work for the role fixer"));
        assert!(refused(Action::Watch).contains("no role fixer is defined"));
        assert_eq!(why("offline", "fixer", &Action::Watch), "offline");
    }

    #[test]
    fn a_name_that_is_no_role_says_which_are() {
        let refused = told("reviewer", "", "").unwrap_err().to_string();
        assert!(refused.contains("code-review"), "{refused}");
    }
}
