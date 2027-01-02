# Catalog compatibility policy

The catalog (`crates/rpe-catalog`, a SQLite file conventionally named
`catalog.rpedb`) is versioned, backed up, and integrity-checked so that an app
update never silently corrupts or loses a user's library. This doc is the
process to follow when the schema or its data changes, plus the mechanisms
that back it (#97).

## Schema versioning

- `PRAGMA user_version` (an integer SQLite stores in the file header) is the
  catalog's schema version, tracked in code as `SCHEMA_VERSION` in
  `crates/rpe-catalog/src/store.rs`.
- Opening a catalog older than `SCHEMA_VERSION` runs its migrations
  stepwise, oldest→newest (v0→v1→v2…), each in its own transaction, so any
  historical catalog upgrades through the whole chain in one open.
- Opening a catalog **newer** than `SCHEMA_VERSION` refuses outright
  (`CatalogError::SchemaTooNew`) rather than risk misreading data the running
  build doesn't understand. The error message points at the catalog's
  `backups/` directory as the recovery path (an older build can't safely
  downgrade a newer catalog in place).

### When a SQL schema change is needed

1. **Freeze the current schema** as `crates/rpe-catalog/tests/fixtures/schema_vN.sql`
   before changing it, where `N` is the *current* `SCHEMA_VERSION` — a plain
   SQL dump of `CREATE TABLE`/`CREATE INDEX` plus a couple of representative
   seed rows, ending in `PRAGMA user_version = N;`. SQL text, not a binary
   `.rpedb`, so the fixture is reviewable and diffable in the PR. See the
   existing `schema_v0.sql` / `schema_v1.sql` for the shape.
2. **Bump `SCHEMA_VERSION`** and write a `migrate_vN_to_vN+1` step in
   `migration.rs`, following the existing `migrate_v0_to_v1` (SQLite can't alter
   constraints in place, so a constraint change means rebuild-the-table:
   create the new shape, `INSERT ... SELECT` the old rows across preserving
   ids, drop the old table, rename).
3. **The fixture corpus test must pass for every historical fixture.**
   `crates/rpe-catalog/tests/schema_migration.rs`'s
   `all_historical_fixtures_upgrade_to_current_schema_intact` discovers every
   `tests/fixtures/schema_v*.sql` file from the directory itself (no separate
   list to update), opens each through `Catalog::open`, and asserts the same
   invariants (asset count, field values, tag links) survive regardless of
   starting version — this is the "regression test against older versions"
   the schema-versioning acceptance criteria require. Dropping in the new
   fixture file from step 1 is enough to enroll it.
4. **The premigration backup is automatic** — `init_schema` takes one before
   running any migration on a non-empty catalog (see below) — but a new hop
   should still be covered by a test asserting it happened, the same way
   `after_migrating_from_v0_the_schema_accepts_a_second_frame_of_the_same_path`
   in `schema_migration.rs` and the `backup_recovery.rs` tests do for v0→v1.

### JSON-blob fields (no version bump needed)

`assets.metadata_json`, `develop_versions.current_develop_json`, and
`develop_history.develop_json` are serde JSON blobs rather than column-per-field
SQL models, so most serialized field additions don't need a schema bump at all:

- New fields get `#[serde(default)]` (`crates/rpe-core/src/develop.rs`,
  `metadata.rs`), so an **older-schema catalog opened by a newer build**
  loads fine — the field is just absent and defaults.
- Never add `#[serde(deny_unknown_fields)]` to these types — that would make
  a **newer-schema catalog opened by an older build** (e.g. after a rollback)
  fail to parse rows instead of just ignoring fields it doesn't know yet.
- This is exercised on every corpus test run: the fixture files' seed data
  intentionally omits fields that postdate them (e.g. `cpp` on
  `ImageMetadata`), so a missing field silently defaulting is asserted, not
  assumed.

The [rendering process](../documentation/render-pipeline.md#rendering-process-compatibility)
has its own compatibility rule. An absent `process_version` means V1.
If an explicit value is unsupported, loading the edit fails and the catalog
rejects attempts to replace it through commit, history or snapshot restore.
The table schema remains at 8. A catalog containing V2 edits requires
reader format 9 because older format 8 builds could silently drop an
unfamiliar field when rewriting an edit. V2.2 edits require format 10
because 0.6.0 and 0.6.1 can't load them. With organization off, catalogs
with only V2.0 and V2.1 edits use format 9.

Enabling shoots or managed folders adds stable identities, shoot membership
and managed file locations in format 11 (`MAX_READABLE_SCHEMA`). The first
save or import backs up the catalog before upgrading it. The 0.7 trial also
used format 10 for organization. Opening trial catalogs preserves format 10
and their existing data. Explicitly enabling organization in a compatible
build takes the backed-up upgrade to 11. Subsequent edits preserve the higher
format.

The first save that needs a higher format takes a pre-migration backup of the on-disk catalog,
then advances `user_version` and the reader requirement in the same
transaction as the new edit. Failure leaves both the old version and
the old settings intact. Reverting an edit keeps the format because history,
copies or snapshots may still contain V2. Opening a V1 catalog alone
does not advance it. In-memory catalogs skip the file backup.
Only formats with deployed desktop and iPad readers can be activated in
ordinary builds. Record the shared write ceiling and first public desktop
reader in `compatibility.rs` when both platforms are ready. New readers can
ship before writes to the new format are enabled. Opening and importing into
an existing catalog preserve its format (except baseline historical SQL
migrations); imports into format 9 use V2.1.

For deliberate development and test work on unreleased formats, build with
`cargo run -p rpe-gui --features rpe-catalog/unreleased-catalog-testing`.
The feature is enabled automatically for catalog, desktop GUI and CLI tests,
and is inactive in official or iOS builds. Close older applications before
opting in, since the version check runs when a catalog opens.

### Working space on V2 Linear edits

The Develop JSON schema is separate from the SQLite catalog format and
the rendering process. Existing edits and ordinary V2 upgrades keep
`version: 1`. An absent `working_space` means linear sRGB. Selecting
ProPhoto RGB on a V2 Linear edit writes `version: 2` and
`working_space: "linear_prophoto"` to that version and its History entry.
Both schemas use the same V2 catalog compatibility check described above.
The first public reader of format 9 must support both settings schemas.

Use `DevelopSettings::set_working_space` to record the choice and settings
version together. Unknown spaces and incompatible ProPhoto edits fail
validation. Returning to sRGB, switching to another profile or resetting
the edit restores schema 1 and omits the field. Selecting Linear again
preserves the active choice. History and snapshots restore the saved pair.

To try this from the repository root, replace `photos.rpedb` and `42` with
your catalog and asset ID. The first command opts the edit into V2.

```sh
cargo run -p rpe-cli -- --catalog photos.rpedb develop set 42 --upgrade-v2 --profile linear --working-space prophoto
cargo run -p rpe-cli -- --catalog photos.rpedb develop show 42
cargo run -p rpe-cli -- --catalog photos.rpedb develop set 42 --working-space srgb
```

## Backups

Backups are plain SQLite files, taken via the [SQLite Online Backup
API](https://www.sqlite.org/backup.html) (`rusqlite::backup::Backup`) rather
than a raw file copy — safe against a live WAL-mode connection, and produces a
consistent single-file snapshot with no `-wal`/`-shm` sidecars. A user can
rename one over the catalog by hand as a last resort.

- **Location**: `backups/` next to the catalog file.
- **Naming**: `<stem>-<YYYYMMDD-HHMMSS>-<reason>.rpedb`, where `reason` is one
  of:
  - `premigration` — taken automatically, mandatory, right before any schema
    migration runs. If the backup fails, the open fails too (no migrating
    without a safety net). Never auto-pruned — one per version bump, tiny in
    count.
  - `scheduled` — taken automatically at open time when the newest scheduled
    backup is missing or more than a day old. Open-time, not exit-time
    (exit/crash hooks are unreliable). Best-effort: a failed scheduled backup
    doesn't block opening.
  - `manual` — taken on explicit user request (`rpe catalog backup`, GUI
    "Back Up Catalog Now").
- **Retention**: the newest 10 `scheduled` + `manual` backups combined are
  kept; older ones are pruned automatically. `premigration` backups are
  exempt.
- **Unfinished copies**: a backup is written as `.partial` and renamed when it
  is complete. Killing the app can leave a `.partial` file, which is removed
  when the catalog is opened a day or more later.
- **Speed**: the copy runs in one step, without pauses, because opening a
  catalog waits for it.

## Integrity checking

Two tiers, both returning a structured `IntegrityReport` (a list of
`Finding`s with severity, an optional asset id, and a message) rather than
bare pass/fail, so a caller can point at exactly which asset is affected:

- **Quick** (`Catalog::check_quick`) — `PRAGMA quick_check` +
  `PRAGMA foreign_key_check`. Runs on **every open**; milliseconds on a
  photo-catalog-sized DB. A failure here fails the open itself
  (`CatalogError::IntegrityFailed`) rather than handing back a catalog that
  looks open but is actually broken.
- **Deep** (`Catalog::check_deep`) — quick check's PRAGMAs plus
  `PRAGMA integrity_check` and app-level row validation (every metadata/current
  Develop/History JSON snapshot parses, every asset has one Primary version and
  a valid version sequence, `label` parses via `ColorLabel::parse`, and `rating`
  is in `0..=5`). On-demand only (`rpe catalog
  check --deep`, GUI "Check Catalog Integrity…") — too slow to run on every
  open at scale.

## Recovery

When a catalog fails to open, the recovery path is **restore from a backup**,
not attempted SQLite salvage (`rusqlite` doesn't expose `.recover`; out of
scope). The flow (`rpe_catalog::restore_backup`, `rpe catalog restore`, the
GUI recovery screen):

1. Move the existing file aside to `<stem>.corrupt-<ts>.<ext>` — **never
   deleted** — along with its `-wal`/`-shm` sidecars if present.
2. Copy the chosen backup (default: the newest) into place.
3. Reopen.

`rpe catalog restore` replaces an existing catalog without `--force` only if it
looks damaged (`rpe_catalog::restore_blocker`). It refuses, and leaves the
catalog in place, when the catalog:

- opens cleanly;
- was saved by a newer version (`CatalogError::SchemaTooNew`); or
- can't be opened for a reason other than damage, such as being locked by
  another program, a denied permission, a read or write error or a full disk.

With `--force`, the replaced file is kept under the `.corrupt-` name in all of
these cases. Close other programs that use the catalog first.

The recovery screen only restores after you confirm it, and for a catalog from a
newer version it offers to open a backup as a separate copy instead.

`restore_backup` is a free function, not a `Catalog` method: the catalog must
already be closed (every `Connection` dropped) before calling it, since it's
a plain file operation that doesn't coordinate with a live connection —
important on Windows, where an open handle blocks the rename/copy outright.

## Going back to an older version

An older Spiteroom can't open a catalog that a newer one has upgraded. Nothing
downgrades a catalog in place. Instead, open the backup taken just before the
upgrade:

1. Quit Spiteroom.
2. In the `backups` folder next to your catalog, find the file ending in
   `-premigration.rpedb` with the date you first opened the catalog in the newer
   version. The newest backup is usually one the newer version made, which the
   older one can't open.
3. Copy that file to a new, empty folder. Keep the upgraded catalog where it is.
4. Install the older version and open the copy with File > Open Catalog. From a
   terminal, the equivalent is
   `rpe --catalog NEW_FOLDER/catalog.rpedb catalog restore --from BACKUP`.

The copy holds your library as it was at the upgrade. Edits, ratings, tags,
collections and imports made afterwards are only in the upgraded catalog, and
need the newer version. Photo files are not part of a backup.

In 0.5.0 and 0.6.0, avoid `catalog restore` without a new `--catalog` path: it
replaces a catalog that the older version can't read, setting the newer one
aside under a `.corrupt-` name. Later versions refuse and require `--force`.

The first V2 edit moves a catalog to format 9, or to 10 for V2.2, and takes
another `premigration` backup. That backup needs a version that reads the format
the catalog had before.

`scripts/upgrade-rehearsal/` rehearses this against a 0.5.0 catalog.

## Unfinished renames

Renaming a photo moves files and then updates the catalog, and no transaction
covers both. Before the first move, `rpe_catalog::rename` writes a record to
`<catalog filename>.renames/<time>.json` beside the catalog. It holds the old and
new paths, the catalog rows and the identity of each file. The record is deleted
after the catalog commit.

Opening the catalog settles every remaining record. It moves the files that
still have to move and commits their paths, or moves everything back if another
file has taken a new name. If a drive is offline or a file cannot be moved either
way, the record stays, `OpenReport::renames` lists the files and the reason, and
the next open tries again. Rows always point at the file that was renamed, never
at another file that took its name. `rename::dismiss` drops a record on request.

The record is a file and not a table for these reasons:

- `SCHEMA_VERSION` is unchanged, so earlier builds that read format 8 can still
  open the catalog. They ignore the folder. The next build that knows about it
  finishes the work.
- Restoring a backup cannot bring back a finished rename or lose an unfinished
  one, since the record describes files on disk and not catalog contents.

Move or copy a catalog to another folder only after opening and closing it once,
because records are found by the catalog's filename. Records carry their own
`version`. A build that does not know the version reports the record and keeps it.

## Keybindings (a related, separately-handled case)

User keybindings (`crates/rpe-gui/src/keymap.rs`) aren't a SQLite catalog, but
follow the same "never silently lose user state" principle: `write_replaceable`
writes a `.bak` alongside the config on every save, and `load_report()` falls
back to it (then to defaults) with a user-visible warning if the primary file
fails to parse. It predates and doesn't share code with the catalog backup
system above — the two failure/recovery shapes (a growing SQLite file vs. a
small config file rewritten in full each save) are different enough that a
shared abstraction wouldn't simplify either.

**Known asymmetry, not yet addressed:** `Keymap::from_config` (`keymap.rs`)
rejects the *entire* file if any single line has a binding id the running
build doesn't recognize (`normalize_binding_id`, `keymap.rs:832`). A config
saved by a newer build can therefore fail outright on an older one after a
rollback — falling back to `.bak`/defaults and losing every customization,
not just the unrecognized one. Catalogs don't have this problem (JSON blobs
default unknown-absent fields per the policy above); keybindings could adopt
the same warn-and-skip-the-unknown-line shape, but that's a separate,
optional change to `keymap.rs`, not covered by this policy doc.
