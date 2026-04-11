# tocb

`tocb` is a tiny Rust CLI that copies file contents to your local clipboard from a remote shell session.
When a document is too large for reliable OSC 52 clipboard transfer, it can fall back to a local receiver and save the payload into a file on your local machine instead.

It works by printing an OSC 52 escape sequence, so it is useful over SSH where `pbcopy`, `xclip`, or `wl-copy` on the remote server would only affect the remote machine.

## Build

```bash
cargo build --release
```

The binaries will be generated at:

- `target/release/tocb`
- `target/release/tocb-recv`

## Usage

```bash
tocb path/to/file.txt
tocb -
tocb --quiet path/to/file.txt
tocb --fallback 127.0.0.1:18765 path/to/file.txt
tocb --fallback 127.0.0.1:18765 --max-osc52-bytes 4096 path/to/file.txt
cat path/to/file.txt | tocb -
```

If you are inside `tmux`, `tocb` automatically uses the tmux passthrough wrapper.

`--quiet` suppresses the status line on stderr, which is useful when `tocb` is called from editors.

If `--fallback` is configured and the raw payload exceeds `--max-osc52-bytes`, `tocb` skips OSC 52 and streams the content to `tocb-recv` instead.
If `--max-osc52-bytes` is omitted, the fallback threshold defaults to 65536 bytes so typical small and medium text snippets still use the clipboard path first.

## Large-file Fallback

Start a local receiver on your local machine:

```bash
tocb-recv --listen 127.0.0.1:8765 --output-dir "$HOME/tocb-dumps"
```

Connect to the remote host with an SSH reverse tunnel:

```bash
ssh -R 18765:127.0.0.1:8765 user@remote-host
```

Then run `tocb` on the remote host:

```bash
tocb --fallback 127.0.0.1:18765 big-notes.txt
```

For payloads at or below the threshold, `tocb` still uses OSC 52 and copies to the clipboard as before.
For payloads above the threshold, `tocb` prints the saved local file path returned by the receiver.
The warning about large OSC 52 payloads starts earlier than the fallback threshold, so you still get direct clipboard behavior by default unless the content is genuinely large.

If you want all fallback payloads to overwrite one known file on the local machine, start the receiver with `--output-file` instead of `--output-dir`:

```bash
tocb-recv --output-file "$HOME/tocb-dumps/latest.txt"
```

You can protect the receiver with a shared token on both sides:

```bash
tocb-recv --token secret
tocb --fallback 127.0.0.1:18765 --fallback-token secret big-notes.txt
```

## Notes

- Your local terminal must support OSC 52 clipboard sequences.
- Some terminals cap OSC 52 payload size. Large files may be truncated or ignored by the terminal.
- The fallback receiver writes files on the local machine, not the remote host.
- `tocb` copies raw file bytes; it is intended for text, but it does not enforce UTF-8.

## Vim

The repo includes a Vim plugin at `vim/plugin/tocb.vim`. Copy or symlink it into `~/.vim/plugin/tocb.vim`.

With that plugin installed, visual mode `<leader>y` can copy the current selection through `tocb`:

```vim
xnoremap <leader>y :<C-u>ToCb<CR>
```

## Docs

- Design and architecture: `docs/design-and-architecture.md`
