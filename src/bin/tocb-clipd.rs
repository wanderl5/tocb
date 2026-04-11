use std::env;
use std::ffi::OsString;
use std::io::{self, Read};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{Child, Command, ExitCode};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tocb::{DEFAULT_CLIPBOARD_ACK_ADDR, read_clipboard_ack_header, write_transfer_response};

const SSH_RECONNECT_DELAY_SECS: u64 = 2;

const HELP: &str = "\
tocb-clipd - verify clipboard writes on the local machine over an SSH reverse-forwarded TCP socket

Usage:
  tocb-clipd [--listen <addr>] [--token <token>] [--ssh-host <host>] [--remote-port <port>]
  tocb-clipd --check

Examples:
  tocb-clipd
  tocb-clipd --listen 127.0.0.1:8766
  tocb-clipd --token secret
  tocb-clipd --ssh-host myvps
  tocb-clipd --ssh-host myvps --remote-port 18766
  tocb-clipd --check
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
    ensure_supported_platform()?;

    if args.check {
        run_self_check().map_err(AppExit::Error)?;
        eprintln!("{}", self_check_status_message());
        return Ok(());
    }

    let _tunnel = maybe_start_ssh_tunnel(&args)?;

    let listener = TcpListener::bind(&args.listen).map_err(|err| {
        AppExit::Error(format!(
            "failed to bind clipboard helper at {}: {err}",
            args.listen
        ))
    })?;

    eprintln!(
        "tocb-clipd listening on {} and verifying the local clipboard",
        args.listen
    );

    loop {
        let (stream, peer) = listener.accept().map_err(|err| {
            AppExit::Error(format!(
                "failed to accept clipboard helper connection: {err}"
            ))
        })?;

        if let Err(message) = handle_connection(stream, args.token.as_deref()) {
            eprintln!("Rejected clipboard payload from {peer}: {message}");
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
    check: bool,
    listen: String,
    token: Option<String>,
    ssh_host: Option<String>,
    remote_port: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemotePortSource {
    Explicit,
    SshConfig,
}

#[derive(Debug, Clone)]
struct TunnelConfig {
    ssh_host: String,
    listen_addr: String,
    remote_port: u16,
    source: RemotePortSource,
}

struct TunnelSupervisor {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for TunnelSupervisor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut child) = self.child.lock()
            && let Some(process) = child.as_mut()
        {
            let _ = process.kill();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn parse_args<I>(args: I) -> Result<CliArgs, AppExit>
where
    I: Iterator<Item = OsString>,
{
    let mut check = false;
    let mut listen = DEFAULT_CLIPBOARD_ACK_ADDR.to_string();
    let mut token = None;
    let mut ssh_host = None;
    let mut remote_port = None;
    let mut args = args;

    while let Some(arg) = args.next() {
        match arg.to_string_lossy().as_ref() {
            "-h" | "--help" => return Err(AppExit::Help),
            "--check" => check = true,
            "--listen" => listen = next_value("--listen", &mut args)?,
            "--token" => token = Some(next_value("--token", &mut args)?),
            "--ssh-host" => ssh_host = Some(next_value("--ssh-host", &mut args)?),
            "--remote-port" => {
                let raw = next_value("--remote-port", &mut args)?;
                let parsed = raw.parse::<u16>().map_err(|_| {
                    AppExit::Error(format!("invalid value for --remote-port: {raw}\n\n{HELP}"))
                })?;
                remote_port = Some(parsed);
            }
            value => {
                return Err(AppExit::Error(format!(
                    "unexpected argument '{value}'\n\n{HELP}"
                )));
            }
        }
    }

    if remote_port.is_some() && ssh_host.is_none() {
        return Err(AppExit::Error(
            "--remote-port requires --ssh-host".to_string(),
        ));
    }

    Ok(CliArgs {
        check,
        listen,
        token,
        ssh_host,
        remote_port,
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

fn handle_connection(mut stream: TcpStream, expected_token: Option<&str>) -> Result<(), String> {
    let header = read_clipboard_ack_header(&mut stream)
        .map_err(|err| format!("invalid clipboard ack request: {err}"))?;

    if let Some(expected) = expected_token
        && header.token != expected
    {
        let message = "authentication failed";
        let _ = write_transfer_response(&mut stream, false, message);
        let _ = stream.shutdown(Shutdown::Both);
        return Err(message.to_string());
    }

    let outcome = read_payload(&mut stream, header.content_len)
        .and_then(decode_clipboard_text)
        .and_then(|text| verify_local_clipboard(&text))
        .map(|_| {
            format!(
                "verified {} bytes from {} in the local clipboard",
                header.content_len, header.name
            )
        });

    match outcome {
        Ok(message) => {
            write_transfer_response(&mut stream, true, &message)
                .map_err(|err| format!("failed to acknowledge clipboard verification: {err}"))?;
            eprintln!("{message}");
            Ok(())
        }
        Err(message) => {
            let _ = write_transfer_response(&mut stream, false, &message);
            let _ = stream.shutdown(Shutdown::Both);
            Err(message)
        }
    }
}

fn read_payload(stream: &mut TcpStream, expected_len: u64) -> Result<Vec<u8>, String> {
    let mut payload = Vec::new();
    let copied = {
        let mut payload_reader = stream.take(expected_len);
        io::copy(&mut payload_reader, &mut payload)
            .map_err(|err| format!("failed to read clipboard payload: {err}"))?
    };

    if copied != expected_len {
        return Err(format!(
            "payload ended early: expected {expected_len} bytes but received {copied}"
        ));
    }

    Ok(payload)
}

fn decode_clipboard_text(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes)
        .map_err(|_| "clipboard verification only supports UTF-8 text payloads".to_string())
}

fn run_self_check() -> Result<(), String> {
    verify_local_clipboard(self_check_probe_text())
}

fn self_check_probe_text() -> &'static str {
    "tocb-clipd self-check probe"
}

fn self_check_status_message() -> String {
    "Local Windows clipboard self-check passed. The clipboard now contains the tocb-clipd probe text.".to_string()
}

fn maybe_start_ssh_tunnel(args: &CliArgs) -> Result<Option<TunnelSupervisor>, AppExit> {
    let Some(ssh_host) = args.ssh_host.as_deref() else {
        return Ok(None);
    };

    let (remote_port, source) = match args.remote_port {
        Some(port) => (port, RemotePortSource::Explicit),
        None => (
            read_remote_port_from_ssh_config(ssh_host, &args.listen).map_err(AppExit::Error)?,
            RemotePortSource::SshConfig,
        ),
    };

    let config = TunnelConfig {
        ssh_host: ssh_host.to_string(),
        listen_addr: args.listen.clone(),
        remote_port,
        source,
    };

    let child = spawn_ssh_tunnel(&config).map_err(AppExit::Error)?;
    eprintln!(
        "{}",
        tunnel_launch_summary(&config.ssh_host, config.remote_port, config.source)
    );
    Ok(Some(start_tunnel_supervisor(config, child)))
}

fn start_tunnel_supervisor(config: TunnelConfig, child: Child) -> TunnelSupervisor {
    let stop = Arc::new(AtomicBool::new(false));
    let shared_child = Arc::new(Mutex::new(Some(child)));

    let worker_stop = Arc::clone(&stop);
    let worker_child = Arc::clone(&shared_child);
    let worker_config = config.clone();
    let worker = thread::spawn(move || {
        supervise_tunnel(worker_config, worker_child, worker_stop);
    });

    TunnelSupervisor {
        stop,
        child: shared_child,
        worker: Some(worker),
    }
}

fn supervise_tunnel(config: TunnelConfig, child: Arc<Mutex<Option<Child>>>, stop: Arc<AtomicBool>) {
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }

        let tunnel_event = inspect_tunnel(&child);
        match tunnel_event {
            TunnelEvent::Running => {
                thread::sleep(Duration::from_millis(500));
            }
            TunnelEvent::Exited(message) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                eprintln!("{message}");
                wait_for_restart_window(&stop);
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                match spawn_ssh_tunnel(&config) {
                    Ok(new_child) => {
                        if let Ok(mut slot) = child.lock() {
                            *slot = Some(new_child);
                        }
                        eprintln!(
                            "{}",
                            tunnel_reconnect_message(&config.ssh_host, config.remote_port)
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "Failed to restart SSH reverse tunnel for {} on remote port {}: {}",
                            config.ssh_host, config.remote_port, err
                        );
                    }
                }
            }
        }
    }
}

enum TunnelEvent {
    Running,
    Exited(String),
}

fn inspect_tunnel(child: &Arc<Mutex<Option<Child>>>) -> TunnelEvent {
    let mut slot = match child.lock() {
        Ok(slot) => slot,
        Err(_) => {
            return TunnelEvent::Exited(
                "SSH reverse tunnel state became unavailable; attempting restart".to_string(),
            );
        }
    };

    let Some(process) = slot.as_mut() else {
        return TunnelEvent::Exited(
            "SSH reverse tunnel is not running; attempting restart".to_string(),
        );
    };

    match process.try_wait() {
        Ok(None) => TunnelEvent::Running,
        Ok(Some(status)) => {
            let _ = slot.take();
            TunnelEvent::Exited(format!(
                "SSH reverse tunnel exited with status {status}; reconnecting in {SSH_RECONNECT_DELAY_SECS}s"
            ))
        }
        Err(err) => {
            let _ = slot.take();
            TunnelEvent::Exited(format!(
                "Failed to inspect SSH reverse tunnel status: {err}; reconnecting in {SSH_RECONNECT_DELAY_SECS}s"
            ))
        }
    }
}

fn wait_for_restart_window(stop: &AtomicBool) {
    let mut remaining_ms = SSH_RECONNECT_DELAY_SECS * 1000;
    while remaining_ms > 0 {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let step = remaining_ms.min(250);
        thread::sleep(Duration::from_millis(step));
        remaining_ms -= step;
    }
}

fn spawn_ssh_tunnel(config: &TunnelConfig) -> Result<Child, String> {
    let mut command = Command::new("ssh");
    let args = build_ssh_command_args(
        &config.ssh_host,
        &config.listen_addr,
        config.remote_port,
        config.source,
    );
    command.args(&args);
    command.spawn().map_err(|err| {
        format!(
            "failed to start ssh tunnel for {} on remote port {}: {}",
            config.ssh_host, config.remote_port, err
        )
    })
}

fn build_ssh_command_args(
    ssh_host: &str,
    listen_addr: &str,
    remote_port: u16,
    source: RemotePortSource,
) -> Vec<String> {
    let mut args = vec!["-NT".to_string()];
    if source == RemotePortSource::Explicit {
        args.extend([
            "-o".to_string(),
            "ExitOnForwardFailure=yes".to_string(),
            "-R".to_string(),
            format!("{remote_port}:{listen_addr}"),
        ]);
    }
    args.push(ssh_host.to_string());
    args
}

fn read_remote_port_from_ssh_config(ssh_host: &str, listen_addr: &str) -> Result<u16, String> {
    let output = Command::new("ssh")
        .args(["-G", ssh_host])
        .output()
        .map_err(|err| format!("failed to inspect ssh config for {ssh_host}: {err}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "ssh -G {ssh_host} failed{}",
            if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            }
        ));
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|_| format!("ssh -G {ssh_host} returned non-UTF-8 output"))?;
    parse_remote_port_from_ssh_config(&stdout, listen_addr)
}

fn parse_remote_port_from_ssh_config(config: &str, listen_addr: &str) -> Result<u16, String> {
    let mut matches = Vec::new();

    for line in config.lines() {
        let mut parts = line.split_whitespace();
        let Some(keyword) = parts.next() else {
            continue;
        };
        if !keyword.eq_ignore_ascii_case("remoteforward") {
            continue;
        }

        let Some(remote_port) = parts.next() else {
            continue;
        };
        let Some(target) = parts.next() else {
            continue;
        };

        if normalize_forward_target(target) == normalize_forward_target(listen_addr) {
            let port = remote_port
                .parse::<u16>()
                .map_err(|_| format!("invalid RemoteForward port in ssh config: {remote_port}"))?;
            matches.push(port);
        }
    }

    match matches.as_slice() {
        [port] => Ok(*port),
        [] => Err(format!(
            "no matching RemoteForward for {listen_addr} was found in ssh config; add one for the target host or pass --remote-port explicitly"
        )),
        _ => Err(format!(
            "multiple RemoteForward entries for {listen_addr} were found in ssh config; pass --remote-port explicitly"
        )),
    }
}

fn normalize_forward_target(value: &str) -> String {
    let trimmed = value.trim().to_ascii_lowercase();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((host, port)) = rest.split_once("]:")
    {
        return format!("{host}:{port}");
    }
    trimmed
}

fn tunnel_launch_summary(ssh_host: &str, remote_port: u16, source: RemotePortSource) -> String {
    let source_label = match source {
        RemotePortSource::Explicit => "explicit --remote-port",
        RemotePortSource::SshConfig => "ssh config",
    };
    format!(
        "tocb-clipd started SSH reverse tunnel for {ssh_host} on remote port {remote_port} using {source_label}"
    )
}

fn tunnel_reconnect_message(ssh_host: &str, remote_port: u16) -> String {
    format!("tocb-clipd reconnected SSH reverse tunnel for {ssh_host} on remote port {remote_port}")
}

#[cfg(windows)]
fn verify_local_clipboard(text: &str) -> Result<(), String> {
    windows_clipboard::verify_roundtrip(text)
}

#[cfg(not(windows))]
fn verify_local_clipboard(_text: &str) -> Result<(), String> {
    Err("tocb-clipd only supports Windows local clipboard access".to_string())
}

#[cfg(windows)]
fn ensure_supported_platform() -> Result<(), AppExit> {
    Ok(())
}

#[cfg(not(windows))]
fn ensure_supported_platform() -> Result<(), AppExit> {
    Err(AppExit::Error(
        "tocb-clipd only supports Windows local clipboard access".to_string(),
    ))
}

#[cfg(windows)]
mod windows_clipboard {
    use std::ffi::c_void;
    use std::ptr::{copy_nonoverlapping, null_mut};
    use std::slice;

    type Handle = *mut c_void;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(new_owner: Handle) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(format: u32) -> Handle;
        fn SetClipboardData(format: u32, mem: Handle) -> Handle;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
        fn GlobalFree(mem: Handle) -> Handle;
        fn GlobalLock(mem: Handle) -> *mut c_void;
        fn GlobalUnlock(mem: Handle) -> i32;
    }

    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    pub fn verify_roundtrip(text: &str) -> Result<(), String> {
        unsafe {
            if OpenClipboard(null_mut()) == 0 {
                return Err(format!(
                    "failed to open Windows clipboard: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        let _guard = ClipboardGuard;

        let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = utf16.len() * std::mem::size_of::<u16>();

        let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) };
        if mem.is_null() {
            return Err(format!(
                "failed to allocate clipboard buffer: {}",
                std::io::Error::last_os_error()
            ));
        }

        let (ownership_transferred, result) = unsafe {
            let locked = GlobalLock(mem) as *mut u16;
            if locked.is_null() {
                (
                    false,
                    Err(format!(
                        "failed to lock clipboard buffer: {}",
                        std::io::Error::last_os_error()
                    )),
                )
            } else {
                copy_nonoverlapping(utf16.as_ptr(), locked, utf16.len());
                let _ = GlobalUnlock(mem);

                if EmptyClipboard() == 0 {
                    (
                        false,
                        Err(format!(
                            "failed to clear Windows clipboard: {}",
                            std::io::Error::last_os_error()
                        )),
                    )
                } else if SetClipboardData(CF_UNICODETEXT, mem).is_null() {
                    (
                        false,
                        Err(format!(
                            "failed to set Windows clipboard text: {}",
                            std::io::Error::last_os_error()
                        )),
                    )
                } else {
                    let handle = GetClipboardData(CF_UNICODETEXT);
                    if handle.is_null() {
                        (
                            true,
                            Err(format!(
                                "failed to read back Windows clipboard text: {}",
                                std::io::Error::last_os_error()
                            )),
                        )
                    } else {
                        let roundtrip = read_utf16_handle(handle);
                        (
                            true,
                            match roundtrip {
                                Ok(value) if value == text => Ok(()),
                                Ok(_) => Err(
                                    "clipboard roundtrip mismatch after local verification"
                                        .to_string(),
                                ),
                                Err(err) => Err(err),
                            },
                        )
                    }
                }
            }
        };

        if !ownership_transferred {
            unsafe {
                let _ = GlobalFree(mem);
            }
        }

        result
    }

    unsafe fn read_utf16_handle(handle: Handle) -> Result<String, String> {
        let locked = unsafe { GlobalLock(handle) as *const u16 };
        if locked.is_null() {
            return Err(format!(
                "failed to lock Windows clipboard data: {}",
                std::io::Error::last_os_error()
            ));
        }

        let mut len = 0usize;
        while unsafe { *locked.add(len) } != 0 {
            len += 1;
        }

        let slice = unsafe { slice::from_raw_parts(locked, len) };
        let text = String::from_utf16(slice)
            .map_err(|_| "Windows clipboard returned invalid UTF-16 text".to_string());
        let _ = unsafe { GlobalUnlock(handle) };
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppExit, CliArgs, RemotePortSource, build_ssh_command_args, decode_clipboard_text,
        parse_args, parse_remote_port_from_ssh_config, self_check_status_message,
        tunnel_launch_summary, tunnel_reconnect_message,
    };
    use std::ffi::OsString;

    #[test]
    fn parse_args_defaults_to_local_clipboard_addr() {
        let parsed = parse_args(Vec::<OsString>::new().into_iter()).unwrap();
        assert_eq!(
            parsed,
            CliArgs {
                check: false,
                listen: "127.0.0.1:8766".to_string(),
                token: None,
                ssh_host: None,
                remote_port: None,
            }
        );
    }

    #[test]
    fn parse_args_accepts_token() {
        let parsed = parse_args(
            vec![
                OsString::from("--listen"),
                OsString::from("127.0.0.1:18766"),
                OsString::from("--token"),
                OsString::from("secret"),
            ]
            .into_iter(),
        )
        .unwrap();

        assert_eq!(
            parsed,
            CliArgs {
                check: false,
                listen: "127.0.0.1:18766".to_string(),
                token: Some("secret".to_string()),
                ssh_host: None,
                remote_port: None,
            }
        );
    }

    #[test]
    fn parse_args_accepts_check_flag() {
        let parsed = parse_args(vec![OsString::from("--check")].into_iter()).unwrap();
        assert_eq!(
            parsed,
            CliArgs {
                check: true,
                listen: "127.0.0.1:8766".to_string(),
                token: None,
                ssh_host: None,
                remote_port: None,
            }
        );
    }

    #[test]
    fn parse_args_accepts_ssh_host_and_remote_port() {
        let parsed = parse_args(
            vec![
                OsString::from("--ssh-host"),
                OsString::from("myvps"),
                OsString::from("--remote-port"),
                OsString::from("18766"),
            ]
            .into_iter(),
        )
        .unwrap();

        assert_eq!(
            parsed,
            CliArgs {
                check: false,
                listen: "127.0.0.1:8766".to_string(),
                token: None,
                ssh_host: Some("myvps".to_string()),
                remote_port: Some(18766),
            }
        );
    }

    #[test]
    fn parse_args_rejects_remote_port_without_ssh_host() {
        let err =
            parse_args(vec![OsString::from("--remote-port"), OsString::from("18766")].into_iter())
                .unwrap_err();
        match err {
            AppExit::Error(message) => assert!(message.contains("--ssh-host")),
            AppExit::Help => panic!("expected remote-port validation error"),
        }
    }

    #[test]
    fn decode_clipboard_text_rejects_invalid_utf8() {
        let err = decode_clipboard_text(vec![0xff, 0xfe]).unwrap_err();
        assert!(err.contains("UTF-8"));
    }

    #[test]
    fn parse_args_returns_help_flag() {
        let err = parse_args(vec![OsString::from("--help")].into_iter()).unwrap_err();
        assert_eq!(err, AppExit::Help);
    }

    #[test]
    fn self_check_status_message_mentions_probe_side_effect() {
        assert_eq!(
            self_check_status_message(),
            "Local Windows clipboard self-check passed. The clipboard now contains the tocb-clipd probe text.".to_string()
        );
    }

    #[test]
    fn parse_remote_port_from_ssh_config_finds_matching_forward() {
        let config = "\
hostname 154.36.153.92
remoteforward 18766 127.0.0.1:8766
";
        let parsed = parse_remote_port_from_ssh_config(config, "127.0.0.1:8766").unwrap();
        assert_eq!(parsed, 18766);
    }

    #[test]
    fn parse_remote_port_from_ssh_config_rejects_missing_match() {
        let config = "remoteforward 29999 127.0.0.1:9999\n";
        let err = parse_remote_port_from_ssh_config(config, "127.0.0.1:8766").unwrap_err();
        assert!(err.contains("RemoteForward"));
    }

    #[test]
    fn parse_remote_port_from_ssh_config_rejects_multiple_matches() {
        let config = "\
remoteforward 18766 127.0.0.1:8766
remoteforward 28766 127.0.0.1:8766
";
        let err = parse_remote_port_from_ssh_config(config, "127.0.0.1:8766").unwrap_err();
        assert!(err.contains("multiple"));
    }

    #[test]
    fn tunnel_launch_summary_mentions_source() {
        let explicit = tunnel_launch_summary("myvps", 18766, RemotePortSource::Explicit);
        assert!(explicit.contains("explicit"));

        let config = tunnel_launch_summary("myvps", 18766, RemotePortSource::SshConfig);
        assert!(config.contains("ssh config"));
    }

    #[test]
    fn build_ssh_command_args_uses_config_host_without_r_flag() {
        let args = build_ssh_command_args(
            "myvps",
            "127.0.0.1:8766",
            18766,
            RemotePortSource::SshConfig,
        );
        assert_eq!(args, vec!["-NT".to_string(), "myvps".to_string()]);
    }

    #[test]
    fn build_ssh_command_args_uses_explicit_remote_port_with_r_flag() {
        let args =
            build_ssh_command_args("myvps", "127.0.0.1:8766", 18766, RemotePortSource::Explicit);
        assert_eq!(
            args,
            vec![
                "-NT".to_string(),
                "-o".to_string(),
                "ExitOnForwardFailure=yes".to_string(),
                "-R".to_string(),
                "18766:127.0.0.1:8766".to_string(),
                "myvps".to_string(),
            ]
        );
    }

    #[test]
    fn tunnel_reconnect_message_mentions_reconnected_tunnel() {
        let message = tunnel_reconnect_message("myvps", 18766);
        assert!(message.contains("reconnected"));
        assert!(message.contains("18766"));
    }
}
