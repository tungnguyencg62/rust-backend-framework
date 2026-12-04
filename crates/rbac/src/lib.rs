//! Role-based access control.
//!
//! Planned contents (see `docs/design.md`, section 6):
//! - `Permission` declared by modules in code
//! - tables `fw.roles`, `fw.permissions`, `fw.role_permissions`, `fw.user_roles`
//! - permission sync at startup
//! - `Principal` extractor with `has` / `require`
//! - Redis cache of user permissions
