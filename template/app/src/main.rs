//! Entry point: registers the modules and hands control to the framework.
//!
//! Login, roles and permissions, admin routes, middleware, rate limiting,
//! background jobs, realtime and the CLI come with the framework: see
//! docs/built-in.md for the services, ports, URLs and settings that a new
//! project already has. This file only lists the business modules.
//!
//! `cargo run` starts the API, the job worker and the scheduler.
//! `cargo run -- --help` lists the other commands (migrate, create-admin,
//! jobs, realtime config...).

use std::process::ExitCode;

use fw::App;

#[tokio::main]
async fn main() -> ExitCode {
    App::builder()
        // Also the issuer of realtime tokens (`app realtime config`).
        .name(env!("CARGO_PKG_NAME"))
        .version(env!("CARGO_PKG_VERSION"))
        .module(notes::NotesModule)
        .run()
        .await
}
