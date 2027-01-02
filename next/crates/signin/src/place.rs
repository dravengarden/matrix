//! The same session at a place near the person. The place passes requests on to
//! this service under a name below its own, where `__Host-session` never goes.
//! So the browser gets the same token once more in a cookie for both names. It
//! is one session: who signs out here is signed out at the place at once.
use crate::{Refusal, SESSION_COOKIE, SignIn, Who, cookies};
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};

/// `POST` lets this browser use the place with the session it has here.
pub const PLACE: &str = "/v1/place";
const COOKIE: &str = "__Secure-place";

impl SignIn {
    /// Only for a service that names a place.
    pub fn place_routes(&self) -> Router {
        Router::new()
            .route(PLACE, post(enter))
            .with_state(self.clone())
    }
}

async fn enter(State(signin): State<SignIn>, headers: HeaderMap) -> Result<Response, Refusal> {
    // The place stands below the first name only.
    if signin.address(&headers)? != signin.0.config.public_origin {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let Who::Person { .. } = signin.identify(&Method::POST, &headers)? else {
        return Err(Refusal::BadCredential);
    };
    let sessions = cookies(&headers, SESSION_COOKIE)?;
    let [token] = sessions.as_slice() else {
        return Err(Refusal::BadCredential);
    };
    // Exactly as long as the session itself.
    let left = signin
        .0
        .person(&signin.0.config.public_origin, token)?
        .expires
        .saturating_sub(signin.0.now());
    let mut response = (
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, "no-store")],
    )
        .into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, cookie(&signin, token, left)?);
    Ok(response)
}

/// The sessions that a browser shows here for the place. Usually the one of
/// `SESSION_COOKIE`, or an older one.
pub(crate) fn shown(headers: &HeaderMap) -> Result<Vec<String>, Refusal> {
    cookies(headers, COOKIE)
}

/// Takes the cookie of the place away, from a browser that has one.
pub(crate) fn clear(
    signin: &SignIn,
    headers: &HeaderMap,
    response: &mut Response,
) -> Result<(), Refusal> {
    if !shown(headers)?.is_empty() {
        response
            .headers_mut()
            .append(header::SET_COOKIE, cookie(signin, "", 0)?);
    }
    Ok(())
}

fn cookie(signin: &SignIn, value: &str, seconds: u64) -> Result<HeaderValue, Refusal> {
    let origin = url::Url::parse(&signin.0.config.public_origin)
        .map_err(|_| Refusal::Unavailable("public origin"))?;
    let name = origin
        .host_str()
        .ok_or(Refusal::Unavailable("public origin"))?;
    HeaderValue::from_str(&format!(
        "{COOKIE}={value}; Domain={name}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={seconds}"
    ))
    .map_err(|_| Refusal::Unavailable("cookie"))
}
