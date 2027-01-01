#import <AppKit/AppKit.h>
#include <stdbool.h>

extern void rpe_native_settings_requested(void);

@interface RpeSettingsMenuTarget : NSObject
- (void)openSpiteroomSettings:(id)sender;
@end

@implementation RpeSettingsMenuTarget
- (void)openSpiteroomSettings:(id)sender {
    (void)sender;
    rpe_native_settings_requested();
}
@end

bool rpe_install_settings_menu_item(void) {
    if (![NSThread isMainThread]) {
        return false;
    }
    NSMenu *menu = NSApp.mainMenu.itemArray.firstObject.submenu;
    if (menu == nil) {
        return false;
    }
    SEL action = @selector(openSpiteroomSettings:);
    if ([menu indexOfItemWithTarget:nil andAction:action] != -1) {
        return true;
    }
    static RpeSettingsMenuTarget *target;
    if (target == nil) {
        target = [RpeSettingsMenuTarget new];
    }
    // NSMenuItem does not keep its action target alive.
    for (NSMenuItem *entry in menu.itemArray) {
        if (entry.action == action && entry.target == target) {
            return true;
        }
    }
    NSMenuItem *settings = [[NSMenuItem alloc] initWithTitle:@"Settings…"
                                                    action:action
                                             keyEquivalent:@","];
    settings.target = target;
    settings.keyEquivalentModifierMask = NSEventModifierFlagCommand;
    NSInteger about = [menu indexOfItemWithTarget:nil
                                        andAction:@selector(orderFrontStandardAboutPanel:)];
    [menu insertItem:settings atIndex:about >= 0 ? about + 1 : 0];
    return true;
}
