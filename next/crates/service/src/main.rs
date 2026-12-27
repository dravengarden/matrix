use service::{
    fake::{Fake, Fixture},
    http::{Caller, router},
};
use std::net::Ipv4Addr;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, provider] = &args[..] else {
        return Err("usage: service --fake PROVIDER".into());
    };
    if mode != "--fake" {
        return Err("only --fake is available".into());
    }
    let socket = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    eprintln!("In-memory fixture only. All data expires on exit.");
    println!("{}", socket.local_addr()?);
    // Explicitly synthetic agent for this isolated fixture. Never grant person status.
    let app = router(Fake::new(provider.clone(), Fixture::Normal)).layer(axum::Extension(
        Caller::AgentSession {
            session: "fixture-client".into(),
        },
    ));
    axum::serve(socket, app).await?;
    Ok(())
}
