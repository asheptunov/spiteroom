// Simulator-native integration probe of the actual URL and completion paths.
#import "../BatchDestination.m"
#include <stdio.h>

// Model UIKit's attached presentation relationship without presenting on
// the command-line probe's nonexistent app scene.
@interface SimulatedPresentedController : UIViewController
@property(nonatomic, weak) UIViewController *presenter;
@property(nonatomic) BOOL dismissed;
@end
@implementation SimulatedPresentedController
- (UIViewController *)presentingViewController { return self.presenter; }
- (void)dismissViewControllerAnimated:(BOOL)flag completion:(void (^)(void))completion {
    self.dismissed = YES;
    self.presenter = nil;
    if (completion != nil) completion();
}
@end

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
        UIViewController *detached = [UIViewController new];
        [detached loadViewIfNeeded];
        NSCAssert(!spiteroom_present_batch_destination(detached, paths, 2, true) &&
            !spiteroom_batch_destination_active(), @"Detached presenter cannot reserve a destination");
        SpiteroomBatchDestination *failed = start(urls);
        failed.controller = detached;
        [failed validatePresentation];
        NSCAssert(take() == BatchDestinationFailed && take() == BatchDestinationPending,
            @"A refused presentation must release the session without waiting for a UIKit callback");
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
        // A connected native activity can be temporarily invisible. Only a
        // scene disconnect invalidates the session, leaving its JPEGs readable.
        NSString *marker = [root stringByAppendingPathComponent:@"shared"];
        NSCAssert([@"" writeToFile:marker atomically:YES encoding:NSUTF8StringEncoding error:NULL], @"Handoff marker");
        NSCAssert([manager setAttributes:@{NSFileModificationDate: [NSDate dateWithTimeIntervalSince1970:1]}
            ofItemAtPath:marker error:NULL], @"Expired marker fixture");
        old = start(urls);
        UIActivityViewController *oldActivity = [old shareController];
        SimulatedPresentedController *presented = [SimulatedPresentedController new];
        UIViewController *presenter = [UIViewController new];
        presented.presenter = presenter;
        old.controller = presented;
        [old confirmPresentation];
        NSCAssert(old.presentationConfirmed, @"The initial presentation relationship is confirmed");
        // A recipient no longer on screen can still finish asynchronously.
        presented.presenter = nil;
        [old validatePresentation];
        NSCAssert(spiteroom_batch_destination_active(), @"A previously attached activity can be temporarily invisible");
        presented.presenter = presenter;
        spiteroom_interrupt_batch_destination();
        NSCAssert(presented.dismissed, @"Disconnect dismisses the old attached controller");
        NSCAssert(take() == BatchDestinationInterrupted && take() == BatchDestinationPending,
            @"Disconnect must unlock Gallery for a retry");
        NSDate *updated = [manager attributesOfItemAtPath:marker error:NULL][NSFileModificationDate];
        NSCAssert([updated timeIntervalSinceNow] > -5 && [manager fileExistsAtPath:first] &&
            [manager fileExistsAtPath:second], @"Disconnect refreshes the marker and leaves borrowed files intact");
        next = start(urls);
        oldActivity.completionWithItemsHandler(UIActivityTypeCopyToPasteboard, YES, nil, nil);
        NSCAssert(spiteroom_batch_destination_active() && take() == BatchDestinationPending,
            @"Late delivery from the disconnected scene cannot finish a new session");
        [next documentPickerWasCancelled:picker];
        NSCAssert(take() == BatchDestinationCancelled, @"New scene can finish its own destination");
        [manager removeItemAtPath:root error:NULL];
        puts("batch destination: exact URLs, activity completion, cancellation, failure, stale callbacks, partial picker, refused presentation and scene disconnect/retry passed");
    }
    return 0;
}
