//! One integration-test binary for the whole crate (one link instead of one per file).
//! Each module is one area; acceptance commands filter by it:
//! `cargo test --all-features --test it output::`.

mod agents;
mod answer;
mod apply;
mod ask;
mod background;
mod blame;
mod cargo_target;
mod checks;
mod claims;
mod compare;
mod config;
mod contract;
mod critic;
mod diff_parts;
mod doctor;
mod draft;
mod drain;
mod drain_cmd;
mod drain_move;
mod drain_say;
mod drain_start;
mod each;
mod escalation;
mod eval;
mod follow;
mod git;
mod grunt;
mod guide;
mod home;
mod init;
mod init_asks;
mod jobs;
mod keys;
mod licences;
mod mcp;
mod merge;
mod mistakes;
mod model;
mod notify;
mod openrouter;
mod orders;
mod output;
mod packages;
mod plan_file;
mod plans;
mod progress;
mod prove;
mod queue;
mod ready;
mod report;
mod review;
mod routing;
// runs ork-testtool, which is only built with --features testtool
#[cfg(feature = "testtool")]
mod processes;
mod run;
mod sandbox;
mod scaffold;
mod scheduler;
mod setup;
mod skill;
mod snapshot;
mod stacked;
mod stats;
mod support;
mod text;
mod tools;
mod tui;
mod verify;
mod warm;
mod web;
// runs ork-testtool as the fake release's new binary
#[cfg(feature = "testtool")]
mod update;
