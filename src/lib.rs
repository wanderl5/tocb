use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

pub const CLIPBOARD_WARNING_RAW_BYTES: usize = 8 * 1024;
pub const CLIPBOARD_WARNING_BASE64_BYTES: usize = 10 * 1024;
pub const DEFAULT_FALLBACK_THRESHOLD_BYTES: usize = 64 * 1024;
pub const DEFAULT_RECEIVER_ADDR: &str = "127.0.0.1:8765";
pub const DEFAULT_RECEIVER_DIR_NAME: &str = "tocb-dumps";

const FALLBACK_MAGIC: &[u8; 8] = b"TOCBFB1\0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackHeader {
    pub token: String,
    pub name: String,
    pub content_len: u64,
}

pub fn base64_encode(bytes: &[u8]) -> String {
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

pub fn osc52_sequence(encoded: &str, in_tmux: bool) -> String {
    const ST: &str = "\u{1b}\\";

    if in_tmux {
        format!("\u{1b}Ptmux;\u{1b}\u{1b}]52;c;{encoded}{ST}\u{1b}\\")
    } else {
        format!("\u{1b}]52;c;{encoded}{ST}")
    }
}

pub fn clipboard_warning(raw_bytes: usize, base64_bytes: usize) -> &'static str {
    if raw_bytes >= CLIPBOARD_WARNING_RAW_BYTES || base64_bytes >= CLIPBOARD_WARNING_BASE64_BYTES {
        " Large OSC 52 payloads are commonly ignored or truncated by terminals."
    } else {
        ""
    }
}

pub fn send_fallback(
    addr: &str,
    token: Option<&str>,
    name: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let mut stream = TcpStream::connect(addr)
        .map_err(|err| format!("failed to connect to receiver {addr}: {err}"))?;
    write_fallback_request(&mut stream, token.unwrap_or(""), name, bytes)
        .map_err(|err| format!("failed to send fallback payload to receiver {addr}: {err}"))?;

    let (ok, message) = read_fallback_response(&mut stream)
        .map_err(|err| format!("failed to read receiver response: {err}"))?;
    if ok {
        Ok(message)
    } else {
        Err(format!("receiver rejected fallback payload: {message}"))
    }
}

pub fn write_fallback_request<W: Write>(
    writer: &mut W,
    token: &str,
    name: &str,
    bytes: &[u8],
) -> io::Result<()> {
    writer.write_all(FALLBACK_MAGIC)?;
    write_u16(writer, checked_u16_len("token", token)?)?;
    write_u16(writer, checked_u16_len("name", name)?)?;
    write_u64(writer, bytes.len() as u64)?;
    writer.write_all(token.as_bytes())?;
    writer.write_all(name.as_bytes())?;
    writer.write_all(bytes)?;
    writer.flush()
}

pub fn read_fallback_header<R: Read>(reader: &mut R) -> io::Result<FallbackHeader> {
    let mut magic = [0_u8; 8];
    reader.read_exact(&mut magic)?;
    if &magic != FALLBACK_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid fallback protocol magic",
        ));
    }

    let token_len = read_u16(reader)? as usize;
    let name_len = read_u16(reader)? as usize;
    let content_len = read_u64(reader)?;

    Ok(FallbackHeader {
        token: read_string(reader, token_len)?,
        name: read_string(reader, name_len)?,
        content_len,
    })
}

pub fn write_fallback_response<W: Write>(
    writer: &mut W,
    ok: bool,
    message: &str,
) -> io::Result<()> {
    writer.write_all(&[u8::from(ok)])?;
    write_u16(writer, checked_u16_len("response", message)?)?;
    writer.write_all(message.as_bytes())?;
    writer.flush()
}

pub fn read_fallback_response<R: Read>(reader: &mut R) -> io::Result<(bool, String)> {
    let mut status = [0_u8; 1];
    reader.read_exact(&mut status)?;
    let message_len = read_u16(reader)? as usize;
    let message = read_string(reader, message_len)?;
    Ok((status[0] == 1, message))
}

pub fn default_output_dir() -> PathBuf {
    home_dir().join(DEFAULT_RECEIVER_DIR_NAME)
}

pub fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub fn default_fallback_name(source_name: &str) -> String {
    let raw = source_name
        .rsplit(['/', '\\'])
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or(source_name);
    let sanitized = sanitize_file_component(raw);
    if sanitized.is_empty() {
        "clipboard.txt".to_string()
    } else {
        sanitized
    }
}

pub fn sanitize_file_component(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut sanitized = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        let is_forbidden = matches!(
            ch,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\u{1f}'
        );
        if is_forbidden {
            sanitized.push('_');
        } else {
            sanitized.push(ch);
        }
    }

    let sanitized = sanitized.trim_matches('.');
    if sanitized.is_empty() {
        String::new()
    } else {
        sanitized.to_string()
    }
}

pub fn unique_output_path(dir: &Path, requested_name: &str) -> PathBuf {
    let base_name = default_fallback_name(requested_name);
    let stamp = timestamp_slug();
    let mut candidate = dir.join(format!("{stamp}-{base_name}"));
    let mut attempt = 1_u32;

    while candidate.exists() {
        candidate = dir.join(format!("{stamp}-{attempt}-{base_name}"));
        attempt += 1;
    }

    candidate
}

pub fn ensure_parent_dir(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn timestamp_slug() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{}-{:03}-p{}",
        now.as_secs(),
        now.subsec_millis(),
        process::id()
    )
}

fn checked_u16_len(label: &str, value: &str) -> io::Result<u16> {
    u16::try_from(value.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} is too large for the fallback protocol"),
        )
    })
}

fn read_string<R: Read>(reader: &mut R, len: usize) -> io::Result<String> {
    let mut bytes = vec![0_u8; len];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "fallback metadata is not valid UTF-8",
        )
    })
}

fn write_u16<W: Write>(writer: &mut W, value: u16) -> io::Result<()> {
    writer.write_all(&value.to_be_bytes())
}

fn write_u64<W: Write>(writer: &mut W, value: u64) -> io::Result<()> {
    writer.write_all(&value.to_be_bytes())
}

fn read_u16<R: Read>(reader: &mut R) -> io::Result<u16> {
    let mut bytes = [0_u8; 2];
    reader.read_exact(&mut bytes)?;
    Ok(u16::from_be_bytes(bytes))
}

fn read_u64<R: Read>(reader: &mut R) -> io::Result<u64> {
    let mut bytes = [0_u8; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_be_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::{
        base64_encode, clipboard_warning, default_fallback_name, osc52_sequence,
        read_fallback_header, read_fallback_response, sanitize_file_component, unique_output_path,
        write_fallback_request, write_fallback_response,
    };
    use std::io::{Cursor, Read};
    use std::path::Path;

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
    fn fallback_protocol_roundtrips() {
        let mut buf = Vec::new();
        write_fallback_request(&mut buf, "secret", "notes.txt", b"hello world").unwrap();

        let mut cursor = Cursor::new(buf);
        let header = read_fallback_header(&mut cursor).unwrap();
        assert_eq!(header.token, "secret");
        assert_eq!(header.name, "notes.txt");
        assert_eq!(header.content_len, 11);

        let mut payload = vec![0_u8; 11];
        cursor.read_exact(&mut payload).unwrap();
        assert_eq!(payload, b"hello world");
    }

    #[test]
    fn fallback_response_roundtrips() {
        let mut buf = Vec::new();
        write_fallback_response(&mut buf, true, "/tmp/out.txt").unwrap();
        let mut cursor = Cursor::new(buf);
        assert_eq!(
            read_fallback_response(&mut cursor).unwrap(),
            (true, "/tmp/out.txt".to_string())
        );
    }

    #[test]
    fn fallback_names_are_sanitized() {
        assert_eq!(sanitize_file_component(" report:1?.txt "), "report_1_.txt");
        assert_eq!(default_fallback_name("/tmp/../report.txt"), "report.txt");
        assert_eq!(default_fallback_name(""), "clipboard.txt");
    }

    #[test]
    fn unique_output_path_stays_in_directory() {
        let path = unique_output_path(Path::new("/tmp/tocb"), "../unsafe.txt");
        assert!(path.starts_with("/tmp/tocb"));
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .contains("unsafe.txt")
        );
    }
}
