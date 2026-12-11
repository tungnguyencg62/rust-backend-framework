//! HTTP layer: reads the request, calls [`NoteService`], shapes the response.
//! No SQL and no business rules here.

use chrono::{DateTime, Utc};
use fw::axum::Router;
use fw::axum::extract::State;
use fw::axum::http::StatusCode;
use fw::axum::routing::get;
use fw::kernel::error::ErrorBody;
use fw::prelude::*;
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;
use validator::Validate;

use crate::application::NoteService;
use crate::domain::{Changes, Note};

pub fn router(service: NoteService) -> Router {
    let routes = Router::new()
        .route("/v1/notes", get(list).post(create))
        .route("/v1/notes/by-page", get(list_by_page))
        .route(
            "/v1/notes/{id}",
            get(get_one).patch(update).delete(delete_one),
        );
    // Every route of the module: at most 120 requests a minute per user (per
    // IP for requests without a valid token). Per user, so mobile users
    // sharing a carrier IP do not limit each other.
    RateLimit::per_minute("notes.api", 120)
        .per_user()
        .apply(routes)
        .with_state(service)
}

pub fn openapi() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

#[derive(OpenApi)]
#[openapi(
    paths(list, list_by_page, create, get_one, update, delete_one),
    components(schemas(NoteResponse, CreateNoteRequest, UpdateNoteRequest))
)]
struct ApiDoc;

#[derive(Deserialize, Validate, ToSchema)]
struct CreateNoteRequest {
    /// 1 to 200 characters, not only spaces.
    #[validate(length(min = 1, max = 200))]
    title: String,
    /// Up to 20000 characters.
    #[serde(default)]
    #[validate(length(max = 20000))]
    body: String,
}

/// Only the fields present are changed.
#[derive(Deserialize, Validate, ToSchema)]
struct UpdateNoteRequest {
    #[validate(length(min = 1, max = 200))]
    title: Option<String>,
    #[validate(length(max = 20000))]
    body: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct NoteResponse {
    id: Uuid,
    owner_id: Uuid,
    title: String,
    body: String,
    /// Null for a moment after each change, until the background job counted.
    word_count: Option<i32>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<Note> for NoteResponse {
    fn from(n: Note) -> Self {
        Self {
            id: n.id,
            owner_id: n.owner_id,
            title: n.title,
            body: n.body,
            word_count: n.word_count,
            created_at: n.created_at,
            updated_at: n.updated_at,
        }
    }
}

/// The caller's notes, newest first (cursor pagination).
#[utoipa::path(
    get,
    path = "/v1/notes",
    params(CursorParams),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = CursorPage<NoteResponse>),
        (status = 400, description = "invalid cursor", body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 429, body = ErrorBody),
    )
)]
async fn list(
    State(s): State<NoteService>,
    principal: Principal,
    Query(page): Query<CursorParams>,
) -> AppResult<Json<CursorPage<NoteResponse>>> {
    // UUID v7 ids grow with time: the id is both sort key and cursor.
    let before: Option<Uuid> = page.decode()?;
    let notes = s.list(&principal, before, page.fetch_limit()).await?;
    let rows: Vec<NoteResponse> = notes.into_iter().map(Into::into).collect();
    Ok(Json(CursorPage::new(rows, &page, |n| n.id)))
}

/// The caller's notes, newest first, with page numbers and total count.
#[utoipa::path(
    get,
    path = "/v1/notes/by-page",
    params(OffsetParams),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = OffsetPage<NoteResponse>),
        (status = 401, body = ErrorBody),
        (status = 429, body = ErrorBody),
    )
)]
async fn list_by_page(
    State(s): State<NoteService>,
    principal: Principal,
    Query(page): Query<OffsetParams>,
) -> AppResult<Json<OffsetPage<NoteResponse>>> {
    let (notes, total) = s.list_page(&principal, page.limit(), page.offset()).await?;
    let rows = notes.into_iter().map(Into::into).collect();
    Ok(Json(OffsetPage::new(rows, &page, total)))
}

/// Requires `notes:create` (every signed-in user has it).
#[utoipa::path(
    post,
    path = "/v1/notes",
    request_body = CreateNoteRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 201, body = NoteResponse),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 422, body = ErrorBody),
        (status = 429, body = ErrorBody),
    )
)]
async fn create(
    State(s): State<NoteService>,
    principal: Principal,
    ValidatedJson(body): ValidatedJson<CreateNoteRequest>,
) -> AppResult<(StatusCode, Json<NoteResponse>)> {
    let note = s.create(&principal, &body.title, body.body).await?;
    Ok((StatusCode::CREATED, Json(note.into())))
}

/// Own notes, or any note with `notes:manage`. 404 otherwise.
#[utoipa::path(
    get,
    path = "/v1/notes/{id}",
    params(("id" = Uuid, Path)),
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = NoteResponse),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
async fn get_one(
    State(s): State<NoteService>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> AppResult<Json<NoteResponse>> {
    Ok(Json(s.get(&principal, id).await?.into()))
}

/// Own notes with `notes:update`, any note with `notes:manage`. 404 otherwise.
#[utoipa::path(
    patch,
    path = "/v1/notes/{id}",
    params(("id" = Uuid, Path)),
    request_body = UpdateNoteRequest,
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = NoteResponse),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 422, body = ErrorBody),
    )
)]
async fn update(
    State(s): State<NoteService>,
    principal: Principal,
    Path(id): Path<Uuid>,
    ValidatedJson(body): ValidatedJson<UpdateNoteRequest>,
) -> AppResult<Json<NoteResponse>> {
    let changes = Changes {
        title: body.title,
        body: body.body,
    };
    Ok(Json(s.update(&principal, id, changes).await?.into()))
}

/// Own notes with `notes:delete`, any note with `notes:manage`. 404 otherwise.
#[utoipa::path(
    delete,
    path = "/v1/notes/{id}",
    params(("id" = Uuid, Path)),
    security(("bearer_auth" = [])),
    responses(
        (status = 204, description = "deleted"),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
async fn delete_one(
    State(s): State<NoteService>,
    principal: Principal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    s.delete(&principal, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
