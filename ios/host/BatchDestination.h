#pragma once
#import <UIKit/UIKit.h>

// The Gallery owns these prepared JPEGs until the native destination finishes.
// The path array is borrowed only for presentation.
bool spiteroom_present_batch_destination(UIViewController *presenter,
    const char *const *paths, size_t count, bool share);
bool spiteroom_batch_destination_active(void);
// A disconnected scene may leave a native recipient using the JPEG URLs.
void spiteroom_interrupt_batch_destination(void);
int spiteroom_take_export_destination_result(void);
