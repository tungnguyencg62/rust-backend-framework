//! Permissions of the framework itself. Only the `admin` role has them by default.

use crate::permission::Permission;

/// Ban and unban users.
pub const USERS_BAN: Permission = Permission::new("fw.users:ban", "Ban and unban users");

/// Create and delete roles, change their permissions, assign roles to users.
pub const ROLES_MANAGE: Permission = Permission::new(
    "fw.roles:manage",
    "Manage roles, their permissions and role assignments",
);

pub const ALL: &[Permission] = &[USERS_BAN, ROLES_MANAGE];
