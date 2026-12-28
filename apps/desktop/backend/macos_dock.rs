//! The Dock asks NSApplication's existing delegate for a contextual NSMenu.
//! Keep Tao's delegate, including its reopen and termination handlers, intact.
use objc2::{
    class, define_class, ffi, msg_send,
    rc::Retained,
    runtime::{AnyObject, Imp, Sel},
    sel, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_foundation::{NSObject, NSObjectProtocol};
use std::ptr;
use tauri::menu::{ContextMenu, Menu};

static KEY: u8 = 0;

struct DockState {
    // Muda owns the NSMenu and its action targets. A retained NSMenu alone
    // would lose its item bindings when the Tauri menu was dropped.
    _menu: Menu<tauri::Wry>,
    native: *mut AnyObject,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "HuskDockMenuOwner"]
    #[thread_kind = MainThreadOnly]
    #[ivars = DockState]
    struct Owner;

    unsafe impl NSObjectProtocol for Owner {}
);

// Tauri 2.13 exposes the underlying muda context menu through this bound.
// Use its NSMenu on the main thread so clicks take the same Tauri event
// path as the application menu, without duplicating action dispatch.
fn native_menu(menu: &impl ContextMenu, _mtm: MainThreadMarker) -> *mut AnyObject {
    menu.inner_context().ns_menu().cast()
}

type DockMethod =
    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> *mut AnyObject;

unsafe extern "C-unwind" fn application_dock_menu(
    delegate: *mut AnyObject,
    _selector: Sel,
    _sender: *mut AnyObject,
) -> *mut AnyObject {
    // SAFETY: Only install() writes this association. AppKit calls the
    // delegate on the main thread and expects a borrowed (+0) NSMenu.
    unsafe {
        let owner = ffi::objc_getAssociatedObject(delegate, ptr::addr_of!(KEY).cast());
        owner
            .cast::<Owner>()
            .as_ref()
            .map_or(ptr::null_mut(), |owner| owner.ivars().native)
    }
}

pub(crate) fn install(_app: &tauri::AppHandle, menu: Menu<tauri::Wry>) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("Dock menu requires the main thread")?;
    let native = native_menu(&menu, mtm);
    if native.is_null() {
        return Err("missing native Dock menu".into());
    }
    // SAFETY: Register only the optional NSApplicationDelegate selector.
    // Never displace an existing implementation, even an inherited one.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let delegate: Option<Retained<AnyObject>> = msg_send![&*app, delegate];
        let delegate = delegate.ok_or("missing application delegate")?;
        let cls = delegate.class();
        let selector = sel!(applicationDockMenu:);
        let key = ptr::addr_of!(KEY).cast();
        let target = Retained::as_ptr(&delegate).cast_mut();
        if ffi::objc_getAssociatedObject(target, key).is_null() {
            if cls.responds_to(selector) {
                return Err("application delegate already provides a Dock menu".into());
            }
            // NSMenu *applicationDockMenu:(NSApplication *)sender
            let imp = std::mem::transmute::<DockMethod, Imp>(application_dock_menu);
            if !ffi::class_addMethod(
                ptr::from_ref(cls).cast_mut(),
                selector,
                imp,
                c"@@:@".as_ptr(),
            )
            .as_bool()
            {
                return Err("could not install applicationDockMenu:".into());
            }
        }
        let owner = Owner::alloc(mtm).set_ivars(DockState {
            _menu: menu,
            native,
        });
        let owner: Retained<Owner> = msg_send![super(owner), init];
        ffi::objc_setAssociatedObject(
            target,
            key,
            Retained::as_ptr(&owner).cast_mut().cast(),
            ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
    }
    Ok(())
}
