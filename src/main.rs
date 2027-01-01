//! `ruvi-harness-antigravity-driver`: a `ruvi-harness-driver` v1 driver that
//! runs the unmodified Antigravity CLI with its own tools refused.
//!
//! `ruvi-harnessd` starts it inside the agent sandbox (Zone A) and talks to it
//! over stdin/stdout. Diagnostics go to stderr, which the daemon writes to the
//! agent log; stdout carries protocol messages only.

mod acp;
mod agent;
mod agy_cmd;
mod daemon;
mod events;
mod home;
mod hook;
mod inbox;
mod models;
mod options;
mod protocol;
mod rpc;
mod server;
mod sign_in;
mod sign_in_run;
mod tools;
mod turn;
mod watch;

use std::io;
use std::process::ExitCode;
use std::sync::mpsc;

use options::{Command, Options};

/// The program's name, for its log lines.
const NAME: &str = env!("CARGO_PKG_NAME");
/// Exit code for a command line the driver cannot use.
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    match options::parse(std::env::args_os().skip(1)) {
        Ok(Command::Run(options)) => serve(options),
        Ok(Command::SignIn(options, step)) => {
            if let Err(err) = sign_in::run(&options, step, io::stdin().lock(), &mut io::stdout()) {
                eprintln!("{NAME}: {err}");
                return ExitCode::FAILURE;
            }
        }
        Ok(Command::Hook) => hook::run(io::stdin(), io::stdout()),
        Ok(Command::PrintSettings) => println!("{:#}", home::settings()),
        Ok(Command::PrintHooks) => match std::env::current_exe() {
            Ok(driver) => println!("{:#}", home::hooks(&driver)),
            Err(err) => {
                eprintln!("{NAME}: own path: {err}");
                return ExitCode::FAILURE;
            }
        },
        Ok(Command::Help) => print!("{}", options::USAGE),
        Ok(Command::Version) => println!("{NAME} {}", env!("CARGO_PKG_VERSION")),
        Err(err) => {
            eprintln!("{NAME}: {err}");
            return ExitCode::from(EXIT_USAGE);
        }
    }
    ExitCode::SUCCESS
}

fn serve(options: Options) {
    let (tx, rx) = mpsc::sync_channel(inbox::MAX_PENDING_RPC_FRAMES);
    inbox::spawn_daemon_reader(io::stdin(), tx.clone());
    server::Driver::new(options, io::stdout(), rx, tx).run();
}
