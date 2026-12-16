#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

// Native child views own text input, scrolling and accessibility. Raylib draws
// the header and resize handle outside the web view's frame.
@interface DrawBrowser : NSObject <WKNavigationDelegate>
@property(nonatomic, strong) WKWebView *web;
@property(nonatomic, strong) NSURL *readRoot;
@property(nonatomic, strong) NSURL *entry;
@property(nonatomic) BOOL measure;
@property(nonatomic) CGFloat fit;
@property(nonatomic) NSUInteger generation;
@property(nonatomic, strong) id escapeMonitor;
@property(nonatomic) BOOL escapePressed;
@end

@implementation DrawBrowser
- (void)webView:(WKWebView *)webView didFinishNavigation:(WKNavigation *)navigation {
    self.generation++;
    self.fit = 1;
    self.measure = self.readRoot != nil;
}
- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)action
        decisionHandler:(void (^)(WKNavigationActionPolicy))decide {
    NSURL *url = action.request.URL;
    BOOL allowed;
    if (self.readRoot) {
        NSString *directory = self.readRoot.path;
        if (![directory hasSuffix:@"/"]) directory = [directory stringByAppendingString:@"/"];
        allowed = url.isFileURL && [url.URLByResolvingSymlinksInPath.path hasPrefix:directory];
    } else {
        NSString *scheme = url.scheme.lowercaseString;
        allowed = [scheme isEqualToString:@"https"] || [scheme isEqualToString:@"http"];
    }
    decide(allowed ? WKNavigationActionPolicyAllow : WKNavigationActionPolicyCancel);
}
@end

void *draw_browser_create(const char *address, const char *read_root) {
    NSURL *url = [NSURL URLWithString:[NSString stringWithUTF8String:address]];
    NSURL *root = read_root ? [NSURL URLWithString:[NSString stringWithUTF8String:read_root]] : nil;
    if (read_root ? (!url.isFileURL || !root.isFileURL) : !url.host.length) return NULL;
    DrawBrowser *b = [DrawBrowser new];
    b.readRoot = root;
    b.entry = url;
    b.fit = 1;
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    if (root) config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    b.web = [[WKWebView alloc] initWithFrame:NSMakeRect(0, 0, 632, 400) configuration:config];
    b.web.navigationDelegate = b;
    if (root) [b.web loadFileURL:url allowingReadAccessToURL:root];
    else [b.web loadRequest:[NSURLRequest requestWithURL:url]];
    return (__bridge_retained void *)b;
}

void draw_browser_reload(void *handle) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    if ([b.web.URL isEqual:b.entry]) [b.web reloadFromOrigin];
    else [b.web loadFileURL:b.entry allowingReadAccessToURL:b.readRoot];
}

static void returnFocus(WKWebView *web) {
    NSWindow *window = web.window;
    NSResponder *first = window.firstResponder;
    if ([first isKindOfClass:NSView.class] && [(NSView *)first isDescendantOf:web]) {
        [window makeFirstResponder:window.contentView];
    }
}

static void stopEscapeMonitor(DrawBrowser *b) {
    if (!b.escapeMonitor) return;
    [NSEvent removeMonitor:b.escapeMonitor];
    b.escapeMonitor = nil;
    b.escapePressed = NO;
    returnFocus(b.web);
}

bool draw_browser_take_escape(void *handle) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    BOOL pressed = b.escapePressed;
    b.escapePressed = NO;
    return pressed;
}

void draw_browser_position(void *handle, void *parent, bool visible, float x, float y,
                           float w, float h, float zoom, bool boardClick, const char *fitScript,
                           bool fullscreen) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    NSWindow *window = (__bridge NSWindow *)parent;
    WKWebView *web = b.web;
    if (visible && fullscreen) {
        if (!b.escapeMonitor) {
            // A focused WKWebView receives keys before Raylib's content view does.
            __weak DrawBrowser *weakBrowser = b;
            b.escapeMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                handler:^NSEvent *(NSEvent *event) {
                    DrawBrowser *browser = weakBrowser;
                    const unsigned short escapeKeyCode = 53;
                    if (browser && event.window == browser.web.window && event.keyCode == escapeKeyCode) {
                        if (!event.isARepeat) browser.escapePressed = YES;
                        return nil;
                    }
                    return event;
                }];
        }
    } else {
        stopEscapeMonitor(b);
    }
    if (boardClick || !visible) returnFocus(web);
    if (!visible) {
        if (!web.hidden) web.hidden = YES;
        return;
    }
    NSView *view = window.contentView;
    NSRect rect = NSMakeRect(x, view.isFlipped ? y : view.bounds.size.height-y-h, w, h);
    if (!NSEqualRects(rect, web.frame)) web.frame = rect;
    if (@available(macOS 11.0, *)) {
        CGFloat scale = MAX(0.25, zoom * (fitScript ? b.fit : 1));
        if (web.pageZoom != scale) web.pageZoom = scale;
    }
    if (!web.superview) [view addSubview:web];
    if (web.hidden) web.hidden = NO;
    if (fitScript && b.measure && !web.loading) {
        b.measure = NO;
        NSUInteger generation = b.generation;
        __weak DrawBrowser *weakBrowser = b;
        [web evaluateJavaScript:[NSString stringWithUTF8String:fitScript]
              completionHandler:^(id result, NSError *error) {
            DrawBrowser *browser = weakBrowser;
            if (!error && generation == browser.generation && [result isKindOfClass:NSNumber.class]) {
                CGFloat factor = [result doubleValue];
                if (factor >= 0.4 && factor <= 1) browser.fit = factor;
            }
        }];
    }
}

void draw_browser_destroy(void *handle) {
    DrawBrowser *b = (__bridge_transfer DrawBrowser *)handle;
    stopEscapeMonitor(b);
    returnFocus(b.web);
    [b.web stopLoading];
    [b.web removeFromSuperview];
}
