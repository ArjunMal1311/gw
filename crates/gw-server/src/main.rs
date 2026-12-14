//! `gw` binary entry point. Deliberately thin: parse the command line, then either start
//! the server or call one of the functions in `commands`.
//!
//! - `cli.rs`    what can be typed
//! - `server.rs` `gw serve`
//!
//! `gw status`, `gw why` and `gw logs` are in `commands/watch.rs`.

mod cli;
mod server;

use std::io::{IsTerminal, Read};
use std::process::ExitCode;

use clap::Parser;
use gw_core::call_log::{CallLog, Filter};
use gw_core::config_dir::ConfigDir;
use gw_core::settings::Settings;
use gw_server::commands::{self, CommandResult};
use gw_server::constants::{DEFAULT_LOG_FILTER, KEY_PROMPT, WHY_LOG_LINES};
use tracing_subscriber::EnvFilter;

use cli::{Cli, Command, KeysCommand, ServiceCommand};

// `#[tokio::main]` turns this `async fn main` into a normal `main` that starts the
// async runtime and blocks on it.
#[tokio::main]
async fn main() -> ExitCode {
    // RUST_LOG=debug gw serve  -> more verbose.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        // Colours only on a terminal; in a file they would be stray escape codes.
        .with_ansi(std::io::stdout().is_terminal())
        .init();

    let cli = Cli::parse();

    match run(cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Send each command to the function that does it.
async fn run(command: Command) -> CommandResult {
    // `serve`, `status` and `why` talk over the network; the others only use files.
    let out = &mut std::io::stdout();
    match &command {
        Command::Serve => return server::serve().await,
        Command::Status { service } => {
            let settings = Settings::from_env()?;
            let report =
                commands::fetch_status(&commands::server_url(&settings), service.as_deref())
                    .await?;
            return commands::print_status(out, &report);
        }
        Command::Why { service, key } => {
            let settings = Settings::from_env()?;
            let report =
                commands::fetch_status(&commands::server_url(&settings), Some(service)).await;
            if let Err(e) = &report {
                eprintln!("note: {e}");
            }
            let filter = Filter {
                service: Some(service),
                key: Some(key),
            };
            let records = call_log()?.recent(filter, WHY_LOG_LINES)?;
            return commands::print_why(out, service, key, report.ok().as_ref(), &records);
        }
        Command::Logs {
            service,
            key,
            lines,
        } => {
            let filter = Filter {
                service: service.as_deref(),
                key: key.as_deref(),
            };
            return commands::print_logs(out, &call_log()?.recent(filter, *lines)?);
        }
        _ => {}
    }

    let dir = ConfigDir::resolve(|name| std::env::var(name).ok())?;
    match command {
        Command::Serve | Command::Status { .. } | Command::Why { .. } | Command::Logs { .. } => {
            unreachable!("handled above")
        }
        Command::Init => commands::init(&dir, out),
        Command::Service(ServiceCommand::Templates) => commands::service_templates(out),
        Command::Service(ServiceCommand::Add {
            template,
            name,
            base_url,
            force,
        }) => commands::service_add(
            &dir,
            out,
            &template,
            name.as_deref(),
            base_url.as_deref(),
            force,
        ),
        Command::Service(ServiceCommand::List) => commands::service_list(&dir, out),
        Command::Keys(KeysCommand::Add {
            service,
            label,
            fields,
        }) => {
            // Check the service before asking the user to type anything.
            dir.load_service(&service)?;
            let input = read_key_input()?;
            commands::keys_add(&dir, out, &service, &input, label, &fields)
        }
        Command::Keys(KeysCommand::List { service }) => {
            commands::keys_list(&dir, out, service.as_deref())
        }
        Command::Keys(KeysCommand::Remove { service, key }) => {
            commands::keys_remove(&dir, out, &service, &key)
        }
    }
}

/// The call log `gw serve` writes to, found from the same environment variables.
fn call_log() -> Result<CallLog, String> {
    CallLog::resolve(|name| std::env::var(name).ok())
        .ok_or_else(|| "cannot find the call log: set HOME or GW_LOG_DIR".to_string())
}

/// Typed at a terminal: one key, not echoed. Piped in: everything on stdin.
fn read_key_input() -> std::io::Result<String> {
    if std::io::stdin().is_terminal() {
        rpassword::prompt_password(KEY_PROMPT)
    } else {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input)?;
        Ok(input)
    }
}
