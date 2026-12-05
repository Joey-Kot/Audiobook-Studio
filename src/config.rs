use anyhow::{Context, Result, ensure};
use clap::Parser;
use std::{io, net::SocketAddr, path::PathBuf};

#[derive(Parser)]
#[command(version, about)]
pub struct Args {
    #[arg(
        long,
        env = "AUDIOBOOK_STUDIO_LISTEN",
        value_name = "IP:PORT",
        default_value = "127.0.0.1:5555",
        help = "Address to listen on. Use [address]:port for IPv6."
    )]
    pub listen: SocketAddr,
    #[arg(
        long,
        env = "AUDIOBOOK_STUDIO_DATA_DIR",
        value_name = "DIRECTORY",
        help = "Directory for settings, manuscripts, and audio"
    )]
    pub data_dir: Option<PathBuf>,
}

pub fn data_dir(path: Option<PathBuf>) -> Result<PathBuf> {
    let path = match path {
        Some(path) => path,
        None => {
            #[cfg(target_os = "linux")]
            let path = dirs::data_dir().map(|base| base.join("audiobook-studio"));
            #[cfg(not(target_os = "linux"))]
            let path = dirs::data_local_dir().map(|base| base.join("Audiobook-Studio"));
            path.context("Could not determine the data directory. Specify it with --data-dir.")?
        }
    };
    ensure!(
        !path.as_os_str().is_empty(),
        "The data directory cannot be empty"
    );
    std::fs::create_dir_all(&path)
        .with_context(|| format!("Could not create the data directory {}", path.display()))?;
    path.canonicalize()
        .context("Could not resolve the data directory")
}

pub fn terminal_error(error: &anyhow::Error) -> String {
    error
        .chain()
        .map(|cause| {
            // OS-provided error descriptions can use the system language.
            if let Some(error) = cause.downcast_ref::<io::Error>()
                && let Some(code) = error.raw_os_error()
            {
                return format!("{} (OS error {code})", error.kind());
            }
            cause.to_string()
        })
        .collect::<Vec<_>>()
        .join(": ")
}
