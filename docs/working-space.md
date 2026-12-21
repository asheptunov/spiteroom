# Edit in ProPhoto RGB

In **Develop**, choose a V2 edit and select **Linear (none)** under
**Profile**. Turn on **ProPhoto RGB** to keep a wider range of colors
while you adjust the photo. Start with bright flowers or colored lights.
Reduce Exposure and adjust Saturation, then toggle ProPhoto RGB to compare
the same edit in sRGB. Try this before making a large color adjustment.

This setting changes how Spiteroom calculates the edit. Colors are mapped
to sRGB before display and export. Choosing an ICC profile for output
converts that result. The setting cannot restore color lost when all
sensor channels saturated.

The choice applies to the current version. Undo restores the previous
working space. Switching profiles or resetting adjustments returns to sRGB.
Copy **Profile** to transfer the setting to another V2 edit. Pasting onto
V1 leaves that version in sRGB. Existing photos keep their saved rendering.

For the command line, replace `1` with the asset ID in the open catalog.
The first command upgrades that edit to V2 if needed.

```sh
rpe develop set 1 --upgrade-v2 --profile linear --working-space prophoto
rpe develop set 1 --working-space srgb
```

See [catalog compatibility](CATALOG-COMPAT.md#working-space-on-v2-linear-edits)
for how this choice is saved.
