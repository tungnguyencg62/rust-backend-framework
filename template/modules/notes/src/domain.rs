//! The note and its rules. Plain Rust: no SQL, no HTTP, tested without a
//! database.

use std::fmt;

use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub title: String,
    pub body: String,
    /// `None` until the job `notes.count_words` has run after the last change.
    pub word_count: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Note {
    pub fn is_owned_by(&self, user_id: Uuid) -> bool {
        self.owner_id == user_id
    }

    /// Applies `changes`, with the same rules as a new note.
    pub fn apply(&mut self, changes: Changes) -> Result<(), RuleError> {
        if let Some(title) = changes.title {
            self.title = normalize_title(&title)?;
        }
        if let Some(body) = changes.body {
            self.body = body;
        }
        Ok(())
    }
}

/// Title and body of a new note, normalized.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub title: String,
    pub body: String,
}

impl Draft {
    pub fn new(title: &str, body: String) -> Result<Self, RuleError> {
        Ok(Self {
            title: normalize_title(title)?,
            body,
        })
    }
}

/// Fields to change; `None` keeps the current value.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub title: Option<String>,
    pub body: Option<String>,
}

/// A business rule was broken. Lengths are checked earlier, by the request
/// validation of the HTTP layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleError {
    BlankTitle,
}

impl RuleError {
    /// Field the error belongs to, for the `422` response.
    pub fn field(&self) -> &'static str {
        match self {
            RuleError::BlankTitle => "title",
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            RuleError::BlankTitle => "blank",
        }
    }
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuleError::BlankTitle => f.write_str("title must not be blank"),
        }
    }
}

impl std::error::Error for RuleError {}

/// Trims spaces around the title; a title of only spaces is refused.
fn normalize_title(title: &str) -> Result<String, RuleError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(RuleError::BlankTitle);
    }
    Ok(title.to_string())
}

/// Words of a body: runs of characters separated by white space.
pub fn count_words(body: &str) -> i32 {
    body.split_whitespace()
        .count()
        .try_into()
        .unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note() -> Note {
        Note {
            id: Uuid::now_v7(),
            owner_id: Uuid::now_v7(),
            title: "Title".into(),
            body: "one two".into(),
            word_count: Some(2),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn drafts_trim_the_title_and_refuse_blank_ones() {
        let draft = Draft::new("  Shopping  ", "milk".into()).unwrap();
        assert_eq!(draft.title, "Shopping");
        assert_eq!(
            Draft::new(" \t ", String::new()),
            Err(RuleError::BlankTitle)
        );
    }

    #[test]
    fn changes_follow_the_same_rules() {
        let mut n = note();
        n.apply(Changes {
            title: Some(" New ".into()),
            body: None,
        })
        .unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("New", "one two"));

        let before = n.clone();
        let blank = Changes {
            title: Some("  ".into()),
            body: Some("ignored".into()),
        };
        assert_eq!(n.apply(blank), Err(RuleError::BlankTitle));
        assert_eq!(n, before, "a refused change leaves the note as it was");
    }

    #[test]
    fn ownership() {
        let n = note();
        assert!(n.is_owned_by(n.owner_id));
        assert!(!n.is_owned_by(Uuid::now_v7()));
    }

    #[test]
    fn words() {
        assert_eq!(count_words(""), 0);
        assert_eq!(count_words("  one\ttwo\n three  "), 3);
        assert_eq!(count_words("xin chào thế giới"), 4);
    }
}
