//! Role-based access control.
//!
//! - Permissions are declared in code ([`Permission`]).
//! - Roles, their permissions and role assignments live in PostgreSQL
//!   (schema `fw`) and are managed by admins at runtime.
//!
//! See `docs/design.md`, section 6.

pub mod config;
pub mod error;
pub mod permission;
pub mod perms;
mod principal;
pub mod routes;
mod service;
pub mod store;

pub use config::RbacConfig;
pub use error::RbacError;
pub use permission::{DeclarationError, Permission};
pub use principal::Principal;
pub use service::Rbac;
pub use store::{PermissionInfo, Role, SyncReport, UserAccess};

/// Migrations of the `fw.roles`, `fw.permissions`, `fw.role_permissions` and
/// `fw.user_roles` tables.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Role with every permission.
pub const ADMIN_ROLE: &str = "admin";

/// Role every signed-in user has without a row in `fw.user_roles`.
pub const MEMBER_ROLE: &str = "member";
