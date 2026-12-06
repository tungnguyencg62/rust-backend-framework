//! Realtime messaging through Centrifugo.
//!
//! Optional: disabled unless `CENTRIFUGO_API_URL` is set. See
//! `docs/design.md`, section 9.

pub mod centrifugo_config;
pub mod channel;
pub mod client;
pub mod config;
pub mod error;
pub mod hooks;
pub mod jobs;
pub mod namespace;
mod realtime;
pub mod routes;
pub mod token;

pub use channel::{Channel, Envelope, Event, USER_NAMESPACE};
pub use client::{CentrifugoClient, CentrifugoError};
pub use config::{RealtimeConfig, TOKEN_AUDIENCE};
pub use error::RealtimeError;
pub use hooks::DisconnectOnAuthEvents;
pub use namespace::{ChannelPolicy, Decision, Namespace, NamespaceError, Namespaces};
pub use realtime::{Realtime, SetupError};
pub use token::{SignedToken, TokenSigner};
