// Simulator-native integration probe of the actual URL and completion paths.
#import "../BatchDestination.m"
#include <stdio.h>

static SpiteroomBatchDestination *start(NSArray<NSURL *> *urls) {
    NSCAssert(activeDestination == nil, @"Previous destination must be finished");
    SpiteroomBatchDestination *destination = [SpiteroomBatchDestination new];
    destination.urls = urls;
    destinationResult = BatchDestinationPending;
    activeDestination = destination;
    return destination;
}

static int take(void) {
    // Skip animation grace period in this non-presented test.
    destinationDismissedAt = 0;
    return spiteroom_take_export_destination_result();
}

int main(void) {
    @autoreleasepool {
        NSString *root = [NSTemporaryDirectory() stringByAppendingPathComponent:NSUUID.UUID.UUIDString];
        NSFileManager *manager = NSFileManager.defaultManager;
        NSCAssert([manager createDirectoryAtPath:root withIntermediateDirectories:YES attributes:nil error:NULL], @"Fixture directory");
        NSString *first = [root stringByAppendingPathComponent:@"one.jpg"];
        NSString *second = [root stringByAppendingPathComponent:@"two.jpg"];
        NSCAssert([@"generated first" writeToFile:first atomically:YES encoding:NSUTF8StringEncoding error:NULL], @"First fixture");
        NSCAssert([@"generated second" writeToFile:second atomically:YES encoding:NSUTF8StringEncoding error:NULL], @"Second fixture");
        const char *paths[] = {first.fileSystemRepresentation, second.fileSystemRepresentation};
        NSArray<NSURL *> *urls = exportURLs(paths, 2);
        NSCAssert(urls.count == 2 && [urls[0].path isEqualToString:first] && [urls[1].path isEqualToString:second], @"Both ordered file URLs");
        NSCAssert([[[NSString alloc] initWithContentsOfURL:urls[0] encoding:NSUTF8StringEncoding error:NULL] isEqualToString:@"generated first"], @"First exact bytes");
        NSCAssert([[[NSString alloc] initWithContentsOfURL:urls[1] encoding:NSUTF8StringEncoding error:NULL] isEqualToString:@"generated second"], @"Second exact bytes");
        const char *raw[] = {"/tmp/private.dng"};
        NSCAssert(exportURLs(raw, 1) == nil, @"Reject an original RAW");
        NSCAssert(exportURLs(paths, 0) == nil, @"Reject empty batch");
        NSCAssert(!spiteroom_present_batch_destination(nil, paths, 2, true), @"Unavailable presenter must not start a share");
        UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForExportingURLs:urls asCopy:YES];
        SpiteroomBatchDestination *old = start(urls);
        NSCAssert(spiteroom_batch_destination_active() && take() == BatchDestinationPending, @"Pending until native completion");
        [old documentPickerWasCancelled:picker];
        NSCAssert(take() == BatchDestinationCancelled && take() == BatchDestinationPending, @"Consume cancellation once");
        SpiteroomBatchDestination *next = start(urls);
        [old finish:BatchDestinationCompleted];
        NSCAssert(spiteroom_batch_destination_active() && take() == BatchDestinationPending, @"Late callbacks cannot complete another destination");
        UIActivityViewController *share = [next shareController];
        NSCAssert(share.completionWithItemsHandler != nil, @"Native activity completion is connected");
        share.completionWithItemsHandler(nil, NO, nil, [NSError errorWithDomain:@"test" code:1 userInfo:nil]);
        NSCAssert(take() == BatchDestinationFailed, @"Failed share can retry");
        next = start(urls);
        share = [next shareController];
        share.completionWithItemsHandler(nil, NO, nil, nil);
        NSCAssert(take() == BatchDestinationCancelled, @"Dismissed share can retry");
        next = start(urls);
        share = [next shareController];
        share.completionWithItemsHandler(UIActivityTypeCopyToPasteboard, YES, nil, nil);
        NSCAssert(take() == BatchDestinationCompleted, @"Successful share completes");
        NSCAssert([manager fileExistsAtPath:first] && [manager fileExistsAtPath:second], @"Native side borrows staged files");
        next = start(urls);
        [next documentPicker:picker didPickDocumentsAtURLs:@[urls[0]]];
        NSCAssert(take() == BatchDestinationPartial, @"Partial picker result preserved");
        [manager removeItemAtPath:root error:NULL];
        puts("batch destination: exact URLs, activity completion, cancellation, failure, stale callbacks and partial picker passed");
    }
    return 0;
}
