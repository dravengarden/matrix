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
