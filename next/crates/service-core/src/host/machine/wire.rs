//! The outgoing half of one Machine line. A frame that has begun is always
//! finished before any other byte, also before an automatic Pong. A slow
//! reader costs one unfinished frame and a bounded queue on its own line only.
use super::*;
use std::collections::VecDeque;
use std::task::Waker;
use std::time::Instant;
use tokio::io::{AsyncRead, ReadBuf};

/// Controls that may wait behind a slow reader. One larger frame may wait
/// alone, so the total stays below this plus the frame limit.
const QUEUE: usize = 16 << 20;
/// Pongs only. Data frames never pass through the WebSocket's own buffer.
const PONGS: usize = 4096;

pub(super) fn config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(PONGS)
        .max_frame_size(Some(MAX_FRAME_BYTES))
        .max_message_size(Some(MAX_FRAME_BYTES))
}

/// Refuses the WebSocket's own writes while one of our frames is unfinished.
pub(super) struct Gated<S> {
    io: S,
    shut: bool,
}
impl<S> Gated<S> {
    pub(super) fn new(io: S) -> Self {
        Self { io, shut: false }
    }
}
impl<S: AsyncRead + Unpin> AsyncRead for Gated<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Task<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl<S: AsyncWrite + Unpin> AsyncWrite for Gated<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Task<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        // No wake is owed: the end of the frame wakes the serving task.
        if self.shut {
            return Poll::Pending;
        }
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// The frame of the one lease that is writing. The authority allows each
/// further part anew, so nobody else may finish it.
struct Part {
    frame: Vec<u8>,
    at: usize,
    header: usize,
    told: usize,
}

pub(super) struct Wire<S> {
    ws: WebSocketStream<Gated<S>>,
    part: Option<Part>,
    queue: VecDeque<u8>,
    /// The front of the queue can be the rest of a frame.
    begun: bool,
    moved: Instant,
    /// The serving task drains the queue. A lease waits until it is empty.
    server: Option<Waker>,
    lease: Option<Waker>,
    /// After an error nobody knows where a frame ends.
    dead: bool,
}

fn broken() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}
fn encode(bytes: &[u8], opcode: OpCode) -> io::Result<Vec<u8>> {
    let mut frame = Vec::with_capacity(bytes.len() + 10);
    match opcode {
        OpCode::Control(_) => Frame::ping(bytes.to_vec()),
        _ => Frame::message(bytes.to_vec(), opcode, true),
    }
    .format(&mut frame)
    .map_err(io::Error::other)?;
    Ok(frame)
}

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    pub(super) fn new(ws: WebSocketStream<Gated<S>>) -> Self {
        Self {
            ws,
            part: None,
            queue: VecDeque::new(),
            begun: false,
            moved: Instant::now(),
            server: None,
            lease: None,
            dead: false,
        }
    }
    fn alive<T>(
        &mut self,
        step: impl FnOnce(&mut Self) -> Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if self.dead {
            return Poll::Ready(Err(broken()));
        }
        let result = step(self);
        self.dead = matches!(result, Poll::Ready(Err(_)));
        result
    }
    fn put(&mut self, cx: &mut Task<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.ws.get_mut().io).poll_write(cx, bytes) {
            Poll::Ready(Ok(0)) => Poll::Ready(Err(broken())),
            other => other,
        }
    }
    fn flush(&mut self, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.ws).poll_flush(cx).map_err(|_| broken())
    }

    /// One poll of a leased frame, given what is left of it. Reports payload
    /// bytes. The last one is reported only when the whole frame is out, and
    /// one is reported as soon as only a part of the header is.
    pub(super) fn leased(&mut self, cx: &mut Task<'_>, rest: &[u8]) -> Poll<io::Result<usize>> {
        self.alive(|w| w.lease_part(cx, rest))
    }
    fn lease_part(&mut self, cx: &mut Task<'_>, rest: &[u8]) -> Poll<io::Result<usize>> {
        let mut part = match self.part.take() {
            Some(part) => part,
            None => {
                if !self.queue.is_empty() {
                    self.lease = Some(cx.waker().clone());
                    return Poll::Pending;
                }
                std::task::ready!(self.flush(cx))?;
                let frame = encode(rest, OpCode::Data(Data::Text))?;
                Part {
                    at: 0,
                    header: frame.len() - rest.len(),
                    told: 0,
                    frame,
                }
            }
        };
        let size = part.frame.len() - part.header;
        if part.told + rest.len() != size {
            return Poll::Ready(Err(broken()));
        }
        loop {
            match self.put(cx, &part.frame[part.at..]) {
                Poll::Pending => {
                    // Before the first byte the lease must look again.
                    if part.at > 0 {
                        self.part = Some(part);
                    }
                    return Poll::Pending;
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(n)) => part.at += n,
            }
            if part.at == part.frame.len() {
                self.ws.get_mut().shut = false;
                self.wake_server();
                return Poll::Ready(Ok(rest.len()));
            }
            self.ws.get_mut().shut = true;
            let told = part.at.saturating_sub(part.header).max(1).min(size - 1);
            if told > part.told {
                let more = told - part.told;
                part.told = told;
                self.part = Some(part);
                return Poll::Ready(Ok(more));
            }
        }
    }

    /// Pending means that no byte of it left or will leave.
    pub(super) fn now(&mut self, bytes: &[u8], opcode: OpCode) -> Poll<io::Result<()>> {
        self.alive(|w| w.send(bytes, opcode))
    }
    fn send(&mut self, bytes: &[u8], opcode: OpCode) -> Poll<io::Result<()>> {
        if self.part.is_some() {
            return Poll::Ready(Err(broken()));
        }
        if !self.queue.is_empty() {
            return Poll::Pending;
        }
        let cx = &mut Task::from_waker(Waker::noop());
        std::task::ready!(self.flush(cx))?;
        let frame = encode(bytes, opcode)?;
        let n = std::task::ready!(self.put(cx, &frame))?;
        if n < frame.len() {
            self.begun = true;
            self.ws.get_mut().shut = true;
            self.wait(&frame[n..]);
        }
        Poll::Ready(Ok(()))
    }
    /// Sends now or in order later. Over the limit nothing is kept.
    pub(super) fn control(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let opcode = OpCode::Data(Data::Text);
        match self.now(bytes, opcode) {
            Poll::Ready(result) => result.map_err(|_| Error::Closed),
            Poll::Pending => {
                let frame = encode(bytes, opcode).map_err(|_| Error::Closed)?;
                if !self.queue.is_empty() && self.queue.len() + frame.len() > QUEUE {
                    return Err(Error::Busy);
                }
                self.wait(&frame);
                Ok(())
            }
        }
    }
    fn wait(&mut self, bytes: &[u8]) {
        if self.queue.is_empty() {
            self.moved = Instant::now();
        }
        self.queue.extend(bytes);
        self.wake_server();
    }
    fn wake_server(&mut self) {
        if let Some(w) = self.server.take() {
            w.wake();
        }
    }

    pub(super) fn queued(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Only the serving task calls this. Ready when the queue moved, so that
    /// the caller sees a new deadline, or on an error.
    pub(super) fn drain(&mut self, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        self.alive(|w| w.drain_part(cx))
    }
    fn drain_part(&mut self, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        self.server = Some(cx.waker().clone());
        if self.part.is_some() || self.queue.is_empty() {
            return Poll::Pending;
        }
        if !self.begun {
            // A Pong of the WebSocket can itself be half written.
            std::task::ready!(self.flush(cx))?;
            self.begun = true;
            self.ws.get_mut().shut = true;
        }
        let front = self.queue.as_slices().0;
        let n = std::task::ready!(Pin::new(&mut self.ws.get_mut().io).poll_write(cx, front))?;
        if n == 0 {
            return Poll::Ready(Err(broken()));
        }
        self.queue.drain(..n);
        self.moved = Instant::now();
        if self.queue.is_empty() {
            self.queue = VecDeque::new();
            self.begun = false;
            self.ws.get_mut().shut = false;
            if let Some(w) = self.lease.take() {
                w.wake();
            }
        }
        Poll::Ready(Ok(()))
    }
    /// Something waits and the reader has not taken a byte for this long.
    pub(super) fn stuck(&self, limit: Duration) -> bool {
        !self.queue.is_empty() && self.moved.elapsed() >= limit
    }
    pub(super) fn next(
        &mut self,
        cx: &mut Task<'_>,
    ) -> Poll<Option<Result<Message, tokio_tungstenite::tungstenite::Error>>> {
        Pin::new(&mut self.ws).poll_next(cx)
    }
}

#[cfg(test)]
mod tests;
