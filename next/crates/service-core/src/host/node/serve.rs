//! What a node answers. To its page it is the service: the same routes, bodies
//! and sign-in. It answers from its copy what the copy can tell, by the code of
//! the main, and passes on everything else. What it cannot answer itself is
//! never an error here: the main knows.
use super::{
    super::{Config, access, limits, now, page, requests, transfers},
    Main,
    check::{Checks, Counts},
    follow::{self, Followed},
    wire::Question,
};
use crate::{
    http,
    join::{Joined, facts::Store},
};
use anyhow::Result;
use aside::Mutex;
use axum::{
    Router,
    body::{Body, Bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use hyper::service::Service;
use node_wire::passing::Way;
use signin::SignIn;
use std::{
    os::unix::fs::DirBuilderExt,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

/// How old a state is, in milliseconds. Without it, it is the state of now.
const AGE: &str = "matrix-age";
/// So long the main may think before an earlier answer of it is shown. A good
/// line needs less. Whoever got the earlier one is told when it was wrong.
const THINKS: Duration = Duration::from_millis(600);
/// So long a sign-out waits for the main. It holds here before that.
const SIGNS_OUT: Duration = Duration::from_secs(3);
/// Pages are told so at most this often.
const TELLS_MS: u64 = 10_000;
const SILENT_MS: u64 = 8_000;
const KEPT: usize = 2 << 20;

struct Node {
    way: Way,
    auth: SignIn,
    store: Arc<Store>,
    /// Empty until the first copy is whole.
    here: OnceLock<Here>,
    /// When the pages were last told to read such answers again.
    told: AtomicU64,
    /// One waits for the line and tells them then.
    waits: AtomicBool,
    checked: Arc<Mutex<Counts>>,
}

/// At an answer of the main: it is not the one from before.
#[derive(Clone)]
struct Other;

struct Here {
    followed: Arc<Followed>,
    reads: Router,
}

pub(in crate::host) async fn application(
    cfg: &Config,
    main: &Main,
    stop: watch::Receiver<bool>,
) -> Result<Router> {
    let auth = SignIn::open(cfg.signin.clone())?.with_origins(cfg.additional_origins.clone())?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cfg.ledger)?;
    follow::clear(&cfg.ledger, &auth)?;
    let file = cfg.ledger.join(follow::STORE);
    let store = Store::open(&file).or_else(|e| {
        eprintln!("The state of the node is made anew: {e}");
        follow::leave(&cfg.ledger)?;
        follow::clear(&cfg.ledger, &auth)?;
        Store::open(&file)
    })?;
    let store = Arc::new(store);
    let catalog = Arc::new(cfg.catalog().await?);
    let node = Arc::new(Node {
        way: Way::new(&main.main, &main.credential, &cfg.public_name, &cfg.ledger)?,
        auth: auth.clone(),
        store: store.clone(),
        here: OnceLock::new(),
        told: AtomicU64::new(0),
        waits: AtomicBool::new(false),
        checked: Arc::default(),
    });
    // For every stream that is open here.
    let shut = Arc::new(watch::Sender::new(false));
    let reads = {
        let (scope, uploads, link) = (cfg.scope.clone(), cfg.uploads, cfg.link.is_some());
        let (owner, offers) = (cfg.signin.owner.clone(), cfg.offers());
        let kinds: Vec<_> = cfg.provider_kinds().collect();
        let (options, modes, profiles) =
            (cfg.session_options, cfg.access_modes, cfg.agent_profiles);
        let (auth, shut, facts) = (auth.clone(), shut.subscribe(), store.clone());
        move |journal: ledger::Journal| -> Result<(Router, Router, Joined, String)> {
            let mut service = Joined::new(journal, catalog, scope)
                .with_provider_kinds(kinds)
                .with_clock(now)
                .with_options(options)
                .with_modes(modes)
                .with_profiles(profiles)
                .with_offers(offers)
                .with_copy(facts);
            if uploads {
                service = service.with_uploads();
            }
            if link {
                service = service.with_link(&owner)?;
            }
            let mark = service.restore_mark()?;
            let reads = http::commands(service.clone())
                .merge(service.upload_routes())
                .merge(service.clone().read_routes().layer(axum::Extension(shut)));
            let plain = reads.clone();
            let reads = http::seen(http::marked(reads, mark.clone()), service.notices.clone());
            let reads = access::protect(auth, reads, || {});
            Ok((reads, plain, service, mark))
        }
    };
    let (own, directory) = (node.clone(), cfg.ledger.clone());
    let mut ends = stop.clone();
    let last = shut.clone();
    let (person, shadow) = (cfg.signin.owner.clone(), main.shadow);
    let work = async move {
        let copy = follow::first(&own.way, directory.clone()).await;
        let started = async {
            let directory = directory.clone();
            let journal = copy.journal();
            let (reads, plain, service, mark) = tasks::blocking(move || reads(journal)).await??;
            let followed = Arc::new(Followed::new(
                copy,
                own.store.clone(),
                service.notices.clone(),
                own.auth.clone(),
                directory,
                (service, mark),
                shut,
            )?);
            let look = followed.clone();
            tasks::blocking(move || look.look()).await??;
            let _ = own.here.set(Here {
                followed: followed.clone(),
                reads,
            });
            anyhow::Ok(Checks {
                followed,
                way: own.way.clone(),
                reads: plain,
                person,
                shadow,
                counts: own.checked.clone(),
            })
        };
        match started.await {
            Ok(checks) => {
                let followed = checks.followed.clone();
                tokio::select! {
                    () = followed.run(own.way.clone(), stop) => {}
                    () = checks.run() => {}
                }
            }
            // Reads and changes go on, only over the slow line. Seldom, because
            // each new copy fills that line.
            Err(e) => {
                eprintln!("The copy cannot be read, a new one comes in 10 minutes: {e}");
                clock::sleep(Duration::from_secs(600)).await;
                if follow::leave(&directory).is_ok() {
                    std::process::exit(1);
                }
            }
        }
    };
    tasks::spawn(async move {
        tokio::select! {
            _ = ends.changed() => {}
            () = work => {}
        }
        last.send_replace(true);
    });
    let room = limits::Room::new(&cfg.ledger);
    let own = node.clone();
    let router = Router::new()
        .route(
            "/healthz",
            axum::routing::get(async move || own.health(room.low())),
        )
        .fallback(async move |request: Request| node.answer(request).await);
    let (hosts, known) = (auth.clone(), auth.clone());
    let app = requests(
        || false,
        page::mount(router, cfg)?,
        cfg.uploads,
        move |headers| hosts.accepts_host(headers),
        move |req| known.identify(req.method(), req.headers()).map(drop),
    );
    let identify = move |req: &Request| auth.identify(req.method(), req.headers()).ok();
    let app = match cfg.link {
        Some(_) => transfers::limit(app, cfg.pack_reads, identify.clone()),
        None => app,
    };
    Ok(limits::Places::new().guard(app, move |req| identify(req).is_some()))
}

/// The reads that the code of this service answers from a ledger alone.
fn local(parts: &Parts, body: &[u8]) -> bool {
    match (&parts.method, parts.uri.path()) {
        (&Method::GET, path) => path == "/v1/me" || path.starts_with("/v1/uploads/"),
        (&Method::POST, crate::PATH) => {
            #[derive(serde::Deserialize)]
            struct Tagged {
                tag: String,
            }
            serde_json::from_slice(body).is_ok_and(|Tagged { tag }| {
                matches!(
                    &tag[..],
                    "list" | "history" | "reasons" | "drafts" | "read_reply"
                )
            })
        }
        (&Method::POST, path) => {
            matches!(
                path,
                "/v1/transcript" | "/v1/transcript/search" | "/v1/transcript/follow" | "/v1/watch"
            )
        }
        _ => false,
    }
}

/// The reads that are compared with those of the main. None of them waits.
pub(super) fn compared(asked: &Question) -> bool {
    match &asked.path[..] {
        "/v1/transcript" => true,
        crate::PATH => matches!(
            asked.body["tag"].as_str(),
            Some("list" | "history" | "drafts")
        ),
        _ => false,
    }
}

/// The highest number of a change that the page saw.
fn seen(parts: &Parts) -> u64 {
    (parts.headers.get(http::SEEN))
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .unwrap_or(0)
}

fn aged(mut answer: Response, age_ms: u64) -> Response {
    answer.headers_mut().insert(AGE, age_ms.into());
    answer
}

impl Node {
    fn health(&self, low: bool) -> Response {
        let here = self.here.get();
        let mut body = serde_json::json!({
            "node": true,
            "copy": self.here().is_some(),
            "age_ms": here.map(|h| h.followed.age_ms()),
            "checked": *self.checked.lock().unwrap_or_else(|e| e.into_inner()),
        });
        if low {
            body["storage_low"] = true.into();
        }
        axum::Json(body).into_response()
    }

    async fn answer(self: Arc<Self>, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        // The layer before has read it whole.
        let Ok(body) = axum::body::to_bytes(body, usize::MAX).await else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if parts.method == Method::POST && parts.uri.path() == signin::SIGN_OUT {
            return self.sign_out(parts, body).await;
        }
        let person = (self.auth.identify(&parts.method, &parts.headers)).is_ok();
        // The main may not know yet that this session ended here.
        if !person && parts.uri.path().starts_with("/v1/") && self.auth.has_left(&parts.headers) {
            return signin::Refusal::BadCredential.into_response();
        }
        let here = self.here().filter(|_| person && local(&parts, &body));
        let Some(here) = here else {
            return self.pass(parts, body, person).await;
        };
        let (reads, followed) = (here.reads.clone(), here.followed.clone());
        let seen = seen(&parts);
        if followed.notices.next() < seen {
            // The page saw more than is here. Whoever is first with it.
            let main = self.clone().pass(parts.clone(), body.clone(), false);
            tokio::select! {
                () = followed.notices.at_least(seen) => {}
                answer = main => return answer,
            }
        }
        let age = followed.age_ms();
        let request = Request::from_parts(parts.clone(), Body::from(body.clone()));
        let reads = hyper_util::service::TowerToHyperService::new(reads);
        let Ok(answer) = reads.call(request).await;
        if answer.status().is_success() {
            return aged(answer, age);
        }
        self.pass(parts, body, person).await
    }

    /// First here, where it is kept, then at the main. If that does not answer,
    /// the person is signed out all the same, and the line tells it later.
    async fn sign_out(self: Arc<Self>, parts: Parts, body: Bytes) -> Response {
        let (auth, headers) = (self.auth.clone(), parts.headers.clone());
        let here = tasks::blocking(move || auth.leave(&headers)).await;
        let main = self.ask(parts, body, None);
        let Ok(Ok(Some(here))) = here else {
            return main.await;
        };
        match clock::timeout(SIGNS_OUT, main).await {
            Ok(answer) if answer.status().is_success() => answer,
            _ => here,
        }
    }

    /// The main answers. Only what it said about a read before can take its
    /// place, and says how old it is.
    async fn pass(self: Arc<Self>, parts: Parts, body: Bytes, person: bool) -> Response {
        let followed = self.here().filter(|_| person).map(|h| h.followed.clone());
        let (Some(followed), Some(key)) = (followed, key(&parts, &body)) else {
            return self.ask(parts, body, None).await;
        };
        let (seen, ended) = (seen(&parts), StatusCode::BAD_GATEWAY);
        // It goes on behind, and the next question gets its answer.
        let mut asked = tasks::spawn(self.clone().ask(parts, body, Some(key.clone())));
        if followed.notices.next() < seen {
            // Such as an own change that the main took. Only a copy that has it
            // knows which earlier answers are without it.
            tokio::select! {
                () = followed.notices.at_least(seen) => {}
                answer = &mut asked => return answer.unwrap_or_else(|_| ended.into_response()),
            }
        }
        let Some((at, before)) = self.before(&key).await else {
            return asked.await.unwrap_or_else(|_| ended.into_response());
        };
        let patience = match followed.age_ms() > SILENT_MS {
            true => Duration::ZERO,
            false => THINKS,
        };
        let in_time = clock::timeout(patience, &mut asked).await;
        match in_time {
            Ok(Ok(answer)) if answer.status() != StatusCode::BAD_GATEWAY => return answer,
            Ok(_) => drop(tasks::spawn(self.correct(None))),
            Err(_) => drop(tasks::spawn(self.correct(Some(asked)))),
        }
        aged(before, now().saturating_sub(at))
    }

    /// A page got an earlier answer. It reads again once the main said something
    /// else, or can be asked again.
    async fn correct(self: Arc<Self>, asked: Option<tokio::task::JoinHandle<Response>>) {
        let answer = match asked {
            Some(asked) => asked.await.ok(),
            None => None,
        };
        let known = now();
        match answer.filter(|answer| answer.status() != StatusCode::BAD_GATEWAY) {
            Some(answer) if answer.extensions().get::<Other>().is_none() => return,
            Some(_) => {}
            None if self.waits.swap(true, Ordering::SeqCst) => return,
            None => loop {
                clock::sleep(Duration::from_secs(1)).await;
                if (self.here()).is_none_or(|h| h.followed.age_ms() < SILENT_MS) {
                    self.waits.store(false, Ordering::SeqCst);
                    break;
                }
            },
        }
        let told = self.told.load(Ordering::SeqCst);
        let wait = (told + TELLS_MS).saturating_sub(now());
        clock::sleep(Duration::from_millis(wait)).await;
        // One of several says it for all.
        let last = self.told.load(Ordering::SeqCst);
        if last > known
            || (self.told)
                .compare_exchange(last, now(), Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        if let Some(here) = self.here() {
            here.followed.notices.general_now();
        }
    }

    async fn ask(self: Arc<Self>, parts: Parts, body: Bytes, key: Option<String>) -> Response {
        let here = self.here().map(|h| h.followed.clone());
        let has = here.as_ref().map(|f| f.has());
        let asked = (now(), has.as_ref().map_or(0, |has| has.order));
        let changes = !parts.method.is_safe()
            && ["/v1/folders", "/v1/projects", "/v1/settings/"]
                .iter()
                .any(|path| parts.uri.path().starts_with(path));
        let answered = self.way.pass(parts, body, has.as_ref()).await;
        if changes {
            // Also when nobody knows what became of it.
            let store = self.store.clone();
            let _ = tasks::blocking(move || store.changed(now())).await;
        }
        let answered = match answered {
            Ok(answered) => answered,
            Err(status) => return status.into_response(),
        };
        if let (Some(news), Some(here)) = (answered.news, here) {
            here.with_answer(news).await;
        }
        match key {
            Some(key) if answered.read && answered.answer.status().is_client_error() => {
                let (store, mut answer) = (self.store.clone(), answered.answer);
                // Such as of something that was deleted.
                if matches!(
                    tasks::blocking(move || store.forget(&key)).await,
                    Ok(Ok(true))
                ) {
                    answer.extensions_mut().insert(Other);
                }
                answer
            }
            Some(key) if answered.read => self.keep(key, asked, answered.answer).await,
            _ => answered.answer,
        }
    }

    fn here(&self) -> Option<&Here> {
        (self.here.get()).filter(|h| h.followed.serves() && !self.way.refused())
    }

    async fn before(&self, key: &str) -> Option<(u64, Response)> {
        let (store, key) = (self.store.clone(), key.to_owned());
        let kept = tasks::blocking(move || store.answer(&key, now())).await;
        let (at, kept) = kept.ok()?.ok()??;
        let (kind, body) = kept.split_at_checked(*kept.first()? as usize + 1)?;
        let mut answer = Body::from(body.to_vec()).into_response();
        let kind = HeaderValue::from_bytes(&kind[1..]).ok()?;
        answer.headers_mut().insert(header::CONTENT_TYPE, kind);
        let private = HeaderValue::from_static("no-store");
        answer.headers_mut().insert(header::CACHE_CONTROL, private);
        Some((at, answer))
    }

    async fn keep(&self, key: String, asked: (u64, u64), answer: Response) -> Response {
        let Some(kind) = can_keep(&answer) else {
            return answer;
        };
        let (parts, body) = answer.into_parts();
        let Ok(body) = axum::body::to_bytes(body, KEPT).await else {
            return StatusCode::BAD_GATEWAY.into_response();
        };
        let mut kept = vec![kind.len() as u8];
        kept.extend(kind.as_bytes());
        kept.extend(&body);
        let store = self.store.clone();
        let other = tasks::blocking(move || {
            let before = store.answer(&key, now()).ok().flatten();
            let _ = store.keep(&key, asked.0, asked.1, &kept);
            before.is_none_or(|(_, before)| before != kept)
        });
        let mut answer = Response::from_parts(parts, body.into());
        if !matches!(other.await, Ok(false)) {
            answer.extensions_mut().insert(Other);
        }
        answer
    }
}

/// The type of an answer that may be shown again.
fn can_keep(answer: &Response) -> Option<HeaderValue> {
    let of = |name| answer.headers().get(name);
    let size = of(header::CONTENT_LENGTH)?.to_str().ok()?;
    let may = answer.status() == StatusCode::OK
        && size.parse::<usize>().is_ok_and(|size| size <= KEPT)
        && of(header::SET_COOKIE).is_none()
        && of(header::CONTENT_ENCODING).is_none();
    of(header::CONTENT_TYPE)
        .filter(|kind| may && kind.len() < 200)
        .cloned()
}

/// Whose earlier answer may be shown while the main thinks or is away. The page
/// reads each of them again by itself, and nothing here tells of a file. All
/// else waits for the main: a page cannot tell an old file from the one of now.
const EARLIER: [&str; 6] = [
    "/v1/folders",
    "/v1/projects",
    "/v1/settings/layout",
    "/v1/settings/machines",
    "/v1/settings/providers",
    "/v1/settings/usage",
];

/// The same question of the same person from a page that reads the same.
fn key(parts: &Parts, body: &[u8]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let path = parts.uri.path_and_query()?.as_str();
    if parts.method != Method::GET || !EARLIER.contains(&parts.uri.path()) {
        return None;
    }
    let mut hash = Sha256::new();
    let mut part = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    part(parts.method.as_str().as_bytes());
    part(path.as_bytes());
    part(body);
    let reads = |headers: &HeaderMap| headers.get("matrix-reads").cloned();
    part(reads(&parts.headers).as_ref().map_or(b"", |v| v.as_bytes()));
    Some(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_from_a_machine_waits_for_the_main() {
        let kept = |method: &str, path: &str| {
            // Only the routes themselves are written out in the sources.
            let uri = ["", "v1", path].join("/");
            let request = Request::builder().method(method).uri(uri);
            let (parts, _) = request.body(()).expect("request").into_parts();
            key(&parts, b"{}").is_some()
        };
        assert!(kept("GET", "projects") && kept("GET", "settings/usage?a=b"));
        assert!(!kept("POST", "folders"), "a change");
        for path in ["file", "diff", "tree", "files", "changes", "side/read"] {
            assert!(!kept("POST", path), "{path}");
        }
        for path in ["reviews/read", "repository/patch", "children/read", "pulls"] {
            assert!(!kept("POST", path), "{path}");
        }
        assert!(!kept("GET", "drafts/library") && !kept("GET", "images/a"));
    }
}
