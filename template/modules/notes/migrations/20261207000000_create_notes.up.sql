CREATE TABLE notes (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    -- GoTrue user id. No foreign key: users live in another database.
    owner_id   UUID NOT NULL,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL DEFAULT '',
    -- Filled shortly after each change by the job `notes.count_words`.
    word_count INTEGER,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Listing a user's notes, newest first (UUID v7 ids grow with time).
CREATE INDEX notes_owner_id_id_idx ON notes (owner_id, id DESC);
