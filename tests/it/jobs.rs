use orkestr8r::cli::exit;
use orkestr8r::jobs::JobStore;
use orkestr8r::orders::{JobStatus, Order};
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const WITH_SUM: &str =
    "pub fn one() -> i32 {\n    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }\n";
const CHECK: &str = "git grep --untracked -q Sum -- src/calc.rs";

fn add_sum() -> Value {
    json!({ "path": "src/calc.rs", "old": "    1\n}", "new": "    1\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a + b }" })
}

/// A repo with one commit, and one `ork run` of `script` in it. Returns the job id.
async fn one_job(script: Script, extra: &[&str]) -> (Workspace, FakeModelServer, String) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    let mut args = vec![
        "run",
        "--goal",
        "Add Sum to src/calc.rs",
        "--scope",
        "src/**",
        "--check",
        CHECK,
        "--json",
    ];
    args.extend_from_slice(extra);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let job = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();
    (ws, server, job)
}

pub(crate) async fn passing_job() -> (Workspace, FakeModelServer, String) {
    one_job(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
        &[],
    )
    .await
}

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Vec<Value>, String) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

#[tokio::test]
async fn jobs_lists_newest_first() {
    let (ws, _server, job) = passing_job().await;

    let (code, events, _) = ork(&ws, &["jobs"]).await;
    assert_eq!(code, exit::OK);
    let jobs = events.last().unwrap()["data"]["jobs"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        (jobs[0]["id"].as_str(), jobs[0]["status"].as_str()),
        (Some(job.as_str()), Some("passed"))
    );

    let table = run_cli(&["jobs"], &ws.repo, ws.env.clone()).await.stdout;
    assert!(table.starts_with(&format!("{job}  passed")), "{table}");
    assert!(
        table.contains("1 file") && table.contains("Add Sum to src/calc.rs"),
        "{table}"
    );
}

#[tokio::test]
async fn jobs_and_status_show_the_cost_when_the_server_reported_one() {
    let (ws, _server, job) = one_job(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" }))
            .cost(0.0011),
        &[],
    )
    .await;

    let table = run_cli(&["jobs"], &ws.repo, ws.env.clone()).await.stdout;
    assert!(table.contains("$0.0022"), "{table}");

    let status = run_cli(&["status", &job], &ws.repo, ws.env.clone())
        .await
        .stdout;
    assert!(status.contains("$0.0022"), "{status}");
}

#[tokio::test]
async fn jobs_shows_no_cost_for_a_local_server() {
    let (ws, _server, _) = passing_job().await;

    let table = run_cli(&["jobs"], &ws.repo, ws.env.clone()).await.stdout;
    assert!(!table.contains('$'), "{table}");
}

#[tokio::test]
async fn status_gives_back_what_the_run_returned() {
    let (ws, _server, job) = passing_job().await;

    let (code, events, _) = ork(&ws, &["status", &job]).await;

    assert_eq!(code, exit::OK);
    let result = events.last().unwrap();
    assert_eq!(result["status"], "passed");
    assert_eq!(result["job"], job.as_str());
    assert_eq!(result["report"]["summary"], "Added Sum");
    assert_eq!(result["data"]["state"]["branch"], format!("ork/{job}"));
}

/// A job whose check fails: the grunt does nothing but finish, and the check looks for
/// `NotThere`, which isn't in the file.
async fn failing_job() -> (Workspace, FakeModelServer, String) {
    one_job(
        Script::new().tool_call("finish", json!({ "summary": "Done" })),
        &[
            "--check",
            "git grep --untracked -q NotThere -- src/calc.rs",
            "--max-repairs",
            "0",
        ],
    )
    .await
}

#[tokio::test]
async fn status_of_a_job_that_failed_says_what_failed_and_the_moves() {
    let (ws, _server, job) = failing_job().await;

    let out = run_cli(&["status", &job], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::CHECKS_FAILED, "{}", out.stderr);
    for part in [
        "git grep --untracked -q Sum -- src/calc.rs exited 1".to_string(),
        "last: ".into(),
        format!("worktree: .ork/worktrees/{job}"),
        format!("next: ork recheck {job} · ork apply {job} --force · ork diff {job}"),
    ] {
        assert!(out.stdout.contains(&part), "{part}:\n{}", out.stdout);
    }
}

#[tokio::test]
async fn status_of_a_job_that_ran_out_says_why_once_and_what_it_did_last() {
    let read = Script::new().tool_call("read_file", json!({ "path": "src/calc.rs" }));
    let (ws, _server, job) = one_job(read, &["--max-turns", "1"]).await;
    assert_eq!(store_load(&ws, &job), JobStatus::GaveUp);

    let out = run_cli(&["status", &job], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.stdout.matches("max_turns").count(), 1, "{}", out.stdout);
    assert!(
        out.stdout.contains("last: t1  read_file src/calc.rs"),
        "{}",
        out.stdout
    );
}

/// Only moves that work: a read-only job has nothing to check again, apply or show.
#[tokio::test]
async fn the_moves_of_a_read_only_job_that_failed_are_its_logs() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_job(&ws, "read1", "gave_up", None);
    hand_order(&ws, "read1", json!({ "goal": "g", "mode": "readonly" }));

    let out = run_cli(&["status", "read1"], &ws.repo, ws.env.clone()).await;

    assert!(
        out.stdout.contains("next: ork logs read1\n"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn recheck_with_a_corrected_check_passes_a_job() {
    let (ws, _server, job) = failing_job().await;
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&job).unwrap().status, JobStatus::FailedChecks);

    let (code, events, _) = ork(
        &ws,
        &[
            "recheck",
            &job,
            "--check",
            "git grep --untracked -q one -- src/calc.rs",
        ],
    )
    .await;

    assert_eq!(code, exit::OK, "{}", events.last().unwrap());
    let result = events.last().unwrap();
    assert_eq!(result["status"], "passed");
    let report = store.load_report(&job).unwrap().unwrap();
    assert!(report.rechecked);
    assert_eq!(report.status, JobStatus::Passed);
    assert_eq!(report.checks.len(), 1);
    assert_eq!(
        report.checks[0].cmd,
        "git grep --untracked -q one -- src/calc.rs"
    );
    assert_eq!(store.load(&job).unwrap().status, JobStatus::Passed);
}

/// What git ignores isn't in the diff, and can be what made the checks pass: a package that the job installed, a leftover.
#[cfg(feature = "testtool")]
#[tokio::test]
async fn in_a_fresh_folder_only_whats_committed_counts() {
    let tool = env!("CARGO_BIN_EXE_ork-testtool").replace('\\', "/");
    let server = FakeModelServer::start(
        Script::new()
            .tool_call(
                "write_file",
                json!({ "path": "made/x.txt", "content": "x" }),
            )
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git grep", &tool]);
    ws.write("src/calc.rs", CALC);
    ws.write(".gitignore", "made/\n");
    ws.commit("initial");
    let leans_on_it = format!("{tool} read made/x.txt");
    let run = [
        "run", "--goal", "Add Sum", "--scope", "src/**", "--scope", "made/**",
    ];
    let run = [&run[..], &["--check", CHECK, "--check", &leans_on_it]].concat();
    let (code, events, _) = ork(&ws, &run).await;
    assert_eq!(code, exit::OK, "{}", events.last().unwrap());
    let job = events[0]["job"].as_str().unwrap().to_string();
    let folder = ws.repo.join(".ork/baseline").join(&job);

    let (code, events, _) = ork(&ws, &["recheck", &job, "--fresh"]).await;

    let result = events.last().unwrap();
    assert_eq!(code, exit::CHECKS_FAILED, "{result}");
    let reason = result["report"]["reason"].as_str().unwrap();
    assert_eq!(reason, format!("{leans_on_it} exited 1 in a fresh folder"));
    assert!(!folder.exists());

    // What's committed is there, and the job's own folder is as it was.
    let (code, events, _) = ork(&ws, &["recheck", &job, "--fresh", "--check", CHECK]).await;
    assert_eq!(code, exit::OK, "{}", events.last().unwrap());
    let (code, events, _) = ork(&ws, &["recheck", &job]).await;
    assert_eq!(code, exit::OK, "{}", events.last().unwrap());

    // Finished by hand and not committed: a fresh folder wouldn't have it.
    let own = JobStore::new(&ws.repo).worktree_path(&job);
    std::fs::write(own.join("src/calc.rs"), "by hand\n").unwrap();
    let (code, events, _) = ork(&ws, &["recheck", &job, "--fresh"]).await;
    assert_eq!(code, exit::ERROR);
    let why = events.last().unwrap()["error"].as_str().unwrap();
    assert!(
        why.starts_with("src/calc.rs in the job's folder isn't committed"),
        "{why}"
    );
}

#[tokio::test]
async fn recheck_refuses_an_applied_job() {
    let (ws, _server, job) = passing_job().await;
    let (code, events, _) = ork(&ws, &["apply", &job]).await;
    assert_eq!(code, exit::OK, "{}", events.last().unwrap());

    let (code, events, _) = ork(&ws, &["recheck", &job]).await;

    assert_eq!(code, exit::ERROR);
    assert_eq!(events.last().unwrap()["status"], "error");
}

#[tokio::test]
async fn recheck_with_the_orders_checks_keeps_a_failure() {
    let (ws, _server, job) = failing_job().await;

    let (code, events, _) = ork(&ws, &["recheck", &job]).await;

    assert_eq!(code, exit::CHECKS_FAILED, "{}", events.last().unwrap());
    let result = events.last().unwrap();
    assert_eq!(result["status"], "failed_checks");
    let report = store_report(&ws, &job);
    assert!(report.rechecked);
    assert_eq!(report.status, JobStatus::FailedChecks);
    assert_eq!(store_load(&ws, &job), JobStatus::FailedChecks);
}

#[tokio::test]
async fn refresh_merges_your_branch_and_runs_the_checks_again() {
    let (ws, _server, job) = passing_job().await;
    ws.write("README.md", "news\n");
    ws.commit("news");
    let head = git(&ws.repo, &["rev-parse", "HEAD"]).trim().to_string();

    let (code, events, _) = ork(&ws, &["refresh", &job]).await;

    assert_eq!(code, exit::OK, "{}", events.last().unwrap());
    assert_eq!(events.last().unwrap()["status"], "passed");
    assert_eq!(
        git(&ws.repo, &["show", &format!("ork/{job}:README.md")]),
        "news\n"
    );
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&job).unwrap().base_sha, head);
    let report = store.load_report(&job).unwrap().unwrap();
    let files: Vec<&str> = report
        .files_changed
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert!(files.contains(&"src/calc.rs"), "{files:?}");
    assert!(!files.contains(&"README.md"), "{files:?}");
}

#[tokio::test]
async fn refresh_with_a_conflict_changes_nothing() {
    let (ws, _server, job) = passing_job().await;
    let tip = git(&ws.repo, &["rev-parse", &format!("ork/{job}")])
        .trim()
        .to_string();
    // Both sides edit the same lines (one() and Sum's body), so the merge conflicts; an edit on
    // only one side would merge cleanly.
    ws.write(
        "src/calc.rs",
        "pub fn one() -> i32 {\n    2\n}\n\npub fn Sum(a: i32, b: i32) -> i32 { a - b }\n",
    );
    ws.commit("my own change");

    let (code, events, _) = ork(&ws, &["refresh", &job]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("src/calc.rs"), "{error}");
    assert_eq!(
        git(&ws.repo, &["rev-parse", &format!("ork/{job}")]).trim(),
        tip
    );
    let worktree = JobStore::new(&ws.repo).worktree_path(&job);
    let merge_head = std::process::Command::new("git")
        .args(["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    assert!(!merge_head.status.success(), "no merge left in progress");
}

#[tokio::test]
async fn refresh_refuses_an_applied_job() {
    let (ws, _server, job) = passing_job().await;
    let (code, events, _) = ork(&ws, &["apply", &job]).await;
    assert_eq!(code, exit::OK, "{}", events.last().unwrap());

    let (code, events, _) = ork(&ws, &["refresh", &job]).await;

    assert_eq!(code, exit::ERROR);
    assert_eq!(events.last().unwrap()["status"], "error");
}

fn store_report(ws: &Workspace, job: &str) -> orkestr8r::orders::Report {
    JobStore::new(&ws.repo).load_report(job).unwrap().unwrap()
}

fn store_load(ws: &Workspace, job: &str) -> JobStatus {
    JobStore::new(&ws.repo).load(job).unwrap().status
}

#[tokio::test]
async fn status_of_a_running_job_shows_its_last_event() {
    let (ws, _server, _) = passing_job().await;
    let store = JobStore::new(&ws.repo);
    let running = store
        .create(
            &Order {
                goal: "Still going".into(),
                ..Default::default()
            },
            "abc",
        )
        .unwrap();
    store.start(&running.id).unwrap();
    std::fs::write(store.paths(&running.id).events, "{\"event\":\"call\",\"turn\":7}\n{\"event\":\"tool\",\"turn\":7,\"name\":\"run\",\"ok\":true,\"ms\":900}\n").unwrap();

    let (code, events, _) = ork(&ws, &["status", &format!("ork/{}", running.id)]).await;

    assert_eq!(code, exit::OK);
    let result = events.last().unwrap();
    assert_eq!(result["status"], "running");
    assert_eq!(result["data"]["last_event"]["name"], "run");
    assert!(result.get("report").is_none());
}

#[tokio::test]
async fn diff_shows_the_changes() {
    let (ws, _server, job) = passing_job().await;

    let (code, events, _) = ork(&ws, &["diff", &job, "--stat"]).await;
    assert_eq!(code, exit::OK);
    let stat = events.last().unwrap()["data"]["diff"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        stat.contains("src/calc.rs") && stat.contains("1 file changed"),
        "{stat}"
    );

    let full = run_cli(&["diff", &job], &ws.repo, ws.env.clone())
        .await
        .stdout;
    assert!(
        full.contains("+pub fn Sum(a: i32, b: i32) -> i32 { a + b }"),
        "{full}"
    );
}

/// A job written by hand: state.json only, no run behind it.
fn hand_job(ws: &Workspace, id: &str, status: &str, finished_at: Option<&str>) {
    let now = chrono::Utc::now().to_rfc3339();
    let mut state = json!({
        "id": id,
        "status": status,
        "goal": format!("Goal of {id}"),
        "base_sha": "a".repeat(64),
        "branch": format!("ork/{id}"),
        "worktree": format!(".ork/worktrees/{id}"),
        "created_at": now,
        "updated_at": now,
    });
    if let Some(finished_at) = finished_at {
        state["finished_at"] = json!(finished_at);
    }
    ws.write(
        &format!(".ork/jobs/{id}/state.json"),
        &serde_json::to_string_pretty(&state).unwrap(),
    );
}

/// A plan written by hand, saved with a status and its orders' statuses.
fn hand_plan(ws: &Workspace, name: &str, status: &str, orders: &[(&str, &str)]) -> String {
    use orkestr8r::plans::{Plan, PlanStatus, PlanStore};
    let plans = PlanStore::new(&ws.repo);
    let given: Vec<Value> = orders
        .iter()
        .map(|(id, _)| json!({ "id": id, "goal": "g" }))
        .collect();
    let plan: Plan = serde_json::from_value(json!({ "name": name, "orders": given })).unwrap();
    let mut state = plans.create(&plan, "head", "0").unwrap();
    state.status = serde_json::from_value::<PlanStatus>(json!(status)).unwrap();
    for (order, (_, status)) in state.orders.iter_mut().zip(orders) {
        order.status = serde_json::from_value(json!(status)).unwrap();
        order.reason = (*status == "held").then(|| "failed_checks".to_string());
    }
    plans.save(&mut state).unwrap();
    state.id
}

/// The order a hand-written job was made for.
fn hand_order(ws: &Workspace, id: &str, order: Value) {
    ws.write(&format!(".ork/jobs/{id}/order.json"), &order.to_string());
}

/// The report of a hand-written job.
fn hand_report(ws: &Workspace, id: &str, more: Value) {
    let mut report = json!({
        "job": id, "status": "passed", "summary": "", "files_changed": [], "checks": [],
        "repairs_used": 0, "turns": 1, "tokens": { "in": 1, "out": 2 }, "model": "m",
        "branch": format!("ork/{id}"), "open_questions": [],
    });
    for (key, value) in more.as_object().unwrap() {
        report[key] = value.clone();
    }
    ws.write(&format!(".ork/jobs/{id}/report.json"), &report.to_string());
}

/// `ork status --json`: `(kind, id, next)` of everything that's open.
async fn open_now(ws: &Workspace) -> Vec<(String, String, String)> {
    let out = run_cli(&["status", "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let result = json_lines(&out.stdout).pop().unwrap();
    let text = |one: &Value, key: &str| one[key].as_str().unwrap().to_string();
    result["data"]["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| (text(one, "kind"), text(one, "id"), text(one, "next")))
        .collect()
}

#[tokio::test]
async fn status_with_no_job_lists_everything_open_with_its_next_command() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let write = json!({ "goal": "g", "write_scope": ["src/**"] });
    let read = json!({ "goal": "g", "mode": "readonly" });
    hand_job(&ws, "asks1", "waiting", None);
    hand_report(&ws, "asks1", json!({ "open_questions": ["Which name?"] }));
    hand_job(&ws, "fail1", "failed_checks", None);
    hand_order(&ws, "fail1", write.clone());
    hand_job(&ws, "pass1", "passed", None);
    hand_order(&ws, "pass1", write.clone());
    hand_job(&ws, "draft1", "passed", None);
    let revision =
        json!({ "goal": "g", "mode": "readonly", "answer": "plan", "continues": "before" });
    hand_order(&ws, "draft1", revision);
    let draft = |file: &str| json!({ "draft": { "file": file, "problems": [] } });
    hand_report(&ws, "draft1", draft(".ork/drafts/draft1.toml"));
    ws.write(
        ".ork/drafts/draft1.toml",
        "name = \"new\"\n[[orders]]\nid = \"a\"\ngoal = \"g\"\n",
    );
    hand_job(&ws, "live1", "running", None);
    let old = (chrono::Utc::now() - chrono::Duration::days(8)).to_rfc3339();
    hand_job(&ws, "old1", "gave_up", Some(&old));
    hand_order(&ws, "old1", write.clone());
    std::fs::create_dir_all(ws.repo.join(".ork/worktrees/old1")).unwrap();
    let held = hand_plan(
        &ws,
        "stuck one",
        "waiting",
        &[("a", "merged"), ("b", "held")],
    );
    // One that was revised: the new one took its place.
    hand_job(&ws, "before", "passed", None);
    hand_order(&ws, "before", read.clone());
    hand_report(&ws, "before", draft(".ork/drafts/before.toml"));
    ws.write(
        ".ork/drafts/before.toml",
        "name = \"older\"\n[[orders]]\nid = \"a\"\ngoal = \"g\"\n",
    );
    // Its plan came later, under the same name: it ran.
    hand_job(&ws, "ran", "passed", None);
    hand_order(&ws, "ran", read.clone());
    hand_report(&ws, "ran", draft(".ork/drafts/ran.toml"));
    ws.write(
        ".ork/drafts/ran.toml",
        "name = \"done one\"\n[[orders]]\nid = \"a\"\ngoal = \"g\"\n",
    );
    let done = hand_plan(&ws, "done one", "done", &[("a", "merged")]);

    // Nothing to decide about these: an answered question, a job that landed, a plan that's gone.
    hand_job(&ws, "answered", "passed", None);
    hand_order(&ws, "answered", read);
    hand_job(&ws, "applied", "applied", None);
    hand_plan(&ws, "gone", "discarded", &[("a", "held")]);

    let open = open_now(&ws).await;

    let expected = [
        ("asks", "asks1", "ork answer asks1 \"…\"".to_string()),
        ("stuck", &held, format!("ork plan status {held}")),
        ("stuck", "fail1", "ork status fail1".into()),
        ("apply", &done, format!("ork plan apply {done}")),
        ("apply", "pass1", "ork apply pass1".into()),
        (
            "draft",
            "draft1",
            "ork plan run .ork/drafts/draft1.toml".into(),
        ),
        ("running", "live1", "ork wait live1".into()),
        ("left_behind", "old1", "ork discard old1".into()),
    ]
    .map(|(kind, id, next)| (kind.to_string(), id.to_string(), next));
    assert_eq!(open, expected);

    let out = run_cli(&["status"], &ws.repo, ws.env.clone()).await;
    assert!(out.stdout.contains("Which name?"), "{}", out.stdout);
    assert!(
        out.stdout.contains("stuck one: b (failed_checks)"),
        "{}",
        out.stdout
    );
    // A job that waits in the queue has no events yet: turn 0, not nothing.
    assert!(out.stdout.contains("turn 0 of "), "{}", out.stdout);
}

/// A plan speaks for its jobs: a question of one of them is there once.
#[tokio::test]
async fn a_plans_question_is_listed_once() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let plan = hand_plan(&ws, "asking", "waiting", &[("a", "waiting")]);
    hand_job(&ws, "first", "failed_checks", None);
    hand_job(&ws, "second", "waiting", None);
    let store = JobStore::new(&ws.repo);
    store.set_plan("first", &plan, "a").unwrap();
    store.set_plan("second", &plan, "a").unwrap();
    store.link_escalation("first", "second").unwrap();
    let plans = orkestr8r::plans::PlanStore::new(&ws.repo);
    let mut state = plans.load(&plan).unwrap();
    state.orders[0].job = Some("first".into());
    plans.save(&mut state).unwrap();

    let open = open_now(&ws).await;

    // The one that asks is the last rung.
    let answer = "ork answer second \"…\"".to_string();
    assert_eq!(open, [("asks".to_string(), "second".to_string(), answer)]);
}

#[tokio::test]
async fn status_with_no_job_and_only_an_applied_job_says_nothing_open() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_job(&ws, "a111", "applied", None);

    let out = run_cli(&["status", "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert_eq!(
        json_lines(&out.stdout).last().unwrap()["data"]["open"],
        json!([])
    );

    let out = run_cli(&["status"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert!(out.stdout.contains("nothing open"), "{}", out.stdout);
}

#[tokio::test]
async fn logs_read_like_a_conversation() {
    let (ws, _server, job) = passing_job().await;

    let out = run_cli(&["logs", &job], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK);
    assert!(
        out.stdout.contains("#0 system You are a coding agent"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("#1 assistant → edit_file {\"path\":"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("#1 tool ← edited src/calc.rs (-2 +4 lines)"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("#2 meta tool_calls · 100→20 tok"),
        "{}",
        out.stdout
    );

    let (_, events, _) = ork(&ws, &["logs", &job]).await;
    let lines = events.last().unwrap()["data"]["lines"]
        .as_array()
        .unwrap()
        .len();
    assert!(lines >= 8, "{lines}");
}

#[tokio::test]
async fn the_models_text_cannot_drive_the_terminal() {
    let script = Script::new().tool_call("edit_file", add_sum()).tool_call(
        "finish",
        json!({ "summary": "Added Sum\u{1b}]0;pwned\u{7}\u{1b}[2J" }),
    );
    let (ws, _server, job) = one_job(script, &[]).await;

    let status = run_cli(&["status", &job], &ws.repo, ws.env.clone())
        .await
        .stdout;
    let logs = run_cli(&["logs", &job], &ws.repo, ws.env.clone())
        .await
        .stdout;

    for out in [&status, &logs] {
        assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
    }
    // the summary line: escaped so it shows; in the logs it's inside the call's JSON arguments,
    // which serde escaped already
    assert!(
        status.contains(r"Added Sum\u{1b}]0;pwned\u{7}\u{1b}[2J"),
        "{status:?}"
    );
    assert!(logs.contains(r"Added Sum\u001b]0;pwned\u0007"), "{logs:?}");
}

#[tokio::test]
async fn apply_merges_and_cleans_up() {
    let (ws, _server, job) = passing_job().await;

    let (code, events, stderr) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap(),
        WITH_SUM
    );
    let parents = git(&ws.repo, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3, "a merge commit");
    assert_eq!(
        git(&ws.repo, &["log", "-1", "--format=%s"]).trim(),
        format!("ork({job}): Add Sum to src/calc.rs")
    );
    assert!(!ws.repo.join(".ork/worktrees").join(&job).exists());
    assert!(
        git(&ws.repo, &["branch", "--list", &format!("ork/{job}")])
            .trim()
            .is_empty()
    );
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Applied
    );
    assert_eq!(events.last().unwrap()["data"]["squash"], false);

    // only once
    let (again, events, _) = ork(&ws, &["apply", &job]).await;
    assert_eq!(again, exit::ERROR);
    assert!(
        events.last().unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("is applied")
    );
}

#[tokio::test]
async fn apply_cuts_a_long_goal_in_the_merge_subject() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    let goal = format!("Add Sum to src/calc.rs {}", "and keep going ".repeat(10));
    let args = [
        "run", "--goal", &goal, "--scope", "src/**", "--check", CHECK, "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let job = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();

    let (code, _, stderr) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    let subject = git(&ws.repo, &["log", "-1", "--format=%s"]);
    let subject = subject.trim();
    let prefix = format!("ork({job}): ");
    assert!(
        subject.starts_with(&format!("{prefix}Add Sum")),
        "{subject}"
    );
    assert!(subject.ends_with('…'), "{subject}");
    assert_eq!(
        subject.chars().count(),
        prefix.chars().count() + 72,
        "{subject}"
    );
}

#[tokio::test]
async fn apply_squash_makes_one_plain_commit() {
    let (ws, _server, job) = passing_job().await;

    let (code, _, stderr) = ork(&ws, &["apply", &job, "--squash"]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap(),
        WITH_SUM
    );
    let parents = git(&ws.repo, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 2, "one parent");
    assert_eq!(
        git(&ws.repo, &["log", "-1", "--format=%s"]).trim(),
        format!("ork({job}): Add Sum to src/calc.rs")
    );
    assert!(
        git(&ws.repo, &["branch", "--list", &format!("ork/{job}")])
            .trim()
            .is_empty()
    );
}

#[tokio::test]
async fn apply_refuses_when_your_uncommitted_changes_touch_its_files() {
    let (ws, _server, job) = passing_job().await;
    ws.write("src/calc.rs", "// my own edit\n");

    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains("uncommitted changes in files"), "{error}");
    assert!(error.contains("src/calc.rs"), "it names them: {error}");
    assert!(error.contains("--patch"), "{error}");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap(),
        "// my own edit\n"
    );
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Passed
    );
}

#[tokio::test]
async fn a_failed_job_needs_force() {
    let script = Script::new()
        .tool_call(
            "write_file",
            json!({ "path": "src/other.rs", "content": "x\n" }),
        )
        .tool_call("finish", json!({ "summary": "Done" }));
    let (ws, _server, job) = one_job(script, &["--max-repairs", "0"]).await;
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::FailedChecks
    );

    let (code, events, _) = ork(&ws, &["apply", &job]).await;
    assert_eq!(code, exit::ERROR);
    assert!(
        events.last().unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("--force")
    );

    let (forced, _, stderr) = ork(&ws, &["apply", &job, "--force"]).await;
    assert_eq!(forced, exit::OK, "{stderr}");
    assert!(ws.repo.join("src/other.rs").is_file());
}

#[tokio::test]
async fn a_conflict_aborts_and_changes_nothing() {
    let (ws, _server, job) = passing_job().await;
    ws.write(
        "src/calc.rs",
        "pub fn one() -> i32 {\n    1\n}\n\npub fn Sum() {}\n",
    );
    ws.commit("my own Sum");
    let head = git(&ws.repo, &["rev-parse", "HEAD"]);

    let (code, events, _) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::ERROR);
    assert!(
        events.last().unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("conflict")
    );
    assert_eq!(git(&ws.repo, &["rev-parse", "HEAD"]), head);
    assert!(
        git(&ws.repo, &["status", "--porcelain"])
            .lines()
            .all(|l| l.contains(".ork"))
    );
    assert_eq!(
        JobStore::new(&ws.repo).load(&job).unwrap().status,
        JobStatus::Passed,
        "still appliable later"
    );
}

#[tokio::test]
async fn discard_is_safe_to_repeat() {
    let (ws, _server, job) = passing_job().await;

    let (first, _, stderr) = ork(&ws, &["discard", &job]).await;
    let (second, _, _) = ork(&ws, &["discard", &job]).await;

    assert_eq!((first, second), (exit::OK, exit::OK), "{stderr}");
    assert!(!ws.repo.join(".ork/worktrees").join(&job).exists());
    assert!(
        git(&ws.repo, &["branch", "--list", &format!("ork/{job}")])
            .trim()
            .is_empty()
    );
    let store = JobStore::new(&ws.repo);
    assert_eq!(store.load(&job).unwrap().status, JobStatus::Discarded);
    assert!(
        store.paths(&job).transcript.is_file(),
        "the job's files stay, for the logs"
    );
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/calc.rs")).unwrap(),
        CALC
    );
}

/// A repo with one commit and two `ork run`s of the same passing script in it: two jobs, one
/// workspace. Returns their ids, in the order they ran.
async fn two_passing_jobs() -> (Workspace, FakeModelServer, String, String) {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" }))
            .tool_call("edit_file", add_sum())
            .tool_call("finish", json!({ "summary": "Added Sum" })),
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    let mut ids = Vec::new();
    for _ in 0..2 {
        let out = run_cli(
            &[
                "run",
                "--goal",
                "Add Sum to src/calc.rs",
                "--scope",
                "src/**",
                "--check",
                CHECK,
                "--json",
            ],
            &ws.repo,
            ws.env.clone(),
        )
        .await;
        assert_eq!(out.code, exit::OK, "{}{}", out.stdout, out.stderr);
        ids.push(
            json_lines(&out.stdout)[0]["job"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    let b = ids.pop().unwrap();
    let a = ids.pop().unwrap();
    (ws, server, a, b)
}

#[tokio::test]
async fn discard_takes_several_jobs() {
    let (ws, _server, a, b) = two_passing_jobs().await;

    let (code, events, stderr) = ork(&ws, &["discard", &a, &b]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    assert_eq!(
        events.last().unwrap()["data"]["jobs"],
        json!([a, b]),
        "both ids, in the order given"
    );
    let store = JobStore::new(&ws.repo);
    for id in [&a, &b] {
        assert_eq!(store.load(id).unwrap().status, JobStatus::Discarded);
        assert!(
            git(&ws.repo, &["branch", "--list", &format!("ork/{id}")])
                .trim()
                .is_empty(),
            "{id}'s branch is gone"
        );
    }
}

#[tokio::test]
async fn discard_checks_every_job_before_dropping_any() {
    let (ws, _server, a, b) = two_passing_jobs().await;
    let (code, _, stderr) = ork(&ws, &["apply", &a]).await;
    assert_eq!(code, exit::OK, "{stderr}");

    let (code, events, _) = ork(&ws, &["discard", &b, &a]).await;

    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"].as_str().unwrap();
    assert!(error.contains(&a), "{error}");
    let store = JobStore::new(&ws.repo);
    assert_eq!(
        store.load(&b).unwrap().status,
        JobStatus::Passed,
        "nothing was dropped"
    );
    assert!(
        !git(&ws.repo, &["branch", "--list", &format!("ork/{b}")])
            .trim()
            .is_empty(),
        "{b}'s branch is still there"
    );

    // An unknown id stops it too, before anything goes.
    let (code, _, _) = ork(&ws, &["discard", &b, "zzzz"]).await;
    assert_eq!(code, exit::ERROR);
    assert_eq!(store.load(&b).unwrap().status, JobStatus::Passed);
}

#[tokio::test]
async fn one_discard_still_says_which_job() {
    let (ws, _server, a, _b) = two_passing_jobs().await;

    let (code, events, stderr) = ork(&ws, &["discard", &a]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    let data = &events.last().unwrap()["data"];
    assert_eq!(data["job"], json!(a));
    assert_eq!(data["jobs"], json!([a]));
}

#[tokio::test]
async fn an_unknown_job_is_an_error() {
    let (ws, _server, _) = passing_job().await;

    let (code, events, _) = ork(&ws, &["status", "zzzz"]).await;

    assert_eq!(code, exit::ERROR);
    assert!(
        events.last().unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("no job zzzz")
    );
}

#[tokio::test]
async fn a_read_only_job_cleans_up_after_itself_and_has_nothing_to_apply() {
    let server = FakeModelServer::start(
        Script::new()
            .tool_call("read_file", json!({ "path": "src/calc.rs" }))
            .tool_call(
                "finish",
                json!({ "summary": "One function: one(), src/calc.rs:1" }),
            ),
    )
    .await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");

    let out = run_cli(
        &[
            "run",
            "--goal",
            "Which functions does src/calc.rs have?",
            "--readonly",
            "--json",
        ],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let events = json_lines(&out.stdout);
    let job = events[0]["job"].as_str().unwrap().to_string();
    let report = &events.last().unwrap()["report"];
    assert_eq!(report["files_read"], json!(["src/calc.rs"]));
    assert_eq!(report["tool_calls"], 1);
    assert!(!ws.repo.join(".ork/worktrees").join(&job).exists());
    let branches = git(&ws.repo, &["branch", "--list", &format!("ork/{job}")]);
    assert!(branches.trim().is_empty(), "{branches}");

    let (code, events, _) = ork(&ws, &["apply", &job]).await;
    assert_eq!(code, exit::ERROR);
    let error = events.last().unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        error.contains("read-only") && error.contains("nothing to apply"),
        "{error}"
    );
    let (code, events, _) = ork(&ws, &["diff", &job]).await;
    assert_eq!(code, exit::ERROR);
    assert!(
        events.last().unwrap()["error"]
            .as_str()
            .unwrap()
            .contains("changed nothing")
    );
    // discard still works: it marks the job done
    let (code, _, _) = ork(&ws, &["discard", &job]).await;
    assert_eq!(code, exit::OK);
}

fn quiet_job(store: &JobStore) -> String {
    let job = store
        .create(
            &Order {
                goal: "Add Sum".into(),
                ..Default::default()
            },
            "abc123",
        )
        .unwrap();
    store.start(&job.id).unwrap();
    let five_minutes_ago = (chrono::Utc::now() - chrono::Duration::seconds(300)).to_rfc3339();
    std::fs::write(store.paths(&job.id).heartbeat, five_minutes_ago).unwrap();
    job.id
}

#[test]
fn a_running_job_whose_heartbeat_went_quiet_is_reported_stopped() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let store = JobStore::new(&repo.path);
    let fresh = store
        .create(
            &Order {
                goal: "Fresh".into(),
                ..Default::default()
            },
            "abc123",
        )
        .unwrap();
    assert_eq!(store.load(&fresh.id).unwrap().status, JobStatus::Queued);

    let id = quiet_job(&store);
    let state = store.load(&id).unwrap();
    assert_eq!(state.status, JobStatus::Error);
    let reason = state.reason.unwrap();
    assert!(
        reason.contains("ork stopped") && reason.contains("ork discard"),
        "{reason}"
    );
    assert!(
        store
            .list()
            .unwrap()
            .iter()
            .any(|job| job.id == id && job.status == JobStatus::Error)
    );

    // Reported, never written: a run that looked stopped (a laptop waking up) still finishes.
    let raw = std::fs::read_to_string(store.paths(&id).state).unwrap();
    assert!(raw.contains("\"running\""), "{raw}");
    store.set_status(&id, JobStatus::Passed, None).unwrap();
    assert_eq!(store.load(&id).unwrap().status, JobStatus::Passed);
}

#[test]
fn a_job_from_before_heartbeats_counts_from_its_start() {
    let repo = crate::support::temp_repo::TempRepo::new();
    let store = JobStore::new(&repo.path);
    let id = quiet_job(&store);
    std::fs::remove_file(store.paths(&id).heartbeat).unwrap();
    let path = store.paths(&id).state;
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    state["created_at"] = json!((chrono::Utc::now() - chrono::Duration::seconds(600)).to_rfc3339());
    std::fs::write(&path, state.to_string()).unwrap();

    assert_eq!(store.load(&id).unwrap().status, JobStatus::Error);
}

#[tokio::test]
async fn status_tells_a_polling_agent_the_run_stopped() {
    let server = FakeModelServer::start(Script::new()).await;
    let ws = Workspace::new(&server.base_url(), &["git grep"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    let id = quiet_job(&JobStore::new(&ws.repo));

    let (code, events, _) = ork(&ws, &["status", &id]).await;

    assert_eq!(code, exit::ERROR, "{events:?}");
    let result = events.last().unwrap();
    assert_eq!(result["status"], "error");
    assert!(
        result["error"]
            .as_str()
            .unwrap_or_default()
            .contains("ork stopped")
            || result.to_string().contains("ork stopped"),
        "{result}"
    );
}

#[tokio::test]
async fn job_commands_work_from_inside_a_jobs_worktree() {
    let (ws, _server, job) = passing_job().await;
    let inside = ws.repo.join(".ork/worktrees").join(&job);
    assert!(inside.is_dir());

    let out = run_cli(&["status", &job, "--json"], &inside, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert_eq!(json_lines(&out.stdout).last().unwrap()["status"], "passed");

    let out = run_cli(&["jobs", "--json"], &inside, ws.env.clone()).await;
    let jobs = json_lines(&out.stdout).last().unwrap()["data"]["jobs"].clone();
    assert_eq!(jobs.as_array().unwrap().len(), 1, "{jobs}");
    assert!(
        !inside.join(".ork").exists(),
        "no nested .ork/ in the worktree"
    );
}

/// #111: `write_atomic` replaces `state.json` with a rename, and on Docker Desktop's mounts of a
/// Windows folder that rename leaves a moment with no file. A reader in that window must not be told
/// the job is gone.
#[tokio::test]
async fn loading_rides_out_a_state_file_being_replaced() {
    let (ws, _server, id) = passing_job().await;
    let store = JobStore::new(&ws.repo);
    let path = store.paths(&id).state;
    let bytes = std::fs::read(&path).unwrap();

    let churner = {
        let path = path.clone();
        let bytes = bytes.clone();
        std::thread::spawn(move || {
            // A gap of 2 ms in every 10, like a slow rename (a real one is far shorter): the file
            // is missing often enough to hit, never so long that 10 tries 20 ms apart all miss.
            for _ in 0..100 {
                std::fs::remove_file(&path).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(2));
                std::fs::write(&path, &bytes).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        })
    };
    for _ in 0..100 {
        store
            .load_raw(&id)
            .unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
    }
    churner.join().unwrap();
}

/// The other half of #111: a reader can catch the file half-written, which doesn't parse.
#[tokio::test]
async fn a_half_written_state_file_is_retried() {
    let (ws, _server, id) = passing_job().await;
    let store = JobStore::new(&ws.repo);
    let path = store.paths(&id).state;
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();

    let restorer = {
        let path = path.clone();
        let bytes = bytes.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::fs::write(&path, &bytes).unwrap();
        })
    };
    store.load_raw(&id).unwrap();
    restorer.join().unwrap();
}

/// An unknown job must not wait out the retries: it fails at once.
#[tokio::test]
async fn an_unknown_job_fails_at_once() {
    let (ws, _server, _id) = passing_job().await;
    let store = JobStore::new(&ws.repo);

    let started = std::time::Instant::now();
    let error = store.load_raw("zzzz").unwrap_err().to_string();
    let took = started.elapsed();

    assert!(error.contains("no job zzzz"), "{error}");
    assert!(took < std::time::Duration::from_millis(100), "{took:?}");
}

/// A running job, written by hand: its state, order and events, no run behind it.
fn hand_written_running_job(ws: &Workspace) {
    let now = chrono::Utc::now().to_rfc3339();
    ws.write(
        ".ork/jobs/abcd/state.json",
        &serde_json::to_string_pretty(&json!({
            "id": "abcd",
            "status": "running",
            "goal": "Do the distinctive thing",
            "base_sha": "a".repeat(64),
            "branch": "ork/abcd",
            "worktree": ".ork/worktrees/abcd",
            "created_at": now,
            "updated_at": now,
        }))
        .unwrap(),
    );
    ws.write(
        ".ork/jobs/abcd/order.json",
        &serde_json::to_string_pretty(&json!({
            "goal": "Do the distinctive thing",
            "max_turns": 60,
            "max_minutes": 40,
        }))
        .unwrap(),
    );
    ws.write(
        ".ork/jobs/abcd/events.jsonl",
        concat!(
            r#"{"event":"call","ts":"2026-01-01T00:00:00.000Z","turn":1,"model":"m","server":"s","tokens_in":1000,"tokens_out":10,"seconds":1.0,"tokens_per_second":78.0}"#,
            "\n",
            r#"{"event":"call","ts":"2026-01-01T00:00:00.000Z","turn":2,"model":"m","server":"s","tokens_in":3100,"tokens_out":10,"seconds":1.0,"tokens_per_second":78.0}"#,
            "\n",
            r#"{"event":"tool","ts":"2026-01-01T00:00:00.000Z","turn":2,"name":"write_file","args":{"path":"src/a.rs"},"ok":true,"ms":5}"#,
            "\n",
        ),
    );
}

#[tokio::test]
async fn status_of_a_running_job_shows_progress_not_the_goal() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_job(&ws);

    let out = run_cli(&["status", "abcd", "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    let events = json_lines(&out.stdout);
    let result = events.last().unwrap();
    assert_eq!(result["data"]["progress"]["turn"], 2);
    assert_eq!(
        result["data"]["progress"]["files_changed"],
        json!(["src/a.rs"])
    );

    let out = run_cli(&["status", "abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stderr);
    assert!(out.stdout.contains("turn 2 of 60"), "{}", out.stdout);
    assert!(
        out.stdout.contains("changed so far: src/a.rs"),
        "{}",
        out.stdout
    );
    assert!(
        !out.stdout.contains("Do the distinctive thing"),
        "{}",
        out.stdout
    );
}

/// An agent gets the result and no warnings, so both are in it.
#[tokio::test]
async fn apply_names_what_a_program_of_yours_acts_on() {
    let write = |script: Script, path: &str| {
        script.tool_call("write_file", json!({ "path": path, "content": "{}\n" }))
    };
    let script = Script::new().tool_call("edit_file", add_sum());
    let script = write(write(script, ".mcp.json"), ".husky/pre-commit")
        .tool_call("finish", json!({ "summary": "Added Sum" }));
    let (ws, _server, job) =
        one_job(script, &["--scope", ".husky/**", "--scope", ".mcp.json"]).await;

    let (code, events, stderr) = ork(&ws, &["apply", &job]).await;

    assert_eq!(code, exit::OK, "{stderr}");
    let warning = events.iter().find(|e| e["code"] == "watched_files_changed");
    let message = warning.unwrap()["message"].as_str().unwrap();
    assert!(message.contains(".mcp.json (what your agents"), "{message}");
    let result = events.last().unwrap();
    assert_eq!(
        result["data"]["watched"],
        json!([".husky/pre-commit", ".mcp.json"])
    );
}

#[tokio::test]
async fn apply_warns_when_the_job_changed_hook_files() {
    let (ws, _server, job) = one_job(
        Script::new()
            .tool_call("edit_file", add_sum())
            .tool_call(
                "write_file",
                json!({ "path": ".husky/pre-commit", "content": "npm test\n" }),
            )
            .tool_call("finish", json!({ "summary": "Added Sum and a hook" })),
        &["--scope", ".husky/**"],
    )
    .await;

    let (code, events, stderr) = ork(&ws, &["apply", &job]).await;
    assert_eq!(code, exit::OK, "{stderr}");
    let warning = events
        .iter()
        .find(|e| e["event"] == "warning" && e["code"] == "hook_files_changed")
        .unwrap_or_else(|| panic!("no hook_files_changed warning: {events:?}"));
    assert!(
        warning["message"]
            .as_str()
            .unwrap()
            .contains(".husky/pre-commit"),
        "{warning}"
    );
}

/// Windows refuses to replace a file that anyone has open, if only to read it. A job was lost for that, with eleven others
/// reading its state.
#[tokio::test]
async fn a_state_is_written_while_someone_reads_the_old_one() {
    let script = Script::new()
        .tool_call("edit_file", add_sum())
        .tool_call("finish", json!({ "summary": "Added Sum" }));
    let (ws, _server, id) = one_job(script, &[]).await;
    let store = JobStore::new(&ws.repo);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(3); // others may read and write it, not replace it
    }
    let reader = options.open(store.paths(&id).state).unwrap();
    let reads = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(reader);
    });

    store.set_status(&id, JobStatus::Discarded, None).unwrap();

    reads.join().unwrap();
    assert_eq!(store.load(&id).unwrap().status, JobStatus::Discarded);
}
