# tocb

`tocb` is a tiny Rust CLI that copies text to your local clipboard from a remote shell session through the clipboard helper.
It supports text payloads up to 100KB. For larger documents, use FTP transfer instead of clipboard copy.

## Build

```bash
cargo build --release
```

The binaries will be generated at:

- `target/release/tocb`
- `target/release/tocb-clipd`

## Usage

```bash
tocb path/to/file.txt
tocb -
tocb --quiet path/to/file.txt
tocb --clipboard-ack 127.0.0.1:18766 path/to/file.txt
tocb --version
cat path/to/file.txt | tocb -
```

`--quiet` suppresses the status line on stderr, which is useful when `tocb` is called from editors.

`tocb` always uses the clipboard helper. Pass `--clipboard-ack <addr>` explicitly or set `TOCB_CLIPBOARD_ACK_ADDR` in the environment.

If no helper address is configured, `tocb` fails with a direct message telling you to pass `--clipboard-ack` or set `TOCB_CLIPBOARD_ACK_ADDR`.
If the helper address is configured but unreachable, `tocb` distinguishes between "nothing is listening on the Linux forwarded port" and more general helper reachability failures.

`tocb` rejects payloads larger than 100KB and tells you to use FTP transfer instead.

`tocb --version` prints the binary version and a short list of supported features.

## Confirmed Windows Clipboard

### Windows Setup

On the Windows machine that starts `ssh`, place `tocb-clipd.exe` somewhere stable, for example:

```powershell
C:\Tools\tocb\tocb-clipd.exe
```

Then start it from PowerShell:

```powershell
C:\Tools\tocb\tocb-clipd.exe --listen 127.0.0.1:8766
```

If you want `tocb-clipd` to keep the SSH reverse tunnel alive for you, start it with the SSH host alias:

```powershell
C:\Tools\tocb\tocb-clipd.exe --listen 127.0.0.1:8766 --ssh-host mylinux
```

When `--remote-port` is omitted, `tocb-clipd` reads `RemoteForward` from `ssh -G mylinux` and uses the matching entry for `127.0.0.1:8766`.
If you want to override that explicitly, pass:

```powershell
C:\Tools\tocb\tocb-clipd.exe --listen 127.0.0.1:8766 --ssh-host mylinux --remote-port 18766
```

While `tocb-clipd` is running in `--ssh-host` mode, it keeps the SSH child process alive and reconnects automatically if that tunnel exits.

If you want SSH to create the reverse tunnel automatically, add this to `%USERPROFILE%\.ssh\config` on Windows:

```sshconfig
Host mylinux
    HostName your-linux-host
    User your-user
    RemoteForward 18766 127.0.0.1:8766
    ExitOnForwardFailure yes
```

Then connect from Windows with either `ssh mylinux` yourself, or let `tocb-clipd --ssh-host mylinux` start and hold that tunnel for you.

If you want the Windows machine which started `ssh` to be the clipboard target, run the local helper on that Windows machine:

```powershell
tocb-clipd --listen 127.0.0.1:8766
```

If you want to verify the local helper can reach the Windows clipboard before opening any SSH tunnel, run:

```powershell
tocb-clipd --check
```

This performs a local clipboard roundtrip check and leaves the clipboard set to the helper's probe text.

Then use `tocb` on the remote host:

```bash
tocb --clipboard-ack 127.0.0.1:18766 notes.txt
```

If you want that helper address to be the default on Linux, export it once:

```bash
export TOCB_CLIPBOARD_ACK_ADDR=127.0.0.1:18766
tocb notes.txt
```

An explicit `--clipboard-ack` flag overrides the environment variable.

On success, `tocb` reports that the local clipboard was verified by the helper.
The success line explicitly says that the text was transferred to the Windows clipboard and verified locally.
This mode is intended for UTF-8 text payloads and currently requires the helper to run on Windows.

You can protect the helper with a shared token on both sides:

```powershell
tocb-clipd --token secret
```

```bash
tocb --clipboard-ack 127.0.0.1:18766 --clipboard-token secret notes.txt
```

## Notes

- `tocb` supports clipboard copy only up to 100KB. Larger payloads are rejected with an FTP guidance message.
- `tocb` copies raw file bytes; it is intended for text, but it does not enforce UTF-8.
- `tocb-clipd` verifies clipboard writes only for UTF-8 text and currently supports Windows only.
- `tocb` no longer falls back to OSC52. If helper mode is not configured or not reachable, it fails fast with an explicit error.

## Vim

The repo includes a Vim plugin at `vim/plugin/tocb.vim`. Copy or symlink it into `~/.vim/plugin/tocb.vim`.

With that plugin installed, visual mode `<leader>y` can copy the current selection through `tocb`:

```vim
xnoremap <leader>y :<C-u>ToCb<CR>
```

## Docs

- Design and architecture: `docs/design-and-architecture.md`
