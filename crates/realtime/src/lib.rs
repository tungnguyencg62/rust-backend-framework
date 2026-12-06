//! Realtime messaging through Centrifugo.
//!
//! Optional: disabled unless `CENTRIFUGO_API_URL` is set. See
//! `docs/design.md`, section 9.

pub mod config;

pub use config::{RealtimeConfig, TOKEN_AUDIENCE};
