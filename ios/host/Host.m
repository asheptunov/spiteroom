#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <objc/runtime.h>
#include <math.h>
#include <stdlib.h>

#import "Host.h"
#import "DragDrop.h"
#import "BatchDestination.h"
extern void spiteroom_trackpad_pan(double x, double y, double dx, double dy);
extern void spiteroom_trackpad_pinch(double x, double y, double scale);

static __weak UIWindowScene *connectedScene;
static __weak UIWindow *winitWindow;
static void cancelFilesPicker(void);

static CGPoint panDeltaInView(UIView *view, CGPoint delta) {
    id<UICoordinateSpace> screen = view.window.windowScene.screen.fixedCoordinateSpace;
    if (screen == nil) {
        return delta;
    }
    CGPoint origin = [view convertPoint:CGPointZero fromCoordinateSpace:screen];
    CGPoint end = [view convertPoint:delta fromCoordinateSpace:screen];
    return CGPointMake(end.x - origin.x, end.y - origin.y);
}

static NSString *viewAxes(UIView *view, id<UICoordinateSpace> space) {
    CGPoint origin = [view convertPoint:CGPointZero toCoordinateSpace:space];
    CGPoint x = [view convertPoint:CGPointMake(1, 0) toCoordinateSpace:space];
    CGPoint y = [view convertPoint:CGPointMake(0, 1) toCoordinateSpace:space];
    return [NSString stringWithFormat:@"{x=(%.2f,%.2f),y=(%.2f,%.2f)}",
            x.x - origin.x, x.y - origin.y, y.x - origin.x, y.y - origin.y];
}

@interface SpiteroomTrackpad : NSObject
- (instancetype)initWithView:(UIView *)view;
@end

@implementation SpiteroomTrackpad {
    CGPoint _panAnchor;
    CGPoint _panDisplayTranslation;
    CGPoint _panViewTranslation;
    CGPoint _panDefaultTranslation;
    CGPoint _panViewStart;
    CGPoint _panViewEnd;
    NSUInteger _panCount;
    CGPoint _pinchAnchor;
    CGFloat _pinchScale;
}

- (instancetype)initWithView:(UIView *)view {
    self = [super init];
    if (self) {
        UIPanGestureRecognizer *pan =
            [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(pan:)];
        pan.name = @"Spiteroom trackpad pan";
        pan.allowedScrollTypesMask = UIScrollTypeMaskContinuous;

        UIPinchGestureRecognizer *pinch =
            [[UIPinchGestureRecognizer alloc] initWithTarget:self action:@selector(pinch:)];
        pinch.name = @"Spiteroom trackpad pinch";

        for (UIGestureRecognizer *gesture in @[pan, pinch]) {
            // Scroll and transform events have no UITouches. winit still owns all touches.
            gesture.allowedTouchTypes = @[];
            gesture.cancelsTouchesInView = NO;
            gesture.delaysTouchesEnded = NO;
            [view addGestureRecognizer:gesture];
        }
        NSLog(@"[ios-prototype] trackpad recognizers installed");
    }
    return self;
}

- (void)pan:(UIPanGestureRecognizer *)gesture {
    UIGestureRecognizerState state = gesture.state;
    if (state == UIGestureRecognizerStateBegan) {
        // Window coordinates match winit's touch coordinates and egui's full viewport.
        _panAnchor = [gesture locationInView:nil];
        _panDisplayTranslation = CGPointZero;
        _panViewTranslation = CGPointZero;
        _panCount++;
        if (_panCount <= 6) {
            _panViewStart = [gesture locationInView:gesture.view];
        }
        NSLog(@"[ios-prototype] trackpad pan began at %@", NSStringFromCGPoint(_panAnchor));
    }
    if (state == UIGestureRecognizerStateBegan || state == UIGestureRecognizerStateChanged) {
        // Indirect scroll translation arrives in the display's fixed portrait axes.
        CGPoint translation = [gesture translationInView:gesture.view];
        CGPoint delta = CGPointMake(translation.x - _panDisplayTranslation.x,
                                    translation.y - _panDisplayTranslation.y);
        CGPoint viewDelta = panDeltaInView(gesture.view, delta);
        spiteroom_trackpad_pan(_panAnchor.x, _panAnchor.y, viewDelta.x, viewDelta.y);
        _panDisplayTranslation = translation;
        _panViewTranslation.x += viewDelta.x;
        _panViewTranslation.y += viewDelta.y;
        if (_panCount <= 6) {
            _panDefaultTranslation = [gesture translationInView:nil];
            _panViewEnd = [gesture locationInView:gesture.view];
        }
    }
    if (state == UIGestureRecognizerStateEnded || state == UIGestureRecognizerStateCancelled) {
        NSLog(@"[ios-prototype] trackpad pan %@ translation=%@",
              state == UIGestureRecognizerStateEnded ? @"ended" : @"cancelled",
              NSStringFromCGPoint(_panViewTranslation));
        UIWindow *window = gesture.view.window;
        UIWindowScene *scene = window.windowScene;
        if (_panCount <= 6 && scene != nil) {
            CGPoint pointerMovement = CGPointMake(_panViewEnd.x - _panViewStart.x,
                                                  _panViewEnd.y - _panViewStart.y);
            NSLog(@"[ios-prototype] trackpad pan axes orientation=%ld view=%@ nil=%@ "
                  @"pointer_movement=%@ view_to_window=%@ view_to_fixed_screen=%@",
                  (long)scene.effectiveGeometry.interfaceOrientation,
                  NSStringFromCGPoint(_panDisplayTranslation),
                  NSStringFromCGPoint(_panDefaultTranslation),
                  NSStringFromCGPoint(pointerMovement), viewAxes(gesture.view, window),
                  viewAxes(gesture.view, scene.screen.fixedCoordinateSpace));
        }
    }
}

- (void)pinch:(UIPinchGestureRecognizer *)gesture {
    UIGestureRecognizerState state = gesture.state;
    if (state == UIGestureRecognizerStateBegan) {
        _pinchAnchor = [gesture locationInView:nil];
        _pinchScale = 1.0;
        NSLog(@"[ios-prototype] trackpad pinch began at %@", NSStringFromCGPoint(_pinchAnchor));
    }
    if (state == UIGestureRecognizerStateBegan || state == UIGestureRecognizerStateChanged) {
        CGFloat scale = gesture.scale;
        if (isfinite(scale) && scale > 0) {
            spiteroom_trackpad_pinch(_pinchAnchor.x, _pinchAnchor.y, scale / _pinchScale);
            _pinchScale = scale;
        }
    }
    if (state == UIGestureRecognizerStateEnded || state == UIGestureRecognizerStateCancelled) {
        NSLog(@"[ios-prototype] trackpad pinch %@ scale=%.3f",
              state == UIGestureRecognizerStateEnded ? @"ended" : @"cancelled", _pinchScale);
    }
}

@end

// Winit iOS provides UIKeyInput for inserted text and Backspace, but it
// does not emit arrow, Tab, Escape or modified physical key events. UIKit's
// key commands cover those inputs without stealing normal character entry.
@interface UIViewController (SpiteroomKeyboard)
- (void)spiteroomKeyCommand:(UIKeyCommand *)command;
@end

static NSArray<NSString *> *keyboardInputs(void) {
    return @[UIKeyInputLeftArrow, UIKeyInputRightArrow, UIKeyInputUpArrow,
             UIKeyInputDownArrow, @"\t", UIKeyInputEscape, @"\r", @" ", @"=", @"+", @"-"];
}

@implementation UIViewController (SpiteroomKeyboard)
- (void)spiteroomKeyCommand:(UIKeyCommand *)command {
    if (self.presentedViewController != nil) return;
    NSUInteger index = [keyboardInputs() indexOfObject:command.input];
    uint32_t code;
    if (index != NSNotFound) {
        code = (uint32_t)(index + 1);
    } else if (command.input.length == 1) {
        code = 100 + [command.input.lowercaseString characterAtIndex:0];
    } else {
        return;
    }
    UIKeyModifierFlags flags = command.modifierFlags;
    uint32_t modifiers = ((flags & UIKeyModifierShift) ? 1 : 0)
        | ((flags & UIKeyModifierControl) ? 2 : 0)
        | ((flags & UIKeyModifierAlternate) ? 4 : 0)
        | ((flags & UIKeyModifierCommand) ? 8 : 0);
    spiteroom_key_command(code, modifiers);
}
@end

static void installKeyboardCommands(UIViewController *controller) {
    if (controller == nil) return;
    static char keyboardKey;
    if (objc_getAssociatedObject(controller, &keyboardKey) != nil) return;
    objc_setAssociatedObject(controller, &keyboardKey, @YES, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    NSArray<NSString *> *inputs = keyboardInputs();
    for (NSUInteger index = 0; index < inputs.count; index++) {
        NSString *input = inputs[index];
        UIKeyModifierFlags modifiers = index >= 8 ? UIKeyModifierCommand : 0;
        UIKeyCommand *command = [UIKeyCommand keyCommandWithInput:input
                                                     modifierFlags:modifiers
                                                            action:@selector(spiteroomKeyCommand:)];
        [controller addKeyCommand:command];
        if (index <= 4 || index >= 8) {
            // Shift-arrow supports text selection, Shift-Tab reverses focus,
            // and the physical + key may include Shift.
            [controller addKeyCommand:[UIKeyCommand keyCommandWithInput:input
                                                           modifierFlags:modifiers | UIKeyModifierShift
                                                                  action:@selector(spiteroomKeyCommand:)]];
        }
    }
    // Command chords are delivered before the egui focus pass. Keep plain
    // text on Winit's UIKeyInput path and leave system/clipboard chords alone.
    NSString *characters = [NSString stringWithUTF8String:spiteroom_shortcut_command_inputs()];
    for (NSUInteger index = 0; index < characters.length; index++) {
        NSString *input = [characters substringWithRange:NSMakeRange(index, 1)];
        for (NSUInteger shifted = 0; shifted < 2; shifted++) {
            UIKeyModifierFlags flags = UIKeyModifierCommand | (shifted ? UIKeyModifierShift : 0);
            [controller addKeyCommand:[UIKeyCommand keyCommandWithInput:input
                                                         modifierFlags:flags
                                                                action:@selector(spiteroomKeyCommand:)]];
        }
    }

}

@interface SpiteroomSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end

static void attachWindow(void) {
    UIWindowScene *scene = connectedScene;
    UIWindow *window = winitWindow;
    if (scene == nil || window == nil) {
        return;
    }

    SpiteroomSceneDelegate *delegate = (SpiteroomSceneDelegate *)scene.delegate;
    delegate.window = window;
    window.windowScene = scene;
    window.frame = scene.coordinateSpace.bounds;
    [window makeKeyAndVisible];
    installKeyboardCommands(window.rootViewController);
    spiteroom_scene_attached(true);
    spiteroom_scene_active(scene.activationState == UISceneActivationStateForegroundActive);
    NSLog(@"[ios-prototype] winit window attached, size %@, key %d",
          NSStringFromCGSize(window.bounds.size), window.isKeyWindow);
}

@implementation SpiteroomSceneDelegate

- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)connectionOptions {
    if ([scene isKindOfClass:UIWindowScene.class]) {
        connectedScene = (UIWindowScene *)scene;
        NSLog(@"[spiteroom-ios] window scene connected");
        attachWindow();
    }
}

- (void)sceneWillEnterForeground:(UIScene *)scene {
    NSLog(@"[spiteroom-ios] window scene entering foreground");
}

- (void)sceneWillResignActive:(UIScene *)scene {
    if (connectedScene == scene) {
        spiteroom_scene_active(false);
        spiteroom_drop_enabled(false);
    }
    NSLog(@"[spiteroom-ios] window scene resigning active");
}

- (void)sceneDidEnterBackground:(UIScene *)scene {
    if (connectedScene == scene) {
        spiteroom_scene_active(false);
        spiteroom_drop_cancel();
    }
    NSLog(@"[spiteroom-ios] window scene entered background");
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    if (connectedScene == scene) {
        spiteroom_scene_active(true);
    }
    NSLog(@"[spiteroom-ios] window scene active");
}

- (void)sceneDidDisconnect:(UIScene *)scene {
    NSLog(@"[spiteroom-ios] window scene disconnected");
    if (connectedScene == scene) {
        spiteroom_scene_active(false);
        spiteroom_scene_attached(false);
        spiteroom_drop_enabled(false);
        spiteroom_drop_cancel();
        cancelFilesPicker();
        spiteroom_interrupt_batch_destination();
        connectedScene = nil;
    }
    self.window = nil;
}

@end

// The winit view and scene can arrive in either order on the main thread.
void spiteroom_attach_view(void *ui_view) {
    static dispatch_once_t memoryWarning;
    dispatch_once(&memoryWarning, ^{
        [NSNotificationCenter.defaultCenter addObserverForName:UIApplicationDidReceiveMemoryWarningNotification
                                                       object:nil
                                                        queue:NSOperationQueue.mainQueue
                                                   usingBlock:^(NSNotification *notification) {
            spiteroom_cancel_requests();
            spiteroom_drop_cancel();
        }];
    });
    UIView *view = (__bridge UIView *)ui_view;
    static char trackpadKey;
    if (objc_getAssociatedObject(view, &trackpadKey) == nil) {
        SpiteroomTrackpad *trackpad = [[SpiteroomTrackpad alloc] initWithView:view];
        objc_setAssociatedObject(view, &trackpadKey, trackpad, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    spiteroom_install_drop(view);
    winitWindow = view.window;
    NSLog(@"[ios-prototype] Rust supplied UIKit view, window %s",
          winitWindow == nil ? "missing" : "resolved");
    attachWindow();
}

void spiteroom_log(const char *message) {
    NSLog(@"%s", message);
}

@interface SpiteroomFilesPicker : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
- (void)finish:(const char *)error;
@property(nonatomic) BOOL folders;
@end

static SpiteroomFilesPicker *activePicker;
@implementation SpiteroomFilesPicker
- (void)finish:(const char *)error {
    if (activePicker != self) return;
    activePicker = nil;
    spiteroom_picker_finished(error);
}
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    [self finish:NULL];
}
- (void)presentationControllerDidDismiss:(UIPresentationController *)presentationController {
    [self finish:NULL];
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    if (activePicker != self) return;
    // Create independent bookmarks for every selected item while its scope is open.
    NSMutableArray<NSDictionary *> *records = [NSMutableArray array];
    NSString *errorMessage = nil;
    for (NSURL *url in urls) {
        if (![url startAccessingSecurityScopedResource]) {
            errorMessage = @"Could not open some selected items.";
            continue;
        }
        NSError *error = nil;
        NSData *bookmark = [url bookmarkDataWithOptions:0 includingResourceValuesForKeys:nil relativeToURL:nil error:&error];
        [url stopAccessingSecurityScopedResource];
        if (bookmark == nil) {
            errorMessage = @"Could not save access to some selected items.";
            continue;
        }
        [records addObject:@{@"name": url.lastPathComponent, @"bookmark": bookmark, @"folder": @(self.folders)}];
    }
    for (NSDictionary *record in records) {
        NSData *bookmark = record[@"bookmark"];
        spiteroom_picker_record([record[@"name"] UTF8String], bookmark.bytes, bookmark.length,
                                [record[@"folder"] boolValue]);
    }
    [self finish:errorMessage.UTF8String];
}
@end

static void cancelFilesPicker(void) {
    [activePicker finish:NULL];
}

static bool pickFiles(bool folders, bool profile, bool single) {
    if (activePicker != nil) return false;
    UIViewController *presenter = winitWindow.rootViewController;
    if (spiteroom_drop_loading() || spiteroom_export_sharing() || presenter == nil ||
        presenter.presentedViewController != nil ||
        connectedScene == nil || connectedScene.activationState != UISceneActivationStateForegroundActive) {
        return false;
    }
    spiteroom_drop_enabled(false);
    activePicker = [SpiteroomFilesPicker new];
    activePicker.folders = folders;
    NSArray<UTType *> *types = folders ? @[UTTypeFolder] : @[UTTypeImage];
    if (profile) {
        // Files providers may classify an ICM profile as generic data.
        // Validate the complete RGB ICC payload in the shared Rust parser.
        types = @[UTTypeData];
    }
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types asCopy:NO];
    picker.allowsMultipleSelection = !single;
    picker.delegate = activePicker;
    picker.presentationController.delegate = activePicker;
    [presenter presentViewController:picker animated:YES completion:nil];
    return true;
}

void spiteroom_pick_files(bool folders) {
    if (activePicker != nil) return;
    if (!pickFiles(folders, false, false)) spiteroom_picker_finished("Files is unavailable. Try again.");
}
bool spiteroom_pick_profile(void) { return pickFiles(false, true, true); }
bool spiteroom_pick_copy_destination(void) { return pickFiles(true, false, true); }

const char *spiteroom_library_path(void) {
    static NSString *path;
    if (path == nil) {
        NSURL *folder = [NSFileManager.defaultManager URLForDirectory:NSApplicationSupportDirectory
            inDomain:NSUserDomainMask appropriateForURL:nil create:YES error:NULL];
#if DEBUG
        if ([NSProcessInfo.processInfo.arguments containsObject:@"--catalog-fixture"]) {
            folder = [folder URLByAppendingPathComponent:@"DebugCatalog" isDirectory:YES];
            NSError *error = nil;
            if (![NSFileManager.defaultManager createDirectoryAtURL:folder withIntermediateDirectories:YES attributes:nil error:&error]) {
                NSLog(@"[spiteroom-ios] isolated fixture catalog storage failed: %@", error);
                return NULL;
            }
        }
#endif
        path = [folder URLByAppendingPathComponent:@"FilesLibrary.json"].path;
    }
    return path.fileSystemRepresentation;
}

static bool sharingExport;
static CFAbsoluteTime shareDismissedAt;
static NSString *shareError;
static NSString *returnedShareError;
const char *spiteroom_export_error(void) {
    if (sharingExport || CFAbsoluteTimeGetCurrent() - shareDismissedAt < 0.25) return NULL;
    returnedShareError = shareError;
    shareError = nil;
    return returnedShareError.UTF8String;
}

bool spiteroom_export_sharing(void) {
    return spiteroom_drag_export_visible() || sharingExport || spiteroom_batch_destination_active() ||
        CFAbsoluteTimeGetCurrent() - shareDismissedAt < 0.25;
}

bool spiteroom_share_export(const char *path) {
    UIViewController *presenter = winitWindow.rootViewController;
    if (spiteroom_export_sharing() || activePicker != nil || spiteroom_drop_loading() ||
        presenter == nil || presenter.presentedViewController != nil ||
        connectedScene == nil || connectedScene.activationState != UISceneActivationStateForegroundActive) {
        return false;
    }
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    UIView *view = presenter.view;
    UIActivityViewController *controller = [[UIActivityViewController alloc] initWithActivityItems:@[url] applicationActivities:nil];
    controller.popoverPresentationController.sourceView = view;
    CGRect safe = UIEdgeInsetsInsetRect(view.bounds, view.safeAreaInsets);
    controller.popoverPresentationController.sourceRect = CGRectMake(CGRectGetMaxX(safe) - 140, CGRectGetMinY(safe) + 34, 1, 1);
    controller.completionWithItemsHandler = ^(UIActivityType activity, BOOL completed, NSArray *returnedItems, NSError *error) {
        [NSFileManager.defaultManager removeItemAtURL:url.URLByDeletingLastPathComponent error:NULL];
        sharingExport = false;
        shareDismissedAt = CFAbsoluteTimeGetCurrent();
        if (error != nil) {
            shareError = error.localizedDescription;
        }
    };
    sharingExport = true;
    [presenter presentViewController:controller animated:YES completion:nil];
    return true;
}

bool spiteroom_reduce_motion(void) {
    return UIAccessibilityIsReduceMotionEnabled();
}

const char *spiteroom_build_version(void) {
    static NSString *version;
    version = [NSString stringWithFormat:@"%@ (%@)",
        [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"],
        [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleVersion"]];
    return version.UTF8String;
}

bool spiteroom_share_diagnostics(const char *report) {
    UIViewController *presenter = winitWindow.rootViewController;
    if (spiteroom_export_sharing() || activePicker != nil || spiteroom_drop_loading() ||
        presenter == nil || presenter.presentedViewController != nil ||
        connectedScene == nil || connectedScene.activationState != UISceneActivationStateForegroundActive) {
        return false;
    }
    NSString *text = [NSString stringWithUTF8String:report];
    if (text == nil) return false;
    UIActivityViewController *controller = [[UIActivityViewController alloc]
        initWithActivityItems:@[text] applicationActivities:nil];
    controller.popoverPresentationController.sourceView = presenter.view;
    controller.popoverPresentationController.sourceRect = CGRectMake(
        CGRectGetMidX(presenter.view.bounds), CGRectGetMidY(presenter.view.bounds), 1, 1);
    [presenter presentViewController:controller animated:YES completion:nil];
    return true;
}

// The existing direct share sheet remains available to other export workflows.
bool spiteroom_show_export(const char *path) {
    if (spiteroom_export_sharing() || activePicker != nil || spiteroom_drop_loading() ||
        connectedScene == nil || connectedScene.activationState != UISceneActivationStateForegroundActive) return false;
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    return spiteroom_present_drag_export(winitWindow.rootViewController, url);
}


bool spiteroom_publish_exports(const char *const *paths, size_t count, bool share) {
    if (spiteroom_export_sharing() || activePicker != nil || spiteroom_drop_loading() ||
        connectedScene == nil || winitWindow.windowScene != connectedScene ||
        connectedScene.activationState != UISceneActivationStateForegroundActive) return false;
    return spiteroom_present_batch_destination(winitWindow.rootViewController, paths, count, share);
}

// A short background task lets the independent recovery writer finish its
// atomic local file replacement even after the render scene is suspended.
static NSMutableSet<NSNumber *> *editCheckpoints;

static void finishEditCheckpoint(UIBackgroundTaskIdentifier task) {
    NSNumber *key = @(task);
    if ([editCheckpoints containsObject:key]) {
        [editCheckpoints removeObject:key];
        [UIApplication.sharedApplication endBackgroundTask:task];
    }
}

uintptr_t spiteroom_begin_edit_checkpoint(void) {
    __block UIBackgroundTaskIdentifier task = UIBackgroundTaskInvalid;
    task = [UIApplication.sharedApplication beginBackgroundTaskWithExpirationHandler:^{
        finishEditCheckpoint(task);
    }];
    if (task == UIBackgroundTaskInvalid) return 0;
    if (editCheckpoints == nil) editCheckpoints = [NSMutableSet new];
    [editCheckpoints addObject:@(task)];
    return (uintptr_t)task + 1;
}

void spiteroom_end_edit_checkpoint(uintptr_t token) {
    if (token != 0) dispatch_async(dispatch_get_main_queue(), ^{
        finishEditCheckpoint((UIBackgroundTaskIdentifier)(token - 1));
    });
}
