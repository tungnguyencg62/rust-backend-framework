//! Role-based access control.
//!
//! - Permissions are declared in code ([`Permission`]).
//! - Roles, their permissions and role assignments live in PostgreSQL
//!   (schema `fw`) and are managed by admins at runtime.
//!
//! See `docs/design.md`, section 6.

pub mod permission;
pub mod perms;

pub use permission::{DeclarationError, Permission};
