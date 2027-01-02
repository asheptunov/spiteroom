#import "BatchDestination.h"

// Keep these results in sync with Rust's export_handoff module.
typedef NS_ENUM(int, BatchDestinationResult) {
    BatchDestinationPending = 0,
    BatchDestinationCompleted = 1,
    BatchDestinationCancelled = 2,
    BatchDestinationPartial = 3,
    BatchDestinationFailed = 4,
};

@interface SpiteroomBatchDestination : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
@property(nonatomic, copy) NSArray<NSURL *> *urls;
- (void)finish:(BatchDestinationResult)result;
- (UIActivityViewController *)shareController;
@end

static SpiteroomBatchDestination *activeDestination;
static BatchDestinationResult destinationResult;
static CFAbsoluteTime destinationDismissedAt;

bool spiteroom_batch_destination_active(void) {
    return activeDestination != nil || CFAbsoluteTimeGetCurrent() - destinationDismissedAt < 0.25;
}

int spiteroom_take_export_destination_result(void) {
    if (spiteroom_batch_destination_active()) return BatchDestinationPending;
    BatchDestinationResult result = destinationResult;
    destinationResult = BatchDestinationPending;
    return result;
}

@implementation SpiteroomBatchDestination
- (void)finish:(BatchDestinationResult)result {
    if (activeDestination != self) return;
    destinationResult = result;
    destinationDismissedAt = CFAbsoluteTimeGetCurrent();
    activeDestination = nil;
}

- (void)presentationControllerDidDismiss:(UIPresentationController *)presentationController {
    [self finish:BatchDestinationCancelled];
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    [self finish:BatchDestinationCancelled];
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    [self finish:urls.count == self.urls.count ? BatchDestinationCompleted : BatchDestinationPartial];
}

- (UIActivityViewController *)shareController {
    UIActivityViewController *controller = [[UIActivityViewController alloc]
        initWithActivityItems:self.urls applicationActivities:nil];
    controller.completionWithItemsHandler = ^(UIActivityType type, BOOL completed,
        NSArray *returnedItems, NSError *error) {
        [self finish:error != nil ? BatchDestinationFailed :
            completed ? BatchDestinationCompleted : BatchDestinationCancelled];
    };
    return controller;
}
@end

static NSArray<NSURL *> *exportURLs(const char *const *paths, size_t count) {
    if (paths == NULL || count == 0) return nil;
    NSMutableArray<NSURL *> *urls = [NSMutableArray arrayWithCapacity:count];
    for (size_t index = 0; index < count; index++) {
        if (paths[index] == NULL || paths[index][0] != '/') return nil;
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:paths[index] isDirectory:NO relativeToURL:nil];
        if (![url.pathExtension.lowercaseString isEqualToString:@"jpg"]) return nil;
        [urls addObject:url];
    }
    return urls;
}

bool spiteroom_present_batch_destination(UIViewController *presenter,
    const char *const *paths, size_t count, bool share) {
    if (spiteroom_batch_destination_active() || presenter == nil || presenter.presentedViewController != nil) return false;
    NSArray<NSURL *> *urls = exportURLs(paths, count);
    if (urls == nil) return false;
    SpiteroomBatchDestination *destination = [SpiteroomBatchDestination new];
    destination.urls = urls;
    UIViewController *controller;
    if (share) {
        controller = [destination shareController];
        UIPopoverPresentationController *popover = controller.popoverPresentationController;
        popover.sourceView = presenter.view;
        CGRect safe = UIEdgeInsetsInsetRect(presenter.view.bounds, presenter.view.safeAreaInsets);
        popover.sourceRect = CGRectMake(CGRectGetMidX(safe), CGRectGetMidY(safe), 1, 1);
    } else {
        UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc]
            initForExportingURLs:urls asCopy:YES];
        picker.delegate = destination;
        picker.presentationController.delegate = destination;
        controller = picker;
    }
    destinationResult = BatchDestinationPending;
    activeDestination = destination;
    [presenter presentViewController:controller animated:YES completion:nil];
    return true;
}
