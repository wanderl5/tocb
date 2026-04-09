# tocb

`tocb` is a tiny Rust CLI that copies file contents to your local clipboard from a remote shell session.

It works by printing an OSC 52 escape sequence, so it is useful over SSH where `pbcopy`, `xclip`, or `wl-copy` on the remote server would only affect the remote machine.

## Build

```bash
cargo build --release
```

The binary will be generated at `target/release/tocb`.

## Usage

```bash
tocb path/to/file.txt
tocb -
tocb --quiet path/to/file.txt
cat path/to/file.txt | tocb -
```

If you are inside `tmux`, `tocb` automatically uses the tmux passthrough wrapper.

`--quiet` suppresses the status line on stderr, which is useful when `tocb` is called from editors.

## Notes

- Your local terminal must support OSC 52 clipboard sequences.
- Some terminals cap OSC 52 payload size. Large files may be truncated or ignored by the terminal.
- `tocb` copies raw file bytes; it is intended for text, but it does not enforce UTF-8.

## Vim

The repo includes a Vim plugin at `vim/plugin/tocb.vim`. Copy or symlink it into `~/.vim/plugin/tocb.vim`.

With that plugin installed, visual mode `<leader>y` can copy the current selection through `tocb`:

```vim
xnoremap <leader>y :<C-u>ToCb<CR>
```
