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
| `DSC08132.ARW`     | ARW **(high ISO)** | Sony    | Bayer          | private (repo owner)  | —       |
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

## Lightroom reference renders (parity fixtures)

The parity gate's references are Lightroom Classic exports of `DSC00121.ARW`
produced by the repo owner (private, like the ARW itself):

- `DSC00121-lightroom-defaults-rendered.jpg` — Adobe Color defaults, full
  resolution (the original parity fixture).
- `DSC00121-lr-<slider><value>.png` — single-slider sweeps on top of defaults
  (exposure ±1..3 EV; contrast/highlights/shadows/whites/blacks/vibrance/
  saturation ±25/50/100; temp at 3500/4500/6500/7500 K; tint −23..+37 around
  the as-shot 5500 K +7). The release carries **compact 1024px PNGs**,
  downscaled from the full-res exports with
  `crates/rpe-core/examples/prep_reference.rs` — the parity metric's own
  linear-light resize, so scores against the PNG match scores against the
  original export. The full-res JPEGs stay with the repo owner; regenerate
  the PNGs from them if the prep tool's resize ever changes.

The sample-name → develop-settings table is
`rpe_core::test_support::lr_sweep_cases`; keep it, the export set, and the
release assets in sync.

The **micro-detail gate** (`tests/micro_samples.rs`, #89) adds a second
reference pair: `DSC08132.ARW`, a **high-ISO** shot whose Lightroom defaults
export (`DSC08132-lightroom-defaults-rendered.jpg`, full resolution, same
export recipe as the DSC00121 one) is speckle-free thanks to LR's default
color noise reduction — the target our built-in NR is scored against. Its
crop rectangles live in `rpe_core::test_support::MICRO_CROPS`.

## Adding a fixture

1. Pick a small **CC0** sample from raw.pixls.us for the format. A normal
   full-resolution mosaic verifies the render path end-to-end; sRAW/mRAW/
   small-RAW variants are still importable but validate only decode +
   preview-only classification (they aren't a 1-sample-per-photosite CFA).
2. Upload it to the `test-fixtures` release (any filename with the right
   extension).
3. Add the extension to `FORMATS` in `scripts/fetch-sample.sh` if it's new.
4. Regenerate the checksum manifest in the **same PR**:
   `scripts/fetch-sample.sh --write-manifest`, then commit the updated
   `scripts/fixture-checksums.sha256`. Any change to the release's assets
   (new file, replaced file) needs this step, or `fetch-sample.sh` will treat
   the new asset as an unverified/unmanaged file and never fetch it, or treat
   a legitimately replaced asset as corruption.
5. `crates/rpe-core/tests/decode_formats.rs` picks it up automatically.
