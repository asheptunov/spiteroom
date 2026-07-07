-- Schema version 0: the original, pre-versioning catalog schema (as shipped
-- before `frame_index` / roll-file support, #24). `path` is UNIQUE (one asset
-- per file), and PRAGMA user_version is left unset (defaults to 0).
--
-- Frozen historical snapshot — see docs/CATALOG-COMPAT.md. Do not edit this
-- file to fix a bug; if the *current* schema needs a fix, change store.rs and
-- add a new schema_vN.sql instead, so this file keeps describing exactly what
-- a v0 build actually wrote to disk.

CREATE TABLE assets (
    id            INTEGER PRIMARY KEY,
    path          TEXT NOT NULL UNIQUE,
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
    missing       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_assets_hash     ON assets(content_hash);
CREATE INDEX idx_assets_captured ON assets(captured_at);
CREATE INDEX idx_assets_rating   ON assets(rating);

CREATE TABLE tags (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE asset_tags (
    asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    tag_id   INTEGER NOT NULL REFERENCES tags(id)   ON DELETE CASCADE,
    PRIMARY KEY (asset_id, tag_id)
);

-- Seed data: two assets (one rated + tagged + noted, one bare), one tag.
-- metadata_json omits `cpp` on purpose — it postdates v0, so this also
-- exercises the JSON-blob forward-compat path (`#[serde(default)]`) every
-- time the corpus test runs, not just the SQL schema migration.
INSERT INTO assets
    (id, path, filename, content_hash, file_size, imported_at, captured_at,
     metadata_json, develop_json, rating, notes)
VALUES
    (1, '/photos/a.arw', 'a.arw', 'hash1', 1000, '2026-06-13T09:00:00+00:00',
     '2026-06-13T08:05:25',
     '{"make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],"wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null}',
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}',
     3, 'keeper'),
    (2, '/photos/b.cr3', 'b.cr3', 'hash2', 1000, '2026-06-13T09:00:00+00:00',
     '2026-06-13T08:05:25',
     '{"make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,"aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25","orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB","bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],"wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null}',
     '{"version":1,"profile":"camera","white_balance":{"mode":"as_shot"},"exposure":0.0,"contrast":0.0,"highlights":0.0,"shadows":0.0,"whites":0.0,"blacks":0.0,"vibrance":0.0,"saturation":0.0,"dehaze":0.0,"sharpen":{"amount":40.0,"radius":1.0,"detail":25.0,"masking":0.0},"crop":null,"orientation":null}',
     0, NULL);

INSERT INTO tags (id, name) VALUES (1, 'trip');
INSERT INTO asset_tags (asset_id, tag_id) VALUES (1, 1);

PRAGMA user_version = 0;
