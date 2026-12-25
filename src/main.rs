mod ablate;
mod cli;
mod config;
mod context;
mod context_client;
mod doctor;
mod evidence;
mod git;
mod hook;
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
use std::process::ExitCode;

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
