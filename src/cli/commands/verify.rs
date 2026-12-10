//! `ork verify JOB [--role R]` (v0.6 T09): a verifier on a passed job. Another model gets the
//! order, the change and the checks, and must write a test that fails because of the change, or
//! say why it finds none (src/verify.rs). It runs as a job built on the verified one, here, like
//! `ork run`; its verdict goes into the verified job's report.

use anyhow::{Context, bail};
use clap::Args;
use serde_json::json;

use crate::cli::{CliContext, CommandResult, exit};
use crate::config;
use crate::events::{EventSink, FileSink, OrkEvent};
use crate::git::Git;
use crate::jobs::JobStore;
use crate::orders::JobStatus;
use crate::process::ProcessRunner;

#[derive(Debug, Args)]
pub struct VerifyArgs {
    /// The passed job to verify
    pub job: String,
    /// The verifier's role (default: the cheapest free one in the pool whose model isn't the
    /// job's, else the job's own role)
    #[arg(long, value_name = "NAME")]
    pub role: Option<String>,
}

pub async fn run(ctx: &CliContext, args: VerifyArgs) -> anyhow::Result<CommandResult> {
    let git = Git::new(ProcessRunner::new(ctx.env.clone()));
    let root = git.repo_root(&ctx.cwd).await?;
    let store = JobStore::new(&root);
    let id = args.job.strip_prefix("ork/").unwrap_or(&args.job);
    let state = store.load(id)?;
    if state.status != JobStatus::Passed {
        bail!(
            "job {id} is {}: a verifier tries to break a change that passed",
            state.status.as_str()
        );
    }
    let config = config::load(&ctx.cwd, &ctx.env)?.config;
    let order = store.load_order(id)?;
    let tip = git
        .run(
            &root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("refs/heads/{}", state.branch),
            ],
        )
        .await
        .with_context(|| format!("job {id}'s branch {} is gone", state.branch))?
        .trim()
        .to_string();
    let diff = git.patch(&root, &state.base_sha, &tip).await?;
    let role =
        crate::verify::pick_role(&config, &ctx.env, args.role.as_deref(), &state, &root).await;
    let verifier_order = crate::verify::verifier_order(&order, &diff, &role);
    let file = store.paths(id).dir.join("verify-order.json");
    std::fs::write(&file, serde_json::to_vec_pretty(&verifier_order)?)
        .with_context(|| format!("writing {}", file.display()))?;
    ctx.say(&format!("a verifier on {id}, as role {role}"));

    // The verifier is a job like any other, built on the verified one; it runs here.
    let run_args = super::run::RunArgs {
        order: Some(file),
        goal: None,
        context: None,
        paths: Vec::new(),
        scope: Vec::new(),
        checks: Vec::new(),
        readonly: false,
        roles: Vec::new(),
        kind: None,
        max_turns: None,
        max_repairs: None,
        max_minutes: None,
        max_tokens: None,
        max_cost: None,
        escalate: false,
        detach: false,
        wait: false,
        timeout: None,
        base: Some(id.to_string()),
    };
    let ran = super::run::run(ctx, run_args).await?;
    let verifier_id = ran.job.clone().context("the verifier's job didn't start")?;
    let verifier = store.load(&verifier_id)?;
    let verification = crate::verify::verdict(&store, &verifier);
    crate::verify::record(&store, id, &verification)?;
    let event = OrkEvent::Verify {
        job: id.to_string(),
        verifier: verifier_id.clone(),
        verdict: verification.verdict.clone(),
        test: (!verification.files.is_empty()).then(|| verification.files.join(", ")),
    };
    ctx.emit(event.clone());
    FileSink::new(store.paths(id).events).emit(&event);

    let code = match verification.verdict.as_str() {
        "held_up" => {
            // Nothing to keep: the verifier's job goes.
            super::jobs::discard_one(ctx, &git, &root, &store, &verifier_id).await?;
            ctx.say(&format!("{id} held up: the verifier found nothing"));
            exit::OK
        }
        "found" => {
            ctx.say(&format!(
                "the verifier found something in {id}: {} (its test: {}; ork diff {verifier_id})",
                verification.check.as_deref().unwrap_or("a check failed"),
                verification.files.join(", ")
            ));
            exit::CHECKS_FAILED
        }
        _ => {
            ctx.say(&format!(
                "no verdict on {id}: {}",
                verification
                    .detail
                    .as_deref()
                    .unwrap_or("the verifier didn't finish")
            ));
            exit::ERROR
        }
    };
    let mut result = CommandResult::new(&verification.verdict, code)
        .with_data(json!({ "verification": verification }));
    result.job = Some(id.to_string());
    Ok(result)
}
