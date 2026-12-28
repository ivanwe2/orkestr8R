//! Do the tests notice a mistake (v1.0)? `covers` in an order.

use std::time::Duration;

use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::mistakes::{self, Mistake, Tally};
use orkestr8r::secrets::Secrets;
use orkestr8r::tools::PathGuard;
use serde_json::{Value, json};

use crate::background::wait_until;
use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

/// Line, what's there, what it becomes.
fn found(path: &str, text: &str) -> Vec<String> {
    let found = mistakes::find(path, text);
    found.iter().map(Mistake::to_string).collect()
}

#[test]
fn small_mistakes_are_found_where_something_happens() {
    let text = r#"import { x } from "y";
// a < b, 1 && 2
/* true
 * 3 */
export type Kind = "one" | "two";
const LIMIT = 10; // not 11
if (!done && a <= LIMIT) go("left", 1.5);
return b === 0x1f ? `a + ${1}` : c[2] - n1;
throw new Error("too many");
"#;

    let found = found("src/a.ts", text);

    assert_eq!(
        found,
        [
            "src/a.ts:6: `11` instead of `10` in `const LIMIT = 10; // not 11`",
            r#"src/a.ts:7: without `!` in `if (!done && a <= LIMIT) go("left", 1.5);`"#,
            r#"src/a.ts:7: `||` instead of `&&` in `if (!done && a <= LIMIT) go("left", 1.5);`"#,
            r#"src/a.ts:7: `<` instead of `<=` in `if (!done && a <= LIMIT) go("left", 1.5);`"#,
            r#"src/a.ts:7: `xleft` instead of `left` in `if (!done && a <= LIMIT) go("left", 1.5);`"#,
            "src/a.ts:8: `!==` instead of `===` in `return b === 0x1f ? `a + ${1}` : c[2] - n1;`",
            "src/a.ts:8: `3` instead of `2` in `return b === 0x1f ? `a + ${1}` : c[2] - n1;`",
            "src/a.ts:8: `+` instead of `-` in `return b === 0x1f ? `a + ${1}` : c[2] - n1;`",
        ]
    );
}

#[test]
fn each_language_has_its_own_comments_and_words() {
    let rust = "use a::b;\n#[derive(X)]\nfn f<'a>(x: &'a str) -> bool { x != \"no\" && 'c' == y }\nassert!(a);\n#[cfg(test)]\nmod tests { const A: u8 = 7; }\n";
    let lines = found("src/a.rs", rust);
    assert_eq!(lines.len(), 4, "{lines:#?}");
    assert!(
        lines.iter().all(|line| line.starts_with("src/a.rs:3: ")),
        "{lines:#?}"
    );

    let python = "from a import b\n\"\"\"True and 1\"\"\"\n# 1 or 2\nok = a and b or not True\n";
    let python = found("a.py", python);
    assert_eq!(
        python,
        [
            "a.py:4: `or` instead of `and` in `ok = a and b or not True`",
            "a.py:4: `and` instead of `or` in `ok = a and b or not True`",
            "a.py:4: `False` instead of `True` in `ok = a and b or not True`",
        ]
    );
    // An English word isn't Python's.
    assert!(found("a.go", "x := this and that").is_empty());
    // Ruby's own variables aren't decorators.
    assert_eq!(found("a.rb", "@left = 3\n").len(), 1);
    assert!(found("a.ts", "@Input({ required: true })\n").is_empty());
    assert!(found("README.md", "true && 1").is_empty());
    assert!(found("Makefile", "true && 1").is_empty());
}

#[test]
fn a_mistake_goes_in_where_it_was_found_or_not_at_all() {
    let text = "const ä = \"ö\";\nif (a < 3) go();\n";
    for mistake in mistakes::find("a.js", text) {
        let wrong = mistake.put_in(text).unwrap();
        assert_ne!(wrong, text);
        assert_eq!(wrong.lines().count(), 2, "{wrong}");
        assert_eq!(mistake.put_in("another text"), None);
        assert_eq!(mistake.put_in(&format!("ü{text}")), None);
    }
}

#[test]
fn a_few_are_chosen_from_all_over_and_always_the_same() {
    let lines: Vec<String> = (0..60)
        .map(|n| format!("if (a < {n} && b > {n}) go(\"word\");"))
        .collect();
    let text = lines.join("\n");
    let file = |path: &str| (path.to_string(), text.clone());

    let chosen = mistakes::choose(&[file("a.ts")]);

    assert_eq!(chosen.len(), 12);
    assert_eq!(chosen, mistakes::choose(&[file("a.ts")]));
    let mut at: Vec<usize> = chosen.iter().map(|mistake| mistake.line).collect();
    at.dedup();
    assert_eq!(at.len(), 12, "one to a line: {at:?}");
    assert!(at[0] < 20 && at[11] > 40, "all over: {at:?}");
    assert!(!chosen.iter().any(|one| one.to_string().contains("xword")));
    // Never more than two dozen in an order.
    let many: Vec<_> = (0..40).map(|n| file(&format!("{n}.ts"))).collect();
    assert_eq!(mistakes::choose(&many).len(), 24);
    // A table of words has nothing else to get wrong.
    let table = "export const icons = {\n  a: \"left\",\n  b: \"right\",\n};\n";
    assert_eq!(mistakes::choose(&[("t.ts".into(), table.into())]).len(), 2);
}

/// In Rust each of them is a build: a few of those, not none, and not two dozen.
#[test]
fn the_time_goes_by_what_one_takes() {
    let minutes = |minutes: f64| Duration::from_secs_f64(60.0 * minutes);
    assert!(mistakes::time_for_another(minutes(0.0), 0));
    assert!(mistakes::time_for_another(minutes(3.0), 4));
    assert!(!mistakes::time_for_another(minutes(3.5), 4));
    assert!(!mistakes::time_for_another(minutes(3.0), 1));
}

#[test]
fn a_linter_is_no_test() {
    let among = |checks: &[&str]| {
        let checks: Vec<String> = checks.iter().map(|check| check.to_string()).collect();
        mistakes::tests_among(&checks)
    };
    assert_eq!(
        among(&["npm run build", "npm test", "npm run lint", "tsc --noEmit"]),
        ["npm run build", "npm test"]
    );
    assert!(among(&["npm run build", "npm run lint"]).is_empty());
}

const CODE: &str =
    "export const small = (a: number) => {\n  if (a < 10) return true;\n  return a + 1 > 3;\n};\n";
/// A "test" that every line of tests/calc.txt is in the code, word for word.
const TESTS: &str = "git grep --untracked --all-match -q -F -f tests/calc.txt -- src/calc.ts";
const FIRST: &str = "if (a < 10) return true;\n";
/// Another line of the code that has nothing in it to get wrong.
const SAME: &str = "if (a < 10) return true;\nexport const small = (a: number) => {\n";
const BOTH: &str = "if (a < 10) return true;\nreturn a + 1 > 3;\n";

/// The model's first go, and what it changes its tests to when it's sent back.
fn writes(second: &str) -> Script {
    Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "tests/calc.txt", "content": FIRST }),
        )
        .tool_call("finish", json!({ "summary": "one line" }))
        .tool_call(
            "edit_file",
            json!({ "path": "tests/calc.txt", "old": FIRST, "new": second }),
        )
}

fn finishes(script: Script) -> Script {
    script.tool_call("finish", json!({ "summary": "Done" }))
}

async fn project(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.ts", CODE);
    ws.write("tests/a.txt", "a\n");
    ws.commit("initial");
    (ws, server)
}

async fn job(ws: &Workspace) -> Value {
    let args = [
        "run",
        "--goal",
        "Test calc.ts",
        "--scope",
        "tests/**",
        "--check",
        TESTS,
        "--covers",
        "src/calc.ts",
        "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    json_lines(&out.stdout).pop().unwrap()
}

fn tests_of(ws: &Workspace, result: &Value) -> String {
    let id = result["report"]["job"].as_str().unwrap();
    let file = JobStore::new(&ws.repo)
        .worktree_path(id)
        .join("tests/calc.txt");
    std::fs::read_to_string(file).unwrap()
}

#[tokio::test]
async fn a_model_hears_what_its_tests_miss_and_gets_another_go() {
    let (ws, server) = project(finishes(writes(BOTH))).await;

    let result = job(&ws).await;

    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(
        result["report"]["covers"],
        json!({ "tried": 7, "noticed": 7 }),
        "{result:#}"
    );
    assert_eq!(tests_of(&ws, &result), BOTH);
    assert_eq!(result["report"]["repairs_used"], 0);
    let asked = server.requests();
    let first = asked[0].to_string();
    assert!(
        first.contains("small mistakes are put into src/calc.ts"),
        "{first}"
    );
    let told = asked[2].to_string();
    assert!(told.contains("7 small mistakes"), "{told}");
    assert!(told.contains("3 made a test fail"), "{told}");
    assert!(told.contains("src/calc.ts:3: `-` instead of `+`"), "{told}");
    assert!(!told.contains("src/calc.ts:2:"), "{told}");
    // Nothing of it is anywhere but in the report.
    let id = result["report"]["job"].as_str().unwrap();
    let code = JobStore::new(&ws.repo)
        .worktree_path(id)
        .join("src/calc.ts");
    assert_eq!(std::fs::read_to_string(code).unwrap(), CODE);
    assert_eq!(
        result["report"]["files_changed"].as_array().unwrap().len(),
        1
    );
    assert!(!ws.repo.join(".ork/baseline").join(id).exists());
}

/// Asked once. A mistake that no test can see mustn't keep a job from ending.
#[tokio::test]
async fn what_stays_unnoticed_is_in_the_report() {
    let (ws, server) = project(finishes(writes(SAME))).await;

    let result = job(&ws).await;

    assert_eq!(server.requests().len(), 4);
    // The second time only those that weren't noticed.
    let id = result["report"]["job"].as_str().unwrap();
    let events = JobStore::new(&ws.repo).paths(id).events;
    let events = std::fs::read_to_string(events).unwrap();
    assert!(
        events.contains("now 7 small mistakes in src/calc.ts"),
        "{events}"
    );
    assert!(
        events.contains("now 4 small mistakes in src/calc.ts"),
        "{events}"
    );

    assert_eq!(result["status"], "passed", "{result:#}");
    let covers = &result["report"]["covers"];
    assert_eq!(
        (&covers["tried"], &covers["noticed"]),
        (&json!(7), &json!(3))
    );
    assert_eq!(covers["unnoticed"].as_array().unwrap().len(), 4, "{covers}");
    let id = result["report"]["job"].as_str().unwrap();
    let out = run_cli(&["status", id], &ws.repo, ws.env.clone()).await;
    let said = format!("{}{}", out.stdout, out.stderr);
    assert!(
        said.contains("the tests: 3 of 7 small mistakes noticed. Not noticed:\n  src/calc.ts:3:"),
        "{said}"
    );
}

/// Its checks had passed: being asked for more can't cost it that.
#[tokio::test]
async fn work_that_passed_stays_when_better_tests_come_to_nothing() {
    // The second go breaks the tests, and then the server is gone.
    let script = writes("nonsense\n").tool_call(
        "write_file",
        json!({ "path": "tests/more.txt", "content": "x\n" }),
    );
    let (ws, _server) = project(script).await;

    let result = job(&ws).await;

    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(result["report"]["summary"], "one line");
    assert_eq!(result["report"]["covers"]["noticed"], 3);
    assert_eq!(tests_of(&ws, &result), FIRST);
    let changed = result["report"]["files_changed"].as_array().unwrap();
    assert_eq!(changed.len(), 1, "{changed:?}");
}

/// It isn't "nothing came of it": the question is for whoever wrote the order.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_about_better_tests_is_asked() {
    let ask = Script::new().tool_call("ask", json!({ "question": "Is 10 small?" }));
    let first = Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "tests/calc.txt", "content": FIRST }),
        )
        .tool_call("finish", json!({ "summary": "one line" }));
    let sharper = Script::new().tool_call(
        "edit_file",
        json!({ "path": "tests/calc.txt", "old": FIRST, "new": BOTH }),
    );
    let (ws, _server) = project(first.then(ask).then(finishes(sharper))).await;

    let result = job(&ws).await;

    assert_eq!(result["status"], "waiting", "{result:#}");
    assert_eq!(result["report"]["open_questions"], json!(["Is 10 small?"]));
    let id = result["report"]["job"].as_str().unwrap().to_string();
    run_cli(&["answer", &id, "No"], &ws.repo, ws.env.clone()).await;
    let wait = ["wait", &id, "--timeout", "60", "--json"];
    let out = run_cli(&wait, &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed", "{result:#}");
    assert_eq!(result["report"]["covers"]["noticed"], 7, "{result:#}");
}

/// The second go's tests need a file that git ignores, so nothing can be said about them. What was found out before stays.
#[tokio::test]
async fn what_the_first_look_found_stays_when_the_second_cant_be_had() {
    const CHECK: &str = "git grep --untracked --no-exclude-standard -q one -- tests";
    let write = |script: Script, path: &str, text: &str| {
        script.tool_call("write_file", json!({ "path": path, "content": text }))
    };
    let script = finishes(write(Script::new(), "tests/new.txt", "one\n"));
    let script = script.tool_call(
        "edit_file",
        json!({ "path": "tests/new.txt", "old": "one", "new": "two" }),
    );
    let script = finishes(write(script, "tests/ignored.txt", "one\n"));
    let (ws, _server) = project(script).await;
    ws.write(".gitignore", "tests/ignored.txt\n");
    ws.commit("ignore one");

    let args = ["run", "--goal", "Test calc.ts", "--scope", "tests/**"];
    let more = ["--check", CHECK, "--covers", "src/calc.ts", "--json"];
    let args = [&args[..], &more[..]].concat();
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(result["status"], "passed", "{result:#}");
    assert!(out.stdout.contains("covers_failed"), "{}", out.stdout);
    let covers = &result["report"]["covers"];
    assert_eq!(covers["tried"], 7, "{result:#}");
    assert_eq!(covers["noticed"], 0, "{result:#}");
}

/// Its throwaway folder goes too, with the mistake in it.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_cancelled_among_the_mistakes_leaves_nothing_behind() {
    let tests = format!("{} lock tests.lock 1", env!("CARGO_BIN_EXE_ork-testtool"));
    let script = Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "tests/calc.txt", "content": FIRST }),
        )
        .tool_call("finish", json!({ "summary": "one line" }));
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &[&tests]);
    ws.write("src/calc.ts", CODE);
    ws.write(".gitignore", "tests.lock\n");
    ws.commit("initial");
    let args = [
        "run",
        "--goal",
        "Test calc.ts",
        "--scope",
        "tests/**",
        "--check",
        &tests,
        "--covers",
        "src/calc.ts",
        "--detach",
        "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let id = json_lines(&out.stdout).pop().unwrap()["job"].clone();
    let id = id.as_str().unwrap();
    let store = JobStore::new(&ws.repo);
    let folder = ws.repo.join(".ork/baseline").join(id);
    wait_until(60, "the first mistake", || {
        let events = std::fs::read_to_string(store.paths(id).events).unwrap_or_default();
        events.contains("small mistakes in src/calc.ts") && folder.join("tests.lock").exists()
    })
    .await;

    let out = run_cli(&["cancel", id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(!folder.exists(), "{}", folder.display());
    let list = git(&ws.repo, &["worktree", "list"]);
    assert!(!list.contains("baseline"), "{list}");
}

/// One that a killed ork left is in nobody's way.
#[tokio::test]
async fn a_folder_left_behind_doesnt_stop_the_next_look() {
    let (ws, _server) = project(finishes(writes(BOTH))).await;
    let result = job(&ws).await;
    let id = result["report"]["job"].as_str().unwrap();
    let folder = ws.repo.join(".ork/baseline").join(id);
    let at = folder.display().to_string();
    git(&ws.repo, &["worktree", "add", "-q", "--detach", &at]);
    std::fs::write(folder.join("src/calc.ts"), "a mistake\n").unwrap();

    let args = ["recheck", id, "--fresh", "--json"];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    assert!(!folder.exists());
}

#[tokio::test]
async fn a_plan_says_at_its_end_what_its_tests_miss() {
    let (ws, _server) = project(finishes(writes(SAME))).await;
    let order = json!({
        "id": "tests", "goal": "Test {each.file}", "each": ["src/calc.ts"], "covers": ["{each.file}"],
        "write_scope": ["tests/**"], "checks": [TESTS],
    });
    ws.write("plan.json", &json!({ "orders": [order] }).to_string());

    let out = run_cli(
        &["plan", "run", "plan.json", "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    let result = json_lines(&out.stdout).pop().unwrap();
    let covers = &result["data"]["covers"];
    assert_eq!(
        (&covers["tried"], &covers["noticed"]),
        (&json!(7), &json!(3)),
        "{result:#}"
    );
    assert_eq!(
        covers["unnoticed"]["tests-calc"].as_array().unwrap().len(),
        4
    );
    let plan = result["data"]["plan"]["id"].as_str().unwrap();
    let out = run_cli(&["plan", "wait", plan], &ws.repo, ws.env.clone()).await;
    let said = format!("{}{}", out.stdout, out.stderr);
    assert!(
        said.contains("the tests: 3 of 7 small mistakes noticed"),
        "{said}"
    );
    let out = run_cli(&["plan", "report", plan], &ws.repo, ws.env.clone()).await;
    let said = format!("{}{}", out.stdout, out.stderr);
    let line = "7 small ones were put into the code they're for, one at a time: 3 made a test fail. Not noticed:\n- src/calc.ts:3:";
    assert!(said.contains(line), "{said}");
}

#[tokio::test]
async fn covers_needs_a_file_and_a_test() {
    let (ws, _server) = project(Script::new()).await;
    let run = async |check: &str, covers: &str| {
        let args = [
            "run", "--goal", "x", "--scope", "tests/**", "--check", check, "--covers", covers,
            "--json",
        ];
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
        assert_eq!(out.code, exit::ERROR);
        json_lines(&out.stdout).pop().unwrap().to_string()
    };
    assert!(
        run(TESTS, "src/gone.ts")
            .await
            .contains("covers: src/gone.ts not found")
    );
    assert!(
        run(TESTS, "../x.ts")
            .await
            .contains("leads outside the repository")
    );
    assert!(
        run("git grep -q x", "src/calc.ts")
            .await
            .contains("covers: no check runs tests")
    );
    // One that the order writes itself, code and tests.
    assert!(!run(TESTS, "tests/new.ts").await.contains("covers:"));
}

/// Tries every mistake in `CODE` on `check`, in the repo itself.
async fn tried(ws: &Workspace, check: &str) -> anyhow::Result<Tally> {
    use orkestr8r::checks::CheckRunner;
    use orkestr8r::process::{CommandPolicy, ProcessRunner};
    let files = [("src/calc.ts".to_string(), CODE.to_string())];
    let runner = |_: Option<Duration>| {
        let tool = env!("CARGO_BIN_EXE_ork-testtool").to_string();
        let policy = CommandPolicy::new(&["git grep".to_string(), tool]);
        let process = ProcessRunner::new(ws.env.clone());
        CheckRunner::new(policy, process, Duration::from_secs(30))
    };
    let guard = PathGuard::new(&ws.repo, &[], Secrets::built_in()).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let checks = [check.to_string()];
    let todo = mistakes::choose(&files);
    mistakes::try_out(&guard, &files, &todo, &checks, runner, &cancel).await
}

#[tokio::test]
async fn tests_that_fail_without_a_mistake_say_nothing() {
    let (ws, _server) = project(Script::new()).await;

    let tried = tried(&ws, "git grep -q nowhere -- src").await;

    let why = format!("{:#}", tried.unwrap_err());
    assert!(why.contains("fails in a folder of its own"), "{why}");
}

/// `<` becomes `<=`, and this compiler doesn't know it: no test has noticed anything.
#[tokio::test]
async fn code_that_doesnt_build_is_no_tests_merit() {
    let (ws, _server) = project(Script::new()).await;
    let check = format!("{} compile src/calc.ts", env!("CARGO_BIN_EXE_ork-testtool"));

    let tally = tried(&ws, &check).await.unwrap();

    assert_eq!((tally.noticed, tally.unnoticed.len()), (0, 6));
    let code = ws.repo.join("src/calc.ts");
    assert_eq!(std::fs::read_to_string(&code).unwrap(), CODE);
    // Python's cache and cargo go by a file's date: each version is later than the one before.
    let date = std::fs::metadata(&code).unwrap().modified().unwrap();
    assert!(date > std::time::SystemTime::now());
}

/// What a model may not read, ork doesn't read out to it.
#[cfg(unix)]
#[tokio::test]
async fn covers_reads_what_the_models_tools_may_read() {
    let (ws, server) = project(finishes(writes(BOTH))).await;
    let outside = ws.temp.dir.path().join("yours.ts");
    std::fs::write(&outside, format!("const yours = 1;\n{CODE}")).unwrap();
    std::fs::remove_file(ws.repo.join("src/calc.ts")).unwrap();
    std::os::unix::fs::symlink(&outside, ws.repo.join("src/calc.ts")).unwrap();
    ws.write("src/real.ts", CODE);
    ws.commit("a link");
    let check = TESTS.replace("src/calc.ts", "src/real.ts");
    let args = [
        "run",
        "--goal",
        "x",
        "--scope",
        "tests/**",
        "--check",
        &check,
        "--covers",
        "src/calc.ts",
        "--json",
    ];

    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

    let result = json_lines(&out.stdout).pop().unwrap();
    assert_eq!(
        result["report"]["covers"],
        json!({ "tried": 0, "noticed": 0 })
    );
    assert_eq!(server.requests().len(), 2);
}

/// Tests may start the file itself: one that can't be started any more would fail them all, and look well tested.
#[cfg(unix)]
#[tokio::test]
async fn a_program_can_still_be_started_with_a_mistake_in_it() {
    use std::os::unix::fs::PermissionsExt;
    let (ws, _server) = project(Script::new()).await;
    let code = ws.repo.join("src/calc.ts");
    std::fs::set_permissions(&code, std::fs::Permissions::from_mode(0o755)).unwrap();

    tried(&ws, "git grep -q a -- tests/a.txt").await.unwrap();

    let mode = std::fs::metadata(&code).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

/// ork isn't in the sandbox, and a model's code has run in that folder: a link there must not lead it out.
#[cfg(unix)]
#[tokio::test]
async fn a_link_in_a_files_place_is_never_followed() {
    const PASSES: &str = "git grep -q a -- tests/a.txt";
    let (ws, _server) = project(Script::new()).await;
    let outside = ws.temp.dir.path().join("yours.ts");
    std::fs::write(&outside, CODE).unwrap();
    let code = ws.repo.join("src/calc.ts");

    // Out of the folder: refused, and nothing there has changed.
    std::fs::remove_file(&code).unwrap();
    std::os::unix::fs::symlink(&outside, &code).unwrap();
    let why = tried(&ws, PASSES).await.unwrap_err();
    assert!(format!("{why:#}").contains("leads outside"), "{why:#}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), CODE);

    // A second name for a file of yours: a new file takes its place, and yours isn't written.
    std::fs::remove_file(&code).unwrap();
    std::fs::hard_link(&outside, &code).unwrap();
    let tally = tried(&ws, PASSES).await.unwrap();
    assert_eq!(tally.unnoticed.len(), 7);
    let date = std::fs::metadata(&outside).unwrap().modified().unwrap();
    assert!(date < std::time::SystemTime::now());
    assert_eq!(std::fs::read_to_string(&code).unwrap(), CODE);
}
