// Run from the repository root on a Mac with a graphical login (see README).
#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

void *draw_browser_create(const char *, const char *);
void draw_browser_position(void *, void *, bool, float, float, float, float, float, bool);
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
        draw_browser_position(browser, parent, true, 10, 64, 632, 400, 1, false);
        WKWebView *web = (WKWebView *)board.contentView.subviews.lastObject;
        BOOL loaded = [web isKindOfClass:WKWebView.class] && waitFor(web, @"1:632");
        draw_browser_position(browser, parent, true, 20, 80, 316, 200, 0.5, false);
        BOOL scaled = loaded && web.frame.size.width == 316 && waitFor(web, @"1:632");
        [@"window.version=2" writeToURL:script atomically:YES encoding:NSUTF8StringEncoding error:NULL];
        draw_browser_reload(browser);
        BOOL refreshed = scaled && waitFor(web, @"2:632");
        draw_browser_destroy(browser);
        [fs removeItemAtURL:folder error:NULL];
        printf("WebKit: local JS %d, stable CSS width %d, new JS %d, detached %d\n",
            loaded, scaled, refreshed, !web.superview);
        return refreshed && !web.superview ? 0 : 1;
    }
}
