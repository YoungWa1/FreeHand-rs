//! `skills`: what is installed and what it does.
//!
//! Ported from `cli.cmd_skills`, which leans on `session.skills` / `session.skill_dirs` /
//! `session.front_matter` / `session.trust`. The output is an L2 string contract: `name`, two spaces, the
//! first 100 characters of the description, then the path indented four spaces. A skill directory is one holding a
//! `SKILL.md` whose opening `---` block names itself; a later directory (the project's) replaces an earlier one
//! (the person's), but keeps the earlier one's position.
//!
//! The shared implementation lives in `freehand_session::skills` (moved there for the web/ACP `<context>` block,
//! F87/F111); this module keeps the CLI command and re-exports the helpers its tests and callers use.

pub use freehand_session::skills::{front_matter, git_root, skill_dirs, skills, trust};

const LISTED_CHARS: usize = freehand_session::skills::LISTED_CHARS_EXPORT;

fn first_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// `session.load_settings`: the settings, or `{}` when the file cannot be used. A local copy of the workbench reader
/// (same rule, without the compaction validation `freehand_session::settings` adds) keeps `skills` independent of
/// the `workbench` feature.
fn load_settings(home: &std::path::Path) -> serde_json::Map<String, serde_json::Value> {
    let path = home.join("config.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return serde_json::Map::new();
    };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    }
}

/// `cmd_skills` (`cli.cmd_skills`). Exit code is always 0: a folder with no skills is an answer, not a failure.
pub fn run() -> Result<i32, String> {
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    let settings = load_settings(&freehand_session::home());
    let trusted = trust(&settings, &cwd) == Some(true);
    let found = skills(&cwd, trusted);
    for skill in &found {
        println!(
            "{}  {}\n    {}",
            skill.name,
            first_chars(&skill.description, LISTED_CHARS),
            skill.path.display()
        );
    }
    if found.is_empty() {
        println!("No skills. A skill is a directory with a SKILL.md that opens with `name:` and `description:`, in:");
        for dir in skill_dirs(&cwd, trusted) {
            println!("  {}", dir.display());
        }
    }
    if !trusted {
        println!("This folder is not trusted, so its own skills are left out.");
    }
    Ok(0)
}

// ----------------------------------------------------------------------------------------------------------------------
// `session.skills` and the three helpers it stands on

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use freehand_session::skills::{collapse, DESCRIPTION_CHARS};

    static NEXT_TEMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[test]
    fn front_matter_reads_only_the_opening_block() {
        let meta = front_matter("---\nname: review\ndescription: >\n  a careful\n  read\n---\nname: body");
        assert_eq!(meta.get("name").map(String::as_str), Some("review"));
        assert_eq!(meta.get("description").map(String::as_str), Some("a careful read"));
        assert!(front_matter("name: no block").is_empty());
        assert_eq!(
            front_matter("---\nname: \"quoted\"\n---\n")
                .get("name")
                .map(String::as_str),
            Some("quoted")
        );
    }

    #[test]
    fn disable_model_invocation_accepts_yes_and_case() {
        let root = std::env::temp_dir().join(format!(
            "freehand-skills-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let skills_dir = root.join(".freehand").join("skills");
        for (name, value) in [
            ("plain", None),
            ("true", Some("true")),
            ("yes", Some("YES")),
            ("one", Some("1")),
            ("no", Some("no")),
        ] {
            let dir = skills_dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let flag = value
                .map(|value| {
                    format!(
                        "disable-model-invocation: {value}
"
                    )
                })
                .unwrap_or_default();
            std::fs::write(
                dir.join("SKILL.md"),
                format!(
                    "---
name: {name}
description: test
{flag}---
"
                ),
            )
            .unwrap();
        }
        let found = skills(&root, true);
        let by_name: HashMap<&str, bool> = found
            .iter()
            .map(|skill| (skill.name.as_str(), skill.model_invocation))
            .collect();
        assert_eq!(by_name.get("plain"), Some(&true));
        assert_eq!(by_name.get("true"), Some(&false));
        assert_eq!(by_name.get("yes"), Some(&false));
        assert_eq!(by_name.get("one"), Some(&false));
        assert_eq!(by_name.get("no"), Some(&true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_listing_uses_the_first_hundred_characters_of_the_collapsed_description() {
        let long = "x".repeat(300);
        assert_eq!(
            first_chars(&collapse(&long, DESCRIPTION_CHARS), LISTED_CHARS)
                .chars()
                .count(),
            100
        );
        assert_eq!(collapse("  a \n b\tc ", DESCRIPTION_CHARS), "a b c");
    }
}
