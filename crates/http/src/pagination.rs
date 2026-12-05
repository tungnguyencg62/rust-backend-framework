//! Cursor and offset pagination.
//!
//! **Cursor** (feeds, history; fast and stable while rows are added):
//!
//! ```ignore
//! // GET /v1/posts?limit=20&cursor=...
//! async fn list(Query(p): Query<CursorParams>, /* ... */) -> AppResult<Json<CursorPage<Post>>> {
//!     let after: Option<Uuid> = p.decode()?;      // 400 if the cursor is not ours
//!     let rows: Vec<Post> = sqlx::query_as(
//!         "SELECT ... FROM posts WHERE ($1::uuid IS NULL OR id < $1)
//!          ORDER BY id DESC LIMIT $2")
//!         .bind(after).bind(p.fetch_limit())
//!         .fetch_all(&db).await?;
//!     Ok(Json(CursorPage::new(rows, &p, |post| post.id)))
//! }
//! // → { "items": [...], "next_cursor": "..." }   next_cursor is null on the last page
//! ```
//!
//! UUID v7 ids grow with time, so `ORDER BY id DESC` with the id as cursor
//! gives newest first without a separate timestamp column. Any `Serialize`
//! value works as a cursor, e.g. `(created_at, id)`.
//!
//! **Offset** (admin tables with page numbers; slow for large offsets):
//!
//! ```ignore
//! // GET /v1/posts?page=2&per_page=20
//! async fn list(Query(p): Query<OffsetParams>, /* ... */) -> AppResult<Json<OffsetPage<Post>>> {
//!     let total: i64 = sqlx::query_scalar("SELECT count(*) FROM posts").fetch_one(&db).await?;
//!     let rows = sqlx::query_as("SELECT ... ORDER BY id DESC LIMIT $1 OFFSET $2")
//!         .bind(p.limit()).bind(p.offset())
//!         .fetch_all(&db).await?;
//!     Ok(Json(OffsetPage::new(rows, &p, total)))
//! }
//! // → { "items": [...], "page": 2, "per_page": 20, "total": 153 }
//! ```
//!
//! `limit` and `per_page` default to 20 and are clamped to 1..=100.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use fw_kernel::AppError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const DEFAULT_LIMIT: u32 = 20;
pub const MAX_LIMIT: u32 = 100;

fn clamp_limit(value: Option<u32>) -> u32 {
    value.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

/// Query parameters `limit` and `cursor`.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct CursorParams {
    /// 1 to 100, default 20.
    pub limit: Option<u32>,
    /// `next_cursor` of the previous page. Omit for the first page.
    pub cursor: Option<String>,
}

impl CursorParams {
    pub fn limit(&self) -> i64 {
        i64::from(clamp_limit(self.limit))
    }

    /// One more row than [`limit`](Self::limit), so [`CursorPage::new`] can
    /// tell whether another page exists.
    pub fn fetch_limit(&self) -> i64 {
        self.limit() + 1
    }

    /// The position encoded in `cursor`, `None` for the first page.
    /// A cursor that was not produced by [`encode_cursor`] answers 400.
    pub fn decode<C: DeserializeOwned>(&self) -> Result<Option<C>, AppError> {
        match self.cursor.as_deref() {
            None | Some("") => Ok(None),
            Some(raw) => decode_cursor(raw).map(Some),
        }
    }
}

/// A page of a cursor-paginated list.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    /// Pass as `cursor` to get the next page; `null` on the last page.
    pub next_cursor: Option<String>,
}

impl<T> CursorPage<T> {
    /// `rows` must have been fetched with [`CursorParams::fetch_limit`].
    /// `cursor_of` returns the position of a row, used for the last row kept.
    pub fn new<C: Serialize>(
        mut rows: Vec<T>,
        params: &CursorParams,
        cursor_of: impl Fn(&T) -> C,
    ) -> Self {
        let limit = params.limit() as usize;
        let next_cursor = if rows.len() > limit {
            rows.truncate(limit);
            rows.last().map(|row| encode_cursor(&cursor_of(row)))
        } else {
            None
        };
        Self {
            items: rows,
            next_cursor,
        }
    }

    pub fn map<U>(self, f: impl FnMut(T) -> U) -> CursorPage<U> {
        CursorPage {
            items: self.items.into_iter().map(f).collect(),
            next_cursor: self.next_cursor,
        }
    }
}

/// Opaque cursor: URL-safe base64 of the JSON of `position`.
pub fn encode_cursor<C: Serialize>(position: &C) -> String {
    // Serializing plain data (ids, timestamps, tuples) cannot fail.
    let json = serde_json::to_vec(position).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(json)
}

pub fn decode_cursor<C: DeserializeOwned>(raw: &str) -> Result<C, AppError> {
    let invalid = || AppError::bad_request("invalid cursor");
    let bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| invalid())?;
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

/// Query parameters `page` (from 1) and `per_page`.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::IntoParams))]
#[cfg_attr(feature = "openapi", into_params(parameter_in = Query))]
pub struct OffsetParams {
    /// From 1, default 1.
    pub page: Option<u32>,
    /// 1 to 100, default 20.
    pub per_page: Option<u32>,
}

impl OffsetParams {
    pub fn page(&self) -> u32 {
        self.page.unwrap_or(1).max(1)
    }

    pub fn per_page(&self) -> u32 {
        clamp_limit(self.per_page)
    }

    /// Value for `LIMIT`.
    pub fn limit(&self) -> i64 {
        i64::from(self.per_page())
    }

    /// Value for `OFFSET`.
    pub fn offset(&self) -> i64 {
        i64::from(self.page() - 1) * self.limit()
    }
}

/// A page of an offset-paginated list.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OffsetPage<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub per_page: u32,
    /// Number of rows across all pages.
    pub total: i64,
}

impl<T> OffsetPage<T> {
    pub fn new(items: Vec<T>, params: &OffsetParams, total: i64) -> Self {
        Self {
            items,
            page: params.page(),
            per_page: params.per_page(),
            total,
        }
    }

    pub fn map<U>(self, f: impl FnMut(T) -> U) -> OffsetPage<U> {
        OffsetPage {
            items: self.items.into_iter().map(f).collect(),
            page: self.page,
            per_page: self.per_page,
            total: self.total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(limit: Option<u32>, cursor: Option<&str>) -> CursorParams {
        CursorParams {
            limit,
            cursor: cursor.map(str::to_owned),
        }
    }

    #[test]
    fn limits_are_clamped() {
        assert_eq!(cursor(None, None).limit(), 20);
        assert_eq!(cursor(Some(0), None).limit(), 1);
        assert_eq!(cursor(Some(1000), None).fetch_limit(), 101);
        let p = OffsetParams {
            page: Some(0),
            per_page: Some(500),
        };
        assert_eq!((p.page(), p.limit(), p.offset()), (1, 100, 0));
        let p = OffsetParams {
            page: Some(3),
            per_page: Some(10),
        };
        assert_eq!(p.offset(), 20);
    }

    #[test]
    fn cursor_page_detects_next_page() {
        let params = cursor(Some(2), None);
        let page = CursorPage::new(vec![5, 4, 3], &params, |n| *n);
        assert_eq!(page.items, vec![5, 4]);
        let next: Option<i32> = cursor(None, page.next_cursor.as_deref()).decode().unwrap();
        assert_eq!(next, Some(4));

        let last = CursorPage::new(vec![2, 1], &params, |n| *n);
        assert_eq!((last.items.len(), last.next_cursor), (2, None));
    }

    #[test]
    fn invalid_cursor_is_rejected() {
        assert!(cursor(None, Some("!!!")).decode::<i32>().is_err());
        let wrong_type = encode_cursor(&"text");
        assert!(cursor(None, Some(&wrong_type)).decode::<i32>().is_err());
        assert_eq!(cursor(None, Some("")).decode::<i32>().unwrap(), None);
    }
}
