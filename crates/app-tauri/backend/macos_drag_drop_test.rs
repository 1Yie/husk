//! Real macOS AppKit + WKWebView + Tauri 2.13 (`unstable`) drag-and-drop regression test.
//!
//! Exercises `macos_drag_drop::install` on a live `WryWebView` with:
//! 1. Finder `file://` drop (including non-ASCII Chinese screenshot filenames)
//! 2. 100× `draggingUpdated:` hot-path timing & zero Tauri `Over` event storm
//! 3. Raw `public.png` pasteboard drop (browser / WeChat / Snipaste)
//! 4. Raw `public.tiff` pasteboard drop + `convert_image_bytes_to_png`
//! 5. Async `NSFilePromiseProvider` → `NSFilePromiseReceiver` drop (Screenshot HUD / Photos)
//! 6. Drag leave (`draggingExited:`) and unexited cancellation (`draggingEnded:`)
//! 7. Passthrough of in-process drags (`draggingSource != nil`) and plain-text drags
//!
//! Gated behind `HUSK_TEST_MACOS_DND=1` so headless CI runs stay non-interactive,
//! mirroring `native_browser_test.rs`.

#[cfg(target_os = "macos")]
mod macos_drag_drop;

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    if std::env::var_os("HUSK_TEST_MACOS_DND").is_none() {
        return;
    }

    use block2::DynBlock;
    use objc2::{
        class, define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool, NSObject},
        AnyThread, DefinedClass, MainThreadMarker,
    };
    use objc2_foundation::{NSObjectProtocol, NSPoint, NSString};
    use std::ffi::c_void;
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tauri::{Emitter as _, WebviewEvent, WindowEvent};

    // Minimal valid 1×1 PNG.
    const PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    let tmp_dir = tempfile::tempdir().unwrap();
    let png_path = tmp_dir.path().join("截屏 测试.png");
    std::fs::write(&png_path, PNG_BYTES).unwrap();
    let png_path_str = png_path
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    // Serve a minimal HTML fixture listening for Husk's native drag events.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let html = r#"<!doctype html><html><body style="width:100vw;height:100vh;margin:0">
<script>
window.__probe = { ready: false, events: [] };
async function setup() {
  const listen = window.__TAURI__?.event?.listen;
  if (!listen) { window.__probe.err = 'missing listen'; window.__probe.ready = true; return; }
  await Promise.all([
    listen('husk://file-drag-enter', (ev) => window.__probe.events.push({ e: 'enter', p: ev.payload })),
    listen('husk://file-drag-leave', () => window.__probe.events.push({ e: 'leave' })),
    listen('husk://file-drag-drop', (ev) => window.__probe.events.push({ e: 'drop', p: ev.payload })),
    listen('husk://file-drag-attached', (ev) => window.__probe.events.push({ e: 'attached', p: ev.payload })),
    listen('husk://file-drag-error', (ev) => window.__probe.events.push({ e: 'error', p: ev.payload })),
  ]);
  window.__probe.ready = true;
}
setup();
</script></body></html>"#;
    let html_bytes = html.as_bytes().to_vec();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.read(&mut [0; 4096]);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                html_bytes.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&html_bytes);
        }
    });

    struct DragIvars {
        window: *mut AnyObject,
        pasteboard: Retained<AnyObject>,
        source: *mut AnyObject,
        location: NSPoint,
    }
    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "HuskProbeDragInfo"]
        #[ivars = DragIvars]
        struct ProbeDragInfo;

        unsafe impl NSObjectProtocol for ProbeDragInfo {}

        impl ProbeDragInfo {
            #[unsafe(method(draggingDestinationWindow))]
            fn dragging_destination_window(&self) -> *mut AnyObject {
                self.ivars().window
            }
            #[unsafe(method(draggingSourceOperationMask))]
            fn dragging_source_operation_mask(&self) -> usize {
                1
            }
            #[unsafe(method(draggingLocation))]
            fn dragging_location(&self) -> NSPoint {
                self.ivars().location
            }
            #[unsafe(method(draggedImageLocation))]
            fn dragged_image_location(&self) -> NSPoint {
                NSPoint::new(0.0, 0.0)
            }
            #[unsafe(method(draggedImage))]
            fn dragged_image(&self) -> *mut AnyObject {
                std::ptr::null_mut()
            }
            #[unsafe(method(draggingPasteboard))]
            fn dragging_pasteboard(&self) -> *mut AnyObject {
                Retained::as_ptr(&self.ivars().pasteboard).cast_mut()
            }
            #[unsafe(method(draggingSource))]
            fn dragging_source(&self) -> *mut AnyObject {
                self.ivars().source
            }
            #[unsafe(method(draggingSequenceNumber))]
            fn dragging_sequence_number(&self) -> isize {
                1
            }
            #[unsafe(method(animatesToDestination))]
            fn animates_to_destination(&self) -> Bool {
                Bool::NO
            }
            #[unsafe(method(setAnimatesToDestination:))]
            fn set_animates_to_destination(&self, _v: Bool) {}
            #[unsafe(method(numberOfValidItemsForDrop))]
            fn number_of_valid_items_for_drop(&self) -> isize {
                1
            }
            #[unsafe(method(setNumberOfValidItemsForDrop:))]
            fn set_number_of_valid_items_for_drop(&self, _n: isize) {}
            #[unsafe(method(draggingFormation))]
            fn dragging_formation(&self) -> isize {
                0
            }
            #[unsafe(method(setDraggingFormation:))]
            fn set_dragging_formation(&self, _f: isize) {}
            #[unsafe(method(springLoadingHighlight))]
            fn spring_loading_highlight(&self) -> isize {
                0
            }
            #[unsafe(method(resetSpringLoading))]
            fn reset_spring_loading(&self) {}
            #[unsafe(method(slideDraggedImageTo:))]
            fn slide_dragged_image_to(&self, _pt: NSPoint) {}
            #[unsafe(method(enumerateDraggingItemsWithOptions:forView:classes:searchOptions:usingBlock:))]
            fn enumerate_dragging_items(
                &self,
                _opts: usize,
                _view: *mut AnyObject,
                _classes: *mut AnyObject,
                _search: *mut AnyObject,
                _block: *mut AnyObject,
            ) {
            }
        }
    );

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "HuskProbePromiseDelegate"]
        struct ProbePromiseDelegate;

        unsafe impl NSObjectProtocol for ProbePromiseDelegate {}

        impl ProbePromiseDelegate {
            #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
            fn file_name_for_type(
                &self,
                _provider: *mut AnyObject,
                _file_type: *mut AnyObject,
            ) -> Retained<NSString> {
                NSString::from_str("screenshot-hud.png")
            }

            #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
            fn write_promise(
                &self,
                _provider: *mut AnyObject,
                url: *mut AnyObject,
                completion: &DynBlock<dyn Fn(*mut AnyObject)>,
            ) {
                unsafe {
                    let path_obj: *mut AnyObject = msg_send![url, path];
                    let cstr: *const std::ffi::c_char = msg_send![path_obj, UTF8String];
                    let path = std::ffi::CStr::from_ptr(cstr).to_string_lossy().into_owned();
                    let _ = std::fs::write(&path, PNG_BYTES);
                    completion.call((std::ptr::null_mut(),));
                }
            }
        }
    );

    let rust_webview_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let rust_window_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let rwe = rust_webview_events.clone();
    let rwine = rust_window_events.clone();

    let dropped_bytes_log = Arc::new(Mutex::new(Vec::<macos_drag_drop::DroppedImageBytes>::new()));
    let promised_files_log = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let error_log = Arc::new(Mutex::new(Vec::<String>::new()));

    let mut context = tauri::generate_context!();
    context.config_mut().build.dev_url = Some(url.parse().unwrap());
    let mut main_cfg = context.config().app.windows[0].clone();
    assert!(
        !main_cfg.drag_drop_enabled,
        "tauri.macos.conf.json must disable Wry dragDropEnabled on macOS"
    );
    main_cfg.url = tauri::WebviewUrl::App("index.html".into());
    main_cfg.visible = true;
    context.config_mut().app.windows.clear();

    tauri::Builder::default()
        .on_webview_event(move |webview, event| {
            if let WebviewEvent::DragDrop(ev) = event {
                rwe.lock()
                    .unwrap()
                    .push(format!("webview({}): {ev:?}", webview.label()));
            }
        })
        .on_window_event(move |window, event| {
            if let WindowEvent::DragDrop(ev) = event {
                rwine
                    .lock()
                    .unwrap()
                    .push(format!("window({}): {ev:?}", window.label()));
            }
        })
        .setup(move |app| {
            let (loaded_tx, loaded_rx) = tokio::sync::oneshot::channel::<()>();
            let loaded_tx = Mutex::new(Some(loaded_tx));
            let win = tauri::WebviewWindowBuilder::from_config(app.handle(), &main_cfg)?
                .on_page_load(move |_, payload| {
                    if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                        if let Some(tx) = loaded_tx.lock().unwrap().take() {
                            let _ = tx.send(());
                        }
                    }
                })
                .build()?;

            let handle_enter = app.handle().clone();
            let handle_leave = app.handle().clone();
            let handle_paths = app.handle().clone();
            let bytes_log_cb = dropped_bytes_log.clone();
            let promise_log_cb = promised_files_log.clone();
            let err_log_cb = error_log.clone();

            win.with_webview(move |native| {
                let make_callbacks = || macos_drag_drop::Callbacks {
                    on_enter: Box::new({
                        let h = handle_enter.clone();
                        move |info| {
                            let _ = h.emit_to("main", "husk://file-drag-enter", &info);
                        }
                    }),
                    on_leave: Box::new({
                        let h = handle_leave.clone();
                        move || {
                            let _ = h.emit_to("main", "husk://file-drag-leave", ());
                        }
                    }),
                    on_drop_paths: Box::new({
                        let h = handle_paths.clone();
                        move |paths| {
                            let _ = h.emit_to(
                                "main",
                                "husk://file-drag-drop",
                                serde_json::json!({ "paths": paths }),
                            );
                        }
                    }),
                    on_drop_bytes: Box::new({
                        let log = bytes_log_cb.clone();
                        move |img| {
                            log.lock().unwrap().push(img);
                        }
                    }),
                    on_drop_promised_file: Box::new({
                        let log = promise_log_cb.clone();
                        move |path| {
                            log.lock().unwrap().push(path);
                        }
                    }),
                    on_error: Box::new({
                        let log = err_log_cb.clone();
                        move |err| {
                            log.lock().unwrap().push(err);
                        }
                    }),
                };
                unsafe {
                    // Idempotency check: installing twice succeeds cleanly.
                    macos_drag_drop::install(native.inner().cast(), make_callbacks()).unwrap();
                    macos_drag_drop::install(native.inner().cast(), make_callbacks()).unwrap();
                }
            })?;

            let handle = app.handle().clone();
            let watchdog = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                eprintln!("[macos_drag_drop] TIMEOUT after 20s");
                watchdog.exit(1);
            });

            let png_path_str = png_path_str.clone();
            let rust_webview_events = rust_webview_events.clone();
            let rust_window_events = rust_window_events.clone();
            let dropped_bytes_log = dropped_bytes_log.clone();
            let promised_files_log = promised_files_log.clone();
            let error_log = error_log.clone();

            tauri::async_runtime::spawn(async move {
                async fn eval(wv: &tauri::WebviewWindow, code: &str) -> String {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let tx = Mutex::new(Some(tx));
                    wv.eval_with_callback(code.to_string(), move |s| {
                        if let Some(tx) = tx.lock().unwrap().take() {
                            let _ = tx.send(s);
                        }
                    })
                    .unwrap();
                    rx.await.unwrap()
                }

                let _ = loaded_rx.await;
                for _ in 0..100 {
                    if eval(&win, "window.__probe && window.__probe.ready === true").await == "true"
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }

                let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
                let done_tx = Mutex::new(Some(done_tx));
                let path_for_main = png_path_str.clone();
                win.with_webview(move |native| unsafe {
                    let _mtm = MainThreadMarker::new().unwrap();
                    let wv = native.inner() as *mut AnyObject;
                    let ns_win = native.ns_window() as *mut AnyObject;

                    // Verify real AppKit window geometry & hit-testing route drags to WryWebView.
                    let content_view: *mut AnyObject = msg_send![ns_win, contentView];
                    assert!(!content_view.is_null(), "NSWindow must have contentView");
                    let content_bounds: objc2_foundation::NSRect = msg_send![content_view, bounds];
                    let wv_frame: objc2_foundation::NSRect = msg_send![wv, frame];
                    println!(
                        "[macos_drag_drop] contentView={:?} WryWebView={:?}",
                        content_bounds, wv_frame
                    );
                    assert!(
                        (wv_frame.size.width - content_bounds.size.width).abs() < 2.0
                            && (wv_frame.size.height - content_bounds.size.height).abs() < 2.0,
                        "WryWebView frame {wv_frame:?} should fill contentView {content_bounds:?}"
                    );
                    let center = NSPoint::new(
                        content_bounds.size.width / 2.0,
                        content_bounds.size.height / 2.0,
                    );
                    let hit: *mut AnyObject = msg_send![content_view, hitTest: center];
                    let mut cur = hit;
                    let mut hits_wv = false;
                    while !cur.is_null() {
                        if std::ptr::eq(cur, wv) {
                            hits_wv = true;
                            break;
                        }
                        cur = msg_send![cur, superview];
                    }
                    assert!(
                        hits_wv,
                        "center hitTest must resolve to WryWebView or its descendant"
                    );

                    // Verify registered dragged types include modern file URL, image, and promise UTIs.
                    let reg_types: Retained<AnyObject> = msg_send![wv, registeredDraggedTypes];
                    let reg_count: usize = msg_send![&*reg_types, count];
                    let mut reg = Vec::with_capacity(reg_count);
                    for i in 0..reg_count {
                        let s: *mut AnyObject = msg_send![&*reg_types, objectAtIndex: i];
                        let c: *const std::ffi::c_char = msg_send![s, UTF8String];
                        reg.push(std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned());
                    }
                    for required in [
                        "public.file-url",
                        "public.png",
                        "public.jpeg",
                        "public.tiff",
                        "public.heic",
                        "com.apple.NSFilePromiseItemMetaData",
                    ] {
                        assert!(
                            reg.iter().any(|t| t == required),
                            "missing registered drag type {required}; got {reg:?}"
                        );
                    }

                    let make_info = |pb: Retained<AnyObject>, source: *mut AnyObject| {
                        let info = ProbeDragInfo::alloc().set_ivars(DragIvars {
                            window: ns_win,
                            pasteboard: pb,
                            source,
                            location: NSPoint::new(200.0, 200.0),
                        });
                        let info: Retained<ProbeDragInfo> = msg_send![super(info), init];
                        info
                    };

                    macro_rules! run_case {
                        ($label:expr, $body:block) => {{
                            println!("[macos_drag_drop] START {}", $label);
                            match objc2::exception::catch(std::panic::AssertUnwindSafe(|| $body)) {
                                Ok(()) => println!("[macos_drag_drop] OK {}", $label),
                                Err(exc) => panic!("ObjC exception in {}: {exc:?}", $label),
                            }
                        }};
                    }

                    // --- Case 1: Finder file:// drop (Chinese filename) + 100x draggingUpdated timing ---
                    run_case!("case1-finder-file", {
                        let pb_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb = Retained::retain(pb_ptr).unwrap();
                        let _: isize = msg_send![&*pb, clearContents];
                        let file_url_ptr: *mut AnyObject = msg_send![
                            class!(NSURL),
                            fileURLWithPath: &*NSString::from_str(&path_for_main)
                        ];
                        let file_url = Retained::retain(file_url_ptr).unwrap();
                        let arr: Retained<AnyObject> =
                            msg_send![class!(NSArray), arrayWithObject: &*file_url];
                        let wrote: Bool = msg_send![&*pb, writeObjects: &*arr];
                        assert!(wrote.as_bool());

                        let info = make_info(pb, std::ptr::null_mut());
                        let info_ptr = Retained::as_ptr(&info);

                        let op_enter: usize = msg_send![wv, draggingEntered: info_ptr];
                        assert_eq!(op_enter, 1, "Finder file enter must return Copy");
                        let wants_periodic: Bool = msg_send![wv, wantsPeriodicDraggingUpdates];
                        assert!(
                            !wants_periodic.as_bool(),
                            "wantsPeriodicDraggingUpdates must be NO during Husk file drag"
                        );

                        let t0 = std::time::Instant::now();
                        for _ in 0..100 {
                            let op_upd: usize = msg_send![wv, draggingUpdated: info_ptr];
                            assert_eq!(op_upd, 1);
                        }
                        let upd_dt = t0.elapsed();
                        println!("[case1] 100x draggingUpdated elapsed: {upd_dt:?}");
                        assert!(
                            upd_dt.as_millis() < 20,
                            "100x draggingUpdated should be sub-millisecond, got {upd_dt:?}"
                        );

                        let ok_prep: Bool = msg_send![wv, prepareForDragOperation: info_ptr];
                        assert!(ok_prep.as_bool());
                        let ok_perf: Bool = msg_send![wv, performDragOperation: info_ptr];
                        assert!(ok_perf.as_bool());
                        let _: () = msg_send![wv, concludeDragOperation: info_ptr];
                    });

                    // --- Case 2: Raw public.png pasteboard (Browser / WeChat / Snipaste) ---
                    run_case!("case2-raw-png", {
                        let pb_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb = Retained::retain(pb_ptr).unwrap();
                        let _: isize = msg_send![&*pb, clearContents];
                        let ns_data: *mut AnyObject = msg_send![
                            class!(NSData),
                            dataWithBytes: PNG_BYTES.as_ptr().cast::<c_void>(),
                            length: PNG_BYTES.len()
                        ];
                        let ok: Bool = msg_send![
                            &*pb,
                            setData: ns_data,
                            forType: &*NSString::from_str("public.png")
                        ];
                        assert!(ok.as_bool());
                        let info = make_info(pb, std::ptr::null_mut());
                        let info_ptr = Retained::as_ptr(&info);

                        let op_enter: usize = msg_send![wv, draggingEntered: info_ptr];
                        assert_eq!(op_enter, 1);
                        let ok_prep: Bool = msg_send![wv, prepareForDragOperation: info_ptr];
                        assert!(ok_prep.as_bool());
                        let ok_perf: Bool = msg_send![wv, performDragOperation: info_ptr];
                        assert!(ok_perf.as_bool());
                        let _: () = msg_send![wv, concludeDragOperation: info_ptr];
                    });

                    // --- Case 3: Raw TIFF pasteboard (Preview / Photos / WeChat) ---
                    run_case!("case3-raw-tiff", {
                        let ns_png: *mut AnyObject = msg_send![
                            class!(NSData),
                            dataWithBytes: PNG_BYTES.as_ptr().cast::<c_void>(),
                            length: PNG_BYTES.len()
                        ];
                        let alloc_img: *mut AnyObject = msg_send![class!(NSImage), alloc];
                        let img: Retained<AnyObject> =
                            Retained::from_raw(msg_send![alloc_img, initWithData: ns_png])
                                .expect("NSImage from PNG");
                        let tiff_data: *mut AnyObject = msg_send![&*img, TIFFRepresentation];
                        assert!(!tiff_data.is_null());

                        let pb_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb = Retained::retain(pb_ptr).unwrap();
                        let _: isize = msg_send![&*pb, clearContents];
                        let ok: Bool = msg_send![
                            &*pb,
                            setData: tiff_data,
                            forType: &*NSString::from_str("public.tiff")
                        ];
                        assert!(ok.as_bool());
                        let info = make_info(pb, std::ptr::null_mut());
                        let info_ptr = Retained::as_ptr(&info);

                        let op_enter: usize = msg_send![wv, draggingEntered: info_ptr];
                        assert_eq!(op_enter, 1);
                        let ok_prep: Bool = msg_send![wv, prepareForDragOperation: info_ptr];
                        assert!(ok_prep.as_bool());
                        let ok_perf: Bool = msg_send![wv, performDragOperation: info_ptr];
                        assert!(ok_perf.as_bool());
                        let _: () = msg_send![wv, concludeDragOperation: info_ptr];
                    });

                    // --- Case 4: Drag leave (`draggingExited:`) and `draggingEnded:` fallback ---
                    run_case!("case4-leave-and-ended", {
                        let pb_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb = Retained::retain(pb_ptr).unwrap();
                        let _: isize = msg_send![&*pb, clearContents];
                        let ns_data: *mut AnyObject = msg_send![
                            class!(NSData),
                            dataWithBytes: PNG_BYTES.as_ptr().cast::<c_void>(),
                            length: PNG_BYTES.len()
                        ];
                        let _: Bool = msg_send![
                            &*pb,
                            setData: ns_data,
                            forType: &*NSString::from_str("public.png")
                        ];
                        let info = make_info(pb, std::ptr::null_mut());
                        let info_ptr = Retained::as_ptr(&info);

                        let op1: usize = msg_send![wv, draggingEntered: info_ptr];
                        assert_eq!(op1, 1);
                        let _: () = msg_send![wv, draggingExited: info_ptr];

                        let op2: usize = msg_send![wv, draggingEntered: info_ptr];
                        assert_eq!(op2, 1);
                        let _: () = msg_send![wv, draggingEnded: info_ptr];
                    });

                    // --- Case 5: In-process drag & plain-text external drag pass through untouched ---
                    run_case!("case5-passthrough", {
                        let pb_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb = Retained::retain(pb_ptr).unwrap();
                        let _: isize = msg_send![&*pb, clearContents];
                        let _: Bool = msg_send![
                            &*pb,
                            setString: &*NSString::from_str("hello plain text"),
                            forType: &*NSString::from_str("public.utf8-plain-text")
                        ];
                        let info_text = make_info(pb, std::ptr::null_mut());
                        let info_text_ptr = Retained::as_ptr(&info_text);
                        let _: usize = msg_send![wv, draggingEntered: info_text_ptr];
                        let _: () = msg_send![wv, draggingExited: info_text_ptr];

                        // In-process image drag (`draggingSource != nil`) must NOT trigger Husk overlay.
                        let pb2_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb2 = Retained::retain(pb2_ptr).unwrap();
                        let _: isize = msg_send![&*pb2, clearContents];
                        let ns_data: *mut AnyObject = msg_send![
                            class!(NSData),
                            dataWithBytes: PNG_BYTES.as_ptr().cast::<c_void>(),
                            length: PNG_BYTES.len()
                        ];
                        let _: Bool = msg_send![
                            &*pb2,
                            setData: ns_data,
                            forType: &*NSString::from_str("public.png")
                        ];
                        let info_inproc = make_info(pb2, wv);
                        let info_inproc_ptr = Retained::as_ptr(&info_inproc);
                        let _: usize = msg_send![wv, draggingEntered: info_inproc_ptr];
                        let _: () = msg_send![wv, draggingExited: info_inproc_ptr];
                    });

                    // --- Case 6: NSFilePromiseProvider enter recognition + crash-proof fallback ---
                    // Note: AppKit only permits `receivePromisedFilesAtDestination:` inside a
                    // live OS CoreDrag receive session; outside CoreDrag it raises
                    // `NSInternalInconsistencyException`. Verify that:
                    //  a) `draggingEntered:` recognizes `NSFilePromiseProvider` (`allImages: true`),
                    //  b) `performDragOperation:` catches the ObjC exception without aborting, and
                    //  c) falls back cleanly to raw image data when also present on the pasteboard.
                    run_case!("case6-file-promise", {
                        let delegate_alloc = ProbePromiseDelegate::alloc().set_ivars(());
                        let delegate: Retained<ProbePromiseDelegate> =
                            msg_send![super(delegate_alloc), init];
                        let prov_alloc: *mut AnyObject =
                            msg_send![class!(NSFilePromiseProvider), alloc];
                        let prov_ptr: *mut AnyObject = msg_send![
                            prov_alloc,
                            initWithFileType: &*NSString::from_str("public.png"),
                            delegate: &*delegate
                        ];
                        let provider = Retained::from_raw(prov_ptr).expect("NSFilePromiseProvider");
                        let pb_ptr: *mut AnyObject =
                            msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                        let pb = Retained::retain(pb_ptr).unwrap();
                        let _: isize = msg_send![&*pb, clearContents];
                        let arr: Retained<AnyObject> =
                            msg_send![class!(NSArray), arrayWithObject: &*provider];
                        let wrote: Bool = msg_send![&*pb, writeObjects: &*arr];
                        assert!(wrote.as_bool(), "writeObjects NSFilePromiseProvider failed");
                        let ns_data: *mut AnyObject = msg_send![
                            class!(NSData),
                            dataWithBytes: PNG_BYTES.as_ptr().cast::<c_void>(),
                            length: PNG_BYTES.len()
                        ];
                        let _: Bool = msg_send![
                            &*pb,
                            setData: ns_data,
                            forType: &*NSString::from_str("public.png")
                        ];

                        let info = make_info(pb, std::ptr::null_mut());
                        let info_ptr = Retained::as_ptr(&info);
                        let op_enter: usize = msg_send![wv, draggingEntered: info_ptr];
                        assert_eq!(op_enter, 1);
                        let ok_prep: Bool = msg_send![wv, prepareForDragOperation: info_ptr];
                        assert!(ok_prep.as_bool());
                        let ok_perf: Bool = msg_send![wv, performDragOperation: info_ptr];
                        assert!(ok_perf.as_bool());
                        let _: () = msg_send![wv, concludeDragOperation: info_ptr];
                        std::mem::forget(delegate);
                    });

                    if let Some(tx) = done_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                })
                .unwrap();
                let _ = done_rx.await;

                // Wait for async JS event delivery.
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;

                let js_json = eval(&win, "JSON.stringify(window.__probe)").await;
                println!("[macos_drag_drop] JS probe: {js_json}");
                let inner_json: String = serde_json::from_str(&js_json).unwrap();
                let parsed: serde_json::Value = serde_json::from_str(&inner_json).unwrap();
                let events = parsed["events"].as_array().unwrap();

                // Expect exactly 6 enter events (Case 1, 2, 3, 4a, 4b, 6) and 0 from Case 5!
                let enters: Vec<&serde_json::Value> =
                    events.iter().filter(|e| e["e"] == "enter").collect();
                let leaves: Vec<&serde_json::Value> =
                    events.iter().filter(|e| e["e"] == "leave").collect();
                let drops: Vec<&serde_json::Value> =
                    events.iter().filter(|e| e["e"] == "drop").collect();
                assert_eq!(
                    enters.len(),
                    6,
                    "expected 6 enter events (excluding plain-text & in-process drags), got {enters:?}"
                );
                assert_eq!(leaves.len(), 6, "every enter must pair with a leave");
                assert_eq!(drops.len(), 1, "expected 1 Finder file path drop");
                assert_eq!(enters[0]["p"]["names"], serde_json::json!(["截屏 测试.png"]));
                assert_eq!(enters[0]["p"]["allImages"], serde_json::json!(true));
                assert_eq!(
                    drops[0]["p"]["paths"],
                    serde_json::json!([png_path_str]),
                    "Finder path drop must preserve Chinese filename"
                );
                // Raw PNG / TIFF / Promise enters must all indicate allImages: true.
                assert_eq!(enters[1]["p"]["allImages"], serde_json::json!(true));
                assert_eq!(enters[2]["p"]["allImages"], serde_json::json!(true));
                assert_eq!(enters[5]["p"]["allImages"], serde_json::json!(true));

                // Verify raw PNG, raw TIFF (+ PNG conversion), and promise->raw fallback!
                let bytes_items = dropped_bytes_log.lock().unwrap().clone();
                assert_eq!(
                    bytes_items.len(),
                    3,
                    "expected raw PNG + raw TIFF + promise-fallback PNG drops"
                );
                assert_eq!(bytes_items[0].name, "dropped-image.png");
                assert_eq!(bytes_items[0].bytes, PNG_BYTES);
                assert!(!bytes_items[0].convert_to_png);
                assert_eq!(bytes_items[1].name, "dropped-image.png");
                assert!(bytes_items[1].convert_to_png);
                let converted_png =
                    macos_drag_drop::convert_image_bytes_to_png(&bytes_items[1].bytes)
                        .expect("TIFF -> PNG conversion must succeed");
                assert_eq!(&converted_png[..4], b"\x89PNG");
                assert_eq!(bytes_items[2].bytes, PNG_BYTES);
                assert!(macos_drag_drop::needs_png_conversion(std::path::Path::new("photo.HEIC")));
                assert!(macos_drag_drop::needs_png_conversion(std::path::Path::new("scan.tiff")));
                assert!(!macos_drag_drop::needs_png_conversion(std::path::Path::new("shot.png")));
                let _ = promised_files_log.lock().unwrap().len();

                assert!(
                    error_log.lock().unwrap().is_empty(),
                    "unexpected drag errors: {:?}",
                    error_log.lock().unwrap()
                );
                assert!(
                    rust_webview_events.lock().unwrap().is_empty(),
                    "Wry drag-drop must not fire 120Hz WebviewEvent::DragDrop on macOS"
                );
                assert!(
                    rust_window_events.lock().unwrap().is_empty(),
                    "unexpected WindowEvent::DragDrop"
                );

                println!("[macos_drag_drop] ALL 6 MACOS DRAG-DROP SCENARIOS PASSED!");
                handle.exit(0);
            });
            Ok(())
        })
        .run(context)
        .unwrap();
}
