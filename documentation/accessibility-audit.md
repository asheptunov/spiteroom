# Undo, keyboard and accessibility audit (0.6.0)

Audit for #527 of **Classic UI** (the default) and **New UI Preview** (labelled
Spiteroom 2.0 in the app). "Supported" means a headless test drives the flow and
compares the resulting state. No row was checked with a screen reader, at high
OS scaling or on macOS; [the desktop script](#desktop-candidate-check) covers
those.

Test files are in `crates/rpe-gui/src/`. `undo`, `focus`, `keyboard`, `names`
and `batch` stand for `a11y_undo_tests.rs`, `a11y_focus_tests.rs`,
`a11y_keyboard_tests.rs`, `a11y_names_tests.rs` and
`v2_library_history_tests.rs`. Tests in those five files run in both UIs unless
the row says otherwise.

## Undo boundaries

| Flow | Classic UI | New UI Preview | Test |
| --- | --- | --- | --- |
| One settled slider drag is one step | Supported | Supported | `undo::a_settled_slider_drag_is_one_step_and_a_new_edit_drops_redo`, `undo::a_wandering_slider_drag_is_still_one_step` |
| New edit after undo discards redo | Supported | Supported | same as above |
| Rotation | Supported | Supported | `undo::rotation_is_one_step` |
| Crop, while the mode is open and after | Supported | Supported | `undo::a_crop_drag_is_one_step_while_the_mode_is_open_and_after_it_closes` (sets the crop rectangle directly, not by dragging the overlay) |
| Brush stroke and mask composition | Supported | Supported | `undo::a_brush_stroke_and_each_mask_component_are_one_step_each` |
| Switching photos | Supported | Supported | `undo::undo_never_crosses_a_photo_switch` |
| Switching Develop versions | Supported | Supported | `undo::undo_never_crosses_a_version_switch` |
| Delete a version or snapshot | Defect: no undo (#533) | Defect: no undo (#533) | none |

## Changes to several photos

Library undo keeps the last 64 actions until the app closes. A photo changed
after the action keeps the newer value, and the status line names it.

| Flow | Classic UI | New UI Preview | Test |
| --- | --- | --- | --- |
| Ratings, flags, labels, tags | Supported | Supported | `batch::a_batch_rating_is_one_undo_that_restores_each_photos_own_rating`; `batch_metadata_history_persists_mixed_values_and_branches` (flags, tags) |
| Later change reported as a conflict | Supported | Supported | `batch::batch_undo_keeps_a_later_change_and_reports_it` |
| Add to a collection | Unavailable | Supported | `batch::adding_to_a_collection_is_one_undo_that_keeps_earlier_members` |
| Remove from or delete a collection | Unavailable | Unavailable (#534) | none |
| Paste edits onto several photos | Unavailable | Supported | `batch::pasting_edits_onto_several_photos_is_one_undo` |
| Paste with progress, cancel or all-or-nothing saving (#325) | Unavailable | Unavailable | none. A failed paste stops, reports how many photos changed, and those can be undone. |
| Rename several photos | Pending #523 | Pending #523 | follow-up: one undo restores each file name, sidecar and catalog path; a taken name or moved file is reported |

## Focus and keyboard

| Flow | Classic UI | New UI Preview | Test |
| --- | --- | --- | --- |
| Open, select, edit, undo, export, return without a pointer | Supported | Not verified: the test fails to Tab to Exposure | `keyboard::open_select_edit_undo_export_and_return_without_a_pointer` |
| Arrow keys move within the grid | Unavailable: Tab and Space (#535) | Supported | `gallery_arrows_range_and_open` |
| Dialogs keep shortcuts from the photo behind | Supported | Supported | `focus::an_open_dialog_keeps_photo_shortcuts_from_the_photo_behind_it` |
| Escape closes only the dialog | Supported | Supported | `focus::escape_closes_only_the_dialog_over_an_open_crop` |
| Focus returns after a dialog closes | Supported | Supported | `focus::closing_a_dialog_returns_focus_to_the_control_that_had_it` |
| Tab stays inside a dialog | Defect (#538) | Defect (#538) | none |
| Escape closes only the menu | Supported | Supported | `focus::escape_closes_a_menu_and_leaves_crop_mode_open` |
| Escape closes lenses in order | No lenses | Supported | `all_panel_lenses_respond_to_hover_and_escape`, `escape_closes_edit_before_pinned_scopes` |
| Text fields take editing keys and letters | Supported | Supported | `focus::a_text_field_takes_editing_keys_and_shortcut_letters` |
| Escape in a text field only leaves it | Supported (tag field) | Not tested | `focus::escape_in_a_text_field_only_leaves_the_field` |
| Rename fields | Supported (tags) | Supported (tags) | `manage_tags_overlay_escape_cancels_rename_without_closing_window` |
| Arrows, Space and Enter go to the focused control | Supported | Supported (arrows) | `focus::arrows_adjust_a_focused_slider_without_changing_photo`, `focus::enter_on_a_focused_button_presses_it_without_committing_the_crop` (Classic UI) |
| Shortcut capture | Supported | Supported | `focus::shortcut_capture_takes_the_key_instead_of_the_app`, `keyboard::escape_cancels_key_capture_before_it_closes_settings` |
| A new shortcut that collides is refused | Supported | Supported | `keyboard::a_captured_shortcut_that_collides_is_refused_and_named` |
| A shipped default that yields to a saved one is announced | Unavailable (#423) | Unavailable (#423) | `new_default_yields_to_an_older_binding_and_keeps_other_customizations` covers the yield itself |

## Accessibility

| Flow | Classic UI | New UI Preview | Test |
| --- | --- | --- | --- |
| Library and editor controls have names | Supported | Supported | `names::every_control_in_the_library_and_editor_has_a_name` |
| Thumbnails name label, rating and flag | Supported | Supported | `names::thumbnails_name_their_color_label_rating_and_flag` |
| Unavailable actions are announced as disabled | Supported | Supported | `names::unavailable_actions_are_exposed_as_disabled` |
| Color label without relying on color | Supported: hover text and name | Supported with the colorblind setting's initials, and by name | name only |
| Clipping indicator | Defect (#537) | Defect (#537) | none. Holding J shows clipping. |
| Mask coverage | Overlay tint; the mask list names each part | same | not checked for color vision |
| Reduced motion | Unavailable (#536) | Supported as a setting; system preference ignored (#536) | `lens_magnet_is_local_and_respects_reduced_motion` |
| Interface size, separate from photo zoom | Unavailable (#413) | Supported | `larger_interface_keeps_photo_zoom_and_restores_classic_scale`, `size_shortcuts_do_not_zoom_the_photo` |

The keyboard-only workflow in New UI Preview is not yet verified. Classic UI,
the default, has no known core workflow without an accessible way through. Screen reader results from
the script below can change that.

## Desktop candidate check

About 20 minutes on copies of a few RAW files, in a new catalog. Do steps 1–6
in Classic UI, then switch to New UI Preview in Settings and repeat them. Do not
touch the mouse or trackpad. Use Cmd for Ctrl on macOS.

1. **Open and select (3 min).** Import the copies. Reach a thumbnail (Tab in
   Classic UI, arrows in New UI Preview), select it, and open Develop.
2. **Edit and undo (3 min).** Tab to Exposure, press the arrow keys, then
   Ctrl+Z and Ctrl+Shift+Z. The photo must not change. Press R, then Escape.
3. **Batch (3 min).** In Library, select all, press 3, undo. Each photo must get
   its own earlier rating back.
4. **Dialogs (4 min).** Open Settings, About and Export from the File menu.
   With each open, press 5 and the arrows: the photo behind must not change.
   Escape must close only that dialog and put focus back.
5. **Text and shortcuts (2 min).** In a tag field type letters, digits,
   Backspace, arrows and Ctrl+Z; no rating or flag may change. In Settings,
   record a shortcut that is already used and check that saving names it.
6. **Export and return (2 min).** Export one photo and return to Library.
7. **Small window and scaling (2 min).** At the smallest window size, with OS
   scaling at 200% (Windows) or "Larger Text" (macOS), check that dialogs'
   buttons can be reached. In New UI Preview, also set interface size to 200%:
   the photo's zoom level must not change.
8. **Screen reader (4 min).** With Narrator (Windows) or VoiceOver (macOS), Tab
   through Library and Develop. Thumbnails must read their name, color label,
   rating and flag; sliders their name and value; Undo its disabled state.

Record the commit, OS, scaling and any step that fails in #524.
