use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

#[derive(Parser)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Clone, Copy)]
pub enum Command {
    /// Start the HTTP server (default when no command is given)
    Serve,
    /// Apply pending database migrations and exit
    Migrate,
}

/// Parses the process arguments. Exits the process on `--help`, `--version`
/// or invalid arguments, as clap normally does.
pub fn parse(name: &'static str, version: &'static str) -> Cli {
    let matches = Cli::command().name(name).version(version).get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
}
