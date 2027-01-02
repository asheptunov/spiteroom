#pragma once

// The optional path is borrowed only during entry. UIKit calls on the main thread.
void spiteroom_main(const char *raw_path);
