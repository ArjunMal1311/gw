//! The command line, described as types. clap builds the parser (and `--help`) from
//! them; the `///` comments become the help text.

use clap::{Parser, Subcommand};
use gw_server::constants::DEFAULT_LOG_LINES;

#[derive(Parser)]
#[command(
    name = "gw",
    version,
    about = "Local gateway that pools API keys for any service"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Start the gateway server (listens on 127.0.0.1:8080 by default)
    Serve,
    /// Create the config folder
    Init,
    /// Define the services the gateway can talk to
    #[command(subcommand)]
    Service(ServiceCommand),
    /// Manage API keys
    #[command(subcommand)]
    Keys(KeysCommand),
    /// Show every key of every service: ready or resting, and why (asks `gw serve`)
    Status { service: Option<String> },
    /// Explain one key: why it rests, until when, and its recent calls
    Why {
        service: String,
        /// The key's last 4 characters, or its id
        key: String,
    },
    /// Show recent calls from the call log
    Logs {
        /// Only this service
        #[arg(long)]
        service: Option<String>,
        /// Only this key (last 4 characters or id)
        #[arg(long)]
        key: Option<String>,
        /// How many calls to show
        #[arg(short = 'n', long, default_value_t = DEFAULT_LOG_LINES)]
        lines: usize,
    },
}

#[derive(Subcommand)]
pub enum ServiceCommand {
    /// Show the built-in templates
    Templates,
    /// Add a service from a template
    Add {
        /// Template name (see `gw service templates`)
        template: String,
        /// Name for the service; defaults to the template name
        #[arg(long)]
        name: Option<String>,
        /// Use a different base URL (for compatible APIs)
        #[arg(long)]
        base_url: Option<String>,
        /// Replace an existing service definition (keys are kept)
        #[arg(long)]
        force: bool,
    },
    /// List configured services
    List,
}

#[derive(Subcommand)]
pub enum KeysCommand {
    /// Add keys: type one at a hidden prompt, or pipe in one per line.
    /// Keys are never taken as arguments, so they stay out of your shell history.
    Add {
        service: String,
        /// A name to recognise this key by
        #[arg(long)]
        label: Option<String>,
        /// Extra value the service needs, as name=value (repeatable)
        #[arg(long = "field")]
        fields: Vec<String>,
    },
    /// List keys (id and last 4 characters only)
    List { service: Option<String> },
    /// Remove a key, chosen by id or by its last 4 characters
    Remove { service: String, key: String },
}
