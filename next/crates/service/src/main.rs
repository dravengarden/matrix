use actor_contract as a;
use anyhow::{Result, bail};
use service::host::{Config, credential, serve};
use std::path::Path;

/// `matrix config` of the old system, for the file of this service.
#[derive(clap::Parser)]
#[command(name = "service")]
enum Everyday {
    /// Inspect, validate and safely change Service or Device configuration.
    Config(matrix_config::cli::ConfigArgs),
}

fn main() -> Result<()> {
    let runtime = service::host::runtime()?;
    let result = runtime.block_on(run());
    // A blocking task cannot extend the HTTP drain indefinitely.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    result
}

async fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|cmd| cmd == "config") {
        let Everyday::Config(args) = clap::Parser::parse();
        return args.run();
    }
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
        let signin = Config::read(Path::new(file))?.signin;
        if let Some(secret) = credential(signin, issue, kind, name).await? {
            println!("{}", secret.expose());
        }
        return Ok(());
    }
    if let [cmd, file, step, plan] = args.as_slice()
        && cmd == "carry"
    {
        let said = service::host::carry(&Config::read(Path::new(file))?, step, Path::new(plan))?;
        println!("{}", said.join("\n"));
        return Ok(());
    }
    // With a Machine: whether that one holds nothing, the account may go on.
    if let [cmd, file, scope, machine @ ..] = args.as_slice()
        && cmd == "--check-signed-out"
        && machine.len() < 2
    {
        let machine = machine.first().map(String::as_str);
        service::host::check_signed_out(&Config::read(Path::new(file))?, scope, machine)?;
        println!(
            "signed out on {}: {scope}",
            machine.unwrap_or("every Machine")
        );
        return Ok(());
    }
    let [mode, file] = &args[..] else {
        bail!(
            "usage: service --config|--check-config|--init|--restore|--release-restored|--finish-deletions FILE or --check-signed-out FILE SCOPE [MACHINE] or credentials FILE issue|revoke host|session NAME or account FILE [--scope SCOPE] ACTION or carry FILE check|apply|back PLAN"
        )
    };
    match mode.as_str() {
        "--check-backup" => service::host::check_backup(Path::new(file)),
        "--check-config" => Config::check(Path::new(file)),
        "--check-return" => service::join::return_check::check(Path::new(file)),
        "--finish-deletions" => service::join::finish_deletions(Path::new(file)),
        "--check-call-rollback" => check_call_rollback(Path::new(file)),
        "--config" => {
            // The default hook prints arbitrary payloads even for caught task panics.
            std::panic::set_hook(Box::new(|info| {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "service panic at {:?}",
                    info.location()
                );
            }));
            serve(Config::read(Path::new(file))?).await
        }
        "--init" => {
            let cfg = Config::read(Path::new(file))?;
            service::host::initialize(&cfg).await
        }
        "--restore" => {
            let cfg = Config::read(Path::new(file))?;
            println!("{}", service::host::restore(&cfg).await?);
            Ok(())
        }
        "--release-restored" => {
            let cfg = Config::read(Path::new(file))?;
            println!("{}", service::host::release_restored(&cfg).await?);
            Ok(())
        }
        #[cfg(feature = "test-fixture")]
        "--fake" | "--fake-person" => fixture(file, mode == "--fake-person").await,
        _ => bail!("expected --config, --check-config, --init, --restore or --release-restored"),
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
/// steering, uploads or Antigravity starts.
fn check_call_rollback(path: &Path) -> Result<()> {
    let dir = std::fs::File::open(path)?;
    dir.try_lock()?;
    let db = rusqlite::Connection::open_with_flags(
        path.join("ledger.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    for table in ["automation_runs", "automation_spent", "service_sessions"] {
        if !db.table_exists(None, table)? {
            continue;
        }
        let query = match table {
            "service_sessions" => {
                "SELECT EXISTS(SELECT 1 FROM service_sessions
                WHERE json_type(CAST(registration AS TEXT),'$.owner.Automation') IS NOT NULL)"
            }
            "automation_runs" => "SELECT EXISTS(SELECT 1 FROM automation_runs)",
            _ => "SELECT EXISTS(SELECT 1 FROM automation_spent)",
        };
        if db.query_row(query, [], |r| r.get::<_, bool>(0))? {
            bail!(
                "An automation run exists. The older service cannot read these sessions. Keep a version that supports automations."
            );
        }
    }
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
    let unknown = serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
        tag: a::UnknownTag::Unknown,
    }))?;
    let named = |sql: &str, values: &[&dyn rusqlite::ToSql]| {
        db.prepare(sql)?
            .query_map(values, |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
    };
    // An older reader decodes the stored action of an attempt again, also of
    // a settled one. It closes the Machine's line at an action or launch it
    // does not know, so these sessions block the switch for good.
    let side = if db.table_exists(None, "side_questions")? {
        named(
            "SELECT DISTINCT session FROM side_questions JOIN attempts ON effect=attempt_id ORDER BY 1",
            &[],
        )?
    } else {
        vec![]
    };
    let used = named(
        "SELECT s.session FROM service_steers s JOIN attempts a ON a.attempt_id=s.effect
        UNION SELECT m.session FROM service_prompt_more m
          JOIN service_ops o ON o.session=m.session AND o.id=m.id
          JOIN attempts a ON a.attempt_id=o.attempt
          WHERE json_extract(CAST(m.body AS TEXT),'$.content') IS NOT NULL
        UNION SELECT session FROM service_sessions WHERE json_extract(CAST(registration AS TEXT),'$.provider') GLOB 'matrix-pi-*'
        UNION SELECT session FROM service_colocated ORDER BY 1",
        &[],
    )?;
    // The older reader never reports the end of a child to its parent.
    let children = named(
        "SELECT DISTINCT child FROM agent_calls WHERE state='open' ORDER BY 1",
        &[],
    )?;
    let steers = named(
        "SELECT DISTINCT session FROM service_steers
        WHERE state IN ('waiting','sending') ORDER BY 1",
        &[],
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
        &[&unknown],
    )?;
    // Until its attempt an answer is only half known to an older reader,
    // which would hand the worker an accepted form without any content.
    let answers = named(
        "SELECT DISTINCT s.session FROM service_answers s
        JOIN log l ON l.actor='session:'||s.session AND l.input_id=s.id
        JOIN effects e ON e.receipt=l.receipt
        LEFT JOIN attempts a ON a.attempt_id=e.effect_id
        WHERE a.attempt_id IS NULL ORDER BY 1",
        &[],
    )?;
    // The older reader ignores this choice and runs every session with the
    // widest mode. Only a person may choose that.
    let modes = named(
        "SELECT session FROM service_modes WHERE desired NOT IN ('\"agent-full-access\"','\"bypassPermissions\"') ORDER BY 1",
        &[],
    )?;
    // The older reader has no Trash. It would send what waits here or keep
    // the worker's place.
    let trashed = named(
        "SELECT session FROM service_trash t WHERE NOT EXISTS(
          SELECT 1 FROM service_runs r WHERE r.session=t.session AND r.exited=1)
        OR EXISTS(SELECT 1 FROM service_idle_queue q WHERE q.session=t.session)
        OR EXISTS(SELECT 1 FROM agent_calls c WHERE c.caller=t.session AND c.notice='owed')
        ORDER BY 1",
        &[],
    )?;
    // The older reader would send what a person paused.
    let updates = if db.table_exists(None, "service_provider_updates")? {
        named(
            "SELECT session FROM service_provider_updates ORDER BY 1",
            &[],
        )?
    } else {
        vec![]
    };
    let tools = if db.table_exists(None, "service_session_tools")? {
        named(
            "SELECT session FROM service_session_tools WHERE json_extract(policy,'$.rules') IS NOT NULL ORDER BY 1",
            &[],
        )?
    } else {
        vec![]
    };
    let handoffs = if db.table_exists(None, "service_handoffs")? {
        named(
            "SELECT session FROM service_handoffs WHERE active=1 ORDER BY 1",
            &[],
        )?
    } else {
        vec![]
    };
    let links = if db.table_exists(None, "service_links")? {
        named(
            "SELECT DISTINCT session FROM service_links WHERE carrier IS NULL ORDER BY 1",
            &[],
        )?
    } else {
        vec![]
    };
    let paused = named("SELECT session FROM service_paused ORDER BY 1", &[])?;
    // The older reader would continue the conversation a person cleared.
    let cleared = named(
        "SELECT session FROM service_cleared WHERE done=0 ORDER BY 1",
        &[],
    )?;
    // The older reader would start an empty conversation, and cannot read
    // the start of a worker that copies one.
    let forks = named(
        "SELECT f.session FROM service_forks f LEFT JOIN link_views v USING(session)
        WHERE v.body IS NULL OR json_extract(CAST(v.body AS TEXT),'$.materialized') IS NOT 1
        OR (json_extract(CAST(v.body AS TEXT),'$.exited') IS NOT 1
          AND json_extract(CAST(v.body AS TEXT),'$.binding.launch.agent_session_id') IS NULL)
        ORDER BY 1",
        &[],
    )?;
    let defaults = if db.table_exists(None, "service_agent_defaults")? {
        named(
            include_str!("../../service-core/src/join/agent_rollback.sql"),
            &[],
        )?
    } else {
        vec![]
    };
    let restricted = if db.table_exists(None, "service_agent_bindings")? {
        named(
            include_str!("../../service-core/src/join/profile_rollback.sql"),
            &[],
        )?
    } else {
        vec![]
    };
    let blocked: Vec<_> = [
        ("The older service cannot enforce pinned agent options",restricted),
        ("Reset saved agent call restrictions before rollback",defaults),
        ("The older service cannot read side questions",side),
        (
            "Wait until the worker with a cleared conversation has ended before rollback",
            cleared,
        ),
        ("Resolve scheduled provider updates before rollback",updates),
        ("Reset session tool restrictions before rollback", tools),
        ("Resolve agent changes before rollback", handoffs),
        ("Deliver linked context before rollback", links),
        ("Continue the paused queues before rollback", paused),
        (
            "Let the first worker of a fork start and end before rollback",
            forks,
        ),
        (
            "Let the answer to a question reach its worker before rollback",
            answers,
        ),
        ("Only a corrected new version can follow, no rollback", used),
        ("Let running child calls end before rollback", children),
        ("Drain pending call notices before rollback", parents),
        (
            "The older version runs with Full access, choose it or keep this version",
            modes,
        ),
        (
            "The older version has no Trash and would continue these, restore them or keep this version",
            trashed,
        ),
        ("Settle additions to a running turn before rollback", steers),
        (
            "Send or withdraw long prompts, withdraw pictures before rollback",
            inputs,
        ),
    ]
    .into_iter()
    .filter(|(_, sessions)| !sessions.is_empty())
    .map(|(what, sessions)| format!("{what} for {}", sessions.join(", ")))
    .collect();
    if !blocked.is_empty() {
        bail!(blocked.join("\n"))
    }
    Ok(())
}
