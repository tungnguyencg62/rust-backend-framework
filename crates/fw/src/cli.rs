use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use fw_jobs::JobStatus;
use uuid::Uuid;

#[derive(Parser)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Start the HTTP server, the job worker and the scheduler (default when
    /// no command is given)
    Serve {
        /// HTTP server only, without the job worker and scheduler
        #[arg(long)]
        no_jobs: bool,
    },
    /// Run the job worker and the scheduler, without HTTP
    Worker,
    /// Apply pending database migrations and exit
    Migrate,
    /// Create a GoTrue user with a confirmed email and give it the admin role
    CreateAdmin {
        #[arg(long)]
        email: String,
        /// Read from stdin when omitted. A value given here may end up in the
        /// shell history.
        #[arg(long)]
        password: Option<String>,
    },
    /// Assign a role to an existing user
    GrantRole {
        #[arg(long)]
        user_id: Uuid,
        #[arg(long)]
        role: String,
    },
    /// Remove a role from a user
    RevokeRole {
        #[arg(long)]
        user_id: Uuid,
        #[arg(long)]
        role: String,
    },
    /// Inspect and repair the job queue
    Jobs {
        #[command(subcommand)]
        command: JobsCommand,
    },
}

#[derive(Subcommand)]
pub enum JobsCommand {
    /// List jobs, newest first
    List {
        /// pending, running, done, dead or cancelled
        #[arg(long, value_parser = crate::jobs_cli::parse_status)]
        status: Option<JobStatus>,
        /// Exact job name, e.g. users.send_welcome_email
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Show one job as JSON, including its payload
    Show { id: i64 },
    /// Queue a dead or cancelled job again, with attempts reset
    Retry { id: i64 },
    /// Cancel a pending job
    Cancel { id: i64 },
    /// Delete dead jobs that finished more than N days ago
    PurgeDead {
        #[arg(long, default_value_t = 30)]
        older_than_days: u64,
    },
}

/// Parses the process arguments. Exits the process on `--help`, `--version`
/// or invalid arguments, as clap normally does.
pub fn parse(name: &'static str, version: &'static str) -> Cli {
    let matches = Cli::command().name(name).version(version).get_matches();
    Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
}
