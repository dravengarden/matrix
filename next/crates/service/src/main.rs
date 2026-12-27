use actor_contract as a;
use anyhow::{Result, bail};
use service::host::{Config, credential, serve};
use std::path::Path;

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    // A blocking task cannot extend the HTTP drain indefinitely.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    result
}

async fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [cmd, file, rest @ ..] = args.as_slice()
        && cmd == "account"
    {
        let cfg = Config::read(Path::new(file))?;
        let (socket, rest) = match rest {
            [flag, id, action @ ..] if flag == "--scope" => {
                if id == &cfg.scope {
                    ("account.sock".to_owned(), action)
                } else if !id.is_empty()
                    && id.len() <= 48
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
                {
                    (format!("account-{id}.sock"), action)
                } else {
                    bail!("invalid scope")
                }
            }
            _ => ("account.sock".to_owned(), rest),
        };
        return service::account(&cfg.signin.state_dir.join(socket), rest)
            .map_err(anyhow::Error::from_boxed);
    }
    if let [cmd, file, action, kind, name] = args.as_slice()
        && cmd == "credentials"
    {
        let issue = match action.as_str() {
            "issue" => true,
            "revoke" => false,
            _ => bail!("expected issue or revoke"),
        };
        return credential(Config::read(Path::new(file))?.signin, issue, kind, name).await;
    }
    let [mode, file] = &args[..] else {
        bail!(
            "usage: service --config FILE or --init FILE or credentials FILE issue|revoke host|session NAME or account FILE [--scope SCOPE] ACTION"
        )
    };
    match mode.as_str() {
        "--check-call-rollback" => check_call_rollback(Path::new(file)),
        "--config" => serve(Config::read(Path::new(file))?).await,
        "--init" => {
            let cfg = Config::read(Path::new(file))?;
            service::host::initialize(&cfg).await
        }
        #[cfg(feature = "test-fixture")]
        "--fake" | "--fake-person" => fixture(file, mode == "--fake-person").await,
        _ => bail!("expected --config or --init"),
    }
}

#[cfg(feature = "test-fixture")]
async fn fixture(provider: &str, person: bool) -> Result<()> {
    use service::{
        fake::{Fake, Fixture},
        http::{Caller, router},
    };
    let socket = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    eprintln!("In-memory fixture only. All data expires on exit.");
    println!("{}", socket.local_addr()?);
    let caller = if person {
        Caller::Person {
            subject: "fixture-person".into(),
        }
    } else {
        Caller::AgentSession {
            session: "fixture-client".into(),
        }
    };
    let app =
        router(Fake::new(provider.to_owned(), Fixture::Normal)).layer(axum::Extension(caller));
    axum::serve(socket, app).await?;
    Ok(())
}

/// Run with the service stopped, before switching to a reader without calls,
/// steering or uploads.
fn check_call_rollback(path: &Path) -> Result<()> {
    let dir = std::fs::File::open(path)?;
    dir.try_lock()?;
    let db = rusqlite::Connection::open_with_flags(
        path.join("ledger.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut q = db.prepare(
        "SELECT DISTINCT c.caller FROM agent_calls c
        LEFT JOIN service_ops o ON o.session=c.caller AND o.id='command:notice:'||c.call
        LEFT JOIN attempts a ON a.attempt_id=o.attempt
        LEFT JOIN service_dropped d ON d.id=o.id AND d.session=o.session
        WHERE c.notice='queued' AND d.id IS NULL AND a.outcome IS NULL
        UNION SELECT r.session FROM service_retired r JOIN effects e ON e.effect_id=r.effect
        WHERE r.reason='notice-deferred' AND (r.pending OR NOT EXISTS(
          SELECT 1 FROM deliveries WHERE recipient='session:'||r.session AND consumed IS NOT NULL
          AND input_id IN ('result:refused:'||r.effect,'outcome:refused:'||e.rowid))) ORDER BY 1",
    )?;
    let parents = q
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // An older reader decodes the action of each unresolved, unreviewed
    // attempt and closes the line at one it does not know.
    let unknown = serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
        tag: a::UnknownTag::Unknown,
    }))?;
    let named = |sql: &str| {
        db.prepare(sql)?
            .query_map([&unknown], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
    };
    let steers = named(
        "SELECT DISTINCT s.session FROM service_steers s
        LEFT JOIN attempts a ON a.attempt_id=s.effect LEFT JOIN link_targets t ON t.id=s.effect
        WHERE s.state IN ('waiting','sending') OR (a.attempt_id IS NOT NULL
          AND (a.outcome IS NULL OR a.outcome=?1) AND coalesce(t.reviewed,0)=0) ORDER BY 1",
    )?;
    // Such an input is stored by its hash, which an older reader would send
    // as the text. Without an attempt it still waits.
    let inputs = named(
        "SELECT DISTINCT m.session FROM service_prompt_more m
        LEFT JOIN service_ops o ON o.session=m.session AND o.id=m.id
        LEFT JOIN attempts a ON a.attempt_id=o.attempt LEFT JOIN link_targets t ON t.id=o.attempt
        WHERE NOT EXISTS(SELECT 1 FROM service_dropped d WHERE d.session=m.session AND d.id=m.id)
          AND (a.attempt_id IS NULL OR ((a.outcome IS NULL OR a.outcome=?1)
          AND coalesce(t.reviewed,0)=0)) ORDER BY 1",
    )?;
    let blocked: Vec<_> = [
        ("Drain pending call notices", parents),
        ("Settle additions to a running turn", steers),
        ("Send or withdraw pictures and long prompts", inputs),
    ]
    .into_iter()
    .filter(|(_, sessions)| !sessions.is_empty())
    .map(|(what, sessions)| format!("{what} before rollback for {}", sessions.join(", ")))
    .collect();
    if !blocked.is_empty() {
        bail!(blocked.join("\n"))
    }
    Ok(())
}
