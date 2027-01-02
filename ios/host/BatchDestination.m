#import "BatchDestination.h"

// Keep these results in sync with Rust's export_handoff module.
typedef NS_ENUM(int, BatchDestinationResult) {
    BatchDestinationPending = 0,
    BatchDestinationCompleted = 1,
    BatchDestinationCancelled = 2,
    BatchDestinationPartial = 3,
    BatchDestinationFailed = 4,
    BatchDestinationInterrupted = 5,
};

@interface SpiteroomBatchDestination : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
@property(nonatomic, copy) NSArray<NSURL *> *urls;
@property(nonatomic, weak) UIViewController *controller;
@property(nonatomic) BOOL presentationConfirmed;
- (void)finish:(BatchDestinationResult)result;
- (UIActivityViewController *)shareController;
- (void)confirmPresentation;
- (void)validatePresentation;
- (void)interrupt;
@end

static SpiteroomBatchDestination *activeDestination;
static BatchDestinationResult destinationResult;
static CFAbsoluteTime destinationDismissedAt;

bool spiteroom_batch_destination_active(void) {
    return activeDestination != nil || CFAbsoluteTimeGetCurrent() - destinationDismissedAt < 0.25;
}

void spiteroom_interrupt_batch_destination(void) {
    [activeDestination interrupt];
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

// UIKit does not call the completion block when it refuses a presentation.
// Once attached, the native destination can legitimately outlive visibility
// while its activity runs. Only check the initial presentation relationship.
- (void)confirmPresentation {
    if (self.controller.presentingViewController != nil) self.presentationConfirmed = YES;
}

- (void)validatePresentation {
    if (activeDestination != self) return;
    [self confirmPresentation];
    if (!self.presentationConfirmed) [self finish:BatchDestinationFailed];
}

- (void)interrupt {
    if (activeDestination != self) return;
    UIViewController *controller = self.controller;
    // A recipient may keep its URL after our scene disconnects. Preserve the
    // marker's recovery grace even if the Rust polling loop has stopped.
    NSURL *marker = [self.urls.firstObject.URLByDeletingLastPathComponent URLByAppendingPathComponent:@"shared"];
    [NSFileManager.defaultManager setAttributes:@{NSFileModificationDate: NSDate.date} ofItemAtPath:marker.path error:NULL];
    // End this session before dismissing it. A late delegate or activity
    // completion must never complete a newer destination.
    [self finish:BatchDestinationInterrupted];
    if (controller.presentingViewController != nil) {
        [controller dismissViewControllerAnimated:NO completion:nil];
    }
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
    UIWindow *window = presenter.viewIfLoaded.window;
    UIWindowScene *scene = window.windowScene;
    if (spiteroom_batch_destination_active() || window == nil || scene == nil ||
        scene.activationState != UISceneActivationStateForegroundActive ||
        presenter.presentedViewController != nil || presenter.isBeingDismissed) return false;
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
    destination.controller = controller;
    destinationResult = BatchDestinationPending;
    activeDestination = destination;
    [presenter presentViewController:controller animated:YES completion:^{
        [destination confirmPresentation];
    }];
    [destination confirmPresentation];
    if (!destination.presentationConfirmed) {
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            [destination validatePresentation];
        });
    }
    return true;
}
