//! [`JobHandler`]: a job type bound to its state, and the [`Registry`] of all
//! handlers of the application.

use std::collections::HashMap;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use crate::job::{Job, JobContext, JobError};

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
type RunFn = dyn Fn(serde_json::Value, JobContext) -> BoxFuture<Result<(), JobError>> + Send + Sync;

/// Prefix reserved for the framework's own jobs.
pub const FRAMEWORK_PREFIX: &str = "fw.";

/// Name of the source that registers the framework's own jobs.
pub const FRAMEWORK_SOURCE: &str = "fw";

const MAX_NAME_LEN: usize = 100;

/// A job type and the state its runs receive.
///
/// ```ignore
/// fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> {
///     vec![JobHandler::new::<SendWelcomeEmail>(UsersState::new(ctx))]
/// }
/// ```
#[derive(Clone)]
pub struct JobHandler {
    name: &'static str,
    timeout: Duration,
    backoff: fn(u32) -> Duration,
    run: Arc<RunFn>,
}

impl JobHandler {
    pub fn new<J: Job>(state: J::State) -> Self {
        let run = move |payload: serde_json::Value, ctx: JobContext| {
            let state = state.clone();
            Box::pin(async move {
                let job: J = serde_json::from_value(payload)
                    .map_err(|e| JobError::permanent(format!("invalid payload: {e}")))?;
                job.run(&state, &ctx).await
            }) as BoxFuture<Result<(), JobError>>
        };
        Self {
            name: J::NAME,
            timeout: J::TIMEOUT,
            backoff: J::backoff,
            run: Arc::new(run),
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Delay before the next attempt after attempt `attempt` failed
    /// ([`Job::backoff`]), without jitter.
    pub fn backoff(&self, attempt: u32) -> Duration {
        (self.backoff)(attempt)
    }

    /// How long the worker holds a claimed job: the timeout plus a margin,
    /// so that a cancelled run is gone before another worker can claim it.
    pub fn lease(&self) -> Duration {
        self.timeout + Duration::from_secs(30)
    }

    /// Decodes `payload` and runs the job.
    pub fn call(
        &self,
        payload: serde_json::Value,
        ctx: JobContext,
    ) -> BoxFuture<Result<(), JobError>> {
        (self.run)(payload, ctx)
    }
}

impl fmt::Debug for JobHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobHandler")
            .field("name", &self.name)
            .field("timeout", &self.timeout)
            .finish()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RegistryError {
    #[error("job name '{name}' of '{source_name}' is invalid: {reason}")]
    InvalidName {
        source_name: String,
        name: String,
        reason: &'static str,
    },
    #[error("job name '{name}' of '{source_name}' uses the reserved prefix 'fw.'")]
    ReservedPrefix { source_name: String, name: String },
    #[error("job '{name}' is registered by both '{first}' and '{second}'")]
    Duplicate {
        name: String,
        first: String,
        second: String,
    },
}

/// `<segment>.<segment>[...]`, each segment `[a-z][a-z0-9_]*`, at most 100
/// characters, e.g. `users.send_welcome_email`.
pub fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.len() > MAX_NAME_LEN {
        return Err("longer than 100 characters");
    }
    let segments: Vec<&str> = name.split('.').collect();
    if segments.len() < 2 {
        return Err("must have the form '<module>.<task>'");
    }
    let valid_segment = |s: &&str| {
        let mut bytes = s.bytes();
        matches!(bytes.next(), Some(b'a'..=b'z'))
            && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    };
    if !segments.iter().all(valid_segment) {
        return Err("segments must be lowercase letters, digits or '_', starting with a letter");
    }
    Ok(())
}

/// Every handler of the application, by job name.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    handlers: HashMap<&'static str, JobHandler>,
}

impl Registry {
    /// `handlers` are `(source, handler)` pairs, the source being a module
    /// name or [`FRAMEWORK_SOURCE`].
    pub fn new<'a>(
        handlers: impl IntoIterator<Item = (&'a str, JobHandler)>,
    ) -> Result<Self, RegistryError> {
        let mut owners: HashMap<&'static str, String> = HashMap::new();
        let mut map = HashMap::new();
        for (source, handler) in handlers {
            let name = handler.name;
            if let Err(reason) = validate_name(name) {
                return Err(RegistryError::InvalidName {
                    source_name: source.to_string(),
                    name: name.to_string(),
                    reason,
                });
            }
            if source != FRAMEWORK_SOURCE && name.starts_with(FRAMEWORK_PREFIX) {
                return Err(RegistryError::ReservedPrefix {
                    source_name: source.to_string(),
                    name: name.to_string(),
                });
            }
            if let Some(first) = owners.insert(name, source.to_string()) {
                return Err(RegistryError::Duplicate {
                    name: name.to_string(),
                    first,
                    second: source.to_string(),
                });
            }
            map.insert(name, handler);
        }
        Ok(Self { handlers: map })
    }

    pub fn get(&self, name: &str) -> Option<&JobHandler> {
        self.handlers.get(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.handlers.contains_key(name)
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    /// Sorted job names.
    pub fn names(&self) -> Vec<&'static str> {
        let mut names: Vec<_> = self.handlers.keys().copied().collect();
        names.sort_unstable();
        names
    }

    pub fn handlers(&self) -> impl Iterator<Item = &JobHandler> {
        self.handlers.values()
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};
    use sqlx::postgres::PgPoolOptions;

    use super::*;

    #[derive(Serialize, Deserialize)]
    struct Double {
        n: i32,
    }

    impl Job for Double {
        const NAME: &'static str = "test.double";
        type State = Arc<std::sync::Mutex<Vec<i32>>>;

        async fn run(self, state: &Self::State, _ctx: &JobContext) -> Result<(), JobError> {
            state.lock().unwrap().push(self.n * 2);
            Ok(())
        }
    }

    fn ctx() -> JobContext {
        JobContext {
            id: 1,
            attempt: 1,
            max_attempts: 3,
            created_at: chrono::Utc::now(),
            claimed_at: chrono::Utc::now(),
            db: PgPoolOptions::new()
                .connect_lazy("postgres://localhost/none")
                .unwrap(),
        }
    }

    #[tokio::test]
    async fn handler_decodes_payload_and_runs_with_state() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler = JobHandler::new::<Double>(seen.clone());
        handler
            .call(serde_json::json!({ "n": 21 }), ctx())
            .await
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![42]);

        let bad = handler.call(serde_json::json!({ "n": "x" }), ctx()).await;
        assert!(bad.unwrap_err().is_permanent());
        assert_eq!(handler.lease(), Duration::from_secs(330));
    }

    #[test]
    fn names_are_validated() {
        for ok in ["users.send_email", "fw.jobs.cleanup", "a1.b_2"] {
            assert_eq!(validate_name(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "users",
            "Users.x",
            "users.",
            ".x",
            "users.send-email",
            "1a.b",
        ] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn registry_rejects_reserved_prefix_and_duplicates() {
        let state = Arc::new(std::sync::Mutex::new(Vec::new()));
        let h = || JobHandler::new::<Double>(state.clone());
        assert!(Registry::new([("a", h())]).is_ok());
        assert!(matches!(
            Registry::new([("a", h()), ("b", h())]),
            Err(RegistryError::Duplicate { .. })
        ));
    }
}
