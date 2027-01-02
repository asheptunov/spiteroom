// Standalone synthetic native coordination probe. Never shipped in Spiteroom.
#import <UIKit/UIKit.h>
#import <sqlite3.h>
#import "../../ios/bridge/CatalogScope.h"
#import "../../ios/bridge/Scope.h"
#include <stdio.h>
#include <stdatomic.h>
#include <stdlib.h>

extern void *spiteroom_catalog_scope_acquire_fixture(const char *, const char *, int32_t *, int (*)(const void *), const void *);

static int neverCancelled(__unused const void *context) { return 0; }
static int cancelled(const void *context) { return atomic_load((const atomic_bool *)context); }
static void require(BOOL success, NSString *message) {
    if (!success) {
        fprintf(stderr, "FAIL: %s\n", message.UTF8String);
        exit(1);
    }
}
static void *acquire(NSURL *folder) {
    int32_t error = 0;
    void *scope = spiteroom_catalog_scope_acquire_fixture(folder.path.fileSystemRepresentation, "Library.rpedb", &error, neverCancelled, NULL);
    require(scope != NULL, [NSString stringWithFormat:@"fixture acquisition error %d", error]);
    require(spiteroom_catalog_scope_valid(scope), @"invalid new scope");
    require(spiteroom_catalog_scope_path(scope) != NULL, @"no coordinated path");
    return scope;
}
static BOOL waitInvalid(void *scope) {
    for (NSUInteger i = 0; i < 200; i++) {
        if (!spiteroom_catalog_scope_valid(scope)) return YES;
        [NSThread sleepForTimeInterval:0.01];
    }
    return NO;
}

static void competingWriter(NSURL *folder, NSURL *item, BOOL activeBatch) {
    void *scope = acquire(folder);
    int32_t scopeError = 0;
    const char *declared[] = {"fixture.xmp"};
    BOOL resource = [item.pathExtension isEqualToString:@"xmp"];
    void *operation = spiteroom_catalog_scope_begin(scope, resource ? declared : NULL, resource ? 1 : 0, &scopeError, neverCancelled, NULL);
    require(operation != NULL, [NSString stringWithFormat:@"write coordination error %d", scopeError]);
    NSURL *database = [folder URLByAppendingPathComponent:@"Library.rpedb"];
    sqlite3 *connection = NULL;
    require(sqlite3_open(database.path.fileSystemRepresentation, &connection) == SQLITE_OK, @"open synthetic catalog");
    require(sqlite3_exec(connection, "PRAGMA journal_mode=WAL; INSERT INTO photos VALUES (4)", NULL, NULL, NULL) == SQLITE_OK, @"write synthetic catalog");
    if (!activeBatch) {
        require(sqlite3_close(connection) == SQLITE_OK, @"close idle connection");
        spiteroom_catalog_scope_end(operation);
    }
    dispatch_semaphore_t writerDone = dispatch_semaphore_create(0);
    dispatch_semaphore_t entered = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *failure = nil;
        [NSFileCoordinator.new coordinateWritingItemAtURL:item options:0 error:&failure byAccessor:^(__unused NSURL *url) { dispatch_semaphore_signal(entered); }];
        require(failure == nil, failure.localizedDescription);
        dispatch_semaphore_signal(writerDone);
    });
    if (activeBatch) {
        require(dispatch_semaphore_wait(entered, dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC)) != 0, @"writer entered during operation");
        require(sqlite3_close(connection) == SQLITE_OK, @"close synthetic catalog");
        spiteroom_catalog_scope_end(operation);
    }
    spiteroom_catalog_scope_release(scope);
    require(dispatch_semaphore_wait(writerDone, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) == 0, @"external writer did not resume after release");
    fprintf(stdout, "PASS: competing %s writer waited until SQLite shutdown (%s batch)\n", item.lastPathComponent.UTF8String, activeBatch ? "active" : "idle");
    [NSThread sleepForTimeInterval:0.35];
}

static void cancelQueuedBatch(NSURL *folder) {
    void *scope = acquire(folder);
    int32_t error = 0;
    void *active = spiteroom_catalog_scope_begin(scope, NULL, 0, &error, neverCancelled, NULL);
    require(active != NULL, @"initial write batch unavailable");
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block atomic_bool cancel;
    atomic_init(&cancel, false);
    __block BOOL rejected = NO;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        int32_t failure = 0;
        void *queued = spiteroom_catalog_scope_begin(scope, NULL, 0, &failure, cancelled, &cancel);
        rejected = queued == NULL && failure == ScopeCancelled;
        if (queued != NULL) spiteroom_catalog_scope_end(queued);
        dispatch_semaphore_signal(done);
    });
    [NSThread sleepForTimeInterval:0.1];
    atomic_store(&cancel, true);
    BOOL completed = dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) == 0;
    spiteroom_catalog_scope_end(active);
    require(completed && rejected, @"queued native coordination did not cancel while a batch was active");
    spiteroom_catalog_scope_release(scope);
    fprintf(stdout, "PASS: queued native coordination cancelled during active batch\n");
}

static void runProbe(void) {
    NSString *path = [NSTemporaryDirectory() stringByAppendingPathComponent:NSUUID.UUID.UUIDString];
    NSURL *folder = [NSURL fileURLWithPath:path isDirectory:YES];
    NSError *error = nil;
    require([NSFileManager.defaultManager createDirectoryAtURL:folder withIntermediateDirectories:NO attributes:nil error:&error], error.localizedDescription);
    NSURL *database = [folder URLByAppendingPathComponent:@"Library.rpedb"];
    sqlite3 *seed = NULL;
    require(sqlite3_open(database.path.fileSystemRepresentation, &seed) == SQLITE_OK, @"seed synthetic catalog");
    require(sqlite3_exec(seed, "CREATE TABLE photos(rating INTEGER)", NULL, NULL, NULL) == SQLITE_OK, @"seed photos");
    require(sqlite3_close(seed) == SQLITE_OK, @"close seed");
    int32_t badError = 0;
    const uint8_t badBookmark[] = {0x00, 0x01};
    require(spiteroom_catalog_scope_acquire(badBookmark, sizeof(badBookmark), "Library.rpedb", &badError, neverCancelled, NULL) == NULL, @"accepted an invalid bookmark");
    fprintf(stdout, "PASS: invalid bookmark rejected\n");
    cancelQueuedBatch(folder);
    competingWriter(folder, database, YES);
    competingWriter(folder, database, NO);
    competingWriter(folder, [folder URLByAppendingPathComponent:@"Library.rpedb-wal"], YES);
    competingWriter(folder, [folder URLByAppendingPathComponent:@"Library.rpedb-shm"], YES);
    competingWriter(folder, [folder URLByAppendingPathComponent:@"Library.rpedb.portable-id"], YES);
    competingWriter(folder, [folder URLByAppendingPathComponent:@"Library.rpedb.portable-lock"], YES);
    competingWriter(folder, [folder URLByAppendingPathComponent:@"Library.rpedb-journal"], YES);
    NSURL *xmp = [folder URLByAppendingPathComponent:@"fixture.xmp"];
    require([@"test" writeToURL:xmp atomically:YES encoding:NSUTF8StringEncoding error:&error], @"seed declared XMP");
    competingWriter(folder, xmp, YES);
    competingWriter(folder, [folder URLByAppendingPathComponent:@"Library.rpedb.portable-id.pending"], YES);
    competingWriter(folder, folder, YES);
    competingWriter(folder, folder, NO);

    [NSThread sleepForTimeInterval:0.25];
    // The previous coordinated writer has finished; its presenter events can
    // still be delivered asynchronously before a user begins a fresh session.
    void *scope = acquire(folder);
    int32_t scopeError = 0;
    void *operation = spiteroom_catalog_scope_begin(scope, NULL, 0, &scopeError, neverCancelled, NULL);
    require(operation != NULL, @"background probe could not begin coordination");
    sqlite3 *active = NULL;
    require(sqlite3_open(database.path.fileSystemRepresentation, &active) == SQLITE_OK, @"open background probe catalog");
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSNotificationCenter.defaultCenter postNotificationName:UIApplicationDidEnterBackgroundNotification object:UIApplication.sharedApplication];
    });
    require(waitInvalid(scope), @"background notification did not revoke the active presenter");
    dispatch_semaphore_t backgroundWriter = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        [NSFileCoordinator.new coordinateWritingItemAtURL:database options:0 error:NULL byAccessor:^(__unused NSURL *url) {
            dispatch_semaphore_signal(backgroundWriter);
        }];
    });
    require(dispatch_semaphore_wait(backgroundWriter, dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC)) != 0, @"writer entered before backgrounded SQLite closed");
    require(sqlite3_close(active) == SQLITE_OK, @"close backgrounded catalog");
    spiteroom_catalog_scope_end(operation);
    spiteroom_catalog_scope_release(scope);
    require(dispatch_semaphore_wait(backgroundWriter, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) == 0, @"backgrounded writer did not resume after close");
    dispatch_sync(dispatch_get_main_queue(), ^{
        [NSNotificationCenter.defaultCenter postNotificationName:UIApplicationWillEnterForegroundNotification object:UIApplication.sharedApplication];
    });
    scope = acquire(folder);
    require(spiteroom_catalog_scope_valid(scope), @"fresh foreground acquisition failed");
    spiteroom_catalog_scope_release(scope);
    fprintf(stdout, "PASS: background revoked, fresh acquisition succeeded\n");
    require([NSFileManager.defaultManager removeItemAtURL:folder error:&error], error.localizedDescription);
    NSURL *package = [NSURL fileURLWithPath:[NSTemporaryDirectory() stringByAppendingPathComponent:[NSUUID.UUID.UUIDString stringByAppendingPathExtension:@"bundle"]] isDirectory:YES];
    require([NSFileManager.defaultManager createDirectoryAtURL:package withIntermediateDirectories:NO attributes:nil error:&error], error.localizedDescription);
    NSNumber *isPackage = nil;
    require([package getResourceValue:&isPackage forKey:NSURLIsPackageKey error:&error], @"query package classification");
    if (isPackage.boolValue) {
        NSURL *db = [package URLByAppendingPathComponent:@"Library.rpedb"];
        NSURL *marker = [package URLByAppendingPathComponent:@"Library.rpedb.portable-id"];
        require(sqlite3_open(db.path.fileSystemRepresentation, &seed) == SQLITE_OK, @"seed package catalog");
        require(sqlite3_exec(seed, "CREATE TABLE photos(rating INTEGER)", NULL, NULL, NULL) == SQLITE_OK, @"seed package photos");
        require(sqlite3_close(seed) == SQLITE_OK, @"close package seed");
        require([@"test" writeToURL:marker atomically:YES encoding:NSUTF8StringEncoding error:&error], @"seed package marker");
        competingWriter(package, marker, YES);
        [NSThread sleepForTimeInterval:0.25];
        competingWriter(package, marker, NO);
        fprintf(stdout, "PASS: package child coordination protected catalog sibling\n");
    } else {
        fprintf(stdout, "BLOCKED: simulator did not recognize synthetic .bundle as package\n");
    }
    require([NSFileManager.defaultManager removeItemAtURL:package error:&error], error.localizedDescription);
    fprintf(stdout, "Native portable scope probe passed.\n");
    exit(0);
}

@interface ProbeSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@property(nonatomic) BOOL started;
@end
@implementation ProbeSceneDelegate
- (void)scene:(UIScene *)scene willConnectToSession:(__unused UISceneSession *)session options:(__unused UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = UIViewController.new;
    [self.window makeKeyAndVisible];
}
- (void)sceneDidBecomeActive:(__unused UIScene *)scene {
    if (self.started) return;
    self.started = YES;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool { runProbe(); }
    });
}
@end
@interface ProbeDelegate : UIResponder <UIApplicationDelegate>
@end
@implementation ProbeDelegate
- (UISceneConfiguration *)application:(__unused UIApplication *)application configurationForConnectingSceneSession:(UISceneSession *)session options:(__unused UISceneConnectionOptions *)options {
    UISceneConfiguration *config = [[UISceneConfiguration alloc] initWithName:@"Probe" sessionRole:session.role];
    config.delegateClass = ProbeSceneDelegate.class;
    return config;
}
@end
int main(int argc, char *argv[]) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(ProbeDelegate.class)); }
}
