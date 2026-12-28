mod ablate;
mod cli;
pub mod compact;
mod compact_store;
mod config;
mod context;
mod context_client;
mod desktop;
mod doctor;
mod evidence;
mod git;
mod hook;
mod hosts;
mod init;
mod linked;
mod mcp;
mod mcp_root;
mod mem;
mod migrate;
mod paths;
mod plan;
mod repos;
mod rules;
mod snapshot;
mod tasks;
mod verify;

use std::io;
use std::process::{ExitCode, ExitStatus};

fn exit_with_child(status: ExitStatus) -> ! {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(number) = status.signal() {
            unsafe extern "C" {
                fn signal(number: i32, disposition: usize) -> usize;
                fn raise(number: i32) -> i32;
            }
            unsafe {
                signal(number, 0);
                raise(number);
            }
            std::process::exit(128 + number);
        }
    }
    std::process::exit(status.code().unwrap_or(1))
}

fn main() -> ExitCode {
    match cli::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|err| err.kind() == io::ErrorKind::Interrupted) =>
        {
            ExitCode::from(130)
        }
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|err| err.kind() == io::ErrorKind::BrokenPipe) =>
        {
            ExitCode::SUCCESS
        }
        Err(error) => {
            let message = format!("{error:#}");
            eprintln!(
                "keel: {}",
                message.split_whitespace().collect::<Vec<_>>().join(" ")
            );
            ExitCode::FAILURE
        }
    }
}
