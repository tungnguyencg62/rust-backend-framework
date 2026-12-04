-- RBAC tables. Schema "fw" is created by the framework before migrations run.

-- Roles are identified by name, so the tables stay readable in Adminer.
CREATE TABLE fw.roles (
    name         TEXT PRIMARY KEY CHECK (name ~ '^[a-z][a-z0-9_-]{0,63}$'),
    description  TEXT NOT NULL DEFAULT '',
    -- A superuser role passes every permission check.
    is_superuser BOOLEAN NOT NULL DEFAULT false,
    -- System roles are created here and cannot be deleted.
    is_system    BOOLEAN NOT NULL DEFAULT false,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Written at startup from the permissions declared in code.
CREATE TABLE fw.permissions (
    code        TEXT PRIMARY KEY,
    description TEXT NOT NULL DEFAULT '',
    module      TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE fw.role_permissions (
    role_name       TEXT NOT NULL REFERENCES fw.roles (name) ON DELETE CASCADE,
    permission_code TEXT NOT NULL REFERENCES fw.permissions (code) ON DELETE CASCADE,
    PRIMARY KEY (role_name, permission_code)
);

-- user_id is a GoTrue user id. Users live in another database, so there is
-- no foreign key.
CREATE TABLE fw.user_roles (
    user_id    UUID NOT NULL,
    role_name  TEXT NOT NULL REFERENCES fw.roles (name) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, role_name)
);

CREATE INDEX user_roles_role_name_idx ON fw.user_roles (role_name);

INSERT INTO fw.roles (name, description, is_superuser, is_system) VALUES
    ('admin', 'Full access', true, true),
    ('member', 'Every signed-in user has this role implicitly', false, true);
