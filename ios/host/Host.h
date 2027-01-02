#pragma once
#include <stdbool.h>

// The optional path is borrowed only during entry. UIKit calls on the main thread.
void spiteroom_main(const char *raw_path);

// Main-thread scene and memory-pressure notifications. No native handles cross.
void spiteroom_scene_attached(bool attached);
void spiteroom_scene_active(bool active);
void spiteroom_cancel_requests(void);
