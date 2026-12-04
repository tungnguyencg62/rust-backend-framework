//! Core of the framework.
//!
//! Planned contents (see `docs/design.md`, sections 2, 3, 4 and 7):
//! - configuration loading and validation
//! - `AppError` and the JSON error format
//! - logging setup and request id
//! - database pool and combined migrations
//! - `AppBuilder`, the `Module` trait and `Ctx`
//! - health/readiness endpoints, graceful shutdown
//! - CLI (`serve`, `worker`, `migrate`, ...)
