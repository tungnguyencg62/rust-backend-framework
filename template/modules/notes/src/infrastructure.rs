//! SQL of the module. Functions take `&mut PgConnection`, so they work both
//! with a pooled connection and inside a transaction.

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::domain::{Draft, Note};

/// Columns of [`NoteRow`], for `concat!` (sqlx takes `&'static str` queries).
macro_rules! columns {
    () => {
        "id, owner_id, title, body, word_count, created_at, updated_at"
    };
}

/// Database row. Kept out of the domain so that `Note` does not depend on sqlx.
#[derive(sqlx::FromRow)]
struct NoteRow {
    id: Uuid,
    owner_id: Uuid,
    title: String,
    body: String,
    word_count: Option<i32>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<NoteRow> for Note {
    fn from(r: NoteRow) -> Self {
        Note {
            id: r.id,
            owner_id: r.owner_id,
            title: r.title,
            body: r.body,
            word_count: r.word_count,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

pub async fn insert(
    conn: &mut PgConnection,
    owner_id: Uuid,
    draft: &Draft,
) -> Result<Note, sqlx::Error> {
    let row: NoteRow = sqlx::query_as(concat!(
        "INSERT INTO notes (owner_id, title, body) VALUES ($1, $2, $3) RETURNING ",
        columns!()
    ))
    .bind(owner_id)
    .bind(&draft.title)
    .bind(&draft.body)
    .fetch_one(conn)
    .await?;
    Ok(row.into())
}

pub async fn find(conn: &mut PgConnection, id: Uuid) -> Result<Option<Note>, sqlx::Error> {
    let row: Option<NoteRow> =
        sqlx::query_as(concat!("SELECT ", columns!(), " FROM notes WHERE id = $1"))
            .bind(id)
            .fetch_optional(conn)
            .await?;
    Ok(row.map(Into::into))
}

/// Like [`find`], and locks the row until the transaction ends, so two
/// concurrent changes of one note do not overwrite each other.
pub async fn lock(conn: &mut PgConnection, id: Uuid) -> Result<Option<Note>, sqlx::Error> {
    let row: Option<NoteRow> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM notes WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(Into::into))
}

/// Saves title and body. The word count is reset until the job runs again.
pub async fn update(conn: &mut PgConnection, note: &Note) -> Result<Note, sqlx::Error> {
    let row: NoteRow = sqlx::query_as(concat!(
        "UPDATE notes SET title = $2, body = $3, word_count = NULL, updated_at = now()
         WHERE id = $1 RETURNING ",
        columns!()
    ))
    .bind(note.id)
    .bind(&note.title)
    .bind(&note.body)
    .fetch_one(conn)
    .await?;
    Ok(row.into())
}

pub async fn set_word_count(
    conn: &mut PgConnection,
    id: Uuid,
    word_count: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE notes SET word_count = $2 WHERE id = $1")
        .bind(id)
        .bind(word_count)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn delete(conn: &mut PgConnection, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM notes WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Notes of `owner_id`, newest first, older than `before` when given.
pub async fn list_before(
    conn: &mut PgConnection,
    owner_id: Uuid,
    before: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Note>, sqlx::Error> {
    let rows: Vec<NoteRow> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM notes
         WHERE owner_id = $1 AND ($2::uuid IS NULL OR id < $2)
         ORDER BY id DESC LIMIT $3"
    ))
    .bind(owner_id)
    .bind(before)
    .bind(limit)
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

/// One page of the notes of `owner_id`, newest first, and their total count.
pub async fn list_page(
    conn: &mut PgConnection,
    owner_id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(Vec<Note>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM notes WHERE owner_id = $1")
        .bind(owner_id)
        .fetch_one(&mut *conn)
        .await?;
    let rows: Vec<NoteRow> = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM notes WHERE owner_id = $1
         ORDER BY id DESC LIMIT $2 OFFSET $3"
    ))
    .bind(owner_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(conn)
    .await?;
    Ok((rows.into_iter().map(Into::into).collect(), total))
}
