//! Realtime messaging through Centrifugo.
//!
//! Planned contents (see `docs/design.md`, section 9):
//! - `CentrifugoClient` (publish, disconnect)
//! - `publish` / `notify_user` through the outbox job `fw.realtime.publish`
//! - connection token and subscription token endpoints
//! - `ChannelPolicy` registered by modules
