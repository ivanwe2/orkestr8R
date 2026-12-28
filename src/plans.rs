//! Plans (v0.6): an order file's shape plus `id` and `needs` per order, checks for the whole plan,
//! and a `base` for the plan. Validation, the order of needs, and the plan's state on disk
//! (`.ork/plans/<id>/`) live here; running one is src/scheduler.rs. Contracts: docs/plan-v0.6.md,
//! docs/cli.md.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{OrkConfig, SandboxMode};
use crate::env::Env;
use crate::events::{EventLine, OrkEvent};
use crate::jobs::write_atomic;
use crate::orders::{self, CheckResult, Order, OrderMode};
use crate::plan_file::{Format, PlanFile};
use crate::process::CommandPolicy;
use crate::recover::MAX_RECOVER;
use crate::tools::guard::scope_set;

/// One order of a plan: an order (docs/cli.md) plus its `id` and `needs`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlanOrder {
    pub id: String,
    /// Ids of orders that must be merged first.
    #[serde(default)]
    pub needs: Vec<String>,
    /// A verifier before its merge (v0.6 T09): `true`, `false` or `{ "role": NAME }`; wins over
    /// the plan's `verify`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<crate::verify::VerifySetting>,
    /// A review after its merge (v0.9 T05): `true`, `false` or `{ "role": NAME }`; wins over the
    /// plan's `review`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::verify::VerifySetting>,
    /// The numbers of the findings this order fixes (v0.9 T09): ork's own field, set when it
    /// adds a fix order; refused in a plan file someone writes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<usize>,
    #[serde(flatten)]
    pub order: Order,
}

/// The plan file: orders with ids and needs, plus checks for the whole plan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Free text, shown by `ork plan status`.
    pub name: Option<String>,
    /// Run on the plan's branch after each merge.
    pub checks: Vec<String>,
    /// `head` (the default) or `worktree`. Not a job id.
    pub base: Option<String>,
    /// A verifier for every order before its merge (v0.6 T09): `true` or `{ "role": NAME }`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify: Option<crate::verify::VerifySetting>,
    /// A review for every order after its merge (v0.9 T05): `true` or `{ "role": NAME }`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::verify::VerifySetting>,
    /// How many times each order may run again by itself after its merge broke something (v0.7
    /// T08, src/recover.rs): 0 (the default: held for the chief) to 2.
    #[serde(alias = "recover", skip_serializing_if = "is_zero")]
    pub auto_retries: u32,
    /// How many orders may run at once (v0.9.7): absent, no limit of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel: Option<u32>,
    pub orders: Vec<PlanOrder>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Is `id` a valid order id: `[a-z0-9-]{1,32}`?
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Every problem with `plan`, at once (the chief fixes them all in one go). `root` is the repo root
/// the orders' paths are relative to; `policy` is the command allow-list; `config` names the roles;
/// `env` is the one the checks will run with (their programs are looked up on its PATH).
pub fn validate(
    plan: &Plan,
    root: &Path,
    policy: &CommandPolicy,
    config: &OrkConfig,
    env: &Env,
) -> Vec<String> {
    let mut problems = Vec::new();
    // A check that can't start would only show up after a whole job (or merge): find its program
    // now, the way it will run. Not in docker mode: there the programs are the image's.
    let here = config.sandbox.mode != SandboxMode::Docker;
    // As a job finds them.
    let env = crate::packages::with_programs_of(env, root, &config.worktree.link);
    let missing = |cmd: &str| -> Option<String> {
        let argv = policy.check(cmd).ok()?;
        (here && crate::process::find(&argv[0], &env, root).is_none()).then(|| argv[0].clone())
    };
    if plan.orders.is_empty() {
        problems.push("orders: a plan needs at least one".to_string());
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for o in &plan.orders {
        if !valid_id(&o.id) {
            problems.push(format!(
                "orders: id \"{}\": lower-case letters, digits and -, up to 32",
                o.id
            ));
        } else if !seen.insert(&o.id) {
            problems.push(format!("orders: id \"{}\" is used twice", o.id));
        }
        if o.order.base.is_some() {
            problems.push(format!(
                "{}: base: a plan's order can't set it; the plan does",
                o.id
            ));
        }
        if o.order.mode == OrderMode::Readonly {
            problems.push(format!(
                "{}: mode: a plan changes code; send an investigation with ork ask or ork run --readonly",
                o.id
            ));
        }
        // A file that isn't there yet is fine when an order this one needs may write it.
        let written_before: Vec<_> = all_needed(plan, o)
            .iter()
            .filter_map(|needed| scope_set(&needed.order.write_scope).ok())
            .collect();
        let comes_later = |path: &str| written_before.iter().any(|scope| scope.is_match(path));
        for problem in orders::validate_but(&o.order, root, policy, comes_later) {
            problems.push(format!("{}: {problem}", o.id));
        }
        for cmd in &o.order.checks {
            if let Some(program) = missing(cmd) {
                problems.push(format!(
                    "{}: checks: {cmd}: `{program}` isn't on PATH",
                    o.id
                ));
            }
        }
        if let Some(role) = &o.order.role
            && role != crate::routing::AUTO
            && !config.roles.contains_key(role)
        {
            problems.push(format!("{}: role: \"{role}\" isn't in roles", o.id));
        }
        for need in &o.needs {
            if !plan.orders.iter().any(|other| &other.id == need) {
                problems.push(format!(
                    "{}: needs: \"{need}\" isn't an order in the plan",
                    o.id
                ));
            }
        }
    }
    if let Some(cycle) = find_cycle(plan) {
        problems.push(format!("needs: a cycle: {}", cycle.join(" → ")));
    }
    for cmd in &plan.checks {
        if let Err(refused) = policy.check(cmd) {
            let refused = if policy.unlisted(cmd) {
                format!("{refused}; {}", crate::process::policy::how_to_allow(cmd))
            } else {
                refused
            };
            problems.push(format!("checks: {cmd}: {refused}"));
        } else if let Some(program) = missing(cmd) {
            problems.push(format!("checks: {cmd}: `{program}` isn't on PATH"));
        } else if let Some((file, how)) = orders::no_project_here(cmd, root)
            && !plan
                .orders
                .iter()
                .any(|o| o.order.write_scope.iter().any(|scope| scope == file))
        {
            problems.push(format!("checks: {cmd}: {how}"));
        }
    }
    // A verifier's role, when one is named, must exist.
    let verify_roles = plan
        .verify
        .iter()
        .chain(plan.orders.iter().filter_map(|o| o.verify.as_ref()))
        .filter_map(|v| v.wanted().flatten());
    for role in verify_roles {
        if !config.roles.contains_key(&role) {
            problems.push(format!("verify: role \"{role}\" isn't in roles"));
        }
    }
    // A reviewer's role, when one is named, must exist too.
    let review_roles = plan
        .review
        .iter()
        .chain(plan.orders.iter().filter_map(|o| o.review.as_ref()))
        .filter_map(|v| v.wanted().flatten());
    for role in review_roles {
        if !config.roles.contains_key(&role) {
            problems.push(format!("review: role \"{role}\" isn't in roles"));
        }
    }
    // Every field of the setting may be left out, so nothing at all parses as well.
    let empty = |setting: &crate::verify::VerifySetting| {
        let nothing = crate::verify::VerifySetting::Role {
            role: None,
            prove: None,
        };
        *setting == nothing
    };
    for (what, setting) in std::iter::once(("the plan", [&plan.verify, &plan.review])).chain(
        plan.orders
            .iter()
            .map(|o| (o.id.as_str(), [&o.verify, &o.review])),
    ) {
        if setting.into_iter().flatten().any(empty) {
            problems.push(format!(
                "{what}: an empty verify or review: true, false, or its fields (role; prove)"
            ));
        }
    }
    // `prove` belongs to a review, not a verifier.
    let prove_in_verify = |verify: &crate::verify::VerifySetting| {
        matches!(
            verify,
            crate::verify::VerifySetting::Role { prove: Some(_), .. }
        )
    };
    if plan.verify.as_ref().is_some_and(prove_in_verify) {
        problems.push("verify: prove: only a review proves findings".to_string());
    }
    for o in &plan.orders {
        if o.verify.as_ref().is_some_and(prove_in_verify) {
            problems.push(format!(
                "{}: verify: prove: only a review proves findings",
                o.id
            ));
        }
    }
    if let Some(base) = &plan.base
        && base != "head"
        && base != "worktree"
    {
        problems.push("base: head or worktree".to_string());
    }
    if plan.auto_retries > MAX_RECOVER {
        problems.push(format!("auto_retries: 0 to {MAX_RECOVER}"));
    }
    if plan.max_parallel == Some(0) {
        problems.push("max_parallel: 1 or more".to_string());
    }
    problems
}

/// The keys of `plan` that no field takes, which reading it would drop without a word: an order
/// with `depends_on` instead of `needs` would run too early.
pub fn unknown_fields(plan: &Value) -> Vec<String> {
    let mut unknown = Vec::new();
    // Only the keys matter here: a value of the wrong type is an error when the plan is read.
    let _: Result<Plan, _> = serde_ignored::deserialize(plan, |path| {
        unknown.push(format!("{path}: not a field of a plan"));
    });
    // An order is flattened into its plan order, where serde_ignored can't see: its keys alone.
    for (i, order) in plan["orders"].as_array().into_iter().flatten().enumerate() {
        let Some(mut fields) = order.as_object().cloned() else {
            continue;
        };
        let id = fields.remove("id");
        let id = id.as_ref().and_then(Value::as_str).map(str::to_string);
        // `fixes` is ork's own field: left in, so a plan file that writes it is refused.
        for own in ["needs", "verify", "review"] {
            fields.remove(own);
        }
        let _: Result<Order, _> = serde_ignored::deserialize(Value::Object(fields), |path| {
            let path = path.to_string();
            let near = crate::plan_file::order_field_like(&path);
            unknown.push(format!(
                "{}: {path}: not a field of an order{}",
                id.clone().unwrap_or_else(|| format!("orders[{i}]")),
                near.map_or(String::new(), |near| format!(" (did you mean `{near}`?)"))
            ));
        });
    }
    unknown
}

/// Every order `order` needs, directly or through others.
fn all_needed<'a>(plan: &'a Plan, order: &'a PlanOrder) -> Vec<&'a PlanOrder> {
    let mut found: Vec<&PlanOrder> = Vec::new();
    let mut next: Vec<&str> = order.needs.iter().map(String::as_str).collect();
    while let Some(id) = next.pop() {
        // Seen already, or a cycle back to where it started (a problem of its own).
        if id == order.id || found.iter().any(|o| o.id == id) {
            continue;
        }
        if let Some(needed) = plan.orders.iter().find(|o| o.id == id) {
            next.extend(needed.needs.iter().map(String::as_str));
            found.push(needed);
        }
    }
    found
}

/// The first cycle in the needs, as its path (`a → b → a`), by depth-first search. `None` when the
/// needs are acyclic.
fn find_cycle(plan: &Plan) -> Option<Vec<String>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        OnPath,
        Done,
    }
    let mut marks: HashMap<&str, Mark> = HashMap::new();
    let mut path: Vec<&str> = Vec::new();

    fn visit<'a>(
        id: &'a str,
        plan: &'a Plan,
        marks: &mut HashMap<&'a str, Mark>,
        path: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        marks.insert(id, Mark::OnPath);
        path.push(id);
        if let Some(o) = plan.orders.iter().find(|o| o.id == id) {
            for need in &o.needs {
                match marks.get(need.as_str()).copied().unwrap_or(Mark::New) {
                    Mark::OnPath => {
                        // The cycle: from the first sighting of `need` around the path.
                        let start = path.iter().position(|p| *p == need)?;
                        let mut cycle: Vec<String> =
                            path[start..].iter().map(|s| s.to_string()).collect();
                        cycle.push(need.to_string());
                        return Some(cycle);
                    }
                    Mark::New => {
                        if let Some(cycle) = visit(need, plan, marks, path) {
                            return Some(cycle);
                        }
                    }
                    Mark::Done => {}
                }
            }
        }
        path.pop();
        marks.insert(id, Mark::Done);
        None
    }

    for o in &plan.orders {
        if marks.get(o.id.as_str()).copied().unwrap_or(Mark::New) == Mark::New
            && let Some(cycle) = visit(&o.id, plan, &mut marks, &mut path)
        {
            return Some(cycle);
        }
    }
    None
}

/// The orders sorted so every order comes after what it needs (Kahn's algorithm; among those ready,
/// the plan's own order). Only called on a valid plan.
pub fn in_order(plan: &Plan) -> Vec<&PlanOrder> {
    let mut remaining: Vec<&PlanOrder> = plan.orders.iter().collect();
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut sorted: Vec<&PlanOrder> = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let next = remaining
            .iter()
            .position(|o| o.needs.iter().all(|n| done.contains(n.as_str())))
            .expect("a valid plan's needs are acyclic");
        let o = remaining.remove(next);
        done.insert(&o.id);
        sorted.push(o);
    }
    sorted
}

/// The literal part of a glob: a glob with no wildcard is its whole text; else the folders before
/// its first `*`, `?`, `[` or `{` (`src/**` and `src/a*.rs` give `src/`, `src*` gives ``, which
/// is a prefix of everything: it may match `srcfoo/x`).
fn literal_part(glob: &str) -> &str {
    match glob.find(['*', '?', '[', '{']) {
        None => glob,
        Some(cut) => match glob[..cut].rfind('/') {
            Some(i) => &glob[..=i],
            None => "",
        },
    }
}

/// Is `prefix` a path prefix of `path`, compared per `/` component (`src/` is a prefix of
/// `src/a.rs`; `src/a/` isn't of `src/b/`)?
fn is_prefix(prefix: &str, path: &str) -> bool {
    if prefix == path {
        return true;
    }
    let prefix_parts: Vec<&str> = prefix.split('/').filter(|p| !p.is_empty()).collect();
    let path_parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    prefix_parts.len() <= path_parts.len()
        && prefix_parts.iter().zip(&path_parts).all(|(a, b)| a == b)
}

/// The lines of a held order's detail for a short view (`ork plan status`, the dashboard): all of
/// it when it has at most `n + 1` lines; else its first line (what happened) and the first `n`
/// lines after it that look like a failure, or its last `n` lines when none do. A check's output
/// starts with the tests that passed, so its head says nothing.
pub fn detail_excerpt(detail: &str, n: usize) -> Vec<&str> {
    let lines: Vec<&str> = detail.lines().collect();
    if lines.len() <= n + 1 {
        return lines;
    }
    let rest = &lines[1..];
    let failing: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|line| looks_failed(line))
        .take(n)
        .collect();
    let mut shown = vec![lines[0]];
    if failing.is_empty() {
        shown.extend_from_slice(&rest[rest.len() - n..]);
    } else {
        shown.extend(failing);
    }
    shown
}

fn looks_failed(line: &str) -> bool {
    if line.contains('✔') || line.trim_end().ends_with(" ok") {
        return false;
    }
    let lower = line.to_lowercase();
    ["error", "fail", "panic", "assert", "expected", "✖", "✗"]
        .iter()
        .any(|word| lower.contains(word))
}

/// True when any glob of `a` and any glob of `b` may match the same path: one's literal part is a
/// path prefix of the other's. Conservative: a false "may overlap" costs waiting, a missed one a
/// conflict.
pub fn scopes_may_overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|ga| {
        let la = literal_part(ga);
        b.iter().any(|gb| {
            let lb = literal_part(gb);
            is_prefix(la, lb) || is_prefix(lb, la)
        })
    })
}

/// The pairs of `orders` (their positions) whose write scopes may overlap: they never run side by
/// side.
pub fn overlaps(orders: &[&PlanOrder]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for (i, a) in orders.iter().enumerate() {
        for (j, b) in orders.iter().enumerate().skip(i + 1) {
            if scopes_may_overlap(&a.order.write_scope, &b.order.write_scope) {
                pairs.push((i, j));
            }
        }
    }
    pairs
}

/// What's worth knowing about a valid plan before it runs (`ork plan check`, `ork plan draft`).
pub fn notes(plan: &Plan) -> Vec<String> {
    let orders = in_order(plan);
    let mut notes: Vec<String> = overlaps(&orders)
        .into_iter()
        .map(|(i, j)| {
            format!(
                "{} and {} may overlap (write_scope): they won't run side by side",
                orders[i].id, orders[j].id
            )
        })
        .collect();
    notes.push(match widest(plan) {
        0 | 1 => "one order at a time".to_string(),
        n => format!("about {n} side by side"),
    });
    if let Some(note) = most_it_costs(plan) {
        notes.push(note);
    }
    notes
}

/// The most the orders with a `max_cost` can spend: it's a budget per job, so each recovery may
/// spend it again, and so may each job's verifier and its review. A plan that proves may run a
/// proof and a fix for up to three findings, counted once, not per order. None when no order has
/// one.
fn most_it_costs(plan: &Plan) -> Option<String> {
    let budgets: Vec<f64> = plan
        .orders
        .iter()
        .filter_map(|o| {
            let jobs = f64::from(1 + plan.auto_retries);
            let mut each = 1.0;
            if wants_verifier(plan, &o.id).is_some() {
                each += 1.0;
            }
            if wants_reviewer(plan, &o.id).is_some() {
                each += 1.0;
            }
            o.order.max_cost.map(|cost| cost * jobs * each)
        })
        .collect();
    // A proof and its fix are jobs of their own, at the most expensive order's `max_cost`.
    let proving = plan.orders.iter().any(|o| wants_prove(plan, &o.id));
    let extra = if proving {
        plan.orders
            .iter()
            .filter_map(|o| o.order.max_cost)
            .fold(0.0_f64, f64::max)
            * 2.0
            * MAX_AUTO_FIXES as f64
    } else {
        0.0
    };
    if budgets.is_empty() {
        return None;
    }
    let without = plan.orders.len() - budgets.len();
    let rest = if without == 0 {
        String::new()
    } else {
        format!("; {without} more have no max_cost of their own")
    };
    let climbs = if plan.orders.iter().any(|o| o.order.escalate) {
        ", escalations not counted"
    } else {
        ""
    };
    let fixes = if proving {
        ", and proving and fixing up to three findings,"
    } else {
        ""
    };
    Some(format!(
        "at most {} for {} (max_cost per job, recoveries, verifiers, reviews{fixes} included{climbs}){rest}",
        crate::stats::money(budgets.iter().copied().sum::<f64>() + extra),
        if budgets.len() == 1 {
            "1 order".to_string()
        } else {
            format!("{} orders", budgets.len())
        }
    ))
}

/// At most this many auto fixes per plan, counted by findings with `proof.status == Proved`;
/// manual fixes do not consume the cap.
pub const MAX_AUTO_FIXES: usize = 3;

/// Whether a finding of `order`'s review is proved: the order's `review`, else the plan's; no
/// review is off, `true` is on, else `prove.unwrap_or(true)`. Off for an order with `fixes`.
pub fn wants_prove(plan: &Plan, order: &str) -> bool {
    let Some(found) = plan.orders.iter().find(|o| o.id == order) else {
        return false;
    };
    if !found.fixes.is_empty() {
        return false;
    }
    let setting = found.review.as_ref().or(plan.review.as_ref());
    setting.is_some_and(|setting| setting.prove())
}

/// `fix-N` with the smallest N that's free: the next id for an auto fix order.
pub fn next_fix_id(plan: &Plan) -> String {
    let mut n = 1;
    while plan.orders.iter().any(|o| o.id == format!("fix-{n}")) {
        n += 1;
    }
    format!("fix-{n}")
}

/// The verifier's role an order wants (`Some(None)`: picked), or `None` for no verifier: the
/// order's own `verify`, else the plan's.
pub fn wants_verifier(plan: &Plan, order: &str) -> Option<Option<String>> {
    let own = plan
        .orders
        .iter()
        .find(|o| o.id == order)
        .and_then(|o| o.verify.as_ref());
    own.or(plan.verify.as_ref())
        .and_then(crate::verify::VerifySetting::wanted)
}

/// The reviewer's role an order wants (`Some(None)`: picked), or `None` for no review: the order's
/// own `review`, else the plan's.
pub fn wants_reviewer(plan: &Plan, order: &str) -> Option<Option<String>> {
    let own = plan
        .orders
        .iter()
        .find(|o| o.id == order)
        .and_then(|o| o.review.as_ref());
    own.or(plan.review.as_ref())
        .and_then(crate::verify::VerifySetting::wanted)
}

/// The most orders the scheduler would run at once if every job took the same time: the biggest
/// batch [`crate::scheduler::ready`] gives, starting from every order `pending` and merging each
/// batch before the next. 0 for a plan with no orders.
pub fn widest(plan: &Plan) -> usize {
    let mut state = PlanState {
        id: "p-widest".to_string(),
        name: None,
        status: PlanStatus::Running,
        branch: "ork/p-widest".to_string(),
        base: "head".to_string(),
        base_sha: String::new(),
        orders: plan
            .orders
            .iter()
            .map(|o| OrderState::pending(&o.id))
            .collect(),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        finished_at: None,
        reason: None,
        start_checks: None,
        width: None,
        findings: Vec::new(),
        unreviewed: Vec::new(),
        flaky: Vec::new(),
        preparing: None,
    };
    let mut widest = 0;
    loop {
        let batch = crate::scheduler::ready(plan, &state);
        if batch.is_empty() {
            return widest;
        }
        widest = widest.max(batch.len());
        for o in &batch {
            if let Some(s) = state.order_mut(&o.id) {
                s.status = OrderStatus::Merged;
            }
        }
    }
}

/// Something that happened in a plan that whoever waits for it may act on (`ork plan wait --change`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlanChange {
    /// `merged`, `held`, `asks` or `review`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// Why it's held, or what came of a review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The changes in a plan's events from byte `from` on, and where the next look goes on: after the
/// last whole line. A line still being written waits for its end; a whole one that can't be read (an
/// event of a newer ork, say) is passed over, or a wait would hang on it for good.
pub fn changes_in(log: &[u8], from: usize) -> (Vec<PlanChange>, usize) {
    let mut at = from.min(log.len());
    let mut changes = Vec::new();
    while let Some(len) = log[at..].iter().position(|byte| *byte == b'\n') {
        let line = String::from_utf8_lossy(&log[at..at + len]);
        changes.extend(EventLine::parse(&line).and_then(|line| change_of(&line.event)));
        at += len + 1;
    }
    (changes, at)
}

/// The change an event is; `None` for one nobody has to act on.
fn change_of(event: &OrkEvent) -> Option<PlanChange> {
    let (kind, order, job, detail) = match event {
        OrkEvent::Merge { order, job, ok, .. } if *ok => {
            ("merged", Some(order.clone()), Some(job.clone()), None)
        }
        OrkEvent::Order {
            order,
            status,
            job,
            reason,
            ..
        } => {
            let kind = match status.as_str() {
                "held" => "held",
                "waiting" => "asks",
                _ => return None,
            };
            (kind, Some(order.clone()), job.clone(), reason.clone())
        }
        OrkEvent::Review {
            review_job,
            findings,
            no_answer,
            ..
        } => {
            let came = match findings {
                _ if *no_answer => "no answer".to_string(),
                1 => "1 finding".to_string(),
                n => format!("{n} findings"),
            };
            ("review", None, Some(review_job.clone()), Some(came))
        }
        _ => return None,
    };
    Some(PlanChange {
        kind: kind.to_string(),
        order,
        job,
        detail,
    })
}

/// The chief's moves on a plan (T04), as `ork plan retry`, `drop` and `add` leave them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    /// A held order runs again: `role` replaces its role, `context` is added to its context,
    /// `needs` to its needs. `same_job`: no new job, the one it has is merged again.
    Retry {
        order: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        needs: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        same_job: bool,
        /// With `same_job`: the job isn't as it was. Someone finished it by hand, so a
        /// verifier's verdict on what it was says nothing about it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fixed: bool,
        /// More globs its next job may change (#203).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scope: Vec<String>,
        /// The next job starts from the work of the last one, not from the plan's branch.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep: bool,
    },
    /// The plan's checks are these from now on.
    PlanChecks { checks: Vec<String> },
    /// `ork answer --scope`: the order may change these files (or globs) too from here on.
    Scope { order: String, scope: Vec<String> },
    /// The order and every order that needs it (all the way down) are dropped.
    Drop { order: String },
    /// A new order joins the plan.
    Add { order: Box<PlanOrder> },
}

/// `plan` and `state` as they'll be once `requests` are applied (as the plan's process applies
/// them), for checking a move made before it has.
pub fn with_requests(plan: &mut Plan, state: &mut PlanState, requests: Vec<Request>) {
    for request in requests {
        match request {
            Request::Retry {
                order,
                role,
                needs,
                same_job,
                scope,
                ..
            } => {
                if let Some(o) = plan.orders.iter_mut().find(|o| o.id == order) {
                    if let Some(role) = role {
                        o.order.role = Some(role);
                    }
                    o.needs.extend(needs);
                    o.order.widen(&scope);
                }
                if let Some(s) = state.order_mut(&order) {
                    s.status = if same_job {
                        OrderStatus::Running
                    } else {
                        OrderStatus::Pending
                    };
                }
            }
            Request::PlanChecks { checks } => plan.checks = checks,
            Request::Scope { order, scope } => {
                if let Some(o) = plan.orders.iter_mut().find(|o| o.id == order) {
                    o.order.widen(&scope);
                }
            }
            Request::Drop { order } => {
                for dropped in with_dependents(plan, &order) {
                    if let Some(s) = state.order_mut(&dropped)
                        && s.status != OrderStatus::Merged
                    {
                        s.status = OrderStatus::Dropped;
                    }
                }
            }
            Request::Add { order } => {
                if state.order(&order.id).is_none() {
                    state.orders.push(OrderState::pending(&order.id));
                    plan.orders.push(*order);
                }
            }
        }
    }
}

/// `order` and every order that needs it, directly or through others.
pub fn with_dependents(plan: &Plan, order: &str) -> Vec<String> {
    let mut out = vec![order.to_string()];
    loop {
        let more: Vec<String> = plan
            .orders
            .iter()
            .filter(|o| !out.contains(&o.id) && o.needs.iter().any(|n| out.contains(n)))
            .map(|o| o.id.clone())
            .collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

// --- The plan's state (T03) ----------------------------------------------------------------------

/// Whether `id` looks like a plan id: `p-` and a job-like id (`p-k7f2`). The prefix tells the tools
/// that take a job id or a plan id which one they got.
pub fn is_plan_id(id: &str) -> bool {
    id.strip_prefix("p-").is_some_and(crate::jobs::is_job_id)
}

/// Why an order is held, or a plan waits: a plan check fails without the order's change too, so
/// it's the machine, or the check itself.
pub const ENVIRONMENT: &str = "environment";
/// Its merge conflicts with what the plan has.
pub const CONFLICT: &str = "conflict";
/// The plan's checks fail after its merge.
pub const PLAN_CHECKS: &str = "plan_checks";
/// A verifier wrote a test that fails because of it.
pub const VERIFIER: &str = "verifier";

/// Where a plan is. `waiting`: an order is held (or asks), and nothing else can move: the chief
/// decides (exit 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Running,
    Waiting,
    Done,
    Error,
    Applied,
    Discarded,
}

impl PlanStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanStatus::Running => "running",
            PlanStatus::Waiting => "waiting",
            PlanStatus::Done => "done",
            PlanStatus::Error => "error",
            PlanStatus::Applied => "applied",
            PlanStatus::Discarded => "discarded",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            PlanStatus::Waiting => crate::cli::exit::WAITING,
            PlanStatus::Error => crate::cli::exit::ERROR,
            _ => crate::cli::exit::OK,
        }
    }
}

/// Where one of its orders is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    /// Something it needs isn't merged yet.
    Pending,
    /// Its needs are merged; it waits for an order whose scope may overlap.
    Ready,
    /// Its job runs (or climbs the escalation ladder).
    Running,
    /// Merged on the plan's branch, its plan checks running.
    Merging,
    /// Its job passed; a verifier (another model) tries to break it before the merge.
    Verifying,
    Merged,
    /// Stopped for the chief: `reason` says why.
    Held,
    /// Its grunt asked a question (`ask`): `detail` has it; `ork answer JOB` lets it go on.
    Waiting,
    Dropped,
}

impl OrderStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            OrderStatus::Pending => "pending",
            OrderStatus::Ready => "ready",
            OrderStatus::Running => "running",
            OrderStatus::Merging => "merging",
            OrderStatus::Verifying => "verifying",
            OrderStatus::Merged => "merged",
            OrderStatus::Held => "held",
            OrderStatus::Waiting => "waiting",
            OrderStatus::Dropped => "dropped",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderState {
    pub id: String,
    pub status: OrderStatus,
    /// The job that runs it now, or ran it last (the first job of an escalation: ork follows its
    /// ladder to the last rung).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// Every job started for it, oldest first (a retry adds one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<String>,
    /// Its commit on the plan's branch, once merged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The verifier of its current job, while it verifies and after (v0.6 T09).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
    /// Every verifier started for it, for whoever cleans up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verifiers: Vec<String>,
    /// The review of its merged job, while it runs and after (v0.9 T05).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    /// Every review started for it, for whoever cleans up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<String>,
    /// Every proof job started for its findings (v0.9 T09), mirroring `reviews`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proofs: Vec<String>,
    /// The branch's tip before its merge, while it merges: a resumed plan goes back to it, since
    /// a merge nobody saw through may not have been checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_before: Option<String>,
    /// Why it's held: `failed_checks`, `gave_up`, `error`, `conflict`, `plan_checks`,
    /// `environment`, `verifier`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// More on it: the job's reason, the conflicted files, the failing plan check and its tail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// How many times it ran again by itself (v0.7 T08).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub recovered: u32,
    /// What the next job is told about the last one, until it has started. Written with
    /// `recovered` in one go: a plan that stops here and is resumed starts that job, once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    /// After its merge broke something: the files the plan's other orders changed since its job
    /// started. What it broke may be in them, and its own scope was written before they were there. Its
    /// next jobs may change them too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_scope: Vec<String>,
    /// The plan's check that its merge failed: its next jobs run it themselves, and get to fix what it
    /// says, for as long as the plan has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub also_check: Option<String>,
    /// The job whose work the next one starts from (`ork plan retry --keep`), until it has started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_from: Option<String>,
}

impl OrderState {
    /// A new order: nothing it needs is merged yet.
    pub fn pending(id: &str) -> Self {
        OrderState {
            id: id.to_string(),
            status: OrderStatus::Pending,
            job: None,
            jobs: Vec::new(),
            commit: None,
            verifier: None,
            verifiers: Vec::new(),
            review: None,
            reviews: Vec::new(),
            proofs: Vec::new(),
            tip_before: None,
            reason: None,
            detail: None,
            recovered: 0,
            recovery: None,
            also_scope: Vec::new(),
            also_check: None,
            keep_from: None,
        }
    }
}

/// How wide a plan ran, once it ends (docs/plan-v0.7.md): from its jobs' start and end times,
/// verifiers and every retry included.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlanWidth {
    /// The earliest start to the latest end, seconds.
    pub wall_s: f64,
    /// Every interval added up, seconds.
    pub job_s: f64,
    /// `job_s / wall_s`: how many jobs ran at once on average.
    pub average: f64,
    /// The share of `wall_s` (0 to 1) on which three or more ran at once.
    pub share_3: f64,
}

/// How wide a plan ran, from its jobs' starts and ends (0 for all when none ran, or in no time).
pub fn width(intervals: &[(DateTime<Utc>, DateTime<Utc>)]) -> PlanWidth {
    // Every start and end is a place the count can change; between two of them it holds.
    let mut bounds: Vec<DateTime<Utc>> = intervals
        .iter()
        .flat_map(|(start, end)| [*start, *end])
        .collect();
    bounds.sort();
    bounds.dedup();
    let seconds = |from: DateTime<Utc>, to: DateTime<Utc>| {
        (to - from).num_milliseconds().max(0) as f64 / 1000.0
    };
    let wall_s = match (bounds.first(), bounds.last()) {
        (Some(first), Some(last)) => seconds(*first, *last),
        _ => 0.0,
    };
    let job_s: f64 = intervals
        .iter()
        .map(|(start, end)| seconds(*start, *end))
        .sum();
    let three_s: f64 = bounds
        .windows(2)
        .filter(|pair| {
            let running = |(start, end): &&(DateTime<Utc>, DateTime<Utc>)| {
                *start <= pair[0] && *end >= pair[1]
            };
            intervals.iter().filter(running).count() >= 3
        })
        .map(|pair| seconds(pair[0], pair[1]))
        .sum();
    // (An empty sum is -0.0, which would be shown as "-0%".)
    let of_wall = |s: f64| {
        if s > 0.0 && wall_s > 0.0 {
            s / wall_s
        } else {
            0.0
        }
    };
    PlanWidth {
        wall_s,
        job_s,
        average: of_wall(job_s),
        share_3: of_wall(three_s),
    }
}

/// Where a finding's proof stands (v0.9 T09).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofStatus {
    Proving,
    Proved,
    Unproved,
}

impl FindingProof {
    /// One line under a finding for its proof: `being proved (job)`, `proved by TEST: "SENTENCE" (SOURCE)
    /// · fixed by fix-1 (abc1234)`, or `not proved: REASON`. The parts a proof didn't keep are left out.
    pub fn line(&self) -> String {
        let proof = self;
        match proof.status {
            ProofStatus::Proving => match &proof.job {
                Some(job) => format!("being proved ({job})"),
                None => "being proved".to_string(),
            },
            ProofStatus::Proved => {
                let mut line = match (&proof.test, &proof.sentence) {
                    (Some(test), Some(sentence)) => {
                        format!("proved by {test}: \"{sentence}\"")
                    }
                    (Some(test), None) => format!("proved by {test}"),
                    (None, Some(sentence)) => format!("proved: \"{sentence}\""),
                    (None, None) => "proved".to_string(),
                };
                if let Some(source) = &proof.source {
                    line.push_str(&format!(" ({source})"));
                }
                if let Some(fix) = &proof.fix {
                    line += &match (&proof.commit, &proof.reason) {
                        (Some(commit), _) => {
                            format!(" · fixed by {fix} ({})", &commit[..commit.len().min(7)])
                        }
                        (None, Some(why)) => format!(" · {fix} couldn't fix it: {why}"),
                        (None, None) => format!(" · {fix} is to fix it"),
                    };
                }
                line
            }
            // An opinion you had fixed.
            ProofStatus::Unproved if proof.commit.is_some() => {
                let commit = proof.commit.as_deref().unwrap_or_default();
                let fix = proof.fix.as_deref().unwrap_or("a fix");
                format!("fixed by {fix} ({})", &commit[..commit.len().min(7)])
            }
            ProofStatus::Unproved => match &proof.reason {
                Some(reason) => format!("not proved: {reason}"),
                None => "not proved".to_string(),
            },
        }
    }

    /// A job is at it.
    pub fn proving(job: &str) -> Self {
        Self::of(ProofStatus::Proving, Some(job))
    }

    /// No test showed it, or none was tried: it stays an opinion.
    pub fn unproved(job: Option<&str>, reason: String) -> Self {
        Self {
            reason: Some(reason),
            ..Self::of(ProofStatus::Unproved, job)
        }
    }

    pub fn of(status: ProofStatus, job: Option<&str>) -> Self {
        Self {
            status,
            job: job.map(str::to_string),
            test: None,
            fix: None,
            commit: None,
            sentence: None,
            source: None,
            reason: None,
        }
    }
}

/// What a plan keeps about a finding's proof (v0.9 T09): `None` on the finding means not tried.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindingProof {
    pub status: ProofStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Why it wasn't proved, or why its fix didn't make it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One finding of a plan's reviews, numbered by its place in [`PlanState::findings`] plus one: the
/// number never changes when more come in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanFinding {
    /// The order whose change it's about.
    pub order: String,
    /// The review job that found it.
    pub job: String,
    #[serde(flatten)]
    pub finding: crate::review::Finding,
    /// What a proof of it found, once tried (v0.9 T09); `None` means not tried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<FindingProof>,
}

impl PlanFinding {
    /// What came of it, in one word: `proving`, `fixing`, `fixed`, `not_fixed` or `unproved`. `None`:
    /// nobody has tried it.
    pub fn outcome(&self) -> Option<&'static str> {
        let proof = self.proof.as_ref()?;
        Some(match proof.status {
            _ if proof.commit.is_some() => "fixed",
            ProofStatus::Proving => "proving",
            ProofStatus::Proved if proof.reason.is_some() => "not_fixed",
            ProofStatus::Proved => "fixing",
            ProofStatus::Unproved => "unproved",
        })
    }
}

/// `.ork/plans/<id>/state.json`: written after every step, so a restarted plan process carries on
/// from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanState {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub status: PlanStatus,
    /// `ork/p-<id>`: where the orders are merged.
    pub branch: String,
    /// `head` or `worktree`.
    pub base: String,
    pub base_sha: String,
    /// In the plan's order.
    pub orders: Vec<OrderState>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The plan's checks on its branch, the last time they ran there with nothing unmerged on top:
    /// as the plan started, then after each merge that passed (v0.7 T07). None: not yet, or the
    /// checks were replaced since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_checks: Option<Vec<CheckResult>>,
    /// How wide the plan ran, once it ends (v0.7 T03).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<PlanWidth>,
    /// Every finding of its reviews, in the order they came in (v0.9 T05): a finding's number is its
    /// place here plus one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<PlanFinding>,
    /// Orders whose review gave no answer, by id (v0.9 T05): not the same as finding nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreviewed: Vec<String>,
    /// The plan's checks that failed after a merge and passed when they ran again (v0.9.5 T02).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flaky: Vec<String>,
    /// What the plan is preparing before its first orders start (e.g. `the shared build cache`
    /// while `warm::ensure` builds it), so a status view can say so instead of looking idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparing: Option<String>,
}

impl PlanState {
    /// The order that was to fix a finding is dropped: the finding says so, and why.
    pub fn fix_dropped(&mut self, fix: &str, why: &str) {
        for proof in self.findings.iter_mut().filter_map(|f| f.proof.as_mut()) {
            if proof.fix.as_deref() == Some(fix) && proof.commit.is_none() {
                proof.reason = Some(why.to_string());
            }
        }
    }

    /// The plan check that fails on the plan's branch as it is, whatever the orders do.
    pub fn failing_check(&self) -> Option<&CheckResult> {
        self.start_checks
            .as_ref()
            .and_then(|results| results.last())
            .filter(|last| last.exit != 0)
    }

    /// Whether it waits because of [`PlanState::failing_check`], not because of an order.
    pub fn waits_for_environment(&self) -> bool {
        let environment = |reason: &String| reason.starts_with(ENVIRONMENT);
        self.status == PlanStatus::Waiting && self.reason.as_ref().is_some_and(environment)
    }

    pub fn order(&self, id: &str) -> Option<&OrderState> {
        self.orders.iter().find(|o| o.id == id)
    }

    pub fn order_mut(&mut self, id: &str) -> Option<&mut OrderState> {
        self.orders.iter_mut().find(|o| o.id == id)
    }

    /// How many orders are merged, out of all.
    pub fn merged(&self) -> (usize, usize) {
        let merged = self
            .orders
            .iter()
            .filter(|o| o.status == OrderStatus::Merged)
            .count();
        (merged, self.orders.len())
    }
}

/// The files of one plan.
#[derive(Debug, Clone)]
pub struct PlanPaths {
    pub dir: PathBuf,
    /// The plan as it runs: what its file shares is folded into each order.
    pub plan: PathBuf,
    /// The plan file as it was given (v0.9 T03): its shared `context` and `defaults` still in it.
    pub file: PathBuf,
    pub state: PathBuf,
    pub events: PathBuf,
    /// Held by the process running the plan; the OS lets go if it dies.
    pub lock: PathBuf,
    pub heartbeat: PathBuf,
    pub cancel: PathBuf,
    /// The plan process's own output, when it runs in the background.
    pub log: PathBuf,
    /// The merge worktree, on the plan's branch.
    pub merge: PathBuf,
    /// The chief's moves (`ork plan retry`, `drop`, `add`), one file each, for the plan's process.
    pub requests: PathBuf,
    /// The merge worktree's links and copies (`worktree.link`), and where its build cache is: for
    /// whoever removes it (`ork plan apply`, `discard`), as a job's `links.json` and `cache`.
    pub links: PathBuf,
    pub cache: PathBuf,
}

/// The plans of one repository.
#[derive(Debug, Clone)]
pub struct PlanStore {
    root: PathBuf,
}

impl PlanStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn plans_dir(&self) -> PathBuf {
        self.root.join(".ork").join("plans")
    }

    pub fn paths(&self, id: &str) -> PlanPaths {
        let dir = self.plans_dir().join(id);
        PlanPaths {
            plan: dir.join("plan.json"),
            file: dir.join("file.json"),
            state: dir.join("state.json"),
            events: dir.join("events.jsonl"),
            lock: dir.join("lock"),
            heartbeat: dir.join("heartbeat"),
            cancel: dir.join("cancel"),
            log: dir.join("worker.log"),
            merge: dir.join("merge"),
            requests: dir.join("requests"),
            links: dir.join("links.json"),
            cache: dir.join("cache"),
            dir,
        }
    }

    /// A new plan: an id (its folder made with `create_dir`, so two processes never share one),
    /// `plan.json`, and `state.json` with every order `pending`.
    pub fn create(&self, plan: &Plan, base: &str, base_sha: &str) -> anyhow::Result<PlanState> {
        let plans = self.plans_dir();
        std::fs::create_dir_all(&plans).with_context(|| format!("creating {}", plans.display()))?;
        let id = loop {
            let id = format!(
                "p-{}",
                crate::jobs::new_job_id(|id| plans.join(format!("p-{id}")).exists())
            );
            match std::fs::create_dir(plans.join(&id)) {
                Ok(()) => break id,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("creating {}", plans.join(&id).display()));
                }
            }
        };
        let paths = self.paths(&id);
        write_atomic(&paths.plan, &serde_json::to_vec_pretty(plan)?)?;
        let now = Utc::now();
        let mut state = PlanState {
            name: plan.name.clone(),
            status: PlanStatus::Running,
            branch: format!("ork/{id}"),
            base: base.to_string(),
            base_sha: base_sha.to_string(),
            orders: plan
                .orders
                .iter()
                .map(|o| OrderState::pending(&o.id))
                .collect(),
            created_at: now,
            updated_at: now,
            finished_at: None,
            reason: None,
            start_checks: None,
            width: None,
            findings: Vec::new(),
            unreviewed: Vec::new(),
            flaky: Vec::new(),
            preparing: None,
            id,
        };
        self.save(&mut state)?;
        self.beat(&state.id)?;
        Ok(state)
    }

    /// The plan's state. Checked on the way in, like a job's: the id must look like one (no
    /// `../`), and the file must describe that plan, its branch `ork/<id>` and a hex base sha.
    pub fn load(&self, id: &str) -> anyhow::Result<PlanState> {
        if !is_plan_id(id) {
            bail!("{id} isn't a plan id (p- and 1–32 lower-case letters and digits)");
        }
        let path = self.paths(id).state;
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("there's no plan {id} ({})", path.display()))?;
        let state: PlanState =
            serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
        let hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
        // The ids inside end up in the commands ork suggests, and an agent runs those.
        let ids = state.orders.iter().all(|o| {
            let jobs = [&o.job, &o.review, &o.verifier].into_iter().flatten();
            let jobs = jobs
                .chain(&o.jobs)
                .chain(&o.reviews)
                .chain(&o.verifiers)
                .chain(&o.proofs);
            valid_id(&o.id) && jobs.into_iter().all(|job| crate::jobs::is_job_id(job))
        });
        let own = state.id == id && state.branch == format!("ork/{id}") && hex(&state.base_sha);
        if !own || !ids {
            bail!("{} doesn't describe plan {id}", path.display());
        }
        Ok(state)
    }

    pub fn load_plan(&self, id: &str) -> anyhow::Result<Plan> {
        let path = self.paths(id).plan;
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))
    }

    /// The plan, as it is now: an `ork plan add` or a retry's changes go in it too.
    pub fn save_plan(&self, id: &str, plan: &Plan) -> anyhow::Result<()> {
        write_atomic(&self.paths(id).plan, &serde_json::to_vec_pretty(plan)?)
    }

    /// Keeps the plan file as it was given, for `ork plan add` to fold its shared parts into a new
    /// order (v0.9 T03).
    pub fn save_file(&self, id: &str, file: &PlanFile) -> anyhow::Result<()> {
        write_atomic(
            &self.paths(id).file,
            &serde_json::to_vec_pretty(&file.to_json())?,
        )
    }

    /// The plan file as it was given; `None` for a plan from before v0.9.
    pub fn load_file(&self, id: &str) -> Option<PlanFile> {
        let text = std::fs::read_to_string(self.paths(id).file).ok()?;
        PlanFile::parse(&text, Format::Json).ok()
    }

    /// Leaves a request for the plan's process: it applies them in the order they came, so it
    /// stays the only writer of the plan's state.
    pub fn request(&self, id: &str, request: &Request) -> anyhow::Result<()> {
        let dir = self.paths(id).requests;
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        let name = format!("{nanos:020}-{}.json", crate::jobs::new_job_id(|_| false));
        write_atomic(&dir.join(name), &serde_json::to_vec_pretty(request)?)
    }

    /// The requests left so far, oldest first, each taken (removed) as it's read. One that can't
    /// be read is dropped, with why.
    pub fn take_requests(&self, id: &str) -> Vec<Result<Request, String>> {
        self.read_requests(id, true)
    }

    /// The requests left and not applied yet, without taking them: a move is checked against the
    /// plan as it will be once they are.
    pub fn pending_requests(&self, id: &str) -> Vec<Request> {
        self.read_requests(id, false)
            .into_iter()
            .filter_map(Result::ok)
            .collect()
    }

    fn read_requests(&self, id: &str, take: bool) -> Vec<Result<Request, String>> {
        let Ok(entries) = std::fs::read_dir(self.paths(id).requests) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();
        files
            .into_iter()
            .map(|path| {
                let read = std::fs::read_to_string(&path)
                    .map_err(|err| err.to_string())
                    .and_then(|text| serde_json::from_str(&text).map_err(|err| err.to_string()))
                    .map_err(|err| format!("{}: {err}", path.display()));
                if take {
                    let _ = std::fs::remove_file(&path);
                }
                read
            })
            .collect()
    }

    /// Writes the state (atomically: a reader never sees half of it), stamped now.
    pub fn save(&self, state: &mut PlanState) -> anyhow::Result<()> {
        state.updated_at = Utc::now();
        write_atomic(
            &self.paths(&state.id).state,
            &serde_json::to_vec_pretty(state)?,
        )
    }

    /// Every plan, newest first.
    pub fn list(&self) -> anyhow::Result<Vec<PlanState>> {
        let Ok(entries) = std::fs::read_dir(self.plans_dir()) else {
            return Ok(Vec::new());
        };
        let mut plans: Vec<PlanState> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .filter(|name| is_plan_id(name))
            .filter_map(|id| self.load(&id).ok())
            .collect();
        plans.sort_by_key(|plan| std::cmp::Reverse(plan.created_at));
        Ok(plans)
    }

    /// Writes the time into the plan's heartbeat: its process does it every few seconds.
    pub fn beat(&self, id: &str) -> anyhow::Result<()> {
        write_atomic(
            &self.paths(id).heartbeat,
            Utc::now().to_rfc3339().as_bytes(),
        )
    }

    /// A `running` plan whose heartbeat went quiet: its process is gone (`ork plan resume`).
    pub fn is_stale(&self, state: &PlanState) -> bool {
        if state.status != PlanStatus::Running {
            return false;
        }
        let beat = std::fs::read_to_string(self.paths(&state.id).heartbeat)
            .ok()
            .and_then(|text| DateTime::parse_from_rfc3339(text.trim()).ok())
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or(state.updated_at);
        Utc::now() - beat > Duration::seconds(crate::jobs::STALE_AFTER_SECONDS)
    }

    pub fn request_cancel(&self, id: &str) -> anyhow::Result<()> {
        write_atomic(&self.paths(id).cancel, Utc::now().to_rfc3339().as_bytes())
    }

    pub fn cancel_requested(&self, id: &str) -> bool {
        self.paths(id).cancel.exists()
    }

    pub fn clear_cancel(&self, id: &str) {
        let _ = std::fs::remove_file(self.paths(id).cancel);
    }

    /// Takes the plan's lock for this process: one process runs a plan. Held while the returned
    /// file lives; the OS frees it if the process dies.
    pub fn lock(&self, id: &str) -> anyhow::Result<std::fs::File> {
        let path = self.paths(id).lock;
        let file = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        if !crate::jobs::lock_briefly(&file) {
            bail!("plan {id} is already running in another ork process");
        }
        Ok(file)
    }
}
