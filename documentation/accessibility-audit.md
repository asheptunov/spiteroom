# Undo, keyboard and accessibility audit (0.6.0)

Audit for #527 of **Classic UI** (the default) and **New UI**. "Supported" means a headless test drives the step
with keys, clicks or drags and checks the result. "State only" means the test
calls the app for the step named, so its control has not been driven. A test
may still set up photos or open a dialog directly; the row says when it does.
No row was checked with a screen reader, at high
OS scaling or on macOS; [the desktop script](#desktop-candidate-check) covers
those.

Test files are in `crates/rpe-gui/src/`. `undo`, `focus`, `keyboard`, `names`
and `batch` stand for `a11y_undo_tests.rs`, `a11y_focus_tests.rs`,
`a11y_keyboard_tests.rs`, `a11y_names_tests.rs` and
`v2_library_history_tests.rs`. Tests in those five files run in both UIs unless
the row says otherwise.

## Undo boundaries

| Flow | Classic UI | New UI | Test |
| --- | --- | --- | --- |
| One settled slider drag is one step | Supported | Supported | `undo::a_settled_slider_drag_is_one_step_and_a_new_edit_drops_redo`, `undo::a_wandering_slider_drag_is_still_one_step` |
| New edit after undo discards redo | Supported | Supported | same as above |
| Rotation | Supported | Supported | `undo::rotation_is_one_step` |
| Crop, while the mode is open and after | State only | State only | `undo::a_crop_drag_is_one_step_while_the_mode_is_open_and_after_it_closes` sets the crop rectangle; the overlay is not dragged |
| Brush stroke and mask composition | State only | State only | `undo::a_brush_stroke_and_each_mask_component_are_one_step_each` calls the brush and mask actions |
| Switching photos | Supported | Supported | `undo::undo_never_crosses_a_photo_switch` |
| Switching Develop versions | State only | State only | `undo::undo_never_crosses_a_version_switch` creates and selects versions directly; its edits are real drags |
| Delete a version or snapshot | Defect: no undo (#533) | Defect: no undo (#533) | none |

## Changes to several photos

Library undo keeps the last 64 actions until the app closes. A photo changed
after the action keeps the newer value, and the status line names it.

| Flow | Classic UI | New UI | Test |
| --- | --- | --- | --- |
| Ratings on photos selected in Develop, undone in Library | Supported | Supported | `batch::a_batch_rating_is_one_undo_that_restores_each_photos_own_rating` |
| Flags and labels, same route | State only | State only | `batch_metadata_history_persists_mixed_values_and_branches` |
| Tags added in Library | Supported | State only | `batch::tagging_several_photos_in_classic_library_is_one_undo`; `batch_metadata_history_persists_mixed_values_and_branches` |
| Rate, flag or label with keys in Library | Supported | Not tested | `marks_apply_to_the_selection_and_one_undo_restores_each_value` (in `classic_grid_tests.rs`, Classic UI) |
| Ctrl+Z in Develop after a batch rating | Defect: it undoes a Develop edit (#557) | Defect (#557) | none |
| Later change reported as a conflict | Supported | Supported | `batch::batch_undo_keeps_a_later_change_and_reports_it` (makes the later change directly) |
| Add to a collection | Unavailable | Supported | `batch::adding_to_a_collection_is_one_undo_that_keeps_earlier_members` (the test opens the chooser and clicks a collection) |
| Remove from or delete a collection | Unavailable | Unavailable (#534) | none |
| Paste edits onto several photos | Unavailable | Supported | `batch::pasting_edits_onto_several_photos_is_one_undo` |
| Paste with progress, cancel or all-or-nothing saving (#325) | Unavailable | Unavailable | none. A failed paste stops, reports how many photos changed, and those can be undone. |
| Rename several photos | Pending #523 | Pending #523 | follow-up: one undo restores each file name, sidecar and catalog path; a taken name or moved file is reported |

## Focus and keyboard

| Flow | Classic UI | New UI | Test |
| --- | --- | --- | --- |
| Open, select, edit, undo, export, return without a pointer | Supported | Supported | `keyboard::open_select_edit_undo_export_and_return_without_a_pointer` |
| Arrow keys move within the grid | Supported: the selection moves | Supported: the cursor moves | `arrows_move_the_selection_by_the_real_rows_and_stop_at_the_edges` (in `classic_grid_tests.rs`); `gallery_arrows_range_and_open` |
| Dialogs keep shortcuts from the photo behind | Supported | Supported | `focus::an_open_dialog_keeps_photo_shortcuts_from_the_photo_behind_it` (opens each dialog directly) |
| Escape closes only the dialog | Supported | Supported | `focus::escape_closes_only_the_dialog_over_an_open_crop` (opens each dialog directly) |
| Focus returns after a dialog closes | State only | State only | `focus::closing_a_dialog_returns_focus_to_the_control_that_had_it` opens and closes the dialog directly |
| Tab stays inside Settings and Export | Supported | Supported | `lens::settings_keeps_tab_to_itself_and_reaches_its_subsections`, `lens::export_keeps_the_keyboard_and_returns_it_to_the_file_button` (New UI) |
| Back and Forward with Alt+Left and Alt+Right (Option on macOS) | Back from Develop only | Supported | `lens::alt_arrows_go_back_and_forward`, `lens::alt_left_is_ignored_while_typing_and_behind_a_dialog` |
| Lenses stay up while keys arrive, and Tab reaches all of them | No lenses | Supported | `lens::tab_and_shift_tab_reach_every_lens_from_a_faded_gallery`, `lens::tab_reaches_back_and_file_in_develop_and_the_controls_of_a_pinned_lens` |
| Keyboard focus is outlined | Toolkit default | Supported | `lens::keyboard_focus_is_ringed_on_painted_and_standard_controls_in_both_themes` (walks Settings) |
| Escape closes only the menu | Supported | Supported | `focus::escape_closes_a_menu_and_leaves_crop_mode_open` |
| Escape closes a panel opened from the keyboard | No panels | Supported | `keyboard::open_select_edit_undo_export_and_return_without_a_pointer` |
| Escape closes several panels in order | No panels | State only | `escape_closes_edit_before_pinned_scopes` |
| Text fields take editing keys and letters | Supported | Not tested | `focus::a_text_field_takes_editing_keys_and_shortcut_letters` |
| Escape in a text field only leaves it | Supported (tag field) | Not tested | `focus::escape_in_a_text_field_only_leaves_the_field` |
| Escape in a tag rename field | Supported | Not tested | `manage_tags_overlay_escape_cancels_rename_without_closing_window` (opens the dialog directly) |
| Arrows and Enter go to the focused control | Supported | Supported | `keyboard::open_select_edit_undo_export_and_return_without_a_pointer`, `focus::arrows_adjust_a_focused_slider_without_changing_photo` |
| Shortcut capture | Supported | Supported | `focus::shortcut_capture_takes_the_key_instead_of_the_app`, `keyboard::escape_cancels_key_capture_before_it_closes_settings` |
| A new shortcut that collides is refused | Supported | Supported | `keyboard::a_captured_shortcut_that_collides_is_refused_and_named` (records it with keys; saving is called directly) |
| A shipped default that yields to a saved one is announced | Unavailable (#423) | Unavailable (#423) | `new_default_yields_to_an_older_binding_and_keeps_other_customizations` covers the yield itself |

## Accessibility

| Flow | Classic UI | New UI | Test |
| --- | --- | --- | --- |
| Library and editor controls have names | Supported | Supported | `names::every_control_in_the_library_and_editor_has_a_name` |
| Thumbnails name label, rating and flag | Supported | Supported | `names::thumbnails_name_their_color_label_rating_and_flag` |
| Unavailable actions are announced as disabled | Supported | Supported | `names::unavailable_actions_are_exposed_as_disabled` |
| Color label without relying on color | Supported: hover text and name | Supported with the colorblind setting's initials, and by name | name only |
| Clipping indicator | Defect (#537) | Defect (#537) | none. Holding J shows clipping. |
| Mask coverage | Overlay tint; the mask list names each part | same | not checked for color vision |
| Reduced motion | Unavailable (#536) | State only; system preference ignored (#536) | `lens_magnet_is_local_and_respects_reduced_motion` |
| Interface size, separate from photo zoom | Unavailable (#413) | Supported | `larger_interface_keeps_photo_zoom_and_restores_classic_scale`, `size_shortcuts_do_not_zoom_the_photo` |

The keyboard-only test found no core workflow without a way through, so nothing
here blocks the release under the #524 rule. The "State only" rows and screen
reader results from the script below can change that.

## Desktop candidate check

About 20 minutes on copies of a few RAW files, in a new catalog. Do steps 1–6
in Classic UI, then switch to New UI in Settings and repeat them. Do not
touch the mouse or trackpad. Use Cmd for Ctrl on macOS.

1. **Open and select (3 min).** Import the copies. Reach a thumbnail with the
   arrow keys, select it, and open Develop.
2. **Edit and undo (3 min).** Tab to Exposure, press the arrow keys, then
   Ctrl+Z and Ctrl+Shift+Z. The photo must not change. Press R, then Escape.
3. **Batch (3 min).** Give two photos different ratings. In Develop, select all
   (Ctrl+A), press 3, return to Library and press Ctrl+Z. Each photo must get its
   own earlier rating back. In Library, select all, add a tag, and undo it.
4. **Dialogs (4 min).** Open Settings, About and Export from the File menu.
   With each open, press 5 and the arrows: the photo behind must not change.
   Escape must close only that dialog and put focus back.
5. **Text and shortcuts (2 min).** In a tag field type letters, digits,
   Backspace, arrows and Ctrl+Z; no rating or flag may change. In Settings,
   record a shortcut that is already used and check that saving names it.
6. **Export and return (2 min).** Export one photo and return to Library.
7. **Small window and scaling (2 min).** At the smallest window size, with OS
   scaling at 200% (Windows) or "Larger Text" (macOS), check that dialogs'
   buttons can be reached. In New UI, also set interface size to 200%:
   the photo's zoom level must not change.
8. **Screen reader (4 min).** With Narrator (Windows) or VoiceOver (macOS), Tab
   through Library and Develop. Thumbnails must read their name, color label,
   rating and flag; sliders their name and value; Undo its disabled state.

Record the commit, OS, scaling and any step that fails in #524.
