//! Parse, dispatch, and map outcomes for the monitor and shell reports.

mod monitor;

use stop::cli::{Cli, Command};
use stop::cmd::{self, Outcome};
use stop::error::StopError;
use stop::runtime::Cancellation;

fn main() -> std::process::ExitCode {
    let raw: Vec<_> = std::env::args_os().collect();
    // Recognize explicit formats even when parsing rejects the rest of the request.
    let machine = raw
        .iter()
        .skip(1)
        .take_while(|s| s.as_os_str() != "--")
        .any(|s| matches!(s.to_str(), Some("--json" | "--pretty" | "--jsonl")));
    // Parse diagnostics and help can block too. Install before any output so
    // interruption always unwinds and restores inherited descriptor flags.
    let cancel = match Cancellation::install() {
        Ok(cancel) => cancel,
        Err(err) => {
            let _ = stop::output::report_error(
                &StopError::Operational(format!("cannot install interrupt handler: {err}")),
                machine,
                None,
            );
            return std::process::ExitCode::from(1);
        }
    };
    let code = match run(raw, &cancel) {
        Ok(outcome) => outcome.exit_code(),
        Err(StopError::Io(err)) if err.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(err) => {
            let code = match &err {
                StopError::Interrupted => 130,
                StopError::Resolve(e) if e.code == "ambiguous" => 3,
                _ => 1,
            };
            let _ = stop::output::report_error(&err, machine, Some(&cancel));
            if cancel.interrupted() { 130 } else { code }
        }
    };
    std::process::ExitCode::from(code as u8)
}

fn run(raw: Vec<std::ffi::OsString>, cancel: &Cancellation) -> Result<Outcome, StopError> {
    let argv: Vec<_> = raw.iter().skip(1).map(|arg| arg.as_os_str()).collect();
    let cli = match Cli::parse_from(&argv) {
        Ok(cli) => cli,
        Err(usage_rs::Error::Help { cmd, long }) => {
            stop::output::print_help(cmd, long, cancel)?;
            return Ok(Outcome::Success);
        }
        Err(usage_rs::Error::Version { .. }) => {
            stop::output::write_stdout(concat!("stop ", env!("CARGO_PKG_VERSION"), "\n"), cancel)?;
            return Ok(Outcome::Success);
        }
        Err(err) => return Err(stop::output::usage_error(&argv, &err)),
    };
    cli.validate().map_err(StopError::InvalidRequest)?;
    match &cli.command {
        None => monitor::run(cancel).map(|()| Outcome::Success),
        Some(Command::List(args)) => cmd::query::run(
            &args.filters,
            args.sort,
            false,
            &cli.collection,
            &cli.output,
            cancel,
        ),
        Some(Command::Top(args)) => cmd::query::run(
            &args.filters,
            args.sort.map(Into::into),
            true,
            &cli.collection,
            &cli.output,
            cancel,
        ),
        Some(Command::Inspect(args)) => {
            cmd::inspect::run(args, &cli.collection, &cli.output, cancel)
        }
        Some(Command::Tree(args)) => cmd::tree::run(args, &cli.collection, &cli.output, cancel),
        Some(Command::Sample(args)) => cmd::sample::run(args, &cli.output, cancel),
    }
}
