use std::process::ExitCode as StdExitCode;

use clap::Parser;
use commitsmith::cli::{Cli, Command};
use commitsmith::doctor;
use commitsmith::error::{Error, ExitCode};

fn main() -> StdExitCode {
    let cli = Cli::parse();

    let result = match cli.command {
        Some(Command::Doctor) => run_doctor(),
        None => Err(Error::NotImplemented(
            "message generation isn't built yet (milestones M1-M3); try `smith doctor`",
        )),
    };

    match result {
        Ok(code) => code.into(),
        Err(e) => {
            eprintln!("smith: {e}");
            e.exit_code().into()
        }
    }
}

fn run_doctor() -> Result<ExitCode, Error> {
    let report = doctor::run();
    print!("{}", report.render());
    if report.healthy() {
        Ok(ExitCode::Ok)
    } else {
        Err(Error::ProviderUnavailable(
            "some required tools are missing".into(),
        ))
    }
}
