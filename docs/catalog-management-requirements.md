# Catalog selection and management requirements

Status: requirements for implementation; no application behavior is changed by
this document. Date: 2026-10-08. Audience: Spiteroom product, engineering, and QA.

## Purpose and current behavior

Users must be able to identify the catalog they are editing, open a different
catalog, and recover its backups without using a command line. A catalog is a
SQLite `.rpedb` database containing photo references, organization, and edits.
Original photo files remain separate from the database.

Today, the GUI opens or creates a catalog implicitly at startup. Its default is
`%LOCALAPPDATA%/Spiteroom/catalog.rpedb` on Windows and
`~/Library/Application Support/Spiteroom/catalog.rpedb` on macOS. A positional
command-line path overrides that default. The normal window does not identify
the catalog or provide New, Open, or Recent commands. The File menu offers
manual backup and integrity checking; startup recovery offers backup restoration
when opening fails. The CLI already offers catalog inspection and maintenance.

These behaviors are implemented in `crates/rpe-gui/src/lib.rs`,
`app_paths.rs`, and `ui_library.rs`, and `crates/rpe-catalog/src/store.rs` and
`backup.rs`. Paths without a crate prefix in this paragraph are relative to
`crates/rpe-gui/src/`. Existing compatibility and backup rules are described in
[CATALOG-COMPAT.md](CATALOG-COMPAT.md).

## Required user experience

### R1. Identify the active catalog

The window title must read `<catalog name> — Spiteroom`. Use the database filename
without `.rpedb` as its display name; a separate rename feature is not required.
File → Catalog Settings… must show the name, full absolute database path, photo
count, and backup information. Provide Copy Path and Show in Folder actions.
Photo count means currently visible catalog photos, excluding entries removed
from the Library. Library folder labels continue to represent original photo
locations, not the location of the catalog database.

### R2. Create and open catalogs

| File command | Required behavior |
| --- | --- |
| New Catalog… | Choose a filename and location, create an empty `.rpedb` database, and open it. Never overwrite an existing file. |
| Open Catalog… | Choose an existing `.rpedb` database and open it in the current window. A missing path is an error, not permission to create a database. |
| Open Recent | Show recent successfully opened catalogs, their paths, and an indicator for the current catalog. Identical names must remain distinguishable. |
| Catalog Settings… | Inspect and maintain the active catalog as specified in R1 and R5. |

Canceling any picker must leave the current catalog unchanged. Opening the
already active catalog is a no-op. Failed opens must not become recent entries
or replace the last successfully opened catalog preference.

### R3. Choose a catalog at startup

With no explicit command-line path, reopen the last successfully opened catalog.
When that preference does not yet exist, first try the existing default catalog,
including the application's existing legacy-directory migration. This preserves
libraries created by older releases. Only when neither a remembered catalog nor
an existing default catalog exists may ordinary first launch create the default.
Show a brief creation message with an action opening Catalog Settings.

A remembered catalog that is missing or inaccessible must produce a recovery
screen with its path and an understandable error. Offer Retry, Locate Catalog…,
Open Another…, and New Catalog…. Locate lets the user choose the existing
database at its new location; it does not move files. Never silently create an
empty replacement. An existing default that fails to open also goes to recovery.
Corrupt or newer-schema databases retain the applicable compatibility errors and
backup recovery choices; Open Another and New remain available.

An explicit positional command-line path takes precedence over remembered state.
For compatibility, this explicit launch mode retains its current create-if-missing
behavior. A successful explicit open becomes the remembered catalog. This
exception must not apply to GUI Open, Recent, Locate, or remembered startup paths.

### R4. Switch safely in one window

Switching must persist settled edits and the current catalog's Library selection
and filters before releasing it. For an unsettled modal edit, require the user to
apply it, discard it, or cancel switching; no implicit discard is allowed.
If saving fails, keep the current catalog open and report the failure.

Validate and successfully open the destination before abandoning the current
catalog. Validation includes the existing schema and integrity checks and any
required migration safeguards. A failed destination open must leave the current
catalog usable. On success, replace all catalog-bound views, selections, undo
state, and background result destinations; late results from the old catalog
must never affect the new one. Restore the destination's saved Library selection
and filters when available; ignore selections referring to unavailable entries.

An active import or export must block switching with an explanation. Users may
remain in the current catalog, wait for completion and retry, or cancel the job
where that job already supports cancellation. Cancellation must finish safely
before switching. Other catalog-writing operations must also finish before the
catalog is released. App-wide appearance and input preferences remain shared.

### R5. Inspect backups and restore deliberately

Keep File → Back Up Catalog Now as a quick action. Move Check Catalog Integrity…
into Catalog Settings. Its existing findings remain available to the user.

Catalog Settings must contain a Backups section with the last successful backup
time, full backup directory path, Show in Folder, Back Up Now, and a newest-first
list of backups belonging to this catalog. Show each backup's date and reason.
Show an explicit empty state and actionable errors when backup creation or
listing fails. State: “Catalog backups contain organization and edits, not your
original photo files.” Retain current automatic backup timing and retention.

Restore… acts on a selected backup. Before replacement, identify the destination
catalog and selected backup date, explain that catalog changes since that backup
will be replaced, and require confirmation. Cancel leaves the catalog untouched.
Use the same busy-operation and pending-edit rules as switching. Validate the
backup and preserve the current database before replacing it. A healthy open
catalog needs a consistent safety snapshot; an unreadable catalog must be
preserved using the existing recovery mechanism. If preservation fails, abort.

Close database handles before replacement and retain the preserved database
until the restored catalog has reopened successfully. If replacement or reopen
fails, recover the previous usable state where possible; otherwise present a
recovery screen identifying the preserved file and next actions. Never present
an empty catalog as a successful restore. Backups belonging to other catalogs
in the same directory must neither appear here nor be pruned by this catalog's
maintenance operations. Catalog identity for backup ownership must remain safe
when multiple database files share a parent directory.

## Scope and implementation constraints

This first version uses one catalog per window and switches within that window.
Catalog merging, moving, renaming, deleting, configurable backup destinations,
and simultaneous multi-catalog windows are excluded. Existing CLI maintenance
commands remain supported; redesigning the CLI is excluded.

Keep catalog validation, backup ownership, and recovery logic testable in
`rpe-catalog`; the GUI presents actions and errors. Store recent/last-opened
preferences outside individual databases so startup can resolve them. Catalog
Library state must be isolated from app-wide preferences. All new keyboard
bindings, if any, must use the existing keymap framework.

## Acceptance and verification

Automated engine and headless GUI tests must cover the transitions below; use
temporary databases and injected filesystem failures where practical. Run the
repository's required CI gates for the implementation. A requirements-only
change does not claim these behaviors or tests already exist.

| Scenario | Required observable result |
| --- | --- |
| Existing user upgrades without a last-opened preference | The existing default catalog opens with its photos and edits intact. |
| Genuine first launch | One default catalog is created; the creation message links to settings. |
| Open A, then B, then relaunch normally | B opens; title, settings path, and recent indicator agree. |
| A and B share a filename in different directories | Recent entries show distinct paths and open the selected database. |
| Cancel New/Open or select an existing file in New | Current catalog remains open; no file is overwritten. |
| Remembered catalog is on a disconnected drive | Recovery names its path; retry after reconnect works; no replacement database is created. |
| Locate a moved catalog | Its existing photos appear and later normal launch opens its new path. |
| Open a missing, corrupt, inaccessible, or newer-schema destination while A is open | A remains usable; the error explains why the destination did not open. |
| Switch with settled edits, an unsettled modal edit, or a simulated save failure | Settled edits survive; the modal requires resolution; save failure prevents switching. |
| Switch during import/export, then finish or cancel the job | Switching waits for safe completion; no late result changes the destination catalog. |
| Alternate between catalogs with different filters/selections | Each catalog restores its own Library state; undo cannot modify another catalog's photos. |
| Back up two catalogs sharing a parent directory | Each lists and restores only its own backups; retention cannot delete the other's backups. |
| Restore an older backup of a healthy catalog | Confirmation identifies source and destination; restored contents match the backup; the prior database is preserved. |
| Cancel restore, fail preservation, or fail reopening restored data | Cancellation/preservation failure changes nothing; reopen failure exposes recovery and the preserved file. |

Manually verify file pickers, Copy Path, Show in Folder, title updates, and error
dialogs on both Windows and macOS. Include paths with spaces and non-ASCII names,
read-only locations, and removable drives. Windows verification must exercise
database handle release before replacement; macOS verification must exercise
Finder reveal and unavailable-volume recovery independently. Do not infer one
platform's result from the other.

## Remaining design choices

Before implementation, choose the recent-list size and whether to include Remove
from Recent and Clear Recent. These actions, if included, only change the list,
never delete a database. Choose the storage format for per-catalog Library state
and define how it follows a catalog selected through Locate. These details must
preserve the observable requirements above. No additional catalog-management
features are implied by these open choices.
