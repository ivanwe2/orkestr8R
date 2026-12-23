//! `ork serve`: the war room, a web page on this repo's jobs and plans (docs/plan-v0.8.md).
//!
//! - [`server`]: who gets in. It listens on 127.0.0.1, serves the page and lets nothing reach the API
//!   without the token.
//! - [`view`]: what the page shows, from the job files, as the types in `web/src/types.ts`.
//! - [`api`]: the routes: the views, and your moves, which are the commands' own functions.

pub mod api;
pub mod phone;
pub mod server;
pub mod view;
