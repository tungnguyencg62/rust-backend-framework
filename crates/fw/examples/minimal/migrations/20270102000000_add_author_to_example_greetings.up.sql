-- GoTrue user id. No foreign key: users live in another database.
ALTER TABLE example_greetings ADD COLUMN author_id UUID;
