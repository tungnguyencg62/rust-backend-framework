//! Push notifications through Firebase Cloud Messaging (Android and iOS).
//!
//! Optional: disabled unless `PUSH_FCM_CREDENTIALS_FILE` is set. See
//! `docs/design.md`, section 9b.
//!
//! - Devices are registered by the app (`PUT /v1/push/devices/{token}`) and
//!   bound to the session that registered them: logout, ban and account
//!   deletion remove them.
//! - Modules send with [`Push::send`] inside their transaction; the job
//!   `fw.push.send` delivers after commit, removes dead tokens and retries
//!   temporary failures for the devices that did not get the message.

pub mod config;
pub mod error;
pub mod fcm;
pub mod hooks;
pub mod jobs;
pub mod message;
pub mod oauth;
mod push;
pub mod routes;
pub mod store;

pub use config::{PushConfig, ServiceAccount};
pub use error::PushError;
pub use fcm::{FailureKind, FcmClient, Outgoing, PushProvider, SendError, SetupError};
pub use hooks::{EraseDevices, RemoveDevicesOnAuthEvents};
pub use message::{MessageError, PushMessage};
pub use push::Push;
pub use store::{Device, Platform};

/// Migration of `fw.push_devices`. Always run, so the table exists even
/// while push is disabled.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
