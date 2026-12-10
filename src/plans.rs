//! Plans (v0.6): an order file's shape plus `id` and `needs` per order, checks for the whole plan,
//! and a `base` for the plan. Validation and the order of needs live here; running a plan is
//! `ork plan run` (a later task). Contracts: docs/plan-v0.6.md, docs/cli.md.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{OrkConfig, SandboxMode};
use crate::env::Env;
use crate::orders::{self, Order, OrderMode};
use crate::process::CommandPolicy;

/// One order of a plan: an order (docs/cli.md) plus its `id` and `needs`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanOrder {
    pub id: String,
    /// Ids of orders that must be merged first.
    #[serde(default)]
    pub needs: Vec<String>,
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
    pub orders: Vec<PlanOrder>,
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
    let missing = |cmd: &str| -> Option<String> {
        let argv = policy.check(cmd).ok()?;
        (here && crate::process::find(&argv[0], env, root).is_none()).then(|| argv[0].clone())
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
        for problem in orders::validate(&o.order, root, policy) {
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
            problems.push(format!("checks: {cmd}: {refused}"));
        } else if let Some(program) = missing(cmd) {
            problems.push(format!("checks: {cmd}: `{program}` isn't on PATH"));
        }
    }
    if let Some(base) = &plan.base
        && base != "head"
        && base != "worktree"
    {
        problems.push("base: head or worktree".to_string());
    }
    problems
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
