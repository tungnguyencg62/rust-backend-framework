//! Authentication and session management.
//!
//! Planned contents (see `docs/design.md`, section 5):
//! - shared `GoTrueClient`
//! - HS256 JWT verification
//! - `AuthUser` extractor
//! - logout and ban flows
//! - Redis-backed revocation with configurable fail-open/fail-closed
