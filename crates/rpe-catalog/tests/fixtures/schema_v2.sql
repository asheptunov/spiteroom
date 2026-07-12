-- Schema version 2: adds the `imports` table and a nullable `assets.import_id`
-- FK, so each import run can be recorded as an event and its assets grouped
-- by it. Pre-existing assets (and this fixture's seed rows) have
-- `import_id = NULL`, i.e. "(untracked)".
--
-- Frozen historical snapshot — see docs/CATALOG-COMPAT.md. Do not edit this
-- file to fix a bug; if the *current* schema needs a fix, change store.rs and
-- add a new schema_vN.sql instead, so this file keeps describing exactly what
-- a v2 build actually wrote to disk.

CREATE TABLE imports (
    id         INTEGER PRIMARY KEY,
    started_at TEXT NOT NULL,
    source     TEXT
);

CREATE TABLE assets (
    id            INTEGER PRIMARY KEY,
    path          TEXT NOT NULL,
    frame_index   INTEGER NOT NULL DEFAULT 0,
    filename      TEXT NOT NULL,
    content_hash  TEXT NOT NULL,
    file_size     INTEGER NOT NULL,
    imported_at   TEXT NOT NULL,
    captured_at   TEXT,
    metadata_json TEXT NOT NULL,
    develop_json  TEXT NOT NULL,
    rating        INTEGER NOT NULL DEFAULT 0,
    flag          INTEGER NOT NULL DEFAULT 0,
    label         TEXT NOT NULL DEFAULT 'none',
    notes         TEXT,
    missing       INTEGER NOT NULL DEFAULT 0,
    import_id     INTEGER REFERENCES imports(id),
    UNIQUE (path, frame_index)
);
CREATE INDEX idx_assets_hash     ON assets(content_hash);
CREATE INDEX idx_assets_captured ON assets(captured_at);
CREATE INDEX idx_assets_rating   ON assets(rating);
CREATE INDEX idx_assets_import   ON assets(import_id);

CREATE TABLE tags (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE asset_tags (
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    tag_id   INTEGER NOT NULL REFERENCES tags(id)   ON DELETE CASCADE,
    PRIMARY KEY (asset_id, tag_id)
);

-- Same seed data as schema_v0.sql / schema_v1.sql (import_id NULL — these
-- assets predate import tracking), so the corpus test's invariant asserts are
-- identical regardless of which fixture produced them.
INSERT INTO assets
    (id, path, frame_index, filename, content_hash, file_size, imported_at,
     captured_at, metadata_json, develop_json, rating, notes)
VALUES
    (1, '/photos/a.arw', 0, 'a.arw', 'hash1', 1000, '2026-06-13T09:00:00+00:00',
     '2026-06-13T08:05:25',
     '{"make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],"wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null}',
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}',
     3, 'keeper'),
    (2, '/photos/b.cr3', 0, 'b.cr3', 'hash2', 1000, '2026-06-13T09:00:00+00:00',
     '2026-06-13T08:05:25',
     '{"make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],"wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null}',
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}',
     0, NULL);

INSERT INTO tags (id, name) VALUES (1, 'trip');
INSERT INTO asset_tags (asset_id, tag_id) VALUES (1, 1);

PRAGMA user_version = 2;
