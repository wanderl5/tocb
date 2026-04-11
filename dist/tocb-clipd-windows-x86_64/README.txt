tocb-clipd for Windows (x86_64)

Purpose:
  Verifies the local Windows clipboard and can keep an SSH reverse tunnel alive.

Quick local check:
  tocb-clipd.exe --check

Run helper only:
  tocb-clipd.exe --listen 127.0.0.1:8766

Run helper and manage SSH tunnel from ssh config:
  tocb-clipd.exe --listen 127.0.0.1:8766 --ssh-host myvps

Run helper and force a specific remote port:
  tocb-clipd.exe --listen 127.0.0.1:8766 --ssh-host myvps --remote-port 18766

Notes:
  - If --remote-port is omitted, the program reads RemoteForward from `ssh -G <host>`.
  - If the SSH child process exits, tocb-clipd reconnects automatically.
  - This binary is Windows-only.
  - --check overwrites the current clipboard with the probe text.
  - Clipboard verification currently supports UTF-8 text payloads only.
