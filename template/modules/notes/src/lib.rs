//! Notes: private notes of each signed-in user.
//!
//! Sample module of the template. It shows every framework feature in a small
//! space: migrations, permissions with ownership checks, validation, both
//! kinds of pagination, rate limiting, a background job, realtime events with
//! a channel policy, a push notification, deletion of a user's data with
//! their account, and OpenAPI. Use it as a starting point, or delete the
//! folder and its line in the workspace `Cargo.toml`.
//!
//! Layers (dependencies point one way: http → application → domain,
//! application → infrastructure → domain):
//!
//! - `domain`: the note and its rules. No SQL, no HTTP.
//! - `application`: use cases (`NoteService`): permissions, transactions, jobs, events.
//! - `infrastructure`: SQL.
//! - `http`: Axum handlers, request and response bodies.

mod application;
mod domain;
mod http;
mod infrastructure;
mod jobs;
mod perms;

use std::sync::Arc;

use fw::axum::Router;
use fw::prelude::*;
use uuid::Uuid;

pub use application::NoteService;
pub use domain::Note;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Realtime namespace: channel `notes:<note_id>` carries changes of one note.
const NAMESPACE: &str = "notes";

pub struct NotesModule;

impl Module for NotesModule {
    fn name(&self) -> &'static str {
        "notes"
    }

    fn routes(&self, ctx: &Ctx) -> Router {
        http::router(service(ctx))
    }

    fn migrations(&self) -> Option<&'static Migrator> {
        Some(&MIGRATOR)
    }

    fn permissions(&self) -> &'static [Permission] {
        perms::ALL
    }

    fn jobs(&self, ctx: &Ctx) -> Vec<JobHandler> {
        // `ctx.db` here is the worker's pool.
        vec![JobHandler::new::<jobs::CountWords>(service(ctx))]
    }

    fn namespaces(&self) -> Vec<Namespace> {
        vec![Namespace::new(NAMESPACE)]
    }

    /// Who may subscribe to `notes:<id>`: whoever may read the note.
    fn channel_policies(&self, ctx: &Ctx) -> Vec<ChannelPolicy> {
        let service = service(ctx);
        vec![ChannelPolicy::new(NAMESPACE, move |principal, channel| {
            let service = service.clone();
            async move {
                let Ok(id) = channel.id().parse::<Uuid>() else {
                    return Ok(Decision::deny());
                };
                Ok(service.can_read(&principal, id).await?.into())
            }
        })]
    }

    /// Account deletion (`DELETE /v1/auth/me`) removes the user's notes.
    fn user_data_erasers(&self, _ctx: &Ctx) -> Vec<Arc<dyn UserDataEraser>> {
        vec![erase_sql("DELETE FROM notes WHERE owner_id = $1")]
    }

    fn openapi(&self) -> Option<utoipa::openapi::OpenApi> {
        Some(http::openapi())
    }
}

fn service(ctx: &Ctx) -> NoteService {
    NoteService::new(ctx.db.clone(), ctx.realtime.clone(), ctx.push.clone())
}
