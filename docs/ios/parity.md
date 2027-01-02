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
   two CSVs and regenerated XLSX; the PR gate uses Python's standard library.

The standard-library PR gate compares the workbook's saved cells with the
CSV sources, checks evidence paths and decision references, and accounts
for every V1 carryover ID and semantic action in `keymap.rs`. These checks
detect inventory drift on those surfaces. New features without shortcuts
also need the photographer-visible PR review above. The functional
acceptance criteria remain separate from registry consistency.
