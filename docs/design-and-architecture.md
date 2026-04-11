# tocb Design and Architecture

## Purpose

`tocb` copies UTF-8 text from a remote shell session into the clipboard of the Windows machine that started the SSH session.
It does this only through a local clipboard helper, `tocb-clipd`, reached over an SSH reverse tunnel.

`tocb` intentionally does not use OSC52 anymore.
If the helper is not configured or not reachable, the command fails with a direct error instead of silently falling back to terminal escape sequences.

## Goals

- Copy remote text into the local Windows clipboard through a verifiable helper path.
- Fail fast when the helper address is missing or unreachable.
- Reject payloads larger than 100KB and direct the user to FTP instead.
- Keep the binaries small and dependency-free.

## Non-goals

- Support arbitrary binary payloads.
- Replace general file transfer tools.
- Support clipboard writes on every desktop platform.
- Hide transport failures behind best-effort fallbacks.

## Architecture

The system has two binaries plus shared protocol helpers:

- `src/main.rs`: `tocb`, the remote sender CLI.
- `src/bin/tocb-clipd.rs`: `tocb-clipd`, the local Windows clipboard helper.
- `src/lib.rs`: shared clipboard-helper protocol helpers.

### Sender responsibilities

- Parse CLI flags and environment variables.
- Read the input file or stdin.
- Enforce the 100KB copy limit.
- Resolve the helper address from `--clipboard-ack` or `TOCB_CLIPBOARD_ACK_ADDR`.
- Send the payload to the clipboard helper.
- Report success or a concrete failure reason.

### Helper responsibilities

- Listen on a loopback TCP port on Windows.
- Optionally validate a shared token.
- Accept UTF-8 text payloads.
- Write the text into the Windows clipboard.
- Read the clipboard back and verify the roundtrip.
- Return success or failure to the sender.

## Data Flow

1. Windows starts `tocb-clipd --listen 127.0.0.1:8766`.
2. Windows starts SSH with `RemoteForward 18766 127.0.0.1:8766`.
3. Linux runs `tocb notes.txt`.
4. `tocb` reads the text and rejects it immediately if it exceeds 100KB.
5. `tocb` resolves the helper address from CLI or `TOCB_CLIPBOARD_ACK_ADDR`.
6. `tocb` connects to the reverse-forwarded local port on Linux.
7. SSH forwards that TCP stream back to the Windows helper.
8. `tocb-clipd` writes the text to the Windows clipboard and reads it back.
9. `tocb-clipd` returns success only if the local verification matches.
10. `tocb` prints a success line that explicitly says the content reached the Windows clipboard.

## Failure Model

Detectable local failures:

- Missing helper address.
- Helper connection failure.
- Reverse tunnel not active.
- `tocb-clipd` not listening on Windows.
- Clipboard token mismatch.
- Clipboard write or readback failure.
- Payload larger than 100KB.
- Non-UTF-8 payload for helper mode.

User-facing error strategy:

- Missing configuration errors tell the user to pass `--clipboard-ack` or set `TOCB_CLIPBOARD_ACK_ADDR`.
- Connection errors say that the SSH reverse tunnel is likely missing or that `tocb-clipd` is not listening.
- Oversized payloads tell the user to use FTP transfer instead.

## Version Output

`tocb --version` prints:

- binary version
- transport mode: clipboard helper only
- helper environment variable support
- helper token support
- max copy size in bytes

This gives users a fast way to confirm what capabilities the current build supports.

## Maintenance Guidance

- Keep clipboard transport explicit and helper-only.
- Prefer direct failures over hidden fallback behavior.
- Do not reintroduce large-payload clipboard transports.
- Keep the shared protocol narrow and text-oriented.
