use super::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use tauri::{
    webview::{NewWindowResponse, PageLoadEvent, PermissionResponse, WebviewBuilder},
    AppHandle, LogicalPosition, LogicalSize, Manager, Rect, Url, WebviewUrl,
};

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

const MAX_HIDDEN_PAGES: usize = 8;

fn page_lru() -> &'static Mutex<VecDeque<String>> {
    static LRU: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    LRU.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn touch_page_lru(label: &str) {
    if let Ok(mut lru) = page_lru().lock() {
        lru.retain(|k| k != label);
        lru.push_back(label.to_owned());
    }
}

fn remove_page_lru(label: &str) {
    if let Ok(mut lru) = page_lru().lock() {
        lru.retain(|k| k != label);
    }
}

fn evict_stale_pages(main: &Webview, keep_label: &str) {
    let mut to_close = Vec::new();
    if let Ok(mut lru) = page_lru().lock() {
        let live: std::collections::HashSet<String> = main
            .webviews()
            .into_keys()
            .filter(|k| k.starts_with("page-"))
            .collect();
        lru.retain(|k| live.contains(k));
        while lru.len() > MAX_HIDDEN_PAGES {
            if let Some(pos) = lru.iter().position(|k| k != keep_label) {
                if let Some(evicted) = lru.remove(pos) {
                    to_close.push(evicted);
                }
            } else {
                break;
            }
        }
    }
    for key in to_close {
        if let Some(view) = main.get_webview(&key) {
            let _ = view.close();
        }
    }
}

fn hide_other_pages(main: &Webview, active_label: &str) {
    for (key, view) in main.webviews() {
        if key.starts_with("page-") && key != active_label {
            let _ = view.hide();
        }
    }
}

#[cfg(target_os = "macos")]
fn sync_history_flags(slot: &Arc<browser::Slot>, tab_key: &str, view: &Webview) {
    let weak = Arc::downgrade(slot);
    let tab_key = tab_key.to_owned();
    let _ = view.with_webview(move |native| {
        use objc2::{msg_send, runtime::AnyObject};
        let (back, forward): (bool, bool) = unsafe {
            let web = native.inner() as *mut AnyObject;
            let b: bool = msg_send![web, canGoBack];
            let f: bool = msg_send![web, canGoForward];
            (b, f)
        };
        if let Some(slot) = weak.upgrade() {
            slot.update_tab(&tab_key, |t| {
                t.can_go_back = back;
                t.can_go_forward = forward;
            });
        }
    });
}

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod webkit;
#[cfg(windows)]
#[path = "windows.rs"]
mod webview2;

#[cfg(not(target_os = "macos"))]
fn sync_history_flags(slot: &Arc<browser::Slot>, tab_key: &str, view: &Webview) {
    let weak = Arc::downgrade(slot);
    let key = tab_key.to_owned();
    let _ = view.with_webview(move |native| {
        #[cfg(windows)]
        let Ok((back, forward)) = webview2::history(&native.controller()) else {
            return;
        };
        #[cfg(target_os = "linux")]
        let (back, forward) = webkit::history(&native.inner());
        if let Some(slot) = weak.upgrade() {
            slot.update_tab(&key, |t| {
                t.can_go_back = back;
                t.can_go_forward = forward;
            });
        }
    });
}

fn prefix(root: &str, id: i64) -> String {
    let hash: String = Sha256::digest(root.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("page-{hash}-{id}-")
}

#[cfg(target_os = "macos")]
fn safari_user_agent(version: &str) -> Option<String> {
    if !version
        .split('.')
        .all(|part| !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let mut parts = version.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    Some(format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
         (KHTML, like Gecko) Version/{major}.{minor} Safari/605.1.15"
    ))
}

#[cfg(target_os = "macos")]
fn system_safari_user_agent() -> Option<String> {
    use objc2_foundation::{NSBundle, NSString};
    let safari = NSBundle::bundleWithPath(&NSString::from_str("/Applications/Safari.app"))?;
    let version =
        safari.objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"))?;
    safari_user_agent(&version.downcast_ref::<NSString>()?.to_string())
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn safari_ua_uses_only_numeric_major_and_minor() {
    assert!(safari_user_agent("18.5.1")
        .unwrap()
        .ends_with("Version/18.5 Safari/605.1.15"));
    for invalid in ["", "18", ".5", "18.", "18.x", "18.5.1\r\nHeader: value"] {
        assert!(safari_user_agent(invalid).is_none());
    }
}

#[cfg(target_os = "macos")]
fn clip_bottom(view: &Webview, radius: f64) -> Result<(), String> {
    view.with_webview(move |native| {
        use objc2::{msg_send, runtime::AnyObject};
        // WKWebView is a sibling of the shell; CSS overflow cannot clip its layer.
        unsafe {
            let web = native.inner() as *mut AnyObject;
            let _: () = msg_send![web, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![web, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setMasksToBounds: true];
                let _: () = msg_send![layer, setMaskedCorners: 12usize];
                let _: () = msg_send![layer, setCornerRadius: radius];
            }
        }
    })
    .map_err(|e| e.to_string())
}

pub(super) async fn snapshot(
    main: &Webview,
    slot: &browser::Slot,
    id: i64,
    args: &Value,
) -> Result<Value, String> {
    let name = label(&slot.workspace().to_string_lossy(), id, args)?;
    if args["cover"] == true {
        slot.cover_page(&name)
    } else {
        slot.hide_page(&name)
    }
    let view = main.get_webview(&name).ok_or("网页已关闭")?;
    capture(&view).await
}
async fn capture(view: &Webview) -> Result<Value, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use tokio::sync::oneshot;

    let (send, receive) = oneshot::channel();
    #[cfg(windows)]
    view.with_webview(move |native| {
        let _ = webview2::capture(&native.controller(), send);
    })
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    view.with_webview(move |native| {
        webkit::capture(&native.inner(), send);
    })
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    view.with_webview(move |native| {
        use block2::RcBlock;
        use objc2::{class, msg_send, runtime::AnyObject};
        let send = std::cell::Cell::new(Some(send));
        let completion = RcBlock::new(move |image: *mut AnyObject, error: *mut AnyObject| {
            let Some(send) = send.take() else { return };
            if image.is_null() || !error.is_null() {return}
            // WebKit owns the NSImage and its autoreleased representations for this callback.
            unsafe {
                let data:*mut AnyObject=msg_send![image, TIFFRepresentation];
                if data.is_null(){return}
                let bitmap:*mut AnyObject=msg_send![class!(NSBitmapImageRep),imageRepWithData:data];
                if bitmap.is_null(){return}
                let options:*mut AnyObject=msg_send![class!(NSDictionary),dictionary];
                let png:*mut AnyObject=msg_send![bitmap, representationUsingType: 4usize, properties: options];
                if png.is_null(){return}
                let len:usize=msg_send![png,length];
                let bytes:*const std::ffi::c_void=msg_send![png,bytes];
                if !bytes.is_null() && (1..=16*1024*1024).contains(&len){
                    let _=send.send(std::slice::from_raw_parts(bytes.cast::<u8>(),len).to_vec());
                }
            }
        });
        // with_webview runs on the main thread; WebKit copies the completion block.
        unsafe {
            let web=native.inner() as *mut AnyObject;
            let _:()=msg_send![web, takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(), completionHandler: &*completion];
        }
    }).map_err(|e|e.to_string())?;
    let bytes = tokio::time::timeout(std::time::Duration::from_secs(3), receive)
        .await
        .map_err(|_| "网页快照超时")?
        .map_err(|_| "无法获取网页快照")?;
    Ok(Value::String(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(bytes)
    )))
}

pub(super) async fn find(
    main: &Webview,
    slot: &browser::Slot,
    id: i64,
    args: &Value,
) -> Result<Value, String> {
    let label = label(&slot.workspace().to_string_lossy(), id, args)?;
    let view = main.get_webview(&label).ok_or("网页已关闭")?;
    let query = args["query"]
        .as_str()
        .filter(|q| !q.is_empty() && q.len() <= 4096)
        .ok_or("请输入不超过 1024 个字符的查找内容")?
        .to_owned();
    let backwards = args["backwards"] == true;
    let (send, receive) = tokio::sync::oneshot::channel();
    #[cfg(target_os = "macos")]
    view.with_webview(move |native| {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        let send = std::cell::Cell::new(Some(send));
        let completion = block2::RcBlock::new(move |result: *mut AnyObject| {
            if let Some(send) = send.take() {
                let found: bool = !result.is_null() && unsafe { msg_send![result, matchFound] };
                let _ = send.send(found);
            }
        });
        let text = objc2_foundation::NSString::from_str(&query);
        // WebKit performs the search outside the page's script context on the main thread.
        unsafe {
            let config: Retained<AnyObject> = msg_send![class!(WKFindConfiguration), new];
            let _: () = msg_send![&*config, setBackwards: backwards];
            let _: () = msg_send![&*config, setWraps: true];
            let web = native.inner() as *mut AnyObject;
            let _: () = msg_send![web, findString: &*text, withConfiguration: &*config, completionHandler: &*completion];
        }
    }).map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    {
        let send = std::sync::Mutex::new(Some(send));
        view.eval_with_callback(
            format!("window.find({},false,{backwards},true)", json!(query)),
            move |response| {
                if let Some(send) = send.lock().unwrap().take() {
                    let _ = send.send(response == "true");
                }
            },
        )
        .map_err(|e| e.to_string())?;
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), receive)
        .await
        .map_err(|_| "查找超时")?
        .map(Value::Bool)
        .map_err(|_| "无法查找网页内容".into())
}

fn label(root: &str, id: i64, args: &Value) -> Result<String, String> {
    let tab = args["tab"]
        .as_str()
        .filter(|v| v.len() == 36 && v.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .ok_or("无效的标签页")?;
    Ok(format!("{}{tab}", prefix(root, id)))
}

fn url(args: &Value) -> Result<Url, String> {
    args["url"]
        .as_str()
        .and_then(|s| Url::parse(s).ok())
        .filter(browser::allowed_web_url)
        .ok_or_else(|| "仅支持不含凭据的外部 HTTP 或 HTTPS 网址".into())
}

pub fn close_tab(app: &AppHandle, root: &str, id: i64, tab: &str) {
    let key = format!("{}{tab}", prefix(root, id));
    remove_page_lru(&key);
    if let Some(view) = app.get_webview(&key) {
        let _ = view.close();
    }
}
pub fn close_pages(app: &AppHandle, root: &str, id: i64) {
    let prefix = prefix(root, id);
    for (key, view) in app.webviews() {
        if key.starts_with(&prefix) {
            remove_page_lru(&key);
            let _ = view.close();
        }
    }
}
pub fn hide_pages(app: &AppHandle, root: &str, id: i64) {
    let prefix = prefix(root, id);
    for (key, view) in app.webviews() {
        if key.starts_with(&prefix) {
            let _ = view.hide();
        }
    }
}

pub(super) fn hide(main: &Webview, root: &str, id: i64, args: &Value) -> Result<Value, String> {
    let path = std::path::Path::new(root)
        .canonicalize()
        .unwrap_or_else(|_| root.into());
    let canon_label = label(&path.to_string_lossy(), id, args)?;
    let raw_label = label(root, id, args)?;
    browser::hide_page(&path, id, &canon_label, args["cover"] == true);
    if raw_label != canon_label {
        browser::hide_page(
            std::path::Path::new(root),
            id,
            &raw_label,
            args["cover"] == true,
        );
    }
    if let Some(view) = main.get_webview(&canon_label) {
        view.hide().map_err(|e| e.to_string())?;
    } else if raw_label != canon_label {
        if let Some(view) = main.get_webview(&raw_label) {
            view.hide().map_err(|e| e.to_string())?;
        }
    }
    Ok(Value::Null)
}

fn attach(slot: &browser::Slot, view: &Webview, current: Url) {
    if !browser::allowed_web_url(&current) {
        return;
    }
    let origin = current.origin().ascii_serialization();
    let view = view.clone();
    slot.show_page(
        view.label().to_owned(),
        origin.clone(),
        Arc::new(move |args, reply| {
            if args["step"]["action"] == "capture" {
                let view = view.clone();
                tauri::async_runtime::spawn(async move {
                    let result = capture(&view).await.map_err(|_| "Failed to capture the page".to_string()).and_then(|v| {
                        v.as_str()
                            .and_then(|s| s.strip_prefix("data:image/png;base64,"))
                            .map(|data| json!({"data":data}))
                            .ok_or_else(|| "Expected a PNG screenshot".to_string())
                    });
                    let _ = reply.send(result);
                });
                return;
            }
            if args["step"]["action"] == "goto" {
                let result = match args["step"]["kind"].as_str() {
                    Some("back") => view.eval("history.back()").map_err(|e| e.to_string()),
                    Some("forward") => view.eval("history.forward()").map_err(|e| e.to_string()),
                    Some("reload") => view.reload().map_err(|e| e.to_string()),
                    _ => url(&args["step"])
                        .map_err(|_| "Expected an external HTTP(S) URL without credentials".to_string())
                        .and_then(|to| view.navigate(to).map_err(|e| e.to_string())),
                }
                .map(|_| json!({"result":"Navigation requested"}));
                let _ = reply.send(result);
                return;
            }
            let code = format!(
                "location.origin === {0} ? window.__huskPageStep({0}, {1}, {2}) : ({{error:\"Page origin changed\"}})",
                json!(origin),
                args["task"],
                args["step"]
            );
            let reply = std::sync::Mutex::new(Some(reply));
            let _ = view.eval_with_callback(code, move |raw| {
                let Some(reply) = reply.lock().unwrap().take() else {
                    return;
                };
                let result = serde_json::from_str::<Value>(&raw)
                    .map_err(|_| "The page could not perform this action. Ask the user to handle it.".to_owned());
                let _ = reply.send(result);
            });
        }),
    );
}

pub(super) fn control(
    main: &Webview,
    slot: Arc<browser::Slot>,
    id: i64,
    action: &str,
    args: Value,
) -> Result<Value, String> {
    match action {
        "pageAccept" => {
            slot.accept_open(args["request"].as_u64().ok_or("缺少打开请求")?)?;
            return Ok(Value::Null);
        }
        "pageState" => return slot.tab_state(),
        "pageTabs" => {
            let op = args["action"].as_str().ok_or("缺少标签操作")?;
            let address = if matches!(op, "open" | "link") {
                url(&args)?.to_string()
            } else {
                String::new()
            };
            return slot.user_tabs(op, args["tab"].as_str().unwrap_or_default(), address);
        }
        "pageStop" => {
            slot.stop_task(args["task"].as_u64().ok_or("无效的任务")?)?;
            return Ok(Value::Null);
        }
        _ => (),
    }
    let label = label(&slot.workspace().to_string_lossy(), id, &args)?;
    let tab = args["tab"].as_str().ok_or("缺少标签")?.to_owned();
    if !slot.active_tab(&tab) {
        return Err("当前标签已切换".into());
    }
    let existing = main.get_webview(&label);
    if action == "pageSuspend" {
        slot.hide_page(&label);
        return Ok(Value::Null);
    }
    if matches!(action, "pageShow" | "pageBounds")
        || (action == "pageNavigate" && existing.is_none())
    {
        if action == "pageNavigate" {
            let destination = url(&args)?;
            slot.update_tab(&tab, |t| {
                t.url = destination.to_string();
                t.loading = true
            });
            return Ok(Value::Null);
        }
        let coord = |key: &str| {
            args[key]
                .as_f64()
                .filter(|n| n.is_finite() && (0.0..=32768.).contains(n))
                .ok_or("无效的页面区域")
        };
        let pos = LogicalPosition::new(coord("x")?, coord("y")?);
        let size = LogicalSize::new(coord("width")?.max(1.), coord("height")?.max(1.));
        let active = action == "pageShow";
        if active {
            slot.mount(&label)?;
            hide_other_pages(main, &label);
        }
        let view = if let Some(view) = existing {
            view.set_bounds(Rect {
                position: pos.into(),
                size: size.into(),
            })
            .map_err(|e| e.to_string())?;
            if active {
                touch_page_lru(&label);
                view.show().map_err(|e| e.to_string())?;
            }
            view
        } else {
            if !active {
                return Ok(Value::Null);
            }
            let destination = url(&args)?;
            let titles = Arc::downgrade(&slot);
            let popup = titles.clone();
            let popup_tab = tab.clone();
            let loads = titles.clone();
            let title_tab = tab.clone();
            let load_tab = tab.clone();
            let builder = WebviewBuilder::new(&label, WebviewUrl::External(destination))
                .incognito(true)
                .initialization_script(browser::SCRIPT)
                // WKWebView asks for navigation policy for subframes as well.
                // Only the main-document load callback changes the live binding.
                .on_navigation(browser::allowed_web_url)
                .on_permission_request(|_, _| PermissionResponse::Deny)
                .on_download(|_, _| false)
                .on_new_window(move |u, _| {
                    if browser::allowed_web_url(&u) {
                        if let Some(slot) = popup.upgrade() {
                            let _ = slot.open_popup(&popup_tab, u.to_string());
                        }
                    }
                    NewWindowResponse::Deny
                })
                .on_document_title_changed(move |view, title| {
                    if let Some(slot) = titles.upgrade() {
                        let live_url = view
                            .url()
                            .ok()
                            .filter(browser::allowed_web_url)
                            .map(|u| u.to_string());
                        slot.update_tab(&title_tab, |t| {
                            t.title = title.chars().take(250).collect();
                            if let Some(u) = live_url {
                                t.url = u;
                            }
                        });
                        sync_history_flags(&slot, &title_tab, &view);
                    }
                })
                .on_page_load(move |view, load| {
                    let Some(slot) = loads.upgrade() else { return };
                    if !browser::allowed_web_url(load.url()) {
                        return;
                    }
                    let finished = matches!(load.event(), PageLoadEvent::Finished);
                    if !finished {
                        slot.page_navigating(view.label());
                    }
                    slot.update_tab(&load_tab, |t| {
                        t.url = load.url().to_string();
                        t.loading = !finished;
                        if finished {
                            t.document += 1;
                        }
                    });
                    if finished {
                        attach(&slot, &view, load.url().clone());
                        sync_history_flags(&slot, &load_tab, &view);
                    }
                });
            #[cfg(target_os = "macos")]
            let builder = match system_safari_user_agent() {
                Some(ua) => builder.user_agent(&ua),
                None => builder,
            };
            let created = main
                .window()
                .add_child(builder, pos, size)
                .map_err(|e| e.to_string())?;
            #[cfg(not(target_os = "macos"))]
            {
                let weak = Arc::downgrade(&slot);
                let key = tab.clone();
                let _ = created.with_webview(move |native| {
                    let changed = move |back, forward| {
                        if let Some(slot) = weak.upgrade() {
                            slot.update_tab(&key, |t| {
                                t.can_go_back = back;
                                t.can_go_forward = forward;
                            });
                        }
                    };
                    #[cfg(windows)]
                    let _ = webview2::watch_history(&native.controller(), changed);
                    #[cfg(target_os = "linux")]
                    webkit::watch_history(&native.inner(), changed);
                });
            }
            touch_page_lru(&label);
            evict_stale_pages(main, &label);
            created
        };
        #[cfg(target_os = "macos")]
        clip_bottom(&view, coord("radius")?.min(128.))?;
        if active {
            if let Ok(current) = view.url() {
                attach(&slot, &view, current);
            }
        }
        return Ok(Value::Null);
    }
    let Some(view) = existing else {
        return Err("网页已关闭".into());
    };
    match action {
        "pageAddress" => {
            let current = view.url().map_err(|e| e.to_string())?;
            if !browser::allowed_web_url(&current) {
                return Err("当前页面没有可打开的网页地址".into());
            }
            return Ok(Value::String(current.into()));
        }
        "pageBack" => view.eval("history.back()"),
        "pageForward" => view.eval("history.forward()"),
        "pageRefresh" => {
            slot.update_tab(&tab, |t| t.loading = true);
            view.reload()
        }
        "pageStopLoad" => {
            slot.update_tab(&tab, |t| t.loading = false);
            view.eval("window.stop()")
        }
        "pagePrint" => view.print(),
        "pageZoom" => {
            let percent = args["percent"]
                .as_u64()
                .filter(|n| (50..=200).contains(n))
                .ok_or("缩放范围为 50% 至 200%")?;
            view.set_zoom(percent as f64 / 100.)
                .map(|_| slot.update_tab(&tab, |t| t.zoom = percent))
        }
        "pageNavigate" => {
            let destination = url(&args)?;
            slot.update_tab(&tab, |t| {
                t.url = destination.to_string();
                t.loading = true;
            });
            view.navigate(destination)
        }
        _ => return Err("无效的网页操作".into()),
    }
    .map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_accepts_local_servers_and_rejects_reserved_origins() {
        for address in [
            "http://localhost:1420/path",
            "http://localhost:3000",
            "http://127.0.0.1:1420",
            "https://[::1]:8443/",
        ] {
            assert!(url(&json!({"url":address})).is_ok(), "{address}");
        }
        for address in [
            "tauri://localhost",
            "https://tauri.localhost/",
            "http://IPC.localhost./",
            "http://asset.localhost/",
            "https://name:pass@example.org",
            "javascript:alert(1)",
            "file:///tmp",
        ] {
            assert!(url(&json!({"url":address})).is_err(), "{address}");
        }
        assert_ne!(prefix("/a", 1), prefix("/b", 1));
        assert_ne!(prefix("/a", 1), prefix("/a", 10));
    }
}
