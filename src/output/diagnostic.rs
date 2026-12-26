//! Help and diagnostics keep trusted line breaks, never terminal controls from input.

use std::io::{self, Write};

use crate::cli::Cli;
use serde::Serialize;
use std::ffi::OsStr;

use super::{
    Destination, format_start_time, json_to, safe, table, terminal_width, use_color, write_stdout,
    writer,
};
use crate::error::StopError;
use crate::runtime::Cancellation;

pub fn usage_error(argv: &[&OsStr], error: &usage_rs::Error<'_, '_>) -> StopError {
    // The renderer reads both argv and tokens borrowed by the parse error.
    // Escape before rendering so only the renderer can add line breaks.
    let escaped: Vec<_> = argv
        .iter()
        .map(|arg| safe(&arg.to_string_lossy()))
        .collect();
    let clean: Vec<_> = escaped.iter().map(OsStr::new).collect();
    if clean == argv {
        return StopError::Usage(usage_rs::render_failure_plain(Cli::spec(), argv, error));
    }
    // A lossy conversion can turn invalid UTF-8 into a valid argument.
    let message = match Cli::parse_from(&clean) {
        Err(err) => usage_rs::render_failure_plain(Cli::spec(), &clean, &err),
        Ok(_) => "error: invalid command-line encoding\n".into(),
    };
    StopError::Usage(message)
}

pub fn print_help(
    cmd: &usage_rs::Command<'_>,
    long: bool,
    cancel: &Cancellation,
) -> Result<(), StopError> {
    // Globals parse on either side of a command, but only advertise options
    // that make sense for this report. Keep the parser's tables untouched.
    let mut spec = *Cli::spec();
    let mut root = *spec.root;
    let mut globals = root.flags.to_vec();
    for meta in &mut globals {
        match meta.flag.name {
            "cpu" => meta.hide = cmd.name == "sample",
            "jsonl" => meta.hide = cmd.name != "sample",
            _ => {}
        }
    }
    root.flags = &globals;
    spec.root = &root;
    let text = usage_rs::help::render_styled(&spec, cmd, long, usage_rs::help::Style::auto())
        .expect("known command");
    write_stdout(&text, cancel)
}

fn human_error(err: &StopError) -> String {
    if let StopError::Usage(message) = err {
        return message.clone();
    }
    let mut out = format!("stop: {}\n", safe(&err.to_string()));
    if let StopError::Resolve(err) = err {
        let rows = err
            .candidates
            .iter()
            .map(|candidate| {
                vec![
                    candidate.pid.to_string(),
                    safe(candidate.user.as_deref().unwrap_or("-")),
                    safe(&candidate.name),
                    format_start_time(candidate.start_time),
                    safe(
                        candidate
                            .exe
                            .as_deref()
                            .or(candidate.cwd.as_deref())
                            .unwrap_or("-"),
                    ),
                ]
            })
            .collect();
        out.push_str(&table::render(
            &["PID", "USER", "NAME", "STARTED", "PATH"],
            rows,
            &[0],
            &[(4, 60, 8), (2, usize::MAX, 8), (1, 16, 4)],
            terminal_width(Destination::Stderr),
            use_color(Destination::Stderr),
        ));
    }
    out
}

pub fn report_error(
    err: &StopError,
    machine: bool,
    cancel: Option<&Cancellation>,
) -> Result<(), StopError> {
    let mut out = Vec::new();
    if machine {
        if let StopError::Resolve(err) = err {
            json_to(&mut out, err, false)?;
        } else {
            #[derive(Serialize)]
            struct ErrorPayload<'a> {
                code: &'a str,
                message: String,
            }
            let code = match err {
                StopError::Usage(_) | StopError::InvalidRequest(_) => "usage",
                StopError::Interrupted => "interrupted",
                StopError::UnsupportedPlatform => "unsupported_platform",
                _ => "operational",
            };
            json_to(
                &mut out,
                &ErrorPayload {
                    code,
                    message: err.to_string(),
                },
                false,
            )?;
        }
    } else {
        out.extend_from_slice(human_error(err).as_bytes());
    }
    if let Some(cancel) = cancel {
        writer::write(&out, cancel, writer::Destination::Stderr)
    } else {
        // Handler installation failed. Leave descriptor flags alone so the
        // default signal action can still terminate a blocked write.
        io::stderr().lock().write_all(&out)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;

    #[test]
    fn usage_layout_is_preserved_but_untrusted_text_is_escaped() {
        for args in [
            vec!["stop", "list", "--bogus\n\x1b[31m\u{202e}"],
            vec!["stop", "list", "--sort", "cpu\n\x1b[31m\u{202e}"],
            vec!["stop", "inspect", "--port", "bad\n\x1b[31m\u{202e}"],
        ] {
            let argv: Vec<_> = args[1..].iter().map(OsStr::new).collect();
            let err = Cli::parse_from(&argv).unwrap_err();
            let text = human_error(&usage_error(&argv, &err));
            assert!(text.lines().count() > 1, "diagnostic layout lost: {text}");
            assert!(text.contains("\\n\\u{1b}[31m\\u{202e}"), "{text}");
            assert!(!text.contains('\x1b') && !text.contains('\u{202e}'));
        }
    }
}
