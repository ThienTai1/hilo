use std::process::ExitCode;

use clap::Parser;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = hilo::cli::Cli::parse();
    hilo::telemetry::init(cli.verbose);
    let _ = dotenvy::dotenv();

    match hilo::cli::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
