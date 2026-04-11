use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use tocb::{MAX_COPY_BYTES, default_transfer_name, send_clipboard_ack};

const HELP: &str = "\
tocb - copy text to your local clipboard through the clipboard helper

Usage:
  tocb [--quiet] [--clipboard-ack <addr>] [--clipboard-token <token>] <file>
  tocb [--quiet] [--clipboard-ack <addr>] [--clipboard-token <token>] -
  tocb --version
  tocb <file>
  tocb -
  some-command | tocb -

Examples:
  tocb notes.txt
  tocb --quiet notes.txt
  tocb --clipboard-ack 127.0.0.1:18766 notes.txt
  cat /tmp/token.txt | tocb -
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(AppExit::Help) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Err(AppExit::Version(message)) => {
            print!("{message}");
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
    let source_name = source.display_name();
    ensure_copy_size_within_limit(bytes.len())?;

    let clipboard_ack_addr = resolve_clipboard_ack_addr(
        args.clipboard_ack_addr.clone(),
        env::var("TOCB_CLIPBOARD_ACK_ADDR").ok(),
    );
    let addr = clipboard_ack_addr
        .as_deref()
        .ok_or_else(|| AppExit::Error(missing_clipboard_helper_message()))?;

    send_clipboard_ack(
        addr,
        args.clipboard_token.as_deref(),
        &default_transfer_name(&source_name),
        &bytes,
    )
    .map_err(|message| AppExit::Error(decorate_clipboard_helper_error(addr, &message)))?;

    if !args.quiet {
        eprintln!(
            "{}",
            clipboard_ack_status_message(bytes.len(), &source_name, addr)
        );
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppExit {
    Help,
    Version(String),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliArgs {
    quiet: bool,
    clipboard_ack_addr: Option<String>,
    clipboard_token: Option<String>,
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
    let mut clipboard_ack_addr = None;
    let mut clipboard_token = None;
    let mut source = None;
    let mut args = args;

    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "-h" | "--help" => return Err(AppExit::Help),
            "-V" | "--version" => return Err(AppExit::Version(version_text())),
            "-q" | "--quiet" => quiet = true,
            "--clipboard-ack" => {
                clipboard_ack_addr = Some(next_value("--clipboard-ack", &mut args)?)
            }
            "--clipboard-token" => {
                clipboard_token = Some(next_value("--clipboard-token", &mut args)?)
            }
            "--max-osc52-bytes" | "--fallback" | "--fallback-name" | "--fallback-token" => {
                return Err(AppExit::Error(format!(
                    "{}\n\n{HELP}",
                    removed_flag_error_message(arg.to_string_lossy().as_ref())
                )));
            }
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
        clipboard_ack_addr,
        clipboard_token,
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

fn ensure_copy_size_within_limit(bytes_len: usize) -> Result<(), AppExit> {
    if bytes_len > MAX_COPY_BYTES {
        Err(AppExit::Error(copy_size_error_message(bytes_len)))
    } else {
        Ok(())
    }
}

fn copy_size_error_message(bytes_len: usize) -> String {
    format!(
        "Payload is {bytes_len} bytes, exceeding the {MAX_COPY_BYTES}-byte copy limit. Please use FTP transfer instead."
    )
}

fn removed_flag_error_message(flag: &str) -> String {
    format!(
        "{flag} is no longer supported. Files larger than {MAX_COPY_BYTES} bytes are not copied; please use FTP transfer instead."
    )
}

fn clipboard_ack_status_message(bytes_len: usize, source_name: &str, addr: &str) -> String {
    format!(
        "Transferred {bytes_len} bytes from {source_name} to the Windows clipboard via helper {addr}, and local verification succeeded."
    )
}

fn missing_clipboard_helper_message() -> String {
    "Clipboard helper address is required because OSC52 is disabled. Pass --clipboard-ack <addr> or set TOCB_CLIPBOARD_ACK_ADDR, then connect with an SSH RemoteForward to the Windows helper.".to_string()
}

fn clipboard_helper_unreachable_message(addr: &str, detail: &str) -> String {
    format!(
        "{detail}. This usually means the SSH reverse tunnel to {addr} is not active, or tocb-clipd is not listening on the Windows side."
    )
}

fn clipboard_helper_connection_refused_message(addr: &str, detail: &str) -> String {
    format!(
        "{detail}. Nothing is listening on {addr} on the Linux side. This usually means the SSH reverse tunnel is not active."
    )
}

fn decorate_clipboard_helper_error(addr: &str, message: &str) -> String {
    if message.starts_with("failed to connect to clipboard helper") {
        if message.contains("Connection refused")
            || message.contains("connection refused")
            || message.contains("os error 111")
            || message.contains("actively refused")
        {
            clipboard_helper_connection_refused_message(addr, message)
        } else {
            clipboard_helper_unreachable_message(addr, message)
        }
    } else {
        message.to_string()
    }
}

fn resolve_clipboard_ack_addr(
    cli_value: Option<String>,
    env_value: Option<String>,
) -> Option<String> {
    cli_value.or_else(|| {
        env_value.and_then(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
    })
}

fn version_text() -> String {
    format!(
        "tocb {}\nSupported features:\n- transport: clipboard-helper only\n- helper-env: TOCB_CLIPBOARD_ACK_ADDR\n- helper-auth: --clipboard-token\n- max-copy-bytes: {}\n",
        env!("CARGO_PKG_VERSION"),
        MAX_COPY_BYTES
    )
}

#[cfg(test)]
mod tests {
    use super::{
        AppExit, CliArgs, MAX_COPY_BYTES, Source, clipboard_ack_status_message,
        clipboard_helper_connection_refused_message, clipboard_helper_unreachable_message,
        copy_size_error_message, decorate_clipboard_helper_error, missing_clipboard_helper_message,
        parse_args, resolve_clipboard_ack_addr, version_text,
    };
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn parse_args_accepts_file_or_stdin() {
        assert_eq!(
            parse_args(vec![OsString::from("notes.txt")].into_iter()).unwrap(),
            CliArgs {
                quiet: false,
                clipboard_ack_addr: None,
                clipboard_token: None,
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
        assert_eq!(
            parse_args(vec![OsString::from("-")].into_iter()).unwrap(),
            CliArgs {
                quiet: false,
                clipboard_ack_addr: None,
                clipboard_token: None,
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
            AppExit::Help | AppExit::Version(_) => panic!("expected an argument error"),
        }
    }

    #[test]
    fn parse_args_returns_help_flag() {
        let err = parse_args(vec![OsString::from("--help")].into_iter()).unwrap_err();
        assert_eq!(err, AppExit::Help);
    }

    #[test]
    fn parse_args_returns_version_flag() {
        let err = parse_args(vec![OsString::from("--version")].into_iter()).unwrap_err();
        match err {
            AppExit::Version(message) => {
                assert!(message.contains("transport: clipboard-helper only"))
            }
            AppExit::Help | AppExit::Error(_) => panic!("expected version output"),
        }
    }

    #[test]
    fn parse_args_accepts_quiet_flag() {
        assert_eq!(
            parse_args(vec![OsString::from("--quiet"), OsString::from("notes.txt")].into_iter())
                .unwrap(),
            CliArgs {
                quiet: true,
                clipboard_ack_addr: None,
                clipboard_token: None,
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
    }

    #[test]
    fn parse_args_rejects_removed_receiver_flags() {
        let err = parse_args(
            vec![
                OsString::from("--fallback"),
                OsString::from("127.0.0.1:18765"),
            ]
            .into_iter(),
        )
        .unwrap_err();
        match err {
            AppExit::Error(message) => {
                assert!(message.contains("no longer supported"));
                assert!(message.contains("FTP transfer instead"));
            }
            AppExit::Help | AppExit::Version(_) => panic!("expected removed-flag error"),
        }
    }

    #[test]
    fn parse_args_accepts_clipboard_ack_flags() {
        assert_eq!(
            parse_args(
                vec![
                    OsString::from("--clipboard-ack"),
                    OsString::from("127.0.0.1:18766"),
                    OsString::from("--clipboard-token"),
                    OsString::from("secret"),
                    OsString::from("notes.txt"),
                ]
                .into_iter()
            )
            .unwrap(),
            CliArgs {
                quiet: false,
                clipboard_ack_addr: Some("127.0.0.1:18766".to_string()),
                clipboard_token: Some("secret".to_string()),
                source: Source::File(PathBuf::from("notes.txt")),
            }
        );
    }

    #[test]
    fn copy_size_limit_is_100kb() {
        assert_eq!(MAX_COPY_BYTES, 100 * 1024);
    }

    #[test]
    fn copy_size_error_mentions_ftp_transfer() {
        let message = copy_size_error_message(120 * 1024);
        assert_eq!(
            message,
            "Payload is 122880 bytes, exceeding the 102400-byte copy limit. Please use FTP transfer instead.".to_string()
        );
    }

    #[test]
    fn missing_helper_message_mentions_cli_and_env() {
        let message = missing_clipboard_helper_message();
        assert_eq!(
            message,
            "Clipboard helper address is required because OSC52 is disabled. Pass --clipboard-ack <addr> or set TOCB_CLIPBOARD_ACK_ADDR, then connect with an SSH RemoteForward to the Windows helper.".to_string()
        );
    }

    #[test]
    fn clipboard_ack_status_message_mentions_verified_clipboard() {
        let message = clipboard_ack_status_message(1024, "notes.md", "127.0.0.1:18766");
        assert_eq!(
            message,
            "Transferred 1024 bytes from notes.md to the Windows clipboard via helper 127.0.0.1:18766, and local verification succeeded."
                .to_string()
        );
    }

    #[test]
    fn resolve_clipboard_ack_addr_prefers_cli_over_env() {
        let resolved = resolve_clipboard_ack_addr(
            Some("127.0.0.1:18766".to_string()),
            Some("127.0.0.1:29999".to_string()),
        );
        assert_eq!(resolved, Some("127.0.0.1:18766".to_string()));
    }

    #[test]
    fn resolve_clipboard_ack_addr_uses_env_when_cli_missing() {
        let resolved = resolve_clipboard_ack_addr(None, Some("127.0.0.1:18766".to_string()));
        assert_eq!(resolved, Some("127.0.0.1:18766".to_string()));
    }

    #[test]
    fn resolve_clipboard_ack_addr_ignores_blank_env_values() {
        let resolved = resolve_clipboard_ack_addr(None, Some("   ".to_string()));
        assert_eq!(resolved, None);
    }

    #[test]
    fn version_text_lists_supported_features() {
        let version = version_text();
        assert!(version.contains(env!("CARGO_PKG_VERSION")));
        assert!(version.contains("transport: clipboard-helper only"));
        assert!(version.contains("helper-env: TOCB_CLIPBOARD_ACK_ADDR"));
        assert!(version.contains("max-copy-bytes: 102400"));
    }

    #[test]
    fn clipboard_helper_unreachable_message_mentions_tunnel_and_helper() {
        let message = clipboard_helper_unreachable_message(
            "127.0.0.1:18766",
            "failed to connect to clipboard helper 127.0.0.1:18766: timed out",
        );
        assert!(message.contains("127.0.0.1:18766"));
        assert!(message.contains("SSH reverse tunnel"));
        assert!(message.contains("tocb-clipd"));
    }

    #[test]
    fn decorate_clipboard_helper_error_keeps_non_connection_errors() {
        let message = decorate_clipboard_helper_error(
            "127.0.0.1:18766",
            "clipboard helper rejected payload: authentication failed",
        );
        assert_eq!(
            message,
            "clipboard helper rejected payload: authentication failed".to_string()
        );
    }

    #[test]
    fn connection_refused_message_mentions_missing_linux_listener() {
        let message = clipboard_helper_connection_refused_message(
            "127.0.0.1:18766",
            "failed to connect to clipboard helper 127.0.0.1:18766: Connection refused (os error 111)",
        );
        assert!(message.contains("Nothing is listening on 127.0.0.1:18766 on the Linux side"));
        assert!(message.contains("SSH reverse tunnel is not active"));
    }

    #[test]
    fn decorate_clipboard_helper_error_special_cases_connection_refused() {
        let message = decorate_clipboard_helper_error(
            "127.0.0.1:18766",
            "failed to connect to clipboard helper 127.0.0.1:18766: Connection refused (os error 111)",
        );
        assert!(message.contains("Nothing is listening on 127.0.0.1:18766 on the Linux side"));
    }
}
