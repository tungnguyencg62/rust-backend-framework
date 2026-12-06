//! Realtime messaging through Centrifugo.
//!
//! Optional: disabled unless `CENTRIFUGO_API_URL` is set. See
//! `docs/design.md`, section 9.

pub mod channel;
pub mod config;
pub mod error;

pub use channel::{Channel, Envelope, Event, USER_NAMESPACE};
pub use config::{RealtimeConfig, TOKEN_AUDIENCE};
pub use error::RealtimeError;
