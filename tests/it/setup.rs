//! T12: a job's worktree gets links to the checkout's untracked directories, copies of its
//! untracked files, and its setup commands run first.

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn adds_sum() -> Script {
    Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" }),
        )
        .tool_call("finish", json!({ "summary": "Added Sum" }))
}

/// A repo whose `node_modules/` is ignored and installed, with `worktree` as the config's
/// `worktree` section.
async fn workspace(worktree: Value, allow: &[&str]) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(adds_sum()).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": allow,
        "worktree": worktree,
    }));
    ws.write("src/calc.rs", CALC);
    ws.write(".gitignore", "node_modules/\n");
    ws.commit("initial");
    ws.write("node_modules/pkg/index.js", "module.exports = 1;\n");
    (ws, server)
}

async fn run(ws: &Workspace) -> (i32, Vec<Value>) {
    let out = run_cli(
        &[
            "run", "--goal", "Add Sum", "--scope", "src/**", "--check", CHECK, "--base", "head",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    (out.code, json_lines(&out.stdout))
}

fn job(events: &[Value]) -> String {
    events[0]["job"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_linked_directory_is_there_and_removing_the_worktree_leaves_it_alone() {
    let (ws, _server) = workspace(json!({ "link": ["node_modules"] }), &["git grep"]).await;

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let id = job(&events);
    let store = JobStore::new(&ws.repo);
    let linked = store.worktree_path(&id).join("node_modules");
    assert!(
        linked.symlink_metadata().unwrap().file_type().is_symlink(),
        "a link (a junction on Windows), not a copy"
    );
    assert_eq!(
        std::fs::read_to_string(linked.join("pkg/index.js")).unwrap(),
        "module.exports = 1;\n"
    );
    let links = std::fs::read_to_string(store.paths(&id).links).unwrap();
    assert!(links.contains("node_modules"), "{links}");
    let tree = git(
        &ws.repo,
        &["ls-tree", "-r", "--name-only", &format!("ork/{id}")],
    );
    assert!(
        !tree.contains("node_modules"),
        "the link isn't committed: {tree}"
    );

    let out = run_cli(&["discard", &id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(!store.worktree_path(&id).exists());
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("node_modules/pkg/index.js")).unwrap(),
        "module.exports = 1;\n",
        "what the link pointed to is still there"
    );
}

#[tokio::test]
async fn applying_removes_the_worktree_and_keeps_the_linked_directory() {
    let (ws, _server) = workspace(json!({ "link": ["node_modules"] }), &["git grep"]).await;
    let (_, events) = run(&ws).await;
    let id = job(&events);

    let out = run_cli(&["apply", &id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(ws.repo.join("node_modules/pkg/index.js").is_file());
    assert!(!JobStore::new(&ws.repo).worktree_path(&id).exists());
}

#[tokio::test]
async fn a_copied_file_is_there_but_never_committed() {
    let (ws, _server) = workspace(json!({ "link": ["local.json"] }), &["git grep"]).await;
    // Untracked and not ignored: `add -A` would take it.
    ws.write("local.json", "{\"port\": 1}\n");

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let id = job(&events);
    let copied = JobStore::new(&ws.repo)
        .worktree_path(&id)
        .join("local.json");
    assert!(
        !copied.symlink_metadata().unwrap().file_type().is_symlink(),
        "a copy"
    );
    assert_eq!(std::fs::read_to_string(&copied).unwrap(), "{\"port\": 1}\n");
    let tree = git(
        &ws.repo,
        &["ls-tree", "-r", "--name-only", &format!("ork/{id}")],
    );
    assert_eq!(tree, ".gitignore\nsrc/calc.rs\n");
}

#[tokio::test]
async fn a_path_the_checkout_lacks_or_the_worktree_has_is_skipped() {
    let (ws, _server) =
        workspace(json!({ "link": ["missing", "src/calc.rs"] }), &["git grep"]).await;

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let skipped: Vec<&str> = events
        .iter()
        .filter(|e| e["code"] == "link_skipped")
        .map(|e| e["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        skipped,
        [
            "missing: not in your checkout",
            "src/calc.rs: the worktree has it already (tracked)"
        ]
    );
}

#[tokio::test]
async fn links_must_stay_inside_the_repo() {
    for (link, problem) in [
        ("../outside", "must stay inside the repo"),
        ("/etc", "must be relative"),
        (".git/hooks", "can't be .git or .ork"),
        (".ork", "can't be .git or .ork"),
        // Spellings Windows would read as .git, or as a stream.
        (".git.", "must be a plain path"),
        (".ork ", "must be a plain path"),
        ("src:x", "must be a plain path"),
    ] {
        let (ws, _server) = workspace(json!({ "link": [link] }), &["git grep"]).await;

        let (code, events) = run(&ws).await;

        assert_eq!(code, exit::ERROR, "{link}");
        let error = events.last().unwrap()["error"].as_str().unwrap();
        assert!(
            error.contains(&format!("worktree.link: {link}: {problem}")),
            "{error}"
        );
    }
}

#[tokio::test]
async fn setup_runs_before_the_job_in_its_worktree() {
    let (ws, server) = workspace(
        json!({ "setup": ["git grep -q one -- src/calc.rs"] }),
        &["git grep"],
    )
    .await;

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let setup: Vec<&Value> = events.iter().filter(|e| e["event"] == "setup").collect();
    assert_eq!(setup.len(), 1, "{events:?}");
    assert_eq!(setup[0]["cmd"], "git grep -q one -- src/calc.rs");
    assert_eq!(setup[0]["exit"], 0);
    let first_call = events.iter().position(|e| e["event"] == "call").unwrap();
    let setup_at = events.iter().position(|e| e["event"] == "setup").unwrap();
    assert!(setup_at < first_call, "before any model request");
    assert!(!server.requests().is_empty());
}

#[tokio::test]
async fn a_failing_setup_ends_the_job_before_any_model_request() {
    let (ws, server) = workspace(
        json!({ "setup": ["git grep -q not-there -- src/calc.rs"] }),
        &["git grep"],
    )
    .await;

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::ERROR, "{events:?}");
    let result = events.last().unwrap();
    assert_eq!(result["status"], "error");
    assert_eq!(
        result["error"],
        "setup: git grep -q not-there -- src/calc.rs exited 1"
    );
    assert!(server.requests().is_empty(), "no model request");
    let state = JobStore::new(&ws.repo).load(&job(&events)).unwrap();
    assert_eq!(state.status, orkestr8r::orders::JobStatus::Error);
}

#[tokio::test]
async fn a_setup_command_that_isnt_allowed_is_refused_at_submit() {
    let (ws, server) = workspace(json!({ "setup": ["npm ci"] }), &["git grep"]).await;

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("worktree.setup: npm ci: refused"), "{error}");
    assert!(
        JobStore::new(&ws.repo).list().unwrap().is_empty(),
        "no job made"
    );
    assert!(server.requests().is_empty());
}

/// A job in a repo with `web/node_modules` installed sees it, with no `worktree.link` set: the
/// config fills it in by itself. The config is the repo's own file, not `ORK_CONFIG`, so the
/// default applies.
#[tokio::test]
async fn a_job_sees_installed_packages_linked_by_itself() {
    let server = FakeModelServer::start(adds_sum()).await;
    let mut ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git grep", "git --version"],
    }));
    ws.write("src/calc.rs", CALC);
    ws.write(".gitignore", "node_modules/\n");
    ws.write(
        "web/package.json",
        "{\"scripts\": {\"test\": \"vitest run\"}, \"devDependencies\": {\"vitest\": \"^1\"}}\n",
    );
    ws.commit("initial");
    ws.write("web/node_modules/pkg/index.js", "module.exports = 1;\n");
    // The repo's own file, and no ORK_CONFIG: the default applies.
    let config = ws.repo.join("ork.json");
    std::fs::rename(ws.env.get("ORK_CONFIG").unwrap_or_default(), &config).unwrap();
    let process = orkestr8r::env::Env::from_process();
    let empty = ws.dir().join("empty-config-home").display().to_string();
    ws.env =
        orkestr8r::env::Env::from_pairs(process.iter().filter(|(name, _)| *name != "ORK_CONFIG"))
            .with("APPDATA", &empty)
            .with("XDG_CONFIG_HOME", &empty);

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let id = job(&events);
    let linked = JobStore::new(&ws.repo)
        .worktree_path(&id)
        .join("web/node_modules");
    assert!(
        linked.symlink_metadata().unwrap().file_type().is_symlink(),
        "linked by itself, not a copy"
    );
    assert_eq!(
        std::fs::read_to_string(linked.join("pkg/index.js")).unwrap(),
        "module.exports = 1;\n"
    );
}

/// Whatever the name says, the real path decides: a symlink in your checkout that points out of
/// the repo, or into .git, isn't linked.
#[cfg(unix)]
#[tokio::test]
async fn a_link_whose_real_path_is_outside_or_in_git_is_skipped() {
    let (ws, _server) = workspace(json!({ "link": ["out", "hooks"] }), &["git grep"]).await;
    std::os::unix::fs::symlink(ws.dir(), ws.repo.join("out")).unwrap();
    std::os::unix::fs::symlink(ws.repo.join(".git/hooks"), ws.repo.join("hooks")).unwrap();

    let (code, events) = run(&ws).await;

    assert_eq!(code, exit::OK, "{events:?}");
    let skipped: Vec<&str> = events
        .iter()
        .filter(|e| e["code"] == "link_skipped")
        .map(|e| e["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        skipped,
        ["out: is outside the repo", "hooks: is in .git or .ork"]
    );
}
