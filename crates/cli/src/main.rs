use std::io::{IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::process::ExitCode;

use clap::Parser;
use ufo_cli::args::{Cli, Command};
use ufo_cli::commands::{self, Interaction};
use ufo_cli::{doctor, format};
use zbus::Connection;

fn running_as_root() -> bool {
    // /proc/self is owned by the effective user of the process.
    std::fs::metadata("/proc/self").is_ok_and(|meta| meta.uid() == 0)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if running_as_root() {
        eprintln!(
            "ufoctl: refusing to run as root; run it as your user and ufod will ask polkit when \
             a change needs authorization"
        );
        return ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("ufoctl: cannot start: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(&cli)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("ufoctl: {}", format::error(&error));
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: &Cli) -> anyhow::Result<bool> {
    let mut stdout = std::io::stdout().lock();
    let system = Connection::system().await;
    let daemon = if cli.session {
        Connection::session().await
    } else {
        system.clone()
    };
    if let Command::Doctor = cli.command {
        let checks = doctor::run(
            daemon.as_ref().ok(),
            system.as_ref().ok(),
            &doctor::Roots::default(),
        )
        .await;
        if cli.json {
            serde_json::to_writer_pretty(&mut stdout, &checks)?;
            writeln!(stdout)?;
        } else {
            write!(stdout, "{}", doctor::render(&checks))?;
        }
        return Ok(doctor::passed(&checks));
    }
    let interaction = if std::io::stdin().is_terminal() {
        Interaction::Prompt
    } else {
        Interaction::NoWait
    };
    commands::execute(&cli.command, &daemon?, cli.json, interaction, &mut stdout).await
}
