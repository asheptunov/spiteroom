# Native iPad Subject and Background selection

The production iPad render worker uses Apple's Vision foreground instance
request (revision 1) to create a soft coverage grid from the developed sRGB
photo. The input is capped at 1024 pixels on the long side. It includes the
photo's orientation, crop and straightening, using the shared CPU renderer.
The worker combines all detected foreground instances, and stores the output
in the existing mask raster format with its frame and captured crop anchor.
Background stores the exact complement of the quantized Subject coverage.
Vision is available starting on iPadOS 17 and needs no model download.

The selection job runs off the UI thread, shares the decoded raw with the
render worker and supports superseding a request, cancellation and lifecycle
interruption. It uses the bounded preview renderer from #978, with a separate
1024×1024 maximum working grid, and releases the native-window guide before
allocating selection scratch. A selection with no foreground yields a recoverable error.
Existing saved masks use the shared render engine. The masking UI and catalog
editing integration remain to be exercised under #368.

## Device smoke test

2027-01-01, iPad Pro 11-inch (M4), iPadOS 27.2.1 (24B156). Signed Debug
production app `dev.spiteroom.ios`, tested before and after integrating
bounded preview revision `29d53767` with the #371 adapter. Used the private developer fixture
`DSC00121.ARW` and the following launch argument:

```sh
xcrun devicectl device process launch --device <device> --terminate-existing \
  --console dev.spiteroom.ios --bench-subject
```

The app loaded the RAW, then exercised the normal render-worker request API
for Subject and Background sequentially. Both returned a 960×640 raster
and persisted through the shared DevelopSettings JSON codec.

| Selection | Render | Vision + bake | Pixels > 127 | Soft pixels |
| --- | ---: | ---: | ---: | ---: |
| Subject | 1768.0 ms | 174.7 ms | 15,416 | 6,335 |
| Background | 1765.5 ms | 16.7 ms | 598,984 | 6,335 |

The bounded renderer produced the identical RGB input and selection raster
as the previous implementation on this fixture, while reducing the measured
process-lifetime physical footprint peak from 745.1 MiB to 623.2 MiB. The
provisional 512 MiB whole-app target is tracked by #977. Before bounding,
Subject render took 1168.6 ms and Background render took 1208.2 ms. A second foreground request was interrupted, Vision acknowledged
cancellation, and the native adapter returned the cancelled result.

The Debug harness wrote each coverage grid to the app's temporary directory.
The two retrieved 614,400-byte payloads were exact inverses at every pixel.
An overlay of Subject on the actual inference frame showed the entire bird,
including the beak and feet, with the tree branch and surrounding foliage
excluded. The device was relaunched in normal interactive mode afterward.

The bridge tests cover exact inversion, crop and frame metadata, persistence,
empty foreground and invalid coverage, and cancellation before and during
inference. The optional private-fixture test exercised orientation, crop and
the shared local-adjustment renderer and passed. The host Rust interaction and
render-worker suites passed, including lifecycle and superseded-selection
regressions.

For comparison, the installed desktop ISNet model ran on the identical
960×640 developed input copied from the device test. Both models detected
the bird. ISNet also included the nearby stick and a section of the branch,
whereas Vision excluded those areas. The thresholded masks had a 0.583
intersection over union after resizing the desktop output to 960×640. The
desktop session loaded in 7.09 s and inference took 311 ms on the Mac.
These timings reflect different hardware and model implementations.
