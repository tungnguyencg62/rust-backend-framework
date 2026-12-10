//! Push notifications through Firebase Cloud Messaging (Android and iOS).
//!
//! Optional: disabled unless `PUSH_FCM_CREDENTIALS_FILE` is set. See
//! `docs/design.md`, section 9b.

pub mod config;
pub mod oauth;

pub use config::{PushConfig, ServiceAccount};

/// Migration of `fw.push_devices`. Always run, so the table exists even
/// while push is disabled.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
