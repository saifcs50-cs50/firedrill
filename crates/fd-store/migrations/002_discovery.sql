-- ─────────────────────────────────────────────────────────────────────────────
-- 002_discovery — Phase 1
--
-- Backup destinations, the coverage map, and exclusions.
-- ─────────────────────────────────────────────────────────────────────────────

-- A place backups are believed to live.
--
-- `confidence` is load-bearing: identifying an Arq or Carbon Copy Cloner
-- destination by its marker files is a guess, and a guess presented as a fact
-- is how someone ends up trusting a folder that is not a backup at all.
-- `detection_evidence` records exactly what matched, so the guess is auditable.
CREATE TABLE destinations (
    id                  INTEGER PRIMARY KEY,
    volume_id           INTEGER REFERENCES volumes (id) ON DELETE SET NULL,
    kind                TEXT NOT NULL CHECK (kind IN (
                            'time_machine','arq','ccc','superduper',
                            'icloud','dropbox','google_drive','onedrive',
                            'generic_folder')),
    root_path           TEXT NOT NULL,
    label               TEXT,
    detection_method    TEXT NOT NULL CHECK (detection_method IN (
                            'tmutil','marker_file','dir_signature','user_added')),
    detection_evidence  TEXT,                       -- JSON: what actually matched
    confidence          REAL NOT NULL CHECK (confidence >= 0.0 AND confidence <= 1.0),
    is_offsite          INTEGER NOT NULL DEFAULT 0 CHECK (is_offsite IN (0, 1)),
    enabled             INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    last_backup_utc     TEXT,
    first_seen_utc      TEXT NOT NULL,
    last_seen_utc       TEXT NOT NULL,
    UNIQUE (root_path, kind)
);

CREATE INDEX ix_destinations_volume ON destinations (volume_id, enabled);

-- One row per significant directory, per scan.
CREATE TABLE coverage_entries (
    id               INTEGER PRIMARY KEY,
    scan_id          INTEGER NOT NULL REFERENCES scans (id) ON DELETE CASCADE,
    path             TEXT NOT NULL,
    volume_id        INTEGER REFERENCES volumes (id) ON DELETE SET NULL,
    parent_id        INTEGER REFERENCES coverage_entries (id) ON DELETE SET NULL,
    depth            INTEGER NOT NULL,
    size_bytes       INTEGER NOT NULL DEFAULT 0,    -- recursive
    file_count       INTEGER NOT NULL DEFAULT 0,    -- recursive
    newest_mtime_utc TEXT,
    status           TEXT NOT NULL CHECK (status IN (
                         'covered','partial','uncovered','excluded','unknown')),
    covered_by       TEXT,                          -- JSON array of destination ids
    -- How many sampled files were found in a destination, out of how many were
    -- looked for. This is what turns "covered" from an assertion into evidence.
    sampled_found    INTEGER NOT NULL DEFAULT 0,
    sampled_total    INTEGER NOT NULL DEFAULT 0,
    excluded_by      TEXT CHECK (excluded_by IN ('time_machine','user','system')),
    note             TEXT,
    UNIQUE (scan_id, path)
);

-- The ranked "what is not backed up" view is a single index scan: biggest and
-- most recently touched uncovered directories first.
CREATE INDEX ix_coverage_rank
    ON coverage_entries (scan_id, status, size_bytes DESC, newest_mtime_utc DESC);
CREATE INDEX ix_coverage_parent ON coverage_entries (parent_id);

-- Paths that are deliberately not backed up. Time Machine's own exclusion list
-- is imported so FireDrill does not report the user's own decisions as gaps.
CREATE TABLE exclusions (
    id           INTEGER PRIMARY KEY,
    path         TEXT NOT NULL,
    source       TEXT NOT NULL CHECK (source IN ('time_machine','user','system')),
    note         TEXT,
    created_utc  TEXT NOT NULL,
    UNIQUE (path, source)
);

-- Caches, trash, and rebuildable state. Reporting these as coverage gaps would
-- bury the one finding that matters under a hundred that do not.
INSERT INTO exclusions (path, source, note, created_utc) VALUES
    ('~/Library/Caches',           'system', 'rebuildable cache data',        '1970-01-01T00:00:00Z'),
    ('~/.Trash',                   'system', 'already deleted',               '1970-01-01T00:00:00Z'),
    ('~/Library/Logs',             'system', 'regenerated automatically',     '1970-01-01T00:00:00Z'),
    ('~/Library/Application Support/com.firedrill.app', 'system', 'FireDrill''s own data', '1970-01-01T00:00:00Z'),
    ('/System',                    'system', 'restored by macOS reinstall',   '1970-01-01T00:00:00Z'),
    ('/private/var/vm',            'system', 'swap and sleep image',          '1970-01-01T00:00:00Z'),
    ('/Volumes',                   'system', 'mount points, not data',        '1970-01-01T00:00:00Z');
