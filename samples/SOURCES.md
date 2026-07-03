# Test fixtures — provenance

The RAW files themselves are **not** in git (see `.gitignore`); they live as
assets on the private `test-fixtures` GitHub Release and are fetched into this
directory by `scripts/fetch-sample.sh`. This file records where each came from.

All non-ARW fixtures are **CC0 (public domain)** samples from
[raw.pixls.us](https://raw.pixls.us/) — the community RAW sample database that
`rawler`/`dnglab` themselves reference. CC0 requires no attribution; provenance
is recorded here as good practice.

| Asset in release   | Format | Camera              | CFA            | Source (raw.pixls.us) | License |
|--------------------|--------|---------------------|----------------|-----------------------|---------|
| `DSC00121.ARW`     | ARW    | Sony (baseline)     | Bayer          | private (repo owner)  | —       |
| `canon.CR2`        | CR2    | Canon PowerShot S2 IS | RGGB (Bayer) | getfile.php id 2664   | CC0     |
| `canon_r6.CR3`     | CR3    | Canon EOS R6        | RGGB (Bayer)   | getfile.php id 4659   | CC0     |
| `nikon_d2h.NEF`    | NEF    | Nikon D2H           | GBRG (Bayer)   | getfile.php id 5632   | CC0     |
| `fuji_xt1.RAF`     | RAF    | Fujifilm X-T1       | **6×6 X-Trans**| getfile.php id 2421   | CC0     |
| `sigma_fp.DNG`     | DNG    | Sigma fp            | RGGB (Bayer)   | getfile.php id 7278   | CC0     |
| `nikon_d810_sraw.NEF` | NEF **(sRAW)** | Nikon D810 | not a mosaic (3 cpp) | getfile.php id 2036 | CC0 |
| `canon_r6ii_roll.CR3` | CR3 **(3-frame roll)** | Canon EOS R6 Mark II | RGGB (Bayer) | derived from getfile.php id 6402 | CC0 |

The Fuji X-T1 RAF is the important one: it's a genuine **non-Bayer (6×6
X-Trans)** mosaic, so it exercises the generalized demosaic on real sensor data
— not just the synthetic X-Trans unit tests.

The D810 NEF is deliberately an **sRAW** ("small raw"): the camera reports its
RGGB CFA, but the file decodes to 3 already-interpolated components per pixel at
half resolution — not 1-sample-per-photosite sensor data. It pins the
`cpp`-aware sample-count assertion and the `is_renderable() == false` /
preview-only classification in `decode_formats.rs`.

## The roll fixture (`canon_r6ii_roll.CR3`)

Canon's RAW-burst mode writes the whole burst into one CR3 ("roll") as extra
samples in the file's CRX raw trak and CTMD metadata trak. No redistributable
in-camera roll exists in any public sample database (raw.pixls.us has none),
so this fixture is **constructed**: `scripts/make-roll-fixture.py` takes the
CC0 single-frame R6 II sample above (getfile.php id 6402, sha256
`1a93f965…da730d6`) and rewrites those two traks' sample tables
(`stts`/`stsz`/`co64`) to describe **3 samples whose chunks all point at the
file's one real CRX/CTMD payload** — the exact structure `rawler` reads for a
real burst (`raw_image_count` = `stsz.sample_count`, per-frame offsets via
`co64`/`stsc`). All three frames decode with the original file's WB and
black/white levels, and each renders pixel-identical to the source file's
render. Limitation: the frames are identical, so per-frame *content*
differences aren't exercised — swap in a real in-camera burst under the same
asset name whenever one becomes available.

Regenerate with:

```sh
python3 scripts/make-roll-fixture.py 'Canon - EOS R6 Mark II - 3:2.cr3' canon_r6ii_roll.CR3 3
```

## Adding a fixture

1. Pick a small **CC0** sample from raw.pixls.us for the format. A normal
   full-resolution mosaic verifies the render path end-to-end; sRAW/mRAW/
   small-RAW variants are still importable but validate only decode +
   preview-only classification (they aren't a 1-sample-per-photosite CFA).
2. Upload it to the `test-fixtures` release (any filename with the right
   extension).
3. Add the extension to `FORMATS` in `scripts/fetch-sample.sh` if it's new (or
   the exact filename to `NAMED` for a second file of an existing extension).
4. `crates/rpe-core/tests/decode_formats.rs` picks it up automatically.
