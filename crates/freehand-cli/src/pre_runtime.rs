//! Synchronous CLI fast paths (`--version`, `--help`, usage errors) that must not build a Tokio runtime (R7-07).

use std::ffi::OsString;

use clap::Parser;

use crate::{command_names, first_message, version_requested, Cli, PRODUCT_VERSION};

/// Answer the purely synchronous CLI forms (`--version`, `--help` and clap usage errors) before a Tokio runtime is
/// constructed. Returns the exit code when the invocation was fully handled, `None` when it needs the async runner.
pub(crate) fn pre_runtime(args: &[OsString]) -> Option<u8> {
    let commands = command_names();
    let (rest, _opener) = first_message(args.to_vec(), &commands);
    if version_requested(&rest, &commands) {
        println!("freehand {PRODUCT_VERSION}");
        return Some(0);
    }
    match Cli::try_parse_from(std::iter::once(OsString::from("freehand")).chain(rest)) {
        Ok(_) => None,
        Err(error) => {
            let code = if error.use_stderr() { 2 } else { 0 };
            let _ = error.print();
            Some(code)
        }
    }
}
