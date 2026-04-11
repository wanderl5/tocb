use std::env;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;

use tocb::{
    DEFAULT_RECEIVER_ADDR, default_output_dir, ensure_parent_dir, read_fallback_header,
    unique_output_path, write_fallback_response,
};

const HELP: &str = "\
tocb-recv - receive large tocb payloads over an SSH reverse-forwarded TCP socket

Usage:
  tocb-recv [--listen <addr>] [--output-dir <dir>] [--output-file <path>] [--token <token>]

Examples:
  tocb-recv
  tocb-recv --listen 127.0.0.1:8765 --output-dir \"$HOME/tocb-dumps\"
  tocb-recv --output-file \"$HOME/tocb-dumps/latest.txt\" --token secret
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(AppExit::Help) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Err(AppExit::Error(message)) => {
            eprintln!("Error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), AppExit> {
    let args = parse_args(env::args_os().skip(1))?;
    let listener = TcpListener::bind(&args.listen).map_err(|err| {
        AppExit::Error(format!("failed to bind receiver at {}: {err}", args.listen))
    })?;

    eprintln!(
        "tocb-recv listening on {} and writing into {}",
        args.listen,
        args.target.describe()
    );

    loop {
        let (stream, peer) = listener.accept().map_err(|err| {
            AppExit::Error(format!("failed to accept receiver connection: {err}"))
        })?;

        if let Err(message) = handle_connection(stream, &args.target, args.token.as_deref()) {
            eprintln!("Rejected fallback payload from {peer}: {message}");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppExit {
    Help,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliArgs {
    listen: String,
    target: OutputTarget,
    token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OutputTarget {
    Directory(PathBuf),
    File(PathBuf),
}

impl OutputTarget {
    fn describe(&self) -> String {
        match self {
            Self::Directory(path) => path.display().to_string(),
            Self::File(path) => path.display().to_string(),
        }
    }
}

fn parse_args<I>(args: I) -> Result<CliArgs, AppExit>
where
    I: Iterator<Item = OsString>,
{
    let mut listen = DEFAULT_RECEIVER_ADDR.to_string();
    let mut output_dir = None;
    let mut output_file = None;
    let mut token = None;
    let mut args = args;

    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "-h" | "--help" => return Err(AppExit::Help),
            "--listen" => listen = next_value("--listen", &mut args)?,
            "--output-dir" => {
                output_dir = Some(PathBuf::from(next_value("--output-dir", &mut args)?))
            }
            "--output-file" => {
                output_file = Some(PathBuf::from(next_value("--output-file", &mut args)?))
            }
            "--token" => token = Some(next_value("--token", &mut args)?),
            value => {
                return Err(AppExit::Error(format!(
                    "unexpected argument '{value}'\n\n{HELP}"
                )));
            }
        }
    }

    let target = match (output_dir, output_file) {
        (Some(_), Some(_)) => {
            return Err(AppExit::Error(
                "use either --output-dir or --output-file, not both".to_string(),
            ));
        }
        (Some(path), None) => OutputTarget::Directory(path),
        (None, Some(path)) => OutputTarget::File(path),
        (None, None) => OutputTarget::Directory(default_output_dir()),
    };

    Ok(CliArgs {
        listen,
        target,
        token,
    })
}

fn next_value<I>(flag: &str, args: &mut I) -> Result<String, AppExit>
where
    I: Iterator<Item = OsString>,
{
    args.next()
        .map(|value| value.to_string_lossy().into_owned())
        .ok_or_else(|| AppExit::Error(format!("missing value for {flag}\n\n{HELP}")))
}

fn handle_connection(
    mut stream: TcpStream,
    target: &OutputTarget,
    expected_token: Option<&str>,
) -> Result<(), String> {
    let header = read_fallback_header(&mut stream)
        .map_err(|err| format!("invalid fallback request: {err}"))?;

    if let Some(expected) = expected_token
        && header.token != expected
    {
        let _ = write_fallback_response(&mut stream, false, "authentication failed");
        let _ = stream.shutdown(Shutdown::Both);
        return Err("authentication failed".to_string());
    }

    let output_path = resolve_output_path(target, &header.name)
        .map_err(|err| format!("failed to determine output path: {err}"))?;
    ensure_parent_dir(&output_path)
        .map_err(|err| format!("failed to create receiver output path: {err}"))?;

    let mut file = File::create(&output_path)
        .map_err(|err| format!("failed to create {}: {err}", output_path.display()))?;
    let copied = {
        let mut payload_reader = (&mut stream).take(header.content_len);
        io::copy(&mut payload_reader, &mut file).map_err(|err| {
            format!(
                "failed to write payload into {}: {err}",
                output_path.display()
            )
        })?
    };

    if copied != header.content_len {
        return Err(format!(
            "payload ended early: expected {} bytes but received {}",
            header.content_len, copied
        ));
    }

    file.flush()
        .map_err(|err| format!("failed to flush {}: {err}", output_path.display()))?;

    let saved = output_path.display().to_string();
    write_fallback_response(&mut stream, true, &saved)
        .map_err(|err| format!("failed to acknowledge saved file {saved}: {err}"))?;
    eprintln!("Saved {} bytes to {}", copied, saved);
    Ok(())
}

fn resolve_output_path(target: &OutputTarget, requested_name: &str) -> io::Result<PathBuf> {
    match target {
        OutputTarget::Directory(dir) => Ok(unique_output_path(dir, requested_name)),
        OutputTarget::File(path) => Ok(path.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::{OutputTarget, parse_args, resolve_output_path};
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn parse_args_defaults_to_output_dir() {
        let parsed = parse_args(Vec::<OsString>::new().into_iter()).unwrap();
        match parsed.target {
            OutputTarget::Directory(path) => assert!(path.ends_with("tocb-dumps")),
            OutputTarget::File(_) => panic!("expected directory output"),
        }
    }

    #[test]
    fn parse_args_accepts_output_file() {
        let parsed = parse_args(
            vec![
                OsString::from("--output-file"),
                OsString::from("/tmp/latest.txt"),
                OsString::from("--token"),
                OsString::from("secret"),
            ]
            .into_iter(),
        )
        .unwrap();

        assert_eq!(parsed.token.as_deref(), Some("secret"));
        assert_eq!(
            parsed.target,
            OutputTarget::File(PathBuf::from("/tmp/latest.txt"))
        );
    }

    #[test]
    fn resolve_output_path_keeps_fixed_file() {
        let path = resolve_output_path(
            &OutputTarget::File(PathBuf::from("/tmp/fixed.txt")),
            "note.txt",
        )
        .unwrap();
        assert_eq!(path, PathBuf::from("/tmp/fixed.txt"));
    }
}
