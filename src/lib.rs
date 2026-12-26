//! orkestr8R: a frontier "chief" writes orders, a local "grunt" carries them out in a git worktree,
//! and orkestr8R checks the work with real commands and reports back.
//!
//! Everything lives in this library; the `ork` binary (`src/main.rs`) only calls [`cli::run`].

pub mod agents;
pub mod answer;
pub mod checks;
pub mod claims;
pub mod cli;
pub mod config;
pub mod critic;
pub mod diff_parts;
pub mod draft;
pub mod drain;
pub mod env;
pub mod escalation;
pub mod eval;
pub mod events;
pub mod git;
pub mod grunt;
pub mod io;
pub mod jobs;
pub mod key_left;
pub mod keys;
pub mod mcp;
pub mod merge;
pub mod model;
pub mod notify;
pub mod openrouter;
pub mod orders;
pub mod packages;
pub mod places;
pub mod plan_file;
pub mod plan_report;
pub mod plans;
pub mod process;
pub mod progress;
pub mod prove;
pub mod queue;
pub mod recover;
pub mod review;
pub mod routing;
pub mod runs;
pub mod sandbox;
pub mod scheduler;
pub mod secrets;
pub mod skill;
pub mod stats;
pub mod text;
pub mod tools;
pub mod tui;
pub mod user_env;
pub mod verify;
pub mod warm;
pub mod web;
pub mod work;
pub mod worktree;
