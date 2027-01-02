#import <UIKit/UIKit.h>
#include <stdlib.h>
#import "../host/Host.h"

int main(void) {
    @autoreleasepool {
        const char *rawPath = NULL;
#if DEBUG && defined(SPITEROOM_FIXTURE_ENABLED_YES)
        NSURL *sample = [NSBundle.mainBundle URLForResource:@"DSC00121" withExtension:@"ARW"];
        rawPath = sample.fileSystemRepresentation;
#endif
        // winit owns UIApplicationMain and the native touch event loop.
        spiteroom_main(rawPath);
        NSLog(@"[spiteroom-ios] Rust entry point returned");
        return EXIT_FAILURE;
    }
}
