//! During shutdown, one stalled socket must not use the entire service drain.
//! Count actual socket writes, including vectored writes, not task wakeups.
use std::{
    io::{IoSlice, Result},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[derive(Clone, Default)]
pub(super) struct Progress(Arc<AtomicBool>);

impl Progress {
    pub(super) fn observe<T>(&self, stream: T) -> Socket<T> {
        Socket(stream, self.clone())
    }

    pub(super) async fn finish<F: Future>(&self, mut response: Pin<&mut F>) {
        // A progressing response still shares the original ten-second deadline.
        // One last write can consume two samples. Keep both below 100 ms.
        loop {
            self.0.store(false, Ordering::Relaxed);
            if tokio::time::timeout(Duration::from_millis(40), response.as_mut())
                .await
                .is_ok()
                || !self.0.load(Ordering::Relaxed)
            {
                return;
            }
        }
    }

    fn wrote(&self, result: Poll<Result<usize>>) -> Poll<Result<usize>> {
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.0.store(true, Ordering::Relaxed);
        }
        result
    }
}

pub(super) struct Socket<T>(T, Progress);

impl<T: AsyncRead + Unpin> AsyncRead for Socket<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Socket<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write(cx, buf);
        self.1.wrote(result)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write_vectored(cx, bufs);
        self.1.wrote(result)
    }
    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}
