//! Body wrapper that streams data through untouched while keeping a bounded copy.

use super::BoxError;
use crate::model::{Body, Headers};
use bytes::Bytes;
use http_body::{Body as HttpBody, Frame, SizeHint};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};
use tokio::time::Sleep;

pub enum End {
    Complete(Headers),
    /// The reader went away before the body ended.
    Cancelled,
    Error(String),
}

type OnEnd = Box<dyn FnOnce(Body, End) + Send>;
type OnProgress = Box<dyn FnMut(Body) + Send>;
type OnData = Box<dyn FnMut(&[u8]) + Send>;

pub struct Tee<B> {
    inner: B,
    copy: Vec<u8>,
    limit: usize,
    seen: u64,
    trailers: Headers,
    on_end: Option<OnEnd>,
    on_progress: Option<OnProgress>,
    on_data: Option<OnData>,
    last_progress: Instant,
    /// Simulated bandwidth in bytes per second.
    rate: Option<u64>,
    sleep: Option<Pin<Box<Sleep>>>,
    /// Length announced up front; `None` when the end is only known from the stream.
    expected: Option<u64>,
    ended: bool,
}

impl<B: HttpBody<Data = Bytes>> Tee<B> {
    pub fn new(inner: B, limit: usize, on_end: impl FnOnce(Body, End) + Send + 'static) -> Self {
        let (expected, ended) = (inner.size_hint().exact(), inner.is_end_stream());
        Self {
            inner,
            copy: Vec::new(),
            limit,
            seen: 0,
            trailers: vec![],
            on_end: Some(Box::new(on_end)),
            on_progress: None,
            on_data: None,
            last_progress: Instant::now(),
            rate: None,
            sleep: None,
            expected,
            ended,
        }
    }
    pub fn progress(mut self, f: impl FnMut(Body) + Send + 'static) -> Self {
        self.on_progress = Some(Box::new(f));
        self
    }
    /// Sees every piece before it goes on.
    pub fn watch(mut self, f: impl FnMut(&[u8]) + Send + 'static) -> Self {
        self.on_data = Some(Box::new(f));
        self
    }
    pub fn rate(mut self, bytes_per_sec: Option<u64>) -> Self {
        self.rate = bytes_per_sec.filter(|r| *r > 0);
        self
    }
}

impl<B> Tee<B> {
    fn finish(&mut self, end: End) {
        let Some(f) = self.on_end.take() else { return };
        let mut raw = std::mem::take(&mut self.copy);
        raw.shrink_to_fit();
        let truncated = (raw.len() as u64) < self.seen;
        f(Body { raw: raw.into(), wire_len: self.seen, truncated, evicted: false }, end);
    }

    fn record(&mut self, data: &[u8]) {
        if self.copy.capacity() == 0 {
            // With a known length, one allocation is enough.
            self.copy.reserve_exact(self.expected.map_or(data.len(), |n| n as usize).min(self.limit));
        }
        if let Some(f) = &mut self.on_data {
            f(data);
        }
        self.seen += data.len() as u64;
        let room = self.limit.saturating_sub(self.copy.len()).min(data.len());
        self.copy.extend_from_slice(&data[..room]);
        if let Some(f) = &mut self.on_progress
            // Each time copies everything so far, so a long stream is shown less often.
            && self.last_progress.elapsed() > Duration::from_millis(150 + self.copy.len() as u64 / 4096)
        {
            self.last_progress = Instant::now();
            f(Body {
                raw: Bytes::copy_from_slice(&self.copy),
                wire_len: self.seen,
                truncated: (self.copy.len() as u64) < self.seen,
                evicted: false,
            });
        }
    }
}

impl<B> HttpBody for Tee<B>
where
    B: HttpBody<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let me = self.get_mut();
        if let Some(s) = &mut me.sleep {
            ready!(s.as_mut().poll(cx));
            me.sleep = None;
        }
        match ready!(Pin::new(&mut me.inner).poll_frame(cx)) {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    let data = data.clone();
                    me.record(&data);
                    if let Some(rate) = me.rate {
                        let wait = Duration::from_secs_f64(data.len() as f64 / rate as f64);
                        me.sleep = Some(Box::pin(tokio::time::sleep(wait)));
                    }
                } else if let Some(t) = frame.trailers_ref() {
                    me.trailers = super::copy_headers(t);
                }
                me.ended = me.inner.is_end_stream();
                Poll::Ready(Some(Ok(frame)))
            }
            Some(Err(e)) => {
                let e: BoxError = e.into();
                me.finish(End::Error(super::error_chain(e.as_ref())));
                Poll::Ready(Some(Err(e)))
            }
            None => {
                let t = std::mem::take(&mut me.trailers);
                me.finish(End::Complete(t));
                Poll::Ready(None)
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.sleep.is_none() && self.inner.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl<B> Drop for Tee<B> {
    fn drop(&mut self) {
        // hyper drops a body without a final poll once content-length bytes were written.
        let complete = self.ended || self.expected == Some(self.seen);
        let trailers = std::mem::take(&mut self.trailers);
        self.finish(if complete { End::Complete(trailers) } else { End::Cancelled });
    }
}
