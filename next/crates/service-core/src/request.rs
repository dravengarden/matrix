//! What the handler of one HTTP/1 request tells the connection that serves it.
use tokio::sync::watch;

// Hyper can discard its response future on a peer reset. Keep the one HTTP/1
// request here so a write, its admission permits and trace survive that cut.
pub type Reply = Result<axum::response::Response, std::convert::Infallible>;
pub struct Http {
    pub stop: watch::Receiver<bool>,
    /// From the admission until the whole answer exists, packed if it will be.
    pub running: watch::Sender<bool>,
    /// Goes on without its client. Everything else ends with it.
    pub write: std::cell::Cell<bool>,
    pub pending: std::cell::Cell<Option<futures_util::future::BoxFuture<'static, Reply>>>,
}

tokio::task_local! {
    pub static HTTP: Http;
}

/// For a handler that learns only from the body that it changes nothing.
pub fn only_reads() {
    let _ = HTTP.try_with(|h| h.write.set(false));
}
