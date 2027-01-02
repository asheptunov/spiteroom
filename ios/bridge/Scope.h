#pragma once
#include <stddef.h>
#include <stdint.h>

typedef enum {
    ScopeStaleGrant = 1,
    ScopePermission = 2,
    ScopeOffline = 3,
    ScopeMissing = 4,
    ScopeCancelled = 5,
    ScopeOther = 6,
} SpiteroomScopeError;

// Worker thread only. Returned lease owns the coordinated URL and scope.
// Bookmark bytes, relative path, and cancellation context are borrowed during acquisition.
void *spiteroom_scope_acquire(const uint8_t *bookmark, size_t length, const char *relative, int32_t *error, int (*cancelled)(const void *), const void *context);
// Worker thread only. A separately selected folder receives coordinated write access.
void *spiteroom_destination_scope_acquire(const uint8_t *bookmark, size_t length, int32_t *error, int (*cancelled)(const void *), const void *context);
// Borrowed until release. The caller must copy the path if it needs its own storage.
const char *spiteroom_scope_path(void *lease);
// Consumes an owned lease exactly once.
void spiteroom_scope_release(void *lease);
