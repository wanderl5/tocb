# tocb Design and Architecture

## Purpose

`tocb` is a small Rust CLI for copying text from a remote shell session to the local clipboard.
When clipboard transport is too large for reliable OSC 52 delivery, the project can optionally hand the payload to a local companion receiver that saves it into a file on the local machine.

The primary use case is SSH: clipboard tools such as `pbcopy`, `xclip`, and `wl-copy` act on the remote host, while `tocb` emits an OSC 52 terminal escape sequence so the local terminal can update the local clipboard.

This document stores the project design, architecture, and decision rationale. It intentionally records concise engineering reasoning rather than a raw internal thought stream.

## Goals

- Copy file or piped text to the local clipboard from a remote terminal session.
- Provide a local-file fallback for payloads that exceed a configured OSC 52 threshold.
- Keep the binary tiny and portable.
- Avoid external Rust dependencies.
- Work both inside and outside `tmux`.
- Provide an editor-friendly interface via Vim integration.

## Non-goals

- Guarantee that the local clipboard was actually updated.
- Support every editor or shell plugin out of the box.
- Make large remote-to-local file transfer a replacement for SSH file transfer tooling.
- Implement a general-purpose clipboard abstraction across desktop environments.

## High-level Architecture

The system has three layers:

1. A standalone CLI binary: `tocb`
2. An optional standalone local receiver binary: `tocb-recv`
3. A thin Vim integration layer that shells out to `tocb`

### CLI architecture

`tocb` is implemented as two small binaries plus a shared support module:

- `src/main.rs` for the sender CLI
- `src/bin/tocb-recv.rs` for the local receiver
- `src/lib.rs` for shared OSC 52 and fallback protocol helpers

Core responsibilities:

- Parse arguments
- Read bytes from a file or `stdin`
- Decide whether to use OSC 52 or the fallback receiver based on payload size
- Base64-encode the payload when using OSC 52
- Wrap the payload in an OSC 52 escape sequence
- Adjust the sequence when running under `tmux`
- Write the sequence to stdout
- Stream large payloads to `tocb-recv` over a TCP socket when fallback is enabled
- Write human-facing status or warnings to stderr

### Receiver architecture

`tocb-recv` is intentionally small and local-only.

Core responsibilities:

- Bind a loopback TCP listener on the local machine
- Authenticate an optional shared token
- Create an output file in a configured directory or fixed path
- Stream the payload into that file without re-buffering it in memory
- Return the saved local path to the remote sender

### Vim integration architecture

The Vim plugin at `vim/plugin/tocb.vim` is intentionally thin.

Core responsibilities:

- Detect the `tocb` executable
- Extract the current visual selection
- Write the selection to a temporary file
- Execute `tocb --quiet <tempfile>`
- Clean up the temp file
- Expose `:ToCb` and visual mapping `<leader>y`

This keeps protocol logic in one place: the Rust implementation.

## Data Flow

### CLI flow

1. User runs `tocb <file>` or pipes data into `tocb -`
2. `parse_args()` resolves the source and flags
3. `read_source()` loads the bytes
4. If fallback is configured and the payload exceeds the threshold, `send_fallback()` streams the bytes to the receiver and prints the saved local path
5. Otherwise `base64_encode()` converts raw bytes to base64
6. `osc52_sequence()` wraps the payload for the terminal
7. The sequence is written to stdout
8. Status and warnings are written to stderr

### Receiver flow

1. User starts `tocb-recv` on the local machine
2. User connects to the remote host with `ssh -R remote_port:127.0.0.1:local_port`
3. Remote `tocb` connects to the reverse-forwarded `127.0.0.1:remote_port`
4. `tocb-recv` reads the fallback protocol header
5. The receiver validates the optional token
6. The receiver chooses the output path and creates parent directories if needed
7. The receiver streams the payload into the local file
8. The receiver responds with the saved local path

### Vim flow

1. User enters visual mode and selects text
2. User presses `<leader>y` or runs `:ToCb`
3. The plugin extracts the selection from `'<` and `'>`
4. The selection is written to a temp file
5. Vim executes `tocb --quiet <tempfile>`
6. `tocb` emits OSC 52
7. Vim removes the temp file and shows a short message

## Key Design Decisions

### 1. Use OSC 52 instead of OS-specific clipboard commands

Reason:

- The target problem is remote clipboard transfer over SSH.
- OS clipboard tools on the remote host update the wrong machine.

Tradeoff:

- Success depends on the local terminal emulator and SSH client.
- There is no acknowledgement channel in the current design.

### 2. Add a separate local receiver instead of extending OSC 52

Reason:

- Clipboard transport over OSC 52 is terminal-dependent and size-limited.
- Writing a local file requires a local process with access to the local filesystem.
- A reverse-forwarded loopback socket keeps the transport inside the existing SSH session.

Tradeoff:

- Large-file fallback requires one more local process.
- The user must start SSH with `-R` for fallback to work.

### 3. Keep the CLI dependency-free

Reason:

- The tool is intentionally tiny.
- Argument parsing and base64 are simple enough to implement locally.
- Avoiding dependencies reduces build friction on minimal systems.

Tradeoff:

- Some ergonomic features common in crates such as `clap` are omitted.
- More code is maintained in-tree.

### 4. Keep implementation dependency-free even after adding the receiver

Reason:

- The current scope is still small enough for std-only networking and manual argument parsing.
- Avoiding dependencies reduces friction on minimal remote systems.

Tradeoff:

- Some convenience features are implemented manually.
- The code now spans a small shared module plus two binaries instead of one file.

### 5. Treat Vim integration as a shell-out layer, not a second implementation

Reason:

- The protocol should not be reimplemented in Vimscript.
- `tocb` remains the single source of truth for clipboard behavior.

Tradeoff:

- The editor plugin depends on the binary being installed and reachable.

### 6. Use `tmux` passthrough when `TMUX` is present

Reason:

- `tmux` intercepts terminal traffic.
- OSC 52 must be wrapped so it reaches the outer terminal.

Tradeoff:

- Clipboard behavior still depends on `tmux` and terminal settings.

### 7. Report "sent" rather than "copied"

Reason:

- The binary can prove only that it emitted OSC 52.
- It cannot prove the terminal accepted or applied the clipboard update.

Tradeoff:

- Messaging is less friendly, but technically accurate.

### 8. Route large payloads to a local file receiver only when explicitly configured

Reason:

- Large OSC 52 payloads are commonly ignored or truncated by terminals.
- A local fallback path is useful, but it changes the transport semantics from clipboard to file save.
- Requiring explicit receiver configuration keeps the default behavior small and unsurprising.

Tradeoff:

- Users who want the fallback must opt into it and run a receiver.
- Without fallback configuration, the tool still depends on terminal-specific limits.

## Failure Model

There are two broad failure classes.

### Local failures

These are detectable by `tocb`:

- File read failure
- `stdin` read failure
- Stdout write failure
- Invalid arguments
- Receiver connection failure
- Receiver authentication failure
- Receiver output path creation failure

These are surfaced as process errors.

### Terminal-side failures

These happen after `tocb` has already emitted the OSC 52 sequence:

- Terminal ignores OSC 52 entirely
- Terminal truncates large payloads
- SSH or terminal multiplexer strips escape sequences
- Client-side security settings block clipboard writes
- SSH reverse port forwarding is unavailable or disabled

These are not directly observable by the current protocol.

## Compatibility Notes

- Outside `tmux`, `tocb` writes a direct OSC 52 sequence.
- Inside `tmux`, `tocb` writes a wrapped passthrough sequence.
- The implementation now uses `ST` (`ESC \`) as the OSC terminator for better compatibility.
- Clipboard success depends on the local terminal, not the remote server.
- Fallback success depends on a live reverse-forwarded socket and a running local receiver.

## Security and Privacy Notes

- `tocb` sends file contents directly to the terminal channel.
- Sensitive material can therefore enter the local clipboard history, terminal logs, or client-side telemetry depending on the local environment.
- Fallback payloads are written to local disk, so they persist until the user removes them.
- The Vim plugin uses a temp file briefly; it deletes the file after invocation, but the data exists on disk transiently during that step.
- The optional receiver token is only a lightweight shared secret for the local forwarding path; it is not a full authentication framework.

## Current File Layout

```text
tocb/
├── Cargo.toml
├── Cargo.lock
├── README.md
├── docs/
│   └── design-and-architecture.md
├── src/
│   ├── bin/
│   │   └── tocb-recv.rs
│   ├── lib.rs
│   └── main.rs
└── vim/
    └── plugin/
        └── tocb.vim
```

## Why the design is intentionally small

The value of `tocb` is not feature breadth. It is reliability under a narrow operating model:

- two tiny binaries
- one default clipboard transport
- one optional fallback transport
- one editor integration path

That keeps the code easy to inspect, easy to rebuild on remote machines, and easy to reason about when clipboard transfer fails.

## Future Extension Points

- Add a `--check` or `--diagnose` mode that prints environment hints without sending clipboard data.
- Add idle timeout or one-shot mode controls for the receiver.
- Add integrations for Neovim or other editors if needed.
- Add configurable executable discovery for editor plugins.

## Maintenance Guidance

- Keep protocol logic in the Rust binary, not in editor-specific wrappers.
- Keep user-facing wording technically accurate: the tool sends clipboard data; it does not confirm terminal acceptance.
- Keep the fallback protocol simple and local-only; do not turn `tocb` into a general remote file sync tool.
- Avoid adding dependencies unless there is a clear payback in correctness or maintainability.
- If the code grows beyond the current scope, split the shared library further around CLI parsing, fallback transport, and filesystem concerns.
