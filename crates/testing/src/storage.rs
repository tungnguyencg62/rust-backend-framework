use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use fw_storage::{Bytes, Object, ObjectKey, Storage, StorageError};

/// [`Storage`] kept in memory, for tests. Clones share the same objects.
///
/// ```
/// use std::sync::Arc;
/// use fw_storage::Storage;
/// use fw_testing::MemoryStorage;
///
/// let memory = MemoryStorage::new();
/// let storage: Arc<dyn Storage> = Arc::new(memory.clone());
/// // ... run the code under test with `storage`, then inspect `memory.keys()`.
/// ```
#[derive(Debug, Clone, Default)]
pub struct MemoryStorage {
    objects: Arc<Mutex<BTreeMap<ObjectKey, Object>>>,
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stored keys, sorted.
    pub fn keys(&self) -> Vec<String> {
        self.lock().keys().map(|k| k.to_string()).collect()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<ObjectKey, Object>> {
        // A test that panicked while holding the lock must not hide the
        // objects from the assertions that follow.
        self.objects.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[async_trait]
impl Storage for MemoryStorage {
    async fn put(
        &self,
        key: &ObjectKey,
        data: Bytes,
        content_type: &str,
    ) -> Result<(), StorageError> {
        let object = Object {
            data,
            content_type: content_type.to_string(),
        };
        self.lock().insert(key.clone(), object);
        Ok(())
    }

    async fn get(&self, key: &ObjectKey) -> Result<Option<Object>, StorageError> {
        Ok(self.lock().get(key).cloned())
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), StorageError> {
        self.lock().remove(key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn put_get_delete() {
        let memory = MemoryStorage::new();
        let storage: Arc<dyn Storage> = Arc::new(memory.clone());
        let key = ObjectKey::new("notes/1/a.txt").unwrap();

        assert_eq!(storage.get(&key).await.unwrap(), None);
        storage
            .put(&key, Bytes::from_static(b"hello"), "text/plain")
            .await
            .unwrap();
        let object = storage.get(&key).await.unwrap().unwrap();
        assert_eq!(object.data, Bytes::from_static(b"hello"));
        assert_eq!(object.content_type, "text/plain");
        assert_eq!(memory.keys(), ["notes/1/a.txt"]);

        // Replaces.
        storage
            .put(&key, Bytes::from_static(b"bye"), "text/plain")
            .await
            .unwrap();
        assert_eq!(memory.len(), 1);
        assert_eq!(storage.get(&key).await.unwrap().unwrap().data, "bye");

        storage.delete(&key).await.unwrap();
        storage.delete(&key).await.unwrap(); // absent: still Ok
        assert!(memory.is_empty());
    }
}
