//! [`Principal`]: an authenticated user together with their permissions.
//!
//! ```ignore
//! async fn create(principal: Principal, /* ... */) -> AppResult<...> {
//!     principal.require(perms::CREATE)?;          // 403 if missing
//!     // ...
//! }
//!
//! async fn update(principal: Principal, /* ... */) -> AppResult<...> {
//!     let post = /* load */;
//!     let allowed = principal.has(perms::UPDATE_ANY)
//!         || (principal.has(perms::UPDATE) && post.author_id == principal.user_id());
//!     if !allowed {
//!         return Err(AppError::not_found("post"));  // do not reveal that it exists
//!     }
//!     // ...
//! }
//! ```
//!
//! Like `AuthUser`, the extractor works with any router state: it finds
//! [`Rbac`] in the request extensions. `Option<Principal>` is `None` for
//! requests without an `Authorization` header.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use axum::extract::{FromRequestParts, OptionalFromRequestParts};
use axum::http::request::Parts;
use fw_auth::AuthUser;
use fw_kernel::AppError;
use uuid::Uuid;

use crate::error::RbacError;
use crate::permission::Permission;
use crate::service::Rbac;
use crate::store::UserAccess;

#[derive(Clone)]
pub struct Principal {
    user: AuthUser,
    access: Arc<Access>,
}

struct Access {
    roles: Vec<String>,
    superuser: bool,
    permissions: HashSet<String>,
}

impl Principal {
    pub fn new(user: AuthUser, access: UserAccess) -> Self {
        Self {
            user,
            access: Arc::new(Access {
                roles: access.roles,
                superuser: access.superuser,
                permissions: access.permissions.into_iter().collect(),
            }),
        }
    }

    pub fn user(&self) -> &AuthUser {
        &self.user
    }

    pub fn user_id(&self) -> Uuid {
        self.user.id()
    }

    /// Effective roles, including `member`.
    pub fn roles(&self) -> &[String] {
        &self.access.roles
    }

    /// True if the user has a superuser role (`admin`).
    pub fn is_superuser(&self) -> bool {
        self.access.superuser
    }

    pub fn has(&self, permission: Permission) -> bool {
        self.access.superuser || self.access.permissions.contains(permission.code())
    }

    /// `Ok` if the user has `permission`, otherwise 403 `forbidden`.
    pub fn require(&self, permission: Permission) -> Result<(), AppError> {
        if self.has(permission) {
            Ok(())
        } else {
            Err(AppError::forbidden(format!(
                "missing permission '{}'",
                permission.code()
            )))
        }
    }

    /// Permission codes granted through the user's roles. A superuser passes
    /// every check even when this list is empty.
    pub fn permissions(&self) -> impl Iterator<Item = &str> {
        self.access.permissions.iter().map(String::as_str)
    }
}

impl fmt::Debug for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Principal")
            .field("user_id", &self.user.id())
            .field("roles", &self.access.roles)
            .field("superuser", &self.access.superuser)
            .finish()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Principal {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        if let Some(principal) = parts.extensions.get::<Principal>() {
            return Ok(principal.clone());
        }
        let user = <AuthUser as FromRequestParts<S>>::from_request_parts(parts, state).await?;
        load(parts, user).await
    }
}

impl<S: Send + Sync> OptionalFromRequestParts<S> for Principal {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> Result<Option<Self>, Self::Rejection> {
        if let Some(principal) = parts.extensions.get::<Principal>() {
            return Ok(Some(principal.clone()));
        }
        match <AuthUser as OptionalFromRequestParts<S>>::from_request_parts(parts, state).await? {
            Some(user) => Ok(Some(load(parts, user).await?)),
            None => Ok(None),
        }
    }
}

async fn load(parts: &mut Parts, user: AuthUser) -> Result<Principal, AppError> {
    let rbac = parts
        .extensions
        .get::<Rbac>()
        .cloned()
        .ok_or(RbacError::NotConfigured)?;
    let access = rbac.access(user.id()).await?;
    let principal = Principal::new(user, access);
    parts.extensions.insert(principal.clone());
    Ok(principal)
}
