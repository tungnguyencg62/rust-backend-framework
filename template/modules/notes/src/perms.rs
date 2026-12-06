//! Permissions of the module. The framework checks the permission; the module
//! checks ownership (`application`). Reading one's own notes needs no
//! permission.

use fw::Permission;

/// Given to every signed-in user (`member` role).
pub const CREATE: Permission = Permission::new("notes:create", "Create notes").granted_to_member();
pub const UPDATE: Permission =
    Permission::new("notes:update", "Edit own notes").granted_to_member();
pub const DELETE: Permission =
    Permission::new("notes:delete", "Delete own notes").granted_to_member();

/// Granted by an admin (`app grant-role`, or the admin API).
pub const MANAGE: Permission = Permission::new("notes:manage", "Read, edit and delete any note");

pub const ALL: &[Permission] = &[CREATE, UPDATE, DELETE, MANAGE];
