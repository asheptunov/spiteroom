# Spiteroom 2.0 · December QA pass

Use the native app with `--v2`, a disposable catalog, two imports and a grid long enough to scroll. Keep [parity.xlsx](parity.xlsx) for 1.0 feature coverage. This checklist tracks the finer interactions across features.

**Implemented** means the interaction is wired in this pass. **Partial** records a known limit. The last column is a repeatable manual check, including checks that still need hardware testing.

| Area | State | What to try |
| --- | --- | --- |
| History | Implemented | Open a collection, then a photo. Use mouse Back and Forward and the glass arrows beside the title. Check the selection, scroll position and edits. Branch to another picture and check forward history clears. |
| Context motion | Implemented | Watch the selected tile expand into the next view and return on Back. Check the destination when the source tile has scrolled away. |
| Display scaling | Implemented | Start at 150% Windows scaling. The app starts at 100% of the OS scale. Use Ctrl+Shift plus/minus or Command+Shift plus/minus through 200%. Photo zoom stays independent. |
| File and Add | Implemented | Use the small in-app toolbar. Try importing via + and via File. Check the new catalog action. |
| Glass and menus | Partial | Check padding, hover, quick opening motion, close X and thumbtack across lenses, File and context menus. Audit secondary and legacy dialogs separately. |
| Blur | Partial | Toggle Blur behind glass in File. Check detail behind the controls. Sampled photo and grid textures approximate the backdrop. Some states such as crop use tinted glass alone. |
| Import | Implemented | Open Import. Approach the X diagonally from each direction. Dismiss with X and Escape. Inspect the single dark surface and responsive edge. |
| Destructive actions | Implemented | On disposable photos check the red delete action, confirmation and cancel. Verify the target count before confirming. |
| Mouse and touch | Implemented | Single-click selects and double-click opens both photos and collections. Tap once to open. Try clicking neighboring tiles quickly and scrolling by touch. Test on physical touch hardware. |
| Collections | Implemented | Shift-select a range and Ctrl/Command-click to toggle. Right-click for actions. Selection applies to the photos in those imports. |
| Gallery edges | Partial | Scroll through the top and bottom margins behind the lenses. Edge fades soften the seam. There is no full-width blur pass. |
| Folders | Implemented | Expand nested folders. Check the drawn chevron rotates and no missing glyph appears. Child rows should fade and collapse with the chevron. |
| Filters | Implemented | Collapse Filter, Sort and Group independently. Try Ascending and Descending. Clear filters after combining tags, stars and flags. |
| Bulk actions | Implemented | Use the bottom Actions lens for review, export, delete and compare. The right lens still shows properties. |
| Compare | Partial | Select two photos and compare originals side by side. Open one to edit. Single, Wipe, Split and before/after for one edit live in the toolbar, outside scopes. Edited pair comparison remains separate work. |
| Photo review | Implemented | Check the bottom strip fits under a fitted image. Navigate, flag, rate and label. Click the same rating or color again to clear it. |
| Scopes | Implemented | Pin the top lens above a fitted photo. Switch Luma, RGB and Waveform while editing. Check the soft shadow and close with X. The waveform samples preview luminance by horizontal position. |
| Photo edges | Implemented | Zoom a single image past Fit. Pan across the former matte boundary. Check lens controls remain on top. |
| Crop | Implemented | Enter crop. Check there is no extra inset border or instruction banner. Drag inside to move the photo under the frame. Check edges, handles, cancel and undo. |
| Crop motion | Partial | Apply a crop and straighten. Watch the grid fade and result move into place. Reopen it. Quarter turns still follow preview rendering. |
| Tool controls | Implemented | Switch between Adjust, Crop and Mask. Inspect the sliding selection, equal-weight mirror icons and flat aspect lock. |
| Versions | Partial | Make two versions and a named snapshot with distinct exposures. Check thumbnail updates and create, rename and delete icons. Previews omit AI processing. |

## Remaining validation

Repeat on Retina macOS, physical touch hardware, and a slower GPU at high interface scale. Compare scrolling and editing with blur enabled and disabled on the same machine without concurrent builds. Check small windows at 175% and 200%, especially overlapping toolbar targets and pinned lenses.
