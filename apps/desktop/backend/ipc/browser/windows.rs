//! Called on the STA that owns this WebView2. Never capture the desktop.
use webview2_com::{
    CapturePreviewCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Controller, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    },
};
use windows::{
    core::{Result, BOOL},
    Win32::System::Com::{
        IStream, StructuredStorage::CreateStreamOnHGlobal, STREAM_SEEK_END, STREAM_SEEK_SET,
    },
};

pub(super) fn history(controller: &ICoreWebView2Controller) -> Result<(bool, bool)> {
    let (mut back, mut forward) = (BOOL::default(), BOOL::default());
    // SAFETY: both out parameters remain valid for the synchronous calls.
    unsafe {
        let view = controller.CoreWebView2()?;
        view.CanGoBack(&mut back)?;
        view.CanGoForward(&mut forward)?;
    }
    Ok((back.as_bool(), forward.as_bool()))
}

fn png(stream: &IStream) -> Option<Vec<u8>> {
    let mut length = 0;
    // SAFETY: bound the allocation before reading, then check the exact byte count.
    unsafe {
        stream.Seek(0, STREAM_SEEK_END, Some(&mut length)).ok()?;
        if !(1..=16 * 1024 * 1024).contains(&length) {
            return None;
        }
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut bytes = vec![0; length as usize];
        let mut read = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), length as u32, Some(&mut read))
            .ok()
            .ok()?;
        (u64::from(read) == length).then_some(bytes)
    }
}

pub(super) fn capture(
    controller: &ICoreWebView2Controller,
    send: tokio::sync::oneshot::Sender<Vec<u8>>,
) -> Result<()> {
    // SAFETY: the stream owns its allocation and the callback retains it through completion.
    unsafe {
        let stream = CreateStreamOnHGlobal(Default::default(), true)?;
        let output = stream.clone();
        let done = CapturePreviewCompletedHandler::create(Box::new(move |status| {
            if status.is_ok() {
                if let Some(bytes) = png(&output) {
                    let _ = send.send(bytes);
                }
            }
            Ok(())
        }));
        controller.CoreWebView2()?.CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &done,
        )
    }
}

pub(super) fn watch_history(
    controller: &ICoreWebView2Controller,
    changed: impl Fn(bool, bool) + 'static,
) -> Result<()> {
    // The WebView owns its event handler. It only captures a weak session
    // reference, never the WebView itself.
    let handler = webview2_com::HistoryChangedEventHandler::create(Box::new(move |sender, _| {
        if let Some(web) = sender {
            let (mut back, mut forward) = (BOOL::default(), BOOL::default());
            unsafe {
                web.CanGoBack(&mut back)?;
                web.CanGoForward(&mut forward)?;
            }
            changed(back.as_bool(), forward.as_bool());
        }
        Ok(())
    }));
    let mut token = 0;
    unsafe {
        controller
            .CoreWebView2()?
            .add_HistoryChanged(&handler, &mut token)
    }
}
