# Desktop and iPad feature parity

[Open the parity spreadsheet](parity.xlsx). It tracks the new desktop UI
against the iPad application under [#357](https://github.com/asheptunov/spiteroom/issues/357).
The initial audit covers desktop revision `b1c38298` and the iPad spike
at that revision. It also accounts for the [desktop carryover inventory](../../documentation/v2/parity.xlsx).

Each row records a capability, implementation status on both platforms,
scope, tracking issue, source evidence and acceptance criteria. A prototype
or simulator engine check does not establish application feature parity.
Use the Decisions sheet for existing scope decisions and questions awaiting
the owner's approval.

The Parity sheet also breaks each capability into three filterable fields.

| Field | Meaning |
| --- | --- |
| Supported actions | The iPad actions implemented so far. Qualify engine-only, host-only and simulator evidence when relevant. |
| Missing actions | Known required actions that lack an implementation, including missing parts of adapted workflows. |
| Verification still needed | Acceptance checks that remain open and actions whose coverage is uncertain. |

Use the field's filter to show nonblank cells for implementation or testing
work. Filter by Area, iPad status and Scope to narrow the list. A blank cell
means no item is currently recorded in that category. Consult the original
Acceptance, evidence, status and scope fields for the completion criteria.
The action fields alone cannot establish parity or change scope. Recorded
exclusions and deferrals remain visible in Scope and Decision. Their
out-of-scope implementation is omitted from Missing actions. Where a scope
decision requires verification (for example, confirming the iPad-only target),
that check remains visible in Verification still needed.

| iPad status | Meaning |
| --- | --- |
| Gap | Required application capability has no implemented iPad path. |
| In progress | Implementation is underway. |
| Prototype | Code or device evidence exists in the standalone spike. |
| Partial | A subset of the capability works. |
| Engine verified | The engine compile or simulator suite passed. |
| Matched | Application acceptance criteria passed with recorded evidence. |
| Blocked | A dependency prevents implementation or verification. |
| Excluded | Existing scope decision explicitly excludes this capability. |
| Deferred | Existing scope decision moves the capability to separate work. |

Keep parity as the default. Adapted workflows preserve the underlying
user outcome using the platform's native mechanisms. Record material
capability omissions or deferrals separately with the owner's decision before
changing scope. A pending decision is still an open capability.

## Maintain the inventory

1. For photographer-visible changes on either platform, update the affected
   rows in [parity.csv](parity.csv), adding a stable ID for a new capability.
   This includes new controls, changed edit or file outcomes, supported input,
   workflow steps and accessibility behavior. A purely internal refactor
   needs a row update only if it changes the cited evidence or status.
   Record the actual evidence and acceptance criteria. Link a tracking issue.
   Review the three action fields in [parity-actions.csv](parity-actions.csv)
   for each affected capability ID, including when new evidence changes an
   outstanding check. Add exactly one action record for a new capability and
   remove its record if a capability is removed. Describe specific action
   outcomes rather than duplicating the status label. Move a missing action
   to supported when its implementation has evidence, and record any
   outstanding verification. Keep uncertain coverage in the verification
   field until its implementation can be established. Leave a category empty
   only when there is no known outstanding item to list in that category.
   Partial capabilities need at least one missing action or outstanding
   verification check. Gap capabilities need a missing action. Matched
   capabilities require supported actions and empty outstanding fields.
   Mark a capability Matched after exercising its application acceptance
   criteria on iPad. For touch, Pencil, Magic Keyboard, accessibility,
   external drives, sustained performance and lifecycle behavior, record a
   physical-device run with model, iPadOS version, build revision, fixture or
   catalog, actions exercised and observed outcome in a linked repository
   document. Simulator evidence is sufficient for checks that are independent
   of those hardware or system interactions. A passing engine test alone
   leaves an application workflow outstanding.
2. Record scope decisions in [parity-decisions.csv](parity-decisions.csv).
   A recorded decision includes its source issue, document or owner approval.
3. Regenerate the workbook and commit it with the CSVs. The builder uses
   Node.js and `@oai/artifact-tool`. With the package available to Node:

   ```sh
   node scripts/ios/build-parity.mjs
   python3 scripts/ios/check_parity.py
   ```

   From the repository root on a Mac with the bundled Codex spreadsheet runtime,
   the equivalent command is:

   ```sh
   runtime="$HOME/.cache/codex-runtimes/codex-primary-runtime/dependencies/node"
   builder_dir="$(mktemp -d)"
   cp scripts/ios/build-parity.mjs "$builder_dir/"
   ln -s "$runtime/node_modules" "$builder_dir/node_modules"
   PARITY_SOURCE_DIRECTORY="$PWD/docs/ios" "$runtime/bin/node" "$builder_dir/build-parity.mjs"
   python3 scripts/ios/check_parity.py
   rm "$builder_dir/build-parity.mjs" "$builder_dir/node_modules"
   rmdir "$builder_dir"
   ```

   The bundled runtime supplies Node and `@oai/artifact-tool`. Commit the
   three CSVs and regenerated XLSX; the PR gate uses Python's standard library.

The standard-library PR gate compares the workbook's saved cells with the
CSV sources, checks evidence paths and decision references, and accounts
for every V1 carryover ID and semantic action in `keymap.rs`. It requires a
matching action record for every capability ID and rejects missing, duplicate
and unknown IDs, stale spreadsheet values, and action fields that conflict
with status. It also checks the native table filters, frozen header and
identifying columns and wrapped action cells. These checks
detect inventory drift on those surfaces. New features without shortcuts
also need the photographer-visible PR review above. Review the action fields
against changed behavior and evidence during that review. The functional
acceptance criteria remain separate from registry consistency.

## Run functional checks

Use the local evidence collector from the repository root. It runs existing
Rust tests against generated temporary catalogs, file scope fixtures, preview
and export inputs. The iOS bridge and app Rust manifests are independent of the
desktop Cargo workspace, so the workspace CI result alone does not cover them.
The managed-catalog roundtrip fixture explicitly enables the bridge
`managed-catalog-test` feature to create temporary format 11 test data.
An independent default-feature check verifies refusal of that format. The
released-format app suite reopens a referenced catalog on desktop and
compares pixels. Experimental managed-catalog evidence leaves released
cross-platform drive handoff acceptance outstanding.

```sh
python3 scripts/ios/run_parity.py /tmp/ipad-parity-host
python3 scripts/ios/run_parity.py /tmp/ipad-parity-export --capability EXP-01
# Fetch/stage the authorized repository samples first, as in PORT.md.
python3 scripts/ios/run_parity.py /tmp/ipad-parity-raw --fixtures
# Optional: use the UDID of a booted simulator from `xcrun simctl list devices booted`.
python3 scripts/ios/run_parity.py /tmp/ipad-parity-simulator --fixtures --simulator "$sim"
```

Run from a clean, committed source checkout and choose a new output directory
outside it. Evidence is rejected if the source revision or working tree changes
during collection. Each simulator UDID is locked for the dedicated test bundle
through capture and replay. Each output directory must be new. It contains `report.json` with the source
revision, working tree state, host, verified RAW checksum when requested,
commands, individual results, and every registry capability. Test logs contain
assertion failures, test counts and measured values printed by the tests. The
simulator recipe check records the simulator UDID, copies the serialized edit
and rendered image, and replays them on desktop with the existing 0.1 metric
tolerances. It installs the dedicated Develop engine test app on the selected
booted simulator and replaces only its previous test outputs. Allow time for
Rust compilation; each command has a configurable `--timeout` in seconds.
The runner exits nonzero for any failed requested check, including a missing
fixture or zero tests run. A RAW check without `--fixtures` is skipped.

A passing automated check contributes `partial` evidence for its mapped
capabilities. Failures are recorded as `failed`, and capabilities without
executed checks are `skipped`. The report retains each capability's current
registry status and application acceptance criteria. To finish acceptance,
exercise the listed actions in the running app and record the build revision,
fixture, platform/model, OS version, observed outcomes and any limitations
in a linked repository document. Use physical-device evidence for the
hardware-dependent criteria described above. The collector does not change
registry statuses or connect to a physical device.

### Run application acceptance in a fresh simulator

On an Apple-silicon Mac with full Xcode, run from a clean, committed checkout.

```sh
python3 scripts/ios/run_app_acceptance.py /tmp/ipad-app-acceptance
```

The runner creates and deletes a dedicated iPad (A16) simulator. It builds the
Debug application with a separate synthetic bundle ID and no bundled sample,
then seeds two generated DNGs into its isolated catalog. The XCTest runner
locates rendered text, performs taps, and checks the rating selection and grid
captions. It terminates and reopens the app to exercise persistence. The host
also verifies stored ratings, asset identities and original checksums. The
new output directory contains command logs, screenshots, XCTest results and
`report.json` including the source revision, simulator model and OS, observed
checkpoints and catalog state. The currently implemented scenario covers
META-01 only. Refer to the hardware-dependent acceptance requirements above
for additional capabilities.
