//! [`PushMessage`]: what a module sends, checked against FCM's rules when it
//! is built, so mistakes fail in the request that makes them rather than in a
//! background job.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// FCM limit for a message to a token: keys and values of the notification
/// and data together.
pub const MAX_PAYLOAD_BYTES: usize = 4096;

/// Data keys the framework sets on every message.
pub const RESERVED_DATA_KEYS: &[&str] = &["id", "event", "ts"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MessageError {
    #[error("category must have the form '<module>.<task>': {0:?}")]
    Category(String),
    #[error("title must not be empty")]
    EmptyTitle,
    #[error("data key {0:?} is reserved or not allowed by FCM")]
    DataKey(String),
    #[error("message is {0} bytes; FCM accepts at most {MAX_PAYLOAD_BYTES}")]
    TooLarge(usize),
}

/// A notification shown by the phone's system, plus string data the app
/// uses to open the right screen.
///
/// ```
/// use fw_push::PushMessage;
///
/// let msg = PushMessage::new("notes.edited", "Ghi chú đã được sửa", "Quản trị viên vừa sửa ghi chú của bạn")
///     .unwrap()
///     .data("note_id", "0193...")
///     .unwrap();
/// assert_eq!(msg.category(), "notes.edited");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushMessage {
    category: String,
    title: String,
    body: String,
    data: BTreeMap<String, String>,
}

impl PushMessage {
    /// `category` is `<module>.<task>` (lowercase, digits, `_`). It becomes
    /// `data.event`; later versions will let users turn categories off.
    pub fn new(
        category: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Result<Self, MessageError> {
        let category = category.into();
        if !is_category(&category) {
            return Err(MessageError::Category(category));
        }
        let title = title.into();
        if title.trim().is_empty() {
            return Err(MessageError::EmptyTitle);
        }
        let message = Self {
            category,
            title,
            body: body.into(),
            data: BTreeMap::new(),
        };
        message.check_size()?;
        Ok(message)
    }

    /// Adds a data entry. FCM only carries strings: serialize other values.
    pub fn data(
        mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Self, MessageError> {
        let key = key.into();
        if !is_allowed_key(&key) {
            return Err(MessageError::DataKey(key));
        }
        self.data.insert(key, value.into());
        self.check_size()?;
        Ok(self)
    }

    pub fn category(&self) -> &str {
        &self.category
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn data_entries(&self) -> &BTreeMap<String, String> {
        &self.data
    }

    /// Size counted by FCM, with room for the keys the framework adds
    /// (`id` = UUID, `event`, `ts` = RFC 3339).
    fn check_size(&self) -> Result<(), MessageError> {
        let framework = "id".len() + 36 + "event".len() + self.category.len() + "ts".len() + 32;
        let size = self.title.len()
            + self.body.len()
            + self
                .data
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
            + framework;
        if size > MAX_PAYLOAD_BYTES {
            return Err(MessageError::TooLarge(size));
        }
        Ok(())
    }
}

fn is_segment(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

fn is_category(s: &str) -> bool {
    s.len() <= 100 && s.split('.').count() >= 2 && s.split('.').all(is_segment)
}

/// FCM refuses `from`, `message_type` and keys starting with `google` or
/// `gcm`; `collapse_key` is overwritten by FCM. The framework's own keys are
/// reserved too.
fn is_allowed_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    !key.is_empty()
        && !RESERVED_DATA_KEYS.contains(&key)
        && !matches!(
            lower.as_str(),
            "from" | "message_type" | "collapse_key" | "notification"
        )
        && !lower.starts_with("google")
        && !lower.starts_with("gcm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_messages() {
        let msg = PushMessage::new("notes.edited", "Title", "Body")
            .unwrap()
            .data("note_id", "1")
            .unwrap();
        assert_eq!(
            msg.data_entries().get("note_id").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn rejects_bad_categories_titles_and_keys() {
        assert!(matches!(
            PushMessage::new("notes", "t", "b"),
            Err(MessageError::Category(_))
        ));
        assert!(matches!(
            PushMessage::new("Notes.Edited", "t", "b"),
            Err(MessageError::Category(_))
        ));
        assert_eq!(
            PushMessage::new("a.b", "  ", "b"),
            Err(MessageError::EmptyTitle)
        );
        let msg = PushMessage::new("a.b", "t", "b").unwrap();
        for key in [
            "",
            "id",
            "event",
            "ts",
            "from",
            "message_type",
            "collapse_key",
            "google.x",
            "gcm_x",
            "GoogleX",
        ] {
            assert!(
                matches!(msg.clone().data(key, "v"), Err(MessageError::DataKey(_))),
                "{key}"
            );
        }
    }

    #[test]
    fn enforces_the_fcm_size_limit() {
        assert!(matches!(
            PushMessage::new("a.b", "t", "x".repeat(MAX_PAYLOAD_BYTES)),
            Err(MessageError::TooLarge(_))
        ));
        let msg = PushMessage::new("a.b", "t", "x".repeat(3000)).unwrap();
        assert!(matches!(
            msg.data("k", "y".repeat(1200)),
            Err(MessageError::TooLarge(_))
        ));
    }
}
