# Private Lightroom reference set

Use this optional workflow for #489. The existing CI fixtures and their baselines stay separate.
Keep the set, catalogs, exports, and any mapping to original paths outside the checkout and out of issue attachments.

## Assemble the set

Use a private directory with `manifest.csv`, `RAW/SR001.ARW` and so on, and `Exports/<case>/SR001.jpg`.
Copy originals without sidecars and verify hashes. Use one stable ID from SR001 through SR999 per file.
Include varied ISO, dynamic range, lighting and texture. Keep bursts and related scenes on the same
side of the train/holdout split. Reserve whole camera models for holdout where practical.
Record the Lightroom Classic version, process version, profile exceptions and built-in corrections locally.

```csv
id,camera,iso,split,scene,nr
SR001,A,6400,train,feathers,yes
SR002,B,100,holdout,clouds,no
```

## Export from Lightroom Classic

Add the copies in a separate catalog. Reset Develop settings including embedded edits. Use Adobe Color,
As Shot white balance and the current process. Leave automatic and adaptive edits, optional lens
corrections, crops, masks and AI denoise off. Check baseline sharpening Amount 40, Luminance 0,
Color 25. Start each batch from that baseline. Synchronize **only** the adjusted controls, preserving
each photo's white balance. Disable Auto Sync when done.

Export full-size SDR JPEG, quality 100, sRGB, original stem, no resizing, output sharpening,
watermark or re-import. Export the default batch first, then each adjustment into its own folder.

| Folder under Exports | Photos | Change from baseline |
| --- | --- | --- |
| default | All | None |
| highlights-100 | All | Highlights −100 |
| shadows+100 | All | Shadows +100 |
| recovery | All | Highlights −100 and Shadows +100 |
| nr-0, nr-25, nr-50, nr-100 | nr=yes | Sharpening Amount 0 and manual Luminance 0, 25, 50 or 100 respectively |

Keep Luminance Detail 50 and Contrast 0, Color Detail 50 and Smoothness 50. Check a 1:1 crop.
Each camera may have a different native resolution.

## Verify locally

Run from the repository root with Python 3.8+ and Pillow for JPEG checks and tests.
Replace `PATH_TO_SET` with the private directory. The script reads the files in place.

```sh
python scripts/test_lightroom_corpus.py
python scripts/lightroom_corpus.py "PATH_TO_SET" --raw-only
python scripts/lightroom_corpus.py "PATH_TO_SET" --case default
python scripts/lightroom_corpus.py "PATH_TO_SET"
```

Repeat `--case` to compare a subset. The inventory check verifies IDs, split, ISO, subset and
nonempty RAWs. The export check decodes RGB JPEGs and compares pixel dimensions across selected
cases per ID. It cannot verify slider settings, color space, absolute native size or RAW integrity.
Inspect these separately before accepting a reference.

## Compare tone batches

Build the CLI and run the default pass first. Omit `--case default` to score all four tone
batches. Supply the native executable path on Windows (`target/release/rpe.exe`). The report
prints per-image results and equal-weight means of each photo's CLI scores by camera and split.

```sh
cargo build --release -p rpe-cli
python scripts/score_lightroom_tone.py "PATH_TO_SET" --rpe target/release/rpe --case default
```

To inspect a single recovery export directly, run the existing CLI.

```sh
rpe parity "PATH_TO_SET/RAW/SR001.ARW" "PATH_TO_SET/Exports/recovery/SR001.jpg" --set highlights=-100 --set shadows=100
```

Fit on train only. Report tone and color errors per camera and split. The default parity resize
hides fine noise. Compare matching native-scale flat and textured crops for the manual NR series
with sharpening off in both renderers. Do not replace CI baselines with private results.
