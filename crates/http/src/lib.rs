//! HTTP utilities shared by the framework and Business Modules.
//!
//! See `docs/design.md`, section 7.

pub mod client_ip;
pub mod config;
pub mod extract;
pub mod layers;
pub mod pagination;
pub mod rate_limit;
pub mod validate;

pub use client_ip::ClientIp;
pub use config::{CorsConfig, CorsOrigins, HttpConfig};
pub use extract::{Json, Path, Query};
pub use pagination::{CursorPage, CursorParams, OffsetPage, OffsetParams};
pub use rate_limit::{Quota, RateLimit, RateLimiter};
pub use validate::{ValidatedJson, ValidatedQuery};

/// Re-exported for `#[validate(...)]` helpers; the derive itself needs a
/// direct `validator` dependency (see [`validate`]).
pub use validator;
