//! Connection-local framing for slow Machine links. Negotiated in the HTTPS
//! upgrade, independently of the retained worker protocol and durable codecs.
//! Only heartbeats may overtake bulk data; application frames retain FIFO order.
//! With pacing, small execution requests and replies (independent RPCs) also
//! overtake a chunked frame, and the receiver's credit bounds the chunk bytes
//! buffered below this writer: a single-flow overlay link otherwise holds
//! every session's small reply behind megabytes already in socket buffers.
//! With streaming compression, small frames share one deflate context per
//! direction, so the binding and envelope every RPC repeats cost a few bytes.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Result, ensure};
use futures::{Sink, SinkExt};
use tokio::sync::{Notify, mpsc};

pub const HEADER: &str = "x-cowboy-machine-transport";
pub const CHUNKED: &str = "chunks-v1";
pub const COMPRESSION_HEADER: &str = "x-cowboy-machine-compression";
pub const DEFLATE: &str = "zlib-v1";
pub const PACING_HEADER: &str = "x-cowboy-machine-pacing";
pub const CREDIT: &str = "credit-v1";
pub const STREAM_HEADER: &str = "x-cowboy-machine-stream";
pub const STREAM: &str = "deflate-stream-v1";
/// Host-layer capability header advertising atomic `expected_worker_epoch`
/// enforcement on `CoreCommand::HibernateSession` without altering the
/// retained worker wire interface.
pub const HIBERNATION_EPOCH_HEADER: &str = "x-cowboy-machine-hibernation-epoch";
/// Host-layer upgrade header advertising that this Machine's worker writes the
/// trusted `managed_session_id` into account-sandboxed execution descriptors
/// when resuming a managed child, enabling safe Antigravity continuation.
pub const MANAGED_RESUME_HEADER: &str = "x-cowboy-machine-managed-resume";
pub const MANAGED_RESUME_V1: &str = "v1";
/// Host-layer upgrade header advertising that this Machine and its worker run
/// MCP bindings for a session without an execution binding.
pub const LOCAL_MCP_HEADER: &str = "x-matrix-machine-local-mcp";
pub const LOCAL_MCP_V1: &str = "v1";
pub const HIBERNATION_EPOCH_V1: &str = "epoch-v1";
const CHUNK_BYTES: usize = 16 * 1024;
// Chunk bytes sent beyond the receiver's credit: at the measured ~100 KiB/s
// overlay a small frame waits about a second behind bulk, while a 0.2-1 s
// round trip still allows 128-640 KiB/s of bulk.
const CREDIT_WINDOW: u64 = 128 * 1024;
// No credit progress for this long while bulk waits means a dead link.
const CREDIT_STALL: Duration = Duration::from_secs(60);
const CREDIT_PREFIX: &[u8] = b"cowboy-credit-v1:";
const MAX_BYTES: usize = crate::runtime_wire::MAX_FRAME_BYTES + 1024;
const COMPRESSED: u32 = 1 << 31;
/// A small frame compressed in the connection's shared deflate stream: one
/// binary message, decoded in arrival order, never part of a chunked frame.
const STREAMED: u32 = 1 << 30;

#[derive(Clone, Copy)]
pub struct Features {
    pub chunked: bool,
    pub compressed: bool,
    pub paced: bool,
    pub stream: bool,
}

impl From<bool> for Features {
    fn from(chunked: bool) -> Self {
        Self {
            chunked,
            compressed: false,
            paced: false,
            stream: false,
        }
    }
}

impl From<(bool, bool)> for Features {
    fn from((chunked, compressed): (bool, bool)) -> Self {
        Self {
            chunked,
            compressed: chunked && compressed,
            paced: false,
            stream: false,
        }
    }
}

impl From<(bool, bool, bool)> for Features {
    fn from((chunked, compressed, paced): (bool, bool, bool)) -> Self {
        Self::from((chunked, compressed, paced, false))
    }
}

impl From<(bool, bool, bool, bool)> for Features {
    fn from((chunked, compressed, paced, stream): (bool, bool, bool, bool)) -> Self {
        Self {
            chunked,
            compressed: chunked && compressed,
            paced: chunked && paced,
            stream: chunked && stream,
        }
    }
}

/// The sending half of a streaming-compressed connection.
struct StreamEncoder(flate2::Compress);

impl StreamEncoder {
    fn new() -> Self {
        Self(flate2::Compress::new(flate2::Compression::new(6), false))
    }

    /// Compress one frame with a sync flush, so the peer can decode it on
    /// arrival using everything sent before it.
    fn frame(&mut self, text: &str) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(8 + text.len() / 2 + 64);
        out.extend_from_slice(&[0; 8]);
        let mut input = text.as_bytes();
        loop {
            if out.capacity() - out.len() < 64 {
                out.reserve(out.capacity());
            }
            let before = self.0.total_in();
            self.0
                .compress_vec(input, &mut out, flate2::FlushCompress::Sync)?;
            let consumed = usize::try_from(self.0.total_in() - before)?;
            input = &input[consumed..];
            // A sync flush is complete once all input is taken and the
            // output buffer was not filled to the brim.
            if input.is_empty() && out.len() < out.capacity() {
                break;
            }
        }
        let total = u32::try_from(out.len() - 8)?;
        ensure!(
            total & (COMPRESSED | STREAMED) == 0,
            "streamed frame too large"
        );
        out[..4].copy_from_slice(&(total | STREAMED).to_be_bytes());
        Ok(out)
    }
}

/// The receiving half: inflate a streamed frame, bounded to a small frame.
struct StreamDecoder(flate2::Decompress);

impl StreamDecoder {
    fn frame(&mut self, bytes: &[u8]) -> Result<String> {
        let mut out = Vec::with_capacity(bytes.len() * 4 + 64);
        let mut input = bytes;
        loop {
            if out.capacity() - out.len() < 64 {
                ensure!(
                    out.len() <= CHUNK_BYTES,
                    "streamed Machine frame exceeds limit"
                );
                out.reserve(out.capacity());
            }
            let (before_in, before_out) = (self.0.total_in(), self.0.total_out());
            let status = self
                .0
                .decompress_vec(input, &mut out, flate2::FlushDecompress::Sync)?;
            ensure!(
                status != flate2::Status::StreamEnd,
                "streamed Machine compression ended"
            );
            let consumed = usize::try_from(self.0.total_in() - before_in)?;
            let produced = self.0.total_out() - before_out;
            input = &input[consumed..];
            if input.is_empty() && out.len() < out.capacity() {
                break;
            }
            ensure!(
                consumed > 0 || produced > 0,
                "truncated streamed Machine frame"
            );
        }
        ensure!(
            out.len() <= CHUNK_BYTES,
            "streamed Machine frame exceeds limit"
        );
        Ok(String::from_utf8(out)?)
    }
}

/// Chunk bytes the peer has decoded, from its credit messages. The reader of
/// a paced connection records them; its writer waits on them.
#[derive(Default)]
pub struct Credit {
    acknowledged: AtomicU64,
    changed: Notify,
}

impl Credit {
    /// Record a credit message; false when `payload` is not one.
    pub fn observe(&self, payload: &[u8]) -> bool {
        let Some(total) = payload
            .strip_prefix(CREDIT_PREFIX)
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| digits.parse::<u64>().ok())
        else {
            return false;
        };
        self.acknowledged.fetch_max(total, Ordering::AcqRel);
        self.changed.notify_waiters();
        true
    }

    fn acknowledged(&self) -> u64 {
        self.acknowledged.load(Ordering::Acquire)
    }
}

/// Small, mutually independent RPC frames: each names its own request and the
/// receiver forwards them concurrently, so their order relative to a large
/// frame carries no meaning. Worker events and acks keep their order.
fn overtakes(text: &str) -> bool {
    text.len() <= CHUNK_BYTES
        && (text.starts_with("{\"type\":\"runtime\",\"frame\":{\"type\":\"execution_request\"")
            || text.starts_with("{\"type\":\"runtime\",\"frame\":{\"type\":\"execution_reply\""))
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
}

fn decompress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut decoder = flate2::Decompress::new(true);
    let mut output = Vec::new();
    let mut input = bytes;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let before = (decoder.total_in(), decoder.total_out());
        let status = decoder.decompress(input, &mut buffer, flate2::FlushDecompress::None)?;
        let consumed = (decoder.total_in() - before.0) as usize;
        let produced = (decoder.total_out() - before.1) as usize;
        ensure!(
            output.len() + produced <= MAX_BYTES,
            "inflated Machine frame exceeds limit"
        );
        output.extend_from_slice(&buffer[..produced]);
        input = &input[consumed..];
        if status == flate2::Status::StreamEnd {
            ensure!(input.is_empty(), "trailing compressed Machine data");
            return Ok(output);
        }
        ensure!(
            consumed > 0 || produced > 0,
            "incomplete compressed Machine frame"
        );
    }
}

pub fn heartbeat(text: &str) -> bool {
    text.starts_with("{\"type\":\"heartbeat\",")
        || text == "{\"type\":\"runtime\",\"frame\":{\"type\":\"heartbeat\"}}"
}

pub trait Message: Send {
    fn text(&self) -> Option<&str>;
    fn text_message(text: String) -> Self;
    fn binary(bytes: Vec<u8>) -> Self;
    fn pong(bytes: Vec<u8>) -> Self;
    fn urgent(&self) -> bool;
}

macro_rules! message {
    ($message:ty) => {
        impl Message for $message {
            fn text(&self) -> Option<&str> {
                match self {
                    Self::Text(text) => Some(text.as_str()),
                    _ => None,
                }
            }
            fn text_message(text: String) -> Self {
                Self::Text(text.into())
            }
            fn binary(bytes: Vec<u8>) -> Self {
                Self::Binary(bytes.into())
            }
            fn pong(bytes: Vec<u8>) -> Self {
                Self::Pong(bytes.into())
            }
            fn urgent(&self) -> bool {
                matches!(self, Self::Ping(_) | Self::Pong(_) | Self::Close(_))
                    || self.text().is_some_and(heartbeat)
            }
        }
    };
}
message!(tokio_tungstenite::tungstenite::Message);
#[cfg(feature = "full")]
message!(axum::extract::ws::Message);

async fn send<S, M>(sink: &mut S, message: M) -> Result<()>
where
    S: Sink<M> + Unpin,
{
    tokio::time::timeout(Duration::from_secs(15), sink.send(message))
        .await
        .map_err(|_| anyhow::anyhow!("Machine transport chunk send timed out"))?
        .map_err(|_| anyhow::anyhow!("Machine transport send failed"))
}

/// Write `incoming` to `sink`, pacing chunked frames by `credit` when the
/// connection negotiated it (both `features.paced` and a credit are required).
pub async fn write<S, M>(
    sink: S,
    incoming: mpsc::UnboundedReceiver<M>,
    features: impl Into<Features>,
    credit: Option<std::sync::Arc<Credit>>,
) -> Result<()>
where
    S: Sink<M> + Unpin,
    M: Message,
{
    write_with_hints(sink, incoming, None, features, credit).await
}

/// Shared retirement fence serializing connection retirement with sink
/// admission (`poll_ready` + `start_send`) and flush polling so another thread
/// retiring a token can never race with an in-flight frame admission.
#[derive(Debug)]
pub struct RetirementFence {
    retired: parking_lot::Mutex<bool>,
    notify: tokio::sync::Notify,
}

impl RetirementFence {
    #[must_use]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            retired: parking_lot::Mutex::new(false),
            notify: tokio::sync::Notify::new(),
        })
    }

    pub fn retire(&self) {
        let mut retired = self.retired.lock();
        if !*retired {
            *retired = true;
            self.notify.notify_waiters();
        }
    }

    #[must_use]
    pub fn is_retired(&self) -> bool {
        *self.retired.lock()
    }

    fn try_with_active<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let retired = self.retired.lock();
        if *retired {
            return None;
        }
        Some(f())
    }

    async fn wait_retired(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if *self.retired.lock() {
                return;
            }
            notified.await;
        }
    }
}

fn is_retired(retired: &Option<std::sync::Arc<RetirementFence>>) -> bool {
    retired.as_ref().is_some_and(|fence| fence.is_retired())
}

async fn wait_retired(retired: &Option<std::sync::Arc<RetirementFence>>) {
    match retired {
        Some(fence) => fence.wait_retired().await,
        None => std::future::pending().await,
    }
}

async fn send_unless_retired<S, M>(
    sink: &mut S,
    message: M,
    retired: &Option<std::sync::Arc<RetirementFence>>,
) -> Result<bool>
where
    S: Sink<M> + Unpin,
{
    let Some(fence) = retired.as_ref() else {
        send(sink, message).await?;
        return Ok(true);
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut pending = Some(message);
    // Serialize retirement with the actual sink admission (`poll_ready` +
    // `start_send`), releasing the mutex whenever the sink yields Pending.
    let admit = futures::future::poll_fn(|cx| {
        let Some(outcome) =
            fence.try_with_active(|| match std::pin::Pin::new(&mut *sink).poll_ready(cx) {
                std::task::Poll::Ready(Ok(())) => {
                    let msg = pending.take().expect("message admitted once");
                    match std::pin::Pin::new(&mut *sink).start_send(msg) {
                        Ok(()) => std::task::Poll::Ready(Ok(true)),
                        Err(_) => std::task::Poll::Ready(Err(anyhow::anyhow!(
                            "writing Machine WebSocket frame failed"
                        ))),
                    }
                }
                std::task::Poll::Ready(Err(_)) => std::task::Poll::Ready(Err(anyhow::anyhow!(
                    "writing Machine WebSocket frame failed"
                ))),
                std::task::Poll::Pending => std::task::Poll::Pending,
            })
        else {
            return std::task::Poll::Ready(Ok(false));
        };
        outcome
    });
    let admitted = tokio::select! {
        biased;
        () = fence.wait_retired() => false,
        res = tokio::time::timeout_at(deadline, admit) => {
            res.map_err(|_| anyhow::anyhow!("writing Machine WebSocket frame timed out"))??
        }
    };
    if !admitted {
        return Ok(false);
    }
    let flush = futures::future::poll_fn(|cx| {
        let Some(outcome) =
            fence.try_with_active(|| match std::pin::Pin::new(&mut *sink).poll_flush(cx) {
                std::task::Poll::Ready(Ok(())) => std::task::Poll::Ready(Ok(true)),
                std::task::Poll::Ready(Err(_)) => std::task::Poll::Ready(Err(anyhow::anyhow!(
                    "writing Machine WebSocket frame failed"
                ))),
                std::task::Poll::Pending => std::task::Poll::Pending,
            })
        else {
            return std::task::Poll::Ready(Ok(false));
        };
        outcome
    });
    tokio::select! {
        biased;
        () = fence.wait_retired() => Ok(false),
        res = tokio::time::timeout_at(deadline, flush) => {
            res.map_err(|_| anyhow::anyhow!("writing Machine WebSocket frame timed out"))?
        }
    }
}

/// Write `incoming` to `sink`, selecting reliable messages `biased;` strictly
/// ahead of bounded best-effort wrap-up `hints`.
pub async fn write_with_hints<S, M>(
    sink: S,
    incoming: mpsc::UnboundedReceiver<M>,
    hints: Option<mpsc::Receiver<String>>,
    features: impl Into<Features>,
    credit: Option<std::sync::Arc<Credit>>,
) -> Result<()>
where
    S: Sink<M> + Unpin,
    M: Message,
{
    write_with_hints_inner(sink, incoming, hints, features, credit, None).await
}

/// Write `incoming` to `sink`, stopping immediately once `retired` fires so
/// already-buffered frames cannot begin sending on a retired socket.
pub async fn write_with_hints_until_retired<S, M>(
    sink: S,
    incoming: mpsc::UnboundedReceiver<M>,
    hints: Option<mpsc::Receiver<String>>,
    features: impl Into<Features>,
    credit: Option<std::sync::Arc<Credit>>,
    retired: std::sync::Arc<RetirementFence>,
) -> Result<()>
where
    S: Sink<M> + Unpin,
    M: Message,
{
    write_with_hints_inner(sink, incoming, hints, features, credit, Some(retired)).await
}

struct WriteState<S, M> {
    sink: S,
    incoming: mpsc::UnboundedReceiver<M>,
    credit: Option<std::sync::Arc<Credit>>,
    retired: Option<std::sync::Arc<RetirementFence>>,
    stream: Option<StreamEncoder>,
    queued: VecDeque<M>,
    sent_chunks: u64,
    open: bool,
}

impl<S, M> WriteState<S, M>
where
    S: Sink<M> + Unpin,
    M: Message,
{
    fn is_priority(&self, message: &M) -> bool {
        message.urgent() || (self.credit.is_some() && message.text().is_some_and(overtakes))
    }

    async fn emit(&mut self, message: M) -> Result<bool> {
        if is_retired(&self.retired) {
            return Ok(false);
        }
        match (&mut self.stream, message.text()) {
            (Some(encoder), Some(text)) if !message.urgent() && text.len() <= CHUNK_BYTES => {
                let frame = encoder.frame(text)?;
                send_unless_retired(&mut self.sink, M::binary(frame), &self.retired).await
            }
            _ => send_unless_retired(&mut self.sink, message, &self.retired).await,
        }
    }

    async fn drain_priority(&mut self) -> Result<bool> {
        for _ in 0..1024 {
            if is_retired(&self.retired) {
                return Ok(false);
            }
            let Ok(next) = self.incoming.try_recv() else {
                break;
            };
            if self.is_priority(&next) {
                if !self.emit(next).await? {
                    return Ok(false);
                }
            } else {
                self.queued.push_back(next);
            }
        }
        Ok(true)
    }

    async fn wait_for_credit(&mut self) -> Result<bool> {
        let Some(credit) = self.credit.clone() else {
            return Ok(true);
        };
        let mut progress = (credit.acknowledged(), tokio::time::Instant::now());
        loop {
            if is_retired(&self.retired) {
                return Ok(false);
            }
            let changed = credit.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let acknowledged = credit.acknowledged();
            if self.sent_chunks.saturating_sub(acknowledged) < CREDIT_WINDOW {
                return Ok(true);
            }
            if acknowledged != progress.0 {
                progress = (acknowledged, tokio::time::Instant::now());
            }
            let stall_deadline = progress.1 + CREDIT_STALL;
            if tokio::time::Instant::now() >= stall_deadline {
                anyhow::bail!("Machine transport credit stalled");
            }
            let priority = tokio::select! {
                biased;
                () = wait_retired(&self.retired) => return Ok(false),
                () = &mut changed => None,
                () = tokio::time::sleep_until(stall_deadline) => {
                    anyhow::bail!("Machine transport credit stalled");
                }
                next = self.incoming.recv(), if self.open => match next {
                    Some(next) if self.is_priority(&next) => Some(next),
                    Some(next) => {
                        self.queued.push_back(next);
                        None
                    }
                    None => {
                        self.open = false;
                        None
                    }
                },
            };
            if let Some(next) = priority
                && !self.emit(next).await?
            {
                return Ok(false);
            }
        }
    }

    async fn write_chunked(&mut self, text: &str, compressed: bool) -> Result<bool> {
        ensure!(
            text.len() <= MAX_BYTES,
            "Machine transport frame exceeds limit"
        );
        let encoded = if compressed {
            let input = text.as_bytes().to_vec();
            let packed = tokio::task::spawn_blocking(move || compress(&input)).await??;
            (packed.len() < text.len() * 9 / 10).then_some(packed)
        } else {
            None
        };
        let payload = encoded.as_deref().unwrap_or(text.as_bytes());
        let total = u32::try_from(payload.len())? | if encoded.is_some() { COMPRESSED } else { 0 };
        for (index, bytes) in payload.chunks(CHUNK_BYTES).enumerate() {
            if !self.drain_priority().await? || !self.wait_for_credit().await? {
                return Ok(false);
            }
            let offset = u32::try_from(index * CHUNK_BYTES)?;
            let mut chunk = Vec::with_capacity(8 + bytes.len());
            chunk.extend_from_slice(&total.to_be_bytes());
            chunk.extend_from_slice(&offset.to_be_bytes());
            chunk.extend_from_slice(bytes);
            if !send_unless_retired(&mut self.sink, M::binary(chunk), &self.retired).await? {
                return Ok(false);
            }
            self.sent_chunks += bytes.len() as u64;
            tokio::task::yield_now().await;
        }
        Ok(true)
    }
}

async fn write_with_hints_inner<S, M>(
    sink: S,
    incoming: mpsc::UnboundedReceiver<M>,
    mut hints: Option<mpsc::Receiver<String>>,
    features: impl Into<Features>,
    credit: Option<std::sync::Arc<Credit>>,
    retired: Option<std::sync::Arc<RetirementFence>>,
) -> Result<()>
where
    S: Sink<M> + Unpin,
    M: Message,
{
    let features = features.into();
    let mut state = WriteState {
        sink,
        incoming,
        credit: credit.filter(|_| features.paced),
        retired,
        stream: features.stream.then(StreamEncoder::new),
        queued: VecDeque::new(),
        sent_chunks: 0,
        open: true,
    };
    loop {
        if is_retired(&state.retired) {
            return Ok(());
        }
        let message = match state.queued.pop_front() {
            Some(message) => message,
            None => match hints.as_mut() {
                Some(hint_rx) => tokio::select! {
                    biased;
                    () = wait_retired(&state.retired) => return Ok(()),
                    msg = state.incoming.recv() => match msg { Some(m) => m, None => return Ok(()) },
                    hint = hint_rx.recv() => match hint {
                        Some(text) => M::text_message(text),
                        None => { hints = None; continue; }
                    },
                },
                None => tokio::select! {
                    biased;
                    () = wait_retired(&state.retired) => return Ok(()),
                    msg = state.incoming.recv() => match msg { Some(m) => m, None => return Ok(()) },
                },
            },
        };
        let chunk_text = message
            .text()
            .filter(|text| features.chunked && text.len() > CHUNK_BYTES)
            .map(str::to_owned);
        if let Some(text) = chunk_text {
            if !state.write_chunked(&text, features.compressed).await? {
                return Ok(());
            }
        } else {
            if !state.drain_priority().await? || !state.emit(message).await? {
                return Ok(());
            }
            tokio::task::yield_now().await;
        }
    }
}

#[derive(Default)]
pub struct Decoder {
    bytes: Vec<u8>,
    total: usize,
    compressed: bool,
    paced: bool,
    received: u64,
    /// Chunk bytes arrived since the last credit was returned.
    credit_due: bool,
    stream: Option<StreamDecoder>,
}

impl Decoder {
    /// A decoder for a connection's negotiated pacing and stream compression.
    pub fn new(features: impl Into<Features>) -> Self {
        let features = features.into();
        Self {
            paced: features.paced,
            stream: features
                .stream
                .then(|| StreamDecoder(flate2::Decompress::new(false))),
            ..Self::default()
        }
    }

    pub fn text(&self, text: &str) -> Result<()> {
        ensure!(
            self.bytes.is_empty() || heartbeat(text) || (self.paced && overtakes(text)),
            "interleaved Machine data frame"
        );
        Ok(())
    }

    /// The credit to return for the chunks decoded so far, when paced. Send it
    /// as an urgent message after each chunk.
    pub fn credit<M: Message>(&mut self) -> Option<M> {
        // Streamed small frames are not chunk bytes and earn no credit.
        if !std::mem::take(&mut self.credit_due) {
            return None;
        }
        self.paced
            .then(|| M::pong([CREDIT_PREFIX, self.received.to_string().as_bytes()].concat()))
    }

    pub async fn chunk(
        &mut self,
        features: impl Into<Features>,
        bytes: &[u8],
    ) -> Result<Option<String>> {
        let features = features.into();
        ensure!(
            features.chunked,
            "Machine chunk transport was not negotiated"
        );
        ensure!(bytes.len() >= 9, "invalid Machine chunk size");
        let header = u32::from_be_bytes(bytes[..4].try_into()?);
        if header & STREAMED != 0 {
            let decoder = self
                .stream
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Machine stream compression was not negotiated"))?;
            ensure!(
                header & COMPRESSED == 0
                    && (header & !STREAMED) as usize == bytes.len() - 8
                    && bytes[4..8] == [0; 4],
                "invalid streamed Machine frame"
            );
            let text = decoder.frame(&bytes[8..])?;
            self.text(&text)?;
            return Ok(Some(text));
        }
        ensure!(bytes.len() <= CHUNK_BYTES + 8, "invalid Machine chunk size");
        let compressed = header & COMPRESSED != 0;
        ensure!(
            !compressed || features.compressed,
            "Machine compression was not negotiated"
        );
        let total = (header & !COMPRESSED) as usize;
        let offset = u32::from_be_bytes(bytes[4..8].try_into()?) as usize;
        ensure!(
            total <= MAX_BYTES && (total > CHUNK_BYTES || (compressed && total > 0)),
            "invalid Machine frame size"
        );
        ensure!(offset == self.bytes.len(), "out-of-order Machine chunk");
        if offset == 0 {
            self.total = total;
            self.compressed = compressed;
        }
        ensure!(
            total == self.total
                && compressed == self.compressed
                && offset + bytes.len() - 8 <= total,
            "invalid Machine chunk boundary"
        );
        self.bytes.extend_from_slice(&bytes[8..]);
        self.received += (bytes.len() - 8) as u64;
        self.credit_due = true;
        if self.bytes.len() != total {
            return Ok(None);
        }
        self.total = 0;
        let bytes = std::mem::take(&mut self.bytes);
        Ok(Some(String::from_utf8(if compressed {
            tokio::task::spawn_blocking(move || decompress(&bytes)).await??
        } else {
            bytes
        })?))
    }
}

#[cfg(test)]
mod tests;
