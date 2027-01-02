# Running-app acceptance for star ratings (META-01)

The parity inventory defines the acceptance criterion as “Set one through five
stars and clear. Verify grid, editor and reopened catalog agree.”

A clean source checkout at revision `2e5118a6cd1f5824a0bbb5694b209b029cd63ac8`
passed both XCTest scenarios on January 2, 2027 (UTC). The isolated iPad (A16)
simulator ran iPadOS 27.3 with the Debug application built from that checkout.
The application used two generated 320×240 DNGs, Synthetic Coast and Synthetic
Hills, in its own synthetic local catalog. Neither requires a private asset.

| Action through the running app | Observed result |
| --- | --- |
| Open Coast from the grid, open Develop's Info and Rating & tags, select 1 through 5 in succession, closing and reopening the editor between changes. | Each editor's selected rating matched the previous grid caption. Each newly selected rating and updated grid caption matched the action. Hills remained at 3 stars throughout. |
| Terminate after five stars and open the app again. | Coast shows 5 stars in the grid and in the editor. The read-only SQLite check between scenarios recorded Coast at 5 and Hills at 3. |
| Clear Coast in the editor and return to the grid. Terminate and reopen again. | The Clear selection and zero-star grid caption agree before and after reopening. The final SQLite state is Coast 0, Hills 3. |
| Compare the stored catalog and original files before and after the scenarios. | Both asset IDs, original hashes, flags and labels are stable. Both DNG file checksums are unchanged. |

The [recorded results](meta-01.json) retain the revision, generated original
hashes, all 22 checkpoint results and screenshot hashes, and the three catalog
snapshots. The [running-app collector](../../../scripts/ios/run_app_acceptance.py)
retains the full XCTest logs and screenshots for a reproduction run. It
successfully shut down and deleted its dedicated simulator. The repository
also passed `scripts/ci-local.sh gate arch fmt --base origin/main`.

Independent review confirmed that the original run at
`1fda18872b1951b5668cbd28dec0f9e602393507` satisfies the full META-01
criterion. The same scenarios passed again at the revision above after
integration of catalog-only removal and original copy to Files. The parity
inventory records this capability as Matched.
The test scope covers hardware-independent rating behavior using taps
synthesized by XCTest. Other inventory rows remain subject to their own
acceptance criteria.
