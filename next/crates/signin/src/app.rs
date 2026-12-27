//! The external browser proves identity. Only the app holding the verifier
//! can create a session, and only on the origin that initiated sign-in.
use super::*;
use crate::{
    generated::{AppExchange, SignInQuery},
    store::digest,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::time::Instant;

const LIFETIME: u64 = 60;
const INVALID: Refusal = Refusal::SignIn("invalid or expired app sign-in");

pub(super) struct Grant {
    subject: String,
    origin: String,
    challenge: [u8; 32],
    issued: u64,
    since: Instant,
}

impl Grant {
    fn current(&self, now: u64) -> bool {
        now.checked_sub(self.issued)
            .is_some_and(|age| age < LIFETIME)
            && self.since.elapsed().as_secs() < LIFETIME
    }
}

pub(super) fn check_link(link: &str) -> Result<(), Error> {
    if link.len() <= 2048
        && !link.contains('*')
        && let Ok(url) = url::Url::parse(link)
        && url.as_str() == link
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
    {
        return Ok(());
    }
    Err(Error::new(
        "app_return",
        "expected a fixed HTTPS app link without credentials, query or fragment",
    ))
}

pub(super) fn challenge(config: &Config, query: SignInQuery) -> Result<Option<[u8; 32]>, Refusal> {
    match (query.app.as_deref(), query.challenge) {
        (None, None) => Ok(None),
        (Some("1"), Some(encoded)) if config.app_return.is_some() => {
            let hash = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| INVALID)?;
            Ok(Some(hash.try_into().map_err(|_| INVALID)?))
        }
        _ => Err(INVALID),
    }
}

impl Inner {
    pub(super) fn return_to_app(
        &self,
        origin: &str,
        challenge: [u8; 32],
        subject: String,
    ) -> Result<Response, Refusal> {
        let link = self.config.app_return.as_ref().ok_or(INVALID)?;
        let code = Secret::random().map_err(|_| Refusal::Unavailable("random numbers"))?;
        let response = redirect(
            &format!("{link}#code={}", code.expose()),
            [set_cookie(PENDING_COOKIE, "", 0)?],
        )?;
        let mut starts = self.starts();
        let issued = (self.clock)();
        starts.apps.retain(|_, g| g.current(issued));
        if starts.apps.len() >= MAX_STARTS {
            return Err(Refusal::Unavailable("too many app returns"));
        }
        starts.apps.insert(
            digest(code.expose()),
            Grant {
                origin: origin.into(),
                subject,
                challenge,
                issued,
                since: Instant::now(),
            },
        );
        Ok(response)
    }

    fn redeem(&self, origin: &str, body: AppExchange) -> Result<String, Refusal> {
        let verifier = zeroize::Zeroizing::new(body.verifier);
        if !(43..=128).contains(&verifier.len())
            || !verifier
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
        {
            return Err(INVALID);
        }
        let key = digest(&body.code);
        let challenge = Sha256::digest(verifier.as_bytes());
        // Check and consume under the same lock before opening any session.
        let mut starts = self.starts();
        let grant = starts.apps.get(&key).ok_or(INVALID)?;
        if grant.origin != origin
            || !grant.current((self.clock)())
            || !bool::from(grant.challenge.ct_eq(&challenge[..]))
        {
            return Err(INVALID);
        }
        Ok(starts.apps.remove(&key).ok_or(INVALID)?.subject)
    }
}

pub(super) fn problem(status: StatusCode, reason: &'static str) -> Response {
    private((status, axum::Json(serde_json::json!({"reason":reason}))).into_response())
}

pub(super) async fn exchange(
    State(signin): State<SignIn>,
    headers: HeaderMap,
    body: Result<axum::Json<AppExchange>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, Refusal> {
    if !signin.origin(&headers)? {
        return Err(Refusal::WrongOrigin);
    }
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(Refusal::BadCredential);
    }
    let origin = signin.address(&headers)?;
    let Ok(axum::Json(body)) = body else {
        return Ok(problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "expected app code and verifier",
        ));
    };
    let Ok(subject) = signin.0.redeem(origin, body) else {
        return Ok(problem(
            StatusCode::CONFLICT,
            "invalid or expired app sign-in",
        ));
    };
    let cookie = signin
        .0
        .session_cookie(signin.0.scope(origin).into(), subject, &headers)
        .await?;
    Ok(private(
        (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response(),
    ))
}
