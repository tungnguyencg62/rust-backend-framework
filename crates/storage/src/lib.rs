//! File storage (placeholder).
//!
//! Only the [`Storage`] trait and its types live here for now. There is no
//! real implementation, configuration, route or table yet (see
//! `docs/design.md`, section 10). `fw-testing` has an in-memory
//! implementation for tests.
//!
//! ```
//! use fw_storage::ObjectKey;
//!
//! let key = ObjectKey::new("notes/0193a1b2/report.pdf").unwrap();
//! assert_eq!(key.as_str(), "notes/0193a1b2/report.pdf");
//! assert!(ObjectKey::new("../etc/passwd").is_err());
//! ```

use std::fmt;

use async_trait::async_trait;
pub use bytes::Bytes;
use fw_kernel::AppError;

/// Maximum length of an [`ObjectKey`], in bytes.
pub const MAX_KEY_LEN: usize = 1024;

/// Where objects are stored (S3, local disk...). Use it as
/// `Arc<dyn Storage>`.
///
/// New methods (streaming upload, presigned URLs) will come with default
/// implementations, so existing implementations keep compiling.
#[async_trait]
pub trait Storage: Send + Sync + 'static {
    /// Stores `data` under `key`, replacing any existing object.
    async fn put(
        &self,
        key: &ObjectKey,
        data: Bytes,
        content_type: &str,
    ) -> Result<(), StorageError>;

    /// `None` when there is no object under `key`.
    async fn get(&self, key: &ObjectKey) -> Result<Option<Object>, StorageError>;

    /// Removes the object. Succeeds when there is none.
    async fn delete(&self, key: &ObjectKey) -> Result<(), StorageError>;
}

/// A stored object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub data: Bytes,
    pub content_type: String,
}

/// Validated object key: segments separated by `/`, each made of
/// `A-Z a-z 0-9 - _ .`, none empty, `.` or `..`. Safe to map onto a file path.
/// User-supplied file names must be normalized by the module first.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectKey(String);

impl ObjectKey {
    pub fn new(key: impl Into<String>) -> Result<Self, InvalidKey> {
        let key = key.into();
        if key.is_empty() || key.len() > MAX_KEY_LEN {
            return Err(InvalidKey::Length);
        }
        for segment in key.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(InvalidKey::Segment);
            }
            if !segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(InvalidKey::Character);
            }
        }
        Ok(Self(key))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ObjectKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ObjectKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidKey {
    #[error("object key must be 1 to {MAX_KEY_LEN} bytes")]
    Length,
    #[error("object key has an empty, '.' or '..' segment")]
    Segment,
    #[error("object key segments may only contain A-Z a-z 0-9 - _ .")]
    Character,
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error(transparent)]
    InvalidKey(#[from] InvalidKey),
    /// The storage service failed or could not be reached.
    #[error("storage backend error")]
    Backend(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl StorageError {
    pub fn backend(err: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Backend(err.into())
    }
}

/// Invalid keys are programming errors (the module builds them): 500.
/// Backend failures: 503.
impl From<StorageError> for AppError {
    fn from(err: StorageError) -> Self {
        match err {
            StorageError::Backend(_) => AppError::service_unavailable(err),
            StorageError::InvalidKey(_) => AppError::internal(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_path_like_keys() {
        for key in ["a", "notes/01/report.pdf", "x/y/z_1-2.tar.gz", ".hidden"] {
            assert_eq!(ObjectKey::new(key).unwrap().as_str(), key);
        }
    }

    #[test]
    fn rejects_unsafe_keys() {
        use InvalidKey::*;
        let cases = [
            ("", Length),
            ("/abs", Segment),
            ("a/", Segment),
            ("a//b", Segment),
            ("a/../b", Segment),
            ("./a", Segment),
            ("a b", Character),
            ("a\\b", Character),
            ("ảnh.png", Character),
        ];
        for (key, expected) in cases {
            assert_eq!(ObjectKey::new(key), Err(expected), "{key:?}");
        }
        assert_eq!(ObjectKey::new("a".repeat(MAX_KEY_LEN + 1)), Err(Length));
        assert!(ObjectKey::new("a".repeat(MAX_KEY_LEN)).is_ok());
    }
}
