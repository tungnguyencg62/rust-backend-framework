-- Set by the background job greetings.announce.
ALTER TABLE example_greetings ADD COLUMN announced_at TIMESTAMPTZ;
