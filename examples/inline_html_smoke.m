// Run from the repository root on a Mac with a graphical login (see README).
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

void *draw_browser_create(const char *, const char *);
void draw_browser_position(void *, void *, bool, float, float, float, float, float, bool, const char *, bool);
bool draw_browser_take_escape(void *);
void draw_browser_reload(void *);
void draw_browser_destroy(void *);

static BOOL waitFor(WKWebView *web, NSString *expected) {
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:6];
    while (deadline.timeIntervalSinceNow > 0) {
        __block BOOL waiting = YES, matched = NO;
        [web evaluateJavaScript:@"[window.version,innerWidth].join(':')"
              completionHandler:^(id value, NSError *error) {
                  matched = !error && [value isEqual:expected];
                  waiting = NO;
              }];
        while (waiting && deadline.timeIntervalSinceNow > 0) {
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
        }
        if (matched) return YES;
    }
    return NO;
}

int main(void) {
    @autoreleasepool {
        [NSApplication.sharedApplication finishLaunching];
        NSWindow *board = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 900, 600)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        NSURL *folder = [[NSURL fileURLWithPath:NSTemporaryDirectory() isDirectory:YES]
            URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
        NSFileManager *fs = NSFileManager.defaultManager;
        [fs createDirectoryAtURL:folder withIntermediateDirectories:YES attributes:nil error:NULL];
        NSURL *page = [folder URLByAppendingPathComponent:@"my prototype.html"];
        NSURL *script = [folder URLByAppendingPathComponent:@"app.js"];
        [@"<!doctype html><script src=app.js></script><input>" writeToURL:page atomically:YES
            encoding:NSUTF8StringEncoding error:NULL];
        [@"window.version=1" writeToURL:script atomically:YES encoding:NSUTF8StringEncoding error:NULL];
        void *browser = draw_browser_create(page.absoluteString.UTF8String, folder.absoluteString.UTF8String);
        void *parent = (__bridge void *)board;
        draw_browser_position(browser, parent, true, 10, 64, 632, 400, 1, false, NULL, false);
        WKWebView *web = (WKWebView *)board.contentView.subviews.lastObject;
        BOOL loaded = [web isKindOfClass:WKWebView.class] && waitFor(web, @"1:632");
        draw_browser_position(browser, parent, true, 20, 80, 316, 200, 0.5, false, NULL, false);
        BOOL scaled = loaded && web.frame.size.width == 316 && waitFor(web, @"1:632");
        [@"window.version=2" writeToURL:script atomically:YES encoding:NSUTF8StringEncoding error:NULL];
        draw_browser_reload(browser);
        BOOL refreshed = scaled && waitFor(web, @"2:632");
        NSString *fit = [NSString stringWithContentsOfFile:@"src/media/fit.js" encoding:NSUTF8StringEncoding error:NULL];
        [web evaluateJavaScript:@"document.body.style='margin:0;width:960px;height:600px';window.version=3" completionHandler:nil];
        BOOL changed = refreshed && waitFor(web, @"3:632");
        for (int i = 0; i < 40; i++) {
            draw_browser_position(browser, parent, true, 10, 64, 632, 400, 1, false, fit.UTF8String, false);
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
        }
        [web evaluateJavaScript:@"if(innerWidth>=960 && innerHeight>=600) window.version=4" completionHandler:nil];
        draw_browser_position(browser, parent, true, 0, 40, 1200, 800, 1, false, NULL, true);
        BOOL expanded = changed && waitFor(web, @"4:1200");
        [board makeFirstResponder:web];
        NSEvent *escape = [NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
            modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:board.windowNumber
            context:nil characters:@"\033" charactersIgnoringModifiers:@"\033" isARepeat:NO keyCode:53];
        [NSApp sendEvent:escape];
        BOOL dismissed = draw_browser_take_escape(browser) && !draw_browser_take_escape(browser);
        draw_browser_position(browser, parent, true, 10, 64, 632, 400, 1, false, fit.UTF8String, false);
        [NSApp sendEvent:escape];
        BOOL restored = expanded && web.pageZoom < 0.66 && web.frame.size.width == 632;
        BOOL inlineEscape = !draw_browser_take_escape(browser);
        printf("Fit and fullscreen round trip: %d, fullscreen Escape: %d, inline Escape untouched: %d\n",
            restored, dismissed, inlineEscape);
        draw_browser_destroy(browser);
        [fs removeItemAtURL:folder error:NULL];
        printf("WebKit: local JS %d, stable CSS width %d, new JS %d, detached %d\n",
            loaded, scaled, refreshed, !web.superview);
        return restored && dismissed && inlineEscape && !web.superview ? 0 : 1;
    }
}
