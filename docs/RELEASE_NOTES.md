# Release-note standard

Spiteroom release notes are a curated product summary for photographers
using the installed application. They are not a merge log, implementation
record, test transcript, or roadmap.

## The reader and the level of detail

Write each note as one sentence describing what a person can now do, what
changed in their workflow, or what problem they will no longer encounter.
Assume the reader knows the visible Library, Develop, Import, Export, Updates,
and installation surfaces, but not the repository, crates, database, metadata
namespaces, keymap identifiers, command-line test surface, or render internals.

Keep only details needed to discover or understand the behavior. Shortcuts,
menu paths, and common file formats are useful when they help someone use a
feature. Algorithms, internal classes, schemas, rollback mechanics, storage
multipliers, and exhaustive lists of serialized fields are not.

Use these canonical areas:

- `Library`
- `Develop`
- `Import`
- `Export`
- `Updates`
- `Installation`
- `Compatibility`
- `Performance`

Do not use implementation-layer labels such as `GUI`, `Catalog`, `Interop`, a
crate name, or `Release pipeline`.

## Fragment shape

A noted PR adds `release-notes/fragments/<issue-or-pr>.json`:

```json
{
  "schema_version": 1,
  "id": "191",
  "section": "Changed",
  "area": "Library",
  "surface": "app",
  "platforms": ["all"],
  "summary": "Single-click a grid photo to select it; double-click to open it in Develop."
}
```

The ID matches the filename. `section`, `area`, `surface`, and `platforms` use
the enums in `release-notes/config.json`; `all` cannot be combined with an
individual platform. The summary excludes its area prefix because the renderer
adds that consistently.

For an `Added` fragment, include `"mcp": {"tool": "<name>", "test": "<Rust path>::<test_name>"}`.
The PR gate checks that the server lists and handles the tool and that the named
test exists in the agent or app bridge. If agent access is inappropriate, explain
why in `"mcp": {"reason": "<reason>"}`. This field stays out of published notes.

The paired passing review lives at
`release-notes/reviews/fragments/<issue-or-pr>.json`. Do not copy a prior
approval: the subject hashes bind it to the exact fragment and the release
context it was reviewed against. A rebase that changes the surrounding notes
can therefore require a fresh independent review.

## Sections and notability

- `Added` is a new user capability or supported workflow.
- `Changed` is an observable change to existing behavior, compatibility, or
  performance.
- `Fixed` is a defect users of an earlier release could encounter.
- `Removed` is a removed user capability or compatibility guarantee.
- `Known limitations` is a surprising constraint in shipped behavior that can
  materially affect installation or use.

An initial release describes the product that shipped. Do not include bugs
fixed before anybody received that release, internal enabling work, developer
diagnostics, or every merged implementation step.

Missing roadmap features are not limitations. Never mention planned work,
follow-ups, or promises about a later release.

## Platform language

Default to platform-neutral product language. Say `Trash/Recycle Bin`, `system
file browser`, or `app data` when the behavior exists on both supported
desktop platforms. For a change that also applies to iPad, use wording shared
by all affected platforms. Name Finder, Quick Look, Explorer, Gatekeeper, the
Files app, or another native surface only when the note is explicitly scoped
to that platform. Use `ios` for iPadOS in the fragment metadata. Scope desktop-
only behavior to `windows` and/or `macos` when it differs from iPadOS. The
canonical areas apply to both app interfaces, including iPad Photos (Library).
In the published summary, identify an iPad-only behavior explicitly as iPad
or iPadOS so the shared changelog is clear to desktop readers.

A platform-specific note is valid when the product behavior is genuinely
platform-specific, such as an installer warning. The fragment's `platforms`
field must agree with the prose. Internal TestFlight enabling work remains
outside release notes until the capability is actually available to testers.

## Semantic review

The authoring agent does not approve its own prose. After drafting a fragment,
give the packet from `scripts/release_notes.py review-packet` to an independent
LLM/editor in a fresh context. The editor reviews the entire release together
and returns the JSON response described by the packet.

The editor must check:

- user outcome and appropriate level of detail;
- whether the item is notable enough for release notes;
- correct section and canonical application area;
- redundancy with every other entry and with generated release caveats;
- platform assumptions and platform-specific terminology;
- roadmap language or claims not supported by the supplied facts;
- consistency of voice, terminology, sentence shape, and length.

A `revise` result must provide exact replacement prose for rewrites and merges,
or a concrete reason for omission. Apply the changes, generate a fresh packet,
and repeat until the independent review passes. Reviews are content-addressed;
any prose change makes the old approval stale.

## Examples

Prefer:

- `Compatibility: Read and write Lightroom image metadata using XMP sidecars.`
- `Performance: Develop controls remain responsive while editing large RAW files.`
- `Library: Remove photos from the library or move their files to Trash/Recycle Bin.`

Avoid implementation explanations, exhaustive field lists, platform-specific
examples presented as universal behavior, and statements about future work.
