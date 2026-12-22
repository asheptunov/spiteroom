-- Schema version 7: assets.hidden (#231). The format Spiteroom 0.5.0 writes.
-- Frozen historical snapshot; see docs/CATALOG-COMPAT.md.

CREATE TABLE imports (
    id INTEGER PRIMARY KEY,
    started_at TEXT NOT NULL,
    source TEXT
);
CREATE TABLE assets (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    frame_index INTEGER NOT NULL DEFAULT 0,
    filename TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    imported_at TEXT NOT NULL,
    captured_at TEXT,
    metadata_json TEXT NOT NULL,
    rating INTEGER NOT NULL DEFAULT 0,
    flag INTEGER NOT NULL DEFAULT 0,
    label TEXT NOT NULL DEFAULT 'none',
    notes TEXT,
    missing INTEGER NOT NULL DEFAULT 0,
    import_id INTEGER REFERENCES imports(id),
    roll_origin TEXT,
    hidden INTEGER NOT NULL DEFAULT 0,
    UNIQUE (path, frame_index)
);
CREATE INDEX idx_assets_hash ON assets(content_hash);
CREATE INDEX idx_assets_captured ON assets(captured_at);
CREATE INDEX idx_assets_rating ON assets(rating);
CREATE INDEX idx_assets_import ON assets(import_id);
CREATE INDEX idx_assets_roll_origin ON assets(roll_origin);
CREATE TABLE develop_versions (
    id INTEGER PRIMARY KEY,
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal > 0),
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    is_primary INTEGER NOT NULL CHECK (is_primary IN (0, 1)),
    current_develop_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (asset_id, id),
    UNIQUE (asset_id, ordinal),
    UNIQUE (asset_id, name_key)
);
CREATE UNIQUE INDEX idx_develop_versions_one_primary ON develop_versions(asset_id) WHERE is_primary = 1;
CREATE TABLE develop_version_sequences (
    asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    next_ordinal INTEGER NOT NULL CHECK (next_ordinal > 0)
);
CREATE TABLE develop_history (
    id INTEGER PRIMARY KEY,
    version_id INTEGER NOT NULL REFERENCES develop_versions(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    action_key TEXT NOT NULL,
    label TEXT NOT NULL,
    develop_json TEXT NOT NULL,
    source_history_id INTEGER REFERENCES develop_history(id) ON DELETE SET NULL
);
CREATE INDEX idx_develop_history_version_id_desc ON develop_history(version_id, id DESC);
CREATE TABLE develop_snapshots (
    id INTEGER PRIMARY KEY,
    version_id INTEGER NOT NULL REFERENCES develop_versions(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    created_at TEXT NOT NULL,
    develop_json TEXT NOT NULL,
    source_history_id INTEGER REFERENCES develop_history(id) ON DELETE SET NULL,
    UNIQUE (version_id, name_key)
);
CREATE INDEX idx_develop_snapshots_version_id_desc ON develop_snapshots(version_id, id DESC);
CREATE TABLE asset_active_versions (
    asset_id INTEGER PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    version_id INTEGER NOT NULL UNIQUE,
    FOREIGN KEY (asset_id, version_id) REFERENCES develop_versions(asset_id, id)
);
CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE asset_tags (
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (asset_id, tag_id)
);

INSERT INTO assets
    (id, path, frame_index, filename, content_hash, file_size, imported_at,
     captured_at, metadata_json, rating, notes)
VALUES
    (1, '/photos/a.arw', 0, 'a.arw', 'hash1', 1000, '2026-06-13T09:00:00+00:00',
     '2026-06-13T08:05:25',
     '{"make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],"wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null}',
     3, 'keeper'),
    (2, '/photos/b.cr3', 0, 'b.cr3', 'hash2', 1000, '2026-06-13T09:00:00+00:00',
     '2026-06-13T08:05:25',
     '{"make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],"wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null}',
     0, NULL);
INSERT INTO develop_versions
    (id, asset_id, ordinal, name, name_key, is_primary, current_develop_json, created_at)
VALUES
    (1, 1, 1, 'Primary', 'primary', 1,
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}',
     '2026-06-13T09:01:00.000Z'),
    (2, 2, 1, 'Primary', 'primary', 1,
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}',
     '2026-06-13T09:01:00.000Z');
INSERT INTO develop_version_sequences (asset_id, next_ordinal) VALUES (1, 2), (2, 2);
INSERT INTO develop_history
    (id, version_id, created_at, action_key, label, develop_json)
VALUES
    (1, 1, '2026-06-13T09:01:00.000Z', 'history_enabled', 'State before History was enabled',
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}'),
    (2, 2, '2026-06-13T09:01:00.000Z', 'history_enabled', 'State before History was enabled',
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}');
INSERT INTO asset_active_versions (asset_id, version_id) VALUES (1, 1), (2, 2);
INSERT INTO tags (id, name) VALUES (1, 'trip');
INSERT INTO asset_tags (asset_id, tag_id) VALUES (1, 1);
PRAGMA user_version = 7;
