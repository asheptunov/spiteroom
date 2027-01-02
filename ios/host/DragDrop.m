#import "DragDrop.h"
#import "DropCopy.h"
#import "DropAdmission.h"
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <objc/runtime.h>

extern const char *spiteroom_drop_stage_root(void);
extern bool spiteroom_drop_accepts_name(const char *name);
extern bool spiteroom_dropped_file(const char *path);
extern void spiteroom_drop_finished(const char *error);

// Session bookkeeping is main-thread-only. The admission gate lets provider
// callbacks reserve local copying work while cancellation seals new work out.
@interface SpiteroomDropBatch : NSObject {
@public
    SpiteroomDropAdmission admission;
}
@property(nonatomic) NSUInteger remaining;
@property(nonatomic) NSUInteger failed;
@property(nonatomic, readonly) BOOL cancelled;
@property(nonatomic, strong) NSMutableArray<NSProgress *> *progress;
@property(nonatomic, strong) NSMutableArray<NSURL *> *files;
@end
@implementation SpiteroomDropBatch
- (instancetype)init {
    self = [super init];
    if (self != nil) spiteroom_drop_admission_init(&admission);
    return self;
}
- (BOOL)cancelled {
    return spiteroom_drop_is_sealed(&admission);
}
@end

static BOOL dropEnabled;
static SpiteroomDropBatch *activeDrop;

void spiteroom_drop_enabled(bool enabled) { dropEnabled = enabled; }
bool spiteroom_drop_loading(void) { return activeDrop != nil; }
bool spiteroom_drop_cancelling(void) { return activeDrop.cancelled; }

static BOOL supportedName(NSString *name) {
    if (name.length == 0 || ![name isEqualToString:name.lastPathComponent]) return NO;
    const char *path = name.fileSystemRepresentation;
    return path != NULL && spiteroom_drop_accepts_name(path);
}

static NSString *fileRepresentation(NSItemProvider *provider) {
    // Prefer a specific RAW representation. Never request a converted UIImage,
    // image preview, public.file-url string or unrelated data from the source.
    for (NSString *identifier in provider.registeredTypeIdentifiers) {
        UTType *type = [UTType typeWithIdentifier:identifier];
        if ([type conformsToType:UTTypeRAWImage]) return identifier;
    }
    // Some Files providers register opaque camera formats as public.data.
    if (supportedName(provider.suggestedName) &&
        [provider.registeredTypeIdentifiers containsObject:UTTypeData.identifier]) {
        return UTTypeData.identifier;
    }
    return nil;
}

static BOOL safeBasename(NSString *name) {
    return name.length > 0 && [name isEqualToString:name.lastPathComponent];
}

static NSString *stagedName(NSString *actual, NSString *suggested, NSString *identifier) {
    NSString *extension = actual.pathExtension;
    if (extension.length != 0 && !supportedName(actual)) return nil;
    if (safeBasename(suggested) && suggested.pathExtension.length != 0) {
        if (!supportedName(suggested) ||
            (extension.length != 0 && [extension caseInsensitiveCompare:suggested.pathExtension] != NSOrderedSame)) return nil;
        return suggested;
    }
    if (safeBasename(suggested) && suggested.pathExtension.length == 0) {
        if (extension.length == 0) {
            UTType *type = [UTType typeWithIdentifier:identifier];
            extension = type.preferredFilenameExtension;
        }
        if (extension.length > 0) return [suggested stringByAppendingPathExtension:extension];
    }
    return actual;
}

static bool cancelledCopy(void *context) {
    return ((__bridge SpiteroomDropBatch *)context).cancelled;
}

static NSURL *stageFile(SpiteroomDropBatch *batch, NSURL *source, NSString *suggestedName, NSString *identifier) {
    if (batch.cancelled || !source.isFileURL) return nil;
    NSString *name = stagedName(source.lastPathComponent, suggestedName, identifier);
    if (!supportedName(name) || batch.cancelled) return nil;
    NSURL *root = [NSURL fileURLWithFileSystemRepresentation:spiteroom_drop_stage_root() isDirectory:YES relativeToURL:nil];
    NSURL *directory = [root URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
    NSFileManager *manager = NSFileManager.defaultManager;
    if (![manager createDirectoryAtURL:directory withIntermediateDirectories:YES attributes:nil error:NULL]) return nil;
    NSURL *destination = [directory URLByAppendingPathComponent:name isDirectory:NO];
    if (!spiteroom_copy_drop_file(source.fileSystemRepresentation, destination.fileSystemRepresentation,
        cancelledCopy, (__bridge void *)batch) || batch.cancelled) {
        [manager removeItemAtURL:directory error:NULL];
        return nil;
    }
    return destination;
}

static void removeStagedFile(NSURL *url) {
    if (url != nil) [NSFileManager.defaultManager removeItemAtURL:url.URLByDeletingLastPathComponent error:NULL];
}

static void finishCancelledDrop(SpiteroomDropBatch *batch) {
    if (activeDrop != batch || !spiteroom_drop_is_drained(&batch->admission)) return;
    activeDrop = nil;
    spiteroom_drop_finished("Drop cancelled.");
}

static void receivedFile(SpiteroomDropBatch *batch, NSURL *url, BOOL admitted) {
    if (activeDrop != batch || batch.cancelled) {
        removeStagedFile(url);
        if (admitted) spiteroom_drop_leave(&batch->admission);
        finishCancelledDrop(batch);
        return;
    }
    if (url != nil) [batch.files addObject:url];
    else batch.failed++;
    // A local transfer remains admitted until this main-thread handoff has
    // either taken ownership of its file or completed cancellation cleanup.
    if (admitted) spiteroom_drop_leave(&batch->admission);
    if (--batch.remaining != 0) return;
    for (NSURL *file in batch.files) {
        if (!spiteroom_dropped_file(file.fileSystemRepresentation)) {
            removeStagedFile(file);
            batch.failed++;
        }
    }
    [batch.files removeAllObjects];
    [batch.progress removeAllObjects];
    spiteroom_drop_seal(&batch->admission);
    activeDrop = nil;
    spiteroom_drop_finished(batch.failed == 0 ? NULL :
        "Couldn't copy some items as RAW files. Choose Open photos, Open folder or Copy to library.");
}

static void providerCompleted(SpiteroomDropBatch *batch, NSURL *url, NSError *error,
    NSString *suggestedName, NSString *identifier) {
    // iPadOS deletes this URL as soon as the completion block returns.
    // A sealed batch ignores even a very late provider callback, before any
    // access to the URL or temporary staging directory.
    if (!spiteroom_drop_admit(&batch->admission)) return;
    NSURL *copy = error == nil ? stageFile(batch, url, suggestedName, identifier) : nil;
    dispatch_async(dispatch_get_main_queue(), ^{ receivedFile(batch, copy, YES); });
}

void spiteroom_drop_cancel(void) {
    SpiteroomDropBatch *batch = activeDrop;
    if (batch == nil || !spiteroom_drop_seal(&batch->admission)) return;
    dropEnabled = NO;
    // Providers may never call back. Cancel their requests and wait only for
    // callbacks that already reserved local copying work before the seal.
    NSArray<NSProgress *> *progresses = [batch.progress copy];
    [batch.progress removeAllObjects];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        for (NSProgress *progress in progresses) [progress cancel];
    });
    for (NSURL *file in batch.files) removeStagedFile(file);
    [batch.files removeAllObjects];
    finishCancelledDrop(batch);
}

@interface SpiteroomDrop : NSObject <UIDropInteractionDelegate>
@end
@implementation SpiteroomDrop
- (BOOL)dropInteraction:(UIDropInteraction *)interaction canHandleSession:(id<UIDropSession>)session {
    if (!dropEnabled || activeDrop != nil || session.localDragSession != nil ||
        interaction.view.window.windowScene == nil ||
        interaction.view.window.windowScene.activationState != UISceneActivationStateForegroundActive ||
        interaction.view.window.rootViewController.presentedViewController != nil) return NO;
    // File/folder/RAW drops with unsupported representations can still produce
    // a clear picker fallback. Ignore unrelated text, links and other drags.
    return [session hasItemsConformingToTypeIdentifiers:@[UTTypeImage.identifier, UTTypeFolder.identifier, UTTypeFileURL.identifier]] ||
        [session.items indexOfObjectPassingTest:^BOOL(UIDragItem *item, NSUInteger idx, BOOL *stop) {
            return fileRepresentation(item.itemProvider) != nil;
        }] != NSNotFound;
}

- (UIDropProposal *)dropInteraction:(UIDropInteraction *)interaction sessionDidUpdate:(id<UIDropSession>)session {
    UIDropOperation operation = [self dropInteraction:interaction canHandleSession:session] ? UIDropOperationCopy : UIDropOperationForbidden;
    return [[UIDropProposal alloc] initWithDropOperation:operation];
}

- (void)dropInteraction:(UIDropInteraction *)interaction performDrop:(id<UIDropSession>)session {
    if (![self dropInteraction:interaction canHandleSession:session]) return;
    SpiteroomDropBatch *batch = [SpiteroomDropBatch new];
    batch.remaining = session.items.count;
    if (batch.remaining == 0) return;
    batch.files = [NSMutableArray array];
    batch.progress = [NSMutableArray array];
    dropEnabled = NO;
    activeDrop = batch;
    for (UIDragItem *item in session.items) {
        NSItemProvider *provider = item.itemProvider;
        NSString *identifier = fileRepresentation(provider);
        if (identifier == nil) {
            dispatch_async(dispatch_get_main_queue(), ^{ receivedFile(batch, nil, NO); });
            continue;
        }
        NSString *suggestedName = [provider.suggestedName copy];
        NSProgress *progress = [provider loadFileRepresentationForTypeIdentifier:identifier completionHandler:^(NSURL *url, NSError *error) {
            providerCompleted(batch, url, error, suggestedName, identifier);
        }];
        if (progress != nil) [batch.progress addObject:progress];
    }
}
@end

void spiteroom_install_drop(UIView *view) {
    static char key;
    if (objc_getAssociatedObject(view, &key) != nil) return;
    SpiteroomDrop *delegate = [SpiteroomDrop new];
    objc_setAssociatedObject(view, &key, delegate, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    [view addInteraction:[[UIDropInteraction alloc] initWithDelegate:delegate]];
}

// The result sheet owns the rendered JPEG. Once a drag starts, preserve the
// marked directory for the receiving extension, even after the sheet closes.
// Rust's export recovery removes expired handoffs on a subsequent launch.
@interface SpiteroomExportFile : NSObject
@property(nonatomic, strong) NSURL *url;
@property(nonatomic) BOOL dragged;
@end
@implementation SpiteroomExportFile
- (void)dealloc {
    if (!_dragged && _url != nil) {
        [NSFileManager.defaultManager removeItemAtURL:_url.URLByDeletingLastPathComponent error:NULL];
    }
}
@end

@interface SpiteroomExportResult : UIViewController <UIDragInteractionDelegate, UIDocumentPickerDelegate>
@property(nonatomic, strong) SpiteroomExportFile *file;
@end

static __weak SpiteroomExportResult *visibleResult;

@implementation SpiteroomExportResult
- (UIButton *)button:(NSString *)title action:(SEL)action {
    UIButton *button = [UIButton buttonWithType:UIButtonTypeSystem];
    [button setTitle:title forState:UIControlStateNormal];
    [button addTarget:self action:action forControlEvents:UIControlEventTouchUpInside];
    [button.heightAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    return button;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = UIColor.systemBackgroundColor;
    UILabel *heading = [UILabel new];
    heading.text = @"JPEG ready";
    heading.font = [UIFont preferredFontForTextStyle:UIFontTextStyleTitle2];
    heading.adjustsFontForContentSizeCategory = YES;
    heading.accessibilityTraits = UIAccessibilityTraitHeader;
    UILabel *instruction = [UILabel new];
    instruction.text = @"Drag the JPEG to Files or another app.";
    instruction.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
    instruction.adjustsFontForContentSizeCategory = YES;
    instruction.numberOfLines = 0;
    UIButton *dragTile = [self button:self.file.url.lastPathComponent action:@selector(share:)];
    UIButtonConfiguration *configuration = UIButtonConfiguration.borderedTintedButtonConfiguration;
    configuration.title = self.file.url.lastPathComponent;
    configuration.image = [UIImage systemImageNamed:@"doc.badge.arrow.up"];
    configuration.imagePadding = 8;
    dragTile.configuration = configuration;
    dragTile.titleLabel.lineBreakMode = NSLineBreakByTruncatingMiddle;
    dragTile.accessibilityLabel = self.file.url.lastPathComponent;
    dragTile.accessibilityHint = @"Drag to another app, or tap to share.";
    UIDragInteraction *drag = [[UIDragInteraction alloc] initWithDelegate:self];
    drag.enabled = YES;
    [dragTile addInteraction:drag];
    UIButton *save = [self button:@"Save to Files" action:@selector(save:)];
    UIButton *share = [self button:@"Share" action:@selector(share:)];
    UIButton *close = [UIButton buttonWithType:UIButtonTypeSystem];
    [close addTarget:self action:@selector(close:) forControlEvents:UIControlEventTouchUpInside];
    UIButtonConfiguration *closeConfiguration = UIButtonConfiguration.tintedButtonConfiguration;
    closeConfiguration.image = [UIImage systemImageNamed:@"xmark"];
    closeConfiguration.cornerStyle = UIButtonConfigurationCornerStyleCapsule;
    close.configuration = closeConfiguration;
    close.accessibilityLabel = @"Close";
    [close.widthAnchor constraintEqualToConstant:44].active = YES;
    [close.heightAnchor constraintEqualToConstant:44].active = YES;
    UIStackView *header = [[UIStackView alloc] initWithArrangedSubviews:@[heading, close]];
    header.spacing = 12;
    header.alignment = UIStackViewAlignmentCenter;
    UIStackView *actions = [[UIStackView alloc] initWithArrangedSubviews:@[save, share]];
    actions.distribution = UIStackViewDistributionFillEqually;
    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[instruction, dragTile]];
    stack.axis = UILayoutConstraintAxisVertical;
    stack.spacing = 12;
    UIScrollView *scroll = [UIScrollView new];
    for (UIView *view in @[header, actions, scroll, stack]) view.translatesAutoresizingMaskIntoConstraints = NO;
    [self.view addSubview:header];
    [self.view addSubview:scroll];
    [self.view addSubview:actions];
    [scroll addSubview:stack];
    UILayoutGuide *safe = self.view.safeAreaLayoutGuide;
    NSLayoutConstraint *bodyHeight = [scroll.contentLayoutGuide.heightAnchor constraintEqualToAnchor:scroll.frameLayoutGuide.heightAnchor];
    bodyHeight.priority = UILayoutPriorityDefaultLow;
    [NSLayoutConstraint activateConstraints:@[
        bodyHeight,
        [scroll.contentLayoutGuide.heightAnchor constraintGreaterThanOrEqualToAnchor:scroll.frameLayoutGuide.heightAnchor],
        [header.leadingAnchor constraintEqualToAnchor:safe.leadingAnchor constant:20],
        [header.trailingAnchor constraintEqualToAnchor:safe.trailingAnchor constant:-20],
        [header.topAnchor constraintEqualToAnchor:safe.topAnchor constant:16],
        [actions.leadingAnchor constraintEqualToAnchor:header.leadingAnchor],
        [actions.trailingAnchor constraintEqualToAnchor:header.trailingAnchor],
        [actions.bottomAnchor constraintEqualToAnchor:safe.bottomAnchor constant:-12],
        [scroll.leadingAnchor constraintEqualToAnchor:header.leadingAnchor],
        [scroll.trailingAnchor constraintEqualToAnchor:header.trailingAnchor],
        [scroll.topAnchor constraintEqualToAnchor:header.bottomAnchor constant:12],
        [scroll.bottomAnchor constraintEqualToAnchor:actions.topAnchor constant:-12],
        [stack.leadingAnchor constraintEqualToAnchor:scroll.contentLayoutGuide.leadingAnchor],
        [stack.trailingAnchor constraintEqualToAnchor:scroll.contentLayoutGuide.trailingAnchor],
        [stack.topAnchor constraintGreaterThanOrEqualToAnchor:scroll.contentLayoutGuide.topAnchor],
        [stack.bottomAnchor constraintLessThanOrEqualToAnchor:scroll.contentLayoutGuide.bottomAnchor],
        [stack.centerYAnchor constraintEqualToAnchor:scroll.contentLayoutGuide.centerYAnchor],
        [stack.widthAnchor constraintEqualToAnchor:scroll.frameLayoutGuide.widthAnchor],
    ]];
    [self addKeyCommand:[UIKeyCommand keyCommandWithInput:UIKeyInputEscape modifierFlags:0 action:@selector(close:)]];
}

- (NSArray<UIDragItem *> *)dragInteraction:(UIDragInteraction *)interaction itemsForBeginningSession:(id<UIDragSession>)session {
    SpiteroomExportFile *file = self.file;
    // The receiver may request the promised file after the drag session ends.
    // Keep the handoff directory and refresh its recovery marker at each lift.
    file.dragged = YES;
    NSURL *marker = [file.url.URLByDeletingLastPathComponent URLByAppendingPathComponent:@"shared"];
    [NSFileManager.defaultManager setAttributes:@{NSFileModificationDate: NSDate.date} ofItemAtPath:marker.path error:NULL];
    NSItemProvider *provider = [NSItemProvider new];
    provider.suggestedName = file.url.lastPathComponent;
    [provider registerFileRepresentationForTypeIdentifier:UTTypeJPEG.identifier
        fileOptions:0 visibility:NSItemProviderRepresentationVisibilityAll
        loadHandler:^NSProgress *(void (^completion)(NSURL *, BOOL, NSError *)) {
            completion(file.url, NO, nil);
            return nil;
        }];
    return @[[[UIDragItem alloc] initWithItemProvider:provider]];
}

- (BOOL)dragInteraction:(UIDragInteraction *)interaction sessionAllowsMoveOperation:(id<UIDragSession>)session {
    return NO;
}

- (void)save:(UIButton *)sender {
    UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForExportingURLs:@[self.file.url] asCopy:YES];
    picker.delegate = self;
    [self presentViewController:picker animated:YES completion:nil];
}

- (void)share:(UIButton *)sender {
    UIActivityViewController *activity = [[UIActivityViewController alloc] initWithActivityItems:@[self.file.url] applicationActivities:nil];
    activity.popoverPresentationController.sourceView = sender;
    activity.popoverPresentationController.sourceRect = sender.bounds;
    SpiteroomExportFile *file = self.file;
    activity.completionWithItemsHandler = ^(UIActivityType type, BOOL completed, NSArray *items, NSError *error) {
        // Retain the export until the activity has consumed it.
        (void)file;
        if (error != nil) {
            UIAlertController *alert = [UIAlertController alertControllerWithTitle:@"Couldn't share JPEG" message:error.localizedDescription preferredStyle:UIAlertControllerStyleAlert];
            [alert addAction:[UIAlertAction actionWithTitle:@"OK" style:UIAlertActionStyleDefault handler:nil]];
            [self presentViewController:alert animated:YES completion:nil];
        }
    };
    [self presentViewController:activity animated:YES completion:nil];
}

- (void)close:(id)sender {
    [self dismissViewControllerAnimated:YES completion:nil];
}
@end

bool spiteroom_present_drag_export(UIViewController *presenter, NSURL *url) {
    if (visibleResult != nil || presenter == nil || presenter.presentedViewController != nil || url == nil) return false;
    SpiteroomExportResult *result = [SpiteroomExportResult new];
    result.file = [SpiteroomExportFile new];
    result.file.url = url;
    result.modalPresentationStyle = UIModalPresentationFormSheet;
    result.preferredContentSize = CGSizeMake(360, 300);
    visibleResult = result;
    [presenter presentViewController:result animated:YES completion:nil];
    return true;
}

bool spiteroom_drag_export_visible(void) { return visibleResult != nil; }
