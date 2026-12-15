#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

// Child windows let WebKit own input and accessibility without routing browser
// keystrokes through GLFW. Only explicit activation creates a web process.
@interface DrawBrowser : NSObject <NSWindowDelegate, WKNavigationDelegate>
@property(nonatomic, strong) NSPanel *panel;
@property(nonatomic, strong) WKWebView *web;
@property(nonatomic, strong) NSURL *readRoot;
@property(nonatomic) BOOL closed;
@end

@implementation DrawBrowser
- (void)windowWillClose:(NSNotification *)notification {
    self.closed = YES;
    [self.web stopLoading];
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
- (void)webView:(WKWebView *)webView didCommitNavigation:(WKNavigation *)navigation {
    self.panel.title = self.readRoot ? (webView.URL.lastPathComponent ?: @"HTML preview")
                                    : (webView.URL.host ?: @"Web card");
}
@end

void *draw_browser_create(const char *address, const char *read_root) {
    NSURL *url = [NSURL URLWithString:[NSString stringWithUTF8String:address]];
    NSURL *root = read_root ? [NSURL URLWithString:[NSString stringWithUTF8String:read_root]] : nil;
    if (read_root ? (!url.isFileURL || !root.isFileURL) : !url.host.length) return NULL;
    DrawBrowser *b = [DrawBrowser new];
    b.readRoot = root;
    NSRect rect = NSMakeRect(0, 0, 500, 320);
    b.panel = [[NSPanel alloc] initWithContentRect:rect
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
        backing:NSBackingStoreBuffered defer:NO];
    b.panel.releasedWhenClosed = NO;
    b.panel.movable = NO;
    b.panel.level = NSNormalWindowLevel;
    b.panel.delegate = b;
    b.panel.title = root ? url.lastPathComponent : url.host;
    WKWebViewConfiguration *config = [WKWebViewConfiguration new];
    if (root) config.websiteDataStore = WKWebsiteDataStore.nonPersistentDataStore;
    b.web = [[WKWebView alloc] initWithFrame:rect configuration:config];
    b.web.navigationDelegate = b;
    b.panel.contentView = b.web;
    if (root) [b.web loadFileURL:url allowingReadAccessToURL:root];
    else [b.web loadRequest:[NSURLRequest requestWithURL:url]];
    return (__bridge_retained void *)b;
}

bool draw_browser_closed(void *handle) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    return b.closed;
}

void draw_browser_reload(void *handle) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    [b.web reloadFromOrigin];
}

bool draw_browser_position(void *handle, void *parent, bool visible, float x, float y, float w, float h) {
    DrawBrowser *b = (__bridge DrawBrowser *)handle;
    NSWindow *window = (__bridge NSWindow *)parent;
    if (b.closed) return false;
    if (!visible) {
        if (b.panel.parentWindow) {
            [window removeChildWindow:b.panel];
            [b.panel orderOut:nil];
        }
        return true;
    }
    NSRect rect = [window convertRectToScreen:NSMakeRect(x, window.contentView.bounds.size.height-y-h, w, h)];
    if (!NSEqualRects(rect, b.panel.frame)) [b.panel setFrame:rect display:YES];
    if (!b.panel.parentWindow) {
        [window addChildWindow:b.panel ordered:NSWindowAbove];
        [b.panel orderFront:nil];
    }
    return true;
}

void draw_browser_destroy(void *handle) {
    DrawBrowser *b = (__bridge_transfer DrawBrowser *)handle;
    [b.panel.parentWindow removeChildWindow:b.panel];
    if (!b.closed) [b.panel close];
}
