# Running-app acceptance for flags and color labels

This evidence covers the simulator-observable portions of META-02 (pick and
reject flags) and META-03 (color labels and colorblind marks) in the
[iPad parity inventory](../parity.md). The criteria require picking,
rejecting and clearing using touch and keyboard, checking filter membership
and persistence, setting and clearing each color label, verifying non-color
cues and preserving independent star ratings. The keyboard customization
criteria added in #1033 also require testing a rebound flag in Photos,
Review and Develop, and keys assigned to purple and clear label.

The isolated app uses the same two generated 320×240 DNGs as [META-01](meta-01.md), Synthetic
Coast and Synthetic Hills. Both January 2, 2027 (UTC) scenarios open the actual
Debug app on separate iPad (A16) simulators running iPadOS 27.3, built from the
clean revision `381d0689167ef4427dfdb5bcd052dde703de77fa`. XCTest recognizes
painted labels with Vision, performs native taps and checks actual rendered
screens. The collector reads SQLite through a read-only connection and
checks both asset identities at each catalog snapshot and verifies the
generated original checksums before and after the run. It deletes the dedicated simulator at the end.

| Action | Observed result |
| --- | --- |
| Pick and reject Coast in the editor, returning to the grid and applying the corresponding filter after each change. | The selected editor button and grid caption agree. The filter includes Coast, excludes Hills and shows one of two photos. Clearing the filter restores both photos. |
| Terminate and reopen after rejecting Coast. Clear the flag, apply the No flag filter, terminate and reopen again. | The reject selection persists. Both files appear under No flag after clearing. The final editor and grid both show no flag. |
| Set Coast to four stars, then choose red, yellow, green, blue and purple in the editor in succession. | The editor shows the selected label. The grid renders the corresponding color mark with distinct dark letter strokes. Each matching label filter shows Coast only and clearing the filter restores Hills. The lower filter choices are reached by scrolling inside the popup. Coast remains at four stars and Hills at three. |
| Terminate and reopen after selecting purple, clear the label, apply the No label filter, terminate and reopen again. | Purple survives reopening; the clear selection and no-label grid agree across the final reopening. Both photos appear under No label. Coast retains four stars. |
| Inspect the read-only catalog between the two phases of each scenario and after the final reopening. | The recorded SQLite state matches the expected flags and labels. The control asset's rating, flag, label, asset ID and content hash remain unchanged. Both generated original files retain their initial hashes. |

The desktop colorblind option paints the first letter of each label onto a
larger colored circle (`thumb_names.rs`, `v2_library_rate.rs`). iPad's
`gallery_grid.rs` paints those uppercase initials on colored circles at all
times. These are letterform cues. All marks share a circular outline. This
scenario samples the expected colors and distinct dark letter strokes in the
actual grid screenshots and checks each editor label name. The enlarged crop
of the five captured grid marks shows the initials R, Y, G, B and P.

![The captured grid label marks](meta-03-marks.png)

Colorblind legibility on a physical iPad remains unverified.

META-02 remains Partial until pick, reject and clear are exercised with
physical touch and keyboard on an iPad, including the rebound flag in all
three contexts. META-03 remains Partial until the non-color cues have been
verified on physical hardware and the assigned purple and clear-label keys
have been exercised. A physical-device run is required for those hardware and
accessibility criteria.

The [flag results](meta-02.json) and [label results](meta-03.json) retain the
source revision, 19 flag and 36 label checkpoints, screenshot hashes, control
asset state, and the before/after catalog snapshots. Reproduce a single scenario
using the [running-app collector](../../../scripts/ios/run_app_acceptance.py)
with `--capability META-02` or `--capability META-03`. Its full output includes
the native screenshots and XCTest logs. The repository's
[summarizer](../../../scripts/ios/summarize_app_acceptance.py) records the
compact evidence from a passing run.
