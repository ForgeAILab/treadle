#![allow(dead_code)]

#[path = "../build_id.rs"]
mod build_id;
#[path = "mod.rs"]
pub mod pty_host;
#[path = "../terminal_colors.rs"]
mod terminal_colors;
#[path = "../terminal_history.rs"]
mod terminal_history;
#[path = "../terminal_images.rs"]
mod terminal_images;
#[path = "../terminal_modes.rs"]
mod terminal_modes;
#[path = "../../app/vendor/gpui-cn/src/terminal/png.rs"]
mod terminal_png;
#[path = "../terminal_screen.rs"]
mod terminal_screen;

use anyhow::{Result, ensure};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "treadle-pty-host", version = build_id::BUILD_ID)]
struct Args {
    #[arg(long, hide = true, conflicts_with = "prune_executables")]
    publish_and_launch: bool,
    #[arg(long, hide = true)]
    prune_executables: bool,
    #[arg(long, hide = true, requires = "prune_executables")]
    keep_build: Option<String>,
    #[arg(long, hide = true, requires = "publish_and_launch")]
    source: Option<PathBuf>,
    #[arg(long)]
    directory: PathBuf,
    #[arg(long)]
    machine: String,
    #[arg(long)]
    host: String,
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args = Args::parse();
    if args.prune_executables {
        let removed = pty_host::executable::cleanup(
            &args.directory,
            args.keep_build.as_deref().unwrap_or(build_id::BUILD_ID),
        )?;
        println!(
            "{}",
            serde_json::to_string(&serde_json::json!({"removed":removed}))?
        );
        return Ok(());
    }
    let identity = pty_host::wire::HostIdentity {
        machine: pty_host::wire::Id::new(args.machine).map_err(anyhow::Error::msg)?,
        host: pty_host::wire::Id::new(args.host).map_err(anyhow::Error::msg)?,
    };
    if args.publish_and_launch {
        let source = args.source.unwrap_or(std::env::current_exe()?);
        let child = pty_host::discovery::launch(&source, &args.directory, &identity)?;
        println!(
            "{}",
            serde_json::to_string(
                &serde_json::json!({"pid":child.id(),"directory":args.directory.join(identity.host.as_str())})
            )?
        );
        return Ok(());
    }
    if unsafe { libc::getsid(0) } != unsafe { libc::getpid() } {
        ensure!(
            unsafe { libc::setsid() } >= 0,
            "PTY host must run in its own session"
        );
    }
    let runtime = pty_host::runtime::Runtime::new(identity, &args.directory)?;
    let server = pty_host::server::Server::bind(runtime.clone())?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = server.serve() => result?,
        result = pty_host::fixture_cleanup::expired(&runtime.directory) => result?,
        _ = terminate.recv() => {},
        _ = tokio::signal::ctrl_c() => {},
    }
    runtime.shutdown().await?;
    Ok(())
}
