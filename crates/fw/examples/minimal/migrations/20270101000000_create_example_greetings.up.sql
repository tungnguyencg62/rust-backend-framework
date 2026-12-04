CREATE TABLE example_greetings (
    id         UUID PRIMARY KEY DEFAULT uuidv7(),
    text       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
