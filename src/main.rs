use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use tocb::{
    DEFAULT_FALLBACK_THRESHOLD_BYTES, base64_encode, clipboard_warning, default_fallback_name,
    osc52_sequence, send_fallback,
};

const HELP: &str = "\
tocb - copy file contents to your local clipboard over SSH via OSC 52

Usage:
  tocb [--quiet] [--max-osc52-bytes <bytes>] [--fallback <addr>] [--fallback-name <name>] [--fallback-token <token>] <file>
  tocb [--quiet] [--max-osc52-bytes <bytes>] [--fallback <addr>] [--fallback-name <name>] [--fallback-token <token>] -
  tocb <file>
  tocb -
  some-command | tocb -

Examples:
  tocb notes.txt
  tocb --quiet notes.txt
  tocb --fallback 127.0.0.1:18765 large-notes.txt
  tocb --fallback 127.0.0.1:18765 --max-osc52-bytes 4096 large-notes.txt
  cat /tmp/token.txt | tocb -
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
    let source = args.source;
    let bytes = read_source(&source)?;

    if should_use_fallback(
        bytes.len(),
        args.fallback_addr.as_deref(),
        args.max_osc52_bytes,
    ) {
        let addr = args.fallback_addr.as_deref().unwrap();
        let threshold = args
            .max_osc52_bytes
            .unwrap_or(DEFAULT_FALLBACK_THRESHOLD_BYTES);
        let fallback_name = args
            .fallback_name
            .clone()
            .unwrap_or_else(|| default_fallback_name(&source.display_name()));
        let saved_path =
            send_fallback(addr, args.fallback_token.as_deref(), &fallback_name, &bytes)
                .map_err(AppExit::Error)?;

        if !args.quiet {
            eprintln!(
                "Saved {} bytes from {} to local file {} via receiver {} because payload exceeded {} bytes.",
                bytes.len(),
                source.display_name(),
                saved_path,
                addr,
                threshold
            );
        }
        return Ok(());
    }

    let encoded = base64_encode(&bytes);
    let sequence = osc52_sequence(&encoded, env::var_os("TMUX").is_some());

    let mut stdout = io::stdout().lock();
    stdout
        .write_all(sequence.as_bytes())
        .map_err(|err| AppExit::Error(format!("failed to write OSC 52 sequence: {err}")))?;
    stdout
        .flush()
        .map_err(|err| AppExit::Error(format!("failed to flush OSC 52 sequence: {err}")))?;

    if !args.quiet {
        let base64_bytes = encoded.len();
        eprintln!(
            "Sent {} bytes from {} to the terminal clipboard channel (OSC 52, {} base64 bytes).{}",
            bytes.len(),
            source.display_name(),
            base64_bytes,
            clipboard_warning(bytes.len(), base64_bytes)
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppExit {
    Help,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliArgs {
    quiet: bool,
    max_osc52_bytes: Option<usize>,
    fallback_addr: Option<String>,
    fallback_name: Option<String>,
    fallback_token: Option<String>,
    source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    File(PathBuf),
    Stdin,
}

impl Source {
    fn display_name(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Stdin => "stdin".to_string(),
        }
    }
}

fn parse_args<I>(args: I) -> Result<CliArgs, AppExit>
where
    I: Iterator<Item = OsString>,
{
    let mut quiet = false;
    let mut max_osc52_bytes = None;
    let mut fallback_addr = None;
    let mut fallback_name = None;
    let mut fallback_token = None;
    let mut source = None;
    let mut args = args;

    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "-h" | "--help" => return Err(AppExit::Help),
            "-q" | "--quiet" => quiet = true,
            "--max-osc52-bytes" => {
                let raw = next_value("--max-osc52-bytes", &mut args)?;
                let parsed = raw.parse::<usize>().map_err(|_| {
                    AppExit::Error(format!(
                        "invalid value for --max-osc52-bytes: {raw}\n\n{HELP}"
                    ))
                })?;
                max_osc52_bytes = Some(parsed);
            }
            "--fallback" => fallback_addr = Some(next_value("--fallback", &mut args)?),
            "--fallback-name" => fallback_name = Some(next_value("--fallback-name", &mut args)?),
            "--fallback-token" => fallback_token = Some(next_value("--fallback-token", &mut args)?),
            "-" if source.is_none() => source = Some(Source::Stdin),
            value if source.is_none() => source = Some(Source::File(PathBuf::from(value))),
            value => {
                return Err(AppExit::Error(format!(
                    "unexpected extra argument '{}'\n\n{HELP}",
                    value
                )));
            }
        }
    }

    let source = source.ok_or(AppExit::Help)?;
    Ok(CliArgs {
        quiet,
        max_osc52_bytes,
        fallback_addr,
        fallback_name,
        fallback_token,
        source,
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

fn read_source(source: &Source) -> Result<Vec<u8>, AppExit> {
    match source {
        Source::File(path) => fs::read(path)
            .map_err(|err| AppExit::Error(format!("failed to read {}: {err}", path.display()))),
        Source::Stdin => {
            let mut bytes = Vec::new();
            io::stdin()
                .lock()
                .read_to_end(&mut bytes)
                .map_err(|err| AppExit::Error(format!("failed to read stdin: {err}")))?;
            Ok(bytes)
        }
    }
}

fn should_use_fallback(
    bytes_len: usize,
    fallback_addr: Option<&str>,
    max_osc52_bytes: Option<usize>,
) -> bool {
    fallback_addr.is_some()
        && bytes_len > max_osc52_bytes.unwrap_or(DEFAULT_FALLBACK_THRESHOLD_BYTES)
}

#[cfg(test)]
mod tests {
    use super::{AppExit, CliArgs, Source, parse_args, should_use_fallback};
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn parse_args_accepts_file_or_stdin() {
        assert_eq!(
            parse_args(vec![OsString::from("notes.txt")].into_iter()).unwrap(),
            CliArgs {
                quiet: false,
                max_osc52_bytes: None,
                fallback_addr: None,
                fallback_name: None,
                fallback_token: None,
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
        assert_eq!(
            parse_args(vec![OsString::from("-")].into_iter()).unwrap(),
            CliArgs {
                quiet: false,
                max_osc52_bytes: None,
                fallback_addr: None,
                fallback_name: None,
                fallback_token: None,
                source: Source::Stdin,
            }
        );
    }

    #[test]
    fn parse_args_rejects_extra_values() {
        let err = parse_args(vec![OsString::from("a.txt"), OsString::from("b.txt")].into_iter())
            .unwrap_err();
        match err {
            AppExit::Error(message) => assert!(message.contains("unexpected extra argument")),
            AppExit::Help => panic!("expected an argument error"),
        }
    }

    #[test]
    fn parse_args_returns_help_flag() {
        let err = parse_args(vec![OsString::from("--help")].into_iter()).unwrap_err();
        assert_eq!(err, AppExit::Help);
    }

    #[test]
    fn parse_args_accepts_quiet_flag() {
        assert_eq!(
            parse_args(vec![OsString::from("--quiet"), OsString::from("notes.txt")].into_iter())
                .unwrap(),
            CliArgs {
                quiet: true,
                max_osc52_bytes: None,
                fallback_addr: None,
                fallback_name: None,
                fallback_token: None,
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
    }

    #[test]
    fn parse_args_accepts_fallback_flags() {
        assert_eq!(
            parse_args(
                vec![
                    OsString::from("--fallback"),
                    OsString::from("127.0.0.1:18765"),
                    OsString::from("--max-osc52-bytes"),
                    OsString::from("4096"),
                    OsString::from("--fallback-name"),
                    OsString::from("notes.txt"),
                    OsString::from("--fallback-token"),
                    OsString::from("secret"),
                    OsString::from("-"),
                ]
                .into_iter()
            )
            .unwrap(),
            CliArgs {
                quiet: false,
                max_osc52_bytes: Some(4096),
                fallback_addr: Some("127.0.0.1:18765".to_string()),
                fallback_name: Some("notes.txt".to_string()),
                fallback_token: Some("secret".to_string()),
                source: Source::Stdin,
            }
        );
    }

    #[test]
    fn default_fallback_threshold_keeps_typical_small_text_on_osc52() {
        assert!(!should_use_fallback(
            16 * 1024,
            Some("127.0.0.1:18765"),
            None
        ));
        assert!(should_use_fallback(
            80 * 1024,
            Some("127.0.0.1:18765"),
            None
        ));
    }

    #[test]
    fn explicit_threshold_can_force_earlier_fallback() {
        assert!(should_use_fallback(
            5 * 1024,
            Some("127.0.0.1:18765"),
            Some(4 * 1024)
        ));
    }

    #[test]
    fn missing_receiver_keeps_large_payload_on_osc52_path() {
        assert!(!should_use_fallback(512 * 1024, None, None));
    }
}
