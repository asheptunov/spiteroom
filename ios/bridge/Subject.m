#import <CoreGraphics/CoreGraphics.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <Vision/Vision.h>

// Both buffers belong to Rust for the duration of this synchronous call.
// Input is the already-oriented, sRGB final frame in top-to-bottom RGBA rows.
// Vision's scaled one-component float mask uses the same image pixel grid.
int32_t spiteroom_subject_coverage(const uint8_t *rgba, size_t width, size_t height,
                                  float *coverage, bool (*cancelled)(const void *), const void *context) {
    @autoreleasepool {
        CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, rgba, width * height * 4, NULL);
        CGImageRef image = CGImageCreate(width, height, 8, 32, width * 4, color,
                                        kCGBitmapByteOrder32Big | kCGImageAlphaNoneSkipLast,
                                        provider, NULL, false, kCGRenderingIntentDefault);
        CGColorSpaceRelease(color);
        CGDataProviderRelease(provider);
        if (!image) return 1;

        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc]
            initWithCGImage:image orientation:kCGImagePropertyOrientationUp options:@{}];
        CGImageRelease(image);
        VNGenerateForegroundInstanceMaskRequest *request = [VNGenerateForegroundInstanceMaskRequest new];
        request.revision = VNGenerateForegroundInstanceMaskRequestRevision1;
        if (cancelled(context)) return 3;
        // Vision accepts cancellation while performRequests is executing.
        // Drain our serial timer queue before returning the borrowed context.
        dispatch_queue_t queue = dispatch_queue_create("dev.spiteroom.subject.cancel", DISPATCH_QUEUE_SERIAL);
        dispatch_semaphore_t drained = dispatch_semaphore_create(0);
        dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, queue);
        dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_MSEC),
                                  10 * NSEC_PER_MSEC, 2 * NSEC_PER_MSEC);
        __block BOOL cancellationSent = NO;
        dispatch_source_set_event_handler(timer, ^{
            if (!cancellationSent && cancelled(context)) {
                cancellationSent = YES;
                [request cancel];
#if DEBUG
                NSLog(@"[subject] Vision request cancelled");
#endif
            }
        });
        dispatch_source_set_cancel_handler(timer, ^{ dispatch_semaphore_signal(drained); });
        dispatch_resume(timer);
        NSError *error = nil;
        BOOL performed = [handler performRequests:@[request] error:&error];
        dispatch_source_cancel(timer);
        dispatch_semaphore_wait(drained, DISPATCH_TIME_FOREVER);
        if (cancelled(context)) return 3;
        if (!performed) {
            NSLog(@"[subject] Vision inference failed: %@", error);
            return 1;
        }
        VNInstanceMaskObservation *observation = request.results.firstObject;
        if (!observation || observation.allInstances.count == 0) return 2;
        CVPixelBufferRef mask = [observation generateScaledMaskForImageForInstances:observation.allInstances
                                                                    fromRequestHandler:handler error:&error];
        if (!mask) {
            NSLog(@"[subject] Vision mask scaling failed: %@", error);
            return 1;
        }
        int32_t status = 1;
        if (CVPixelBufferGetWidth(mask) == width && CVPixelBufferGetHeight(mask) == height &&
            CVPixelBufferGetPixelFormatType(mask) == kCVPixelFormatType_OneComponent32Float &&
            CVPixelBufferLockBaseAddress(mask, kCVPixelBufferLock_ReadOnly) == kCVReturnSuccess) {
            const uint8_t *base = CVPixelBufferGetBaseAddress(mask);
            size_t stride = CVPixelBufferGetBytesPerRow(mask);
            if (base && stride >= width * sizeof(float)) {
                for (size_t row = 0; row < height; row++) {
                    memcpy(coverage + row * width, base + row * stride, width * sizeof(float));
                }
                status = 0;
            }
            CVPixelBufferUnlockBaseAddress(mask, kCVPixelBufferLock_ReadOnly);
        }
        CVPixelBufferRelease(mask);
        return cancelled(context) ? 3 : status;
    }
}

bool spiteroom_subject_benchmark_enabled(void) {
#if DEBUG
    return [NSProcessInfo.processInfo.arguments containsObject:@"--bench-subject"];
#else
    return false;
#endif
}
