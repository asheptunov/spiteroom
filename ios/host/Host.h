#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

// The optional path is borrowed only during entry. UIKit calls on the main thread.
void spiteroom_main(const char *raw_path);

// Main-thread scene and memory-pressure notifications. No native handles cross.
void spiteroom_scene_attached(bool attached);
void spiteroom_scene_active(bool active);
void spiteroom_cancel_requests(void);

// Main-thread Files picker. Mode 0 selects folders, mode 1 selects photos.
// Completion returns a whole batch of bookmark records, or zero records on cancel.
void spiteroom_pick_files(bool folders);
bool spiteroom_pick_profile(void);
// One folder for this explicit, ephemeral original-copy destination.
bool spiteroom_pick_copy_destination(void);
void spiteroom_picker_record(const char *name, const unsigned char *bytes, unsigned long length, bool folder);
void spiteroom_picker_finished(const char *error);

const char *spiteroom_library_path(void);

// Hardware keyboard events not delivered by winit UIKeyInput.
void spiteroom_key_command(uint32_t code, uint32_t modifiers);
const char *spiteroom_shortcut_command_inputs(void);
// UIKit owns the isolated export directory on success, until activity completion.
bool spiteroom_share_export(const char *path);
// The native result sheet owns the isolated JPEG directory on success. A
// promised drag file can outlive the sheet until export recovery expires it.
bool spiteroom_show_export(const char *path);
bool spiteroom_publish_exports(const char *const *paths, size_t count, bool share);
int spiteroom_take_export_destination_result(void);
bool spiteroom_export_sharing(void);
bool spiteroom_reduce_motion(void);
const char *spiteroom_build_version(void);
bool spiteroom_share_diagnostics(const char *report);
const char *spiteroom_export_error(void);
