//! Proofs (v0.9 T09): one finding, one test that fails because of exactly that.

use orkestr8r::answer::AnswerForm;
use orkestr8r::cli::exit;
use orkestr8r::orders::{Form, Order, OrderMode};
use orkestr8r::prove::{Prover, prove_order};
use orkestr8r::review::Finding;
use orkestr8r::secrets::Secrets;
use orkestr8r::tools::PathGuard;
use serde_json::{Value, json};

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::workspace::{Workspace, json_lines};

const CALC: &str = "pub fn one() -> i32 {\n    1\n}\n";
const SENTENCE: &str = "Sum must return the sum of its arguments.";

fn finding() -> Finding {
    Finding {
        path: "src/calc.rs".into(),
        line: 1,
        what: "Sum returns 1".into(),
        case: "Sum(1, 2) returns 1, not 3".into(),
    }
}

fn source_order() -> Order {
    Order {
        goal: "Add Sum".into(),
        context: Some("Sum takes two i32s.".into()),
        paths: vec!["src/calc.rs".into()],
        write_scope: vec!["src/**".into()],
        checks: vec!["cargo test".into()],
        ..Default::default()
    }
}

#[test]
fn prove_order_shape() {
    let order = prove_order(&finding(), &source_order(), "merc");

    assert_eq!(order.answer, Some(Form::Proof));
    assert_eq!(order.mode, OrderMode::Write);
    assert_eq!(order.checks, vec!["cargo test"]);
    assert_eq!(order.write_scope, vec!["src/**"]);
    assert_eq!(order.paths, vec!["src/calc.rs"]);
    assert_eq!(order.kind.as_deref(), Some("test"));
    assert_eq!(order.role.as_deref(), Some("merc"));
    assert_eq!(order.ask, Some(false));
    assert_eq!(order.max_repairs, None);
    assert!(order.goal.contains("src/calc.rs"), "{}", order.goal);
    assert!(order.goal.contains("1"), "{}", order.goal);
    assert!(order.goal.contains("Sum returns 1"), "{}", order.goal);
    assert!(
        order.goal.contains("Sum(1, 2) returns 1, not 3"),
        "{}",
        order.goal
    );
    assert!(order.goal.contains("ONE test"), "{}", order.goal);
    let context = order.context.unwrap();
    assert!(context.contains("Add Sum"), "{context}");
    assert!(context.contains("Sum takes two i32s."), "{context}");
}

#[test]
fn prove_order_adds_the_findings_path() {
    let mut source = source_order();
    source.paths = vec!["docs/spec.md".into()];
    let order = prove_order(&finding(), &source, "merc");
    assert_eq!(order.paths, vec!["docs/spec.md", "src/calc.rs"]);
}

fn prover_in(dir: &std::path::Path) -> Prover {
    let guard = PathGuard::new(dir, &["**".to_string()], Secrets::built_in()).unwrap();
    Prover::new(guard, format!("Goal.\n{SENTENCE}"))
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ork-prove-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn prover_accepts_a_proved_answer_whose_sentence_is_in_a_file() {
    let dir = temp_dir("file");
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("docs/spec.md"), format!("Spec.\n\n{SENTENCE}\n")).unwrap();
    let mut prover = prover_in(&dir);

    let problems = prover.problems(Some(
        &json!({
            "proved": true,
            "test": "test_sum",
            "message": "expected 3, got 1",
            "sentence": SENTENCE,
            "source": "docs/spec.md",
        })
        .to_string(),
    ));

    assert!(problems.is_empty(), "{problems:?}");
    let proof = prover.proof().unwrap();
    assert!(proof.proved);
    assert_eq!(proof.test.as_deref(), Some("test_sum"));
    assert_eq!(proof.source.as_deref(), Some("docs/spec.md"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prover_accepts_a_sentence_in_the_order() {
    let dir = temp_dir("order");
    let mut prover = prover_in(&dir);

    let problems = prover.problems(Some(
        &json!({
            "proved": true,
            "test": "test_sum",
            "message": "expected 3, got 1",
            "sentence": SENTENCE,
            "source": "order",
        })
        .to_string(),
    ));

    assert!(problems.is_empty(), "{problems:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prover_rejects_a_sentence_not_on_disk() {
    let dir = temp_dir("missing");
    std::fs::write(dir.join("spec.md"), "Something else entirely.\n").unwrap();
    let mut prover = prover_in(&dir);

    let problems = prover.problems(Some(
        &json!({
            "proved": true,
            "test": "test_sum",
            "message": "expected 3, got 1",
            "sentence": SENTENCE,
            "source": "spec.md",
        })
        .to_string(),
    ));

    assert!(!problems.is_empty(), "{problems:?}");
    assert!(prover.proof().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prover_rejects_proved_without_test_message_sentence_source() {
    let dir = temp_dir("fields");
    let mut prover = prover_in(&dir);

    let problems = prover.problems(Some(&json!({ "proved": true }).to_string()));

    assert_eq!(problems.len(), 4, "{problems:?}");
    assert!(prover.proof().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prover_rejects_proved_false_without_a_reason() {
    let dir = temp_dir("noreason");
    let mut prover = prover_in(&dir);

    let problems = prover.problems(Some(&json!({ "proved": false }).to_string()));

    assert!(!problems.is_empty(), "{problems:?}");
    assert!(prover.proof().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prover_accepts_proved_false_with_a_reason() {
    let dir = temp_dir("reason");
    let mut prover = prover_in(&dir);

    let problems = prover.problems(Some(
        &json!({ "proved": false, "reason": "a style remark: no test can show it" }).to_string(),
    ));

    assert!(problems.is_empty(), "{problems:?}");
    let proof = prover.proof().unwrap();
    assert!(!proof.proved);
    assert_eq!(
        proof.reason.as_deref(),
        Some("a style remark: no test can show it")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prover_rejects_no_json_block() {
    let dir = temp_dir("nojson");
    let mut prover = prover_in(&dir);
    assert!(!prover.problems(None).is_empty());
    assert!(!prover.problems(Some("{not json")).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// --- Job runs against the fake server ---

fn proof_order_json() -> Value {
    json!({
        "goal": "Prove the finding. It must return 3, says the finding.",
        "context": format!("The order it was made for:\nAdd Sum. {SENTENCE}"),
        "write_scope": ["**"],
        "checks": ["sh prove.sh"],
        "answer": "proof",
        "max_repairs": 0,
        "ask": false,
    })
}

async fn proof_order(ws: &Workspace, order: &Value) -> (i32, Value) {
    let file = ws.dir().join("order.json");
    std::fs::write(&file, order.to_string()).unwrap();
    let out = run_cli(
        &["run", file.to_str().unwrap(), "--json"],
        &ws.repo,
        ws.env.clone(),
    )
    .await;
    let result = json_lines(&out.stdout).pop().unwrap_or(Value::Null);
    assert!(result != Value::Null, "{}{}", out.stdout, out.stderr);
    (out.code, result)
}

async fn proving_workspace(script: Script) -> (Workspace, FakeModelServer) {
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::new(&server.base_url(), &["sh"]);
    ws.write("src/calc.rs", CALC);
    ws.commit("initial");
    (ws, server)
}

fn writes_failing_check() -> Script {
    Script::new().tool_call(
        "write_file",
        json!({
            "path": "prove.sh",
            "content": "echo test_sum_fails\necho 'expected 3, got 2'\nexit 1\n",
        }),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_test_with_its_name_and_message_is_proved() {
    let script = writes_failing_check().tool_call(
        "finish",
        json!({
            "summary": "Wrote the test.",
            "answer": {
                "proved": true,
                "test": "test_sum_fails",
                "message": "expected 3, got 2",
                "sentence": SENTENCE,
                "source": "order",
            },
        }),
    );
    let (ws, _server) = proving_workspace(script).await;

    let (code, result) = proof_order(&ws, &proof_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    let proof = &result["report"]["proof"];
    assert_eq!(proof["proved"], true, "{result:#}");
    assert_eq!(proof["test"], "test_sum_fails");
    assert_eq!(proof["message"], "expected 3, got 2");
    assert_eq!(proof["sentence"], SENTENCE);
    assert_eq!(proof["source"], "order");
    assert_eq!(result["report"]["summary"], "Wrote the test.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_not_in_the_output_goes_back() {
    let script = writes_failing_check().tool_call(
        "finish",
        json!({
            "summary": "Wrote the test.",
            "answer": {
                "proved": true,
                "test": "test_sum_fails",
                "message": "not in the output",
                "sentence": SENTENCE,
                "source": "order",
            },
        }),
    );
    let (ws, _server) = proving_workspace(script).await;

    let (code, result) = proof_order(&ws, &proof_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    let proof = &result["report"]["proof"];
    assert_eq!(proof["proved"], false, "{result:#}");
    assert!(
        proof["reason"]
            .as_str()
            .unwrap()
            .contains("not in the output"),
        "{result:#}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn proved_false_with_a_reason_passes_and_runs_no_checks() {
    let script = Script::new().tool_call(
        "finish",
        json!({
            "summary": "No test can show it.",
            "answer": {
                "proved": false,
                "reason": "a style remark: no test can show it",
            },
        }),
    );
    let (ws, _server) = proving_workspace(script).await;

    let (code, result) = proof_order(&ws, &proof_order_json()).await;

    assert_eq!(code, exit::OK, "{result:#}");
    assert_eq!(result["status"], "passed", "{result:#}");
    let proof = &result["report"]["proof"];
    assert_eq!(proof["proved"], false, "{result:#}");
    assert_eq!(
        proof["reason"], "a style remark: no test can show it",
        "{result:#}"
    );
    assert_eq!(result["report"]["checks"], json!([]), "{result:#}");
}

/// A claim the checks didn't bear out is no proof, also when the job ends before it's put right.
#[tokio::test]
async fn a_rejected_claim_of_a_job_that_stops_proves_nothing() {
    let claim = json!({
        "summary": "Wrote the test.",
        "answer": {
            "proved": true, "test": "test_sum_fails", "message": "not in the output",
            "sentence": SENTENCE, "source": "order",
        },
    });
    let script = writes_failing_check()
        .tool_call("finish", claim)
        .text("Hm.")
        .text("Hm.")
        .text("Hm.");
    let (ws, _server) = proving_workspace(script).await;
    let mut order = proof_order_json();
    order["max_repairs"] = json!(2);

    let (_, result) = proof_order(&ws, &order).await;

    assert_eq!(result["status"], "gave_up", "{result:#}");
    assert!(result["report"].get("proof").is_none(), "{result:#}");
}

/// It writes a test and a check has to fail: a read-only one could never be proved.
#[tokio::test]
async fn a_read_only_proof_is_refused() {
    let (ws, server) = proving_workspace(Script::new()).await;
    let order = json!({ "goal": "g", "mode": "readonly", "answer": "proof" });

    let (code, result) = proof_order(&ws, &order).await;

    assert_eq!(code, exit::ERROR, "{result:#}");
    assert!(result.to_string().contains("mode: write"), "{result:#}");
    assert!(server.requests().is_empty());
}

/// A sentence from the finding, or one the prover wrote into a file itself, asks for nothing: with
/// those, any claim could be "proved". Both were possible, and the first one happened.
#[tokio::test(flavor = "multi_thread")]
async fn a_quote_from_the_finding_or_from_its_own_file_is_no_proof() {
    let own = "It must be 3, I say.";
    let notes = Script::new().tool_call(
        "write_file",
        json!({ "path": "docs/notes.md", "content": format!("{own}\n") }),
    );
    for (first, sentence, source, says) in [
        (
            Script::new(),
            "It must return 3, says the finding.",
            "order",
            "not in the order",
        ),
        (notes, own, "docs/notes.md", "when you started"),
    ] {
        let script = first
            .tool_call(
                "write_file",
                json!({
                    "path": "prove.sh",
                    "content": "echo test_sum_fails\necho 'expected 3, got 2'\nexit 1\n",
                }),
            )
            .tool_call(
                "finish",
                json!({ "summary": "Wrote the test.", "answer": {
                    "proved": true,
                    "test": "test_sum_fails",
                    "message": "expected 3, got 2",
                    "sentence": sentence,
                    "source": source,
                }}),
            );
        let (ws, _server) = proving_workspace(script).await;

        let (_, result) = proof_order(&ws, &proof_order_json()).await;

        let proof = &result["report"]["proof"];
        assert_eq!(proof["proved"], false, "{result:#}");
        assert!(
            proof["reason"].as_str().unwrap().contains(says),
            "{result:#}"
        );
    }
}
