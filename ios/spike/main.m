#import <UIKit/UIKit.h>
#include <stdlib.h>
#import "../host/Host.h"

int main(void) {
    @autoreleasepool {
        NSURL *sample = [NSBundle.mainBundle URLForResource:@"DSC00121"
                                              withExtension:@"ARW"];
        if (sample == nil) {
            NSLog(@"Spiteroom Spike is missing its bundled DSC00121.ARW fixture");
            return EXIT_FAILURE;
        }

        // winit owns UIApplicationMain and the native touch event loop.
        spiteroom_main(sample.fileSystemRepresentation);
        NSLog(@"[ios-prototype] Rust entry point returned");
        return EXIT_SUCCESS;
    }
}
