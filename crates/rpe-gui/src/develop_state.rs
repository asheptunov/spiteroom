//! The Develop edit buffer and its version-scoped selection state (#393).
//!
//! # Why this type exists
//!
//! `working` (the edit buffer) and the crop/mask session that an open canvas
//! overlay holds are **two copies of one fact**. Commit `4958a84` shipped
//! because of exactly that: undo inside crop mode mutated `working.crop` while
//! the open overlay still held its own `crop`, and the overlay then wrote the
//! stale rect back over the undone one.
//!
//! That bug was fixed by *adding a call* — `sync_crop_edit` — rather than by
//! making the bad state unrepresentable. `git log -S` then shows the
//! `sync_crop_edit`/`sync_mask_edit` pair being re-added by every later feature
//! that opened a new mutation path: history restore (`2c7bc36`), snapshots
//! (`4349f6f`), versions (`3a90024`), and again in unmerged presets work
//! (`83259e6`). **A fix that must be reapplied once per feature is a recurring
//! tax, not a fix.**
//!
//! So this type does not expose `working` for wholesale assignment. Replacing
//! the edit buffer goes through [`DevelopVersionState::replace_working`], which
//! takes `&mut CanvasMode` and performs the resync **as part of the same
//! operation**. The next feature that opens a new mutation path cannot forget
//! the sync, because there is no way to spell the replacement without handing
//! over the canvas the sync needs.
//!
//! # Why the duplicate copy is still there
//!
//! Deleting `CropEdit::crop` outright was considered and rejected on two
//! grounds, both structural rather than stylistic:
//!
//! 1. **The types are genuinely different.** `working.crop` is `Option<Crop>`,
//!    where `None` means "no crop, render passthrough" — `settings_crop`
//!    deliberately collapses a full-frame unrotated rect to `None`. An open
//!    crop session must hold a *total* `Crop`: the user can drag the rect out
//!    to the full frame and keep dragging, a state `working.crop` cannot
//!    represent distinctly from "never cropped".
//! 2. **`entered` must survive the session.** Esc reverts to the crop that was
//!    active when the mode opened, so the session must retain a second value
//!    regardless.
//!
//! Keeping the storage but removing the *unguarded assignment* gets the safety
//! property the issue wants without regressing Lightroom-parity undo
//! granularity inside crop mode.

use crate::{CanvasMode, DevelopAction, EditHistory};
use rpe_catalog::{
    AssetId, DevelopHistoryId, DevelopSnapshot, DevelopSnapshotId, DevelopVersion,
    DevelopVersionId, HistoryStep,
};
use rpe_core::DevelopSettings;

/// The Develop edit buffer, the version it belongs to, and the version-scoped
/// selection state that must be cleared whenever either changes.
///
/// `working` is private on purpose: see the module docs. Read it with
/// [`Self::working`], mutate individual fields with [`Self::working_mut`], and
/// swap the whole buffer with [`Self::replace_working`].
#[derive(Default)]
pub struct DevelopVersionState {
    /// Develop adjustments for the active asset (the edit buffer).
    working: DevelopSettings,
    pub working_id: Option<AssetId>,
    /// The Develop version currently edited (Primary unless the user switched
    /// to an alternative, #276).
    pub working_version: Option<DevelopVersionId>,
    /// Undo/redo of `working` for the active asset. Reset whenever the active
    /// Develop version changes (photo switch or an explicit version
    /// switch/create/delete, #276) — an undo/redo stack never crosses either
    /// boundary.
    pub history: EditHistory,
    /// The active version's durable newest-first History, without the settings
    /// each step saved: those are read when a step is restored.
    pub develop_history: Vec<HistoryStep>,
    /// Named immutable Develop milestones for the active version.
    pub develop_snapshots: Vec<DevelopSnapshot>,
    /// Every Develop version of the active asset (Primary first, then
    /// alternatives by ordinal), backing the Versions-mode picker (#276).
    pub develop_versions: Vec<DevelopVersion>,
    pub selected_history: Option<DevelopHistoryId>,
    /// Entry whose restore failed and remains available for an immediate retry.
    pub pending_restore: Option<DevelopHistoryId>,
    /// The confirmation belongs to one photo and one Develop version.
    pub(crate) process_prompt: Option<crate::ui_process::Prompt>,
    /// Snapshot currently being renamed, together with the text typed for it.
    /// One field rather than an id plus a loose `String` on `RpeApp`: the two
    /// were halves of one fact, and nothing stopped the buffer being read
    /// against a different snapshot. See [`RenameBuffer`].
    pub snapshot_rename: RenameBuffer<DevelopSnapshotId>,
    /// Version currently being renamed in the picker, if any, together with
    /// the text typed for it. See [`RenameBuffer`].
    pub version_rename: RenameBuffer<DevelopVersionId>,
    /// Pending Primary deletion tied to the asset and the explicitly chosen
    /// surviving replacement. Kept in app state so a catalog switch drops it.
    pub primary_delete: Option<PrimaryDeletePrompt>,
}

#[derive(Clone, Copy)]
pub(crate) struct PrimaryDeletePrompt {
    pub asset_id: AssetId,
    pub primary_id: DevelopVersionId,
    pub primary_ordinal: i64,
    pub replacement_id: Option<DevelopVersionId>,
    pub replacement_ordinal: Option<i64>,
}

/// An in-progress rename: *which* thing is being renamed and the text typed
/// for it, as one value.
///
/// The id and its input buffer are two halves of one fact. Held apart — as
/// `snapshot_rename_id` on this type and `snapshot_rename_input` on `RpeApp`
/// were — a caller can read the text while the target has already moved on,
/// which is the `tag_input`/`tag_input_owner` defect class (#387) in a second
/// place. So `target` and `buffer` are private and the text is reachable only
/// through [`Self::buffer_for`], which takes the id the caller is rendering
/// for and re-seeds the buffer if it belongs to a different target.
///
/// Generic over the id type so the snapshot and version pickers share one
/// implementation instead of two hand-written pairs that can drift.
pub struct RenameBuffer<Id> {
    /// Which item the rename is for, or `None` when no rename is in progress.
    target: Option<Id>,
    /// The typed replacement name. Private: reachable only through
    /// [`Self::buffer_for`], which enforces the target invariant.
    buffer: String,
}

// Hand-written: `#[derive(Default)]` would demand `Id: Default`, which the
// catalog's id types need not implement, and "no rename in progress" is
// representable for every `Id`.
impl<Id> Default for RenameBuffer<Id> {
    fn default() -> Self {
        Self {
            target: None,
            buffer: String::new(),
        }
    }
}

impl<Id: Copy + PartialEq> RenameBuffer<Id> {
    /// Begin renaming `id`, seeding the buffer with its `current_name`.
    pub fn begin(&mut self, id: Id, current_name: &str) {
        self.target = Some(id);
        self.buffer.clear();
        self.buffer.push_str(current_name);
    }

    /// Abandon any in-progress rename, dropping the typed text with it —
    /// Cancel, a successful save, and a photo/version switch all land here, so
    /// a later rename can never open onto the previous target's leftovers.
    pub fn cancel(&mut self) {
        self.target = None;
        self.buffer.clear();
    }

    /// The item being renamed, if any. Tests only — picker rows ask
    /// [`Self::is_renaming`] about the specific row they are drawing.
    #[cfg(test)]
    pub fn target(&self) -> Option<Id> {
        self.target
    }

    /// Whether `id` is the item currently being renamed.
    pub fn is_renaming(&self, id: Id) -> bool {
        self.target == Some(id)
    }

    /// The typed replacement name for `id`, clearing the buffer first if it
    /// was typed for a *different* target. The only way to reach the text, so
    /// the target check cannot be skipped and a stale buffer cannot be saved
    /// onto the wrong snapshot or version.
    pub fn buffer_for(&mut self, id: Id) -> &mut String {
        if self.target != Some(id) {
            self.target = Some(id);
            self.buffer.clear();
        }
        &mut self.buffer
    }

    /// The typed text without a target check. Tests only — production code
    /// must go through [`Self::buffer_for`].
    #[cfg(test)]
    pub fn peek(&self) -> &str {
        &self.buffer
    }
}

impl DevelopVersionState {
    /// The edit buffer, for reading.
    pub fn working(&self) -> &DevelopSettings {
        &self.working
    }

    /// The edit buffer, for in-place field mutation (slider drags, mask edits).
    ///
    /// This is the *incremental* path: the caller is editing a field the open
    /// overlay is itself driving, so no resync is owed. Wholesale replacement
    /// — undo, redo, restore, reset, version load — must go through
    /// [`Self::replace_working`] instead, which cannot skip the resync.
    pub fn working_mut(&mut self) -> &mut DevelopSettings {
        &mut self.working
    }

    /// Replace the whole edit buffer **and** bring any open crop/mask overlay
    /// back in line with it, as one operation.
    ///
    /// This is the structural replacement for the `sync_crop_edit` /
    /// `sync_mask_edit` call pairs. Every wholesale mutation of `working`
    /// routes through here, and because the resync needs `&mut CanvasMode`,
    /// the caller physically cannot perform the replacement while omitting it.
    pub fn replace_working(&mut self, next: DevelopSettings, canvas: &mut CanvasMode) {
        self.working = next;
        self.resync_canvas(canvas);
    }

    /// Bring an open crop/mask overlay back in line with the current `working`.
    ///
    /// Formerly `RpeApp::sync_crop_edit` + `RpeApp::sync_mask_edit`, whose doc
    /// comments are preserved on the two arms below.
    fn resync_canvas(&self, canvas: &mut CanvasMode) {
        match canvas {
            // Mirror `working.crop` back into an open crop-mode session:
            // undo/redo (or a develop reset) can change the crop out from
            // under the overlay, which must follow rather than write the stale
            // rect back. Any in-progress drag is dropped — its base state no
            // longer exists. This is the `4958a84` failure mode.
            CanvasMode::Crop(edit) => {
                edit.crop = self.working.crop.unwrap_or_default();
                edit.active = None;
            }
            // Keep the active-mask index valid after an undo/redo/reset
            // changed `working.masks` out from under the session; drop any
            // in-progress stroke and the stale overlay cache.
            CanvasMode::Mask(edit) => {
                let n = self.working.masks.len();
                edit.review = Default::default();
                edit.painting = false;
                edit.handle_drag = None;
                edit.overlay = None;
                edit.active = if n == 0 {
                    None
                } else {
                    Some(edit.active.map_or(n - 1, |i| i.min(n - 1)))
                };
                edit.active_component = 0;
            }
            CanvasMode::Edit | CanvasMode::Versions => {}
        }
    }

    /// Resync an open overlay after an in-place mutation that *did* change the
    /// mask list — currently only "delete the active mask", where the session
    /// itself drove the change but its own index is now out of range.
    pub fn resync_masks(&mut self, canvas: &mut CanvasMode) {
        self.resync_canvas(canvas);
    }

    /// Clear the version-scoped selection state: the History selection, the
    /// failed-restore retry, and the two in-progress rename buffers.
    ///
    /// Replaces the four-field block that was hand-maintained in **two** places
    /// (`sync_working` and `finish_version_change`) and had to be extended by
    /// hand whenever a field joined the cluster.
    pub fn clear_version_selection(&mut self) {
        // A running upgrade needs its dialog until it ends.
        self.process_prompt.take_if(|p| !p.upgrading());
        self.selected_history = None;
        self.pending_restore = None;
        self.snapshot_rename.cancel();
        self.version_rename.cancel();
    }

    /// Clear everything scoped to the outgoing photo: the loaded version lists
    /// plus the version-scoped selection state above.
    ///
    /// Replaces `sync_working`'s nine-field hand clear. A field added to this
    /// type is cleared here once, rather than at every call site that switches
    /// photos.
    pub fn clear_for_photo_switch(&mut self, active: Option<AssetId>, develop: DevelopSettings) {
        self.working = develop;
        self.working_id = active;
        self.working_version = None;
        self.develop_history.clear();
        self.develop_snapshots.clear();
        self.develop_versions.clear();
        self.clear_version_selection();
    }

    /// Reset session undo/redo to the current buffer — session undo/redo never
    /// crosses a photo switch or a Develop version switch (#276): an undo
    /// issued right after switching must never undo the previous photo's or
    /// version's last change.
    pub fn reset_edit_history(&mut self) {
        self.history = EditHistory {
            asset: self.working_id,
            version: self.working_version,
            settled: self.working.clone(),
            undo: Vec::new(),
            redo: Vec::new(),
            run: None,
            pending_action: DevelopAction::Auto,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The invariant this type exists for: text typed for one target can
    /// never be read back against another. Previously the id lived on
    /// `DevelopVersionState` and the buffer on `RpeApp`, so nothing tied
    /// them together (#394, the #387 `tag_input_owner` defect class).
    #[test]
    fn buffer_is_reset_when_a_different_target_asks_for_it() {
        let mut rename = RenameBuffer::<u32>::default();
        rename.begin(1, "Checkpoint");
        assert_eq!(rename.buffer_for(1), "Checkpoint");

        assert_eq!(rename.buffer_for(2), "", "stale text cannot leak across");
        assert_eq!(rename.target(), Some(2));
        assert_eq!(rename.buffer_for(2), "", "and stays cleared");
    }

    #[test]
    fn buffer_survives_repeat_reads_by_the_same_target() {
        let mut rename = RenameBuffer::<u32>::default();
        rename.begin(7, "Checkpoint");
        rename.buffer_for(7).push_str(" two");
        assert_eq!(rename.buffer_for(7), "Checkpoint two");
    }

    /// Starting a rename on a second target re-seeds from that target's own
    /// name rather than carrying the first one's edits over.
    #[test]
    fn begin_reseeds_rather_than_appending() {
        let mut rename = RenameBuffer::<u32>::default();
        rename.begin(1, "First");
        rename.buffer_for(1).push_str(" edited");
        rename.begin(2, "Second");
        assert_eq!(rename.buffer_for(2), "Second");
    }

    /// Cancel drops the target and the text together, so a later rename
    /// never opens onto the previous one's leftovers.
    #[test]
    fn cancel_clears_target_and_buffer_together() {
        let mut rename = RenameBuffer::<u32>::default();
        rename.begin(1, "Checkpoint");
        rename.cancel();
        assert_eq!(rename.target(), None);
        assert_eq!(rename.peek(), "");
        assert!(!rename.is_renaming(1));
        assert_eq!(rename.buffer_for(1), "");
    }

    #[test]
    fn is_renaming_only_matches_the_current_target() {
        let mut rename = RenameBuffer::<u32>::default();
        assert!(!rename.is_renaming(1));
        rename.begin(1, "Checkpoint");
        assert!(rename.is_renaming(1));
        assert!(!rename.is_renaming(2));
    }

    /// Both rename buffers are version-scoped state: a photo or version
    /// switch abandons them, text included.
    #[test]
    fn clearing_version_selection_abandons_both_renames() {
        let mut state = DevelopVersionState::default();
        state.snapshot_rename.begin(1, "snapshot draft");
        state.version_rename.begin(2, "version draft");

        state.clear_version_selection();

        assert_eq!(state.snapshot_rename.target(), None);
        assert_eq!(state.snapshot_rename.peek(), "");
        assert_eq!(state.version_rename.target(), None);
        assert_eq!(state.version_rename.peek(), "");
    }
}
