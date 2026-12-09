# SFTP (M5)

Yutty's file browser speaks SFTP v3 (`russh-sftp`) on an authenticated SSH
connection. Nothing here touches the shared vault.

## Connections

- A browser runs on a **live terminal's connection** when one exists for the
  host (opened from the terminal's top bar, or any terminal connected to that
  host): a second channel, no second login. Otherwise it connects on its own,
  with the same host-key check, auth order and keepalive as a terminal.
- Each shell or SFTP channel holds a lease on the connection; the last one to
  close disconnects. Closing a terminal therefore keeps a file browser that
  shares its connection working, and the other way round.
- Leaving the browser closes its SFTP channel once the transfer queue is
  empty. Transfers keep running in the background (the foreground service
  stays up while any terminal or browser is live or transferring).

## Paths

Remote paths are raw bytes end to end (Rust `Vec<u8>`, Kotlin `ByteArray`).
Names that are not UTF-8 are shown lossily but opened, renamed and deleted
with their exact bytes.

## Operations

| Action | Behaviour |
|---|---|
| List | `readdir` of the canonicalized folder, `.`/`..` dropped; symlinks resolved with `stat` (concurrently) to tell links to folders; folders first, then names case-insensitively; dotfiles hidden unless asked. |
| New folder | Refused with *Exists* when the name is taken. |
| Rename | Plain SFTP rename; refused with *Exists* when the target is taken (never replaces). |
| Delete | `lstat` first: a symlink is removed as a link, never followed. A folder is removed depth-first after confirmation. |
| Download | Streams into a document the user picked (`ACTION_CREATE_DOCUMENT`). On failure or cancel the partial document is deleted. |
| Upload | Streams from picked documents (`ACTION_OPEN_DOCUMENT`, multiple) into the current folder. |

## Uploads never tear a remote file

1. If the name exists the user chooses *Replace* or *Skip* (optionally for
   the rest of the batch). A folder of that name is never replaced.
2. Data goes to `.<name>.yutty-<unique>` in the same folder, opened with
   `CREATE|EXCLUDE|WRITE`. When replacing, the new file is created with the
   old file's permission bits.
3. After every write is acknowledged and the handle closed, the temp file
   replaces the target with `posix-rename@openssh.com` (atomic). Servers
   without it get remove-then-rename.
4. Any error or cancel removes the temp file; an existing target is left
   exactly as it was.

## Local files

Kotlin opens a `ParcelFileDescriptor`, hands Rust a **duplicate** descriptor
(Rust owns and closes it) and closes the original itself afterwards. That
close is what makes MediaStore-backed providers record the final size.

Progress is reported at most every 100 ms; the notification is updated at
most every 500 ms. A provider-reported size of 0 is treated as unknown.

## Tests

`rust/crates/yutty-ssh/tests/sftp.rs` runs against OpenSSH's own
`sftp-server` behind an in-process russh server (skipped if no
`sftp-server` is installed): browsing, symlinks, non-UTF-8 names (on file
systems that allow them), mkdir/rename refusals, recursive delete, 3 MiB
streaming transfers, cancel, replace keeping the mode, no leftover temp
files, and a shell and SFTP sharing one connection.

For the emulator, `yutty-devserver` serves SFTP when `YUTTY_SFTP_ROOT` names
a scratch directory. It is not a chroot.
