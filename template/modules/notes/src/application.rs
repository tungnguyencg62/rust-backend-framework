//! Use cases. The only place with the module's business flow: handlers, jobs
//! and channel policies all call [`NoteService`].
//!
//! Every change runs in one transaction with its background job and realtime
//! events: they exist only if the change is committed.

use fw::prelude::*;
use fw::push::Push;
use fw::realtime::Realtime;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::domain::{Changes, Draft, Note, RuleError, count_words};
use crate::jobs::CountWords;
use crate::{NAMESPACE, infrastructure as repo, perms};

/// Cheap to clone.
#[derive(Clone)]
pub struct NoteService {
    db: PgPool,
    realtime: Realtime,
    push: Push,
}

impl NoteService {
    pub fn new(db: PgPool, realtime: Realtime, push: Push) -> Self {
        Self { db, realtime, push }
    }

    pub async fn create(&self, p: &Principal, title: &str, body: String) -> AppResult<Note> {
        p.require(perms::CREATE)?;
        let draft = Draft::new(title, body)?;

        let mut tx = self.db.begin().await?;
        let note = repo::insert(&mut tx, p.user_id(), &draft).await?;
        fw::jobs::enqueue(&mut tx, &CountWords { note_id: note.id }).await?;
        self.notify_owner(&mut tx, &note, "created").await?;
        tx.commit().await?;
        Ok(note)
    }

    /// Answers 404 for notes the caller may not read, so they cannot tell
    /// whether the note exists.
    pub async fn get(&self, p: &Principal, id: Uuid) -> AppResult<Note> {
        let mut conn = self.db.acquire().await?;
        match repo::find(&mut conn, id).await? {
            Some(note) if may_read(p, &note) => Ok(note),
            _ => Err(not_found()),
        }
    }

    /// Whether `p` may read note `id` (also used for realtime subscriptions).
    pub async fn can_read(&self, p: &Principal, id: Uuid) -> AppResult<bool> {
        let mut conn = self.db.acquire().await?;
        Ok(repo::find(&mut conn, id)
            .await?
            .is_some_and(|note| may_read(p, &note)))
    }

    /// The caller's notes, newest first, older than `before`.
    pub async fn list(
        &self,
        p: &Principal,
        before: Option<Uuid>,
        limit: i64,
    ) -> AppResult<Vec<Note>> {
        let mut conn = self.db.acquire().await?;
        Ok(repo::list_before(&mut conn, p.user_id(), before, limit).await?)
    }

    /// One page of the caller's notes, and their total count.
    pub async fn list_page(
        &self,
        p: &Principal,
        limit: i64,
        offset: i64,
    ) -> AppResult<(Vec<Note>, i64)> {
        let mut conn = self.db.acquire().await?;
        Ok(repo::list_page(&mut conn, p.user_id(), limit, offset).await?)
    }

    /// Own notes with `notes:update`, any note with `notes:manage`.
    pub async fn update(&self, p: &Principal, id: Uuid, changes: Changes) -> AppResult<Note> {
        let mut tx = self.db.begin().await?;
        let mut note = repo::lock(&mut tx, id).await?.ok_or_else(not_found)?;
        if !may_change(p, &note, perms::UPDATE) {
            return Err(not_found());
        }
        note.apply(changes)?;
        let note = repo::update(&mut tx, &note).await?;
        fw::jobs::enqueue(&mut tx, &CountWords { note_id: note.id }).await?;
        self.notify_owner(&mut tx, &note, "updated").await?;
        self.push_if_moderated(&mut tx, p, &note, "notes.moderated", "đã được quản trị viên sửa")
            .await?;
        tx.commit().await?;
        Ok(note)
    }

    /// Own notes with `notes:delete`, any note with `notes:manage`.
    pub async fn delete(&self, p: &Principal, id: Uuid) -> AppResult<()> {
        let mut tx = self.db.begin().await?;
        let note = repo::lock(&mut tx, id).await?.ok_or_else(not_found)?;
        if !may_change(p, &note, perms::DELETE) {
            return Err(not_found());
        }
        repo::delete(&mut tx, id).await?;
        self.notify_owner(&mut tx, &note, "deleted").await?;
        self.push_if_moderated(&mut tx, p, &note, "notes.moderated", "đã bị quản trị viên xóa")
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Job `notes.count_words`. Idempotent: counts the current body, so
    /// running it twice, or after a newer change, gives the right result.
    pub(crate) async fn count_words(&self, id: Uuid) -> AppResult<()> {
        let mut tx = self.db.begin().await?;
        // Deleted since: nothing to do.
        let Some(note) = repo::lock(&mut tx, id).await? else {
            return Ok(());
        };
        let word_count = count_words(&note.body);
        repo::set_word_count(&mut tx, id, word_count).await?;
        // Subscribers of `notes:<id>` (screens showing this note).
        let event = Event::new(
            "notes.word_counted",
            serde_json::json!({ "id": id, "word_count": word_count }),
        )?;
        self.realtime
            .publish(&mut tx, &Channel::new(NAMESPACE, id)?, event)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Every device of the owner gets `notes.changed` on its personal channel,
    /// and reloads the list.
    async fn notify_owner(
        &self,
        conn: &mut PgConnection,
        note: &Note,
        action: &str,
    ) -> AppResult<()> {
        let event = Event::new(
            "notes.changed",
            serde_json::json!({ "id": note.id, "action": action }),
        )?;
        self.realtime
            .notify_user(conn, note.owner_id, event)
            .await?;
        Ok(())
    }
}

impl NoteService {
    /// Someone else (with `notes:manage`) changed the note: its owner gets a
    /// push notification on their phones, sent after commit. Owners changing
    /// their own notes get none.
    async fn push_if_moderated(
        &self,
        conn: &mut PgConnection,
        p: &Principal,
        note: &Note,
        category: &str,
        what: &str,
    ) -> AppResult<()> {
        if note.is_owned_by(p.user_id()) {
            return Ok(());
        }
        let message = PushMessage::new(category, "Ghi chú của bạn", format!("\"{}\" {what}", note.title))
            .and_then(|m| m.data("note_id", note.id.to_string()))
            .map_err(AppError::internal)?;
        self.push.send(conn, note.owner_id, message).await?;
        Ok(())
    }
}

fn may_read(p: &Principal, note: &Note) -> bool {
    note.is_owned_by(p.user_id()) || p.has(perms::MANAGE)
}

/// `own` for the owner, or `notes:manage` for anyone.
fn may_change(p: &Principal, note: &Note, own: Permission) -> bool {
    p.has(perms::MANAGE) || (p.has(own) && note.is_owned_by(p.user_id()))
}

fn not_found() -> AppError {
    AppError::not_found("note")
}

impl From<RuleError> for AppError {
    fn from(e: RuleError) -> Self {
        AppError::validation(vec![FieldError {
            field: e.field().into(),
            code: e.code().into(),
            message: e.to_string(),
        }])
    }
}
