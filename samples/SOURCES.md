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

The Fuji X-T1 RAF is the important one: it's a genuine **non-Bayer (6×6
X-Trans)** mosaic, so it exercises the generalized demosaic on real sensor data
— not just the synthetic X-Trans unit tests.

## Adding a fixture

1. Pick a small **CC0** sample from raw.pixls.us for the format (prefer a normal
   full-resolution mosaic — avoid sRAW/mRAW/small-RAW variants, which aren't a
   1-sample-per-photosite CFA and won't render through the pipeline).
2. Upload it to the `test-fixtures` release (any filename with the right
   extension).
3. Add the extension to `FORMATS` in `scripts/fetch-sample.sh` if it's new.
4. `crates/rpe-core/tests/decode_formats.rs` picks it up automatically.
