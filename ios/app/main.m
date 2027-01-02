#import <UIKit/UIKit.h>
#include <stdlib.h>
#import "../host/Host.h"

int main(void) {
    @autoreleasepool {
        const char *rawPath = NULL;
#if DEBUG && defined(SPITEROOM_FIXTURE_ENABLED_YES)
        NSURL *sample = [NSBundle.mainBundle URLForResource:@"DSC00121" withExtension:@"ARW"];
        if ([NSProcessInfo.processInfo.arguments containsObject:@"--catalog-fixture"]) {
            NSFileManager *manager = NSFileManager.defaultManager;
            NSError *error = nil;
            NSURL *documents = [manager URLForDirectory:NSDocumentDirectory
                inDomain:NSUserDomainMask appropriateForURL:nil create:YES error:&error];
            NSURL *fixtures = [documents URLByAppendingPathComponent:@"Spiteroom Debug Fixture" isDirectory:YES];
            NSURL *destination = [fixtures URLByAppendingPathComponent:@"DSC00121.ARW"];
            if (sample != nil && fixtures != nil && [manager createDirectoryAtURL:fixtures withIntermediateDirectories:YES attributes:nil error:&error]
                && ![manager fileExistsAtPath:destination.path]) {
                [manager copyItemAtURL:sample toURL:destination error:&error];
            }
            if (error != nil) NSLog(@"[spiteroom-ios] fixture preparation failed: %@", error);
        } else {
            rawPath = sample.fileSystemRepresentation;
        }
#endif
        // winit owns UIApplicationMain and the native touch event loop.
        spiteroom_main(rawPath);
        NSLog(@"[spiteroom-ios] Rust entry point returned");
        return EXIT_FAILURE;
    }
}
