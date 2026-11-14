-- ─────────────────────────────────────────────────────────────────────────────
-- 001_core — Phase 0
--
-- Forward-only. Never edit a migration that has shipped; add the next number.
-- Connection-level pragmas (WAL, foreign_keys, busy_timeout) are set in db.rs,
-- not here, because rusqlite_migration runs this inside a transaction.
--
-- All timestamps are ISO-8601 UTC text ("2026-08-24T14:03:11Z"). SQLite has no
-- date type; storing a uniform, sortable, unambiguous string is worth more than
-- an integer epoch that every reader has to guess the unit of.
-- ─────────────────────────────────────────────────────────────────────────────

CREATE TABLE settings (
    key          TEXT PRIMARY KEY,
    value        TEXT NOT NULL,
    updated_utc  TEXT NOT NULL
);

-- Cached results of looking for ffmpeg, smartctl, qlmanage, tmutil.
-- Persisted so the UI can explain a disabled feature without re-probing, and
-- so a report can state which checks were even possible at the time it ran.
CREATE TABLE tool_probes (
    name             TEXT PRIMARY KEY,
    path             TEXT,
    version          TEXT,
    available        INTEGER NOT NULL CHECK (available IN (0, 1)),
    needs_elevation  INTEGER NOT NULL DEFAULT 0 CHECK (needs_elevation IN (0, 1)),
    capability       TEXT NOT NULL,
    install_hint     TEXT NOT NULL,
    probed_utc       TEXT NOT NULL
);

-- One row per volume ever seen. Rows are retained after unmount so history and
-- 3-2-1 reasoning survive a drive being unplugged.
CREATE TABLE volumes (
    id              INTEGER PRIMARY KEY,
    volume_uuid     TEXT UNIQUE,
    name            TEXT NOT NULL,
    mount_point     TEXT,                       -- NULL means currently unmounted
    device_node     TEXT,
    filesystem      TEXT,
    connection      TEXT NOT NULL DEFAULT 'unknown'
                    CHECK (connection IN ('internal','usb','thunderbolt','network','diskimage','unknown')),
    is_internal     INTEGER NOT NULL DEFAULT 0 CHECK (is_internal IN (0, 1)),
    is_network      INTEGER NOT NULL DEFAULT 0 CHECK (is_network IN (0, 1)),
    is_removable    INTEGER CHECK (is_removable IN (0, 1)),
    capacity_bytes  INTEGER,
    free_bytes      INTEGER,
    model           TEXT,
    serial          TEXT,
    -- Two volumes sharing a physical_disk are NOT two copies. This column is
    -- what lets the 3-2-1 audit refuse to count them twice.
    physical_disk   TEXT,
    first_seen_utc  TEXT NOT NULL,
    last_seen_utc   TEXT NOT NULL
);

CREATE INDEX ix_volumes_physical ON volumes (physical_disk);
CREATE INDEX ix_volumes_mount    ON volumes (mount_point);

-- Scans are long, so they are resumable. `cursor` holds the last path fully
-- processed; a resumed scan skips forward to it rather than starting over.
CREATE TABLE scans (
    id             INTEGER PRIMARY KEY,
    kind           TEXT NOT NULL CHECK (kind IN ('coverage','hash_index')),
    root_path      TEXT NOT NULL,
    volume_id      INTEGER REFERENCES volumes (id) ON DELETE SET NULL,
    status         TEXT NOT NULL
                   CHECK (status IN ('running','paused','completed','cancelled','failed')),
    cursor         TEXT,
    dirs_scanned   INTEGER NOT NULL DEFAULT 0,
    files_scanned  INTEGER NOT NULL DEFAULT 0,
    bytes_scanned  INTEGER NOT NULL DEFAULT 0,
    started_utc    TEXT NOT NULL,
    finished_utc   TEXT,
    error          TEXT
);

CREATE INDEX ix_scans_status ON scans (kind, status, started_utc DESC);

INSERT INTO settings (key, value, updated_utc) VALUES
    ('schema_generation',            '1',              '1970-01-01T00:00:00Z'),
    ('sandbox_cap_bytes',            '8589934592',     '1970-01-01T00:00:00Z'),
    ('free_space_floor_bytes',       '10737418240',    '1970-01-01T00:00:00Z'),
    ('read_only_guarantee_ack',      'enforced',       '1970-01-01T00:00:00Z');
