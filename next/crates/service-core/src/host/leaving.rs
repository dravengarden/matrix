//! What happens to a request whose client has left. An accepted write runs to
//! its end, so that its repeat finds the receipt. A read, a stream and an
//! upgrade are only for their client: dropping them gives back what they hold,
//! such as the display of a browser or a place for a question to a Machine.
use axum::http::Method;

/// The reads that carry their question in a body. A route that is not named
/// here counts as a write, because a lost write is worse than a late read.
/// `/v1/commands` tells its own reads apart.
const READS: [&str; 27] = [
    "/v1/activity",
    "/v1/cache",
    "/v1/calls/hidden",
    "/v1/changes",
    "/v1/children/lookup",
    "/v1/children/read",
    "/v1/diff",
    "/v1/documents",
    "/v1/extensions",
    "/v1/file",
    "/v1/files",
    "/v1/linked",
    "/v1/pins/list",
    "/v1/pins/read",
    "/v1/pulls",
    "/v1/repository/commit",
    "/v1/repository/explain",
    "/v1/repository/file-blob",
    "/v1/repository/log",
    "/v1/repository/patch",
    "/v1/reviews/read",
    "/v1/side/read",
    "/v1/transcript",
    "/v1/transcript/follow",
    "/v1/transcript/search",
    "/v1/tree",
    "/v1/watch",
];

pub(super) fn ends_with_client(method: &Method, path: &str) -> bool {
    // A further account has the same routes below its own name.
    let path = path
        .strip_prefix("/accounts/")
        .and_then(|rest| rest.find('/').map(|at| &rest[at..]))
        .unwrap_or(path);
    // Every upgrade is a GET.
    method.is_safe() || READS.contains(&path)
}
