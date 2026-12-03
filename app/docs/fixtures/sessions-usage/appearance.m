#import <AppKit/AppKit.h>

// Set only this disposable app's native appearance, without changing macOS preferences.
__attribute__((constructor)) static void fixtureAppearance(void) {
    const char *value = getenv("TREADLE_USAGE_APPEARANCE");
    if (!value) return;
    BOOL light = strcmp(value, "light") == 0;
    dispatch_async(dispatch_get_main_queue(), ^{
        NSApp.appearance = [NSAppearance appearanceNamed:
            light ? NSAppearanceNameAqua : NSAppearanceNameDarkAqua];
        fprintf(stderr, "Sessions fixture native appearance: %s\n", NSApp.appearance.name.UTF8String);
        if (light || getenv("TREADLE_USAGE_COMPACT")) {
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                for (NSWindow *window in NSApp.windows) {
                    if (window.canBecomeMainWindow) {
                        [window setContentSize:NSMakeSize(960, 640)];
                        break;
                    }
                }
            });
        }
    });
}
