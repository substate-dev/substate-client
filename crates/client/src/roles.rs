//! A role is a key in the store: `substate set substate/roles/NAME` defines
//! it and `substate watch --role` waits for its work. Instructions stay with
//! the agent.
use crate::{Home, live::Line, registration};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use substate_client::prompts;
use substate_client::remote::{EventStream, Remote};
use substate_protocol::{
    SessionId,
    roles::{Action, Reply},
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
    request(&remote, &id, name, Action::Release)?;
    registration::say(&Home::private()?, session, &id, line)?;
    writeln!(io::stdout(), "released {name}")
}

fn request(remote: &Remote, id: &SessionId, name: &str, action: Action) -> io::Result<Reply> {
    remote
        .routing(
            id,
            Operation::Role {
                name: name.into(),
                action,
            },
        )
        .map_err(io::Error::other)?
        .role
        .ok_or_else(|| io::Error::other("missing role reply"))
}

fn connect(name: &str, action: &Action, session: &str) -> io::Result<(Remote, SessionId)> {
    action.validate(name).map_err(io::Error::other)?;
    registration::connect(session, "roles")
}

/// Print this session's work for the role and exit, waiting until it has
/// some. The server wakes it when the role's key changes. Nothing asks on a clock.
pub(super) fn watch(name: &str, session: &str, line: Option<Line>) -> io::Result<()> {
    let (remote, id) = connect(name, &Action::Watch, session)?;
    registration::say(&Home::private()?, session, &id, line)?;
    // Listen before asking, so work that appears in between still wakes it.
    let (mut reader, writer) = UnixStream::pair()?;
    let _stream = remote.subscribe(vec![id.clone()], writer, |_| ())?;
    loop {
        if let Some(work) = request(&remote, &id, name, Action::Watch)?.assignment {
            let e = work.evidence;
            return writeln!(
                io::stdout(),
                "{}",
                serde_json::json!({"role":name,"key":e.key,"value":e.value,"commit":e.commit})
            );
        }
        let mut byte = [0];
        match reader.read(&mut byte)? {
            0 => return Err(io::Error::other(LOST)),
            _ if byte[0] == EventStream::RESCAN => return Err(io::Error::other(STALE)),
            _ => {}
        }
    }
}

const LOST: &str = "lost the connection to Substate; run substate watch --role again";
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
    fn a_name_that_is_no_role_says_which_are() {
        let refused = told("reviewer", "", "").unwrap_err().to_string();
        assert!(refused.contains("code-review"), "{refused}");
    }
}
