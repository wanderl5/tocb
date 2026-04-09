use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
tocb - copy file contents to your local clipboard over SSH via OSC 52

Usage:
  tocb [--quiet] <file>
  tocb [--quiet] -
  tocb <file>
  tocb -
  some-command | tocb -

Examples:
  tocb notes.txt
  tocb --quiet notes.txt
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
    let mut source = None;

    for arg in args {
        match arg.to_string_lossy().as_ref() {
            "-h" | "--help" => return Err(AppExit::Help),
            "-q" | "--quiet" => quiet = true,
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
    Ok(CliArgs { quiet, source })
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

fn osc52_sequence(encoded: &str, in_tmux: bool) -> String {
    const ST: &str = "\u{1b}\\";

    if in_tmux {
        format!("\u{1b}Ptmux;\u{1b}\u{1b}]52;c;{encoded}{ST}\u{1b}\\")
    } else {
        format!("\u{1b}]52;c;{encoded}{ST}")
    }
}

fn clipboard_warning(raw_bytes: usize, base64_bytes: usize) -> &'static str {
    if raw_bytes >= 8 * 1024 || base64_bytes >= 10 * 1024 {
        " Large OSC 52 payloads are commonly ignored or truncated by terminals."
    } else {
        ""
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);

    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let block = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);

        encoded.push(TABLE[((block >> 18) & 0x3f) as usize] as char);
        encoded.push(TABLE[((block >> 12) & 0x3f) as usize] as char);

        if chunk.len() > 1 {
            encoded.push(TABLE[((block >> 6) & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }

        if chunk.len() > 2 {
            encoded.push(TABLE[(block & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
    }

    encoded
}

#[cfg(test)]
mod tests {
    use super::{
        AppExit, CliArgs, Source, base64_encode, clipboard_warning, osc52_sequence, parse_args,
    };
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn base64_encodes_full_and_partial_blocks() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn osc52_wraps_for_tmux() {
        assert_eq!(osc52_sequence("YWJj", false), "\u{1b}]52;c;YWJj\u{1b}\\");
        assert_eq!(
            osc52_sequence("YWJj", true),
            "\u{1b}Ptmux;\u{1b}\u{1b}]52;c;YWJj\u{1b}\\\u{1b}\\"
        );
    }

    #[test]
    fn clipboard_warning_marks_large_payloads() {
        assert_eq!(clipboard_warning(128, 172), "");
        assert!(clipboard_warning(9000, 12000).contains("ignored or truncated"));
    }

    #[test]
    fn parse_args_accepts_file_or_stdin() {
        assert_eq!(
            parse_args(vec![OsString::from("notes.txt")].into_iter()).unwrap(),
            CliArgs {
                quiet: false,
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
        assert_eq!(
            parse_args(vec![OsString::from("-")].into_iter()).unwrap(),
            CliArgs {
                quiet: false,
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
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
    }
}
