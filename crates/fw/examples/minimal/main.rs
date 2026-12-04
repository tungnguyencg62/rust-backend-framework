//! Smallest application using the framework: one module with migrations,
//! permissions, public and authenticated routes, and an OpenAPI description.
//!
//! ```sh
//! DATABASE_URL=postgres://... REDIS_URL=redis://... JWT_SECRET=... GOTRUE_URL=http://127.0.0.1:9999 \
//!   cargo run -p fw --example minimal --features openapi
//! ```

use std::process::ExitCode;

use fw::axum::extract::{Path, State};
use fw::axum::http::StatusCode;
use fw::axum::routing::get;
use fw::axum::{Json, Router};
use fw::kernel::error::ErrorBody;
use fw::prelude::*;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

static MIGRATOR: Migrator = sqlx::migrate!("examples/minimal/migrations");

/// Permissions of the module. `granted_to_member` ones work for every
/// signed-in user out of the box; `DELETE_ANY` must be granted by an admin.
mod perms {
    use fw::Permission;

    pub const CREATE: Permission =
        Permission::new("greetings:create", "Create greetings").granted_to_member();
    pub const DELETE: Permission =
        Permission::new("greetings:delete", "Delete own greetings").granted_to_member();
    pub const DELETE_ANY: Permission =
        Permission::new("greetings:delete_any", "Delete any greeting");

    pub const ALL: &[Permission] = &[CREATE, DELETE, DELETE_ANY];
}

struct GreetingsModule;

impl Module for GreetingsModule {
    fn name(&self) -> &'static str {
        "greetings"
    }

    fn routes(&self, ctx: &Ctx) -> Router {
        Router::new()
            .route("/v1/greetings", get(list).post(create))
            .route("/v1/greetings/{id}", get(get_one).delete(delete_one))
            .with_state(GreetingsState { db: ctx.db.clone() })
    }

    fn migrations(&self) -> Option<&'static Migrator> {
        Some(&MIGRATOR)
    }

    fn permissions(&self) -> &'static [Permission] {
        perms::ALL
    }

    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        Some(ApiDoc::openapi())
    }
}

#[derive(OpenApi)]
#[openapi(
    paths(list, create, get_one, delete_one),
    components(schemas(Greeting, NewGreeting))
)]
struct ApiDoc;

#[derive(Clone)]
struct GreetingsState {
    db: PgPool,
}

#[derive(Serialize, sqlx::FromRow, ToSchema)]
struct Greeting {
    id: Uuid,
    text: String,
    author_id: Option<Uuid>,
    /// True when the caller wrote this greeting. Always false for anonymous callers.
    #[sqlx(skip)]
    mine: bool,
}

#[derive(Deserialize, ToSchema)]
struct NewGreeting {
    text: String,
}

/// Public route. A token is optional; when present it must be valid.
#[utoipa::path(
    get,
    path = "/v1/greetings",
    security((), ("bearer_auth" = [])),
    responses(
        (status = 200, body = [Greeting]),
        (status = 401, body = ErrorBody),
    )
)]
async fn list(
    State(s): State<GreetingsState>,
    user: Option<AuthUser>,
) -> AppResult<Json<Vec<Greeting>>> {
    let mut rows: Vec<Greeting> =
        sqlx::query_as("SELECT id, text, author_id FROM example_greetings ORDER BY id")
            .fetch_all(&s.db)
            .await?;
    if let Some(user) = user {
        for row in &mut rows {
            row.mine = row.author_id == Some(user.id());
        }
    }
    Ok(Json(rows))
}

/// Requires `greetings:create`.
#[utoipa::path(
    post,
    path = "/v1/greetings",
    request_body = NewGreeting,
    security(("bearer_auth" = [])),
    responses(
        (status = 201, body = Greeting),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 422, body = ErrorBody),
    )
)]
async fn create(
    State(s): State<GreetingsState>,
    principal: Principal,
    Json(body): Json<NewGreeting>,
) -> AppResult<(StatusCode, Json<Greeting>)> {
    principal.require(perms::CREATE)?;
    let text = body.text.trim();
    if text.is_empty() || text.len() > 200 {
        return Err(AppError::validation(vec![FieldError {
            field: "text".into(),
            code: "length".into(),
            message: "must be 1 to 200 characters".into(),
        }]));
    }
    let mut row: Greeting = sqlx::query_as(
        "INSERT INTO example_greetings (text, author_id) VALUES ($1, $2)
         RETURNING id, text, author_id",
    )
    .bind(text)
    .bind(principal.user_id())
    .fetch_one(&s.db)
    .await?;
    row.mine = true;
    Ok((StatusCode::CREATED, Json(row)))
}

#[utoipa::path(
    get,
    path = "/v1/greetings/{id}",
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, body = Greeting),
        (status = 404, body = ErrorBody),
    )
)]
async fn get_one(
    State(s): State<GreetingsState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Greeting>> {
    sqlx::query_as("SELECT id, text, author_id FROM example_greetings WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.db)
        .await?
        .map(Json)
        .ok_or_else(|| AppError::not_found("greeting"))
}

/// Own greetings with `greetings:delete`, any greeting with
/// `greetings:delete_any`. Answers 404 when not allowed, so the caller cannot
/// tell whether the greeting exists.
#[utoipa::path(
    delete,
    path = "/v1/greetings/{id}",
    params(("id" = Uuid, Path)),
    security(("bearer_auth" = [])),
    responses(
        (status = 204, description = "deleted"),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
async fn delete_one(
    State(s): State<GreetingsState>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let author: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT author_id FROM example_greetings WHERE id = $1")
            .bind(id)
            .fetch_optional(&s.db)
            .await?;
    let allowed = match author {
        None => false,
        Some(author) => {
            principal.has(perms::DELETE_ANY)
                || (principal.has(perms::DELETE) && author == Some(principal.user_id()))
        }
    };
    if !allowed {
        return Err(AppError::not_found("greeting"));
    }
    sqlx::query("DELETE FROM example_greetings WHERE id = $1")
        .bind(id)
        .execute(&s.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[tokio::main]
async fn main() -> ExitCode {
    App::builder()
        .name("minimal")
        .version(env!("CARGO_PKG_VERSION"))
        .module(GreetingsModule)
        .run()
        .await
}
