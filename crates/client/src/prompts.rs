//! What a person has an agent be: the original prompt of each role, as
//! Markdown in `prompts/`. A repository's own version is its key
//! `prompts/NAME`. The dashboard shows the same words from
//! `web/prompts.js`, which [`javascript`] writes.
use std::fmt::Write;

/// The roles with a prompt of their own, by the name of their key.
pub const NAMES: [&str; 6] = [
    "coordinator",
    "code-review",
    "ui-review",
    "fixer",
    "tech-lead",
    "your-own",
];

/// The original prompt of a role, if it has one.
#[must_use]
pub fn original(name: &str) -> Option<String> {
    let text = match name {
        "coordinator" => include_str!("prompts/coordinator.md").into(),
        "code-review" => review(
            "code",
            "code reviewer",
            "Read all its changes, and run the tests they touch.",
        ),
        "ui-review" => review(
            "ui",
            "UI reviewer",
            "Open the pages it changes, at phone and desktop widths.",
        ),
        "fixer" => include_str!("prompts/fixer.md").into(),
        "tech-lead" => include_str!("prompts/tech-lead.md").into(),
        "your-own" => include_str!("prompts/your-own.md").into(),
        _ => return None,
    };
    Some(text)
}

fn review(kind: &str, reviewer: &str, look: &str) -> String {
    include_str!("prompts/review.md")
        .replace("{kind}", kind)
        .replace("{reviewer}", reviewer)
        .replace("{look}", look)
}

/// The prompt of a role a repository defined itself, until it has a version of its own.
#[must_use]
pub fn plain(name: &str) -> String {
    include_str!("prompts/plain.md").replace("{name}", name)
}

/// The dashboard's copy of the prompts.
#[must_use]
pub fn javascript() -> String {
    let mut out = String::from(
        "// Generated from substate/crates/client/src/prompts by bazel run //substate:prompts_write.\n// Change a prompt there, never here.\nexport const prompts = {\n",
    );
    // Roles only says what to tell an agent for one of your own.
    for name in NAMES.iter().filter(|name| **name != "your-own") {
        let text = original(name).unwrap_or_default();
        let text = serde_json::Value::from(text.trim_end());
        let _ = writeln!(out, "  {name:?}: {text},");
    }
    out.push_str("};\n// The keys the server defines them on, where {main} is the default branch.\nexport const definitions = {\n");
    for name in NAMES {
        if let Some(when) = substate_protocol::roles::built_in(name, "{main}") {
            let _ = writeln!(out, "  {name:?}: {},", serde_json::json!(when));
        }
    }
    let text = serde_json::Value::from(plain("{name}").trim_end());
    let _ = write!(
        out,
        "}};\nexport const plainPrompt = name => {text}.replace('{{name}}', name);\n"
    );
    out
}

#[test]
fn every_role_named_has_a_prompt_with_nothing_left_to_fill_in() {
    for name in NAMES {
        let text = original(name).expect(name);
        let left = ["{kind}", "{reviewer}", "{look}"];
        assert!(!left.iter().any(|gap| text.contains(gap)), "{text}");
    }
}
