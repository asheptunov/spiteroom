// Exercise the native acquisition ownership transitions without a Files provider.
#import "../Scope.m"

@interface TestRoot : NSObject
@property(nonatomic) NSUInteger releases;
@end
@implementation TestRoot
- (void)stopAccessingSecurityScopedResource { self.releases += 1; }
@end

@interface StalledCoordinator : NSObject
@property(nonatomic, strong) dispatch_semaphore_t entered;
@property(nonatomic, strong) dispatch_semaphore_t resume;
@end
@implementation StalledCoordinator
- (void)cancel {
    dispatch_semaphore_signal(self.entered);
    dispatch_semaphore_wait(self.resume, DISPATCH_TIME_FOREVER);
}
@end

static SpiteroomScope *makeScope(TestRoot *root) {
    SpiteroomScope *scope = [SpiteroomScope new];
    scope.ready = dispatch_semaphore_create(0);
    scope.released = dispatch_semaphore_create(0);
    scope.scopeRoot = (NSURL *)root;
    return scope;
}

int main(void) {
    @autoreleasepool {
        TestRoot *unused = [TestRoot new];
        SpiteroomScope *waiting = makeScope(unused);
        StalledCoordinator *coordinator = [StalledCoordinator new];
        coordinator.entered = dispatch_semaphore_create(0);
        coordinator.resume = dispatch_semaphore_create(0);
        waiting.coordinator = (NSFileCoordinator *)coordinator;
        cancelAcquisition(waiting);
        assert(unused.releases == 1);
        assert(waiting.coordinator == nil);
        assert(dispatch_semaphore_wait(coordinator.entered, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC)) == 0);
        assert(!startAccessor(waiting)); // the delayed provider callback never reads
        finishAccessor(waiting);
        assert(unused.releases == 1);
        dispatch_semaphore_signal(coordinator.resume);

        TestRoot *inUse = [TestRoot new];
        SpiteroomScope *active = makeScope(inUse);
        assert(startAccessor(active));
        cancelAcquisition(active);
        assert(inUse.releases == 0); // leave an active accessor's grant intact
        assert(dispatch_semaphore_wait(active.released, DISPATCH_TIME_NOW) == 0);
        finishAccessor(active);
        assert(inUse.releases == 1);
        finishAccessor(active);
        assert(inUse.releases == 1);
    }
    return 0;
}
