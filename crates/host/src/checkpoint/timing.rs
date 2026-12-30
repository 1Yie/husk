//! Correlate a provider attempt with its transport, even when the provider
//! only opens the connection on the first poll of the returned stream.
use super::{Purpose, TurnCheckpoint};
use husk_llm::{BoxStream, StreamChunk};
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use tokio::time::Instant;

impl TurnCheckpoint {
    pub(crate) fn local_session_id(&self) -> Option<i64> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .map(|active| active.meta.id)
    }
}

pub(super) struct Request {
    pub(super) span: tracing::Span,
    start: Instant,
    checkpoint_ms: Option<u64>,
    prepare_ms: Option<u64>,
    first_output_ms: Option<u64>,
    finished: bool,
}

impl Request {
    pub(super) fn new(session: Option<i64>, purpose: &Purpose) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let purpose = match purpose {
            Purpose::Foreground => "foreground",
            Purpose::Routed(_) => "routed",
            Purpose::Summary(_) => "summary",
        };
        Self {
            span: tracing::info_span!(target: "husk::timing", parent: None, "request",
                session, seq = SEQ.fetch_add(1, Ordering::Relaxed), purpose),
            start: Instant::now(),
            checkpoint_ms: None,
            prepare_ms: None,
            first_output_ms: None,
            finished: false,
        }
    }

    pub(super) fn saved(&mut self) {
        self.checkpoint_ms = Some(self.elapsed());
    }

    fn elapsed(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    pub(super) fn stream(mut self, mut inner: BoxStream<StreamChunk>) -> BoxStream<StreamChunk> {
        self.prepare_ms = Some(self.elapsed() - self.checkpoint_ms.unwrap_or(0));
        Box::pin(futures::stream::poll_fn(move |cx| {
            let next = self.span.in_scope(|| inner.as_mut().poll_next(cx));
            if let Poll::Ready(item) = &next {
                self.observe(item.as_ref());
            }
            next
        }))
    }

    fn observe(&mut self, item: Option<&anyhow::Result<StreamChunk>>) {
        match item {
            Some(Ok(
                StreamChunk::ContentDelta(_)
                | StreamChunk::ReasoningDelta(_)
                | StreamChunk::ToolCallDelta { .. }
                | StreamChunk::ToolCallPreview(_),
            )) => {
                if self.first_output_ms.is_none() {
                    self.first_output_ms = Some(self.elapsed());
                }
            }
            Some(Ok(StreamChunk::Done { .. })) => self.finish("done"),
            Some(Ok(StreamChunk::Interrupted { .. })) => self.finish("interrupted"),
            Some(Ok(StreamChunk::Error(_)) | Err(_)) => self.finish("error"),
            None => self.finish("eof"),
            Some(Ok(StreamChunk::Keepalive | StreamChunk::ProviderState(_))) => {}
        }
    }

    pub(super) fn finish(&mut self, outcome: &'static str) {
        if self.finished {
            return;
        }
        self.finished = true;
        let total_ms = self.elapsed();
        tracing::info!(target: "husk::timing", parent: &self.span,
            outcome, checkpoint_ms = self.checkpoint_ms, prepare_ms = self.prepare_ms,
            first_output_ms = self.first_output_ms,
            after_output_ms = self.first_output_ms.map(|first| total_ms - first),
            total_ms, "model request ended");
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // An interrupted request can be dropped while it is still opening.
        self.finish("dropped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn progress_excludes_keepalives_and_finishes_once() {
        let mut request = Request::new(None, &Purpose::Foreground);
        let tick = std::time::Duration::from_millis(50);
        tokio::time::advance(tick).await;
        request.saved();
        request.observe(Some(&Ok(StreamChunk::Keepalive)));
        assert_eq!(request.checkpoint_ms, Some(50));
        assert_eq!(request.first_output_ms, None);
        tokio::time::advance(tick).await;
        request.observe(Some(&Ok(StreamChunk::ToolCallPreview("computer".into()))));
        tokio::time::advance(tick).await;
        request.observe(Some(&Ok(StreamChunk::ContentDelta("next".into()))));
        assert_eq!(request.first_output_ms, Some(100));
        assert!(!request.finished);
        request.observe(Some(&Err(anyhow::anyhow!("stream error"))));
        assert!(request.finished);
    }
}
