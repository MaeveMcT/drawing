#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

// Native child views own text input, scrolling and accessibility. Raylib draws
// the header and resize handle outside the web view's frame.
@interface DrawBrowser : NSObject <WKNavigationDelegate>
@property(nonatomic, strong) WKWebView *web;
@property(nonatomic, strong) NSURL *readRoot;
@property(nonatomic, strong) NSURL *entry;
@end

@implementation DrawBrowser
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

void draw_browser_position(void *handle, void *parent, bool visible, float x, float y,
                           float w, float h, float zoom, bool boardClick) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    NSWindow *window = (__bridge NSWindow *)parent;
    WKWebView *web = b.web;
    if (boardClick || !visible) returnFocus(web);
    if (!visible) {
        web.hidden = YES;
        return;
    }
    NSView *view = window.contentView;
    NSRect rect = NSMakeRect(x, view.isFlipped ? y : view.bounds.size.height-y-h, w, h);
    if (!NSEqualRects(rect, web.frame)) web.frame = rect;
    if (@available(macOS 11.0, *)) {
        if (web.pageZoom != zoom) web.pageZoom = zoom;
    }
    if (!web.superview) [view addSubview:web];
    web.hidden = NO;
}

void draw_browser_destroy(void *handle) {
    DrawBrowser *b = (__bridge_transfer DrawBrowser *)handle;
    returnFocus(b.web);
    [b.web stopLoading];
    [b.web removeFromSuperview];
}
