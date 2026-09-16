# Menu bar: custom, on both platforms

**Decision (#409, 2026-09-15): the top-level menu bar stays egui-drawn on
Windows and macOS. We do not adopt `NSMenu`, a Win32 menu bar, or a hybrid.**

This closes the question #409 asked and sequences the two issues that waited on
it: [#408](https://github.com/asheptunov/RawPhotoEditor/issues/408) becomes the
implementation of canonical press-drag-release behavior *in our own widget*, and
[#410](https://github.com/asheptunov/RawPhotoEditor/issues/410) is free to give
the module switcher its own band without waiting for the top strip to be vacated.

## Why not native

The hybrid option — a real macOS application menu, a custom bar on Windows — is
the one with genuine user-facing upside, and it is still the wrong trade today:

- **It buys one platform's fidelity at the cost of two codepaths.** macOS gets a
  menu that lives where Mac users expect it. Windows gains nothing (there is no
  system menu bar, and modern Windows apps draw their own). We would maintain
  and test two structurally different top-bar layouts to improve one of them.
- **Activation has to be routed back into the app.** A native menu item fires
  outside egui's frame loop, so every item needs a path into the same `Action`
  vocabulary `keymap.rs` already owns, plus a way to reflect enablement
  (`Export…` is disabled with no targets, `Delete Photo(s)…` only in Library)
  back out to the OS. That is a real abstraction in `platform.rs`, not glue.
- **It fights work already scheduled.** UI scaling (#413) and layout
  customizability (#27) both assume the chrome is ours to lay out and scale.
  Native chrome scales by the OS's rules and cannot be repositioned, so those
  two issues would have to grow a permanent "except the menu bar" case.
- **The cost it avoids is small and already owned.** The concrete complaint
  behind #409 is #408 — press-drag-release — which is a finite amount of
  pointer-state handling in one widget, on code we can test headlessly with
  `egui_kittest`. Native menus would fix it by deleting the widget, but they
  are not the only way to fix it.

## What we give up

macOS keeps an in-window menu bar, which reads as non-native there. That is a
real cost and we are accepting it knowingly, not overlooking it. If Mac becomes
a primary platform, revisit this — the decision is reversible, and the
`platform.rs` seam is where it would land.

## Consequences

- **#408 is implementation work, not a duplicate.** Press-on-open, drag-through
  highlighting, and release-outside-is-a-no-op are our widget's to implement.
- **The top strip is ours.** #410 does not need the menu bar to move off it; the
  module switcher gets its own band below the menu row.
- **No new dependency.** We do not take on `muda`, `objc2`, or direct Win32
  menu calls for this.
