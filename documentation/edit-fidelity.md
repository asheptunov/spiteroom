# What each surface shows

The same photo appears as a thumbnail, a comparison, a live Develop preview and
an exported file. This page says which photo, frame, edit and geometry each of
those must show, and where they differ on purpose. The tests named at the end
hold the code to it.

## Identity

| Term | Meaning |
| --- | --- |
| Asset | A catalogued photo: its asset ID and the path of its original. |
| Frame | The image inside a RAW roll file (`frame_index`). Every other RAW has only frame 0. |
| Version | The selected Develop version of the asset. |
| Saved edit | The settings stored on the asset for its selected version. |
| Working edit | The settings in the editor for the one photo it holds, including changes not yet saved. |
| Edit revision | A change to the saved or working settings. An image made for an older revision is out of date. |
| Geometry | Orientation, straighten and crop as resolved by the renderer. |

## Surfaces

| Surface | Edit | Geometry | Size |
| --- | --- | --- | --- |
| Gallery, Photos grid and filmstrips | Saved edit; camera image if the photo is unedited | Edit's | 320 px long edge |
| Two-photo Compare | Saved edit (default) | Edit's | 1600 px |
| Versions and snapshots | That version's or snapshot's settings | Its own | 320 px |
| Develop, Fit and 1:1 | Working edit | Working edit's | Screen, then full |
| Develop, Crop | Working edit without the crop | Full frame under the crop handles | Screen |
| Develop, Masks | Working edit | Working edit's | Screen, then full |
| Export | Working edit for the photo in the editor, saved edit for the others | Edit's | Export size |

Every surface uses the asset's frame, including exports, AI selection and the
`rpe` command line.

## When the edited image is not available

A photo marked Edited never shows the camera image in its place. A thumbnail
shows a loading mark until its render arrives, and "Edited preview unavailable"
if the render fails. Compare does the same. Develop shows the camera image as a
placeholder only for an unedited first frame; otherwise it shows "Rendering…"
or the render error.

## Late and cached images

* Develop numbers its requests. A response for any request but the newest is
  discarded, and a texture is shown only for the asset, version and path it was
  rendered from. While a newer edit of that same photo and version renders, the
  previous one stays on screen.
* Edited thumbnails are kept in memory, keyed by catalog, path, frame, version,
  reload and settings. A result for anything else is discarded. They are never
  written to disk, so a restart renders them again.
* Camera thumbnails are cached on disk, keyed by path, file size, modification
  time and frame. A file that changes while it is being read is not cached.
  Reloading the catalog discards decodes that were already running.

## Intentional differences

* **Unedited thumbnails** show the camera's own rendering, which differs in
  color and tone from a Spiteroom render of the same RAW.
* **Before** in Compare shows the camera image without crop or edits. For a
  later roll frame it is a default render.
* **Crop** shows the whole frame; **mask overlays**, crop handles and clipping
  warnings are drawn for editing and are never exported.
* **Soft proof and output profiles** change the colors on screen or in the file
  without changing the edit. An export carries an ICC profile only when an
  output profile is chosen.
* **Thumbnails** are rendered from a downsampled decode, so fine detail, noise
  reduction and sharpening differ from 1:1.

## Exports

An export never writes over a catalogued original, including a photo removed
from the library view. The one gap: a catalogued path that is itself a symbolic
link, under another file name, to the file you choose to replace. A file is
replaced only if it was there when you confirmed it in the save dialog. A name that appears during
the export is kept, and the export takes the next free one.

Export bytes are written to a private `.spiteroom-*.partial` file and given
their name only once complete, so a full disk or a crash leaves no partial file
under the export's name, and a confirmed replacement keeps the previous file
until the new one is complete. A crash can leave the private file behind. On a
filesystem without exclusive renames a new export is copied into place, which a
crash can interrupt. Closing the app or the catalog abandons the run before its
next write. There is no button to cancel a running export.

## Tolerances

A render at another size is compared with the full-size render box-reduced to
the same dimensions. Dimensions and orientation must match exactly. Landmark
patches are sampled away from their edges; each channel's mean must be within
16 of 255 for thumbnails, 1600 px images and Develop at Fit, and within 8 of 255
for full-size JPEG exports. Develop's 1:1 window must be within 1 of 255 of the
same region of the full render, pixel by pixel, also with manual noise reduction
and through a managed display profile.
