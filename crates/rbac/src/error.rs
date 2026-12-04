use fw_kernel::{AppError, FieldError};

#[derive(Debug, thiserror::Error)]
pub enum RbacError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("role '{0}' not found")]
    RoleNotFound(String),
    #[error("role '{0}' already exists")]
    RoleExists(String),
    #[error("invalid role name '{0}'")]
    InvalidRoleName(String),
    #[error("role '{0}' is a system role")]
    SystemRole(String),
    #[error("role 'member' is implicit and cannot be assigned or removed")]
    MemberIsImplicit,
    #[error("unknown permissions: {}", .0.join(", "))]
    UnknownPermissions(Vec<String>),
    #[error("at least one user must keep the admin role")]
    LastSuperuser,
    #[error("RBAC is not configured for this route")]
    NotConfigured,
}

/// | Error | Status | `code` |
/// |---|---|---|
/// | role not found | 404 | `not_found` |
/// | role exists | 409 | `rbac.role_exists` |
/// | invalid role name, unknown permission | 422 | `validation_failed` |
/// | delete a system role | 409 | `rbac.system_role` |
/// | assign or remove `member` | 409 | `rbac.member_implicit` |
/// | remove the last admin | 409 | `rbac.last_admin` |
impl From<RbacError> for AppError {
    fn from(err: RbacError) -> Self {
        match err {
            RbacError::Database(e) => e.into(),
            RbacError::RoleNotFound(_) => AppError::not_found("role"),
            RbacError::RoleExists(_) => AppError::conflict("rbac.role_exists", err.to_string()),
            RbacError::InvalidRoleName(_) => AppError::validation(vec![FieldError {
                field: "name".into(),
                code: "format".into(),
                message: "must match ^[a-z][a-z0-9_-]{0,63}$".into(),
            }]),
            RbacError::SystemRole(_) => {
                AppError::conflict("rbac.system_role", "system roles cannot be deleted")
            }
            RbacError::MemberIsImplicit => {
                AppError::conflict("rbac.member_implicit", err.to_string())
            }
            RbacError::UnknownPermissions(codes) => AppError::validation(
                codes
                    .into_iter()
                    .map(|code| FieldError {
                        field: "permissions".into(),
                        code: "unknown".into(),
                        message: format!("unknown permission '{code}'"),
                    })
                    .collect(),
            ),
            RbacError::LastSuperuser => AppError::conflict("rbac.last_admin", err.to_string()),
            RbacError::NotConfigured => AppError::internal(err),
        }
    }
}
