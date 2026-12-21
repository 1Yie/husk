use super::Surface;
use objc2::{
    class, define_class, ffi, msg_send,
    rc::{Retained, Weak},
    runtime::{AnyClass, AnyObject},
    sel, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_foundation::{NSNumber, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::{cell::RefCell, ffi::c_void, ptr};

static KEY: u8 = 0;

const NS_VIEW_NOT_SIZABLE: usize = 0;
const NS_VIEW_WIDTH_SIZABLE: usize = 1 << 1;
const NS_VIEW_HEIGHT_SIZABLE: usize = 1 << 4;
const NS_VIEW_FULL_SIZE: usize = NS_VIEW_WIDTH_SIZABLE | NS_VIEW_HEIGHT_SIZABLE;

fn rects_close(a: NSRect, b: NSRect) -> bool {
    (a.origin.x - b.origin.x).abs() <= 1e-3
        && (a.origin.y - b.origin.y).abs() <= 1e-3
        && (a.size.width - b.size.width).abs() <= 1e-3
        && (a.size.height - b.size.height).abs() <= 1e-3
}

unsafe fn target_geometry(
    web: &AnyObject,
    parent: &AnyObject,
    surface: &Surface,
) -> (NSRect, bool, usize) {
    let bounds: NSRect = unsafe { msg_send![web, bounds] };
    if surface.fills_viewport() {
        let frame: NSRect = unsafe { msg_send![web, convertRect: bounds, toView: parent] };
        let hidden = bounds.size.width <= 0.0 || bounds.size.height <= 0.0;
        (frame, hidden, NS_VIEW_FULL_SIZE)
    } else {
        let flipped: bool = unsafe { msg_send![web, isFlipped] };
        let [x, y, w, h] = surface.clipped(bounds.size.width, bounds.size.height, flipped);
        let local = NSRect::new(
            NSPoint::new(bounds.origin.x + x, bounds.origin.y + y),
            NSSize::new(w, h),
        );
        let frame: NSRect = unsafe { msg_send![web, convertRect: local, toView: parent] };
        (frame, w <= 0.0 || h <= 0.0, NS_VIEW_NOT_SIZABLE)
    }
}

unsafe fn apply_transparency(window: *mut AnyObject, web: &AnyObject) {
    unsafe {
        let clear: Retained<AnyObject> = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![window, setOpaque: false];
        let _: () = msg_send![window, setBackgroundColor: &*clear];
        // Wry uses this same WKWebView KVC property for transparent windows.
        let _: () = msg_send![web, setValue: &*NSNumber::numberWithBool(false),
            forKey: &*NSString::from_str("drawsBackground")];
        let _: () = msg_send![web, setUnderPageBackgroundColor: &*clear];
    }
}

unsafe fn restore_transparency(window: *mut AnyObject, web: &AnyObject) {
    unsafe {
        let bg: Retained<AnyObject> = msg_send![class!(NSColor), windowBackgroundColor];
        if !window.is_null() {
            let _: () = msg_send![window, setOpaque: true];
            let _: () = msg_send![window, setBackgroundColor: &*bg];
        }
        let _: () = msg_send![web, setValue: &*NSNumber::numberWithBool(true),
            forKey: &*NSString::from_str("drawsBackground")];
        let _: () = msg_send![web, setUnderPageBackgroundColor: &*bg];
    }
}

unsafe fn set_glass_appearance(glass: &AnyObject, dark: bool) {
    let name = NSString::from_str(if dark {
        "NSAppearanceNameDarkAqua"
    } else {
        "NSAppearanceNameAqua"
    });
    let appearance: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSAppearance), appearanceNamed: &*name] };
    if let Some(appearance) = appearance {
        unsafe {
            let _: () = msg_send![glass, setAppearance: &*appearance];
        }
    }
}

struct Backdrop {
    glass: Retained<AnyObject>,
    autoresizing: usize,
    hidden: bool,
    dark: bool,
    background: [f64; 3],
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        // SAFETY: the WebView's associated owner is used and released on the main thread.
        unsafe {
            let _: () = msg_send![&*self.glass, removeFromSuperview];
        }
    }
}

struct State {
    web: Weak<AnyObject>,
    revision: f64,
    backdrop: Option<Backdrop>,
    surface: Option<Surface>,
    /// Window currently registered on `NSNotificationCenter` (never `nil`).
    observed_window: Option<Weak<AnyObject>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "HuskSidebarGlassOwner"]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<State>]
    struct Owner;

    unsafe impl NSObjectProtocol for Owner {}

    impl Owner {
        #[unsafe(method(geometryChanged:))]
        fn geometry_changed(&self, _notification: &AnyObject) {
            let notify_js = {
                let mut state = self.ivars().borrow_mut();
                let Some(surface) = state.surface.clone() else {
                    return;
                };
                let Some(web) = state.web.load() else {
                    return;
                };
                unsafe {
                    let workspace: Retained<AnyObject> =
                        msg_send![class!(NSWorkspace), sharedWorkspace];
                    let reduce: bool =
                        msg_send![&*workspace, accessibilityDisplayShouldReduceTransparency];
                    if reduce != state.backdrop.is_none() {
                        if reduce {
                            state.backdrop = None;
                            let window: *mut AnyObject = msg_send![&*web, window];
                            restore_transparency(window, &web);
                        }
                        Some(reduce)
                    } else if let Some(backdrop) = state.backdrop.as_mut() {
                        let parent: *mut AnyObject = msg_send![&*web, superview];
                        let window: *mut AnyObject = msg_send![&*web, window];
                        if !parent.is_null() {
                            let current_parent: *mut AnyObject =
                                msg_send![&*backdrop.glass, superview];
                            if !ptr::eq(current_parent, parent) {
                                let _: () = msg_send![
                                    parent,
                                    addSubview: &*backdrop.glass,
                                    positioned: -1isize,
                                    relativeTo: &*web
                                ];
                            }
                            let (frame, hidden, _) = target_geometry(&web, &*parent, &surface);
                            let current: NSRect = msg_send![&*backdrop.glass, frame];
                            if !rects_close(current, frame) {
                                let _: () = msg_send![&*backdrop.glass, setFrame: frame];
                            }
                            if backdrop.hidden != hidden {
                                let _: () = msg_send![&*backdrop.glass, setHidden: hidden];
                                backdrop.hidden = hidden;
                            }
                        }
                        if !window.is_null() {
                            let opaque: bool = msg_send![window, isOpaque];
                            if opaque {
                                apply_transparency(window, &web);
                            }
                        }
                        // Full-viewport glass tracks window geometry natively via
                        // AppKit autoresizing; do not flood WebKit with JS eval on
                        // every live-resize frame.
                        if surface.fills_viewport() {
                            None
                        } else {
                            Some(false)
                        }
                    } else {
                        None
                    }
                }
            };
            if let Some(reduce) = notify_js {
                self.notify_web(reduce);
            }
        }

        #[unsafe(method(accessibilityChanged:))]
        fn accessibility_changed(&self, _notification: &AnyObject) {
            let reduce = {
                let mut state = self.ivars().borrow_mut();
                if state.surface.is_none() {
                    return;
                }
                let reduce: bool = unsafe {
                    let workspace: Retained<AnyObject> =
                        msg_send![class!(NSWorkspace), sharedWorkspace];
                    msg_send![&*workspace, accessibilityDisplayShouldReduceTransparency]
                };
                if reduce {
                    state.backdrop = None;
                    if let Some(web) = state.web.load() {
                        unsafe {
                            let window: *mut AnyObject = msg_send![&*web, window];
                            restore_transparency(window, &web);
                        }
                    }
                }
                reduce
            };
            self.notify_web(reduce);
        }
    }
);

impl Owner {
    fn notify_web(&self, reduce: bool) {
        let web = self.ivars().borrow().web.load();
        if let Some(web) = web {
            unsafe {
                let script = NSString::from_str(&format!(
                    "{}window.dispatchEvent(new Event('husk-sidebar-glass-change'))",
                    if reduce {
                        "document.documentElement.removeAttribute('data-sidebar-glass');"
                    } else {
                        ""
                    }
                ));
                let _: () = msg_send![&*web, evaluateJavaScript: &*script,
                    completionHandler: ptr::null::<AnyObject>()];
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: selector observers are removed before the associated object is destroyed.
        unsafe {
            let center: Retained<AnyObject> =
                msg_send![class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![&*center, removeObserver: &*self];
            let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let center: Retained<AnyObject> = msg_send![&*workspace, notificationCenter];
            let _: () = msg_send![&*center, removeObserver: &*self];
        }
    }
}

unsafe fn owner(web: &AnyObject, mtm: MainThreadMarker) -> Retained<Owner> {
    let key = (&KEY as *const u8).cast::<c_void>();
    let existing = unsafe { ffi::objc_getAssociatedObject(web as *const _ as *mut _, key) };
    if !existing.is_null() {
        return unsafe { Retained::retain(existing.cast_mut().cast::<Owner>()).unwrap() };
    }
    let owner = Owner::alloc(mtm).set_ivars(RefCell::new(State {
        web: Weak::new(web),
        revision: -1.0,
        backdrop: None,
        surface: None,
        observed_window: None,
    }));
    let owner: Retained<Owner> = unsafe { msg_send![super(owner), init] };
    unsafe {
        ffi::objc_setAssociatedObject(
            web as *const _ as *mut _,
            key,
            Retained::as_ptr(&owner).cast_mut().cast(),
            ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
    owner
}

unsafe fn observe(owner: &Owner, window: Option<&AnyObject>) {
    unsafe {
        let center: Retained<AnyObject> = msg_send![class!(NSNotificationCenter), defaultCenter];
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let workspace_center: Retained<AnyObject> = msg_send![&*workspace, notificationCenter];
        // Always clear prior bindings before (re-)registering so a reparented
        // window never accumulates duplicate observers or `object: nil` wildcards.
        let _: () = msg_send![&*center, removeObserver: owner];
        let _: () = msg_send![&*workspace_center, removeObserver: owner];
        let Some(window) = window else {
            return;
        };
        for name in [
            "NSWindowDidResizeNotification",
            "NSWindowDidChangeBackingPropertiesNotification",
            "NSWindowDidEnterFullScreenNotification",
            "NSWindowDidExitFullScreenNotification",
        ] {
            let _: () = msg_send![&*center, addObserver: owner, selector: sel!(geometryChanged:),
                name: &*NSString::from_str(name), object: window];
        }
        let _: () = msg_send![&*workspace_center, addObserver: owner, selector: sel!(accessibilityChanged:),
            name: &*NSString::from_str("NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification"),
            object: ptr::null::<AnyObject>()];
    }
}

/// The caller lends a live WKWebView on the main thread.
pub unsafe fn update(
    web: *mut AnyObject,
    revision: f64,
    surface: Option<Surface>,
) -> Result<bool, String> {
    let mtm = MainThreadMarker::new().ok_or("sidebar glass requires the main thread")?;
    if !objc2::available!(macos = 26.0) {
        return Ok(false);
    }
    let Some(glass_class) = AnyClass::get(c"NSGlassEffectView") else {
        return Ok(false);
    };
    let web = unsafe { web.as_ref() }.ok_or("missing WKWebView")?;
    let owner = unsafe { owner(web, mtm) };
    let mut state = owner.ivars().borrow_mut();
    if revision <= state.revision {
        return Ok(state.backdrop.is_some());
    }
    state.revision = revision;
    state.surface = surface;
    // Teardown must always clean up observers and drop the backdrop even if the
    // WKWebView has already been detached from its window/superview.
    if state.surface.is_none() {
        if state.observed_window.take().is_some() {
            unsafe {
                observe(&owner, None);
            }
        }
        let had_backdrop = state.backdrop.take().is_some();
        if had_backdrop {
            unsafe {
                let window: *mut AnyObject = msg_send![web, window];
                restore_transparency(window, web);
            }
        }
        return Ok(false);
    }
    unsafe {
        let window: *mut AnyObject = msg_send![web, window];
        let parent: *mut AnyObject = msg_send![web, superview];
        if window.is_null() || parent.is_null() {
            return Err("detached WKWebView".into());
        }
        let window_ref = &*window;
        let same_window = state
            .observed_window
            .as_ref()
            .and_then(Weak::load)
            .is_some_and(|w| ptr::eq(&*w, window_ref));
        if !same_window {
            observe(&owner, Some(window_ref));
            state.observed_window = Some(Weak::new(window_ref));
        }
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let reduce: bool = msg_send![&*workspace, accessibilityDisplayShouldReduceTransparency];
        let Some(surface) = state.surface.as_ref().filter(|_| !reduce) else {
            if state.backdrop.take().is_some() {
                restore_transparency(window, web);
            }
            return Ok(false);
        };
        let (frame, hidden, autoresizing) = target_geometry(web, &*parent, surface);
        let dark = surface.dark;
        let background = surface.background;
        let [r, g, b] = background;
        if let Some(backdrop) = state.backdrop.as_mut() {
            let current_parent: *mut AnyObject = msg_send![&*backdrop.glass, superview];
            if !ptr::eq(current_parent, parent) {
                let _: () = msg_send![
                    parent,
                    addSubview: &*backdrop.glass,
                    positioned: -1isize,
                    relativeTo: web
                ];
            }
            if backdrop.autoresizing != autoresizing {
                let _: () = msg_send![&*backdrop.glass, setAutoresizingMask: autoresizing];
                backdrop.autoresizing = autoresizing;
            }
            let current_frame: NSRect = msg_send![&*backdrop.glass, frame];
            if !rects_close(current_frame, frame) {
                let _: () = msg_send![&*backdrop.glass, setFrame: frame];
            }
            if backdrop.hidden != hidden {
                let _: () = msg_send![&*backdrop.glass, setHidden: hidden];
                backdrop.hidden = hidden;
            }
            if backdrop.dark != dark {
                set_glass_appearance(&backdrop.glass, dark);
                backdrop.dark = dark;
            }
            if backdrop.background != background {
                let tint: Retained<AnyObject> = msg_send![class!(NSColor),
                    colorWithSRGBRed: r, green: g, blue: b, alpha: 0.58f64];
                let _: () = msg_send![&*backdrop.glass, setTintColor: &*tint];
                backdrop.background = background;
            }
            let opaque: bool = msg_send![window, isOpaque];
            if opaque {
                apply_transparency(window, web);
            }
        } else {
            let allocated: *mut AnyObject = msg_send![glass_class, alloc];
            let glass: *mut AnyObject = msg_send![allocated, initWithFrame: frame];
            let glass = Retained::from_raw(glass).ok_or("failed to create sidebar glass")?;
            let _: () = msg_send![&*glass, setStyle: 0isize];
            let _: () = msg_send![&*glass, setCornerRadius: 0.0f64];
            let _: () = msg_send![&*glass, setAutoresizingMask: autoresizing];
            let _: () = msg_send![&*glass, setHidden: hidden];
            set_glass_appearance(&glass, dark);
            let tint: Retained<AnyObject> = msg_send![class!(NSColor),
                colorWithSRGBRed: r, green: g, blue: b, alpha: 0.58f64];
            let _: () = msg_send![&*glass, setTintColor: &*tint];
            let _: () =
                msg_send![parent, addSubview: &*glass, positioned: -1isize, relativeTo: web];
            apply_transparency(window, web);
            state.backdrop = Some(Backdrop {
                glass,
                autoresizing,
                hidden,
                dark,
                background,
            });
        }
        Ok(true)
    }
}
