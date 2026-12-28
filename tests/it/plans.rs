//! Plans (v0.6): `ork plan check` and the plan file's validation; `ork plan run`: the scheduler,
//! the merge queue on the plan's branch, held orders, resume.

use orkestr8r::cli::commands::plan::{build_fix_order, next_command};
use orkestr8r::plans::{
    OrderStatus, Plan, PlanChange, PlanFinding, PlanOrder, PlanState, PlanStore, ProofStatus,
    Request, changes_in, detail_excerpt, in_order, is_plan_id, next_fix_id, notes,
    scopes_may_overlap, wants_prove, width as plan_width,
};
use orkestr8r::verify::VerifySetting;
use serde_json::{Value, json};

use crate::support::cli::{run_cli, run_cli_stdin};
use crate::support::fake_server::{FakeModelServer, Script, Signal};
use crate::support::temp_repo::git;
use crate::support::workspace::{Workspace, json_lines};

fn plan_json(orders: serde_json::Value) -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "orders": orders })).unwrap()
}

#[tokio::test]
async fn a_good_plan_lists_its_orders_by_their_needs() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let plan = plan_json(serde_json::json!([
        {
            "id": "api",
            "needs": ["query"],
            "goal": "Expose the query",
            "write_scope": ["src/api/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "query",
            "goal": "Add the query",
            "write_scope": ["src/query/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "docs",
            "goal": "Write the docs",
            "write_scope": ["src/**"],
            "checks": ["git grep -q x"],
        },
    ]));
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan).unwrap();

    let out = run_cli(
        &["plan", "check", "--json", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let result = out
        .stdout
        .lines()
        .last()
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .expect("a result line");
    let ids: Vec<&str> = result["data"]["orders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["query", "api", "docs"]);
    let docs = result["data"]["orders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "docs")
        .unwrap();
    let mut overlaps: Vec<&str> = docs["may_overlap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    overlaps.sort();
    assert_eq!(overlaps, ["api", "query"]);
    assert_eq!(result["data"]["width"], 1);

    let out = run_cli(
        &["plan", "check", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert!(out.stdout.contains("one order at a time"), "{}", out.stdout);
}

#[tokio::test]
async fn a_bad_plan_says_every_problem_at_once() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let plan = plan_json(serde_json::json!([
        {
            "id": "a",
            "needs": ["b", "missing"],
            "goal": "First",
            "write_scope": ["src/a/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "b",
            "needs": ["a"],
            "goal": "Second",
            "write_scope": ["src/b/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "a",
            "goal": "Twice",
            "write_scope": ["src/a/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "empty",
            "goal": "",
            "write_scope": ["src/empty/**"],
            "checks": ["git grep -q x"],
        },
        {
            "id": "rm",
            "goal": "Refused check",
            "write_scope": ["src/rm/**"],
            "checks": ["rm -rf x"],
        },
        {
            "id": "roled",
            "goal": "Unknown role",
            "write_scope": ["src/roled/**"],
            "checks": ["git grep -q x"],
            "role": "nobody",
        },
    ]));
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, plan).unwrap();

    let out = run_cli(
        &["plan", "check", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;

    assert_eq!(out.code, 1);
    let result = out
        .stdout
        .lines()
        .last()
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line).ok());
    let text = format!(
        "{}{}",
        out.stderr,
        result.map(|r| r.to_string()).unwrap_or_default()
    );
    for word in [
        "missing",
        "cycle",
        "used twice",
        "goal",
        "rm -rf x",
        "nobody",
    ] {
        assert!(text.contains(word), "no {word:?} in:\n{text}");
    }
}

#[tokio::test]
async fn a_path_may_name_a_file_that_a_needed_order_writes() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let check = async |plan: Value| {
        let file = ws.dir().join("plan.json");
        std::fs::write(&file, plan.to_string()).unwrap();
        let (code, result, _) = ork(&ws, &["plan", "check", file.to_str().unwrap()]).await;
        (code, result["error"].to_string())
    };
    let order = |id: &str, scope: &str, needs: &[&str], paths: &[&str]| {
        json!({
            "id": id,
            "needs": needs,
            "goal": "Write it",
            "paths": paths,
            "write_scope": [scope],
            "checks": ["git grep -q x"],
        })
    };

    // Directly, and through another order: `src/new/*` may have the file by then.
    let a = order("a", "src/new/*.rs", &[], &[]);
    let b = order("b", "src/b.rs", &["a"], &["src/new/api.rs"]);
    let c = order("c", "src/c.rs", &["b"], &["src/new/api.rs"]);
    let (code, error) = check(json!({ "orders": [a, b, c] })).await;
    assert_eq!(code, 0, "{error}");

    // Nobody it needs writes it: `d` doesn't wait for `a`, and `e` names another folder.
    let d = order("d", "src/d.rs", &[], &["src/new/api.rs"]);
    let e = order("e", "src/e.rs", &["a"], &["src/old/api.rs"]);
    let (code, error) = check(json!({ "orders": [a, d, e] })).await;
    assert_eq!(code, 1);
    assert!(
        error.contains("d: paths: src/new/api.rs not found"),
        "{error}"
    );
    assert!(
        error.contains("e: paths: src/old/api.rs not found"),
        "{error}"
    );
}

#[test]
fn a_held_detail_shows_the_failures_not_the_tests_that_passed() {
    // A check's output starts with the tests that passed (the v0.6 dogfood: `ork plan status`
    // showed six ✔ lines and nothing of the failure).
    let mut detail = String::from("node --test exited 1 after the merge:\n");
    for i in 0..10 {
        detail.push_str(&format!("✔ passes {i} (0.1ms)\n"));
    }
    detail.push_str("ℹ tests 11\n✖ failing tests:\n✖ slugPath: joins the parts (1ms)\n");
    detail.push_str("  TypeError: undefined is not a function\n      at Array.map (<anonymous>)\n");
    let shown = detail_excerpt(&detail, 6);
    assert_eq!(
        shown,
        [
            "node --test exited 1 after the merge:",
            "✖ failing tests:",
            "✖ slugPath: joins the parts (1ms)",
            "  TypeError: undefined is not a function",
        ]
    );

    // Nothing that looks like a failure: the last lines.
    let quiet = "make exited 2 after the merge:\na\nb\nc\nd\ne\nf\ng\nh";
    assert_eq!(
        detail_excerpt(quiet, 3),
        ["make exited 2 after the merge:", "f", "g", "h"]
    );

    // Short: all of it.
    assert_eq!(
        detail_excerpt("conflicts in src/a.rs\nmore", 6),
        ["conflicts in src/a.rs", "more"]
    );
}

#[test]
fn scopes_may_overlap_by_their_literal_parts() {
    let globs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    assert!(scopes_may_overlap(
        &globs(&["src/**"]),
        &globs(&["src/a.rs"])
    ));
    assert!(!scopes_may_overlap(
        &globs(&["src/a/**"]),
        &globs(&["src/b/**"])
    ));
    assert!(scopes_may_overlap(
        &globs(&["docs/api.md"]),
        &globs(&["docs/api.md"])
    ));
    assert!(scopes_may_overlap(
        &globs(&["src/a*.rs"]),
        &globs(&["src/b.rs"])
    ));
    // Two files in the same folder don't.
    assert!(!scopes_may_overlap(
        &globs(&["docs/api.md"]),
        &globs(&["docs/other.md"])
    ));
    // A wildcard inside the first component may match any folder.
    assert!(scopes_may_overlap(
        &globs(&["src*"]),
        &globs(&["srcfoo/x.rs"])
    ));
    // A file and a folder's glob, by components, not characters.
    assert!(!scopes_may_overlap(
        &globs(&["src/a.rs"]),
        &globs(&["src/ab/**"])
    ));
}

#[test]
fn width_is_the_wall_time_the_work_and_the_share_with_three_or_more() {
    let start = chrono::Utc::now();
    let minutes = |jobs: &[(i64, i64)]| {
        let at = |minute| start + chrono::Duration::minutes(minute);
        let intervals: Vec<_> = jobs.iter().map(|(from, to)| (at(*from), at(*to))).collect();
        let width = plan_width(&intervals);
        (width.wall_s / 60.0, width.job_s / 60.0, width.share_3)
    };

    // One after the other, then a gap with nothing running: 20 minutes of work in 30.
    assert_eq!(minutes(&[(0, 10), (20, 30)]), (30.0, 20.0, 0.0));
    // Three at once from minute 5 to 10, out of 20.
    assert_eq!(minutes(&[(0, 10), (0, 20), (5, 10)]), (20.0, 35.0, 0.25));
    // Four at once count once; one that ends as another starts isn't beside it.
    assert_eq!(
        minutes(&[(0, 10), (0, 10), (0, 10), (0, 10), (10, 20), (10, 20)]),
        (20.0, 60.0, 0.5)
    );

    let width = plan_width(&[(start, start + chrono::Duration::minutes(10)); 2]);
    assert_eq!(width.average, 2.0);
    assert_eq!(format!("{:.0}%", width.share_3 * 100.0), "0%", "never -0%");
    // Nothing ran, or in no time at all: no division by zero.
    assert_eq!(plan_width(&[]).average, 0.0);
    assert_eq!(plan_width(&[(start, start)]).share_3, 0.0);
}

#[test]
fn changes_in_reports_merged_held_and_review_and_skips_the_rest() {
    let text = concat!(
        r#"{"event":"plan","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","orders":["a","b"],"branch":"ork/p-abcd","base":"head"}"#,
        "\n",
        r#"{"event":"order","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","order":"a","status":"running","job":"j1"}"#,
        "\n",
        r#"{"event":"merge","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","order":"a","job":"j1","commit":"abc123","checks":[],"ok":true}"#,
        "\n",
        r#"{"event":"order","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","order":"b","status":"held","job":"j2","reason":"failed_checks"}"#,
        "\n",
        r#"{"event":"review","ts":"2026-01-01T00:00:00.000Z","job":"j1","review_job":"r1","findings":0,"no_answer":false}"#,
        "\n",
        r#"{"event":"merge","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","order":"b","job":"j2","checks":[],"ok":false}"#,
        "\n",
    );
    let text = text.as_bytes();
    let change = |kind: &str, order: Option<&str>, job: &str, detail: Option<&str>| PlanChange {
        kind: kind.into(),
        order: order.map(Into::into),
        job: Some(job.into()),
        detail: detail.map(Into::into),
    };
    let (changes, offset) = changes_in(text, 0);
    assert_eq!(
        changes,
        vec![
            change("merged", Some("a"), "j1", None),
            change("held", Some("b"), "j2", Some("failed_checks")),
            change("review", None, "r1", Some("0 findings")),
        ]
    );
    assert_eq!(offset, text.len());
    // From the end, nothing again.
    let (again, offset) = changes_in(text, offset);
    assert!(again.is_empty());
    assert_eq!(offset, text.len());
    // From mid-file, earlier events are skipped; from the middle of a line, that line too.
    let first_line = text.iter().position(|b| *b == b'\n').unwrap() + 1;
    assert_eq!(changes_in(text, first_line).0.len(), 3);
    let after_merge = String::from_utf8_lossy(text).find("\"held\"").unwrap();
    let kinds: Vec<String> = changes_in(text, after_merge)
        .0
        .into_iter()
        .map(|c| c.kind)
        .collect();
    assert_eq!(kinds, ["review"]);
    // A cursor past the end counts as the end.
    let (past, offset) = changes_in(text, text.len() + 10);
    assert!(past.is_empty());
    assert_eq!(offset, text.len());
}

/// A line that's still being written waits, even when it's cut inside a character; a whole line that
/// can't be read (a newer ork's event) is passed over, or a wait would hang on it for good.
#[test]
fn changes_in_waits_for_half_a_line_and_passes_over_an_unknown_one() {
    let asks = r#"{"event":"order","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","order":"a","status":"waiting","job":"j1"}"#;
    let whole = format!("{{\"event\":\"from_the_future\"}}\n{asks}\n");
    let mut log = whole.clone().into_bytes();
    log.extend_from_slice(r#"{"event":"merge","plan":"é"#.as_bytes());
    log.pop();

    let (changes, offset) = changes_in(&log, 0);

    let kinds: Vec<&str> = changes.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(kinds, ["asks"]);
    assert_eq!(offset, whole.len(), "the half line is looked at again");
}

// --- ork plan run (T03) --------------------------------------------------------------------------

/// A grunt that writes `path` with `content`, then finishes.
pub(crate) fn writes(path: &str, content: &str) -> Script {
    Script::new()
        .tool_call("write_file", json!({ "path": path, "content": content }))
        .tool_call("finish", json!({ "summary": "done" }))
}

/// A grunt that changes the line in src/base.txt to `line`, then finishes.
fn rewrites_base(line: &str) -> Script {
    Script::new()
        .tool_call("read_file", json!({ "path": "src/base.txt" }))
        .tool_call(
            "edit_file",
            json!({ "path": "src/base.txt", "old": "base", "new": line }),
        )
        .tool_call("finish", json!({ "summary": "done" }))
}

/// One role per script, each on its own fake server (one script serves one job): `grunt`, `b`,
/// `c`… in order. Checks may run `git grep`.
pub(crate) async fn plan_workspace(scripts: Vec<Script>) -> (Workspace, Vec<FakeModelServer>) {
    let names = ["grunt", "b", "c", "d"];
    let mut servers = Vec::new();
    let (mut server_config, mut roles) = (serde_json::Map::new(), serde_json::Map::new());
    for (i, script) in scripts.into_iter().enumerate() {
        let server = FakeModelServer::start(script).await;
        server_config.insert(format!("s{i}"), json!({ "url": server.base_url() }));
        roles.insert(
            names[i].to_string(),
            json!({ "server": format!("s{i}"), "model": format!("m{i}") }),
        );
        servers.push(server);
    }
    let ws = Workspace::with_config(json!({
        "servers": server_config,
        "roles": roles,
        "allow_commands": ["git grep"],
    }));
    ws.write("src/base.txt", "base\n");
    ws.commit("initial");
    (ws, servers)
}

/// An order of `role` writing `path` (its scope) with `content`, checked by finding it there.
pub(crate) fn order(id: &str, role: &str, path: &str, content: &str, needs: &[&str]) -> Value {
    json!({
        "id": id,
        "needs": needs,
        "role": role,
        "goal": format!("Write {path}"),
        "write_scope": [path],
        "checks": [format!("git grep -q --untracked {content} -- {path}")],
        "max_repairs": 0,
    })
}

async fn run_plan(ws: &Workspace, plan: Value, extra: &[&str]) -> (i32, Vec<Value>, String) {
    let file = ws.dir().join("plan.json");
    std::fs::write(&file, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    let mut args = vec!["plan", "run", file.to_str().unwrap(), "--json"];
    args.extend(extra);
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    (out.code, json_lines(&out.stdout), out.stderr)
}

/// Where the first event matching `f` is.
fn at(events: &[Value], f: impl Fn(&Value) -> bool) -> usize {
    events
        .iter()
        .position(f)
        .unwrap_or_else(|| panic!("no such event in {events:#?}"))
}

fn order_event(order: &str, status: &str) -> impl Fn(&Value) -> bool {
    move |e: &Value| e["event"] == "order" && e["order"] == order && e["status"] == status
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_runs_its_orders_by_their_needs_and_merges_each() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
        writes("src/c.txt", "CCC\n"),
    ])
    .await;
    let mut c = order("c", "c", "src/c.txt", "CCC", &["a"]);
    // c starts from a's merge: a's work is in its worktree.
    c["checks"]
        .as_array_mut()
        .unwrap()
        .push(json!("git grep -q --untracked AAA -- src/a.txt"));
    let plan = json!({
        "name": "three",
        "checks": ["git grep -q --untracked base -- src/base.txt"],
        "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
            c,
        ],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "done");
    let state = &result["data"]["plan"];
    let id = state["id"].as_str().unwrap();
    for o in state["orders"].as_array().unwrap() {
        assert_eq!(o["status"], "merged", "{o}");
    }
    // a and b ran side by side; c only after a's merge.
    assert!(at(&events, order_event("b", "running")) < at(&events, order_event("a", "merged")));
    let a_merged = at(&events, |e| e["event"] == "merge" && e["order"] == "a");
    assert!(at(&events, order_event("c", "running")) > a_merged);
    assert_eq!(events[a_merged]["ok"], true);
    assert_eq!(events[a_merged]["checks"].as_array().unwrap().len(), 1);
    // One commit per order on the plan's branch, c after a.
    let base = state["base_sha"].as_str().unwrap();
    let log = git(
        &ws.repo,
        &["log", "--format=%s", &format!("{base}..ork/{id}")],
    );
    let subjects: Vec<&str> = log.lines().collect();
    assert_eq!(subjects.len(), 3, "{log}");
    let pos = |o: &str| {
        subjects
            .iter()
            .position(|s| s.starts_with(&format!("{o}:")))
    };
    assert!(pos("c") < pos("a"), "newest first: {log}");
    // Your checkout is untouched; the merge worktree is gone, the branch stays.
    assert!(!ws.repo.join("src/a.txt").exists());
    assert!(!ws.repo.join(format!(".ork/plans/{id}/merge")).exists());

    // A plan's job lands with the plan, not alone.
    let job = state["orders"][0]["job"].as_str().unwrap();
    let out = run_cli(&["apply", job], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("lands with the plan"), "{}", out.stderr);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_plan_says_how_wide_it_ran() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let plan = json!({
        "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
        ],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let width = &result["data"]["plan"]["width"];
    for field in ["wall_s", "job_s", "average", "share_3"] {
        assert!(width[field].is_f64(), "no {field} in {width:#}");
    }
    assert!(width["wall_s"].as_f64().unwrap() > 0.0, "{width:#}");
    // Two jobs, each of which ran: more work than wall time only when they overlapped.
    assert!(width["job_s"].as_f64().unwrap() > 0.0, "{width:#}");
    assert!(
        (width["average"].as_f64().unwrap()
            - width["job_s"].as_f64().unwrap() / width["wall_s"].as_f64().unwrap())
        .abs()
            < 0.001,
        "{width:#}"
    );

    // `ork plan status` says it in one line; `ork plan wait` carries it.
    let id = result["data"]["plan"]["id"].as_str().unwrap();
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("2 orders in")
            && out.stdout.contains("min of work")
            && out.stdout.contains("at once")
            && out.stdout.contains("3 or more for"),
        "{}",
        out.stdout
    );
    let (code, waited, _) = ork(&ws, &["plan", "wait", id]).await;
    assert_eq!(code, 0);
    assert!(
        waited["data"]["plan"]["width"]["wall_s"].is_f64(),
        "{waited:#}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn orders_whose_scopes_may_overlap_never_run_side_by_side() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/x.txt", "XXX\n"),
        writes("src/y.txt", "YYY\n"),
    ])
    .await;
    let mut x = order("x", "grunt", "src/x.txt", "XXX", &[]);
    x["write_scope"] = json!(["src/**"]);
    let plan = json!({ "orders": [x, order("y", "b", "src/y.txt", "YYY", &[])] });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    assert_eq!(code, 0, "{:#}\n{stderr}", events.last().unwrap());
    assert!(
        at(&events, order_event("y", "ready")) < at(&events, order_event("x", "merged")),
        "y waits"
    );
    assert!(at(&events, order_event("y", "running")) > at(&events, order_event("x", "merged")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_order_is_held_and_what_needs_it_waits() {
    // f's grunt writes the wrong thing: its check fails, no repairs, no climb.
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n"),
        writes("src/g.txt", "GGG\n"),
    ])
    .await;
    let plan = json!({ "orders": [
        order("f", "grunt", "src/f.txt", "FFF", &[]),
        order("g", "b", "src/g.txt", "GGG", &["f"]),
    ]});

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 3, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "waiting");
    let orders = &result["data"]["plan"]["orders"];
    assert_eq!(orders[0]["status"], "held");
    assert_eq!(orders[0]["reason"], "failed_checks");
    assert_eq!(orders[1]["status"], "pending");
    assert!(!events.iter().any(order_event("g", "running")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_stopped_mid_merge_is_resumed_and_checked_again() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    let plan = json!({
        "checks": ["git grep -q --untracked base -- src/base.txt"],
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });
    let (code, events, _) = run_plan(&ws, plan, &[]).await;
    assert_eq!(code, 0);
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // As if its process died after the merge's commit, before its checks were through.
    let path = ws.repo.join(format!(".ork/plans/{id}/state.json"));
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let base = state["base_sha"].as_str().unwrap().to_string();
    state["status"] = json!("running");
    state["orders"][0]["status"] = json!("merging");
    state["orders"][0]["tip_before"] = json!(base);
    state["orders"][0]["commit"] = Value::Null;
    std::fs::write(&path, serde_json::to_string_pretty(&state).unwrap()).unwrap();

    let out = run_cli(&["plan", "resume", &id, "--json"], &ws.repo, ws.env.clone()).await;

    let events = json_lines(&out.stdout);
    let result = events.last().unwrap();
    assert_eq!(out.code, 0, "{result:#}\n{}", out.stderr);
    assert_eq!(result["status"], "done");
    // Merged again, with the plan's checks this time: one commit, not two.
    let merge = &events[at(&events, |e| e["event"] == "merge")];
    assert_eq!(merge["checks"].as_array().unwrap().len(), 1, "{merge}");
    let log = git(
        &ws.repo,
        &["log", "--format=%s", &format!("{base}..ork/{id}")],
    );
    assert_eq!(log.lines().count(), 1, "{log}");
}

/// `worktree.setup` runs outside the sandbox. In the plan's own folder that's only while the folder is new and at your
/// commit: after that a model's work has been there.
#[tokio::test(flavor = "multi_thread")]
async fn a_plans_setup_runs_only_before_a_models_work() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    let config = std::fs::read_to_string(&ws.config_path).unwrap();
    let mut config: Value = serde_json::from_str(&config).unwrap();
    config["worktree"] = json!({ "setup": ["git grep -q base"] });
    std::fs::write(&ws.config_path, config.to_string()).unwrap();
    let setups = |events: &[Value]| events.iter().filter(|e| e["event"] == "setup").count();
    let plan = json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    assert_eq!(code, 0, "{stderr}");
    assert_eq!(setups(&events), 1, "{events:#?}");
    let id = events.last().unwrap()["data"]["plan"]["id"].as_str();
    let id = id.unwrap().to_string();
    let path = ws.repo.join(format!(".ork/plans/{id}/state.json"));
    let done: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let base = done["base_sha"].as_str().unwrap().to_string();
    let resume = async || {
        let mut state = done.clone();
        state["status"] = json!("running");
        state["orders"][0]["status"] = json!("merging");
        state["orders"][0]["tip_before"] = json!(base);
        state["orders"][0]["commit"] = Value::Null;
        std::fs::write(&path, state.to_string()).unwrap();
        let args = ["plan", "run", "--resume", &id, "--json"];
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        setups(&json_lines(&out.stdout))
    };

    // The folder is gone, and the branch has the job's work.
    let branch = format!("ork/{id}");
    assert_ne!(git(&ws.repo, &["rev-parse", &branch]).trim(), base);
    assert!(!path.with_file_name("merge").exists());
    assert_eq!(resume().await, 0, "it ran on merged work");

    // The branch is back at your commit, but the folder isn't new.
    git(&ws.repo, &["branch", "-f", &branch, &base]);
    let merge = path.with_file_name("merge").display().to_string();
    git(&ws.repo, &["worktree", "add", "-q", &merge, &branch]);
    assert_eq!(resume().await, 0, "it ran in a folder that had been used");

    // New, and at your commit.
    git(&ws.repo, &["branch", "-f", &branch, &base]);
    assert_eq!(resume().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cost_under_a_cent_shows_to_four_places() {
    // The v0.6 dogfood: jobs of $0.0023 showed as $0.00 in `ork plan status`.
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n").cost(0.0006)]).await;
    let plan = json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] });
    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;
    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let id = result["data"]["plan"]["id"].as_str().unwrap();

    // Two replies at $0.0006 each.
    for args in [vec!["plan", "status", id], vec!["plan", "list"]] {
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
        assert!(
            out.stdout.contains("$0.0012"),
            "{args:?}\n{}\n{}",
            out.stdout,
            out.stderr
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detached_plan_runs_in_its_own_process() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    let plan = json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] });

    let (code, events, stderr) = run_plan(&ws, plan, &["--detach"]).await;

    assert_eq!(code, 0, "{stderr}");
    let result = events.last().unwrap();
    assert_eq!(result["status"], "running");
    let id = result["data"]["plan"]["id"].as_str().unwrap().to_string();
    let path = ws.repo.join(format!(".ork/plans/{id}/state.json"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        let state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if state["status"] == "done" {
            break;
        }
        assert!(
            state["status"] == "running" && std::time::Instant::now() < deadline,
            "{state:#}\n{}",
            std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/worker.log")))
                .unwrap_or_default()
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let events =
        std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/events.jsonl"))).unwrap();
    assert!(events.contains(r#""event":"plan""#), "{events}");
    assert!(events.contains(r#""event":"merge""#), "{events}");
}

/// Lets checks run `ork-testtool` too, and puts it on the PATH.
#[cfg(feature = "testtool")]
fn allow_testtool(ws: &mut Workspace) {
    let config = ws.dir().join("ork.json");
    let mut allowed: Value =
        serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    allowed["allow_commands"] = json!(["git grep", "ork-testtool"]);
    std::fs::write(&config, allowed.to_string()).unwrap();
    let tool = std::path::Path::new(env!("CARGO_BIN_EXE_ork-testtool"));
    let mut path = vec![tool.parent().unwrap().to_path_buf()];
    path.extend(std::env::split_paths(
        ws.env.get("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(path).unwrap();
    ws.env = ws.env.clone().with("PATH", path.to_string_lossy());
}

// Its check is ork-testtool's sleep, which is only built with --features testtool.
#[cfg(feature = "testtool")]
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_keeps_its_heartbeat_while_its_checks_run() {
    // The v0.6 dogfood: the plan's checks built for minutes after a merge, and `ork plan wait` said
    // the process was gone.
    let (mut ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    allow_testtool(&mut ws);
    let plan = json!({
        // Longer than the 10 s between two beats.
        "checks": ["ork-testtool sleep 12"],
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let id = result["data"]["plan"]["id"].as_str().unwrap();
    let beat = std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/heartbeat"))).unwrap();
    let time = |text: &str| chrono::DateTime::parse_from_rfc3339(text.trim()).unwrap();
    let merging = &events[at(&events, order_event("a", "merging"))];
    assert!(
        time(&beat) > time(merging["ts"].as_str().unwrap()),
        "no beat since the merge began: {beat}, {merging}"
    );
}

// --- The chief's moves (T04) ---------------------------------------------------------------------

async fn ork(ws: &Workspace, args: &[&str]) -> (i32, Value, String) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    let result = json_lines(&out.stdout).pop().unwrap_or(Value::Null);
    (out.code, result, out.stderr)
}

/// Runs `plan` to where it stops, which must be `waiting` (exit 3); its id.
pub(crate) async fn held_plan(ws: &Workspace, plan: Value) -> String {
    let (code, events, stderr) = run_plan(ws, plan, &[]).await;
    let result = events.last().unwrap();
    assert_eq!(code, 3, "{result:#}\n{stderr}");
    result["data"]["plan"]["id"].as_str().unwrap().to_string()
}

pub(crate) async fn wait_done(ws: &Workspace, id: &str) -> Value {
    let (code, result, stderr) = ork(ws, &["plan", "wait", id, "--timeout", "90"]).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "done", "{result:#}");
    result["data"]["plan"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_order_retried_with_more_context_finishes_the_plan() {
    // f's first job writes the wrong thing; its second, the right one.
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n").then(writes("src/f.txt", "FFF\n")),
        writes("src/g.txt", "GGG\n"),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "orders": [
            order("f", "grunt", "src/f.txt", "FFF", &[]),
            order("g", "b", "src/g.txt", "GGG", &["f"]),
        ]}),
    )
    .await;

    // wait says it waits for you; status says what to do.
    let (code, result, _) = ork(&ws, &["plan", "wait", &id]).await;
    assert_eq!((code, result["status"].as_str()), (3, Some("waiting")));
    let out = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 3);
    assert!(out.stdout.contains("failed_checks"), "{}", out.stdout);
    assert!(
        out.stdout.contains(&format!("ork plan retry {id} f")),
        "{}",
        out.stdout
    );

    let (code, _, stderr) = ork(&ws, &["plan", "retry", &id, "f", "--context", "Write FFF"]).await;
    assert_eq!(code, 0, "{stderr}");
    let state = wait_done(&ws, &id).await;

    let f = &state["orders"][0];
    assert_eq!(f["status"], "merged");
    let jobs = f["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{f}");
    let second = orkestr8r::jobs::JobStore::new(&ws.repo)
        .load_order(jobs[1].as_str().unwrap())
        .unwrap();
    assert!(
        second.context.unwrap_or_default().contains("Write FFF"),
        "the retry's context"
    );
    assert_eq!(state["orders"][1]["status"], "merged");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_with_scope_and_keep_goes_on_from_the_last_jobs_work() {
    // f's first job writes src/f.txt and fails its check (src/extra.txt is missing); its second
    // writes src/extra.txt, which it may change only with --scope, and starts from the first's work.
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "FFF\n").then(writes("src/extra.txt", "XXX\n")),
    ])
    .await;
    let mut f = order("f", "grunt", "src/f.txt", "FFF", &[]);
    f["checks"] = json!([
        "git grep -q --untracked FFF -- src/f.txt",
        "git grep -q --untracked XXX -- src/extra.txt",
    ]);
    // No repair turn: it would take the second job's replies from the one script.
    f["max_repairs"] = json!(0);
    let id = held_plan(&ws, json!({ "orders": [f] })).await;

    let (code, _, stderr) = ork(
        &ws,
        &[
            "plan",
            "retry",
            &id,
            "f",
            "--scope",
            "src/extra.txt",
            "--keep",
        ],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    let state = wait_done(&ws, &id).await;
    let f = &state["orders"][0];
    assert_eq!(f["status"], "merged", "{f:#}");
    let jobs = f["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2, "{f:#}");
    let second = jobs[1].as_str().unwrap();

    // The second job's worktree had the first one's file: its diff has both.
    let (code, result, stderr) = ork(&ws, &["diff", second, "--stat"]).await;
    assert_eq!(code, 0, "{stderr}");
    let stat = result["data"]["diff"].as_str().unwrap_or_default();
    assert!(
        stat.contains("src/f.txt") && stat.contains("src/extra.txt"),
        "{stat}"
    );
    // And it was told what it goes on from.
    let told = job_order(&ws, &jobs[1]).context.unwrap_or_default();
    assert!(told.contains("earlier attempt"), "{told}");
    assert!(told.contains("src/f.txt"), "{told}");
    assert!(told.contains("src/extra.txt"), "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_after_a_passed_job_is_refused() {
    let (ws, _servers) = plan_workspace(vec![rewrites_base("other")]).await;
    let mut breaks = order("breaks", "grunt", "src/base.txt", "other", &[]);
    breaks["checks"] = json!(["git grep -q --untracked other -- src/base.txt"]);
    let id = held_plan(&ws, json!({ "checks": [BASE], "orders": [breaks] })).await;

    let (code, result, _) = ork(&ws, &["plan", "retry", &id, "breaks", "--keep"]).await;
    assert_eq!(code, 1, "{result:#}");
    let error = result["error"].as_str().unwrap_or_default();
    assert!(error.contains("passed"), "{error}");
    assert!(error.contains("leave out --keep"), "{error}");
    // Nothing was sent: the plan still waits.
    let (code, _, _) = ork(&ws, &["plan", "wait", &id]).await;
    assert_eq!(code, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_offers_the_scope_and_keep_retry_when_a_file_was_refused() {
    let (ws, _servers) = plan_workspace(vec![writes("src/f.txt", "nope\n")]).await;
    let id = held_plan(
        &ws,
        json!({ "orders": [order("f", "grunt", "src/f.txt", "FFF", &[])] }),
    )
    .await;
    let state = PlanStore::new(&ws.repo).load(&id).unwrap();
    let job = state.orders[0].job.clone().unwrap();
    let jobs = orkestr8r::jobs::JobStore::new(&ws.repo);
    let mut report = jobs.load_report(&job).unwrap().unwrap();
    report.refused_writes = vec!["src/extra.txt".into(), "src/other.txt".into()];
    jobs.write_report(&job, &report).unwrap();

    let out = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 3);
    assert!(
        out.stdout
            .contains("wanted to change, outside its scope: src/extra.txt, src/other.txt"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains(&format!(
            "ork plan retry {id} f --scope src/extra.txt --scope src/other.txt --keep"
        )),
        "{}",
        out.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_an_order_drops_what_needs_it_and_the_plan_finishes() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n"),
        writes("src/g.txt", "GGG\n"),
        writes("src/h.txt", "HHH\n"),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "orders": [
            order("f", "grunt", "src/f.txt", "FFF", &[]),
            order("g", "b", "src/g.txt", "GGG", &["f"]),
            order("h", "c", "src/h.txt", "HHH", &[]),
        ]}),
    )
    .await;

    let (code, result, stderr) = ork(&ws, &["plan", "drop", &id, "f"]).await;
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(result["data"]["dropped"], json!(["f", "g"]));
    let state = wait_done(&ws, &id).await;

    let statuses: Vec<&str> = state["orders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["dropped", "dropped", "merged"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_added_order_can_be_what_a_retry_needs() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n").then(writes("src/f.txt", "FFF\n")),
        writes("src/fix.txt", "XXX\n"),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "orders": [order("f", "grunt", "src/f.txt", "FFF", &[])] }),
    )
    .await;
    let fix = ws.dir().join("fix.json");
    std::fs::write(
        &fix,
        order("fix", "b", "src/fix.txt", "XXX", &[]).to_string(),
    )
    .unwrap();

    let (code, _, stderr) = ork(&ws, &["plan", "add", &id, fix.to_str().unwrap()]).await;
    assert_eq!(code, 0, "{stderr}");
    let (code, result, _) = ork(&ws, &["plan", "retry", &id, "f", "--needs", "fix"]).await;
    assert_eq!(code, 0, "{result:#}");
    wait_done(&ws, &id).await;

    // f's second job started after fix merged: fix's work is in its base.
    let events: Vec<Value> = json_lines(
        &std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/events.jsonl"))).unwrap(),
    );
    let fix_merged = at(&events, |e| e["event"] == "merge" && e["order"] == "fix");
    let f_again = events
        .iter()
        .rposition(order_event("f", "running"))
        .unwrap();
    assert!(f_again > fix_merged, "{events:#?}");
}

/// `needs: ["tests"]` means all that `each` made of it, also for an order that comes later.
#[tokio::test(flavor = "multi_thread")]
async fn an_order_added_later_can_need_all_that_each_made() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n").then(writes("src/f.txt", "FFF\n")),
        writes("src/x.txt", "XXX\n").then(writes("src/y.txt", "XXX\n")),
        writes("src/last.txt", "LAST\n"),
    ])
    .await;
    let mut many = order("many", "b", "{each.file}", "XXX", &[]);
    many["each"] = json!(["src/x.txt", "src/y.txt"]);
    let held = order("f", "grunt", "src/f.txt", "FFF", &[]);
    let id = held_plan(&ws, json!({ "orders": [held, many] })).await;
    let last = ws.dir().join("last.json");
    let text = order("last", "c", "src/last.txt", "LAST", &["many"]).to_string();
    std::fs::write(&last, text).unwrap();

    let (code, result, _) = ork(&ws, &["plan", "add", &id, last.to_str().unwrap()]).await;
    assert_eq!(code, 0, "{result:#}");
    let retry = ["plan", "retry", &id, "f", "--needs", "many"];
    let (code, result, _) = ork(&ws, &retry).await;
    assert_eq!(code, 0, "{result:#}");

    wait_done(&ws, &id).await;
    let plan = PlanStore::new(&ws.repo).load_plan(&id).unwrap();
    let needs = |id: &str| {
        plan.orders
            .iter()
            .find(|o| o.id == id)
            .unwrap()
            .needs
            .clone()
    };
    assert_eq!(needs("last"), ["many-x", "many-y"]);
    assert_eq!(needs("f"), ["many-x", "many-y"]);

    // Those that are left: one that was dropped is no reason to refuse the rest.
    let file = PlanStore::new(&ws.repo).paths(&id).state;
    let text = std::fs::read_to_string(&file).unwrap();
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let orders = state["orders"].as_array_mut().unwrap();
    orders.iter_mut().find(|o| o["id"] == "many-x").unwrap()["status"] = json!("dropped");
    std::fs::write(&file, state.to_string()).unwrap();
    let text = order("late", "c", "src/last.txt", "LAST", &["many"]).to_string();
    std::fs::write(&last, text).unwrap();
    let (code, result, _) = ork(&ws, &["plan", "add", &id, last.to_str().unwrap()]).await;
    assert_eq!(code, 0, "{result:#}");

    // `each` itself is for a plan's file, and that's what's said.
    let mut wide = order("wide", "c", "{each.file}", "Z", &[]);
    wide["each"] = json!(["src/z.txt"]);
    std::fs::write(&last, wide.to_string()).unwrap();
    let (code, result, _) = ork(&ws, &["plan", "add", &id, last.to_str().unwrap()]).await;
    assert_eq!(code, 1);
    let why = result["error"].as_str().unwrap();
    assert!(why.contains("each: only in a plan's own file"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_move_is_refused_at_once() {
    let (ws, _servers) = plan_workspace(vec![writes("src/f.txt", "nope\n")]).await;
    let id = held_plan(
        &ws,
        json!({ "orders": [order("f", "grunt", "src/f.txt", "FFF", &[])] }),
    )
    .await;

    let (code, result, _) = ork(&ws, &["plan", "retry", &id, "f", "--needs", "nothing"]).await;
    assert_eq!(code, 1);
    let error = result["error"].as_str().unwrap_or_default();
    assert!(error.contains("isn't an order in the plan"), "{result:#}");
    let (code, result, _) = ork(&ws, &["plan", "retry", &id, "nope"]).await;
    assert_eq!(code, 1);
    let error = result["error"].as_str().unwrap_or_default();
    assert!(error.contains("has no order nope"), "{result:#}");
    // Nothing was sent: the plan still waits.
    let (code, _, _) = ork(&ws, &["plan", "wait", &id]).await;
    assert_eq!(code, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_a_running_plan() {
    // The grunt takes its time: the plan is running when it's cancelled.
    let (ws, _servers) = plan_workspace(vec![
        Script::new()
            .delay(60_000)
            .then(writes("src/a.txt", "AAA\n")),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] }),
        &["--detach"],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Until its order runs.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let (_, result, _) = ork(&ws, &["plan", "status", &id]).await;
        if result["data"]["plan"]["orders"][0]["status"] == "running" {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{result:#}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }

    let (code, result, stderr) = ork(&ws, &["plan", "cancel", &id]).await;

    assert_eq!(code, 1, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "error");
    assert_eq!(result["data"]["plan"]["reason"], "cancelled");
}

// --- An environment problem isn't the order's fault (v0.7 T07) -------------------------------------

/// Passes as the plan starts, and after a merge that leaves src/base.txt alone.
const BASE: &str = "git grep -q --untracked base -- src/base.txt";
/// Never passes: what it needs isn't there.
const MISSING: &str = "git grep -q --untracked MISSING -- src/base.txt";

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_check_that_fails_before_any_merge_makes_the_plan_wait() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    let plan = json!({
        "checks": [MISSING],
        // Not for this: another job can't fix what the check needs.
        "auto_retries": 1,
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    // Said before any order was merged, and no order is blamed.
    let result = events.last().unwrap();
    assert_eq!(code, 3, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    let reason = state["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("environment") && reason.contains(MISSING),
        "{reason}"
    );
    assert!(!events.iter().any(|e| e["event"] == "merge"));
    assert_ne!(state["orders"][0]["status"], "held");
    let id = state["id"].as_str().unwrap();
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains("exited 1") && out.stdout.contains("--plan-check"),
        "{}",
        out.stdout
    );

    // Carried on without a fix: the order's work isn't lost, and the failure isn't its own.
    let (code, _, stderr) = ork(&ws, &["plan", "retry", id]).await;
    assert_eq!(code, 0, "{stderr}");
    let (code, waited, _) = ork(&ws, &["plan", "wait", id, "--timeout", "90"]).await;
    assert_eq!(code, 3, "{waited:#}");
    let a = &waited["data"]["plan"]["orders"][0];
    assert_eq!(
        (&a["status"], &a["reason"]),
        (&json!("held"), &json!("environment"))
    );
    assert!(
        a["detail"]
            .as_str()
            .unwrap()
            .contains("without this change too")
    );
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    let merge = format!("next: ork plan merge {id} a, once what the check needs");
    assert!(out.stdout.contains(&merge), "{}", out.stdout);
    // Now it's an order that waits: a retry names it.
    let (code, result, _) = ork(&ws, &["plan", "retry", id]).await;
    assert_eq!(code, 1);
    assert!(
        result["error"].as_str().unwrap().contains("held: a"),
        "{result:#}"
    );

    // The check was the problem: another one, and the job it has.
    let args = ["plan", "merge", id, "a", "--plan-check", BASE];
    let (code, _, stderr) = ork(&ws, &args).await;
    assert_eq!(code, 0, "{stderr}");
    let state = wait_done(&ws, id).await;
    assert_eq!(state["orders"][0]["jobs"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_check_that_the_first_order_is_there_to_fix_doesnt_stop_it() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let a = order("a", "grunt", "src/a.txt", "AAA", &[]);
    let check = a["checks"][0].clone();
    let plan = json!({
        "checks": [check],
        "orders": [a, order("b", "b", "src/b.txt", "BBB", &["a"])],
    });

    let (code, events, stderr) = run_plan(&ws, plan.clone(), &[]).await;

    assert_eq!(code, 0, "{:#}\n{stderr}", events.last().unwrap());
    let warned = |e: &Value| e["event"] == "warning" && e["code"] == "plan_check_failing";
    assert!(events.iter().any(warned), "{events:#?}");

    // With b beside it, either may merge first, and b doesn't fix it.
    let mut side_by_side = plan;
    side_by_side["orders"][1]["needs"] = json!([]);
    let (code, events, _) = run_plan(&ws, side_by_side, &[]).await;
    assert_eq!(code, 3, "{:#}", events.last().unwrap());

    // Nor is a plan done while its check fails, because nothing is left to do.
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    for order in ["a", "b"] {
        let (code, _, stderr) = ork(&ws, &["plan", "drop", &id, order]).await;
        assert_eq!(code, 0, "{stderr}");
    }
    let (code, waited, _) = ork(&ws, &["plan", "wait", &id, "--timeout", "90"]).await;
    assert_eq!(code, 3, "{waited:#}");
    let reason = waited["data"]["plan"]["reason"].as_str().unwrap();
    assert!(reason.starts_with("environment"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_breaks_the_plans_check_is_held_for_it_and_its_job_can_be_merged_again() {
    let (ws, _servers) =
        plan_workspace(vec![rewrites_base("other"), writes("src/f.txt", "nope\n")]).await;
    let id = held_plan(
        &ws,
        json!({ "checks": [BASE], "orders": [
            order("breaks", "grunt", "src/base.txt", "other", &[]),
            order("f", "b", "src/f.txt", "FFF", &[]),
        ]}),
    )
    .await;
    let (_, result, _) = ork(&ws, &["plan", "status", &id]).await;
    let held = &result["data"]["plan"]["orders"];
    assert_eq!(held[0]["reason"], "plan_checks");
    assert_eq!(held[1]["reason"], "failed_checks");

    // Only a job that passed can be merged again, and only as it is.
    let refused = async |args: &[&str], why: &str| {
        let mut all = vec!["plan", "retry", id.as_str()];
        all.extend(args);
        let (code, result, _) = ork(&ws, &all).await;
        assert_eq!(code, 1, "{result:#}");
        let error = result["error"].as_str().unwrap_or_default();
        assert!(error.contains(why), "{error}");
    };
    refused(&["f", "--same-job"], "only a job that passed").await;
    refused(&["breaks", "--same-job", "--context", "x"], "as it is").await;
    refused(&["breaks", "--plan-check", "rm -rf x"], "rm -rf x").await;
    refused(&["--same-job"], "name the held order").await;

    let (code, _, stderr) = ork(&ws, &["plan", "drop", &id, "f"]).await;
    assert_eq!(code, 0, "{stderr}");
    let other = "git grep -q --untracked other -- src/base.txt";
    let args = ["plan", "merge", &id, "breaks", "--plan-check", other];
    let (code, _, stderr) = ork(&ws, &args).await;
    assert_eq!(code, 0, "{stderr}");
    let state = wait_done(&ws, &id).await;
    let breaks = &state["orders"][0];
    assert_eq!(breaks["status"], "merged");
    assert_eq!(breaks["jobs"].as_array().unwrap().len(), 1, "{breaks}");
}

/// A job that passed and is held for what it broke: what someone mends in its folder is merged with it, committed or not.
#[tokio::test(flavor = "multi_thread")]
async fn a_passed_order_mended_in_its_folder_is_merged_with_that() {
    for committed in [false, true] {
        let (ws, _servers) = plan_workspace(vec![rewrites_base("other")]).await;
        let breaks = order("breaks", "grunt", "src/base.txt", "other", &[]);
        let id = held_plan(&ws, json!({ "checks": [BASE], "orders": [breaks] })).await;
        let job = PlanStore::new(&ws.repo).load(&id).unwrap().orders[0]
            .job
            .clone()
            .unwrap();
        let folder = ws.repo.join(".ork/worktrees").join(&job);
        std::fs::write(folder.join("src/base.txt"), "base and other\n").unwrap();
        if committed {
            // Later than the job's end, in whole seconds.
            let later = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=me",
                    "-c",
                    "user.email=me@example.com",
                    "commit",
                    "-qam",
                    "mended",
                ])
                .env("GIT_COMMITTER_DATE", "2099-01-01T00:00:00Z")
                .current_dir(&folder)
                .status();
            assert!(later.unwrap().success());
        }

        let (code, result, stderr) = ork(&ws, &["plan", "merge", &id, "breaks"]).await;

        assert_eq!(code, 0, "{result:#}\n{stderr}");
        let state = wait_done(&ws, &id).await;
        assert_eq!(state["orders"][0]["jobs"].as_array().unwrap().len(), 1);
        let landed = git(&ws.repo, &["show", &format!("ork/{id}:src/base.txt")]);
        assert_eq!(landed.trim(), "base and other");
        let store = orkestr8r::jobs::JobStore::new(&ws.repo);
        assert!(
            store.load_report(&job).unwrap().unwrap().rechecked,
            "its checks ran again"
        );
        let (_, refused, _) = ork(&ws, &["plan", "merge", &id, "breaks"]).await;
        let error = refused["error"].as_str().unwrap_or_default();
        assert!(error.contains("only a held order can be merged"), "{error}");
    }
}

// Its check is ork-testtool's sleep, which is only built with --features testtool.
#[cfg(feature = "testtool")]
#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_a_plan_check_too() {
    let (mut ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    allow_testtool(&mut ws);
    let plan = json!({
        "checks": ["ork-testtool sleep 120"],
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });
    let (code, events, stderr) = run_plan(&ws, plan, &["--detach"]).await;
    assert_eq!(code, 0, "{stderr}");
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Once its order started, the plan's check runs.
    let log = ws.repo.join(format!(".ork/plans/{id}/events.jsonl"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !std::fs::read_to_string(&log).is_ok_and(|text| text.contains("running")) {
        assert!(std::time::Instant::now() < deadline, "its order never ran");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    let (code, result, stderr) = ork(&ws, &["plan", "cancel", &id]).await;

    assert_eq!(code, 1, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["plan"]["reason"], "cancelled", "{stderr}");
}

// --- recover: a plan fixes a broken merge by itself (v0.7 T08) -------------------------------------

/// The order a plan's job got.
fn job_order(ws: &Workspace, job: &Value) -> orkestr8r::orders::Order {
    orkestr8r::jobs::JobStore::new(&ws.repo)
        .load_order(job.as_str().unwrap())
        .unwrap()
}

/// Sets `signal` once `order` of the workspace's plan is `status`.
fn when(ws: &Workspace, order: &'static str, status: OrderStatus, signal: Signal) {
    let plans = PlanStore::new(&ws.repo);
    std::thread::spawn(move || {
        for _ in 0..3_000 {
            let listed = plans.list().unwrap_or_default();
            let is = |plan: &PlanState| plan.order(order).is_some_and(|o| o.status == status);
            if listed.iter().any(is) {
                signal.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn with_recover_an_order_that_breaks_the_merge_runs_again_told_what_broke() {
    let side_is_in = Signal::default();
    let (ws, _servers) = plan_workspace(vec![
        // Its first job drops `base`, which the plan's check wants; its second keeps it. The first
        // takes a while: `side` merges meanwhile.
        Script::new()
            .until(&side_is_in)
            .then(rewrites_base("other"))
            // What it broke may be in what the others changed: it can go there too now.
            .then(
                Script::new()
                    .tool_call("read_file", json!({ "path": "src/side.txt" }))
                    .tool_call(
                        "edit_file",
                        json!({ "path": "src/side.txt", "old": "SIDE", "new": "SIDE, other" }),
                    ),
            )
            .then(rewrites_base("base other")),
        writes("src/side.txt", "SIDE\n"),
    ])
    .await;
    when(&ws, "side", OrderStatus::Merged, side_is_in);
    let mut breaks = order("breaks", "grunt", "src/base.txt", "other", &[]);
    breaks["context"] = json!("Keep it short.");
    let plan = json!({
        "checks": [BASE],
        "auto_retries": 1,
        "orders": [breaks, order("side", "b", "src/side.txt", "SIDE", &[])],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    let breaks = &state["orders"][0];
    assert_eq!(breaks["status"], "merged");
    assert_eq!(breaks["recovered"], 1);
    assert!(breaks["reason"].is_null(), "{breaks:#}");
    let jobs = breaks["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    let again = events
        .iter()
        .rfind(|e| order_event("breaks", "running")(e))
        .unwrap();
    assert_eq!(again["reason"], "recover");
    // What the second job is told: its own context, what broke, the last change, what else landed.
    let again = job_order(&ws, &jobs[1]);
    assert_eq!(again.write_scope, ["src/base.txt", "src/side.txt"]);
    assert!(again.checks.iter().any(|c| c == BASE), "{:?}", again.checks);
    let context = again.context.unwrap();
    for part in [
        "Keep it short.",
        "exited 1 after the merge",
        "+other",
        "- side: Write src/side.txt",
        "is one of your checks now",
    ] {
        assert!(context.contains(part), "no {part:?} in:\n{context}");
    }
    // The plan's order itself is as it was given.
    let id = state["id"].as_str().unwrap();
    let kept = PlanStore::new(&ws.repo).load_plan(id).unwrap();
    assert_eq!(
        kept.orders[0].order.context.as_deref(),
        Some("Keep it short.")
    );
    assert_eq!(kept.orders[0].order.write_scope, ["src/base.txt"]);
}

/// Its next job starts from the branch as it is then, so what lands after the break counts as well.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_may_change_what_was_merged_after_the_break_too() {
    let it_broke = Signal::default();
    let (ws, _servers) = plan_workspace(vec![
        rewrites_base("other").then(rewrites_base("base other")),
        Script::new()
            .until(&it_broke)
            .then(writes("src/side.txt", "SIDE\n")),
    ])
    .await;
    when(&ws, "breaks", OrderStatus::Held, it_broke);
    let id = held_plan(
        &ws,
        json!({ "checks": [BASE], "orders": [
            order("breaks", "grunt", "src/base.txt", "other", &[]),
            order("side", "b", "src/side.txt", "SIDE", &[]),
        ]}),
    )
    .await;

    let (code, _, stderr) = ork(&ws, &["plan", "retry", &id, "breaks"]).await;
    assert_eq!(code, 0, "{stderr}");
    let state = wait_done(&ws, &id).await;
    let last = &state["orders"][0]["job"];
    assert_eq!(
        job_order(&ws, last).write_scope,
        ["src/base.txt", "src/side.txt"]
    );
}

/// The chief's retry gets the same: its job would meet the same wall.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_a_broken_merge_may_change_what_the_others_changed() {
    let side_is_in = Signal::default();
    let (ws, _servers) = plan_workspace(vec![
        Script::new()
            .until(&side_is_in)
            .then(rewrites_base("other"))
            .then(rewrites_base("another other"))
            .then(rewrites_base("base other")),
        writes("src/side.txt", "SIDE\n"),
    ])
    .await;
    when(&ws, "side", OrderStatus::Merged, side_is_in);
    let id = held_plan(
        &ws,
        json!({ "checks": [BASE], "orders": [
            order("breaks", "grunt", "src/base.txt", "other", &[]),
            order("side", "b", "src/side.txt", "SIDE", &[]),
        ]}),
    )
    .await;

    // This one still breaks it, and its own checks say so: nothing to merge and undo.
    let (code, _, stderr) = ork(&ws, &["plan", "retry", &id, "breaks"]).await;
    assert_eq!(code, 0, "{stderr}");
    let (code, waited, _) = ork(&ws, &["plan", "wait", &id, "--timeout", "90"]).await;
    assert_eq!(code, 3, "{waited:#}");
    let breaks = &waited["data"]["plan"]["orders"][0];
    assert_eq!(breaks["reason"], "failed_checks");
    let again = job_order(&ws, &breaks["job"]);
    assert_eq!(again.write_scope, ["src/base.txt", "src/side.txt"]);
    assert_eq!(again.checks.last().unwrap(), BASE);

    // A check the plan no longer has is none of the job's either.
    let other = "git grep -q --untracked other -- src/base.txt";
    let args = ["plan", "retry", &id, "breaks", "--plan-check", other];
    let (code, _, stderr) = ork(&ws, &args).await;
    assert_eq!(code, 0, "{stderr}");
    let state = wait_done(&ws, &id).await;
    let last = job_order(
        &ws,
        state["orders"][0]["jobs"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
    );
    assert!(!last.checks.iter().any(|c| c == BASE), "{:?}", last.checks);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_breaks_the_merge_again_is_held() {
    let (ws, _servers) = plan_workspace(vec![
        rewrites_base("other").then(rewrites_base("another other")),
    ])
    .await;
    let plan = json!({
        "checks": [BASE],
        "orders": [order("breaks", "grunt", "src/base.txt", "other", &[])],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &["--auto-retries", "1"]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 3, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    let breaks = &state["orders"][0];
    // The second runs the plan's check itself, so it never got to the merge.
    assert_eq!(
        (&breaks["status"], &breaks["reason"]),
        (&json!("held"), &json!("failed_checks"))
    );
    assert_eq!(breaks["recovered"], 1);
    let first = breaks["jobs"][0].as_str().unwrap();
    let id = state["id"].as_str().unwrap();
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains(&format!("once (before: job {first})")),
        "{}",
        out.stdout
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verifiers_finding_is_recovered_from_with_its_test() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n").then(writes("src/a.txt", "AAA better\n")),
        // The verifier breaks the order's check the first time, and finds nothing the second.
        Script::new()
            .tool_call(
                "edit_file",
                json!({ "path": "src/a.txt", "old": "AAA", "new": "FINDING" }),
            )
            .tool_call("finish", json!({ "summary": "found one" }))
            .then(Script::new().tool_call("finish", json!({ "summary": "nothing" }))),
    ])
    .await;
    let plan = json!({
        "verify": { "role": "b" },
        "auto_retries": 2,
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let a = &result["data"]["plan"]["orders"][0];
    assert_eq!(a["recovered"], 1);
    assert_eq!(
        a["verifiers"].as_array().unwrap().len(),
        2,
        "verified again"
    );
    let context = job_order(&ws, &a["jobs"][1]).context.unwrap();
    assert!(
        context.contains("wrote a test that fails") && context.contains("+FINDING"),
        "{context}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_stopped_before_the_new_job_started_starts_it_once() {
    let (ws, _servers) = plan_workspace(vec![
        rewrites_base("other").then(rewrites_base("base other")),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "checks": [BASE], "orders": [
            order("breaks", "grunt", "src/base.txt", "other", &[]),
        ]}),
    )
    .await;
    // As if its process died right after it decided to try again.
    let store = PlanStore::new(&ws.repo);
    let mut plan = store.load_plan(&id).unwrap();
    plan.auto_retries = 1;
    store.save_plan(&id, &plan).unwrap();
    let mut state = store.load(&id).unwrap();
    state.status = orkestr8r::plans::PlanStatus::Running;
    state.orders[0].status = orkestr8r::plans::OrderStatus::Pending;
    state.orders[0].recovered = 1;
    state.orders[0].recovery = Some("What broke.".into());
    store.save(&mut state).unwrap();

    let (code, result, stderr) = ork(&ws, &["plan", "resume", &id]).await;

    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let breaks = &result["data"]["plan"]["orders"][0];
    assert_eq!(breaks["recovered"], 1);
    assert_eq!(breaks["jobs"].as_array().unwrap().len(), 2);
    assert!(breaks["recovery"].is_null());
    let context = job_order(&ws, &breaks["jobs"][1]).context.unwrap();
    assert_eq!(context, "What broke.");
}

#[tokio::test]
async fn a_plan_says_the_most_it_can_cost_and_refuses_more_than_two_recoveries() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let mut a = order("a", "grunt", "src/a.rs", "x", &[]);
    a["max_cost"] = json!(0.1);
    a["verify"] = json!(true);
    let b = order("b", "grunt", "src/b.rs", "x", &[]);
    let check = async |recover: u32| {
        let file = ws.dir().join("plan.json");
        let plan = json!({ "auto_retries": recover, "orders": [a, b] });
        std::fs::write(&file, plan.to_string()).unwrap();
        run_cli(
            &["plan", "check", file.to_str().unwrap()],
            &ws.repo,
            ws.env.clone(),
        )
        .await
    };

    // Two jobs, each with its verifier.
    let out = check(1).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("at most $0.40 for 1 order") && out.stdout.contains("1 more have no"),
        "{}",
        out.stdout
    );
    let out = check(3).await;
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("auto_retries: 0 to 2"),
        "{}",
        out.stderr
    );
}

// --- Landing a plan (T05) ------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_done_plan_applies_like_a_job() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let (code, events, _) = run_plan(
        &ws,
        json!({ "name": "two", "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
        ]}),
        &[],
    )
    .await;
    assert_eq!(code, 0);
    let state = events.last().unwrap()["data"]["plan"].clone();
    let id = state["id"].as_str().unwrap();

    let (code, result, stderr) = ork(&ws, &["plan", "apply", id]).await;

    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["mode"], "merge");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/a.txt")).unwrap(),
        "AAA\n"
    );
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/b.txt")).unwrap(),
        "BBB\n"
    );
    let subject = git(&ws.repo, &["log", "-1", "--format=%s"]);
    assert_eq!(subject.trim(), format!("ork plan {id}: two"));
    // The plan and its jobs are applied; their worktrees and branches are gone.
    let (_, listed, _) = ork(&ws, &["plan", "list"]).await;
    assert_eq!(listed["data"]["plans"][0]["status"], "applied");
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    for o in state["orders"].as_array().unwrap() {
        let job = o["job"].as_str().unwrap();
        assert_eq!(
            store.load(job).unwrap().status,
            orkestr8r::orders::JobStatus::Applied
        );
        assert!(!ws.repo.join(format!(".ork/worktrees/{job}")).exists());
    }
    let branches = git(&ws.repo, &["branch", "--list", "ork/*"]);
    assert_eq!(branches.trim(), "", "{branches}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_that_landed_is_applied_when_a_folder_cant_go() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let (code, events, _) = run_plan(
        &ws,
        json!({ "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
        ]}),
        &[],
    )
    .await;
    assert_eq!(code, 0);
    let state = events.last().unwrap()["data"]["plan"].clone();
    let id = state["id"].as_str().unwrap();
    let job = |n: usize| state["orders"][n]["job"].as_str().unwrap();
    // Git won't remove a locked worktree, as Windows won't remove a folder a program is in (#216).
    let held = ws.repo.join(format!(".ork/worktrees/{}", job(0)));
    git(&ws.repo, &["worktree", "lock", held.to_str().unwrap()]);

    let out = run_cli(&["plan", "apply", id, "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let warning = json_lines(&out.stdout)
        .into_iter()
        .find(|e| e["code"] == "worktree_left")
        .unwrap_or_else(|| panic!("no warning:\n{}", out.stdout));
    assert!(warning["message"].as_str().unwrap().contains(job(0)));
    let (_, listed, _) = ork(&ws, &["plan", "list"]).await;
    assert_eq!(listed["data"]["plans"][0]["status"], "applied");
    // The rest is tidied up all the same.
    assert!(!ws.repo.join(format!(".ork/worktrees/{}", job(1))).exists());
    let branches = git(&ws.repo, &["branch", "--list", &format!("ork/{id}")]);
    assert_eq!(branches.trim(), "", "{branches}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_that_conflicts_with_your_branch_says_how_to_land_it() {
    let (ws, _servers) = plan_workspace(vec![rewrites_base("plan")]).await;
    let (code, events, _) = run_plan(
        &ws,
        json!({ "orders": [order("a", "grunt", "src/base.txt", "plan", &[])] }),
        &[],
    )
    .await;
    assert_eq!(code, 0);
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Yours changed the same line meanwhile.
    ws.write("src/base.txt", "yours\n");
    ws.commit("yours");

    let (code, result, _) = ork(&ws, &["plan", "apply", &id]).await;
    assert_eq!(code, 1);
    let error = result["error"].as_str().unwrap_or_default();
    assert!(
        error.contains(&format!("git merge ork/{id}")) && error.contains("src/base.txt"),
        "{error}"
    );

    // As it says: merged by hand (ours here), committed, then applied again to close the plan.
    let branch = format!("ork/{id}");
    git(
        &ws.repo,
        &["merge", "-q", "-s", "ours", "-m", "by hand", &branch],
    );
    let (code, result, stderr) = ork(&ws, &["plan", "apply", &id]).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let (_, listed, _) = ork(&ws, &["plan", "list"]).await;
    assert_eq!(listed["data"]["plans"][0]["status"], "applied");
    let branches = git(&ws.repo, &["branch", "--list", "ork/*"]);
    assert_eq!(branches.trim(), "", "{branches}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_plan_applies_only_with_force_and_discard_drops_it_all() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n"),
        writes("src/h.txt", "HHH\n"),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "orders": [
            order("f", "grunt", "src/f.txt", "FFF", &[]),
            order("h", "b", "src/h.txt", "HHH", &[]),
        ]}),
    )
    .await;

    let (code, result, _) = ork(&ws, &["plan", "apply", &id]).await;
    assert_eq!(code, 1);
    let error = result["error"].as_str().unwrap_or_default();
    assert!(error.contains("--force"), "{result:#}");

    // Discard instead: the branch, the merge worktree and the jobs' worktrees go.
    let (code, result, stderr) = ork(&ws, &["plan", "discard", &id]).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert!(!ws.repo.join(format!(".ork/plans/{id}/merge")).exists());
    let branches = git(&ws.repo, &["branch", "--list", "ork/*"]);
    assert_eq!(branches.trim(), "", "{branches}");
    let worktrees = std::fs::read_dir(ws.repo.join(".ork/worktrees"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(worktrees, 0);
    assert!(!ws.repo.join("src/h.txt").exists(), "nothing landed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_plan_with_force_lands_what_is_merged() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/f.txt", "nope\n"),
        writes("src/h.txt", "HHH\n"),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "orders": [
            order("f", "grunt", "src/f.txt", "FFF", &[]),
            order("h", "b", "src/h.txt", "HHH", &[]),
        ]}),
    )
    .await;

    let (code, result, stderr) = ork(&ws, &["plan", "apply", &id, "--force", "--squash"]).await;

    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["mode"], "squash");
    assert_eq!(
        std::fs::read_to_string(ws.repo.join("src/h.txt")).unwrap(),
        "HHH\n"
    );
    assert!(
        !ws.repo.join("src/f.txt").exists(),
        "the held order's work isn't merged"
    );
}

// --- The waiting pause in a plan (T08) -----------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_asks_makes_the_plan_wait_and_the_answer_finishes_it() {
    let (ws, _servers) = plan_workspace(vec![
        Script::new()
            .tool_call("ask", json!({ "question": "Which content?" }))
            .then(writes("src/a.txt", "AAA\n")),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({ "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
        ]}),
    )
    .await;
    // Whoever waited reads the question there, not only that there is one.
    let out = run_cli(&["plan", "wait", &id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains("asks: Which content?"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("next: ork answer "), "{}", out.stdout);
    let (_, result, _) = ork(&ws, &["plan", "status", &id]).await;
    let plan = &result["data"]["plan"];
    assert_eq!(plan["reason"], "asks: a", "{plan:#}");
    let a = &plan["orders"][0];
    assert_eq!(a["status"], "waiting");
    assert_eq!(a["detail"], "Which content?");
    assert_eq!(plan["orders"][1]["status"], "merged");

    let job = a["job"].as_str().unwrap();
    let (code, result, stderr) = ork(&ws, &["answer", job, "AAA"]).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");

    let state = wait_done(&ws, &id).await;
    assert_eq!(state["orders"][0]["status"], "merged");
}

// --- Verifiers in a plan (T09) -------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_verifier_that_finds_something_holds_the_order() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        // The verifier (role b) breaks the order's check.
        Script::new()
            .tool_call(
                "edit_file",
                json!({ "path": "src/a.txt", "old": "AAA", "new": "nope" }),
            )
            .tool_call("finish", json!({ "summary": "found one" })),
    ])
    .await;
    let id = held_plan(
        &ws,
        json!({
            "verify": { "role": "b" },
            "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
        }),
    )
    .await;

    let (_, result, _) = ork(&ws, &["plan", "status", &id]).await;
    let a = &result["data"]["plan"]["orders"][0];
    assert_eq!(a["status"], "held", "{a:#}");
    assert_eq!(a["reason"], "verifier");
    assert!(a["detail"].as_str().unwrap().contains("src/a.txt"), "{a:#}");
    assert_eq!(a["verifiers"].as_array().unwrap().len(), 1);
    // The same job can't be merged past the verifier's test.
    for same in [
        &["plan", "merge", &id, "a"][..],
        &["plan", "retry", &id, "a", "--same-job"],
    ] {
        let (code, refused, _) = ork(&ws, same).await;
        assert_eq!(code, 1);
        let error = refused["error"].as_str().unwrap_or_default();
        assert!(error.contains("a verifier's test fails"), "{error}");
    }
    // Nothing merged: the branch is where it started.
    let state = &result["data"]["plan"];
    let base = state["base_sha"].as_str().unwrap();
    let tip = git(&ws.repo, &["rev-parse", &format!("ork/{id}")]);
    assert_eq!(tip.trim(), base);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verifier_that_finds_nothing_lets_the_order_merge() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        Script::new().tool_call("finish", json!({ "summary": "it holds" })),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "orders": [{
                "id": "a", "role": "grunt", "goal": "Write src/a.txt",
                "write_scope": ["src/a.txt"],
                "checks": ["git grep -q --untracked AAA -- src/a.txt"],
                "verify": { "role": "b" },
            }],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "done");
    let verify = &events[at(&events, |e| e["event"] == "verify")];
    assert_eq!(verify["verdict"], "held_up");
    assert!(at(&events, order_event("a", "verifying")) < at(&events, order_event("a", "merged")));
}

// --- Reviews in a plan (v0.9 T05) -----------------------------------------------------------------

/// A reviewer that hands in `answer` in a JSON block.
fn hands_in(answer: &Value) -> Script {
    let answer = serde_json::to_string_pretty(answer).unwrap();
    Script::new().tool_call(
        "finish",
        json!({ "summary": format!("Here it is.\n\n```json\n{answer}\n```") }),
    )
}

/// A reviewer that hands in one finding on line 1 of `path`.
fn finds_one(path: &str) -> Script {
    hands_in(&json!({
        "findings": [{ "path": path, "line": 1, "what": "worth a look", "case": "it shows on the first line" }],
        "checked": "Read the change.",
    }))
}

/// A reviewer that hands in no findings.
fn finds_nothing() -> Script {
    hands_in(&json!({ "findings": [], "checked": "Read the change; it holds." }))
}

/// A reviewer that never hands in a valid answer: three bad tries, then it gave up.
fn gives_up_review() -> Script {
    let bad = hands_in(&json!({ "findings": [], "checked": "" }));
    bad.clone().then(bad.clone()).then(bad)
}

#[tokio::test(flavor = "multi_thread")]
async fn reviews_findings_are_numbered_over_the_whole_plan() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
        finds_one("src/a.txt").then(finds_one("src/b.txt")),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "c", "prove": false },
            "defaults": { "max_cost": 0.2 },
            "orders": [
                order("a", "grunt", "src/a.txt", "AAA", &[]),
                order("b", "b", "src/b.txt", "BBB", &["a"]),
            ],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "done");
    let state = &result["data"]["plan"];
    let findings = state["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2, "{state:#}");
    // Numbered by place in the list: the first review event's job is findings[0]'s.
    let review_events: Vec<&Value> = events.iter().filter(|e| e["event"] == "review").collect();
    assert_eq!(review_events.len(), 2);
    assert_eq!(review_events[0]["review_job"], findings[0]["job"]);
    assert_eq!(review_events[1]["review_job"], findings[1]["job"]);
    assert_eq!(review_events[0]["findings"], json!(1));
    assert_eq!(review_events[0]["no_answer"], json!(false));
    let mut orders: Vec<&str> = findings
        .iter()
        .map(|f| f["order"].as_str().unwrap())
        .collect();
    orders.sort_unstable();
    assert_eq!(orders, ["a", "b"]);
    for f in findings {
        assert_eq!(
            f["path"],
            format!("src/{}.txt", f["order"].as_str().unwrap())
        );
        assert_eq!(f["line"], json!(1));
    }
    assert!(
        state
            .get("unreviewed")
            .is_none_or(|u| u.as_array().unwrap().is_empty())
    );
    // For people: numbered, with the order; the case when it is asked for.
    let id = state["id"].as_str().unwrap();
    let first = &findings[0];
    let line = format!(
        "  1  {}  {}:1  worth a look\n",
        first["order"].as_str().unwrap(),
        first["path"].as_str().unwrap()
    );
    let case = "      it shows on the first line\n";
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains(&line) && !out.stdout.contains(case),
        "{}",
        out.stdout
    );
    let full = ["plan", "status", id, "--findings"];
    let out = run_cli(&full, &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains(&format!("{line}{case}")),
        "{}",
        out.stdout
    );
    for o in state["orders"].as_array().unwrap() {
        assert_eq!(o["reviews"].as_array().unwrap().len(), 1);
        // The order's budget goes for its review too.
        let review = orkestr8r::jobs::JobStore::new(&ws.repo)
            .load_order(o["reviews"][0].as_str().unwrap())
            .unwrap();
        assert_eq!(review.max_cost, Some(0.2));
        let report = orkestr8r::jobs::JobStore::new(&ws.repo)
            .load_report(o["job"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(report.review.unwrap().findings.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_needs_the_reviewed_one_starts_before_the_review_ends() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
        Script::new().delay(3_000).then(finds_nothing()),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "c" },
            "orders": [
                order("a", "grunt", "src/a.txt", "AAA", &[]),
                order("b", "b", "src/b.txt", "BBB", &["a"]),
            ],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert!(
        at(&events, order_event("b", "running")) < at(&events, |e| e["event"] == "review"),
        "b waited for the review: {events:#?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_with_a_slow_review_is_not_done_until_it_is_in() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        Script::new().delay(2_000).then(finds_one("src/a.txt")),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "b" },
            "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "done");
    assert_eq!(
        result["data"]["plan"]["findings"].as_array().unwrap().len(),
        1
    );
    assert!(at(&events, |e| e["event"] == "review") < events.len() - 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_that_gives_up_leaves_the_plan_done_and_says_so() {
    let (ws, _servers) =
        plan_workspace(vec![writes("src/a.txt", "AAA\n"), gives_up_review()]).await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "b" },
            "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["status"], "done");
    let state = &result["data"]["plan"];
    assert_eq!(state["unreviewed"], json!(["a"]));
    assert!(
        state
            .get("findings")
            .is_none_or(|f| f.as_array().unwrap().is_empty())
    );
    let review = &events[at(&events, |e| e["event"] == "review")];
    assert_eq!(review["no_answer"], json!(true));
    let id = state["id"].as_str().unwrap();
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains("no review of a: it gave no answer")
            && !out.stdout.contains("nothing found"),
        "{}",
        out.stdout
    );
    assert_eq!(review["findings"], json!(0));
    assert!(
        events
            .iter()
            .any(|e| { e["event"] == "warning" && e["code"] == "review_no_answer" })
    );
    let report = orkestr8r::jobs::JobStore::new(&ws.repo)
        .load_report(state["orders"][0]["job"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(report.review.unwrap().no_answer.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_review_picks_another_model_than_the_authors() {
    let servers = [
        FakeModelServer::with_models(writes("src/a.txt", "AAA\n"), &["m0"]).await,
        FakeModelServer::with_models(finds_nothing(), &["m1"]).await,
        FakeModelServer::with_models(finds_nothing(), &["m2"]).await,
    ];
    let ws = Workspace::with_config(json!({
        "servers": {
            "s0": { "url": servers[0].base_url() },
            "s1": { "url": servers[1].base_url() },
            "s2": { "url": servers[2].base_url() },
        },
        "roles": {
            "grunt": { "server": "s0", "model": "m0" },
            "b": { "server": "s1", "model": "m1" },
            "c": { "server": "s2", "model": "m2" },
        },
        "routing": { "pool": ["grunt", "b", "c"] },
        "allow_commands": ["git grep"],
    }));
    ws.write("src/base.txt", "base\n");
    ws.commit("initial");

    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": true,
            "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let review = result["data"]["plan"]["orders"][0]["reviews"][0]
        .as_str()
        .unwrap();
    let state = orkestr8r::jobs::JobStore::new(&ws.repo)
        .load(review)
        .unwrap();
    assert_eq!(state.role.as_deref(), Some("b"));
    assert_ne!(state.model.as_deref(), Some("m0"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_review_is_told_which_orders_arent_in_yet() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
        finds_nothing(),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "c" },
            "orders": [
                order("a", "grunt", "src/a.txt", "AAA", &[]),
                order("b", "b", "src/b.txt", "BBB", &["a"]),
            ],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let review = result["data"]["plan"]["orders"][0]["reviews"][0]
        .as_str()
        .unwrap();
    let context = job_order(&ws, &json!(review)).context.unwrap();
    assert!(context.contains("- b: Write src/b.txt"), "{context}");
    assert!(!context.contains("- a:"), "{context}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_plan_cancels_its_running_review() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        Script::new().delay(60_000).then(finds_nothing()),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "b" },
            "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
        }),
        &["--detach"],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Wait until the review job exists, then cancel.
    let plans = orkestr8r::plans::PlanStore::new(&ws.repo);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let review = loop {
        let state = plans.load(&id).unwrap();
        if let Some(review) = state.orders[0].reviews.first() {
            break review.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the review never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };

    let (code, result, stderr) = ork(&ws, &["plan", "cancel", &id]).await;

    assert_eq!(code, 1, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["plan"]["reason"], "cancelled");
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let job = loop {
        let job = store.load(&review).unwrap();
        if !job.status.is_live() {
            break job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the review never stopped"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    assert_eq!(job.status, orkestr8r::orders::JobStatus::Error);
    assert!(
        job.reason
            .as_deref()
            .unwrap_or_default()
            .contains("cancelled")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn applying_the_plan_leaves_no_worktree_of_a_review() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n"), finds_nothing()]).await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "review": { "role": "b" },
            "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
        }),
        &[],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    let state = events.last().unwrap()["data"]["plan"].clone();
    let id = state["id"].as_str().unwrap();
    let review = state["orders"][0]["reviews"][0]
        .as_str()
        .unwrap()
        .to_string();

    let (code, result, stderr) = ork(&ws, &["plan", "apply", id]).await;

    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert!(!ws.repo.join(format!(".ork/worktrees/{review}")).exists());
    assert_eq!(
        orkestr8r::jobs::JobStore::new(&ws.repo)
            .load(&review)
            .unwrap()
            .status,
        orkestr8r::orders::JobStatus::Discarded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn review_from_defaults_and_an_orders_own_false() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n").then(finds_nothing()),
    ])
    .await;
    let (code, events, stderr) = run_plan(
        &ws,
        json!({
            "defaults": { "review": { "role": "b" } },
            "orders": [
                { "id": "a", "role": "grunt", "goal": "Write src/a.txt",
                  "write_scope": ["src/a.txt"],
                  "checks": ["git grep -q --untracked AAA -- src/a.txt"],
                  "max_repairs": 0, "review": false },
                order("b", "b", "src/b.txt", "BBB", &[]),
            ],
        }),
        &[],
    )
    .await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    assert!(state["orders"][0].get("reviews").is_none());
    assert_eq!(state["orders"][1]["reviews"].as_array().unwrap().len(), 1);
    assert!(
        state
            .get("unreviewed")
            .is_none_or(|u| u.as_array().unwrap().is_empty())
    );
}

// --- in_order and is_plan_id ----------------------------------------------------------------------

fn plan_from(orders: Value) -> orkestr8r::plans::Plan {
    serde_json::from_value(json!({ "orders": orders })).unwrap()
}

fn ids<'a>(orders: &[&'a orkestr8r::plans::PlanOrder]) -> Vec<&'a str> {
    orders.iter().map(|o| o.id.as_str()).collect()
}

#[test]
fn in_order_puts_every_order_after_what_it_needs() {
    let plan = plan_from(json!([
        { "id": "c", "goal": "g", "needs": ["a"] },
        { "id": "b", "goal": "g" },
        { "id": "a", "goal": "g" },
    ]));
    // c waits for a; among b and a, the plan's own order picks b first.
    assert_eq!(ids(&in_order(&plan)), vec!["b", "a", "c"]);
}

#[test]
fn in_order_keeps_the_plan_order_when_nothing_is_needed() {
    let plan = plan_from(json!([
        { "id": "a", "goal": "g" },
        { "id": "b", "goal": "g" },
        { "id": "c", "goal": "g" },
    ]));
    assert_eq!(ids(&in_order(&plan)), vec!["a", "b", "c"]);
}

#[test]
fn is_plan_id_takes_p_and_a_job_like_id() {
    assert!(is_plan_id("p-k7f2"));
    assert!(!is_plan_id("k7f2"));
    assert!(!is_plan_id("p-"));
    assert!(!is_plan_id("p-K7F2"));
    assert!(!is_plan_id("q-k7f2"));
}

fn request_store() -> (tempfile::TempDir, PlanStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = PlanStore::new(dir.path());
    (dir, store)
}

fn drop_a() -> Request {
    Request::Drop { order: "a".into() }
}

fn retry_b() -> Request {
    Request::Retry {
        order: "b".into(),
        role: None,
        context: None,
        needs: vec![],
        same_job: false,
        fixed: false,
        scope: vec![],
        keep: false,
    }
}

#[test]
fn request_writes_one_json_file_per_request() {
    let (_dir, store) = request_store();
    store.request("p-test", &drop_a()).unwrap();
    store.request("p-test", &retry_b()).unwrap();

    let files: Vec<_> = std::fs::read_dir(store.paths("p-test").requests)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .all(|path| path.extension().is_some_and(|ext| ext == "json"))
    );
    let parsed: Vec<Request> = files
        .iter()
        .map(|path| serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
        .collect();
    assert_eq!(parsed.len(), 2);
    assert!(parsed.contains(&drop_a()));
    assert!(parsed.contains(&retry_b()));
}

#[test]
fn pending_requests_returns_them_oldest_first_and_leaves_them() {
    let (_dir, store) = request_store();
    store.request("p-test", &drop_a()).unwrap();
    store.request("p-test", &retry_b()).unwrap();

    assert_eq!(store.pending_requests("p-test"), vec![drop_a(), retry_b()]);
    // Still there: a second look sees the same, and the files remain.
    assert_eq!(store.pending_requests("p-test"), vec![drop_a(), retry_b()]);
    assert_eq!(
        std::fs::read_dir(store.paths("p-test").requests)
            .unwrap()
            .count(),
        2
    );
}

#[test]
fn take_requests_returns_them_oldest_first_as_ok_and_removes_them() {
    let (_dir, store) = request_store();
    store.request("p-test", &drop_a()).unwrap();
    store.request("p-test", &retry_b()).unwrap();

    assert_eq!(
        store.take_requests("p-test"),
        vec![Ok(drop_a()), Ok(retry_b())]
    );
    assert!(store.take_requests("p-test").is_empty());
    assert_eq!(
        std::fs::read_dir(store.paths("p-test").requests)
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn take_requests_reports_a_file_that_isnt_valid_json_naming_the_file() {
    let (_dir, store) = request_store();
    let requests = store.paths("p-test").requests;
    std::fs::create_dir_all(&requests).unwrap();
    let bad = requests.join("00000000000000000001-bad.json");
    std::fs::write(&bad, "{not json").unwrap();
    store.request("p-test", &drop_a()).unwrap();

    let taken = store.take_requests("p-test");
    assert_eq!(taken.len(), 2);
    let err = taken[0].as_ref().unwrap_err();
    assert!(err.contains(&bad.display().to_string()), "{err}");
    assert_eq!(taken[1], Ok(drop_a()));
    // The bad file is taken too.
    assert!(store.take_requests("p-test").is_empty());
}

// --- Plan files (v0.9 T03) ------------------------------------------------------------------------

/// A TOML plan with a shared context and defaults, and one order that leaves both out.
fn shared_toml() -> String {
    r#"name = "shared"
checks = ["git grep -q --untracked base -- src/base.txt"]
context = "Shared text."
[defaults]
role = "grunt"
max_repairs = 0

[[orders]]
id = "a"
goal = "Write src/a.txt"
write_scope = ["src/a.txt"]
checks = ["git grep -q --untracked AAA -- src/a.txt"]
"#
    .to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_toml_plan_with_context_and_defaults_runs_and_keeps_the_file_as_given() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    let file = ws.dir().join("plan.toml");
    std::fs::write(&file, shared_toml()).unwrap();

    let out = run_cli(
        &["plan", "run", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let events = json_lines(&out.stdout);
    let result = events.last().unwrap();
    assert_eq!(out.code, 0, "{result:#}\n{}", out.stderr);
    let state = &result["data"]["plan"];
    let id = state["id"].as_str().unwrap();
    let job = state["orders"][0]["job"].as_str().unwrap();
    let order = job_order(&ws, &json!(job));
    assert_eq!(order.context.as_deref(), Some("Shared text."));
    assert_eq!(order.role.as_deref(), Some("grunt"));
    assert_eq!(order.max_repairs, Some(0));

    // plan.json has them folded in; file.json has them as given.
    let dir = ws.repo.join(format!(".ork/plans/{id}"));
    let plan: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("plan.json")).unwrap()).unwrap();
    assert_eq!(plan["orders"][0]["context"], "Shared text.");
    assert_eq!(plan["orders"][0]["role"], "grunt");
    assert!(
        plan.get("context").is_none() && plan.get("defaults").is_none(),
        "{plan:#}"
    );
    let given: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("file.json")).unwrap()).unwrap();
    assert_eq!(given["context"], "Shared text.");
    assert_eq!(given["defaults"]["role"], "grunt");
    assert!(given["orders"][0].get("context").is_none(), "{given:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_added_order_gets_the_shared_context_once_and_the_defaults() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let file = ws.dir().join("plan.toml");
    std::fs::write(&file, shared_toml()).unwrap();
    let out = run_cli(
        &["plan", "run", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let events = json_lines(&out.stdout);
    let result = events.last().unwrap();
    assert_eq!(out.code, 0, "{result:#}\n{}", out.stderr);
    let id = result["data"]["plan"]["id"].as_str().unwrap().to_string();

    let order_file = ws.dir().join("b.toml");
    std::fs::write(
        &order_file,
        r#"id = "b"
role = "b"
goal = "Write src/b.txt"
write_scope = ["src/b.txt"]
checks = ["git grep -q --untracked BBB -- src/b.txt"]
"#,
    )
    .unwrap();
    let (code, _, stderr) = ork(&ws, &["plan", "add", &id, order_file.to_str().unwrap()]).await;
    assert_eq!(code, 0, "{stderr}");
    wait_done(&ws, &id).await;

    let plan: Value = serde_json::from_str(
        &std::fs::read_to_string(ws.repo.join(format!(".ork/plans/{id}/plan.json"))).unwrap(),
    )
    .unwrap();
    let b = plan["orders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "b")
        .unwrap();
    assert_eq!(b["context"], "Shared text.");
    assert_eq!(b["role"], "b");
    assert_eq!(b["max_repairs"], 0);
}

#[tokio::test]
async fn a_toml_plan_reads_from_stdin() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let out = run_cli_stdin(
        &["plan", "check", "-"],
        &ws.repo,
        ws.env.clone(),
        &shared_toml(),
    )
    .await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.contains('a'), "{}", out.stdout);
}

#[tokio::test]
async fn a_broken_toml_plan_names_the_line() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let file = ws.dir().join("plan.toml");
    std::fs::write(&file, "name = \"x\"\nchecks = [\norders = []\n").unwrap();
    let out = run_cli(
        &["plan", "check", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("line 3"), "{}", out.stderr);
}

#[tokio::test]
async fn a_key_nothing_reads_is_a_problem_of_check() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let file = ws.dir().join("plan.json");
    let plan = json!({ "orders": [{
        "id": "a",
        "depends_on": ["b"],
        "goal": "Do it",
        "write_scope": ["src/a.rs"],
        "checks": ["git grep -q x"],
    }]});
    std::fs::write(&file, plan.to_string()).unwrap();
    let out = run_cli(
        &["plan", "check", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("depends_on"), "{}", out.stderr);
    assert!(
        out.stderr.contains("not a field of an order"),
        "{}",
        out.stderr
    );
}

#[tokio::test]
async fn show_of_a_file_says_the_shared_text_once_and_the_orders_in_running_order() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let file = ws.dir().join("plan.toml");
    std::fs::write(
        &file,
        r#"name = "two"
context = "Shared text."
[defaults]
role = "grunt"
checks = ["git grep -q shared"]

[[orders]]
id = "b"
needs = ["a"]
goal = "Second"
context = "Own text."
write_scope = ["src/b.rs"]
checks = ["git grep -q x"]

[[orders]]
id = "a"
goal = "First"
write_scope = ["src/a.rs"]
"#,
    )
    .unwrap();

    let out = run_cli(
        &["plan", "show", file.to_str().unwrap()],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let text = out.stdout;
    assert_eq!(text.matches("Shared text.").count(), 1, "{text}");
    assert_eq!(text.matches("Own text.").count(), 1, "{text}");
    // The checks a runs, since it has none of its own, and b's own.
    assert_eq!(text.matches("git grep -q shared").count(), 1, "{text}");
    assert_eq!(text.matches("git grep -q x").count(), 1, "{text}");
    let a = text
        .find("\na · role grunt")
        .unwrap_or_else(|| panic!("{text}"));
    let b = text
        .find("\nb · needs a")
        .unwrap_or_else(|| panic!("{text}"));
    assert!(a < b, "{text}");
    assert!(text.contains("role grunt"), "{text}");

    let (code, result, stderr) = ork(&ws, &["plan", "show", file.to_str().unwrap()]).await;
    assert_eq!(code, 0, "{stderr}");
    let plan = &result["data"]["plan"];
    let b = plan["orders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "b")
        .unwrap();
    assert_eq!(b["context"], "Shared text.\n\nOwn text.");
    assert_eq!(b["role"], "grunt");
    assert!(plan.get("defaults").is_none(), "{plan:#}");
}

/// A plan state from JSON, for `next_command`: id `p-test`, one order per entry.
fn next_state(status: &str, orders: Value) -> PlanState {
    serde_json::from_value(json!({
        "id": "p-test",
        "status": status,
        "branch": "ork/p-test",
        "base": "head",
        "base_sha": "abc123",
        "orders": orders,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap()
}

#[test]
fn next_command_points_at_the_one_move() {
    let running = next_state("running", json!([{ "id": "a", "status": "running" }]));
    assert_eq!(next_command(&running, false, None), "ork plan wait p-test");

    let held = next_state(
        "waiting",
        json!([
            { "id": "a", "status": "merged" },
            { "id": "b", "status": "held" },
        ]),
    );
    assert_eq!(next_command(&held, false, None), "ork plan retry p-test b");
    // A question first: its job has its work open.
    assert_eq!(
        next_command(&held, false, Some("ork answer abcd \"…\"")),
        "ork answer abcd \"…\""
    );
    // Its own checks fail before any merge: the plan itself is retried.
    let checks = next_state("waiting", json!([{ "id": "a", "status": "pending" }]));
    assert_eq!(next_command(&checks, false, None), "ork plan retry p-test");

    let done = next_state("done", json!([{ "id": "a", "status": "merged" }]));
    assert_eq!(next_command(&done, false, None), "ork plan apply p-test");

    // A stale plan's process is gone, whatever its status says.
    assert_eq!(next_command(&running, true, None), "ork plan resume p-test");

    let applied = next_state("applied", json!([{ "id": "a", "status": "merged" }]));
    assert_eq!(next_command(&applied, false, None), "nothing to do");
}

/// A plan with one running order, and its job, written by hand: no run behind either.
fn hand_written_running_plan(ws: &Workspace) {
    let now = chrono::Utc::now().to_rfc3339();
    ws.write(
        ".ork/plans/p-abcd/state.json",
        &serde_json::to_string_pretty(&json!({
            "id": "p-abcd",
            "status": "running",
            "branch": "ork/p-abcd",
            "base": "head",
            "base_sha": "a".repeat(64),
            "orders": [{
                "id": "one",
                "status": "running",
                "job": "abcd",
                "jobs": ["abcd"],
            }],
            "created_at": now,
            "updated_at": now,
        }))
        .unwrap(),
    );
    ws.write(
        ".ork/plans/p-abcd/plan.json",
        &serde_json::to_string_pretty(&json!({
            "orders": [{
                "id": "one",
                "goal": "Do the thing",
                "write_scope": ["src/**"],
                "checks": ["git grep -q x"],
            }],
        }))
        .unwrap(),
    );
    ws.write(
        ".ork/jobs/abcd/state.json",
        &serde_json::to_string_pretty(&json!({
            "id": "abcd",
            "status": "running",
            "goal": "Do the thing",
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
            "goal": "Do the thing",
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
async fn plan_status_shows_a_running_orders_progress_under_it() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    let order = lines
        .iter()
        .position(|line| line.contains("one") && line.contains("running"))
        .unwrap_or_else(|| panic!("no running order line: {}", out.stdout));
    assert!(
        lines[order + 1].contains("turn 2 of 60"),
        "progress not under the order: {}",
        out.stdout
    );
}

/// A running plan with one pending order, still preparing the shared build cache: no job yet.
fn hand_written_preparing_plan(ws: &Workspace) {
    let now = chrono::Utc::now().to_rfc3339();
    ws.write(
        ".ork/plans/p-abcd/state.json",
        &serde_json::to_string_pretty(&json!({
            "id": "p-abcd",
            "status": "running",
            "preparing": "the shared build cache",
            "branch": "ork/p-abcd",
            "base": "head",
            "base_sha": "a".repeat(64),
            "orders": [{
                "id": "one",
                "status": "pending",
            }],
            "created_at": now,
            "updated_at": now,
        }))
        .unwrap(),
    );
    ws.write(
        ".ork/plans/p-abcd/plan.json",
        &serde_json::to_string_pretty(&json!({
            "orders": [{
                "id": "one",
                "goal": "Do the thing",
                "write_scope": ["src/**"],
                "checks": ["git grep -q x"],
            }],
        }))
        .unwrap(),
    );
}

#[tokio::test]
async fn plan_status_shows_preparing_while_the_cache_builds() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_preparing_plan(&ws);

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("preparing the shared build cache"),
        "{}",
        out.stdout
    );
}

#[tokio::test]
async fn plan_status_shows_no_preparing_line_without_it() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!out.stdout.contains("preparing"), "{}", out.stdout);
}

#[test]
fn old_state_without_preparing_still_loads() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);

    let state = PlanStore::new(&ws.repo).load("p-abcd").unwrap();
    assert_eq!(state.preparing, None);
}

#[tokio::test]
async fn plan_status_hides_preparing_when_the_process_is_gone() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_preparing_plan(&ws);
    let stale = (chrono::Utc::now() - chrono::Duration::seconds(180)).to_rfc3339();
    ws.write(".ork/plans/p-abcd/heartbeat", &stale);

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!out.stdout.contains("preparing"), "{}", out.stdout);
}

#[tokio::test(flavor = "multi_thread")]
async fn show_of_an_id_prints_the_plan_it_ran() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "AAA\n")]).await;
    let file = ws.dir().join("plan.toml");
    std::fs::write(&file, shared_toml()).unwrap();
    let out = run_cli(
        &["plan", "run", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let events = json_lines(&out.stdout);
    let id = events.last().unwrap()["data"]["plan"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let out = run_cli(&["plan", "show", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("shared"), "{}", out.stdout);
    assert_eq!(
        out.stdout.matches("Shared text.").count(),
        1,
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("\na · role grunt"), "{}", out.stdout);

    let (code, result, stderr) = ork(&ws, &["plan", "show", &id]).await;
    assert_eq!(code, 0, "{stderr}");
    let plan = &result["data"]["plan"];
    assert_eq!(plan["orders"][0]["context"], "Shared text.");
    assert_eq!(plan["orders"][0]["role"], "grunt");
    assert!(plan.get("defaults").is_none(), "{plan:#}");
}

/// Everything that happened since the cursor in one go, and nothing twice.
#[tokio::test]
async fn plan_wait_change_reports_what_happened_once() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);
    let state = ".ork/plans/p-abcd/state.json";
    let text = std::fs::read_to_string(ws.repo.join(state)).unwrap();
    let mut with_review: Value = serde_json::from_str(&text).unwrap();
    with_review["orders"][0]["reviews"] = json!(["rev1"]);
    ws.write(state, &with_review.to_string());
    ws.write(
        ".ork/plans/p-abcd/events.jsonl",
        concat!(
            r#"{"event":"plan","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","orders":["one"],"branch":"ork/p-abcd","base":"head"}"#,
            "\n",
            r#"{"event":"merge","ts":"2026-01-01T00:00:00.000Z","plan":"p-abcd","order":"one","job":"abcd","commit":"abc123","checks":[],"ok":true}"#,
            "\n",
            r#"{"event":"review","ts":"2026-01-01T00:00:00.000Z","job":"abcd","review_job":"rev1","findings":2,"no_answer":false}"#,
            "\n",
        ),
    );
    let wait = ["plan", "wait", "p-abcd", "--change", "--timeout", "1"];

    let (code, result, stderr) = ork(&ws, &wait).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let data = &result["data"];
    assert_eq!(data["changes"][0]["kind"], "merged", "{result:#}");
    assert_eq!(data["changes"][1]["order"], "one", "{result:#}");
    assert_eq!(data["changes"][1]["detail"], "2 findings", "{result:#}");
    let cursor = data["cursor"].to_string();
    assert_eq!(
        data["next"],
        format!("ork plan wait p-abcd --change --since {cursor}")
    );

    let since = [&wait[..], &["--since", &cursor]].concat();
    let (code, result, stderr) = ork(&ws, &since).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    assert_eq!(result["data"]["timed_out"], true, "{result:#}");
    assert_eq!(result["data"]["changes"], json!([]), "{result:#}");
    assert_eq!(result["data"]["cursor"].to_string(), cursor);

    // A plan that ended says so at once, with its own exit code.
    with_review["status"] = json!("waiting");
    ws.write(state, &with_review.to_string());
    let (code, result, _) = ork(&ws, &since).await;
    assert_eq!(code, 3, "{result:#}");
    assert_eq!(result["data"]["changes"], json!([]));

    // A cursor without --change would be passed over without a word.
    let (code, ..) = ork(&ws, &["plan", "wait", "p-abcd", "--since", "0"]).await;
    assert_ne!(code, 0);
}

/// A plan order whose grunt asks, then writes outside its scope once answered.
fn asks_then_writes_outside() -> Script {
    Script::new()
        .tool_call("ask", json!({ "question": "Where should the note go?" }))
        .tool_call(
            "write_file",
            json!({ "path": "docs/extra.txt", "content": "extra\n" }),
        )
        .tool_call("finish", json!({ "summary": "wrote the note" }))
}

#[tokio::test(flavor = "multi_thread")]
async fn answer_with_scope_widens_the_plan_order_and_status_suggests_it() {
    let (ws, _servers) = plan_workspace(vec![asks_then_writes_outside()]).await;
    ws.write("docs/keep.txt", "keep\n");
    ws.commit("a docs folder");
    let mut note = order("note", "grunt", "src/note.txt", "NOTE", &[]);
    note["write_scope"] = json!(["src/note.txt"]);
    note["checks"] = json!(["git grep -q --untracked extra -- docs/extra.txt"]);
    let id = held_plan(&ws, json!({ "orders": [note] })).await;

    let plans = PlanStore::new(&ws.repo);
    let state = plans.load(&id).unwrap();
    let job = state.orders[0].job.clone().unwrap();
    let jobs = orkestr8r::jobs::JobStore::new(&ws.repo);
    let (last, _) = jobs.last_rung(&job).unwrap();
    // The first run asked, so the order waits; its report has no refused writes yet.
    assert_eq!(
        jobs.load(&last).unwrap().status,
        orkestr8r::orders::JobStatus::Waiting
    );
    let out = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains(&format!("ork answer {last}")),
        "{}",
        out.stdout
    );

    // Answer with the scope: the job's stored order and the plan's order both grow.
    let (code, _, stderr) = ork(
        &ws,
        &["answer", &last, "docs/extra.txt", "--scope", "docs/**"],
    )
    .await;
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        jobs.load_order(&last).unwrap().write_scope,
        vec!["src/note.txt".to_string(), "docs/**".to_string()]
    );
    // The plan's own process applies the request before it wakes: wait for the plan to end.
    let state = wait_done(&ws, &id).await;
    assert_eq!(state["orders"][0]["status"], "merged", "{state}");
    let plan = plans.load_plan(&id).unwrap();
    assert_eq!(
        plan.orders[0].order.write_scope,
        vec!["src/note.txt".to_string(), "docs/**".to_string()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn plan_status_suggests_scope_when_the_last_report_refused_writes() {
    let (ws, _servers) = plan_workspace(vec![asks_then_writes_outside()]).await;
    ws.write("docs/keep.txt", "keep\n");
    ws.commit("a docs folder");
    let mut note = order("note", "grunt", "src/note.txt", "NOTE", &[]);
    note["write_scope"] = json!(["src/note.txt"]);
    note["checks"] = json!(["git grep -q --untracked extra -- docs/extra.txt"]);
    let id = held_plan(&ws, json!({ "orders": [note] })).await;
    let plans = PlanStore::new(&ws.repo);
    let state = plans.load(&id).unwrap();
    let job = state.orders[0].job.clone().unwrap();
    let jobs = orkestr8r::jobs::JobStore::new(&ws.repo);
    let (last, _) = jobs.last_rung(&job).unwrap();
    // The grunt tried docs/extra.txt before asking: the report remembers it.
    let mut report = jobs.load_report(&last).unwrap().unwrap();
    report.refused_writes = vec!["docs/extra.txt".to_string()];
    jobs.write_report(&last, &report).unwrap();

    let out = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 3, "{}", out.stdout);
    assert!(
        out.stdout
            .contains(&format!("ork answer {last} \"…\" --scope docs/extra.txt")),
        "{}",
        out.stdout
    );
}

fn prove_order(id: &str, review: Option<VerifySetting>, fixes: Vec<usize>) -> PlanOrder {
    PlanOrder {
        id: id.into(),
        review,
        fixes,
        ..PlanOrder::default()
    }
}

fn prove_plan(review: Option<VerifySetting>, orders: Vec<PlanOrder>) -> Plan {
    Plan {
        review,
        orders,
        ..Plan::default()
    }
}

#[test]
fn wants_prove_follows_the_review_and_never_a_fix() {
    let role = |prove: Option<bool>| Some(VerifySetting::Role { role: None, prove });
    // No review anywhere: off.
    assert!(!wants_prove(
        &prove_plan(None, vec![prove_order("a", None, vec![])]),
        "a"
    ));
    // The plan's review: `true` on, `false` off, a role on, `prove` as given.
    assert!(wants_prove(
        &prove_plan(
            Some(VerifySetting::Flag(true)),
            vec![prove_order("a", None, vec![])]
        ),
        "a"
    ));
    assert!(!wants_prove(
        &prove_plan(
            Some(VerifySetting::Flag(false)),
            vec![prove_order("a", None, vec![])]
        ),
        "a"
    ));
    assert!(wants_prove(
        &prove_plan(role(None), vec![prove_order("a", None, vec![])]),
        "a"
    ));
    assert!(!wants_prove(
        &prove_plan(role(Some(false)), vec![prove_order("a", None, vec![])]),
        "a"
    ));
    assert!(wants_prove(
        &prove_plan(role(Some(true)), vec![prove_order("a", None, vec![])]),
        "a"
    ));
    // The order's own review wins over the plan's.
    assert!(!wants_prove(
        &prove_plan(
            Some(VerifySetting::Flag(true)),
            vec![prove_order("a", Some(VerifySetting::Flag(false)), vec![])],
        ),
        "a"
    ));
    assert!(wants_prove(
        &prove_plan(
            Some(VerifySetting::Flag(false)),
            vec![prove_order("a", role(None), vec![])],
        ),
        "a"
    ));
    // An order with `fixes` is never proved again, whatever its review says.
    assert!(!wants_prove(
        &prove_plan(
            Some(VerifySetting::Flag(true)),
            vec![prove_order("fix-1", None, vec![1])],
        ),
        "fix-1"
    ));
    // An order that isn't in the plan.
    assert!(!wants_prove(
        &prove_plan(Some(VerifySetting::Flag(true)), vec![]),
        "a"
    ));
}

#[test]
fn the_three_review_settings_parse_and_wanted_gives_some_none_without_a_role() {
    let parse = |text: &str| serde_json::from_str::<VerifySetting>(text).unwrap();
    // A typo is refused, not taken for "a review by anyone".
    assert!(serde_json::from_str::<VerifySetting>(r#"{"rol": "x"}"#).is_err());
    assert_eq!(
        parse(r#"{"prove": false}"#).wanted(),
        Some(None),
        "no role: picked"
    );
    assert_eq!(parse(r#"{"role": "x"}"#).wanted(), Some(Some("x".into())));
    assert_eq!(
        parse(r#"{"role": "x", "prove": false}"#).wanted(),
        Some(Some("x".into()))
    );
    // As before, without `prove`.
    assert_eq!(parse("true").wanted(), Some(None));
    assert_eq!(parse("false").wanted(), None);
    assert_eq!(parse(r#"{"role": "x"}"#).wanted(), Some(Some("x".into())));
    // `prove` round-trips, and a role without one stays without one.
    assert_eq!(
        serde_json::to_value(parse(r#"{"prove": false}"#)).unwrap(),
        json!({ "prove": false })
    );
    assert_eq!(
        serde_json::to_value(parse(r#"{"role": "x"}"#)).unwrap(),
        json!({ "role": "x" })
    );
}

#[test]
fn next_fix_id_takes_the_smallest_free_number() {
    let plan = |ids: &[&str]| Plan {
        orders: ids.iter().map(|id| prove_order(id, None, vec![])).collect(),
        ..Plan::default()
    };
    assert_eq!(next_fix_id(&plan(&[])), "fix-1");
    assert_eq!(next_fix_id(&plan(&["fix-1"])), "fix-2");
    assert_eq!(next_fix_id(&plan(&["fix-1", "fix-3"])), "fix-2");
    // Anyone may call an order `fix-login`: it takes no number.
    assert_eq!(next_fix_id(&plan(&["fix-login"])), "fix-1");
}

#[test]
fn an_old_state_without_proof_loads() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);
    let path = ws.repo.join(".ork/plans/p-abcd/state.json");
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    state["findings"] = json!([{
        "order": "one",
        "job": "abcd",
        "path": "src/a.rs",
        "line": 1,
        "what": "worth a look",
        "case": "it shows",
    }]);
    std::fs::write(&path, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    let loaded = PlanStore::new(&ws.repo).load("p-abcd").unwrap();
    assert_eq!(loaded.findings.len(), 1);
    assert_eq!(loaded.findings[0].proof, None);
    assert!(loaded.orders[0].proofs.is_empty());
    // A proof written out reads back, and `None` stays out of the JSON.
    let mut proof = loaded.findings[0].clone();
    proof.proof = Some(orkestr8r::plans::FindingProof {
        status: ProofStatus::Proved,
        job: Some("abcd".into()),
        test: Some("test_x".into()),
        fix: Some("fix-1".into()),
        commit: Some("abc1234".into()),
        sentence: Some("x must be 1".into()),
        source: Some("docs/x.md:3".into()),
        reason: None,
    });
    let value = serde_json::to_value(&proof).unwrap();
    assert_eq!(value["proof"]["status"], "proved");
    assert!(value["proof"].get("reason").is_none());
    assert!(
        serde_json::to_value(&loaded.findings[0])
            .unwrap()
            .get("proof")
            .is_none()
    );
}

#[test]
fn a_plan_that_proves_counts_a_proof_and_a_fix_for_up_to_three_findings() {
    let mut order = prove_order("a", None, vec![]);
    order.order.max_cost = Some(0.1);
    let plan = prove_plan(Some(VerifySetting::Flag(true)), vec![order]);
    let note = notes(&plan)
        .into_iter()
        .find(|note| note.starts_with("at most"))
        .unwrap();
    // The order and its review, plus a proof and a fix for each of three findings.
    assert!(note.contains("at most $0.80"), "{note}");
    let mut order = prove_order("a", None, vec![]);
    order.order.max_cost = Some(0.1);
    let plan = prove_plan(Some(VerifySetting::Flag(false)), vec![order]);
    let note = notes(&plan)
        .into_iter()
        .find(|note| note.starts_with("at most"))
        .unwrap();
    assert!(note.contains("at most $0.10"), "{note}");
}

#[tokio::test]
async fn plan_status_shows_a_findings_proof_under_it() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);
    let path = ws.repo.join(".ork/plans/p-abcd/state.json");
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    state["findings"] = json!([
        {
            "order": "one", "job": "abcd", "path": "src/a.rs", "line": 1,
            "what": "worth a look", "case": "it shows",
            "proof": { "status": "proving", "job": "ef01" },
        },
        {
            "order": "one", "job": "abcd", "path": "src/b.rs", "line": 2,
            "what": "also worth a look", "case": "it shows too",
            "proof": {
                "status": "proved", "job": "ef02", "test": "test_x",
                "fix": "fix-1", "commit": "abc1234def",
                "sentence": "x must be 1", "source": "docs/x.md:3",
            },
        },
        {
            "order": "one", "job": "abcd", "path": "src/c.rs", "line": 3,
            "what": "not this one", "case": "it shows",
            "proof": { "status": "unproved", "job": "ef03", "reason": "no sentence asks for it" },
        },
        {
            "order": "one", "job": "abcd", "path": "src/d.rs", "line": 4,
            "what": "not tried", "case": "it shows",
        },
    ]);
    std::fs::write(&path, serde_json::to_string_pretty(&state).unwrap()).unwrap();

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("      being proved (ef01)\n"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains(
            "      proved by test_x: \"x must be 1\" (docs/x.md:3) · fixed by fix-1 (abc1234)\n"
        ),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout
            .contains("      not proved: no sentence asks for it\n"),
        "{}",
        out.stdout
    );
    // Nothing under a finding that wasn't tried.
    let after = out
        .stdout
        .split("  4  one  src/d.rs:4  not tried\n")
        .nth(1)
        .unwrap();
    assert!(!after.starts_with("      proving"), "{after}");
    assert!(!after.starts_with("      proved"), "{after}");
    assert!(!after.starts_with("      not proved"), "{after}");
}

/// What's in a plan's state ends up in commands that an agent runs: an id that isn't one is refused.
#[test]
fn a_plan_state_with_an_id_that_isnt_one_is_refused() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    hand_written_running_plan(&ws);
    let path = ws.repo.join(".ork/plans/p-abcd/state.json");
    let good = std::fs::read_to_string(&path).unwrap();
    let plans = PlanStore::new(&ws.repo);
    assert!(plans.load("p-abcd").is_ok());
    for (from, to) in [("\"abcd\"", "\"a; rm -rf ~\""), ("\"one\"", "\"$(id)\"")] {
        std::fs::write(&path, good.replace(from, to)).unwrap();
        assert!(plans.load("p-abcd").is_err(), "{to}");
    }
}

/// A model wrote the paths, and an agent runs the command: only plain ones go into it.
#[test]
fn only_plain_paths_go_into_a_suggested_command() {
    let refused = [
        "src/a-b_c.rs",
        "x; rm -rf ~",
        "$(id).rs",
        "--force",
        "docs/cli.md",
    ];
    let refused = refused.map(String::from);
    let flags = orkestr8r::cli::commands::plan::scope_flags(&refused);
    assert_eq!(flags, " --scope src/a-b_c.rs --scope docs/cli.md");
}

/// An order that goes on from its last job's work can take away what that job's command left: the plan's branch, where
/// the order starts, doesn't have it (#298).
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_job_can_delete_what_the_last_one_left() {
    let leaves =
        Script::new().tool_call("run", json!({ "command": "git log -1 --output=cover.txt" }));
    let deletes = Script::new().tool_call("delete_file", json!({ "path": "cover.txt" }));
    let edit = json!({ "path": "src/a.txt", "old": "wrong", "new": "AAA" });
    let mends = deletes
        .tool_call("edit_file", edit)
        .tool_call("finish", json!({ "summary": "mended" }));
    let script = leaves.then(writes("src/a.txt", "wrong\n")).then(mends);
    let (ws, _servers) = plan_workspace(vec![script]).await;
    let config = std::fs::read_to_string(&ws.config_path).unwrap();
    let mut config: Value = serde_json::from_str(&config).unwrap();
    config["allow_commands"] = json!(["git grep", "git log"]);
    std::fs::write(&ws.config_path, config.to_string()).unwrap();
    let (id, _, worktree) = held_by_hand(&ws, json!({ "max_repairs": 0 })).await;
    assert!(worktree.join("cover.txt").exists());

    let (code, result, _) = ork(&ws, &["plan", "retry", &id, "a", "--keep"]).await;
    assert_eq!(code, 0, "{result:#}");
    let (code, result, _) = ork(&ws, &["plan", "wait", &id, "--timeout", "60"]).await;

    assert_eq!(code, 0, "{result:#}");
    assert!(result["data"].get("outside_scope").is_none(), "{result:#}");
    let landed = git(
        &ws.repo,
        &["ls-tree", "-r", "--name-only", &format!("ork/{id}")],
    );
    assert!(
        landed.contains("src/a.txt") && !landed.contains("cover.txt"),
        "{landed}"
    );
}

// --- ork plan merge, retry --fixed until v0.9.10 (v0.9 T08) ------------------------------------------------------------

/// A plan of one order that's held, because its grunt wrote `wrote` where the check wants AAA. Its
/// id, its job's id, and the job's worktree.
async fn held_by_hand(ws: &Workspace, more: Value) -> (String, String, std::path::PathBuf) {
    let mut one = order("a", "grunt", "src/a.txt", "AAA", &[]);
    for (key, value) in more.as_object().unwrap() {
        one[key] = value.clone();
    }
    let (code, events, stderr) = run_plan(ws, json!({ "orders": [one] }), &[]).await;
    let result = events.last().unwrap();
    assert_eq!(code, 3, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    let job = state["orders"][0]["job"].as_str().unwrap().to_string();
    let worktree = ws.repo.join(".ork/worktrees").join(&job);
    (state["id"].as_str().unwrap().to_string(), job, worktree)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_finished_by_hand_is_checked_and_merged() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "wrong\n")]).await;
    let (id, job, worktree) = held_by_hand(&ws, json!({})).await;
    let status = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    let offer = format!("or finish it in .ork/worktrees/{job}, then");
    assert!(status.stdout.contains(&offer), "{}", status.stdout);

    // Not right yet: it stays held, and the work is kept.
    std::fs::write(worktree.join("src/a.txt"), "nearly\n").unwrap();
    let fixed = ["plan", "merge", &id, "a"];
    let (code, result, _) = ork(&ws, &fixed).await;
    assert_eq!(code, 4, "{result:#}");
    let kept = git(&ws.repo, &["show", &format!("ork/{job}:src/a.txt")]);
    assert_eq!(kept.trim(), "nearly");

    // Right, with a file of its own outside the scope: taken, and named.
    std::fs::write(worktree.join("src/a.txt"), "AAA\n").unwrap();
    std::fs::write(worktree.join("notes.txt"), "why\n").unwrap();
    let out = run_cli(&fixed, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout
            .contains("outside its scope, and taken: notes.txt"),
        "{}",
        out.stdout
    );
    let (code, result, _) = ork(&ws, &["plan", "wait", &id, "--timeout", "60"]).await;
    assert_eq!(code, 0, "{result:#}");
    assert_eq!(result["status"], "done", "{result:#}");
    // Said again at the plan's end, where someone decides about all of it.
    assert_eq!(
        result["data"]["outside_scope"],
        json!({ "a": ["notes.txt"] })
    );
    let landed = git(&ws.repo, &["show", &format!("ork/{id}:src/a.txt")]);
    assert_eq!(landed.trim(), "AAA");
    // The scoreboard leaves it out: it isn't the model's work.
    let store = orkestr8r::jobs::JobStore::new(&ws.repo);
    assert!(store.load_report(&job).unwrap().unwrap().rechecked);
}

/// Its checks were run when it ran out, and they pass: nothing left to do but to take it.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_ran_out_with_its_checks_passing_can_be_taken() {
    let only_writes = Script::new().tool_call(
        "write_file",
        json!({ "path": "src/a.txt", "content": "AAA\n" }),
    );
    let (ws, _servers) = plan_workspace(vec![only_writes]).await;
    let (id, _, _) = held_by_hand(&ws, json!({ "max_turns": 1 })).await;
    let status = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    let next = format!("next: ork plan merge {id} a\n");
    assert!(status.stdout.ends_with(&next), "{}", status.stdout);

    let (code, result, _) = ork(&ws, &["plan", "merge", &id, "a"]).await;

    assert_eq!(code, 0, "{result:#}");
    let (code, result, _) = ork(&ws, &["plan", "wait", &id, "--timeout", "60"]).await;
    assert_eq!(code, 0, "{result:#}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_file_is_refused_before_anything_is_committed() {
    let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "wrong\n")]).await;
    let (id, job, worktree) = held_by_hand(&ws, json!({})).await;
    std::fs::write(worktree.join("src/a.txt"), "AAA\n").unwrap();
    std::fs::write(worktree.join("server.pem"), "a key\n").unwrap();
    let tip = git(&ws.repo, &["rev-parse", &format!("ork/{job}")]);

    let (code, result, _) = ork(&ws, &["plan", "retry", &id, "a", "--fixed"]).await;

    assert_eq!(code, 1, "{result:#}");
    assert!(result["error"].as_str().unwrap().contains("server.pem"));
    assert_eq!(git(&ws.repo, &["rev-parse", &format!("ork/{job}")]), tip);

    // And it goes with nothing that starts a new job.
    let others: [&[&str]; 5] = [
        &["--role", "b"],
        &["--context", "x"],
        &["--scope", "x"],
        &["--same-job"],
        &["--keep"],
    ];
    for more in others {
        let args = [&["plan", "retry", &id, "a", "--fixed"][..], more].concat();
        let (code, result, _) = ork(&ws, &args).await;
        assert_eq!(code, 1, "{result:#}");
        assert!(result["error"].as_str().unwrap().contains("--fixed merges"));
    }
}

/// A verifier's verdict was about the work before: what someone finished by hand is verified again.
#[tokio::test(flavor = "multi_thread")]
async fn work_finished_by_hand_is_verified_again_before_it_merges() {
    let breaks_it = Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/a.txt", "old": "AAA", "new": "FINDING" }),
        )
        .tool_call("finish", json!({ "summary": "found one" }));
    let finds_none = Script::new().tool_call("finish", json!({ "summary": "nothing" }));
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        breaks_it.then(finds_none),
    ])
    .await;
    let plan = json!({
        "verify": { "role": "b" },
        "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])],
    });
    let id = held_plan(&ws, plan).await;
    let plans = PlanStore::new(&ws.repo);
    let held = plans.load(&id).unwrap().orders[0].clone();
    assert_eq!(held.reason.as_deref(), Some("verifier"));
    let worktree = ws.repo.join(".ork/worktrees").join(held.job.unwrap());
    std::fs::write(worktree.join("src/a.txt"), "AAA better\n").unwrap();

    let (code, result, _) = ork(&ws, &["plan", "merge", &id, "a"]).await;
    assert_eq!(code, 0, "{result:#}");
    let (code, result, _) = ork(&ws, &["plan", "wait", &id, "--timeout", "60"]).await;

    assert_eq!(code, 0, "{result:#}");
    let state = plans.load(&id).unwrap();
    assert_eq!(state.orders[0].verifiers.len(), 2, "looked at twice");
    let landed = git(&ws.repo, &["show", &format!("ork/{id}:src/a.txt")]);
    assert_eq!(landed.trim(), "AAA better");
}

// --- Findings that are proved get fixed (v0.9 T09) --------------------------------------------------

/// Its check runs every `tests/*.sh`, as a project's test command does.
const CHECK_SH: &str =
    "for t in tests/*.sh; do [ -e \"$t\" ] || continue; sh \"$t\" || exit 1; done\n";

/// A workspace whose one order, `one`, writes src/a.txt, with a check that runs the tests there are.
/// Role `b` reviews, and so it proves too.
async fn proving_workspace(grunt: Script, other: Script) -> (Workspace, Vec<FakeModelServer>) {
    let (ws, servers) = plan_workspace(vec![grunt, other]).await;
    let path = ws.config_path.clone();
    let mut config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    config["allow_commands"] = json!(["git grep", "sh check.sh"]);
    std::fs::write(&path, config.to_string()).unwrap();
    ws.write("check.sh", CHECK_SH);
    ws.commit("a check that runs the tests");
    (ws, servers)
}

fn proving_plan(more: Value) -> Value {
    let mut one = order("one", "grunt", "src/a.txt", "x", &[]);
    one["checks"] = json!(["sh check.sh"]);
    one["goal"] = json!("Write src/a.txt. It has no bad words.");
    let mut plan = json!({ "review": { "role": "b" }, "orders": [one] });
    for (key, value) in more.as_object().unwrap() {
        plan[key] = value.clone();
    }
    plan
}

/// A prover that writes a test for one bad word, and hands it in.
fn proves(word: &str) -> Script {
    let test = format!(
        "echo test_no_{word}\nif grep -q {word} src/a.txt; then echo '{word} is in it'; exit 1; fi\n"
    );
    Script::new()
        .tool_call(
            "write_file",
            json!({ "path": format!("tests/{word}.sh"), "content": test }),
        )
        .tool_call(
            "finish",
            json!({ "summary": "Wrote a test.", "answer": {
                "proved": true,
                "test": format!("test_no_{word}"),
                "message": format!("{word} is in it"),
                "sentence": "It has no bad words.",
                "source": "order",
            }}),
        )
}

fn bad_words(words: &[&str]) -> Script {
    let findings: Vec<Value> = words
        .iter()
        .map(|word| json!({ "path": "src/a.txt", "line": 1, "what": word, "case": "it's read" }))
        .collect();
    hands_in(&json!({ "findings": findings, "checked": "Read the change." }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proved_finding_is_fixed_once_and_its_test_lands_with_it() {
    let (ws, _servers) = proving_workspace(
        writes("src/a.txt", "darn it\n").then(
            Script::new()
                .tool_call(
                    "edit_file",
                    json!({ "path": "src/a.txt", "old": "darn it", "new": "good" }),
                )
                .tool_call("finish", json!({ "summary": "fixed" })),
        ),
        // The fix is reviewed too: what that finds isn't tried again, or it might never end.
        bad_words(&["darn"])
            .then(proves("darn"))
            .then(bad_words(&["good"])),
    )
    .await;

    let mut plan = proving_plan(json!({}));
    plan["orders"][0]["write_scope"] = json!(["src/a.txt", "tests/**"]);
    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    assert_eq!(state["orders"].as_array().unwrap().len(), 2, "{state:#}");
    let fix = &state["orders"][1];
    assert_eq!(fix["id"], "fix-1");
    assert_eq!(fix["status"], "merged", "{state:#}");
    let proof = &state["findings"][0]["proof"];
    assert_eq!(proof["status"], "proved", "{state:#}");
    assert_eq!(proof["test"], "test_no_darn");
    assert_eq!(proof["commit"], fix["commit"]);
    assert_eq!(state["findings"][1]["order"], "fix-1");
    assert!(state["findings"][1].get("proof").is_none(), "{state:#}");
    // The test and the fix are both on the plan's branch.
    let id = state["id"].as_str().unwrap();
    let on_branch = |path: &str| git(&ws.repo, &["show", &format!("ork/{id}:{path}")]);
    assert!(on_branch("tests/darn.sh").contains("test_no_darn"));
    assert_eq!(on_branch("src/a.txt").trim(), "good");
    // What the fixer was told: the finding, and that the test stays.
    let told = job_order(&ws, &fix["jobs"][0]);
    assert!(told.goal.contains("test_no_darn") && told.goal.contains("Don't weaken"));
    assert_eq!(told.role.as_deref(), Some("grunt"), "the role of its order");

    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    let says = "proved by test_no_darn: \"It has no bad words.\" (order) · fixed by fix-1 (";
    assert!(out.stdout.contains(says), "{}", out.stdout);
}

/// What no test shows stays an opinion, and so does everything when proving is off.
#[tokio::test(flavor = "multi_thread")]
async fn a_finding_that_isnt_proved_changes_nothing() {
    let no = Script::new().tool_call(
        "finish",
        json!({ "summary": "No.", "answer": { "proved": false, "reason": "only a matter of taste" } }),
    );
    for (more, says) in [
        (json!({}), Some("not proved: only a matter of taste")),
        (json!({ "review": { "role": "b", "prove": false } }), None),
    ] {
        let (ws, servers) = proving_workspace(
            writes("src/a.txt", "darn it\n"),
            bad_words(&["darn"]).then(no.clone()),
        )
        .await;

        let (code, events, stderr) = run_plan(&ws, proving_plan(more), &[]).await;

        let result = events.last().unwrap();
        assert_eq!(code, 0, "{result:#}\n{stderr}");
        let state = &result["data"]["plan"];
        assert_eq!(state["orders"].as_array().unwrap().len(), 1, "{state:#}");
        let id = state["id"].as_str().unwrap();
        let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
        match says {
            Some(says) => assert!(out.stdout.contains(says), "{}", out.stdout),
            None => assert_eq!(servers[1].requests().len(), 1, "a review and no proof"),
        }
    }
}

/// Three at most, and a fix that fails doesn't make the plan wait: nobody asked for it.
#[tokio::test(flavor = "multi_thread")]
async fn at_most_three_are_fixed_and_a_fix_that_fails_is_let_go() {
    let nothing = || Script::new().tool_call("finish", json!({ "summary": "can't" }));
    let mut grunt = writes("src/a.txt", "darn heck blast drat\n");
    for _ in 0..3 {
        grunt = grunt.then(nothing());
    }
    let words = ["darn", "heck", "blast", "drat"];
    let mut other = bad_words(&words);
    for word in &words[..3] {
        other = other.then(proves(word));
    }
    let (ws, _servers) = proving_workspace(grunt, other).await;
    let mut plan = proving_plan(json!({}));
    plan["orders"][0]["write_scope"] = json!(["src/a.txt", "tests/**"]);

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let state = &result["data"]["plan"];
    let orders = state["orders"].as_array().unwrap();
    let statuses: Vec<&str> = orders
        .iter()
        .map(|o| o["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["merged", "dropped", "dropped", "dropped"]);
    assert!(state["findings"][3].get("proof").is_none(), "{state:#}");
    let id = state["id"].as_str().unwrap();
    let out = run_cli(&["plan", "status", id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains("fix-1 couldn't fix it: failed_checks"),
        "{}",
        out.stdout
    );
}

fn fix_source(
    id: &str,
    goal: &str,
    context: Option<&str>,
    paths: &[&str],
    scope: &[&str],
    checks: &[&str],
) -> PlanOrder {
    PlanOrder {
        id: id.into(),
        order: orkestr8r::orders::Order {
            goal: goal.into(),
            context: context.map(str::to_string),
            paths: paths.iter().map(|p| p.to_string()).collect(),
            write_scope: scope.iter().map(|s| s.to_string()).collect(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn fix_finding(order: &str, path: &str, line: usize, what: &str, case: &str) -> PlanFinding {
    PlanFinding {
        order: order.into(),
        job: "abcd".into(),
        finding: orkestr8r::review::Finding {
            path: path.into(),
            line,
            what: what.into(),
            case: case.into(),
        },
        proof: None,
    }
}

fn fix_state(findings: Vec<PlanFinding>) -> PlanState {
    PlanState {
        id: "p-abcd".into(),
        name: None,
        status: orkestr8r::plans::PlanStatus::Done,
        branch: "ork/p-abcd".into(),
        base: "head".into(),
        base_sha: "a".repeat(64),
        orders: vec![
            orkestr8r::plans::OrderState {
                id: "a".into(),
                status: orkestr8r::plans::OrderStatus::Merged,
                ..orkestr8r::plans::OrderState::pending("a")
            },
            orkestr8r::plans::OrderState {
                id: "b".into(),
                status: orkestr8r::plans::OrderStatus::Merged,
                ..orkestr8r::plans::OrderState::pending("b")
            },
        ],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        finished_at: None,
        reason: None,
        start_checks: None,
        width: None,
        findings,
        unreviewed: Vec::new(),
        flaky: Vec::new(),
        preparing: None,
    }
}

#[test]
fn build_fix_order_unions_scopes_checks_and_paths_and_dedups_needs() {
    let plan = Plan {
        checks: vec!["plan check".into()],
        orders: vec![
            fix_source(
                "a",
                "Do A\nsecond line",
                Some("A context"),
                &["src/a.rs"],
                &["src/a/**", "src/shared/**"],
                &["check a", "check shared"],
            ),
            fix_source(
                "b",
                "Do B",
                None,
                &["src/b.rs"],
                &["src/b/**", "src/shared/**"],
                &["check b", "check shared"],
            ),
        ],
        ..Plan::default()
    };
    let state = fix_state(vec![
        fix_finding("a", "src/a.rs", 3, "a is wrong", "a shows"),
        fix_finding("b", "src/b.rs", 5, "b is wrong", "b shows"),
        fix_finding("a", "src/a.rs", 9, "a is wrong again", "a shows again"),
    ]);
    let order = build_fix_order(&plan, &state, &[1, 2, 3], Some("also this")).unwrap();
    assert_eq!(order.id, "fix-1");
    assert_eq!(order.needs, ["a", "b"]);
    assert_eq!(order.fixes, [1, 2, 3]);
    assert_eq!(order.order.kind.as_deref(), Some("fix"));
    assert_eq!(
        order.order.write_scope,
        ["src/a/**", "src/shared/**", "src/b/**"]
    );
    assert_eq!(order.order.checks, ["check a", "check shared", "check b"]);
    assert_eq!(order.order.paths, ["src/a.rs", "src/b.rs"]);
    for part in [
        "1. src/a.rs:3: a is wrong\n   Case: a shows",
        "2. src/b.rs:5: b is wrong\n   Case: b shows",
        "3. src/a.rs:9: a is wrong again\n   Case: a shows again",
    ] {
        assert!(order.order.goal.contains(part), "{}", order.order.goal);
    }
    assert!(order.order.goal.ends_with("also this"));
    let context = order.order.context.unwrap();
    assert!(context.contains("Do A\nsecond line"), "{context}");
    assert!(context.contains("A context"), "{context}");
    assert!(context.contains("Do B"), "{context}");
}

#[test]
fn build_fix_order_note_only_uses_the_plan_checks_and_every_scope() {
    let plan = Plan {
        checks: vec!["plan check".into()],
        orders: vec![
            fix_source(
                "a",
                "Do A\nsecond line",
                None,
                &["src/a.rs"],
                &["src/a/**"],
                &["check a"],
            ),
            fix_source(
                "b",
                "Do B",
                None,
                &["src/b.rs"],
                &["src/b/**"],
                &["check b"],
            ),
        ],
        ..Plan::default()
    };
    let state = fix_state(vec![]);
    let order = build_fix_order(&plan, &state, &[], Some("tidy the docs")).unwrap();
    assert_eq!(order.id, "fix-1");
    assert_eq!(order.order.goal, "tidy the docs");
    assert_eq!(order.order.checks, ["plan check"]);
    assert_eq!(order.order.write_scope, ["src/a/**", "src/b/**"]);
    assert!(order.order.paths.is_empty());
    assert!(order.needs.is_empty());
    assert!(order.fixes.is_empty());
    assert_eq!(
        order.order.context.as_deref(),
        Some("What the code was made for:\n- Do A\n- Do B")
    );
}

#[test]
fn build_fix_order_bad_number_and_already_fixed_are_refused() {
    let plan = Plan {
        orders: vec![fix_source(
            "a",
            "Do A",
            None,
            &[],
            &["src/a/**"],
            &["check a"],
        )],
        ..Plan::default()
    };
    let state = fix_state(vec![fix_finding("a", "src/a.rs", 1, "wrong", "shows")]);
    for wrong in [0, 2] {
        let err = build_fix_order(&plan, &state, &[wrong], None).unwrap_err();
        let says = format!("no finding {wrong}: the plan has 1");
        assert!(err.to_string().contains(&says), "{err}");
    }
    // Named twice, fixed once; and nothing to do is no order.
    let once = build_fix_order(&plan, &state, &[1, 1], None).unwrap();
    assert_eq!(once.fixes, [1]);
    assert!(build_fix_order(&plan, &state, &[], Some("  ")).is_err());
    let mut plan = plan;
    plan.orders.push(PlanOrder {
        id: "fix-2".into(),
        fixes: vec![1],
        ..PlanOrder::default()
    });
    let err = build_fix_order(&plan, &state, &[1], None).unwrap_err();
    assert!(err.to_string().contains("1"), "{err}");
    assert!(err.to_string().contains("fix-2"), "{err}");
    // One that was dropped fixed nothing: it can be tried again.
    let mut state = state;
    state.orders.push(orkestr8r::plans::OrderState {
        status: orkestr8r::plans::OrderStatus::Dropped,
        ..orkestr8r::plans::OrderState::pending("fix-2")
    });
    let again = build_fix_order(&plan, &state, &[1], None).unwrap();
    assert_eq!(again.fixes, [1]);
}

#[test]
fn build_fix_order_id_after_an_existing_fix_2() {
    let plan = Plan {
        orders: vec![
            fix_source("a", "Do A", None, &[], &["src/a/**"], &["check a"]),
            PlanOrder {
                id: "fix-2".into(),
                ..PlanOrder::default()
            },
        ],
        ..Plan::default()
    };
    let state = fix_state(vec![fix_finding("a", "src/a.rs", 1, "wrong", "shows")]);
    assert_eq!(
        build_fix_order(&plan, &state, &[1], None).unwrap().id,
        "fix-1"
    );
    let plan = Plan {
        orders: vec![
            fix_source("a", "Do A", None, &[], &["src/a/**"], &["check a"]),
            PlanOrder {
                id: "fix-1".into(),
                ..PlanOrder::default()
            },
            PlanOrder {
                id: "fix-2".into(),
                ..PlanOrder::default()
            },
        ],
        ..Plan::default()
    };
    assert_eq!(
        build_fix_order(&plan, &state, &[1], None).unwrap().id,
        "fix-3"
    );
}

/// The findings you pick are fixed on a plan that was done: it goes on, and says what fixed them.
#[tokio::test(flavor = "multi_thread")]
async fn a_done_plan_fixes_the_findings_you_pick() {
    let fixes_it = Script::new()
        .tool_call(
            "edit_file",
            json!({ "path": "src/a.txt", "old": "darn it", "new": "good" }),
        )
        .tool_call("finish", json!({ "summary": "fixed" }));
    let (ws, _servers) = proving_workspace(
        writes("src/a.txt", "darn it\n").then(fixes_it),
        bad_words(&["darn"]).then(bad_words(&[])),
    )
    .await;
    // Nothing is proved here: what's fixed is yours to say.
    let plan = proving_plan(json!({ "review": { "role": "b", "prove": false } }));
    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;
    let result = events.last().unwrap();
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let id = result["data"]["plan"]["id"].as_str().unwrap().to_string();

    let (code, result, stderr) = ork(&ws, &["plan", "fix", &id, "1", "--note", "Be kind."]).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");
    let (code, result, stderr) = ork(&ws, &["plan", "wait", &id, "--timeout", "60"]).await;
    assert_eq!(code, 0, "{result:#}\n{stderr}");

    let state = PlanStore::new(&ws.repo).load(&id).unwrap();
    assert_eq!(state.orders.len(), 2);
    assert!(state.orders[1].commit.is_some(), "{:?}", state.orders[1]);
    let told = job_order(&ws, &json!(state.orders[1].jobs[0]));
    assert!(told.goal.contains("1. src/a.txt:1: darn") && told.goal.ends_with("Be kind."));
    let landed = git(&ws.repo, &["show", &format!("ork/{id}:src/a.txt")]);
    assert_eq!(landed.trim(), "good");
    // The end says how to read it: the diff in parts, then what comes next.
    let out = run_cli(&["plan", "wait", &id], &ws.repo, ws.env.clone()).await;
    let read = format!("read it: ork diff {id} --part 1 · 1 file");
    assert!(out.stdout.contains(&read), "{}", out.stdout);
    let then = format!("ork plan report {id} (for the pull request) · ork plan apply {id}");
    assert!(out.stdout.contains(&then), "{}", out.stdout);
    let (code, part, _) = ork(&ws, &["diff", &id, "--part", "1"]).await;
    assert_eq!(code, 0, "{part:#}");
    assert_eq!(part["data"]["parts"], 1);
    assert_eq!(part["data"]["files"], json!(["src/a.txt"]));
    assert!(part["data"]["diff"].as_str().unwrap().contains("+good"));
    let (code, none, _) = ork(&ws, &["diff", &id, "--part", "2"]).await;
    assert_eq!(code, 1);
    assert_eq!(none["error"], "--part 2: this diff has 1 part");
    // All it has merged, in one diff.
    let out = run_cli(&["diff", &id], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("+good") && !out.stdout.contains("darn"),
        "{}",
        out.stdout
    );
    let out = run_cli(&["plan", "status", &id], &ws.repo, ws.env.clone()).await;
    assert!(
        out.stdout.contains("      fixed by fix-1 ("),
        "{}",
        out.stdout
    );
    // It's fixed: asking again is refused.
    let (code, result, _) = ork(&ws, &["plan", "fix", &id, "1"]).await;
    assert_eq!(code, 1, "{result:#}");
}

/// A fix that's dropped leaves its finding open, not "being fixed" for ever; one that landed stays fixed.
#[test]
fn a_dropped_fix_leaves_its_finding_not_fixed() {
    let proved = |fix: &str, commit: Option<&str>| {
        let mut found = fix_finding("a", "src/a.rs", 1, "wrong", "shows");
        found.proof = Some(orkestr8r::plans::FindingProof {
            fix: Some(fix.into()),
            commit: commit.map(str::to_string),
            ..orkestr8r::plans::FindingProof::of(ProofStatus::Proved, Some("ef01"))
        });
        found
    };
    let mut state = fix_state(vec![
        proved("fix-1", None),
        proved("fix-2", Some("abc1234")),
    ]);
    let outcomes = |state: &orkestr8r::plans::PlanState| {
        let all = state.findings.iter().map(|f| f.outcome());
        all.collect::<Vec<_>>()
    };
    assert_eq!(outcomes(&state), [Some("fixing"), Some("fixed")]);

    state.fix_dropped("fix-1", "dropped");
    state.fix_dropped("fix-2", "dropped");

    assert_eq!(outcomes(&state), [Some("not_fixed"), Some("fixed")]);
}

/// A fix goes to the model you named for the orders it's about, with their limits; when they had
/// different ones, ork picks.
#[test]
fn a_fix_keeps_the_role_and_the_limits_of_its_orders() {
    let source = |id: &str, role: &str, turns: u32| {
        let mut order = fix_source(id, "Do it", None, &[], &["src/**"], &["check"]);
        order.order.role = Some(role.into());
        order.order.max_turns = Some(turns);
        order
    };
    let plan = Plan {
        orders: vec![
            source("a", "b", 40),
            source("c", "b", 120),
            source("d", "other", 40),
        ],
        ..Plan::default()
    };
    let found = |order: &str| fix_finding(order, "src/a.rs", 1, "wrong", "shows");
    let state = fix_state(vec![found("a"), found("c"), found("d")]);

    let same = build_fix_order(&plan, &state, &[1, 2], None).unwrap().order;
    assert_eq!(
        (same.role.as_deref(), same.max_turns),
        (Some("b"), Some(120))
    );
    let mixed = build_fix_order(&plan, &state, &[1, 3], None).unwrap().order;
    assert_eq!(mixed.role, None);
}

#[test]
fn max_parallel_zero_is_a_problem() {
    let plan: Plan = serde_json::from_value(json!({
        "max_parallel": 0,
        "orders": [{ "id": "a", "goal": "Do it", "write_scope": ["src/a.txt"], "checks": ["git grep -q x"] }],
    }))
    .unwrap();
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    let policy = orkestr8r::process::CommandPolicy::new(&["git grep".to_string()]);
    let problems = orkestr8r::plans::validate(
        &plan,
        &ws.repo,
        &policy,
        &orkestr8r::config::OrkConfig::default(),
        &orkestr8r::env::Env::from_process(),
    );
    assert!(
        problems.iter().any(|p| p.contains("max_parallel")),
        "{problems:#?}"
    );
}

/// Whether `second`'s job started when `first`'s had ended. By the jobs, not by `merged`: the next order may start as soon
/// as a job has ended, a moment before its work is merged (seen on a slow Windows machine).
fn one_after_the_other(ws: &Workspace, events: &[Value], first: &str, second: &str) -> bool {
    let job = |order: &str| {
        let started = &events[at(events, order_event(order, "running"))];
        let id = started["job"].as_str().unwrap();
        orkestr8r::jobs::JobStore::new(&ws.repo).load(id).unwrap()
    };
    job(first).finished_at.unwrap() <= job(second).created_at
}

#[tokio::test(flavor = "multi_thread")]
async fn max_parallel_limits_concurrent_orders() {
    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let plan = json!({
        "max_parallel": 1,
        "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
        ],
    });
    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;
    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    assert!(one_after_the_other(&ws, &events, "a", "b"), "{events:#?}");

    let (ws, _servers) = plan_workspace(vec![
        writes("src/a.txt", "AAA\n"),
        writes("src/b.txt", "BBB\n"),
    ])
    .await;
    let plan = json!({
        "max_parallel": 2,
        "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
        ],
    });
    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;
    assert_eq!(code, 0, "{events:#?}\n{stderr}");
    assert!(
        at(&events, order_event("b", "running")) < at(&events, order_event("a", "merged")),
        "b did not run alongside a: {events:#?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn max_parallel_waiting_job_does_not_count() {
    let (ws, _servers) = plan_workspace(vec![
        Script::new()
            .tool_call("ask", json!({ "question": "Which content?" }))
            .then(writes("src/a.txt", "AAA\n")),
        writes("src/b.txt", "BBB\n").then(writes("src/c.txt", "CCC\n")),
    ])
    .await;
    let plan = json!({
        "max_parallel": 1,
        "orders": [
            order("a", "grunt", "src/a.txt", "AAA", &[]),
            order("b", "b", "src/b.txt", "BBB", &[]),
            order("c", "b", "src/c.txt", "CCC", &[]),
        ],
    });

    let (code, events, stderr) = run_plan(&ws, plan, &[]).await;

    assert_eq!(code, 3, "it waits for the answer: {events:#?}\n{stderr}");
    let when = |order: &str, status: &str| at(&events, order_event(order, status));
    // One at a time: b starts when a's job has stopped to ask, c when b's is done.
    assert!(when("a", "waiting") < when("b", "merged"), "{events:#?}");
    assert!(one_after_the_other(&ws, &events, "b", "c"), "{events:#?}");
    assert!(when("c", "merged") > 0);
}

/// A running plan whose one order's job ended with `job_status` (and `job_reason`), written by hand.
fn ended_job_plan(ws: &Workspace, job_status: &str, job_reason: Option<&str>) {
    let now = chrono::Utc::now().to_rfc3339();
    ws.write(
        ".ork/plans/p-abcd/state.json",
        &serde_json::to_string_pretty(&json!({
            "id": "p-abcd",
            "status": "running",
            "branch": "ork/p-abcd",
            "base": "head",
            "base_sha": "a".repeat(64),
            "orders": [{
                "id": "one",
                "status": "running",
                "job": "abcd",
                "jobs": ["abcd"],
            }],
            "created_at": now,
            "updated_at": now,
        }))
        .unwrap(),
    );
    ws.write(
        ".ork/plans/p-abcd/plan.json",
        &serde_json::to_string_pretty(&json!({
            "orders": [{
                "id": "one",
                "goal": "Do the thing",
                "write_scope": ["src/**"],
                "checks": ["git grep -q x"],
            }],
        }))
        .unwrap(),
    );
    let mut job = json!({
        "id": "abcd",
        "status": job_status,
        "goal": "Do the thing",
        "base_sha": "a".repeat(64),
        "branch": "ork/abcd",
        "worktree": ".ork/worktrees/abcd",
        "created_at": now,
        "updated_at": now,
    });
    if let Some(reason) = job_reason {
        job["reason"] = json!(reason);
    }
    ws.write(
        ".ork/jobs/abcd/state.json",
        &serde_json::to_string_pretty(&job).unwrap(),
    );
}

fn saved_order(ws: &Workspace) -> Value {
    let text = std::fs::read_to_string(ws.repo.join(".ork/plans/p-abcd/state.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["orders"][0].clone()
}

#[tokio::test]
async fn status_takes_in_ended_failed_job() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    ended_job_plan(&ws, "failed_checks", Some("checks failed: git grep -q x"));

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("held"), "{}", out.stdout);
    assert!(out.stdout.contains("failed_checks"), "{}", out.stdout);
    let order = saved_order(&ws);
    assert_eq!(order["status"], "held");
    assert_eq!(order["reason"], "failed_checks");
    assert_eq!(order["detail"], "checks failed: git grep -q x");
}

#[tokio::test]
async fn status_passed_job_stays_and_says_merges_when_plan_goes_on() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    ended_job_plan(&ws, "passed", None);

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("passed, merges when the plan goes on"),
        "{}",
        out.stdout
    );
    assert_eq!(saved_order(&ws)["status"], "running");
}

/// It asked a question: it goes on when it's answered.
#[tokio::test]
async fn a_job_that_waits_for_an_answer_hasnt_ended() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    ended_job_plan(&ws, "waiting", None);

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(saved_order(&ws)["status"], "running");
}

#[tokio::test]
async fn retry_takes_in_ended_job_before_looking() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    ended_job_plan(&ws, "failed_checks", Some("checks failed"));

    let out = run_cli(
        &["plan", "retry", "p-abcd", "one"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("runs again"), "{}", out.stdout);
    assert_eq!(saved_order(&ws)["status"], "held");
}

#[tokio::test]
async fn retry_fixed_takes_in_ended_job() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    ended_job_plan(&ws, "failed_checks", Some("checks failed"));

    let out = run_cli(
        &["plan", "retry", "p-abcd", "one", "--fixed"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    // Past the held bail: it reaches --fixed handling (which fails for want of a worktree/report),
    // and the take-in has already saved the order as held.
    assert!(
        !out.stderr.contains("only a held order is retried"),
        "{}\n{}",
        out.stdout,
        out.stderr
    );
    assert_eq!(saved_order(&ws)["status"], "held");
}

#[tokio::test]
async fn status_makes_no_change_while_the_plan_lock_is_held() {
    let ws = Workspace::new("http://127.0.0.1:9/v1", &["git grep"]);
    ended_job_plan(&ws, "failed_checks", Some("checks failed"));
    let _lock = PlanStore::new(&ws.repo).lock("p-abcd").unwrap();

    let out = run_cli(&["plan", "status", "p-abcd"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(saved_order(&ws)["status"], "running");
}

/// An order that asked is `waiting`. Answered, its job can end between two looks of the scheduler, and what doesn't pass
/// is held, whatever the order was marked. (A security review found this: such work would have been merged.)
#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_failed_is_never_merged_whatever_its_order_was_marked() {
    for marked in ["waiting", "verifying", "running"] {
        let (ws, _servers) = plan_workspace(vec![writes("src/a.txt", "nope\n")]).await;
        let orders = json!({ "orders": [order("a", "grunt", "src/a.txt", "AAA", &[])] });
        let id = held_plan(&ws, orders).await;
        let file = ws.repo.join(".ork/plans").join(&id).join("state.json");
        let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(state["orders"][0]["reason"], "failed_checks", "{state:#}");
        state["status"] = json!("running");
        state["orders"][0]["status"] = json!(marked);
        state["orders"][0]["reason"] = Value::Null;
        std::fs::write(&file, state.to_string()).unwrap();

        // The plan's own process goes on from there.
        run_cli(&["__plan", &id], &ws.repo, ws.env.clone()).await;

        let state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(state["orders"][0]["status"], "held", "{marked}: {state:#}");
        assert_eq!(state["orders"][0]["reason"], "failed_checks", "{marked}");
        assert_eq!(state["status"], "waiting", "{marked}");
    }
}
