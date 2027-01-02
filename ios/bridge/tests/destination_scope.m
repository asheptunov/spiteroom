// Exercise the allowed path boundary of a coordinated destination lease.
#import "../Scope.m"

static SpiteroomScope *testScope(void) {
    SpiteroomScope *scope = [SpiteroomScope new];
    scope.ready = dispatch_semaphore_create(0);
    scope.released = dispatch_semaphore_create(0);
    dispatch_semaphore_signal(scope.released);
    return scope;
}

int main(void) {
    @autoreleasepool {
        NSFileManager *files = NSFileManager.defaultManager;
        NSURL *temporary = [NSURL fileURLWithPath:NSTemporaryDirectory() isDirectory:YES];
        NSURL *root = [temporary URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
        NSURL *folder = [root URLByAppendingPathComponent:@"destination" isDirectory:YES];
        NSURL *other = [root URLByAppendingPathComponent:@"other" isDirectory:YES];
        NSURL *file = [root URLByAppendingPathComponent:@"test.dng"];
        assert([files createDirectoryAtURL:folder withIntermediateDirectories:YES attributes:nil error:NULL]);
        assert([files createDirectoryAtURL:other withIntermediateDirectories:YES attributes:nil error:NULL]);
        assert([@"fixture" writeToURL:file atomically:YES encoding:NSUTF8StringEncoding error:NULL]);
        SpiteroomScope *selected = testScope();
        exposePath(selected, folder, folder, @"", YES);
        assert(selected.path != NULL);
        assert(strcmp(selected.path, folder.URLByResolvingSymlinksInPath.path.fileSystemRepresentation) == 0);
        SpiteroomScope *wrong = testScope();
        exposePath(wrong, folder, other, @"", YES);
        assert(wrong.path == NULL && wrong.error == ScopePermission);
        SpiteroomScope *notFolder = testScope();
        exposePath(notFolder, file, file, @"", YES);
        assert(notFolder.path == NULL && notFolder.error == ScopePermission);
        SpiteroomScope *readable = testScope();
        exposePath(readable, file, file, @"", NO);
        assert(readable.path != NULL);
        assert([files removeItemAtURL:root error:NULL]);
        puts("destination scope: selected folder only, reject other folder and reject file for write, allow read file");
    }
    return 0;
}
