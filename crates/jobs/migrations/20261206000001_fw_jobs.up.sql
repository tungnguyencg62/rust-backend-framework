-- Background jobs. Schema "fw" is created by the framework before migrations run.

CREATE TABLE fw.jobs (
    -- BIGINT rather than UUID: high-churn table, smaller indexes, short ids for the CLI.
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- Present for future multi-queue support; only 'default' is used for now.
    queue        TEXT NOT NULL DEFAULT 'default',
    name         TEXT NOT NULL,
    payload      JSONB NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending'
                 CHECK (status IN ('pending', 'running', 'done', 'dead', 'cancelled')),
    -- Lower runs first.
    priority     SMALLINT NOT NULL DEFAULT 0,
    attempts     INT NOT NULL DEFAULT 0,
    max_attempts INT NOT NULL CHECK (max_attempts >= 1),
    run_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    locked_until TIMESTAMPTZ,
    locked_by    TEXT,
    last_error   TEXT,
    unique_key   TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    started_at   TIMESTAMPTZ,
    finished_at  TIMESTAMPTZ
);

-- Claiming: pending jobs in priority order.
CREATE INDEX jobs_ready_idx ON fw.jobs (queue, priority, run_at, id)
    WHERE status = 'pending';

-- Finding running jobs whose worker died.
CREATE INDEX jobs_running_idx ON fw.jobs (locked_until)
    WHERE status = 'running';

-- unique_key only deduplicates jobs that are still waiting or running.
CREATE UNIQUE INDEX jobs_unique_active_idx ON fw.jobs (name, unique_key)
    WHERE unique_key IS NOT NULL AND status IN ('pending', 'running');

-- Cleanup and purge of finished jobs.
CREATE INDEX jobs_finished_idx ON fw.jobs (status, finished_at)
    WHERE status IN ('done', 'dead', 'cancelled');

-- Last tick that created a job, per schedule: guarantees one job per tick
-- across instances.
CREATE TABLE fw.cron_state (
    name      TEXT PRIMARY KEY,
    last_tick TIMESTAMPTZ NOT NULL
);
