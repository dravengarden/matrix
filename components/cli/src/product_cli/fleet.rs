use super::*;

#[derive(Args)]
pub struct FleetArgs {
    #[command(flatten)]
    connect: ConnectArgs,
    #[command(subcommand)]
    command: Fleet,
}

#[derive(Subcommand)]
enum Fleet {
    /// Snapshot registered hosts, workers, changes, jobs and train counts.
    State {
        #[arg(long)]
        repo: Option<String>,
    },
}
pub async fn run(args: FleetArgs) -> Result<()> {
    let Fleet::State { repo } = args.command;
    let path = changes::filtered("/api/ci/fleet/state", repo, None);
    println!(
        "{}",
        Client::new(&args.connect)?
            .expect(Method::GET, &path, None)
            .await?
    );
    Ok(())
}
