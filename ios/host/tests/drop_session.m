// Simulator-only integration probe of the actual native drop session state.
#import "../DragDrop.m"
#include <stdio.h>

static NSString *stagingRoot;
static NSUInteger completions;
static NSUInteger delivered;
static NSUInteger cancelledCompletions;

const char *spiteroom_drop_stage_root(void) {
    return stagingRoot.fileSystemRepresentation;
}
bool spiteroom_drop_accepts_name(const char *name) {
    return [[[NSString stringWithUTF8String:name] pathExtension] caseInsensitiveCompare:@"dng"] == NSOrderedSame;
}
bool spiteroom_dropped_file(const char *path) {
    delivered++;
    [NSFileManager.defaultManager removeItemAtPath:[[NSString stringWithUTF8String:path] stringByDeletingLastPathComponent] error:NULL];
    return true;
}
void spiteroom_drop_finished(const char *error) {
    completions++;
    if (error != NULL) cancelledCompletions++;
}

static SpiteroomDropBatch *startBatch(NSUInteger remaining) {
    NSCAssert(activeDrop == nil, @"The previous batch must release the drop target");
    SpiteroomDropBatch *batch = [SpiteroomDropBatch new];
    batch.remaining = remaining;
    batch.files = [NSMutableArray array];
    batch.progress = [NSMutableArray array];
    activeDrop = batch;
    return batch;
}

int main(void) {
    @autoreleasepool {
        NSString *root = [NSTemporaryDirectory() stringByAppendingPathComponent:NSUUID.UUID.UUIDString];
        stagingRoot = [root stringByAppendingPathComponent:@"staged"];
        NSFileManager *manager = NSFileManager.defaultManager;
        NSCAssert([manager createDirectoryAtPath:stagingRoot withIntermediateDirectories:YES attributes:nil error:NULL], @"Staging directory");
        NSURL *source = [NSURL fileURLWithPath:[root stringByAppendingPathComponent:@"source.dng"]];
        NSCAssert([@"generated source bytes" writeToURL:source atomically:YES encoding:NSUTF8StringEncoding error:NULL], @"Fixture");

        // Neither provider has responded. A cloud provider might never call
        // back, so cancel must complete independently of remaining callbacks.
        SpiteroomDropBatch *old = startBatch(2);
        spiteroom_drop_cancel();
        NSCAssert(!spiteroom_drop_loading() && completions == 1 && cancelledCompletions == 1,
            @"Stalled provider must not hold Gallery busy");

        SpiteroomDropBatch *next = startBatch(1);
        providerCompleted(old, source, nil, @"late.dng", UTTypeData.identifier);
        NSCAssert(activeDrop == next && next.remaining == 1 && completions == 1 && delivered == 0,
            @"Old callback cannot affect the newer session");
        NSCAssert([manager contentsOfDirectoryAtPath:stagingRoot error:NULL].count == 0,
            @"Late provider did not stage bytes");

        // An admitted local copy still owns cleanup. Cancel must wait for it,
        // but it must not wait for the other completely stalled provider.
        next.remaining = 2;
        NSCAssert(spiteroom_drop_admit(&next->admission), @"Admit local copy");
        NSURL *copy = stageFile(next, source, @"local.dng", UTTypeData.identifier);
        NSCAssert(copy != nil, @"Local copy");
        spiteroom_drop_cancel();
        NSCAssert(activeDrop == next && spiteroom_drop_cancelling() && completions == 1,
            @"Cancellation must drain admitted work");
        receivedFile(next, copy, YES);
        NSCAssert(!spiteroom_drop_loading() && completions == 2 && cancelledCompletions == 2 && delivered == 0,
            @"Only local work needs to drain");
        NSCAssert([manager contentsOfDirectoryAtPath:stagingRoot error:NULL].count == 0,
            @"Cancelled local copy was removed");

        SpiteroomDropBatch *final = startBatch(1);
        providerCompleted(next, source, nil, @"old.dng", UTTypeData.identifier);
        NSCAssert(activeDrop == final && final.remaining == 1 && completions == 2,
            @"Late callbacks remain isolated after a second cancellation");
        NSCAssert(spiteroom_drop_admit(&final->admission), @"Retry admission");
        NSURL *valid = stageFile(final, source, @"retry.dng", UTTypeData.identifier);
        NSCAssert(valid != nil, @"Retry copy");
        receivedFile(final, valid, YES);
        NSCAssert(!spiteroom_drop_loading() && completions == 3 && cancelledCompletions == 2 && delivered == 1,
            @"Retry must complete normally");
        NSCAssert([manager contentsOfDirectoryAtPath:stagingRoot error:NULL].count == 0,
            @"No staged files after transfer");
        [manager removeItemAtPath:root error:NULL];
        puts("drop-session: stalled provider cancellation, late callback isolation and retry passed");
    }
    return 0;
}
