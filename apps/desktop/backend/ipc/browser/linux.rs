use webkit2gtk::{gio, SnapshotOptions, SnapshotRegion, WebView, WebViewExt};

pub(super) fn history(web: &WebView) -> (bool, bool) {
    (web.can_go_back(), web.can_go_forward())
}

pub(super) fn capture(web: &WebView, send: tokio::sync::oneshot::Sender<Vec<u8>>) {
    // Only capture the visible surface of this WebView, even if it is covered.
    WebViewExt::snapshot(
        web,
        SnapshotRegion::Visible,
        SnapshotOptions::empty(),
        None::<&gio::Cancellable>,
        move |result| {
            if let Ok(surface) = result {
                let mut bytes = Vec::new();
                if surface.write_to_png(&mut bytes).is_ok() && bytes.len() <= 16 * 1024 * 1024 {
                    let _ = send.send(bytes);
                }
            }
        },
    );
}

pub(super) fn watch_history(web: &WebView, changed: impl Fn(bool, bool) + 'static) {
    web.connect_uri_notify(move |web| {
        let (back, forward) = history(web);
        changed(back, forward);
    });
}
