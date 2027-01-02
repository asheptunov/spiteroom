# AI Denoise result reuse

The owner approved deferring new iPad AI Denoise inference in [#371](https://github.com/asheptunov/spiteroom/issues/371#issuecomment-8298031172). Existing saved denoise edits retain their settings. The fit preview can use a verified desktop result without downloading or running the neural model.

## Prepare an optional attachment

The desktop stores local denoise results outside the catalog. That cache uses a hash of the original's bytes, original and model timestamps, frame, lens preparation and input version. Its filenames also depend on local paths. Copying a `.srnr` file directly from that cache across devices cannot establish which result is current.

The explicit desktop handoff API is `rpe_catalog::denoise_cache::export_attachment`. It takes the desktop cache root, source catalog and original paths, frame, lens preparation, AI input version, current original/model timestamps, decoded camera dimensions, and the destination catalog path. It validates the desktop cache key and every compressed strip before creating the destination attachment directory. It validates the staged bytes again before publishing. Repeat export atomically replaces the same content-keyed attachment. Normal desktop cache loads and saves do not create attachments.

The API creates the destination directory by appending `.denoise-results` to the actual destination catalog filename (for example `Library.rpedb.denoise-results`). Catalog handoff should carry this directory as part of the operation, pass the chosen destination catalog name to the export API, and manage the attachment lifecycle during catalog moves and deletion. The current iPad local catalog is named `Library.rpedb`; the transfer workflow must also establish the original's Files grant. Shared external-drive catalog handoff and a photographer-facing transfer workflow remain tracked in [#795](https://github.com/asheptunov/spiteroom/issues/795). There is no catalog schema or edit-version migration for attachments. Users cannot initiate this API from the app until the handoff workflow is integrated.

The attachment contains the full-size lossless camera RGB plate in independently compressed strips. It is keyed by original SHA-256, frame, lens preparation and AI input version. The header also validates that identity and camera dimensions. Amount and subsequent Develop adjustments are downstream. The desktop legacy hash validates the original and installed model timestamps before transfer. No model download is required on iPad.

## Rendering and limitations

The fit renderer checks the original's content hash, frame, lens, AI input version and decoded dimensions. The bounded reader averages complete sensor blocks using precisely the desktop fit-proxy rounding rule. Its scratch is limited to compressed/decoded strips of 262,144 pixels plus one reduced row of sums and the bounded output plate. It rejects truncated, malformed, oversized or mismatched attachments. No full-resolution camera RGB plate is allocated merely to display fit. The validated attachment also exposes a bounded seek index for native camera windows, ready for the native renderer integration.

A missing result produces an explicit Develop warning. Native zoom detail and full-resolution JPEG export of AI denoise edits are unavailable on iPad until bounded native-window rendering can consume the corresponding plate pixels. This work is tracked in [#998](https://github.com/asheptunov/spiteroom/issues/998). Export stops before producing a JPEG for such an edit. Subject/Background generation also cannot use an unplated ordinary rendering of an AI-denoised edit. The saved settings and result attachment remain intact.

Host tests cover the codec/reduction, attachment identity, preview guard and export refusal. Physical-device memory, transfer and photograph acceptance remain open. The fit proxy is a reduced preview, so acceptance must compare native pixels when the native plate path is implemented.
