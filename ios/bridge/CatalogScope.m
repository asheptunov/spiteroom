#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#import "CatalogScope.h"
#import "Scope.h"
#include <TargetConditionals.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

@class SpiteroomCatalogScope;

@interface SpiteroomCatalogPresenter : NSObject <NSFilePresenter>
@property(nonatomic, weak) SpiteroomCatalogScope *owner;
@property(nonatomic, copy) NSURL *presentedItemURL;
@property(nonatomic, strong) NSOperationQueue *presentedItemOperationQueue;
@end

@interface SpiteroomCatalogScope : NSObject {
    atomic_bool _invalid;
}
@property(nonatomic, strong) NSURL *folder;
@property(nonatomic, strong) SpiteroomCatalogPresenter *folderPresenter;
@property(nonatomic, strong) SpiteroomCatalogPresenter *databasePresenter;
@property(nonatomic, strong) id backgroundObserver;
@property(nonatomic, strong) id resignObserver;
@property(nonatomic) BOOL package;
@property(nonatomic, strong) NSURL *databaseURL;
@property(nonatomic) BOOL registered;
@property(nonatomic) BOOL live;
@property(nonatomic) BOOL securityScoped;
@property(nonatomic, strong) NSMutableArray *waitingAccessors;
@property(nonatomic, strong) dispatch_semaphore_t operationGate;
@property(nonatomic) UIBackgroundTaskIdentifier backgroundTask;
@property(nonatomic) char *path;
- (void)invalidate;
- (BOOL)valid;
- (void)relinquish:(void (^)(void (^)(void)))accessor;
- (void)unregisterPresenters;
- (void)endBackgroundTask;
- (void)finish;
@end

@implementation SpiteroomCatalogPresenter
- (void)presentedItemDidMoveToURL:(NSURL *)newURL { [self.owner invalidate]; }
- (void)presentedItemDidChange { [self.owner invalidate]; }
- (void)accommodatePresentedItemDeletionWithCompletionHandler:(void (^)(NSError *))completion {
    [self.owner invalidate];
    // A coordinated delete is not safe while SQLite may still have handles.
    completion([NSError errorWithDomain:NSCocoaErrorDomain code:NSFileWriteNoPermissionError userInfo:nil]);
}
- (void)relinquishPresentedItemToWriter:(void (^)(void (^)(void)))writer {
    SpiteroomCatalogScope *owner = self.owner;
    if (owner != nil) [owner relinquish:writer]; else writer(nil);
}
- (void)relinquishPresentedItemToReader:(void (^)(void (^)(void)))reader {
    SpiteroomCatalogScope *owner = self.owner;
    if (owner != nil) [owner relinquish:reader]; else reader(nil);
}
@end

@implementation SpiteroomCatalogScope
- (instancetype)init {
    if ((self = [super init])) {
        atomic_init(&_invalid, false);
        _waitingAccessors = [NSMutableArray new];
        _operationGate = dispatch_semaphore_create(1);
        _backgroundTask = UIBackgroundTaskInvalid;
        _live = YES;
    }
    return self;
}
- (void)dealloc { free(_path); }
- (void)invalidate { atomic_store(&_invalid, true); }
- (BOOL)valid { return !atomic_load(&_invalid); }
- (void)relinquish:(void (^)(void (^)(void)))accessor {
    [self invalidate];
    @synchronized (self) {
        if (_live) {
            // Even while idle, the main SQLite connection is open. Wait for
            // the host to finish draining before allowing another accessor.
            [_waitingAccessors addObject:[accessor copy]];
            return;
        }
    }
    accessor(nil);
}
// Registration and background notifications run on the main queue. Native
// presenter notifications use separate serial queues and never wait for Rust.
- (void)unregisterPresenters {
    NSCAssert(NSThread.isMainThread, @"Presenter registration on main thread");
    if (_registered) {
        _registered = NO;
        if (_databasePresenter != nil) [NSFileCoordinator removeFilePresenter:_databasePresenter];
        [NSFileCoordinator removeFilePresenter:_folderPresenter];
    }
    if (_resignObserver != nil) {
        [NSNotificationCenter.defaultCenter removeObserver:_resignObserver];
        _resignObserver = nil;
    }
    if (_backgroundObserver != nil) {
        [NSNotificationCenter.defaultCenter removeObserver:_backgroundObserver];
        _backgroundObserver = nil;
    }
}
- (void)endBackgroundTask {
    if (_backgroundTask != UIBackgroundTaskInvalid) {
        [UIApplication.sharedApplication endBackgroundTask:_backgroundTask];
        _backgroundTask = UIBackgroundTaskInvalid;
    }
}
- (void)finish {
    [self invalidate];
    NSArray *accessors;
    @synchronized (self) {
        _live = NO;
        accessors = [_waitingAccessors copy];
        [_waitingAccessors removeAllObjects];
    }
    // Called only when the last SQLite connection and bounded coordination
    // interval have ended. Release any competing requests before unregistering.
    for (void (^accessor)(void (^)(void)) in accessors) accessor(nil);
    dispatch_sync(dispatch_get_main_queue(), ^{
        [self unregisterPresenters];
        [self endBackgroundTask];
    });
    if (_securityScoped) {
        [_folder stopAccessingSecurityScopedResource];
        _securityScoped = NO;
    }
}
@end

@interface SpiteroomCatalogOperation : NSObject
@property(nonatomic, strong) NSFileCoordinator *coordinator;
@property(nonatomic, strong) dispatch_semaphore_t ready;
@property(nonatomic, strong) dispatch_semaphore_t released;
@property(nonatomic, strong) dispatch_semaphore_t finished;
@property(nonatomic, strong) dispatch_semaphore_t gate;
@property(nonatomic) BOOL acquired;
@property(nonatomic) int32_t error;
@end
@implementation SpiteroomCatalogOperation
- (instancetype)init {
    if ((self = [super init])) {
        _ready = dispatch_semaphore_create(0);
        _released = dispatch_semaphore_create(0);
        _finished = dispatch_semaphore_create(0);
    }
    return self;
}
@end

static int32_t classify(NSError *error) {
    if ([error.domain isEqualToString:NSCocoaErrorDomain]) {
        switch (error.code) {
            case NSFileReadNoPermissionError:
            case NSFileWriteNoPermissionError: return ScopePermission;
            case NSFileNoSuchFileError:
            case NSFileReadNoSuchFileError: return ScopeMissing;
            case NSUserCancelledError: return ScopeCancelled;
        }
    }
    return ScopeOffline;
}

static SpiteroomCatalogPresenter *presenter(SpiteroomCatalogScope *owner, NSURL *url) {
    SpiteroomCatalogPresenter *result = [SpiteroomCatalogPresenter new];
    result.owner = owner;
    result.presentedItemURL = url;
    result.presentedItemOperationQueue = [NSOperationQueue new];
    result.presentedItemOperationQueue.maxConcurrentOperationCount = 1;
    return result;
}

static BOOL registerPresenters(SpiteroomCatalogScope *lease) {
    __block BOOL registered = NO;
    dispatch_sync(dispatch_get_main_queue(), ^{
        if (!lease.valid || UIApplication.sharedApplication.applicationState == UIApplicationStateBackground) return;
        [NSFileCoordinator addFilePresenter:lease.folderPresenter];
        if (lease.databasePresenter != nil) [NSFileCoordinator addFilePresenter:lease.databasePresenter];
        lease.registered = YES;
        __weak SpiteroomCatalogScope *weakLease = lease;
        lease.resignObserver = [NSNotificationCenter.defaultCenter addObserverForName:UIApplicationWillResignActiveNotification object:nil queue:NSOperationQueue.mainQueue usingBlock:^(__unused NSNotification *notification) {
            [weakLease invalidate];
        }];
        lease.backgroundObserver = [NSNotificationCenter.defaultCenter
            addObserverForName:UIApplicationDidEnterBackgroundNotification object:nil queue:NSOperationQueue.mainQueue
            usingBlock:^(__unused NSNotification *notification) {
                SpiteroomCatalogScope *current = weakLease;
                [current invalidate];
                if (current != nil && current.backgroundTask == UIBackgroundTaskInvalid) {
                    current.backgroundTask = [UIApplication.sharedApplication beginBackgroundTaskWithName:@"Close portable catalog" expirationHandler:^{
                        [weakLease endBackgroundTask];
                    }];
                }
                // Active bounded item coordination protects SQLite until its
                // connection closes. No idle connection is retained.
                [current unregisterPresenters];
            }];
        registered = YES;
    });
    return registered;
}

static void perform(SpiteroomCatalogOperation *operation, SpiteroomCatalogScope *lease,
                    NSURL *url, BOOL directory, NSArray<NSURL *> *resources) {
    if (!lease.valid) {
        operation.error = ScopeCancelled;
        dispatch_semaphore_signal(operation.ready);
        return;
    }
    NSMutableArray<NSFileAccessIntent *> *intents = [NSMutableArray new];
    NSMutableArray<NSURL *> *expectedURLs = [NSMutableArray new];
    NSArray<NSString *> *suffixes = @[@"", @"-wal", @"-shm", @"-journal", @".portable-id", @".portable-id.pending", @".portable-lock", @".renames"];
    if (directory) {
        [expectedURLs addObject:url];
    } else {
        [expectedURLs addObject:lease.folder];
        for (NSString *suffix in suffixes) {
            NSURL *item = [NSURL fileURLWithPath:[lease.databaseURL.path stringByAppendingString:suffix]];
            [expectedURLs addObject:item];
        }
    }
    if (!directory) [expectedURLs addObjectsFromArray:resources];
    for (NSURL *item in expectedURLs) [intents addObject:[NSFileAccessIntent writingIntentWithURL:item options:0]];
    dispatch_semaphore_t finished = dispatch_semaphore_create(0);
    NSOperationQueue *queue = [NSOperationQueue new];
    [operation.coordinator coordinateAccessWithIntents:intents queue:queue byAccessor:^(NSError *error) {
        if (!lease.valid) operation.error = ScopeCancelled;
        else if (error != nil) operation.error = classify(error);
        else {
            BOOL same = YES;
            for (NSUInteger i = 0; i < intents.count; i++) {
                NSURL *expected = expectedURLs[i];
                if (![intents[i].URL.URLByResolvingSymlinksInPath.path isEqualToString:expected.URLByResolvingSymlinksInPath.path]) same = NO;
            }
            if (same && [NSFileManager.defaultManager isWritableFileAtPath:lease.folder.path]) operation.acquired = YES;
            else operation.error = ScopePermission;
        }
        dispatch_semaphore_signal(operation.ready);
        if (operation.acquired) dispatch_semaphore_wait(operation.released, DISPATCH_TIME_FOREVER);
        dispatch_semaphore_signal(finished);
    }];
    dispatch_semaphore_wait(finished, DISPATCH_TIME_FOREVER);
    [queue waitUntilAllOperationsAreFinished];
}

static SpiteroomCatalogOperation *begin(SpiteroomCatalogScope *lease, BOOL directory, NSArray<NSURL *> *resources, int32_t *error,
                                         int (*cancelled)(const void *), const void *context) {
    // Foundation can grant multiple coordinators associated with the same
    // presenter. Serialize our own native batches and make queued work
    // independently cancellable without waiting for a preceding batch.
    while (dispatch_semaphore_wait(lease.operationGate, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC)) != 0) {
        if (cancelled(context) || !lease.valid) { *error = ScopeCancelled; return nil; }
    }
    if (cancelled(context) || !lease.valid) {
        dispatch_semaphore_signal(lease.operationGate);
        *error = ScopeCancelled;
        return nil;
    }
    directory = directory || lease.package;
    SpiteroomCatalogPresenter *itemPresenter = lease.folderPresenter;
    SpiteroomCatalogOperation *operation = [SpiteroomCatalogOperation new];
    operation.gate = lease.operationGate;
    operation.coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:itemPresenter];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool { perform(operation, lease, itemPresenter.presentedItemURL, directory, resources); }
        dispatch_semaphore_signal(operation.finished);
    });
    while (dispatch_semaphore_wait(operation.ready, dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC)) != 0) {
        if (cancelled(context) || !lease.valid) {
            [operation.coordinator cancel];
            dispatch_semaphore_signal(operation.released);
        }
    }
    if (!operation.acquired || cancelled(context) || !lease.valid) {
        dispatch_semaphore_signal(operation.released);
        dispatch_semaphore_wait(operation.finished, DISPATCH_TIME_FOREVER);
        dispatch_semaphore_signal(operation.gate);
        *error = cancelled(context) || !lease.valid ? ScopeCancelled : operation.error;
        return nil;
    }
    return operation;
}

static void end(SpiteroomCatalogOperation *operation) {
    dispatch_semaphore_signal(operation.released);
    dispatch_semaphore_wait(operation.finished, DISPATCH_TIME_FOREVER);
    dispatch_semaphore_signal(operation.gate);
}

static SpiteroomCatalogScope *acquireURL(NSURL *folder, NSString *filename, BOOL securityScoped,
                                          int32_t *error, int (*cancelled)(const void *), const void *context) {
    SpiteroomCatalogScope *lease = [SpiteroomCatalogScope new];
    lease.folder = folder;
    lease.securityScoped = securityScoped;
    NSNumber *package = nil;
    NSError *packageError = nil;
    if (securityScoped) {
        NSNumber *local = nil;
        NSNumber *removable = nil;
        if (![folder getResourceValue:&local forKey:NSURLVolumeIsLocalKey error:&packageError] ||
            ![folder getResourceValue:&removable forKey:NSURLVolumeIsRemovableKey error:&packageError] || !local.boolValue || !removable.boolValue) {
            *error = ScopePermission;
            [lease finish];
            return nil;
        }
    }
    if (![folder getResourceValue:&package forKey:NSURLIsPackageKey error:&packageError] || (securityScoped && (!package.boolValue || ![folder.pathExtension isEqualToString:@"rpecatalog"]))) {
        *error = packageError ? classify(packageError) : ScopePermission;
        [lease finish];
        return nil;
    }
    lease.package = package.boolValue;
    lease.folderPresenter = presenter(lease, folder);
    lease.databaseURL = [folder URLByAppendingPathComponent:filename isDirectory:NO];
    if (cancelled(context) || !registerPresenters(lease)) {
        *error = ScopeCancelled;
        [lease finish];
        return nil;
    }
    // Meet the provider under a coordinated write access before using any raw
    // SQLite APIs. Only the permission and presenters remain after this probe.
    SpiteroomCatalogOperation *operation = begin(lease, YES, @[], error, cancelled, context);
    if (operation != nil) {
        const char *path = folder.URLByResolvingSymlinksInPath.path.fileSystemRepresentation;
        lease.path = path == NULL ? NULL : strdup(path);
        end(operation);
    }
    if (lease.path == NULL || !lease.valid || cancelled(context)) {
        if (operation != nil) *error = lease.valid && !cancelled(context) ? ScopeOther : ScopeCancelled;
        [lease finish];
        return nil;
    }
    return lease;
}

static NSString *catalogFilename(const char *filename) {
    NSString *value = [NSString stringWithUTF8String:filename];
    return value.length != 0 && [value.pathExtension isEqualToString:@"rpedb"] &&
           [value isEqualToString:value.lastPathComponent] ? value : nil;
}

void *spiteroom_catalog_scope_acquire(const uint8_t *bookmark, size_t length, const char *filename,
                                     int32_t *error, int (*cancelled)(const void *), const void *context) {
    NSCAssert(!NSThread.isMainThread, @"Catalog access must run on a worker");
    @autoreleasepool {
        NSString *name = catalogFilename(filename);
        if (name == nil) { *error = ScopePermission; return NULL; }
        BOOL stale = NO;
        NSError *failure = nil;
        NSURL *folder = [NSURL URLByResolvingBookmarkData:[NSData dataWithBytes:bookmark length:length]
                                                  options:NSURLBookmarkResolutionWithoutUI relativeToURL:nil
                                    bookmarkDataIsStale:&stale error:&failure];
        if (folder == nil || stale) { *error = stale ? ScopeStaleGrant : classify(failure); return NULL; }
        if (![folder startAccessingSecurityScopedResource]) { *error = ScopePermission; return NULL; }
        SpiteroomCatalogScope *lease = acquireURL(folder, name, YES, error, cancelled, context);
        return (__bridge_retained void *)lease;
    }
}

const char *spiteroom_catalog_scope_path(void *handle) {
    return ((__bridge SpiteroomCatalogScope *)handle).path;
}
int spiteroom_catalog_scope_valid(void *handle) {
    return ((__bridge SpiteroomCatalogScope *)handle).valid;
}
void *spiteroom_catalog_scope_begin(void *handle, const char *const *resources, size_t count, int32_t *error, int (*cancelled)(const void *), const void *context) {
    NSCAssert(!NSThread.isMainThread, @"Catalog coordination must run on a worker");
    @autoreleasepool {
        SpiteroomCatalogScope *lease = (__bridge SpiteroomCatalogScope *)handle;
        NSMutableArray<NSURL *> *items = [NSMutableArray new];
        for (size_t i = 0; i < count; i++) {
            NSString *relative = [NSString stringWithUTF8String:resources[i]];
            if (relative.length == 0 || relative.isAbsolutePath || [relative.pathComponents containsObject:@".."] || [relative.pathComponents containsObject:@"."]) { *error = ScopePermission; return NULL; }
            NSURL *item = [lease.folder URLByAppendingPathComponent:relative isDirectory:NO];
            [items addObject:item];
        }
        return (__bridge_retained void *)begin(lease, NO, items, error, cancelled, context);
    }
}
void spiteroom_catalog_scope_end(void *handle) {
    @autoreleasepool { end((__bridge_transfer SpiteroomCatalogOperation *)handle); }
}
void spiteroom_catalog_scope_release(void *handle) {
    NSCAssert(!NSThread.isMainThread, @"Catalog scope teardown must run on a worker");
    @autoreleasepool { [(__bridge_transfer SpiteroomCatalogScope *)handle finish]; }
}

#if defined(SPITEROOM_CATALOG_SCOPE_TEST) && TARGET_OS_SIMULATOR
// Absent from all application builds. Local simulator fixtures require no
// sandbox extension. Every subsequent native coordination step is identical.
void *spiteroom_catalog_scope_acquire_fixture(const char *path, const char *filename, int32_t *error,
                                              int (*cancelled)(const void *), const void *context) {
    @autoreleasepool {
        NSString *name = catalogFilename(filename);
        NSString *directory = [[NSFileManager.defaultManager stringWithFileSystemRepresentation:path length:strlen(path)] stringByResolvingSymlinksInPath];
        NSString *prefix = [[NSTemporaryDirectory() stringByResolvingSymlinksInPath] stringByAppendingString:@"/"];
        if (name == nil || ![directory hasPrefix:prefix]) { *error = ScopePermission; return NULL; }
        NSURL *folder = [NSURL fileURLWithPath:directory isDirectory:YES];
        return (__bridge_retained void *)acquireURL(folder, name, NO, error, cancelled, context);
    }
}
#endif
