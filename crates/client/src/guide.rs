//! What the agent guide leaves out: a topic each, as Markdown in `guide/`.
//! `SKILL.md` says when to read which. They ship in the binary, so they
//! always match it, and no one else can edit them, unlike a role's prompt.
use std::io;

/// Every topic, by the name `substate guide` takes, with what it covers.
const TOPICS: [(&str, &str, &str); 10] = [
    (
        "overlaps",
        "Who goes first, and what to do meanwhile",
        include_str!("guide/overlaps.md"),
    ),
    (
        "builds",
        "Rely on or wait for a build, test or deploy",
        include_str!("guide/builds.md"),
    ),
    (
        "keys",
        "Read, set and watch keys",
        include_str!("guide/keys.md"),
    ),
    (
        "comments",
        "Read, write and settle comments on code",
        include_str!("guide/comments.md"),
    ),
    (
        "fails",
        "Find out whose a failing test is",
        include_str!("guide/fails.md"),
    ),
    (
        "start",
        "Titles, issues, shared checkouts and cloud containers",
        include_str!("guide/start.md"),
    ),
    (
        "roles",
        "Serve a role, or ask the tech lead",
        include_str!("guide/roles.md"),
    ),
    (
        "dashboard",
        "Suggest dashboard reports",
        include_str!("guide/dashboard.md"),
    ),
    (
        "hints",
        "Edit what wakes tell an agent",
        include_str!("guide/hints.md"),
    ),
    (
        "mcp",
        "Read, set and watch keys over MCP",
        include_str!("guide/mcp.md"),
    ),
];

/// Print a topic, or without one what there is.
///
/// # Errors
/// There is no such topic.
pub fn run(words: &[&str]) -> io::Result<()> {
    let [name] = words else {
        print!("{}", list());
        return Ok(());
    };
    let Some((_, _, text)) = TOPICS.iter().find(|(topic, ..)| topic == name) else {
        return Err(io::Error::other(format!(
            "There is no topic {name:?}. The topics are:\n{}",
            list().trim_end()
        )));
    };
    print!("{text}");
    Ok(())
}

fn list() -> String {
    TOPICS
        .iter()
        .map(|(name, covers, _)| format!("{name:<10} {covers}\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::TOPICS;

    const SKILL: &str = include_str!("../SKILL.md");

    /// The topics the agent guide's table sends an agent to.
    fn sent() -> Vec<&'static str> {
        let table = SKILL.split("| --- | --- |\n").nth(1).unwrap();
        let rows = table.lines().take_while(|line| line.starts_with('|'));
        rows.filter_map(|row| row.rsplit('|').nth(1))
            .flat_map(|cell| cell.split('`').skip(1).step_by(2))
            .collect()
    }

    #[test]
    fn the_agent_guide_names_every_topic_and_no_other() {
        let mut sent = sent();
        let mut topics: Vec<_> = TOPICS.iter().map(|(name, ..)| *name).collect();
        sent.sort_unstable();
        topics.sort_unstable();
        assert_eq!(sent, topics);
    }

    #[test]
    fn a_topic_sends_no_one_to_a_topic_there_is_not() {
        for (name, _, text) in TOPICS {
            for rest in text.split("`substate guide ").skip(1) {
                let to = rest.split('`').next().unwrap();
                assert!(
                    TOPICS.iter().any(|(topic, ..)| *topic == to),
                    "{name}: {to}"
                );
            }
        }
    }
}
