//! `app jobs ...`: inspect and repair the job queue.

use std::time::Duration;

use fw_jobs::JobStatus;
use fw_jobs::store::{self, AdminError, JobRow};
use sqlx::PgPool;

use crate::cli::JobsCommand;

const ERROR_COLUMN: usize = 60;

pub(crate) async fn run(pool: &PgPool, command: JobsCommand) -> Result<(), AdminError> {
    match command {
        JobsCommand::List {
            status,
            name,
            limit,
        } => {
            let rows = store::list(pool, status, name.as_deref(), limit.clamp(1, 1000)).await?;
            print_table(&rows);
        }
        JobsCommand::Show { id } => match store::get(pool, id).await? {
            Some(row) => println!(
                "{}",
                serde_json::to_string_pretty(&row).unwrap_or_else(|_| format!("{row:?}"))
            ),
            None => return Err(AdminError::NotFound(id)),
        },
        JobsCommand::Retry { id } => {
            store::retry(pool, id).await?;
            println!("job {id} queued again (attempts reset)");
        }
        JobsCommand::Cancel { id } => {
            store::cancel(pool, id).await?;
            println!("job {id} cancelled");
        }
        JobsCommand::PurgeDead { older_than_days } => {
            let age = Duration::from_secs(older_than_days * 86_400);
            let deleted = store::purge_dead(pool, age).await?;
            println!("{deleted} dead job(s) older than {older_than_days} day(s) deleted");
        }
    }
    Ok(())
}

fn print_table(rows: &[JobRow]) {
    if rows.is_empty() {
        println!("no jobs");
        return;
    }
    println!(
        "{:>8}  {:<9}  {:<32}  {:>7}  {:<20}  LAST ERROR",
        "ID", "STATUS", "NAME", "TRIES", "RUN AT (UTC)"
    );
    for row in rows {
        let error = row
            .last_error
            .as_deref()
            .map(|e| shorten(e, ERROR_COLUMN))
            .unwrap_or_default();
        println!(
            "{:>8}  {:<9}  {:<32}  {:>7}  {:<20}  {}",
            row.id,
            row.status,
            shorten(&row.name, 32),
            format!("{}/{}", row.attempts, row.max_attempts),
            row.run_at.format("%Y-%m-%d %H:%M:%S"),
            error
        );
    }
}

fn shorten(text: &str, max: usize) -> String {
    let single_line = text.replace(['\n', '\r'], " ");
    if single_line.chars().count() <= max {
        single_line
    } else {
        let cut: String = single_line.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

/// Keeps `JobStatus` parsing used by clap in one place.
pub(crate) fn parse_status(value: &str) -> Result<JobStatus, String> {
    value.parse()
}
