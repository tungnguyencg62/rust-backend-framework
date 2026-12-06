//! Background jobs of the module.

use fw::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::application::NoteService;

/// Counts the words of a note after it was created or changed, then tells
/// the subscribers of `notes:<id>`. Enqueued in the transaction of the change.
#[derive(Serialize, Deserialize)]
pub struct CountWords {
    pub note_id: Uuid,
}

impl Job for CountWords {
    const NAME: &'static str = "notes.count_words";
    type State = NoteService;

    async fn run(self, service: &NoteService, _ctx: &JobContext) -> Result<(), JobError> {
        // Any error is retried with backoff (database briefly unavailable...).
        service.count_words(self.note_id).await?;
        tracing::debug!(note_id = %self.note_id, "note words counted");
        Ok(())
    }
}
