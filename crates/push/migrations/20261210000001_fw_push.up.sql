-- Devices that receive push notifications. user_id and session_id are GoTrue
-- ids: users live in another database, so there is no foreign key.
CREATE TABLE fw.push_devices (
    -- FCM registration token. A token belongs to one device, hence to at
    -- most one user at a time.
    token        TEXT PRIMARY KEY CHECK (length(token) BETWEEN 1 AND 4096),
    user_id      UUID NOT NULL,
    -- Session that registered the device: logout removes it.
    session_id   UUID NOT NULL,
    platform     TEXT NOT NULL CHECK (platform IN ('android', 'ios')),
    locale       TEXT,
    app_version  TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX push_devices_user_id_idx ON fw.push_devices (user_id, last_seen_at);
CREATE INDEX push_devices_session_id_idx ON fw.push_devices (session_id);
CREATE INDEX push_devices_last_seen_at_idx ON fw.push_devices (last_seen_at);
