#import <UIKit/UIKit.h>

void spiteroom_install_drop(UIView *view);
void spiteroom_drop_enabled(bool enabled);
bool spiteroom_drop_loading(void);
bool spiteroom_drop_cancelling(void);
void spiteroom_drop_cancel(void);

bool spiteroom_present_drag_export(UIViewController *presenter, NSURL *url);
bool spiteroom_drag_export_visible(void);
