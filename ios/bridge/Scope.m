#import <Foundation/Foundation.h>
#import "Scope.h"
#include <stdlib.h>
#include <string.h>

@interface SpiteroomScope : NSObject
@property(nonatomic, strong) dispatch_semaphore_t ready;
@property(nonatomic, strong) dispatch_semaphore_t released;
@property(nonatomic) char *path;
@property(nonatomic) int32_t error;
// Published under @synchronized(self), together with starting coordination.
@property(nonatomic, strong) NSFileCoordinator *coordinator;
@property(nonatomic) BOOL cancelled;
// Security access has one owner. Before the accessor begins, cancellation
// can release it directly; after it begins, that accessor owns cleanup.
@property(nonatomic, strong) NSURL *scopeRoot;
@property(nonatomic) BOOL accessorStarted;
@end
@implementation SpiteroomScope
- (void)dealloc {
    free(_path);
}
@end

static int32_t classifyError(NSError *error) {
    if ([error.domain isEqualToString:NSCocoaErrorDomain]) {
        switch (error.code) {
            case NSFileNoSuchFileError:
            case NSFileReadNoSuchFileError:
                return ScopeMissing;
            case NSFileReadNoPermissionError:
            case NSFileWriteNoPermissionError:
                return ScopePermission;
            case NSUserCancelledError:
                return ScopeCancelled;
        }
    }
    if ([error.domain isEqualToString:NSPOSIXErrorDomain]) {
        switch (error.code) {
            case ENOENT: return ScopeMissing;
            case EACCES:
            case EPERM: return ScopePermission;
            case ENODEV:
            case ENXIO:
            case ETIMEDOUT: return ScopeOffline;
        }
    }
    return ScopeOffline;
}

static void fail(SpiteroomScope *lease, int32_t error) {
    lease.error = error;
    dispatch_semaphore_signal(lease.ready);
}

static void cancelAcquisition(SpiteroomScope *lease) {
    NSFileCoordinator *coordinator;
    NSURL *root = nil;
    @synchronized (lease) {
        lease.cancelled = YES;
        coordinator = lease.coordinator;
        lease.coordinator = nil;
        if (!lease.accessorStarted) {
            root = lease.scopeRoot;
            lease.scopeRoot = nil;
        }
    }
    // Wake any accessor which already started, and release an unused scope
    // without waiting for a stalled provider to deliver its callback.
    dispatch_semaphore_signal(lease.released);
    [root stopAccessingSecurityScopedResource];
    if (coordinator != nil) {
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            [coordinator cancel];
        });
    }
}

static BOOL startAccessor(SpiteroomScope *lease) {
    @synchronized (lease) {
        if (lease.cancelled) return NO;
        lease.accessorStarted = YES;
        return YES;
    }
}

static void finishAccessor(SpiteroomScope *lease) {
    NSURL *scope;
    // Transfer the scope once and break the coordinator's reference to the
    // callback and lease, even when the provider delivers a late result.
    @synchronized (lease) {
        scope = lease.scopeRoot;
        lease.scopeRoot = nil;
        lease.coordinator = nil;
    }
    [scope stopAccessingSecurityScopedResource];
}

static void exposePath(SpiteroomScope *lease, NSURL *root, NSURL *url, NSString *suffix, BOOL writable) {
    NSError *error = nil;
    if (![url checkResourceIsReachableAndReturnError:&error]) {
        fail(lease, classifyError(error));
        return;
    }
    NSString *path = url.URLByResolvingSymlinksInPath.path;
    NSString *expected = suffix.length == 0 ? root.URLByResolvingSymlinksInPath.path : [root.URLByResolvingSymlinksInPath URLByAppendingPathComponent:suffix].path;
    // Reject indirection in any granted relative component, including a symlink
    // from Originals to a different folder on the same drive.
    if (![path isEqualToString:expected]) {
        fail(lease, ScopePermission);
        return;
    }
    if (writable) {
        NSNumber *directory = nil;
        if (![url getResourceValue:&directory forKey:NSURLIsDirectoryKey error:&error] || !directory.boolValue) {
            fail(lease, ScopePermission);
            return;
        }
    }
    const char *filesystemPath = path.fileSystemRepresentation;
    lease.path = filesystemPath == NULL ? NULL : strdup(filesystemPath);
    if (lease.path == NULL) {
        fail(lease, ScopeOther);
        return;
    }
    dispatch_semaphore_signal(lease.ready);
    // The Rust worker holds its lease during every actual read. Coordination
    // stays active until that worker drops it, including deferred reads.
    dispatch_semaphore_wait(lease.released, DISPATCH_TIME_FOREVER);
}

static void beginAccess(SpiteroomScope *lease, NSData *data, NSString *suffix, BOOL writable) {
    BOOL stale = NO;
    NSError *failure = nil;
    NSURL *root = [NSURL URLByResolvingBookmarkData:data
                                            options:NSURLBookmarkResolutionWithoutUI
                                      relativeToURL:nil
                                bookmarkDataIsStale:&stale
                                              error:&failure];
    if (root == nil || stale) {
        fail(lease, stale ? ScopeStaleGrant : classifyError(failure));
        return;
    }
    if (![root startAccessingSecurityScopedResource]) {
        fail(lease, ScopePermission);
        return;
    }
    NSURL *file = suffix.length == 0 ? root : [root URLByAppendingPathComponent:suffix];
    NSFileAccessIntent *intent = writable ? [NSFileAccessIntent writingIntentWithURL:file options:0] :
        [NSFileAccessIntent readingIntentWithURL:file options:0];
    NSOperationQueue *queue = [NSOperationQueue new];
    // Scheduling async coordination and publishing its coordinator happen
    // under one lock. Cancellation either prevents scheduling or can cancel
    // an already submitted request. No native read runs under this lock.
    @synchronized (lease) {
        if (lease.cancelled) {
            [root stopAccessingSecurityScopedResource];
            fail(lease, ScopeCancelled);
            return;
        }
        lease.scopeRoot = root;
        lease.coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
        [lease.coordinator coordinateAccessWithIntents:@[intent] queue:queue byAccessor:^(NSError *error) {
            @autoreleasepool {
                if (!startAccessor(lease)) {
                    fail(lease, ScopeCancelled);
                } else if (error != nil) {
                    fail(lease, classifyError(error));
                } else {
                    exposePath(lease, root, intent.URL, suffix, writable);
                }
                finishAccessor(lease);
            }
        }];
    }
}

static void *acquire(const uint8_t *bookmark, size_t length, const char *relative, BOOL writable, int32_t *error, int (*cancelled)(const void *), const void *context) {
    NSCAssert(!NSThread.isMainThread, @"Storage access must run on a worker");
    @autoreleasepool {
        NSData *data = [NSData dataWithBytes:bookmark length:length];
        NSString *suffix = [NSString stringWithUTF8String:relative];
        if (suffix == nil || suffix.isAbsolutePath || [suffix.pathComponents containsObject:@".."]) {
            *error = ScopePermission;
            return NULL;
        }
        SpiteroomScope *lease = [SpiteroomScope new];
        lease.ready = dispatch_semaphore_create(0);
        lease.released = dispatch_semaphore_create(0);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            @autoreleasepool {
                beginAccess(lease, data, suffix, writable);
            }
        });
        while (dispatch_semaphore_wait(lease.ready, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC)) != 0) {
            if (cancelled(context)) {
                cancelAcquisition(lease);
                *error = ScopeCancelled;
                return NULL;
            }
        }
        if (cancelled(context)) {
            cancelAcquisition(lease);
            *error = ScopeCancelled;
            return NULL;
        }
        if (lease.path == NULL) {
            *error = lease.error;
            return NULL;
        }
        return (__bridge_retained void *)lease;
    }
}

void *spiteroom_scope_acquire(const uint8_t *bookmark, size_t length, const char *relative, int32_t *error, int (*cancelled)(const void *), const void *context) {
    return acquire(bookmark, length, relative, NO, error, cancelled, context);
}

void *spiteroom_destination_scope_acquire(const uint8_t *bookmark, size_t length, int32_t *error, int (*cancelled)(const void *), const void *context) {
    return acquire(bookmark, length, "", YES, error, cancelled, context);
}

const char *spiteroom_scope_path(void *handle) {
    SpiteroomScope *lease = (__bridge SpiteroomScope *)handle;
    return lease.path;
}

void spiteroom_scope_release(void *handle) {
    @autoreleasepool {
        SpiteroomScope *lease = (__bridge_transfer SpiteroomScope *)handle;
        dispatch_semaphore_signal(lease.released);
    }
}
