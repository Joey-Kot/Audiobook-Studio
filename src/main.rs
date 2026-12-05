mod api;
mod audio;
mod books;
mod config;
mod credentials;
mod jobs;
mod native_audio;
mod provider;
mod store;
mod text_api;
mod wire;

use anyhow::{Context, Result};
use clap::Parser;
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    match run(config::Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {}", config::terminal_error(&error));
            ExitCode::FAILURE
        }
    }
}

async fn run(args: config::Args) -> Result<()> {
    let root = config::data_dir(args.data_dir)?;
    let studio = store::Studio::open(root)?;
    let listener = tokio::net::TcpListener::bind(args.listen)
        .await
        .with_context(|| format!("Could not listen on {}", args.listen))?;
    jobs::start(studio.clone()).await?;
    println!(
        "Audiobook Studio is listening on {}",
        listener.local_addr()?
    );
    println!("Using data directory {}", studio.root.display());
    tokio::select! {
        result = api::serve(listener, studio) => result?,
        _ = tokio::signal::ctrl_c() => {},
    }
    Ok(())
}

#[cfg(test)]
mod checks;
