//! `wb-server`. M0 has one subcommand, `openapi`, which prints the OpenAPI document (C5).

mod api;
mod config;
mod logging;
mod metrics;
mod node_gateway;
mod policy;
mod projects;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

const USAGE: &str =
    "usage: wb-server openapi\n\n  openapi    print the OpenAPI 3.1 document to stdout\n";

/// Exit code 0 for `openapi`, 2 for anything else (no argument, an unknown one, or extra ones).
fn run(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    match args {
        [cmd] if cmd == "openapi" => match out.write_all(api::openapi::render().as_bytes()) {
            Ok(()) => 0,
            Err(_) => 1,
        },
        _ => {
            let _ = err.write_all(USAGE.as_bytes());
            2
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut out = std::io::stdout().lock();
    let code = run(&args, &mut out, &mut std::io::stderr());
    if out.flush().is_err() && code == 0 {
        return ExitCode::from(1);
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(args: &[&str]) -> (u8, Vec<u8>, Vec<u8>) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&args, &mut out, &mut err);
        (code, out, err)
    }

    #[test]
    fn openapi_prints_the_document_and_exits_0() {
        let (code, out, err) = run_with(&["openapi"]);
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(out, api::openapi::render().into_bytes());
    }

    #[test]
    fn no_argument_unknown_argument_and_extra_arguments_print_usage_and_exit_2() {
        for args in [
            &[][..],
            &["serve"],
            &["OPENAPI"],
            &["openapi", "x"],
            &["--help"],
        ] {
            let (code, out, err) = run_with(args);
            assert_eq!(code, 2, "{args:?}");
            assert!(out.is_empty(), "{args:?}");
            assert!(
                String::from_utf8(err)
                    .unwrap()
                    .starts_with("usage: wb-server")
            );
        }
    }
}
