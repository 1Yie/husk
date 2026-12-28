//! Native macOS AppKit + WKWebView + NSGlassEffectView live-resize regression test.
//!
//! Verifies that Husk's full-window glass backdrop resizes in synchronous lockstep
//! with `NSWindow`/`WKWebView` (zero right-edge corner detachment during live drag
//! or animated zoom) and does not invalidate the `WKWebView` layer on steady-state
//! resize IPC updates.

#[cfg(target_os = "macos")]
mod ipc {
    #[allow(dead_code)]
    pub fn local_application(_window: &tauri::Webview) -> Result<(), String> {
        Ok(())
    }

    #[allow(dead_code)]
    pub mod sidebar_glass;
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    use ipc::sidebar_glass::{macos, Surface};
    use objc2::{
        class, define_class, msg_send,
        rc::{autoreleasepool, Retained, Weak},
        runtime::{AnyClass, AnyObject, Bool},
        sel, DefinedClass, MainThreadMarker, MainThreadOnly,
    };
    use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
    use std::{cell::Cell, ptr};

    #[link(name = "AppKit", kind = "framework")]
    #[link(name = "WebKit", kind = "framework")]
    #[link(name = "QuartzCore", kind = "framework")]
    extern "C" {}

    const NS_VIEW_FULL_SIZE: usize = (1 << 1) | (1 << 4);

    struct ProbeState {
        parent: Weak<AnyObject>,
        glass: Weak<AnyObject>,
        events: Cell<usize>,
        mismatches: Cell<usize>,
        max_lag: Cell<f64>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "HuskSidebarGlassResizeProbe"]
        #[thread_kind = MainThreadOnly]
        #[ivars = ProbeState]
        struct ResizeProbe;

        unsafe impl NSObjectProtocol for ResizeProbe {}

        impl ResizeProbe {
            #[unsafe(method(windowResized:))]
            fn window_resized(&self, _notification: &AnyObject) {
                let state = self.ivars();
                state.events.set(state.events.get() + 1);
                if let (Some(parent), Some(glass)) = (state.parent.load(), state.glass.load()) {
                    let bounds: NSRect = unsafe { msg_send![&*parent, bounds] };
                    let frame: NSRect = unsafe { msg_send![&*glass, frame] };
                    let lag = (bounds.origin.x - frame.origin.x)
                        .abs()
                        .max((bounds.origin.y - frame.origin.y).abs())
                        .max((bounds.size.width - frame.size.width).abs())
                        .max((bounds.size.height - frame.size.height).abs());
                    if lag > 0.5 {
                        state.mismatches.set(state.mismatches.get() + 1);
                    }
                    if lag > state.max_lag.get() {
                        state.max_lag.set(lag);
                    }
                }
            }
        }
    );

    fn rect_close(a: NSRect, b: NSRect) -> bool {
        (a.origin.x - b.origin.x).abs() <= 0.5
            && (a.origin.y - b.origin.y).abs() <= 0.5
            && (a.size.width - b.size.width).abs() <= 0.5
            && (a.size.height - b.size.height).abs() <= 0.5
    }

    fn full_surface(width: f64, height: f64, dark: bool, bg: [f64; 3]) -> Surface {
        Surface {
            x: 0.0,
            y: 0.0,
            width,
            height,
            viewport_width: width,
            viewport_height: height,
            background: bg,
            dark,
        }
    }

    unsafe fn find_glass(
        parent: &AnyObject,
        glass_cls: *const AnyClass,
    ) -> Option<Retained<AnyObject>> {
        let subviews: Retained<AnyObject> = unsafe { msg_send![parent, subviews] };
        let count: usize = unsafe { msg_send![&*subviews, count] };
        for i in 0..count {
            let view: *mut AnyObject = unsafe { msg_send![&*subviews, objectAtIndex: i] };
            let is_glass: Bool = unsafe { msg_send![view, isKindOfClass: glass_cls] };
            if is_glass.as_bool() {
                return unsafe { Retained::retain(view) };
            }
        }
        None
    }

    unsafe fn spin(seconds: f64) {
        let loop_: Retained<AnyObject> = unsafe { msg_send![class!(NSRunLoop), currentRunLoop] };
        let date: Retained<AnyObject> =
            unsafe { msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: seconds] };
        let _: () = unsafe { msg_send![&*loop_, runUntilDate: &*date] };
    }

    let mtm = MainThreadMarker::new().expect("native test runs on the main thread");
    autoreleasepool(|_| unsafe {
        if !objc2::available!(macos = 26.0) {
            println!("skipping: macOS < 26.0");
            return;
        }
        let Some(glass_cls) = AnyClass::get(c"NSGlassEffectView") else {
            println!("skipping: NSGlassEffectView unavailable");
            return;
        };
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let reduce: bool = msg_send![&*workspace, accessibilityDisplayShouldReduceTransparency];
        if reduce {
            println!("skipping: Reduce Transparency is enabled");
            return;
        }

        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: bool = msg_send![&*app, setActivationPolicy: 1isize];

        let window_alloc: *mut AnyObject = msg_send![class!(NSWindow), alloc];
        let window: *mut AnyObject = msg_send![window_alloc,
            initWithContentRect: NSRect::new(NSPoint::new(160.0, 180.0), NSSize::new(900.0, 600.0)),
            styleMask: 1usize | 2 | 4 | 8 | (1 << 15),
            backing: 2usize,
            defer: false
        ];
        let window = Retained::from_raw(window).expect("native test window");
        let _: () = msg_send![&*window, setReleasedWhenClosed: false];
        let _: () = msg_send![&*window, setTitleVisibility: 1usize];
        let _: () = msg_send![&*window, setTitlebarAppearsTransparent: true];
        let _: () =
            msg_send![&*window, setTitle: &*NSString::from_str("Husk sidebar glass regression")];

        let initial_bounds = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(900.0, 600.0));
        let parent_alloc: *mut AnyObject = msg_send![class!(NSView), alloc];
        let parent: *mut AnyObject = msg_send![parent_alloc, initWithFrame: initial_bounds];
        let parent = Retained::from_raw(parent).expect("parent view");
        let _: () = msg_send![&*parent, setAutoresizingMask: NS_VIEW_FULL_SIZE];
        let _: () = msg_send![&*window, setContentView: &*parent];

        let web_cfg: Retained<AnyObject> = msg_send![class!(WKWebViewConfiguration), new];
        let web_alloc: *mut AnyObject = msg_send![class!(WKWebView), alloc];
        let web: *mut AnyObject =
            msg_send![web_alloc, initWithFrame: initial_bounds, configuration: &*web_cfg];
        let web = Retained::from_raw(web).expect("WKWebView");
        let _: () = msg_send![&*web, setAutoresizingMask: NS_VIEW_FULL_SIZE];
        let _: () = msg_send![&*parent, addSubview: &*web];

        let _: () = msg_send![&*window, orderFront: ptr::null::<AnyObject>()];
        let _: () = msg_send![&*app, finishLaunching];

        // 1. Activate full-window glass backdrop.
        let active = macos::update(
            Retained::as_ptr(&web).cast_mut(),
            1.0,
            Some(full_surface(900.0, 600.0, false, [0.95, 0.95, 0.97])),
        )
        .expect("initial sidebar glass update");
        assert!(active, "NSGlassEffectView should activate on macOS 26+");

        let glass = find_glass(&parent, glass_cls).expect("NSGlassEffectView subview");
        let mask: usize = msg_send![&*glass, autoresizingMask];
        assert_eq!(
            mask, NS_VIEW_FULL_SIZE,
            "full-window glass must autoresizing-track width and height, got mask={mask}"
        );

        // 2. Right-edge widen (+120pt) and narrow (-180pt) WITHOUT waiting for any JS IPC.
        let mut frame: NSRect = msg_send![&*window, frame];
        frame.size.width += 120.0;
        let _: () = msg_send![&*window, setFrame: frame, display: true];
        let parent_bounds: NSRect = msg_send![&*parent, bounds];
        let glass_frame: NSRect = msg_send![&*glass, frame];
        assert!(
            rect_close(glass_frame, parent_bounds),
            "after right-edge widen: glass={glass_frame:?} != parent={parent_bounds:?}"
        );

        frame.size.width -= 180.0;
        let _: () = msg_send![&*window, setFrame: frame, display: true];
        let parent_bounds: NSRect = msg_send![&*parent, bounds];
        let glass_frame: NSRect = msg_send![&*glass, frame];
        assert!(
            rect_close(glass_frame, parent_bounds),
            "after right-edge narrow: glass={glass_frame:?} != parent={parent_bounds:?}"
        );

        // 3. Animated zoom/scale resize: zero frame mismatches across all ticks.
        let probe = ResizeProbe::alloc(mtm).set_ivars(ProbeState {
            parent: Weak::new(&*parent),
            glass: Weak::new(&*glass),
            events: Cell::new(0),
            mismatches: Cell::new(0),
            max_lag: Cell::new(0.0),
        });
        let probe: Retained<ResizeProbe> = msg_send![super(probe), init];
        let center: Retained<AnyObject> = msg_send![class!(NSNotificationCenter), defaultCenter];
        let resize_name = NSString::from_str("NSWindowDidResizeNotification");
        let _: () = msg_send![&*center, addObserver: &*probe, selector: sel!(windowResized:),
            name: &*resize_name, object: &*window];

        let target = NSRect::new(NSPoint::new(160.0, 180.0), NSSize::new(1100.0, 720.0));
        let _: () = msg_send![&*window, setFrame: target, display: true, animate: true];
        let back = NSRect::new(NSPoint::new(160.0, 180.0), NSSize::new(900.0, 600.0));
        let _: () = msg_send![&*window, setFrame: back, display: true, animate: true];
        let _: () = msg_send![&*center, removeObserver: &*probe];

        assert!(
            probe.ivars().events.get() > 0,
            "animated resize must fire NSWindowDidResizeNotification"
        );
        assert_eq!(
            probe.ivars().mismatches.get(),
            0,
            "animated resize had {} mismatched glass frames (max lag={:.2}pt)",
            probe.ivars().mismatches.get(),
            probe.ivars().max_lag.get()
        );

        // 4. Steady-state resize IPC with unchanged theme must NOT dirty WKWebView's layer.
        let _: () = msg_send![class!(CATransaction), flush];
        spin(0.05);
        let web_layer: *mut AnyObject = msg_send![&*web, layer];
        assert!(!web_layer.is_null(), "WKWebView should be layer-backed");
        let _: () = msg_send![web_layer, displayIfNeeded];
        let dirty_before: bool = msg_send![web_layer, needsDisplay];
        assert!(!dirty_before, "baseline webView.layer should be clean");

        let active = macos::update(
            Retained::as_ptr(&web).cast_mut(),
            2.0,
            Some(full_surface(900.0, 600.0, false, [0.95, 0.95, 0.97])),
        )
        .expect("steady-state update");
        assert!(active);
        let dirty_after: bool = msg_send![web_layer, needsDisplay];
        assert!(
            !dirty_after,
            "no-op resize sidebar_glass_update must not invalidate webView.layer (needsDisplay={dirty_after})"
        );

        // 5. Partial-surface mode switches off full autoresizing and tracks resize synchronously.
        let partial = Surface {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 600.0,
            viewport_width: 900.0,
            viewport_height: 600.0,
            background: [0.95, 0.95, 0.97],
            dark: false,
        };
        assert!(macos::update(Retained::as_ptr(&web).cast_mut(), 3.0, Some(partial)).unwrap());
        let mask_partial: usize = msg_send![&*glass, autoresizingMask];
        assert_eq!(mask_partial, 0);
        let partial_frame: NSRect = msg_send![&*glass, frame];
        assert!((partial_frame.size.width - 240.0).abs() <= 0.5);

        let mut tall: NSRect = msg_send![&*window, frame];
        tall.size.height = 700.0;
        let _: () = msg_send![&*window, setFrame: tall, display: true];
        let partial_after: NSRect = msg_send![&*glass, frame];
        assert!(
            (partial_after.size.height - 700.0).abs() <= 0.5,
            "partial surface should track vertical resize synchronously: {partial_after:?}"
        );

        // 6. Returning to full surface restores autoresizing lockstep; None removes backdrop.
        assert!(macos::update(
            Retained::as_ptr(&web).cast_mut(),
            4.0,
            Some(full_surface(900.0, 700.0, true, [0.11, 0.11, 0.13])),
        )
        .unwrap());
        let mask_restored: usize = msg_send![&*glass, autoresizingMask];
        assert_eq!(mask_restored, NS_VIEW_FULL_SIZE);
        let full_frame: NSRect = msg_send![&*glass, frame];
        let parent_bounds: NSRect = msg_send![&*parent, bounds];
        assert!(rect_close(full_frame, parent_bounds));

        assert!(!macos::update(Retained::as_ptr(&web).cast_mut(), 5.0, None).unwrap());
        assert!(
            find_glass(&parent, glass_cls).is_none(),
            "surface=None must remove NSGlassEffectView"
        );

        let _: () = msg_send![&*window, orderOut: ptr::null::<AnyObject>()];
        let _: () = msg_send![&*window, close];
        println!(
            "native sidebar-glass resize regression passed ({} animated resize frames, 0 mismatches)",
            probe.ivars().events.get()
        );
    });
}
