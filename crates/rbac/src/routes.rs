//! Routes provided by the framework.
//!
//! | Route | Permission |
//! |---|---|
//! | `GET /v1/auth/me/access` | signed in |
//! | `GET /v1/admin/permissions` | `fw.roles:manage` |
//! | `GET, POST /v1/admin/roles` | `fw.roles:manage` |
//! | `GET, DELETE /v1/admin/roles/{name}` | `fw.roles:manage` |
//! | `PUT /v1/admin/roles/{name}/permissions` | `fw.roles:manage` |
//! | `GET /v1/admin/users/{user_id}/roles` | `fw.roles:manage` |
//! | `PUT, DELETE /v1/admin/users/{user_id}/roles/{name}` | `fw.roles:manage` |
//! | `POST /v1/admin/users/{user_id}/ban` | `fw.users:ban` |
//! | `POST /v1/admin/users/{user_id}/unban` | `fw.users:ban` |

use axum::body::Bytes;
use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use fw_auth::{Auth, AuthError};
use fw_kernel::AppError;
use fw_kernel::error::AppResult;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::perms::{ROLES_MANAGE, USERS_BAN};
use crate::principal::Principal;
use crate::service::Rbac;
use crate::store::{PermissionInfo, Role};

pub fn router() -> Router {
    Router::new()
        .route("/v1/auth/me/access", get(my_access))
        .route("/v1/admin/permissions", get(list_permissions))
        .route("/v1/admin/roles", get(list_roles).post(create_role))
        .route("/v1/admin/roles/{name}", get(get_role).delete(delete_role))
        .route(
            "/v1/admin/roles/{name}/permissions",
            put(set_role_permissions),
        )
        .route("/v1/admin/users/{user_id}/roles", get(user_roles))
        .route(
            "/v1/admin/users/{user_id}/roles/{name}",
            put(assign_role).delete(remove_role),
        )
        .route("/v1/admin/users/{user_id}/ban", post(ban_user))
        .route("/v1/admin/users/{user_id}/unban", post(unban_user))
}

/// JSON body parsing with errors in the framework's format.
pub(crate) fn parse_json<T: DeserializeOwned>(body: &Bytes) -> AppResult<T> {
    serde_json::from_slice(body)
        .map_err(|e| AppError::bad_request(format!("invalid JSON body: {e}")))
}

pub(crate) fn parse_user_id(raw: &str) -> AppResult<Uuid> {
    raw.parse()
        .map_err(|_| AppError::bad_request("user_id must be a UUID"))
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AccessResponse {
    pub user_id: Uuid,
    /// Effective roles, including `member`.
    pub roles: Vec<String>,
    /// True for `admin`: every permission check passes.
    pub superuser: bool,
    pub permissions: Vec<String>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateRoleRequest {
    /// `^[a-z][a-z0-9_-]{0,63}$`
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SetPermissionsRequest {
    /// Replaces every permission of the role.
    pub permissions: Vec<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UserRolesResponse {
    pub user_id: Uuid,
    /// Explicitly assigned roles. `member` is implicit and not listed.
    pub roles: Vec<String>,
}

/// Roles and permissions of the caller, e.g. to decide which buttons to show.
#[cfg_attr(feature = "openapi", utoipa::path(
    get, path = "/v1/auth/me/access", tag = "auth",
    security(("bearer_auth" = [])),
    responses((status = 200, body = AccessResponse), (status = 401, body = fw_kernel::ErrorBody))
))]
async fn my_access(principal: Principal) -> Json<AccessResponse> {
    let mut permissions: Vec<String> = principal.permissions().map(str::to_owned).collect();
    permissions.sort();
    Json(AccessResponse {
        user_id: principal.user_id(),
        roles: principal.roles().to_vec(),
        superuser: principal.is_superuser(),
        permissions,
    })
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get, path = "/v1/admin/permissions", tag = "admin",
    security(("bearer_auth" = [])),
    responses((status = 200, body = [PermissionInfo]), (status = 403, body = fw_kernel::ErrorBody))
))]
async fn list_permissions(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
) -> AppResult<Json<Vec<PermissionInfo>>> {
    principal.require(ROLES_MANAGE)?;
    Ok(Json(rbac.list_permissions().await?))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get, path = "/v1/admin/roles", tag = "admin",
    security(("bearer_auth" = [])),
    responses((status = 200, body = [Role]), (status = 403, body = fw_kernel::ErrorBody))
))]
async fn list_roles(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
) -> AppResult<Json<Vec<Role>>> {
    principal.require(ROLES_MANAGE)?;
    Ok(Json(rbac.list_roles().await?))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post, path = "/v1/admin/roles", tag = "admin",
    security(("bearer_auth" = [])),
    request_body = CreateRoleRequest,
    responses(
        (status = 201, body = Role),
        (status = 409, body = fw_kernel::ErrorBody),
        (status = 422, body = fw_kernel::ErrorBody),
    )
))]
async fn create_role(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    body: Bytes,
) -> AppResult<(StatusCode, Json<Role>)> {
    principal.require(ROLES_MANAGE)?;
    let req: CreateRoleRequest = parse_json(&body)?;
    let role = rbac.create_role(&req.name, req.description.trim()).await?;
    Ok((StatusCode::CREATED, Json(role)))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get, path = "/v1/admin/roles/{name}", tag = "admin",
    security(("bearer_auth" = [])),
    params(("name" = String, Path)),
    responses((status = 200, body = Role), (status = 404, body = fw_kernel::ErrorBody))
))]
async fn get_role(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    Path(name): Path<String>,
) -> AppResult<Json<Role>> {
    principal.require(ROLES_MANAGE)?;
    Ok(Json(rbac.role(&name).await?))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    delete, path = "/v1/admin/roles/{name}", tag = "admin",
    security(("bearer_auth" = [])),
    params(("name" = String, Path)),
    responses(
        (status = 204, description = "role deleted"),
        (status = 404, body = fw_kernel::ErrorBody),
        (status = 409, description = "system role", body = fw_kernel::ErrorBody),
    )
))]
async fn delete_role(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    Path(name): Path<String>,
) -> AppResult<StatusCode> {
    principal.require(ROLES_MANAGE)?;
    rbac.delete_role(&name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg_attr(feature = "openapi", utoipa::path(
    put, path = "/v1/admin/roles/{name}/permissions", tag = "admin",
    security(("bearer_auth" = [])),
    params(("name" = String, Path)),
    request_body = SetPermissionsRequest,
    responses(
        (status = 200, body = Role),
        (status = 404, body = fw_kernel::ErrorBody),
        (status = 422, description = "unknown permission", body = fw_kernel::ErrorBody),
    )
))]
async fn set_role_permissions(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    Path(name): Path<String>,
    body: Bytes,
) -> AppResult<Json<Role>> {
    principal.require(ROLES_MANAGE)?;
    let req: SetPermissionsRequest = parse_json(&body)?;
    Ok(Json(
        rbac.set_role_permissions(&name, &req.permissions).await?,
    ))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get, path = "/v1/admin/users/{user_id}/roles", tag = "admin",
    security(("bearer_auth" = [])),
    params(("user_id" = Uuid, Path)),
    responses((status = 200, body = UserRolesResponse), (status = 403, body = fw_kernel::ErrorBody))
))]
async fn user_roles(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    Path(user_id): Path<String>,
) -> AppResult<Json<UserRolesResponse>> {
    principal.require(ROLES_MANAGE)?;
    let user_id = parse_user_id(&user_id)?;
    Ok(Json(UserRolesResponse {
        user_id,
        roles: rbac.user_roles(user_id).await?,
    }))
}

#[cfg_attr(feature = "openapi", utoipa::path(
    put, path = "/v1/admin/users/{user_id}/roles/{name}", tag = "admin",
    security(("bearer_auth" = [])),
    params(("user_id" = Uuid, Path), ("name" = String, Path)),
    responses(
        (status = 204, description = "role assigned (idempotent)"),
        (status = 404, description = "user or role not found", body = fw_kernel::ErrorBody),
        (status = 409, description = "member is implicit", body = fw_kernel::ErrorBody),
    )
))]
async fn assign_role(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    Extension(auth): Extension<Auth>,
    Path((user_id, name)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    principal.require(ROLES_MANAGE)?;
    let user_id = parse_user_id(&user_id)?;
    // fw.user_roles has no foreign key to GoTrue, so check here.
    let user = auth
        .gotrue()
        .get_user(user_id)
        .await
        .map_err(AuthError::from)?;
    if user.is_none() {
        return Err(AppError::not_found("user"));
    }
    rbac.assign_role(user_id, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg_attr(feature = "openapi", utoipa::path(
    delete, path = "/v1/admin/users/{user_id}/roles/{name}", tag = "admin",
    security(("bearer_auth" = [])),
    params(("user_id" = Uuid, Path), ("name" = String, Path)),
    responses(
        (status = 204, description = "role removed (idempotent)"),
        (status = 404, description = "role not found", body = fw_kernel::ErrorBody),
        (status = 409, description = "last admin or member", body = fw_kernel::ErrorBody),
    )
))]
async fn remove_role(
    principal: Principal,
    Extension(rbac): Extension<Rbac>,
    Path((user_id, name)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    principal.require(ROLES_MANAGE)?;
    let user_id = parse_user_id(&user_id)?;
    rbac.remove_role(user_id, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BanRequest {
    /// Whole number followed by `h`, `m` or `s`, e.g. `24h`. Omitted or
    /// empty body: permanent.
    pub duration: Option<String>,
}

/// `<digits><h|m|s>`, a subset of Go's duration syntax that GoTrue accepts.
fn is_valid_duration(value: &str) -> bool {
    let Some(digits) = value.strip_suffix(['h', 'm', 's']) else {
        return false;
    };
    (1..=9).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Blocks every token of the user at once, then bans them in GoTrue.
#[cfg_attr(feature = "openapi", utoipa::path(
    post, path = "/v1/admin/users/{user_id}/ban", tag = "admin",
    security(("bearer_auth" = [])),
    params(("user_id" = Uuid, Path)),
    request_body(content = BanRequest, description = "optional"),
    responses(
        (status = 204, description = "user banned"),
        (status = 404, description = "user not found", body = fw_kernel::ErrorBody),
        (status = 409, description = "cannot ban yourself", body = fw_kernel::ErrorBody),
        (status = 422, description = "invalid duration", body = fw_kernel::ErrorBody),
    )
))]
async fn ban_user(
    principal: Principal,
    Extension(auth): Extension<Auth>,
    Path(user_id): Path<String>,
    body: Bytes,
) -> AppResult<StatusCode> {
    principal.require(USERS_BAN)?;
    let user_id = parse_user_id(&user_id)?;
    let req: BanRequest = if body.is_empty() {
        BanRequest::default()
    } else {
        parse_json(&body)?
    };
    let duration = match req.duration.as_deref() {
        None => fw_auth::gotrue::PERMANENT_BAN,
        Some(d) if is_valid_duration(d) => d,
        Some(_) => {
            return Err(AppError::validation(vec![fw_kernel::FieldError {
                field: "duration".into(),
                code: "format".into(),
                message: "must be a whole number followed by h, m or s, e.g. 24h".into(),
            }]));
        }
    };
    if user_id == principal.user_id() {
        return Err(AppError::conflict(
            "rbac.cannot_ban_self",
            "cannot ban yourself",
        ));
    }
    auth.ban_user(user_id, duration).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post, path = "/v1/admin/users/{user_id}/unban", tag = "admin",
    security(("bearer_auth" = [])),
    params(("user_id" = Uuid, Path)),
    responses(
        (status = 204, description = "user unbanned"),
        (status = 404, description = "user not found", body = fw_kernel::ErrorBody),
    )
))]
async fn unban_user(
    principal: Principal,
    Extension(auth): Extension<Auth>,
    Path(user_id): Path<String>,
) -> AppResult<StatusCode> {
    principal.require(USERS_BAN)?;
    let user_id = parse_user_id(&user_id)?;
    auth.unban_user(user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::is_valid_duration;

    #[test]
    fn duration_format() {
        for ok in ["1h", "24h", "30m", "90s", "876000h"] {
            assert!(is_valid_duration(ok), "{ok}");
        }
        for bad in [
            "",
            "h",
            "1",
            "1d",
            "-1h",
            "1.5h",
            "1h30m",
            "1234567890h",
            " 1h",
        ] {
            assert!(!is_valid_duration(bad), "{bad}");
        }
    }
}

#[cfg(feature = "openapi")]
#[derive(utoipa::OpenApi)]
#[openapi(
    paths(
        my_access,
        list_permissions,
        list_roles,
        create_role,
        get_role,
        delete_role,
        set_role_permissions,
        user_roles,
        assign_role,
        remove_role,
        ban_user,
        unban_user
    ),
    components(schemas(
        AccessResponse,
        PermissionInfo,
        Role,
        CreateRoleRequest,
        SetPermissionsRequest,
        UserRolesResponse,
        BanRequest
    ))
)]
struct ApiDoc;

/// OpenAPI description of the RBAC routes.
#[cfg(feature = "openapi")]
pub fn openapi() -> utoipa::openapi::OpenApi {
    <ApiDoc as utoipa::OpenApi>::openapi()
}
