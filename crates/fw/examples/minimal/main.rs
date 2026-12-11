//! Smallest application using the framework: one module with migrations,
//! permissions, validation, both kinds of pagination, rate limits, background
//! jobs, a cron schedule, realtime events, push notifications, public and
//! authenticated routes, and an OpenAPI description.
//!
//! ```sh
//! DATABASE_URL=postgres://... REDIS_URL=redis://... JWT_SECRET=... GOTRUE_URL=http://127.0.0.1:9999 \
//!   cargo run -p fw --example minimal --features openapi
//! ```

use std::process::ExitCode;

use fw::axum::Router;
use fw::axum::extract::State;
use fw::axum::http::StatusCode;
use fw::axum::routing::get;
use fw::http::RateLimiter;
use fw::kernel::error::ErrorBody;
use fw::prelude::*;
use fw::push::Push;
use fw::realtime::Realtime;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;
use validator::{Validate, ValidationError};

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
        let state = GreetingsState {
            db: ctx.db.clone(),
            limiter: ctx.rate_limiter.clone(),
            realtime: ctx.realtime.clone(),
        };
        // Reads (public, token optional): at most 120 requests per minute per
        // signed-in user, or per client IP without a token (sliding window).
        // Per user, so mobile users behind one carrier IP do not limit each other.
        let reads = Router::new()
            .route("/v1/greetings", get(list))
            .route("/v1/greetings/by-page", get(list_by_page))
            .route("/v1/greetings/{id}", get(get_one));
        let reads = RateLimit::per_minute("greetings.read", 120)
            .per_user()
            .apply(reads);

        let writes = Router::new()
            .route("/v1/greetings", fw::axum::routing::post(create))
            .route("/v1/greetings/{id}", fw::axum::routing::delete(delete_one));

        reads.merge(writes).with_state(state)
    }

    fn migrations(&self) -> Option<&'static Migrator> {
        Some(&MIGRATOR)
    }

    fn permissions(&self) -> &'static [Permission] {
        perms::ALL
    }

    fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> {
        // `ctx.db` here is the worker's pool.
        let state = JobState {
            db: ctx.db.clone(),
            realtime: ctx.realtime.clone(),
            push: ctx.push.clone(),
        };
        vec![
            JobHandler::new::<AnnounceGreeting>(state.clone()),
            JobHandler::new::<CountGreetings>(state),
        ]
    }

    /// Channels `greetings:<id>`. Centrifugo's configuration is generated from
    /// this with `app realtime config`.
    fn namespaces(&self) -> Vec<Namespace> {
        vec![Namespace::new("greetings")]
    }

    /// Every signed-in user may subscribe to `greetings:feed`, and to nothing
    /// else in the namespace.
    fn channel_policies(&self, _ctx: &Ctx) -> Vec<ChannelPolicy> {
        vec![ChannelPolicy::new(
            "greetings",
            |_principal, channel| async move { Ok((channel.id() == FEED).into()) },
        )]
    }

    /// When an account is deleted, its greetings go with it.
    fn user_data_erasers(&self, _ctx: &Ctx) -> Vec<std::sync::Arc<dyn UserDataEraser>> {
        vec![erase_sql(
            "DELETE FROM example_greetings WHERE author_id = $1",
        )]
    }

    fn schedules(&self) -> Vec<Schedule> {
        vec![Schedule::cron(
            "greetings.count",
            "* * * * *",
            CountGreetings,
        )]
    }

    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        Some(ApiDoc::openapi())
    }
}

#[derive(OpenApi)]
#[openapi(
    paths(list, list_by_page, create, get_one, delete_one),
    components(schemas(Greeting, NewGreeting))
)]
struct ApiDoc;

#[derive(Clone)]
struct GreetingsState {
    db: PgPool,
    limiter: RateLimiter,
    realtime: Realtime,
}

/// Channel id of the public feed: `greetings:feed`.
const FEED: &str = "feed";

/// State of the module's jobs.
#[derive(Clone)]
struct JobState {
    db: PgPool,
    realtime: Realtime,
    push: Push,
}

/// Marks a new greeting as announced. Enqueued in the same transaction as the
/// insert, so it exists only if the greeting does. Idempotent: running it
/// twice changes nothing.
#[derive(Serialize, Deserialize)]
struct AnnounceGreeting {
    greeting_id: Uuid,
}

impl Job for AnnounceGreeting {
    const NAME: &'static str = "greetings.announce";
    type State = JobState;

    async fn run(self, state: &JobState, _ctx: &JobContext) -> Result<(), JobError> {
        // The update and the notification to the author commit together.
        let mut tx = state.db.begin().await?;
        let author: Option<Option<Uuid>> = sqlx::query_scalar(
            "UPDATE example_greetings SET announced_at = now()
             WHERE id = $1 AND announced_at IS NULL
             RETURNING author_id",
        )
        .bind(self.greeting_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(Some(author_id)) = author {
            let event = Event::new(
                "greetings.announced",
                serde_json::json!({ "greeting_id": self.greeting_id }),
            )
            .map_err(JobError::permanent)?;
            state
                .realtime
                .notify_user(&mut tx, author_id, event)
                .await
                .map_err(JobError::retry)?;
            // And a push notification to the author's phones, sent after commit.
            let push = PushMessage::new(
                "greetings.announced",
                "Lời chào đã được đăng",
                "Mọi người đã thấy lời chào của bạn",
            )
            .and_then(|m| m.data("greeting_id", self.greeting_id.to_string()))
            .map_err(JobError::permanent)?;
            state
                .push
                .send(&mut tx, author_id, push)
                .await
                .map_err(JobError::retry)?;
            tracing::info!(greeting_id = %self.greeting_id, "greeting announced");
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Logs the number of greetings, every minute (cron schedule).
#[derive(Serialize, Deserialize)]
struct CountGreetings;

impl Job for CountGreetings {
    const NAME: &'static str = "greetings.count";
    type State = JobState;

    async fn run(self, state: &JobState, _ctx: &JobContext) -> Result<(), JobError> {
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM example_greetings")
            .fetch_one(&state.db)
            .await?;
        tracing::info!(count, "greetings counted");
        Ok(())
    }
}

#[derive(Serialize, sqlx::FromRow, ToSchema)]
struct Greeting {
    id: Uuid,
    text: String,
    author_id: Option<Uuid>,
    /// Set shortly after creation by the background job `greetings.announce`.
    announced_at: Option<chrono::DateTime<chrono::Utc>>,
    /// True when the caller wrote this greeting. Always false for anonymous callers.
    #[sqlx(skip)]
    mine: bool,
}

#[derive(Deserialize, ToSchema, Validate)]
struct NewGreeting {
    /// 1 to 200 characters, not only spaces.
    #[validate(length(min = 1, max = 200), custom(function = "not_blank"))]
    text: String,
}

fn not_blank(value: &str) -> Result<(), ValidationError> {
    if value.trim().is_empty() {
        return Err(ValidationError::new("blank").with_message("must not be blank".into()));
    }
    Ok(())
}

fn mark_mine(rows: &mut [Greeting], user: Option<&AuthUser>) {
    if let Some(user) = user {
        for row in rows {
            row.mine = row.author_id == Some(user.id());
        }
    }
}

/// Newest first, cursor pagination. A token is optional; when present it must be valid.
#[utoipa::path(
    get,
    path = "/v1/greetings",
    params(CursorParams),
    security((), ("bearer_auth" = [])),
    responses(
        (status = 200, body = CursorPage<Greeting>),
        (status = 400, description = "invalid cursor", body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 429, body = ErrorBody),
    )
)]
async fn list(
    State(s): State<GreetingsState>,
    user: Option<AuthUser>,
    Query(page): Query<CursorParams>,
) -> AppResult<Json<CursorPage<Greeting>>> {
    // UUID v7 ids grow with time: the id is both sort key and cursor.
    let after: Option<Uuid> = page.decode()?;
    let mut rows: Vec<Greeting> = sqlx::query_as(
        "SELECT id, text, author_id, announced_at FROM example_greetings
         WHERE ($1::uuid IS NULL OR id < $1)
         ORDER BY id DESC LIMIT $2",
    )
    .bind(after)
    .bind(page.fetch_limit())
    .fetch_all(&s.db)
    .await?;
    mark_mine(&mut rows, user.as_ref());
    Ok(Json(CursorPage::new(rows, &page, |g| g.id)))
}

/// Newest first, page numbers and total count.
#[utoipa::path(
    get,
    path = "/v1/greetings/by-page",
    params(OffsetParams),
    security((), ("bearer_auth" = [])),
    responses(
        (status = 200, body = OffsetPage<Greeting>),
        (status = 401, body = ErrorBody),
        (status = 429, body = ErrorBody),
    )
)]
async fn list_by_page(
    State(s): State<GreetingsState>,
    user: Option<AuthUser>,
    Query(page): Query<OffsetParams>,
) -> AppResult<Json<OffsetPage<Greeting>>> {
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM example_greetings")
        .fetch_one(&s.db)
        .await?;
    let mut rows: Vec<Greeting> = sqlx::query_as(
        "SELECT id, text, author_id, announced_at FROM example_greetings
         ORDER BY id DESC LIMIT $1 OFFSET $2",
    )
    .bind(page.limit())
    .bind(page.offset())
    .fetch_all(&s.db)
    .await?;
    mark_mine(&mut rows, user.as_ref());
    Ok(Json(OffsetPage::new(rows, &page, total)))
}

/// Requires `greetings:create`. Per user: bursts of up to 3, then 10 per
/// minute on average (token bucket).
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
        (status = 429, body = ErrorBody),
    )
)]
async fn create(
    State(s): State<GreetingsState>,
    principal: Principal,
    ValidatedJson(body): ValidatedJson<NewGreeting>,
) -> AppResult<(StatusCode, Json<Greeting>)> {
    principal.require(perms::CREATE)?;
    s.limiter
        .check(
            "greetings.create",
            principal.user_id(),
            Quota::per_minute(10).burst(3),
        )
        .await?;
    let text = body.text.trim();
    // The greeting and its job commit together, or not at all.
    let mut tx = s.db.begin().await?;
    let mut row: Greeting = sqlx::query_as(
        "INSERT INTO example_greetings (text, author_id) VALUES ($1, $2)
         RETURNING id, text, author_id, announced_at",
    )
    .bind(text)
    .bind(principal.user_id())
    .fetch_one(&mut *tx)
    .await?;
    fw::jobs::enqueue(
        &mut tx,
        &AnnounceGreeting {
            greeting_id: row.id,
        },
    )
    .await?;
    // Subscribers of greetings:feed get it once the transaction commits.
    let event = Event::new(
        "greetings.created",
        serde_json::json!({ "id": row.id, "text": row.text, "author_id": row.author_id }),
    )?;
    s.realtime
        .publish(&mut tx, &Channel::new("greetings", FEED)?, event)
        .await?;
    tx.commit().await?;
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
    sqlx::query_as("SELECT id, text, author_id, announced_at FROM example_greetings WHERE id = $1")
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
