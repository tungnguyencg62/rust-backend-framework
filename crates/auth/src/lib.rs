//! Authentication and session management on top of GoTrue.
//!
//! GoTrue handles sign-up, sign-in and token refresh; clients talk to it
//! directly. This crate verifies the access tokens GoTrue issues, keeps a
//! revocation list in Redis for logout and ban, and calls GoTrue's API for the
//! parts only GoTrue can do (ending a session, banning a user).
//!
//! See `docs/design.md`, section 5.

pub mod claims;
pub mod config;
pub mod erase;
pub mod error;
pub mod extractor;
pub mod gotrue;
pub mod hooks;
pub mod revocation;
pub mod routes;
mod service;
mod user;

pub use claims::{Claims, JwtVerifier, TokenError};
pub use config::{AuthConfig, FailMode};
pub use erase::{SqlEraser, UserDataEraser, erase_sql};
pub use error::AuthError;
pub use gotrue::{GoTrueClient, GoTrueError};
pub use hooks::AuthHooks;
pub use revocation::{RedisRevocationStore, RevocationError, RevocationStore};
pub use service::Auth;
pub use user::AuthUser;
