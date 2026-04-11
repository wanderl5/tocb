use std::io::{self, Read, Write};
use std::net::TcpStream;

pub const MAX_COPY_BYTES: usize = 100 * 1024;
pub const DEFAULT_CLIPBOARD_ACK_ADDR: &str = "127.0.0.1:8766";

const CLIPBOARD_ACK_MAGIC: &[u8; 8] = b"TOCBCL1\0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardAckHeader {
    pub token: String,
    pub name: String,
    pub content_len: u64,
}

pub fn send_clipboard_ack(
    addr: &str,
    token: Option<&str>,
    name: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let mut stream = TcpStream::connect(addr)
        .map_err(|err| format!("failed to connect to clipboard helper {addr}: {err}"))?;
    write_clipboard_ack_request(&mut stream, token.unwrap_or(""), name, bytes)
        .map_err(|err| format!("failed to send clipboard payload to helper {addr}: {err}"))?;

    let (ok, message) = read_transfer_response(&mut stream)
        .map_err(|err| format!("failed to read clipboard helper response: {err}"))?;
    if ok {
        Ok(message)
    } else {
        Err(format!("clipboard helper rejected payload: {message}"))
    }
}

pub fn write_clipboard_ack_request<W: Write>(
    writer: &mut W,
    token: &str,
    name: &str,
    bytes: &[u8],
) -> io::Result<()> {
    writer.write_all(CLIPBOARD_ACK_MAGIC)?;
    write_u16(writer, checked_u16_len("token", token)?)?;
    write_u16(writer, checked_u16_len("name", name)?)?;
    write_u64(writer, bytes.len() as u64)?;
    writer.write_all(token.as_bytes())?;
    writer.write_all(name.as_bytes())?;
    writer.write_all(bytes)?;
    writer.flush()
}

pub fn read_clipboard_ack_header<R: Read>(reader: &mut R) -> io::Result<ClipboardAckHeader> {
    let mut magic = [0_u8; 8];
    reader.read_exact(&mut magic)?;
    if &magic != CLIPBOARD_ACK_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid clipboard ack protocol magic",
        ));
    }

    let token_len = read_u16(reader)? as usize;
    let name_len = read_u16(reader)? as usize;
    let content_len = read_u64(reader)?;

    Ok(ClipboardAckHeader {
        token: read_string(reader, token_len)?,
        name: read_string(reader, name_len)?,
        content_len,
    })
}

pub fn write_transfer_response<W: Write>(
    writer: &mut W,
    ok: bool,
    message: &str,
) -> io::Result<()> {
    writer.write_all(&[u8::from(ok)])?;
    write_u16(writer, checked_u16_len("response", message)?)?;
    writer.write_all(message.as_bytes())?;
    writer.flush()
}

pub fn read_transfer_response<R: Read>(reader: &mut R) -> io::Result<(bool, String)> {
    let mut status = [0_u8; 1];
    reader.read_exact(&mut status)?;
    let message_len = read_u16(reader)? as usize;
    let message = read_string(reader, message_len)?;
    Ok((status[0] == 1, message))
}

pub fn default_transfer_name(source_name: &str) -> String {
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

fn checked_u16_len(label: &str, value: &str) -> io::Result<u16> {
    u16::try_from(value.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} is too large for the transfer protocol"),
        )
    })
}

fn read_string<R: Read>(reader: &mut R, len: usize) -> io::Result<String> {
    let mut bytes = vec![0_u8; len];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "transfer metadata is not valid UTF-8",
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
        default_transfer_name, read_clipboard_ack_header, read_transfer_response,
        sanitize_file_component, write_clipboard_ack_request, write_transfer_response,
    };
    use std::io::{Cursor, Read};

    #[test]
    fn clipboard_ack_protocol_roundtrips() {
        let mut buf = Vec::new();
        write_clipboard_ack_request(&mut buf, "secret", "notes.txt", b"hello world").unwrap();

        let mut cursor = Cursor::new(buf);
        let header = read_clipboard_ack_header(&mut cursor).unwrap();
        assert_eq!(header.token, "secret");
        assert_eq!(header.name, "notes.txt");
        assert_eq!(header.content_len, 11);

        let mut payload = vec![0_u8; 11];
        cursor.read_exact(&mut payload).unwrap();
        assert_eq!(payload, b"hello world");
    }

    #[test]
    fn transfer_response_roundtrips() {
        let mut buf = Vec::new();
        write_transfer_response(&mut buf, true, "verified").unwrap();
        let mut cursor = Cursor::new(buf);
        assert_eq!(
            read_transfer_response(&mut cursor).unwrap(),
            (true, "verified".to_string())
        );
    }

    #[test]
    fn transfer_names_are_sanitized() {
        assert_eq!(sanitize_file_component(" report:1?.txt "), "report_1_.txt");
        assert_eq!(default_transfer_name("/tmp/../report.txt"), "report.txt");
        assert_eq!(default_transfer_name(""), "clipboard.txt");
    }
}
