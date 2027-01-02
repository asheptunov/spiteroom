#!/usr/bin/env python3
"""Collect repeatable functional parity evidence without promoting registry status."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import time
import tempfile
import uuid
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

from check_parity import ROOT, PARITY, PARITY_HEADER, read_csv


@dataclass(frozen=True)
class Check:
    name: str
    capabilities: tuple[str, ...]
    manifest: str
    suite: str
    tests: tuple[str, ...]
    evidence: str
    raw_fixture: bool = False


BRIDGE = "ios/bridge/Cargo.toml"
TABLET = "ios/rust/Cargo.toml"
CORE = "crates/rpe-core/Cargo.toml"
CHECKS = (
    Check("managed-guard", ("CAT-05",), BRIDGE,
          "catalog_roundtrip", ("managed_catalog_creation_respects_shared_release_guard",),
          "Released writer refuses experimental managed catalog format 11."),
    Check("roundtrip", ("CAT-06", "IMP-03", "DEV-04"), BRIDGE,
          "catalog_roundtrip", ("scoped_import_query_edit_render_and_desktop_reopen",),
          "Experimental schema 11 prerequisite: generated DNG, desktop reopen, lease and pixel comparison. Released drive handoff requires application acceptance."),
    Check("resolver", ("CAT-06", "CAT-07", "CAT-08", "IMP-01", "IMP-06"), BRIDGE,
          "resolver", ("enumeration_is_sorted_deduplicated_and_skips_hidden_imports",
                       "original_symlink_cannot_escape_originals_even_inside_grant",
                       "missing_original_is_not_a_successful_lease",
                       "cancellation_during_later_grant_discards_earlier_success_and_releases_all",
                       "cancellation_during_directory_acquisition_returns_no_partial_enumeration"),
          "Generated directories: scoped enumeration, errors, cancellation and leases."),
    Check("lifecycle", ("PLAT-04", "CAT-06"), BRIDGE, "lifecycle",
          ("lifecycle_cancels_and_rejects_late_completion",
           "read_holds_lease_until_worker_finishes_despite_background",
           "successful_failed_and_refused_reads_release_acquired_leases_only",
           "attachment_and_memory_pressure_cancel_bound_work"),
          "Synthetic lifecycle and lease transitions."),
    Check("catalog", ("CAT-01", "CAT-02", "CAT-05", "CAT-06", "CAT-07", "CAT-08", "IMP-03", "META-01", "META-02",
                      "META-03", "HIST-01", "HIST-02", "MASK-12"), TABLET, "catalog_session",
          ("old_registry_imports_into_shared_catalog_then_rebinds_edits_and_culling",
           "stale_grant_fails_migration_without_deleting_legacy_binding",
           "durable_edit_history_reconstructs_undo_redo_and_preserves_other_controls",
           "fresh_local_catalog_uses_released_v2_recipe_and_preserves_mask_on_desktop",
           "existing_v1_local_catalog_keeps_its_import_process",
           "same_path_different_bytes_cannot_replace_an_existing_photo",
           "launch_reconciliation_preserves_hidden_photos_and_explicit_import_restores"),
          "Released-format generated DNG catalog: migration, metadata, history, persisted masks and exact desktop pixels."),
    Check("catalog-backup", ("CAT-04",), TABLET, "catalog_session",
          ("restore_preserves_versions_history_registry_and_newer_originals_at_every_commit_boundary",
           "damaged_backup_is_refused_before_creating_restore_intent",
           "pending_publication_or_unmatched_registry_blocks_backup_but_empty_marker_does_not",
           "restored_resource_is_verified_and_merged_with_newer_resources",
           "storage_full_before_intent_preserves_current_catalog_and_cleans_only_owned_work",
           "nonempty_catalog_with_missing_registry_cannot_be_backed_up",
           "pending_develop_recovery_blocks_backup_and_restore_until_resolved",
           "create_online_keeps_primary_connection_and_captures_committed_edits",
           "dangling_resource_links_are_refused_before_restore_commit",
           "backup_counts_missing_bindings_and_preserves_all_catalog_rows",
           "catalog_backup_and_restore_controls_confirm_and_cancel_at_compact_and_wide_sizes"),
          "Local synthetic SQLite snapshots, private registry, restore commit interruptions, rollback, immutable resources and confirmation controls."),
    Check("catalog-removal", ("LIB-13",), TABLET, "catalog_session",
          ("removal_retains_hidden_sibling_bindings_then_recovers_all_grants_and_edits_from_backup",
           "removal_resumes_at_each_install_boundary_and_discards_unpublished_stage",
           "removal_leaving_unbound_photos_retains_a_valid_empty_registry_and_can_restore",
           "removal_refuses_missing_selection_pending_recovery_and_unresolved_grant",
           "removal_refuses_storage_full_before_publishing_and_preserves_originals",
           "removal_refuses_pending_published_copy_before_any_catalog_change",
           "removal_retries_completion_marker_sync_after_both_stores_are_installed",
           "finalizing_checksum_failure_blocks_worker_and_startup_and_preserves_recovery",
           "acknowledged_cleanup_remnant_accepts_later_catalog_edits",
           "removed_managed_photo_is_not_recovered_at_launch_and_can_be_explicitly_reimported",
           "remove_confirmation_cancels_and_captures_selected_ids_at_compact_and_wide_sizes",
           "single_photo_confirmation_has_reachable_footer_and_keyboard_cancel_in_short_landscape",
           "removal_error_before_publication_keeps_gallery_context_for_retry",
           "failed_replacement_recovery_leaves_gallery_closed"),
          "Generated catalogs: exact row removal, preserved originals, frame-aware grants, interruptions, rollback, explicit reimport and confirmation controls."),
    Check("completed-copy-recovery", ("CAT-04", "IMP-03"), TABLET, "card_copy",
          ("completed_copy_without_registry_binding_is_not_recovered",),
          "A managed original outside the restored catalog is not reimported without a pending publication marker."),
    Check("files-selection", ("IMP-01", "SYS-10", "SYS-11"), TABLET,
          "files_selection", ("picker_and_drop_hold_admission_until_the_result_is_consumed",),
          "Synthetic picker/drop callback admission, duplicate completion and cancellation."),
    Check("rename-original", ("LIB-14",), TABLET, "catalog_session",
          ("original_rename_resumes_after_each_boundary_under_relocated_root",
           "original_rename_rejects_collisions_and_changed_bytes_before_any_move",
           "backup_from_before_rename_restores_current_managed_binding_and_keeps_backup_immutable",
           "pending_rename_refuses_replaced_or_missing_family_and_blocks_catalog_backup",
           "external_only_original_and_symbolic_link_are_never_renamed",
           "copied_private_family_refuses_ambiguous_and_substituted_paths",
           "completed_rename_receipt_recovers_final_sync_and_prevents_false_success",
           "rename_failure_without_publication_is_refused_and_lost_receipt_blocks_library",
           "rename_requires_one_local_original_and_explicit_confirmation",
           "rename_confirmation_owns_filename_text_and_blocks_custom_cull_shortcuts"),
          "Generated private originals: hash verification, both sidecar conventions, full roll, collision and interruption replay across moved or copied roots, durable completion, backup recovery, compact/wide confirmation."),
    Check("rename-export-name", ("LIB-14",), TABLET, "render_worker",
          ("catalog_export_names_use_resolved_original_and_roll_frame",),
          "Export basename follows the currently resolved original and a separate RAW frame suffix."),
    Check("copy-destination", ("LIB-15",), TABLET, "files_selection",
          ("copy_destination_is_single_use_and_never_a_photo_import",),
          "Dedicated one-folder picker result, cancellation, retry and import/drop isolation."),
    Check("copy-originals", ("LIB-15",), TABLET, "copy_originals",
          ("same_folder_roll_dedup_suffix_hash_timestamp_and_catalog_invariance",
           "damaged_source_and_disappearing_destination_report_partial_copy",
           "cancelling_during_next_destination_acquisition_preserves_only_completed_copy",
           "low_space_errors_identify_where_to_free_storage",
           "unsupported_folders_and_permission_errors_explain_recovery",
           "refused_destination_scope_never_writes_a_file",
           "a_staged_file_with_unexpected_bytes_is_never_published"),
          "Generated DNGs: byte and timestamp checks, one copy per roll, suffix collisions, catalog invariance, destination removal, cancellation and storage failures."),
    Check("gallery", ("LIB-01", "LIB-02"), TABLET, "gallery_thumbs",
          ("only_the_latest_viewport_is_queued_and_old_results_are_discarded",
           "cache_capacity_and_source_rebind"), "Synthetic thumbnail queue/cache."),
    Check("input", ("DEV-01", "DEV-02", "DEV-08", "DEV-13", "HIST-01"), TABLET, "interaction",
          ("native_zoom_uses_one_display_pixel_per_raw_pixel",
           "adjacent_tiles_share_edges_at_fractional_zoom",
           "pinch_keeps_the_same_source_point_under_the_moving_anchor",
           "trackpad_pan_moves_the_photo_against_the_scroll_vector",
           "displaying_a_fractional_as_shot_value_does_not_edit_it",
           "gestures_reset_and_branching",
           "wheel_band_selection_drag_and_fine_steps_share_history",
           "grading_lens_and_reset_are_reachable_at_tablet_sizes"), "Host input, viewport and history logic."),
    Check("keyboard-shortcuts", ("SYS-01", "SYS-02", "LIB-04", "META-01", "META-02", "META-03",
                                 "DEV-01", "GEO-01", "GEO-02", "GEO-05", "MASK-04", "HIST-01"), TABLET, "interaction",
          ("supported_defaults_can_be_applied_and_system_keys_are_unavailable",
           "rebind_uses_context_and_consumes_key_text_once_and_retains_widget_events",
           "newly_supported_defaults_yield_to_saved_bindings",
           "rebind_conflict_save_reopen_and_reset_default_in_the_editor",
           "escape_only_cancels_capture_and_unavailable_shortcut_can_be_retried",
           "capture_and_apply_are_reachable_with_pointer_and_keyboard",
           "shortcut_editor_renders_at_supported_viewport_sizes",
           "command_sections_name_only_the_supported_surfaces",
           "develop_raw_shortcuts_wait_for_persistent_popup_to_close",
           "crop_raw_escape_belongs_to_the_persistent_popup_first",
           "gallery_mark_shortcuts_respect_open_popup",
           "native_key_commands_enter_raw_input_as_balanced_key_events",
           "canvas_commands_are_consumed_before_focus_but_text_fields_keep_arrows",
           "brush_character_keys_are_scoped_to_the_canvas_and_brush_tool",
           "metadata_shortcuts_consume_keys_and_text_once_only_with_canvas_focus",
           "crop_keys_use_canvas_focus_and_consume_only_the_matched_event"),
          "Shared semantic defaults, supported key capture, scoped command routing, conflict rejection, atomic preference reopen and reset, host modal controls."),
    Check("review-keyboard", ("SYS-01", "LIB-12"), TABLET, "gallery_inspection",
          ("review_keyboard_respects_focused_navigation_and_allows_marks",
           "raw_review_repeat_cannot_mark_the_next_photo_before_release",
           "review_raw_commands_wait_for_persistent_popup_to_close",
           "review_freezes_filtered_order_and_undo_restores_photo_and_cursor"),
          "Generated review catalog, frozen selection, keyboard focus, repeated decision suppression and undo."),
    Check("metadata", ("META-01", "META-02", "META-03", "META-04", "META-05"), TABLET, "interaction",
          ("info_reads_offline_catalog_details_and_saves_metadata_independently",
           "compact_info_organize_controls_and_clear_are_reachable",
           "metadata_shortcuts_consume_keys_and_text_once_only_with_canvas_focus",
           "the_bundled_map_puts_land_and_sea_where_they_belong"),
          "Offline catalog details, local map rendering, host dialog interactions, culling and tag persistence."),
    Check("manage-tags", ("META-04",), TABLET, "gallery_scopes",
          ("catalog_tag_management_confirms_global_rename_merge_and_delete",),
          "Synthetic catalog: catalog-wide tag rename, merge, delete and cancellation."),
    Check("auto-mask-controls", ("MASK-05",), TABLET, "interaction",
          ("auto_mask_switch_supports_touch_and_keyboard_at_tablet_panel_widths",
           "auto_mask_is_a_per_stroke_option_with_independent_history_and_coverage",
           "completed_stroke_reopens_from_catalog_and_undo_restores_empty_mask_list"),
          "Touch-sized switch, keyboard activation, stroke snapshots, history and reopened catalog."),
    Check("auto-mask-overlay", ("MASK-05", "MASK-10", "MASK-12"), TABLET, "render_worker",
          ("auto_mask_edge_and_erase_render_with_bounded_fit_coverage",),
          "Generated RAW: Auto Mask paint and erase across a hard edge, bounded exact coverage and recipe replay."),
    Check("proof-controls", ("DEV-22",), TABLET, "interaction",
          ("invalid_replacement_preserves_current_proof",
           "one_intent_profile_requires_explicit_confirmation",
           "proof_controls_toggle_and_clear_at_tablet_widths",
           "stale_proof_frames_do_not_replace_current_display_or_edit_history",
           "pending_profile_preparation_follows_the_session_between_photos",
           "cancel_waiting_profile_allows_retry_and_rejects_late_lease",
           "proof_picker_checks_journal_cleanup_and_save_failure_before_files",
           "proof_change_does_not_retire_interrupted_worker_before_edit_cleanup"),
          "Generated ICC profiles: replacement validation, intent confirmation, and touch/keyboard controls."),
    Check("proof-cancellation", ("DEV-22",), BRIDGE, "lifecycle",
          ("individual_request_flag_cancels_only_that_operation",),
          "An individually canceled provider request refuses late completion and preserves other scene work."),
    Check("proof-picker", ("DEV-22",), TABLET, "files_selection",
          ("profile_selection_is_independent_of_gallery_import_and_drop",),
          "Synthetic native picker callbacks route profile grants independently from photo imports and Files drag."),
    Check("proof-renderer", ("DEV-22",), TABLET, "render_worker",
          ("soft_proof_uses_screen_only_fit_tiles_masks_and_exports",),
          "Synthetic RAW and RGB profile: pre-quantization Fit, exact native and reduced tiles, mask coverage, original sRGB scopes and export."),
    Check("proof-engine", ("DEV-22",), TABLET, "proof_engine",
          ("bounded_proof_matches_original_and_native_reduced_output",),
          "Generated RAW/profile: exact shared bounded output and native/reduced pixel references."),
    Check("range-controls", ("MASK-07",), TABLET, "interaction",
          ("range_controls_refine_only_the_selected_component_and_persist",),
          "Host UI controls, independent history and reopened catalog range settings."),
    Check("range-overlay", ("MASK-07", "MASK-10"), TABLET, "render_worker",
          ("selected_range_coverage_is_paired_with_the_latest_fit_and_crop",),
          "Generated RAW: exact bounded Fit coverage and cropped image identity."),
    Check("pending-edits", ("CAT-03",), TABLET, "interaction",
          ("dirty_crop_leave_buttons_cancel_apply_and_discard_with_undo",
           "mask_discard_reverts_whole_mode_as_one_undoable_step",
           "failed_commit_preserves_working_recipe_and_retries_as_one_history_step",
           "failed_undo_retries_once_and_discard_restores_catalog_recipe",
           "scene_checkpoint_recovers_pending_edit_without_another_frame_and_clears_after_save",
           "scene_resign_checkpoints_published_edit_without_egui_context",
           "checkpoint_rejects_different_catalog_and_changed_history_and_discard_clears",
           "unavailable_recovery_storage_reports_failure_and_can_retry",
           "pending_brush_and_shape_survive_cancel_then_apply",
           "failed_leave_retry_continues_once_and_discard_returns_to_editor",
           "retry_read_failure_retains_undo_action_and_newer_catalog_edits_are_not_overwritten",
           "saved_edit_can_continue_after_cleanup_failure_but_discard_conflict_requires_ack",
           "recovered_undo_requires_matching_latest_history_action",
           "escape_cancels_dirty_crop_dialog_without_editing_recipe",
           "discard_retry_syncs_parent_after_previous_unlink",
           "discard_after_photo_rowid_reuse_retires_old_editor_without_rebinding",
           "discard_retires_catalog_if_file_identity_changed",
           "discard_retires_photo_if_frame_identity_changed"),
          "Generated catalogs, write-failure injection, host dialogs and scene recovery checkpoint."),
    Check("process-choice", ("DEV-07",), TABLET, "interaction",
          ("legacy_unedited_photo_upgrades_in_place_and_can_undo",
           "legacy_edited_photo_gets_new_v2_version_keeps_pending_edit_and_profile",
           "process_prompt_escape_returns_focus_and_profile_menu_commits",
           "upgrade_confirmation_blocks_failed_pending_edits_and_newer_history",
           "profile_change_settles_prior_gesture_and_respects_failed_save"),
          "Explicit V2.1 switch, durable previous version, undo and built-in profile controls."),
    Check("process-render", ("DEV-07",), TABLET, "render_worker",
          ("process_and_builtin_profile_changes_match_desktop_full_render",),
          "Generated DNG: exact pixel comparison for legacy, V2.1 and built-in profiles."),
    Check("subject", ("MASK-08", "MASK-12"), BRIDGE, "subject",
          ("subject_and_background_round_trip_with_exact_inverse_and_anchor",
           "no_subject_and_invalid_output_do_not_create_a_mask",
           "cancellation_before_and_during_inference_discards_output"),
          "Synthetic coverage: inverse, cancellation."),
    Check("subject-raw", ("MASK-08", "MASK-12"), BRIDGE, "subject",
          ("final_frame_selection_uses_shared_orientation_crop_and_rendering",),
          "Verified RAW: selection orientation, crop and rendering.", True),
    Check("export", ("EXP-01", "EXP-02", "EXP-03", "EXP-04", "MASK-12"), TABLET, "interaction",
          ("jpeg_matches_desktop_with_rotated_crop_and_two_saved_raster_masks",
           "tiled_jpeg_matches_desktop_with_persisted_auto_mask_brush",
           "cancellation_during_render_does_not_publish_a_jpeg",
           "cancellation_during_encoding_does_not_publish_a_jpeg",
           "startup_reclaims_unpublished_jobs_and_keeps_recent_share_handoffs",
           "truncated_rgb_spool_records_the_read_error",
           "ai_denoise_never_exports_ordinary_raw",
           "distinct_case_and_frame_names_preserve_existing_bytes"),
          "Generated RAW, exact profiled JPEG bytes, ICC and omitted EXIF, cancellation, failed spool, missing AI rejection and staging collisions."),
    Check("ai-native-export", ("AI-01", "EXP-01", "EXP-02", "EXP-03", "EXP-04"), TABLET, "interaction",
          ("transferred_ai_denoise_matches_desktop_native_and_jpeg",
           "fit_native_and_export_pin_same_result_through_atomic_replacement"),
          "Generated reference plate: byte-exact desktop native detail and JPEG with legacy/current Amount, manual NR, Auto Mask and crop; corruption, cancellation and atomic attachment replacement."),
    Check("ai-worker", ("AI-01", "EXP-01"), TABLET, "render_worker",
          ("transferred_ai_worker_cold_fit_native_and_export", "fit_uses_transferred_plate_and_rejects_missing_or_corrupt_results"),
          "Generated RAW and attachment: cold reduced Fit with modern manual NR, native tile and export; missing/corrupt Fit rejected."),
    Check("export-handoff", ("EXP-02", "EXP-05", "SYS-10"), TABLET, "export_handoff",
          ("cancel_or_fail_preserves_exact_jpegs_for_retry_and_success_releases_marker",
           "only_prepared_regular_jpegs_are_offered_and_failed_presentation_is_retryable",
           "disconnected_recipient_keeps_recovery_marker_and_original_urls_through_retry",
           "active_native_handoff_outlives_a_dropped_gallery_report"),
          "Generated private JPEGs: handoff marker, exact paths and bytes, retry, cleanup and original refusal."),
    Check("render", ("PLAT-08", "DEV-04", "DEV-05", "DEV-08", "DEV-09", "DEV-10", "DEV-12", "DEV-13"),
          TABLET, "render_worker", ("settles_edits_and_renders_exact_native_tiles",
                                      "interrupted_generation_cannot_publish_and_fresh_generation_renders",
                                      "shutdown_during_raw_open_retires_without_publishing"),
          "Verified 50 MP RAW: worker timing, exact tile pixels and stale generation.", True),
    Check("auto-mask-native", ("MASK-05", "MASK-12"), TABLET, "render_worker",
          ("auto_mask_native_and_reduced_tiles_discard_stale_generation",),
          "Verified 50 MP RAW: exact reduced/native pixels and discarded stale tile generation.", True),
    Check("auto-mask-export", ("EXP-01", "MASK-12"), TABLET, "interaction",
          ("fifty_megapixel_auto_mask_export_matches_desktop",),
          "Verified 50 MP RAW: exact persisted Auto Mask JPEG bytes.", True),
    Check("large-export", ("EXP-01",), TABLET, "interaction",
          ("fifty_megapixel_export_matches_desktop",),
          "Verified 50 MP RAW: exact desktop profiled JPEG comparison.", True),
    Check("recipe", ("DEV-04", "DEV-08", "DEV-09", "DEV-10", "DEV-12", "DEV-13", "DEV-14"),
          CORE, "develop_recipe_parity", ("replays_tablet_develop_recipe",),
          "Verified 50 MP RAW: shared serialized recipe and bounded rendering.", True),
)
SIM_CAPABILITIES = ("PLAT-02", "DEV-04", "DEV-08", "DEV-09", "DEV-10", "DEV-12", "DEV-13", "DEV-14")
RESULT = re.compile(r"test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored;")
PASSED = re.compile(r"^test ([\w:]+) \.\.\. ok$", re.MULTILINE)


def validate_inventory(rows):
    ids = {row["ID"] for row in rows}
    assert len({check.name for check in CHECKS}) == len(CHECKS)
    for check in CHECKS:
        assert check.tests and len(set(check.tests)) == len(check.tests), check.name
        assert set(check.capabilities) <= ids, check.name
        assert (ROOT / check.manifest).is_file(), check.manifest
        suite = Path(check.manifest).parent / "tests" / f"{check.suite}.rs"
        assert (ROOT / suite).is_file(), suite
    assert set(SIM_CAPABILITIES) <= ids


def passing_tests(log: str, expected: tuple[str, ...]) -> bool:
    summary = RESULT.findall(log)
    passed = PASSED.findall(log)
    return (len(summary) == 1 and summary[0][0] == "ok"
            and int(summary[0][1]) == len(passed) > 0
            and summary[0][2:4] == ("0", "0")
            and all(any(name == test or name.endswith("::" + test) for name in passed)
                    for test in expected))


def capture(args, path, timeout, env=None):
    with path.open("w", encoding="utf-8") as stream:
        try:
            return subprocess.run(args, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT,
                                  timeout=timeout, env=env, check=False).returncode
        except (OSError, subprocess.TimeoutExpired) as error:
            stream.write(f"\n{error}\n")
            return -1


def verified_raw():
    fixture = "DSC00121.ARW"
    expected = dict((name, digest) for digest, name in
                    (line.split() for line in (ROOT / "scripts/fixture-checksums.sha256").read_text().splitlines()))[fixture]
    path = ROOT / "samples" / fixture
    with path.open("rb") as stream:
        digest = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
        actual = digest.hexdigest()
    if actual != expected:
        raise ValueError(f"Checksum mismatch for {fixture}")
    return {"name": fixture, "sha256": actual}


def cargo_command(check, test):
    # Only the synthetic managed-catalog test opts into unreleased schema 11.
    experimental = check.name == "roundtrip"
    features = ["--features", "managed-catalog-test"] if experimental else []
    return ["cargo", "test", "--locked", "--release", "--manifest-path", check.manifest,
            *features, "--test", check.suite, test, "--", "--show-output", "--test-threads=1",
            *(["--ignored"] if check.raw_fixture or experimental else [])]


def run_check(check, output, timeout, env):
    logs = []
    success = True
    for index, test in enumerate(check.tests):
        path = output / f"{check.name}-{index + 1}.log"
        command = cargo_command(check, test)
        print(f"Running {check.name}: {test}", flush=True)
        code = capture(command, path, timeout, env)
        ok = code == 0 and passing_tests(path.read_text(errors="replace"), (test,))
        logs.append({"command": command, "log": path.name, "returncode": code, "passed": ok})
        success &= ok
    return {"status": "passed" if success else "failed", "checks": logs}


def simulator_replay(udid, output, timeout, env):
    # flock is held through installation, execution, capture and replay.
    import fcntl

    try:
        canonical = str(uuid.UUID(udid)).upper()
        lock = Path(tempfile.gettempdir()) / f"spiteroom-develop-{canonical}.lock"
        with lock.open("a") as stream:
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return simulator_replay_locked(canonical, output, timeout, env)
    except (OSError, ValueError) as error:
        return {"status": "failed", "reason": f"Simulator lock or UDID: {error}"}


def simulator_replay_locked(udid, output, timeout, env):
    # Only touch the dedicated test app and its output. Never boot, erase, or
    # otherwise alter the selected simulator or the production app.
    bundle = "com.spiteroom.simulator-tests.develop"
    commands = []

    def run(args, name):
        path = output / name
        code = capture(args, path, timeout, env)
        commands.append({"command": args, "log": path.name, "returncode": code})
        if code:
            raise RuntimeError(name)
        return path.read_text(errors="replace").strip()

    try:
        devices = json.loads(run(["xcrun", "simctl", "list", "devices", "booted", "-j"], "sim-devices.log"))
        if not any(device["udid"] == udid for group in devices["devices"].values() for device in group):
            raise ValueError("Select an explicit booted simulator UDID")
        text = run(["bash", "scripts/ios/simulator-app.sh", "develop"], "sim-build.log")
        app = text.splitlines()[-1]
        if not Path(app).is_dir():
            raise ValueError("Simulator builder did not produce a test app")
        run(["xcrun", "simctl", "install", udid, app], "sim-install.log")
        container = Path(run(["xcrun", "simctl", "get_app_container", udid, bundle, "data"], "sim-container.log")) / "Documents"
        # Installation may leave an earlier test launch running. Terminate only
        # our dedicated bundle; simctl also reports an error if it already exited.
        terminate = ["xcrun", "simctl", "terminate", udid, bundle]
        termination = capture(terminate, output / "sim-terminate.log", timeout, env)
        commands.append({"command": terminate, "log": "sim-terminate.log", "returncode": termination})
        for filename in ("engine-tests.log", "develop.json", "render.png"):
            (container / filename).unlink(missing_ok=True)
        run(["xcrun", "simctl", "launch", "--terminate-running-process", udid, bundle], "sim-launch.log")
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            log = container / "engine-tests.log"
            if log.is_file() and RESULT.search(log.read_text(errors="replace")):
                break
            time.sleep(2)
        else:
            raise RuntimeError("Simulator test did not complete")
        evidence = output / "sim-engine.log"
        evidence.write_bytes(log.read_bytes())
        if not passing_tests(evidence.read_text(errors="replace"), ("replays_tablet_develop_recipe",)):
            raise RuntimeError("Simulator test failed or did not run expected test")
        for filename in ("develop.json", "render.png"):
            (output / filename).write_bytes((container / filename).read_bytes())
        replay_env = dict(env, RPE_IOS_PARITY_RESULT=str(output))
        command = cargo_command(next(check for check in CHECKS if check.name == "recipe"), "replays_tablet_develop_recipe")
        code = capture(command, output / "sim-replay.log", timeout, replay_env)
        log = (output / "sim-replay.log").read_text(errors="replace")
        if code or not passing_tests(log, ("replays_tablet_develop_recipe",)) or "Tablet recipe replay:" not in log:
            raise RuntimeError("Desktop replay failed or lacks comparison metrics")
        return {"status": "passed", "commands": commands, "log": "sim-replay.log",
                "metric": next(line for line in log.splitlines() if "Tablet recipe replay:" in line)}
    except (OSError, ValueError, RuntimeError, IndexError, KeyError) as error:
        return {"status": "failed", "reason": str(error), "commands": commands}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New directory for logs and report.json")
    parser.add_argument("--capability", action="append", help="Filter to capability ID; repeatable")
    parser.add_argument("--fixtures", action="store_true", help="Run verified RAW-based checks")
    parser.add_argument("--simulator", help="Explicit booted simulator UDID for recipe replay (requires --fixtures)")
    parser.add_argument("--timeout", type=int, default=900, help="Timeout in seconds per command")
    args = parser.parse_args()
    rows = read_csv(ROOT / PARITY, PARITY_HEADER)
    validate_inventory(rows)
    if args.simulator and not args.fixtures:
        parser.error("--simulator requires --fixtures")
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    if set(args.capability or ()) - {row["ID"] for row in rows}:
        parser.error("Unknown capability ID")
    git = lambda *cmd: subprocess.check_output(["git", *cmd], cwd=ROOT, text=True).strip()
    if git("status", "--porcelain"):
        parser.error("Commit source changes before collecting attributable evidence")
    output = args.output.resolve()
    if output.is_relative_to(ROOT):
        parser.error("Choose an output directory outside the source checkout")
    output.mkdir(parents=True, exist_ok=False)
    report = {"revision": git("rev-parse", "HEAD"), "dirty": False,
              "started_at": datetime.now(timezone.utc).isoformat(),
              "host": platform.platform(), "fixture": None, "checks": {}, "capabilities": {}}
    env = dict(os.environ, RPE_REQUIRE_SAMPLES="1", CARGO_TERM_COLOR="never")
    env.pop("RPE_IOS_PARITY_RESULT", None)
    fixture_error = None
    if args.fixtures:
        try:
            report["fixture"] = verified_raw()
        except (OSError, ValueError) as error:
            fixture_error = str(error)
    for check in CHECKS:
        if args.capability and not set(check.capabilities).intersection(args.capability):
            result = {"status": "skipped", "reason": "not selected"}
        elif check.raw_fixture and not args.fixtures:
            result = {"status": "skipped", "reason": "requires --fixtures"}
        elif check.raw_fixture and fixture_error:
            result = {"status": "failed", "reason": fixture_error}
        else:
            result = run_check(check, output, args.timeout, env)
        report["checks"][check.name] = dict(result, scope="host", evidence=check.evidence)
    if args.simulator and (not args.capability or set(SIM_CAPABILITIES).intersection(args.capability)):
        if fixture_error:
            result = {"status": "failed", "reason": fixture_error}
        else:
            result = simulator_replay(args.simulator, output, args.timeout, env)
    else:
        result = {"status": "skipped", "reason": "simulator replay not selected"}
    report["checks"]["simulator-replay"] = dict(result, scope="simulator engine", udid=args.simulator)
    source_changed = bool(git("status", "--porcelain")) or git("rev-parse", "HEAD") != report["revision"]
    report["source_changed_during_run"] = source_changed
    if source_changed:
        for check in report["checks"].values():
            if check["status"] == "passed":
                check["status"] = "failed"
                check["reason"] = "Source changed during evidence collection"
    for row in rows:
        id_ = row["ID"]
        names = [check.name for check in CHECKS if id_ in check.capabilities]
        if id_ in SIM_CAPABILITIES:
            names.append("simulator-replay")
        statuses = [report["checks"][name]["status"] for name in names]
        status = "failed" if "failed" in statuses else "partial" if "passed" in statuses else "skipped"
        report["capabilities"][id_] = {"status": status, "registry_status": row["iPad status"],
                                        "checks": names, "application_acceptance": row["Acceptance"]}
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(output / "report.json")
    return int(any(check["status"] == "failed" for check in report["checks"].values()))


if __name__ == "__main__":
    raise SystemExit(main())
