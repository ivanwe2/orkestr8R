//! Keeps `ork guide`, the skill and docs/cli.md in step with the commands: a command that isn't
//! documented, or documented under another name, fails here.

use std::path::PathBuf;

use orkestr8r::agents::RULES;
use orkestr8r::cli::{self, commands::guide::GUIDE, exit};
use orkestr8r::env::Env;

use crate::support::cli::run_cli;

fn repo_file(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn command_names() -> Vec<String> {
    cli::command()
        .get_subcommands()
        // hidden ones (`__work`) are for ork itself, not people or agents
        .filter(|c| !c.is_hide_set())
        .map(|c| c.get_name().to_string())
        .collect()
}

#[test]
fn every_command_is_in_the_guide_and_in_docs_cli_md() {
    let cli_md = repo_file("docs/cli.md");
    let names = command_names();
    assert!(names.len() >= 12, "{names:?}");

    for name in &names {
        let mention = format!("ork {name}");
        assert!(
            GUIDE.contains(&mention),
            "the guide doesn't mention `{mention}`"
        );
        assert!(
            cli_md.contains(&mention),
            "docs/cli.md doesn't mention `{mention}`"
        );
    }
}

/// `ork --help` lists the commands in groups: a new one has to be put into one, and into one only.
#[tokio::test]
async fn the_help_has_every_command_once() {
    let grouped = cli::GROUPS.iter().flat_map(|(_, names)| names.iter());
    let mut grouped: Vec<String> = grouped.map(|name| name.to_string()).collect();
    let mut names = command_names();
    grouped.sort();
    names.sort();
    assert_eq!(grouped, names);

    let help = async |args: &[&str]| run_cli(args, &std::env::temp_dir(), Env::default()).await;
    let out = help(&["--help"]).await;
    assert_eq!(out.code, exit::OK);
    let first = "Start here:\n  init     Set ork up";
    assert!(out.stdout.contains(first), "{}", out.stdout);
    assert!(
        out.stdout.contains("\nA job:\n  jobs     Every job"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("--version"), "{}", out.stdout);
    // Without a command it's the same list; a command's own help is clap's.
    assert_eq!(
        help(&[]).await.stderr.trim(),
        help(&["-h"]).await.stdout.trim()
    );
    let run = help(&["run", "--help"]).await.stdout;
    assert!(
        run.contains("--max-total-tokens") && !run.contains("Start here"),
        "{run}"
    );
}

#[test]
fn the_v0_1_commands_are_all_there() {
    let names = command_names();
    for name in [
        "init", "doctor", "models", "ask", "run", "jobs", "status", "diff", "logs", "apply",
        "discard", "guide",
    ] {
        assert!(names.iter().any(|n| n == name), "no `ork {name}` command");
    }
}

#[test]
fn the_skill_points_to_ork_guide() {
    let skill = repo_file("skills/orkestr8r/SKILL.md");

    assert!(
        skill.starts_with("---\nname: orkestr8r\ndescription: "),
        "{skill}"
    );
    assert!(skill.contains("delegate") || skill.contains("Delegate"));
    assert!(skill.contains("ork guide"));
}

#[test]
fn the_guide_covers_the_v0_7_plan_features() {
    for needle in [
        "ork plan draft",
        "auto_retries",
        "ork plan merge",
        "worktree.warm",
        "notify",
        "--parallel",
    ] {
        assert!(
            GUIDE.contains(needle),
            "the guide doesn't mention `{needle}`"
        );
    }
}

#[test]
fn the_guide_skill_and_rules_ask_where_something_is() {
    let skill = repo_file("skills/orkestr8r/SKILL.md");
    for (name, text) in [
        ("the guide", GUIDE),
        ("the skill", skill.as_str()),
        ("the rules", RULES),
    ] {
        assert!(
            text.contains("Ask where something is"),
            "{name} doesn't say to ask where something is"
        );
        assert!(
            text.contains("exact lines"),
            "{name} doesn't promise the exact lines"
        );
    }
}

#[test]
fn the_skill_and_rules_mention_drafting() {
    let skill = repo_file("skills/orkestr8r/SKILL.md");

    assert!(
        skill.contains("draft"),
        "the skill doesn't mention drafting"
    );
    assert!(
        RULES.contains("draft"),
        "the rules block doesn't mention drafting"
    );
}

#[test]
fn the_plans_section_reads_in_the_order_one_works() {
    let section = GUIDE.split("## Plans").nth(1).expect("the Plans section");
    let section = section.split("\n## ").next().unwrap();
    let mut at = 0;
    for needle in [
        "ork plan draft --from notes.md --run",
        "ork plan wait ID",
        "ork plan fix ID",
        "ork plan apply ID",
        "ork plan report ID",
        // One you write yourself.
        "ork plan check",
        "ork plan show",
        "ork plan run",
        "ork plan wait ID --change",
        "ork plan status ID --findings",
    ] {
        let found = section[at..].find(needle).unwrap_or_else(|| {
            panic!("the Plans section doesn't mention `{needle}` after the last one")
        });
        at += found + needle.len();
    }
}

#[test]
fn the_guide_is_short_enough_to_read() {
    let lines = GUIDE.lines().count();
    assert!(lines < 401, "the guide is {lines} lines");
}

#[test]
fn the_skill_and_rules_start_a_session_with_ork_status() {
    let skill = repo_file("skills/orkestr8r/SKILL.md");
    for (name, text) in [("the skill", skill.as_str()), ("the rules", RULES)] {
        let first = text
            .find("new session")
            .unwrap_or_else(|| panic!("{name} doesn't say what to do in a new session"));
        let rest = &text[first..];
        let status = rest
            .find("`ork status`")
            .unwrap_or_else(|| panic!("{name} doesn't name `ork status` in a new session"));
        assert!(
            !rest[..status].contains("`ork "),
            "{name} names another command before `ork status` in a new session"
        );
    }
}

#[test]
fn the_guide_says_how_a_new_session_starts() {
    let section = GUIDE
        .split("## Starting fresh")
        .nth(1)
        .expect("the section");
    let section = section.split("\n## ").next().unwrap();
    assert!(section.contains("`ork status`") && section.contains("`ork plan show ID`"));
}

#[tokio::test]
async fn ork_guide_prints_the_guide() {
    let out = run_cli(&["guide"], &std::env::temp_dir(), Env::default()).await;

    assert_eq!(out.code, exit::OK);
    assert_eq!(out.stdout, GUIDE);
    assert!(out.stdout.starts_with("# ork: the guide for AI agents"));
}

/// An agent keeps notes about a tool, and they go out of date with it (localdub#54: a fix written by hand, for a bug that
/// was gone). So the guide says what changed, and a release that forgets to is caught here.
#[test]
fn the_guide_says_what_changed_in_this_version() {
    let section = GUIDE.split("## What changed").nth(1).expect("the section");
    let section = section.split("\n## ").next().unwrap();
    let named = section
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_ascii_digit()))
        // `1.0.0`, or a test version, `1.0.0-rc.1`.
        .find(|word| {
            word.split('-')
                .next()
                .is_some_and(|number| number.split('.').count() == 3)
        })
        .expect("a version");
    let current = env!("CARGO_PKG_VERSION");
    assert!(
        !orkestr8r::cli::commands::update::is_newer(current, named),
        "ork is {current}, and the guide's news are of {named}"
    );
}
