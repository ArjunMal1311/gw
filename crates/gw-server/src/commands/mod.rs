//! What each `gw` subcommand does. `main.rs` only parses the command line and calls
//! these, so they can be tested without running the binary: each takes the config
//! folder and somewhere to write its output.
//!
//! - `service.rs` the `gw service ...` commands
//! - `keys.rs`    the `gw keys ...` commands
//! - `watch.rs`   `gw status`, `gw why`, `gw logs`

mod keys;
mod service;
mod watch;

#[cfg(test)]
mod tests;

use std::error::Error;
use std::io::Write;

use gw_core::config_dir::ConfigDir;

pub use keys::{keys_add, keys_list, keys_remove};
pub use service::{service_add, service_list, service_templates};
pub use watch::{explain, fetch_status, print_logs, print_status, print_why, server_url};

/// `Box<dyn Error>` means "any kind of error". Fine at the top of a command-line tool,
/// where all we do with an error is print it.
pub type CommandResult = Result<(), Box<dyn Error>>;

pub fn init(dir: &ConfigDir, out: &mut dyn Write) -> CommandResult {
    dir.init()?;
    writeln!(out, "config folder ready: {}", dir.root().display())?;
    writeln!(
        out,
        "next: gw service add <template>   (see `gw service templates`)"
    )?;
    Ok(())
}
