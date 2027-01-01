#import <UIKit/UIKit.h>
#import <objc/runtime.h>
#include <math.h>
#include <stdlib.h>

extern void spiteroom_main(const char *raw_path);
extern void spiteroom_trackpad_pan(double x, double y, double dx, double dy);
extern void spiteroom_trackpad_pinch(double x, double y, double scale);

static __weak UIWindowScene *connectedScene;
static __weak UIWindow *winitWindow;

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

@interface SpikeTrackpad : NSObject
- (instancetype)initWithView:(UIView *)view;
@end

@implementation SpikeTrackpad {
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

@interface SpikeSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end

static void attachWindow(void) {
    UIWindowScene *scene = connectedScene;
    UIWindow *window = winitWindow;
    if (scene == nil || window == nil) {
        return;
    }

    SpikeSceneDelegate *delegate = (SpikeSceneDelegate *)scene.delegate;
    delegate.window = window;
    window.windowScene = scene;
    window.frame = scene.coordinateSpace.bounds;
    [window makeKeyAndVisible];
    NSLog(@"[ios-prototype] winit window attached, size %@, key %d",
          NSStringFromCGSize(window.bounds.size), window.isKeyWindow);
}

@implementation SpikeSceneDelegate

- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)connectionOptions {
    if ([scene isKindOfClass:UIWindowScene.class]) {
        connectedScene = (UIWindowScene *)scene;
        NSLog(@"[ios-prototype] window scene connected");
        attachWindow();
    }
}

- (void)sceneDidBecomeActive:(UIScene *)scene {
    NSLog(@"[ios-prototype] window scene active");
}

- (void)sceneDidDisconnect:(UIScene *)scene {
    NSLog(@"[ios-prototype] window scene disconnected");
    connectedScene = nil;
    self.window = nil;
}

@end

// The winit view and scene can arrive in either order on the main thread.
void spiteroom_attach_view(void *ui_view) {
    UIView *view = (__bridge UIView *)ui_view;
    static char trackpadKey;
    if (objc_getAssociatedObject(view, &trackpadKey) == nil) {
        SpikeTrackpad *trackpad = [[SpikeTrackpad alloc] initWithView:view];
        objc_setAssociatedObject(view, &trackpadKey, trackpad, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    winitWindow = view.window;
    NSLog(@"[ios-prototype] Rust supplied UIKit view, window %s",
          winitWindow == nil ? "missing" : "resolved");
    attachWindow();
}

void spiteroom_log(const char *message) {
    NSLog(@"%s", message);
}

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
