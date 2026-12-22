# Upgrade and rollback rehearsal

Builds a disposable catalog with Spiteroom 0.5.0, upgrades a copy with a newer
build, then checks that 0.5.0 refuses the upgraded copy and can still open the
pre-upgrade backup. Run it for every release candidate that changes the catalog.
Everything, including the programs' profile folders, stays under `--out`.

You need Python 3.8 or later, the RAW fixtures in `samples/`
(`scripts/fetch-sample.sh`), and a checkout of the `v0.5.0` tag. Add `.exe` to
the program names on Windows.

## Build the baseline once

```sh
git worktree add --detach ../spiteroom-v050 v0.5.0
mkdir -p ../spiteroom-v050/crates/rpe-catalog/examples
cp scripts/upgrade-rehearsal/seed_v050.rs ../spiteroom-v050/crates/rpe-catalog/examples/
(cd ../spiteroom-v050 && cargo build --release -p rpe-cli &&
  cargo build --release -p rpe-catalog --example seed_v050)

python scripts/upgrade-rehearsal/rehearsal.py baseline \
  --rpe ../spiteroom-v050/target/release/rpe \
  --rpe-commit "$(git -C ../spiteroom-v050 rev-parse HEAD)" \
  --seed ../spiteroom-v050/target/release/examples/seed_v050 \
  --samples samples --out ../rehearsal/baseline
```

The baseline is a locally built 0.5.0, not the released installer. Its
`baseline.json` records ids, counts, rows, settings and export hashes, and
`pristine/catalog.rpedb` is the untouched copy. Catalogs store absolute paths,
so leave the folder where it is. It holds photos `nikon_d2h.NEF` and
`_MG_2677.CR2` moved out of place to stand for missing files.

## Rehearse a candidate

From a checkout of the candidate commit:

```sh
cargo build --release -p rpe-cli
cargo build --release -p rpe-catalog --example rehearsal_collections

python scripts/upgrade-rehearsal/rehearsal.py rehearse \
  --baseline ../rehearsal/baseline \
  --rpe target/release/rpe \
  --collections target/release/examples/rehearsal_collections \
  --old-rpe ../spiteroom-v050/target/release/rpe \
  --out ../rehearsal/run-1
```

Exit status 0 means every check passed, 1 means a check failed, and 3 means the
checks passed but an export changed: explain each `REVIEW` line before signing
off. `report.json` in `--out` holds the results.

## Check an installed candidate

The installers ship only the desktop app. To test its upgrade, copy
`pristine/catalog.rpedb` to a new folder, open that copy in the installed app
(File > Open Catalog), quit, and add `--migrated <that copy>` to the command
above. The script then checks what the app wrote. Opening the catalog may
rewrite its saved Library state; a failure that names only `gui_library_state`
is that rewrite.
