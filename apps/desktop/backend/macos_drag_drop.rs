//! Native macOS `NSDraggingDestination` handler for the main `WryWebView`.
//!
//! Why Husk installs its own AppKit drag handler instead of relying on
//! `wry`'s default `dragDropEnabled: true` interceptor:
//! 1. `wry` (`WryWebView`) overrides `draggingEntered:`, `draggingUpdated:`,
//!    `performDragOperation:`, and `draggingExited:`, but leaves
//!    `prepareForDragOperation:` and `concludeDragOperation:` inherited from
//!    `WKWebView`. Blocking `super` on enter/update/perform while letting
//!    `WKWebView` handle prepare/conclude corrupts WebKit's drag state machine
//!    (causing sandbox extension failures and hanging drag animations).
//! 2. `wry` dispatches `DragDropEvent::Over` through tao's event-loop proxy on
//!    every `draggingUpdated:` tick (60–120 Hz), waking the main runloop and
//!    emitting `tauri://drag-over` continuously while the pointer moves.
//! 3. `wry::collect_paths` runs synchronous `NSURL` resolution during
//!    `draggingEntered:` and only reads `file://` URLs — returning `[]` while
//!    still returning `NSDragOperationCopy`/`YES` for macOS Screenshot HUD
//!    file promises, Photos, Safari/Chrome `<img>` drags, and WeChat/Preview
//!    raw `public.png`/`public.tiff` drags.
//!
//! This module attaches an associated owner ONLY to Husk's `"main"` webview
//! (leaving embedded `page-*` browser webviews untouched), registers modern
//! file-URL, image-UTI, and `NSFilePromiseReceiver` dragged types, returns in
//! nanoseconds on `draggingUpdated:`, and delivers files, async file promises,
//! and raw image pasteboards off the main thread.

use block2::RcBlock;
use objc2::{
    class, define_class, ffi, msg_send,
    rc::{autoreleasepool, Retained},
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_foundation::{NSDictionary, NSObject, NSObjectProtocol, NSString};
use std::{
    cell::Cell,
    ffi::{c_char, c_void, CStr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, OnceLock},
};

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

const NS_DRAG_OPERATION_NONE: usize = 0;
const NS_DRAG_OPERATION_COPY: usize = 1;
const NS_BITMAP_IMAGE_FILE_TYPE_PNG: usize = 4;
// Pre-copy safety cap for raw pasteboard image buffers (uncompressed TIFFs from
// Retina displays can exceed 20 MiB before PNG compression/downscaling).
const MAX_RAW_PASTEBOARD_BYTES: usize = 64 * 1024 * 1024;

static OWNER_KEY: u8 = 0;
static HOOKS: OnceLock<Result<OriginalImps, String>> = OnceLock::new();

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DragEnterInfo {
    pub count: usize,
    pub names: Vec<String>,
    pub all_images: bool,
}

#[derive(Debug, Clone)]
pub struct DroppedImageBytes {
    pub bytes: Vec<u8>,
    pub name: String,
    pub convert_to_png: bool,
}

pub struct Callbacks {
    pub on_enter: Box<dyn Fn(DragEnterInfo) + Send + Sync>,
    pub on_leave: Box<dyn Fn() + Send + Sync>,
    pub on_drop_paths: Box<dyn Fn(Vec<String>) + Send + Sync>,
    pub on_drop_bytes: Box<dyn Fn(DroppedImageBytes) + Send + Sync>,
    pub on_drop_promised_file: Box<dyn Fn(PathBuf) + Send + Sync>,
    pub on_error: Box<dyn Fn(String) + Send + Sync>,
}

struct OwnerState {
    active_drag: Cell<bool>,
    conclude_ours: Cell<bool>,
    promise_queue: Retained<AnyObject>,
    callbacks: Arc<Callbacks>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "HuskDragDropOwner"]
    #[thread_kind = MainThreadOnly]
    #[ivars = OwnerState]
    struct Owner;

    unsafe impl NSObjectProtocol for Owner {}
);

type DragOpFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;
type DragBoolFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> Bool;
type DragVoidFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
type WantsPeriodicFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> Bool;

#[derive(Clone, Copy)]
struct MethodPair {
    /// Original IMP on `WryWebView` (for non-`"main"` webviews like `page-*`).
    wry: Option<Imp>,
    /// Inherited IMP on `WKWebView` (for `"main"` passthrough drags — skips Wry's `collect_paths`).
    wk: Option<Imp>,
}

#[derive(Clone, Copy)]
struct OriginalImps {
    wants_periodic: MethodPair,
    dragging_entered: MethodPair,
    dragging_updated: MethodPair,
    dragging_exited: MethodPair,
    prepare_for_drag: MethodPair,
    perform_drag: MethodPair,
    conclude_drag: MethodPair,
    dragging_ended: MethodPair,
}

unsafe fn lookup_imp(cls: *const AnyClass, selector: Sel) -> Option<Imp> {
    let m = unsafe { ffi::class_getInstanceMethod(cls, selector) };
    if m.is_null() {
        None
    } else {
        unsafe { ffi::method_getImplementation(m) }
    }
}

unsafe fn replace_hook(
    wry_cls: *mut AnyClass,
    wk_cls: *const AnyClass,
    selector: Sel,
    hook: Imp,
    fallback_encoding: &CStr,
) -> MethodPair {
    let wry_method = unsafe { ffi::class_getInstanceMethod(wry_cls, selector) };
    let wry = if wry_method.is_null() {
        None
    } else {
        unsafe { ffi::method_getImplementation(wry_method) }
    };
    let wk = unsafe { lookup_imp(wk_cls, selector) };
    let encoding: *const c_char = if !wry_method.is_null() {
        let enc = unsafe { ffi::method_getTypeEncoding(wry_method) };
        if enc.is_null() {
            fallback_encoding.as_ptr()
        } else {
            enc
        }
    } else {
        fallback_encoding.as_ptr()
    };
    let _ = unsafe { ffi::class_replaceMethod(wry_cls, selector, hook, encoding) };
    MethodPair { wry, wk }
}

unsafe fn install_hooks(base_cls: *const AnyClass) -> Result<OriginalImps, String> {
    if base_cls.is_null() {
        return Err("missing WryWebView class".into());
    }
    let wk_cls: *const AnyClass = class!(WKWebView);
    if ptr::eq(base_cls, wk_cls) {
        return Err("refusing to hook bare WKWebView class".into());
    }
    let wry_cls = base_cls.cast_mut();
    unsafe {
        Ok(OriginalImps {
            wants_periodic: replace_hook(
                wry_cls,
                wk_cls,
                sel!(wantsPeriodicDraggingUpdates),
                std::mem::transmute::<WantsPeriodicFn, Imp>(hook_wants_periodic_dragging_updates),
                c"B16@0:8",
            ),
            dragging_entered: replace_hook(
                wry_cls,
                wk_cls,
                sel!(draggingEntered:),
                std::mem::transmute::<DragOpFn, Imp>(hook_dragging_entered),
                c"Q24@0:8@16",
            ),
            dragging_updated: replace_hook(
                wry_cls,
                wk_cls,
                sel!(draggingUpdated:),
                std::mem::transmute::<DragOpFn, Imp>(hook_dragging_updated),
                c"Q24@0:8@16",
            ),
            dragging_exited: replace_hook(
                wry_cls,
                wk_cls,
                sel!(draggingExited:),
                std::mem::transmute::<DragVoidFn, Imp>(hook_dragging_exited),
                c"v24@0:8@16",
            ),
            prepare_for_drag: replace_hook(
                wry_cls,
                wk_cls,
                sel!(prepareForDragOperation:),
                std::mem::transmute::<DragBoolFn, Imp>(hook_prepare_for_drag_operation),
                c"B24@0:8@16",
            ),
            perform_drag: replace_hook(
                wry_cls,
                wk_cls,
                sel!(performDragOperation:),
                std::mem::transmute::<DragBoolFn, Imp>(hook_perform_drag_operation),
                c"B24@0:8@16",
            ),
            conclude_drag: replace_hook(
                wry_cls,
                wk_cls,
                sel!(concludeDragOperation:),
                std::mem::transmute::<DragVoidFn, Imp>(hook_conclude_drag_operation),
                c"v24@0:8@16",
            ),
            dragging_ended: replace_hook(
                wry_cls,
                wk_cls,
                sel!(draggingEnded:),
                std::mem::transmute::<DragVoidFn, Imp>(hook_dragging_ended),
                c"v24@0:8@16",
            ),
        })
    }
}

unsafe fn owner_of<'a>(this: *mut AnyObject) -> Option<&'a Owner> {
    if this.is_null() {
        return None;
    }
    let key = (&OWNER_KEY as *const u8).cast::<c_void>();
    let raw = unsafe { ffi::objc_getAssociatedObject(this.cast(), key) };
    if raw.is_null() {
        None
    } else {
        unsafe { raw.cast::<Owner>().as_ref() }
    }
}

unsafe fn call_drag_op(
    imp: Option<Imp>,
    this: *mut AnyObject,
    cmd: Sel,
    info: *mut AnyObject,
) -> usize {
    let Some(imp) = imp else {
        return NS_DRAG_OPERATION_NONE;
    };
    let f: DragOpFn = unsafe { std::mem::transmute(imp) };
    unsafe { f(this, cmd, info) }
}

unsafe fn call_drag_bool(
    imp: Option<Imp>,
    this: *mut AnyObject,
    cmd: Sel,
    info: *mut AnyObject,
) -> Bool {
    let Some(imp) = imp else {
        return Bool::NO;
    };
    let f: DragBoolFn = unsafe { std::mem::transmute(imp) };
    unsafe { f(this, cmd, info) }
}

unsafe fn call_drag_void(imp: Option<Imp>, this: *mut AnyObject, cmd: Sel, info: *mut AnyObject) {
    let Some(imp) = imp else {
        return;
    };
    let f: DragVoidFn = unsafe { std::mem::transmute(imp) };
    unsafe { f(this, cmd, info) }
}

unsafe fn nsstring_to_rust(s: *mut AnyObject) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let utf8: *const c_char = unsafe { msg_send![s, UTF8String] };
    if utf8.is_null() {
        return None;
    }
    Some(
        unsafe { CStr::from_ptr(utf8) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn is_image_filename(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "tif" | "heic" | "heif"
            )
        })
}

fn is_image_uti(uti: &str) -> bool {
    matches!(
        uti,
        "public.png"
            | "public.jpeg"
            | "public.tiff"
            | "NeXT TIFF v4.0 pasteboard type"
            | "public.webp"
            | "com.compuserve.gif"
            | "public.heic"
            | "public.heif"
            | "public.image"
            | "com.microsoft.bmp"
    ) || uti.starts_with("public.camera-raw")
}

fn is_file_url_type(ty: &str) -> bool {
    ty == "public.file-url" || ty == "NSFilenamesPboardType"
}

fn is_file_promise_type(ty: &str) -> bool {
    matches!(
        ty,
        "com.apple.NSFilePromiseItemMetaData"
            | "com.apple.pasteboard.promised-file-content-type"
            | "com.apple.pasteboard.promised-file-url"
            | "Apple files promise pasteboard type"
    )
}

unsafe fn pasteboard_type_strings(pb: *mut AnyObject) -> Vec<String> {
    if pb.is_null() {
        return Vec::new();
    }
    let types: *mut AnyObject = unsafe { msg_send![pb, types] };
    if types.is_null() {
        return Vec::new();
    }
    let count: usize = unsafe { msg_send![types, count] };
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let item: *mut AnyObject = unsafe { msg_send![types, objectAtIndex: idx] };
        if let Some(s) = unsafe { nsstring_to_rust(item) } {
            out.push(s);
        }
    }
    out
}

/// Pure metadata inspection for `draggingEntered:` — NEVER resolves file
/// promises or calls `filePathURL` disk I/O so hovering remains instantaneous.
unsafe fn inspect_drag_enter(drag_info: *mut AnyObject) -> Option<DragEnterInfo> {
    if drag_info.is_null() {
        return None;
    }
    // In-process drags (e.g. selecting text or dragging an `<img>` already inside
    // Husk) belong to WKWebView, not the file-attachment drop zone.
    let source: *mut AnyObject = unsafe { msg_send![drag_info, draggingSource] };
    if !source.is_null() {
        return None;
    }
    let pb: *mut AnyObject = unsafe { msg_send![drag_info, draggingPasteboard] };
    let types = unsafe { pasteboard_type_strings(pb) };
    let has_file_url = types.iter().any(|t| is_file_url_type(t));
    let has_promise = types.iter().any(|t| is_file_promise_type(t));
    let has_image = types.iter().any(|t| is_image_uti(t));
    if !has_file_url && !has_promise && !has_image {
        return None;
    }

    let mut names = Vec::new();
    let mut item_count = 0usize;
    let mut all_promised_images = true;
    let mut saw_promised_type = false;

    let items: *mut AnyObject = unsafe { msg_send![pb, pasteboardItems] };
    if !items.is_null() {
        let count: usize = unsafe { msg_send![items, count] };
        let file_url_key = NSString::from_str("public.file-url");
        let promise_name_key = NSString::from_str("com.apple.pasteboard.promised-file-name");
        let promise_suggested_key =
            NSString::from_str("com.apple.pasteboard.promised-suggested-file-name");
        let promise_uti_key = NSString::from_str("com.apple.pasteboard.promised-file-content-type");

        for idx in 0..count {
            let item: *mut AnyObject = unsafe { msg_send![items, objectAtIndex: idx] };
            if item.is_null() {
                continue;
            }
            if has_file_url {
                let raw_url: *mut AnyObject =
                    unsafe { msg_send![item, stringForType: &*file_url_key] };
                if !raw_url.is_null() {
                    item_count += 1;
                    let nsurl: *mut AnyObject =
                        unsafe { msg_send![class!(NSURL), URLWithString: raw_url] };
                    if !nsurl.is_null() {
                        let path_obj: *mut AnyObject = unsafe { msg_send![nsurl, path] };
                        if let Some(path_str) = unsafe { nsstring_to_rust(path_obj) } {
                            // Skip opaque file-reference URLs (`/.file/id=...`) without
                            // calling blocking `filePathURL`.
                            if !path_str.starts_with("/.file/") {
                                if let Some(name) =
                                    Path::new(&path_str).file_name().and_then(|n| n.to_str())
                                {
                                    if !name.is_empty() {
                                        names.push(name.to_string());
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
            }
            if has_promise {
                let uti_obj: *mut AnyObject =
                    unsafe { msg_send![item, stringForType: &*promise_uti_key] };
                let name_obj: *mut AnyObject = {
                    let primary: *mut AnyObject =
                        unsafe { msg_send![item, stringForType: &*promise_name_key] };
                    if !primary.is_null() {
                        primary
                    } else {
                        unsafe { msg_send![item, stringForType: &*promise_suggested_key] }
                    }
                };
                if !uti_obj.is_null() || !name_obj.is_null() {
                    item_count += 1;
                }
                if let Some(uti) = unsafe { nsstring_to_rust(uti_obj) } {
                    saw_promised_type = true;
                    if !is_image_uti(&uti) {
                        all_promised_images = false;
                    }
                }
                if let Some(name) = unsafe { nsstring_to_rust(name_obj) } {
                    if !name.is_empty() {
                        names.push(name);
                    }
                }
            }
        }
    }

    // Legacy `NSFilenamesPboardType` fallback for names/count when `public.file-url`
    // items were file reference URLs or absent.
    if has_file_url && names.is_empty() {
        let legacy_key = NSString::from_str("NSFilenamesPboardType");
        let plist: *mut AnyObject = unsafe { msg_send![pb, propertyListForType: &*legacy_key] };
        if !plist.is_null() {
            let is_arr: Bool = unsafe { msg_send![plist, isKindOfClass: class!(NSArray)] };
            if is_arr.as_bool() {
                let count: usize = unsafe { msg_send![plist, count] };
                if item_count == 0 {
                    item_count = count;
                }
                for idx in 0..count {
                    let entry: *mut AnyObject = unsafe { msg_send![plist, objectAtIndex: idx] };
                    if let Some(path_str) = unsafe { nsstring_to_rust(entry) } {
                        if let Some(name) =
                            Path::new(&path_str).file_name().and_then(|n| n.to_str())
                        {
                            if !name.is_empty() {
                                names.push(name.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    let count = item_count.max(names.len()).max(1);
    let all_images = if !names.is_empty() {
        names.iter().all(|n| is_image_filename(n))
    } else if saw_promised_type {
        all_promised_images
    } else {
        has_image && !has_file_url
    };

    Some(DragEnterInfo {
        count,
        names,
        all_images,
    })
}

/// Collect concrete local filesystem paths on drop (`performDragOperation:`).
unsafe fn collect_drop_paths(pb: *mut AnyObject) -> Vec<String> {
    if pb.is_null() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    let url_cls: *const AnyClass = class!(NSURL);
    let classes: Retained<AnyObject> =
        unsafe { msg_send![class!(NSArray), arrayWithObject: url_cls] };
    let items: *mut AnyObject = unsafe {
        msg_send![
            pb,
            readObjectsForClasses: &*classes,
            options: ptr::null::<AnyObject>()
        ]
    };
    if !items.is_null() {
        let count: usize = unsafe { msg_send![items, count] };
        for idx in 0..count {
            let obj: *mut AnyObject = unsafe { msg_send![items, objectAtIndex: idx] };
            if obj.is_null() {
                continue;
            }
            let is_file: Bool = unsafe { msg_send![obj, isFileURL] };
            if !is_file.as_bool() {
                continue;
            }
            let resolved: *mut AnyObject = unsafe { msg_send![obj, filePathURL] };
            let target = if resolved.is_null() { obj } else { resolved };
            let path_obj: *mut AnyObject = unsafe { msg_send![target, path] };
            if let Some(path) = unsafe { nsstring_to_rust(path_obj) } {
                if !path.is_empty() && !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    if !paths.is_empty() {
        return paths;
    }

    let legacy_key = NSString::from_str("NSFilenamesPboardType");
    let plist: *mut AnyObject = unsafe { msg_send![pb, propertyListForType: &*legacy_key] };
    if !plist.is_null() {
        let is_arr: Bool = unsafe { msg_send![plist, isKindOfClass: class!(NSArray)] };
        if is_arr.as_bool() {
            let count: usize = unsafe { msg_send![plist, count] };
            for idx in 0..count {
                let entry: *mut AnyObject = unsafe { msg_send![plist, objectAtIndex: idx] };
                if let Some(path) = unsafe { nsstring_to_rust(entry) } {
                    if !path.is_empty() && !paths.contains(&path) {
                        paths.push(path);
                    }
                }
            }
        }
    }
    paths
}

fn ensure_promise_dir() -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("husk-drop-promises-{}", std::process::id()));
    if let Ok(meta) = std::fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err("临时拖拽目录无效".into());
        }
    } else {
        std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建拖拽临时目录：{e}"))?;
    }
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    Ok(dir)
}

/// Start async `NSFilePromiseReceiver` transfers (macOS Screenshot HUD, Photos,
/// Safari, Mail) and return immediately so CoreDrag never blocks or hangs.
unsafe fn start_file_promises(
    pb: *mut AnyObject,
    queue: &AnyObject,
    callbacks: &Arc<Callbacks>,
) -> Result<bool, String> {
    let Some(fpr_cls) = AnyClass::get(c"NSFilePromiseReceiver") else {
        return Ok(false);
    };
    let classes: Retained<AnyObject> =
        unsafe { msg_send![class!(NSArray), arrayWithObject: fpr_cls] };
    let receivers: *mut AnyObject =
        match objc2::exception::catch(std::panic::AssertUnwindSafe(|| unsafe {
            let r: *mut AnyObject = msg_send![
                pb,
                readObjectsForClasses: &*classes,
                options: ptr::null::<AnyObject>()
            ];
            r
        })) {
            Ok(r) => r,
            Err(_) => return Err("无法读取拖入的承诺文件".into()),
        };
    if receivers.is_null() {
        return Ok(false);
    }
    let count: usize = unsafe { msg_send![receivers, count] };
    if count == 0 {
        return Ok(false);
    }

    let dest_dir = ensure_promise_dir()?;
    let dest_str = NSString::from_str(&dest_dir.to_string_lossy());
    let dest_url: *mut AnyObject =
        unsafe { msg_send![class!(NSURL), fileURLWithPath: &*dest_str, isDirectory: Bool::YES] };
    if dest_url.is_null() {
        return Err("无法构建拖拽目标目录 URL".into());
    }
    let empty_opts = NSDictionary::<NSString, NSObject>::new();

    for idx in 0..count {
        let receiver: *mut AnyObject = unsafe { msg_send![receivers, objectAtIndex: idx] };
        if receiver.is_null() {
            continue;
        }
        let cb = Arc::clone(callbacks);
        let reader = RcBlock::new(move |file_url: *mut AnyObject, error: *mut AnyObject| {
            autoreleasepool(|_| unsafe {
                if !error.is_null() {
                    let desc: *mut AnyObject = msg_send![error, localizedDescription];
                    let msg = nsstring_to_rust(desc).unwrap_or_else(|| "接收拖入文件失败".into());
                    (cb.on_error)(msg);
                    return;
                }
                if file_url.is_null() {
                    return;
                }
                let path_obj: *mut AnyObject = msg_send![file_url, path];
                if let Some(path) = nsstring_to_rust(path_obj) {
                    (cb.on_drop_promised_file)(PathBuf::from(path));
                }
            });
        });
        let started = objc2::exception::catch(std::panic::AssertUnwindSafe(|| unsafe {
            let _: () = msg_send![
                receiver,
                receivePromisedFilesAtDestination: dest_url,
                options: &*empty_opts,
                operationQueue: queue,
                reader: &*reader
            ];
        }));
        if started.is_err() {
            return Err("接收拖入文件失败".into());
        }
    }
    Ok(true)
}

/// Extract raw image data from pasteboard (Chrome/Arc/Safari `<img>`, WeChat,
/// Preview, Snipaste/PixPin). Returns `Ok(None)` if no image data is present.
unsafe fn read_raw_pasteboard_image(
    pb: *mut AnyObject,
) -> Result<Option<DroppedImageBytes>, String> {
    if pb.is_null() {
        return Ok(None);
    }
    // Prefer lossless/web-native encodings before TIFF/HEIC conversions.
    const CANDIDATES: &[(&str, &str, bool)] = &[
        ("public.png", "dropped-image.png", false),
        ("public.jpeg", "dropped-image.jpg", false),
        ("public.webp", "dropped-image.webp", false),
        ("com.compuserve.gif", "dropped-image.gif", false),
        ("public.heic", "dropped-image.png", true),
        ("public.heif", "dropped-image.png", true),
        ("public.tiff", "dropped-image.png", true),
        ("NeXT TIFF v4.0 pasteboard type", "dropped-image.png", true),
    ];

    for &(uti, filename, convert_to_png) in CANDIDATES {
        let key = NSString::from_str(uti);
        let data: *mut AnyObject = unsafe { msg_send![pb, dataForType: &*key] };
        if data.is_null() {
            continue;
        }
        let len: usize = unsafe { msg_send![data, length] };
        if len == 0 {
            continue;
        }
        if len > MAX_RAW_PASTEBOARD_BYTES {
            return Err("拖入的图片过大（上限 20 MB）".into());
        }
        let ptr: *const u8 = unsafe { msg_send![data, bytes] };
        if ptr.is_null() {
            continue;
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        return Ok(Some(DroppedImageBytes {
            bytes,
            name: filename.to_string(),
            convert_to_png,
        }));
    }
    Ok(None)
}

/// Convert macOS-native image bytes (TIFF / HEIC / etc.) into PNG using
/// `NSBitmapImageRep` (with `NSImage` fallback). Safe on background threads.
pub fn convert_image_bytes_to_png(raw: &[u8]) -> Result<Vec<u8>, String> {
    if raw.is_empty() {
        return Err("拖入的图片为空".into());
    }
    autoreleasepool(|_| unsafe {
        let ns_data: *mut AnyObject = msg_send![
            class!(NSData),
            dataWithBytes: raw.as_ptr().cast::<c_void>(),
            length: raw.len()
        ];
        if ns_data.is_null() {
            return Err("无法读取图片数据".into());
        }
        let empty_props = NSDictionary::<NSString, NSObject>::new();

        let mut rep: *mut AnyObject =
            msg_send![class!(NSBitmapImageRep), imageRepWithData: ns_data];
        if rep.is_null() {
            let alloc: *mut AnyObject = msg_send![class!(NSImage), alloc];
            let image: *mut AnyObject = msg_send![alloc, initWithData: ns_data];
            if let Some(image) = Retained::from_raw(image) {
                let tiff: *mut AnyObject = msg_send![&*image, TIFFRepresentation];
                if !tiff.is_null() {
                    rep = msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
                }
            }
        }
        if rep.is_null() {
            return Err("不支持的图片格式，无法转换为 PNG".into());
        }
        let png_data: *mut AnyObject = msg_send![
            rep,
            representationUsingType: NS_BITMAP_IMAGE_FILE_TYPE_PNG,
            properties: &*empty_props
        ];
        if png_data.is_null() {
            return Err("图片转换为 PNG 失败".into());
        }
        let len: usize = msg_send![png_data, length];
        let ptr: *const u8 = msg_send![png_data, bytes];
        if len == 0 || ptr.is_null() {
            return Err("转换后的 PNG 图片为空".into());
        }
        Ok(std::slice::from_raw_parts(ptr, len).to_vec())
    })
}

/// Whether a promised file's extension should be transcoded to PNG so all LLM
/// vision providers and browser thumbnails can display it reliably.
pub fn needs_png_conversion(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "tiff" | "tif" | "heic" | "heif"
            )
        })
}

unsafe extern "C-unwind" fn hook_wants_periodic_dragging_updates(
    this: *mut AnyObject,
    cmd: Sel,
) -> Bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if let Some(owner) = owner_of(this) {
            if owner.ivars().active_drag.get() {
                return Bool::NO;
            }
        }
        if let Some(Ok(imps)) = HOOKS.get() {
            if let Some(imp) = imps.wants_periodic.wry {
                let f: WantsPeriodicFn = std::mem::transmute(imp);
                return f(this, cmd);
            }
        }
        Bool::YES
    }))
    .unwrap_or(Bool::YES)
}

unsafe extern "C-unwind" fn hook_dragging_entered(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) -> usize {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(Ok(imps)) = HOOKS.get() else {
            return NS_DRAG_OPERATION_NONE;
        };
        let Some(owner) = owner_of(this) else {
            return call_drag_op(imps.dragging_entered.wry, this, cmd, drag_info);
        };
        owner.ivars().conclude_ours.set(false);
        if let Some(info) = inspect_drag_enter(drag_info) {
            owner.ivars().active_drag.set(true);
            (owner.ivars().callbacks.on_enter)(info);
            return NS_DRAG_OPERATION_COPY;
        }
        owner.ivars().active_drag.set(false);
        call_drag_op(
            imps.dragging_entered.wk.or(imps.dragging_entered.wry),
            this,
            cmd,
            drag_info,
        )
    }))
    .unwrap_or(NS_DRAG_OPERATION_NONE)
}

unsafe extern "C-unwind" fn hook_dragging_updated(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) -> usize {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(Ok(imps)) = HOOKS.get() else {
            return NS_DRAG_OPERATION_NONE;
        };
        let Some(owner) = owner_of(this) else {
            return call_drag_op(imps.dragging_updated.wry, this, cmd, drag_info);
        };
        if owner.ivars().active_drag.get() {
            // O(1) hot path: zero pasteboard I/O, zero event-loop wakeups, zero JS eval.
            return NS_DRAG_OPERATION_COPY;
        }
        call_drag_op(
            imps.dragging_updated.wk.or(imps.dragging_updated.wry),
            this,
            cmd,
            drag_info,
        )
    }))
    .unwrap_or(NS_DRAG_OPERATION_NONE)
}

unsafe extern "C-unwind" fn hook_dragging_exited(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(Ok(imps)) = HOOKS.get() else {
            return;
        };
        let Some(owner) = owner_of(this) else {
            call_drag_void(imps.dragging_exited.wry, this, cmd, drag_info);
            return;
        };
        if owner.ivars().active_drag.replace(false) {
            (owner.ivars().callbacks.on_leave)();
            return;
        }
        call_drag_void(
            imps.dragging_exited.wk.or(imps.dragging_exited.wry),
            this,
            cmd,
            drag_info,
        );
    }));
}

unsafe extern "C-unwind" fn hook_prepare_for_drag_operation(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) -> Bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(Ok(imps)) = HOOKS.get() else {
            return Bool::NO;
        };
        let Some(owner) = owner_of(this) else {
            return call_drag_bool(imps.prepare_for_drag.wry, this, cmd, drag_info);
        };
        if owner.ivars().active_drag.get() {
            // Never delegate to WKWebView::prepareForDragOperation: on a drag
            // that WKWebView never entered.
            return Bool::YES;
        }
        call_drag_bool(
            imps.prepare_for_drag.wk.or(imps.prepare_for_drag.wry),
            this,
            cmd,
            drag_info,
        )
    }))
    .unwrap_or(Bool::NO)
}

unsafe extern "C-unwind" fn hook_perform_drag_operation(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) -> Bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(Ok(imps)) = HOOKS.get() else {
            return Bool::NO;
        };
        let Some(owner) = owner_of(this) else {
            return call_drag_bool(imps.perform_drag.wry, this, cmd, drag_info);
        };
        if !owner.ivars().active_drag.replace(false) {
            return call_drag_bool(
                imps.perform_drag.wk.or(imps.perform_drag.wry),
                this,
                cmd,
                drag_info,
            );
        }
        owner.ivars().conclude_ours.set(true);
        let callbacks = &owner.ivars().callbacks;
        (callbacks.on_leave)();

        if drag_info.is_null() {
            return Bool::NO;
        }
        let pb: *mut AnyObject = msg_send![drag_info, draggingPasteboard];

        // 1. Concrete local file URLs (Finder / Desktop / local file drags).
        let paths =
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| collect_drop_paths(pb)))
                .unwrap_or_default();
        if !paths.is_empty() {
            (callbacks.on_drop_paths)(paths);
            return Bool::YES;
        }

        // 2. Async file promises (macOS Screenshot HUD, Photos, Safari, Mail).
        let promise_err = match start_file_promises(pb, &owner.ivars().promise_queue, callbacks) {
            Ok(true) => return Bool::YES,
            Ok(false) => None,
            Err(err) => Some(err),
        };

        // 3. Raw image pasteboard data (Chrome/Arc/Safari `<img>`, WeChat, Preview),
        //    also serving as fallback if a file promise cannot be fulfilled.
        let raw_result = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
            read_raw_pasteboard_image(pb)
        }))
        .unwrap_or_else(|_| Err("无法读取拖入的图片数据".into()));
        match raw_result {
            Ok(Some(img)) => {
                (callbacks.on_drop_bytes)(img);
                return Bool::YES;
            }
            Ok(None) => {}
            Err(err) => {
                (callbacks.on_error)(err);
                return Bool::YES;
            }
        }

        if let Some(err) = promise_err {
            (callbacks.on_error)(err);
            return Bool::YES;
        }

        Bool::NO
    }))
    .unwrap_or(Bool::NO)
}

unsafe extern "C-unwind" fn hook_conclude_drag_operation(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(Ok(imps)) = HOOKS.get() else {
            return;
        };
        let Some(owner) = owner_of(this) else {
            call_drag_void(imps.conclude_drag.wry, this, cmd, drag_info);
            return;
        };
        if owner.ivars().conclude_ours.replace(false) {
            return;
        }
        call_drag_void(
            imps.conclude_drag.wk.or(imps.conclude_drag.wry),
            this,
            cmd,
            drag_info,
        );
    }));
}

unsafe extern "C-unwind" fn hook_dragging_ended(
    this: *mut AnyObject,
    cmd: Sel,
    drag_info: *mut AnyObject,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let Some(owner) = owner_of(this) else {
            if let Some(Ok(imps)) = HOOKS.get() {
                call_drag_void(imps.dragging_ended.wry, this, cmd, drag_info);
            }
            return;
        };
        if owner.ivars().active_drag.replace(false) {
            (owner.ivars().callbacks.on_leave)();
        }
        owner.ivars().conclude_ours.set(false);
    }));
}

unsafe fn register_dragged_types(webview: &AnyObject) {
    unsafe {
        let existing: *mut AnyObject = msg_send![webview, registeredDraggedTypes];
        let merged: Retained<AnyObject> = if existing.is_null() {
            msg_send![class!(NSMutableArray), array]
        } else {
            msg_send![class!(NSMutableArray), arrayWithArray: existing]
        };
        if let Some(fpr_cls) = AnyClass::get(c"NSFilePromiseReceiver") {
            let fpr_types: *mut AnyObject = msg_send![fpr_cls, readableDraggedTypes];
            if !fpr_types.is_null() {
                let _: () = msg_send![&*merged, addObjectsFromArray: fpr_types];
            }
        }
        for ty in [
            "public.file-url",
            "NSFilenamesPboardType",
            "public.png",
            "public.jpeg",
            "public.tiff",
            "NeXT TIFF v4.0 pasteboard type",
            "public.webp",
            "com.compuserve.gif",
            "public.heic",
            "public.heif",
            "public.image",
            "Apple files promise pasteboard type",
        ] {
            let s = NSString::from_str(ty);
            let contains: Bool = msg_send![&*merged, containsObject: &*s];
            if !contains.as_bool() {
                let _: () = msg_send![&*merged, addObject: &*s];
            }
        }
        let _: () = msg_send![webview, registerForDraggedTypes: &*merged];
    }
}

/// Attach the native drag-and-drop handler to a live `WryWebView` on the main
/// thread. Idempotent per webview instance.
pub unsafe fn install(webview: *mut AnyObject, callbacks: Callbacks) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("macos drag-drop requires the main thread")?;
    let wv = unsafe { webview.as_ref() }.ok_or("missing WryWebView")?;
    let key = (&OWNER_KEY as *const u8).cast::<c_void>();
    unsafe {
        if !ffi::objc_getAssociatedObject(webview.cast(), key).is_null() {
            return Ok(());
        }
        // `-class` returns the true `WryWebView` class even when KVO has
        // dynamically subclassed this instance (`NSKVONotifying_WryWebView...`).
        let base_cls: *const AnyClass = msg_send![wv, class];
        let hooks = HOOKS.get_or_init(|| install_hooks(base_cls));
        if let Err(err) = hooks {
            return Err(err.clone());
        }

        let promise_queue: Retained<AnyObject> = msg_send![class!(NSOperationQueue), new];
        let _: () = msg_send![&*promise_queue, setMaxConcurrentOperationCount: 2isize];

        let owner = Owner::alloc(mtm).set_ivars(OwnerState {
            active_drag: Cell::new(false),
            conclude_ours: Cell::new(false),
            promise_queue,
            callbacks: Arc::new(callbacks),
        });
        let owner: Retained<Owner> = msg_send![super(owner), init];
        ffi::objc_setAssociatedObject(
            webview.cast(),
            key,
            Retained::as_ptr(&owner).cast_mut().cast(),
            ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
        register_dragged_types(wv);
    }
    Ok(())
}
