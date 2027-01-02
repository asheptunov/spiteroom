#pragma once
#include <stddef.h>
#include <stdint.h>

// Worker only. Retains the security-scoped catalog folder and file presenters.
void *spiteroom_catalog_scope_acquire(const uint8_t *bookmark, size_t length, const char *filename,
                                     int32_t *error, int (*cancelled)(const void *), const void *context);
const char *spiteroom_catalog_scope_path(void *lease);
int spiteroom_catalog_scope_valid(void *lease);
// Worker only. Hold coordination for a bounded SQLite operation, not idle time.
void *spiteroom_catalog_scope_begin(void *lease, const char *const *resources, size_t count, int32_t *error,
                                   int (*cancelled)(const void *), const void *context);
void spiteroom_catalog_scope_end(void *operation);
// Worker only. Returns after presenters and security scope have been released.
void spiteroom_catalog_scope_release(void *lease);
