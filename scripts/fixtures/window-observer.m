// Disposable target for check-window-observer.py. No screen or input APIs.
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <signal.h>
#include <unistd.h>

static void after(int ms, dispatch_block_t block) {
    dispatch_source_t timer = dispatch_source_create(
        DISPATCH_SOURCE_TYPE_TIMER, 0, DISPATCH_TIMER_STRICT, dispatch_get_main_queue());
    dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, ms * NSEC_PER_MSEC),
                              DISPATCH_TIME_FOREVER, 0);
    dispatch_source_set_event_handler(timer, ^{
        dispatch_source_cancel(timer);
        block();
    });
    dispatch_resume(timer);
}

@interface ScrollDocument : NSView
@end
@implementation ScrollDocument
- (BOOL)isFlipped { return YES; }
@end

@interface Fixture : NSObject
@property(nonatomic, strong) NSWindow *document;
@property(nonatomic, strong) NSPanel *panel;
@property(nonatomic, strong) NSView *surface;
@property(nonatomic, strong) ScrollDocument *scrollDocument;
@property(nonatomic, strong) NSView *indicator;
@property(nonatomic) int delay;
@property(nonatomic) int duration;
@property(nonatomic) BOOL pressed;
@property(nonatomic) BOOL dim;
@property(nonatomic, strong) NSTextField *search;
@property(nonatomic, strong) NSView *page;
@property(nonatomic, copy) NSString *renderDir;
@property(nonatomic) int clicks;
@end

@implementation Fixture
- (void)render:(NSString *)name {
    if (!self.renderDir) return;
    // Render only this fixture's content view, without ever ordering its
    // NSWindow onscreen. No screen recording or desktop pixels are involved.
    NSView *view = self.document.contentView;
    [view layoutSubtreeIfNeeded];
    NSBitmapImageRep *bitmap = [view bitmapImageRepForCachingDisplayInRect:view.bounds];
    [view cacheDisplayInRect:view.bounds toBitmapImageRep:bitmap];
    // Match the window stream even when the active display is wide gamut.
    bitmap = [bitmap bitmapImageRepByConvertingToColorSpace:NSColorSpace.sRGBColorSpace
                                         renderingIntent:NSColorRenderingIntentDefault];
    NSData *png = [bitmap representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    NSString *path = [self.renderDir stringByAppendingPathComponent:name];
    if (self.document.visible || ![png writeToFile:path atomically:YES]) exit(2);
}

- (void)showFolder:(id)sender {
    fprintf(stderr, "pressed\n");
    if (self.search) {
        self.clicks++;
        self.surface.layer.backgroundColor = (self.clicks % 2 ? NSColor.systemGreenColor : NSColor.systemBlueColor).CGColor;
        self.search.hidden = NO;
        [self.document makeFirstResponder:self.search];
        [self.document displayIfNeeded];
        [CATransaction flush];
        return;
    }
    if (self.indicator) {
        // A small, unrelated status update precedes the real viewport.
        if (!self.indicator.superview) [self.document.contentView addSubview:self.indicator];
        self.indicator.layer.backgroundColor =
            (self.clicks % 2 ? NSColor.systemOrangeColor : NSColor.blackColor).CGColor;
        [self.document displayIfNeeded];
        [CATransaction flush];
        fprintf(stderr, "indicator\n");
    }
    if (self.pressed && !self.scrollDocument) return;
    self.pressed = YES;
    if (self.page) {
        // A tab reacts immediately. Its empty viewport can be perfectly
        // stable even though the document has not arrived yet.
        [sender setTitle:@"Report  •"];
        self.page.layer.backgroundColor = NSColor.whiteColor.CGColor;
        NSTextField *loading = [NSTextField labelWithString:@"Loading…"];
        loading.textColor = NSColor.darkGrayColor;
        loading.frame = NSMakeRect(430, 196, 100, 28);
        [self.page addSubview:loading];
        [self.document displayIfNeeded];
        [CATransaction flush];
        fprintf(stderr, "loading\n");
        [self render:@"loading.png"];
        dispatch_block_t present = ^{
            [loading removeFromSuperview];
            [sender setTitle:@"Report"];
            for (int i = 0; i < 8; ++i) {
                NSTextField *row = [NSTextField labelWithString:
                    [NSString stringWithFormat:@"Completed entry %d      Monthly report      Available", i + 1]];
                row.textColor = NSColor.blackColor;
                row.frame = NSMakeRect(64, 348 - 40 * i, 500, 28);
                [self.page addSubview:row];
            }
            // This green status cell exists only in the completed document.
            self.surface.frame = NSMakeRect(624, 176, 160, 64);
            [self.page addSubview:self.surface];
            [self.document displayIfNeeded];
            [CATransaction flush];
            fprintf(stderr, "presented\n");
            [self render:@"presented.png"];
        };
        if (self.renderDir) present();
        else after(self.delay, present);
        return;
    }
    if (self.dim) {
        // A background scrim may settle well before the dialog itself.
        NSView *scrim = [[NSView alloc] initWithFrame:self.document.contentView.bounds];
        scrim.wantsLayer = YES;
        scrim.layer.backgroundColor = [NSColor colorWithWhite:0 alpha:0.35].CGColor;
        [self.document.contentView addSubview:scrim];
        [self.document displayIfNeeded];
        [CATransaction flush];
    }
    after(self.delay, ^{
        if (self.scrollDocument) {
            // The passive observer test moves the viewport without OS input.
            // Use adjacent, differently colored viewports for repeated reads.
            self.clicks++;
            CGFloat pages = self.clicks == 3 ? .8 : .7;
            CGFloat y = NSMinY(self.scrollDocument.visibleRect) + NSHeight(self.document.frame) * .8 * pages;
            [self.scrollDocument scrollPoint:NSMakePoint(0, y)];
        } else if (self.panel) {
            [self.document addChildWindow:self.panel ordered:NSWindowAbove];
            [self.panel orderWindow:NSWindowAbove relativeTo:self.document.windowNumber];
        } else {
            [self.document.contentView addSubview:self.surface];
        }
        [(self.panel ?: self.document) displayIfNeeded];
        [CATransaction flush];
        fprintf(stderr, "presented\n");
        if (self.duration) {
            NSTimeInterval presented = NSProcessInfo.processInfo.systemUptime;
            after(self.duration, ^{
                if (self.panel) {
                    [self.document removeChildWindow:self.panel];
                    [self.panel orderOut:nil];
                } else {
                    [self.surface removeFromSuperview];
                }
                [self.document displayIfNeeded];
                [CATransaction flush];
                fprintf(stderr, "dismissed after %.1fms\n",
                        (NSProcessInfo.processInfo.systemUptime - presented) * 1000);
            });
        }
    });
}

- (NSButton *)prepare:(NSString *)mode {
    self.dim = [mode isEqual:@"dim"];
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(85, 105, 960, 540)
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
        backing:NSBackingStoreBuffered defer:NO];
    self.document = window;
    window.title = @"Husk Observer Test";
    window.releasedWhenClosed = NO;
    window.animationBehavior = NSWindowAnimationBehaviorNone;
    window.hasShadow = NO;
    window.backgroundColor = [NSColor colorWithSRGBRed:.86 green:.86 blue:.86 alpha:1];
    if (self.renderDir) {
        // The window background is normally composited behind contentView.
        window.contentView.wantsLayer = YES;
        window.contentView.layer.backgroundColor = window.backgroundColor.CGColor;
    }
    NSButton *button = [NSButton buttonWithTitle:@"New Folder" target:self action:@selector(showFolder:)];
    button.frame = NSMakeRect(48, 415, 180, 40);
    button.accessibilityLabel = @"New Folder";
    [window.contentView addSubview:button];
    if ([mode isEqual:@"scroll_indicator"]) {
        self.indicator = [[NSView alloc] initWithFrame:NSMakeRect(72, 478, 24, 12)];
        self.indicator.wantsLayer = YES;
    }
    if ([mode isEqual:@"scroll"] || [mode isEqual:@"scroll_series"] || self.indicator) {
        // A browser can expose a different AXTitle for this same surface.
        window.accessibilityTitle = @"Husk Observer Test - Google Chrome";
        NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:window.contentView.bounds];
        // The series test isolates settled views from scrollbar fade animations.
        if ([mode isEqual:@"scroll_series"] || self.indicator) scroll.scrollerStyle = NSScrollerStyleLegacy;
        scroll.hasVerticalScroller = YES;
        ScrollDocument *document = [[ScrollDocument alloc] initWithFrame:NSMakeRect(0, 0, 960, 2100)];
        self.scrollDocument = document;
        NSView *next = [[NSView alloc] initWithFrame:NSMakeRect(0, 540, 960, 960)];
        next.wantsLayer = YES;
        next.layer.backgroundColor = [NSColor colorWithSRGBRed:10./255 green:175./255 blue:85./255 alpha:1].CGColor;
        [document addSubview:next];
        NSView *stripe = [[NSView alloc] initWithFrame:NSMakeRect(0, 900, 960, 300)];
        stripe.wantsLayer = YES;
        stripe.layer.backgroundColor = NSColor.systemBlueColor.CGColor;
        [document addSubview:stripe];
        scroll.documentView = document;
        [window.contentView addSubview:scroll];
        [document scrollPoint:NSZeroPoint];
    }
    BOOL dynamic = [mode isEqual:@"dynamic"];
    if (dynamic || [mode isEqual:@"animation"]) {
        // Keep the larger pulse outside the dialog and above the observer's
        // small-animation threshold throughout the final PNG capture.
        NSRect pulseFrame = dynamic ? NSMakeRect(760, 360, 150, 120) : NSMakeRect(906, 490, 24, 24);
        NSView *pulse = [[NSView alloc] initWithFrame:pulseFrame];
        pulse.wantsLayer = YES;
        [window.contentView addSubview:pulse];
        [NSTimer scheduledTimerWithTimeInterval:.075 repeats:YES block:^(__unused NSTimer *timer) {
            // Start the large pulse with the dialog so it cannot masquerade as the opener.
            if (dynamic && !self.surface.superview) return;
            static BOOL toggle;
            toggle = !toggle;
            pulse.layer.backgroundColor = (toggle ? NSColor.orangeColor : NSColor.systemBlueColor).CGColor;
        }];
    }
    NSRect frame = NSMakeRect(260, 150, 440, 240);
    if ([mode isEqual:@"panel"] || [mode isEqual:@"popup"]) {
        frame.origin = NSZeroPoint;
        NSPanel *panel = [[NSPanel alloc] initWithContentRect:frame
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskNonactivatingPanel
            backing:NSBackingStoreBuffered defer:NO];
        self.panel = panel;
        panel.title = @"New Folder";
        panel.releasedWhenClosed = NO;
        panel.hidesOnDeactivate = NO;
        panel.hasShadow = NO;
        panel.level = NSNormalWindowLevel;
        panel.animationBehavior = NSWindowAnimationBehaviorNone;
        [panel setFrameOrigin:NSMakePoint(NSMidX(window.frame) - NSWidth(panel.frame) / 2,
                                          NSMidY(window.frame) - NSHeight(panel.frame) / 2)];
    }
    // The exact center stays unobstructed for the final screenshot assertion.
    NSView *surface = [[NSView alloc] initWithFrame:frame];
    self.surface = surface;
    surface.wantsLayer = YES;
    surface.layer.backgroundColor = [NSColor colorWithSRGBRed:10./255 green:175./255 blue:85./255 alpha:1].CGColor;
    if ([mode isEqual:@"loading"]) {
        button.title = @"Report";
        button.accessibilityLabel = @"Report";
        button.frame = NSMakeRect(6, 395, 106, 40);
        self.page = [[NSView alloc] initWithFrame:NSMakeRect(126, 0, 834, 480)];
        self.page.wantsLayer = YES;
        self.page.layer.backgroundColor = [NSColor colorWithWhite:.68 alpha:1].CGColor;
        [window.contentView addSubview:self.page];
    }
    NSTextField *input = [[NSTextField alloc] initWithFrame:NSMakeRect(36, 46, 368, 32)];
    input.placeholderString = @"Folder name";
    input.accessibilityLabel = @"Folder name";
    NSTextField *title = [NSTextField labelWithString:@"New Folder"];
    title.frame = NSMakeRect(36, 174, 368, 32);
    if (!self.page) {
        [surface addSubview:input];
        [surface addSubview:title];
    }
    if (self.panel) self.panel.contentView = surface;
    if ([mode isEqual:@"benchmark"]) {
        button.title = @"Search";
        button.accessibilityLabel = @"Search";
        surface.frame = NSMakeRect(245, 408, 450, 55);
        title.hidden = YES;
        input.frame = NSMakeRect(10, 10, 335, 32);
        input.placeholderString = @"Search";
        input.hidden = YES;
        self.search = input;
        [window.contentView addSubview:surface];
    }
    if (!self.renderDir) [window orderBack:nil];
    [window displayIfNeeded];
    [CATransaction flush];
    return button;
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        if (argc == 3 && strcmp(argv[1], "--render-loading") == 0) {
            [NSApplication sharedApplication];
            [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
            Fixture *fixture = [Fixture new];
            fixture.renderDir = [NSString stringWithUTF8String:argv[2]];
            NSButton *button = [fixture prepare:@"loading"];
            [fixture render:@"initial.png"];
            [button sendAction:button.action to:button.target];
            return 0;
        }
        if (argc != 7) return 1;
        NSString *mode = [NSString stringWithUTF8String:argv[1]];
        NSString *work = [NSString stringWithUTF8String:argv[4]];
        pid_t owner = atoi(argv[5]);
        [NSApplication sharedApplication];
        // The test is deliberately background-only. Keep App Nap from
        // coalescing the fixture's 85 ms dismissal into a much longer event.
        static id timing;
        timing = [NSProcessInfo.processInfo beginActivityWithOptions:
                  NSActivityUserInitiatedAllowingIdleSystemSleep
                  reason:@"Measure background window transitions"];
        // Husk can synthesize key-window state inside this process. Only a
        // workspace activation means that the fixture actually took focus.
        NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
        [workspace.notificationCenter addObserverForName:NSWorkspaceDidActivateApplicationNotification
            object:nil queue:nil usingBlock:^(NSNotification *note) {
                NSRunningApplication *app = note.userInfo[NSWorkspaceApplicationKey];
                if (app.processIdentifier == getpid()) {
                    fprintf(stderr, "activated\n");
                    _exit(1);
                }
            }];
        [NSApp finishLaunching];
        // NSButton does not retain its target.
        static Fixture *fixture;
        fixture = [Fixture new];
        fixture.delay = atoi(argv[2]);
        fixture.duration = atoi(argv[3]);
        NSButton *button = [fixture prepare:mode];
        NSString *lease = [work stringByAppendingPathComponent:@"lease"];
        [NSTimer scheduledTimerWithTimeInterval:.05 repeats:YES block:^(__unused NSTimer *timer) {
            // LaunchServices owns the process. Exit even when the driver was interrupted.
            if (kill(owner, 0) != 0 || ![NSFileManager.defaultManager fileExistsAtPath:lease]) _exit(0);
        }];
        if (strcmp(argv[6], "internal") == 0) {
            // Internal tests never need the pointer. Let physical clicks
            // reach the user's windows even if this fixture is uncovered.
            fixture.document.ignoresMouseEvents = YES;
            fixture.panel.ignoresMouseEvents = YES;
            NSString *trigger = [work stringByAppendingPathComponent:@"trigger"];
            [NSTimer scheduledTimerWithTimeInterval:.01 repeats:YES block:^(NSTimer *timer) {
                if (![NSFileManager.defaultManager fileExistsAtPath:trigger]) return;
                if (fixture.search || fixture.scrollDocument) {
                    if (![NSFileManager.defaultManager removeItemAtPath:trigger error:nil]) return;
                } else {
                    [timer invalidate];
                }
                [button sendAction:button.action to:button.target];
            }];
        }
        after(350, ^{
            NSWindow *window = fixture.document;
            NSRect rect = [window convertRectToScreen:[button convertRect:button.bounds toView:nil]];
            // Button center in ten-thousandths of the screenshot, measured from its top left.
            long x = lround((NSMidX(rect) - NSMinX(window.frame)) * 10000 / NSWidth(window.frame));
            long y = lround((NSMaxY(window.frame) - NSMidY(rect)) * 10000 / NSHeight(window.frame));
            BOOL active = NSApp.active || workspace.frontmostApplication.processIdentifier == getpid();
            printf("%d %ld %ld %ld %ld %d\n", getpid(), window.windowNumber,
                   (fixture.panel ?: window).windowNumber, x, y, (int)active);
            fflush(stdout);
        });
        [NSApp run];
    }
    return 0;
}
