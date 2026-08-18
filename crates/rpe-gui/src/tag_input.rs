//! The tag editor's unsubmitted-text buffer and its autocomplete state.
//!
//! These four pieces of state are only ever correct together: the buffer is
//! meaningless without the photo it was typed for, and the highlighted
//! suggestion index is meaningless once the buffer changes. Keeping them in
//! one type makes the owner check structural - [`TagInput::buffer_for`] is
//! the only way to reach the text, and it takes the [`AssetId`] whose editor
//! is rendering, so a stale buffer cannot leak onto a different photo.

use rpe_catalog::AssetId;

/// Maximum autocomplete suggestions offered at once.
const MAX_SUGGESTIONS: usize = 8;

/// Typed-but-not-yet-added text in the tag editor's add field, plus the
/// autocomplete state that only makes sense alongside it. Shared by the
/// Develop and Library placements since only one is ever visible at a time
/// (Library vs. Develop module).
#[derive(Default)]
pub(crate) struct TagInput {
    /// The unsubmitted text itself. Private: reachable only through
    /// [`Self::buffer_for`], which enforces the owner invariant.
    buffer: String,
    /// Which photo `buffer` was typed for. Navigating to a different photo
    /// (in either placement) must not carry unsubmitted text over to it, so
    /// [`Self::buffer_for`] clears the buffer whenever its `id` no longer
    /// matches this.
    owner: Option<AssetId>,
    /// Index into the tag editor's current autocomplete suggestion list
    /// highlighted by Up/Down. `TextEdit` claims arrow keys itself (cursor
    /// movement) before egui's own focus-navigation would ever see them, so
    /// reaching the suggestion list by arrow key needs this rather than
    /// real keyboard focus; Tab/Shift+Tab still reach it via egui's normal
    /// focus order. `None` when nothing is arrow-highlighted, so Enter
    /// submits the typed text as-is.
    suggestion_index: Option<usize>,
    /// Set when [`crate::keymap::Action::FocusTagField`] fires (#300);
    /// consumed by the tag editor on the next render to focus its add-tag
    /// field. A flag rather than calling `request_focus` directly from the
    /// keymap dispatch because the field's `egui::Id`/widget only exists
    /// inside `tag_editor`'s per-frame render, which may or may not run
    /// before the next frame depending on which module/panel is showing.
    want_focus: bool,
}

impl TagInput {
    /// The unsubmitted text for `id`, resetting the buffer (and its
    /// autocomplete highlight) first if it belongs to a different photo.
    /// The only way to reach the text, so the owner check cannot be skipped.
    pub(crate) fn buffer_for(&mut self, id: AssetId) -> &mut String {
        if self.owner != Some(id) {
            self.reset();
            self.owner = Some(id);
        }
        &mut self.buffer
    }

    /// Clears the buffer and forgets any arrow-key highlight. Keeps the
    /// owner: callers that clear after submitting are still on that photo.
    pub(crate) fn clear(&mut self) {
        self.buffer.clear();
        self.suggestion_index = None;
    }

    /// Clears buffer, highlight, and owner together - the single place the
    /// cluster is reset, so adding state here cannot leave a call site stale.
    fn reset(&mut self) {
        self.buffer.clear();
        self.suggestion_index = None;
        self.owner = None;
    }

    /// Takes the typed text, leaving the buffer empty and unhighlighted.
    pub(crate) fn take(&mut self) -> String {
        self.suggestion_index = None;
        std::mem::take(&mut self.buffer)
    }

    /// The arrow-highlighted suggestion index, if any.
    pub(crate) fn suggestion_index(&self) -> Option<usize> {
        self.suggestion_index
    }

    /// Drops a highlight that has fallen off the end of `len` suggestions.
    pub(crate) fn clamp_suggestion_index(&mut self, len: usize) {
        if self.suggestion_index.is_some_and(|i| i >= len) {
            self.suggestion_index = None;
        }
    }

    /// Forgets any arrow-key highlight (the buffer's text changed).
    pub(crate) fn clear_suggestion_index(&mut self) {
        self.suggestion_index = None;
    }

    /// Moves the highlight to the next suggestion, wrapping to the first.
    pub(crate) fn highlight_next(&mut self, len: usize) {
        self.suggestion_index = Some(match self.suggestion_index {
            Some(i) if i + 1 < len => i + 1,
            _ => 0,
        });
    }

    /// Moves the highlight to the previous suggestion, wrapping to the last.
    pub(crate) fn highlight_prev(&mut self, len: usize) {
        self.suggestion_index = Some(match self.suggestion_index {
            Some(0) | None => len - 1,
            Some(i) => i - 1,
        });
    }

    /// Arms the one-shot focus request (see [`Self::want_focus`]).
    pub(crate) fn request_focus(&mut self) {
        self.want_focus = true;
    }

    /// Consumes the one-shot focus request, reporting whether it was armed.
    pub(crate) fn take_focus_request(&mut self) -> bool {
        std::mem::take(&mut self.want_focus)
    }

    /// Whether a focus request is currently armed. Tests only.
    #[cfg(test)]
    pub(crate) fn focus_requested(&self) -> bool {
        self.want_focus
    }

    /// The current buffer without an owner check. Tests only - production
    /// code must go through [`Self::buffer_for`].
    #[cfg(test)]
    pub(crate) fn peek(&self) -> &str {
        &self.buffer
    }
}

/// Autocomplete candidates for `needle`: `known` tags matching it
/// case-insensitively as a substring, excluding ones the photo already
/// `owned`, capped at [`MAX_SUGGESTIONS`]. Pure, so it is unit-testable
/// without an egui harness.
pub(crate) fn suggestions(needle: &str, known: &[String], owned: &[String]) -> Vec<String> {
    let needle = needle.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    known
        .iter()
        .filter(|t| {
            t.to_ascii_lowercase().contains(&needle)
                && !owned.iter().any(|o| o.eq_ignore_ascii_case(t))
        })
        .take(MAX_SUGGESTIONS)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn empty_or_blank_needle_suggests_nothing() {
        let known = v(&["sunset", "beach"]);
        assert!(suggestions("", &known, &[]).is_empty());
        assert!(suggestions("   ", &known, &[]).is_empty());
    }

    #[test]
    fn matches_case_insensitive_substrings() {
        let known = v(&["Sunset", "beach", "sunrise"]);
        assert_eq!(suggestions("SUN", &known, &[]), v(&["Sunset", "sunrise"]));
        assert_eq!(suggestions("ea", &known, &[]), v(&["beach"]));
    }

    #[test]
    fn trims_the_needle() {
        let known = v(&["sunset"]);
        assert_eq!(suggestions("  sun  ", &known, &[]), v(&["sunset"]));
    }

    #[test]
    fn excludes_already_owned_tags_case_insensitively() {
        let known = v(&["sunset", "sunrise"]);
        assert_eq!(suggestions("sun", &known, &v(&["SUNSET"])), v(&["sunrise"]));
    }

    #[test]
    fn caps_at_max_suggestions() {
        let known: Vec<String> = (0..20).map(|i| format!("tag{i}")).collect();
        assert_eq!(suggestions("tag", &known, &[]).len(), MAX_SUGGESTIONS);
    }

    #[test]
    fn buffer_is_reset_when_a_different_photo_asks_for_it() {
        let a: AssetId = 1;
        let b: AssetId = 2;
        let mut input = TagInput::default();
        input.buffer_for(a).push_str("sunset");
        assert_eq!(input.peek(), "sunset");
        assert_eq!(input.buffer_for(b), "");
        assert_eq!(
            input.buffer_for(b),
            "",
            "and stays cleared for the new owner"
        );
    }

    #[test]
    fn buffer_survives_repeat_reads_by_the_same_photo() {
        let a: AssetId = 1;
        let mut input = TagInput::default();
        input.buffer_for(a).push_str("beach");
        assert_eq!(input.buffer_for(a), "beach");
    }

    #[test]
    fn switching_photos_drops_the_suggestion_highlight() {
        let a: AssetId = 1;
        let b: AssetId = 2;
        let mut input = TagInput::default();
        input.buffer_for(a).push_str("sun");
        input.highlight_next(3);
        assert_eq!(input.suggestion_index(), Some(0));
        input.buffer_for(b);
        assert_eq!(input.suggestion_index(), None);
    }

    #[test]
    fn highlight_wraps_in_both_directions() {
        let mut input = TagInput::default();
        input.highlight_next(2);
        assert_eq!(input.suggestion_index(), Some(0));
        input.highlight_next(2);
        assert_eq!(input.suggestion_index(), Some(1));
        input.highlight_next(2);
        assert_eq!(input.suggestion_index(), Some(0), "wraps to the first");
        input.highlight_prev(2);
        assert_eq!(input.suggestion_index(), Some(1), "wraps to the last");
        input.highlight_prev(2);
        assert_eq!(input.suggestion_index(), Some(0));
    }

    #[test]
    fn clamp_drops_an_out_of_range_highlight() {
        let mut input = TagInput::default();
        input.highlight_next(5);
        input.highlight_next(5);
        assert_eq!(input.suggestion_index(), Some(1));
        input.clamp_suggestion_index(2);
        assert_eq!(input.suggestion_index(), Some(1), "still in range");
        input.clamp_suggestion_index(1);
        assert_eq!(input.suggestion_index(), None);
    }

    #[test]
    fn take_empties_the_buffer_and_the_highlight() {
        let a: AssetId = 1;
        let mut input = TagInput::default();
        input.buffer_for(a).push_str("sunset");
        input.highlight_next(1);
        assert_eq!(input.take(), "sunset");
        assert_eq!(input.peek(), "");
        assert_eq!(input.suggestion_index(), None);
    }

    #[test]
    fn focus_request_is_one_shot() {
        let mut input = TagInput::default();
        assert!(!input.focus_requested());
        input.request_focus();
        assert!(input.focus_requested());
        assert!(input.take_focus_request());
        assert!(!input.take_focus_request(), "consumed exactly once");
    }
}
