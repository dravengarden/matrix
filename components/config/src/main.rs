//! `matrix config`, without the rest of the old program.
use clap::Parser;

#[derive(Parser)]
#[command(name = "matrix", version)]
enum Cli {
    /// Inspect, validate and safely change Service or Device configuration.
    Config(matrix_config::cli::ConfigArgs),
}

fn main() -> anyhow::Result<()> {
    let Cli::Config(args) = Cli::parse();
    args.run()
}
