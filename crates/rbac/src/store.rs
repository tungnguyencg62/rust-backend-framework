//! SQL for the RBAC tables. Callers go through [`Rbac`](crate::Rbac), which
//! also invalidates the cache.

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::MEMBER_ROLE;
use crate::error::RbacError;
use crate::permission::Permission;

/// Effective roles and permissions of one user, including `member`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserAccess {
    pub roles: Vec<String>,
    pub superuser: bool,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionInfo {
    pub code: String,
    pub description: String,
    pub module: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Role {
    pub name: String,
    pub description: String,
    pub is_superuser: bool,
    pub is_system: bool,
    pub permissions: Vec<String>,
}

pub fn is_valid_role_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 64
        && matches!(bytes.next(), Some(b'a'..=b'z'))
        && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

pub async fn load_user_access(db: &PgPool, user_id: Uuid) -> Result<UserAccess, RbacError> {
    let rows: Vec<(String, bool, Option<String>)> = sqlx::query_as(
        "SELECT r.name, r.is_superuser, rp.permission_code
         FROM fw.roles r
         LEFT JOIN fw.role_permissions rp ON rp.role_name = r.name
         WHERE r.name = $2
            OR r.name IN (SELECT role_name FROM fw.user_roles WHERE user_id = $1)",
    )
    .bind(user_id)
    .bind(MEMBER_ROLE)
    .fetch_all(db)
    .await?;

    let mut access = UserAccess::default();
    for (role, superuser, permission) in rows {
        access.superuser |= superuser;
        access.roles.push(role);
        access.permissions.extend(permission);
    }
    access.roles.sort();
    access.roles.dedup();
    access.permissions.sort();
    access.permissions.dedup();
    Ok(access)
}

pub async fn list_permissions(db: &PgPool) -> Result<Vec<PermissionInfo>, RbacError> {
    Ok(
        sqlx::query_as("SELECT code, description, module FROM fw.permissions ORDER BY code")
            .fetch_all(db)
            .await?,
    )
}

const ROLE_SELECT: &str = "
    SELECT r.name, r.description, r.is_superuser, r.is_system,
           COALESCE(array_agg(rp.permission_code ORDER BY rp.permission_code)
                    FILTER (WHERE rp.permission_code IS NOT NULL), '{}') AS permissions
    FROM fw.roles r
    LEFT JOIN fw.role_permissions rp ON rp.role_name = r.name";

pub async fn list_roles(db: &PgPool) -> Result<Vec<Role>, RbacError> {
    let sql = format!("{ROLE_SELECT} GROUP BY r.name ORDER BY r.name");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .fetch_all(db)
        .await?)
}

pub async fn get_role(db: &PgPool, name: &str) -> Result<Role, RbacError> {
    let sql = format!("{ROLE_SELECT} WHERE r.name = $1 GROUP BY r.name");
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(name)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| RbacError::RoleNotFound(name.to_string()))
}

pub async fn create_role(db: &PgPool, name: &str, description: &str) -> Result<(), RbacError> {
    if !is_valid_role_name(name) {
        return Err(RbacError::InvalidRoleName(name.to_string()));
    }
    let created: Option<String> = sqlx::query_scalar(
        "INSERT INTO fw.roles (name, description) VALUES ($1, $2)
         ON CONFLICT (name) DO NOTHING RETURNING name",
    )
    .bind(name)
    .bind(description)
    .fetch_optional(db)
    .await?;
    match created {
        Some(_) => Ok(()),
        None => Err(RbacError::RoleExists(name.to_string())),
    }
}

pub async fn delete_role(db: &PgPool, name: &str) -> Result<(), RbacError> {
    let is_system: Option<bool> =
        sqlx::query_scalar("SELECT is_system FROM fw.roles WHERE name = $1")
            .bind(name)
            .fetch_optional(db)
            .await?;
    match is_system {
        None => Err(RbacError::RoleNotFound(name.to_string())),
        Some(true) => Err(RbacError::SystemRole(name.to_string())),
        Some(false) => {
            sqlx::query("DELETE FROM fw.roles WHERE name = $1 AND NOT is_system")
                .bind(name)
                .execute(db)
                .await?;
            Ok(())
        }
    }
}

/// Replaces the permissions of a role.
pub async fn set_role_permissions(
    db: &PgPool,
    name: &str,
    codes: &[String],
) -> Result<(), RbacError> {
    let mut tx = db.begin().await?;

    let exists: Option<String> =
        sqlx::query_scalar("SELECT name FROM fw.roles WHERE name = $1 FOR UPDATE")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?;
    if exists.is_none() {
        return Err(RbacError::RoleNotFound(name.to_string()));
    }

    let known: Vec<String> =
        sqlx::query_scalar("SELECT code FROM fw.permissions WHERE code = ANY($1)")
            .bind(codes)
            .fetch_all(&mut *tx)
            .await?;
    let mut unknown: Vec<String> = codes
        .iter()
        .filter(|c| !known.contains(c))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        unknown.sort();
        unknown.dedup();
        return Err(RbacError::UnknownPermissions(unknown));
    }

    sqlx::query("DELETE FROM fw.role_permissions WHERE role_name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO fw.role_permissions (role_name, permission_code)
         SELECT $1, code FROM unnest($2::text[]) AS code
         ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(codes)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

/// Roles explicitly assigned to a user (`member` is not listed).
pub async fn user_roles(db: &PgPool, user_id: Uuid) -> Result<Vec<String>, RbacError> {
    Ok(sqlx::query_scalar(
        "SELECT role_name FROM fw.user_roles WHERE user_id = $1 ORDER BY role_name",
    )
    .bind(user_id)
    .fetch_all(db)
    .await?)
}

/// Idempotent: assigning a role the user already has succeeds.
pub async fn assign_role(db: &PgPool, user_id: Uuid, role: &str) -> Result<(), RbacError> {
    if role == MEMBER_ROLE {
        return Err(RbacError::MemberIsImplicit);
    }
    let exists: Option<String> = sqlx::query_scalar("SELECT name FROM fw.roles WHERE name = $1")
        .bind(role)
        .fetch_optional(db)
        .await?;
    if exists.is_none() {
        return Err(RbacError::RoleNotFound(role.to_string()));
    }
    sqlx::query(
        "INSERT INTO fw.user_roles (user_id, role_name) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(role)
    .execute(db)
    .await?;
    Ok(())
}

/// Idempotent. Refuses to remove the last holder of a superuser role.
pub async fn remove_role(db: &PgPool, user_id: Uuid, role: &str) -> Result<(), RbacError> {
    if role == MEMBER_ROLE {
        return Err(RbacError::MemberIsImplicit);
    }
    let mut tx = db.begin().await?;

    // Locking the superuser roles serializes concurrent removals, so two
    // admins cannot remove each other at the same time.
    let superuser_roles: Vec<String> =
        sqlx::query_scalar("SELECT name FROM fw.roles WHERE is_superuser FOR UPDATE")
            .fetch_all(&mut *tx)
            .await?;
    let exists: Option<String> = sqlx::query_scalar("SELECT name FROM fw.roles WHERE name = $1")
        .bind(role)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(RbacError::RoleNotFound(role.to_string()));
    }

    sqlx::query("DELETE FROM fw.user_roles WHERE user_id = $1 AND role_name = $2")
        .bind(user_id)
        .bind(role)
        .execute(&mut *tx)
        .await?;

    if superuser_roles.iter().any(|r| r == role) {
        let remaining: i64 =
            sqlx::query_scalar("SELECT count(*) FROM fw.user_roles WHERE role_name = ANY($1)")
                .bind(&superuser_roles)
                .fetch_one(&mut *tx)
                .await?;
        if remaining == 0 {
            return Err(RbacError::LastSuperuser);
        }
    }

    tx.commit().await?;
    Ok(())
}

/// True if `user_id` is the only holder of the superuser roles. Locks the
/// superuser roles until the transaction ends, like [`remove_role`], so two
/// admins deleting their accounts at the same time cannot both pass.
pub async fn is_last_superuser(conn: &mut PgConnection, user_id: Uuid) -> Result<bool, RbacError> {
    let superuser_roles: Vec<String> =
        sqlx::query_scalar("SELECT name FROM fw.roles WHERE is_superuser FOR UPDATE")
            .fetch_all(&mut *conn)
            .await?;
    let (mine, others): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE user_id = $1), count(*) FILTER (WHERE user_id <> $1)
         FROM fw.user_roles WHERE role_name = ANY($2)",
    )
    .bind(user_id)
    .bind(&superuser_roles)
    .fetch_one(&mut *conn)
    .await?;
    Ok(mine > 0 && others == 0)
}

/// Removes every role of a deleted user. Call
/// [`Rbac::invalidate_cache`](crate::Rbac::invalidate_cache) after commit.
pub async fn delete_user_roles(conn: &mut PgConnection, user_id: Uuid) -> Result<u64, RbacError> {
    let result = sqlx::query("DELETE FROM fw.user_roles WHERE user_id = $1")
        .bind(user_id)
        .execute(conn)
        .await?;
    Ok(result.rows_affected())
}

/// Result of [`sync_permissions`].
#[derive(Debug, Default)]
pub struct SyncReport {
    /// Permissions registered for the first time.
    pub inserted: Vec<String>,
    /// Permissions in the database that no module declares any more.
    pub stale: Vec<String>,
}

/// Upserts declared permissions. On first insert, a permission marked
/// [`granted_to_member`](Permission::granted_to_member) is granted to `member`.
/// Permissions no longer declared are reported, not deleted: during a rolling
/// deploy the previous version may still need them.
pub async fn sync_permissions(
    db: &PgPool,
    declarations: &[(&str, Permission)],
) -> Result<SyncReport, RbacError> {
    let mut tx = db.begin().await?;
    let mut report = SyncReport::default();

    for (module, permission) in declarations {
        // xmax = 0 only for a row inserted by this statement.
        let inserted: bool = sqlx::query_scalar(
            "INSERT INTO fw.permissions (code, description, module) VALUES ($1, $2, $3)
             ON CONFLICT (code) DO UPDATE
                 SET description = EXCLUDED.description, module = EXCLUDED.module
             RETURNING (xmax = 0)",
        )
        .bind(permission.code())
        .bind(permission.description())
        .bind(module)
        .fetch_one(&mut *tx)
        .await?;

        if inserted {
            report.inserted.push(permission.code().to_string());
            if permission.is_granted_to_member() {
                sqlx::query(
                    "INSERT INTO fw.role_permissions (role_name, permission_code)
                     VALUES ($1, $2) ON CONFLICT DO NOTHING",
                )
                .bind(MEMBER_ROLE)
                .bind(permission.code())
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    let declared: Vec<&str> = declarations.iter().map(|(_, p)| p.code()).collect();
    report.stale = sqlx::query_scalar(
        "SELECT code FROM fw.permissions WHERE NOT (code = ANY($1)) ORDER BY code",
    )
    .bind(&declared)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(report)
}
