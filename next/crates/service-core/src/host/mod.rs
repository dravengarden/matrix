//! Process boundary. The join owns all session decisions.
mod access;
pub mod account_names;
mod activity;
mod browser;
mod call_asks;
mod call_stop;
pub mod mcp;
use mcp::calls;
mod checkout;
mod checks;
mod config;
pub(crate) mod everyday;
pub mod extension;
mod files;
mod flush;
mod folders;
mod leaving;
mod limits;
mod link;
mod node;
mod reviews;
mod side;
mod skills;
mod translation;
mod trash;
pub use access::credential;
#[cfg(any(test, feature = "claude-open"))]
pub use access::protect;
pub use config::Config;
pub use storage::check_signed_out;
pub(crate) use translation::{forget_pin, forget_session, install_reader_schema};
mod machine;
mod pack;
mod page;
pub mod pages;
mod proof;
mod push;
mod storage;
mod strain;
pub(crate) use storage::{ROUTES_SCHEMA, UPGRADE_SCHEMA, login::Binding};
pub use strain::runtime;
mod transfers;
mod trust;
mod updates;
mod vital;

use crate::{
    http::{self, Caller},
    join::Joined,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::Request,
    http::StatusCode,
    middleware::{self, Next},
    response::IntoResponse,
};
use ledger::Journal;
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::watch;

fn now() -> u64 {
    clock::wall()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub async fn initialize(cfg: &Config) -> Result<()> {
    initialize_with(cfg, async { cfg.catalog().await.map(drop) }).await
}
/// The same with a check of its own for the Packs. A test that starts the
/// service right after this has them checked there.
#[doc(hidden)]
pub async fn initialize_with(cfg: &Config, packs: impl Future<Output = Result<()>>) -> Result<()> {
    signin::SignIn::open(cfg.signin.clone())?;
    packs.await?;
    let _journal = Journal::create(&cfg.ledger, &cfg.witness)?;
    trust::Keys::initialize(cfg)
}

/// Numbers kept free above the newest one in a restored copy. The lost service
/// issued some after that copy was made, at most a few thousand in an hour.
const LOST_NUMBERS: u64 = 1_000_000;

/// One-time import of an older backup without a publication digest.
pub fn check_backup(path: &Path) -> Result<()> {
    Journal::check_backup(path, crate::join::restored::check)
}

/// The first opening of a backup on a host without any earlier state. The
/// ledger file already lies in its directory. It stays blocked, so nothing
/// is sent. Sign-in starts empty and every Machine has to enrol again.
pub async fn restore(cfg: &Config) -> Result<String> {
    // The checks come first, so a refusal leaves nothing behind.
    ensure!(
        !holds_files(&cfg.signin.state_dir)?,
        "the sign-in directory is not empty"
    );
    ensure!(
        trust::Keys::absent(cfg)?,
        "the registry of the Machines exists"
    );
    cfg.catalog().await?;
    let db = Journal::restore_checked(&cfg.ledger, &cfg.witness, crate::join::restored::check)?;
    trust::Keys::initialize(cfg)?;
    signin::SignIn::open(cfg.signin.clone())?;
    newest(&db)
}

/// An old sign-in or the right of an agent could come back with a file there.
fn holds_files(dir: &Path) -> Result<bool> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || holds_files(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// After a person made sure that the lost service cannot come back. The old
/// numbers are never issued again, and nothing that waited acts by itself.
pub async fn release_restored(cfg: &Config) -> Result<String> {
    let db = Journal::open(&cfg.ledger, &cfg.witness)?;
    ensure!(db.needs_review(), "the ledger is not blocked");
    let floor = crate::join::restored::highest(&db)?
        .checked_add(LOST_NUMBERS)
        .context("sequence exhausted")?;
    crate::join::restored::release(&db, &cfg.signin.owner, floor, now())?;
    newest(&db)
}

/// Takes over what the old Matrix knew of agents, folders and the usage bar. The
/// service is stopped for it, because only one process may write the ledger.
pub fn carry(cfg: &Config, step: &str, plan: &Path) -> Result<Vec<String>> {
    use crate::join::profiles::carry::{Step, run};
    let step = match step {
        "check" => Step::Check,
        "apply" => Step::Apply,
        "back" => Step::Back,
        _ => anyhow::bail!("expected check, apply or back"),
    };
    let plan = serde_json::from_slice(&fs::read(plan)?).context("invalid plan")?;
    let db = Journal::open(&cfg.ledger, &cfg.witness)?;
    ensure!(!db.needs_review(), "the ledger is blocked");
    if step == Step::Check {
        db.read_with(|tx| run(tx, &cfg.signin.owner, &plan, step))
    } else {
        db.write_with(|tx| run(tx, &cfg.signin.owner, &plan, step))
    }
}

fn newest(db: &Journal) -> Result<String> {
    let known = db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='service_activity')",
            [],
            |r| r.get::<_, bool>(0),
        )?)
    })?;
    let (sessions, changed) = if known {
        db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT count(*),coalesce(max(changed),0) FROM service_activity",
                [],
                |r| Ok((r.get::<_, u64>(0)?, r.get::<_, u64>(1)?)),
            )?)
        })?
    } else {
        (0, 0)
    };
    Ok(
        serde_json::json!({"blocked":db.needs_review(),"sessions":sessions,"last_change_ms":changed})
            .to_string(),
    )
}

async fn application(
    enter: mcp::Enter,
    cfg: &Config,
    db: Journal,
    stop: watch::Receiver<bool>,
) -> Result<(Router, Arc<machine::Machines>, signin::SignIn)> {
    let room = limits::Room::new(&cfg.ledger);
    let auth =
        signin::SignIn::open(cfg.signin.clone())?.with_origins(cfg.additional_origins.clone())?;
    let catalog = Arc::new(cfg.catalog().await?);
    if !db.needs_review() {
        Joined::install_events(&db)?;
        let offers = cfg.offers();
        if offers.agent_create {
            db.write_with(crate::join::control::routes::install)?;
        }
        if offers.installs {
            db.write_with(crate::join::control::installs::install)?;
        }
        if offers.renewal {
            db.write_with(crate::join::renewal::install)?;
        }
        if offers.delete_permanently || offers.empty_trash {
            db.write_with(crate::join::project::install_cleanup)?;
        }
    }
    let push = if db.needs_review() {
        None
    } else {
        cfg.push
            .as_ref()
            .map(|c| {
                session_push::Push::open(db.clone(), c, &push::scope(&cfg.signin, &cfg.service_id)?)
            })
            .transpose()?
    };
    // Restore the selected Pack before recovery can pin it for a turn.
    let selection = updates::prepare(cfg, catalog.clone()).await?;
    let pins = extension::Catalog::prepare(cfg, &db);
    let timings = cfg
        .timings
        .clone()
        .map(|socket| timings::Timings::start(socket, ledger::spent));
    strain::tell(&db, timings.clone());
    let traces = timings.clone().map(crate::join::traces::Traces::new);
    let (service, peers, account) = storage::connect(
        (push.clone(), enter),
        cfg,
        db.clone(),
        catalog,
        stop.clone(),
        &pins,
        traces,
    )?;
    if let Some(timings) = &timings {
        // The sampler never ends by itself, and the Machines hold the signal
        // of the stop. With them it would hold up every stop until its limit.
        let machines = Arc::downgrade(&peers);
        let (journal, room) = (db.clone(), room.clone());
        timings.sample(move || {
            let away = machines.upgrade().map(|m| m.away()).unwrap_or_default();
            let online = away.values().filter(|since| since.is_none()).count();
            let mut all = vec![
                ("machines", away.len() as u64),
                ("machines_online", online as u64),
            ];
            let log = journal.log();
            all.push(("ledger_log_bytes", log.bytes));
            all.push((
                "ledger_read_ms",
                u64::try_from(log.read.took.as_millis()).unwrap_or(u64::MAX),
            ));
            if let Ok(Some(at)) = journal.last_backup_ms() {
                all.push(("backup_age_ms", timings::now_ms().saturating_sub(at)));
            }
            all.extend(room.sizes());
            all
        });
    }
    let full = room.clone();
    let service = service.with_storage(move || full.low());
    let device = push.clone();
    let notifications = if let Some(sender) = push {
        let routes = push::routes(sender.clone(), cfg.notification_choices, auth.clone()).merge(
            push::presence(sender.clone(), service.clone(), cfg.signin.owner.clone()),
        );
        tasks::spawn(sender.run(stop.clone()));
        routes
    } else {
        Router::new()
    };
    if cfg.cache_renewal && !db.needs_review() {
        tasks::spawn(service.clone().read_conversations(stop.clone()));
    }
    let hosts = auth.clone();
    let mut browser_end = Router::new();
    if cfg.settings_sign_out_all && !db.needs_review() {
        let journal = db.clone();
        let person = service.clone();
        browser_end = auth.all_browsers(move || end_browsers(&person, &journal));
    }
    let cfg_uploads = cfg.uploads;
    let blocked = db.needs_review();
    let routes = peers.clone().routes();
    let files = files::routes(service.clone(), peers.clone())
        .merge(checkout::routes(service.clone(), peers.clone()))
        .merge(checks::routes(service.clone(), peers.clone())?);
    let widgets = cfg.agent_widgets && cfg.agent_calls.is_some_and(|p| p.mode != calls::Mode::List);
    let (browser, pictures) = if blocked {
        Default::default()
    } else {
        browser::routes(cfg, peers.clone(), stop.clone())?
    };
    let activity = activity::routes(cfg, service.clone(), peers.clone());
    let side = side::routes(cfg, service.clone(), peers.clone());
    let folders = folders::routes(service.clone(), cfg.folders && !blocked);
    let deletes = trash::offered(cfg) && !blocked;
    let trash = trash::routes(service.clone(), peers.clone(), deletes);
    if deletes {
        trash::run(
            cfg,
            service.clone(),
            peers.clone(),
            auth.clone(),
            stop.clone(),
        );
    }
    let extensions = extension::routes(
        cfg,
        peers.clone(),
        auth.clone(),
        db.clone(),
        pins,
        service.clone(),
        stop.clone(),
    )?;
    let machines = peers.clone();
    tasks::spawn(service.clone().look_at_records(stop.clone()));
    let vital = vital::Vital::watch(db.clone(), stop.clone());
    let away = peers.clone();
    let health = vital::route(
        vital,
        service.clone(),
        move || away.away(),
        move || room.low(),
    );
    let person = service.clone();
    let left = move || person.person_left();
    // Put the fallback behind the same guard as commands, including unknown paths.
    let browsers = if cfg.settings_security {
        auth.browser_inventory()
    } else {
        Router::new()
    };
    let mark = service.restore_mark()?;
    let api = http::commands(service.clone())
        .merge(browsers)
        .merge(extensions)
        .merge(service.upload_routes())
        .merge(service.explain_routes(cfg.review_explain && cfg.fork))
        .merge(reviews::routes(cfg, service.clone()))
        .merge(call_asks::routes(cfg, service.clone(), stop.clone()))
        .merge(call_stop::routes(cfg, service.clone()))
        .merge(service.visibility_routes(cfg.call_clear && cfg.call_view))
        .merge(service.linked_routes(cfg.create_context))
        .merge(service.delegated_routes())
        .merge(service.renewal_routes(cfg.cache_renewal))
        .merge(service.handoff_routes(!blocked))
        .merge(service.pin_routes(cfg.message_pins))
        .merge(service.artifact_routes(widgets || !cfg.image_generations.is_empty()))
        .merge(service.widget_routes(widgets))
        .merge(service.lease_routes(cfg.queue_lease))
        .merge(service.delivery_policy_routes(cfg.delivery_policy))
        .merge(service.draft_order_routes(cfg.drafts && cfg.draft_order))
        .merge(service.transfer_routes(cfg.drafts && cfg.move_draft))
        .merge(service.timer_routes(cfg.drafts && cfg.schedule_draft))
        .merge(service.automation_routes(
            cfg.settings_automations && cfg.access_modes,
            auth.clone(),
            cfg.signin.owner.clone(),
        ))
        .merge(service.library_routes(cfg.draft_library))
        .merge(service.child_routes(cfg.worker_subagents))
        .merge(service.document_routes(cfg.documents && cfg.message_pins))
        .merge(
            service
                .tools_routes(cfg.tools_enabled(), cfg.session_memory)
                .layer(axum::Extension(auth.clone())),
        )
        .merge(
            service
                .clone()
                .read_routes()
                .layer(axum::Extension(stop.clone())),
        )
        .merge(files)
        .merge(browser)
        .merge(activity)
        .merge(side)
        .merge(folders)
        .merge(trash)
        .merge(account.layer(axum::Extension(auth.clone())))
        .merge(notifications)
        .merge(timings.as_ref().map(reports).unwrap_or_default())
        .fallback(|| async { StatusCode::NOT_FOUND });
    let pages = pages::Pages::offer(&api, &machines);
    let api = http::seen(http::marked(api, mark), service.notices.clone());
    let doors = access::protect(auth.clone(), api, left);
    let doors = match device {
        Some(push) => push::forget_on_sign_out(push, auth.clone(), doors),
        None => doors,
    };
    // They live as long as the page itself.
    let doors = doors.layer(axum::Extension(pages));
    let router = doors
        .merge(browser_end)
        .merge(routes)
        .merge(pictures)
        .merge(health);
    let feed = match cfg.role {
        node::Role::Main { nodes: true } if !blocked => Some(node::feed::Feed::start(
            &db,
            service.clone(),
            auth.clone(),
            cfg.signin.owner.clone(),
            stop.clone(),
        )?),
        _ => None,
    };
    let guard = auth.clone();
    let admission = machines.clone();
    let app = requests(
        move || admission.draining(),
        updates::mount(router, cfg, selection, stop)?,
        cfg_uploads,
        move |headers| hosts.accepts_host(headers),
        move |req| guard.identify(req.method(), req.headers()).map(drop),
    );
    let login = auth.clone();
    let identify = move |req: &Request| auth.identify(req.method(), req.headers()).ok();
    let app = if cfg.link.is_some() {
        transfers::limit(app, cfg.pack_reads, identify.clone())
    } else {
        app
    };
    let app = limits::Places::new().guard(app, move |req| identify(req).is_some());
    let app = match timings {
        Some(timings) => timings.watch(app),
        None => app,
    };
    Ok((
        match feed {
            Some(feed) => feed.around(app),
            None => app,
        },
        machines,
        login,
    ))
}

/// What the page of the signed-in person measured, and whether it arrives.
fn reports(timings: &timings::Timings) -> Router {
    let told = timings.clone();
    let timings = timings.clone();
    let take = move |axum::Extension(who): axum::Extension<Caller>,
                     arrived: Option<axum::Extension<timings::Arrived>>,
                     headers: axum::http::HeaderMap,
                     body: axum::body::Bytes| {
        let status = match who {
            Caller::Person { .. } => timings.report(arrived.map(|at| at.0), &headers, &body),
            Caller::AgentSession { .. } => StatusCode::FORBIDDEN,
        };
        std::future::ready(status)
    };
    let status = move |axum::Extension(who): axum::Extension<Caller>| {
        std::future::ready(match who {
            Caller::Person { .. } => Json(told.status()).into_response(),
            Caller::AgentSession { .. } => StatusCode::FORBIDDEN.into_response(),
        })
    };
    Router::new().route(timings::PATH, axum::routing::post(take).get(status))
}

/// Every route of the application as `timings` names it, next to the original.
#[cfg(feature = "test-fixture")]
pub async fn recorded_routes(cfg: &Config, enter: mcp::Enter) -> Result<Vec<(String, String)>> {
    let db = Journal::open(&cfg.ledger, &cfg.witness)?;
    let (_shutdown, stop) = watch::channel(false);
    let (app, _, _) = application(enter, cfg, db, stop).await?;
    // The router tells its paths only here.
    let text = format!("{app:?}");
    let quoted = text.split('"').skip(1).step_by(2);
    Ok(quoted
        .filter(|path| path.starts_with('/'))
        .map(|path| (path.to_owned(), timings::recorded(path)))
        .collect())
}

/// `known` is the decision of the guard inside, asked before a large body. The
/// guard asks again when the body is here.
fn requests(
    draining: impl Fn() -> bool + Clone + Send + Sync + 'static,
    router: Router,
    uploads: bool,
    accepts: impl Fn(&axum::http::HeaderMap) -> bool + Clone + Send + Sync + 'static,
    known: impl Fn(&Request) -> Result<(), signin::Refusal> + Clone + Send + Sync + 'static,
) -> Router {
    router.layer(middleware::from_fn(move |req: Request, next: Next| {
        let draining = draining.clone();
        let valid = accepts(req.headers());
        let known = known.clone();
        async move {
            if !valid {
                return StatusCode::MISDIRECTED_REQUEST.into_response();
            }
            let path = req.uri().path();
            let max = if uploads && path.starts_with("/v1/uploads/") {
                crate::join::uploads::LIMIT
            } else if path.ends_with(crate::PATH)
                || matches!(path, "/v1/commands/retry" | "/v1/drafts/time")
            {
                crate::http::COMMAND_LIMIT
            } else if matches!(
                path,
                "/v1/drafts/library/mutations" | "/v1/drafts/library/session/change"
            ) {
                16 * 1024 * 1024
            } else if path == "/v1/drafts/library/purge" {
                256 * 1024
            } else if path == translation::DOCUMENTS {
                translation::DOCUMENT_LIMIT
            } else if path == folders::PATH {
                folders::LIMIT
            } else if path == trash::PATH {
                trash::LIMIT
            } else {
                STRANGER
            };
            let refused = if max > STRANGER {
                known(&req).err()
            } else {
                None
            };
            let max = if refused.is_some() { STRANGER } else { max };
            let deadline = if limits::for_machines(path) {
                Some(transfers::Deadline::Fixed(MACHINE_BODY))
            } else {
                req.extensions().get().copied()
            };
            let (parts, body) = req.into_parts();
            let bytes = match transfers::read(body, max, deadline).await {
                Ok(data) => data,
                // What the guard would have said of the whole body.
                Err(StatusCode::PAYLOAD_TOO_LARGE) if let Some(refusal) = refused => {
                    return refusal.into_response();
                }
                Err(status) => return status.into_response(),
            };
            // A slow upload has no effect yet. Once admitted, let a handler
            // finish its write even when the client stops reading.
            if draining() || HTTP.try_with(|h| *h.stop.borrow()).unwrap_or(false) {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            let write = !leaving::ends_with_client(&parts.method, parts.uri.path());
            let _ = HTTP.try_with(|h| {
                h.write.set(write);
                h.running.send_replace(true);
            });
            next.run(Request::from_parts(parts, bytes.into())).await
        }
    }))
}

const BODY: Duration = Duration::from_secs(30);
/// An enrolment is small, and its sender has not proved anything yet.
const MACHINE_BODY: Duration = Duration::from_secs(3);
/// The largest body that is kept for a caller who is not identified.
const STRANGER: usize = 65536;
const HEADERS: Duration = Duration::from_secs(75);

pub async fn serve(cfg: Config, enter: mcp::Enter) -> Result<()> {
    let listen = cfg.listen;
    serve_at(cfg, enter, || async move {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        let listener = tokio::net::TcpListener::bind(listen).await?;
        Ok((listener, async move {
            term.recv().await;
        }))
    })
    .await
}

/// The whole service behind a door that its caller opens when all is ready:
/// where clients come in, and what ends it.
pub async fn serve_at<L, E, F>(
    mut cfg: Config,
    enter: mcp::Enter,
    open: impl FnOnce() -> F,
) -> Result<()>
where
    F: Future<Output = Result<(L, E)>>,
    L: axum::serve::Listener<Addr: std::fmt::Display>,
    E: Future<Output = ()>,
{
    let began = clock::Instant::now();
    if let node::Role::Node(main) = &cfg.role {
        let (shutdown, stop) = watch::channel(false);
        let app = node::serve::application(&cfg, main, stop).await?;
        let (mut listener, end) = open().await?;
        println!("{}", listener.local_addr()?);
        accept(&mut listener, std::pin::pin!(end), app, &shutdown).await;
        drain(shutdown).await;
        return Ok(());
    }
    ensure!(cfg.witness.is_file(), "missing witness");
    everyday::report();
    cfg.everyday = everyday::Everyday::read(&cfg.ledger)?;
    cfg.everyday.watch(&cfg.ledger);
    let db = Journal::open(&cfg.ledger, &cfg.witness)?;
    let ledger = db.clone();
    let (shutdown, stop) = watch::channel(false);
    let (app, machines, login) = application(enter, &cfg, db.clone(), stop.clone()).await?;
    let app = machines.fence(&cfg.ledger, app, login)?;
    let (mut listener, end) = open().await?;
    let mut end = std::pin::pin!(end);
    let mut request =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1())?;
    if let Some(timings) = machines.timings() {
        // The mark for a comparison of before and after.
        timings.note(
            "service.started",
            false,
            &[("packed_reads", if cfg.pack_reads { "on" } else { "off" })],
            &[("duration_ms", began.elapsed().as_millis() as u64)],
        );
    }
    let notes = machines.timings().cloned();
    let mut stopping = stop;
    tasks::spawn(async move {
        let directory = cfg.backup;
        let room = limits::Room::new(&cfg.ledger);
        let mut hourly = backup_schedule();
        loop {
            tokio::select! {
                biased;
                _ = stopping.changed() => return,
                _ = request.recv() => {},
                _ = hourly.tick() => {},
            }
            let (since, mut bytes) = (clock::Instant::now(), 0);
            let result = if let Some(needed) = room.for_a_copy() {
                let note = directory.join("room");
                if std::fs::read_to_string(&note).ok() != Some(needed.to_string())
                    && std::fs::write(&note, needed.to_string()).is_err()
                {
                    eprintln!("local ledger backup cannot say how much room it needs");
                }
                if !room.has(needed) {
                    "low space"
                } else if db.needs_review() {
                    "ledger awaiting review"
                } else {
                    let journal = db.clone();
                    let path = directory.clone();
                    let (during, ending) = (room.clone(), stopping.clone());
                    let copy = move || {
                        journal.backup_checked(
                            &path,
                            || !*ending.borrow() && during.copy_goes_on(),
                            crate::join::restored::backup_reader,
                        )
                    };
                    match tasks::blocking(copy).await {
                        Ok(Ok(path)) => {
                            bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
                            if path
                                .file_name()
                                .is_some_and(|n| n.to_string_lossy().contains(".needs-newer."))
                            {
                                eprintln!(
                                    "This backup requires a newer Matrix release to restore."
                                );
                            }
                            "ok"
                        }
                        // Given up for the stop. The next start makes one at once.
                        Ok(Err(_)) if *stopping.borrow() => return,
                        Ok(Err(e)) if e.to_string() == "backup stopped" => "low space",
                        _ => "could not publish a verified restorable copy",
                    }
                }
            } else {
                "cannot measure ledger"
            };
            if result != "ok" {
                eprintln!("local ledger backup failed: {result}");
            }
            if let Some(timings) = &notes {
                let outcome = match result {
                    "ok" => "ok",
                    "low space" => "low_space",
                    _ => "failed",
                };
                timings.note(
                    "ledger.backup",
                    outcome != "ok",
                    &[("outcome", outcome)],
                    &[
                        ("duration_ms", since.elapsed().as_millis() as u64),
                        ("bytes", bytes),
                    ],
                );
            }
            if write_backup_result(&directory, result).is_err() {
                eprintln!("local ledger backup cannot report completion");
            }
        }
    });
    println!("{}", listener.local_addr()?);
    accept(&mut listener, end.as_mut(), app, &shutdown).await;
    machines.close_admission();
    drop(listener);
    machines.drain_gateway().await;
    drop(machines);
    drain(shutdown).await;
    // Work that did not end in time still holds the ledger.
    let close = tasks::blocking(move || ledger.close());
    if !matches!(
        clock::timeout(Duration::from_secs(1), close).await,
        Ok(Ok(Ok(())))
    ) {
        eprintln!("the ledger keeps its log file");
    }
    Ok(())
}

async fn accept<L>(
    listener: &mut L,
    mut end: std::pin::Pin<&mut impl Future<Output = ()>>,
    app: Router,
    shutdown: &watch::Sender<bool>,
) where
    L: axum::serve::Listener,
{
    let mut newest = limits::Newest::default();
    loop {
        let (tcp, _) = tokio::select! {
            biased;
            _ = &mut end => break,
            accepted = listener.accept() => accepted,
        };
        tasks::spawn(newest.serve(connection(tcp, app.clone(), shutdown.subscribe())));
    }
}

/// The clock of the program for hyper.
struct Timer;
struct Sleep(clock::Sleep);
impl Future for Sleep {
    type Output = ();
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        std::pin::Pin::new(&mut self.0).poll(cx)
    }
}
impl hyper::rt::Sleep for Sleep {}
impl hyper::rt::Timer for Timer {
    fn now(&self) -> std::time::Instant {
        clock::Instant::now().into_std()
    }
    fn sleep(&self, duration: Duration) -> std::pin::Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(Sleep(clock::sleep(duration)))
    }
    fn sleep_until(&self, at: std::time::Instant) -> std::pin::Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(Sleep(clock::sleep_until(clock::Instant::from_std(at))))
    }
}

// Hyper can discard its response future on a peer reset. Keep the one HTTP/1
// request here so a write, its admission permits and trace survive that cut.
type Reply = Result<axum::response::Response, std::convert::Infallible>;
struct Http {
    stop: watch::Receiver<bool>,
    /// From the admission until the whole answer exists, packed if it will be.
    running: watch::Sender<bool>,
    /// Goes on without its client. Everything else ends with it.
    write: std::cell::Cell<bool>,
    pending: std::cell::Cell<Option<futures_util::future::BoxFuture<'static, Reply>>>,
}

tokio::task_local! {
    static HTTP: Http;
}

/// For a handler that learns only from the body that it changes nothing.
pub(crate) fn only_reads() {
    let _ = HTTP.try_with(|h| h.write.set(false));
}

/// Whether the request of this connection is one that may have changed something.
pub(crate) fn changes() -> bool {
    HTTP.try_with(|h| h.write.get()).unwrap_or(false)
}

async fn connection(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
    app: Router,
    mut closing: watch::Receiver<bool>,
) {
    use hyper::service::Service;
    let router = hyper_util::service::TowerToHyperService::new(app);
    // Poll in this task, inside the normal connection and request limits.
    let service = hyper::service::service_fn(move |request| {
        HTTP.with(|h| h.pending.set(Some(Box::pin(router.call(request)))));
        std::future::poll_fn(|cx| {
            HTTP.with(|h| {
                let mut work = h.pending.take().expect("one HTTP/1 request");
                let result = work.as_mut().poll(cx);
                if result.is_pending() {
                    h.pending.set(Some(work));
                } else {
                    h.running.send_replace(false);
                }
                result
            })
        })
    });
    let progress = flush::Progress::default();
    let stream = progress.observe(stream);
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(Timer)
        .header_read_timeout(HEADERS)
        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
        .with_upgrades();
    let (running, mut active) = watch::channel(false);
    let http = Http {
        stop: closing.clone(),
        running,
        write: Default::default(),
        pending: Default::default(),
    };
    HTTP.scope(http, async move {
        tokio::pin!(connection);
        tokio::select! {
            _ = &mut connection => {},
            _ = closing.changed() => {
                connection.as_mut().graceful_shutdown();
                tokio::select! {
                    _ = &mut connection => {},
                    _ = async { let _ = active.wait_for(|v| !*v).await; } => {
                        progress.finish(connection.as_mut()).await;
                    }
                }
            }
        }
        // On disconnect, finish an accepted write, never recreate the request.
        // Anything else is dropped here with what it holds for its client.
        let accepted = *active.borrow() && HTTP.with(|h| h.write.get());
        if accepted && let Some(request) = HTTP.with(|h| h.pending.take()) {
            let _ = request.await;
        }
    })
    .await;
}

#[cfg(test)]
mod deadlines;

async fn drain(shutdown: watch::Sender<bool>) {
    shutdown.send_replace(true);
    if clock::timeout(Duration::from_secs(10), shutdown.closed())
        .await
        .is_err()
    {
        eprintln!("service drain timed out");
    }
}

#[tokio::test(start_paused = true)]
async fn a_stuck_receiver_cannot_extend_the_drain() {
    let (signal, receiver) = watch::channel(false);
    let start = clock::Instant::now();
    clock::timeout(Duration::from_secs(12), drain(signal))
        .await
        .unwrap();
    assert!(*receiver.borrow());
    assert_eq!(start.elapsed(), Duration::from_secs(10));
}

fn write_backup_result(dir: &Path, result: &str) -> Result<()> {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(file, "{result}")?;
    file.as_file().sync_all()?;
    file.persist(dir.join("backup-result"))?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn backup_schedule() -> clock::Interval {
    let mut hourly = clock::interval(std::time::Duration::from_secs(3600));
    hourly.set_missed_tick_behavior(clock::MissedTickBehavior::Skip);
    hourly
}

#[tokio::test(start_paused = true)]
async fn hourly_backup_skips_missed_copies() {
    use clock::Instant;
    use std::time::Duration;
    use tokio::time::advance;
    let start = Instant::now();
    let hour = Duration::from_secs(60 * 60);
    let mut schedule = backup_schedule();
    assert_eq!(schedule.tick().await, start);
    assert_eq!(schedule.tick().await, start + hour);
    // A slow copy spans two more deadlines. Only one copy is due now.
    advance(hour * 2 + Duration::from_secs(1)).await;
    schedule.tick().await;
    assert_eq!(schedule.tick().await, start + hour * 4);
}

// Called under the sign-out lock, even on a partial revocation. Never
// leave a send open just because notification cleanup later fails.
pub(crate) fn end_browsers(service: &Joined, journal: &Journal) -> bool {
    service.person_left();
    clear_push(journal)
}

fn clear_push(journal: &Journal) -> bool {
    journal
        .write_with(|tx| {
            if tx.table_exists(None, "push_devices")? {
                tx.execute_batch(
                    "DELETE FROM push_queue; DELETE FROM push_devices; DELETE FROM push_choices;",
                )?;
            }
            Ok(())
        })
        .is_ok()
}

#[test]
fn backup_low_space_replaces_previous_failure_so_upload_can_make_room() -> Result<()> {
    let dir = tempfile::tempdir()?;
    write_backup_result(dir.path(), "could not publish a verified restorable copy")?;
    write_backup_result(dir.path(), "low space")?;
    assert_eq!(
        std::fs::read_to_string(dir.path().join("backup-result"))?.trim(),
        "low space"
    );
    Ok(())
}
