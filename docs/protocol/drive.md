# Google Drive transport

How the desktop keeps the sync file in Google Drive, and how Yutty reads and
writes it. The file itself (envelope, CRDT, cycle) is the same as on S3:
[envelope.md](envelope.md), [sync-cycle.md](sync-cycle.md). As elsewhere,
Netcatty is described from observed behaviour; `path:line` references are
citations into the Netcatty repository, not code to port.

## 1. Where the file lives

* Drive API v3, in the **`appDataFolder`** space: a hidden folder private
  to one OAuth application. The desktop requests the scope
  `https://www.googleapis.com/auth/drive.appdata` (plus `userinfo.profile`
  and `userinfo.email` to show the account)
  (`infrastructure/services/adapters/GoogleDriveAdapter.ts:104-107`).
* `appDataFolder` is shared by every OAuth client **of the same Google Cloud
  project**, and invisible to any other project. Yutty can therefore only
  see the desktop's file with an Android OAuth client registered in the
  desktop's project: package name `xyz.n631023.yutty` and the SHA-1 of the
  certificate the APK is signed with. Release and debug builds signed with
  different keys need one client each.
* The file is named `netcatty-vault.json`. The desktop finds it with
  `files.list` (`spaces=appDataFolder`, `q=name = 'netcatty-vault.json'`,
  no `orderBy`) and uses `files[0]`
  (`rust/crates/netcatty-sync/src/google.rs:291-323`). When there is none,
  the desktop creates one with a multipart upload whose parent is
  `appDataFolder`.
* It writes with `PATCH upload/drive/v3/files/{id}?uploadType=media`, a full
  replacement, **unconditionally**: Drive v3 has no preconditions on
  content updates (`google.rs:379-404`).

## 2. What Yutty does

Authorization goes through Play services' `AuthorizationClient`: no client
secret, no refresh token in the app. Google recognizes the app by package
and certificate and issues short-lived access tokens for the scopes the user
granted (`drive.appdata` and `userinfo.email`). The first sign-in shows
Google's account and consent screens. Later syncs, background ones
included, get a token silently. When Google needs the user again, the sync
ends with the reason `signIn` and nothing else happens.

A cycle follows sync-cycle.md §3, with these Drive specifics:

1. **Find.** The same `files.list` query as the desktop, asking for
   `files(id,md5Checksum)` and `nextPageToken`. The first file listed is
   the one the desktop would use. The others, and a further page, are
   counted.
2. **Skip unchanged content.** When the listed `md5Checksum` equals the
   checksum of the file last read, and that read was complete, the file is
   treated as unchanged, as S3's `304`. It is downloaded again whenever the
   engine needs the content: after an upload, or to build one.
3. **Download** `files/{id}?alt=media`. A `404` here, or no file listed,
   means no vault: Yutty **never creates the file**, on Drive as on S3.
4. **Merge** as with any store.
5. **Upload** only when the engine asks for one, and only when exactly one
   file has the name: with duplicates Yutty cannot know which one the
   desktop reads next, so it merges what it read and stops with the reason
   `duplicate`. The upload is the desktop's own request (`PATCH … media`;
   Yutty sends `POST` with `X-HTTP-Method-Override: PATCH`, which Google's
   APIs accept). The file read just before is kept as a backup first.
6. **Verify.** Since the store cannot refuse a stale write, every upload is
   followed by a full download. Another device's write between Yutty's read
   and write is then seen as a file that lacks Yutty's changes: the engine
   merges it and uploads again (at most three uploads per cycle, with
   jitter), exactly as with an S3 store that ignores `If-Match`. Nothing is
   lost meanwhile: each side still holds its own changes in its replica and
   writes them again.

A `401` gets one new token (the old one is cleared from Play services) and
one retry. A second `401`, or a `403` (Drive API off in the project,
scope not granted), ends the cycle with `credentials`. Other failures are
`network`.

## 3. Edge cases & test ideas

* No file, one file, several files (first listed wins; never written).
* Matching checksum with nothing to upload: no download.
* Matching checksum with local edits: the content is downloaded anyway.
* `401` once, then success; `401` twice; `403` with Drive's JSON message.
* The file deleted between find and download, or before the upload
  (`404`): `noFile`, nothing created.
* Switching between S3 and Drive keeps the master password and forgets what
  was cached about the previous store's file.

Rust: `crates/yutty-ffi/src/sync.rs` tests; Kotlin:
`app/src/test/.../drive/DriveApiTest.kt`.
