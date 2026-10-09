# Publish a reviewed release everywhere

Tag builds in `release.yml` create a **draft** GitHub release. Smoke-test both
the Windows x64 MSI and Apple Silicon DMG before advertising it to users.
The `mirror` job in the `Release` workflow is a separate, explicit finalization step;
tag builds and the build workflow's dry-run never publish to GitLab.

## Normal procedure

1. Push the approved `vX.Y.Z` tag and wait for the draft with both installers
   and `SHA256SUMS`. Never rebuild or replace an already published release.
2. Download and install the actual MSI on Windows and DMG on Apple Silicon
   macOS. Confirm first launch on each platform. A checksum check is not QA.
3. Run **Release** with operation `mirror` on **main**, select `production`, enter its
   version without the leading `v`, and confirm `installers_tested`. This authorizes finalization.
4. Check the job and its summary. It downloads the canonical GitHub assets,
   validates names, sizes, hashes and notes, stages the files, and downloads
   each publicly to verify its checksum before creating the GitLab release.
   It undrafts GitHub after staging; one GitLab API call includes all three
   asset links. No release exists during partial uploads.
5. Confirm https://spiteroom.shepta.dev/ and an existing installation report
   the same completed version. This last check is required on the next
   authorized production release; rehearsal does not prove installed-client QA.

The workflow copies installer bytes and release notes from GitHub; it does not
rebuild installers, edit the website, or change the updater. Release timestamps
follow GitHub, so retrying an older version does not promote it above newer ones.
The website and client continue reading project **84483823** without credentials.

## Rehearsal and credentials

In **Release**, select operation `mirror`, mirror target `rehearsal`, and the
existing stable version without `v` (for example `0.4.0`).
It targets the isolated public project **87409681**:
https://gitlab.com/asheptunov/spiteroom-release-publisher-qa.
It intentionally exits after staging one file, resumes publication, then repeats
the same operation. A completed prior rehearsal is verified without writes.
It neither undrafts GitHub nor changes the production feed. Tiny local HTTP
fixtures exercise upload failures, ambiguous POST responses, conflicting releases,
corrupt staging, and invalid checksums: `python scripts/test_mirror_release.py`.
The required PR gate also runs these tests.

GitHub Actions configuration:

| Name | Scope |
| --- | --- |
| `GITLAB_TOKEN` secret | Developer project access token, API scope, project 84483823 only |
| `GITLAB_QA_TOKEN` secret | Separate Developer token, project 87409681 only |
| `MIRROR_QA_PROJECT_ID` variable | `87409681` |

Both tokens created 2026-10-08 expire **2027-01-06**. Rotate before expiry:
create a replacement project token with the same scope, replace the corresponding
Actions secret, verify rehearsal and production read access, then revoke the old
token. Do not put tokens in scripts, command arguments, logs, or site assets.
The production token must never be reused for the rehearsal project.

## Retries and recovery

GitLab generic packages store staged files under a version derived from the tag
and checksum-manifest hash. A retry verifies and reuses already uploaded files.
The workflow serializes runs per target and never cancels a publication midway.
Do not run a manual publisher concurrently with the workflow.

- Upload failure: the release feed remains unchanged. Fix access/network errors
  and rerun the same tag. Orphan staged packages are harmless and may be cleaned
  up later only after confirming no release references them.
- GitHub finalized but GitLab failed: rerun the same tag. No rebuilding is needed.
- A POST timed out after the server committed: the publisher reads back the
  release and verifies it before deciding whether publication succeeded.
- Release already exists: matching notes, filenames, and public hashes produce
  a verified no-op. Any difference fails without overwriting or deleting assets.
- Bad checksum or conflicting release: investigate the canonical assets and
  preserve the published version. Cut a corrected version rather than retagging.
- Final public verification fails: the job fails visibly. Inspect the feed and
  URLs before retrying; do not treat a red job as a completed release. GitHub
  Actions run status, logs, and job summary are the failure-reporting surface.

For local recovery, download canonical assets with authenticated `gh` into an
empty directory, fetch metadata, and run the same publisher with `GITLAB_TOKEN`
supplied securely in the environment. No `glab` installation is needed:

```bash
gh api repos/asheptunov/raw-photo-editor/releases/tags/vX.Y.Z > release.json
gh release download vX.Y.Z --repo asheptunov/raw-photo-editor --dir assets
python scripts/mirror_release.py --tag vX.Y.Z --assets-dir assets --release-json release.json --allow-draft --stage-only
# Only after both-platform QA and successful staging:
gh release edit vX.Y.Z --repo asheptunov/raw-photo-editor --draft=false
gh api repos/asheptunov/raw-photo-editor/releases/tags/vX.Y.Z > release.json
python scripts/mirror_release.py --tag vX.Y.Z --assets-dir assets --release-json release.json
```

The manual two-machine build procedure in `release-rpe` remains the fallback
when hosted builds are unavailable. Use this publisher for its finalize leg.

API references: [GitLab releases](https://docs.gitlab.com/api/releases/) and
[generic packages](https://docs.gitlab.com/user/packages/generic_packages/).

## Verification record

On 2026-10-08, the nine HTTP-based publisher tests passed locally. A real
rehearsal against project 87409681 used canonical GitHub v0.4.0 assets: an
intentional interruption after the first upload left the release feed empty,
retry published all three links, and repetition verified identical content
without writes. All public downloads matched canonical SHA-256 hashes. The
temporary local test token was revoked afterwards. Production was not published.
